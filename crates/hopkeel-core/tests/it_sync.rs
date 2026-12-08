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
use hopkeel_core::sync::transport::{
    account_of, account_of_login, dial_strict, Credential, HttpsCtx, RemoteUrl, TransportCtx,
};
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
/// Its `main` is protected with pushing off (setup.sh).
const GITEA_GUARDED: &str = "https://localhost:3443/priya/guarded.git";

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

/// Gitea's who-am-I names the token's account, over the fixture CA; a wrong token or no pin names none.
#[tokio::test(flavor = "multi_thread")]
async fn gitea_names_the_account_a_token_signs_in_as() {
    if !enabled() {
        return;
    }
    let got = blocking(|| {
        let ca = ca_pem();
        (
            account_of(GITEA, Some(&ca), &token("priya")).account(),
            account_of(GITEA, Some(&ca), &token("marco")).account(),
            account_of(GITEA, Some(&ca), &SecretString::from("not-a-token")).account(),
            account_of(GITEA, None, &token("priya")).account(),
        )
    })
    .await;
    assert_eq!(
        got,
        (Some("priya".into()), Some("marco".into()), None, None)
    );
}

/// What git's credential helper would give for Gitea (a user and a token as the password) names
/// the account too.
#[tokio::test(flavor = "multi_thread")]
async fn gitea_names_the_account_a_credential_helper_login_signs_in_as() {
    if !enabled() {
        return;
    }
    let got = blocking(|| account_of_login(GITEA, Some(&ca_pem()), "priya", &token("priya"))).await;
    assert_eq!(got.account().as_deref(), Some("priya"));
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
    use hopkeel_core::policy::{Device, Member, Role};
    use hopkeel_core::sync::conflict::{conflict_detail, Took};
    use hopkeel_core::sync::outbox;
    use hopkeel_core::sync::review::{self, FileChange};
    use hopkeel_core::sync::REFUSED_PREFIX as REFUSED;
    use hopkeel_core::sync::{
        checkout_trusted, clone_remote, creator_trust, discard_local, pending_conflicts,
        push_my_version, refused_preview, remove_refused, resolve, resolve_checked, sync, Resolved,
        SyncOutcome, SyncState,
    };
    use hopkeel_core::vault::Vault;
    use hopkeel_core::verify::{security_relevant, Reason, TeamView, TrustState};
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
        Host::new(label, format!("{}.example.com", label.to_lowercase()))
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

    /// Priya adds `d` as a member and pushes.
    pub fn add_member(priya: &mut Peer, d: &Dev) {
        priya
            .vault
            .put_members(&member_of(&d.ks, &priya.dev.ks))
            .unwrap();
        let o = priya.sync();
        assert_eq!(
            (o.state.clone(), o.pushed),
            (SyncState::UpToDate, 1),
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
        let o = checkout_trusted(&mut *c.store, &mut trust, true).unwrap();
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
            SyncState::PushFailed(hopkeel_core::sync::PushFailure::ahead()),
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

    /// A change holding a file too large for a vault is refused unread (`TooLarge`), in a team
    /// vault as anything else that can't verify; nothing past it applies and it can't be accepted.
    pub fn oversized_incoming_change_is_refused_unread(w: Where, rt: tokio::runtime::Handle) {
        let (mut priya, _marco) = team(&w, &rt);
        let before = outside_edit(&w, &rt);
        let big = vec![b'a'; hopkeel_core::store::MAX_FILE_BYTES + 1];
        let u = outside_files(&w, &rt, &[("snippets/big.toml", big)]);
        let head = priya.head();
        let o = priya.sync();
        let too_large = Reason::TooLarge {
            path: "snippets/big.toml".into(),
        };
        assert_eq!(o.state, SyncState::ChangesRefused { refused: 1 }, "{o:?}");
        assert_eq!(o.refused, vec![(u.clone(), too_large)]);
        assert!(o.unverified.is_empty(), "{o:?}");
        let diff = review::change_diff(priya.vault.store().unwrap(), &u).unwrap();
        assert_eq!(diff[0].file_diff, "file too large to show");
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
        assert!(!priya.root.join("snippets/big.toml").exists());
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
        let _ = head;
        let access = "[[grant]]\nperson = \"x\"\narea = \"prod/\"\nlevel = \"editor\"\n".to_owned();
        let head = marco.head();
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
        assert_eq!(priya.sync().pushed, 1);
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
        assert_eq!(priya.sync().pushed, 1);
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
        assert_eq!(priya.sync().pushed, 1);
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
        assert_eq!(priya.send().pushed, 2);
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
        let o = priya.sync();
        assert_eq!(o.pushed, 1, "{o:?}");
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
        assert_eq!(priya.sync().pushed, 1);
        let o = marco.sync();
        assert_eq!(
            (o.state.clone(), o.pushed),
            (SyncState::UpToDate, 2),
            "{o:?}"
        );
        assert!(!marco.vault.read_only());
        assert!(marco.has_host("After"));
        // Priya's trusted head was still before the re-add: Marco's stale edit is refused for one
        // round (verdicts are judged against each device's own trusted head), never taken off
        // the remote for it, then verifies.
        let tip = priya.remote_tip();
        let o = priya.sync();
        assert!(matches!(o.state, SyncState::ChangesRefused { .. }), "{o:?}");
        assert!(o
            .refused
            .iter()
            .any(|(_, r)| matches!(r, Reason::AccessChangedSince { .. })));
        assert_eq!(
            priya.remote_tip(),
            tip,
            "a member's change is never dropped"
        );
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
        let mut invites = vec![Invite::new(priya.vault.id(), &code, now).unwrap()];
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
        let o = checkout_trusted(&mut *c.store, &mut trust, true).unwrap();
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
        let before = priya.head();
        priya
            .vault
            .add_person(&req.bundle, Role::Member, &|_, _| {})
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
        assert_eq!(priya.sync().pushed, 1);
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
        assert!(priya
            .vault
            .set_role(marco.dev.ks.person(), Role::Admin)
            .is_err());
        // Once sent, it goes ahead.
        assert!(priya.send().pushed > 0);
        priya.vault.remove_member(marco.dev.ks.person()).unwrap();
    }

    // ---- R2 fix round 2 (re-review 1) ----

    /// One change that touches `.hopkeel/` and adds a new secret still waits: the security-change
    /// exemption covers same-value re-seals only.
    pub fn a_hopkeel_change_adding_a_secret_waits(w: Where, rt: tokio::runtime::Handle) {
        let (mut priya, marco) = team(&w, &rt);
        let to = to_me(&priya);
        let mut m = member_of(&marco.dev.ks, &priya.dev.ks);
        m.name = "Marco R".into();
        priya
            .vault
            .batch(
                |_| "member and a secret".into(),
                |v| {
                    v.put_secret(SecretString::from("pw"), &to)?;
                    v.put_members(&m)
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

    /// Minimal team vaults (owner, 2026-11-23): Marco (a member) revokes his own phone and the
    /// revoke writes its Credentials to rotate list in the same signed change; every peer takes
    /// it, and nobody else writes another. A member's change that revokes nothing leads to no list.
    pub fn a_members_own_device_revoke_writes_its_list(w: Where, rt: tokio::runtime::Handle) {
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
        let before = marco.head();
        marco
            .vault
            .remove_own_device(phone.ks.device(), &|_, _| {})
            .unwrap();
        assert_eq!(
            marco.vault.store().unwrap().parents(&marco.head()).unwrap(),
            vec![before],
            "the list rides in the revoke's own change"
        );
        let mine = marco.vault.rotation_lists(&marco.dev.ks).unwrap();
        assert_eq!(mine.len(), 1, "{mine:?}");
        assert_eq!(mine[0].device.as_deref(), Some("marco-phone"));
        assert_eq!(mine[0].person, marco.dev.ks.person());
        assert!(mine[0].items.iter().any(|i| i.item.secret == id));
        assert_eq!(marco.send().state, SyncState::UpToDate);
        let lists = |p: &Peer| {
            std::fs::read_dir(p.root.join(".hopkeel/rotate"))
                .map(|d| {
                    d.filter_map(Result::ok)
                        .filter(|e| e.path().is_file())
                        .count()
                })
                .unwrap_or(0)
        };
        // Every peer takes it as it is; no one writes another.
        for p in [&mut priya, &mut ana] {
            let o = p.send();
            assert!(o.refused.is_empty() && o.unverified.is_empty(), "{o:?}");
            assert_eq!(p.vault.rotation_lists(&p.dev.ks).unwrap().len(), 1);
            assert_eq!(lists(p), 1);
        }

        // Marco marks it changed; the mark travels and peers verify it.
        let removal = marco.vault.rotation_lists(&marco.dev.ks).unwrap()[0].removal;
        marco.vault.mark_rotated(removal, id).unwrap();
        assert_eq!(marco.send().state, SyncState::UpToDate);
        let o = priya.sync();
        assert!(o.refused.is_empty() && o.unverified.is_empty(), "{o:?}");
        assert!(priya
            .vault
            .rotation_lists(&priya.dev.ks)
            .unwrap()
            .is_empty());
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

    /// The first-secret confirm names who the secret is sealed for, as the team's verified
    /// policy names them: every member ("you" is left out), wherever the host sits.
    pub fn first_secret_confirm_names_from_teamview(w: Where, rt: tokio::runtime::Handle) {
        let (mut priya, mut marco) = team(&w, &rt);
        // Priya's trusted head catches up with the members change she pushed.
        let _ = priya.sync();
        let r = outbox::secret_readers(&marco.vault, &marco.trust, &*marco.dev.ks, None).unwrap();
        assert_eq!(r, vec![name_of(&priya)]);
        let r = outbox::secret_readers(&priya.vault, &priya.trust, &*priya.dev.ks, None).unwrap();
        assert_eq!(r, vec!["marco-laptop".to_owned()]);
        let ana = dev("ana-laptop");
        priya
            .vault
            .put_members(&member_of(&ana.ks, &priya.dev.ks))
            .unwrap();
        assert_eq!(priya.sync().pushed, 1);
        let _ = marco.sync();
        let mut r =
            outbox::secret_readers(&marco.vault, &marco.trust, &*marco.dev.ks, Some("prod/"))
                .unwrap();
        r.sort();
        assert_eq!(r, vec!["ana-laptop".to_owned(), name_of(&priya)]);
    }

    // ---- Minimal team vaults (owner 2026-11-23) ----

    fn staging_host(p: &mut Peer, label: &str) {
        let f = FolderPath::new(vec!["staging".into()]).unwrap();
        p.vault.put_host(&f, host(label)).unwrap();
    }

    /// A member's change anywhere in the vault applies on every other device with nothing to
    /// review: no folder rule decides it.
    pub fn member_change_applies_without_review(w: Where, rt: tokio::runtime::Handle) {
        let (mut priya, mut marco) = team(&w, &rt);
        staging_host(&mut marco, "Cache");
        marco.edit("Web", |h| h.port = Some(2222));
        let o = marco.sync();
        assert_eq!(
            (o.state.clone(), o.pushed),
            (SyncState::UpToDate, 2),
            "{o:?}"
        );
        let o = priya.sync();
        assert_eq!(o.state, SyncState::UpToDate, "{o:?}");
        assert!(o.unverified.is_empty(), "{o:?}");
        assert_eq!(o.applied.len(), 2);
        assert!(priya.has_host("Cache"));
        assert_eq!(priya.host("Web").port, Some(2222));
    }

    /// A change signed by a key that isn't a member's is refused by every member: never applied,
    /// never waiting for review, and said. The member online first takes it off the remote (a
    /// leased push of what the team trusts), so members' own changes keep flowing.
    pub fn non_member_change_is_refused_and_said(w: Where, rt: tokio::runtime::Handle) {
        let (mut priya, mut marco) = team(&w, &rt);
        let eve = dev("eve-laptop");
        let (vault, ep, ed) = (priya.vault.id(), eve.ks.person(), eve.ks.device());
        let forge = |w: &Where| {
            signed_outside(w, &rt, &eve.ks, ep, ed, vault, "hosts/prod/web.toml", |t| {
                t.replace("web.example.com", "evil.example.com")
            })
        };
        let u = forge(&w);
        let before = priya.head();
        let o = priya.sync();
        assert_eq!(o.state, SyncState::UpToDate, "{o:?}");
        assert_eq!(o.refused, vec![(u.clone(), Reason::UnknownDevice)]);
        assert!(o.unverified.is_empty(), "nothing waits for review: {o:?}");
        assert!(o.applied.is_empty());
        assert_eq!(priya.head(), before);
        assert_eq!(priya.host("Web").hostname, "web.example.com");
        assert_eq!(priya.remote_tip(), Some(before), "taken off the remote");

        // Again, while Marco has a change of his own: refused by him too, and his change goes out.
        let u2 = forge(&w);
        marco.edit("Db", |h| h.port = Some(2201));
        let o = marco.sync();
        assert_eq!(
            (o.state.clone(), o.pushed),
            (SyncState::UpToDate, 1),
            "{o:?}"
        );
        assert_eq!(o.refused, vec![(u2, Reason::UnknownDevice)]);
        assert_eq!(marco.host("Web").hostname, "web.example.com");
        assert_eq!(marco.remote_tip(), Some(marco.head()));
        let o = priya.sync();
        assert_eq!(o.state, SyncState::UpToDate, "{o:?}");
        assert!(o.refused.is_empty() && o.unverified.is_empty(), "{o:?}");
        assert_eq!(priya.host("Db").port, Some(2201));
        assert_eq!(priya.host("Web").hostname, "web.example.com");
        // Accepting it for the team is not possible either.
        assert!(review::endorse(
            &mut marco.vault,
            &mut marco.trust,
            &u,
            &*marco.dev.ks,
            &marco.conflicts
        )
        .is_err());
    }

    /// A team vault written by a test build with folder access opens read-only, saying why, on
    /// every device: widening it silently would leave members unable to open values never
    /// sealed to them.
    pub fn old_role_vault_opens_read_only_with_the_reason(w: Where, rt: tokio::runtime::Handle) {
        // A test build wrote access.toml (no build writes it now, and peers refuse anyone's
        // write of it): it sits in the history the vault's anchor lists.
        let d = dev("priya-laptop");
        let dir = TempDir::new().unwrap();
        let root = dir.path().join("vault");
        drop(Vault::create(&root, "team", Some(d.ks.clone())).unwrap());
        let m = dev("marco-laptop");
        let grant = format!(
            "[[grant]]\nperson = \"{}\"\narea = \"prod/\"\nlevel = \"viewer\"\n",
            m.ks.person()
        );
        std::fs::create_dir_all(root.join(".hopkeel")).unwrap();
        std::fs::write(root.join(".hopkeel/access.toml"), grant).unwrap();
        let mut s = GitStore::open(&root).unwrap();
        s.commit(&[PathBuf::from(".hopkeel/access.toml")], "old build", None)
            .unwrap();
        s.mark_team().unwrap();
        drop(s);
        let mut v = Vault::open(&root, Some(d.ks.clone())).unwrap();
        v.anchor_if_needed(&d.ks.recovery_recipient())
            .unwrap()
            .unwrap();
        assert!(v.folder_access(), "the admin's own device too");
        drop(v);
        let r = remote(&w, "priya", &rt);
        let mut s = GitStore::open(&root).unwrap();
        let old = if r.is_empty().unwrap() {
            None
        } else {
            r.fetch(&mut s).unwrap()
        };
        let head = s.head().unwrap().unwrap();
        assert_eq!(
            r.push(&s, &head, old.as_ref()).unwrap(),
            PushOutcome::Pushed
        );
        let (marco, _) = join(&w, "marco", m, &rt);
        assert!(marco.vault.read_only());
        assert!(marco.vault.folder_access());
        assert_eq!(
            hopkeel_core::vault::FOLDER_ACCESS_VAULT,
            "This vault was made with a test build of Hopkeel that had folder access, so it opens read-only."
        );
    }

    /// Making it standard (owner, 2026-12-05): an old build's vault with the admin-only rule on
    /// and a value sealed to the admin alone. The admin converts it (and restarts before the
    /// push), the changes go out, and the other member's device verifies them, follows the new
    /// head, opens the value and writes again, all without reopening.
    pub fn an_admin_makes_an_old_rule_vault_standard(w: Where, rt: tokio::runtime::Handle) {
        let (p, m) = (dev("priya-laptop"), dev("marco-laptop"));
        let dir = TempDir::new().unwrap();
        let root = dir.path().join("vault");
        drop(Vault::create(&root, "team", Some(p.ks.clone())).unwrap());
        std::fs::write(
            root.join(".hopkeel/rules.toml"),
            "admin_only_secrets = true\n",
        )
        .unwrap();
        let marco_file = format!(".hopkeel/members/{}.toml", m.ks.person());
        let body = member_of(&m.ks, &p.ks).to_toml().unwrap();
        std::fs::create_dir_all(root.join(".hopkeel/members")).unwrap();
        std::fs::write(root.join(&marco_file), body).unwrap();
        let secret = EntityId::new();
        let rel = format!("secrets/{secret}.age");
        let blob = hopkeel_core::crypto::secrets::seal(
            &secrecy::SecretSlice::from(b"db-password".to_vec()),
            &[p.ks.device_recipient(), p.ks.recovery_recipient()],
        )
        .unwrap();
        std::fs::create_dir_all(root.join("secrets")).unwrap();
        std::fs::write(root.join(&rel), blob).unwrap();
        let mut s = GitStore::open(&root).unwrap();
        let paths = [
            ".hopkeel/vault.toml",
            ".hopkeel/rules.toml",
            &marco_file,
            &rel,
        ];
        let paths: Vec<PathBuf> = paths.iter().map(PathBuf::from).collect();
        s.commit(&paths, "old build", None).unwrap();
        s.mark_team().unwrap();
        drop(s);
        let mut v = Vault::open(&root, Some(p.ks.clone())).unwrap();
        v.anchor_if_needed(&p.ks.recovery_recipient())
            .unwrap()
            .unwrap();
        drop(v);
        let r = remote(&w, "priya", &rt);
        let mut s = GitStore::open(&root).unwrap();
        let old = if r.is_empty().unwrap() {
            None
        } else {
            r.fetch(&mut s).unwrap()
        };
        let head = s.head().unwrap().unwrap();
        assert_eq!(
            r.push(&s, &head, old.as_ref()).unwrap(),
            PushOutcome::Pushed
        );
        drop(s);

        let (mut priya, _) = join(&w, "priya", p, &rt);
        let (mut marco, err) = join(&w, "marco", m, &rt);
        assert!(err.is_none(), "{err:?}");
        assert!(priya.vault.read_only() && marco.vault.read_only());
        assert!(marco.vault.get_secret(secret, &marco.dev.ks).is_err());

        priya.vault.make_standard(&|_, _| {}).unwrap();
        assert!(!priya.vault.read_only());
        // A restart before the push: the trusted head still has the rule, the tree doesn't.
        let ks = priya.dev.ks.clone();
        let trusted = priya.trust.trusted_head.clone();
        priya.vault = Vault::open_clone(&priya.root, Some(ks), trusted.as_ref())
            .unwrap()
            .0;
        assert!(!priya.vault.read_only() && !priya.vault.folder_access());
        let o = priya.sync();
        assert_eq!(
            (o.state.clone(), o.pushed),
            (SyncState::UpToDate, 2),
            "{o:?}"
        );
        assert_eq!(priya.remote_tip(), Some(priya.head()));

        let o = marco.sync();
        assert_eq!(o.state, SyncState::UpToDate, "{o:?}");
        assert!(o.refused.is_empty(), "{o:?}");
        assert_eq!(marco.trust.trusted_head, Some(priya.head()));
        assert!(!marco.vault.read_only() && !marco.vault.folder_access());
        assert_eq!(marco.vault.format_version(), "2.0");
        let got = marco.vault.get_secret(secret, &marco.dev.ks).unwrap();
        assert_eq!(secrecy::ExposeSecret::expose_secret(&got), "db-password");
        marco.vault.put_host(&prod(), host("After")).unwrap();
        let o = marco.sync();
        assert_eq!((o.state, o.pushed), (SyncState::UpToDate, 1));
    }

    // ---- Minimal team vaults, tiny round ----

    /// Review I6: Marco's edit L, and beside it an oversized change O merged in by an unsigned
    /// merge J. An admin's removal keeps L (it verifies) and takes off only O and J.
    pub fn a_removal_past_an_oversized_change_keeps_a_members_change_beside_it(
        w: Where,
        rt: tokio::runtime::Handle,
    ) {
        let (mut priya, mut marco) = team(&w, &rt);
        marco.edit("Db", |h| h.port = Some(2207));
        assert_eq!(marco.sync().pushed, 1);
        let d = TempDir::new().unwrap();
        let (s, root, l) = scratch_at_tip(&w, &rt, &d);
        let repo = git2::Repository::open(&root).unwrap();
        let lc = repo
            .find_commit(git2::Oid::from_str(&l.0).unwrap())
            .unwrap();
        let hc = lc.parent(0).unwrap();
        let blob = repo
            .blob(&vec![b'a'; hopkeel_core::store::MAX_FILE_BYTES + 1])
            .unwrap();
        let with_big = |base: &git2::Tree<'_>| {
            let mut b = repo.treebuilder(Some(base)).unwrap();
            b.insert("big.toml", blob, 0o100_644).unwrap();
            repo.find_tree(b.write().unwrap()).unwrap()
        };
        let sig = git2::Signature::now("web", "web@example.com").unwrap();
        let o = repo
            .commit(
                None,
                &sig,
                &sig,
                "big",
                &with_big(&hc.tree().unwrap()),
                &[&hc],
            )
            .unwrap();
        let oc = repo.find_commit(o).unwrap();
        let j = repo
            .commit(
                None,
                &sig,
                &sig,
                "merge",
                &with_big(&lc.tree().unwrap()),
                &[&lc, &oc],
            )
            .unwrap();
        let (o, j) = (ChangeId(o.to_string()), ChangeId(j.to_string()));
        push_raw(&w, &rt, &s, &j);
        let r = priya.sync();
        assert!(matches!(r.state, SyncState::ChangesRefused { .. }), "{r:?}");
        let (tip, items) = refused_preview(&priya.vault, &priya.trust)
            .unwrap()
            .unwrap();
        assert_eq!(tip, j);
        let ids: Vec<&ChangeId> = items.iter().map(|i| &i.id).collect();
        assert_eq!(ids.len(), 2, "{items:?}");
        assert!(ids.contains(&&o) && ids.contains(&&j), "{items:?}");
        let big = items.iter().find(|i| i.id == o).unwrap();
        assert!(matches!(big.reason, Reason::TooLarge { .. }));
        assert!(
            items.iter().all(|i| i.by.is_none()),
            "no member signed them"
        );
        let r = remove_refused(
            &mut priya.vault,
            &priya.remote,
            &mut priya.trust,
            &*priya.dev.ks,
            &priya.conflicts,
            &j,
        )
        .unwrap();
        assert!(r.refused_removed, "{r:?}");
        assert_eq!(priya.remote_tip(), Some(l.clone()), "L stays on the remote");
        assert!(kept_here(&priya, &j) && kept_on_remote(&mut priya, &j));
        assert_eq!(priya.host("Db").port, Some(2207));
        assert_eq!(
            marco.sync().state,
            SyncState::UpToDate,
            "nothing rewritten for Marco"
        );
    }

    /// Review N1: a change whose manifest names the wrong parent and that no member signed is
    /// unsigned, and taken off on its own; the same mismatch signed by a member waits.
    pub fn a_mismatch_no_member_signed_is_pushed_off_and_a_members_waits(
        w: Where,
        rt: tokio::runtime::Handle,
    ) {
        let (mut priya, marco) = team(&w, &rt);
        let vault = priya.vault.id();
        let eve = dev("eve-laptop");
        for (who, port) in [(&eve, 1), (&marco.dev, 2)] {
            let d = TempDir::new().unwrap();
            let (s, root, p) = scratch_at_tip(&w, &rt, &d);
            let repo = git2::Repository::open(&root).unwrap();
            // A signed change on P, then the same signed message on a child of P: its
            // manifest names P, its real parent is c1.
            signed_files_as(
                &root,
                vault,
                &marco.dev,
                &[(&format!("hosts/prod/a{port}.toml"), Some(host_bytes("A")))],
                "a",
            );
            let c1 = repo.head().unwrap().peel_to_commit().unwrap();
            let pc = repo
                .find_commit(git2::Oid::from_str(&p.0).unwrap())
                .unwrap();
            repo.set_head_detached(pc.id()).unwrap();
            repo.reset(pc.as_object(), git2::ResetType::Hard, None)
                .unwrap();
            signed_files_as(
                &root,
                vault,
                who,
                &[(&format!("hosts/prod/b{port}.toml"), Some(host_bytes("B")))],
                "b",
            );
            let c2 = repo.head().unwrap().peel_to_commit().unwrap();
            let sig = git2::Signature::now("t", "t@localhost").unwrap();
            let bad = repo
                .commit(
                    None,
                    &sig,
                    &sig,
                    c2.message_raw().unwrap(),
                    &c2.tree().unwrap(),
                    &[&c1],
                )
                .unwrap();
            let bad = ChangeId(bad.to_string());
            push_raw(&w, &rt, &s, &bad);
            let o = priya.sync();
            if port == 1 {
                assert!(o.refused_removed, "{o:?}");
                assert_eq!(o.state, SyncState::UpToDate, "{o:?}");
                assert_eq!(priya.remote_tip(), Some(priya.head()));
                assert!(kept_here(&priya, &bad));
            } else {
                assert!(!o.refused_removed, "{o:?}");
                assert!(o
                    .refused
                    .iter()
                    .any(|(c, r)| *c == bad && *r == Reason::ParentsMismatch));
                assert_eq!(priya.remote_tip(), Some(bad));
            }
        }
    }

    /// Review N2: a server that won't keep the replaced tip gets nothing: `main` stays, the round
    /// says why, and the tip is kept on this device.
    pub fn a_server_that_wont_keep_the_tip_gets_nothing(w: Where, rt: tokio::runtime::Handle) {
        let (mut priya, _marco) = team(&w, &rt);
        // A ref at `refs/hopkeel/refused` itself: no ref can be created under it. (The shared
        // Gitea repository may hold earlier tests' kept refs: they go first.)
        let mut s = GitStore::open(&priya.root).unwrap();
        for (name, _) in priya.remote.fetch_refs(&mut s, REFUSED).unwrap() {
            priya.remote.delete_ref(&name).unwrap();
        }
        let blocker = REFUSED.trim_end_matches('/');
        priya.remote.push_ref(&s, blocker, b"x").unwrap();
        let u = outside_edit(&w, &rt);
        let o = priya.sync();
        assert!(!o.refused_removed, "{o:?}");
        match &o.state {
            SyncState::PushFailed(m) => assert!(
                m.to_string().contains(
                    "the server didn't keep the changes this would replace, so nothing was sent"
                ),
                "{m}"
            ),
            s => panic!("{s:?}"),
        }
        assert_eq!(priya.remote_tip(), Some(u.clone()), "main didn't move");
        assert!(kept_here(&priya, &u));
        priya.remote.delete_ref(blocker).unwrap();
    }

    // ---- Minimal team vaults, review round ----

    /// The remote's main as `p`'s scratch clone reads it, and whether the remote holds the
    /// refused-changes ref for `tip`.
    fn kept_on_remote(p: &mut Peer, tip: &ChangeId) -> bool {
        let name = format!("{REFUSED}{}", tip.0);
        let mut s = GitStore::open(&p.root).unwrap();
        p.remote
            .fetch_refs(&mut s, REFUSED)
            .unwrap()
            .iter()
            .any(|(n, _)| *n == name)
    }

    fn kept_here(p: &Peer, tip: &ChangeId) -> bool {
        GitStore::open(&p.root)
            .unwrap()
            .get_ref(&format!("{REFUSED}{}", tip.0))
            .unwrap()
            .as_ref()
            == Some(tip)
    }

    /// A scratch clone of the remote, checked out at its main.
    fn scratch_at_tip(
        w: &Where,
        rt: &tokio::runtime::Handle,
        d: &TempDir,
    ) -> (GitStore, PathBuf, ChangeId) {
        let root = d.path().join("c");
        let mut s = git_store(remote(w, "priya", rt).clone_into(&root).unwrap());
        let tip = s.get_ref(INCOMING).unwrap().unwrap();
        s.fast_forward(&tip).unwrap();
        (s, root, tip)
    }

    fn push_raw(w: &Where, rt: &tokio::runtime::Handle, s: &GitStore, head: &ChangeId) {
        assert_eq!(
            remote(w, "priya", rt).push(s, head, None).unwrap(),
            PushOutcome::Pushed
        );
    }

    /// Review C1: a change a member signed that this build refuses (here: a file outside the
    /// vault's kinds, as a newer build might accept) and a member's change built on it are never
    /// taken off the remote: they wait and are said.
    pub fn a_change_a_member_signed_is_never_pushed_off(w: Where, rt: tokio::runtime::Handle) {
        let (mut priya, marco) = team(&w, &rt);
        let d = TempDir::new().unwrap();
        let (s, root, _) = scratch_at_tip(&w, &rt, &d);
        let vault = priya.vault.id();
        signed_files_as(
            &root,
            vault,
            &marco.dev,
            &[("notes/team.toml", Some(b"x = 1\n".to_vec()))],
            "notes",
        );
        signed_files_as(
            &root,
            vault,
            &marco.dev,
            &[("hosts/prod/cache.toml", Some(host_bytes("Cache")))],
            "cache",
        );
        let g = s.head().unwrap().unwrap();
        push_raw(&w, &rt, &s, &g);
        let o = priya.sync();
        assert!(
            matches!(o.state, SyncState::ChangesRefused { refused: 2 }),
            "{o:?}"
        );
        assert!(!o.refused_removed);
        assert!(o
            .refused
            .iter()
            .any(|(_, r)| matches!(r, Reason::OutsideGrants { .. })));
        assert!(o.refused.iter().any(|(_, r)| *r == Reason::UntrustedParent));
        assert_eq!(priya.remote_tip(), Some(g.clone()), "kept on the remote");
        assert!(!kept_here(&priya, &g));
        // Again: still waiting, still not taken off.
        let o = priya.sync();
        assert!(matches!(o.state, SyncState::ChangesRefused { .. }), "{o:?}");
        assert_eq!(priya.remote_tip(), Some(g));
    }

    fn host_bytes(label: &str) -> Vec<u8> {
        toml::to_string(&host(label)).unwrap().into_bytes()
    }

    /// Review C1: what a push takes off the remote is kept under `refs/hopkeel/refused/<tip>`,
    /// there and on the device that pushed.
    pub fn a_pushed_off_tip_is_kept_under_a_ref(w: Where, rt: tokio::runtime::Handle) {
        let (mut priya, _marco) = team(&w, &rt);
        let u = outside_edit(&w, &rt);
        let o = priya.sync();
        assert!(o.refused_removed, "{o:?}");
        assert_eq!(o.refused, vec![(u.clone(), Reason::NoManifest)]);
        assert!(kept_here(&priya, &u));
        assert!(kept_on_remote(&mut priya, &u));
    }

    /// Review I3: a trusted change beside the refused ones (Priya's members change on one line,
    /// Marco's edit on another, joined by an unsigned merge) stops any push-off.
    pub fn a_trusted_change_beside_refused_ones_is_never_pushed_off(
        w: Where,
        rt: tokio::runtime::Handle,
    ) {
        let (mut priya, marco) = team(&w, &rt);
        let base = priya.head();
        let ana = dev("ana-laptop");
        priya
            .vault
            .put_members(&member_of(&ana.ks, &priya.dev.ks))
            .unwrap();
        assert_eq!(priya.sync().pushed, 1);
        let p = priya.head();
        let d = TempDir::new().unwrap();
        let (mut s, root, tip) = scratch_at_tip(&w, &rt, &d);
        assert_eq!(tip, p);
        s.reset_to(&base).unwrap();
        signed_files_as(
            &root,
            priya.vault.id(),
            &marco.dev,
            &[("hosts/prod/side.toml", Some(host_bytes("Side")))],
            "side",
        );
        let c = s.head().unwrap().unwrap();
        s.reset_to(&p).unwrap();
        let j = s
            .commit_merge(&c, &BTreeMap::new(), "Merge side", None)
            .unwrap();
        push_raw(&w, &rt, &s, &j);
        let o = priya.sync();
        assert!(!o.refused_removed, "{o:?}");
        assert!(matches!(o.state, SyncState::ChangesRefused { .. }), "{o:?}");
        assert_eq!(priya.remote_tip(), Some(j));
    }

    /// Review I3: a removed device never takes anything off the remote.
    pub fn a_removed_device_never_pushes_off(w: Where, rt: tokio::runtime::Handle) {
        let (mut priya, mut marco) = team(&w, &rt);
        priya
            .vault
            .remove_person(marco.dev.ks.person(), &|_, _| {})
            .unwrap();
        assert!(priya.sync().pushed > 0);
        let _ = marco.sync();
        assert!(marco.vault.read_only());
        let u = outside_edit(&w, &rt);
        let o = marco.sync();
        assert!(!o.refused_removed, "{o:?}");
        assert_eq!(marco.remote_tip(), Some(u));
    }

    /// Review I3: another device moves main between this push-off's check and its send: nothing
    /// is overwritten.
    pub fn a_push_off_with_a_lost_lease_overwrites_nothing(w: Where, rt: tokio::runtime::Handle) {
        let (mut priya, _marco) = team(&w, &rt);
        let _u = outside_edit(&w, &rt);
        let won = Arc::new(std::sync::Mutex::new(None));
        let (w2, rt2, won2) = (w.clone(), rt.clone(), won.clone());
        priya.remote = remote(&w, "priya", &rt).before_push(move || {
            if won2.lock().unwrap().is_none() {
                *won2.lock().unwrap() = Some(outside(&w2, &rt2, "hosts/prod/db.toml", |t| {
                    let mut t = t.unwrap();
                    t.extend_from_slice(b"\n");
                    t
                }));
            }
        });
        let o = priya.sync();
        assert!(!o.refused_removed, "{o:?}");
        assert!(matches!(o.state, SyncState::PushFailed(_)), "{o:?}");
        let theirs = won.lock().unwrap().clone();
        assert!(theirs.is_some());
        assert_eq!(priya.remote_tip(), theirs, "the other push survives");
    }

    /// Review I3: a refused change and a member's child built on it both go; only the parent is
    /// refused for itself, the child waits on it.
    pub fn a_refused_change_and_its_child_go_together(w: Where, rt: tokio::runtime::Handle) {
        let (mut priya, marco) = team(&w, &rt);
        let u = outside_edit(&w, &rt);
        let d = TempDir::new().unwrap();
        let (s, root, tip) = scratch_at_tip(&w, &rt, &d);
        assert_eq!(tip, u);
        signed_files_as(
            &root,
            priya.vault.id(),
            &marco.dev,
            &[("hosts/prod/child.toml", Some(host_bytes("Child")))],
            "child",
        );
        let c = s.head().unwrap().unwrap();
        push_raw(&w, &rt, &s, &c);
        let o = priya.sync();
        assert!(o.refused_removed, "{o:?}");
        assert_eq!(
            o.refused,
            vec![
                (u, Reason::NoManifest),
                (c.clone(), Reason::UntrustedParent)
            ]
        );
        assert!(kept_here(&priya, &c));
        assert_eq!(priya.remote_tip(), Some(priya.head()));
    }

    /// Review I5: a revoked device with push access backdates a change onto a parent from before
    /// its removal and joins it with an unsigned merge. Nothing is taken off by itself (the
    /// change was signed by someone who was a member); the vault waits until an admin removes
    /// them, keeping the tip, and then moves on. A member can't; a lease the remote lost
    /// overwrites nothing.
    pub fn a_revoked_keys_backdated_change_waits_until_an_admin_removes_it(
        w: Where,
        rt: tokio::runtime::Handle,
    ) {
        let (mut priya, marco) = team(&w, &rt);
        let ana = dev("ana-laptop");
        priya
            .vault
            .put_members(&member_of(&ana.ks, &priya.dev.ks))
            .unwrap();
        assert_eq!(priya.sync().pushed, 1);
        let (mut ana_p, err) = join(&w, "marco", ana, &rt);
        assert!(err.is_none(), "{err:?}");
        let before = priya.head();
        priya
            .vault
            .remove_person(marco.dev.ks.person(), &|_, _| {})
            .unwrap();
        assert!(priya.sync().pushed > 0);
        let _ = priya.sync();
        let _ = ana_p.sync();
        let d = TempDir::new().unwrap();
        let (mut s, root, tip) = scratch_at_tip(&w, &rt, &d);
        s.reset_to(&before).unwrap();
        signed_files_as(
            &root,
            priya.vault.id(),
            &marco.dev,
            &[("hosts/prod/web.toml", Some(host_bytes("Evil")))],
            "web",
        );
        let e = s.head().unwrap().unwrap();
        s.reset_to(&tip).unwrap();
        let j = s.commit_merge(&e, &BTreeMap::new(), "Merge", None).unwrap();
        push_raw(&w, &rt, &s, &j);
        for _ in 0..2 {
            let o = priya.sync();
            assert!(!o.refused_removed, "{o:?}");
            assert!(matches!(o.state, SyncState::ChangesRefused { .. }), "{o:?}");
            assert!(o
                .refused
                .iter()
                .any(|(c, r)| *c == e && matches!(r, Reason::AccessChangedSince { .. })));
            assert_eq!(priya.remote_tip(), Some(j.clone()));
        }
        // What the admin is shown: the tip leased on, who signed each change, or no member.
        let (shown_tip, items) = refused_preview(&priya.vault, &priya.trust)
            .unwrap()
            .unwrap();
        assert_eq!(shown_tip, j);
        let by = |c: &ChangeId| items.iter().find(|i| i.id == *c).map(|i| i.by.clone());
        assert_eq!(by(&e), Some(Some(name_of(&marco))));
        assert_eq!(by(&j), Some(None), "no member signed the merge");
        // Ana, a member, can't remove them.
        let e2 = remove_refused(
            &mut ana_p.vault,
            &ana_p.remote,
            &mut ana_p.trust,
            &*ana_p.dev.ks,
            &ana_p.conflicts,
            &j,
        )
        .unwrap_err();
        assert_eq!(e2.kind(), "Forbidden", "{e2:?}");
        // A stale tip is refused before anything is sent.
        let stale = remove_refused(
            &mut priya.vault,
            &priya.remote,
            &mut priya.trust,
            &*priya.dev.ks,
            &priya.conflicts,
            &before,
        )
        .unwrap_err();
        assert_eq!(stale.kind(), "Conflict", "{stale:?}");
        assert_eq!(priya.remote_tip(), Some(j.clone()));
        // The admin removes them: the tip is kept, and the vault moves on.
        let o = remove_refused(
            &mut priya.vault,
            &priya.remote,
            &mut priya.trust,
            &*priya.dev.ks,
            &priya.conflicts,
            &j,
        )
        .unwrap();
        assert!(o.refused_removed, "{o:?}");
        assert!(kept_here(&priya, &j));
        assert!(kept_on_remote(&mut priya, &j));
        assert_eq!(priya.remote_tip(), Some(priya.head()));
        priya.edit("Db", |h| h.port = Some(2299));
        let o = priya.sync();
        assert_eq!(
            (o.state.clone(), o.pushed),
            (SyncState::UpToDate, 1),
            "{o:?}"
        );
        let o = ana_p.sync();
        assert_eq!(o.state, SyncState::UpToDate, "{o:?}");
        assert_eq!(ana_p.host("Db").port, Some(2299));
    }

    /// Review I5: a file too large for a vault (no key needed) waits until an admin removes it.
    pub fn an_oversized_change_waits_until_an_admin_removes_it(
        w: Where,
        rt: tokio::runtime::Handle,
    ) {
        let (mut priya, _marco) = team(&w, &rt);
        let big = vec![b'a'; hopkeel_core::store::MAX_FILE_BYTES + 1];
        let u = outside_files(&w, &rt, &[("snippets/big.toml", big)]);
        let o = priya.sync();
        assert!(
            matches!(o.state, SyncState::ChangesRefused { refused: 1 }),
            "{o:?}"
        );
        assert_eq!(priya.remote_tip(), Some(u.clone()));
        // A lost lease overwrites nothing.
        let (w2, rt2) = (w.clone(), rt.clone());
        let moved = Arc::new(std::sync::Mutex::new(None));
        let m2 = moved.clone();
        let racing = remote(&w, "priya", &rt).before_push(move || {
            if m2.lock().unwrap().is_none() {
                *m2.lock().unwrap() = Some(outside(&w2, &rt2, "snippets/more.toml", |_| {
                    b"x = 1\n".to_vec()
                }));
            }
        });
        let r = remove_refused(
            &mut priya.vault,
            &racing,
            &mut priya.trust,
            &*priya.dev.ks,
            &priya.conflicts,
            &u,
        )
        .unwrap();
        assert!(
            !r.refused_removed && matches!(r.state, SyncState::PushFailed(_)),
            "{r:?}"
        );
        let now = moved.lock().unwrap().clone().unwrap();
        assert_eq!(
            priya.remote_tip(),
            Some(now.clone()),
            "the other push survives"
        );
        let o = remove_refused(
            &mut priya.vault,
            &priya.remote,
            &mut priya.trust,
            &*priya.dev.ks,
            &priya.conflicts,
            &now,
        )
        .unwrap();
        assert!(o.refused_removed, "{o:?}");
        assert!(kept_here(&priya, &now));
        assert_eq!(priya.remote_tip(), Some(priya.head()));
        assert_eq!(priya.sync().state, SyncState::UpToDate);
    }

    /// Review I3: Marco's edit comes in after Priya removed him on this device: her removal can't
    /// go out as it is (peers would judge his edit under it), and the words say so.
    pub fn a_removal_racing_a_members_push_is_refused_and_said(
        w: Where,
        rt: tokio::runtime::Handle,
    ) {
        let (mut priya, mut marco) = team(&w, &rt);
        marco.edit("Db", |h| h.port = Some(2201));
        assert_eq!(marco.sync().pushed, 1);
        priya
            .vault
            .remove_person(marco.dev.ks.person(), &|_, _| {})
            .unwrap();
        let o = priya.sync();
        match &o.state {
            SyncState::LocalChangesRefused { reason, .. } => {
                assert!(
                    reason.contains("came in meanwhile") && reason.contains("Discard"),
                    "{reason}"
                );
            }
            other => panic!("{other:?}"),
        }
        assert_eq!(o.pushed, 0);
    }

    /// Review I2: no summary of an applied change holds a secret value or its ciphertext; a
    /// refused change is never summarised.
    pub fn summaries_never_hold_secrets_and_never_a_refused_change(
        w: Where,
        rt: tokio::runtime::Handle,
    ) {
        let (mut priya, mut marco) = team(&w, &rt);
        let from = marco.head();
        let to = [priya.dev.ks.device_recipient()];
        priya
            .vault
            .batch(
                |_| "add Vault".to_string(),
                |v| {
                    let (s, _) = v.put_secret(SecretString::from("hunter2-pw"), &to)?;
                    let mut h = host("Vault");
                    h.env.insert(
                        "PW".into(),
                        hopkeel_core::model::EnvValue::Sealed { sealed: s },
                    );
                    v.put_host(&prod(), h)
                },
            )
            .unwrap();
        assert!(priya.send().pushed > 0);
        let o = marco.sync();
        assert!(!o.applied.is_empty(), "{o:?}");
        let st = marco.vault.store().unwrap();
        let head = marco.head();
        let groups = summarise(st, &marco.trust, Some(&from), &head).unwrap();
        assert!(!groups.is_empty());
        let text = format!("{groups:?}");
        assert!(
            !text.contains("hunter2-pw") && !text.contains("age-encryption"),
            "{text}"
        );
        // A refused change is never summarised.
        let before = marco.head();
        let u = outside_edit(&w, &rt);
        let o = marco.sync();
        assert!(o.refused.iter().any(|(c, _)| *c == u), "{o:?}");
        let st = marco.vault.store().unwrap();
        let groups = summarise(st, &marco.trust, Some(&before), &marco.head()).unwrap();
        assert!(groups.iter().all(|g| g.change != u), "{groups:?}");
    }

    /// Review I2: Priya removes Ana (re-sealing without her) while Marco's new phone re-seals the
    /// same value (with Ana still a reader on his side): after Priya's merge and push, Ana opens
    /// no version of it, and Marco's phone does.
    pub fn a_merged_reseal_never_keeps_a_removed_reader(w: Where, rt: tokio::runtime::Handle) {
        let (mut priya, mut marco) = team(&w, &rt);
        let ana = dev("ana-laptop");
        priya
            .vault
            .put_members(&member_of(&ana.ks, &priya.dev.ks))
            .unwrap();
        let to = [priya.dev.ks.device_recipient()];
        let (s, _) = priya
            .vault
            .put_secret(SecretString::from("pw"), &to)
            .unwrap();
        priya.edit("Db", |h| {
            h.env.insert(
                "PW".into(),
                hopkeel_core::model::EnvValue::Sealed { sealed: s },
            );
        });
        assert!(priya.send().pushed > 0);
        let _ = priya.sync();
        let _ = marco.sync();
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
        priya
            .vault
            .remove_person(ana.ks.person(), &|_, _| {})
            .unwrap();
        let o = priya.send();
        assert_eq!(o.state, SyncState::UpToDate, "{o:?}");
        let rel = format!("secrets/{s}.age");
        let opens = |p: &Peer, who: &age::x25519::Identity| {
            std::fs::read(p.root.join(&rel))
                .is_ok_and(|b| hopkeel_core::crypto::secrets::open(&b, who).is_ok())
        };
        assert!(!opens(&priya, ana.ks.device_identity()), "removed");
        assert!(
            opens(&priya, phone.ks.device_identity()),
            "the phone reads it"
        );
        let _ = marco.sync();
        assert!(!opens(&marco, ana.ks.device_identity()));
    }

    /// Review I2: a members file that adds a device without re-sealing needs the automatic
    /// re-seal; one that fails stays pending (a ref) and the next round, with nothing new to
    /// apply, makes it.
    pub fn a_failed_auto_reseal_stays_pending_and_is_retried(w: Where, rt: tokio::runtime::Handle) {
        let (mut priya, mut marco) = team(&w, &rt);
        let to = [priya.dev.ks.device_recipient()];
        let (s, _) = priya
            .vault
            .put_secret(SecretString::from("pw"), &to)
            .unwrap();
        priya.edit("Db", |h| {
            h.env.insert(
                "PW".into(),
                hopkeel_core::model::EnvValue::Sealed { sealed: s },
            );
        });
        assert!(priya.send().pushed > 0);
        let _ = marco.sync();
        // Marco's phone, added by hand without any re-seal.
        let phone = dev("marco-phone");
        let mut m = marco
            .vault
            .policy()
            .member(marco.dev.ks.person())
            .unwrap()
            .clone();
        m.devices
            .push(member_of(&phone.ks, &marco.dev.ks).devices.remove(0));
        let rel = format!(".hopkeel/members/{}.toml", m.slug);
        signed_files(
            &marco,
            &[(&rel, Some(m.to_toml().unwrap().into_bytes()))],
            "phone",
        );
        let st = GitStore::open(&marco.root).unwrap();
        let h = st.head().unwrap().unwrap();
        assert_eq!(
            marco.remote.push(&st, &h, None).unwrap(),
            PushOutcome::Pushed
        );
        let rel_s = format!("secrets/{s}.age");
        let opens = |p: &Peer| {
            std::fs::read(p.root.join(&rel_s)).is_ok_and(|b| {
                hopkeel_core::crypto::secrets::open(&b, phone.ks.device_identity()).is_ok()
            })
        };
        priya.vault.fail_next_auto_reseal();
        let _ = priya.sync();
        assert!(!opens(&priya), "the re-seal failed");
        assert!(
            GitStore::open(&priya.root)
                .unwrap()
                .get_ref(hopkeel_core::sync::engine::RESEAL_PENDING)
                .unwrap()
                .is_some(),
            "kept pending"
        );
        let _ = priya.sync();
        assert!(opens(&priya), "retried");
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
    a_resolve_that_changes_nothing_is_not_refused_by_the_write_check,
    a_resolve_that_changes_nothing_is_not_refused_by_the_write_check_on_gitea
);
scenario!(
    offline_edits_queue_and_push_later,
    offline_edits_queue_and_push_later_on_gitea
);
scenario!(
    oversized_incoming_change_is_refused_unread,
    oversized_incoming_change_is_refused_unread_on_gitea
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
    a_members_own_device_revoke_writes_its_list,
    a_members_own_device_revoke_writes_its_list_on_gitea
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
    a_hopkeel_change_adding_a_secret_waits,
    a_hopkeel_change_adding_a_secret_waits_on_gitea
);
scenario!(
    member_change_applies_without_review,
    member_change_applies_without_review_on_gitea
);
scenario!(
    non_member_change_is_refused_and_said,
    non_member_change_is_refused_and_said_on_gitea
);
scenario!(
    old_role_vault_opens_read_only_with_the_reason,
    old_role_vault_opens_read_only_with_the_reason_on_gitea
);
scenario!(
    an_admin_makes_an_old_rule_vault_standard,
    an_admin_makes_an_old_rule_vault_standard_on_gitea
);
scenario!(
    a_change_a_member_signed_is_never_pushed_off,
    a_change_a_member_signed_is_never_pushed_off_on_gitea
);
scenario!(
    a_pushed_off_tip_is_kept_under_a_ref,
    a_pushed_off_tip_is_kept_under_a_ref_on_gitea
);
scenario!(
    a_trusted_change_beside_refused_ones_is_never_pushed_off,
    a_trusted_change_beside_refused_ones_is_never_pushed_off_on_gitea
);
scenario!(
    a_removed_device_never_pushes_off,
    a_removed_device_never_pushes_off_on_gitea
);
scenario!(
    a_push_off_with_a_lost_lease_overwrites_nothing,
    a_push_off_with_a_lost_lease_overwrites_nothing_on_gitea
);
scenario!(
    a_refused_change_and_its_child_go_together,
    a_refused_change_and_its_child_go_together_on_gitea
);
scenario!(
    a_revoked_keys_backdated_change_waits_until_an_admin_removes_it,
    a_revoked_keys_backdated_change_waits_until_an_admin_removes_it_on_gitea
);
scenario!(
    an_oversized_change_waits_until_an_admin_removes_it,
    an_oversized_change_waits_until_an_admin_removes_it_on_gitea
);
scenario!(
    a_removal_racing_a_members_push_is_refused_and_said,
    a_removal_racing_a_members_push_is_refused_and_said_on_gitea
);
scenario!(
    summaries_never_hold_secrets_and_never_a_refused_change,
    summaries_never_hold_secrets_and_never_a_refused_change_on_gitea
);
scenario!(
    a_failed_auto_reseal_stays_pending_and_is_retried,
    a_failed_auto_reseal_stays_pending_and_is_retried_on_gitea
);
scenario!(
    a_merged_reseal_never_keeps_a_removed_reader,
    a_merged_reseal_never_keeps_a_removed_reader_on_gitea
);
scenario!(
    a_removal_past_an_oversized_change_keeps_a_members_change_beside_it,
    a_removal_past_an_oversized_change_keeps_a_members_change_beside_it_on_gitea
);
scenario!(
    a_mismatch_no_member_signed_is_pushed_off_and_a_members_waits,
    a_mismatch_no_member_signed_is_pushed_off_and_a_members_waits_on_gitea
);
scenario!(
    a_server_that_wont_keep_the_tip_gets_nothing,
    a_server_that_wont_keep_the_tip_gets_nothing_on_gitea
);

/// A push the server refuses says why, in the server's own words (its `remote:` lines), not only
/// libgit2's "pre-receive hook declined".
#[tokio::test(flavor = "multi_thread")]
async fn a_refused_push_carries_the_servers_reason() {
    if !enabled() {
        return;
    }
    let (tok, ca) = (token("priya"), ca_pem());
    blocking(move || {
        let tmp = tempfile::tempdir().unwrap();
        let mut s = GitStore::init(tmp.path()).unwrap();
        let head = write_commit(&mut s, tmp.path(), "a", b"x");
        let r = https(GITEA_GUARDED, "priya", tok, Some(ca));
        let out = r.push(&s, &head, None).unwrap();
        let PushOutcome::Rejected(f) = out else {
            panic!("expected a refusal, got {out:?}")
        };
        assert_eq!(f.kind, hopkeel_core::sync::FailKind::Protected, "{f:?}");
        assert_eq!(f.reason, "pre-receive hook declined", "{f:?}");
        let m = f.to_string();
        assert!(m.contains("the server said"), "{m}");
        assert!(!m.contains('\u{1b}') && !m.contains("it-password"), "{m}");
    })
    .await;
}

/// Each refusal Gitea sends is recognised from its own words: an account that may only read, and a
/// branch whose history may not be replaced.
#[tokio::test(flavor = "multi_thread")]
async fn refusals_are_recognised_from_giteas_own_words() {
    if !enabled() {
        return;
    }
    let (pt, mt, ca) = (token("priya"), token("marco"), ca_pem());
    blocking(move || {
        use hopkeel_core::sync::FailKind;
        let refused = |out: PushOutcome| match out {
            PushOutcome::Rejected(f) => f,
            o => panic!("expected a refusal, got {o:?}"),
        };
        let tmp = tempfile::tempdir().unwrap();
        let mut s = GitStore::init(tmp.path()).unwrap();
        let head = write_commit(&mut s, tmp.path(), "a", b"x");
        let ro = https(
            "https://localhost:3443/priya/ro.git",
            "marco",
            mt,
            Some(ca.clone()),
        );
        let f = refused(ro.push(&s, &head, None).unwrap());
        assert_eq!(f.kind, FailKind::NoWrite, "{f:?}");
        let nf = https(
            "https://localhost:3443/priya/noforce.git",
            "priya",
            pt,
            Some(ca),
        );
        assert_eq!(nf.push(&s, &head, None).unwrap(), PushOutcome::Pushed);
        let tmp2 = tempfile::tempdir().unwrap();
        let mut s2 = GitStore::init(tmp2.path()).unwrap();
        let other = write_commit(&mut s2, tmp2.path(), "b", b"y");
        let f = refused(nf.push(&s2, &other, Some(&head)).unwrap());
        assert_eq!(f.kind, FailKind::ForcePush, "{f:?}");
        assert_eq!(
            f.said.as_deref(),
            Some("Branch main is protected from force push"),
            "{f:?}"
        );
    })
    .await;
}
