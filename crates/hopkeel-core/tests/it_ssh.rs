//! Integration tests against the dockerised sshd fixtures (`scripts/it-up.sh`).
//! Skipped unless `HOPKEEL_IT=1`.
// Marks the whole file as test code, so clippy.toml's allow-unwrap/expect-in-tests covers the helpers too.
#![cfg(test)]
use std::future::Future;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use hopkeel_core::crypto::KeyStore;
use hopkeel_core::model::{
    AuthMethod, EntityId, FolderPath, FolderSettings, Host, Identity, KnownHostEntry, Proxy,
    ProxyKind, SshKey, TunnelKind,
};
use hopkeel_core::net::proxy::ResolvedProxy;
use hopkeel_core::ssh::chain::build_hops;
use hopkeel_core::ssh::known_hosts::{fingerprint, KnownHosts, PinSource};
use hopkeel_core::ssh::TotpFill;
use hopkeel_core::ssh::{
    ChainProgress, CodeFill, ConnLog, Connection, ConnectionPool, Hop, HopState, HostKeyDecision,
    KiQuestion, LogLevel, LogLine, Prompter, PtyRequest, ResolvedAuth, ShellChannel, ShellEvent,
    Transport,
};
use hopkeel_core::totp::{code_at, TotpParams, TotpSecret};
use hopkeel_core::tunnel::{self, TunnelEvent, TunnelSpec};
use hopkeel_core::vault::Vault;
use hopkeel_core::CoreError;
use secrecy::{ExposeSecret, SecretString};
use ssh_key::PublicKey;
use tokio::sync::{mpsc, RwLock, RwLockReadGuard, RwLockWriteGuard, SemaphorePermit};
use tokio::time::timeout;

const T: Duration = Duration::from_secs(10);
const CONNECT_TIMEOUT: Duration = Duration::from_secs(15);

/// Every wait in these tests is bounded.
async fn within<F: Future>(f: F) -> F::Output {
    timeout(T, f).await.expect("timed out after 10 s")
}

/// sshd drops pre-auth connections past `MaxStartups` (default 10, raised in the fixture); the gate still bounds load.
static GATE: tokio::sync::Semaphore = tokio::sync::Semaphore::const_new(4);

/// Routed tests share bastion1..target; tests that restart a container or count log lines
/// there take it exclusively. Always taken before `GATE`, never while holding a slot.
static ROUTE: RwLock<()> = RwLock::const_new(());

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

/// `None` (skip) unless `HOPKEEL_IT=1`; otherwise a slot to hold for the whole test.
async fn gate() -> Option<SemaphorePermit<'static>> {
    if !enabled() {
        return None;
    }
    Some(GATE.acquire().await.unwrap())
}

async fn shared_route() -> Option<(RwLockReadGuard<'static, ()>, SemaphorePermit<'static>)> {
    if !enabled() {
        return None;
    }
    let r = ROUTE.read().await;
    Some((r, GATE.acquire().await.unwrap()))
}

async fn sole_route() -> Option<(RwLockWriteGuard<'static, ()>, SemaphorePermit<'static>)> {
    if !enabled() {
        return None;
    }
    let w = ROUTE.write().await;
    Some((w, GATE.acquire().await.unwrap()))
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

fn pin(host: &str, port: u16, k: &PublicKey) -> KnownHostEntry {
    KnownHostEntry {
        id: EntityId::new(),
        slug: format!("{host}-{port}").replace('.', "-"),
        host: host.into(),
        port,
        key_type: k.algorithm().as_str().into(),
        public_key: k.to_openssh().unwrap(),
    }
}

/// Never reads the developer's real known_hosts.
fn known_with(entries: Vec<KnownHostEntry>) -> KnownHosts {
    KnownHosts::new(entries, Some(PathBuf::from("/nonexistent/known_hosts"))).unwrap()
}

/// Pins `key` for direct's address.
fn known(key: Option<PublicKey>) -> KnownHosts {
    known_with(
        key.map(|k| pin("127.0.0.1", 2201, &k))
            .into_iter()
            .collect(),
    )
}

/// Pins the route hops by their logical names; `bastion2` gets `bastion2_key`.
fn known_route(bastion2_key: PublicKey) -> KnownHosts {
    known_with(vec![
        pin("127.0.0.1", 2202, &host_pub("bastion1")),
        pin("bastion2", 22, &bastion2_key),
        pin("target", 22, &host_pub("target")),
    ])
}

fn key_hop(label: &str, host: &str, port: u16) -> Hop {
    Hop {
        totp: None,
        proxy: None,
        agent_forward: false,
        label: label.into(),
        host: host.into(),
        port,
        username: "test".into(),
        identity: None,
        auth: ResolvedAuth::Key {
            private_key: client_key("id_ed25519"),
            passphrase: None,
        },
    }
}

/// bastion1 → bastion2 → target, truncated to `n` hops.
fn route(n: usize) -> Vec<Hop> {
    let mut r = vec![
        key_hop("bastion1", "127.0.0.1", 2202),
        key_hop("bastion2", "bastion2", 22),
        key_hop("target", "target", 22),
    ];
    r.truncate(n);
    r
}

fn hop(auth: ResolvedAuth) -> Hop {
    Hop {
        totp: None,
        proxy: None,
        agent_forward: false,
        label: "direct".into(),
        host: "127.0.0.1".into(),
        port: 2201,
        username: "test".into(),
        identity: None,
        auth,
    }
}

struct Scripted {
    decision: HostKeyDecision,
    passphrase: Option<&'static str>,
    ki_answer: Option<&'static str>,
    calls: Mutex<Vec<String>>,
    /// Prompts of the last keyboard-interactive call.
    last_prompts: Mutex<Vec<(String, bool)>>,
    /// Every keyboard-interactive prompt asked, as `text|none`, `text|vault:<code>` or `text|rejected`.
    fills: Mutex<Vec<String>>,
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
            last_prompts: Mutex::new(vec![]),
            fills: Mutex::new(vec![]),
            delay: Duration::ZERO,
            hang: false,
            dropped: Arc::new(AtomicBool::new(false)),
        })
    }
    fn prompts(&self) -> Vec<(String, bool)> {
        self.last_prompts.lock().unwrap().clone()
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
        prompts: Vec<KiQuestion>,
    ) -> Option<Vec<SecretString>> {
        self.calls
            .lock()
            .unwrap()
            .push(format!("keyboard_interactive {hop} {}", prompts.len()));
        *self.last_prompts.lock().unwrap() =
            prompts.iter().map(|q| (q.text.clone(), q.echo)).collect();
        self.fills
            .lock()
            .unwrap()
            .extend(prompts.iter().map(|q| match &q.fill {
                CodeFill::None => format!("{}|none", q.text),
                CodeFill::Vault(c, _) => format!("{}|vault:{}", q.text, c.expose_secret()),
                CodeFill::Rejected { vault_code } => format!("{}|rejected:{vault_code}", q.text),
            }));
        // A filled code is sent as is, like the dialog after its countdown.
        prompts
            .iter()
            .map(|q| match &q.fill {
                CodeFill::Vault(c, _) => Some(c.clone()),
                _ => self.ki_answer.map(secret),
            })
            .collect()
    }
    async fn key_passphrase(&self, hop: &str) -> Option<SecretString> {
        self.calls
            .lock()
            .unwrap()
            .push(format!("key_passphrase {hop}"));
        self.passphrase.map(secret)
    }
}

