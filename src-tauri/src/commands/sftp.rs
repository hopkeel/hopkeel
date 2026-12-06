//! SFTP sessions over a route (an open tab or a host dialled headless), their file operations,
//! and the transfers they start (`crate::transfers`). Remote paths go to the SFTP protocol as
//! they are, never through a shell.
use std::collections::HashMap;
use std::future::Future;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use hopkeel_core::model::EntityId;
use hopkeel_core::sftp::transfer::{self, CancellationToken};
use hopkeel_core::sftp::{EntryKind, RemoteEntry, Sftp};
use hopkeel_core::ssh::Connection;
use serde::Serialize;
use specta::Type;
use tauri::ipc::Channel;
use tauri::{AppHandle, State};
use tokio::sync::Semaphore;

use super::session::{AppEmitter, Sink};
use crate::error::{AppError, Result};
use crate::state::{blocking, guard, parse_id, AppState, Emitter, Paths, RouteTarget};
use crate::transfers::{Batch, ConflictChoice, Job, TransferDir, TransferEvent};

const PATH_MAX: usize = 4096;
/// Items in one upload or download call.
const ITEMS_MAX: usize = 1000;
/// Transfers at once per SSH connection (ruling 10, P18).
const SLOTS: usize = 2;
/// Case-insensitive file systems by default: containment compares case-folded there.
const FOLD_CASE: bool = cfg!(any(target_os = "macos", windows));

/// An open SFTP session, its connection's transfer slots, and the route to reopen it by.
#[derive(Clone)]
pub struct OpenSftp {
    pub(crate) sftp: Arc<Sftp>,
    pub(crate) slots: Arc<Semaphore>,
    pub(crate) conn: Arc<Connection>,
    pub(crate) route: RouteTarget,
    /// The saved host behind the route, if any: a transfer resumes over it once a tab is gone.
    pub(crate) host: Option<String>,
    /// Cancelled by lock: file operations in flight stop.
    pub(crate) stop: CancellationToken,
}

impl OpenSftp {
    /// Runs one file operation, unless a lock stops it first.
    pub(crate) async fn guarded<T>(
        &self,
        f: impl Future<Output = hopkeel_core::Result<T>>,
    ) -> Result<T> {
        tokio::select! {
            r = f => Ok(r?),
            _ = self.stop.cancelled() => Err(AppError::locked()),
        }
    }
}

/// One stderr line per failed SFTP start: the error kind and the server's banner, so a report can name the server
/// software. Ruling P93 (RS-14: kinds, never values): never the message, which can quote server text.
#[expect(
    clippy::print_stderr,
    reason = "no logging crate in M2 (ruling P93); the owner's diagnostics read stderr"
)]
fn log_open_failure(conn: &Connection, e: &hopkeel_core::CoreError) {
    eprintln!(
        "hopkeel: sftp open failed (server {}): {}",
        conn.server_id().unwrap_or("unknown"),
        e.kind()
    );
}

pub type SftpSessions = std::sync::Mutex<HashMap<String, OpenSftp>>;

#[derive(Debug, Clone, Serialize, Type)]
pub struct SftpOpened {
    pub id: String,
    /// The login directory.
    pub home: String,
    /// "the accepted host key was not saved: …"
    pub warning: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Type)]
#[serde(tag = "type", content = "data")]
pub enum EntryKindDto {
    File,
    Dir,
    /// `target` is None when unreadable; `to_dir` is false when dangling.
    Symlink {
        target: Option<String>,
        to_dir: bool,
    },
    Other,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Type)]
pub struct RemoteEntryDto {
    /// Untrusted server text.
    pub name: String,
    pub path: String,
    pub kind: EntryKindDto,
    // TS `number` (u32 is only how specta is told so): exact up to 8 PiB.
    #[specta(type = u32)]
    pub size: u64,
    /// Seconds since the Unix epoch.
    #[specta(type = Option<u32>)]
    pub mtime: Option<i64>,
    /// Permission bits (`0o7777` at most).
    pub mode: u32,
}

impl From<RemoteEntry> for RemoteEntryDto {
    fn from(e: RemoteEntry) -> Self {
        Self {
            name: e.name,
            path: e.path,
            kind: match e.kind {
                EntryKind::File => EntryKindDto::File,
                EntryKind::Dir => EntryKindDto::Dir,
                EntryKind::Symlink { target, to_dir } => EntryKindDto::Symlink { target, to_dir },
                EntryKind::Other => EntryKindDto::Other,
            },
            size: e.size,
            mtime: e.mtime,
            mode: e.mode,
        }
    }
}

pub(crate) fn check_remote(p: &str) -> Result<()> {
    if p.is_empty() || p.len() > PATH_MAX || p.contains('\0') {
        return Err(AppError::invalid(
            "a remote path is 1 to 4096 bytes with no NUL",
        ));
    }
    Ok(())
}

fn check_mode(mode: u32) -> Result<()> {
    if mode > 0o7777 {
        return Err(AppError::invalid("mode must be at most 0o7777"));
    }
    Ok(())
}

fn check_items(n: usize) -> Result<()> {
    if n == 0 || n > ITEMS_MAX {
        return Err(AppError::invalid("give 1 to 1000 items"));
    }
    Ok(())
}

/// `p` with symlinks resolved; for a path that does not exist yet, its parent resolved and
/// the name joined, so both sides of a comparison are spelled the same (`\\?\` on Windows).
pub(crate) fn resolve(p: &Path) -> PathBuf {
    if let Ok(c) = std::fs::canonicalize(p) {
        return c;
    }
    match (p.parent().map(std::fs::canonicalize), p.file_name()) {
        (Some(Ok(parent)), Some(name)) => parent.join(name),
        _ => p.to_path_buf(),
    }
}

/// Hopkeel's data directory and its key store (which may live elsewhere), resolved.
pub(crate) fn protected(p: &Paths) -> Arc<[PathBuf]> {
    [&p.root, &p.keys].into_iter().map(|d| resolve(d)).collect()
}

/// Whether `a` is `b` or inside it, component by component; `fold` ignores case.
fn within(a: &Path, b: &Path, fold: bool) -> bool {
    let parts = |p: &Path| -> Vec<String> {
        p.components()
            .map(|c| {
                let s = c.as_os_str().to_string_lossy();
                if fold {
                    s.to_lowercase()
                } else {
                    s.into_owned()
                }
            })
            .collect()
    };
    let (a, b) = (parts(a), parts(b));
    a.len() >= b.len() && a[..b.len()] == b[..]
}

/// Trust boundary (ruling 10): `p` (resolved) is neither inside Hopkeel's data nor a folder
/// holding it, so a compromised webview cannot move the key store or vault.
pub(crate) fn outside(protected: &[PathBuf], p: &Path) -> Result<()> {
    if protected
        .iter()
        .any(|d| within(p, d, FOLD_CASE) || within(d, p, FOLD_CASE))
    {
        return Err(AppError::invalid(format!(
            "{} holds Hopkeel's own data and is never transferred",
            p.display()
        )));
    }
    Ok(())
}

pub(crate) fn absolute(s: &str) -> Result<PathBuf> {
    if s.len() > PATH_MAX {
        return Err(AppError::invalid("a local path is at most 4096 bytes"));
    }
    let p = PathBuf::from(s);
    if !p.is_absolute() {
        return Err(AppError::invalid(format!("{s:?} is not an absolute path")));
    }
    Ok(p)
}

/// An upload source: absolute, existing, not a symlink, outside Hopkeel's data. Returns it
/// canonical, which is what gets opened.
// shortcut: checked here, opened later by the transfer (a race could swap in a link); upgrade
// to O_NOFOLLOW if other local processes become part of the threat model.
fn upload_source(protected: &[PathBuf], s: &str) -> Result<PathBuf> {
    let p = absolute(s)?;
    let m = std::fs::symlink_metadata(&p)
        .map_err(|_| AppError::invalid(format!("{s:?} does not exist")))?;
    if m.is_symlink() {
        return Err(AppError::invalid(format!(
            "{s:?} is a symlink; symlinks are not uploaded"
        )));
    }
    let c = std::fs::canonicalize(&p)
        .map_err(|_| AppError::invalid(format!("{s:?} does not exist")))?;
    if c.file_name().and_then(|n| n.to_str()).is_none() {
        return Err(AppError::invalid(format!("{s:?} has no UTF-8 name")));
    }
    outside(protected, &c)?;
    Ok(c)
}

