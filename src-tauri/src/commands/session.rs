//! Connecting and interactive shell sessions.
use std::collections::{BTreeMap, HashMap};
use std::future::Future;
use std::sync::{Arc, Mutex};

use hopkeel_core::model::KnownHostEntry;
use hopkeel_core::model::{EnvValue, TerminalPrefs};
use hopkeel_core::ssh::chain::build_hops;
use hopkeel_core::ssh::known_hosts::KnownHosts;
use hopkeel_core::ssh::os_detect::OsInfo;
use hopkeel_core::ssh::{
    ChainProgress, CloseReason, ConnLog, Connection, Hop, HopState, LogLevel, LogLine, Prompter,
    PtyRequest, ResolvedAuth, ShellEvent,
};
use hopkeel_core::CoreError;
use secrecy::SecretString;
use serde::Serialize;
use specta::Type;
use tauri::ipc::Channel;
use tauri::{AppHandle, Emitter as _, State};
use tokio::sync::mpsc;

use super::prompt::{PromptRequest, PROMPT_EVENT};
use crate::error::{AppError, Result};
use crate::state::{blocking, guard, parse_id, AppState, Emitter, RouteTarget, Session, Shell};

const DEFAULT_TERM: &str = "xterm-256color";

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Type)]
#[serde(tag = "type", content = "data")]
pub enum HopStateDto {
    Connecting,
    Authenticating,
    Up,
    Failed(String),
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Type)]
pub struct ChainProgressDto {
    pub hop_index: u32,
    pub label: String,
    pub state: HopStateDto,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Type)]
#[serde(tag = "type", content = "data")]
pub enum SessionEvent {
    Progress(ChainProgressDto),
    /// Exit status; None when the remote process died from a signal.
    Exit(Option<u32>),
    /// Some(reason) when the connection was lost rather than the shell closed.
    Closed(Option<CloseReasonDto>),
    /// Something went wrong that does not end the session (never secret).
    Warning(String),
    /// The remote OS, probed once after the shell opened. Never sent when detection fails.
    OsDetected(OsInfoDto),
    /// One step of this attempt's connection log: sanitised, capped and never secret.
    Log {
        /// Milliseconds since the attempt started.
        at_ms: u32,
        /// The hop it is about (first hop 0), or none for the whole attempt.
        hop: Option<u32>,
        level: LogLevelDto,
        text: String,
    },
    /// Local terminal only: the foreground program's name, or null back at the shell. Sent only on
    /// change; sanitised and capped (32 chars) by the core. Untrusted text.
    Foreground {
        name: Option<String>,
    },
    /// Save output stopped on its own (a write failed); the text says why.
    SaveStopped(String),
    /// The quiet retry after a refused saved credential: one line each (never a value).
    SignIn(super::signin::SignInNote),
}

/// Why a session's connection ended (never secret).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Type)]
pub struct CloseReasonDto {
    pub reason: String,
    /// The hop whose loss ended the session (first hop 0), or none when no hop is to blame.
    pub hop: Option<u32>,
}

impl From<CloseReason> for CloseReasonDto {
    fn from(c: CloseReason) -> Self {
        Self {
            reason: c.reason,
            hop: c.hop.map(|h| u32::try_from(h).unwrap_or(u32::MAX)),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Type)]
pub enum LogLevelDto {
    Info,
    Warn,
    Error,
}

impl From<LogLine> for SessionEvent {
    fn from(l: LogLine) -> Self {
        Self::Log {
            at_ms: l.at_ms,
            hop: l.hop.map(|h| u32::try_from(h).unwrap_or(u32::MAX)),
            level: match l.level {
                LogLevel::Info => LogLevelDto::Info,
                LogLevel::Warn => LogLevelDto::Warn,
                LogLevel::Error => LogLevelDto::Error,
            },
            text: l.text,
        }
    }
}

/// Probed from the remote host: untrusted text, already filtered and capped by the core.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Type)]
pub struct OsInfoDto {
    pub id: String,
    pub id_like: Vec<String>,
    pub pretty: String,
    pub kernel: Option<String>,
    pub arch: Option<String>,
}

impl From<OsInfo> for OsInfoDto {
    fn from(o: OsInfo) -> Self {
        Self {
            id: o.id,
            id_like: o.id_like,
            pretty: o.pretty,
            kernel: o.kernel,
            arch: o.arch,
        }
    }
}

impl From<ChainProgress> for ChainProgressDto {
    fn from(p: ChainProgress) -> Self {
        Self {
            hop_index: u32::try_from(p.hop_index).unwrap_or(u32::MAX),
            label: p.label,
            state: match p.state {
                HopState::Connecting => HopStateDto::Connecting,
                HopState::Authenticating => HopStateDto::Authenticating,
                HopState::Up => HopStateDto::Up,
                HopState::Failed(m) => HopStateDto::Failed(m),
            },
        }
    }
}

pub type Sink<T> = Arc<dyn Fn(T) + Send + Sync>;

/// A running Save output (P96): the pump sends each output chunk, a thread strips it to plain text
/// and writes it. Only the output stream is fed, never what is typed, so text typed at a
/// hidden-echo prompt is never written. Dropping it (Stop, or the session going) ends the thread.
pub struct OutputSave {
    /// Each chunk travels with its share of `room`, given back once it is written.
    tx: std::sync::mpsc::Sender<(Vec<u8>, tokio::sync::OwnedSemaphorePermit)>,
    /// Bytes the writer may still be handed: `SAVE_BYTES` when it is caught up.
    room: Arc<tokio::sync::Semaphore>,
    done: std::thread::JoinHandle<()>,
    /// Upgradable while the writer thread runs (tests check it ends with the session).
    #[cfg_attr(
        not(all(test, unix)),
        expect(dead_code, reason = "read by the unix-only save tests")
    )]
    alive: std::sync::Weak<()>,
}

pub type SaveSlot = Arc<Mutex<Option<OutputSave>>>;

/// Output bytes queued for the writer at most. A full queue makes the session wait for room (up to
/// `STOP_WAIT`, riding out a writeback stall); a disk still not keeping up then stops the save,
/// rather than hold output in memory or hold the session longer.
const SAVE_BYTES: usize = 8 << 20;
/// How long output waits for room, and Stop for queued output to be written.
const STOP_WAIT: std::time::Duration = std::time::Duration::from_secs(2);
pub const SAVE_TOO_SLOW: &str = "Saving stopped: the disk couldn't keep up";

impl OutputSave {
    fn start(
        mut file: impl std::io::Write + Send + 'static,
        on_event: Sink<SessionEvent>,
    ) -> Result<Self> {
        let (tx, rx) = std::sync::mpsc::channel::<(Vec<u8>, tokio::sync::OwnedSemaphorePermit)>();
        let room = Arc::new(tokio::sync::Semaphore::new(SAVE_BYTES));
        let token = Arc::new(());
        let alive = Arc::downgrade(&token);
        let done = std::thread::Builder::new()
            .name("output-save".into())
            .spawn(move || {
                let _token = token;
                let (mut plain, mut out) = (hopkeel_core::plain_text::PlainText::default(), vec![]);
                // Each chunk's permit is dropped after its write: that room is free again.
                for (chunk, _room) in rx {
                    out.clear();
                    plain.feed(&chunk, &mut out);
                    if let Err(e) = file.write_all(&out) {
                        on_event(SessionEvent::SaveStopped(format!(
                            "Saving output stopped: {e}"
                        )));
                        return;
                    }
                }
            })
            .map_err(|e| AppError::new("Internal", e.to_string()))?;
        Ok(Self {
            tx,
            room,
            done,
            alive,
        })
    }

    /// Hands one output chunk to session's save, if it has one, waiting up to `STOP_WAIT` for
    /// room. Still no room: the save stops and says so (after the lock is released).
    async fn feed(slot: &SaveSlot, chunk: &[u8], on_event: &Sink<SessionEvent>) {
        let Some(room) = guard(slot).as_ref().map(|s| s.room.clone()) else {
            return;
        };
        let n = u32::try_from(chunk.len().min(SAVE_BYTES)).unwrap_or(u32::MAX);
        let permit = tokio::time::timeout(STOP_WAIT, room.clone().acquire_many_owned(n)).await;
        let slow = {
            let mut g = guard(slot);
            // Only the save this chunk waited for: a Stop or a new save meanwhile is left alone.
            let same = g.as_ref().is_some_and(|s| Arc::ptr_eq(&s.room, &room));
            match permit {
                _ if !same => false,
                Ok(Ok(p)) => {
                    // A failed send means the writer stopped on an error and said why.
                    if g.as_ref()
                        .is_some_and(|s| s.tx.send((chunk.to_vec(), p)).is_err())
                    {
                        g.take();
                    }
                    false
                }
                _ => g.take().is_some(),
            }
        };
        if slow {
            on_event(SessionEvent::SaveStopped(SAVE_TOO_SLOW.into()));
        }
    }

    /// Stops feeding it and waits, at most `STOP_WAIT`, until everything sent is written.
    async fn finish(self) {
        drop(self.tx);
        // Joined on a thread of its own, not the blocking pool: one stuck on a stalled disk must
        // not hold the runtime (or its shutdown).
        let (tx, rx) = tokio::sync::oneshot::channel();
        let done = self.done;
        let _ = std::thread::Builder::new()
            .name("output-save-stop".into())
            .spawn(move || {
                let _ = done.join();
                let _ = tx.send(());
            });
        let _ = tokio::time::timeout(STOP_WAIT, rx).await;
    }
}

/// Opens the file Save output writes to, checked as `export_hosts` checks its target (ruling 10):
/// absolute and at most `PATH_MAX`; not a symlink, folder or special file (a FIFO would hang the
/// open); outside Hopkeel's own data. Owner-only (0600), emptied only once it is known to be a
/// regular file.
pub(crate) fn open_save_file(
    protected: &[std::path::PathBuf],
    path: &str,
) -> Result<std::fs::File> {
    use super::sftp::{absolute, outside, resolve};
    let target = absolute(path)?;
    let choose = || {
        AppError::invalid(format!(
            "{path:?} is a symlink, folder or special file; choose a file"
        ))
    };
    if target.file_name().is_none() {
        return Err(AppError::invalid(format!("{path:?} is not a file path")));
    }
    if target.symlink_metadata().is_ok_and(|m| !m.is_file()) {
        return Err(choose());
    }
    outside(protected, &resolve(&target))?;
    let mut o = std::fs::OpenOptions::new();
    o.write(true).create(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt as _;
        o.mode(0o600)
            .custom_flags(nix::libc::O_NOFOLLOW | nix::libc::O_NONBLOCK);
    }
    let f = o
        .open(&target)
        .map_err(|e| AppError::new("Io", format!("could not open {}: {e}", target.display())))?;
    if !f.metadata()?.is_file() {
        return Err(choose());
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        f.set_permissions(std::fs::Permissions::from_mode(0o600))?;
    }
    f.set_len(0)?;
    Ok(f)
}

/// Terminal output sent as a raw IPC body: the UI's channel receives an `ArrayBuffer`
/// (read it with `new Uint8Array(buf)`), not a JSON number array.
pub struct RawBytes(pub Vec<u8>);

impl tauri::ipc::IpcResponse for RawBytes {
    fn body(self) -> tauri::Result<tauri::ipc::InvokeResponseBody> {
        Ok(tauri::ipc::InvokeResponseBody::Raw(self.0))
    }
}

impl specta::Type for RawBytes {
    fn definition(_: &mut specta::Types) -> specta::datatype::DataType {
        specta::datatype::DataType::Reference(specta_typescript::define("ArrayBuffer"))
    }
}

/// `[user@]host[:port]`, with `[v6addr]` brackets for IPv6. The user defaults to the OS
/// user and the port to 22.
pub fn parse_quick(s: &str) -> Result<(String, String, u16)> {
    let bad = || AppError::invalid(format!("expected user@host:port, got {s:?}"));
    if s.is_empty() || s.chars().any(char::is_whitespace) {
        return Err(bad());
    }
    let (user, rest) = match s.split_once('@') {
        Some((u, r)) => (u.to_owned(), r),
        None => (hopkeel_core::import::ssh_config::os_user(), s),
    };
    let (host, port) = match rest.strip_prefix('[') {
        Some(r) => {
            let (h, after) = r.split_once(']').ok_or_else(bad)?;
            match after {
                "" => (h, None),
                a => (h, Some(a.strip_prefix(':').ok_or_else(bad)?)),
            }
        }
        None => match rest.split_once(':') {
            Some((h, p)) => (h, Some(p)),
            None => (rest, None),
        },
    };
    if user.is_empty() || host.is_empty() || rest.contains('@') {
        return Err(bad());
    }
    let port = match port {
        None => 22,
        Some(p) => p.parse::<u16>().ok().filter(|p| *p != 0).ok_or_else(bad)?,
    };
    Ok((user, host.to_owned(), port))
}

/// Quick connect has no vault identity: signs in like `ssh user@host`.
pub(crate) fn quick_hop(user: &str, host: &str, port: u16) -> Hop {
    Hop {
        totp: None,
        proxy: None,
        agent_forward: false,
        label: format!("{user}@{host}"),
        host: host.into(),
        port,
        username: user.into(),
        identity: None,
        auth: ResolvedAuth::Default,
    }
}

