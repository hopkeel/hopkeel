//! Transfer runs (ruling 10): two at a time per SSH connection, checked for a conflict before
//! they start, paused, resumed (on a new session if the old connection died) and cancelled.
//! Each reports on its own channel.
//!
//! How a run ends follows from why it was stopped, never from its error:
//! pause → `Paused` (`.part` kept), cancel → `Cancelled` (`.part` deleted),
//! lock → `Cancelled` (`.part` kept), an error or a dropped connection → `Failed` (`.part` kept).
//!
//! A `.part` is adopted only by the single-file transfer that wrote it, and only while its
//! source is unchanged (size and mtime); otherwise that transfer starts from zero. A folder
//! transfer never adopts an inner `.part`: on resume every unfinished file restarts from zero.
//!
//! A lock keeps every `.part` (a remote one cannot be deleted once the connection is gone).
//! Such an orphaned `.part` is never resumed: a later transfer to the same target discards it
//! on its first run.
//!
//! One target is claimed by one transfer at a time (live, paused or failed): the claim is keyed
//! by the server (`user@host:port`) and the canonical remote path, or the resolved local path.
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use hopkeel_core::model::EntityId;
use hopkeel_core::sftp::transfer::{self, CancellationToken};
use hopkeel_core::sftp::{base_name, join};
use hopkeel_core::CoreError;
use serde::{Deserialize, Serialize};
use specta::Type;
use tokio::sync::{oneshot, watch};
use tokio::task::JoinHandle;

use crate::commands::session::Sink;
use crate::commands::sftp::OpenSftp;
use crate::error::{AppError, Result};
use crate::state::guard;

/// Progress events are sent at most this often.
const TICK: Duration = Duration::from_millis(100);

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Type)]
pub enum TransferDir {
    Up,
    Down,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Type)]
#[serde(tag = "type", content = "data")]
pub enum TransferState {
    Queued,
    Running {
        // TS `number` (u32 is only how specta is told so): exact up to 8 PiB.
        #[specta(type = u32)]
        done: u64,
        #[specta(type = u32)]
        total: u64,
    },
    Paused,
    /// The target exists; `transfer_resolve` answers.
    Conflict {
        name: String,
        #[specta(type = u32)]
        existing_size: u64,
        /// Seconds since the Unix epoch.
        #[specta(type = Option<u32>)]
        existing_mtime: Option<i64>,
    },
    /// Finished. `skipped` lists what inside a folder was left out, each with why
    /// (symlinks on upload; dangling links, links to folders and special files on download).
    Done {
        skipped: Vec<String>,
    },
    /// Skip was chosen at a conflict: nothing was transferred.
    Skipped,
    Failed(String),
    /// Cancelled by the user, or stopped by a lock.
    Cancelled,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Type)]
pub struct TransferEvent {
    pub id: String,
    pub label: String,
    pub dir: TransferDir,
    pub state: TransferState,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, Type)]
pub enum ConflictChoice {
    Replace,
    Skip,
    /// `name (1).ext`.
    KeepBoth,
}

/// The transfers started by one call; "apply to all" answers the rest of them.
#[derive(Default)]
pub struct Batch(Mutex<Option<ConflictChoice>>);

/// A source's size and mtime: a `.part` belongs to this version of it only.
type Ident = (u64, Option<i64>);

/// What one transfer moves.
pub struct Job {
    /// The SFTP session it runs on; replaced when a resume reopens the route.
    open: Mutex<OpenSftp>,
    pub dir: TransferDir,
    /// Up: the local file or folder. Down: the local folder it lands in.
    pub local: PathBuf,
    /// Up: the remote folder it lands in. Down: the remote file or folder.
    pub remote: String,
    pub label: String,
    pub sink: Sink<TransferEvent>,
    pub batch: Arc<Batch>,
    /// A download's target must stay outside these (Hopkeel's own data).
    pub protected: Arc<[PathBuf]>,
    /// The target's name once checked for a conflict; a resume keeps it.
    target: Mutex<Option<String>>,
    /// The source as first seen.
    source: Mutex<Option<Ident>>,
    /// The target this transfer has claimed.
    key: Mutex<Option<Key>>,
    /// The server (`user@host:port`) it first ran against; it never moves to another one.
    server: Mutex<Option<String>>,
}

