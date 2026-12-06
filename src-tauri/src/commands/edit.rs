//! Edit a remote file in the default local app: the file is downloaded to a private temp copy,
//! opened, uploaded again whenever it changes, and deleted when the edit stops (ruling 11).
//! The copy is plaintext: its contents are never logged.
//!
//! An explicit stop (or the view closing) first does one final compare-and-upload and says if
//! changes remain unsaved (P27). Lock and app exit do NOT upload: they must be fast, and they
//! delete the copy as ruling 11 says. An upload never overwrites a change made on the server
//! (P28): the remote file's (mtime, size) must still be what we last saw. Residual races of
//! that check: a change landing between our stat and our rename is overwritten (SFTP has no
//! conditional rename); a change that lands after our rename is adopted as ours by the next
//! stat; and a 1 s mtime resolution hides a same-size change made within the same second.
//! Each edit folder has a sibling `<id>.owner` file holding this process's pid: the startup
//! sweep (P29) spares folders whose owner is still running, so several instances can coexist.
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime};

use tokio::sync::{mpsc, oneshot};

use hopkeel_core::model::EntityId;
use hopkeel_core::sftp::transfer::{self, CancellationToken};
use hopkeel_core::sftp::{base_name, EntryKind};
use serde::Serialize;
use specta::Type;
use tauri::ipc::Channel;
use tauri::{AppHandle, State};
use tauri_plugin_opener::OpenerExt;

use super::session::Sink;
use super::sftp::{check_remote, outside, protected, resolve};
use crate::error::{AppError, Result};
use crate::state::{blocking, guard, parse_id, AppState};

/// Larger files are refused: the whole copy lives in the cache folder.
const EDIT_MAX: u64 = 50 * 1024 * 1024;
/// Extensions opened for editing (P26). The remote file is untrusted and is handed to the OS
/// default handler, which can run it. A denylist cannot be complete (Windows alone runs `.py`,
/// `.rb`, `.pl` through installed interpreters and mounts or launches `.iso`, `.chm`, `.msc`,
/// `.appx`, `.xll` and more), so only plain-text types pass. `js` (Windows Script Host) and
/// `html`/`htm`/`svg`/`xhtml` (a browser runs their script) are deliberately absent.
const EDITABLE: &[&str] = &[
    "txt",
    "text",
    "md",
    "markdown",
    "rst",
    "adoc",
    "log",
    "conf",
    "cfg",
    "cnf",
    "ini",
    "toml",
    "yaml",
    "yml",
    "json",
    "jsonc",
    "json5",
    "csv",
    "tsv",
    "env",
    "properties",
    "sql",
    "service",
    "timer",
    "socket",
    "mount",
    "target",
    "path",
    "rules",
    "list",
    "repo",
    "tf",
    "tfvars",
    "hcl",
    "nix",
    "go",
    "rs",
    "c",
    "h",
    "cc",
    "cpp",
    "hpp",
    "java",
    "kt",
    "kts",
    "swift",
    "ts",
    "tsx",
    "jsx",
    "mjs",
    "cjs",
    "css",
    "scss",
    "sass",
    "less",
    "vue",
    "svelte",
    "gradle",
    "cmake",
    "mk",
    "patch",
    "diff",
];
/// Also editable on Unix, where the default handler shows these as text; on Windows an
/// interpreter or git-bash association would run them.
const EDITABLE_UNIX: &[&str] = &[
    "sh", "bash", "zsh", "fish", "ksh", "py", "rb", "pl", "php", "lua",
];
/// Dotfiles (`.bashrc`) whose text after the dot is not in the lists above (P53).
const DOTFILES: &[&str] = &[
    "bashrc",
    "bash_profile",
    "profile",
    "zshrc",
    "zprofile",
    "gitconfig",
    "gitignore",
    "vimrc",
    "inputrc",
    "editorconfig",
];

/// Whether `name` may be opened for editing: a listed extension, a listed dotfile, or no dot at
/// all (`Makefile`). The extension is the text after the LAST dot, as OS launchers read it, so
/// `.bat` is a batch file, not an extensionless name (P53). Trailing dots and spaces are dropped
/// first, as Windows ignores them.
fn editable(name: &str, unix: bool) -> bool {
    // `:` names an alternate data stream on Windows (`evil.exe::$DATA`): refused everywhere.
    if name.contains(':') {
        return false;
    }
    let name = name.trim_end_matches(['.', ' ']);
    let Some((stem, ext)) = name.rsplit_once('.') else {
        return !name.is_empty();
    };
    let is = |l: &[&str]| l.iter().any(|x| x.eq_ignore_ascii_case(ext));
    is(EDITABLE) || (unix && is(EDITABLE_UNIX)) || (stem.is_empty() && is(DOTFILES))
}

/// The local copy's name. On Windows a name with no extension a launcher would honour (none, or
/// only a leading dot) gets `.txt`, so the default handler is a text editor (P53).
fn local_name(name: &str, windows: bool) -> String {
    let dotless = name.rfind('.').is_none_or(|i| i == 0);
    if windows && dotless {
        format!("{name}.txt")
    } else {
        name.to_owned()
    }
}

const NOT_EDITABLE: &str = "This file type can't be opened for editing; download it instead";

/// A name with no extension has nothing for the OS to key on, so it sniffs the content: a
/// browser-type document (leading `<`) or a binary (NUL) is refused (P30).
fn sniff_ok(file: &Path) -> bool {
    use std::io::Read;
    let mut head = [0u8; 512];
    // A file that cannot be read is not opened.
    let Ok(n) = std::fs::File::open(file).and_then(|mut f| f.read(&mut head)) else {
        return false;
    };
    let head = &head[..n];
    let head = head.strip_prefix(&[0xEF, 0xBB, 0xBF]).unwrap_or(head);
    !head.contains(&0) && head.trim_ascii_start().first() != Some(&b'<')
}

fn has_extension(name: &str) -> bool {
    Path::new(name.trim_end_matches(['.', ' ']))
        .extension()
        .is_some()
}

