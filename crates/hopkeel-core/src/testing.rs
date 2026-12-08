//! Fixtures shared by this crate's integration tests (feature `test-support`). Never enabled for
//! dependents; only from dev-dependencies, like `test-kdf`.
#![expect(
    clippy::unwrap_used,
    reason = "test fixtures: a setup that fails should fail the test there"
)]

use std::io::{Read, Write};
use std::net::TcpListener;
use std::sync::mpsc::{channel, Receiver};
use std::sync::Arc;
use std::time::Duration;

use crate::change::Signer;
use crate::crypto::KeyStore;
use crate::model::{AuthMethod, EntityId, FolderPath, Identity};
use crate::policy::{Device, Member, Role};
use crate::store::ChangeId;
use crate::sync::creator_trust;
use crate::vault::Vault;
use crate::verify::advance;

/// The folder at `segs` (root when empty).
#[must_use]
pub fn folder(segs: &[&str]) -> FolderPath {
    FolderPath::new(segs.iter().map(|s| s.to_string()).collect()).unwrap()
}

/// `ks`'s person as a team member with `role` and that one device.
#[must_use]
pub fn member_of(ks: &KeyStore, role: Role) -> Member {
    Member {
        id: ks.person(),
        slug: ks.device_name().to_owned(),
        name: ks.device_name().to_owned(),
        role,
        recovery: ks.recovery_recipient().to_string(),
        devices: vec![Device {
            id: ks.device(),
            name: ks.device_name().to_owned(),
            age: ks.age_recipient().to_string(),
            ssh: ks.public_key().to_openssh().unwrap(),
            added: 1,
            added_by: None,
        }],
    }
}

/// An identity `root` signing in with the password sealed as `secret`.
#[must_use]
pub fn password_identity(label: &str, secret: EntityId) -> Identity {
    Identity {
        totp: None,
        id: EntityId::new(),
        slug: String::new(),
        label: label.into(),
        username: "root".into(),
        auth: AuthMethod::Password { secret },
    }
}

/// The vault's latest change.
#[must_use]
pub fn head(v: &Vault) -> ChangeId {
    v.store().unwrap().head().unwrap().unwrap()
}

/// The paths the change `c` lists in its manifest.
#[must_use]
pub fn files_of(v: &Vault, c: &ChangeId) -> Vec<String> {
    let msg = v.store().unwrap().message(c).unwrap();
    let s = crate::change::extract(&msg).unwrap().unwrap();
    s.manifest.files.iter().map(|f| f.path.clone()).collect()
}

/// Every change on top of the vault's genesis verifies for a device that pinned `admin`.
pub fn assert_verifies(v: &Vault, admin: &KeyStore) {
    let mut t = creator_trust(v.id(), admin);
    let h = head(v);
    let a = advance(v.store().unwrap(), &mut t, &h).unwrap();
    assert!(a.unverified.is_empty(), "{:?}", a.unverified);
    assert_eq!(a.new_head, Some(h));
}

fn ca_dir() -> std::path::PathBuf {
    std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../tests/fixtures/gitea/ca")
}

/// The Gitea fixture's CA (PEM), which signed the `localhost` certificate [`serve`] uses.
#[must_use]
pub fn ca_pem() -> String {
    std::fs::read_to_string(ca_dir().join("ca.pem")).unwrap()
}

/// Answers each connection's request with `reply(request)` (raw bytes; `None` stalls after
/// sending nothing more). Requests are reported on the channel.
pub fn serve(
    reply: impl Fn(&str) -> Vec<u8> + Send + 'static,
    stall_after: bool,
) -> (u16, Receiver<String>) {
    use rustls::pki_types::pem::PemObject;
    use rustls::pki_types::{CertificateDer, PrivateKeyDer};
    let certs: Vec<_> = CertificateDer::pem_file_iter(ca_dir().join("server.pem"))
        .unwrap()
        .map(|c| c.unwrap())
        .collect();
    let key = PrivateKeyDer::from_pem_file(ca_dir().join("server.key")).unwrap();
    let cfg = Arc::new(
        rustls::ServerConfig::builder_with_provider(Arc::new(
            rustls::crypto::ring::default_provider(),
        ))
        .with_safe_default_protocol_versions()
        .unwrap()
        .with_no_client_auth()
        .with_single_cert(certs, key)
        .unwrap(),
    );
    let l = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = l.local_addr().unwrap().port();
    let (tx, rx) = channel();
    std::thread::spawn(move || {
        for tcp in l.incoming() {
            let Ok(tcp) = tcp else { return };
            let mut s =
                rustls::StreamOwned::new(rustls::ServerConnection::new(cfg.clone()).unwrap(), tcp);
            let mut req = vec![];
            let mut b = [0u8; 1];
            while !req.ends_with(b"\r\n\r\n") {
                match s.read(&mut b) {
                    Ok(1) => req.push(b[0]),
                    _ => break,
                }
            }
            let req = String::from_utf8_lossy(&req).into_owned();
            // Drain the body: closing with unread bytes resets the connection on Windows,
            // before the client reads the reply.
            let body = req
                .lines()
                .filter_map(|l| l.split_once(':'))
                .find(|(k, _)| k.eq_ignore_ascii_case("content-length"))
                .and_then(|(_, v)| v.trim().parse::<u64>().ok())
                .unwrap_or(0);
            let _ = std::io::copy(&mut (&mut s).take(body), &mut std::io::sink());
            let out = reply(&req);
            let _ = tx.send(req);
            let _ = s.write_all(&out);
            let _ = s.flush();
            if stall_after {
                std::thread::sleep(Duration::from_secs(10));
            }
        }
    });
    (port, rx)
}
