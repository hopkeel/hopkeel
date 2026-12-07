//! Daily backups (owner SS-R3, plan 0.2 T3): one at each day's first unlock, Back up now, and restore from
//! Settings › Backups (locks first) or the lock screen. The copies live in the data folder (`hopkeel_core::backup`).
use std::sync::Arc;

use hopkeel_core::{backup, CoreError};
use serde::Serialize;
use specta::Type;
use tauri::State;

use crate::commands::totp::unix_now;
use crate::commands::vault::AppStatus;
use crate::error::{AppError, Result};
use crate::state::{blocking, guard, AppState};

/// Said when a backup can't be written.
const BACKUP_FAILED: &str =
    "Hopkeel couldn't make a backup: it couldn't write to its data folder. Check there is free space, then try again.";
/// Said when the backup can't be copied out for a restore (a full disk, say).
const STAGE_FAILED: &str =
    "Hopkeel couldn't restore: it couldn't write beside its data folder. Nothing was changed. \
Check there is free space, then try again.";
/// How long Back up now waits for running sync rounds to end.
const SYNC_WAIT: std::time::Duration = std::time::Duration::from_secs(30);
/// Said when a restore can't swap the folders; everything is put back as it was.
const RESTORE_FAILED: &str = "Hopkeel couldn't restore: its data folder is in use. Nothing was changed. \
Close anything that has a file from it open (another Hopkeel window, a backup or sync tool), then try again.";
const SYNC_BUSY: &str =
    "Hopkeel couldn't do that: a sync is still finishing. Try again in a moment.";

/// One backup.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Type)]
pub struct BackupDto {
    /// When it was made, unix seconds; also what names it. TS `number`.
    #[specta(type = u32)]
    pub at: u64,
}

/// The page's offset from UTC in minutes, east positive, as the last unlock gave it (the webview knows the time zone;
/// a Rust time-zone crate would be a new dependency for one number). 0 until then.
static UTC_OFFSET_MIN: std::sync::atomic::AtomicI32 = std::sync::atomic::AtomicI32::new(0);

/// Kept for the day's backup; refuses an offset no time zone has.
pub(crate) fn set_utc_offset(minutes: i32) -> Result<()> {
    if !(-14 * 60..=14 * 60).contains(&minutes) {
        return Err(AppError::invalid("not a time zone offset"));
    }
    UTC_OFFSET_MIN.store(minutes, std::sync::atomic::Ordering::Relaxed);
    Ok(())
}

/// The first second of the local day holding `now`, unix seconds. shortcut: the offset is the one at unlock, so a
/// day that starts or ends a daylight-saving change is an hour off at most.
fn day_start(now: u64, offset_min: i32) -> u64 {
    const DAY: i64 = 24 * 60 * 60;
    let off = i64::from(offset_min) * 60;
    let local = i64::try_from(now).unwrap_or(i64::MAX) + off;
    u64::try_from(local.div_euclid(DAY) * DAY - off).unwrap_or(0)
}

/// Set while the day's backup runs inside an unlock, so the page can say why the unlock takes a while.
static BACKING_UP: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