/// Unacked output above which the pump stops pulling shell output. What happens to the
/// backlog then depends on the transport:
/// - SSH: it waits in the core's per-shell queue, whose 64 MiB cap closes the shell with
///   "output buffer overflow". The queue cannot push back instead, because russh runs every
///   channel of a connection (other tabs, jump routes, tunnels) on one session loop: blocking
///   it for one stalled tab would stall them all.
/// - Local: the pty reader blocks on its small bounded queue, the kernel's pty buffer fills
///   and the shell blocks on write. Nothing else shares that pipe, so nothing is closed or
///   dropped.
pub const HIGH_WATER: usize = 16 * 1024 * 1024;

/// Output sent to the webview that xterm has not yet written (acked via `session_ack`).
/// `Channel::send` never waits for JavaScript, so this is the only backpressure.
pub struct Credit(tokio::sync::watch::Sender<usize>);

impl Credit {
    pub fn new() -> Self {
        Self(tokio::sync::watch::channel(0).0)
    }
    pub(crate) fn sent(&self, n: usize) {
        self.0.send_modify(|u| *u += n);
    }
    /// Clamped at zero: the count comes from the webview.
    pub fn ack(&self, n: usize) {
        self.0.send_modify(|u| *u = u.saturating_sub(n));
    }
    pub(crate) async fn below_high_water(&self) {
        let _ = self.0.subscribe().wait_for(|u| *u <= HIGH_WATER).await;
    }
}

/// Forwards shell events to the UI, pausing while too much output is unacked. Always ends
/// with exactly one `Closed`. `probe` runs beside it on the same task: it starts once the shell
/// is up and never holds output back, and it is dropped (with its channel) when the session
/// ends, so `OsDetected` never follows `Closed`.
async fn forward(
    mut events: mpsc::Receiver<ShellEvent>,
    credit: Arc<Credit>,
    on_data: Sink<Vec<u8>>,
    on_event: Sink<SessionEvent>,
    probe: impl Future<Output = Option<OsInfo>>,
    save: Option<SaveSlot>,
) {
    let report = {
        let on_event = on_event.clone();
        async move {
            if let Some(os) = probe.await {
                on_event(SessionEvent::OsDetected(os.into()));
            }
            std::future::pending::<()>().await;
        }
    };
    tokio::pin!(report);
    loop {
        let next = async {
            credit.below_high_water().await;
            events.recv().await
        };
        let ev = tokio::select! {
            () = &mut report => continue,
            ev = next => ev,
        };
        let Some(ev) = ev else { break };
        match ev {
            ShellEvent::Data(b) => {
                if let Some(save) = &save {
                    OutputSave::feed(save, &b, &on_event).await;
                }
                credit.sent(b.len());
                on_data(b.to_vec());
            }
            ShellEvent::Exit(c) => on_event(SessionEvent::Exit(c)),
            ShellEvent::Foreground(name) => on_event(SessionEvent::Foreground { name }),
            ShellEvent::Closed(r) => return on_event(SessionEvent::Closed(r.map(Into::into))),
        }
    }
    // The stream just ended.
    on_event(SessionEvent::Closed(None));
}

#[derive(Clone)]
enum Target {
    Host(hopkeel_core::model::EntityId),
    Quick(String, String, u16),
}

/// Everything `connect` reads from disk before dialing.
struct Prepared {
    hops: Vec<Hop>,
    terminal: Option<TerminalPrefs>,
    env: BTreeMap<String, SecretString>,
    known: KnownHosts,
    /// The host's or a folder's OS-probe override; `None` leaves it to the app setting.
    detect_os: Option<bool>,
    agent_forward: bool,
}

/// A tab connect that can be cancelled: `cancelled` silences its prompts, `stop` ends its dial.
#[derive(Default)]
pub struct Dial {
    cancelled: std::sync::atomic::AtomicBool,
    stop: tokio::sync::Notify,
}

/// Cancels kept for attempts not yet registered, oldest dropped first.
const EARLY_CANCELS: usize = 1024;

/// Tab connects by attempt id: those dialing, and cancels that arrived before their connect (the
/// two IPC calls race: StrictMode's double mount, a pane closed right after opening).
#[derive(Default)]
pub struct DialTable {
    live: HashMap<String, Arc<Dial>>,
    early: std::collections::VecDeque<String>,
}

pub type Dials = Mutex<DialTable>;

fn cancelled() -> AppError {
    AppError::new("Cancelled", "connect cancelled")
}

/// An attempt id is the UI's (`crypto.randomUUID()`): short, ASCII letters, digits and dashes.
fn check_attempt(id: &str) -> Result<()> {
    if id.is_empty() || id.len() > 64 || !id.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
    {
        return Err(AppError::invalid("not an attempt id"));
    }
    Ok(())
}

/// Tags an attempt's prompts with its id and drops any asked after it was cancelled.
struct AttemptEmitter {
    inner: Arc<dyn Emitter>,
    attempt: String,
    dial: Arc<Dial>,
}

impl Emitter for AttemptEmitter {
    fn prompt(&self, req: &PromptRequest) {
        if self
            .dial
            .cancelled
            .load(std::sync::atomic::Ordering::SeqCst)
        {
            return;
        }
        self.inner.prompt(&PromptRequest {
            attempt: Some(self.attempt.clone()),
            ..req.clone()
        });
    }
    fn tunnel(&self, s: &super::tunnels::TunnelStatus) {
        self.inner.tunnel(s);
    }
    fn untagged(&self) -> Option<Arc<dyn Emitter>> {
        Some(self.inner.clone())
    }
}

/// Forgets an attempt once its connect ends, however it ends.
struct Unregister<'a>(&'a Dials, String);

impl Drop for Unregister<'_> {
    fn drop(&mut self) {
        guard(self.0).live.remove(&self.1);
    }
}

impl AppState {
    /// `connect` as attempt `attempt`, which `cancel_connect` can stop at any point before it
    /// returns: the dial (and its pool slots and prompts) is dropped and the result is
    /// `Cancelled`, which the UI never retries. A session is registered only on a connect that
    /// was not cancelled (nothing is awaited between registering it and returning).
    #[expect(
        clippy::too_many_arguments,
        reason = "mirrors the connect command's IPC arguments one to one"
    )]
    pub async fn connect_attempt(
        self: &Arc<Self>,
        attempt: String,
        emitter: Arc<dyn Emitter>,
        host_id: Option<String>,
        quick: Option<String>,
        cols: u16,
        rows: u16,
        detect_os: bool,
        on_data: Sink<Vec<u8>>,
        on_event: Sink<SessionEvent>,
    ) -> Result<String> {
        check_attempt(&attempt)?;
        let dial = Arc::new(Dial::default());
        {
            let mut d = guard(&self.dials);
            if let Some(i) = d.early.iter().position(|e| *e == attempt) {
                d.early.remove(i);
                return Err(cancelled());
            }
            if d.live.contains_key(&attempt) {
                return Err(AppError::invalid("attempt already dialing"));
            }
            d.live.insert(attempt.clone(), dial.clone());
        }
        let _unregister = Unregister(&self.dials, attempt.clone());
        let emitter = Arc::new(AttemptEmitter {
            inner: emitter,
            attempt,
            dial: dial.clone(),
        });
        tokio::select! {
            biased;
            () = dial.stop.notified() => {
                // A host key accepted with "accept and save" before Cancel was explicit consent:
                // saved now, not by some later dial of another tab (its warning would land there).
                let pool = guard(&self.pool).clone();
                let quiet: Sink<SessionEvent> = Arc::new(|_| {});
                self.persist_or_warn(pool.take_new_host_keys(), &quiet).await;
                Err(cancelled())
            }
            r = self.connect(emitter, host_id, quick, cols, rows, detect_os, on_data, on_event) => r,
        }
    }

    /// Stops a dialing attempt. An attempt not registered yet is remembered, so its connect is
    /// refused when it arrives; one that already finished leaves a record that ages out.
    pub fn cancel_connect(&self, attempt: &str) -> Result<()> {
        check_attempt(attempt)?;
        let mut d = guard(&self.dials);
        if let Some(dial) = d.live.get(attempt) {
            dial.cancelled
                .store(true, std::sync::atomic::Ordering::SeqCst);
            // Stores a permit when the select has not polled yet.
            dial.stop.notify_one();
        } else {
            if d.early.len() == EARLY_CANCELS {
                d.early.pop_front();
            }
            d.early.push_back(attempt.to_owned());
        }
        Ok(())
    }
}

impl AppState {
    /// Saves host keys accepted with "accept and save", one per (host, port) and none
    /// already in the vault, in one commit.
    pub fn persist_host_keys(&self, entries: Vec<KnownHostEntry>) -> Result<()> {
        if entries.is_empty() {
            return Ok(());
        }
        // Before setup (a device pairing) there is no vault yet: held until it is paired.
        if self.app_status() == super::vault::AppStatus::Setup {
            self.pairings.hold_host_keys(entries);
            return Ok(());
        }
        self.with(|u| {
            let mut seen: Vec<(String, u16)> = u
                .vaults
                .personal()
                .known_hosts()
                .map(|e| (e.host.to_ascii_lowercase(), e.port))
                .collect();
            let fresh: Vec<KnownHostEntry> = entries
                .into_iter()
                .filter(|e| {
                    let k = (e.host.to_ascii_lowercase(), e.port);
                    !seen.contains(&k) && {
                        seen.push(k);
                        true
                    }
                })
                .collect();
            if fresh.is_empty() {
                return Ok(());
            }
            let names: Vec<String> = fresh
                .iter()
                .map(|e| format!("{}:{}", e.host, e.port))
                .collect();
            u.vaults.personal_mut().batch(
                |_: &()| format!("known_host: add {}", names.join(", ")),
                |v| {
                    fresh
                        .into_iter()
                        .try_for_each(|e| v.put_known_host(e).map(drop))
                },
            )?;
            Ok(())
        })
    }

    /// A failed save must not cost the user a live connection: warn and carry on. The
    /// commit runs on the blocking pool.
    pub async fn persist_or_warn(
        self: &Arc<Self>,
        entries: Vec<KnownHostEntry>,
        on_event: &Sink<SessionEvent>,
    ) {
        if entries.is_empty() {
            return;
        }
        if let Err(e) = blocking(self, move |s| s.persist_host_keys(entries)).await {
            on_event(SessionEvent::Warning(format!(
                "the accepted host key was not saved: {}",
                e.message
            )));
        }
    }

    /// Dials `hops`, forwarding progress, then persists any host keys accepted with
    /// AcceptAndSave, also when the dial failed (the core keeps a key accepted before an
    /// authentication failure).
    pub(crate) async fn dial(
        self: &Arc<Self>,
        hops: Vec<Hop>,
        known: &KnownHosts,
        prompter: Arc<dyn Prompter>,
        on_event: &Sink<SessionEvent>,
        log: &ConnLog,
    ) -> std::result::Result<Arc<Connection>, CoreError> {
        let pool = guard(&self.pool).clone();
        // The core reports Connecting only once it holds the hop's pool slot; a tab queued
        // behind another tab's prompt on a shared hop would otherwise show nothing.
        if let Some(h) = hops.first() {
            on_event(SessionEvent::Progress(ChainProgressDto {
                hop_index: 0,
                label: h.label.clone(),
                state: HopStateDto::Connecting,
            }));
        }
        let (tx, mut rx) = mpsc::channel::<ChainProgress>(3 * hops.len().max(1));
        let fwd = {
            let on_event = on_event.clone();
            tokio::spawn(async move {
                while let Some(p) = rx.recv().await {
                    on_event(SessionEvent::Progress(p.into()));
                }
            })
        };
        let res = pool.connect_chain(hops, known, prompter, tx, log).await;
        let _ = fwd.await;
        self.persist_or_warn(pool.take_new_host_keys(), on_event)
            .await;
        res
    }

    /// The synchronous part of `connect`: resolves the host, decrypts its secrets (age) and
    /// reads the known-hosts file. Run it through `blocking`.
    /// `log` gets a warning for a hop whose one-time-code key cannot be read.
    fn prepare(&self, target: &Target, log: &ConnLog) -> Result<Prepared> {
        let (hops, terminal, env, detect_os, agent_forward) = self.with(|u| match target {
            Target::Host(id) => {
                let vault = u.vaults.of_host(*id)?;
                let r = vault.resolve_host(*id)?;
                let hops = build_hops(vault, &u.keys, *id, log)?;
                // Sealed values are opened here and set like plain ones (P94); never logged.
                let mut env = BTreeMap::new();
                for (k, v) in r.env {
                    match v {
                        EnvValue::Plain(s) => {
                            env.insert(k, SecretString::from(s));
                        }
                        EnvValue::Sealed { sealed } => match vault.get_secret(sealed, &u.keys) {
                            Ok(s) => {
                                env.insert(k, s);
                            }
                            Err(_) => log.for_hop(hops.len().saturating_sub(1)).warn(format!(
                                "variable {k} not set: its sealed value can't be read"
                            )),
                        },
                    }
                }
                Ok((hops, r.terminal, env, r.detect_os, r.agent_forward))
            }
            Target::Quick(user, host, port) => Ok((
                vec![quick_hop(user, host, *port)],
                None,
                BTreeMap::new(),
                None,
                false,
            )),
        })?;
        let known = self.known_hosts()?;
        Ok(Prepared {
            hops,
            terminal,
            env,
            known,
            detect_os,
            agent_forward,
        })
    }