/// A transfer target across connections: the server (or "local") and the path there.
type Key = (String, String);

impl Job {
    pub fn new(
        open: OpenSftp,
        dir: TransferDir,
        local: PathBuf,
        remote: String,
        sink: Sink<TransferEvent>,
        batch: Arc<Batch>,
        protected: Arc<[PathBuf]>,
    ) -> Self {
        let label = match dir {
            TransferDir::Up => local
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_default(),
            TransferDir::Down => base_name(&remote).to_owned(),
        };
        Self {
            open: Mutex::new(open),
            dir,
            local,
            remote,
            label,
            sink,
            batch,
            protected,
            target: Mutex::new(None),
            source: Mutex::new(None),
            key: Mutex::new(None),
            server: Mutex::new(None),
        }
    }

    pub fn session(&self) -> OpenSftp {
        guard(&self.open).clone()
    }

    /// Refuses a session on another server than the one this transfer first ran against
    /// (its saved host was edited): starting over there could overwrite unrelated files.
    pub fn same_server(&self, o: &OpenSftp) -> Result<()> {
        match guard(&self.server).as_deref() {
            Some(s) if s != o.conn.endpoint() => Err(AppError::new(
                "Conflict",
                "The server for this transfer changed; start the transfer again",
            )),
            _ => Ok(()),
        }
    }

    pub fn reopen(&self, o: OpenSftp) {
        *guard(&self.open) = o;
    }

    fn emit(&self, id: &str, state: TransferState) {
        (self.sink)(TransferEvent {
            id: id.to_owned(),
            label: self.label.clone(),
            dir: self.dir,
            state,
        });
    }

    /// Deletes the `.part` of a single-file target (a folder's in-flight `.part` stays in the
    /// folder). A missing `.part` is fine.
    async fn discard_part(&self) -> Result<()> {
        let Some(name) = guard(&self.target).clone() else {
            return Ok(());
        };
        let r = match self.dir {
            TransferDir::Up => {
                let part = transfer::part_name(&join(&self.remote, &name));
                self.session().sftp.remove(&part, false).await
            }
            TransferDir::Down => {
                tokio::fs::remove_file(transfer::local_part(&self.local.join(name)))
                    .await
                    .map_err(CoreError::from)
            }
        };
        match r {
            Ok(()) => Ok(()),
            Err(CoreError::NotFound(_)) => Ok(()),
            Err(CoreError::Io(e)) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
            Err(e) => Err(e.into()),
        }
    }