/// How often the temp copy is checked for a change (ruling 11).
const POLL: Duration = Duration::from_secs(1);

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Type)]
#[serde(tag = "type", content = "data")]
pub enum EditEvent {
    /// A change reached the server; `at` is seconds since the Unix epoch.
    Uploaded {
        #[specta(type = u32)]
        at: i64,
    },
    /// Not retried until the file changes again.
    UploadFailed(String),
    /// Saved, with a caveat (the server's file mode could not be put back).
    Warning(String),
    Stopped,
}

/// A final-sync request: the reply is None when nothing is left unsaved, else why.
type Flush = oneshot::Sender<Option<String>>;

/// One running edit.
pub struct EditRun {
    /// The private folder holding the temp copy.
    pub(crate) dir: PathBuf,
    pub(crate) cancel: CancellationToken,
    flush: mpsc::Sender<Flush>,
}

pub type Edits = Mutex<HashMap<String, EditRun>>;

/// Returned by `sftp_edit`.
#[derive(Debug, Clone, Serialize, Type)]
pub struct EditStarted {
    pub id: String,
    /// The file the edit saves to: the remote path with symlinks resolved.
    pub target: String,
}

const CHANGED: &str = "Changed on the server since you opened it; download it again";
/// How long a stop waits for its final upload.
const FLUSH_WAIT: Duration = Duration::from_secs(30);

/// What the server's copy looked like: a change made there shows in either.
type RSig = Option<(Option<i64>, u64)>;

async fn rsig(o: &super::sftp::OpenSftp, path: &str) -> hopkeel_core::Result<RSig> {
    Ok(o.sftp.stat_followed(path).await?.map(|e| (e.mtime, e.size)))
}

/// Whether process `pid` is gone. EPERM means it exists (another user's); a reused pid reads as
/// alive, which only ever keeps a folder.
#[cfg(unix)]
fn pid_dead(pid: i32) -> bool {
    use nix::{errno::Errno, sys::signal::kill, unistd::Pid};
    matches!(kill(Pid::from_raw(pid), None), Err(Errno::ESRCH))
}

/// The Windows decision: it has no cheap pid probe, so a record (given as its age; `None` when
/// missing or unreadable) older than 24 h, or absent, is taken as dead (best effort).
#[cfg(any(not(unix), test))]
fn stale_record(age: Option<Duration>) -> bool {
    age.is_none_or(|a| a > Duration::from_secs(24 * 3600))
}

/// Whether the folder whose owner file is `owner` belongs to nobody running. A missing,
/// unreadable or non-positive record counts as dead (`kill` with pid 0 or below probes process
/// groups, not a process).
fn owner_dead(owner: &Path) -> bool {
    #[cfg(unix)]
    return std::fs::read_to_string(owner)
        .ok()
        .and_then(|t| t.trim().parse::<i32>().ok())
        .is_none_or(|p| p <= 0 || pid_dead(p));
    #[cfg(not(unix))]
    return stale_record(
        std::fs::metadata(owner)
            .and_then(|m| m.modified())
            .ok()
            .map(record_age),
    );
}

/// A record dated in the future (clock moved back) is fresh, not dead.
#[cfg(any(not(unix), test))]
fn record_age(t: SystemTime) -> Duration {
    t.elapsed().unwrap_or_default()
}

fn owner_file(dir: &Path) -> PathBuf {
    dir.with_extension("owner")
}

/// Removes edit folders no running process owns: copies a crashed or killed run left behind.
pub fn sweep(root: &Path) {
    let Ok(rd) = std::fs::read_dir(root) else {
        return;
    };
    for e in rd.flatten() {
        let p = e.path();
        // A stray owner file of a folder already gone is swept with the folder's turn below.
        if p.extension().is_some_and(|x| x == "owner") {
            if !p.with_extension("").exists() {
                let _ = std::fs::remove_file(&p);
            }
        } else if owner_dead(&owner_file(&p)) {
            let _ = std::fs::remove_dir_all(&p);
            let _ = std::fs::remove_file(owner_file(&p));
        }
    }
}

/// What a poll compares: a change shows in either.
type Sig = (Option<SystemTime>, u64);

async fn sig(p: &Path) -> std::io::Result<Sig> {
    let m = tokio::fs::metadata(p).await?;
    Ok((m.modified().ok(), m.len()))
}

/// A fresh 0700 folder in the edit root (itself 0700), which is never inside Hopkeel's data.
fn make_dir(root: &Path, prot: &[PathBuf]) -> Result<PathBuf> {
    outside(prot, &resolve(root))?;
    let mk = |p: &Path| -> std::io::Result<()> {
        let mut b = std::fs::DirBuilder::new();
        b.recursive(true);
        #[cfg(unix)]
        std::os::unix::fs::DirBuilderExt::mode(&mut b, 0o700);
        b.create(p)
    };
    mk(root).map_err(|e| AppError::new("Io", e.to_string()))?;
    #[cfg(unix)]
    std::fs::set_permissions(root, std::os::unix::fs::PermissionsExt::from_mode(0o700))
        .map_err(|e| AppError::new("Io", e.to_string()))?;
    let dir = root.join(EntityId::new().to_string());
    mk(&dir).map_err(|e| AppError::new("Io", e.to_string()))?;
    // Beside the folder, not in it: the remote file's name can be anything.
    std::fs::write(owner_file(&dir), std::process::id().to_string())
        .map_err(|e| AppError::new("Io", e.to_string()))?;
    Ok(dir)
}