/// A download folder: absolute, an existing folder; each target in it outside Hopkeel's data.
fn download_dir(protected: &[PathBuf], s: &str, remote: &[String]) -> Result<PathBuf> {
    let c = std::fs::canonicalize(absolute(s)?)
        .map_err(|_| AppError::invalid(format!("{s:?} does not exist")))?;
    if !c.is_dir() {
        return Err(AppError::invalid(format!("{s:?} is not a folder")));
    }
    for r in remote {
        let name = transfer::safe_name(hopkeel_core::sftp::base_name(r))
            .map_err(|_| AppError::invalid(format!("{r:?} does not name a file or folder")))?;
        outside(protected, &resolve(&c.join(name)))?;
    }
    distinct(remote.iter().map(|r| hopkeel_core::sftp::base_name(r)))?;
    Ok(c)
}

/// Two sources with one name would race for one target (and one `.part`).
fn distinct<'a>(names: impl Iterator<Item = &'a str>) -> Result<()> {
    let mut seen = std::collections::HashSet::new();
    for n in names {
        if !seen.insert(n) {
            return Err(AppError::invalid(format!(
                "two items are named {n:?}; transfer them separately"
            )));
        }
    }
    Ok(())
}

/// Where a transfer whose connection died resumes (P19): its host, the tab it ran over while
/// that tab is still connected, or that tab's saved host once the tab is gone. A tab without a
/// saved host (quick connect) cannot be dialled again.
fn reroute(route: &RouteTarget, host: Option<&str>, tab_alive: bool) -> Result<RouteTarget> {
    match (route, host) {
        (RouteTarget::Host(h), _) => Ok(RouteTarget::Host(h.clone())),
        (RouteTarget::Session(sid), _) if tab_alive => Ok(RouteTarget::Session(sid.clone())),
        (RouteTarget::Session(_), Some(h)) => Ok(RouteTarget::Host(h.to_owned())),
        (RouteTarget::Session(_), None) => Err(AppError::new(
            "Closed",
            "This connection was closed; reconnect and start the transfer again",
        )),
    }
}

impl AppState {
    /// Lock drains the sessions, so a found one is never from before a lock.
    pub(crate) fn open_sftp(&self, id: &str) -> Result<OpenSftp> {
        parse_id(id)?;
        guard(&self.sftp)
            .get(id)
            .cloned()
            .ok_or_else(|| AppError::not_found("SFTP session"))
    }

    /// The transfer slots of `conn`, shared by every SFTP session on it.
    fn slots_for(&self, conn: &Arc<Connection>) -> Arc<Semaphore> {
        let mut all = guard(&self.slots);
        all.retain(|(w, _)| w.strong_count() > 0);
        if let Some((_, s)) = all
            .iter()
            .find(|(w, _)| w.upgrade().is_some_and(|c| Arc::ptr_eq(&c, conn)))
        {
            return s.clone();
        }
        let s = Arc::new(Semaphore::new(SLOTS));
        all.push((Arc::downgrade(conn), s.clone()));
        s
    }

    /// Dials `route` (or reuses its connection) and opens an SFTP session on it.
    pub(crate) async fn open_route(
        self: &Arc<Self>,
        emitter: Arc<dyn Emitter>,
        route: RouteTarget,
    ) -> Result<(OpenSftp, Option<String>)> {
        let host = match &route {
            RouteTarget::Host(h) => Some(h.clone()),
            RouteTarget::Session(sid) => guard(&self.sessions)
                .get(sid)
                .and_then(|s| s.host)
                .map(|h| h.to_string()),
        };
        let routed = self.route(emitter, route.clone()).await?;
        let sftp = routed
            .conn
            .open_sftp()
            .await
            .inspect_err(|e| log_open_failure(&routed.conn, e))?;
        let o = OpenSftp {
            sftp: Arc::new(sftp),
            slots: self.slots_for(&routed.conn),
            conn: routed.conn,
            route,
            host,
            stop: CancellationToken::new(),
        };
        Ok((o, routed.warning))
    }

    pub async fn sftp_open(
        self: &Arc<Self>,
        emitter: Arc<dyn Emitter>,
        route: RouteTarget,
    ) -> Result<SftpOpened> {
        let (o, warning) = self.open_route(emitter, route).await?;
        let home = o.guarded(o.sftp.home()).await?;
        let id = EntityId::new().to_string();
        let mut m = guard(&self.sftp);
        // Under the sessions lock: a lock racing this dial either sees this session or this sees the lock.
        if guard(&self.inner).is_none() {
            return Err(AppError::locked());
        }
        m.insert(id.clone(), o);
        Ok(SftpOpened { id, home, warning })
    }

    /// Lock: every open session's operations stop and the sessions are forgotten.
    pub(crate) fn drop_sftp_sessions(&self) {
        for (_, o) in guard(&self.sftp).drain() {
            o.stop.cancel();
        }
        self.stop_edits();
    }

    /// Forgets the session; transfers it started keep it until they end.
    pub fn sftp_close(&self, id: &str) -> Result<()> {
        parse_id(id)?;
        guard(&self.sftp)
            .remove(id)
            .map(|_| ())
            .ok_or_else(|| AppError::not_found("SFTP session"))
    }

    pub async fn sftp_list(&self, id: &str, path: String) -> Result<Vec<RemoteEntryDto>> {
        check_remote(&path)?;
        let o = self.open_sftp(id)?;
        let list = o.guarded(o.sftp.list(&path)).await?;
        Ok(list.into_iter().map(Into::into).collect())
    }

    pub async fn sftp_stat(&self, id: &str, path: String) -> Result<Option<RemoteEntryDto>> {
        check_remote(&path)?;
        let o = self.open_sftp(id)?;
        Ok(o.guarded(o.sftp.stat(&path)).await?.map(Into::into))
    }

    pub async fn sftp_mkdir(&self, id: &str, path: String) -> Result<()> {
        check_remote(&path)?;
        let o = self.open_sftp(id)?;
        o.guarded(o.sftp.mkdir(&path)).await
    }

    pub async fn sftp_rename(&self, id: &str, from: String, to: String) -> Result<()> {
        check_remote(&from)?;
        check_remote(&to)?;
        let o = self.open_sftp(id)?;
        o.guarded(o.sftp.rename(&from, &to)).await
    }

    pub async fn sftp_remove(&self, id: &str, path: String, recursive: bool) -> Result<()> {
        check_remote(&path)?;
        let o = self.open_sftp(id)?;
        o.guarded(o.sftp.remove(&path, recursive)).await
    }

    pub async fn sftp_chmod(&self, id: &str, path: String, mode: u32) -> Result<()> {
        check_remote(&path)?;
        check_mode(mode)?;
        let o = self.open_sftp(id)?;
        o.guarded(o.sftp.chmod(&path, mode)).await
    }

    /// Validates every source, then starts one transfer per source; returns their ids.
    pub async fn sftp_upload(
        self: &Arc<Self>,
        id: String,
        local_paths: Vec<String>,
        remote_dir: String,
        sink: Sink<TransferEvent>,
    ) -> Result<Vec<String>> {
        check_remote(&remote_dir)?;
        check_items(local_paths.len())?;
        let (prot, sources) = blocking(self, move |s| {
            let prot = protected(&s.paths);
            let sources = local_paths
                .iter()
                .map(|p| upload_source(&prot, p))
                .collect::<Result<Vec<_>>>()?;
            distinct(
                sources
                    .iter()
                    .filter_map(|p| p.file_name().and_then(|n| n.to_str())),
            )?;
            Ok((prot, sources))
        })
        .await?;
        let open = self.open_sftp(&id)?;
        let batch = Arc::new(Batch::default());
        sources
            .into_iter()
            .map(|local| {
                let job = Job::new(
                    open.clone(),
                    TransferDir::Up,
                    local,
                    remote_dir.clone(),
                    sink.clone(),
                    batch.clone(),
                    prot.clone(),
                );
                self.add_transfer(job)
            })
            .collect()
    }

    /// Validates the folder and every source, then starts one transfer per source.
    pub async fn sftp_download(
        self: &Arc<Self>,
        id: String,
        remote_paths: Vec<String>,
        local_dir: String,
        sink: Sink<TransferEvent>,
    ) -> Result<Vec<String>> {
        check_items(remote_paths.len())?;
        for r in &remote_paths {
            check_remote(r)?;
        }
        let remote = remote_paths.clone();
        let (prot, dir) = blocking(self, move |s| {
            let prot = protected(&s.paths);
            let dir = download_dir(&prot, &local_dir, &remote)?;
            Ok((prot, dir))
        })
        .await?;
        let open = self.open_sftp(&id)?;
        let batch = Arc::new(Batch::default());
        remote_paths
            .into_iter()
            .map(|remote| {
                let job = Job::new(
                    open.clone(),
                    TransferDir::Down,
                    dir.clone(),
                    remote,
                    sink.clone(),
                    batch.clone(),
                    prot.clone(),
                );
                self.add_transfer(job)
            })
            .collect()
    }

