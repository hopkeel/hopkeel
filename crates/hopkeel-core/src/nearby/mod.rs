//! The same-network fast path for invites and pairing (M3-R21). While an approver's dialog is
//! open (Invite…, Add device) it advertises `_hopkeel._tcp` over mDNS and listens; the requester's
//! screen (Join, Pair this device) browses, connects and sends its request: the exact bytes it
//! pushed to the repo, beside that ref's name. The repo path stays the default and the fallback;
//! the nearby path only saves the approver waiting for a sync to see the request.
//!
//! - The advertisement reveals nothing: a random instance and host name, no TXT records.
//! - The listener binds only to the address of the interface mDNS goes out of, on an ephemeral
//!   port, and serves one connection at a time.
//! - The channel is SPAKE2 over the one-time code's key `K(code)` (the admin's device keeps
//!   only that, never the code), with key confirmation both ways before any payload
//!   (`channel`). A wrong code drops its connection; after `MAX_WRONG` the session ends.
//! - An advertisement ends when its guard drops, after one request is delivered, or after
//!   `LIFETIME`. The code and the payload are never logged.
mod channel;
mod mdns;

use std::net::{Ipv4Addr, SocketAddr, TcpListener, TcpStream};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use hmac::{Hmac, Mac};
use sha2::Sha256;
use zeroize::Zeroizing;

pub use channel::{MAX_PAYLOAD, MAX_RESPONSE};
pub use mdns::NO_NETWORK_SETTINGS;

use crate::invite::InviteKey;
use crate::pairing::PairingKey;
use crate::{CoreError, Result};

/// How long an advertisement lasts at most.
pub const LIFETIME: Duration = Duration::from_secs(600);
/// Wrong-code connections one advertisement takes before it ends.
pub const MAX_WRONG: u32 = 3;
/// How long `exchange` waits for a connection.
const CONNECT_TIMEOUT: Duration = Duration::from_secs(5);
/// How often the listener looks at its stop flag while idle.
const POLL: Duration = Duration::from_millis(50);

/// Which one-time code a session is for: an invite's or a pairing's. One key never opens the
/// other kind's session.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CodeKind {
    Invite,
    Pairing,
}

/// The SPAKE2 password: `HMAC-SHA256(K(code), domain ‖ kind)`. No `Debug`: it is secret.
pub struct Password(Zeroizing<[u8; 32]>);

impl Password {
    fn from_key(kind: CodeKind, key: &[u8; 32]) -> Result<Password> {
        let label: &[u8] = match kind {
            CodeKind::Invite => b"hopkeel nearby v1 invite",
            CodeKind::Pairing => b"hopkeel nearby v1 pairing",
        };
        let mut m = <Hmac<Sha256> as Mac>::new_from_slice(key)
            .map_err(|e| CoreError::Crypto(e.to_string()))?;
        m.update(label);
        let mut out = Zeroizing::new([0u8; 32]);
        out.copy_from_slice(&m.finalize().into_bytes());
        Ok(Password(out))
    }

    /// The password for an invite, from its `K(code)` (what the admin's device keeps).
    pub fn invite(key: &InviteKey) -> Result<Password> {
        Password::from_key(CodeKind::Invite, key.bytes())
    }

    /// The password for a pairing, from its `K(code)`.
    pub fn pairing(key: &PairingKey) -> Result<Password> {
        Password::from_key(CodeKind::Pairing, key.bytes())
    }

    /// RS-09 exception: `spake2::Password` is a plain `Vec<u8>` the crate never zeroizes. What it
    /// holds is this one-way, per-code HMAC, never the code or `K(code)`.
    fn spake(&self) -> spake2::Password {
        spake2::Password::new(&self.0[..])
    }
}

/// A Hopkeel app advertising nearby: its random instance name and where it listens.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Peer {
    pub id: String,
    pub addr: SocketAddr,
    /// TXT records it carried (always 0 from Hopkeel).
    pub(crate) txt: usize,
}

