//! Process-wide state: the unlocked key store and vault, the connection pool, open shell
//! sessions and prompts waiting for the UI.
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Duration;

use hopkeel_core::crypto::{KeyStore, UnlockCode};
use hopkeel_core::local::LocalShell;
use hopkeel_core::model::{EntityId, Host, Identity, Snippet, SshKey, Tunnel, View};
use hopkeel_core::ssh::known_hosts::KnownHosts;
use hopkeel_core::ssh::{Connection, ConnectionPool, ShellChannel};
use hopkeel_core::vault::{find_unique, Vault};
use hopkeel_core::verify::TrustState;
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
    /// The device-local vault registry (M3-R13).
    pub registry: PathBuf,
    /// Team vault trust states, `<vault-id>.toml`; never committed.
    pub trust: PathBuf,
    /// Conflicted local versions per team vault, `<vault-id>/…` (M3-R10).
    pub conflicts: PathBuf,
    /// Where team vault clones live (`<vault-id>/`, and `pending-…/` before trust).
    pub teams: PathBuf,
    /// Pending invites this device made (M3-R20), codes hashed; never committed.
    pub invites: PathBuf,
    /// Where `import_ssh_dir` and the default `import_ssh_config` look.
    pub ssh_dir: PathBuf,
    /// Private temp copies of files being edited in a local app; never inside `root`.
    pub edit: PathBuf,
    /// The remote desktop sign-in window's data, `<server id>/<idp host>/` (M3b-R2); under
    /// the cache directory, wiped unless the server stays signed in.
    pub guac_signin: PathBuf,
}

pub struct Unlocked {
    /// Shared with the vaults, which sign every commit with it.
    pub keys: Arc<KeyStore>,
    pub vaults: Vaults,
}

/// One open vault with what the app knows about where it came from.
pub struct OpenVault {
    pub vault: Vault,
    /// Sync trust for a team vault; None for the personal one.
    pub trust: Option<TrustState>,
    pub path: PathBuf,
    /// What its last sync this session said; None before one.
    pub last: Option<LastSync>,
    /// What the last round left for the user (sign in, or its error); None after a round that
    /// reached the engine.
    pub attention: Option<crate::sync_service::SyncAttention>,
}

impl OpenVault {
    /// Saves this vault's trust state to `dir`, keeping the vault's copy of its trusted head in
    /// step: the security refusal then counts exactly what Ready to send lists (owner R2). The one
    /// way the app saves a trust state it holds.
    pub fn keep_trust(&mut self, dir: &std::path::Path) -> Result<()> {
        if let Some(t) = &self.trust {
            self.vault.note_trusted_head(t.trusted_head.as_ref());
            t.save(dir)?;
        }
        Ok(())
    }
}

pub struct LastSync {
    pub state: hopkeel_core::sync::SyncState,
    pub unverified: usize,
}

/// The open vaults in opening order: personal first, then team vaults in registry order (M3-R12).
/// Entity ids are global; `add` is the only way in, and it refuses ids an earlier vault holds, so no
/// lookup can ever be ambiguous.
pub struct Vaults {
    personal: OpenVault,
    teams: Vec<OpenVault>,
    /// Each team vault's opening order, fixed at `add`: precedence and `put_back`'s place follow
    /// it, never a list index (which shifts while vaults are out).
    order: HashMap<EntityId, u64>,
    next: u64,
    /// Team vaults taken out for a while (`take`): (their order, vault id, their ids with
    /// "<name> (<id>)"). Vaults opened after them keep refusing those ids until `put_back`.
    held: Vec<(u64, EntityId, std::collections::BTreeMap<EntityId, String>)>,
    /// Held vaults removed meanwhile: `put_back` drops them instead of returning them.
    removed: std::collections::HashSet<EntityId>,
    /// Each team vault's `Vault::writes` when the sync service last asked (`take_changed`).
    seen: HashMap<EntityId, u64>,
}

macro_rules! find {
    ($name:ident, $get:ident, $t:ty) => {
        /// `(owning vault, entity)`; `Conflict` if an id is in more than one vault (M3-R12).
        pub fn $name(&self, id: EntityId) -> Result<Option<(EntityId, &$t)>> {
            Ok(find_unique(self.iter().map(|o| &o.vault), |v| v.$get(id))?)
        }
    };
}

impl Vaults {
    pub fn new(personal: OpenVault) -> Self {
        Self {
            personal,
            teams: vec![],
            order: HashMap::new(),
            next: 0,
            held: vec![],
            removed: Default::default(),
            seen: HashMap::new(),
        }
    }