    fn add_transfer(&self, job: Job) -> Result<String> {
        self.transfers
            .add(job, || match guard(&self.inner).as_ref() {
                Some(_) => Ok(()),
                None => Err(AppError::locked()),
            })
    }

    /// Resumes a paused or failed transfer. If its connection is gone (or it failed), the
    /// route is dialled again and a new SFTP session takes over; the `.part` carries on.
    pub async fn transfer_resume(
        self: &Arc<Self>,
        emitter: Arc<dyn Emitter>,
        id: &str,
    ) -> Result<()> {
        parse_id(id)?;
        let (job, dead) = self.transfers.resumable(id)?;
        if dead {
            let old = job.session();
            let tab_alive = match &old.route {
                RouteTarget::Session(sid) => guard(&self.sessions).get(sid).is_some_and(|s| {
                    matches!(&s.shell, crate::state::Shell::Ssh { conn, .. } if !conn.is_closed())
                }),
                RouteTarget::Host(_) => false,
            };
            let route = reroute(&old.route, old.host.as_deref(), tab_alive)?;
            let (o, _) = self.open_route(emitter, route).await?;
            // Before anything runs there: the saved host may now name another server.
            job.same_server(&o)?;
            job.reopen(o);
        }
        self.transfers.resume(id).await
    }
}

#[tauri::command]
#[specta::specta]
pub async fn sftp_open(
    app: AppHandle,
    state: State<'_, Arc<AppState>>,
    route: RouteTarget,
) -> Result<SftpOpened> {
    state
        .inner()
        .sftp_open(Arc::new(AppEmitter(app)), route)
        .await
}

#[tauri::command]
#[specta::specta]
pub async fn sftp_close(state: State<'_, Arc<AppState>>, id: String) -> Result<()> {
    // An edit keeps its own handle on the connection: closing the view first saves it (P27).
    state.sftp_close(&id)
}

#[tauri::command]
#[specta::specta]
pub async fn sftp_list(
    state: State<'_, Arc<AppState>>,
    id: String,
    path: String,
) -> Result<Vec<RemoteEntryDto>> {
    state.sftp_list(&id, path).await
}

/// The entry itself (a symlink is not followed); null if nothing is there.
#[tauri::command]
#[specta::specta]
pub async fn sftp_stat(
    state: State<'_, Arc<AppState>>,
    id: String,
    path: String,
) -> Result<Option<RemoteEntryDto>> {
    state.sftp_stat(&id, path).await
}

#[tauri::command]
#[specta::specta]
pub async fn sftp_mkdir(state: State<'_, Arc<AppState>>, id: String, path: String) -> Result<()> {
    state.sftp_mkdir(&id, path).await
}

/// Fails if `to` exists.
#[tauri::command]
#[specta::specta]
pub async fn sftp_rename(
    state: State<'_, Arc<AppState>>,
    id: String,
    from: String,
    to: String,
) -> Result<()> {
    state.sftp_rename(&id, from, to).await
}

/// A non-empty folder only with `recursive`; a symlink is removed, never what it points to.
#[tauri::command]
#[specta::specta]
pub async fn sftp_remove(
    state: State<'_, Arc<AppState>>,
    id: String,
    path: String,
    recursive: bool,
) -> Result<()> {
    state.sftp_remove(&id, path, recursive).await
}

#[tauri::command]
#[specta::specta]
pub async fn sftp_chmod(
    state: State<'_, Arc<AppState>>,
    id: String,
    path: String,
    mode: u32,
) -> Result<()> {
    state.sftp_chmod(&id, path, mode).await
}

/// Returns one transfer id per local path, in order.
#[tauri::command]
#[specta::specta]
pub async fn sftp_upload(
    state: State<'_, Arc<AppState>>,
    id: String,
    local_paths: Vec<String>,
    remote_dir: String,
    on_event: Channel<TransferEvent>,
) -> Result<Vec<String>> {
    state
        .inner()
        .sftp_upload(
            id,
            local_paths,
            remote_dir,
            Arc::new(move |e| {
                let _ = on_event.send(e);
            }),
        )
        .await
}

/// Returns one transfer id per remote path, in order.
#[tauri::command]
#[specta::specta]
pub async fn sftp_download(
    state: State<'_, Arc<AppState>>,
    id: String,
    remote_paths: Vec<String>,
    local_dir: String,
    on_event: Channel<TransferEvent>,
) -> Result<Vec<String>> {
    state
        .inner()
        .sftp_download(
            id,
            remote_paths,
            local_dir,
            Arc::new(move |e| {
                let _ = on_event.send(e);
            }),
        )
        .await
}

#[tauri::command]
#[specta::specta]
pub async fn transfer_pause(state: State<'_, Arc<AppState>>, id: String) -> Result<()> {
    parse_id(&id)?;
    state.transfers.pause(&id)
}

#[tauri::command]
#[specta::specta]
pub async fn transfer_resume(
    app: AppHandle,
    state: State<'_, Arc<AppState>>,
    id: String,
) -> Result<()> {
    state
        .inner()
        .transfer_resume(Arc::new(AppEmitter(app)), &id)
        .await
}

#[tauri::command]
#[specta::specta]
pub async fn transfer_cancel(state: State<'_, Arc<AppState>>, id: String) -> Result<()> {
    parse_id(&id)?;
    state.transfers.cancel(&id).await
}