impl Peer {
    /// A peer at `addr` (as `browse` returns them; tests and callers that know an address).
    #[must_use]
    pub fn new(id: String, addr: SocketAddr) -> Peer {
        Peer { id, addr, txt: 0 }
    }
}

/// Cancels a dial in progress: `cancel` shuts its connection down (so no payload is sent after
/// it) and the dial, which polls the flag, ends within a tick on every OS; a dial started after
/// it fails at once. Clones share one state.
#[derive(Clone, Default)]
pub struct Cancel {
    stopped: Arc<AtomicBool>,
    current: Arc<Mutex<Option<TcpStream>>>,
}

impl Cancel {
    /// Stops the dial in progress and every later one.
    pub fn cancel(&self) {
        self.stopped.store(true, Ordering::SeqCst);
        if let Some(s) = lock(&self.current).take() {
            let _ = s.shutdown(std::net::Shutdown::Both);
        }
    }

    /// `cancel` was called.
    #[must_use]
    pub fn cancelled(&self) -> bool {
        self.stopped.load(Ordering::SeqCst)
    }
}

/// How an advertisement ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Ended {
    /// A request was delivered and answered.
    Delivered,
    /// `MAX_WRONG` connections had another code.
    WrongCode,
    /// `LIFETIME` passed.
    Expired,
    /// Its guard was dropped.
    Stopped,
}

/// What a listener does with a payload.
#[derive(Debug, PartialEq, Eq)]
pub enum Answer {
    /// Send this back and end the advertisement as `Delivered`.
    Done(Vec<u8>),
    /// Send this back and keep listening (a pairing's request, held until Approve, SS-R5).
    More(Vec<u8>),
    /// Send nothing and keep listening.
    Refuse,
}

/// What a listener does with a payload.
pub type Handler = Box<dyn FnMut(&[u8]) -> Answer + Send>;

/// The work of one advertisement. `handle` gets a payload only after both key confirmations
/// passed (see [`Answer`]). `ended` is called once, on the listener's thread.
pub struct Session {
    pub password: Password,
    pub handle: Handler,
    pub ended: Box<dyn FnOnce(Ended) + Send>,
}

/// A running advertisement: dropping it withdraws the advertisement, ends a connection in
/// progress and closes the listener before `drop` returns. An advertisement that ends by itself
/// is withdrawn and closed as it ends.
#[must_use = "dropping the guard stops advertising"]
pub struct AdvertiseGuard {
    stop: Arc<AtomicBool>,
    current: Arc<Mutex<Option<TcpStream>>>,
    thread: Option<JoinHandle<()>>,
    addr: SocketAddr,
}

impl AdvertiseGuard {
    /// Where the listener is (its interface address and ephemeral port).
    #[must_use]
    pub fn addr(&self) -> SocketAddr {
        self.addr
    }

    /// The listener has stopped by itself (delivered, wrong codes or expired).
    #[must_use]
    pub fn finished(&self) -> bool {
        self.thread.as_ref().is_none_or(JoinHandle::is_finished)
    }
}

impl Drop for AdvertiseGuard {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
        if let Some(s) = lock(&self.current).take() {
            let _ = s.shutdown(std::net::Shutdown::Both);
        }
        if let Some(t) = self.thread.take() {
            // Never joins itself (an `ended` callback that drops its own guard).
            if t.thread().id() != std::thread::current().id() {
                let _ = t.join();
            }
        }
    }
}

fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Starts advertising `session` on this computer's mDNS interface (blocking work: call it off the
/// async runtime). Fails when there is no such network or the daemon can't start.
pub fn advertise(session: Session) -> Result<AdvertiseGuard> {
    let ip = mdns::local_ip()?;
    listen(ip, Some(mdns_sd::MDNS_PORT), session)
}

/// Test-only (feature `test-support`): the listener on loopback, announced nowhere, so two app
/// states can pair on one machine with no network.
#[cfg(feature = "test-support")]
pub fn listen_on_loopback(session: Session) -> Result<AdvertiseGuard> {
    listen(Ipv4Addr::LOCALHOST, None, session)
}