    /// Adds a vault opened after the others. An id an earlier vault holds is refused as a load error in this one.
    pub fn add(&mut self, v: OpenVault) -> Result<()> {
        let id = v.vault.id();
        if self.iter().any(|o| o.vault.id() == id) {
            return Err(AppError::new("Conflict", "that vault is already open"));
        }
        self.order.insert(id, self.next);
        self.next += 1;
        self.teams.push(v);
        self.reconcile()
    }

    fn order_of(&self, id: EntityId) -> u64 {
        self.order.get(&id).copied().unwrap_or(u64::MAX)
    }

    /// M3-R12 after every mutation and sync: each team vault refuses exactly the ids the vaults
    /// opened before it hold now (a refusal whose original was deleted is lifted). Free with no
    /// team vaults; a vault re-reads from disk only when what it must refuse changed.
    pub fn reconcile(&mut self) -> Result<()> {
        for i in 0..self.teams.len() {
            let (before, rest) = self.teams.split_at_mut(i);
            let earlier: Vec<&Vault> = std::iter::once(&self.personal.vault)
                .chain(before.iter().map(|o| &o.vault))
                .collect();
            let order = &self.order;
            let Some(mine) = rest
                .first()
                .map(|o| order.get(&o.vault.id()).copied().unwrap_or(u64::MAX))
            else {
                continue;
            };
            let mut held = std::collections::BTreeMap::new();
            for (_, _, ids) in self.held.iter().filter(|(o, _, _)| *o < mine) {
                held.extend(ids.iter().map(|(k, v)| (*k, v.clone())));
            }
            if let Some(o) = rest.first_mut() {
                o.vault.retake_ids_with(&earlier, &held)?;
            }
        }
        Ok(())
    }

    /// Takes team vault `id` out (for a removal); ids are reconciled for the vaults after it.
    pub fn remove(&mut self, id: EntityId) -> Option<OpenVault> {
        let at = self.teams.iter().position(|o| o.vault.id() == id)?;
        self.order.remove(&id);
        Some(self.teams.remove(at))
    }

    /// Takes team vault `id` out with its opening order, for work that must not hold the state
    /// lock (a sync's network round); `put_back` returns it to its place. Its ids stay reserved
    /// meanwhile, so a later vault's copy of one never becomes findable (M3-R12).
    pub fn take(&mut self, id: EntityId) -> Option<(u64, OpenVault)> {
        let at = self.teams.iter().position(|o| o.vault.id() == id)?;
        let order = self.order_of(id);
        let o = self.teams.remove(at);
        let by = format!("{} ({})", o.vault.name(), o.vault.id());
        let ids = o.vault.entity_ids().into_iter().map(|i| (i, by.clone()));
        self.held.push((order, id, ids.collect()));
        Some((order, o))
    }

    /// Returns a vault `take` took, before every vault opened after it. `Ok(false)`: it was
    /// removed while out (`mark_removed`) and is dropped; the caller deletes its files.
    pub fn put_back(&mut self, order: u64, o: OpenVault) -> Result<bool> {
        let id = o.vault.id();
        // Cleared first: a refused put-back must not leave its ids reserved for ever.
        self.held.retain(|(_, v, _)| *v != id);
        if self.removed.remove(&id) {
            self.reconcile()?;
            return Ok(false);
        }
        if self.iter().any(|x| x.vault.id() == id) {
            return Err(AppError::new("Conflict", "that vault is already open"));
        }
        self.order.insert(id, order);
        let at = self
            .teams
            .iter()
            .position(|x| self.order_of(x.vault.id()) > order)
            .unwrap_or(self.teams.len());
        self.teams.insert(at, o);
        self.reconcile()?;
        Ok(true)
    }

    /// Team vault `id` is out (`take`) and not removed.
    pub fn is_held(&self, id: EntityId) -> bool {
        !self.removed.contains(&id) && self.held.iter().any(|(_, v, _)| *v == id)
    }

    /// A held vault was removed: `put_back` will drop it.
    pub fn mark_removed(&mut self, id: EntityId) {
        if self.is_held(id) {
            self.removed.insert(id);
        }
    }

    /// Records a team vault's last sync.
    pub fn set_last(&mut self, id: EntityId, last: LastSync) {
        if let Some(o) = self.get_mut(id) {
            o.last = Some(last);
        }
    }

