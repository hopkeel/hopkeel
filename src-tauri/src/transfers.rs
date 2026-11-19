//! Transfer runs (ruling 10): queued per SFTP session (two at a time), checked for a conflict
//! before they start, paused, resumed and cancelled. Each reports on its own channel.
//!
//! How a run ends follows from why it was stopped, never from its error:
//! pause → `Paused` (`.part` kept), cancel → `Cancelled` (`.part` deleted),
//! lock → `Cancelled` (`.part` kept), an error or a dropped connection → `Failed` (`.part` kept).
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use hopline_core::model::EntityId;
use hopline_core::sftp::transfer::{self, CancellationToken};
use hopline_core::sftp::{base_name, join, Sftp};
use serde::{Deserialize, Serialize};
use specta::Type;
use tokio::sync::{oneshot, watch, Semaphore};
use tokio::task::JoinHandle;

use crate::commands::session::Sink;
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
    Done,
    Failed(String),
    /// Cancelled by the user, skipped at a conflict, or stopped by a lock.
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

/// What one transfer moves.
pub struct Job {
    pub sftp: Arc<Sftp>,
    /// The session's two transfer slots.
    pub slots: Arc<Semaphore>,
    pub dir: TransferDir,
    /// Up: the local file or folder. Down: the local folder it lands in.
    pub local: PathBuf,
    /// Up: the remote folder it lands in. Down: the remote file or folder.
    pub remote: String,
    pub label: String,
    pub sink: Sink<TransferEvent>,
    pub batch: Arc<Batch>,
    /// A download's target must stay outside these (Hopline's own data).
    pub protected: Arc<[PathBuf]>,
    /// The target's name once checked for a conflict; a resume keeps it.
    target: Mutex<Option<String>>,
}

