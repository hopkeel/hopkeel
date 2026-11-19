//! Edit a remote file in the default local app: the file is downloaded to a private temp copy,
//! opened, uploaded again whenever it changes, and deleted when the edit stops (ruling 11).
//! The copy is plaintext: its contents are never logged.
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime};

use hopline_core::model::EntityId;
use hopline_core::sftp::transfer::{self, CancellationToken};
use hopline_core::sftp::{base_name, EntryKind};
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
    "xml",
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
    "lua",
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
const EDITABLE_UNIX: &[&str] = &["sh", "bash", "zsh", "fish", "ksh", "py", "rb", "pl", "php"];

/// Whether `name` may be opened for editing: a listed extension, or none (`Makefile`, `.bashrc`).
/// Trailing dots and spaces are dropped first, as Windows ignores them.
fn editable(name: &str, unix: bool) -> bool {
    let name = name.trim_end_matches(['.', ' ']);
    let Some(ext) = Path::new(name).extension().and_then(|e| e.to_str()) else {
        // No dot, or only a leading one: nothing for a handler to key on.
        return !name.is_empty();
    };
    let is = |l: &[&str]| l.iter().any(|x| x.eq_ignore_ascii_case(ext));
    is(EDITABLE) || (unix && is(EDITABLE_UNIX))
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
    Stopped,
}

/// One running edit.
pub struct EditRun {
    /// The SFTP session it uploads over.
    pub(crate) sftp_id: String,
    /// The private folder holding the temp copy.
    pub(crate) dir: PathBuf,
    pub(crate) cancel: CancellationToken,
}

pub type Edits = Mutex<HashMap<String, EditRun>>;

/// What a poll compares: a change shows in either.
type Sig = (Option<SystemTime>, u64);

async fn sig(p: &Path) -> std::io::Result<Sig> {
    let m = tokio::fs::metadata(p).await?;
    Ok((m.modified().ok(), m.len()))
}

/// A fresh 0700 folder in the edit root (itself 0700), which is never inside Hopline's data.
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
    Ok(dir)
}

impl AppState {
    /// Downloads `path` to a private copy, opens it with `open`, and uploads each change
    /// (checked every `poll`) until stopped. Returns the edit id.
    pub async fn sftp_edit(
        self: &Arc<Self>,
        id: String,
        path: String,
        sink: Sink<EditEvent>,
        open: impl FnOnce(&Path) -> Result<()>,
        poll: Duration,
    ) -> Result<String> {
        check_remote(&path)?;
        let o = self.open_sftp(&id)?;
        let name = transfer::safe_name(base_name(&path))
            .map_err(|_| AppError::invalid(format!("{path:?} does not name a file")))?
            .to_owned();
        if !editable(&name, cfg!(unix)) {
            return Err(AppError::invalid(
                "This file type can't be opened for editing; download it instead",
            ));
        }
        let a = o
            .guarded(o.sftp.stat_followed(&path))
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
        let file = dir.join(&name);
        let cancel = o.stop.child_token();
        let run = async {
            transfer::download(&o.sftp, &path, &file, cancel.clone(), |_, _| {}).await?;
            let f = file.clone();
            blocking(self, move |_| {
                #[cfg(unix)]
                std::fs::set_permissions(&f, std::os::unix::fs::PermissionsExt::from_mode(0o600))
                    .map_err(|e| AppError::new("Io", e.to_string()))?;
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
                        sftp_id: id,
                        dir: dir.clone(),
                        cancel: cancel.clone(),
                    },
                );
            }
            open(&file)?;
            tokio::spawn(watch(
                o,
                path,
                a.mode,
                file.clone(),
                cancel,
                sink,
                poll,
                first,
            ));
            Ok(edit_id)
        };
        let r: Result<String> = run.await;
        if r.is_err() {
            // Nothing owns the folder yet, or the open failed: it goes now.
            let _ = std::fs::remove_dir_all(&dir);
            guard(&self.edits).retain(|_, e| e.dir != dir);
        }
        r
    }

    /// Stops one edit and deletes its copy.
    pub fn sftp_edit_stop(&self, edit_id: &str) -> Result<()> {
        parse_id(edit_id)?;
        let run = guard(&self.edits)
            .remove(edit_id)
            .ok_or_else(|| AppError::not_found("edit"))?;
        end(run);
        Ok(())
    }

    /// Stops every edit over SFTP session `sftp_id`, or all of them (lock, app exit).
    pub(crate) fn stop_edits(&self, sftp_id: Option<&str>) {
        let runs: Vec<EditRun> = {
            let mut m = guard(&self.edits);
            let keys: Vec<String> = m
                .iter()
                .filter(|(_, r)| sftp_id.is_none_or(|s| r.sftp_id == s))
                .map(|(k, _)| k.clone())
                .collect();
            keys.iter().filter_map(|k| m.remove(k)).collect()
        };
        runs.into_iter().for_each(end);
    }
}