    /// The vaults with a remote written locally since the last call (a debounced sync follows a
    /// local change). A vault seen for the first time only starts being watched.
    pub fn take_changed(&mut self) -> Vec<EntityId> {
        let mut out = vec![];
        let synced = std::iter::once(&self.personal).filter(|o| o.trust.is_some());
        for o in synced.chain(&self.teams) {
            let (id, w) = (o.vault.id(), o.vault.writes());
            if self.seen.insert(id, w).is_some_and(|before| before != w) {
                out.push(id);
            }
        }
        out
    }

    pub fn iter(&self) -> impl Iterator<Item = &OpenVault> {
        std::iter::once(&self.personal).chain(&self.teams)
    }

    pub fn get(&self, id: EntityId) -> Option<&OpenVault> {
        self.iter().find(|o| o.vault.id() == id)
    }

    pub fn get_mut(&mut self, id: EntityId) -> Option<&mut OpenVault> {
        std::iter::once(&mut self.personal)
            .chain(&mut self.teams)
            .find(|o| o.vault.id() == id)
    }

    /// Two different open vaults, both to change (a copy or move between them); None if either
    /// is not open (out for a sync, or unknown) or they are the same.
    pub fn pair_mut(&mut self, a: EntityId, b: EntityId) -> Option<(&mut Vault, &mut Vault)> {
        let (mut x, mut y) = (None, None);
        for o in std::iter::once(&mut self.personal).chain(&mut self.teams) {
            let id = o.vault.id();
            if id == a {
                x = Some(&mut o.vault);
            } else if id == b {
                y = Some(&mut o.vault);
            }
        }
        x.zip(y)
    }

    pub fn personal(&self) -> &Vault {
        &self.personal.vault
    }

    pub fn personal_mut(&mut self) -> &mut Vault {
        &mut self.personal.vault
    }

    /// A vault by the id the UI sent.
    pub fn vault(&self, id: EntityId) -> Result<&Vault> {
        self.get(id)
            .map(|o| &o.vault)
            .ok_or_else(|| AppError::invalid("unknown vault"))
    }

    pub fn vault_mut(&mut self, id: EntityId) -> Result<&mut Vault> {
        self.get_mut(id)
            .map(|o| &mut o.vault)
            .ok_or_else(|| AppError::invalid("unknown vault"))
    }

    find!(find_host, host, Host);
    find!(find_identity, identity, Identity);
    find!(find_key, key, SshKey);
    find!(find_snippet, snippet, Snippet);
    find!(find_tunnel, tunnel, Tunnel);
    find!(find_view, view, View);

    /// The vault holding the entity `id`, of any kind (`NotFound` if none, `Conflict` if several).
    pub fn owner(&self, id: EntityId) -> Result<EntityId> {
        let mut hits = self
            .iter()
            .filter(|o| o.vault.holds(id))
            .map(|o| o.vault.id());
        match (hits.next(), hits.next()) {
            (Some(v), None) => Ok(v),
            (None, _) => Err(AppError::not_found("entity")),
            _ => Err(AppError::new(
                "Conflict",
                "an id is used by more than one vault",
            )),
        }
    }

    /// The one vault holding all of `ids` (`NotFound` if one is nowhere, invalid if they span vaults).
    pub fn single_owner(&self, ids: &[EntityId]) -> Result<EntityId> {
        let mut owner = None;
        for id in ids {
            let v = self.owner(*id)?;
            if owner.is_some_and(|o| o != v) {
                return Err(AppError::invalid("those items are in different vaults"));
            }
            owner = Some(v);
        }
        owner.ok_or_else(|| AppError::invalid("nothing selected"))
    }

    /// The vault that holds `id`, to change it.
    pub fn of_mut(&mut self, id: EntityId) -> Result<&mut Vault> {
        let v = self.owner(id)?;
        self.vault_mut(v)
    }