impl AppState {
    /// Downloads `path` (links resolved) to a private copy, opens it with `open`, and uploads
    /// each change (checked every `poll`) until stopped.
    pub async fn sftp_edit(
        self: &Arc<Self>,
        id: String,
        path: String,
        sink: Sink<EditEvent>,
        open: impl FnOnce(&Path) -> Result<()>,
        poll: Duration,
    ) -> Result<EditStarted> {
        check_remote(&path)?;
        let o = self.open_sftp(&id)?;
        let name = transfer::safe_name(base_name(&path))
            .map_err(|_| AppError::invalid(format!("{path:?} does not name a file")))?
            .to_owned();
        if !editable(&name, cfg!(unix)) {
            return Err(AppError::invalid(NOT_EDITABLE));
        }
        // A link is saved through: replacing it would leave the real file as it was.
        let target = o.guarded(o.sftp.real_path(&path)).await?;
        let a = o
            .guarded(o.sftp.stat_followed(&target))
            .await?
            .ok_or_else(|| AppError::not_found("file"))?;
        if a.kind != EntryKind::File {
            return Err(AppError::invalid("only a file can be edited"));
        }
        if a.size > EDIT_MAX {
            return Err(AppError::invalid(format!(
                "{name} is {} MiB; files over 50 MiB are not edited in an app",
                a.size / (1024 * 1024)
            )));
        }
        let (root, prot) = (self.paths.edit.clone(), protected(&self.paths));
        let dir = blocking(self, move |_| make_dir(&root, &prot)).await?;
        let file = dir.join(local_name(&name, cfg!(windows)));
        let cancel = o.stop.child_token();
        let (flush, requests) = mpsc::channel(1);
        let run = async {
            transfer::download(&o.sftp, &target, &file, cancel.clone(), |_, _| {}).await?;
            let (f, name2) = (file.clone(), name.clone());
            blocking(self, move |_| {
                #[cfg(unix)]
                std::fs::set_permissions(&f, std::os::unix::fs::PermissionsExt::from_mode(0o600))
                    .map_err(|e| AppError::new("Io", e.to_string()))?;
                if !has_extension(&name2) && !sniff_ok(&f) {
                    return Err(AppError::invalid(NOT_EDITABLE));
                }
                // Best effort: mark it as downloaded from the internet. macOS quarantine needs a
                // new dependency (xattr), so it is skipped.
                #[cfg(windows)]
                let _ = std::fs::write(
                    format!("{}:Zone.Identifier", f.display()),
                    "[ZoneTransfer]\r\nZoneId=3\r\n",
                );
                Ok(())
            })
            .await?;
            let first = sig(&file)
                .await
                .map_err(|e| AppError::new("Io", e.to_string()))?;
            let edit_id = EntityId::new().to_string();
            {
                let mut m = guard(&self.edits);
                // Under the map lock: a lock racing this either sees the edit or this sees the lock.
                if guard(&self.inner).is_none() {
                    return Err(AppError::locked());
                }
                m.insert(
                    edit_id.clone(),
                    EditRun {
                        dir: dir.clone(),
                        cancel: cancel.clone(),
                        flush,
                    },
                );
            }
            open(&file)?;
            let w = Watch {
                o,
                remote: target.clone(),
                mode: a.mode,
                file,
                sink,
                cancel,
                saved: first,
                sent: first,
                rsig: Some((a.mtime, a.size)),
            };
            tokio::spawn(w.run(poll, requests));
            Ok(EditStarted {
                id: edit_id,
                target,
            })
        };
        let r: Result<EditStarted> = run.await;
        if r.is_err() {
            // Nothing owns the folder yet, or the open failed: it goes now.
            guard(&self.edits).retain(|_, e| e.dir != dir);
            let _ = blocking(self, move |_| {
                let _ = std::fs::remove_dir_all(&dir);
                let _ = std::fs::remove_file(owner_file(&dir));
                Ok(())
            })
            .await;
        }
        r
    }

    /// Stops one edit and deletes its copy. Unless `discard`, first uploads what changed since the
    /// last save (waiting up to 30 s); if that fails the edit keeps running and the error kind
    /// is `Unsaved`, so the caller can ask before discarding.
    pub async fn sftp_edit_stop(self: &Arc<Self>, edit_id: &str, discard: bool) -> Result<()> {
        parse_id(edit_id)?;
        let flush = guard(&self.edits)
            .get(edit_id)
            .map(|r| r.flush.clone())
            .ok_or_else(|| AppError::not_found("edit"))?;
        if !discard {
            let (tx, rx) = oneshot::channel();
            let unsaved = if flush.send(tx).await.is_ok() {
                match tokio::time::timeout(FLUSH_WAIT, rx).await {
                    Ok(r) => r.unwrap_or(None),
                    Err(_) => Some("the upload took too long".to_owned()),
                }
            } else {
                None
            };
            if let Some(why) = unsaved {
                return Err(AppError::new(
                    "Unsaved",
                    format!("Your changes were not saved: {why}"),
                ));
            }
        }
        // Gone already if a lock took it meanwhile.
        let run = guard(&self.edits).remove(edit_id);
        if let Some(run) = run {
            blocking(self, move |_| {
                end(run);
                Ok(())
            })
            .await?;
        }
        Ok(())
    }

    /// Lock and app exit: every edit stops and its copy is deleted, with no final upload.
    pub(crate) fn stop_edits(&self) {
        let runs: Vec<EditRun> = guard(&self.edits).drain().map(|(_, r)| r).collect();
        runs.into_iter().for_each(end);
    }
}

fn end(run: EditRun) {
    run.cancel.cancel();
    let _ = std::fs::remove_dir_all(&run.dir);
    let _ = std::fs::remove_file(owner_file(&run.dir));
}

/// The poll task's state.
struct Watch {
    o: super::sftp::OpenSftp,
    remote: String,
    mode: u32,
    file: PathBuf,
    sink: Sink<EditEvent>,
    cancel: CancellationToken,
    /// The copy as last saved to the server (or downloaded), and as last tried.
    saved: Sig,
    sent: Sig,
    /// The server's copy as we last saw it.
    rsig: RSig,
}