    /// The final state of a cancel: says so if the `.part` could not be deleted.
    async fn cancelled(&self) -> TransferState {
        match self.discard_part().await {
            Ok(()) => TransferState::Cancelled,
            Err(e) => TransferState::Failed(format!(
                "cancelled, but its .part was not deleted: {}",
                e.message
            )),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Stop {
    Pause,
    Lock,
    Cancel,
}

/// One run's controls.
struct Ctl {
    token: CancellationToken,
    why: Mutex<Option<Stop>>,
    /// Set once the run has reported its end.
    ended: watch::Sender<bool>,
}

impl Ctl {
    /// A cancel is never downgraded; a lock overrides a pause in flight.
    fn stop(&self, why: Stop) {
        let mut w = guard(&self.why);
        if *w != Some(Stop::Cancel) {
            *w = Some(why);
        }
        drop(w);
        self.token.cancel();
    }

    fn why(&self) -> Option<Stop> {
        *guard(&self.why)
    }
}

struct Run {
    ctl: Arc<Ctl>,
    task: Option<JoinHandle<()>>,
}

struct Entry {
    job: Arc<Job>,
    /// None while paused or failed.
    run: Option<Run>,
    /// The last run failed: a resume reopens the route.
    failed: bool,
    /// Waiting for `transfer_resolve`.
    conflict: Option<oneshot::Sender<ConflictChoice>>,
}

/// Live, paused and failed transfers by id. Finished, skipped and cancelled ones are dropped.
#[derive(Default)]
pub struct TransferManager {
    runs: Mutex<HashMap<String, Entry>>,
}

/// Transfers taken out for a lock; `finish` stops them and waits.
#[must_use = "the transfers stop only when finished"]
pub struct Taken(Vec<(String, Entry)>);

impl Taken {
    pub async fn finish(self) {
        // Every stop first, then the waits.
        for (_, e) in &self.0 {
            if let Some(r) = &e.run {
                r.ctl.stop(Stop::Lock);
            }
        }
        for (id, e) in self.0 {
            match e.run.and_then(|r| r.task) {
                Some(t) => {
                    let _ = t.await;
                }
                // Paused or failed: nothing else will report.
                None => e.job.emit(&id, TransferState::Cancelled),
            }
        }
    }
}

impl TransferManager {
    /// Every transfer, for lock.
    pub fn take_all(&self) -> Taken {
        Taken(guard(&self.runs).drain().collect())
    }

    /// Registers and starts `job`; returns its id. `open` runs under the manager's lock and
    /// refuses when the app is locked, so a lock either takes this transfer or this sees the lock.
    pub fn add(self: &Arc<Self>, job: Job, open: impl FnOnce() -> Result<()>) -> Result<String> {
        let id = EntityId::new().to_string();
        let mut runs = guard(&self.runs);
        open()?;
        runs.insert(
            id.clone(),
            Entry {
                job: Arc::new(job),
                run: None,
                failed: false,
                conflict: None,
            },
        );
        self.start_locked(&mut runs, &id)?;
        Ok(id)
    }

    /// Reports `Queued` and spawns a run, under the lock: no event of the run can come first.
    fn start_locked(self: &Arc<Self>, runs: &mut HashMap<String, Entry>, id: &str) -> Result<()> {
        let e = runs
            .get_mut(id)
            .ok_or_else(|| AppError::not_found("transfer"))?;
        if e.run.is_some() {
            return Err(AppError::new("Conflict", "the transfer is running"));
        }
        let ctl = Arc::new(Ctl {
            token: CancellationToken::new(),
            why: Mutex::new(None),
            ended: watch::Sender::new(false),
        });
        e.job.emit(id, TransferState::Queued);
        let task = tokio::spawn(drive(
            self.clone(),
            id.to_owned(),
            e.job.clone(),
            ctl.clone(),
        ));
        e.failed = false;
        e.run = Some(Run {
            ctl,
            task: Some(task),
        });
        Ok(())
    }

    pub fn pause(&self, id: &str) -> Result<()> {
        match guard(&self.runs).get(id).map(|e| e.run.as_ref()) {
            None => Err(AppError::not_found("transfer")),
            Some(None) => Err(AppError::new("Conflict", "the transfer is not running")),
            Some(Some(r)) => {
                r.ctl.stop(Stop::Pause);
                Ok(())
            }
        }
    }

    /// The job of a transfer about to resume, and whether its session must be reopened: the
    /// last run failed, or its connection has closed since.
    pub fn resumable(&self, id: &str) -> Result<(Arc<Job>, bool)> {
        let runs = guard(&self.runs);
        let e = runs
            .get(id)
            .ok_or_else(|| AppError::not_found("transfer"))?;
        let dead = e.failed || e.job.session().conn.is_closed();
        Ok((e.job.clone(), dead))
    }

    /// Starts a paused or failed transfer again from its `.part`; one still stopping is waited for.
    pub async fn resume(self: &Arc<Self>, id: &str) -> Result<()> {
        let mut ended = {
            let runs = guard(&self.runs);
            let e = runs
                .get(id)
                .ok_or_else(|| AppError::not_found("transfer"))?;
            match &e.run {
                None => None,
                Some(r) if r.ctl.why() == Some(Stop::Pause) => Some(r.ctl.ended.subscribe()),
                Some(_) => return Err(AppError::new("Conflict", "the transfer is running")),
            }
        };
        if let Some(rx) = &mut ended {
            let _ = rx.wait_for(|d| *d).await;
        }
        self.start_locked(&mut guard(&self.runs), id)
    }

    /// Stops and forgets a transfer, deleting its `.part`.
    pub async fn cancel(&self, id: &str) -> Result<()> {
        let idle = {
            let mut runs = guard(&self.runs);
            match runs.get(id).map(|e| e.run.as_ref()) {
                None => return Err(AppError::not_found("transfer")),
                Some(Some(r)) => {
                    r.ctl.stop(Stop::Cancel);
                    None
                }
                Some(None) => runs.remove(id),
            }
        };
        if let Some(e) = idle {
            let state = e.job.cancelled().await;
            e.job.emit(id, state);
        }
        Ok(())
    }

    /// Answers a conflict; with `apply_to_all`, also every other conflict of the same batch,
    /// waiting now or still to come.
    pub fn resolve(&self, id: &str, choice: ConflictChoice, apply_to_all: bool) -> Result<()> {
        let mut runs = guard(&self.runs);
        let e = runs
            .get_mut(id)
            .ok_or_else(|| AppError::not_found("transfer"))?;
        let tx = e.conflict.take().ok_or_else(|| {
            AppError::new("Conflict", "the transfer is not waiting on a conflict")
        })?;
        let _ = tx.send(choice);
        if apply_to_all {
            let batch = e.job.batch.clone();
            *guard(&batch.0) = Some(choice);
            for e in runs.values_mut() {
                if Arc::ptr_eq(&e.job.batch, &batch) {
                    if let Some(tx) = e.conflict.take() {
                        let _ = tx.send(choice);
                    }
                }
            }
        }
        Ok(())
    }

    /// Records a run's end and reports it, under the lock so a lock's own `Cancelled` for this
    /// transfer can never come first.
    fn end(&self, id: &str, job: &Job, ctl: &Arc<Ctl>, state: TransferState) {
        let mut runs = guard(&self.runs);
        let mine = runs
            .get(id)
            .and_then(|e| e.run.as_ref())
            .is_some_and(|r| Arc::ptr_eq(&r.ctl, ctl));
        if mine {
            let keep = matches!(state, TransferState::Paused | TransferState::Failed(_))
                && ctl.why() != Some(Stop::Cancel);
            if keep {
                if let Some(e) = runs.get_mut(id) {
                    e.run = None;
                    e.failed = matches!(state, TransferState::Failed(_));
                }
            } else {
                runs.remove(id);
            }
        }
        job.emit(id, state);
        drop(runs);
        ctl.ended.send_replace(true);
    }
}

/// Why a run stopped early; the reason itself comes from `Ctl::why`.
fn stopped() -> AppError {
    AppError::new("Cancelled", "stopped")
}

async fn drive(mgr: Arc<TransferManager>, id: String, job: Arc<Job>, ctl: Arc<Ctl>) {
    let r = run(&mgr, &id, &job, &ctl).await;
    let state = match (r, ctl.why()) {
        (Ok(Some(skipped)), _) => TransferState::Done { skipped },
        (Ok(None), _) => TransferState::Skipped,
        (Err(_), Some(Stop::Pause)) => TransferState::Paused,
        (Err(_), Some(Stop::Lock)) => TransferState::Cancelled,
        (Err(_), Some(Stop::Cancel)) => job.cancelled().await,
        (Err(e), None) => TransferState::Failed(e.message),
    };
    mgr.end(&id, &job, &ctl, state);
}

fn secs(t: std::io::Result<std::time::SystemTime>) -> Option<i64> {
    t.ok()
        .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
        .and_then(|d| i64::try_from(d.as_secs()).ok())
}

/// Size and mtime of what is already at the target, if anything.
async fn existing(job: &Job, name: &str) -> Result<Option<Ident>> {
    Ok(match job.dir {
        TransferDir::Up => job
            .session()
            .sftp
            .stat(&join(&job.remote, name))
            .await?
            .map(|e| (e.size, e.mtime)),
        TransferDir::Down => match tokio::fs::symlink_metadata(job.local.join(name)).await {
            Ok(m) => Some((m.len(), secs(m.modified()))),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => None,
            Err(e) => return Err(CoreError::from(e).into()),
        },
    })
}

/// The source's size and mtime now (a symlink followed to what it points at).
async fn ident(job: &Job, o: &OpenSftp) -> Result<Ident> {
    Ok(match job.dir {
        TransferDir::Up => {
            let m = tokio::fs::metadata(&job.local)
                .await
                .map_err(CoreError::from)?;
            (m.len(), secs(m.modified()))
        }
        TransferDir::Down => {
            let e = o
                .sftp
                .stat_followed(&job.remote)
                .await?
                .ok_or_else(|| AppError::not_found(format!("{} on the server", job.remote)))?;
            (e.size, e.mtime)
        }
    })
}

/// Where targets land, as claims spell it: the server and canonical remote folder, or
/// "local" and the resolved local folder.
async fn base(job: &Job, o: &OpenSftp) -> Result<(String, String)> {
    Ok(match job.dir {
        TransferDir::Up => (
            o.conn.endpoint().to_owned(),
            o.sftp.real_path(&job.remote).await?,
        ),
        TransferDir::Down => {
            let l = job.local.clone();
            let dir = tokio::task::spawn_blocking(move || crate::commands::sftp::resolve(&l))
                .await
                .map_err(|e| AppError::new("Internal", e.to_string()))?;
            ("local".into(), dir.display().to_string())
        }
    })
}

fn key_of(dir: TransferDir, base: &(String, String), name: &str) -> Key {
    let path = match dir {
        TransferDir::Up => join(&base.1, name),
        TransferDir::Down => PathBuf::from(&base.1).join(name).display().to_string(),
    };
    (base.0.clone(), path)
}

/// Other transfers' claims.
fn claimed(mgr: &TransferManager, id: &str) -> std::collections::HashSet<Key> {
    guard(&mgr.runs)
        .iter()
        .filter(|(other, _)| *other != id)
        .filter_map(|(_, e)| guard(&e.job.key).clone())
        .collect()
}

/// Whether two claims overlap: the same server, and one path is the other or inside it (a
/// folder transfer and a transfer into that folder would write the same files).
fn overlaps(a: &Key, b: &Key) -> bool {
    let (pa, pb) = (std::path::Path::new(&a.1), std::path::Path::new(&b.1));
    a.0 == b.0 && (pa.starts_with(pb) || pb.starts_with(pa))
}

/// Claims `name` for this transfer, under the manager's lock, unless another transfer (live,
/// paused or failed) has it or a path overlapping it.
fn claim(mgr: &TransferManager, id: &str, job: &Job, name: &str, key: Key) -> Result<()> {
    let runs = guard(&mgr.runs);
    let taken = runs.iter().any(|(other, e)| {
        other != id
            && guard(&e.job.key)
                .as_ref()
                .is_some_and(|k| overlaps(k, &key))
    });
    if taken {
        return Err(AppError::new(
            "Conflict",
            format!("{} is already being transferred", key.1),
        ));
    }
    *guard(&job.key) = Some(key);
    *guard(&job.target) = Some(name.to_owned());
    Ok(())
}

/// The target's name, claimed: the one decided before (claimed again: a resume re-checks),
/// or as is, or as the user resolved a conflict on it. None = skip.
async fn target(
    mgr: &TransferManager,
    id: &str,
    job: &Job,
    ctl: &Ctl,
    o: &OpenSftp,
) -> Result<Option<String>> {
    job.same_server(o)?;
    guard(&job.server).get_or_insert_with(|| o.conn.endpoint().to_owned());
    let base = base(job, o).await?;
    let known = guard(&job.target).clone();
    if let Some(t) = known {
        claim(mgr, id, job, &t, key_of(job.dir, &base, &t))?;
        return Ok(Some(t));
    }
    let name = job.label.clone();
    let choice = match existing(job, &name).await? {
        None => None,
        Some((size, mtime)) => {
            let (tx, rx) = oneshot::channel();
            // Read under the manager's lock, where `resolve` sets it: an "apply to all" is
            // either seen here or answers the sender registered here.
            let preset = {
                let mut runs = guard(&mgr.runs);
                let e = runs.get_mut(id).ok_or_else(stopped)?;
                let p = *guard(&job.batch.0);
                if p.is_none() {
                    e.conflict = Some(tx);
                }
                p
            };
            Some(match preset {
                Some(c) => c,
                None => {
                    job.emit(
                        id,
                        TransferState::Conflict {
                            name: name.clone(),
                            existing_size: size,
                            existing_mtime: mtime,
                        },
                    );
                    let c = tokio::select! {
                        c = rx => c.map_err(|_| stopped())?,
                        _ = ctl.token.cancelled() => return Err(stopped()),
                    };
                    job.emit(id, TransferState::Queued);
                    c
                }
            })
        }
    };
    match choice {
        None | Some(ConflictChoice::Replace) => {
            claim(mgr, id, job, &name, key_of(job.dir, &base, &name))?;
            Ok(Some(name))
        }
        Some(ConflictChoice::Skip) => Ok(None),
        Some(ConflictChoice::KeepBoth) => {
            // Names other transfers have claimed are passed over; a claim that lost a race
            // since the search tries the next free name.
            for _ in 0..16 {
                let others = claimed(mgr, id);
                let taken = |c: &str| others.contains(&key_of(job.dir, &base, c));
                let free = match job.dir {
                    TransferDir::Up => {
                        transfer::free_remote_name(&o.sftp, &job.remote, &name, taken).await?
                    }
                    TransferDir::Down => {
                        transfer::free_local_name(&job.local, &name, taken).await?
                    }
                };
                if claim(mgr, id, job, &free, key_of(job.dir, &base, &free)).is_ok() {
                    return Ok(Some(free));
                }
            }
            Err(AppError::new(
                "Conflict",
                format!("no free name for {name}"),
            ))
        }
    }
}

/// Runs the transfer; `Some(skipped)` when done, `None` when skipped at a conflict.
async fn run(mgr: &TransferManager, id: &str, job: &Job, ctl: &Ctl) -> Result<Option<Vec<String>>> {
    let o = job.session();
    let Some(name) = target(mgr, id, job, ctl, &o).await? else {
        return Ok(None);
    };
    let _slot = tokio::select! {
        p = o.slots.clone().acquire_owned() => p.map_err(|e| AppError::new("Internal", e.to_string()))?,
        _ = ctl.token.cancelled() => return Err(stopped()),
    };
    // A `.part` from before this transfer, or from another version of the source, is not ours.
    let now = ident(job, &o).await?;
    let first = guard(&job.source).replace(now);
    if first != Some(now) {
        job.discard_part().await?;
    }
    let last: Mutex<Option<Instant>> = Mutex::new(None);
    let progress = |done: u64, total: u64| {
        let mut l = guard(&last);
        if l.is_none_or(|t| t.elapsed() >= TICK) || done == total {
            *l = Some(Instant::now());
            drop(l);
            job.emit(id, TransferState::Running { done, total });
        }
    };
    let token = ctl.token.clone();
    Ok(Some(match job.dir {
        TransferDir::Up => {
            transfer::upload(
                &o.sftp,
                &job.local,
                &join(&job.remote, &name),
                token,
                progress,
            )
            .await?
        }
        TransferDir::Down => {
            let to = job.local.join(&name);
            let (prot, t) = (job.protected.clone(), to.clone());
            tokio::task::spawn_blocking(move || {
                crate::commands::sftp::outside(&prot, &crate::commands::sftp::resolve(&t))
            })
            .await
            .map_err(|e| AppError::new("Internal", e.to_string()))??;
            transfer::download(&o.sftp, &job.remote, &to, token, progress).await?
        }
    }))
}

#[cfg(test)]
pub fn is_empty(m: &TransferManager) -> bool {
    guard(&m.runs).is_empty()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn claims_overlap_on_the_same_server_when_nested() {
        let k = |s: &str, p: &str| (s.to_owned(), p.to_owned());
        let tree = k("u@h:22", "/d/tree");
        assert!(overlaps(&tree, &k("u@h:22", "/d/tree")));
        assert!(overlaps(&tree, &k("u@h:22", "/d/tree/big.bin")));
        assert!(overlaps(&k("u@h:22", "/d/tree/big.bin"), &tree));
        assert!(!overlaps(&tree, &k("u@h:22", "/d/tree2")));
        assert!(!overlaps(&tree, &k("u@h:22", "/d/other")));
        assert!(!overlaps(&tree, &k("u@other:22", "/d/tree/big.bin")));
    }
}