fn end(run: EditRun) {
    run.cancel.cancel();
    let _ = std::fs::remove_dir_all(&run.dir);
}

/// Polls the copy; a change that holds still for one poll (an editor's save in two writes counts
/// once) is uploaded, through the core's `.part` + rename, so a half-written file never replaces
/// the remote one.
#[allow(clippy::too_many_arguments)]
async fn watch(
    o: super::sftp::OpenSftp,
    remote: String,
    mode: u32,
    file: PathBuf,
    cancel: CancellationToken,
    sink: Sink<EditEvent>,
    poll: Duration,
    first: Sig,
) {
    let (mut sent, mut seen) = (first, first);
    let mut tick = tokio::time::interval(poll);
    tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    loop {
        tokio::select! {
            _ = tick.tick() => {}
            _ = cancel.cancelled() => break,
        }
        // An editor may swap the file for a moment: gone is not a change.
        let Ok(cur) = sig(&file).await else { continue };
        let still = cur == seen;
        seen = cur;
        if !still || cur == sent {
            continue;
        }
        // A failure is not retried until the file changes again.
        sent = cur;
        match transfer::upload(&o.sftp, &file, &remote, cancel.clone(), |_, _| {}).await {
            Ok(_) => {
                // The upload makes a new file: put back the mode the server's copy had.
                let _ = o.sftp.chmod(&remote, mode & 0o7777).await;
                let at = SystemTime::now()
                    .duration_since(SystemTime::UNIX_EPOCH)
                    .map_or(0, |d| d.as_secs() as i64);
                sink(EditEvent::Uploaded { at });
            }
            Err(_) if cancel.is_cancelled() => {
                let _ = o.sftp.remove(&transfer::part_name(&remote), false).await;
                break;
            }
            Err(e) => {
                // A stale `.part` of other content must not be adopted by the next upload.
                let _ = o.sftp.remove(&transfer::part_name(&remote), false).await;
                sink(EditEvent::UploadFailed(e.to_string()));
            }
        }
    }
    sink(EditEvent::Stopped);
}

/// Opens `path` of an SFTP session in the OS default app; returns the edit id.
#[tauri::command]
#[specta::specta]
pub async fn sftp_edit(
    app: AppHandle,
    state: State<'_, Arc<AppState>>,
    id: String,
    path: String,
    on_event: Channel<EditEvent>,
) -> Result<String> {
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

/// Stops the edit and deletes its temp copy.
#[tauri::command]
#[specta::specta]
pub async fn sftp_edit_stop(state: State<'_, Arc<AppState>>, edit_id: String) -> Result<()> {
    blocking(state.inner(), move |s| s.sftp_edit_stop(&edit_id)).await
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

    async fn start(s: &Arc<AppState>, id: &str, path: &str) -> (Result<String>, Seen, Opened) {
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
                FAST,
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
        s.stop_edits(None);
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
        let (r, seen, opened) = start(&s, &id, &f).await;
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
        s.stop_edits(None);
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
        until("failure", || count(&seen, failed) == 1).await;
        tokio::time::sleep(FAST * 8).await;
        assert_eq!(count(&seen, failed), 1, "no retry without a change");
        s.stop_edits(None);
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
        let edit = r.unwrap();
        let p = guard(&opened)[0].clone();
        s.sftp_edit_stop(&edit).unwrap();
        assert!(!p.parent().unwrap().exists(), "folder and copy are gone");
        until("Stopped", || guard(&seen).contains(&EditEvent::Stopped)).await;
        assert_eq!(s.sftp_edit_stop(&edit).unwrap_err().kind, "NotFound");
        // Closing the view's session ends its edits too.
        let (r, _, opened) = start(&s, &id, &f).await;
        r.unwrap();
        s.stop_edits(Some(&id));
        assert!(!guard(&opened)[0].exists());
        assert!(guard(&s.edits).is_empty());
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
                sftp_id: "s".into(),
                dir: dir.clone(),
                cancel: cancel.clone(),
            },
        );
        s.lock().await.unwrap();
        assert!(!dir.exists());
        assert!(cancel.is_cancelled());
        assert!(guard(&s.edits).is_empty());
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
        let cmd = format!("truncate -s 51M {}", hopline_core::shell::quote(&f));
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
        for n in [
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
        ] {
            assert!(!editable(n, true) && !editable(n, false), "{n:?}");
        }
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
        s.stop_edits(None);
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
        assert_eq!(s.sftp_edit_stop("nope").unwrap_err().kind, "InvalidInput");
    }
}
