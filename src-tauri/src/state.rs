//! Process-wide state: the unlocked key store and vault, the connection pool, open shell
//! sessions and prompts waiting for the UI.
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Duration;

use hopkeel_core::crypto::{KeyStore, UnlockCode};
use hopkeel_core::local::LocalShell;
use hopkeel_core::model::EntityId;
use hopkeel_core::ssh::known_hosts::KnownHosts;
use hopkeel_core::ssh::{Connection, ConnectionPool, ShellChannel};
use hopkeel_core::vault::Vault;
use serde::de::IntoDeserializer;
use serde::Deserialize;

use crate::commands::prompt::{Answer, PromptRequest};
use crate::error::{AppError, Result};

/// Below sshd's default LoginGraceTime (120 s), so the UI hears "rejected" before the
/// server drops the connection.
pub const PROMPT_TIMEOUT: Duration = Duration::from_secs(110);

pub struct Paths {
    /// Hopkeel's data directory; never transferred to or from (ruling 10).
    pub root: PathBuf,
    pub vault: PathBuf,
    pub keys: PathBuf,
    pub recent: PathBuf,
    /// None = the user's `~/.ssh/known_hosts`.
    pub known_hosts: Option<PathBuf>,
    /// Where `import_ssh_dir` and the default `import_ssh_config` look.
    pub ssh_dir: PathBuf,
    /// Private temp copies of files being edited in a local app; never inside `root`.
    pub edit: PathBuf,
}

pub struct Unlocked {
    /// Shared with the vault, which signs every commit with it.
    pub keys: Arc<KeyStore>,
    pub vault: Vault,
}

/// Passphrase accepted, two-step on: waiting for the one-time code. The vault is not open.
pub struct NeedsCode {
    pub keys: KeyStore,
    pub code: UnlockCode,
    /// Wrong codes since this passphrase entry; at 10 the key store is dropped.
    pub failures: u32,
}

/// Wrong-code backoff. Kept outside `NeedsCode` so locking and re-entering the passphrase does not reset it; only a
/// correct code or a recovery does.
#[derive(Default)]
pub struct CodeLimit {
    pub streak: u32,
    /// Codes are refused before this (monotonic, so a clock change cannot shorten a lockout).
    pub until: Option<std::time::Instant>,
}

/// Where a feature's SSH route comes from: an open tab's connection, or a host dialled without a tab.
#[derive(Debug, Clone, Deserialize, specta::Type)]
pub enum RouteTarget {
    /// A backend session id.
    Session(String),
    /// A vault host id.
    Host(String),
}

/// What a session's shell runs over.
#[derive(Clone)]
pub enum Shell {
    Ssh {
        /// The pool holds connections weakly; this keeps the route up while the tab is open.
        conn: Arc<Connection>,
        shell: Arc<ShellChannel>,
    },
    /// The built-in "This device" host: a local pty.
    Local(Arc<LocalShell>),
}

impl Shell {
    pub async fn write(&self, data: &[u8]) -> Result<()> {
        match self {
            Shell::Ssh { shell, .. } => Ok(shell.write(data).await?),
            Shell::Local(l) => Ok(l.write(data).await?),
        }
    }

    pub async fn resize(&self, cols: u16, rows: u16) -> Result<()> {
        match self {
            Shell::Ssh { shell, .. } => Ok(shell.resize(cols, rows).await?),
            Shell::Local(l) => Ok(l.resize(cols, rows)?),
        }
    }
}

pub struct Session {
    pub shell: Shell,
    pub pump: tokio::task::JoinHandle<()>,
    pub on_event: crate::commands::session::Sink<crate::commands::session::SessionEvent>,
    /// Output flow control shared with the pump.
    pub credit: Arc<crate::commands::session::Credit>,
    /// The vault host it is connected to; its auto-started tunnels stop with its last session.
    pub host: Option<EntityId>,
}

