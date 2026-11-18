//! Integration tests against the dockerised sshd fixtures (`scripts/it-up.sh`).
//! Skipped unless `HOPLINE_IT=1`.
use std::future::Future;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use hopline_core::model::{EntityId, KnownHostEntry};
use hopline_core::ssh::known_hosts::{fingerprint, KnownHosts};
use hopline_core::ssh::{
    Connection, Hop, HostKeyDecision, Prompter, PtyRequest, ResolvedAuth, ShellChannel, ShellEvent,
    Transport,
};
use hopline_core::CoreError;
use secrecy::SecretString;
use ssh_key::PublicKey;
use tokio::time::timeout;

const T: Duration = Duration::from_secs(10);
const CONNECT_TIMEOUT: Duration = Duration::from_secs(15);

/// Every wait in these tests is bounded.
async fn within<F: Future>(f: F) -> F::Output {
    timeout(T, f).await.expect("timed out after 10 s")
}

/// sshd drops pre-auth connections past `MaxStartups` (10); keep parallel tests below it.
static GATE: tokio::sync::Semaphore = tokio::sync::Semaphore::const_new(4);

/// `None` (skip) unless `HOPLINE_IT=1`; otherwise a slot to hold for the whole test.
async fn gate() -> Option<tokio::sync::SemaphorePermit<'static>> {
    if std::env::var("HOPLINE_IT").as_deref() != Ok("1") {
        eprintln!("skipping: set HOPLINE_IT=1 and run scripts/it-up.sh");
        return None;
    }
    Some(GATE.acquire().await.unwrap())
}

fn fixtures() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../tests/fixtures/sshd")
}

fn host_pub(service: &str) -> PublicKey {
    let p = fixtures().join(format!("hostkeys/{service}_ed25519.pub"));
    PublicKey::from_openssh(&std::fs::read_to_string(p).unwrap()).unwrap()
}

fn secret(s: &str) -> SecretString {
    SecretString::from(s.to_string())
}

fn client_key(name: &str) -> SecretString {
    secret(&std::fs::read_to_string(fixtures().join("keys").join(name)).unwrap())
}

/// Pins `key` for direct's address; never reads the developer's real known_hosts.
fn known(key: Option<PublicKey>) -> KnownHosts {
    let entries = key
        .map(|k| KnownHostEntry {
            id: EntityId::new(),
            slug: "direct".into(),
            host: "127.0.0.1".into(),
            port: 2201,
            key_type: k.algorithm().as_str().into(),
            public_key: k.to_openssh().unwrap(),
        })
        .into_iter()
        .collect();
    KnownHosts::new(entries, Some(PathBuf::from("/nonexistent/known_hosts"))).unwrap()
}

fn hop(auth: ResolvedAuth) -> Hop {
    Hop {
        label: "direct".into(),
        host: "127.0.0.1".into(),
        port: 2201,
        username: "test".into(),
        auth,
    }
}

struct Scripted {
    decision: HostKeyDecision,
    passphrase: Option<&'static str>,
    ki_answer: Option<&'static str>,
    calls: Mutex<Vec<String>>,
    /// Host-key prompt: wait this long before answering.
    delay: Duration,
    /// Host-key prompt: never answer; `dropped` is set when the prompt future is dropped.
    hang: bool,
    dropped: Arc<AtomicBool>,
}

struct SetOnDrop(Arc<AtomicBool>);
impl Drop for SetOnDrop {
    fn drop(&mut self) {
        self.0.store(true, Ordering::SeqCst);
    }
}

impl Scripted {
    fn new() -> Arc<Self> {
        Self::with(HostKeyDecision::Reject, None, None)
    }
    fn with(
        decision: HostKeyDecision,
        passphrase: Option<&'static str>,
        ki_answer: Option<&'static str>,
    ) -> Arc<Self> {
        Arc::new(Self {
            decision,
            passphrase,
            ki_answer,
            calls: Mutex::new(vec![]),
            delay: Duration::ZERO,
            hang: false,
            dropped: Arc::new(AtomicBool::new(false)),
        })
    }
    fn calls(&self) -> Vec<String> {
        self.calls.lock().unwrap().clone()
    }
}