/// The listener on `ip`, announced on `mdns_port` when given.
fn listen(ip: Ipv4Addr, mdns_port: Option<u16>, session: Session) -> Result<AdvertiseGuard> {
    let listener = TcpListener::bind((ip, 0))?;
    listener.set_nonblocking(true)?;
    let addr = listener.local_addr()?;
    let announcer = match mdns_port {
        Some(p) => Some(mdns::announce(ip, p, addr.port())?),
        None => None,
    };
    let stop = Arc::new(AtomicBool::new(false));
    let current = Arc::new(Mutex::new(None));
    let (st, cur) = (stop.clone(), current.clone());
    let thread = std::thread::Builder::new()
        .name("hopkeel-nearby".into())
        .spawn(move || {
            let why = serve(&listener, &st, &cur, session.password, session.handle);
            // Withdrawn and closed however it ended, before anyone is told.
            drop(announcer);
            drop(listener);
            (session.ended)(why);
        })?;
    Ok(AdvertiseGuard {
        stop,
        current,
        thread: Some(thread),
        addr,
    })
}

/// The accept loop: one connection at a time, each to its end, until something ends it.
fn serve(
    listener: &TcpListener,
    stop: &AtomicBool,
    current: &Mutex<Option<TcpStream>>,
    pw: Password,
    mut handle: Handler,
) -> Ended {
    let end = Instant::now() + LIFETIME;
    let mut wrong = 0;
    loop {
        if stop.load(Ordering::SeqCst) {
            return Ended::Stopped;
        }
        if Instant::now() >= end {
            return Ended::Expired;
        }
        let s = match listener.accept() {
            Ok((s, _)) => s,
            Err(_) => {
                std::thread::sleep(POLL);
                continue;
            }
        };
        if s.set_nonblocking(false).is_err() {
            continue;
        }
        *lock(current) = s.try_clone().ok();
        // A guard dropped between the stop check and here: this connection is not served.
        if stop.load(Ordering::SeqCst) {
            return Ended::Stopped;
        }
        let r = channel::answer(s, &pw, &mut *handle, stop);
        lock(current).take();
        match r {
            Ok(true) => return Ended::Delivered,
            Ok(false) => {}
            Err(channel::Fail::WrongCode) => {
                wrong += 1;
                if wrong >= MAX_WRONG {
                    return Ended::WrongCode;
                }
            }
            // A stall or junk is not a guess: the session goes on.
            Err(_) => {}
        }
    }
}

/// Hopkeel advertisements on this computer's mDNS interface seen within `timeout` (blocking).
pub fn browse(timeout: Duration) -> Result<Vec<Peer>> {
    mdns::browse_on(mdns::local_ip()?, mdns_sd::MDNS_PORT, timeout)
}

/// Sends `payload` to `peer` over the SPAKE2 channel keyed by `password`; returns its response
/// (blocking). A peer with another code is `Forbidden`; one that stalls before confirming is too
/// (it may be testing a guess); a later stall is `Timeout`.
pub fn exchange(peer: &Peer, password: &Password, payload: &[u8]) -> Result<Vec<u8>> {
    exchange_with(peer, password, payload, &Cancel::default())
}

/// `exchange`, cut short by `cancel` (then `Cancelled`).
pub fn exchange_with(
    peer: &Peer,
    password: &Password,
    payload: &[u8],
    cancel: &Cancel,
) -> Result<Vec<u8>> {
    let stopped = || CoreError::Cancelled {
        hop: "nearby".into(),
        what: "exchange",
    };
    if cancel.cancelled() {
        return Err(stopped());
    }
    let s = connect(peer.addr, cancel)?.ok_or_else(stopped)?;
    *lock(&cancel.current) = Some(s.try_clone()?);
    // Cancelled between the check and here: the connection goes unused.
    if cancel.cancelled() {
        let _ = s.shutdown(std::net::Shutdown::Both);
        return Err(stopped());
    }
    let r = channel::dial(s, password, payload, &cancel.stopped);
    lock(&cancel.current).take();
    if cancel.cancelled() {
        return Err(stopped());
    }
    r.map_err(|e| match e {
        channel::Fail::WrongCode => {
            CoreError::Forbidden("this nearby device has another code".into())
        }
        channel::Fail::Timeout => CoreError::Timeout,
        channel::Fail::Broken(m) => CoreError::Unavailable(format!("nearby device: {m}")),
    })
}