    /// The vault holding host `id`.
    pub fn of_host(&self, id: EntityId) -> Result<&Vault> {
        let (v, _) = self
            .find_host(id)?
            .ok_or_else(|| AppError::not_found("host"))?;
        self.vault(v)
    }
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
    /// Save output (P96): the writer while saving, shared with the pump that feeds it.
    pub save: crate::commands::session::SaveSlot,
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
    /// A team vault clone or create reached a step.
    fn vault(&self, _p: &crate::commands::vaults::VaultProgress) {}
    /// A sync round ended.
    fn sync(&self, _e: &crate::sync_service::SyncEvent) {}
    /// Re-encryption moved on, finished or failed (spec §6.4).
    fn reencrypt(&self, _e: &crate::commands::members::ReencryptEvent) {}
    /// A join request was matched or withdrawn, or a join was approved or declined (M3-R20).
    fn join(&self, _e: &crate::commands::invites::JoinEvent) {}
    fn pairing(&self, _e: &crate::commands::devices::PairingEvent) {}
    /// Nearby (M3-R21): devices found, a pairing request received nearby, a session's end.
    fn nearby(&self, _e: &crate::commands::nearby::NearbyEvent) {}
    /// A sync round applied another device's change to this person's recovery key.
    fn recovery_changed(&self, _e: &crate::commands::vaults::RecoveryChangedEvent) {}
    /// A remote desktop server's sign-in changed (M3b). Never carries a token.
    fn guac(&self, _e: &crate::commands::guac::GuacEvent) {}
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
    /// Team vault clones waiting for trust on first use, by vault id; lock drops them.
    pub setups: crate::commands::vaults::Setups,
    /// Background sync: settings, and which vault is syncing (one round at a time per vault).
    pub sync: crate::sync_service::SyncService,
    /// Per team vault: the credential helper's last accepted credentials, from a user-started
    /// round. Background rounds sign in with these and never run the helper. Lock drops them.
    pub helper_creds: Mutex<HashMap<EntityId, hopkeel_core::sync::transport::ApprovedSlot>>,
    /// Re-encryptions committed but not pushed yet; lock drops them.
    pub reencrypts: crate::commands::members::Reencrypts,
    /// The tip an admin was shown before "Remove refused changes…", by vault: the round's lease.
    pub remove_refused: Mutex<std::collections::HashMap<EntityId, hopkeel_core::store::ChangeId>>,
    /// Join requests matched to this device's invites; lock drops them.
    pub joins: crate::commands::invites::Joins,
    /// Pairing requests found by a typed code, and this device's own pairing; lock drops them.
    pub pairings: crate::commands::devices::Pairings,
    /// The running nearby session and the join request kept for it (M3-R21); lock drops them.
    pub nearby: crate::commands::nearby::Nearby,
    /// Remote desktop sign-ins and tunnels (M3b), memory only.
    pub guac: crate::commands::guac::Guac,
    /// The latest `hopkeel://` link, parsed, waiting for the UI (behind unlock).
    pub links: crate::commands::links::Links,
    /// Each team vault's Ready to send count, by what decides it (owner R2): worked out outside the
    /// state lock, only when the key moves.
    pub outbox_counts: crate::commands::outbox::Counts,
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

/// One stderr line, the error kind only (ruling P93, RS-14).
#[expect(
    clippy::print_stderr,
    reason = "no logging crate (ruling P93); the owner's diagnostics read stderr"
)]
fn log_reconcile_failure(kind: &str) {
    eprintln!("hopkeel: could not reconcile vault ids: {kind}");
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
                registry: root.join("vaults.toml"),
                trust: root.join("trust"),
                conflicts: root.join("conflicts"),
                teams: root.join("vaults"),
                invites: root.join("invites.toml"),
                known_hosts: None,
                ssh_dir,
                edit: root.with_extension("edit"),
                guac_signin: root.with_extension("guac-signin"),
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
            setups: Mutex::default(),
            sync: Default::default(),
            helper_creds: Mutex::default(),
            remove_refused: Default::default(),
            reencrypts: Default::default(),
            joins: Default::default(),
            pairings: Default::default(),
            nearby: Default::default(),
            guac: Default::default(),
            links: Default::default(),
            outbox_counts: Default::default(),
            #[cfg(test)]
            hooks: test_support::Hooks::default(),
        }
    }

    /// Runs `f` on the unlocked state, then reconciles ids across vaults (M3-R12), whatever `f`
    /// returned: a failed write may have changed part of a vault. Every mutation goes through here.
    pub fn with<T>(&self, f: impl FnOnce(&mut Unlocked) -> Result<T>) -> Result<T> {
        match guard(&self.inner).as_mut() {
            Some(u) => {
                let r = f(u);
                // Never masks what `f` did: a failed reconcile leaves duplicates that `find_*`
                // answers with `Conflict` (fail closed), and the next call retries it.
                if let Err(e) = u.vaults.reconcile() {
                    log_reconcile_failure(&e.kind);
                }
                r
            }
            None => Err(AppError::locked()),
        }
    }

    /// Pins come from the personal vault only: a team vault can never plant one (M3), so a
    /// teammate cannot vouch for a host key on this device.
    /// The vault's pins plus a fresh read of the user's known_hosts file, built per connect
    /// so setup and unlock never depend on that file and edits to it apply at once.
    pub fn known_hosts(&self) -> Result<KnownHosts> {
        let entries = self.with(|u| Ok(u.vaults.personal().known_hosts().cloned().collect()))?;
        Ok(KnownHosts::new(entries, self.paths.known_hosts.clone())?)
    }
}