#[async_trait::async_trait]
impl Prompter for Scripted {
    async fn host_key(
        &self,
        hop: &str,
        host: &str,
        port: u16,
        fingerprint: &str,
        randomart: &str,
    ) -> HostKeyDecision {
        assert!(randomart.contains("SHA256"));
        self.calls
            .lock()
            .unwrap()
            .push(format!("host_key {hop} {host}:{port} {fingerprint}"));
        let _guard = SetOnDrop(self.dropped.clone());
        if self.hang {
            std::future::pending::<()>().await;
        }
        tokio::time::sleep(self.delay).await;
        self.decision
    }
    async fn keyboard_interactive(
        &self,
        hop: &str,
        _name: &str,
        _instructions: &str,
        prompts: Vec<(String, bool)>,
    ) -> Option<Vec<SecretString>> {
        self.calls
            .lock()
            .unwrap()
            .push(format!("keyboard_interactive {hop} {}", prompts.len()));
        let a = self.ki_answer?;
        Some(prompts.iter().map(|_| secret(a)).collect())
    }
    async fn key_passphrase(&self, hop: &str) -> Option<SecretString> {
        self.calls
            .lock()
            .unwrap()
            .push(format!("key_passphrase {hop}"));
        self.passphrase.map(secret)
    }
}

async fn connect(auth: ResolvedAuth, p: Arc<Scripted>) -> hopline_core::Result<Connection> {
    let (c, save) = within(Connection::connect(
        hop(auth),
        &known(Some(host_pub("direct"))),
        p,
        Transport::Tcp,
    ))
    .await?;
    assert!(save.is_none());
    Ok(c)
}

async fn shell(c: &Connection) -> ShellChannel {
    within(c.open_shell(PtyRequest {
        cols: 80,
        rows: 24,
        term: "xterm-256color".into(),
        env: [("LANG".to_string(), "C.UTF-8".to_string())].into(),
    }))
    .await
    .unwrap()
}

/// Reads until some output line equals `line` exactly (the pty echo of the command never does).
async fn expect_line(sh: &mut ShellChannel, line: &str) {
    let mut out = String::new();
    let r = timeout(T, async {
        while let Some(ev) = sh.events.recv().await {
            if let ShellEvent::Data(b) = ev {
                out.push_str(&String::from_utf8_lossy(&b));
                if out.lines().any(|l| l.trim_end_matches('\r') == line) {
                    return true;
                }
            }
        }
        false
    })
    .await;
    assert_eq!(r, Ok(true), "no line {line:?} in output {out:?}");
}

async fn assert_echo(c: &Connection) {
    let mut sh = shell(c).await;
    within(sh.write(b"echo hi\n")).await.unwrap();
    expect_line(&mut sh, "hi").await;
}

#[tokio::test]
async fn password_auth_shell_echo() {
    let Some(_slot) = gate().await else {
        return;
    };
    let p = Scripted::new();
    let c = connect(ResolvedAuth::Password(secret("test")), p.clone())
        .await
        .unwrap();
    assert_echo(&c).await;
    assert!(p.calls().is_empty(), "{:?}", p.calls());
}

#[tokio::test]
async fn wrong_password_is_auth_failed() {
    let Some(_slot) = gate().await else {
        return;
    };
    let e = connect(ResolvedAuth::Password(secret("nope")), Scripted::new())
        .await
        .err()
        .unwrap();
    let CoreError::AuthFailed { hop, reason } = &e else {
        panic!("{e:?}")
    };
    assert_eq!(hop, "direct");
    assert!(reason.contains("password"), "{reason}");
    assert!(!e.to_string().contains("nope"));
}

#[tokio::test]
async fn key_auth() {
    let Some(_slot) = gate().await else {
        return;
    };
    let auth = ResolvedAuth::Key {
        private_key: client_key("id_ed25519"),
        passphrase: None,
    };
    let p = Scripted::new();
    let c = connect(auth, p.clone()).await.unwrap();
    assert_echo(&c).await;
    assert!(p.calls().is_empty(), "{:?}", p.calls());
}

#[tokio::test]
async fn encrypted_key_with_passphrase() {
    let Some(_slot) = gate().await else {
        return;
    };
    // Supplied up front: no prompt.
    let auth = ResolvedAuth::Key {
        private_key: client_key("id_ed25519_enc"),
        passphrase: Some(secret("hunter2")),
    };
    let p = Scripted::new();
    connect(auth, p.clone()).await.unwrap();
    assert!(p.calls().is_empty());

    // Missing: asked for.
    let auth = ResolvedAuth::Key {
        private_key: client_key("id_ed25519_enc"),
        passphrase: None,
    };
    let p = Scripted::with(HostKeyDecision::Reject, Some("hunter2"), None);
    let c = connect(auth, p.clone()).await.unwrap();
    assert_eq!(p.calls(), vec!["key_passphrase direct".to_string()]);
    assert_echo(&c).await;

    // Prompt declined.
    let auth = ResolvedAuth::Key {
        private_key: client_key("id_ed25519_enc"),
        passphrase: None,
    };
    let e = connect(auth, Scripted::new()).await.err().unwrap();
    assert!(matches!(e, CoreError::AuthFailed { .. }), "{e:?}");
}