impl Job {
    #[expect(clippy::too_many_arguments, reason = "one plain record, filled once")]
    pub fn new(
        sftp: Arc<Sftp>,
        slots: Arc<Semaphore>,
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
            sftp,
            slots,
            dir,
            local,
            remote,
            label,
            sink,
            batch,
            protected,
            target: Mutex::new(None),
        }
    }

    fn emit(&self, id: &str, state: TransferState) {
        (self.sink)(TransferEvent {
            id: id.to_owned(),
            label: self.label.clone(),
            dir: self.dir,
            state,
        });
    }

    /// The `.part` of a single-file target. A folder's in-flight `.part` is left in the folder.
    async fn discard_part(&self) {
        let Some(name) = guard(&self.target).clone() else {
            return;
        };
        match self.dir {
            TransferDir::Up => {
                let _ = self
                    .sftp
                    .remove(&transfer::part_name(&join(&self.remote, &name)), false)
                    .await;
            }
            TransferDir::Down => {
                let _ = tokio::fs::remove_file(transfer::local_part(&self.local.join(name))).await;
            }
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
    /// Waiting for `transfer_resolve`.
    conflict: Option<oneshot::Sender<ConflictChoice>>,
}

/// Live, paused and failed transfers by id. Done and cancelled ones are dropped.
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
        let job = Arc::new(job);
        {
            let mut runs = guard(&self.runs);
            open()?;
            runs.insert(
                id.clone(),
                Entry {
                    job: job.clone(),
                    run: None,
                    conflict: None,
                },
            );
            job.emit(&id, TransferState::Queued);
        }
        self.start(&id)?;
        Ok(id)
    }

    /// Spawns a run for a transfer that has none.
    fn start(self: &Arc<Self>, id: &str) -> Result<()> {
        let mut runs = guard(&self.runs);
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
        let task = tokio::spawn(drive(
            self.clone(),
            id.to_owned(),
            e.job.clone(),
            ctl.clone(),
        ));
        e.run = Some(Run {
            ctl,
            task: Some(task),
        });
        Ok(())
    }

    pub fn pause(&self, id: &str) -> Result<()> {
        self.stop(id, Stop::Pause)
    }

    fn stop(&self, id: &str, why: Stop) -> Result<()> {
        match guard(&self.runs).get(id).map(|e| e.run.as_ref()) {
            None => Err(AppError::not_found("transfer")),
            Some(None) => Err(AppError::new("Conflict", "the transfer is not running")),
            Some(Some(r)) => {
                r.ctl.stop(why);
                Ok(())
            }
        }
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
        self.start(id)?;
        if let Some(e) = guard(&self.runs).get(id) {
            e.job.emit(id, TransferState::Queued);
        }
        Ok(())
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
            e.job.discard_part().await;
            e.job.emit(id, TransferState::Cancelled);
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
            if matches!(state, TransferState::Paused | TransferState::Failed(_)) {
                if let Some(e) = runs.get_mut(id) {
                    e.run = None;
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

enum Outcome {
    Done,
    Skipped,
}

async fn drive(mgr: Arc<TransferManager>, id: String, job: Arc<Job>, ctl: Arc<Ctl>) {
    let r = run(&mgr, &id, &job, &ctl).await;
    let state = match (r, ctl.why()) {
        (Ok(Outcome::Done), _) => TransferState::Done,
        (Ok(Outcome::Skipped), _) => TransferState::Cancelled,
        (Err(_), Some(Stop::Pause)) => TransferState::Paused,
        (Err(_), Some(Stop::Lock)) => TransferState::Cancelled,
        (Err(_), Some(Stop::Cancel)) => {
            job.discard_part().await;
            TransferState::Cancelled
        }
        (Err(e), None) => TransferState::Failed(e.message),
    };
    mgr.end(&id, &job, &ctl, state);
}

/// Size and mtime of what is already at the target, if anything.
async fn existing(job: &Job, name: &str) -> Result<Option<(u64, Option<i64>)>> {
    Ok(match job.dir {
        TransferDir::Up => job
            .sftp
            .stat(&join(&job.remote, name))
            .await?
            .map(|e| (e.size, e.mtime)),
        TransferDir::Down => tokio::fs::symlink_metadata(job.local.join(name))
            .await
            .ok()
            .map(|m| {
                let mtime = m
                    .modified()
                    .ok()
                    .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
                    .and_then(|d| i64::try_from(d.as_secs()).ok());
                (m.len(), mtime)
            }),
    })
}

/// The target's name: as is, or as the user resolved a conflict on it. None = skip.
async fn target(mgr: &TransferManager, id: &str, job: &Job, ctl: &Ctl) -> Result<Option<String>> {
    if let Some(t) = guard(&job.target).clone() {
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
    let name = match choice {
        None | Some(ConflictChoice::Replace) => name,
        Some(ConflictChoice::Skip) => return Ok(None),
        Some(ConflictChoice::KeepBoth) => match job.dir {
            TransferDir::Up => transfer::free_remote_name(&job.sftp, &job.remote, &name).await?,
            TransferDir::Down => transfer::free_local_name(&job.local, &name).await?,
        },
    };
    *guard(&job.target) = Some(name.clone());
    Ok(Some(name))
}

async fn run(mgr: &TransferManager, id: &str, job: &Job, ctl: &Ctl) -> Result<Outcome> {
    let Some(name) = target(mgr, id, job, ctl).await? else {
        return Ok(Outcome::Skipped);
    };
    let _slot = tokio::select! {
        p = job.slots.clone().acquire_owned() => p.map_err(|e| AppError::new("Internal", e.to_string()))?,
        _ = ctl.token.cancelled() => return Err(stopped()),
    };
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
    match job.dir {
        TransferDir::Up => {
            // shortcut: symlinks skipped inside a folder are not reported (the event has no
            // field for them); add one if the Files view needs to list them.
            transfer::upload(
                &job.sftp,
                &job.local,
                &join(&job.remote, &name),
                token,
                progress,
            )
            .await?;
        }
        TransferDir::Down => {
            let to = job.local.join(&name);
            crate::commands::sftp::outside(&job.protected, &to)?;
            transfer::download(&job.sftp, &job.remote, &to, token, progress).await?;
        }
    }
    Ok(Outcome::Done)
}

#[cfg(test)]
pub fn is_empty(m: &TransferManager) -> bool {
    guard(&m.runs).is_empty()
}