#[cfg(test)]
pub mod test_support {
    use super::*;

    /// Keeps every prompt and event it is sent, each kind in its own list.
    #[derive(Default)]
    pub struct RecordingEmitter {
        pub prompts: Mutex<Vec<PromptRequest>>,
        pub tunnel: Mutex<Vec<crate::commands::tunnels::TunnelStatus>>,
        pub vault: Mutex<Vec<crate::commands::vaults::VaultProgress>>,
        pub sync: Mutex<Vec<crate::sync_service::SyncEvent>>,
        pub reencrypt: Mutex<Vec<crate::commands::members::ReencryptEvent>>,
        pub join: Mutex<Vec<crate::commands::invites::JoinEvent>>,
        pub pairing: Mutex<Vec<crate::commands::devices::PairingEvent>>,
        pub nearby: Mutex<Vec<crate::commands::nearby::NearbyEvent>>,
        pub recovery_changed: Mutex<Vec<crate::commands::vaults::RecoveryChangedEvent>>,
        pub guac: Mutex<Vec<crate::commands::guac::GuacEvent>>,
    }

    impl Emitter for RecordingEmitter {
        fn prompt(&self, req: &PromptRequest) {
            guard(&self.prompts).push(req.clone());
        }
        fn tunnel(&self, s: &crate::commands::tunnels::TunnelStatus) {
            guard(&self.tunnel).push(s.clone());
        }
        fn vault(&self, p: &crate::commands::vaults::VaultProgress) {
            guard(&self.vault).push(p.clone());
        }
        fn sync(&self, e: &crate::sync_service::SyncEvent) {
            guard(&self.sync).push(e.clone());
        }
        fn reencrypt(&self, e: &crate::commands::members::ReencryptEvent) {
            guard(&self.reencrypt).push(e.clone());
        }
        fn join(&self, e: &crate::commands::invites::JoinEvent) {
            guard(&self.join).push(e.clone());
        }
        fn pairing(&self, e: &crate::commands::devices::PairingEvent) {
            guard(&self.pairing).push(e.clone());
        }
        fn nearby(&self, e: &crate::commands::nearby::NearbyEvent) {
            guard(&self.nearby).push(e.clone());
        }
        fn recovery_changed(&self, e: &crate::commands::vaults::RecoveryChangedEvent) {
            guard(&self.recovery_changed).push(e.clone());
        }
        fn guac(&self, e: &crate::commands::guac::GuacEvent) {
            guard(&self.guac).push(e.clone());
        }
    }

    /// Points where a test can force an interleaving.
    #[derive(Default)]
    pub struct Hooks {
        /// When set, a correct unlock code pauses just before the vault is opened: it sends on the first channel,
        /// then waits on the second.
        pub park_submit:
            Mutex<Option<(std::sync::mpsc::Sender<()>, std::sync::mpsc::Receiver<()>)>>,
        /// Counts `lock` getting past its first step.
        pub lock_steps: std::sync::atomic::AtomicU32,
        /// When set, `regenerate_recovery` fails writing the key file after the vaults took the key.
        pub fail_recovery_file: std::sync::atomic::AtomicBool,
        /// When set, `recover` fails as if re-sealing the vault failed, after the device key was replaced.
        pub fail_reseal: std::sync::atomic::AtomicBool,
        /// Runs just before a team vault's round pushes (after its fetch and apply).
        pub before_push: Mutex<Option<std::sync::Arc<dyn Fn() + Send + Sync>>>,
        /// Runs in a connect's quiet retry after its sync round, before the host is prepared again
        /// (as if that round had brought a teammate's change).
        #[expect(clippy::type_complexity, reason = "test-only hook")]
        pub before_reprepare:
            Mutex<Option<std::sync::Arc<dyn Fn(&crate::state::AppState) + Send + Sync>>>,
        /// A rotation or sync round reaching a named point sends on the first channel, then waits on the second.
        #[expect(clippy::type_complexity, reason = "test-only hook table")]
        pub park_at: Mutex<
            HashMap<
                &'static str,
                (
                    tokio::sync::oneshot::Sender<()>,
                    tokio::sync::oneshot::Receiver<()>,
                ),
            >,
        >,
    }