/// `connect_timeout` that `cancel` cuts short (`None`): the connect runs on its own thread,
/// which drops its socket unused if no one is waiting any more.
fn connect(addr: SocketAddr, cancel: &Cancel) -> Result<Option<TcpStream>> {
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::Builder::new()
        .name("hopkeel-nearby-connect".into())
        .spawn(move || {
            let _ = tx.send(TcpStream::connect_timeout(&addr, CONNECT_TIMEOUT));
        })?;
    loop {
        if cancel.cancelled() {
            return Ok(None);
        }
        match rx.recv_timeout(POLL) {
            Ok(r) => return Ok(Some(r?)),
            Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {}
            Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => {
                return Err(CoreError::Unavailable(
                    "nearby device: connect failed".into(),
                ));
            }
        }
    }
}

/// A request as it travels nearby: its ref name, then exactly the bytes pushed to that ref.
#[must_use]
pub fn request_payload(name: &str, bytes: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(2 + name.len() + bytes.len());
    out.extend_from_slice(&u16::try_from(name.len()).unwrap_or(u16::MAX).to_be_bytes());
    out.extend_from_slice(name.as_bytes());
    out.extend_from_slice(bytes);
    out
}

/// `request_payload` read back: `(ref name, bytes)`, if well-formed and the bytes are within
/// `MAX_REF_BYTES` (the cap a fetched ref has).
#[must_use]
pub fn read_request(p: &[u8]) -> Option<(String, Vec<u8>)> {
    let n = usize::from(u16::from_be_bytes(p.get(..2)?.try_into().ok()?));
    let name = std::str::from_utf8(p.get(2..2 + n)?).ok()?.to_owned();
    let bytes = p.get(2 + n..)?;
    (bytes.len() <= crate::sync::MAX_REF_BYTES).then(|| (name, bytes.to_vec()))
}

#[cfg(test)]
mod tests {
    use std::sync::mpsc;

    use super::*;

    fn pw(b: u8) -> Password {
        Password::from_key(CodeKind::Invite, &[b; 32]).unwrap()
    }

    fn session(b: u8, tx: mpsc::Sender<Ended>) -> Session {
        Session {
            password: pw(b),
            handle: Box::new(|p| Answer::Done(p.to_vec())),
            ended: Box::new(move |e| {
                let _ = tx.send(e);
            }),
        }
    }

    fn peer(addr: SocketAddr) -> Peer {
        Peer::new("test".into(), addr)
    }

    #[test]
    fn request_payload_round_trips() {
        let p = request_payload("refs/hopkeel/join/ab/request", b"exact bytes");
        assert_eq!(
            read_request(&p),
            Some((
                "refs/hopkeel/join/ab/request".into(),
                b"exact bytes".to_vec()
            ))
        );
        assert_eq!(read_request(&[0, 9, b'x']), None);
        // Over a fetched ref's cap: refused, as a fetched one would be.
        let big = request_payload("r", &vec![0; crate::sync::MAX_REF_BYTES + 1]);
        assert_eq!(read_request(&big), None);
    }

    #[test]
    fn cancel_cuts_a_dial_in_progress() {
        // A listener that accepts and never answers.
        let l = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = l.local_addr().unwrap();
        let held = std::thread::spawn(move || l.accept().map(|(s, _)| s));
        let c = Cancel::default();
        let c2 = c.clone();
        let t = Instant::now();
        let dial = std::thread::spawn(move || exchange_with(&peer(addr), &pw(1), b"x", &c2));
        let _s = held.join().unwrap().unwrap();
        std::thread::sleep(Duration::from_millis(100));
        c.cancel();
        let r = dial.join().unwrap();
        assert!(matches!(r, Err(CoreError::Cancelled { .. })), "{r:?}");
        assert!(
            t.elapsed() < Duration::from_millis(600),
            "{:?}",
            t.elapsed()
        );
        assert!(exchange_with(&peer(addr), &pw(1), b"x", &c).is_err());
    }