impl Session {
    /// Ends the session from our side: stop the pump, close the channel (hang up a local shell),
    /// tell the UI. sshd does not answer a client close while the shell runs, so nothing is awaited.
    pub async fn end(self) {
        self.pump.abort();
        match &self.shell {
            Shell::Ssh { shell, .. } => {
                let _ = shell.close().await;
            }
            Shell::Local(l) => l.terminate(),
        }
        (self.on_event)(crate::commands::session::SessionEvent::Closed(None));
    }
}

/// Prompts waiting for the UI. `open` is false while locked; `generation` counts locks, so
/// a prompter made before a lock never registers after it.
#[derive(Default)]
pub struct Prompts {
    pub waiting: HashMap<String, tokio::sync::oneshot::Sender<Answer>>,
    /// The code generator behind a waiting prompt's filled vault code, for `prompt_code`.
    pub codes: HashMap<String, Arc<hopkeel_core::ssh::TotpFill>>,
    pub open: bool,
    pub generation: u64,
}

pub type Pending = Arc<Mutex<Prompts>>;

/// Where prompts go: the webview in the app, a recorder in tests.
pub trait Emitter: Send + Sync {
    fn prompt(&self, req: &PromptRequest);
    /// A tunnel run changed state.
    fn tunnel(&self, _s: &crate::commands::tunnels::TunnelStatus) {}
    /// The emitter beneath a per-attempt wrapper, for work that outlives the attempt (a host's
    /// auto-started tunnels): its prompts must not carry the tab's attempt id. `None`: use this one.
    fn untagged(&self) -> Option<Arc<dyn Emitter>> {
        None
    }
}

pub struct AppState {
    pub paths: Paths,
    /// std Mutex: never held across an await.
    pub inner: Mutex<Option<Unlocked>>,
    pub pool: Mutex<Arc<ConnectionPool>>,
    pub sessions: Arc<Mutex<HashMap<String, Session>>>,
    pub tunnels: Arc<crate::commands::tunnels::TunnelManager>,
    /// Open SFTP sessions by id; lock drops them.
    pub sftp: crate::commands::sftp::SftpSessions,
    /// Running edits by id; only an explicit stop (the UI's Stop, closing the Files view or the
    /// tab), lock or app exit ends one (P52): closing the SFTP session does not.
    pub edits: crate::commands::edit::Edits,
    pub transfers: Arc<crate::transfers::TransferManager>,
    /// Live multi-host runs; lock drops them, which cancels them.
    pub runs: crate::commands::run::Runs,
    /// Transfer slots per SSH connection (ruling 10, P18): every SFTP session on one connection
    /// shares them. Dead connections are pruned on the next lookup.
    pub slots: Mutex<Vec<(std::sync::Weak<Connection>, Arc<tokio::sync::Semaphore>)>>,
    pub prompts: Pending,
    pub prompt_timeout: Duration,
    /// Tab connects still dialing, by the UI's attempt id; `cancel_connect` stops one.
    pub dials: crate::commands::session::Dials,
    /// Serialises the read-modify-write of `recent.json`.
    pub recent_lock: Mutex<()>,
    /// Held for a whole setup, unlock, recover, passphrase change or `unlock-totp.age` write, so two writers of the
    /// key files never overlap.
    pub key_file_lock: Mutex<()>,
    /// `Some` while the app is in `NeedsCode`. `inner` stays `None`, so every vault command answers `Locked`.
    pub needs_code: Mutex<Option<NeedsCode>>,
    pub code_limit: Mutex<CodeLimit>,
    /// The two-step key being set up, in memory only until a correct confirm code; dropped on cancel and lock.
    pub two_step_setup: Mutex<Option<UnlockCode>>,
    #[cfg(test)]
    pub hooks: test_support::Hooks,
}

/// Runs `f` on the blocking pool: vault commits, scrypt and key generation must not stall
/// the async runtime.
pub async fn blocking<T: Send + 'static>(
    s: &Arc<AppState>,
    f: impl FnOnce(&AppState) -> Result<T> + Send + 'static,
) -> Result<T> {
    let s = s.clone();
    tauri::async_runtime::spawn_blocking(move || f(&s))
        .await
        .map_err(|e| AppError::new("Internal", e.to_string()))?
}

pub fn guard<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