    /// Connects (`host_id` from the vault, or `quick` = `user@host:port`), opens a shell and
    /// starts pumping it. Returns the session id. `detect_os` is the Settings default for the OS
    /// probe; a host's or folder's override wins. When off, no exec channel is opened.
    #[expect(
        clippy::too_many_arguments,
        reason = "mirrors the connect command's IPC arguments one to one"
    )]
    pub async fn connect(
        self: &Arc<Self>,
        emitter: Arc<dyn Emitter>,
        host_id: Option<String>,
        quick: Option<String>,
        cols: u16,
        rows: u16,
        detect_os: bool,
        on_data: Sink<Vec<u8>>,
        on_event: Sink<SessionEvent>,
    ) -> Result<String> {
        let target = match (host_id, quick) {
            (Some(h), None) => Target::Host(parse_id(&h)?),
            (None, Some(q)) => {
                let (u, h, p) = parse_quick(&q)?;
                Target::Quick(u, h, p)
            }
            _ => return Err(AppError::invalid("give either host_id or quick")),
        };
        // Lives only for this attempt: the UI keeps the lines in memory, nothing persists them.
        let log = {
            let on_event = on_event.clone();
            ConnLog::new(move |l| on_event(l.into()))
        };
        let Prepared {
            hops,
            terminal,
            env,
            known,
            detect_os: os_override,
            agent_forward,
        } = {
            let (t, l) = (target.clone(), log.clone());
            blocking(self, move |s| s.prepare(&t, &l)).await?
        };
        let term = terminal.as_ref().and_then(|t| t.term.clone());
        let prompter: Arc<dyn Prompter> = Arc::new(self.prompter(emitter.clone()));
        let last = log.for_hop(hops.len().saturating_sub(1));
        let conn = match &target {
            Target::Host(h) => {
                self.dial_host(*h, hops, &known, prompter, &emitter, &on_event, &log)
                    .await?
            }
            Target::Quick(..) => self.dial(hops, &known, prompter, &on_event, &log).await?,
        };
        let term = term.unwrap_or_else(|| DEFAULT_TERM.into());
        let pty = format!("pty {term} {cols}×{rows}");
        let mut shell = match conn
            .open_shell(PtyRequest {
                cols,
                rows,
                term,
                env,
                agent_forward,
            })
            .await
        {
            Ok(sh) => sh,
            Err(e) => {
                last.error(format!("{pty} · shell failed ({}): {e}", e.kind()));
                return Err(e.into());
            }
        };
        last.info(format!("{pty} · shell open"));
        if let Target::Host(h) = target {
            // Best effort: a failed write must not fail a live session. Recorded before the session
            // is registered, so nothing is awaited between registering it and returning its id
            // (a dropped connect future must not leave a registered session behind), and before
            // the UI's refresh on markUp reads the recent list.
            let _ = blocking(self, move |s| s.record_recent(&h.to_string())).await;
        }
        let events = std::mem::replace(&mut shell.events, mpsc::channel(1).1);
        let probe = {
            let conn = conn.clone();
            let on = os_override.unwrap_or(detect_os);
            async move {
                if on {
                    conn.detect_os().await
                } else {
                    None
                }
            }
        };
        let shell = Shell::Ssh {
            conn,
            shell: Arc::new(shell),
        };
        let host = match target {
            Target::Host(h) => Some(h),
            Target::Quick(..) => None,
        };
        let id = self.register(shell, events, on_data, on_event, probe, host)?;
        if let Some(h) = host {
            // Tunnel prompts belong to no tab's attempt (they outlive it).
            self.auto_start(emitter.untagged().unwrap_or(emitter), h);
        }
        Ok(id)
    }

    /// `dial` for vault host `host`, with the quiet retry when a saved credential is refused
    /// (`signin`): its vault is synced the background way (no credential helper, no prompt) and
    /// the host resolved again; a changed credential gets one more dial.
    #[expect(
        clippy::too_many_arguments,
        reason = "dial's inputs plus the host and the emitter the sync round needs"
    )]
    async fn dial_host(
        self: &Arc<Self>,
        host: hopkeel_core::model::EntityId,
        hops: Vec<Hop>,
        known: &KnownHosts,
        prompter: Arc<dyn Prompter>,
        emitter: &Arc<dyn Emitter>,
        on_event: &Sink<SessionEvent>,
        log: &ConnLog,
    ) -> std::result::Result<Arc<Connection>, CoreError> {
        let Ok((vault, vault_name, label)) = self.with(|u| {
            let v = u.vaults.of_host(host)?;
            let label = v.host(host).map(|h| h.label.clone()).unwrap_or_default();
            Ok((v.id(), v.name().to_owned(), label))
        }) else {
            return self.dial(hops, known, prompter, on_event, log).await;
        };
        // Each hop's label, identity and host (the route as `build_hops` laid it out).
        let route_hosts = self
            .with(|u| {
                Ok(hopkeel_core::ssh::chain::route_hosts(
                    u.vaults.of_host(host)?,
                    host,
                )?)
            })
            .unwrap_or_default();
        let ids: Vec<(
            String,
            Option<hopkeel_core::model::EntityId>,
            Option<hopkeel_core::model::EntityId>,
        )> = hops
            .iter()
            .enumerate()
            .map(|(i, h)| (h.label.clone(), h.identity, route_hosts.get(i).copied()))
            .collect();
        let note = {
            let on_event = on_event.clone();
            move |n| on_event(SessionEvent::SignIn(n))
        };
        let round_emitter = emitter.untagged().unwrap_or_else(|| emitter.clone());
        let route = super::signin::Route {
            hops,
            known: None,
            host: &label,
            vault: &vault_name,
        };
        super::signin::dial_with_retry(
            route,
            // The retry's known hosts are the refresh's own read (review round 1, I4).
            |h, fresh: Option<KnownHosts>| {
                let prompter = prompter.clone();
                async move {
                    let k = fresh.as_ref().unwrap_or(known);
                    self.dial(h, k, prompter, on_event, log).await
                }
            },
            || async move {
                // Any failure (offline, busy, needs sign-in) just means nothing new arrived.
                let _ = crate::sync_service::round(
                    self,
                    round_emitter,
                    vault,
                    crate::sync_service::Op::Background,
                )
                .await;
                #[cfg(test)]
                {
                    let hook = guard(&self.hooks.before_reprepare).clone();
                    if let Some(f) = hook {
                        f(self);
                    }
                }
                let (t, l) = (Target::Host(host), log.clone());
                blocking(self, move |s| s.prepare(&t, &l))
                    .await
                    .ok()
                    .map(|p| (p.hops, Some(p.known)))
            },
            |kind, hop| async move {
                let refusing = ids
                    .iter()
                    .find(|(l, _, _)| Some(l) == hop.as_ref())
                    .and_then(|(_, i, h)| h.map(|h| (*i, h)));
                blocking(self, move |s| Ok(s.credential_blame(host, kind, refusing)))
                    .await
                    .ok()
                    .flatten()
            },
            &note,
            i64::from(crate::sync_service::now_secs()),
        )
        .await
    }

    /// The SSH connection a feature should use: an open tab's, or a host dialled through the pool the way
    /// `connect` does (same prompter, strict host-key checking, new keys saved). The caller keeps the
    /// `Arc` for as long as it needs the route up, and shows the warning, if any, in its own view.
    pub async fn route(
        self: &Arc<Self>,
        emitter: Arc<dyn Emitter>,
        t: RouteTarget,
    ) -> Result<Routed> {
        match t {
            RouteTarget::Session(id) => match self.session_shell(&id)? {
                Shell::Ssh { conn, .. } => Ok(Routed {
                    conn,
                    warning: None,
                }),
                Shell::Local(_) => Err(AppError::invalid("This device has no SSH route")),
            },
            RouteTarget::Host(h) => {
                let target = Target::Host(parse_id(&h)?);
                let log = ConnLog::off();
                let Prepared { hops, known, .. } = {
                    let (t, l) = (target, log.clone());
                    blocking(self, move |s| s.prepare(&t, &l)).await?
                };
                let prompter: Arc<dyn Prompter> = Arc::new(self.prompter(emitter));
                // No tab shows progress here; a failed key save comes back as the warning.
                let warned = Arc::new(std::sync::Mutex::new(None));
                let sink: Sink<SessionEvent> = {
                    let w = warned.clone();
                    Arc::new(move |e| {
                        if let SessionEvent::Warning(m) = e {
                            *guard(&w) = Some(m);
                        }
                    })
                };
                let conn = self.dial(hops, &known, prompter, &sink, &log).await?;
                let warning = guard(&warned).take();
                Ok(Routed { conn, warning })
            }
        }
    }

    /// Dials vault host `host` signing in on its last hop with `auth` alone (no agent, no stored
    /// identity), over a connection made for this call and never pooled, so success proves `auth`
    /// itself (a key rotation's verify). Jump hosts come from the pool as usual; strict host-key
    /// checking and host-key saving as in `route`.
    pub(crate) async fn dial_fresh(
        self: &Arc<Self>,
        emitter: Arc<dyn Emitter>,
        host: &str,
        auth: ResolvedAuth,
    ) -> Result<Arc<Connection>> {
        let target = Target::Host(parse_id(host)?);
        let log = ConnLog::off();
        let Prepared {
            mut hops, known, ..
        } = {
            let l = log.clone();
            blocking(self, move |s| s.prepare(&target, &l)).await?
        };
        if let Some(last) = hops.last_mut() {
            last.auth = auth;
            last.identity = None;
            last.agent_forward = false;
        }
        let prompter: Arc<dyn Prompter> = Arc::new(self.prompter(emitter));
        let pool = guard(&self.pool).clone();
        let res = pool.connect_fresh(hops, &known, prompter, &log).await;
        let quiet: Sink<SessionEvent> = Arc::new(|_| {});
        self.persist_or_warn(pool.take_new_host_keys(), &quiet)
            .await;
        Ok(res?)
    }

    /// Starts pumping a shell's events and registers its session; returns the session id. Nothing
    /// is awaited, so a dropped caller never leaves a registered session behind.
    pub(crate) fn register(
        self: &Arc<Self>,
        shell: Shell,
        events: mpsc::Receiver<ShellEvent>,
        on_data: Sink<Vec<u8>>,
        on_event: Sink<SessionEvent>,
        probe: impl Future<Output = Option<OsInfo>> + Send + 'static,
        host: Option<hopkeel_core::model::EntityId>,
    ) -> Result<String> {
        let id = hopkeel_core::model::EntityId::new().to_string();
        let mut sessions = guard(&self.sessions);
        if guard(&self.inner).is_none() {
            return Err(AppError::locked());
        }
        let (all, sid, tunnels) = (self.sessions.clone(), id.clone(), self.tunnels.clone());
        let events_sink = on_event.clone();
        let credit = Arc::new(Credit::new());
        let c = credit.clone();
        let save: SaveSlot = Arc::default();
        let feeds = save.clone();
        let pump = tokio::spawn(async move {
            forward(events, c, on_data, on_event, probe, Some(feeds)).await;
            // Drops the session's shell (an SSH session's Arc<Connection>, letting the pool evict it).
            guard(&all).remove(&sid);
            release_host(&all, &tunnels, host);
        });
        // Still under the sessions lock, so the pump cannot remove before this insert.
        sessions.insert(
            id.clone(),
            Session {
                shell,
                pump,
                on_event: events_sink,
                credit,
                host,
                save,
            },
        );
        Ok(id)
    }

    pub(crate) fn session_shell(&self, id: &str) -> Result<Shell> {
        guard(&self.sessions)
            .get(id)
            .map(|s| s.shell.clone())
            .ok_or_else(|| AppError::not_found("session"))
    }

    pub async fn session_write(&self, id: String, data: Vec<u8>) -> Result<()> {
        self.session_shell(&id)?.write(&data).await
    }

    /// The UI has written `bytes` more of this session's output.
    pub fn session_ack(&self, id: &str, bytes: u32) -> Result<()> {
        guard(&self.sessions)
            .get(id)
            .ok_or_else(|| AppError::not_found("session"))?
            .credit
            .ack(bytes as usize);
        Ok(())
    }

    pub async fn session_resize(&self, id: String, cols: u16, rows: u16) -> Result<()> {
        self.session_shell(&id)?.resize(cols, rows).await
    }

    /// Save output (P96): writes session `id`'s output from now on, as plain text, to `path` (a file
    /// the user picked; created or replaced), until `stop_output_save` or the session ends. A save
    /// already running for it stops first.
    pub async fn start_output_save(self: &Arc<Self>, id: String, path: String) -> Result<()> {
        let (slot, on_event) = {
            let sessions = guard(&self.sessions);
            let s = sessions
                .get(&id)
                .ok_or_else(|| AppError::not_found("session"))?;
            (s.save.clone(), s.on_event.clone())
        };
        let file = blocking(self, move |s| {
            open_save_file(&super::sftp::protected(&s.paths), &path)
        })
        .await?;
        let old = guard(&slot).replace(OutputSave::start(file, on_event)?);
        if let Some(old) = old {
            old.finish().await;
        }
        Ok(())
    }

    /// The running save's writer-thread token, for tests that check the thread ends.
    #[cfg(all(test, unix))]
    pub(crate) fn save_alive(&self, id: &str) -> Option<std::sync::Weak<()>> {
        let slot = guard(&self.sessions).get(id)?.save.clone();
        let alive = guard(&slot).as_ref().map(|s| s.alive.clone());
        alive
    }

    /// Stops session `id`'s Save output once everything received so far is written.
    pub async fn stop_output_save(&self, id: String) -> Result<()> {
        let slot = guard(&self.sessions)
            .get(&id)
            .map(|s| s.save.clone())
            .ok_or_else(|| AppError::not_found("session"))?;
        let save = guard(&slot)
            .take()
            .ok_or_else(|| AppError::not_found("this session is not saving its output"))?;
        save.finish().await;
        Ok(())
    }

    /// Ends the session at once and delivers `Closed(None)`; its connection is released.
    pub async fn session_close(&self, id: String) -> Result<()> {
        let s = guard(&self.sessions)
            .remove(&id)
            .ok_or_else(|| AppError::not_found("session"))?;
        let host = s.host;
        s.end().await;
        release_host(&self.sessions, &self.tunnels, host);
        Ok(())
    }
}

