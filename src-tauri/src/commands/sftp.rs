//! SFTP sessions over a route (an open tab or a host dialled headless), their file operations,
//! and the transfers they start (`crate::transfers`). Remote paths go to the SFTP protocol as
//! they are, never through a shell.
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use hopline_core::model::EntityId;
use hopline_core::sftp::{transfer, EntryKind, RemoteEntry, Sftp};
use serde::Serialize;
use specta::Type;
use tauri::ipc::Channel;
use tauri::{AppHandle, State};
use tokio::sync::Semaphore;

use super::session::{AppEmitter, Sink};
use crate::error::{AppError, Result};
use crate::state::{blocking, guard, AppState, Emitter, Paths, RouteTarget};
use crate::transfers::{Batch, ConflictChoice, Job, TransferDir, TransferEvent};

const PATH_MAX: usize = 4096;
/// Transfers at once per SFTP session (ruling 10).
const SLOTS: usize = 2;

/// An open SFTP session and its transfer slots.
#[derive(Clone)]
pub struct OpenSftp {
    sftp: Arc<Sftp>,
    slots: Arc<Semaphore>,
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

fn check_remote(p: &str) -> Result<()> {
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

/// Hopline's own data (vault, key store, recent list), symlinks resolved where they exist.
fn protected(p: &Paths) -> Arc<[PathBuf]> {
    [&p.vault, &p.keys, &p.recent]
        .into_iter()
        .map(|d| std::fs::canonicalize(d).unwrap_or_else(|_| d.clone()))
        .collect()
}

/// Trust boundary (ruling 10): `p` (canonical) is neither inside Hopline's data nor a folder
/// holding it, so a compromised webview cannot move the key store or vault.
pub(crate) fn outside(protected: &[PathBuf], p: &Path) -> Result<()> {
    if protected
        .iter()
        .any(|d| p.starts_with(d) || d.starts_with(p))
    {
        return Err(AppError::invalid(format!(
            "{} holds Hopline's own data and is never transferred",
            p.display()
        )));
    }
    Ok(())
}

fn absolute(s: &str) -> Result<PathBuf> {
    let p = PathBuf::from(s);
    if !p.is_absolute() {
        return Err(AppError::invalid(format!("{s:?} is not an absolute path")));
    }
    Ok(p)
}

/// An upload source: absolute, existing, not a symlink, outside Hopline's data. Returns it
/// canonical, which is what gets opened.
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

/// A download folder: absolute, an existing folder; each target in it outside Hopline's data.
fn download_dir(protected: &[PathBuf], s: &str, remote: &[String]) -> Result<PathBuf> {
    let c = std::fs::canonicalize(absolute(s)?)
        .map_err(|_| AppError::invalid(format!("{s:?} does not exist")))?;
    if !c.is_dir() {
        return Err(AppError::invalid(format!("{s:?} is not a folder")));
    }
    for r in remote {
        let name = transfer::safe_name(hopline_core::sftp::base_name(r))
            .map_err(|_| AppError::invalid(format!("{r:?} does not name a file or folder")))?;
        outside(protected, &c.join(name))?;
    }
    distinct(remote.iter().map(|r| hopline_core::sftp::base_name(r)))?;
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

impl AppState {
    /// Lock drains the sessions, so a found one is never from before a lock.
    fn open_sftp(&self, id: &str) -> Result<OpenSftp> {
        guard(&self.sftp)
            .get(id)
            .cloned()
            .ok_or_else(|| AppError::not_found("SFTP session"))
    }

    fn sftp(&self, id: &str) -> Result<Arc<Sftp>> {
        Ok(self.open_sftp(id)?.sftp)
    }

    pub async fn sftp_open(
        self: &Arc<Self>,
        emitter: Arc<dyn Emitter>,
        route: RouteTarget,
    ) -> Result<SftpOpened> {
        let routed = self.route(emitter, route).await?;
        let sftp = routed.conn.open_sftp().await?;
        let home = sftp.home().await?;
        let id = EntityId::new().to_string();
        let mut m = guard(&self.sftp);
        // Under the sessions lock: a lock racing this dial either sees this session or this sees the lock.
        if guard(&self.inner).is_none() {
            return Err(AppError::locked());
        }
        m.insert(
            id.clone(),
            OpenSftp {
                sftp: Arc::new(sftp),
                slots: Arc::new(Semaphore::new(SLOTS)),
            },
        );
        Ok(SftpOpened {
            id,
            home,
            warning: routed.warning,
        })
    }

    /// Forgets the session; transfers it started keep it until they end.
    pub fn sftp_close(&self, id: &str) -> Result<()> {
        guard(&self.sftp)
            .remove(id)
            .map(|_| ())
            .ok_or_else(|| AppError::not_found("SFTP session"))
    }

    pub async fn sftp_list(&self, id: &str, path: String) -> Result<Vec<RemoteEntryDto>> {
        check_remote(&path)?;
        let s = self.sftp(id)?;
        Ok(s.list(&path).await?.into_iter().map(Into::into).collect())
    }

    pub async fn sftp_stat(&self, id: &str, path: String) -> Result<Option<RemoteEntryDto>> {
        check_remote(&path)?;
        Ok(self.sftp(id)?.stat(&path).await?.map(Into::into))
    }

    pub async fn sftp_mkdir(&self, id: &str, path: String) -> Result<()> {
        check_remote(&path)?;
        Ok(self.sftp(id)?.mkdir(&path).await?)
    }

    pub async fn sftp_rename(&self, id: &str, from: String, to: String) -> Result<()> {
        check_remote(&from)?;
        check_remote(&to)?;
        Ok(self.sftp(id)?.rename(&from, &to).await?)
    }

    pub async fn sftp_remove(&self, id: &str, path: String, recursive: bool) -> Result<()> {
        check_remote(&path)?;
        Ok(self.sftp(id)?.remove(&path, recursive).await?)
    }

    pub async fn sftp_chmod(&self, id: &str, path: String, mode: u32) -> Result<()> {
        check_remote(&path)?;
        check_mode(mode)?;
        Ok(self.sftp(id)?.chmod(&path, mode).await?)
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
                    open.sftp.clone(),
                    open.slots.clone(),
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
                    open.sftp.clone(),
                    open.slots.clone(),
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
    state.transfers.pause(&id)
}

#[tauri::command]
#[specta::specta]
pub async fn transfer_resume(state: State<'_, Arc<AppState>>, id: String) -> Result<()> {
    state.transfers.resume(&id).await
}

#[tauri::command]
#[specta::specta]
pub async fn transfer_cancel(state: State<'_, Arc<AppState>>, id: String) -> Result<()> {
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
    state.transfers.resolve(&id, choice, apply_to_all)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::commands::session::tests::{direct_host, live, until, AutoAnswer};
    use crate::state::test_support::*;
    use crate::transfers::TransferState;
    use std::sync::atomic::{AtomicBool, Ordering};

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

    async fn upload_err(s: &Arc<AppState>, p: &Path) -> AppError {
        let (_, sink) = recorder();
        s.sftp_upload(
            "nope".into(),
            vec![p.display().to_string()],
            "/tmp".into(),
            sink,
        )
        .await
        .unwrap_err()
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
        let mut refused = vec![
            key_file.clone(),
            s.paths.keys.clone(),
            s.paths.vault.clone(),
            // A folder holding Hopline's data.
            d.path().to_path_buf(),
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
            assert!(e.message.contains("Hopline's own data"), "{p:?}: {e:?}");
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
    async fn paths_and_modes_are_validated() {
        let (d, s) = unlocked().await;
        let s = Arc::new(s);
        for bad in [String::new(), "a\0b".into(), "x".repeat(4097)] {
            assert_eq!(
                s.sftp_list("nope", bad).await.unwrap_err().kind,
                "InvalidInput"
            );
        }
        assert_eq!(
            s.sftp_list("nope", "/ok".into()).await.unwrap_err().kind,
            "NotFound"
        );
        assert_eq!(
            s.sftp_chmod("nope", "/f".into(), 0o10000)
                .await
                .unwrap_err()
                .kind,
            "InvalidInput"
        );
        assert_eq!(
            s.sftp_chmod("nope", "/f".into(), 0o7777)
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
        let down = |dir: PathBuf, remote: String| {
            let s = s.clone();
            async move {
                let (_, sink) = recorder();
                s.sftp_download("nope".into(), vec![remote], dir.display().to_string(), sink)
                    .await
                    .unwrap_err()
                    .kind
            }
        };
        // Into the key store, or a remote folder named like Hopline's data dir next to it.
        assert_eq!(
            down(s.paths.keys.clone(), "/etc/hosts".into()).await,
            "InvalidInput"
        );
        let root = d.path().file_name().unwrap().to_str().unwrap().to_owned();
        assert_eq!(
            down(d.path().parent().unwrap().into(), format!("/srv/{root}")).await,
            "InvalidInput"
        );
        // `..` would make the vault folder's parent (Hopline's data dir) the target.
        assert_eq!(
            down(s.paths.vault.parent().unwrap().into(), "/x/..".into()).await,
            "InvalidInput"
        );
        let elsewhere = tempfile::tempdir().unwrap();
        for bad in ["/", "/x/.", "/x/.."] {
            assert_eq!(
                down(elsewhere.path().into(), bad.into()).await,
                "InvalidInput",
                "{bad}"
            );
        }
        assert_eq!(
            down(elsewhere.path().into(), "/etc/hosts".into()).await,
            "NotFound"
        );
        // One name twice in one call would race for one target.
        let (_, sink) = recorder();
        let e = s
            .sftp_download(
                "nope".into(),
                vec!["/a/f".into(), "/b/f".into()],
                elsewhere.path().display().to_string(),
                sink.clone(),
            )
            .await
            .unwrap_err();
        assert_eq!(e.kind, "InvalidInput");
        let f = elsewhere.path().join("f");
        std::fs::write(&f, b"x").unwrap();
        let e = s
            .sftp_upload(
                "nope".into(),
                vec![f.display().to_string(), f.display().to_string()],
                "/tmp".into(),
                sink,
            )
            .await
            .unwrap_err();
        assert_eq!(e.kind, "InvalidInput");
    }

    // ---- live, against the `direct` fixture ----

    /// An SFTP session on `direct` (host `h`) and its login directory.
    async fn session(s: &Arc<AppState>, h: &str) -> SftpOpened {
        let auto = Arc::new(AutoAnswer {
            pending: s.prompts.clone(),
            host_key_prompts: Default::default(),
        });
        s.sftp_open(auto, RouteTarget::Host(h.into()))
            .await
            .unwrap()
    }

    /// Adds the `direct` host; returns a session on it and a fresh scratch folder in its home.
    async fn open(s: &Arc<AppState>) -> (String, String) {
        let h = direct_host(s).await;
        let o = session(s, &h).await;
        let dir = format!("{}/app-it-{}", o.home, EntityId::new());
        s.sftp_mkdir(&o.id, dir.clone()).await.unwrap();
        (o.id, dir)
    }

    fn random(n: usize) -> Vec<u8> {
        let mut x: u64 = 0x9E37_79B9_7F4A_7C15;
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

    async fn ends(seen: &Seen, id: &str, want: TransferState) {
        until(&format!("{want:?}"), || {
            last(seen, id).as_ref() == Some(&want)
        })
        .await;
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
        ends(&seen, &t[0], TransferState::Done).await;
        std::fs::write(&f, b"two!").unwrap();
        let t = up(&s, &id, &[&f], &dir, &sink).await;
        until("conflict", || {
            matches!(last(&seen, &t[0]), Some(TransferState::Conflict { .. }))
        })
        .await;
        assert_eq!(
            last(&seen, &t[0]),
            Some(TransferState::Conflict {
                name: "f.txt".into(),
                existing_size: 3,
                existing_mtime: last(&seen, &t[0]).and_then(|s| match s {
                    TransferState::Conflict { existing_mtime, .. } => existing_mtime,
                    _ => None,
                }),
            })
        );
        s.transfers
            .resolve(&t[0], ConflictChoice::KeepBoth, false)
            .unwrap();
        ends(&seen, &t[0], TransferState::Done).await;
        let sizes: Vec<(String, u64)> = s
            .sftp_list(&id, dir.clone())
            .await
            .unwrap()
            .into_iter()
            .map(|e| (e.name, e.size))
            .collect();
        assert_eq!(sizes, [("f (1).txt".into(), 4), ("f.txt".into(), 3)]);
        // Replace, applied to all: both conflicts of one batch are answered by one choice.
        let g = local.path().join("f (1).txt");
        std::fs::write(&g, b"three").unwrap();
        std::fs::write(&f, b"three").unwrap();
        let t = up(&s, &id, &[&f, &g], &dir, &sink).await;
        until("a conflict", || {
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
            ends(&seen, t, TransferState::Done).await;
        }
        let sizes: Vec<u64> = s
            .sftp_list(&id, dir.clone())
            .await
            .unwrap()
            .into_iter()
            .map(|e| e.size)
            .collect();
        assert_eq!(sizes, [5, 5]);
        s.sftp_remove(&id, dir, true).await.unwrap();
    }

    /// A sink that pauses (or locks) its transfer once it has moved some bytes. It holds the
    /// first progress event 150 ms so the next one is past the 100 ms throttle and carries bytes.
    #[derive(Clone, Copy)]
    enum Act {
        Pause,
        Cancel,
        Lock,
    }

    fn stopper(s: &Arc<AppState>, seen: &Seen, act: Act) -> Sink<TransferEvent> {
        let (s, seen, once) = (s.clone(), seen.clone(), Arc::new(AtomicBool::new(false)));
        Arc::new(move |e: TransferEvent| {
            if let TransferState::Running { done, .. } = e.state {
                if done == 0 && !once.load(Ordering::SeqCst) {
                    std::thread::sleep(std::time::Duration::from_millis(150));
                } else if done > 0 && !once.swap(true, Ordering::SeqCst) {
                    let s = s.clone();
                    match act {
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
        std::fs::write(&f, random(BIG)).unwrap();
        let target = format!("{dir}/big.bin");
        let part = format!("{target}.part");
        let seen: Seen = Arc::default();
        let t = up(&s, &id, &[&f], &dir, &stopper(&s, &seen, Act::Pause)).await;
        ends(&seen, &t[0], TransferState::Paused).await;
        let kept = s.sftp_stat(&id, part.clone()).await.unwrap().unwrap().size;
        assert!(kept > 0 && kept < BIG as u64, "{kept}");
        assert!(s.sftp_stat(&id, target.clone()).await.unwrap().is_none());
        s.transfers.resume(&t[0]).await.unwrap();
        ends(&seen, &t[0], TransferState::Done).await;
        let runs: Vec<u64> = guard(&seen)
            .iter()
            .filter_map(|e| match e.state {
                TransferState::Running { done, .. } => Some(done),
                _ => None,
            })
            .collect();
        assert!(runs.contains(&kept), "resumed from the .part: {runs:?}");
        assert_eq!(
            s.sftp_stat(&id, target).await.unwrap().unwrap().size,
            BIG as u64
        );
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
        std::fs::write(&f, random(BIG)).unwrap();
        let (seen, sink) = recorder();
        let t = up(&s, &id, &[&f], &format!("{dir}/missing"), &sink).await;
        until("failed", || {
            matches!(last(&seen, &t[0]), Some(TransferState::Failed(_)))
        })
        .await;
        assert!(!crate::transfers::is_empty(&s.transfers));
        s.transfers.cancel(&t[0]).await.unwrap();
        ends(&seen, &t[0], TransferState::Cancelled).await;
        assert!(crate::transfers::is_empty(&s.transfers));
        let seen: Seen = Arc::default();
        let t = up(&s, &id, &[&f], &dir, &stopper(&s, &seen, Act::Cancel)).await;
        ends(&seen, &t[0], TransferState::Cancelled).await;
        assert!(s
            .sftp_stat(&id, format!("{dir}/big.bin.part"))
            .await
            .unwrap()
            .is_none());
        assert!(s
            .sftp_stat(&id, format!("{dir}/big.bin"))
            .await
            .unwrap()
            .is_none());
        s.sftp_remove(&id, dir, true).await.unwrap();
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
        let (id, dir) = (o.id, format!("{}/app-it-{}", o.home, EntityId::new()));
        s.sftp_mkdir(&id, dir.clone()).await.unwrap();
        let local = tempfile::tempdir().unwrap();
        let f = local.path().join("big.bin");
        std::fs::write(&f, random(BIG)).unwrap();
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
}