    /// Cancelled after both confirmations, while waiting for the response (the long deadline).
    #[test]
    fn cancel_cuts_a_dial_after_confirmation() {
        let (tx, _rx) = mpsc::channel();
        let (got_tx, got_rx) = mpsc::channel();
        let (go_tx, go_rx) = mpsc::channel::<()>();
        let s = Session {
            password: pw(1),
            handle: Box::new(move |_| {
                let _ = got_tx.send(());
                let _ = go_rx.recv_timeout(Duration::from_secs(5));
                Answer::Refuse
            }),
            ended: Box::new(move |e| {
                let _ = tx.send(e);
            }),
        };
        let g = listen(Ipv4Addr::LOCALHOST, None, s).unwrap();
        let addr = g.addr();
        let c = Cancel::default();
        let c2 = c.clone();
        let dial = std::thread::spawn(move || exchange_with(&peer(addr), &pw(1), b"x", &c2));
        // The listener holds the payload: the dialer is past confirmation, awaiting a response.
        got_rx.recv_timeout(Duration::from_secs(5)).unwrap();
        let t = Instant::now();
        c.cancel();
        let r = dial.join().unwrap();
        assert!(matches!(r, Err(CoreError::Cancelled { .. })), "{r:?}");
        assert!(
            t.elapsed() < Duration::from_millis(600),
            "{:?}",
            t.elapsed()
        );
        let _ = go_tx.send(());
        drop(g);
    }

    #[test]
    fn advertising_stops_when_guard_drops() {
        let (tx, rx) = mpsc::channel();
        let g = listen(Ipv4Addr::LOCALHOST, None, session(1, tx)).unwrap();
        let addr = g.addr();
        let _held = TcpStream::connect(addr).unwrap();
        // Served by now: the drop must cut a read in progress, well within the handshake deadline.
        std::thread::sleep(Duration::from_millis(200));
        let t = Instant::now();
        drop(g);
        assert!(
            t.elapsed() < Duration::from_millis(400),
            "{:?}",
            t.elapsed()
        );
        assert_eq!(rx.recv_timeout(Duration::from_secs(5)), Ok(Ended::Stopped));
        // The listener is closed once drop returned.
        assert!(TcpStream::connect(addr).is_err());
    }

    #[test]
    fn delivered_ends_the_advertisement() {
        let (tx, rx) = mpsc::channel();
        let g = listen(Ipv4Addr::LOCALHOST, None, session(1, tx)).unwrap();
        assert_eq!(exchange(&peer(g.addr()), &pw(1), b"hi").unwrap(), b"hi");
        assert_eq!(
            rx.recv_timeout(Duration::from_secs(5)),
            Ok(Ended::Delivered)
        );
        let t = Instant::now();
        while !g.finished() && t.elapsed() < Duration::from_secs(2) {
            std::thread::sleep(Duration::from_millis(10));
        }
        assert!(g.finished());
    }

    /// `More` answers and keeps listening (a pairing's request, then its polls); `Done` ends it.
    #[test]
    fn more_keeps_listening_until_done() {
        let (tx, rx) = mpsc::channel();
        let s = Session {
            password: pw(1),
            handle: Box::new(|p| match p {
                b"last" => Answer::Done(b"bye".to_vec()),
                _ => Answer::More(b"wait".to_vec()),
            }),
            ended: Box::new(move |e| {
                let _ = tx.send(e);
            }),
        };
        let g = listen(Ipv4Addr::LOCALHOST, None, s).unwrap();
        for _ in 0..3 {
            assert_eq!(exchange(&peer(g.addr()), &pw(1), b"poll").unwrap(), b"wait");
        }
        assert!(!g.finished());
        assert_eq!(exchange(&peer(g.addr()), &pw(1), b"last").unwrap(), b"bye");
        assert_eq!(
            rx.recv_timeout(Duration::from_secs(5)),
            Ok(Ended::Delivered)
        );
    }