pub fn parse_id(s: &str) -> Result<EntityId> {
    EntityId::deserialize(IntoDeserializer::<serde::de::value::Error>::into_deserializer(s))
        .map_err(|_| AppError::invalid(format!("not an id: {s:?}")))
}

impl AppState {
    /// Everything under `root` (`data_dir()/hopkeel` in the app); the known-hosts file and
    /// `.ssh` dir default to the user's own.
    pub fn new(root: PathBuf) -> Self {
        let ssh_dir = dirs::home_dir().unwrap_or_default().join(".ssh");
        Self {
            paths: Paths {
                root: root.clone(),
                vault: root.join("vaults").join("personal"),
                keys: root.join("device"),
                recent: root.join("recent.json"),
                known_hosts: None,
                ssh_dir,
                edit: root.with_extension("edit"),
            },
            inner: Mutex::new(None),
            pool: Mutex::new(Arc::new(ConnectionPool::new())),
            sessions: Arc::default(),
            tunnels: Arc::default(),
            sftp: Default::default(),
            edits: Default::default(),
            transfers: Arc::default(),
            runs: Default::default(),
            slots: Mutex::default(),
            prompts: Arc::default(),
            prompt_timeout: PROMPT_TIMEOUT,
            dials: Default::default(),
            recent_lock: Mutex::new(()),
            key_file_lock: Mutex::new(()),
            needs_code: Mutex::new(None),
            code_limit: Mutex::default(),
            two_step_setup: Mutex::new(None),
            #[cfg(test)]
            hooks: test_support::Hooks::default(),
        }
    }

    pub fn with<T>(&self, f: impl FnOnce(&mut Unlocked) -> Result<T>) -> Result<T> {
        match guard(&self.inner).as_mut() {
            Some(u) => f(u),
            None => Err(AppError::locked()),
        }
    }

    /// The vault's pins plus a fresh read of the user's known_hosts file, built per connect
    /// so setup and unlock never depend on that file and edits to it apply at once.
    pub fn known_hosts(&self) -> Result<KnownHosts> {
        let entries = self.with(|u| Ok(u.vault.known_hosts().cloned().collect()))?;
        Ok(KnownHosts::new(entries, self.paths.known_hosts.clone())?)
    }
}

#[cfg(test)]
pub mod test_support {
    use super::*;

    pub struct Recorder(pub Mutex<Vec<PromptRequest>>);

    /// Points where a test can force an interleaving.
    #[derive(Default)]
    pub struct Hooks {
        /// When set, a correct unlock code pauses just before the vault is opened: it sends on the first channel,
        /// then waits on the second.
        pub park_submit:
            Mutex<Option<(std::sync::mpsc::Sender<()>, std::sync::mpsc::Receiver<()>)>>,
        /// Counts `lock` getting past its first step.
        pub lock_steps: std::sync::atomic::AtomicU32,
        /// When set, `recover` fails as if re-sealing the vault failed, after the device key was replaced.
        pub fail_reseal: std::sync::atomic::AtomicBool,
        /// A rotation reaching a named point sends on the first channel, then waits on the second.
        #[expect(clippy::type_complexity, reason = "test-only hook table")]
        pub park_rotate: Mutex<
            HashMap<
                &'static str,
                (
                    tokio::sync::oneshot::Sender<()>,
                    tokio::sync::oneshot::Receiver<()>,
                ),
            >,
        >,
    }

    impl Emitter for Recorder {
        fn prompt(&self, req: &PromptRequest) {
            guard(&self.0).push(req.clone());
        }
    }

    /// A state rooted in a temp dir with no reach into the user's home.
    pub fn state() -> (tempfile::TempDir, AppState) {
        let d = tempfile::tempdir().unwrap();
        let mut s = AppState::new(d.path().to_path_buf());
        s.paths.known_hosts = Some(d.path().join("known_hosts"));
        s.paths.ssh_dir = d.path().join("ssh");
        (d, s)
    }

    /// Set up and unlocked.
    pub async fn unlocked() -> (tempfile::TempDir, AppState) {
        let (d, s) = state();
        s.setup("correct horse battery".into(), "test".into())
            .unwrap();
        (d, s)
    }
}