async fn connect(auth: ResolvedAuth, p: Arc<Scripted>) -> hopkeel_core::Result<Connection> {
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
        env: [("LANG".to_string(), "C.UTF-8".to_string().into())].into(),
        agent_forward: false,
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

/// I2: direct also has an ECDSA host key. Pinned only by that key, the connection offers
/// ECDSA first, so it is trusted without a prompt instead of a false "changed" block.
#[tokio::test]
async fn host_pinned_only_by_ecdsa_is_trusted() {
    let Some(_slot) = gate().await else {
        return;
    };
    let ec = std::fs::read_to_string(fixtures().join("hostkeys/direct_ecdsa.pub")).unwrap();
    let p = Scripted::new();
    let (c, save) = within(Connection::connect(
        hop(ResolvedAuth::Password(secret("test"))),
        &known(Some(PublicKey::from_openssh(&ec).unwrap())),
        p.clone(),
        Transport::Tcp,
    ))
    .await
    .unwrap();
    assert!(save.is_none());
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
    assert!(
        matches!(
            e,
            CoreError::Cancelled {
                what: "key passphrase prompt",
                ..
            }
        ),
        "{e:?}"
    );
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
    assert!(
        matches!(
            e,
            CoreError::Cancelled {
                what: "keyboard-interactive prompt",
                ..
            }
        ),
        "{e:?}"
    );
}

async fn connect_default(user: &str, p: Arc<Scripted>) -> hopkeel_core::Result<Connection> {
    let mut h = hop(ResolvedAuth::Default);
    h.username = user.into();
    let missing = std::env::temp_dir().join("hopkeel-no-such-agent.sock");
    let (c, _) = within(Connection::connect_with(
        h,
        &known(Some(host_pub("direct"))),
        p,
        Transport::Tcp,
        Some(missing),
        CONNECT_TIMEOUT,
    ))
    .await?;
    Ok(c)
}

#[tokio::test]
async fn none_auth_open_user() {
    let Some(_slot) = gate().await else {
        return;
    };
    let p = Scripted::new();
    let mut h = hop(ResolvedAuth::None);
    h.username = "open".into();
    let (c, _) = within(Connection::connect(
        h,
        &known(Some(host_pub("direct"))),
        p.clone(),
        Transport::Tcp,
    ))
    .await
    .unwrap();
    assert_echo(&c).await;
    assert!(p.calls().is_empty(), "{:?}", p.calls());

    // `test` has a password, so none is refused.
    let e = connect(ResolvedAuth::None, Scripted::new())
        .await
        .err()
        .unwrap();
    assert!(matches!(e, CoreError::AuthFailed { .. }), "{e:?}");
}

#[tokio::test]
async fn default_auth_open_user() {
    let Some(_slot) = gate().await else {
        return;
    };
    let p = Scripted::new();
    let c = connect_default("open", p.clone()).await.unwrap();
    assert_echo(&c).await;
    assert!(p.calls().is_empty(), "{:?}", p.calls());
}

#[tokio::test]
async fn default_auth_falls_through_to_prompt() {
    let Some(_slot) = gate().await else {
        return;
    };
    let p = Scripted::with(HostKeyDecision::Reject, None, Some("test"));
    let c = connect_default("test", p.clone()).await.unwrap();
    assert_echo(&c).await;
    assert!(!p.calls().is_empty());
}

#[tokio::test]
async fn default_auth_cancel_is_final() {
    let Some(_slot) = gate().await else {
        return;
    };
    let p = Scripted::new();
    let e = connect_default("test", p.clone()).await.err().unwrap();
    assert!(
        matches!(
            e,
            CoreError::Cancelled {
                what: "keyboard-interactive prompt",
                ..
            }
        ),
        "{e:?}"
    );
    assert_eq!(p.calls().len(), 1, "{:?}", p.calls());
}

/// `pwonly` offers only `password`, so the synthesized prompt is the one that runs.
#[tokio::test]
async fn default_auth_password_prompt() {
    let Some(_slot) = gate().await else {
        return;
    };
    let p = Scripted::with(HostKeyDecision::Reject, None, Some("pwonly"));
    let c = connect_default("pwonly", p.clone()).await.unwrap();
    assert_echo(&c).await;
    assert_eq!(p.calls(), vec!["keyboard_interactive direct 1"]);
    assert_eq!(p.prompts(), vec![("Password: ".to_string(), false)]);
}

#[tokio::test]
async fn default_auth_password_cancel_is_final() {
    let Some(_slot) = gate().await else {
        return;
    };
    let p = Scripted::new();
    let e = connect_default("pwonly", p.clone()).await.err().unwrap();
    assert!(
        matches!(
            e,
            CoreError::Cancelled {
                what: "password prompt",
                ..
            }
        ),
        "{e:?}"
    );
    assert_eq!(p.calls().len(), 1, "{:?}", p.calls());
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
        CoreError::HostKeyMismatch(m) => {
            let hopkeel_core::Mismatch {
                hop,
                host,
                port,
                presented,
                expected,
                sources,
            } = *m;
            assert_eq!(
                (hop.as_str(), host.as_str(), port),
                ("direct", "127.0.0.1", 2201)
            );
            assert_eq!(presented, fingerprint(&host_pub("direct")));
            assert_eq!(expected, vec![fingerprint(&host_pub("bastion1"))]);
            assert_eq!(sources, vec![PinSource::Vault]);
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

// ---- Routes through jump hosts ----

const LONG: Duration = Duration::from_secs(60);

async fn connect_route(
    pool: &ConnectionPool,
    hops: Vec<Hop>,
    known: &KnownHosts,
    p: Arc<Scripted>,
) -> (hopkeel_core::Result<Arc<Connection>>, Vec<ChainProgress>) {
    let (r, seen, _) = logged_route(pool, hops, known, p).await;
    (r, seen)
}

/// `connect_route` that also returns the connection log.
async fn logged_route(
    pool: &ConnectionPool,
    hops: Vec<Hop>,
    known: &KnownHosts,
    p: Arc<Scripted>,
) -> (
    hopkeel_core::Result<Arc<Connection>>,
    Vec<ChainProgress>,
    Vec<LogLine>,
) {
    let (tx, mut rx) = mpsc::channel(64);
    let lines = Arc::new(Mutex::new(vec![]));
    let log = {
        let lines = lines.clone();
        ConnLog::new(move |l| lines.lock().unwrap().push(l))
    };
    let r = timeout(LONG, pool.connect_chain(hops, known, p, tx, &log))
        .await
        .expect("connect_chain timed out");
    let mut seen = vec![];
    while let Ok(ev) = rx.try_recv() {
        seen.push(ev);
    }
    let lines = lines.lock().unwrap().clone();
    (r, seen, lines)
}

/// The lines of `log` for hop `i`, as text.
fn hop_lines(log: &[LogLine], i: usize) -> Vec<&str> {
    log.iter()
        .filter(|l| l.hop == Some(i))
        .map(|l| l.text.as_str())
        .collect()
}

/// Every line of `log` contains one of `want` in order (each found after the previous one).
fn assert_in_order(lines: &[&str], want: &[&str]) {
    let mut at = 0;
    for w in want {
        match lines[at..].iter().position(|l| l.contains(w)) {
            Some(p) => at += p + 1,
            None => panic!("no {w:?} after line {at} in {lines:#?}"),
        }
    }
}

async fn assert_hostname(c: &Connection, name: &str) {
    let mut sh = shell(c).await;
    within(sh.write(b"hostname\n")).await.unwrap();
    expect_line(&mut sh, name).await;
}

fn states(seen: &[ChainProgress]) -> Vec<(usize, &str, HopState)> {
    seen.iter()
        .map(|p| (p.hop_index, p.label.as_str(), p.state.clone()))
        .collect()
}

fn dialled(i: usize, label: &str) -> Vec<(usize, &str, HopState)> {
    vec![
        (i, label, HopState::Connecting),
        (i, label, HopState::Authenticating),
        (i, label, HopState::Up),
    ]
}

#[tokio::test]
async fn two_hop_chain_reaches_bastion2() {
    let Some(_slot) = shared_route().await else {
        return;
    };
    let pool = ConnectionPool::new();
    let p = Scripted::new();
    let (c, _) = connect_route(
        &pool,
        route(2),
        &known_route(host_pub("bastion2")),
        p.clone(),
    )
    .await;
    let c = c.unwrap();
    assert_hostname(&c, "bastion2").await;
    assert!(p.calls().is_empty(), "{:?}", p.calls());
    assert_eq!(pool.live_count(), 2);
}

/// `bastion2` is not published on the host: only the proxy (on its network) can reach it.
fn proxied_bastion2(kind: ProxyKind, port: u16) -> Hop {
    let mut h = key_hop("bastion2", "bastion2", 22);
    h.proxy = Some(ResolvedProxy {
        kind,
        host: "127.0.0.1".into(),
        port,
        username: None,
        password: None,
    });
    h
}

async fn via_proxy(kind: ProxyKind, port: u16) {
    let Some(_slot) = shared_route().await else {
        return;
    };
    let pool = ConnectionPool::new();
    let (c, seen) = connect_route(
        &pool,
        vec![proxied_bastion2(kind, port)],
        &known_route(host_pub("bastion2")),
        Scripted::new(),
    )
    .await;
    assert_hostname(&c.unwrap(), "bastion2").await;
    assert_eq!(states(&seen), dialled(0, "bastion2"));
}

#[tokio::test]
async fn connect_via_socks_proxy() {
    via_proxy(ProxyKind::Socks5, 2280).await;
}

#[tokio::test]
async fn connect_via_http_proxy() {
    via_proxy(ProxyKind::Http, 2288).await;
}

#[tokio::test]
async fn proxy_refusal_is_a_proxy_error() {
    let Some(_slot) = shared_route().await else {
        return;
    };
    // tinyproxy only tunnels to port 22.
    let mut h = proxied_bastion2(ProxyKind::Http, 2288);
    h.port = 2222;
    let (r, _) = connect_route(
        &ConnectionPool::new(),
        vec![h],
        &known_route(host_pub("bastion2")),
        Scripted::new(),
    )
    .await;
    let e = r.err().unwrap();
    assert!(matches!(e, hopkeel_core::CoreError::Proxy(_)), "{e}");
}

#[tokio::test]
async fn three_hop_chain_reaches_target() {
    let Some(_slot) = shared_route().await else {
        return;
    };
    let pool = ConnectionPool::new();
    let p = Scripted::new();
    let (c, seen) = connect_route(
        &pool,
        route(3),
        &known_route(host_pub("bastion2")),
        p.clone(),
    )
    .await;
    let c = c.unwrap();
    assert_hostname(&c, "target").await;
    assert!(p.calls().is_empty(), "{:?}", p.calls());
    let want: Vec<_> = [(0, "bastion1"), (1, "bastion2"), (2, "target")]
        .into_iter()
        .flat_map(|(i, l)| dialled(i, l))
        .collect();
    assert_eq!(states(&seen), want);
}

#[tokio::test]
async fn pool_shares_bastion() {
    let Some(_slot) = shared_route().await else {
        return;
    };
    let known = known_route(host_pub("bastion2"));
    let pool = ConnectionPool::new();
    let (b2, _) = connect_route(&pool, route(2), &known, Scripted::new()).await;
    let b2 = b2.unwrap();
    assert_eq!(pool.live_count(), 2);

    // Shares bastion1 and bastion2; only target is dialled.
    let (t, seen) = connect_route(&pool, route(3), &known, Scripted::new()).await;
    let t = t.unwrap();
    assert_eq!(pool.live_count(), 3);
    let mut want = vec![(0, "bastion1", HopState::Up), (1, "bastion2", HopState::Up)];
    want.extend(dialled(2, "target"));
    assert_eq!(states(&seen), want);

    // A full-route hit is the same connection.
    let (again, _) = connect_route(&pool, route(3), &known, Scripted::new()).await;
    assert!(Arc::ptr_eq(&again.unwrap(), &t));
    assert_eq!(pool.live_count(), 3);
    assert_hostname(&t, "target").await;
    assert_hostname(&b2, "bastion2").await;

    // A different identity on bastion1 never reuses the session authenticated as another.
    let mut other = route(2);
    other[0].identity = Some(EntityId::new());
    let (o, _) = connect_route(&pool, other, &known, Scripted::new()).await;
    let o = o.unwrap();
    assert!(!Arc::ptr_eq(&o, &b2));
    assert_eq!(pool.live_count(), 5);

    // Concurrent connects through a fresh pool dial each hop once.
    let fresh = ConnectionPool::new();
    let (x, y) = tokio::join!(
        connect_route(&fresh, route(2), &known, Scripted::new()),
        connect_route(&fresh, route(2), &known, Scripted::new()),
    );
    let (x, y) = (x.0.unwrap(), y.0.unwrap());
    assert!(Arc::ptr_eq(&x, &y));
    assert_eq!(fresh.live_count(), 2);
}

async fn docker(args: &[&str]) -> String {
    let out = timeout(
        LONG,
        tokio::process::Command::new("docker").args(args).output(),
    )
    .await
    .expect("docker timed out")
    .unwrap();
    assert!(
        out.status.success(),
        "docker {args:?}: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8_lossy(&out.stdout).into_owned()
}

async fn container(service: &str) -> String {
    let id = docker(&["compose", "-p", "hopkeel-it", "ps", "-q", service]).await;
    let id = id.trim().to_string();
    assert!(!id.is_empty(), "no container for {service}");
    id
}

/// sshd log lines on `service` for connections from `ip`.
async fn connections_from(service: &str, ip: &str) -> usize {
    let logs = docker(&["compose", "-p", "hopkeel-it", "logs", "--no-color", service]).await;
    let needle = format!("Connection from {ip} port ");
    logs.lines().filter(|l| l.contains(&needle)).count()
}

#[tokio::test]
async fn middle_hop_key_mismatch_stops_chain() {
    let Some(_sole) = sole_route().await else {
        return;
    };
    let b2 = container("bastion2").await;
    let ip = docker(&[
        "inspect",
        "-f",
        "{{(index .NetworkSettings.Networks \"hopkeel-it_b2t\").IPAddress}}",
        &b2,
    ])
    .await;
    let ip = ip.trim();
    assert!(!ip.is_empty(), "no b2t address for bastion2");
    let before = connections_from("target", ip).await;

    // Would accept anything it is asked about; it must not be asked.
    let p = Scripted::with(HostKeyDecision::AcceptAndSave, None, None);
    let pool = ConnectionPool::new();
    let wrong = known_route(host_pub("direct"));
    let (r, seen) = connect_route(&pool, route(3), &wrong, p.clone()).await;
    match r.err().unwrap() {
        CoreError::HostKeyMismatch(m) => assert_eq!(
            (m.hop.as_str(), m.host.as_str(), m.port),
            ("bastion2", "bastion2", 22)
        ),
        e => panic!("{e:?}"),
    }
    assert!(p.calls().is_empty(), "{:?}", p.calls());
    assert!(seen.iter().all(|s| s.hop_index < 2), "{seen:?}");
    assert!(matches!(seen.last().unwrap().state, HopState::Failed(_)));
    // Pooled weakly: with the route failed nobody holds bastion1, so it is gone too.
    assert_eq!(pool.live_count(), 0);
    assert!(pool.take_new_host_keys().is_empty());

    tokio::time::sleep(Duration::from_secs(1)).await;
    assert_eq!(
        connections_from("target", ip).await,
        before,
        "target was contacted"
    );

    // Control: a good route does show up in target's log under that address.
    let (c, _) = connect_route(&pool, route(3), &known_route(host_pub("bastion2")), p).await;
    c.unwrap();
    within(async {
        while connections_from("target", ip).await == before {
            tokio::time::sleep(Duration::from_millis(200)).await;
        }
    })
    .await;
}

#[tokio::test]
async fn bastion_restart_closes_descendants() {
    let Some(_sole) = sole_route().await else {
        return;
    };
    let known = known_route(host_pub("bastion2"));
    let pool = ConnectionPool::new();
    let (c, _) = connect_route(&pool, route(3), &known, Scripted::new()).await;
    let c = c.unwrap();
    let mut sh = shell(&c).await;
    assert_eq!(pool.live_count(), 3);

    let b1 = container("bastion1").await;
    docker(&["restart", &b1]).await;

    let closed = timeout(LONG, async {
        while let Some(ev) = sh.events.recv().await {
            if let ShellEvent::Closed(reason) = ev {
                return reason;
            }
        }
        None
    })
    .await
    .expect("target shell not closed within 60 s");
    // bastion1 is the route's first hop (index 0).
    assert_eq!(
        closed.map(|c| (c.reason, c.hop)),
        Some(("hop bastion1 disconnected".into(), Some(0)))
    );
    within(c.closed()).await;
    assert!(c.is_closed());
    assert_eq!(pool.live_count(), 0);

    // Reconnects once bastion1 accepts connections again.
    let fresh = timeout(LONG, async {
        loop {
            match connect_route(&pool, route(3), &known, Scripted::new())
                .await
                .0
            {
                Ok(c) => return c,
                Err(_) => tokio::time::sleep(Duration::from_secs(1)).await,
            }
        }
    })
    .await
    .expect("no reconnect within 60 s");
    assert_hostname(&fresh, "target").await;
    assert_eq!(pool.live_count(), 3);
}

#[tokio::test]
async fn dropped_route_releases_bastions() {
    let Some(_slot) = shared_route().await else {
        return;
    };
    let known = known_route(host_pub("bastion2"));
    let pool = ConnectionPool::new();
    let (b1, _) = connect_route(&pool, route(1), &known, Scripted::new()).await;
    let b1 = b1.unwrap();
    let (b2, _) = connect_route(&pool, route(2), &known, Scripted::new()).await;
    let b2 = b2.unwrap();
    let mut sh = shell(&b2).await;
    within(sh.write(b"echo hi\n")).await.unwrap();
    expect_line(&mut sh, "hi").await;
    // Let the prompt arrive so the pump goes idle.
    tokio::time::sleep(Duration::from_millis(500)).await;
    assert_eq!(
        Arc::strong_count(&b1),
        3,
        "held by bastion2 and by the shell pump"
    );
    // A quiet shell and its connection, dropped without close(), release their parent.
    drop(sh);
    drop(b2);
    within(async {
        while Arc::strong_count(&b1) > 1 || pool.live_count() > 1 {
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    })
    .await;
}

/// Unpauses on drop, so a failing test never leaves the fixture frozen.
struct Unpause(String);
impl Drop for Unpause {
    fn drop(&mut self) {
        let _ = std::process::Command::new("docker")
            .args(["unpause", &self.0])
            .status();
    }
}

/// A silent drop (paused bastion1: TCP stays up, nothing answers) is detected by keepalive
/// within 60 s and blamed on bastion1, although the leaf's keepalive may time out first.
#[tokio::test]
#[expect(clippy::print_stderr, reason = "reports how long detection took")]
async fn silent_bastion_drop_names_dead_hop() {
    let Some(_sole) = sole_route().await else {
        return;
    };
    let known = known_route(host_pub("bastion2"));
    let pool = ConnectionPool::new();
    let (c, _) = connect_route(&pool, route(3), &known, Scripted::new()).await;
    let c = c.unwrap();
    let mut sh = shell(&c).await;
    within(sh.write(b"echo hi\n")).await.unwrap();
    expect_line(&mut sh, "hi").await;

    let b1 = container("bastion1").await;
    docker(&["pause", &b1]).await;
    let _unpause = Unpause(b1);
    let t0 = std::time::Instant::now();
    let closed = timeout(LONG, async {
        while let Some(ev) = sh.events.recv().await {
            if let ShellEvent::Closed(reason) = ev {
                return reason;
            }
        }
        None
    })
    .await
    .expect("target shell not closed within 60 s of a silent drop");
    eprintln!("silent drop detected after {:?}", t0.elapsed());
    // bastion1 is the route's first hop (index 0).
    assert_eq!(
        closed.map(|c| (c.reason, c.hop)),
        Some(("hop bastion1 disconnected".into(), Some(0)))
    );
}

/// Waits for a shell's `Closed` and returns its reason and hop.
async fn closed_reason(sh: &mut ShellChannel) -> Option<(String, Option<usize>)> {
    timeout(LONG, async {
        while let Some(ev) = sh.events.recv().await {
            if let ShellEvent::Closed(reason) = ev {
                return reason.map(|c| (c.reason, c.hop));
            }
        }
        None
    })
    .await
    .expect("shell not closed within 60 s")
}

/// Redials `route(n)` until it works again (the restarted container is back) and returns it.
async fn redial(pool: &ConnectionPool, n: usize, known: &KnownHosts) -> Arc<Connection> {
    timeout(LONG, async {
        loop {
            match connect_route(pool, route(n), known, Scripted::new())
                .await
                .0
            {
                Ok(c) => return c,
                Err(_) => tokio::time::sleep(Duration::from_secs(1)).await,
            }
        }
    })
    .await
    .expect("no reconnect within 60 s")
}

/// Task R: a dropped middle hop (bastion2, hop 1 of bastion1 → bastion2 → target) is named
/// with its index; bastion1, which stayed up, is not blamed.
#[tokio::test]
async fn dropped_jump_hop_reports_index_one() {
    let Some(_sole) = sole_route().await else {
        return;
    };
    let known = known_route(host_pub("bastion2"));
    let pool = ConnectionPool::new();
    let (c, _) = connect_route(&pool, route(3), &known, Scripted::new()).await;
    let mut sh = shell(&c.unwrap()).await;
    docker(&["restart", &container("bastion2").await]).await;
    assert_eq!(
        closed_reason(&mut sh).await,
        Some(("hop bastion2 disconnected".into(), Some(1)))
    );
    assert_hostname(&*redial(&pool, 3, &known).await, "target").await;
}

/// Task R: two tabs whose routes share bastion1 both name it (hop 0) when it drops.
#[tokio::test]
async fn shared_dropped_bastion_named_by_both_tabs() {
    let Some(_sole) = sole_route().await else {
        return;
    };
    let known = known_route(host_pub("bastion2"));
    let pool = ConnectionPool::new();
    let (a, _) = connect_route(&pool, route(3), &known, Scripted::new()).await;
    let (b, _) = connect_route(&pool, route(2), &known, Scripted::new()).await;
    let (a, b) = (a.unwrap(), b.unwrap());
    let (mut sa, mut sb) = (shell(&a).await, shell(&b).await);
    docker(&["restart", &container("bastion1").await]).await;
    let want = Some(("hop bastion1 disconnected".to_string(), Some(0)));
    assert_eq!(closed_reason(&mut sa).await, want);
    assert_eq!(closed_reason(&mut sb).await, want);
    assert_hostname(&*redial(&pool, 3, &known).await, "target").await;
}

/// No Docker: a folder sets the route, a host inherits it, jump hosts bring their own.
#[test]
fn build_hops_from_vault_inheritance() {
    let ks_dir = tempfile::tempdir().unwrap();
    let (ks, _) =
        KeyStore::create_with_work_factor(ks_dir.path(), &secret("pw"), "dev", 10).unwrap();
    let vdir = tempfile::tempdir().unwrap();
    let mut v = Vault::create(vdir.path(), "t", None).unwrap();
    let to = [ks.device_recipient()];

    let (key_secret, _) = v.put_secret(secret("PRIVATE KEY TEXT"), &to).unwrap();
    let (key_pass, _) = v.put_secret(secret("key pass"), &to).unwrap();
    let (pw, _) = v.put_secret(secret("target pw"), &to).unwrap();
    let (proxy_pw, _) = v.put_secret(secret("proxy pw"), &to).unwrap();
    let key = SshKey {
        id: EntityId::new(),
        slug: String::new(),
        label: "k".into(),
        key_type: "ssh-ed25519".into(),
        public_key: "ssh-ed25519 AAAA".into(),
        comment: String::new(),
        created: "2026-11-18".into(),
        secret: key_secret,
        passphrase: Some(key_pass),
        encrypted: true,
    };
    v.put_key(key.clone()).unwrap();
    let ident = |label: &str, user: &str, auth| Identity {
        totp: None,
        id: EntityId::new(),
        slug: String::new(),
        label: label.into(),
        username: user.into(),
        auth,
    };
    let jumper = ident("jumper", "ops", AuthMethod::Key { key: key.id });
    let agent = ident("agent", "ops2", AuthMethod::Agent);
    let deploy = ident("deploy", "deploy", AuthMethod::Password { secret: pw });
    for i in [&jumper, &agent, &deploy] {
        v.put_identity(i.clone()).unwrap();
    }
    let host = |label: &str, port, identity: Option<&Identity>| Host {
        detect_os: None,
        agent_forward: None,
        totp: None,
        id: EntityId::new(),
        slug: String::new(),
        label: label.into(),
        hostname: format!("{label}.internal"),
        port,
        username: None,
        identity: identity.map(|i| i.id),
        no_identity: false,
        proxy: None,
        no_proxy: false,
        no_startup_snippet: false,
        jump: None,
        env: Default::default(),
        startup_snippet: None,
        tags: vec![],
        terminal: None,
    };
    let edge = host("edge", Some(2222), Some(&jumper));
    let mut inner = host("inner", None, Some(&agent));
    // Nested: inner hops through edge itself, and edge also appears in the folder's list.
    inner.jump = Some(vec![edge.id]);
    let app = host("app", None, None);
    let root = FolderPath::root();
    let prod = FolderPath::new(vec!["prod".into()]).unwrap();
    v.put_host(&root, edge.clone()).unwrap();
    v.put_host(&root, inner.clone()).unwrap();
    v.put_host(&prod, app.clone()).unwrap();
    v.put_folder_settings(
        &prod,
        FolderSettings {
            identity: Some(deploy.id),
            jump: Some(vec![edge.id, inner.id]),
            proxy: Some(Proxy {
                kind: ProxyKind::Http,
                host: "px.internal".into(),
                port: 3128,
                username: Some("pu".into()),
                password: Some(proxy_pw),
            }),
            ..Default::default()
        },
    )
    .unwrap();

    let hops = build_hops(&v, &ks, app.id, &ConnLog::off()).unwrap();
    // The folder's proxy dials the first hop only, with its password opened.
    let px = hops[0].proxy.as_ref().unwrap();
    assert_eq!(
        (px.host.as_str(), px.port, px.kind),
        ("px.internal", 3128, ProxyKind::Http)
    );
    assert_eq!(px.password.as_ref().unwrap().expose_secret(), "proxy pw");
    assert!(hops[1..].iter().all(|h| h.proxy.is_none()));
    let summary: Vec<_> = hops
        .iter()
        .map(|h| {
            (
                h.label.as_str(),
                h.host.as_str(),
                h.port,
                h.username.as_str(),
            )
        })
        .collect();
    assert_eq!(
        summary,
        vec![
            ("edge", "edge.internal", 2222, "ops"),
            ("inner", "inner.internal", 22, "ops2"),
            ("app", "app.internal", 22, "deploy"),
        ]
    );
    let ids: Vec<_> = hops.iter().map(|h| h.identity).collect();
    assert_eq!(ids, vec![Some(jumper.id), Some(agent.id), Some(deploy.id)]);
    match &hops[0].auth {
        ResolvedAuth::Key {
            private_key,
            passphrase,
        } => {
            assert_eq!(private_key.expose_secret(), "PRIVATE KEY TEXT");
            assert_eq!(passphrase.as_ref().unwrap().expose_secret(), "key pass");
        }
        a => panic!("{a:?}"),
    }
    assert!(matches!(hops[1].auth, ResolvedAuth::Agent));
    match &hops[2].auth {
        ResolvedAuth::Password(p) => assert_eq!(p.expose_secret(), "target pw"),
        a => panic!("{a:?}"),
    }

    // A host with no identity anywhere is an error naming it.
    let lone = host("lone", None, None);
    v.put_host(&root, lone.clone()).unwrap();
    match build_hops(&v, &ks, lone.id, &ConnLog::off()).err().unwrap() {
        CoreError::AuthFailed { hop, reason } => {
            assert_eq!(hop, "lone");
            assert_eq!(reason, "no username or identity configured for lone");
        }
        e => panic!("{e:?}"),
    }

    // The other three cells: username only, identity only (above), and both.
    let mut named = host("named", None, None);
    named.username = Some("pat".into());
    let mut over = host("over", None, Some(&agent));
    over.username = Some("pat".into());
    let open = ident("open", "ignored", AuthMethod::None);
    v.put_identity(open.clone()).unwrap();
    let mut none_id = host("noneid", None, Some(&open));
    none_id.username = Some("pat".into());
    for h in [&named, &over, &none_id] {
        v.put_host(&root, h.clone()).unwrap();
    }
    let one = |h: &Host| {
        build_hops(&v, &ks, h.id, &ConnLog::off())
            .unwrap()
            .remove(0)
    };
    let (a, b, c) = (one(&named), one(&over), one(&none_id));
    assert_eq!((a.username.as_str(), a.identity), ("pat", None));
    assert!(matches!(a.auth, ResolvedAuth::Default));
    assert_eq!((b.username.as_str(), b.identity), ("pat", Some(agent.id)));
    assert!(matches!(b.auth, ResolvedAuth::Agent));
    assert!(matches!(c.auth, ResolvedAuth::None));
    assert_eq!(c.username, "pat");

    // Username + no_identity under a folder password identity is a default-auth hop.
    let mut off = host("off", None, None);
    off.username = Some("pat".into());
    off.no_identity = true;
    v.put_host(&prod, off.clone()).unwrap();
    let d = build_hops(&v, &ks, off.id, &ConnLog::off())
        .unwrap()
        .pop()
        .unwrap();
    assert_eq!((d.username.as_str(), d.identity), ("pat", None));
    assert!(matches!(d.auth, ResolvedAuth::Default));
}

/// A shell nobody reads must not stall its connection. (The 64 MiB overflow close is not
/// tested here: a debug build moves ~1.6 MiB/s, so reaching the cap would take ~40 s.)
#[tokio::test]
async fn unread_shell_does_not_stall_connection() {
    let Some(_slot) = gate().await else {
        return;
    };
    let c = connect(ResolvedAuth::Password(secret("test")), Scripted::new())
        .await
        .unwrap();
    let mut flood = shell(&c).await;
    within(flood.write(b"yes | head -c 100000000\n"))
        .await
        .unwrap();
    // Long enough to fill every bounded buffer between russh and the unread receiver.
    tokio::time::sleep(Duration::from_secs(5)).await;
    assert_echo(&c).await;
    assert!(matches!(
        within(flood.events.recv()).await,
        Some(ShellEvent::Data(_))
    ));
}

/// A key accepted with AcceptAndSave is kept even when authentication then fails, so a
/// retry with other credentials is not asked again.
#[tokio::test]
async fn accepted_key_kept_when_auth_fails() {
    let Some(_slot) = gate().await else {
        return;
    };
    let pool = ConnectionPool::new();
    let p = Scripted::with(HostKeyDecision::AcceptAndSave, None, None);
    let (tx, _rx) = mpsc::channel(8);
    let e = within(pool.connect_chain(
        vec![hop(ResolvedAuth::Password(secret("nope")))],
        &known(None),
        p.clone(),
        tx,
        &ConnLog::off(),
    ))
    .await
    .err()
    .expect("auth fails");
    assert!(matches!(e, CoreError::AuthFailed { .. }), "{e}");
    let saved = pool.take_new_host_keys();
    assert_eq!(saved.len(), 1, "accepted key survives the auth failure");

    let (tx, _rx) = mpsc::channel(8);
    within(pool.connect_chain(
        vec![hop(ResolvedAuth::Password(secret("test")))],
        &known_with(saved),
        p.clone(),
        tx,
        &ConnLog::off(),
    ))
    .await
    .unwrap();
    assert_eq!(p.calls().len(), 1, "one host-key prompt in total");
}

/// Task 27: the probe runs on its own exec channel and finds the fixture's distro.
#[tokio::test]
async fn os_detected_end_to_end() {
    let Some(_slot) = gate().await else {
        return;
    };
    let c = connect(ResolvedAuth::Password(secret("test")), Scripted::new())
        .await
        .unwrap();
    let mut sh = shell(&c).await;
    let os = within(c.detect_os()).await.expect("detected");
    assert_eq!(os.id, "alpine");
    assert!(os.pretty.starts_with("Alpine Linux"), "{os:?}");
    assert!(
        os.kernel
            .as_deref()
            .is_some_and(|k| k.starts_with("Linux ")),
        "{os:?}"
    );
    assert!(os.arch.is_some(), "{os:?}");
    // Nothing was typed into the shell: it still answers, and only to what we write.
    within(sh.write(b"echo hi\n")).await.unwrap();
    expect_line(&mut sh, "hi").await;
}

/// Overflow, timeout and failure each return an error, close their channel and never stall the
/// connection: the shell opened first still echoes afterwards.
#[tokio::test]
async fn exec_capture_cap_timeout_and_failure() {
    let Some(_slot) = gate().await else {
        return;
    };
    let c = connect(ResolvedAuth::Password(secret("test")), Scripted::new())
        .await
        .unwrap();
    let mut sh = shell(&c).await;
    let s = Duration::from_secs(5);
    assert_eq!(
        within(c.exec_capture("echo ok", 16, s)).await.unwrap(),
        b"ok\n"
    );
    let over = within(c.exec_capture("head -c 1000000 /dev/zero", 16 * 1024, s)).await;
    assert!(
        matches!(&over, Err(CoreError::Ssh(m)) if m.contains("over")),
        "{over:?}"
    );
    let t = std::time::Instant::now();
    let slow = within(c.exec_capture("sleep 30", 16, Duration::from_millis(300))).await;
    assert!(matches!(slow, Err(CoreError::Timeout)), "{slow:?}");
    assert!(t.elapsed() < Duration::from_secs(3), "{:?}", t.elapsed());
    let failed = within(c.exec_capture("exit 3", 16, s)).await;
    assert!(
        matches!(&failed, Err(CoreError::Ssh(m)) if m.contains("exit status 3")),
        "{failed:?}"
    );
    within(sh.write(b"echo still\n")).await.unwrap();
    expect_line(&mut sh, "still").await;
    // The connection takes new channels too.
    assert_eq!(
        within(c.exec_capture("echo again", 16, s)).await.unwrap(),
        b"again\n"
    );
}

/// A multi-host run's exec: a non-zero exit keeps its output and code, stderr is kept with stdout,
/// and output past the cap is cut (flagged) instead of failing.
#[tokio::test]
async fn exec_run_keeps_exit_output_and_truncates() {
    let Some(_slot) = gate().await else {
        return;
    };
    let c = connect(ResolvedAuth::Password(secret("test")), Scripted::new())
        .await
        .unwrap();
    let s = Duration::from_secs(5);
    let r = within(c.exec_run("echo out; echo err >&2; exit 3", 1024, s))
        .await
        .unwrap();
    assert_eq!(r.exit, Some(3));
    assert_eq!(r.signal, None);
    assert!(!r.truncated);
    let text = String::from_utf8_lossy(&r.output);
    assert!(text.contains("out\n") && text.contains("err\n"), "{text:?}");
    let big = within(c.exec_run("head -c 100000 /dev/zero; exit 0", 16 * 1024, s))
        .await
        .unwrap();
    assert!(big.truncated);
    assert_eq!(big.output.len(), 16 * 1024);
    let slow = within(c.exec_run("sleep 30", 16, Duration::from_millis(300))).await;
    assert!(matches!(slow, Err(CoreError::Timeout)), "{slow:?}");
    let killed = within(c.exec_run("echo bye; kill -TERM $$", 1024, s))
        .await
        .unwrap();
    assert_eq!(
        (killed.exit, killed.signal.as_deref()),
        (None, Some("TERM"))
    );
    assert_eq!(killed.output, b"bye\n");
    // Stdin is closed: a command that reads it ends at once.
    let t = std::time::Instant::now();
    let read = within(c.exec_run("cat; echo done", 1024, s)).await.unwrap();
    assert_eq!(
        (read.exit, read.output.as_slice()),
        (Some(0), &b"done\n"[..])
    );
    assert!(t.elapsed() < Duration::from_secs(3), "{:?}", t.elapsed());
    // The connection still takes channels.
    assert_eq!(
        within(c.exec_capture("echo again", 16, s)).await.unwrap(),
        b"again\n"
    );
}

/// A probe dropped mid-flight still closes its channel. sshd allows 10 sessions per
/// connection (MaxSessions): 12 abandoned `cat` probes beside a live shell would use them all
/// up if their channels stayed open.
#[tokio::test]
async fn cancelled_exec_capture_closes_its_channel() {
    let Some(_slot) = gate().await else {
        return;
    };
    let c = connect(ResolvedAuth::Password(secret("test")), Scripted::new())
        .await
        .unwrap();
    let mut sh = shell(&c).await;
    for i in 0..12 {
        let probe = c.exec_capture("cat", 16, Duration::from_secs(30));
        // Still running when dropped; a refused channel (sessions used up) would finish early.
        let r = timeout(Duration::from_millis(200), probe).await;
        assert!(r.is_err(), "probe {i} finished: {r:?}");
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    let s = Duration::from_secs(5);
    assert_eq!(
        within(c.exec_capture("echo ok", 16, s)).await.unwrap(),
        b"ok\n"
    );
    within(sh.write(b"echo still\n")).await.unwrap();
    expect_line(&mut sh, "still").await;
}

// ---- Task 28: the connection log ----

#[tokio::test]
async fn chain_log_names_each_step() {
    let Some(_slot) = shared_route().await else {
        return;
    };
    let pool = ConnectionPool::new();
    let (c, _, log) = logged_route(
        &pool,
        route(3),
        &known_route(host_pub("bastion2")),
        Scripted::new(),
    )
    .await;
    // Held: the pool keeps hops only while a route uses them.
    let _held = c.unwrap();
    let fp = |svc: &str| fingerprint(&host_pub(svc));
    let auth = "auth publickey (ssh-ed25519) · accepted";
    let b1 = hop_lines(&log, 0);
    let host_b1 = format!("host key ssh-ed25519 {} · known, matches", fp("bastion1"));
    assert_in_order(
        &b1,
        &[
            "tcp 127.0.0.1:2202 connected",
            &host_b1,
            "kex curve25519-sha256 · cipher ",
            auth,
        ],
    );
    let host_b2 = format!("host key ssh-ed25519 {} · known, matches", fp("bastion2"));
    assert_in_order(
        &hop_lines(&log, 1),
        &[
            "direct-tcpip → bastion2:22 via bastion1",
            &host_b2,
            "kex ",
            auth,
        ],
    );
    let host_t = format!("host key ssh-ed25519 {} · known, matches", fp("target"));
    assert_in_order(
        &hop_lines(&log, 2),
        &[
            "direct-tcpip → target:22 via bastion2",
            &host_t,
            "kex ",
            auth,
        ],
    );
    assert!(log.iter().all(|l| l.level == LogLevel::Info), "{log:#?}");
    assert!(log.windows(2).all(|w| w[0].at_ms <= w[1].at_ms));

    // A second route through the pooled bastion dials nothing there and says so.
    let (c, _, log) = logged_route(
        &pool,
        route(2),
        &known_route(host_pub("bastion2")),
        Scripted::new(),
    )
    .await;
    c.unwrap();
    assert_eq!(
        hop_lines(&log, 0),
        vec!["bastion1: reusing the open connection"]
    );
}

#[tokio::test]
async fn chain_log_resolves_names_and_reports_failures() {
    let Some(_slot) = shared_route().await else {
        return;
    };
    let pool = ConnectionPool::new();
    let mut h = hop(ResolvedAuth::Password(secret("test")));
    h.host = "localhost".into();
    let known = known_with(vec![pin("localhost", 2201, &host_pub("direct"))]);
    let (c, _, log) = logged_route(&pool, vec![h], &known, Scripted::new()).await;
    c.unwrap();
    assert_in_order(
        &hop_lines(&log, 0),
        &[
            "resolve localhost → 127.0.0.1",
            "tcp 127.0.0.1:2201 connected",
        ],
    );

    // bastion2 is pinned to the wrong key: its hop logs the mismatch and the failure kind.
    let (r, _, log) = logged_route(
        &pool,
        route(3),
        &known_route(host_pub("direct")),
        Scripted::new(),
    )
    .await;
    assert!(matches!(r, Err(CoreError::HostKeyMismatch(_))));
    let errors: Vec<_> = log
        .iter()
        .filter(|l| l.level == LogLevel::Error)
        .map(|l| (l.hop, l.text.as_str()))
        .collect();
    assert_eq!(errors.len(), 2, "{log:#?}");
    assert!(errors[0].1.contains("CHANGED"), "{errors:?}");
    assert!(
        errors[1]
            .1
            .starts_with("bastion2: failed (HostKeyMismatch)"),
        "{errors:?}"
    );
    assert!(errors.iter().all(|e| e.0 == Some(1)));
    assert!(hop_lines(&log, 2).is_empty(), "{log:#?}");
}

/// No password, passphrase, keyboard-interactive answer or key material reaches any log line, on success
/// or failure. The fixture's real secrets equal the user name ("test"), which is never logged,
/// so "test" must not appear at all; the failing attempts use distinctive wrong secrets.
#[tokio::test]
async fn connection_log_never_holds_secrets() {
    let Some(_slot) = gate().await else {
        return;
    };
    const WRONG_PW: &str = "Pw-Secret-9f2c";
    const WRONG_KI: &str = "Ki-Secret-41ab";
    const WRONG_DEFAULT: &str = "Df-Secret-7e31";
    let key_text = client_key("id_ed25519");
    let enc_text = client_key("id_ed25519_enc");
    let key_body: Vec<String> = [key_text.expose_secret(), enc_text.expose_secret()]
        .into_iter()
        .flat_map(str::lines)
        .filter(|l| !l.starts_with("-----"))
        .map(str::to_owned)
        .collect();
    let attempts: Vec<(ResolvedAuth, Arc<Scripted>, bool)> = vec![
        (
            ResolvedAuth::Password(secret("test")),
            Scripted::new(),
            true,
        ),
        (
            ResolvedAuth::KeyboardInteractive,
            Scripted::with(HostKeyDecision::Reject, None, Some("test")),
            true,
        ),
        (
            ResolvedAuth::Key {
                private_key: key_text.clone(),
                passphrase: None,
            },
            Scripted::new(),
            true,
        ),
        // An encrypted key: its passphrase supplied, then asked for.
        (
            ResolvedAuth::Key {
                private_key: client_key("id_ed25519_enc"),
                passphrase: Some(secret("hunter2")),
            },
            Scripted::new(),
            true,
        ),
        (
            ResolvedAuth::Key {
                private_key: client_key("id_ed25519_enc"),
                passphrase: None,
            },
            Scripted::with(HostKeyDecision::Reject, Some("hunter2"), None),
            true,
        ),
        (
            ResolvedAuth::Password(secret(WRONG_PW)),
            Scripted::new(),
            false,
        ),
        (
            ResolvedAuth::KeyboardInteractive,
            Scripted::with(HostKeyDecision::Reject, None, Some(WRONG_KI)),
            false,
        ),
    ];
    let mut all = vec![];
    // Like `ssh user@host`: none, the agent, keyboard-interactive, then a prompted password,
    // each answered with the same wrong secret.
    let (r, _, log) = logged_route(
        &ConnectionPool::new(),
        vec![hop(ResolvedAuth::Default)],
        &known(Some(host_pub("direct"))),
        Scripted::with(HostKeyDecision::Reject, None, Some(WRONG_DEFAULT)),
    )
    .await;
    assert!(r.is_err(), "{log:#?}");
    assert!(
        log.iter().any(|l| l.text == "auth password · asking"),
        "default auth reached the password prompt: {log:#?}"
    );
    all.extend(log);
    for (auth, p, ok) in attempts {
        let (r, _, log) = logged_route(
            &ConnectionPool::new(),
            vec![hop(auth)],
            &known(Some(host_pub("direct"))),
            p,
        )
        .await;
        assert_eq!(r.is_ok(), ok, "{:?} {log:#?}", r.err());
        all.extend(log);
    }
    let ki_prompts = all
        .iter()
        .filter(|l| {
            l.text
                .starts_with("auth keyboard-interactive · server asks \"")
        })
        .count();
    assert!(ki_prompts >= 2, "server prompts are logged: {all:#?}");
    assert!(all.iter().any(|l| l.text == "auth password · accepted"));
    assert!(all
        .iter()
        .any(|l| l.text.starts_with("auth password · rejected")));
    assert!(
        all.iter()
            .any(|l| l.text == "private key is encrypted · asking for its passphrase"),
        "{all:#?}"
    );
    // One-time codes: auto-sent, prefilled, rejected.
    all.extend(otp_scenarios().await.into_iter().flatten());
    let codes = otp_codes_near_now();
    for l in &all {
        for c in &codes {
            assert!(!l.text.contains(c.as_str()), "one-time code in {l:?}");
        }
        for s in ["test", "hunter2", WRONG_PW, WRONG_KI, WRONG_DEFAULT] {
            assert!(!l.text.contains(s), "{s:?} in {l:?}");
        }
        for b in &key_body {
            assert!(!l.text.contains(b.as_str()), "key material in {l:?}");
        }
    }
}

/// The fixture `otp` user's key (`tests/fixtures/sshd/otp_google_authenticator`).
const OTP_KEY: &[u8] = b"12345678901234567890";
const WRONG_OTP_KEY: &[u8] = b"not-the-fixture-key!";

/// `otp` on direct, asked "Verification code: " by pam_google_authenticator.
fn otp_hop(auth: ResolvedAuth, key: &[u8], auto_send: bool) -> Hop {
    let mut h = hop(auth);
    h.username = "otp".into();
    h.totp = Some(std::sync::Arc::new(TotpFill {
        secret: TotpSecret::new(zeroize::Zeroizing::new(key.to_vec())),
        params: TotpParams::default(),
        auto_send,
    }));
    h
}

fn unix_now() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_secs()
}

/// Codes for both keys, two steps either side of now: none may reach a log line.
fn otp_codes_near_now() -> Vec<String> {
    let p = TotpParams::default();
    let now = unix_now();
    [OTP_KEY, WRONG_OTP_KEY]
        .iter()
        .flat_map(|k| {
            let s = TotpSecret::new(zeroize::Zeroizing::new(k.to_vec()));
            (0..5)
                .map(|i| code_at(&s, &p, now + i * 30 - 60))
                .collect::<Vec<_>>()
        })
        .collect()
}

/// The one-time-code scenarios: auto-send (through the default chain), prefill, and a
/// rejected vault code answered by hand. Each returns its log.
async fn otp_scenarios() -> Vec<Vec<LogLine>> {
    let known = known(Some(host_pub("direct")));
    let mut logs = vec![];

    // Auto-send: no prompt is shown at all.
    let p = Scripted::new();
    let (r, _, log) = logged_route(
        &ConnectionPool::new(),
        vec![otp_hop(ResolvedAuth::Default, OTP_KEY, true)],
        &known,
        p.clone(),
    )
    .await;
    assert!(r.is_ok(), "{:?} {log:#?}", r.err());
    assert!(p.calls().is_empty(), "{:?}", p.calls());
    let text: Vec<&str> = log.iter().map(|l| l.text.as_str()).collect();
    for want in [
        "auth keyboard-interactive · code filled from vault",
        "auth keyboard-interactive · code sent automatically",
        "auth keyboard-interactive · accepted",
    ] {
        assert!(text.contains(&want), "{want:?} in {text:#?}");
    }
    logs.push(log);

    // Prefill: the prompt shows the code from the vault; the prompter sends it.
    let p = Scripted::new();
    let (r, _, log) = logged_route(
        &ConnectionPool::new(),
        vec![otp_hop(ResolvedAuth::KeyboardInteractive, OTP_KEY, false)],
        &known,
        p.clone(),
    )
    .await;
    assert!(r.is_ok(), "{:?} {log:#?}", r.err());
    let fills = p.fills.lock().unwrap().clone();
    assert_eq!(fills.len(), 1, "{fills:?}");
    let code = fills[0].strip_prefix("Verification code: |vault:").unwrap();
    assert!(
        otp_codes_near_now()[..5].iter().any(|c| c == code),
        "{fills:?}"
    );
    assert!(log
        .iter()
        .all(|l| l.text != "auth keyboard-interactive · code sent automatically"));
    logs.push(log);

    // Fill once: a wrong vault code is rejected (pam ends the attempt), so keyboard-interactive
    // starts once more and asks normally, saying so; the right code typed by hand gets in.
    let right: &'static str = Box::leak(
        code_at(
            &TotpSecret::new(zeroize::Zeroizing::new(OTP_KEY.to_vec())),
            &TotpParams::default(),
            unix_now(),
        )
        .into_boxed_str(),
    );
    let p = Scripted::with(HostKeyDecision::Reject, None, Some(right));
    let (r, _, log) = logged_route(
        &ConnectionPool::new(),
        vec![otp_hop(
            ResolvedAuth::KeyboardInteractive,
            WRONG_OTP_KEY,
            true,
        )],
        &known,
        p.clone(),
    )
    .await;
    assert!(r.is_ok(), "{:?} {log:#?}", r.err());
    assert_eq!(
        *p.fills.lock().unwrap(),
        ["Verification code: |rejected:true"],
        "no second fill, the rejection is said"
    );
    let text: Vec<&str> = log.iter().map(|l| l.text.as_str()).collect();
    assert_eq!(
        text.iter()
            .filter(|t| **t == "auth keyboard-interactive · code rejected")
            .count(),
        1,
        "{text:#?}"
    );
    logs.push(log);

    // A rejected code is never sent again: wrong key, and nobody answers the second prompt.
    let p = Scripted::new();
    let (r, _, log) = logged_route(
        &ConnectionPool::new(),
        vec![otp_hop(
            ResolvedAuth::KeyboardInteractive,
            WRONG_OTP_KEY,
            true,
        )],
        &known,
        p.clone(),
    )
    .await;
    assert!(
        matches!(r, Err(CoreError::Cancelled { .. })),
        "{:?}",
        r.err()
    );
    assert_eq!(p.calls().len(), 1);
    logs.push(log);

    // Key, then code (`otpkey`: AuthenticationMethods publickey,keyboard-interactive): the key's
    // partial success continues into keyboard-interactive, auto-sent and then prefilled.
    for auto_send in [true, false] {
        let mut h = otp_hop(
            ResolvedAuth::Key {
                private_key: client_key("id_ed25519"),
                passphrase: None,
            },
            OTP_KEY,
            auto_send,
        );
        h.username = "otpkey".into();
        let p = Scripted::new();
        let (r, _, log) = logged_route(&ConnectionPool::new(), vec![h], &known, p.clone()).await;
        assert!(r.is_ok(), "auto_send {auto_send}: {:?} {log:#?}", r.err());
        let text: Vec<&str> = log.iter().map(|l| l.text.as_str()).collect();
        assert!(
            text.contains(
                &"auth publickey · partial success, continuing with keyboard-interactive"
            ),
            "{text:#?}"
        );
        assert!(
            text.contains(&"auth keyboard-interactive · accepted"),
            "{text:#?}"
        );
        let fills = p.fills.lock().unwrap().clone();
        if auto_send {
            assert!(p.calls().is_empty(), "{:?}", p.calls());
        } else {
            assert_eq!(fills.len(), 1, "{fills:?}");
            assert!(
                fills[0].starts_with("Verification code: |vault:"),
                "{fills:?}"
            );
        }
        logs.push(log);
    }
    logs
}

#[tokio::test]
async fn totp_autofill_auto_send_prefill_and_rejected() {
    let Some(_slot) = gate().await else {
        return;
    };
    let codes = otp_codes_near_now();
    for l in otp_scenarios().await.iter().flatten() {
        for c in &codes {
            assert!(!l.text.contains(c.as_str()), "code in {l:?}");
        }
    }
}

/// Runs `ssh-add -l` in a new shell on `c` and returns what it printed.
async fn ssh_add_l_on(c: &Connection, forward: bool) -> String {
    let mut sh = within(c.open_shell(PtyRequest {
        cols: 200,
        rows: 24,
        term: "xterm-256color".into(),
        env: Default::default(),
        agent_forward: forward,
    }))
    .await
    .unwrap();
    sh.write(b"ssh-add -l 2>&1; echo done-$((1+1))\n")
        .await
        .unwrap();
    let mut out = String::new();
    timeout(T, async {
        while let Some(ev) = sh.events.recv().await {
            if let ShellEvent::Data(b) = ev {
                out.push_str(&String::from_utf8_lossy(&b));
                if out.lines().any(|l| l.trim_end_matches('\r') == "done-2") {
                    break;
                }
            }
        }
    })
    .await
    .unwrap();
    out
}

/// A direct connection that asks for forwarding (or not), the agent being the test one.
async fn ssh_add_l(forward: bool) -> String {
    let agent = spawn_agent();
    let mut h = hop(ResolvedAuth::Agent);
    h.agent_forward = forward;
    let (c, _) = within(Connection::connect_with(
        h,
        &known(Some(host_pub("direct"))),
        Scripted::new(),
        Transport::Tcp,
        Some(agent.sock.clone()),
        CONNECT_TIMEOUT,
    ))
    .await
    .unwrap();
    ssh_add_l_on(&c, forward).await
}

#[tokio::test]
async fn agent_forward_lists_keys_on_target() {
    let Some(_slot) = gate().await else {
        return;
    };
    let out = ssh_add_l(true).await;
    let pubkey = PublicKey::from_openssh(
        &std::fs::read_to_string(fixtures().join("keys/id_ed25519.pub")).unwrap(),
    )
    .unwrap();
    assert!(out.contains(&fingerprint(&pubkey)), "{out}");
}

#[tokio::test]
async fn agent_forward_off_by_default() {
    let Some(_slot) = gate().await else {
        return;
    };
    let out = ssh_add_l(false).await;
    assert!(out.contains("Could not open a connection"), "{out}");
}

/// The permission belongs to the route that asked: a later route to the same server without
/// forwarding gets its own connection, and cannot reach the agent.
#[tokio::test]
async fn forwarding_connection_is_not_shared_with_a_plain_route() {
    let Some(_slot) = shared_route().await else {
        return;
    };
    let pool = ConnectionPool::new();
    let known = known_route(host_pub("bastion2"));
    let mut fwd = route(1);
    fwd[0].agent_forward = true;
    let (a, _) = connect_route(&pool, fwd, &known, Scripted::new()).await;
    let a = a.unwrap();
    let (b, _) = connect_route(&pool, route(1), &known, Scripted::new()).await;
    let b = b.unwrap();
    assert!(!Arc::ptr_eq(&a, &b));
    // Even asking for it on the plain connection gets nothing.
    let out = ssh_add_l_on(&b, true).await;
    assert!(out.contains("Could not open a connection"), "{out}");
}

/// A forwarding connection is never reused as a jump hop for another route.
#[tokio::test]
async fn forwarding_connection_is_not_reused_as_a_jump() {
    let Some(_slot) = shared_route().await else {
        return;
    };
    let pool = ConnectionPool::new();
    let known = known_route(host_pub("bastion2"));
    let mut fwd = route(1);
    fwd[0].agent_forward = true;
    let (a, _) = connect_route(&pool, fwd, &known, Scripted::new()).await;
    let _a = a.unwrap();
    let (b, _) = connect_route(&pool, route(2), &known, Scripted::new()).await;
    let _b = b.unwrap();
    // bastion1 (forwarding), bastion1 (jump, plain), bastion2: sharing would leave two.
    assert_eq!(pool.live_count(), 3);
}

// ---- Tunnels ----

fn spec(kind: TunnelKind, port: u16, target: Option<(&str, u16)>) -> TunnelSpec {
    TunnelSpec {
        kind,
        bind_addr: "127.0.0.1".into(),
        bind_port: port,
        target_host: target.map(|t| t.0.into()),
        target_port: target.map(|t| t.1),
    }
}

async fn direct_conn() -> Arc<Connection> {
    Arc::new(
        connect(ResolvedAuth::Password(secret("test")), Scripted::new())
            .await
            .unwrap(),
    )
}

/// The first `Up`'s port; other events are skipped.
async fn up(rx: &mut mpsc::Receiver<TunnelEvent>) -> u16 {
    within(async {
        loop {
            if let Some(TunnelEvent::Up { bound_port }) = rx.recv().await {
                return bound_port;
            }
        }
    })
    .await
}

async fn banner(s: &mut tokio::net::TcpStream) -> String {
    use tokio::io::AsyncReadExt;
    let mut buf = [0u8; 64];
    let n = within(s.read(&mut buf)).await.unwrap();
    String::from_utf8_lossy(&buf[..n]).into_owned()
}

#[tokio::test]
async fn local_forward_reaches_sshd_banner() {
    let Some(_slot) = gate().await else {
        return;
    };
    let c = direct_conn().await;
    let (tx, mut rx) = mpsc::channel(16);
    let t = within(tunnel::start(
        c,
        spec(TunnelKind::Local, 0, Some(("127.0.0.1", 22))),
        tx,
    ))
    .await
    .unwrap();
    let port = up(&mut rx).await;
    assert_ne!(port, 0);
    let mut s = tokio::net::TcpStream::connect(("127.0.0.1", port))
        .await
        .unwrap();
    assert!(banner(&mut s).await.starts_with("SSH-2.0"));
    // Traffic is reported, coalesced.
    let ev = within(async {
        loop {
            if let Some(TunnelEvent::Traffic { up, down }) = rx.recv().await {
                return (up, down);
            }
        }
    })
    .await;
    assert!(ev.1 > 0);
    t.stop().await;
}

#[tokio::test]
async fn dynamic_socks_connect_reaches_bastion2() {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let Some(_slot) = gate().await else {
        return;
    };
    let (c, _) = within(Connection::connect(
        key_hop("bastion1", "127.0.0.1", 2202),
        &known_route(host_pub("bastion2")),
        Scripted::new(),
        Transport::Tcp,
    ))
    .await
    .unwrap();
    let (tx, mut rx) = mpsc::channel(16);
    let t = within(tunnel::start(
        Arc::new(c),
        spec(TunnelKind::Dynamic, 0, None),
        tx,
    ))
    .await
    .unwrap();
    let port = up(&mut rx).await;
    let mut s = tokio::net::TcpStream::connect(("127.0.0.1", port))
        .await
        .unwrap();
    s.write_all(&[5, 1, 0]).await.unwrap();
    let mut r = [0u8; 2];
    within(s.read_exact(&mut r)).await.unwrap();
    assert_eq!(r, [5, 0]);
    let mut req = vec![5, 1, 0, 3, 8];
    req.extend(b"bastion2");
    req.extend(22u16.to_be_bytes());
    s.write_all(&req).await.unwrap();
    let mut rep = [0u8; 10];
    within(s.read_exact(&mut rep)).await.unwrap();
    assert_eq!(rep[1], 0);
    assert!(banner(&mut s).await.starts_with("SSH-2.0"));
    // A target nobody listens on is refused with 0x05.
    let mut s2 = tokio::net::TcpStream::connect(("127.0.0.1", port))
        .await
        .unwrap();
    s2.write_all(&[5, 1, 0]).await.unwrap();
    within(s2.read_exact(&mut r)).await.unwrap();
    let mut req = vec![5, 1, 0, 1, 127, 0, 0, 1];
    req.extend(1u16.to_be_bytes());
    s2.write_all(&req).await.unwrap();
    within(s2.read_exact(&mut rep)).await.unwrap();
    assert_eq!(rep[1], 5);
    t.stop().await;
}

#[tokio::test]
async fn remote_forward_serves_local_listener() {
    use tokio::io::{AsyncBufReadExt, AsyncWriteExt};
    let Some(_slot) = gate().await else {
        return;
    };
    let echo = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let echo_port = echo.local_addr().unwrap().port();
    tokio::spawn(async move {
        while let Ok((s, _)) = echo.accept().await {
            tokio::spawn(async move {
                let (r, mut w) = s.into_split();
                let mut line = String::new();
                let _ = tokio::io::BufReader::new(r).read_line(&mut line).await;
                let _ = w.write_all(format!("echo:{line}").as_bytes()).await;
            });
        }
    });
    let c = direct_conn().await;
    let (tx, mut rx) = mpsc::channel(16);
    let t = within(tunnel::start(
        c.clone(),
        spec(TunnelKind::Remote, 0, Some(("127.0.0.1", echo_port))),
        tx,
    ))
    .await
    .unwrap();
    let port = up(&mut rx).await;
    assert_ne!(port, 0);
    let out = within(c.exec_capture(
        &format!("echo hello | nc -w 2 127.0.0.1 {port}; true"),
        1024,
        T,
    ))
    .await
    .unwrap();
    assert!(
        String::from_utf8_lossy(&out).contains("echo:hello"),
        "{out:?}"
    );
    // After stop the server no longer listens.
    t.stop().await;
    let out = within(c.exec_capture(
        &format!("nc -w 2 127.0.0.1 {port} </dev/null 2>&1; echo rc=$?"),
        1024,
        T,
    ))
    .await
    .unwrap();
    assert!(!String::from_utf8_lossy(&out).contains("rc=0"), "{out:?}");
}

#[tokio::test]
async fn bind_conflict_reports_error_without_affecting_others() {
    let Some(_slot) = gate().await else {
        return;
    };
    let c = direct_conn().await;
    let (tx, mut rx) = mpsc::channel(16);
    let good = within(tunnel::start(
        c.clone(),
        spec(TunnelKind::Local, 0, Some(("127.0.0.1", 22))),
        tx,
    ))
    .await
    .unwrap();
    let good_port = up(&mut rx).await;
    let shell = within(c.open_shell(PtyRequest {
        cols: 80,
        rows: 24,
        term: "xterm".into(),
        env: Default::default(),
        agent_forward: false,
    }))
    .await
    .unwrap();

    // Local and dynamic: the port is taken.
    let taken = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let taken_port = taken.local_addr().unwrap().port();
    for kind in [TunnelKind::Local, TunnelKind::Dynamic] {
        let (tx2, _rx2) = mpsc::channel(16);
        let target = (kind == TunnelKind::Local).then_some(("127.0.0.1", 22));
        let e = within(tunnel::start(
            c.clone(),
            spec(kind, taken_port, target),
            tx2,
        ))
        .await
        .err()
        .expect("bind must fail");
        assert!(
            e.to_string().contains(&format!("127.0.0.1:{taken_port}")),
            "{e}"
        );
    }
    // Remote: the server refuses a port it already listens on.
    let (tx3, mut rx3) = mpsc::channel(16);
    let r1 = within(tunnel::start(
        c.clone(),
        spec(TunnelKind::Remote, 0, Some(("127.0.0.1", 9))),
        tx3,
    ))
    .await
    .unwrap();
    let rport = up(&mut rx3).await;
    let (tx4, _rx4) = mpsc::channel(16);
    let e = within(tunnel::start(
        c.clone(),
        spec(TunnelKind::Remote, rport, Some(("127.0.0.1", 9))),
        tx4,
    ))
    .await
    .err()
    .expect("server must refuse");
    assert!(e.to_string().contains(&format!("127.0.0.1:{rport}")), "{e}");

    // Everything else still works.
    let mut s = tokio::net::TcpStream::connect(("127.0.0.1", good_port))
        .await
        .unwrap();
    assert!(banner(&mut s).await.starts_with("SSH-2.0"));
    let ok = within(c.exec_capture("echo ok", 16, T)).await.unwrap();
    assert_eq!(ok, b"ok\n");
    drop(shell);
    r1.stop().await;
    good.stop().await;
}

#[tokio::test]
async fn stop_closes_open_channels() {
    use tokio::io::AsyncReadExt;
    let Some(_slot) = gate().await else {
        return;
    };
    let c = direct_conn().await;
    let (tx, mut rx) = mpsc::channel(16);
    let t = within(tunnel::start(
        c,
        spec(TunnelKind::Local, 0, Some(("127.0.0.1", 22))),
        tx,
    ))
    .await
    .unwrap();
    let port = up(&mut rx).await;
    let mut s = tokio::net::TcpStream::connect(("127.0.0.1", port))
        .await
        .unwrap();
    assert!(banner(&mut s).await.starts_with("SSH-2.0"));
    within(t.stop()).await;
    // The open pair is gone: EOF or reset, never a hang.
    let mut buf = [0u8; 16];
    within(async {
        loop {
            match s.read(&mut buf).await {
                Ok(0) | Err(_) => break,
                Ok(_) => continue,
            }
        }
    })
    .await;
    // The listener is gone too.
    assert!(tokio::net::TcpStream::connect(("127.0.0.1", port))
        .await
        .is_err());
    let closed = within(async {
        loop {
            match rx.recv().await {
                Some(TunnelEvent::Closed(r)) => return r,
                Some(_) => {}
                None => return Some("channel ended".into()),
            }
        }
    })
    .await;
    assert_eq!(closed, None);
}

#[tokio::test]
async fn same_server_port_twice_is_refused_and_first_keeps_serving() {
    use tokio::io::{AsyncBufReadExt, AsyncWriteExt};
    let Some(_slot) = gate().await else {
        return;
    };
    let echo = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let echo_port = echo.local_addr().unwrap().port();
    tokio::spawn(async move {
        while let Ok((s, _)) = echo.accept().await {
            tokio::spawn(async move {
                let (r, mut w) = s.into_split();
                let mut line = String::new();
                let _ = tokio::io::BufReader::new(r).read_line(&mut line).await;
                let _ = w.write_all(format!("echo:{line}").as_bytes()).await;
            });
        }
    });
    let c = direct_conn().await;
    let (tx, mut rx) = mpsc::channel(16);
    let first = within(tunnel::start(
        c.clone(),
        spec(TunnelKind::Remote, 0, Some(("127.0.0.1", echo_port))),
        tx,
    ))
    .await
    .unwrap();
    let port = up(&mut rx).await;
    // Same server port on another address (GatewayPorts clientspecified lets sshd bind it).
    let mut other = spec(TunnelKind::Remote, port, Some(("127.0.0.1", 9)));
    other.bind_addr = "127.0.0.2".into();
    let (tx2, _rx2) = mpsc::channel(16);
    let e = within(tunnel::start(c.clone(), other, tx2))
        .await
        .err()
        .expect("second forward on the same port must fail");
    assert!(
        e.to_string()
            .contains(&format!("127.0.0.2:{port} already forwarded")),
        "{e}"
    );
    let out = within(c.exec_capture(
        &format!("echo hello | nc -w 2 127.0.0.1 {port}; true"),
        1024,
        T,
    ))
    .await
    .unwrap();
    assert!(
        String::from_utf8_lossy(&out).contains("echo:hello"),
        "{out:?}"
    );
    first.stop().await;
}

#[tokio::test]
async fn dropped_start_leaves_no_listener() {
    let Some(_slot) = gate().await else {
        return;
    };
    let c = direct_conn().await;
    let port = {
        let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        l.local_addr().unwrap().port()
    };
    // Queue of one, already full: `start` blocks on sending `Up` after the listener exists.
    let (tx, _rx) = mpsc::channel(1);
    tx.send(TunnelEvent::Closed(None)).await.unwrap();
    let r = timeout(
        Duration::from_millis(500),
        tunnel::start(
            c,
            spec(TunnelKind::Local, port, Some(("127.0.0.1", 22))),
            tx,
        ),
    )
    .await;
    assert!(r.is_err(), "start should still be waiting to send Up");
    tokio::time::sleep(Duration::from_millis(200)).await;
    assert!(tokio::net::TcpStream::connect(("127.0.0.1", port))
        .await
        .is_err());
}

#[tokio::test]
async fn dropped_remote_start_cancels_the_forward() {
    let Some(_slot) = gate().await else {
        return;
    };
    let c = direct_conn().await;
    // Learn a port the server can bind.
    let (tx, mut rx) = mpsc::channel(16);
    let probe = within(tunnel::start(
        c.clone(),
        spec(TunnelKind::Remote, 0, Some(("127.0.0.1", 9))),
        tx,
    ))
    .await
    .unwrap();
    let port = up(&mut rx).await;
    probe.stop().await;
    // Drop `start` right after it sent the request, before the reply can be awaited.
    let (tx, _rx) = mpsc::channel(16);
    tokio::select! {
        biased;
        _ = tunnel::start(c.clone(), spec(TunnelKind::Remote, port, Some(("127.0.0.1", 9))), tx) => {
            panic!("start cannot have finished");
        }
        _ = std::future::ready(()) => {}
    }
    tokio::time::sleep(Duration::from_millis(500)).await;
    // The server forward is gone, so the port can be forwarded again.
    let (tx, mut rx) = mpsc::channel(16);
    let again = within(tunnel::start(
        c,
        spec(TunnelKind::Remote, port, Some(("127.0.0.1", 9))),
        tx,
    ))
    .await
    .unwrap();
    assert_eq!(up(&mut rx).await, port);
    again.stop().await;
}

// ---- SFTP (Task 9) ----

use hopkeel_core::sftp::{transfer, EntryKind, Sftp};
use sha2::{Digest, Sha256};
use tokio_util::sync::CancellationToken;

const MIB8: usize = 8 * 1024 * 1024;

/// Bulk transfers get their own bound: a timeout here means a hang, not a loaded machine.
async fn bulk<F: Future>(f: F) -> F::Output {
    timeout(Duration::from_secs(60), f)
        .await
        .expect("transfer timed out after 60 s")
}

/// A fresh, empty remote directory under the test user's home; removed by `done`.
async fn scratch() -> (Arc<Connection>, Sftp, String) {
    let c = direct_conn().await;
    let s = within(c.open_sftp()).await.unwrap();
    let home = s.home().await.unwrap();
    let dir = format!("{home}/it-{}", EntityId::new());
    s.mkdir(&dir).await.unwrap();
    (c, s, dir)
}

async fn done(s: &Sftp, dir: &str) {
    s.remove(dir, true).await.unwrap();
}

/// Random bytes from a xorshift seeded by the clock: no extra dependency.
fn random(n: usize) -> Vec<u8> {
    let mut x = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_nanos() as u64
        | 1;
    (0..n)
        .map(|_| {
            x ^= x << 13;
            x ^= x >> 7;
            x ^= x << 17;
            x as u8
        })
        .collect()
}

fn sha(b: &[u8]) -> Vec<u8> {
    Sha256::digest(b).to_vec()
}

fn sha_file(p: &std::path::Path) -> Vec<u8> {
    sha(&std::fs::read(p).unwrap())
}

/// Uploads `bytes` as `remote` through a temp file.
async fn put(s: &Sftp, remote: &str, bytes: &[u8]) {
    let d = tempfile::tempdir().unwrap();
    let p = d.path().join("f");
    std::fs::write(&p, bytes).unwrap();
    bulk(transfer::upload(
        s,
        &p,
        remote,
        CancellationToken::new(),
        |_, _| {},
    ))
    .await
    .unwrap();
}

/// Downloads `remote` and returns its bytes.
async fn get(s: &Sftp, remote: &str) -> Vec<u8> {
    let d = tempfile::tempdir().unwrap();
    let p = d.path().join("f");
    bulk(transfer::download(
        s,
        remote,
        &p,
        CancellationToken::new(),
        |_, _| {},
    ))
    .await
    .unwrap();
    std::fs::read(&p).unwrap()
}

fn names(list: &[hopkeel_core::sftp::RemoteEntry]) -> Vec<&str> {
    list.iter().map(|e| e.name.as_str()).collect()
}

#[tokio::test]
async fn list_home_dirs_first() {
    let Some(_slot) = gate().await else {
        return;
    };
    let (_c, s, dir) = scratch().await;
    assert!(s.home().await.unwrap().starts_with('/'));
    put(&s, &format!("{dir}/a-file"), b"x").await;
    put(&s, &format!("{dir}/B-file"), b"xy").await;
    s.mkdir(&format!("{dir}/z-dir")).await.unwrap();
    s.mkdir(&format!("{dir}/c-dir")).await.unwrap();
    let list = s.list(&dir).await.unwrap();
    assert_eq!(names(&list), ["c-dir", "z-dir", "a-file", "B-file"]);
    assert_eq!(list[0].kind, EntryKind::Dir);
    assert_eq!(list[0].path, format!("{dir}/c-dir"));
    assert_eq!((list[3].kind.clone(), list[3].size), (EntryKind::File, 2));
    assert!(list[3].mtime.is_some());
    // The real home lists, dirs first.
    let home = s.list(&s.home().await.unwrap()).await.unwrap();
    let first_file = home.iter().position(|e| !e.is_dir()).unwrap_or(home.len());
    assert!(home[first_file..].iter().all(|e| !e.is_dir()));
    done(&s, &dir).await;
}

#[tokio::test]
async fn mkdir_rename_remove_recursive() {
    let Some(_slot) = gate().await else {
        return;
    };
    let (_c, s, dir) = scratch().await;
    let a = format!("{dir}/a");
    s.mkdir(&a).await.unwrap();
    s.mkdir(&format!("{a}/b")).await.unwrap();
    put(&s, &format!("{a}/b/f"), b"hello").await;
    let c = format!("{dir}/c");
    s.rename(&a, &c).await.unwrap();
    assert!(s.stat(&a).await.unwrap().is_none());
    assert_eq!(s.stat(&c).await.unwrap().unwrap().kind, EntryKind::Dir);
    assert_eq!(get(&s, &format!("{c}/b/f")).await, b"hello");
    // A plain rename never replaces an existing file.
    put(&s, &format!("{dir}/x"), b"1").await;
    put(&s, &format!("{dir}/y"), b"2").await;
    assert!(s
        .rename(&format!("{dir}/x"), &format!("{dir}/y"))
        .await
        .is_err());
    assert_eq!(get(&s, &format!("{dir}/y")).await, b"2");
    assert!(s.remove(&c, false).await.is_err(), "not empty");
    s.remove(&c, true).await.unwrap();
    assert!(s.stat(&c).await.unwrap().is_none());
    done(&s, &dir).await;
}

#[tokio::test]
async fn chmod_sets_mode() {
    let Some(_slot) = gate().await else {
        return;
    };
    let (_c, s, dir) = scratch().await;
    let f = format!("{dir}/f");
    put(&s, &f, b"keep me").await;
    s.chmod(&f, 0o640).await.unwrap();
    let e = s.stat(&f).await.unwrap().unwrap();
    assert_eq!((e.mode, e.size), (0o640, 7));
    s.chmod(&f, 0o600).await.unwrap();
    assert_eq!(s.stat(&f).await.unwrap().unwrap().mode, 0o600);
    assert_eq!(get(&s, &f).await, b"keep me", "content unchanged");
    done(&s, &dir).await;
}

#[tokio::test]
async fn symlink_listed_with_target() {
    let Some(_slot) = gate().await else {
        return;
    };
    let (c, s, dir) = scratch().await;
    s.mkdir(&format!("{dir}/d")).await.unwrap();
    put(&s, &format!("{dir}/f"), b"abc").await;
    // Constant names under a scratch dir we made; no user data reaches this command.
    let cmd = format!(
        "cd {} && ln -s d to-dir && ln -s f to-file && ln -s nowhere dangling",
        hopkeel_core::shell::quote(&dir)
    );
    within(c.exec_capture(&cmd, 1024, T)).await.unwrap();
    let list = s.list(&dir).await.unwrap();
    let kind = |n: &str| list.iter().find(|e| e.name == n).unwrap().kind.clone();
    assert_eq!(
        kind("to-dir"),
        EntryKind::Symlink {
            target: Some("d".into()),
            to_dir: true
        }
    );
    assert_eq!(
        kind("to-file"),
        EntryKind::Symlink {
            target: Some("f".into()),
            to_dir: false
        }
    );
    assert_eq!(
        kind("dangling"),
        EntryKind::Symlink {
            target: Some("nowhere".into()),
            to_dir: false
        }
    );
    assert_eq!(s.read_link(&format!("{dir}/to-file")).await.unwrap(), "f");
    // A symlink downloads as the file it points to.
    assert_eq!(get(&s, &format!("{dir}/to-file")).await, b"abc");
    // A tree download copies the file link as a file and skips, with why, the others.
    let local = tempfile::tempdir().unwrap();
    let skipped = bulk(transfer::download(
        &s,
        &dir,
        &local.path().join("t"),
        CancellationToken::new(),
        |_, _| {},
    ))
    .await
    .unwrap();
    assert_eq!(skipped.len(), 2, "{skipped:?}");
    assert!(skipped.iter().any(|x| x.contains("to-dir")), "{skipped:?}");
    assert!(
        skipped.iter().any(|x| x.contains("dangling")),
        "{skipped:?}"
    );
    assert_eq!(
        std::fs::read(local.path().join("t/to-file")).unwrap(),
        b"abc"
    );
    // Recursive remove deletes the link, never what it points to.
    s.remove(&format!("{dir}/to-dir"), true).await.unwrap();
    assert!(s.stat(&format!("{dir}/d")).await.unwrap().is_some());
    done(&s, &dir).await;
}

#[tokio::test]
async fn upload_download_roundtrip_sha256() {
    let Some(_slot) = gate().await else {
        return;
    };
    let (_c, s, dir) = scratch().await;
    let data = random(MIB8);
    let local = tempfile::tempdir().unwrap();
    let src = local.path().join("big.bin");
    std::fs::write(&src, &data).unwrap();
    let remote = format!("{dir}/big.bin");
    let last = Arc::new(Mutex::new((0, 0)));
    let l = last.clone();
    bulk(transfer::upload(
        &s,
        &src,
        &remote,
        CancellationToken::new(),
        move |d, t| *l.lock().unwrap() = (d, t),
    ))
    .await
    .unwrap();
    assert_eq!(*last.lock().unwrap(), (MIB8 as u64, MIB8 as u64));
    assert!(s.stat(&format!("{remote}.part")).await.unwrap().is_none());
    let back = local.path().join("back.bin");
    bulk(transfer::download(
        &s,
        &remote,
        &back,
        CancellationToken::new(),
        |_, _| {},
    ))
    .await
    .unwrap();
    assert_eq!(sha_file(&back), sha(&data));
    assert!(!local.path().join("back.bin.part").exists());
    // Replacing an existing remote file (the server refuses rename-over).
    let other = random(1000);
    std::fs::write(&src, &other).unwrap();
    bulk(transfer::upload(
        &s,
        &src,
        &remote,
        CancellationToken::new(),
        |_, _| {},
    ))
    .await
    .unwrap();
    assert_eq!(sha(&get(&s, &remote).await), sha(&other));
    // Directories go recursively; a local symlink is skipped.
    let tree = local.path().join("tree");
    std::fs::create_dir_all(tree.join("sub")).unwrap();
    std::fs::write(tree.join("sub/n.txt"), b"nested").unwrap();
    std::fs::write(tree.join("top.txt"), b"top").unwrap();
    #[cfg(unix)]
    std::os::unix::fs::symlink(&src, tree.join("link")).unwrap();
    let rtree = format!("{dir}/tree");
    let skipped = bulk(transfer::upload(
        &s,
        &tree,
        &rtree,
        CancellationToken::new(),
        |_, _| {},
    ))
    .await
    .unwrap();
    // Only unix made the symlink.
    assert_eq!(skipped.len(), usize::from(cfg!(unix)), "{skipped:?}");
    assert!(s.stat(&format!("{rtree}/link")).await.unwrap().is_none());
    assert_eq!(get(&s, &format!("{rtree}/sub/n.txt")).await, b"nested");
    let down = local.path().join("down");
    bulk(transfer::download(
        &s,
        &rtree,
        &down,
        CancellationToken::new(),
        |_, _| {},
    ))
    .await
    .unwrap();
    assert_eq!(std::fs::read(down.join("sub/n.txt")).unwrap(), b"nested");
    assert_eq!(std::fs::read(down.join("top.txt")).unwrap(), b"top");
    done(&s, &dir).await;
}

/// Cancels from the progress callback once half is done; returns every `done` seen.
fn half_then_cancel(cancel: &CancellationToken) -> (Arc<Mutex<Vec<u64>>>, impl Fn(u64, u64)) {
    let seen = Arc::new(Mutex::new(vec![]));
    let (s, c) = (seen.clone(), cancel.clone());
    (seen, move |d: u64, t: u64| {
        s.lock().unwrap().push(d);
        if d >= t / 2 {
            c.cancel();
        }
    })
}

#[tokio::test]
async fn upload_resumes_after_drop() {
    let Some(_slot) = gate().await else {
        return;
    };
    let (_c, s, dir) = scratch().await;
    let data = random(MIB8);
    let local = tempfile::tempdir().unwrap();
    let src = local.path().join("up.bin");
    std::fs::write(&src, &data).unwrap();
    let remote = format!("{dir}/up.bin");
    let cancel = CancellationToken::new();
    let (_, progress) = half_then_cancel(&cancel);
    assert!(bulk(transfer::upload(&s, &src, &remote, cancel, progress))
        .await
        .is_err());
    let part = s.stat(&format!("{remote}.part")).await.unwrap().unwrap();
    assert!(
        part.size >= MIB8 as u64 / 2 && part.size < MIB8 as u64,
        "{}",
        part.size
    );
    assert!(s.stat(&remote).await.unwrap().is_none());
    let seen = Arc::new(Mutex::new(vec![]));
    let sn = seen.clone();
    bulk(transfer::upload(
        &s,
        &src,
        &remote,
        CancellationToken::new(),
        move |d, _| sn.lock().unwrap().push(d),
    ))
    .await
    .unwrap();
    assert!(
        seen.lock().unwrap()[0] >= part.size,
        "resumed, not restarted"
    );
    assert_eq!(sha(&get(&s, &remote).await), sha(&data));
    assert!(s.stat(&format!("{remote}.part")).await.unwrap().is_none());
    done(&s, &dir).await;
}

/// Core I1: a symlink planted as `X.part` is replaced, never written through or renamed onto X.
#[tokio::test]
async fn upload_replaces_a_planted_part_symlink() {
    let Some(_slot) = gate().await else {
        return;
    };
    let (c, s, dir) = scratch().await;
    put(&s, &format!("{dir}/victim"), b"precious").await;
    // Constant names under a scratch dir we made; no user data reaches this command.
    let cmd = format!(
        "cd {} && ln -s victim up.txt.part",
        hopkeel_core::shell::quote(&dir)
    );
    within(c.exec_capture(&cmd, 1024, T)).await.unwrap();
    let remote = format!("{dir}/up.txt");
    put(&s, &remote, b"new").await;
    assert_eq!(get(&s, &format!("{dir}/victim")).await, b"precious");
    let up = s.stat(&remote).await.unwrap().unwrap();
    assert_eq!(up.kind, EntryKind::File, "a regular file, not the link");
    assert_eq!(get(&s, &remote).await, b"new");
    // A `.part` that is a folder is refused, not adopted.
    s.mkdir(&format!("{dir}/d.txt.part")).await.unwrap();
    let d = tempfile::tempdir().unwrap();
    let p = d.path().join("f");
    std::fs::write(&p, b"x").unwrap();
    let r = bulk(transfer::upload(
        &s,
        &p,
        &format!("{dir}/d.txt"),
        CancellationToken::new(),
        |_, _| {},
    ))
    .await;
    assert!(r.is_err(), "{r:?}");
    done(&s, &dir).await;
}

/// Core I2: a child named `a:b` is skipped with why; the rest of the tree still downloads.
#[tokio::test]
async fn download_skips_a_colon_name() {
    let Some(_slot) = gate().await else {
        return;
    };
    let (_c, s, dir) = scratch().await;
    put(&s, &format!("{dir}/a:b"), b"x").await;
    put(&s, &format!("{dir}/ok"), b"y").await;
    let local = tempfile::tempdir().unwrap();
    let skipped = bulk(transfer::download(
        &s,
        &dir,
        &local.path().join("t"),
        CancellationToken::new(),
        |_, _| {},
    ))
    .await
    .unwrap();
    assert!(skipped.iter().any(|x| x.contains("a:b")), "{skipped:?}");
    assert_eq!(std::fs::read(local.path().join("t/ok")).unwrap(), b"y");
    done(&s, &dir).await;
}

/// Core M4: a FIFO chosen as the upload itself is refused, not reported as done.
#[cfg(unix)]
#[tokio::test]
async fn upload_refuses_a_top_level_fifo() {
    let Some(_slot) = gate().await else {
        return;
    };
    let (_c, s, dir) = scratch().await;
    let d = tempfile::tempdir().unwrap();
    let fifo = d.path().join("pipe");
    let ok = std::process::Command::new("mkfifo")
        .arg(&fifo)
        .status()
        .unwrap();
    assert!(ok.success());
    let r = bulk(transfer::upload(
        &s,
        &fifo,
        &format!("{dir}/pipe"),
        CancellationToken::new(),
        |_, _| {},
    ))
    .await;
    assert!(r.is_err(), "{r:?}");
    done(&s, &dir).await;
}

#[tokio::test]
async fn download_resumes_after_drop() {
    let Some(_slot) = gate().await else {
        return;
    };
    let (_c, s, dir) = scratch().await;
    let data = random(MIB8);
    let remote = format!("{dir}/down.bin");
    put(&s, &remote, &data).await;
    let local = tempfile::tempdir().unwrap();
    let dst = local.path().join("down.bin");
    let part = local.path().join("down.bin.part");
    let cancel = CancellationToken::new();
    let (_, progress) = half_then_cancel(&cancel);
    assert!(
        bulk(transfer::download(&s, &remote, &dst, cancel, progress))
            .await
            .is_err()
    );
    let kept = std::fs::metadata(&part).unwrap().len();
    assert!(kept >= MIB8 as u64 / 2 && kept < MIB8 as u64, "{kept}");
    assert!(!dst.exists());
    let seen = Arc::new(Mutex::new(vec![]));
    let sn = seen.clone();
    bulk(transfer::download(
        &s,
        &remote,
        &dst,
        CancellationToken::new(),
        move |d, _| sn.lock().unwrap().push(d),
    ))
    .await
    .unwrap();
    assert!(seen.lock().unwrap()[0] >= kept, "resumed, not restarted");
    assert_eq!(sha_file(&dst), sha(&data));
    assert!(!part.exists());
    done(&s, &dir).await;
}

/// Keep both picks `name (1).ext`, then `(2)`, for remote and local targets.
#[tokio::test]
async fn keep_both_picks_a_free_name() {
    let Some(_slot) = gate().await else {
        return;
    };
    let (_c, s, dir) = scratch().await;
    assert_eq!(
        transfer::free_remote_name(&s, &dir, "r.txt", |_| false)
            .await
            .unwrap(),
        "r.txt"
    );
    put(&s, &format!("{dir}/r.txt"), b"1").await;
    assert_eq!(
        transfer::free_remote_name(&s, &dir, "r.txt", |_| false)
            .await
            .unwrap(),
        "r (1).txt"
    );
    put(&s, &format!("{dir}/r (1).txt"), b"1").await;
    assert_eq!(
        transfer::free_remote_name(&s, &dir, "r.txt", |_| false)
            .await
            .unwrap(),
        "r (2).txt"
    );
    done(&s, &dir).await;
}

#[tokio::test]
async fn filenames_with_spaces_unicode_newline() {
    let Some(_slot) = gate().await else {
        return;
    };
    let (_c, s, dir) = scratch().await;
    for n in ["a b", "ü", "x\ny"] {
        put(&s, &format!("{dir}/{n}"), n.as_bytes()).await;
    }
    let mut got: Vec<String> = s
        .list(&dir)
        .await
        .unwrap()
        .into_iter()
        .map(|e| e.name)
        .collect();
    got.sort();
    assert_eq!(got, ["a b", "x\ny", "ü"]);
    for n in ["a b", "ü", "x\ny"] {
        s.rename(&format!("{dir}/{n}"), &format!("{dir}/{n} 2"))
            .await
            .unwrap();
        assert_eq!(get(&s, &format!("{dir}/{n} 2")).await, n.as_bytes());
    }
    let mut got: Vec<String> = s
        .list(&dir)
        .await
        .unwrap()
        .into_iter()
        .map(|e| e.name)
        .collect();
    got.sort();
    assert_eq!(got, ["a b 2", "x\ny 2", "ü 2"]);
    done(&s, &dir).await;
}

/// Each dropped `Sftp` frees its channel: more sessions than sshd's `MaxSessions` (10) open
/// one after another on one connection.
#[tokio::test]
async fn dropped_sftp_sessions_free_their_channels() {
    let Some(_slot) = gate().await else {
        return;
    };
    let c = direct_conn().await;
    for i in 0..12 {
        let s = within(c.open_sftp())
            .await
            .unwrap_or_else(|e| panic!("session {i}: {e}"));
        s.home().await.unwrap();
        drop(s);
        // The close is sent from russh-sftp's own task.
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
}

// ---- SFTP that cannot start (fixture `oddsftp`, `ubuntu`) ----

use hopkeel_core::sftp::start::SftpFailure;

/// `user` (password = user name) on an `oddsftp` / `ubuntu` port; they share direct's host key.
fn odd_hop(host: &str, port: u16, user: &str) -> Hop {
    Hop {
        label: format!("odd{port}"),
        host: host.into(),
        port,
        username: user.into(),
        auth: ResolvedAuth::Password(secret(user)),
        ..hop(ResolvedAuth::Password(secret(user)))
    }
}

async fn odd_conn(port: u16, user: &str) -> Arc<Connection> {
    let (c, _) = within(Connection::connect(
        odd_hop("127.0.0.1", port, user),
        &known_with(vec![pin("127.0.0.1", port, &host_pub("direct"))]),
        Scripted::new(),
        Transport::Tcp,
    ))
    .await
    .unwrap_or_else(|e| panic!("connect to {port} as {user}: {e}"));
    Arc::new(c)
}

/// Opens SFTP on `c` and returns why it failed and how long that took.
async fn sftp_failure(c: &Arc<Connection>) -> (SftpFailure, Duration) {
    let t = std::time::Instant::now();
    match within(c.open_sftp()).await {
        Err(CoreError::SftpUnavailable { reason }) => (reason, t.elapsed()),
        Err(e) => panic!("not SftpUnavailable: {} {e}", e.kind()),
        Ok(_) => panic!("SFTP opened"),
    }
}

#[tokio::test]
async fn sftp_no_subsystem_is_named_at_once() {
    let Some(_slot) = gate().await else {
        return;
    };
    let (r, took) = sftp_failure(&odd_conn(2231, "test").await).await;
    assert_eq!(r, SftpFailure::NoSubsystem { server: None });
    assert!(took < Duration::from_secs(2), "{took:?}");
}

#[tokio::test]
async fn sftp_missing_server_program_closes_at_start() {
    let Some(_slot) = gate().await else {
        return;
    };
    let (r, took) = sftp_failure(&odd_conn(2232, "test").await).await;
    assert!(
        matches!(r, SftpFailure::ClosedAtStart { server: None, exit: Some(n) } if n != 0),
        "{r:?}"
    );
    assert!(took < Duration::from_secs(2), "{took:?}");
}

/// The owner's case: the subsystem is accepted, then it exits 1 with no output and closes.
#[tokio::test]
async fn sftp_accepted_then_exit_carries_the_status() {
    let Some(_slot) = gate().await else {
        return;
    };
    let (r, took) = sftp_failure(&odd_conn(2236, "test").await).await;
    assert_eq!(
        r,
        SftpFailure::ClosedAtStart {
            server: None,
            exit: Some(1)
        }
    );
    assert_eq!(
        r.to_string(),
        "The server closed SFTP as soon as it started (exit status 1). Its sftp-server program may be missing (check the `Subsystem sftp` path), or a ForceCommand may block SFTP."
    );
    assert!(took < Duration::from_secs(2), "{took:?}");
}

#[tokio::test]
async fn sftp_chatty_login_shell_is_quoted() {
    let Some(_slot) = gate().await else {
        return;
    };
    let (r, _) = sftp_failure(&odd_conn(2233, "chatty").await).await;
    assert_eq!(
        r,
        SftpFailure::ShellPrinted {
            line: "Welcome to chatty".into()
        }
    );
}

#[tokio::test]
async fn sftp_force_command_output_is_quoted() {
    let Some(_slot) = gate().await else {
        return;
    };
    let (r, _) = sftp_failure(&odd_conn(2234, "test").await).await;
    assert_eq!(
        r,
        SftpFailure::ShellPrinted {
            line: "forced-command-output".into()
        }
    );
}

#[tokio::test]
async fn sftp_refused_channel_names_max_sessions() {
    let Some(_slot) = gate().await else {
        return;
    };
    let c = odd_conn(2235, "test").await;
    let _sh = shell(&c).await;
    let (r, _) = sftp_failure(&c).await;
    assert_eq!(r, SftpFailure::ChannelRefused);
}

/// The external sftp-server behind a quiet shell works, and keeps working past many packets.
#[tokio::test]
async fn sftp_external_server_with_quiet_shell_opens() {
    let Some(_slot) = gate().await else {
        return;
    };
    let c = odd_conn(2233, "test").await;
    let s = within(c.open_sftp()).await.unwrap();
    assert_eq!(s.home().await.unwrap(), "/home/test");
    let dir = format!("/home/test/it-{}", EntityId::new());
    s.mkdir(&dir).await.unwrap();
    let data = random(MIB8);
    put(&s, &format!("{dir}/f"), &data).await;
    assert!(get(&s, &format!("{dir}/f")).await == data);
    done(&s, &dir).await;
}

/// Stock Ubuntu 24.04 (external `/usr/lib/openssh/sftp-server`, bash): opens beside a shell.
#[tokio::test]
async fn sftp_stock_ubuntu_opens_beside_a_shell() {
    let Some(_slot) = gate().await else {
        return;
    };
    let c = odd_conn(2241, "test").await;
    let _sh = shell(&c).await;
    let s = within(c.open_sftp()).await.unwrap();
    assert_eq!(s.home().await.unwrap(), "/home/test");
    assert!(
        c.server_id()
            .is_some_and(|b| b.starts_with("SSH-2.0-OpenSSH_")),
        "{:?}",
        c.server_id()
    );
}

/// Ubuntu with a `Subsystem sftp` path that does not exist: the message the owner should see.
#[tokio::test]
async fn sftp_ubuntu_missing_server_program_closes_at_start() {
    let Some(_slot) = gate().await else {
        return;
    };
    let (r, took) = sftp_failure(&odd_conn(2242, "test").await).await;
    let SftpFailure::ClosedAtStart {
        server: None,
        exit: Some(n),
    } = r
    else {
        panic!("{r:?}")
    };
    assert_eq!(
        r.to_string(),
        format!("The server closed SFTP as soon as it started (exit status {n}). Its sftp-server program may be missing (check the `Subsystem sftp` path), or a ForceCommand may block SFTP.")
    );
    assert!(took < Duration::from_secs(2), "{took:?}");
}

/// Over a jump host: the target's SFTP opens, and its failure is classified the same way.
#[tokio::test]
async fn sftp_over_a_jump_route() {
    let Some(_slot) = shared_route().await else {
        return;
    };
    let known = known_with(vec![
        pin("127.0.0.1", 2202, &host_pub("bastion1")),
        pin("oddsftp", 2233, &host_pub("direct")),
    ]);
    for (user, ok) in [("test", true), ("chatty", false)] {
        let pool = ConnectionPool::new();
        let hops = vec![
            key_hop("bastion1", "127.0.0.1", 2202),
            odd_hop("oddsftp", 2233, user),
        ];
        let (c, _) = connect_route(&pool, hops, &known, Scripted::new()).await;
        let c = c.unwrap();
        let r = within(c.open_sftp()).await;
        if ok {
            assert_eq!(r.unwrap().home().await.unwrap(), "/home/test");
        } else {
            assert!(
                matches!(&r, Err(CoreError::SftpUnavailable { reason: SftpFailure::ShellPrinted { line } }) if line == "Welcome to chatty"),
                "{:?}",
                r.err()
            );
        }
    }
}

/// SFTP on a connection that has ended is `Lost`, not a server fault.
#[tokio::test]
async fn sftp_on_a_closed_connection_is_lost() {
    let Some(_slot) = gate().await else {
        return;
    };
    let relay = Relay::start().await;
    let (c, s) = relay.sftp().await;
    (relay.cutter())();
    within(c.closed()).await;
    let e = within(s.home()).await.unwrap_err();
    assert!(
        matches!(
            e,
            CoreError::SftpUnavailable {
                reason: SftpFailure::Lost
            }
        ),
        "{} {e}",
        e.kind()
    );
    let e = within(c.open_sftp()).await.err().unwrap();
    assert!(
        matches!(
            e,
            CoreError::SftpUnavailable {
                reason: SftpFailure::Lost
            }
        ),
        "{} {e}",
        e.kind()
    );
}

/// A TCP relay to `direct` that a test can cut: a real connection drop, not a cancel.
struct Relay {
    port: u16,
    conns: Arc<Mutex<Vec<tokio::task::AbortHandle>>>,
    accept: tokio::task::JoinHandle<()>,
}

impl Relay {
    async fn start() -> Relay {
        let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = l.local_addr().unwrap().port();
        let conns: Arc<Mutex<Vec<tokio::task::AbortHandle>>> = Arc::default();
        let c = conns.clone();
        let accept = tokio::spawn(async move {
            while let Ok((mut a, _)) = l.accept().await {
                let t = tokio::spawn(async move {
                    let mut b = tokio::net::TcpStream::connect(("127.0.0.1", 2201))
                        .await
                        .unwrap();
                    let _ = tokio::io::copy_bidirectional(&mut a, &mut b).await;
                });
                c.lock().unwrap().push(t.abort_handle());
            }
        });
        Relay {
            port,
            conns,
            accept,
        }
    }

    /// Drops every relayed connection, both sockets.
    fn cutter(&self) -> impl Fn() + Send + Sync + 'static {
        let c = self.conns.clone();
        move || c.lock().unwrap().drain(..).for_each(|h| h.abort())
    }

    async fn sftp(&self) -> (Arc<Connection>, Sftp) {
        let tcp = tokio::net::TcpStream::connect(("127.0.0.1", self.port))
            .await
            .unwrap();
        let (c, _) = within(Connection::connect(
            hop(ResolvedAuth::Password(secret("test"))),
            &known(Some(host_pub("direct"))),
            Scripted::new(),
            Transport::Stream(Box::new(tcp)),
        ))
        .await
        .unwrap();
        let c = Arc::new(c);
        let s = within(c.open_sftp()).await.unwrap();
        (c, s)
    }
}

impl Drop for Relay {
    fn drop(&mut self) {
        self.accept.abort();
        (self.cutter())();
    }
}

/// Cuts the relay from the progress callback once half is done.
fn half_then_cut(relay: &Relay) -> impl Fn(u64, u64) {
    let (cut, once) = (relay.cutter(), AtomicBool::new(false));
    move |d, t| {
        if d >= t / 2 && !once.swap(true, Ordering::SeqCst) {
            cut();
        }
    }
}

#[tokio::test]
async fn upload_resumes_after_connection_drop() {
    let Some(_slot) = gate().await else {
        return;
    };
    let relay = Relay::start().await;
    let (_c, s) = relay.sftp().await;
    let dir = format!("{}/it-{}", s.home().await.unwrap(), EntityId::new());
    s.mkdir(&dir).await.unwrap();
    let data = random(MIB8);
    let local = tempfile::tempdir().unwrap();
    let src = local.path().join("up.bin");
    std::fs::write(&src, &data).unwrap();
    let remote = format!("{dir}/up.bin");
    let r = bulk(transfer::upload(
        &s,
        &src,
        &remote,
        CancellationToken::new(),
        half_then_cut(&relay),
    ))
    .await;
    assert!(r.is_err(), "the connection was cut");
    drop(s);
    let (_c, s) = relay.sftp().await;
    let part = s.stat(&format!("{remote}.part")).await.unwrap().unwrap();
    assert!(part.size > 0 && part.size < MIB8 as u64, "{}", part.size);
    assert!(s.stat(&remote).await.unwrap().is_none());
    let seen = Arc::new(Mutex::new(vec![]));
    let sn = seen.clone();
    bulk(transfer::upload(
        &s,
        &src,
        &remote,
        CancellationToken::new(),
        move |d, _| sn.lock().unwrap().push(d),
    ))
    .await
    .unwrap();
    assert!(
        seen.lock().unwrap()[0] >= part.size,
        "resumed, not restarted"
    );
    assert_eq!(sha(&get(&s, &remote).await), sha(&data));
    assert!(s.stat(&format!("{remote}.part")).await.unwrap().is_none());
    done(&s, &dir).await;
}

#[tokio::test]
async fn download_resumes_after_connection_drop() {
    let Some(_slot) = gate().await else {
        return;
    };
    let relay = Relay::start().await;
    let (_c, s) = relay.sftp().await;
    let dir = format!("{}/it-{}", s.home().await.unwrap(), EntityId::new());
    s.mkdir(&dir).await.unwrap();
    let data = random(MIB8);
    let remote = format!("{dir}/down.bin");
    put(&s, &remote, &data).await;
    let local = tempfile::tempdir().unwrap();
    let dst = local.path().join("down.bin");
    let part = local.path().join("down.bin.part");
    let r = bulk(transfer::download(
        &s,
        &remote,
        &dst,
        CancellationToken::new(),
        half_then_cut(&relay),
    ))
    .await;
    assert!(r.is_err(), "the connection was cut");
    drop(s);
    let kept = std::fs::metadata(&part).unwrap().len();
    assert!(kept > 0 && kept < MIB8 as u64, "{kept}");
    assert!(!dst.exists());
    let (_c, s) = relay.sftp().await;
    let seen = Arc::new(Mutex::new(vec![]));
    let sn = seen.clone();
    bulk(transfer::download(
        &s,
        &remote,
        &dst,
        CancellationToken::new(),
        move |d, _| sn.lock().unwrap().push(d),
    ))
    .await
    .unwrap();
    assert!(seen.lock().unwrap()[0] >= kept, "resumed, not restarted");
    assert_eq!(sha_file(&dst), sha(&data));
    assert!(!part.exists());
    done(&s, &dir).await;
}

// ---- Installing keys (Task 18) ----

/// These tests rewrite the fixture user `keys`'s authorized_keys (no other test signs in as it);
/// remove's read-then-move would drop a concurrent append, so they take turns.
static KEYS_FILE: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

/// A throwaway key: its private text and canonical public line.
fn throwaway() -> (SecretString, String) {
    let k =
        ssh_key::PrivateKey::random(&mut ssh_key::rand_core::OsRng, ssh_key::Algorithm::Ed25519)
            .unwrap();
    let text = k.to_openssh(ssh_key::LineEnding::LF).unwrap();
    let line =
        hopkeel_core::keys_install::canonical(&k.public_key().to_openssh().unwrap()).unwrap();
    (secret(&text), line)
}

fn keys_hop(auth: ResolvedAuth) -> Hop {
    Hop {
        username: "keys".into(),
        ..hop(auth)
    }
}

fn fixture_auth() -> ResolvedAuth {
    ResolvedAuth::Key {
        private_key: client_key("id_ed25519"),
        passphrase: None,
    }
}

async fn as_keys(auth: ResolvedAuth) -> hopkeel_core::Result<Arc<Connection>> {
    within(ConnectionPool::new().connect_fresh(
        vec![keys_hop(auth)],
        &known(Some(host_pub("direct"))),
        Scripted::new(),
        &ConnLog::off(),
    ))
    .await
}

async fn authorized_keys(c: &Connection) -> String {
    let o = within(c.exec_run("cat .ssh/authorized_keys", 1 << 20, T))
        .await
        .unwrap();
    assert_eq!(o.exit, Some(0));
    String::from_utf8(o.output).unwrap()
}

fn count(file: &str, line: &str) -> usize {
    file.lines().filter(|l| *l == line).count()
}

#[tokio::test]
async fn install_adds_once() {
    let Some(_slot) = gate().await else {
        return;
    };
    let _file = KEYS_FILE.lock().await;
    let c = as_keys(fixture_auth()).await.unwrap();
    let (text, line) = throwaway();
    // Not yet installed: the new key alone is refused.
    let refused = as_keys(ResolvedAuth::Key {
        private_key: text.clone(),
        passphrase: None,
    })
    .await;
    assert!(
        matches!(refused, Err(CoreError::AuthFailed { .. })),
        "{:?}",
        refused.err()
    );
    use hopkeel_core::keys_install::{install, remove, InstallOutcome};
    assert_eq!(
        within(install(&c, &line)).await.unwrap(),
        InstallOutcome::Added
    );
    assert_eq!(
        within(install(&c, &line)).await.unwrap(),
        InstallOutcome::AlreadyPresent
    );
    let file = authorized_keys(&c).await;
    assert_eq!(count(&file, &line), 1, "{file}");
    let o = within(c.exec_run("stat -c %a .ssh .ssh/authorized_keys", 1024, T))
        .await
        .unwrap();
    assert_eq!(String::from_utf8_lossy(&o.output), "700\n600\n");
    // The new key now signs in on its own.
    let fresh = as_keys(ResolvedAuth::Key {
        private_key: text,
        passphrase: None,
    })
    .await
    .unwrap();
    let who = within(fresh.exec_run("whoami", 1024, T)).await.unwrap();
    assert_eq!(who.output, b"keys\n");
    // Cleanup: the fixture user's file is back as it was.
    assert!(within(remove(&c, &line)).await.unwrap());
    assert_eq!(count(&authorized_keys(&c).await, &line), 0);
}

#[tokio::test]
async fn remove_drops_only_that_line() {
    let Some(_slot) = gate().await else {
        return;
    };
    let _file = KEYS_FILE.lock().await;
    use hopkeel_core::keys_install::{install, remove};
    let c = as_keys(fixture_auth()).await.unwrap();
    let before = authorized_keys(&c).await;
    let ((_, a), (_, b)) = (throwaway(), throwaway());
    within(install(&c, &a)).await.unwrap();
    within(install(&c, &b)).await.unwrap();
    assert!(within(remove(&c, &a)).await.unwrap());
    let after = authorized_keys(&c).await;
    assert_eq!(after, format!("{before}{b}\n"), "only a's line went");
    assert!(!within(remove(&c, &a)).await.unwrap(), "already gone");
    // The fixture key still signs in.
    as_keys(fixture_auth()).await.unwrap();
    assert!(within(remove(&c, &b)).await.unwrap());
    assert_eq!(authorized_keys(&c).await, before);
}

/// A rotation's verify must prove the new key: a pooled connection to the same user@host (with the
/// old key) must never satisfy it, on a direct host or at the end of a route.
#[tokio::test]
async fn fresh_dial_is_not_satisfied_by_the_pool() {
    let Some((_r, _slot)) = shared_route().await else {
        return;
    };
    let known = known_route(host_pub("bastion2"));
    let pool = ConnectionPool::new();
    let (pooled, _) = connect_route(&pool, route(3), &known, Scripted::new()).await;
    let pooled = pooled.unwrap();
    let (stranger, _) = throwaway();
    let mut hops = route(3);
    hops[2].auth = ResolvedAuth::Key {
        private_key: stranger,
        passphrase: None,
    };
    let r = timeout(
        LONG,
        pool.connect_fresh(hops, &known, Scripted::new(), &ConnLog::off()),
    )
    .await
    .unwrap();
    assert!(
        matches!(r, Err(CoreError::AuthFailed { .. })),
        "{:?}",
        r.err()
    );
    // The same route with good credentials dials a new last hop over the pooled prefix.
    let fresh = timeout(
        LONG,
        pool.connect_fresh(route(3), &known, Scripted::new(), &ConnLog::off()),
    )
    .await
    .unwrap()
    .unwrap();
    assert!(!Arc::ptr_eq(&fresh, &pooled));
    let o = within(fresh.exec_run("hostname", 1024, T)).await.unwrap();
    assert_eq!(o.output, b"target\n");
}