    #[test]
    fn wrong_code_drops_the_connection_and_ends_after_max_wrong() {
        let (tx, rx) = mpsc::channel();
        let g = listen(Ipv4Addr::LOCALHOST, None, session(1, tx)).unwrap();
        for i in 0..MAX_WRONG {
            let r = exchange(&peer(g.addr()), &pw(2), b"x");
            assert!(matches!(r, Err(CoreError::Forbidden(_))), "{i}: {r:?}");
        }
        assert_eq!(
            rx.recv_timeout(Duration::from_secs(5)),
            Ok(Ended::WrongCode)
        );
        assert!(TcpStream::connect(g.addr()).is_err());
    }

    #[test]
    fn listener_accepts_one_connection_at_a_time() {
        let (tx, _rx) = mpsc::channel();
        let g = listen(Ipv4Addr::LOCALHOST, None, session(1, tx)).unwrap();
        let addr = g.addr();
        // A first connection holds the listener (it sends nothing).
        // (Both stay within the handshake deadline the listener gives the first.)
        let first = TcpStream::connect(addr).unwrap();
        std::thread::sleep(Duration::from_millis(100));
        // A second is not served while the first is open.
        let second = std::thread::spawn(move || exchange(&peer(addr), &pw(1), b"two"));
        std::thread::sleep(Duration::from_millis(250));
        assert!(
            !second.is_finished(),
            "served while another connection was open"
        );
        // Once the first is gone, the second is served.
        drop(first);
        assert_eq!(second.join().unwrap().unwrap(), b"two");
    }

    /// Two in-process peers over real mDNS on loopback multicast (a non-standard mDNS port, so no
    /// system responder is involved). The only test allowed to skip: where loopback carries no
    /// multicast, it says why and returns.
    #[test]
    #[expect(clippy::print_stderr, reason = "the one allowed skip says why (RS-14)")]
    fn it_two_peers_find_each_other_on_loopback_multicast() {
        let port = 20000 + u16::try_from(std::process::id() % 20000).unwrap_or(0);
        let (tx, rx) = mpsc::channel();
        let got = Arc::new(Mutex::new(vec![]));
        let g2 = got.clone();
        let s = Session {
            password: pw(5),
            handle: Box::new(move |p| {
                lock(&g2).push(p.to_vec());
                Answer::Done(b"held".to_vec())
            }),
            ended: Box::new(move |e| {
                let _ = tx.send(e);
            }),
        };
        let g = match listen(Ipv4Addr::LOCALHOST, Some(port), s) {
            Ok(g) => g,
            Err(e) => {
                eprintln!("SKIP it_two_peers…: mDNS can't run on loopback here: {e}");
                return;
            }
        };
        let peers = match mdns::browse_on(Ipv4Addr::LOCALHOST, port, Duration::from_secs(4)) {
            Ok(p) => p,
            Err(e) => {
                eprintln!("SKIP it_two_peers…: mDNS can't browse on loopback here: {e}");
                return;
            }
        };
        let Some(p) = peers.iter().find(|p| p.addr == g.addr()) else {
            eprintln!(
                "SKIP it_two_peers…: loopback carries no multicast here (saw {} peers)",
                peers.len()
            );
            return;
        };
        assert_eq!(p.txt, 0, "a Hopkeel advertisement carries no TXT record");
        assert_eq!(p.id.len(), 16);
        let payload = request_payload("refs/hopkeel/pairing/x/request", b"bytes");
        assert_eq!(exchange(p, &pw(5), &payload).unwrap(), b"held");
        assert_eq!(
            rx.recv_timeout(Duration::from_secs(5)),
            Ok(Ended::Delivered)
        );
        assert_eq!(*lock(&got), vec![payload]);
        // Ended by itself: the advertisement is gone too, not only the listener.
        let after = mdns::browse_on(Ipv4Addr::LOCALHOST, port, Duration::from_secs(2)).unwrap();
        assert!(!after.iter().any(|q| q.addr == p.addr), "{after:?}");
        assert!(TcpStream::connect(p.addr).is_err());
    }
}