    /// Test forms are built without a state; this fills in the vault a new item goes in.
    pub trait InVault: Sized {
        fn in_vault(self, s: &AppState) -> Self;
    }
    macro_rules! in_vault {
        ($($t:ty),*) => {$(impl InVault for $t {
            fn in_vault(mut self, s: &AppState) -> Self {
                self.vault_id = pid(s);
                self
            }
        })*};
    }
    in_vault!(
        crate::commands::hosts::HostForm,
        crate::commands::hosts::IdentityForm,
        crate::commands::snippets::SnippetForm,
        crate::commands::tunnels::TunnelForm
    );

    /// The personal vault's id, for the forms that create things.
    pub fn pid(s: &AppState) -> Option<String> {
        s.with(|u| Ok(u.vaults.personal().id().to_string())).ok()
    }

    /// The personal vault's id, for the commands that take one.
    pub fn pv(s: &AppState) -> String {
        s.with(|u| Ok(u.vaults.personal().id().to_string()))
            .unwrap()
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

#[cfg(test)]
mod tests {
    use super::test_support::*;
    use super::*;
    use crate::commands::hosts::HostForm;
    use hopkeel_core::model::FolderPath;
    use hopkeel_core::model::Host;

    fn host_form(label: &str, vault_id: Option<String>) -> HostForm {
        HostForm {
            vault_id,
            id: None,
            label: label.into(),
            hostname: format!("{label}.example.com"),
            port: None,
            username: None,
            folder: vec![],
            identity: None,
            no_identity: false,
            jump: None,
            env: Default::default(),
            startup_snippet: None,
            tags: vec![],
            terminal: None,
            detect_os: None,
            agent_forward: None,
            proxy: None,
            no_proxy: false,
            no_startup_snippet: false,
            startup_seen: None,
        }
    }

    /// A second, personal-style vault holding a copy of host `h` (same id).
    fn second_vault(h: Option<&Host>) -> (tempfile::TempDir, OpenVault) {
        let d = tempfile::tempdir().unwrap();
        let mut v = Vault::create(d.path(), "team", None).unwrap();
        if let Some(h) = h {
            v.put_host(&FolderPath::root(), h.clone()).unwrap();
        }
        // Reopened, as a vault arriving from disk is.
        let vault = Vault::open(d.path(), None).unwrap();
        let ov = OpenVault {
            vault,
            trust: None,
            path: d.path().to_path_buf(),
            last: None,
            attention: None,
        };
        (d, ov)
    }

    async fn with_host() -> (tempfile::TempDir, AppState, EntityId, Host) {
        let (d, s) = unlocked().await;
        let id = parse_id(&s.save_host(host_form("mine", pid(&s))).unwrap()).unwrap();
        let h = s
            .with(|u| Ok(u.vaults.find_host(id)?.map(|(_, h)| h.clone())))
            .unwrap()
            .unwrap();
        (d, s, id, h)
    }

    #[tokio::test]
    async fn vaults_find_entity_across_vaults() {
        let (_d, s, id, h) = with_host().await;
        let (_d2, mut other) = second_vault(None);
        let other_host = Host {
            id: EntityId::new(),
            label: "theirs".into(),
            ..h
        };
        other
            .vault
            .put_host(&FolderPath::root(), other_host.clone())
            .unwrap();
        let (tid, pid_) = s
            .with(|u| {
                let tid = other.vault.id();
                u.vaults.add(other)?;
                Ok((tid, u.vaults.personal().id()))
            })
            .unwrap();
        s.with(|u| {
            assert_eq!(u.vaults.find_host(id)?.unwrap().0, pid_);
            assert_eq!(u.vaults.find_host(other_host.id)?.unwrap().0, tid);
            assert!(u.vaults.find_host(EntityId::new())?.is_none());
            assert_eq!(u.vaults.owner(other_host.id)?, tid);
            Ok(())
        })
        .unwrap();
        // The list shows both, each with its vault.
        let rows = s.list_hosts().unwrap();
        assert_eq!(rows.len(), 2);
        assert!(rows
            .iter()
            .any(|r| r.id == other_host.id.to_string() && r.vault_id == tid.to_string()));
    }

    #[tokio::test]
    async fn create_takes_vault_id() {
        let (_d, s, id, _h) = with_host().await;
        let e = s.save_host(host_form("x", None)).unwrap_err();
        assert_eq!(e.kind, "InvalidInput");
        assert!(e.message.contains("Choose a vault"), "{}", e.message);
        let e = s
            .save_host(host_form("x", Some(EntityId::new().to_string())))
            .unwrap_err();
        assert_eq!(e.kind, "InvalidInput", "unknown vault");
        // An edit finds its vault by the host's id; the form's vault_id is ignored.
        let mut f = s.get_host(id.to_string()).unwrap();
        f.label = "renamed".into();
        s.save_host(f).unwrap();
        assert_eq!(s.list_hosts().unwrap()[0].label, "renamed");
    }

    #[tokio::test]
    async fn duplicate_id_in_later_vault_is_a_load_error_and_never_shadows() {
        let (_d, s, id, h) = with_host().await;
        let (_d2, team) = second_vault(Some(&h));
        let (_d3, team2) = second_vault(Some(&h));
        s.with(|u| {
            u.vaults.add(team)?;
            u.vaults.add(team2)?;
            // Personal wins; each later vault lists the refusal and holds no copy.
            assert_eq!(u.vaults.find_host(id)?.unwrap().0, u.vaults.personal().id());
            for o in u.vaults.iter().skip(1) {
                assert!(o.vault.host(id).is_none());
                assert_eq!(
                    o.vault.load_errors().last().unwrap().reason,
                    format!(
                        "mine: id already used by personal ({})",
                        u.vaults.personal().id()
                    )
                );
            }
            Ok(())
        })
        .unwrap();
        assert_eq!(s.list_hosts().unwrap().len(), 1);
        // A team vault opened first wins over a later one.
        let (_d4, s2) = unlocked().await;
        let (_d5, a) = second_vault(Some(&h));
        let (_d6, b) = second_vault(Some(&h));
        let (aid, bid) = (a.vault.id(), b.vault.id());
        s2.with(|u| {
            u.vaults.add(a)?;
            u.vaults.add(b)?;
            assert_eq!(u.vaults.find_host(id)?.unwrap().0, aid);
            assert!(u.vaults.vault(bid)?.host(id).is_none());
            assert!(u
                .vaults
                .vault(bid)?
                .load_errors()
                .last()
                .is_some_and(|e| e.reason == format!("mine: id already used by team ({aid})")));
            Ok(())
        })
        .unwrap();
    }

    #[tokio::test]
    async fn reconcile_refuses_a_later_personal_id_and_lifts_it_on_delete() {
        let (_d, s) = unlocked().await;
        let (_d2, team) = second_vault(None);
        let tid = team.vault.id();
        s.with(|u| u.vaults.add(team)).unwrap();
        // A personal host created after the team vault was added...
        let id = parse_id(&s.save_host(host_form("mine", pid(&s))).unwrap()).unwrap();
        let h = s
            .with(|u| Ok(u.vaults.find_host(id)?.map(|(_, h)| h.clone())))
            .unwrap()
            .unwrap();
        // ...whose id then arrives in the team vault (as a sync writes it).
        let theirs = Host {
            label: "theirs".into(),
            ..h
        };
        s.with(|u| {
            u.vaults
                .vault_mut(tid)?
                .put_host(&FolderPath::root(), theirs.clone())?;
            Ok(())
        })
        .unwrap();
        s.with(|u| {
            assert_eq!(u.vaults.find_host(id)?.unwrap().0, u.vaults.personal().id());
            let team = u.vaults.vault(tid)?;
            assert!(team.host(id).is_none());
            assert!(team
                .load_errors()
                .iter()
                .any(|e| e.reason.starts_with("theirs: id already used by personal")));
            Ok(())
        })
        .unwrap();
        assert_eq!(s.get_host(id.to_string()).unwrap().label, "mine");
        // Deleting the personal host lifts the refusal.
        s.delete_host(id.to_string()).unwrap();
        s.with(|u| {
            assert_eq!(u.vaults.find_host(id)?.unwrap().0, tid);
            assert!(!u
                .vaults
                .vault(tid)?
                .load_errors()
                .iter()
                .any(|e| e.reason.contains("already used")));
            Ok(())
        })
        .unwrap();
    }

    #[tokio::test]
    async fn a_taken_out_vault_keeps_its_ids_reserved_for_later_vaults() {
        let (_d, s, _, h) = with_host().await;
        let (_d2, mut a) = second_vault(None);
        let theirs = Host {
            id: EntityId::new(),
            label: "a-host".into(),
            ..h
        };
        a.vault
            .put_host(&FolderPath::root(), theirs.clone())
            .unwrap();
        let (_d3, b) = second_vault(Some(&Host {
            label: "copy".into(),
            ..theirs.clone()
        }));
        let (aid, bid) = (a.vault.id(), b.vault.id());
        s.with(|u| {
            u.vaults.add(a)?;
            u.vaults.add(b)
        })
        .unwrap();
        // A leaves for a network round: B's copy must stay refused, never findable.
        let (at, held) = s.with(|u| Ok(u.vaults.take(aid).unwrap())).unwrap();
        s.with(|u| {
            assert!(u.vaults.find_host(theirs.id)?.is_none());
            assert!(u.vaults.vault(bid)?.host(theirs.id).is_none());
            Ok(())
        })
        .unwrap();
        s.with(|u| u.vaults.put_back(at, held)).unwrap();
        s.with(|u| {
            assert_eq!(u.vaults.find_host(theirs.id)?.unwrap().0, aid);
            assert!(u.vaults.vault(bid)?.host(theirs.id).is_none());
            Ok(())
        })
        .unwrap();
    }

    #[tokio::test]
    async fn two_vaults_out_at_once_keep_their_ids_reserved_and_come_back_in_order() {
        for b_first in [true, false] {
            let (_d, s, _, h) = with_host().await;
            let host = |label: &str| Host {
                id: EntityId::new(),
                label: label.into(),
                ..h.clone()
            };
            let (ha, hb) = (host("a-host"), host("b-host"));
            let (_da, mut a) = second_vault(None);
            a.vault.put_host(&FolderPath::root(), ha.clone()).unwrap();
            let (_db, mut b) = second_vault(None);
            b.vault.put_host(&FolderPath::root(), hb.clone()).unwrap();
            // C, opened last, carries a copy of each.
            let (_dc, mut c) = second_vault(None);
            for x in [&ha, &hb] {
                let copy = Host {
                    label: format!("copy of {}", x.label),
                    ..x.clone()
                };
                c.vault.put_host(&FolderPath::root(), copy).unwrap();
            }
            let ids = [a.vault.id(), b.vault.id(), c.vault.id()];
            s.with(|u| {
                u.vaults.add(a)?;
                u.vaults.add(b)?;
                u.vaults.add(c)
            })
            .unwrap();
            let tb = s.with(|u| Ok(u.vaults.take(ids[1]).unwrap())).unwrap();
            let ta = s.with(|u| Ok(u.vaults.take(ids[0]).unwrap())).unwrap();
            s.with(|u| {
                for x in [&ha, &hb] {
                    assert!(u.vaults.find_host(x.id)?.is_none(), "{}", x.label);
                }
                Ok(())
            })
            .unwrap();
            let (first, second) = if b_first { (tb, ta) } else { (ta, tb) };
            s.with(|u| u.vaults.put_back(first.0, first.1)).unwrap();
            s.with(|u| u.vaults.put_back(second.0, second.1)).unwrap();
            s.with(|u| {
                let order: Vec<_> = u.vaults.iter().skip(1).map(|o| o.vault.id()).collect();
                assert_eq!(order, ids, "b_first={b_first}");
                assert_eq!(u.vaults.find_host(ha.id)?.unwrap().0, ids[0]);
                assert_eq!(u.vaults.find_host(hb.id)?.unwrap().0, ids[1]);
                Ok(())
            })
            .unwrap();
        }
    }

    #[tokio::test]
    async fn find_returns_conflict_on_duplicate_ids() {
        let (_d, s, id, h) = with_host().await;
        let (_d2, dup) = second_vault(Some(&h));
        s.with(|u| {
            // Around `add`, as only a bug could: two vaults now hold the id.
            u.vaults.teams.push(dup);
            assert_eq!(u.vaults.find_host(id).err().unwrap().kind, "Conflict");
            assert_eq!(u.vaults.owner(id).err().unwrap().kind, "Conflict");
            Ok(())
        })
        .unwrap();
        // The next pass through `with` reconciles: the later copy is refused, personal wins.
        assert_eq!(s.get_host(id.to_string()).unwrap().label, "mine");
    }
}
