//! mDNS for the nearby path (M3-R21): service `_hopkeel._tcp`, a random 64-bit hex instance name
//! and a random host name, no TXT records. Each daemon is restricted to one interface (the one
//! the OS sends mDNS out of) and shut down when its owner drops it.
use std::collections::HashMap;
use std::net::{IpAddr, Ipv4Addr, SocketAddr, UdpSocket};
use std::time::{Duration, Instant};

use mdns_sd::{IfKind, ServiceDaemon, ServiceEvent, ServiceInfo};
use ssh_key::rand_core::{OsRng, RngCore};

use super::Peer;
use crate::{CoreError, Result};

/// The service type every Hopkeel advertisement uses.
pub(super) const SERVICE: &str = "_hopkeel._tcp.local.";
const GROUP: (Ipv4Addr, u16) = (Ipv4Addr::new(224, 0, 0, 251), mdns_sd::MDNS_PORT);

fn unavailable(e: impl std::fmt::Display) -> CoreError {
    CoreError::Unavailable(format!("nearby discovery: {e}"))
}

/// The address of the interface the OS sends mDNS out of (a UDP `connect` sends nothing).
pub(super) fn local_ip() -> Result<Ipv4Addr> {
    let s = UdpSocket::bind((Ipv4Addr::UNSPECIFIED, 0))?;
    s.connect(GROUP)
        .map_err(|_| unavailable("this computer has no network that carries mDNS"))?;
    match s.local_addr()?.ip() {
        IpAddr::V4(ip) if !ip.is_unspecified() && !ip.is_loopback() => Ok(ip),
        _ => Err(unavailable(
            "this computer has no network that carries mDNS",
        )),
    }
}

/// 64 random bits, as 16 lowercase hex characters.
fn random_hex() -> String {
    let mut b = [0u8; 8];
    OsRng.fill_bytes(&mut b);
    data_encoding::HEXLOWER.encode(&b)
}

/// The advertisement for a listener at `ip:port`: nothing in it names a person, vault or device.
pub(super) fn service_info(ip: Ipv4Addr, port: u16) -> Result<ServiceInfo> {
    let host = format!("{}.local.", random_hex());
    ServiceInfo::new(
        SERVICE,
        &random_hex(),
        &host,
        IpAddr::V4(ip),
        port,
        None::<HashMap<String, String>>,
    )
    .map_err(unavailable)
}

/// A daemon that only uses the interface holding `ip`.
fn daemon_on(ip: Ipv4Addr, mdns_port: u16) -> Result<ServiceDaemon> {
    let d = ServiceDaemon::new_with_port(mdns_port).map_err(unavailable)?;
    let only = || -> mdns_sd::Result<()> {
        d.disable_interface(IfKind::All)?;
        d.disable_interface(IfKind::LoopbackV4)?;
        d.disable_interface(IfKind::LoopbackV6)?;
        d.enable_interface(IfKind::Addr(IpAddr::V4(ip)))
    };
    if let Err(e) = only() {
        let _ = d.shutdown();
        return Err(unavailable(e));
    }
    Ok(d)
}

/// A registered advertisement; dropping it withdraws it and stops its daemon.
pub(super) struct Announcer {
    daemon: ServiceDaemon,
    fullname: String,
}

impl Drop for Announcer {
    fn drop(&mut self) {
        let _ = self.daemon.unregister(&self.fullname);
        let _ = self.daemon.shutdown();
    }
}

/// Advertises the listener at `ip:port` on `ip`'s interface.
pub(super) fn announce(ip: Ipv4Addr, mdns_port: u16, port: u16) -> Result<Announcer> {
    let info = service_info(ip, port)?;
    let fullname = info.get_fullname().to_owned();
    let daemon = daemon_on(ip, mdns_port)?;
    if let Err(e) = daemon.register(info) {
        let _ = daemon.shutdown();
        return Err(unavailable(e));
    }
    Ok(Announcer { daemon, fullname })
}

/// A browse whose interface netmask can't be read fails with this (`Unavailable`), rather than
/// finding nothing: the screen says it.
pub const NO_NETWORK_SETTINGS: &str = "Couldn't read this network's settings";

/// Peers kept from one browse at most.
const MAX_PEERS: usize = 16;