impl Watch {
    /// Polls the copy; a change that holds still for one poll (an editor's save in two writes
    /// counts once) is uploaded.
    async fn run(mut self, poll: Duration, mut requests: mpsc::Receiver<Flush>) {
        let mut tick = tokio::time::interval(poll);
        tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        let mut seen = self.saved;
        loop {
            tokio::select! {
                _ = tick.tick() => {}
                _ = self.cancel.cancelled() => break,
                Some(reply) = requests.recv() => {
                    let r = self.flush(poll).await;
                    let _ = reply.send(r);
                    continue;
                }
            }
            // An editor may swap the file for a moment: gone is not a change.
            let Ok(cur) = sig(&self.file).await else {
                continue;
            };
            let still = cur == seen;
            seen = cur;
            // A failure is not retried until the file changes again.
            if still && cur != self.sent {
                self.push(cur).await;
            }
        }
        (self.sink)(EditEvent::Stopped);
    }

    /// The final sync of a stop: uploads only a copy that held still for one tick, so a save in
    /// the middle of two writes is never sent half-written.
    async fn flush(&mut self, poll: Duration) -> Option<String> {
        let gap = poll.min(Duration::from_secs(1));
        let end = tokio::time::Instant::now() + FLUSH_WAIT - Duration::from_secs(5);
        loop {
            let before = match sig(&self.file).await {
                Ok(c) if c == self.saved => return None,
                Ok(c) => c,
                Err(e) => return Some(e.to_string()),
            };
            tokio::time::sleep(gap).await;
            match sig(&self.file).await {
                Ok(c) if c == before => return self.push(c).await,
                Ok(_) => {}
                Err(e) => return Some(e.to_string()),
            }
            if tokio::time::Instant::now() >= end {
                return Some("the file kept changing".to_owned());
            }
        }
    }

    fn fail(&self, why: String) -> Option<String> {
        (self.sink)(EditEvent::UploadFailed(why.clone()));
        Some(why)
    }

    /// One upload through the core's `.part` + rename, so a half-written file never replaces the
    /// remote one; None when saved, else why not (also sent as `UploadFailed`).
    async fn push(&mut self, cur: Sig) -> Option<String> {
        self.sent = cur;
        match rsig(&self.o, &self.remote).await {
            Ok(r) if r == self.rsig => {}
            Ok(_) => return self.fail(CHANGED.to_owned()),
            Err(e) => return self.fail(e.to_string()),
        }
        let up = transfer::upload(
            &self.o.sftp,
            &self.file,
            &self.remote,
            self.cancel.clone(),
            |_, _| {},
        );
        if let Err(e) = up.await {
            // A stale `.part` of other content must not be adopted by the next upload.
            let _ = self
                .o
                .sftp
                .remove(&transfer::part_name(&self.remote), false)
                .await;
            return if self.cancel.is_cancelled() {
                Some("stopped".to_owned())
            } else {
                self.fail(e.to_string())
            };
        }
        self.saved = cur;
        // The upload makes a new file: put back the mode the server's copy had.
        let restored = self.o.sftp.chmod(&self.remote, self.mode & 0o7777).await;
        // A failed stat keeps the old signature: the next upload then stops rather than guesses.
        if let Ok(r) = rsig(&self.o, &self.remote).await {
            self.rsig = r;
        }
        match restored {
            Ok(()) => {
                let at = SystemTime::now()
                    .duration_since(SystemTime::UNIX_EPOCH)
                    .map_or(0, |d| d.as_secs() as i64);
                (self.sink)(EditEvent::Uploaded { at });
            }
            Err(e) => {
                (self.sink)(EditEvent::Warning(format!(
                    "Saved, but the file mode could not be restored: {e}"
                )));
            }
        }
        None
    }
}

/// Opens `path` of an SFTP session in the OS default app.
#[tauri::command]
#[specta::specta]
pub async fn sftp_edit(
    app: AppHandle,
    state: State<'_, Arc<AppState>>,
    id: String,
    path: String,
    on_event: Channel<EditEvent>,
) -> Result<EditStarted> {
    state
        .inner()
        .sftp_edit(
            id,
            path,
            Arc::new(move |e| {
                let _ = on_event.send(e);
            }),
            |p| {
                app.opener()
                    .open_path(p.to_string_lossy(), None::<&str>)
                    .map_err(|e| AppError::new("Open", format!("could not open the file: {e}")))
            },
            POLL,
        )
        .await
}