/// What `route` hands a feature: the connection, and a warning to show beside it.
pub struct Routed {
    pub conn: Arc<Connection>,
    /// "the accepted host key was not saved: …"
    pub warning: Option<String>,
}

/// After a session of `host` went: with no other session of it left, its auto-started tunnels stop
/// (in the background; each reports `stopped`).
fn release_host(
    sessions: &std::sync::Mutex<std::collections::HashMap<String, Session>>,
    tunnels: &Arc<super::tunnels::TunnelManager>,
    host: Option<hopkeel_core::model::EntityId>,
) {
    let Some(h) = host else { return };
    if guard(sessions).values().any(|s| s.host == Some(h)) {
        return;
    }
    let taken = tunnels.take_auto(h);
    tokio::spawn(taken.finish());
}

pub(crate) struct AppEmitter(pub AppHandle);

impl Emitter for AppEmitter {
    fn prompt(&self, req: &PromptRequest) {
        let _ = self.0.emit(PROMPT_EVENT, req);
    }
    fn tunnel(&self, s: &super::tunnels::TunnelStatus) {
        let _ = self.0.emit(super::tunnels::TUNNEL_EVENT, s);
    }
    fn vault(&self, p: &super::vaults::VaultProgress) {
        let _ = self.0.emit(super::vaults::VAULT_EVENT, p);
    }
    fn sync(&self, e: &crate::sync_service::SyncEvent) {
        let _ = self.0.emit(crate::sync_service::SYNC_EVENT, e);
    }
    fn reencrypt(&self, e: &super::members::ReencryptEvent) {
        let _ = self.0.emit(super::members::REENCRYPT_EVENT, e);
    }
    fn join(&self, e: &super::invites::JoinEvent) {
        let _ = self.0.emit(super::invites::JOIN_EVENT, e);
    }
    fn pairing(&self, e: &super::devices::PairingEvent) {
        let _ = self.0.emit(super::devices::PAIRING_EVENT, e);
    }
    fn recovery_changed(&self, e: &super::vaults::RecoveryChangedEvent) {
        let _ = self.0.emit(super::vaults::RECOVERY_EVENT, e);
    }
    fn nearby(&self, e: &super::nearby::NearbyEvent) {
        let _ = self.0.emit(super::nearby::NEARBY_EVENT, e);
    }
    fn guac(&self, e: &super::guac::GuacEvent) {
        // The main window only: never the sign-in window, whatever it is showing.
        let _ = tauri::Emitter::emit_to(&self.0, "main", super::guac::GUAC_EVENT, e);
    }
}

#[tauri::command]
#[specta::specta]
#[expect(
    clippy::too_many_arguments,
    reason = "each IPC argument is a parameter; a struct would change the command's wire shape"
)]
pub async fn connect(
    app: AppHandle,
    state: State<'_, Arc<AppState>>,
    host_id: Option<String>,
    quick: Option<String>,
    cols: u16,
    rows: u16,
    detect_os: bool,
    on_data: Channel<RawBytes>,
    on_event: Channel<SessionEvent>,
    attempt_id: String,
) -> Result<String> {
    state
        .inner()
        .connect_attempt(
            attempt_id,
            Arc::new(AppEmitter(app)),
            host_id,
            quick,
            cols,
            rows,
            detect_os,
            Arc::new(move |b| {
                let _ = on_data.send(RawBytes(b));
            }),
            Arc::new(move |e| {
                let _ = on_event.send(e);
            }),
        )
        .await
}

/// Stops the tab connect `attempt_id` (as passed to `connect`): its dial ends and it returns
/// `Cancelled`. A finished or unknown attempt is ignored.
#[tauri::command]
#[specta::specta]
pub async fn cancel_connect(state: State<'_, Arc<AppState>>, attempt_id: String) -> Result<()> {
    state.cancel_connect(&attempt_id)
}

#[tauri::command]
#[specta::specta]
pub async fn session_write(
    state: State<'_, Arc<AppState>>,
    id: String,
    data: Vec<u8>,
) -> Result<()> {
    state.session_write(id, data).await
}

#[tauri::command]
#[specta::specta]
pub async fn session_resize(
    state: State<'_, Arc<AppState>>,
    id: String,
    cols: u16,
    rows: u16,
) -> Result<()> {
    state.session_resize(id, cols, rows).await
}

/// Acknowledges output the terminal has written, so the backend keeps sending.
#[tauri::command]
#[specta::specta]
pub async fn session_ack(state: State<'_, Arc<AppState>>, id: String, bytes: u32) -> Result<()> {
    state.session_ack(&id, bytes)
}

#[tauri::command]
#[specta::specta]
pub async fn session_close(state: State<'_, Arc<AppState>>, id: String) -> Result<()> {
    state.session_close(id).await
}

/// Save output: from now on session `id`'s output goes to `path` as plain text (P96).
#[tauri::command]
#[specta::specta]
pub async fn start_output_save(
    state: State<'_, Arc<AppState>>,
    id: String,
    path: String,
) -> Result<()> {
    state.inner().start_output_save(id, path).await
}