/// `ip`'s interface netmask; `NO_NETWORK_SETTINGS` when it can't be read.
fn netmask(ip: Ipv4Addr) -> Result<Ipv4Addr> {
    if_addrs::get_if_addrs()
        .ok()
        .and_then(|all| {
            all.into_iter().find_map(|i| match i.addr {
                if_addrs::IfAddr::V4(a) if a.ip == ip => Some(a.netmask),
                _ => None,
            })
        })
        .ok_or_else(|| CoreError::Unavailable(NO_NETWORK_SETTINGS.into()))
}

/// `a` is on `ip`'s subnet.
fn on_link(ip: Ipv4Addr, mask: Ipv4Addr, a: Ipv4Addr) -> bool {
    u32::from(ip) & u32::from(mask) == u32::from(a) & u32::from(mask)
}

/// Hopkeel advertisements seen on `ip`'s interface within `timeout`, one per instance, at an
/// address on that interface's subnet, at most `MAX_PEERS`.
pub(super) fn browse_on(ip: Ipv4Addr, mdns_port: u16, timeout: Duration) -> Result<Vec<Peer>> {
    let mask = netmask(ip)?;
    let daemon = daemon_on(ip, mdns_port)?;
    let rx = match daemon.browse(SERVICE) {
        Ok(rx) => rx,
        Err(e) => {
            let _ = daemon.shutdown();
            return Err(unavailable(e));
        }
    };
    let end = Instant::now() + timeout;
    let mut out: Vec<Peer> = vec![];
    while out.len() < MAX_PEERS {
        let left = end.saturating_duration_since(Instant::now());
        if left.is_zero() {
            break;
        }
        let Ok(ev) = rx.recv_timeout(left) else {
            if rx.is_disconnected() {
                break;
            }
            continue;
        };
        if let ServiceEvent::ServiceResolved(r) = ev {
            let id = r
                .fullname
                .strip_suffix(SERVICE)
                .and_then(|n| n.strip_suffix('.'))
                .unwrap_or_default()
                .to_owned();
            let addr = r
                .get_addresses_v4()
                .into_iter()
                .find(|a| on_link(ip, mask, *a));
            if let Some(a) = addr.filter(|_| !id.is_empty() && !out.iter().any(|p| p.id == id)) {
                out.push(Peer {
                    id,
                    addr: SocketAddr::new(IpAddr::V4(a), r.port),
                    txt: r.txt_properties.len(),
                });
            }
        }
    }
    let _ = daemon.stop_browse(SERVICE);
    let _ = daemon.shutdown();
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn advertisement_carries_no_identifying_txt() {
        let a = service_info(Ipv4Addr::new(192, 168, 1, 20), 40000).unwrap();
        let b = service_info(Ipv4Addr::new(192, 168, 1, 20), 40000).unwrap();
        assert!(a.get_properties().is_empty());
        assert_eq!(a.get_type(), SERVICE);
        let inst = a
            .get_fullname()
            .strip_suffix(&format!(".{SERVICE}"))
            .unwrap();
        assert_eq!(inst.len(), 16);
        assert!(inst.bytes().all(|c| c.is_ascii_hexdigit()));
        // The host name is random too: never this computer's name.
        let host = a.get_hostname().strip_suffix(".local.").unwrap();
        assert_eq!(host.len(), 16);
        assert!(host.bytes().all(|c| c.is_ascii_hexdigit()));
        assert_ne!(a.get_fullname(), b.get_fullname());
        assert_ne!(a.get_hostname(), b.get_hostname());
    }

    #[test]
    fn only_peers_on_the_interface_subnet_count() {
        let (ip, mask) = (
            Ipv4Addr::new(192, 168, 0, 231),
            Ipv4Addr::new(255, 255, 255, 0),
        );
        assert!(on_link(ip, mask, Ipv4Addr::new(192, 168, 0, 7)));
        assert!(!on_link(ip, mask, Ipv4Addr::new(10, 0, 0, 7)));
        assert!(!on_link(ip, mask, Ipv4Addr::new(192, 168, 1, 7)));
        assert_eq!(
            netmask(Ipv4Addr::LOCALHOST).unwrap(),
            Ipv4Addr::new(255, 0, 0, 0)
        );
    }

    /// No interface holds this address: its netmask can't be read, and that is an error with a
    /// reason, not a /32 that quietly finds no one (N3).
    #[test]
    fn unreadable_netmask_is_an_error_with_a_reason() {
        let e = netmask(Ipv4Addr::new(203, 0, 113, 9)).unwrap_err();
        assert!(
            matches!(&e, CoreError::Unavailable(m) if m == NO_NETWORK_SETTINGS),
            "{e:?}"
        );
    }
}