impl AppState {
    /// The day's backup, at unlock before anything is opened. Never fails the unlock: a failure is logged (kind
    /// only) and tried again at the next unlock.
    #[expect(
        clippy::print_stderr,
        reason = "no logging crate (ruling P93); the owner's diagnostics read stderr"
    )]
    pub(crate) fn daily_backup(&self) {
        let now = unix_now();
        let off = UTC_OFFSET_MIN.load(std::sync::atomic::Ordering::Relaxed);
        BACKING_UP.store(true, std::sync::atomic::Ordering::Relaxed);
        let r = backup::daily(&self.paths.root, now, day_start(now, off));
        BACKING_UP.store(false, std::sync::atomic::Ordering::Relaxed);
        if let Err(e) = r {
            eprintln!("hopkeel: daily backup failed: {}", e.kind());
        }
    }

    pub fn list_backups(&self) -> Result<Vec<BackupDto>> {
        Ok(backup::list(&self.paths.root)?
            .into_iter()
            .map(|b| BackupDto { at: b.at })
            .collect())
    }

    /// Back up now: the same copy as the daily one, while unlocked.
    pub async fn back_up_now(self: &Arc<Self>) -> Result<BackupDto> {
        if self.app_status() != AppStatus::Unlocked {
            return Err(AppError::new("Locked", "unlock Hopkeel to back it up"));
        }
        // No sync round may run during the copy: one would write objects and move refs under it.
        let deadline = tokio::time::Instant::now() + SYNC_WAIT;
        let hold = loop {
            if let Some(h) = self.sync.hold() {
                break h;
            }
            if tokio::time::Instant::now() >= deadline {
                return Err(AppError::new("Busy", SYNC_BUSY));
            }
            tokio::time::sleep(std::time::Duration::from_millis(100)).await;
        };
        let off = UTC_OFFSET_MIN.load(std::sync::atomic::Ordering::Relaxed);
        let r = blocking(self, move |s| {
            let _writer = guard(&s.key_file_lock);
            // The open vaults too: a host saved meanwhile waits for the copy.
            let _vaults = guard(&s.inner);
            let now = unix_now();
            let b = backup::manual(&s.paths.root, now, day_start(now, off))
                .map_err(|_| AppError::new("Io", BACKUP_FAILED))?;
            Ok(BackupDto { at: b.at })
        })
        .await;
        drop(hold);
        r
    }

    /// Puts the backup made at `at` back, locking first if unlocked; Hopkeel is then locked, waiting for the
    /// passphrase the backup was made with. Returns the backup of what was there before.
    pub async fn restore_backup(self: &Arc<Self>, at: u64) -> Result<BackupDto> {
        match self.app_status() {
            AppStatus::Unlocked => self.lock_app().await?,
            AppStatus::Locked | AppStatus::NeedsCode => {}
            AppStatus::Setup => return Err(AppError::new("NotFound", "nothing to restore into")),
        }
        if !self.sync_settled().await {
            return Err(AppError::new("Busy", SYNC_BUSY));
        }
        blocking(self, move |s| {
            let _writer = guard(&s.key_file_lock);
            // A code wait holds the keys from before: the restored ones ask for their own passphrase.
            *guard(&s.needs_code) = None;
            match backup::stage(&s.paths.root, at) {
                Ok(()) => {}
                Err(CoreError::NotFound(m)) => return Err(AppError::new("NotFound", m)),
                Err(CoreError::Conflict(m)) => return Err(AppError::new("Conflict", m)),
                Err(_) => return Err(AppError::new("Io", STAGE_FAILED)),
            }
            // On Windows a file another program holds open blocks the move; everything is put back.
            let b = backup::swap(&s.paths.root, unix_now())
                .map_err(|_| AppError::new("Busy", RESTORE_FAILED))?;
            Ok(BackupDto { at: b.at })
        })
        .await
    }
}

#[tauri::command]
#[specta::specta]
pub async fn list_backups(state: State<'_, Arc<AppState>>) -> Result<Vec<BackupDto>> {
    blocking(state.inner(), |s| s.list_backups()).await
}

/// The day's backup is running inside an unlock.
#[tauri::command]
#[specta::specta]
pub fn backup_running() -> bool {
    BACKING_UP.load(std::sync::atomic::Ordering::Relaxed)
}

#[tauri::command]
#[specta::specta]
pub async fn back_up_now(state: State<'_, Arc<AppState>>) -> Result<BackupDto> {
    state.inner().back_up_now().await
}

#[tauri::command]
#[specta::specta]
pub async fn restore_backup(
    app: tauri::AppHandle,
    state: State<'_, Arc<AppState>>,
    at: u32,
) -> Result<BackupDto> {
    let r = state.inner().restore_backup(u64::from(at)).await;
    // Locked whether or not the swap worked: the windows that need an unlocked app go either way.
    crate::commands::guac::close_signin_windows(&app);
    crate::commands::grab::release(&app);
    r
}

#[cfg(test)]
mod tests {
    use super::*;

    const OLD: &str = "correct horse battery";
    const NEW: &str = "another long passphrase";

    /// Set up and unlocked, with its data folder one level down: a restore stages beside it inside the temp dir.
    fn unlocked() -> (tempfile::TempDir, Arc<AppState>) {
        let d = tempfile::tempdir().unwrap();
        let mut s = AppState::new(d.path().join("hopkeel"));
        s.paths.known_hosts = Some(d.path().join("known_hosts"));
        s.paths.ssh_dir = d.path().join("ssh");
        s.setup(OLD.into(), "test".into()).unwrap();
        (d, Arc::new(s))
    }

    #[test]
    fn the_day_starts_at_local_midnight() {
        // 2026-12-07 15:00 UTC.
        let now = 1_796_655_600;
        assert_eq!(day_start(now, 0), 1_796_601_600);
        // Los Angeles (UTC-8): 07:00 the same day, which began at 08:00 UTC.
        assert_eq!(day_start(now, -480), 1_796_630_400);
        // Auckland (UTC+13): 04:00 on the 8th, which began at 11:00 UTC on the 7th.
        assert_eq!(day_start(now, 780), 1_796_641_200);
        assert!(set_utc_offset(15 * 60).is_err());
    }

    #[tokio::test]
    async fn the_first_unlock_of_the_day_backs_up_once() {
        let (_d, s) = unlocked();
        assert_eq!(
            s.list_backups().unwrap(),
            vec![],
            "setting up is not an unlock"
        );
        for _ in 0..2 {
            s.lock().await.unwrap();
            s.unlock(OLD.into()).unwrap();
        }
        assert_eq!(s.list_backups().unwrap().len(), 1);
    }