#[tauri::command]
#[specta::specta]
pub async fn transfer_resolve(
    state: State<'_, Arc<AppState>>,
    id: String,
    choice: ConflictChoice,
    apply_to_all: bool,
) -> Result<()> {
    parse_id(&id)?;
    state.transfers.resolve(&id, choice, apply_to_all)
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::commands::session::tests::{direct_host, direct_host_at, live, AutoAnswer};
    use crate::state::test_support::*;
    use crate::transfers::TransferState;
    use std::sync::atomic::{AtomicBool, Ordering};

    /// Waits on a transfer: 60 s, so a timeout means a hang, not a loaded machine.
    async fn wait(what: &str, f: impl Fn() -> bool) {
        let t = std::time::Instant::now();
        while !f() {
            assert!(
                t.elapsed() < std::time::Duration::from_secs(60),
                "timed out after 60 s: {what}"
            );
            tokio::time::sleep(std::time::Duration::from_millis(20)).await;
        }
    }

    type Seen = Arc<std::sync::Mutex<Vec<TransferEvent>>>;

    fn recorder() -> (Seen, Sink<TransferEvent>) {
        let seen: Seen = Arc::default();
        let s = seen.clone();
        (seen, Arc::new(move |e| guard(&s).push(e)))
    }

    fn last(seen: &Seen, id: &str) -> Option<TransferState> {
        guard(seen)
            .iter()
            .rev()
            .find(|e| e.id == id)
            .map(|e| e.state.clone())
    }

    /// A well-formed id no session has.
    fn unknown() -> String {
        EntityId::new().to_string()
    }

    fn done() -> TransferState {
        TransferState::Done { skipped: vec![] }
    }

    async fn upload_err(s: &Arc<AppState>, p: &Path) -> AppError {
        let (_, sink) = recorder();
        s.sftp_upload(
            unknown(),
            vec![p.display().to_string()],
            "/tmp".into(),
            sink,
        )
        .await
        .unwrap_err()
    }

    async fn download_err(s: &Arc<AppState>, dir: &Path, remote: &[&str]) -> AppError {
        let (_, sink) = recorder();
        s.sftp_download(
            unknown(),
            remote.iter().map(|r| r.to_string()).collect(),
            dir.display().to_string(),
            sink,
        )
        .await
        .unwrap_err()
    }

    #[test]
    fn containment_compares_components_with_or_without_case() {
        let p = Path::new;
        assert!(within(p("/d/hopkeel/device"), p("/d/hopkeel"), false));
        assert!(within(p("/d/hopkeel"), p("/d/hopkeel"), false));
        assert!(!within(p("/d/hopkeel-x"), p("/d/hopkeel"), false));
        assert!(!within(p("/d"), p("/d/hopkeel"), false));
        // Case-sensitive file systems: another spelling is another folder.
        assert!(!within(p("/D/HopKeel/device"), p("/d/hopkeel"), false));
        // Case-insensitive ones (macOS, Windows): the same folder.
        assert!(within(p("/D/HopKeel/device"), p("/d/hopkeel"), true));
        assert!(!within(p("/D/HopKeel-x"), p("/d/hopkeel"), true));
        let prot: Vec<PathBuf> = vec!["/d/hopkeel".into()];
        assert!(outside(&prot, p("/d/other")).is_ok());
        assert!(outside(&prot, p("/d/hopkeel/x")).is_err());
        assert!(
            outside(&prot, p("/d")).is_err(),
            "a folder holding the data"
        );
    }

    #[test]
    fn resume_reroutes_a_closed_tab_to_its_host() {
        let tab = RouteTarget::Session("t".into());
        let host = |r: Result<RouteTarget>| match r {
            Ok(RouteTarget::Host(h)) => h,
            other => panic!("{other:?}"),
        };
        assert_eq!(
            host(reroute(&RouteTarget::Host("h".into()), None, false)),
            "h"
        );
        assert!(matches!(
            reroute(&tab, Some("h"), true),
            Ok(RouteTarget::Session(s)) if s == "t"
        ));
        assert_eq!(host(reroute(&tab, Some("h"), false)), "h");
        let e = reroute(&tab, None, false).unwrap_err();
        assert_eq!(e.kind, "Closed");
        assert!(e.message.contains("reconnect and start the transfer again"));
    }

    #[tokio::test]
    async fn upload_refuses_keystore_path() {
        let (d, s) = unlocked().await;
        let s = Arc::new(s);
        let key_file = std::fs::read_dir(&s.paths.keys)
            .unwrap()
            .next()
            .unwrap()
            .unwrap()
            .path();
        let elsewhere = tempfile::tempdir().unwrap();
        #[cfg_attr(
            not(unix),
            expect(unused_mut, reason = "only unix adds the symlinked path")
        )]
        let mut refused = vec![
            key_file.clone(),
            s.paths.keys.clone(),
            s.paths.vault.clone(),
            s.paths.root.clone(),
            // A folder holding Hopkeel's data.
            d.path().parent().unwrap().to_path_buf(),
        ];
        #[cfg(unix)]
        {
            // Reached through a symlinked folder: canonicalised before the check.
            let via = elsewhere.path().join("via");
            std::os::unix::fs::symlink(&s.paths.keys, &via).unwrap();
            refused.push(via.join(key_file.file_name().unwrap()));
        }
        for p in refused {
            let e = upload_err(&s, &p).await;
            assert_eq!(e.kind, "InvalidInput", "{p:?}");
            assert!(e.message.contains("Hopkeel's own data"), "{p:?}: {e:?}");
        }
        // A symlink straight at the key file is refused as a symlink.
        #[cfg(unix)]
        {
            let link = elsewhere.path().join("link");
            std::os::unix::fs::symlink(&key_file, &link).unwrap();
            assert_eq!(upload_err(&s, &link).await.kind, "InvalidInput");
        }
        // An ordinary file passes and fails only on the unknown session.
        let ok = elsewhere.path().join("f");
        std::fs::write(&ok, b"x").unwrap();
        assert_eq!(upload_err(&s, &ok).await.kind, "NotFound");
    }

    #[tokio::test]
    async fn paths_ids_counts_and_modes_are_validated() {
        let (d, s) = unlocked().await;
        let s = Arc::new(s);
        for bad in [String::new(), "a\0b".into(), "x".repeat(4097)] {
            assert_eq!(
                s.sftp_list(&unknown(), bad).await.unwrap_err().kind,
                "InvalidInput"
            );
        }
        assert_eq!(
            s.sftp_list(&unknown(), "/ok".into())
                .await
                .unwrap_err()
                .kind,
            "NotFound"
        );
        assert_eq!(
            s.sftp_list("nope", "/ok".into()).await.unwrap_err().kind,
            "InvalidInput",
            "ids are parsed"
        );
        assert_eq!(s.sftp_close("nope").unwrap_err().kind, "InvalidInput");
        assert_eq!(
            s.transfer_resume(Arc::new(Recorder(Default::default())), "nope")
                .await
                .unwrap_err()
                .kind,
            "InvalidInput"
        );
        assert_eq!(
            s.sftp_chmod(&unknown(), "/f".into(), 0o10000)
                .await
                .unwrap_err()
                .kind,
            "InvalidInput"
        );
        assert_eq!(
            s.sftp_chmod(&unknown(), "/f".into(), 0o7777)
                .await
                .unwrap_err()
                .kind,
            "NotFound"
        );
        assert_eq!(
            upload_err(&s, Path::new("relative/f")).await.kind,
            "InvalidInput"
        );
        assert_eq!(
            upload_err(&s, &d.path().join("missing")).await.kind,
            "InvalidInput"
        );
        let elsewhere = tempfile::tempdir().unwrap();
        let (_, sink) = recorder();
        // Counts are bounded: none, or more than 1000.
        for n in [0, 1001] {
            let e = s
                .sftp_download(
                    unknown(),
                    vec!["/etc/hosts".into(); n],
                    elsewhere.path().display().to_string(),
                    sink.clone(),
                )
                .await
                .unwrap_err();
            assert_eq!(e.kind, "InvalidInput", "{n}");
        }
        let long = format!("/{}", "x".repeat(4096));
        let e = s
            .sftp_download(unknown(), vec!["/etc/hosts".into()], long, sink.clone())
            .await
            .unwrap_err();
        assert_eq!(e.kind, "InvalidInput");
        // Into the key store, the data dir or anything below it, or a remote folder named
        // like the data dir next to it.
        assert_eq!(
            download_err(&s, &s.paths.keys, &["/etc/hosts"]).await.kind,
            "InvalidInput"
        );
        let below = s.paths.root.join("anything");
        std::fs::create_dir_all(&below).unwrap();
        assert_eq!(
            download_err(&s, &below, &["/etc/hosts"]).await.kind,
            "InvalidInput"
        );
        let root = s
            .paths
            .root
            .file_name()
            .unwrap()
            .to_str()
            .unwrap()
            .to_owned();
        assert_eq!(
            download_err(
                &s,
                s.paths.root.parent().unwrap(),
                &[&format!("/srv/{root}")]
            )
            .await
            .kind,
            "InvalidInput"
        );
        // `..` would make the vault folder's parent the target.
        assert_eq!(
            download_err(&s, s.paths.vault.parent().unwrap(), &["/x/.."])
                .await
                .kind,
            "InvalidInput"
        );
        for bad in ["/", "/x/.", "/x/.."] {
            assert_eq!(
                download_err(&s, elsewhere.path(), &[bad]).await.kind,
                "InvalidInput",
                "{bad}"
            );
        }
        assert_eq!(
            download_err(&s, elsewhere.path(), &["/etc/hosts"])
                .await
                .kind,
            "NotFound"
        );
        // One name twice in one call would race for one target.
        assert_eq!(
            download_err(&s, elsewhere.path(), &["/a/f", "/b/f"])
                .await
                .kind,
            "InvalidInput"
        );
        let f = elsewhere.path().join("f");
        std::fs::write(&f, b"x").unwrap();
        let e = s
            .sftp_upload(
                unknown(),
                vec![f.display().to_string(), f.display().to_string()],
                "/tmp".into(),
                sink,
            )
            .await
            .unwrap_err();
        assert_eq!(e.kind, "InvalidInput");
    }

    // ---- live, against the `direct` fixture ----

    fn auto(s: &Arc<AppState>) -> Arc<AutoAnswer> {
        Arc::new(AutoAnswer {
            pending: s.prompts.clone(),
            host_key_prompts: Default::default(),
        })
    }

    /// Stock Ubuntu 24.04 (fixture `ubuntu`, 2241): Files opens from a terminal tab (Session
    /// route) and from the host (Host route) while that tab is open.
    #[tokio::test]
    async fn live_ubuntu_sftp_opens_on_session_and_host_routes() {
        if !live() {
            return;
        }
        let (_d, s) = unlocked().await;
        let s = Arc::new(s);
        let h = direct_host_at(&s, 2241).await;
        let tab = s
            .connect(
                auto(&s),
                Some(h.clone()),
                None,
                80,
                24,
                false,
                Arc::new(|_| {}),
                Arc::new(|_| {}),
            )
            .await
            .unwrap();
        let a = s
            .sftp_open(auto(&s), RouteTarget::Session(tab))
            .await
            .unwrap();
        let b = s.sftp_open(auto(&s), RouteTarget::Host(h)).await.unwrap();
        assert_eq!(
            (a.home.as_str(), b.home.as_str()),
            ("/home/test", "/home/test")
        );
    }

    /// Ubuntu with a missing sftp-server (2242): the UI gets the help text, not "ssh error".
    #[tokio::test]
    async fn live_missing_sftp_server_is_sftp_unavailable() {
        if !live() {
            return;
        }
        let (_d, s) = unlocked().await;
        let s = Arc::new(s);
        let h = direct_host_at(&s, 2242).await;
        let e = s
            .sftp_open(auto(&s), RouteTarget::Host(h))
            .await
            .unwrap_err();
        assert_eq!(e.kind, "SftpUnavailable");
        assert!(
            e.message.starts_with("The server closed SFTP as soon as it started (exit status ")
                && e.message.ends_with(
                    "). Its sftp-server program may be missing (check the `Subsystem sftp` path), or a ForceCommand may block SFTP."
                ),
            "{}",
            e.message
        );
    }

    /// An SFTP session on host `h` (`direct`, or a relay to it).
    async fn session(s: &Arc<AppState>, h: &str) -> SftpOpened {
        s.sftp_open(auto(s), RouteTarget::Host(h.into()))
            .await
            .unwrap()
    }

    /// A fresh scratch folder in the session's home.
    async fn scratch(s: &Arc<AppState>, o: &SftpOpened) -> String {
        let dir = format!("{}/app-it-{}", o.home, EntityId::new());
        s.sftp_mkdir(&o.id, dir.clone()).await.unwrap();
        dir
    }

    /// Adds the `direct` host; returns a session on it and a scratch folder.
    async fn open(s: &Arc<AppState>) -> (String, String) {
        let h = direct_host(s).await;
        let o = session(s, &h).await;
        let dir = scratch(s, &o).await;
        (o.id, dir)
    }

    fn random(n: usize, seed: u64) -> Vec<u8> {
        let mut x: u64 = 0x9E37_79B9_7F4A_7C15 ^ seed;
        (0..n)
            .map(|_| {
                x ^= x << 13;
                x ^= x >> 7;
                x ^= x << 17;
                x as u8
            })
            .collect()
    }

    async fn up(
        s: &Arc<AppState>,
        id: &str,
        files: &[&Path],
        dir: &str,
        sink: &Sink<TransferEvent>,
    ) -> Vec<String> {
        s.sftp_upload(
            id.into(),
            files.iter().map(|p| p.display().to_string()).collect(),
            dir.into(),
            sink.clone(),
        )
        .await
        .unwrap()
    }

    async fn down(
        s: &Arc<AppState>,
        id: &str,
        remote: &str,
        dir: &Path,
        sink: &Sink<TransferEvent>,
    ) -> Vec<String> {
        s.sftp_download(
            id.into(),
            vec![remote.into()],
            dir.display().to_string(),
            sink.clone(),
        )
        .await
        .unwrap()
    }

    async fn ends(seen: &Seen, id: &str, want: TransferState) {
        wait(&format!("{want:?}"), || {
            last(seen, id).as_ref() == Some(&want)
        })
        .await;
    }

    async fn fails(seen: &Seen, id: &str) -> String {
        wait("failed", || {
            matches!(last(seen, id), Some(TransferState::Failed(_)))
        })
        .await;
        match last(seen, id) {
            Some(TransferState::Failed(m)) => m,
            _ => unreachable!(),
        }
    }

    /// The `done` of every `Running` event, in order.
    fn progress(seen: &Seen) -> Vec<u64> {
        guard(seen)
            .iter()
            .filter_map(|e| match e.state {
                TransferState::Running { done, .. } => Some(done),
                _ => None,
            })
            .collect()
    }

    #[tokio::test]
    async fn conflict_reported_then_keep_both_names_copy() {
        if !live() {
            return;
        }
        let (_d, s) = unlocked().await;
        let s = Arc::new(s);
        let (id, dir) = open(&s).await;
        let local = tempfile::tempdir().unwrap();
        let f = local.path().join("f.txt");
        std::fs::write(&f, b"one").unwrap();
        let (seen, sink) = recorder();
        let t = up(&s, &id, &[&f], &dir, &sink).await;
        ends(&seen, &t[0], done()).await;
        let before = s
            .sftp_stat(&id, format!("{dir}/f.txt"))
            .await
            .unwrap()
            .unwrap();
        std::fs::write(&f, b"two!").unwrap();
        let t = up(&s, &id, &[&f], &dir, &sink).await;
        wait("conflict", || {
            matches!(last(&seen, &t[0]), Some(TransferState::Conflict { .. }))
        })
        .await;
        assert_eq!(
            last(&seen, &t[0]),
            Some(TransferState::Conflict {
                name: "f.txt".into(),
                existing_size: 3,
                existing_mtime: before.mtime,
            })
        );
        assert!(before.mtime.is_some());
        s.transfers
            .resolve(&t[0], ConflictChoice::KeepBoth, false)
            .unwrap();
        ends(&seen, &t[0], done()).await;
        let sizes = |s: Arc<AppState>, id: String, dir: String| async move {
            s.sftp_list(&id, dir)
                .await
                .unwrap()
                .into_iter()
                .map(|e| (e.name, e.size))
                .collect::<Vec<_>>()
        };
        assert_eq!(
            sizes(s.clone(), id.clone(), dir.clone()).await,
            [("f (1).txt".into(), 4), ("f.txt".into(), 3)]
        );
        // Skip transfers nothing and says so.
        let t = up(&s, &id, &[&f], &dir, &sink).await;
        wait("conflict", || {
            matches!(last(&seen, &t[0]), Some(TransferState::Conflict { .. }))
        })
        .await;
        s.transfers
            .resolve(&t[0], ConflictChoice::Skip, false)
            .unwrap();
        ends(&seen, &t[0], TransferState::Skipped).await;
        // Replace, applied to all: both conflicts of one batch are answered by one choice.
        let g = local.path().join("f (1).txt");
        std::fs::write(&g, b"three").unwrap();
        std::fs::write(&f, b"three").unwrap();
        let t = up(&s, &id, &[&f, &g], &dir, &sink).await;
        wait("a conflict", || {
            t.iter()
                .any(|t| matches!(last(&seen, t), Some(TransferState::Conflict { .. })))
        })
        .await;
        let first = t
            .iter()
            .find(|t| matches!(last(&seen, t), Some(TransferState::Conflict { .. })))
            .unwrap();
        s.transfers
            .resolve(first, ConflictChoice::Replace, true)
            .unwrap();
        for t in &t {
            ends(&seen, t, done()).await;
        }
        assert_eq!(
            sizes(s.clone(), id.clone(), dir.clone()).await,
            [("f (1).txt".into(), 5), ("f.txt".into(), 5)]
        );
        s.sftp_remove(&id, dir, true).await.unwrap();
    }

    /// A folder upload with a symlink in it ends `Done` listing the skip, with why.
    #[cfg(unix)]
    #[tokio::test]
    async fn live_skipped_entries_are_reported() {
        if !live() {
            return;
        }
        let (_d, s) = unlocked().await;
        let s = Arc::new(s);
        let (id, dir) = open(&s).await;
        let local = tempfile::tempdir().unwrap();
        let tree = local.path().join("tree");
        std::fs::create_dir(&tree).unwrap();
        std::fs::write(tree.join("a"), b"a").unwrap();
        std::os::unix::fs::symlink(tree.join("a"), tree.join("link")).unwrap();
        let (seen, sink) = recorder();
        let t = up(&s, &id, &[&tree], &dir, &sink).await;
        wait("done", || {
            matches!(last(&seen, &t[0]), Some(TransferState::Done { .. }))
        })
        .await;
        let Some(TransferState::Done { skipped }) = last(&seen, &t[0]) else {
            unreachable!()
        };
        assert_eq!(skipped.len(), 1, "{skipped:?}");
        assert!(skipped[0].contains("link") && skipped[0].contains("symlink"));
        s.sftp_remove(&id, dir, true).await.unwrap();
    }

    #[derive(Clone)]
    enum Act {
        Pause,
        Cancel,
        Lock,
    }

    /// A sink that acts on its transfer once it has moved some bytes. It holds the first
    /// progress event 150 ms so the next one is past the 100 ms throttle and carries bytes.
    fn stopper(s: &Arc<AppState>, seen: &Seen, act: Act) -> Sink<TransferEvent> {
        let (s, seen, once) = (s.clone(), seen.clone(), Arc::new(AtomicBool::new(false)));
        Arc::new(move |e: TransferEvent| {
            if let TransferState::Running { done, .. } = e.state {
                if done == 0 && !once.load(Ordering::SeqCst) {
                    std::thread::sleep(std::time::Duration::from_millis(150));
                } else if done > 0 && !once.swap(true, Ordering::SeqCst) {
                    let s = s.clone();
                    match &act {
                        Act::Pause => s.transfers.pause(&e.id).unwrap(),
                        Act::Cancel => {
                            let id = e.id.clone();
                            tokio::spawn(async move { s.transfers.cancel(&id).await.unwrap() });
                        }
                        Act::Lock => drop(tokio::spawn(async move { s.lock().await.unwrap() })),
                    }
                }
            }
            guard(&seen).push(e);
        })
    }

    const BIG: usize = 32 * 1024 * 1024;
    const MIB8: usize = 8 * 1024 * 1024;

    #[tokio::test]
    async fn live_pause_keeps_part_resume_completes_cancel_deletes_it() {
        if !live() {
            return;
        }
        let (_d, s) = unlocked().await;
        let s = Arc::new(s);
        let (id, dir) = open(&s).await;
        let local = tempfile::tempdir().unwrap();
        let f = local.path().join("big.bin");
        let data = random(BIG, 1);
        std::fs::write(&f, &data).unwrap();
        let target = format!("{dir}/big.bin");
        let part = format!("{target}.part");
        let seen: Seen = Arc::default();
        let t = up(&s, &id, &[&f], &dir, &stopper(&s, &seen, Act::Pause)).await;
        ends(&seen, &t[0], TransferState::Paused).await;
        let kept = s.sftp_stat(&id, part.clone()).await.unwrap().unwrap().size;
        assert!(kept > 0 && kept < BIG as u64, "{kept}");
        assert!(s.sftp_stat(&id, target.clone()).await.unwrap().is_none());
        // A second transfer of the same target is refused while this one holds its `.part`.
        let (seen2, sink2) = recorder();
        let t2 = up(&s, &id, &[&f], &dir, &sink2).await;
        assert!(fails(&seen2, &t2[0])
            .await
            .contains("already being transferred"));
        s.transfers.cancel(&t2[0]).await.unwrap();
        assert_eq!(
            s.sftp_stat(&id, part.clone()).await.unwrap().unwrap().size,
            kept,
            "the other transfer left this .part alone"
        );
        s.transfer_resume(auto(&s), &t[0]).await.unwrap();
        ends(&seen, &t[0], done()).await;
        // `Queued` comes before any event of the resumed run.
        let after: Vec<TransferState> = guard(&seen)
            .iter()
            .skip_while(|e| e.state != TransferState::Paused)
            .skip(1)
            .map(|e| e.state.clone())
            .collect();
        assert_eq!(after.first(), Some(&TransferState::Queued), "{after:?}");
        assert!(progress(&seen).contains(&kept), "resumed from the .part");
        let back = tempfile::tempdir().unwrap();
        let (bseen, bsink) = recorder();
        let b = down(&s, &id, &target, back.path(), &bsink).await;
        ends(&bseen, &b[0], done()).await;
        assert!(std::fs::read(back.path().join("big.bin")).unwrap() == data);
        assert!(s.sftp_stat(&id, part).await.unwrap().is_none());
        assert!(crate::transfers::is_empty(&s.transfers));
        // Cancel after a pause deletes the `.part`.
        let g = local.path().join("c.bin");
        std::fs::copy(&f, &g).unwrap();
        let seen: Seen = Arc::default();
        let t = up(&s, &id, &[&g], &dir, &stopper(&s, &seen, Act::Pause)).await;
        ends(&seen, &t[0], TransferState::Paused).await;
        let part = format!("{dir}/c.bin.part");
        assert!(s.sftp_stat(&id, part.clone()).await.unwrap().is_some());
        s.transfers.cancel(&t[0]).await.unwrap();
        ends(&seen, &t[0], TransferState::Cancelled).await;
        assert!(s.sftp_stat(&id, part).await.unwrap().is_none());
        s.sftp_remove(&id, dir, true).await.unwrap();
    }

    /// A `.part` is not adopted once its source has changed: the resume starts from zero.
    #[tokio::test]
    async fn live_changed_source_restarts_from_zero() {
        if !live() {
            return;
        }
        let (_d, s) = unlocked().await;
        let s = Arc::new(s);
        let (id, dir) = open(&s).await;
        let local = tempfile::tempdir().unwrap();
        let f = local.path().join("big.bin");
        std::fs::write(&f, random(BIG, 2)).unwrap();
        let seen: Seen = Arc::default();
        let t = up(&s, &id, &[&f], &dir, &stopper(&s, &seen, Act::Pause)).await;
        ends(&seen, &t[0], TransferState::Paused).await;
        // Larger than before, so the size alone would let the old `.part` be resumed.
        let changed = random(BIG + 4096, 3);
        std::fs::write(&f, &changed).unwrap();
        let mark = guard(&seen).len();
        s.transfer_resume(auto(&s), &t[0]).await.unwrap();
        ends(&seen, &t[0], done()).await;
        let resumed: Vec<u64> = guard(&seen)[mark..]
            .iter()
            .filter_map(|e| match e.state {
                TransferState::Running { done, .. } => Some(done),
                _ => None,
            })
            .collect();
        assert_eq!(resumed.first(), Some(&0), "restarted: {resumed:?}");
        let back = tempfile::tempdir().unwrap();
        let (bseen, bsink) = recorder();
        let b = down(&s, &id, &format!("{dir}/big.bin"), back.path(), &bsink).await;
        ends(&bseen, &b[0], done()).await;
        assert!(std::fs::read(back.path().join("big.bin")).unwrap() == changed);
        s.sftp_remove(&id, dir, true).await.unwrap();
    }

    /// An upload that fails stays listed (resumable) until cancelled; one cancelled while
    /// running deletes its `.part`.
    #[tokio::test]
    async fn live_failed_stays_until_cancel_and_running_cancel_deletes_part() {
        if !live() {
            return;
        }
        let (_d, s) = unlocked().await;
        let s = Arc::new(s);
        let (id, dir) = open(&s).await;
        let local = tempfile::tempdir().unwrap();
        let f = local.path().join("big.bin");
        std::fs::write(&f, random(BIG, 4)).unwrap();
        let (seen, sink) = recorder();
        let t = up(&s, &id, &[&f], &format!("{dir}/missing"), &sink).await;
        fails(&seen, &t[0]).await;
        assert!(!crate::transfers::is_empty(&s.transfers));
        s.transfers.cancel(&t[0]).await.unwrap();
        ends(&seen, &t[0], TransferState::Cancelled).await;
        assert!(crate::transfers::is_empty(&s.transfers));
        let seen: Seen = Arc::default();
        let t = up(&s, &id, &[&f], &dir, &stopper(&s, &seen, Act::Cancel)).await;
        ends(&seen, &t[0], TransferState::Cancelled).await;
        for p in ["big.bin.part", "big.bin"] {
            assert!(s
                .sftp_stat(&id, format!("{dir}/{p}"))
                .await
                .unwrap()
                .is_none());
        }
        s.sftp_remove(&id, dir, true).await.unwrap();
    }

    /// A TCP relay to `direct` that drops its connections (both sockets) once an armed byte
    /// budget is spent: a real connection drop at a known point, not a cancel.
    pub(crate) struct Relay {
        pub(crate) port: u16,
        budget: Arc<std::sync::atomic::AtomicI64>,
        accept: tokio::task::JoinHandle<()>,
    }

    impl Relay {
        pub(crate) async fn start() -> Relay {
            use tokio::io::{AsyncReadExt, AsyncWriteExt};
            let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
            let port = l.local_addr().unwrap().port();
            let budget = Arc::new(std::sync::atomic::AtomicI64::new(i64::MAX));
            let b = budget.clone();
            let accept = tokio::spawn(async move {
                while let Ok((a, _)) = l.accept().await {
                    let b = b.clone();
                    tokio::spawn(async move {
                        let c = tokio::net::TcpStream::connect(("127.0.0.1", 2201))
                            .await
                            .unwrap();
                        let pump =
                            |mut r: tokio::net::tcp::OwnedReadHalf,
                             mut w: tokio::net::tcp::OwnedWriteHalf,
                             b: Arc<std::sync::atomic::AtomicI64>| async move {
                                let mut buf = vec![0u8; 64 * 1024];
                                while let Ok(n) = r.read(&mut buf).await {
                                    let n64 = n as i64;
                                    if n == 0 || b.fetch_sub(n64, Ordering::SeqCst) <= n64 {
                                        return;
                                    }
                                    if w.write_all(&buf[..n]).await.is_err() {
                                        return;
                                    }
                                }
                            };
                        let ((ar, aw), (cr, cw)) = (a.into_split(), c.into_split());
                        // Either side ending (or the budget running out) drops all four halves.
                        tokio::select! {
                            _ = pump(ar, cw, b.clone()) => {}
                            _ = pump(cr, aw, b) => {}
                        }
                    });
                }
            });
            Relay {
                port,
                budget,
                accept,
            }
        }

        /// Drops the connection after `bytes` more bytes, either way.
        pub(crate) fn arm(&self, bytes: usize) {
            self.budget.store(bytes as i64, Ordering::SeqCst);
        }

        fn disarm(&self) {
            self.budget.store(i64::MAX, Ordering::SeqCst);
        }
    }

    impl Drop for Relay {
        fn drop(&mut self) {
            self.accept.abort();
        }
    }

    /// Review Focus 2: the connection drops mid-upload and mid-download. The transfer fails
    /// with its `.part` kept, and `transfer_resume` dials again and finishes it, byte-identical.
    #[tokio::test]
    async fn live_resume_after_connection_drop() {
        if !live() {
            return;
        }
        let (_d, s) = unlocked().await;
        let s = Arc::new(s);
        let relay = Relay::start().await;
        let h = direct_host_at(&s, relay.port).await;
        let o = session(&s, &h).await;
        let dir = scratch(&s, &o).await;
        let local = tempfile::tempdir().unwrap();
        let f = local.path().join("big.bin");
        let data = random(BIG, 5);
        std::fs::write(&f, &data).unwrap();
        let (seen, sink) = recorder();
        relay.arm(BIG / 2);
        let t = up(&s, &o.id, &[&f], &dir, &sink).await;
        fails(&seen, &t[0]).await;
        relay.disarm();
        let o = session(&s, &h).await;
        // While the failed one can resume, the same target over a new connection is refused.
        let (seen2, sink2) = recorder();
        let t2 = up(&s, &o.id, &[&f], &dir, &sink2).await;
        assert!(fails(&seen2, &t2[0])
            .await
            .contains("already being transferred"));
        s.transfers.cancel(&t2[0]).await.unwrap();
        let part = format!("{dir}/big.bin.part");
        let kept = s
            .sftp_stat(&o.id, part.clone())
            .await
            .unwrap()
            .unwrap()
            .size;
        assert!(kept > 0 && kept < BIG as u64, "{kept}");
        s.transfer_resume(auto(&s), &t[0]).await.unwrap();
        ends(&seen, &t[0], done()).await;
        let mark = guard(&seen)
            .iter()
            .rposition(|e| e.state == TransferState::Queued)
            .unwrap();
        let first = guard(&seen)[mark..].iter().find_map(|e| match e.state {
            TransferState::Running { done, .. } => Some(done),
            _ => None,
        });
        assert!(
            first.is_some_and(|f| f >= kept && f < BIG as u64),
            "resumed from the .part: {first:?} vs {kept}"
        );
        assert!(s.sftp_stat(&o.id, part).await.unwrap().is_none());
        // Down: dropped mid-download, resumed, compared.
        let back = tempfile::tempdir().unwrap();
        let (seen, sink) = recorder();
        relay.arm(BIG / 2);
        let d = down(&s, &o.id, &format!("{dir}/big.bin"), back.path(), &sink).await;
        fails(&seen, &d[0]).await;
        relay.disarm();
        let lpart = back.path().join("big.bin.part");
        let kept = std::fs::metadata(&lpart).unwrap().len();
        assert!(kept > 0 && kept < BIG as u64, "{kept}");
        s.transfer_resume(auto(&s), &d[0]).await.unwrap();
        ends(&seen, &d[0], done()).await;
        let mark = guard(&seen)
            .iter()
            .rposition(|e| e.state == TransferState::Queued)
            .unwrap();
        let first = guard(&seen)[mark..].iter().find_map(|e| match e.state {
            TransferState::Running { done, .. } => Some(done),
            _ => None,
        });
        assert!(
            first.is_some_and(|f| f >= kept && f < BIG as u64),
            "resumed from the .part: {first:?} vs {kept}"
        );
        assert!(std::fs::read(back.path().join("big.bin")).unwrap() == data);
        assert!(!lpart.exists());
        let o = session(&s, &h).await;
        s.sftp_remove(&o.id, dir, true).await.unwrap();
    }

    /// Runs `cmd` on host `h` (constant names under a scratch folder only).
    async fn exec(s: &Arc<AppState>, h: &str, cmd: &str) {
        let conn = s
            .route(auto(s), RouteTarget::Host(h.into()))
            .await
            .unwrap()
            .conn;
        conn.exec_capture(cmd, 1024, std::time::Duration::from_secs(30))
            .await
            .unwrap();
    }

    /// The first `done` after the last `Queued`: where the latest run started.
    fn restart_point(seen: &Seen) -> Option<u64> {
        let all = guard(seen);
        let mark = all
            .iter()
            .rposition(|e| e.state == TransferState::Queued)
            .unwrap_or(0);
        all[mark..].iter().find_map(|e| match e.state {
            TransferState::Running { done, .. } => Some(done),
            _ => None,
        })
    }

    /// P19: a transfer started over a tab resumes over the tab's saved host once the tab's
    /// connection has dropped and the tab is gone.
    #[tokio::test]
    async fn live_resume_over_a_closed_tabs_host() {
        if !live() {
            return;
        }
        let (_d, s) = unlocked().await;
        let s = Arc::new(s);
        let relay = Relay::start().await;
        let h = direct_host_at(&s, relay.port).await;
        let tab = s
            .connect(
                auto(&s),
                Some(h.clone()),
                None,
                80,
                24,
                false,
                Arc::new(|_| {}),
                Arc::new(|_| {}),
            )
            .await
            .unwrap();
        let o = s
            .sftp_open(auto(&s), RouteTarget::Session(tab.clone()))
            .await
            .unwrap();
        let dir = scratch(&s, &o).await;
        let local = tempfile::tempdir().unwrap();
        let f = local.path().join("big.bin");
        let data = random(BIG, 7);
        std::fs::write(&f, &data).unwrap();
        let (seen, sink) = recorder();
        relay.arm(BIG / 2);
        let t = up(&s, &o.id, &[&f], &dir, &sink).await;
        fails(&seen, &t[0]).await;
        relay.disarm();
        // As the session pump does when its connection ends.
        let gone = guard(&s.sessions).remove(&tab);
        if let Some(g) = gone {
            g.end().await;
        }
        s.transfer_resume(auto(&s), &t[0]).await.unwrap();
        ends(&seen, &t[0], done()).await;
        let o = session(&s, &h).await;
        let back = tempfile::tempdir().unwrap();
        let (bseen, bsink) = recorder();
        let b = down(&s, &o.id, &format!("{dir}/big.bin"), back.path(), &bsink).await;
        ends(&bseen, &b[0], done()).await;
        assert!(std::fs::read(back.path().join("big.bin")).unwrap() == data);
        s.sftp_remove(&o.id, dir, true).await.unwrap();
    }

    /// P20: a folder transfer never adopts an inner `.part`: a file edited in place while the
    /// transfer was paused arrives with its new content.
    #[tokio::test]
    async fn live_folder_resume_restarts_inner_files() {
        if !live() {
            return;
        }
        let (_d, s) = unlocked().await;
        let s = Arc::new(s);
        let (id, dir) = open(&s).await;
        let local = tempfile::tempdir().unwrap();
        let tree = local.path().join("tree");
        std::fs::create_dir(&tree).unwrap();
        let inner = tree.join("big.bin");
        std::fs::write(&inner, random(BIG, 8)).unwrap();
        let seen: Seen = Arc::default();
        let t = up(&s, &id, &[&tree], &dir, &stopper(&s, &seen, Act::Pause)).await;
        ends(&seen, &t[0], TransferState::Paused).await;
        assert!(s
            .sftp_stat(&id, format!("{dir}/tree/big.bin.part"))
            .await
            .unwrap()
            .is_some());
        // A transfer into the paused folder transfer's target overlaps it and is refused.
        let (nseen, nsink) = recorder();
        let other = tempfile::tempdir().unwrap();
        let single = other.path().join("big.bin");
        std::fs::write(&single, b"x").unwrap();
        let n = up(&s, &id, &[&single], &format!("{dir}/tree"), &nsink).await;
        assert!(fails(&nseen, &n[0])
            .await
            .contains("already being transferred"));
        s.transfers.cancel(&n[0]).await.unwrap();
        // Same size, new bytes: the folder's own size and mtime do not change.
        let edited = random(BIG, 9);
        std::fs::write(&inner, &edited).unwrap();
        s.transfer_resume(auto(&s), &t[0]).await.unwrap();
        ends(&seen, &t[0], done()).await;
        assert_eq!(restart_point(&seen), Some(0));
        let back = tempfile::tempdir().unwrap();
        let (bseen, bsink) = recorder();
        let b = down(&s, &id, &format!("{dir}/tree"), back.path(), &bsink).await;
        ends(&bseen, &b[0], done()).await;
        assert!(std::fs::read(back.path().join("tree/big.bin")).unwrap() == edited);
        s.sftp_remove(&id, dir, true).await.unwrap();
    }

    /// A downloaded symlink is identified by what it points at: re-pointed while paused, the
    /// download restarts from zero and brings the new target.
    #[tokio::test]
    async fn live_repointed_symlink_download_restarts() {
        if !live() {
            return;
        }
        let (_d, s) = unlocked().await;
        let s = Arc::new(s);
        let h = direct_host(&s).await;
        let o = session(&s, &h).await;
        let (id, dir) = (o.id.clone(), scratch(&s, &o).await);
        let local = tempfile::tempdir().unwrap();
        let (a, b) = (local.path().join("a.bin"), local.path().join("b.bin"));
        // 8 MiB is plenty to pause mid-file (the stopper pauses after the first chunk).
        std::fs::write(&a, random(MIB8, 10)).unwrap();
        let b_data = random(MIB8 + 4096, 11);
        std::fs::write(&b, &b_data).unwrap();
        let (useen, usink) = recorder();
        for t in up(&s, &id, &[&a, &b], &dir, &usink).await {
            ends(&useen, &t, done()).await;
        }
        let q = hopkeel_core::shell::quote(&dir);
        exec(&s, &h, &format!("cd {q} && ln -s a.bin l")).await;
        let back = tempfile::tempdir().unwrap();
        let seen: Seen = Arc::default();
        let d = down(
            &s,
            &id,
            &format!("{dir}/l"),
            back.path(),
            &stopper(&s, &seen, Act::Pause),
        )
        .await;
        ends(&seen, &d[0], TransferState::Paused).await;
        assert!(back.path().join("l.part").exists());
        // The new link gets the old one's mtime (and the same length): only following it
        // tells the two apart.
        exec(
            &s,
            &h,
            &format!("cd {q} && ln -s b.bin l2 && touch -h -r l l2 && mv -f l2 l"),
        )
        .await;
        s.transfer_resume(auto(&s), &d[0]).await.unwrap();
        ends(&seen, &d[0], done()).await;
        assert_eq!(restart_point(&seen), Some(0));
        assert!(std::fs::read(back.path().join("l")).unwrap() == b_data);
        s.sftp_remove(&id, dir, true).await.unwrap();
    }

    /// Keep both passes over a name another transfer has claimed (here a paused one, whose
    /// target exists only as a `.part`).
    #[tokio::test]
    async fn live_keep_both_skips_claimed_names() {
        if !live() {
            return;
        }
        let (_d, s) = unlocked().await;
        let s = Arc::new(s);
        let (id, dir) = open(&s).await;
        let local = tempfile::tempdir().unwrap();
        let small = local.path().join("f.bin");
        std::fs::write(&small, b"small").unwrap();
        let (seen, sink) = recorder();
        let t = up(&s, &id, &[&small], &dir, &sink).await;
        ends(&seen, &t[0], done()).await;
        let other = tempfile::tempdir().unwrap();
        let big = other.path().join("f (1).bin");
        std::fs::write(&big, random(BIG, 12)).unwrap();
        let pseen: Seen = Arc::default();
        let p = up(&s, &id, &[&big], &dir, &stopper(&s, &pseen, Act::Pause)).await;
        ends(&pseen, &p[0], TransferState::Paused).await;
        let t = up(&s, &id, &[&small], &dir, &sink).await;
        wait("conflict", || {
            matches!(last(&seen, &t[0]), Some(TransferState::Conflict { .. }))
        })
        .await;
        s.transfers
            .resolve(&t[0], ConflictChoice::KeepBoth, false)
            .unwrap();
        ends(&seen, &t[0], done()).await;
        let names: Vec<String> = s
            .sftp_list(&id, dir.clone())
            .await
            .unwrap()
            .into_iter()
            .map(|e| e.name)
            .collect();
        assert!(names.contains(&"f (2).bin".to_owned()), "{names:?}");
        assert!(!names.contains(&"f (1).bin".to_owned()), "{names:?}");
        s.transfers.cancel(&p[0]).await.unwrap();
        s.sftp_remove(&id, dir, true).await.unwrap();
    }

    /// A resume never moves to another server: the saved host was edited to another fixture
    /// server between the drop and the resume. Refused, and nothing is written there.
    #[tokio::test]
    async fn live_resume_refused_on_a_changed_server() {
        if !live() {
            return;
        }
        let (_d, s) = unlocked().await;
        let s = Arc::new(s);
        let relay = Relay::start().await;
        let h = direct_host_at(&s, relay.port).await;
        let o = session(&s, &h).await;
        let dir = scratch(&s, &o).await;
        let local = tempfile::tempdir().unwrap();
        let f = local.path().join("big.bin");
        std::fs::write(&f, random(BIG, 13)).unwrap();
        let (seen, sink) = recorder();
        relay.arm(BIG / 2);
        let t = up(&s, &o.id, &[&f], &dir, &sink).await;
        fails(&seen, &t[0]).await;
        relay.disarm();
        let edit = |port: u16| {
            let mut form = s.get_host(h.clone()).unwrap();
            form.port = Some(port);
            s.save_host(form).unwrap();
        };
        // bastion1: another server with the same user and the same home.
        edit(2202);
        let other = session(&s, &h).await;
        s.sftp_mkdir(&other.id, dir.clone()).await.unwrap();
        let e = s.transfer_resume(auto(&s), &t[0]).await.unwrap_err();
        assert!(
            e.message.contains("The server for this transfer changed"),
            "{e:?}"
        );
        assert!(s
            .sftp_list(&other.id, dir.clone())
            .await
            .unwrap()
            .is_empty());
        // Still listed, and cancellable.
        s.transfers.cancel(&t[0]).await.unwrap();
        assert!(crate::transfers::is_empty(&s.transfers));
        s.sftp_remove(&other.id, dir.clone(), true).await.unwrap();
        edit(relay.port);
        let o = session(&s, &h).await;
        s.sftp_remove(&o.id, dir, true).await.unwrap();
    }

    #[tokio::test]
    async fn live_lock_stops_transfers_keeping_part() {
        if !live() {
            return;
        }
        let (_d, s) = unlocked().await;
        let s = Arc::new(s);
        let h = direct_host(&s).await;
        let o = session(&s, &h).await;
        let (id, dir) = (o.id.clone(), scratch(&s, &o).await);
        let local = tempfile::tempdir().unwrap();
        let f = local.path().join("big.bin");
        std::fs::write(&f, random(BIG, 6)).unwrap();
        let seen: Seen = Arc::default();
        let t = up(&s, &id, &[&f], &dir, &stopper(&s, &seen, Act::Lock)).await;
        ends(&seen, &t[0], TransferState::Cancelled).await;
        assert!(crate::transfers::is_empty(&s.transfers));
        assert!(guard(&s.sftp).is_empty());
        assert_eq!(
            s.sftp_list(&id, dir.clone()).await.unwrap_err().kind,
            "NotFound"
        );
        s.unlock("correct horse battery".into()).unwrap();
        let id = session(&s, &h).await.id;
        let part = s
            .sftp_stat(&id, format!("{dir}/big.bin.part"))
            .await
            .unwrap()
            .unwrap();
        assert!(part.size > 0 && part.size < BIG as u64, "{}", part.size);
        s.sftp_remove(&id, dir, true).await.unwrap();
    }

    /// A recursive remove in flight when the app locks stops there.
    #[tokio::test]
    async fn live_lock_stops_a_remove_in_flight() {
        if !live() {
            return;
        }
        let (_d, s) = unlocked().await;
        let s = Arc::new(s);
        let h = direct_host(&s).await;
        let o = session(&s, &h).await;
        let dir = scratch(&s, &o).await;
        // Constant names under our scratch folder; nothing from the user reaches this command.
        let conn = s
            .route(auto(&s), RouteTarget::Host(h.clone()))
            .await
            .unwrap()
            .conn;
        let cmd = format!(
            "cd {} && for d in $(seq 1 40); do mkdir $d && (cd $d && touch $(seq 1 100)); done",
            hopkeel_core::shell::quote(&dir)
        );
        conn.exec_capture(&cmd, 1024, std::time::Duration::from_secs(30))
            .await
            .unwrap();
        let rm = {
            let (s, id, dir) = (s.clone(), o.id.clone(), dir.clone());
            tokio::spawn(async move { s.sftp_remove(&id, dir, true).await })
        };
        // Locks once the remove has demonstrably started (a first folder is gone) and while
        // it demonstrably has not finished (others remain).
        let watch = session(&s, &h).await;
        let t0 = std::time::Instant::now();
        loop {
            let n = s.sftp_list(&watch.id, dir.clone()).await.unwrap().len();
            assert!(
                n > 0 && !rm.is_finished(),
                "the remove ran out before it was seen"
            );
            if n < 40 {
                break;
            }
            assert!(
                t0.elapsed() < std::time::Duration::from_secs(30),
                "the remove never started"
            );
            tokio::time::sleep(std::time::Duration::from_millis(5)).await;
        }
        s.lock().await.unwrap();
        let r = tokio::time::timeout(std::time::Duration::from_secs(1), rm)
            .await
            .expect("the remove stopped")
            .unwrap();
        assert_eq!(r.unwrap_err().kind, "Locked");
        s.unlock("correct horse battery".into()).unwrap();
        let o = session(&s, &h).await;
        assert!(
            !s.sftp_list(&o.id, dir.clone()).await.unwrap().is_empty(),
            "stopped part-way"
        );
        s.sftp_remove(&o.id, dir, true).await.unwrap();
    }
}