#[tokio::test]
async fn keyboard_interactive_auth() {
    let Some(_slot) = gate().await else {
        return;
    };
    let p = Scripted::with(HostKeyDecision::Reject, None, Some("test"));
    let c = connect(ResolvedAuth::KeyboardInteractive, p.clone())
        .await
        .unwrap();
    let calls = p.calls();
    assert!(
        !calls.is_empty()
            && calls
                .iter()
                .all(|c| c.starts_with("keyboard_interactive direct")),
        "{calls:?}"
    );
    assert_echo(&c).await;

    let e = connect(ResolvedAuth::KeyboardInteractive, Scripted::new())
        .await
        .err()
        .unwrap();
    assert!(matches!(e, CoreError::AuthFailed { .. }), "{e:?}");
}

/// `ssh-agent` in the foreground on a private socket; killed on drop.
struct Agent {
    child: std::process::Child,
    sock: PathBuf,
    _dir: tempfile::TempDir,
}

impl Drop for Agent {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

fn spawn_agent() -> Agent {
    let dir = tempfile::tempdir().unwrap();
    let sock = dir.path().join("agent.sock");
    let child = std::process::Command::new("ssh-agent")
        .arg("-D")
        .arg("-a")
        .arg(&sock)
        .stdout(std::process::Stdio::null())
        .spawn()
        .unwrap();
    let agent = Agent {
        child,
        sock,
        _dir: dir,
    };
    for _ in 0..100 {
        if agent.sock.exists() {
            break;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    let st = std::process::Command::new("ssh-add")
        .arg(fixtures().join("keys/id_ed25519"))
        .env("SSH_AUTH_SOCK", &agent.sock)
        .stderr(std::process::Stdio::null())
        .status()
        .unwrap();
    assert!(st.success(), "ssh-add failed");
    agent
}

#[tokio::test]
async fn agent_auth() {
    let Some(_slot) = gate().await else {
        return;
    };
    let agent = spawn_agent();
    let p = Scripted::new();
    let (c, _) = within(Connection::connect_with(
        hop(ResolvedAuth::Agent),
        &known(Some(host_pub("direct"))),
        p.clone(),
        Transport::Tcp,
        Some(agent.sock.clone()),
        CONNECT_TIMEOUT,
    ))
    .await
    .unwrap();
    assert_echo(&c).await;
    assert!(p.calls().is_empty());

    let missing = agent.sock.with_file_name("missing.sock");
    let e = within(Connection::connect_with(
        hop(ResolvedAuth::Agent),
        &known(Some(host_pub("direct"))),
        p,
        Transport::Tcp,
        Some(missing),
        CONNECT_TIMEOUT,
    ))
    .await
    .err()
    .unwrap();
    assert!(matches!(e, CoreError::AuthFailed { .. }), "{e:?}");
}

#[tokio::test]
async fn unknown_host_prompts_then_returns_entry() {
    let Some(_slot) = gate().await else {
        return;
    };
    let direct = host_pub("direct");
    let want_call = format!("host_key direct 127.0.0.1:2201 {}", fingerprint(&direct));
    let pw = || hop(ResolvedAuth::Password(secret("test")));

    let p = Scripted::with(HostKeyDecision::AcceptAndSave, None, None);
    let (c, entry) = within(Connection::connect(
        pw(),
        &known(None),
        p.clone(),
        Transport::Tcp,
    ))
    .await
    .unwrap();
    assert_eq!(p.calls(), vec![want_call.clone()]);
    let entry = entry.expect("entry to persist");
    assert_eq!(entry.slug, "127-0-0-1-2201");
    assert_eq!((entry.host.as_str(), entry.port), ("127.0.0.1", 2201));
    assert_eq!(entry.key_type, "ssh-ed25519");
    let saved = PublicKey::from_openssh(&entry.public_key).unwrap();
    assert_eq!(saved.key_data(), direct.key_data());
    assert_echo(&c).await;

    let p = Scripted::with(HostKeyDecision::AcceptOnce, None, None);
    let (_c, entry) = within(Connection::connect(
        pw(),
        &known(None),
        p.clone(),
        Transport::Tcp,
    ))
    .await
    .unwrap();
    assert!(entry.is_none());
    assert_eq!(p.calls(), vec![want_call]);

    let e = within(Connection::connect(
        pw(),
        &known(None),
        Scripted::new(),
        Transport::Tcp,
    ))
    .await
    .err()
    .unwrap();
    assert!(matches!(e, CoreError::HostKeyRejected), "{e:?}");
}

#[tokio::test]
async fn mismatch_blocks_without_prompt() {
    let Some(_slot) = gate().await else {
        return;
    };
    let p = Scripted::with(HostKeyDecision::AcceptAndSave, None, None);
    let e = within(Connection::connect(
        hop(ResolvedAuth::Password(secret("test"))),
        &known(Some(host_pub("bastion1"))),
        p.clone(),
        Transport::Tcp,
    ))
    .await
    .err()
    .unwrap();
    match e {
        CoreError::HostKeyMismatch {
            hop,
            host,
            port,
            presented,
            expected,
        } => {
            assert_eq!(
                (hop.as_str(), host.as_str(), port),
                ("direct", "127.0.0.1", 2201)
            );
            assert_eq!(presented, fingerprint(&host_pub("direct")));
            assert_eq!(expected, vec![fingerprint(&host_pub("bastion1"))]);
        }
        e => panic!("{e:?}"),
    }
    assert!(p.calls().is_empty(), "{:?}", p.calls());
}

#[tokio::test]
async fn resize_reflected() {
    let Some(_slot) = gate().await else {
        return;
    };
    let c = connect(ResolvedAuth::Password(secret("test")), Scripted::new())
        .await
        .unwrap();
    let mut sh = shell(&c).await;
    within(sh.resize(100, 40)).await.unwrap();
    within(sh.write(b"stty size\n")).await.unwrap();
    expect_line(&mut sh, "40 100").await;
}

#[tokio::test]
async fn exit_status_reported() {
    let Some(_slot) = gate().await else {
        return;
    };
    let c = connect(ResolvedAuth::Password(secret("test")), Scripted::new())
        .await
        .unwrap();
    let mut sh = shell(&c).await;
    within(sh.write(b"echo bye; exit 3\n")).await.unwrap();
    let mut events = vec![];
    timeout(T, async {
        while let Some(ev) = sh.events.recv().await {
            events.push(ev);
        }
    })
    .await
    .expect("channel did not close");
    let tail: Vec<_> = events
        .iter()
        .filter(|e| !matches!(e, ShellEvent::Data(_)))
        .collect();
    assert!(
        matches!(
            tail.as_slice(),
            [ShellEvent::Exit(Some(3)), ShellEvent::Closed(_)]
        ),
        "{tail:?}"
    );
    let out: Vec<u8> = events
        .iter()
        .filter_map(|e| match e {
            ShellEvent::Data(b) => Some(b.to_vec()),
            _ => None,
        })
        .flatten()
        .collect();
    assert!(String::from_utf8_lossy(&out)
        .lines()
        .any(|l| l.trim_end_matches('\r') == "bye"));
}

#[tokio::test]
async fn slow_host_key_prompt_not_timed() {
    let Some(_slot) = gate().await else {
        return;
    };
    let mut p = Scripted::with(HostKeyDecision::AcceptOnce, None, None);
    Arc::get_mut(&mut p).unwrap().delay = Duration::from_secs(4);
    let r = within(Connection::connect_with(
        hop(ResolvedAuth::Password(secret("test"))),
        &known(None),
        p.clone(),
        Transport::Tcp,
        None,
        Duration::from_secs(2),
    ))
    .await;
    assert!(r.is_ok(), "{:?}", r.err());
    assert_eq!(p.calls().len(), 1);
}

#[tokio::test]
async fn cancelled_connect_drops_prompt() {
    let Some(_slot) = gate().await else {
        return;
    };
    let mut p = Scripted::with(HostKeyDecision::AcceptOnce, None, None);
    Arc::get_mut(&mut p).unwrap().hang = true;
    let prompter = p.clone();
    let task = tokio::spawn(async move {
        let _ = Connection::connect(
            hop(ResolvedAuth::Password(secret("test"))),
            &known(None),
            prompter,
            Transport::Tcp,
        )
        .await;
    });
    within(async {
        while p.calls().is_empty() {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await;
    assert!(!p.dropped.load(Ordering::SeqCst));
    task.abort();
    within(async {
        while !p.dropped.load(Ordering::SeqCst) {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await;
}