#[tauri::command]
#[specta::specta]
pub async fn stop_output_save(state: State<'_, Arc<AppState>>, id: String) -> Result<()> {
    state.stop_output_save(id).await
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::commands::hosts::{HostForm, TerminalForm};
    use crate::state::test_support::*;

    #[test]
    fn quick_connect_parses_user_host_port() {
        assert_eq!(
            parse_quick("alice@example.com:2222").unwrap(),
            ("alice".into(), "example.com".into(), 2222)
        );
        let os_user = hopkeel_core::import::ssh_config::os_user();
        assert_eq!(
            parse_quick("example.com").unwrap(),
            (os_user, "example.com".into(), 22)
        );
        assert_eq!(
            parse_quick("bob@[::1]:2200").unwrap(),
            ("bob".into(), "::1".into(), 2200)
        );
        for bad in [
            "",
            "@host",
            "alice@",
            "host:",
            "host:abc",
            "host:70000",
            "host:0",
            "a b",
            "::1",
            "[::1",
            "alice@host:22:22",
        ] {
            assert_eq!(
                parse_quick(bad).unwrap_err().kind,
                "InvalidInput",
                "{bad:?}"
            );
        }
    }

    fn entry(host: &str, port: u16, key: &str) -> KnownHostEntry {
        KnownHostEntry {
            id: hopkeel_core::model::EntityId::new(),
            slug: String::new(),
            host: host.into(),
            port,
            key_type: "ssh-ed25519".into(),
            public_key: format!("ssh-ed25519 {key}"),
        }
    }

    #[tokio::test]
    async fn known_hosts_deduped_on_persist() {
        let (_d, s) = unlocked().await;
        s.persist_host_keys(vec![
            entry("a.example.com", 22, "K1"),
            entry("A.example.com", 22, "K1"),
            entry("a.example.com", 2222, "K2"),
        ])
        .unwrap();
        s.persist_host_keys(vec![entry("a.example.com", 22, "K1")])
            .unwrap();
        let n = s
            .with(|u| Ok(u.vaults.personal().known_hosts().count()))
            .unwrap();
        assert_eq!(n, 2);
    }

    #[tokio::test]
    async fn persist_failure_warns_instead_of_failing() {
        // Locked (set up, then locked): persisting cannot work. Before setup the keys are held
        // for a pairing instead (devices.rs).
        let (_d, s) = crate::state::test_support::unlocked().await;
        drop(guard(&s.inner).take());
        let s = Arc::new(s);
        let got = Arc::new(std::sync::Mutex::new(vec![]));
        let sink: Sink<SessionEvent> = {
            let got = got.clone();
            Arc::new(move |e| got.lock().unwrap().push(e))
        };
        s.persist_or_warn(vec![entry("a.example.com", 22, "K1")], &sink)
            .await;
        let got = got.lock().unwrap();
        assert!(
            matches!(&got[..], [SessionEvent::Warning(m)] if m.contains("host key")),
            "{got:?}"
        );
    }

    /// Answers every prompt at once: host keys AcceptAndSave, keyboard-interactive "test".
    pub(crate) struct AutoAnswer {
        pub(crate) pending: crate::state::Pending,
        pub(crate) host_key_prompts: std::sync::atomic::AtomicU32,
    }

    impl Emitter for AutoAnswer {
        fn prompt(&self, req: &PromptRequest) {
            use super::super::prompt::{Answer, PromptKind};
            use hopkeel_core::ssh::HostKeyDecision;
            let answer = match &req.kind {
                PromptKind::HostKey { .. } => {
                    self.host_key_prompts
                        .fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                    Answer::HostKey(HostKeyDecision::AcceptAndSave)
                }
                PromptKind::KeyboardInteractive { prompts, .. } => Answer::Answers(
                    prompts
                        .iter()
                        .map(|_| secrecy::SecretString::from("test".to_owned()))
                        .collect(),
                ),
                PromptKind::Passphrase { .. } => Answer::Passphrase(None),
            };
            if let Some(tx) = guard(&self.pending).waiting.remove(&req.prompt_id) {
                let _ = tx.send(answer);
            }
        }
    }

    #[expect(
        clippy::print_stderr,
        reason = "tells the developer why a live test was skipped"
    )]
    pub(crate) fn live() -> bool {
        let on = std::env::var("HOPKEEL_IT").as_deref() == Ok("1");
        if !on {
            eprintln!("skipping: set HOPKEEL_IT=1 and run scripts/it-up.sh");
        }
        on
    }

    fn fixture_key() -> String {
        concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../tests/fixtures/sshd/keys/id_ed25519"
        )
        .into()
    }

    type Captured = (
        Arc<std::sync::Mutex<Vec<u8>>>,
        Arc<std::sync::Mutex<Vec<SessionEvent>>>,
        Sink<Vec<u8>>,
        Sink<SessionEvent>,
    );

    fn capture() -> Captured {
        let data = Arc::new(std::sync::Mutex::new(vec![]));
        let events = Arc::new(std::sync::Mutex::new(vec![]));
        let (d, e) = (data.clone(), events.clone());
        let on_data: Sink<Vec<u8>> = Arc::new(move |b| d.lock().unwrap().extend(b));
        let on_event: Sink<SessionEvent> = Arc::new(move |ev| e.lock().unwrap().push(ev));
        (data, events, on_data, on_event)
    }

    pub(crate) async fn until(what: &str, f: impl Fn() -> bool) {
        let t = std::time::Instant::now();
        while !f() {
            assert!(
                t.elapsed() < std::time::Duration::from_secs(10),
                "timed out: {what}"
            );
            tokio::time::sleep(std::time::Duration::from_millis(20)).await;
        }
    }

    #[tokio::test]
    async fn live_connect_echo_close() {
        if !live() {
            return;
        }
        let (_d, s) = unlocked().await;
        let s = Arc::new(s);
        let vid = s
            .with(|u| Ok(u.vaults.personal().id().to_string()))
            .unwrap();
        let key = s
            .import_key("fixture".into(), None, Some(fixture_key()), None, vid)
            .unwrap();
        let ident = s
            .save_identity(crate::commands::hosts::IdentityForm {
                vault_id: pid(&s),
                id: None,
                label: "Test".into(),
                username: "test".into(),
                auth_type: crate::commands::hosts::AuthType::Key,
                password: None,
                key_id: Some(key.id),
            })
            .unwrap();
        let host = s
            .save_host(crate::commands::hosts::HostForm {
                vault_id: pid(&s),
                id: None,
                label: "direct".into(),
                hostname: "127.0.0.1".into(),
                port: Some(2201),
                username: None,
                folder: vec![],
                identity: Some(ident),
                no_identity: false,
                proxy: None,
                no_proxy: false,
                no_startup_snippet: false,
                jump: None,
                env: Default::default(),
                startup_snippet: None,
                tags: vec![],
                terminal: None,
                detect_os: None,
                agent_forward: None,
                startup_seen: None,
            })
            .unwrap();
        let auto = Arc::new(AutoAnswer {
            pending: s.prompts.clone(),
            host_key_prompts: Default::default(),
        });
        let (data, events, on_data, on_event) = capture();
        let id = s
            .connect(
                auto.clone(),
                Some(host.clone()),
                None,
                80,
                24,
                true,
                on_data,
                on_event,
            )
            .await
            .unwrap();
        assert_eq!(
            auto.host_key_prompts
                .load(std::sync::atomic::Ordering::SeqCst),
            1
        );
        let saved: Vec<(String, u16)> = s
            .with(|u| {
                Ok(u.vaults
                    .personal()
                    .known_hosts()
                    .map(|e| (e.host.clone(), e.port))
                    .collect())
            })
            .unwrap();
        assert_eq!(saved, vec![("127.0.0.1".to_string(), 2201)]);
        assert!(events
            .lock()
            .unwrap()
            .iter()
            .any(|e| matches!(e, SessionEvent::Progress(p) if p.state == HopStateDto::Up)));
        // Task 28: the attempt's log reaches the UI, ending with the shell.
        let log: Vec<String> = events
            .lock()
            .unwrap()
            .iter()
            .filter_map(|e| match e {
                SessionEvent::Log { hop, text, .. } => Some(format!("{hop:?} {text}")),
                _ => None,
            })
            .collect();
        assert!(
            log.iter()
                .any(|l| l == "Some(0) host key accepted and saved"),
            "{log:#?}"
        );
        assert_eq!(
            log.last().map(String::as_str),
            Some("Some(0) pty xterm-256color 80×24 · shell open"),
            "{log:#?}"
        );
        assert_eq!(s.recent_hosts().unwrap(), vec![host]);
        // Task 27: the fixture's distro arrives as an event after the shell is up.
        until("OsDetected", || {
            events
                .lock()
                .unwrap()
                .iter()
                .any(|e| matches!(e, SessionEvent::OsDetected(o) if o.id == "alpine"))
        })
        .await;

        s.session_write(id.clone(), b"echo hi\n".to_vec())
            .await
            .unwrap();
        until("hi", || {
            String::from_utf8_lossy(&data.lock().unwrap()).contains("hi\r\n")
        })
        .await;
        // P96 over SSH: the saved output holds what the server sent, never the typed password.
        let out = tempfile::tempdir().unwrap();
        let file = out.path().join("ssh-out.txt");
        s.start_output_save(id.clone(), file.to_string_lossy().into_owned())
            .await
            .unwrap();
        type_at_hidden_prompt(&s, &id, &data, b"hunter2-over-ssh\n").await;
        s.stop_output_save(id.clone()).await.unwrap();
        let saved = std::fs::read_to_string(&file).unwrap();
        assert!(saved.contains("got-42"), "{saved:?}");
        assert!(!saved.contains("hunter2"), "a typed password was saved");
        s.session_close(id.clone()).await.unwrap();
        until("Closed", || {
            events
                .lock()
                .unwrap()
                .iter()
                .any(|e| matches!(e, SessionEvent::Closed(_)))
        })
        .await;
        until("session removed", || guard(&s.sessions).is_empty()).await;
    }

    /// Types `secret` at a hidden-echo prompt in session `id` once the shell has turned echo off,
    /// then waits for the shell to answer: the typed text never shows in the output.
    async fn type_at_hidden_prompt(
        s: &Arc<AppState>,
        id: &str,
        data: &Arc<std::sync::Mutex<Vec<u8>>>,
        secret: &[u8],
    ) {
        let text = || String::from_utf8_lossy(&data.lock().unwrap()).into_owned();
        // The markers are computed by the shell, so the echoed command line never matches them.
        s.session_write(
            id.into(),
            b"stty -echo; echo ready-$((1+1)); read x; stty echo; echo got-$((6*7))\n".to_vec(),
        )
        .await
        .unwrap();
        until("echo off", || text().contains("ready-2")).await;
        s.session_write(id.into(), secret.to_vec()).await.unwrap();
        until("answer", || text().contains("got-42")).await;
    }

    /// P96: Save output writes the output stream as plain text, never what is typed at a password
    /// prompt; Stop ends it at once, and closing the tab ends it too.
    #[cfg(unix)]
    #[tokio::test]
    async fn saved_output_is_plain_text_and_stops_on_close() {
        let (_data, s) = unlocked().await;
        // Outside Hopkeel's data folder (ruling 10).
        let d = tempfile::tempdir().unwrap();
        let s = Arc::new(s);
        let (id, (data, ..)) = crate::commands::local::tests::open(&s, &[], None).await;
        let file = d.path().join("out.txt");
        let saved = || std::fs::read_to_string(&file).unwrap_or_default();
        let out = || String::from_utf8_lossy(&data.lock().unwrap()).into_owned();
        for bad in ["relative.txt", ""] {
            let e = s.start_output_save(id.clone(), bad.into()).await;
            assert_eq!(e.unwrap_err().kind, "InvalidInput", "{bad:?}");
        }
        s.start_output_save(id.clone(), file.to_string_lossy().into_owned())
            .await
            .unwrap();
        s.session_write(
            id.clone(),
            b"printf '\\033[31mred\\033[0m-%s\\n' $((3*3))\n".to_vec(),
        )
        .await
        .unwrap();
        until("saved red", || saved().contains("red-9\n")).await;
        type_at_hidden_prompt(&s, &id, &data, b"hunter2-typed\n").await;
        s.stop_output_save(id.clone()).await.unwrap();
        let text = saved();
        assert!(text.contains("got-42"), "{text:?}");
        assert!(!text.contains("hunter2"), "a typed password was saved");
        assert!(!text.contains('\u{1b}') && !text.contains('\r'), "{text:?}");
        // Stopped: later output reaches the terminal, not the file.
        s.session_write(id.clone(), b"echo after-$((2+2))\n".to_vec())
            .await
            .unwrap();
        until("after", || out().contains("after-4")).await;
        assert!(!saved().contains("after-4"));
        assert_eq!(
            s.stop_output_save(id.clone()).await.unwrap_err().kind,
            "NotFound"
        );

        // Saving again, then closing the tab: the save ends with the session.
        let second = d.path().join("second.txt");
        s.start_output_save(id.clone(), second.to_string_lossy().into_owned())
            .await
            .unwrap();
        s.session_write(id.clone(), b"echo last-$((5+5))\n".to_vec())
            .await
            .unwrap();
        until("saved last", || {
            std::fs::read_to_string(&second)
                .unwrap_or_default()
                .contains("last-10")
        })
        .await;
        let alive = s.save_alive(&id).unwrap();
        s.session_close(id.clone()).await.unwrap();
        until("session removed", || guard(&s.sessions).is_empty()).await;
        until("writer ended", || alive.upgrade().is_none()).await;
        assert_eq!(s.stop_output_save(id).await.unwrap_err().kind, "NotFound");
    }

    /// The save ends with the session however it ends: the shell exiting, and the vault locking.
    #[cfg(unix)]
    #[tokio::test]
    async fn the_writer_ends_on_exit_and_on_lock() {
        let (_data, s) = unlocked().await;
        let d = tempfile::tempdir().unwrap();
        let s = Arc::new(s);
        let path = |n: &str| d.path().join(n).to_string_lossy().into_owned();
        let (id, _) =
            crate::commands::local::tests::open(&s, &["-c", "read x; exit 3"], None).await;
        s.start_output_save(id.clone(), path("exit.txt"))
            .await
            .unwrap();
        let alive = s.save_alive(&id).unwrap();
        s.session_write(id.clone(), b"go\n".to_vec()).await.unwrap();
        until("writer ended on exit", || alive.upgrade().is_none()).await;

        let (id, _) = crate::commands::local::tests::open(&s, &["-c", "sleep 300"], None).await;
        s.start_output_save(id.clone(), path("lock.txt"))
            .await
            .unwrap();
        let alive = s.save_alive(&id).unwrap();
        s.lock().await.unwrap();
        until("writer ended on lock", || alive.upgrade().is_none()).await;
    }

    /// Ruling 10 for the saved file: inside Hopkeel's data, a symlink, a folder, a FIFO, a relative
    /// or too-long path are refused before anything is touched; a new or existing file ends up 0600.
    #[cfg(unix)]
    #[tokio::test]
    async fn save_path_is_checked_like_an_export() {
        use std::os::unix::fs::PermissionsExt as _;
        let (_data, s) = unlocked().await;
        let d = tempfile::tempdir().unwrap();
        let s = Arc::new(s);
        let (id, _) = crate::commands::local::tests::open(&s, &["-c", "sleep 300"], None).await;
        let refused = |p: String| {
            let (s, id) = (s.clone(), id.clone());
            async move { s.start_output_save(id, p).await.unwrap_err().kind }
        };
        // A file in the data dir keeps its bytes.
        let own = s.paths.root.join("keep.txt");
        std::fs::write(&own, b"precious").unwrap();
        assert_eq!(
            refused(own.to_string_lossy().into_owned()).await,
            "InvalidInput"
        );
        assert_eq!(std::fs::read(&own).unwrap(), b"precious");
        let real = d.path().join("real.txt");
        std::fs::write(&real, b"keep").unwrap();
        let link = d.path().join("link.txt");
        std::os::unix::fs::symlink(&real, &link).unwrap();
        assert_eq!(
            refused(link.to_string_lossy().into_owned()).await,
            "InvalidInput"
        );
        assert_eq!(std::fs::read(&real).unwrap(), b"keep");
        assert_eq!(
            refused(d.path().to_string_lossy().into_owned()).await,
            "InvalidInput"
        );
        let fifo = d.path().join("fifo");
        assert!(std::process::Command::new("mkfifo")
            .arg(&fifo)
            .status()
            .unwrap()
            .success());
        assert_eq!(
            refused(fifo.to_string_lossy().into_owned()).await,
            "InvalidInput"
        );
        assert_eq!(refused("relative.txt".into()).await, "InvalidInput");
        assert_eq!(
            refused(format!("/{}", "a".repeat(5000))).await,
            "InvalidInput"
        );
        // New: created 0600. Existing (0644, with content): emptied and made 0600.
        let new = d.path().join("new.txt");
        s.start_output_save(id.clone(), new.to_string_lossy().into_owned())
            .await
            .unwrap();
        let mode = |p: &std::path::Path| std::fs::metadata(p).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode(&new), 0o600);
        std::fs::set_permissions(&real, std::fs::Permissions::from_mode(0o644)).unwrap();
        s.start_output_save(id.clone(), real.to_string_lossy().into_owned())
            .await
            .unwrap();
        assert_eq!(mode(&real), 0o600);
        assert_eq!(std::fs::read(&real).unwrap(), b"");
    }

    /// A writer that never returns, like a stalled network mount.
    struct Stalled;
    impl std::io::Write for Stalled {
        fn write(&mut self, _: &[u8]) -> std::io::Result<usize> {
            std::thread::sleep(std::time::Duration::from_secs(3600));
            Ok(0)
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }

    /// A disk that can't keep up stops the save with a reason instead of queueing output without
    /// bound or slowing the session; Stop returns even while the writer is stuck.
    #[tokio::test]
    async fn a_stalled_disk_stops_the_save_and_never_blocks_stop() {
        let (_data, events, _on_data, on_event) = capture();
        let slot: SaveSlot = Arc::default();
        *guard(&slot) = Some(OutputSave::start(Stalled, on_event.clone()).unwrap());
        let mib = vec![b'x'; 1 << 20];
        let t = std::time::Instant::now();
        for _ in 0..(SAVE_BYTES >> 20) + 2 {
            OutputSave::feed(&slot, &mib, &on_event).await;
        }
        assert!(guard(&slot).is_none(), "the save stopped");
        assert!(t.elapsed() >= STOP_WAIT, "it waited for room first");
        assert_eq!(
            *events.lock().unwrap(),
            vec![SessionEvent::SaveStopped(SAVE_TOO_SLOW.into())]
        );
        let stuck = OutputSave::start(Stalled, on_event.clone()).unwrap();
        *guard(&slot) = Some(stuck);
        OutputSave::feed(&slot, b"x", &on_event).await;
        let save = guard(&slot).take().unwrap();
        let t = std::time::Instant::now();
        save.finish().await;
        assert!(t.elapsed() < STOP_WAIT + std::time::Duration::from_secs(2));
    }

    /// A disk that is only slow (a writeback stall) keeps the save: output waits for room.
    struct Slow(std::time::Duration);
    impl std::io::Write for Slow {
        fn write(&mut self, b: &[u8]) -> std::io::Result<usize> {
            std::thread::sleep(self.0);
            Ok(b.len())
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }

    #[tokio::test]
    async fn a_slow_disk_keeps_saving() {
        let (_data, events, _on_data, on_event) = capture();
        let slot: SaveSlot = Arc::default();
        let slow = Slow(std::time::Duration::from_millis(50));
        *guard(&slot) = Some(OutputSave::start(slow, on_event.clone()).unwrap());
        let mib = vec![b'x'; 1 << 20];
        for _ in 0..(SAVE_BYTES >> 20) + 4 {
            OutputSave::feed(&slot, &mib, &on_event).await;
        }
        assert!(guard(&slot).is_some(), "still saving");
        assert!(events.lock().unwrap().is_empty());
    }

    /// I3: with the OS probe off (a folder's override over the Settings default), no `OsDetected`
    /// arrives while the shell works; a host's "On" override over a Settings "off" brings it back
    /// on the same fixture, so the absence is not just a slow probe.
    #[tokio::test]
    async fn live_os_probe_follows_the_override() {
        if !live() {
            return;
        }
        let (_d, s) = unlocked().await;
        let s = Arc::new(s);
        let vid = s
            .with(|u| Ok(u.vaults.personal().id().to_string()))
            .unwrap();
        let key = s
            .import_key("fixture".into(), None, Some(fixture_key()), None, vid)
            .unwrap();
        let ident = s
            .save_identity(crate::commands::hosts::IdentityForm {
                vault_id: pid(&s),
                id: None,
                label: "Test".into(),
                username: "test".into(),
                auth_type: crate::commands::hosts::AuthType::Key,
                password: None,
                key_id: Some(key.id),
            })
            .unwrap();
        s.save_folder_settings(
            pv(&s),
            vec!["audited".into()],
            crate::commands::hosts::FolderSettingsForm {
                detect_os: Some(false),
                agent_forward: None,
                ..Default::default()
            },
        )
        .unwrap();
        let mut form = crate::commands::hosts::HostForm {
            vault_id: pid(&s),
            id: None,
            label: "audited".into(),
            hostname: "127.0.0.1".into(),
            port: Some(2201),
            username: None,
            folder: vec!["audited".into()],
            identity: Some(ident),
            no_identity: false,
            proxy: None,
            no_proxy: false,
            no_startup_snippet: false,
            jump: None,
            env: Default::default(),
            startup_snippet: None,
            tags: vec![],
            terminal: None,
            detect_os: None,
            agent_forward: None,
            startup_seen: None,
        };
        let host = s.save_host(form.clone()).unwrap();
        let auto = Arc::new(AutoAnswer {
            pending: s.prompts.clone(),
            host_key_prompts: Default::default(),
        });
        let os_seen = |events: &std::sync::Mutex<Vec<SessionEvent>>| {
            events
                .lock()
                .unwrap()
                .iter()
                .any(|e| matches!(e, SessionEvent::OsDetected(_)))
        };

        let (data, events, on_data, on_event) = capture();
        let id = s
            .connect(
                auto.clone(),
                Some(host.clone()),
                None,
                80,
                24,
                true,
                on_data,
                on_event,
            )
            .await
            .unwrap();
        s.session_write(id.clone(), b"echo hi\n".to_vec())
            .await
            .unwrap();
        until("hi", || {
            String::from_utf8_lossy(&data.lock().unwrap()).contains("hi\r\n")
        })
        .await;
        tokio::time::sleep(std::time::Duration::from_secs(2)).await;
        assert!(!os_seen(&events), "folder Off: no probe");
        s.session_close(id).await.unwrap();

        form.id = Some(host.clone());
        form.detect_os = Some(true);
        s.save_host(form).unwrap();
        let (_data, events, on_data, on_event) = capture();
        let id = s
            .connect(auto, Some(host), None, 80, 24, false, on_data, on_event)
            .await
            .unwrap();
        until("OsDetected", || os_seen(&events)).await;
        s.session_close(id).await.unwrap();
    }

    /// RF5 burst through the ack gate: 100 MiB of urandom through base64 (~135 MB; BusyBox
    /// `head` has no `M` suffix) must
    /// arrive whole, with no "output buffer overflow", whether acks are instant or throttled
    /// to ~20 MiB/s (a slow renderer). Run in release: debug throughput hides the problem.
    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    #[expect(
        clippy::print_stderr,
        reason = "reports the skip reason and the measured burst numbers"
    )]
    async fn live_rf5_burst_through_ack_gate() {
        if !live() {
            return;
        }
        if cfg!(debug_assertions) {
            eprintln!("skipping: run with --release (debug core throughput hides the problem)");
            return;
        }
        for (name, rate) in [("A instant", None), ("B 20 MiB/s", Some(20.0 * 1048576.0))] {
            let r = burst(rate).await;
            eprintln!(
                "RF5 run {name}: {} bytes, done={}, overflow={}, {:.1}s, peak unacked {:.1} MiB",
                r.0,
                r.1,
                r.2,
                r.3,
                r.4 as f64 / 1048576.0
            );
            assert!(r.1 && !r.2, "run {name} failed: {r:?}");
        }
    }

    /// (bytes, done marker seen, overflow close, seconds, peak unacked bytes)
    async fn burst(rate: Option<f64>) -> (usize, bool, bool, f64, usize) {
        use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering::SeqCst};
        let (_d, s) = unlocked().await;
        let s = Arc::new(s);
        let vid = s
            .with(|u| Ok(u.vaults.personal().id().to_string()))
            .unwrap();
        let key = s
            .import_key("fixture".into(), None, Some(fixture_key()), None, vid)
            .unwrap();
        let ident = s
            .save_identity(crate::commands::hosts::IdentityForm {
                vault_id: pid(&s),
                id: None,
                label: "Test".into(),
                username: "test".into(),
                auth_type: crate::commands::hosts::AuthType::Key,
                password: None,
                key_id: Some(key.id),
            })
            .unwrap();
        let host = s
            .save_host(crate::commands::hosts::HostForm {
                vault_id: pid(&s),
                id: None,
                label: "direct".into(),
                hostname: "127.0.0.1".into(),
                port: Some(2201),
                username: None,
                folder: vec![],
                identity: Some(ident),
                no_identity: false,
                proxy: None,
                no_proxy: false,
                no_startup_snippet: false,
                jump: None,
                env: Default::default(),
                startup_snippet: None,
                tags: vec![],
                terminal: None,
                detect_os: None,
                agent_forward: None,
                startup_seen: None,
            })
            .unwrap();
        let auto = Arc::new(AutoAnswer {
            pending: s.prompts.clone(),
            host_key_prompts: Default::default(),
        });
        let (sent, acked, peak) = (
            Arc::new(AtomicUsize::new(0)),
            Arc::new(AtomicUsize::new(0)),
            Arc::new(AtomicUsize::new(0)),
        );
        let done = Arc::new(AtomicBool::new(false));
        let tail = Arc::new(std::sync::Mutex::new(Vec::<u8>::new()));
        let (tx, mut rx) = mpsc::unbounded_channel::<usize>();
        let on_data: Sink<Vec<u8>> = {
            let (sent, acked, peak, done, tail) = (
                sent.clone(),
                acked.clone(),
                peak.clone(),
                done.clone(),
                tail.clone(),
            );
            Arc::new(move |b: Vec<u8>| {
                let n = sent.fetch_add(b.len(), SeqCst) + b.len();
                peak.fetch_max(n - acked.load(SeqCst), SeqCst);
                let mut t = tail.lock().unwrap();
                t.extend_from_slice(&b);
                if t.windows(8).any(|w| w == b"__DONE__") {
                    done.store(true, SeqCst);
                }
                let keep = t.len().saturating_sub(16);
                t.drain(..keep);
                let _ = tx.send(b.len());
            })
        };
        let events = Arc::new(std::sync::Mutex::new(vec![]));
        let on_event: Sink<SessionEvent> = {
            let e = events.clone();
            Arc::new(move |ev| e.lock().unwrap().push(ev))
        };
        let id = s
            .connect(auto, Some(host), None, 200, 50, true, on_data, on_event)
            .await
            .unwrap();
        // The UI's ack loop: one ack per written chunk, optionally at a renderer's pace.
        let acker = {
            let (s, id, acked) = (s.clone(), id.clone(), acked.clone());
            tokio::spawn(async move {
                // Paced against the wall clock: per-chunk sleeps round up and undershoot.
                let start = tokio::time::Instant::now();
                let mut total = 0usize;
                while let Some(n) = rx.recv().await {
                    total += n;
                    if let Some(r) = rate {
                        let at = start + std::time::Duration::from_secs_f64(total as f64 / r);
                        tokio::time::sleep_until(at).await;
                    }
                    acked.fetch_add(n, SeqCst);
                    let _ = s.session_ack(&id, n as u32);
                }
            })
        };
        let t = std::time::Instant::now();
        s.session_write(
            id.clone(),
            b"head -c 104857600 /dev/urandom | base64; echo __DO\"\"NE__\n".to_vec(),
        )
        .await
        .unwrap();
        let closed = || {
            events
                .lock()
                .unwrap()
                .iter()
                .any(|e| matches!(e, SessionEvent::Closed(_)))
        };
        while !done.load(SeqCst) && !closed() && t.elapsed().as_secs() < 300 {
            tokio::time::sleep(std::time::Duration::from_millis(50)).await;
        }
        let secs = t.elapsed().as_secs_f64();
        let overflow = events.lock().unwrap().iter().any(
            |e| matches!(e, SessionEvent::Closed(Some(r)) if r.reason.contains("output buffer overflow")),
        );
        let _ = s.session_close(id).await;
        acker.abort();
        (
            sent.load(SeqCst),
            done.load(SeqCst),
            overflow,
            secs,
            peak.load(SeqCst),
        )
    }

    /// I1: quick connect with no agent falls through to the prompts on one session, and the
    /// host key is prompted once and saved.
    #[tokio::test]
    async fn live_quick_connect_prompts_host_key_once() {
        if !live() {
            return;
        }
        // No agent, so sign-in falls through to the prompts.
        std::env::remove_var("SSH_AUTH_SOCK");
        let (_d, s) = unlocked().await;
        let s = Arc::new(s);
        let auto = Arc::new(AutoAnswer {
            pending: s.prompts.clone(),
            host_key_prompts: Default::default(),
        });
        let (_data, _events, on_data, on_event) = capture();
        let id = s
            .connect(
                auto.clone(),
                None,
                Some("test@127.0.0.1:2201".into()),
                80,
                24,
                true,
                on_data,
                on_event,
            )
            .await
            .unwrap();
        assert_eq!(
            auto.host_key_prompts
                .load(std::sync::atomic::Ordering::SeqCst),
            1
        );
        let n = s
            .with(|u| Ok(u.vaults.personal().known_hosts().count()))
            .unwrap();
        assert_eq!(n, 1);
        s.session_close(id).await.unwrap();
    }

    /// I1: the pump stops pulling shell output above HIGH_WATER unacked bytes (leaving it in
    /// the core's capped queue) and resumes once the UI acks.
    #[tokio::test]
    async fn pump_pauses_above_high_water_and_resumes_on_ack() {
        const MIB: usize = 1 << 20;
        let (tx, rx) = mpsc::channel(64);
        for _ in 0..20 {
            tx.send(ShellEvent::Data(vec![0u8; MIB].into()))
                .await
                .unwrap();
        }
        tx.send(ShellEvent::Closed(None)).await.unwrap();
        let (data, events, on_data, on_event) = capture();
        let credit = Arc::new(Credit::new());
        let task = tokio::spawn(forward(
            rx,
            credit.clone(),
            on_data,
            on_event,
            async { None },
            None,
        ));
        let got = || data.lock().unwrap().len();
        let settle = || tokio::time::sleep(std::time::Duration::from_millis(50));
        until("first pause", || got() == HIGH_WATER + MIB).await;
        settle().await;
        assert_eq!(got(), HIGH_WATER + MIB, "paused above the high-water mark");
        assert!(events.lock().unwrap().is_empty());

        credit.ack(2 * MIB);
        until("resume", || got() == HIGH_WATER + 3 * MIB).await;
        settle().await;
        assert_eq!(got(), HIGH_WATER + 3 * MIB, "paused again");

        credit.ack(u32::MAX as usize); // a bogus ack clamps at zero
        until("drained", || got() == 20 * MIB).await;
        task.await.unwrap();
        assert_eq!(*events.lock().unwrap(), vec![SessionEvent::Closed(None)]);
    }

    /// Task 27: a detected OS is reported while the shell runs; a probe still running when the
    /// session ends is dropped, so nothing follows `Closed`.
    #[tokio::test]
    async fn os_probe_reports_beside_output_and_never_after_closed() {
        let os = || OsInfo {
            id: "alpine".into(),
            id_like: vec![],
            pretty: "Alpine Linux v3.20".into(),
            kernel: Some("Linux 6.6".into()),
            arch: Some("x86_64".into()),
        };
        let (tx, rx) = mpsc::channel(4);
        let (_d, events, on_data, on_event) = capture();
        let o = os();
        let task = tokio::spawn(forward(
            rx,
            Arc::new(Credit::new()),
            on_data,
            on_event,
            async move { Some(o) },
            None,
        ));
        until("os", || events.lock().unwrap().len() == 1).await;
        tx.send(ShellEvent::Closed(None)).await.unwrap();
        task.await.unwrap();
        assert_eq!(
            *events.lock().unwrap(),
            vec![
                SessionEvent::OsDetected(os().into()),
                SessionEvent::Closed(None)
            ]
        );

        let (tx, rx) = mpsc::channel(4);
        let (_d, events, on_data, on_event) = capture();
        let o = os();
        let slow = async move {
            tokio::time::sleep(std::time::Duration::from_millis(50)).await;
            Some(o)
        };
        let task = tokio::spawn(forward(
            rx,
            Arc::new(Credit::new()),
            on_data,
            on_event,
            slow,
            None,
        ));
        tx.send(ShellEvent::Closed(None)).await.unwrap();
        task.await.unwrap();
        tokio::time::sleep(std::time::Duration::from_millis(100)).await;
        assert_eq!(*events.lock().unwrap(), vec![SessionEvent::Closed(None)]);
    }

    /// Task 33: the local shell's foreground changes reach the UI in stream order.
    #[tokio::test]
    async fn forwards_foreground_changes() {
        let (tx, rx) = mpsc::channel(4);
        let (_d, events, on_data, on_event) = capture();
        tx.send(ShellEvent::Foreground(Some("vim".into())))
            .await
            .unwrap();
        tx.send(ShellEvent::Foreground(None)).await.unwrap();
        tx.send(ShellEvent::Closed(None)).await.unwrap();
        forward(
            rx,
            Arc::new(Credit::new()),
            on_data,
            on_event,
            async { None },
            None,
        )
        .await;
        assert_eq!(
            *events.lock().unwrap(),
            vec![
                SessionEvent::Foreground {
                    name: Some("vim".into())
                },
                SessionEvent::Foreground { name: None },
                SessionEvent::Closed(None)
            ]
        );
    }

    /// Task R: a lost connection's hop reaches the UI with its reason.
    #[tokio::test]
    async fn forwards_the_dropped_hop() {
        let (tx, rx) = mpsc::channel(4);
        let (_d, events, on_data, on_event) = capture();
        tx.send(ShellEvent::Closed(Some(CloseReason {
            reason: "hop db-jump disconnected".into(),
            hop: Some(1),
        })))
        .await
        .unwrap();
        forward(
            rx,
            Arc::new(Credit::new()),
            on_data,
            on_event,
            async { None },
            None,
        )
        .await;
        assert_eq!(
            *events.lock().unwrap(),
            vec![SessionEvent::Closed(Some(CloseReasonDto {
                reason: "hop db-jump disconnected".into(),
                hop: Some(1)
            }))]
        );
    }

    fn host_in(folder: &[&str], label: &str, terminal: Option<TerminalForm>) -> HostForm {
        HostForm {
            vault_id: None,
            id: None,
            label: label.into(),
            hostname: "127.0.0.1".into(),
            port: Some(2201),
            username: Some("test".into()),
            folder: folder.iter().map(|f| (*f).to_owned()).collect(),
            identity: None,
            no_identity: false,
            proxy: None,
            no_proxy: false,
            no_startup_snippet: false,
            jump: None,
            env: Default::default(),
            startup_snippet: None,
            tags: vec![],
            terminal,
            detect_os: None,
            agent_forward: None,
            startup_seen: None,
        }
    }

    fn folder_term(s: &AppState, folder: &[&str], terminal: TerminalForm) {
        s.save_folder_settings(
            pv(s),
            folder.iter().map(|f| (*f).to_owned()).collect(),
            crate::commands::hosts::FolderSettingsForm {
                identity: None,
                no_identity: false,
                proxy: None,
                no_proxy: false,
                no_startup_snippet: false,
                jump: None,
                env: None,
                startup_snippet: None,
                terminal: Some(terminal),
                detect_os: None,
                agent_forward: None,
                startup_seen: None,
            },
        )
        .unwrap();
    }

    /// Task 22: the terminal settings a session opens with (TERM for the PTY here, font, size
    /// and theme in the UI through `list_hosts`) are the host's resolved ones: inherited from
    /// the nearest folder, and a host's own replace them as a whole.
    #[tokio::test]
    async fn prepare_resolves_terminal_settings() {
        let (_d, s) = unlocked().await;
        let outer = TerminalForm {
            font_size: Some(18.0),
            theme: Some("default".into()),
            ..Default::default()
        };
        let inner = TerminalForm {
            font_family: Some("Fira Code".into()),
            term: Some("xterm".into()),
            ..Default::default()
        };
        folder_term(&s, &["prod"], outer.clone());
        folder_term(&s, &["prod", "db"], inner.clone());
        let own = TerminalForm {
            font_size: Some(11.0),
            ..Default::default()
        };
        let cases = [
            (host_in(&["prod"], "a", None).in_vault(&s), Some(outer)),
            (
                host_in(&["prod", "db"], "b", None).in_vault(&s),
                Some(inner),
            ),
            (
                host_in(&["prod", "db"], "c", Some(own.clone())).in_vault(&s),
                Some(own),
            ),
            (host_in(&[], "d", None).in_vault(&s), None),
        ];
        for (form, want) in cases {
            let label = form.label.clone();
            let id = parse_id(&s.save_host(form).unwrap()).unwrap();
            let p = s.prepare(&Target::Host(id), &ConnLog::off()).unwrap();
            assert_eq!(p.terminal.map(TerminalForm::from), want, "{label}");
            // The same resolution reaches the UI in the host list, before any connect.
            let listed = s.list_hosts().unwrap();
            let h = listed.iter().find(|h| h.label == label).unwrap();
            assert_eq!(h.terminal, want, "{label}");
        }
        let q = s
            .prepare(&Target::Quick("u".into(), "h".into(), 22), &ConnLog::off())
            .unwrap();
        assert!(q.terminal.is_none());
    }

    /// An unreadable one-time-code key never blocks connecting: the hop goes without auto-fill
    /// and the connection log says so (Task 31 ruling).
    #[tokio::test]
    async fn unreadable_totp_key_warns_and_connects_without_autofill() {
        let (_d, s) = unlocked().await;
        let id = s.save_host(host_in(&[], "a", None).in_vault(&s)).unwrap();
        let target = crate::commands::totp::TotpTarget::Host(id.clone());
        s.set_totp(target, "GEZDGNBVGY3TQOJQGEZDGNBVGY3TQOJQ".into())
            .unwrap();
        let id = parse_id(&id).unwrap();
        let secret = s
            .with(|u| {
                Ok(u.vaults
                    .personal()
                    .host(id)
                    .unwrap()
                    .totp
                    .clone()
                    .unwrap()
                    .secret)
            })
            .unwrap();
        let file = s.paths.vault.join("secrets").join(format!("{secret}.age"));
        let readable = s.prepare(&Target::Host(id), &ConnLog::off()).unwrap();
        assert!(readable.hops[0].totp.is_some());
        std::fs::write(&file, b"not an age file").unwrap();

        let lines = Arc::new(std::sync::Mutex::new(vec![]));
        let log = {
            let lines = lines.clone();
            ConnLog::new(move |l| lines.lock().unwrap().push(l))
        };
        let p = s.prepare(&Target::Host(id), &log).unwrap();
        assert!(p.hops[0].totp.is_none());
        let lines = lines.lock().unwrap().clone();
        assert_eq!(lines.len(), 1, "{lines:?}");
        assert_eq!(
            (lines[0].level, lines[0].hop, lines[0].text.as_str()),
            (
                LogLevel::Warn,
                Some(0),
                "one-time code key could not be read; continuing without auto-fill"
            )
        );
    }

    #[tokio::test]
    async fn connect_and_sessions_validate_input() {
        let (_d, s) = unlocked().await;
        let s = Arc::new(s);
        let rec = Arc::new(RecordingEmitter::default());
        let nop: Sink<Vec<u8>> = Arc::new(|_| {});
        let nop_e: Sink<SessionEvent> = Arc::new(|_| {});
        let e = s
            .connect(
                rec.clone(),
                None,
                None,
                80,
                24,
                true,
                nop.clone(),
                nop_e.clone(),
            )
            .await
            .err()
            .unwrap();
        assert_eq!(e.kind, "InvalidInput");
        let e = s
            .connect(rec, None, Some("bad host".into()), 80, 24, true, nop, nop_e)
            .await
            .err()
            .unwrap();
        assert_eq!(e.kind, "InvalidInput");
        assert_eq!(
            s.session_write("nope".into(), vec![1])
                .await
                .unwrap_err()
                .kind,
            "NotFound"
        );
        assert_eq!(
            s.session_close("nope".into()).await.unwrap_err().kind,
            "NotFound"
        );
    }

    /// Task R: `cancel_connect` validates its id, ignores a finished attempt, and stops a dial
    /// that is stuck (a server that never sends its banner) at once, as `Cancelled`.
    #[tokio::test]
    async fn cancel_connect_stops_a_stuck_dial() {
        let (_d, s) = unlocked().await;
        let s = Arc::new(s);
        assert_eq!(
            s.cancel_connect("bad id!").unwrap_err().kind,
            "InvalidInput"
        );
        assert_eq!(s.cancel_connect("").unwrap_err().kind, "InvalidInput");
        s.cancel_connect("gone-1").unwrap();
        let silent = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = silent.local_addr().unwrap().port();
        let _held = tokio::spawn(async move {
            let mut kept = vec![];
            while let Ok((c, _)) = silent.accept().await {
                kept.push(c);
            }
        });
        let rec = Arc::new(RecordingEmitter::default());
        let nop: Sink<Vec<u8>> = Arc::new(|_| {});
        let nop_e: Sink<SessionEvent> = Arc::new(|_| {});
        let dial = {
            let (s, rec) = (s.clone(), rec.clone());
            tokio::spawn(async move {
                s.connect_attempt(
                    "a-1".into(),
                    rec,
                    None,
                    Some(format!("u@127.0.0.1:{port}")),
                    80,
                    24,
                    false,
                    nop,
                    nop_e,
                )
                .await
            })
        };
        until("registered", || guard(&s.dials).live.contains_key("a-1")).await;
        // A second connect under the same attempt id is refused.
        let nop: Sink<Vec<u8>> = Arc::new(|_| {});
        let nop_e: Sink<SessionEvent> = Arc::new(|_| {});
        let dup = s
            .connect_attempt(
                "a-1".into(),
                rec,
                None,
                Some("u@h:22".into()),
                80,
                24,
                false,
                nop,
                nop_e,
            )
            .await;
        assert_eq!(dup.err().unwrap().kind, "InvalidInput");
        tokio::time::sleep(std::time::Duration::from_millis(100)).await;
        let t = std::time::Instant::now();
        s.cancel_connect("a-1").unwrap();
        let got = dial.await.unwrap();
        assert_eq!(got.err().unwrap().kind, "Cancelled");
        assert!(
            t.elapsed() < std::time::Duration::from_secs(1),
            "stopped at once"
        );
        assert!(guard(&s.dials).live.is_empty(), "the attempt is forgotten");
    }

    /// Task R fix 2: a cancel that reaches the backend before its connect (StrictMode, a pane
    /// closed right after opening) still wins: that connect returns `Cancelled` and never dials.
    #[tokio::test]
    async fn cancel_before_connect_never_dials() {
        let (_d, s) = unlocked().await;
        let s = Arc::new(s);
        let silent = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = silent.local_addr().unwrap().port();
        s.cancel_connect("early-1").unwrap();
        let rec = Arc::new(RecordingEmitter::default());
        let nop: Sink<Vec<u8>> = Arc::new(|_| {});
        let nop_e: Sink<SessionEvent> = Arc::new(|_| {});
        let quick = Some(format!("u@127.0.0.1:{port}"));
        let got = tokio::time::timeout(
            std::time::Duration::from_secs(1),
            s.connect_attempt(
                "early-1".into(),
                rec,
                None,
                quick,
                80,
                24,
                false,
                nop,
                nop_e,
            ),
        )
        .await
        .expect("refused at once");
        assert_eq!(got.err().unwrap().kind, "Cancelled");
        let dialled =
            tokio::time::timeout(std::time::Duration::from_millis(200), silent.accept()).await;
        assert!(dialled.is_err(), "nothing connected to the server");
        assert!(guard(&s.dials).live.is_empty());
        // The early cancel is used up, and the record is bounded.
        for i in 0..2000 {
            s.cancel_connect(&format!("x-{i}")).unwrap();
        }
        assert_eq!(guard(&s.dials).early.len(), EARLY_CANCELS);
        assert!(!guard(&s.dials)
            .early
            .iter()
            .any(|e| e == "early-1" || e == "x-0"));
    }

    /// Answers host keys AcceptOnce (AcceptAndSave with `save`) and holds every other prompt,
    /// recording all of them.
    struct HoldAuth {
        pending: crate::state::Pending,
        seen: std::sync::Mutex<Vec<PromptRequest>>,
        save: bool,
    }

    impl Emitter for HoldAuth {
        fn prompt(&self, req: &PromptRequest) {
            use super::super::prompt::{Answer, PromptKind};
            use hopkeel_core::ssh::HostKeyDecision;
            guard(&self.seen).push(req.clone());
            if matches!(req.kind, PromptKind::HostKey { .. }) {
                if let Some(tx) = guard(&self.pending).waiting.remove(&req.prompt_id) {
                    let _ = tx.send(Answer::HostKey(if self.save {
                        HostKeyDecision::AcceptAndSave
                    } else {
                        HostKeyDecision::AcceptOnce
                    }));
                }
            }
        }
    }

    /// Second pass A-M2: an attempt's prompts carry its id; its untagged emitter (auto-started
    /// tunnels, which outlive the attempt) asks without one.
    #[test]
    fn attempt_emitter_tags_its_prompts_and_its_untagged_emitter_does_not() {
        let rec = Arc::new(RecordingEmitter::default());
        let e = AttemptEmitter {
            inner: rec.clone(),
            attempt: "a-1".into(),
            dial: Arc::new(Dial::default()),
        };
        let req = PromptRequest {
            prompt_id: "p".into(),
            kind: super::super::prompt::PromptKind::Passphrase { hop: "h".into() },
            attempt: None,
        };
        e.prompt(&req);
        e.untagged()
            .expect("an attempt wraps an emitter")
            .prompt(&req);
        let seen: Vec<_> = guard(&rec.prompts)
            .iter()
            .map(|r| r.attempt.clone())
            .collect();
        assert_eq!(seen, vec![Some("a-1".to_string()), None]);
    }

    /// Second pass A-M3: a host key saved with "accept and save" before Cancel is persisted by
    /// the cancel itself, not left in the pool for an unrelated later dial.
    #[tokio::test]
    async fn live_cancel_after_accept_and_save_persists_the_key() {
        if !live() {
            return;
        }
        std::env::remove_var("SSH_AUTH_SOCK");
        let (_d, s) = unlocked().await;
        let s = Arc::new(s);
        let pool = guard(&s.pool).clone();
        let hold = Arc::new(HoldAuth {
            pending: s.prompts.clone(),
            seen: Default::default(),
            save: true,
        });
        let (_data, _events, on_data, on_event) = capture();
        let dial = {
            let (s, hold) = (s.clone(), hold.clone());
            tokio::spawn(async move {
                s.connect_attempt(
                    "save-1".into(),
                    hold,
                    None,
                    Some("test@127.0.0.1:2201".into()),
                    80,
                    24,
                    false,
                    on_data,
                    on_event,
                )
                .await
            })
        };
        let auth = |h: &HoldAuth| {
            guard(&h.seen)
                .iter()
                .filter(|r| !matches!(r.kind, super::super::prompt::PromptKind::HostKey { .. }))
                .count()
        };
        until("sign-in prompt", || auth(&hold) > 0).await;
        s.cancel_connect("save-1").unwrap();
        assert_eq!(dial.await.unwrap().err().unwrap().kind, "Cancelled");
        assert!(
            pool.take_new_host_keys().is_empty(),
            "nothing left for a later dial"
        );
        assert_eq!(
            s.with(|u| Ok(u.vaults.personal().known_hosts().count()))
                .unwrap(),
            1
        );
    }

    /// Task R fix 1: Cancel while the host-key prompt is open closes it for good: no later
    /// prompt, a late "accept and save" finds nothing, no key is saved, no pooled hop is left.
    #[tokio::test]
    async fn live_cancel_at_the_host_key_prompt_saves_nothing() {
        if !live() {
            return;
        }
        let (_d, s) = unlocked().await;
        let s = Arc::new(s);
        let pool = guard(&s.pool).clone();
        let base = pool.live_count();
        let rec = Arc::new(RecordingEmitter::default());
        let (_data, _events, on_data, on_event) = capture();
        let dial = {
            let (s, rec) = (s.clone(), rec.clone());
            tokio::spawn(async move {
                s.connect_attempt(
                    "hk-1".into(),
                    rec,
                    None,
                    Some("test@127.0.0.1:2201".into()),
                    80,
                    24,
                    false,
                    on_data,
                    on_event,
                )
                .await
            })
        };
        until("host key prompt", || !guard(&rec.prompts).is_empty()).await;
        let req = guard(&rec.prompts)[0].clone();
        assert_eq!(req.attempt.as_deref(), Some("hk-1"));
        s.cancel_connect("hk-1").unwrap();
        assert_eq!(dial.await.unwrap().err().unwrap().kind, "Cancelled");
        let late = s.respond_prompt(
            req.prompt_id,
            super::super::prompt::PromptResponse::HostKey(
                super::super::prompt::HostKeyChoice::AcceptAndSave,
            ),
        );
        assert_eq!(late.unwrap_err().kind, "NotFound");
        tokio::time::sleep(std::time::Duration::from_millis(300)).await;
        assert_eq!(guard(&rec.prompts).len(), 1, "no prompt after Cancel");
        assert!(guard(&s.prompts).waiting.is_empty());
        assert!(pool.take_new_host_keys().is_empty());
        assert_eq!(
            s.with(|u| Ok(u.vaults.personal().known_hosts().count()))
                .unwrap(),
            0
        );
        assert_eq!(pool.live_count(), base);
    }

    /// Task R fix 2: a cancel that beat its connect leaves the route free: the refused connect
    /// holds no pool slot, and the next attempt on the same route connects at once.
    #[tokio::test]
    async fn live_cancel_before_connect_leaves_the_route_free() {
        if !live() {
            return;
        }
        let (_d, s) = unlocked().await;
        let s = Arc::new(s);
        let pool = guard(&s.pool).clone();
        let base = pool.live_count();
        let rec = Arc::new(RecordingEmitter::default());
        s.cancel_connect("pre-1").unwrap();
        let (_data, _events, on_data, on_event) = capture();
        let quick = Some("test@127.0.0.1:2201".to_string());
        let got = s
            .connect_attempt(
                "pre-1".into(),
                rec.clone(),
                None,
                quick.clone(),
                80,
                24,
                false,
                on_data,
                on_event,
            )
            .await;
        assert_eq!(got.err().unwrap().kind, "Cancelled");
        assert!(
            guard(&rec.prompts).is_empty(),
            "never dialled, so never asked"
        );
        assert_eq!(pool.live_count(), base);
        let auto = Arc::new(AutoAnswer {
            pending: s.prompts.clone(),
            host_key_prompts: Default::default(),
        });
        let (_data, _events, on_data, on_event) = capture();
        let id = tokio::time::timeout(
            std::time::Duration::from_secs(10),
            s.connect_attempt(
                "pre-2".into(),
                auto,
                None,
                quick,
                80,
                24,
                false,
                on_data,
                on_event,
            ),
        )
        .await
        .expect("the next attempt dialled at once")
        .unwrap();
        s.session_close(id).await.unwrap();
    }

    /// Task R fix 1: Cancel during sign-in ends the dial with no prompt after it and no pooled
    /// hop left, and a Reconnect pressed right after dials at once (no slot held by the old one).
    #[tokio::test]
    async fn live_cancel_mid_auth_then_reconnect_dials_at_once() {
        if !live() {
            return;
        }
        // No agent, so sign-in falls through to the prompts.
        std::env::remove_var("SSH_AUTH_SOCK");
        let (_d, s) = unlocked().await;
        let s = Arc::new(s);
        let pool = guard(&s.pool).clone();
        let base = pool.live_count();
        let hold = Arc::new(HoldAuth {
            pending: s.prompts.clone(),
            seen: Default::default(),
            save: false,
        });
        let (_data, _events, on_data, on_event) = capture();
        let dial = {
            let (s, hold) = (s.clone(), hold.clone());
            tokio::spawn(async move {
                s.connect_attempt(
                    "auth-1".into(),
                    hold,
                    None,
                    Some("test@127.0.0.1:2201".into()),
                    80,
                    24,
                    false,
                    on_data,
                    on_event,
                )
                .await
            })
        };
        let auth = |h: &HoldAuth| {
            guard(&h.seen)
                .iter()
                .filter(|r| !matches!(r.kind, super::super::prompt::PromptKind::HostKey { .. }))
                .count()
        };
        until("sign-in prompt", || auth(&hold) > 0).await;
        let n = guard(&hold.seen).len();
        s.cancel_connect("auth-1").unwrap();
        assert_eq!(dial.await.unwrap().err().unwrap().kind, "Cancelled");
        tokio::time::sleep(std::time::Duration::from_millis(300)).await;
        assert_eq!(guard(&hold.seen).len(), n, "no prompt after Cancel");
        assert!(guard(&s.prompts).waiting.is_empty());
        assert_eq!(pool.live_count(), base);

        let auto = Arc::new(AutoAnswer {
            pending: s.prompts.clone(),
            host_key_prompts: Default::default(),
        });
        let (_data, _events, on_data, on_event) = capture();
        let id = tokio::time::timeout(
            std::time::Duration::from_secs(10),
            s.connect_attempt(
                "auth-2".into(),
                auto,
                None,
                Some("test@127.0.0.1:2201".into()),
                80,
                24,
                false,
                on_data,
                on_event,
            ),
        )
        .await
        .expect("the reconnect dialled at once")
        .unwrap();
        s.session_close(id).await.unwrap();
    }

    /// A vault with the fixture key and a host for the `direct` fixture (127.0.0.1:2201).
    /// Review round 1, I4: a first connect accepts the host key, the saved password is refused,
    /// the quiet retry gets a newer one and dials again with the known hosts read afresh: the user
    /// is asked about the host key once, not again mid-retry.
    #[tokio::test(flavor = "multi_thread")]
    async fn live_retry_never_asks_again_about_a_host_key_just_accepted() {
        use crate::commands::hosts::{AuthType, IdentityForm};
        if !live() {
            return;
        }
        let (_d, s) = unlocked().await;
        let s = Arc::new(s);
        let form = |id: Option<String>, pw: &str, vault: Option<String>| IdentityForm {
            vault_id: vault,
            id,
            label: "pw".into(),
            username: "pwonly".into(),
            auth_type: AuthType::Password,
            password: Some(pw.into()),
            key_id: None,
        };
        let ident = s.save_identity(form(None, "stale", pid(&s))).unwrap();
        let host = s
            .save_host(HostForm {
                vault_id: pid(&s),
                id: None,
                label: "pw-host".into(),
                hostname: "127.0.0.1".into(),
                port: Some(2201),
                username: None,
                folder: vec![],
                identity: Some(ident.clone()),
                no_identity: false,
                proxy: None,
                no_proxy: false,
                no_startup_snippet: false,
                jump: None,
                env: Default::default(),
                startup_snippet: None,
                tags: vec![],
                terminal: None,
                detect_os: None,
                agent_forward: None,
                startup_seen: None,
            })
            .unwrap();
        let fresh = ident.clone();
        *guard(&s.hooks.before_reprepare) = Some(Arc::new(move |s: &AppState| {
            s.save_identity(form(Some(fresh.clone()), "pwonly", None))
                .unwrap();
        }));
        let auto = Arc::new(AutoAnswer {
            pending: s.prompts.clone(),
            host_key_prompts: Default::default(),
        });
        let (_data, events, on_data, on_event) = capture();
        let id = s
            .connect(
                auto.clone(),
                Some(host),
                None,
                80,
                24,
                false,
                on_data,
                on_event,
            )
            .await
            .unwrap();
        assert_eq!(
            auto.host_key_prompts
                .load(std::sync::atomic::Ordering::SeqCst),
            1
        );
        let notes: Vec<_> = events
            .lock()
            .unwrap()
            .iter()
            .filter_map(|e| match e {
                SessionEvent::SignIn(n) => Some(n.clone()),
                _ => None,
            })
            .collect();
        assert_eq!(
            notes.last(),
            Some(&super::super::signin::SignInNote::Connected)
        );
        s.session_close(id).await.unwrap();
    }

    pub(crate) async fn direct_host(s: &Arc<AppState>) -> String {
        direct_host_at(s, 2201).await
    }

    /// `direct_host` reached at `port` (a relay to the fixture). Adds the fixture key, so call
    /// it once per state.
    pub(crate) async fn direct_host_at(s: &Arc<AppState>, port: u16) -> String {
        let vid = s
            .with(|u| Ok(u.vaults.personal().id().to_string()))
            .unwrap();
        let key = s
            .import_key("fixture".into(), None, Some(fixture_key()), None, vid)
            .unwrap();
        let ident = s
            .save_identity(crate::commands::hosts::IdentityForm {
                vault_id: pid(s),
                id: None,
                label: "Test".into(),
                username: "test".into(),
                auth_type: crate::commands::hosts::AuthType::Key,
                password: None,
                key_id: Some(key.id),
            })
            .unwrap();
        s.save_host(HostForm {
            vault_id: pid(s),
            id: None,
            label: "direct".into(),
            hostname: "127.0.0.1".into(),
            port: Some(port),
            username: None,
            folder: vec![],
            identity: Some(ident),
            no_identity: false,
            proxy: None,
            no_proxy: false,
            no_startup_snippet: false,
            jump: None,
            env: Default::default(),
            startup_snippet: None,
            tags: vec![],
            terminal: None,
            detect_os: None,
            agent_forward: None,
            startup_seen: None,
        })
        .unwrap()
    }

    #[tokio::test]
    async fn route_session_returns_tab_connection() {
        if !live() {
            return;
        }
        let (_d, s) = unlocked().await;
        let s = Arc::new(s);
        let host = direct_host(&s).await;
        let auto = Arc::new(AutoAnswer {
            pending: s.prompts.clone(),
            host_key_prompts: Default::default(),
        });
        let (_data, _events, on_data, on_event) = capture();
        let id = s
            .connect(
                auto.clone(),
                Some(host.clone()),
                None,
                80,
                24,
                false,
                on_data,
                on_event,
            )
            .await
            .unwrap();
        let tab = match &guard(&s.sessions).get(&id).unwrap().shell {
            Shell::Ssh { conn, .. } => conn.clone(),
            Shell::Local(_) => panic!("not ssh"),
        };
        let got = s
            .route(auto.clone(), RouteTarget::Session(id.clone()))
            .await
            .unwrap();
        assert!(Arc::ptr_eq(&tab, &got.conn));
        // A Host route dials through the pool with the same strict checking: the key is saved
        // from the tab's connect, so no new prompt, and the pool shares the live connection.
        let again = s
            .route(auto.clone(), RouteTarget::Host(host))
            .await
            .unwrap();
        assert!(Arc::ptr_eq(&tab, &again.conn));
        assert_eq!(
            auto.host_key_prompts
                .load(std::sync::atomic::Ordering::SeqCst),
            1
        );
        s.session_close(id).await.unwrap();
    }

    // Opens /bin/sh, like the local session tests.
    #[cfg(unix)]
    #[tokio::test]
    async fn route_local_session_is_invalid() {
        let (_d, s) = unlocked().await;
        let s = Arc::new(s);
        let (_data, _events, on_data, on_event) = capture();
        let id = s
            .open_local(
                80,
                24,
                Some("/bin/sh".into()),
                vec![],
                None,
                on_data,
                on_event,
            )
            .await
            .unwrap();
        let rec: Arc<dyn Emitter> = Arc::new(RecordingEmitter::default());
        let e = s
            .route(rec.clone(), RouteTarget::Session(id.clone()))
            .await
            .err()
            .unwrap();
        assert_eq!(e.kind, "InvalidInput");
        assert_eq!(e.message, "This device has no SSH route");
        let e = s
            .route(rec, RouteTarget::Session("nope".into()))
            .await
            .err()
            .unwrap();
        assert_eq!(e.kind, "NotFound");
        s.session_close(id).await.unwrap();
    }
}