    #[tokio::test(start_paused = true)]
    async fn back_up_now_waits_for_a_sync_round_and_holds_rounds_off_while_it_copies() {
        let (_d, s) = unlocked();
        let round = s.sync.begin(hopkeel_core::model::EntityId::new()).unwrap();
        let e = s.back_up_now().await.unwrap_err();
        assert_eq!((e.kind.as_str(), e.message.as_str()), ("Busy", SYNC_BUSY));
        assert_eq!(s.list_backups().unwrap(), vec![]);
        drop(round);
        s.back_up_now().await.unwrap();
        assert!(
            s.sync.begin(hopkeel_core::model::EntityId::new()).is_some(),
            "the hold went with the copy"
        );
    }

    #[tokio::test]
    async fn back_up_now_needs_an_unlocked_app() {
        let (_d, s) = unlocked();
        let b = s.back_up_now().await.unwrap();
        assert_eq!(s.list_backups().unwrap(), vec![b]);
        s.lock().await.unwrap();
        assert_eq!(s.back_up_now().await.unwrap_err().kind, "Locked");
    }

    /// From Settings: locks, puts the backup back, and the passphrase it was made with opens it; what was there is
    /// the newest backup.
    #[tokio::test]
    async fn restore_locks_and_brings_back_the_keys_and_vault_as_they_were() {
        let (_d, s) = unlocked();
        let old = s.back_up_now().await.unwrap();
        s.change_passphrase(OLD.into(), NEW.into()).unwrap();
        let before = s.restore_backup(old.at).await.unwrap();
        assert_eq!(s.app_status(), AppStatus::Locked);
        assert!(s.list_backups().unwrap().starts_with(&[before, old]));
        assert!(
            s.unlock(NEW.into()).is_err(),
            "the restored keys don't know it"
        );
        s.unlock(OLD.into()).unwrap();
        assert_eq!(s.vault_info().unwrap().name, "personal");
        // And back from the lock screen to what was there before.
        s.lock().await.unwrap();
        s.restore_backup(before.at).await.unwrap();
        s.unlock(NEW.into()).unwrap();
    }

    /// Everything is as it was: the data, every backup, and the old passphrase opens it.
    fn unchanged(s: &AppState, backups: &[BackupDto]) {
        assert_eq!(s.app_status(), AppStatus::Locked);
        assert_eq!(s.list_backups().unwrap(), backups);
        let parent = s.paths.root.parent().unwrap();
        let left: Vec<_> = std::fs::read_dir(parent)
            .unwrap()
            .map(|e| e.unwrap().file_name().into_string().unwrap())
            .filter(|n| n.contains("restoring"))
            .collect();
        assert_eq!(left, Vec::<String>::new(), "nothing staged is left");
        s.unlock(OLD.into()).unwrap();
    }

    /// No room beside the data folder (here: no write permission) refuses before anything moves.
    #[cfg(unix)]
    #[tokio::test]
    async fn a_restore_that_cant_copy_says_so_and_changes_nothing() {
        use std::os::unix::fs::PermissionsExt;
        let (d, s) = unlocked();
        let b = s.back_up_now().await.unwrap();
        let parent = d.path().to_owned();
        std::fs::set_permissions(&parent, std::fs::Permissions::from_mode(0o555)).unwrap();
        // Root ignores permissions: nothing to test there.
        if std::fs::create_dir(parent.join("probe")).is_ok() {
            std::fs::set_permissions(&parent, std::fs::Permissions::from_mode(0o755)).unwrap();
            return;
        }
        let e = s.restore_backup(b.at).await.unwrap_err();
        std::fs::set_permissions(&parent, std::fs::Permissions::from_mode(0o755)).unwrap();
        assert_eq!((e.kind.as_str(), e.message.as_str()), ("Io", STAGE_FAILED));
        unchanged(&s, &[b]);
    }

    /// A file held open in the data folder blocks its move on Windows: everything is put back.
    #[cfg(windows)]
    #[tokio::test]
    async fn a_file_held_open_on_windows_fails_the_restore_cleanly() {
        use std::os::windows::fs::OpenOptionsExt;
        let (_d, s) = unlocked();
        let b = s.back_up_now().await.unwrap();
        let held = std::fs::OpenOptions::new()
            .read(true)
            .share_mode(0)
            .open(s.paths.keys.join("device.age"))
            .unwrap();
        let e = s.restore_backup(b.at).await.unwrap_err();
        assert_eq!(
            (e.kind.as_str(), e.message.as_str()),
            ("Busy", RESTORE_FAILED)
        );
        drop(held);
        unchanged(&s, &[b]);
    }

    #[tokio::test]
    async fn restore_refuses_a_backup_that_isnt_there() {
        let (_d, s) = unlocked();
        s.lock().await.unwrap();
        let e = s.restore_backup(12).await.unwrap_err();
        assert_eq!(e.kind, "NotFound");
        s.unlock(OLD.into()).unwrap();
    }
}