/// Uploads what changed, then deletes the temp copy and stops the edit. If the upload fails the
/// edit keeps running and this answers `Unsaved`; `discard` skips the upload and drops the changes.
#[tauri::command]
#[specta::specta]
pub async fn sftp_edit_stop(
    state: State<'_, Arc<AppState>>,
    edit_id: String,
    discard: bool,
) -> Result<()> {
    state.inner().sftp_edit_stop(&edit_id, discard).await
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::commands::session::tests::{direct_host, live, AutoAnswer};
    use crate::state::{test_support::*, RouteTarget};

    type Seen = Arc<Mutex<Vec<EditEvent>>>;
    type Opened = Arc<Mutex<Vec<PathBuf>>>;
    const FAST: Duration = Duration::from_millis(50);

    /// Unlocked, with its edit folder in a second temp dir that goes with the test.
    async fn ready() -> (tempfile::TempDir, tempfile::TempDir, AppState) {
        let (d, mut s) = unlocked().await;
        let e = tempfile::tempdir().unwrap();
        s.paths.edit = e.path().join("edit");
        (d, e, s)
    }

    async fn session(s: &Arc<AppState>) -> String {
        let h = direct_host(s).await;
        session_on(s, h).await
    }

    async fn session_on(s: &Arc<AppState>, h: String) -> String {
        let a = Arc::new(AutoAnswer {
            pending: s.prompts.clone(),
            host_key_prompts: Default::default(),
        });
        s.sftp_open(a, RouteTarget::Host(h)).await.unwrap().id
    }

    /// A remote scratch folder with `f` (holding `body`) in it; returns (folder, file).
    async fn remote_file(s: &Arc<AppState>, id: &str, body: &[u8]) -> (String, String) {
        let o = s.open_sftp(id).unwrap();
        let dir = format!(
            "{}/edit-it-{}",
            o.sftp.home().await.unwrap(),
            EntityId::new()
        );
        s.sftp_mkdir(id, dir.clone()).await.unwrap();
        let tmp = tempfile::tempdir().unwrap();
        let l = tmp.path().join("f.txt");
        std::fs::write(&l, body).unwrap();
        let r = format!("{dir}/f.txt");
        transfer::upload(&o.sftp, &l, &r, CancellationToken::new(), |_, _| {})
            .await
            .unwrap();
        (dir, r)
    }

    async fn start(s: &Arc<AppState>, id: &str, path: &str) -> (Result<EditStarted>, Seen, Opened) {
        start_at(s, id, path, FAST).await
    }

    async fn start_at(
        s: &Arc<AppState>,
        id: &str,
        path: &str,
        poll: Duration,
    ) -> (Result<EditStarted>, Seen, Opened) {
        let (seen, opened): (Seen, Opened) = Default::default();
        let (sk, op) = (seen.clone(), opened.clone());
        let r = s
            .sftp_edit(
                id.into(),
                path.into(),
                Arc::new(move |e| guard(&sk).push(e)),
                move |p| {
                    guard(&op).push(p.to_path_buf());
                    Ok(())
                },
                poll,
            )
            .await;
        (r, seen, opened)
    }

    async fn remote_text(s: &Arc<AppState>, id: &str, path: &str) -> Vec<u8> {
        let o = s.open_sftp(id).unwrap();
        let tmp = tempfile::tempdir().unwrap();
        let l = tmp.path().join("got");
        transfer::download(&o.sftp, path, &l, CancellationToken::new(), |_, _| {})
            .await
            .unwrap();
        std::fs::read(l).unwrap()
    }

    async fn until(what: &str, f: impl Fn() -> bool) {
        let t = std::time::Instant::now();
        while !f() {
            assert!(t.elapsed() < Duration::from_secs(30), "timed out: {what}");
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    }

    fn count(seen: &Seen, f: impl Fn(&EditEvent) -> bool) -> usize {
        guard(seen).iter().filter(|e| f(e)).count()
    }
    fn uploaded(e: &EditEvent) -> bool {
        matches!(e, EditEvent::Uploaded { .. })
    }

    #[tokio::test]
    async fn edit_downloads_to_private_temp() {
        if !live() {
            return;
        }
        let (_d, _e, s) = ready().await;
        let s = Arc::new(s);
        let id = session(&s).await;
        let (_dir, f) = remote_file(&s, &id, b"hello").await;
        let (r, _seen, opened) = start(&s, &id, &f).await;
        r.unwrap();
        let p = guard(&opened).clone();
        assert_eq!(p.len(), 1, "the opener ran once");
        assert!(p[0].starts_with(&s.paths.edit) && p[0].ends_with("f.txt"));
        assert!(!p[0].starts_with(&s.paths.root));
        assert_eq!(std::fs::read(&p[0]).unwrap(), b"hello");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = |p: &Path| std::fs::metadata(p).unwrap().permissions().mode() & 0o777;
            assert_eq!(mode(&p[0]), 0o600);
            assert_eq!(mode(p[0].parent().unwrap()), 0o700);
            assert_eq!(mode(&s.paths.edit), 0o700);
        }
        s.stop_edits();
    }

    /// P52 (ui-a I1): closing the view's SFTP session (unmount on a focus move) does not end an
    /// edit: a later save still reaches the server.
    #[tokio::test]
    async fn edit_outlives_its_sftp_session() {
        if !live() {
            return;
        }
        let (_d, _e, s) = ready().await;
        let s = Arc::new(s);
        let h = direct_host(&s).await;
        let id = session_on(&s, h.clone()).await;
        let (_dir, f) = remote_file(&s, &id, b"one").await;
        let (r, seen, opened) = start(&s, &id, &f).await;
        r.unwrap();
        s.sftp_close(&id).unwrap();
        std::fs::write(&guard(&opened)[0], b"after close").unwrap();
        until("upload after close", || count(&seen, uploaded) == 1).await;
        let id2 = session_on(&s, h).await;
        assert_eq!(remote_text(&s, &id2, &f).await, b"after close");
        s.stop_edits();
    }

    #[tokio::test]
    async fn change_triggers_upload_once_per_change() {
        if !live() {
            return;
        }
        let (_d, _e, s) = ready().await;
        let s = Arc::new(s);
        let id = session(&s).await;
        let (_dir, f) = remote_file(&s, &id, b"one").await;
        // A poll far longer than the two writes: both land inside one interval.
        let (r, seen, opened) = start_at(&s, &id, &f, Duration::from_millis(400)).await;
        r.unwrap();
        let p = guard(&opened)[0].clone();
        // An editor's save in two writes is one change.
        std::fs::write(&p, b"").unwrap();
        tokio::time::sleep(Duration::from_millis(10)).await;
        std::fs::write(&p, b"second version").unwrap();
        until("first upload", || count(&seen, uploaded) == 1).await;
        tokio::time::sleep(FAST * 8).await;
        assert_eq!(
            count(&seen, uploaded),
            1,
            "an unchanged copy is not re-sent"
        );
        assert_eq!(remote_text(&s, &id, &f).await, b"second version");
        std::fs::write(&p, b"third").unwrap();
        until("second upload", || count(&seen, uploaded) == 2).await;
        assert_eq!(remote_text(&s, &id, &f).await, b"third");
        s.stop_edits();
    }

    #[tokio::test]
    async fn failed_upload_is_reported_and_retried_only_on_change() {
        if !live() {
            return;
        }
        let (_d, _e, s) = ready().await;
        let s = Arc::new(s);
        let id = session(&s).await;
        let (dir, f) = remote_file(&s, &id, b"one").await;
        let (r, seen, opened) = start(&s, &id, &f).await;
        r.unwrap();
        s.sftp_remove(&id, dir, true).await.unwrap();
        let p = guard(&opened)[0].clone();
        std::fs::write(&p, b"two").unwrap();
        let failed = |e: &EditEvent| matches!(e, EditEvent::UploadFailed(_));
        until("failure", || count(&seen, failed) >= 1).await;
        // A truncating write can show as two changes; once it settles there is no retry.
        tokio::time::sleep(FAST * 6).await;
        let n = count(&seen, failed);
        tokio::time::sleep(FAST * 8).await;
        assert_eq!(count(&seen, failed), n, "no retry without a change");
        s.stop_edits();
    }

    #[tokio::test]
    async fn stop_deletes_temp_copy() {
        if !live() {
            return;
        }
        let (_d, _e, s) = ready().await;
        let s = Arc::new(s);
        let id = session(&s).await;
        let (_dir, f) = remote_file(&s, &id, b"x").await;
        let (r, seen, opened) = start(&s, &id, &f).await;
        let edit = r.unwrap().id;
        let p = guard(&opened)[0].clone();
        s.sftp_edit_stop(&edit, false).await.unwrap();
        assert!(!p.parent().unwrap().exists(), "folder and copy are gone");
        until("Stopped", || guard(&seen).contains(&EditEvent::Stopped)).await;
        assert_eq!(
            s.sftp_edit_stop(&edit, false).await.unwrap_err().kind,
            "NotFound"
        );
        assert!(guard(&s.edits).is_empty());
    }

    /// P27: a save just before Stop is uploaded before the copy goes.
    #[tokio::test]
    async fn stop_uploads_a_last_save() {
        if !live() {
            return;
        }
        let (_d, _e, s) = ready().await;
        let s = Arc::new(s);
        let id = session(&s).await;
        let (_dir, f) = remote_file(&s, &id, b"one").await;
        // The poll will not fire in this test: only the final sync can upload.
        let (r, _, opened) = start_at(&s, &id, &f, Duration::from_secs(3600)).await;
        let edit = r.unwrap().id;
        let p = guard(&opened)[0].clone();
        std::fs::write(&p, b"saved just before stop").unwrap();
        s.sftp_edit_stop(&edit, false).await.unwrap();
        assert!(!p.exists());
        assert_eq!(remote_text(&s, &id, &f).await, b"saved just before stop");
    }

    /// P27: a failed upload keeps the copy; stopping asks, and only a discard deletes it.
    #[tokio::test]
    async fn stop_after_a_failed_upload_asks_before_deleting() {
        if !live() {
            return;
        }
        let (_d, _e, s) = ready().await;
        let s = Arc::new(s);
        let id = session(&s).await;
        let (dir, f) = remote_file(&s, &id, b"one").await;
        let (r, seen, opened) = start(&s, &id, &f).await;
        let edit = r.unwrap().id;
        let p = guard(&opened)[0].clone();
        s.sftp_remove(&id, dir, true).await.unwrap();
        std::fs::write(&p, b"unsaved").unwrap();
        let failed = |e: &EditEvent| matches!(e, EditEvent::UploadFailed(_));
        until("failure", || count(&seen, failed) >= 1).await;
        let e = s.sftp_edit_stop(&edit, false).await.unwrap_err();
        assert_eq!(e.kind, "Unsaved");
        assert_eq!(std::fs::read(&p).unwrap(), b"unsaved", "the copy is kept");
        s.sftp_edit_stop(&edit, true).await.unwrap();
        assert!(!p.exists());
    }

    /// P28: a change made on the server is never overwritten.
    #[tokio::test]
    async fn a_server_side_change_is_not_overwritten() {
        if !live() {
            return;
        }
        let (_d, _e, s) = ready().await;
        let s = Arc::new(s);
        let id = session(&s).await;
        let (_dir, f) = remote_file(&s, &id, b"one").await;
        let (r, seen, opened) = start(&s, &id, &f).await;
        r.unwrap();
        let p = guard(&opened)[0].clone();
        // Behind the edit's back: another size, so it differs whatever the clock says.
        let o = s.open_sftp(&id).unwrap();
        let tmp = tempfile::tempdir().unwrap();
        let l = tmp.path().join("f.txt");
        std::fs::write(&l, b"changed by someone else").unwrap();
        transfer::upload(&o.sftp, &l, &f, CancellationToken::new(), |_, _| {})
            .await
            .unwrap();
        std::fs::write(&p, b"my local save").unwrap();
        let changed = |e: &EditEvent| matches!(e, EditEvent::UploadFailed(m) if m.contains("Changed on the server"));
        until("refused", || count(&seen, changed) == 1).await;
        assert_eq!(remote_text(&s, &id, &f).await, b"changed by someone else");
        assert_eq!(
            std::fs::read(&p).unwrap(),
            b"my local save",
            "local copy kept"
        );
        s.stop_edits();
    }

    /// Editing through a link saves into the target and leaves the link a link.
    #[tokio::test]
    async fn editing_a_link_saves_into_its_target() {
        if !live() {
            return;
        }
        let (_d, _e, s) = ready().await;
        let s = Arc::new(s);
        let id = session(&s).await;
        let (dir, f) = remote_file(&s, &id, b"one").await;
        let o = s.open_sftp(&id).unwrap();
        let link = format!("{dir}/link.txt");
        // Constant names under our scratch folder.
        let cmd = format!("ln -s f.txt {}", hopkeel_core::shell::quote(&link));
        o.conn
            .exec_capture(&cmd, 1024, Duration::from_secs(30))
            .await
            .unwrap();
        let (r, seen, opened) = start(&s, &id, &link).await;
        let started = r.unwrap();
        assert!(started.target.ends_with("/f.txt"), "{}", started.target);
        let p = guard(&opened)[0].clone();
        std::fs::write(&p, b"through the link").unwrap();
        until("upload", || count(&seen, uploaded) == 1).await;
        let l = s.sftp_stat(&id, link).await.unwrap().unwrap();
        assert!(matches!(
            l.kind,
            super::super::sftp::EntryKindDto::Symlink { .. }
        ));
        assert_eq!(remote_text(&s, &id, &f).await, b"through the link");
        s.stop_edits();
    }

    /// Makes folder `name` under `root` with a file, and the owner record if given.
    fn folder(root: &Path, name: &str, owner: Option<String>) -> PathBuf {
        let d = root.join(name);
        std::fs::create_dir(&d).unwrap();
        std::fs::write(d.join("f"), b"x").unwrap();
        if let Some(o) = owner {
            std::fs::write(owner_file(&d), o).unwrap();
        }
        d
    }

    #[test]
    fn startup_sweep_removes_ownerless_folders_and_strays() {
        let root = tempfile::tempdir().unwrap();
        let none = folder(root.path(), "none", None);
        std::fs::write(root.path().join("stray.owner"), b"1").unwrap();
        sweep(root.path());
        assert!(!none.exists() && !root.path().join("stray.owner").exists());
        sweep(&root.path().join("absent"));
    }

    /// The Windows rule, tested on every platform: no record, or one over 24 h old, is dead.
    #[test]
    fn a_stale_or_missing_record_is_dead() {
        let h = |n: u64| Some(Duration::from_secs(n * 3600));
        assert!(stale_record(None));
        assert!(stale_record(h(25)));
        assert!(!stale_record(h(23)));
        assert!(!stale_record(Some(Duration::ZERO)));
        let ahead = SystemTime::now() + Duration::from_secs(3600);
        assert!(
            !stale_record(Some(record_age(ahead))),
            "future mtime is live"
        );
    }

    #[cfg(unix)]
    #[test]
    fn startup_sweep_spares_live_owners() {
        let root = tempfile::tempdir().unwrap();
        // A pid that is certainly gone: a child that has exited and been reaped.
        let mut child = std::process::Command::new("true").spawn().unwrap();
        let dead = child.id();
        child.wait().unwrap();
        let live = folder(root.path(), "live", Some(std::process::id().to_string()));
        let gone = folder(root.path(), "gone", Some(dead.to_string()));
        let junk = folder(root.path(), "junk", Some("not a pid".into()));
        // Pid 0 and below would probe process groups: never a live owner.
        let zero = folder(root.path(), "zero", Some("0".into()));
        let neg = folder(root.path(), "neg", Some("-1".into()));
        sweep(root.path());
        assert!(
            live.exists() && owner_file(&live).exists(),
            "our own copy is kept"
        );
        for d in [&gone, &junk, &zero, &neg] {
            assert!(!d.exists() && !owner_file(d).exists(), "{d:?}");
        }
    }

    #[cfg(unix)]
    #[test]
    fn pid_probe_tells_live_from_dead() {
        assert!(!pid_dead(std::process::id() as i32));
        let mut child = std::process::Command::new("true").spawn().unwrap();
        let dead = child.id() as i32;
        child.wait().unwrap();
        assert!(pid_dead(dead));
    }

    #[test]
    fn extensionless_names_are_sniffed() {
        let d = tempfile::tempdir().unwrap();
        let t = |body: &[u8]| {
            let f = d.path().join("x");
            std::fs::write(&f, body).unwrap();
            sniff_ok(&f)
        };
        assert!(t(b"FROM alpine\nRUN true\n"));
        assert!(t(b""));
        assert!(!t(b"<html><script>1</script>"));
        assert!(!t(b" \n\t<svg onload=x>"));
        assert!(!t(b"abc\0def"));
        assert!(!t(b"\xEF\xBB\xBF<html>"), "a BOM does not hide markup");
        assert!(t(b"\xEF\xBB\xBFplain"));
        assert!(
            !sniff_ok(&d.path().join("missing")),
            "unreadable fails closed"
        );
        assert!(has_extension("a.b") && !has_extension("Makefile") && !has_extension(".bashrc"));
    }

    /// P30: an extensionless file that looks like a browser document never reaches the opener.
    #[tokio::test]
    async fn extensionless_html_is_refused_and_plain_text_is_not() {
        if !live() {
            return;
        }
        let (_d, _e, s) = ready().await;
        let s = Arc::new(s);
        let id = session(&s).await;
        let (dir, f) = remote_file(&s, &id, b"<html><script>alert(1)</script>").await;
        let bad = format!("{dir}/page");
        s.sftp_rename(&id, f, bad.clone()).await.unwrap();
        let (r, _, opened) = start(&s, &id, &bad).await;
        let e = r.unwrap_err();
        assert_eq!(e.kind, "InvalidInput");
        assert!(e.message.contains("download it instead"), "{e:?}");
        assert!(guard(&opened).is_empty(), "never opened");
        assert!(
            std::fs::read_dir(&s.paths.edit).unwrap().next().is_none(),
            "no copy or owner file left"
        );
        let ok = format!("{dir}/Dockerfile");
        s.sftp_rename(&id, bad, ok.clone()).await.unwrap();
        let tmp = tempfile::tempdir().unwrap();
        let l = tmp.path().join("Dockerfile");
        std::fs::write(&l, b"FROM alpine\n").unwrap();
        let o = s.open_sftp(&id).unwrap();
        transfer::upload(&o.sftp, &l, &ok, CancellationToken::new(), |_, _| {})
            .await
            .unwrap();
        let (r, _, opened) = start(&s, &id, &ok).await;
        r.unwrap();
        assert_eq!(guard(&opened).len(), 1);
        s.stop_edits();
        s.sftp_remove(&id, dir, true).await.unwrap();
    }

    /// Lock ends every edit and deletes its copy, with or without a server.
    #[tokio::test]
    async fn lock_stops_edits() {
        let (_d, _e, s) = ready().await;
        let dir = make_dir(&s.paths.edit, &protected(&s.paths)).unwrap();
        std::fs::write(dir.join("f"), b"x").unwrap();
        let cancel = CancellationToken::new();
        guard(&s.edits).insert(
            EntityId::new().to_string(),
            EditRun {
                dir: dir.clone(),
                cancel: cancel.clone(),
                flush: mpsc::channel(1).0,
            },
        );
        s.lock().await.unwrap();
        assert!(!dir.exists());
        assert!(cancel.is_cancelled());
        assert!(guard(&s.edits).is_empty());
    }

    /// Lock stops a running poll: a change made afterwards is never uploaded.
    #[tokio::test]
    async fn lock_stops_a_running_edit() {
        if !live() {
            return;
        }
        let (_d, _e, s) = ready().await;
        let s = Arc::new(s);
        let h = direct_host(&s).await;
        let id = session_on(&s, h.clone()).await;
        let (_dir, f) = remote_file(&s, &id, b"one").await;
        let (r, seen, opened) = start(&s, &id, &f).await;
        r.unwrap();
        let p = guard(&opened)[0].clone();
        s.lock().await.unwrap();
        until("Stopped", || guard(&seen).contains(&EditEvent::Stopped)).await;
        assert!(!p.parent().unwrap().exists());
        // The copy is gone; recreate it where the poll looked, as an editor still holding it would.
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(&p, b"after lock").unwrap();
        tokio::time::sleep(FAST * 10).await;
        assert_eq!(count(&seen, uploaded), 0, "no upload after lock");
        s.unlock("correct horse battery".into()).unwrap();
        let id = session_on(&s, h).await;
        assert_eq!(remote_text(&s, &id, &f).await, b"one");
    }

    #[tokio::test]
    async fn edit_refused_over_50_mib() {
        if !live() {
            return;
        }
        let (_d, _e, s) = ready().await;
        let s = Arc::new(s);
        let id = session(&s).await;
        let (dir, f) = remote_file(&s, &id, b"x").await;
        let o = s.open_sftp(&id).unwrap();
        // A sparse 51 MiB file: constant name under our scratch folder.
        let cmd = format!("truncate -s 51M {}", hopkeel_core::shell::quote(&f));
        o.conn
            .exec_capture(&cmd, 1024, Duration::from_secs(30))
            .await
            .unwrap();
        let (r, _, opened) = start(&s, &id, &f).await;
        let e = r.unwrap_err();
        assert_eq!(e.kind, "InvalidInput");
        assert!(e.message.contains("50 MiB"), "{e:?}");
        assert!(guard(&opened).is_empty(), "never opened");
        assert!(
            !s.paths.edit.exists() || std::fs::read_dir(&s.paths.edit).unwrap().next().is_none(),
            "no copy left"
        );
        s.sftp_remove(&id, dir, true).await.unwrap();
    }

    #[test]
    fn only_plain_text_types_are_editable() {
        for n in [
            "nginx.conf",
            "Dockerfile",
            ".bashrc",
            ".env",
            "Makefile",
            "app.yaml",
            "A.JSON",
        ] {
            assert!(editable(n, true) && editable(n, false), "{n}");
        }
        assert!(editable("deploy.sh", true) && editable("run.py", true));
        assert!(!editable("run.py", false) && !editable("deploy.sh", false));
        assert!(editable("init.lua", true) && !editable("init.lua", false));
        for n in [
            ".gitignore",
            ".zshrc",
            ".tmux.conf",
            ".editorconfig",
            ".bash_profile",
        ] {
            assert!(editable(n, true) && editable(n, false), "{n}");
        }
        for n in [
            "evil.exe::$DATA",
            "x.xml",
            "x.js",
            "x.html",
            "x.svg",
            "x.chm",
            "x.iso",
            "x.settingcontent-ms",
            "x.desktop",
            "x.exe",
            "x.conf.exe",
            "x.exe.",
            "x.EXE ",
            "x.tar.desktop",
            "x.exe . .",
            "",
            // Dot-only names: launchers take the text after the dot as the extension (C1).
            ".bat",
            ".cmd",
            ".js",
            ".vbs",
            ".hta",
            ".url",
            ".desktop",
            ".exe",
            ".bat.",
            ".js ",
        ] {
            assert!(!editable(n, true) && !editable(n, false), "{n:?}");
        }
    }

    #[test]
    fn windows_copies_of_dotless_names_get_txt() {
        assert_eq!(local_name("Makefile", true), "Makefile.txt");
        assert_eq!(local_name(".bashrc", true), ".bashrc.txt");
        assert_eq!(local_name("a.conf", true), "a.conf");
        assert_eq!(local_name("Makefile", false), "Makefile");
    }

    #[tokio::test]
    async fn refused_type_never_reaches_the_opener_and_copy_has_no_exec_bit() {
        if !live() {
            return;
        }
        let (_d, _e, s) = ready().await;
        let s = Arc::new(s);
        let id = session(&s).await;
        let (dir, f) = remote_file(&s, &id, b"#!/bin/sh").await;
        let bad = format!("{dir}/evil.Desktop");
        s.sftp_rename(&id, f.clone(), bad.clone()).await.unwrap();
        let (r, _, opened) = start(&s, &id, &bad).await;
        let e = r.unwrap_err();
        assert_eq!(e.kind, "InvalidInput");
        assert!(e.message.contains("download it instead"), "{e:?}");
        assert!(guard(&opened).is_empty());
        // An executable remote file's mode is not copied.
        let ok = format!("{dir}/deploy.sh");
        s.sftp_rename(&id, bad, ok.clone()).await.unwrap();
        s.sftp_chmod(&id, ok.clone(), 0o755).await.unwrap();
        #[cfg_attr(
            not(unix),
            expect(unused_variables, reason = "only unix checks the copy's mode")
        )]
        let (r, _, opened) = start(&s, &id, &ok).await;
        r.unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let m = std::fs::metadata(&guard(&opened)[0])
                .unwrap()
                .permissions()
                .mode();
            assert_eq!(m & 0o777, 0o600);
        }
        s.stop_edits();
        s.sftp_remove(&id, dir, true).await.unwrap();
    }

    #[tokio::test]
    async fn edit_validates_its_arguments() {
        let (_d, _e, s) = ready().await;
        let s = Arc::new(s);
        let unknown = EntityId::new().to_string();
        for bad in [String::new(), "a\0b".into()] {
            assert_eq!(
                start(&s, &unknown, &bad).await.0.unwrap_err().kind,
                "InvalidInput"
            );
        }
        assert_eq!(
            start(&s, &unknown, "/f").await.0.unwrap_err().kind,
            "NotFound"
        );
        assert_eq!(
            s.sftp_edit_stop("nope", false).await.unwrap_err().kind,
            "InvalidInput"
        );
    }
}
