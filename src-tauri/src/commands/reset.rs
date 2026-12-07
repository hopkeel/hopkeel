//! Reset this computer, and its Undo (owner SS-R2, plan 0.2 T2): the data folder is set aside beside
//! itself for 7 days, never deleted at once. Startup sweeps copies past their 7 days.
use std::sync::Arc;

use hopkeel_core::{reset, CoreError};
use serde::Serialize;
use specta::Type;
use tauri::State;

use crate::commands::totp::unix_now;
use crate::commands::vault::AppStatus;
use crate::error::{AppError, Result};
use crate::state::{blocking, guard, AppState};

/// The webview's own settings (its `localStorage`), kept inside the folder set aside so Undo brings them back.
const WEBVIEW_FILE: &str = "webview-storage.json";
/// More than any real settings; refuses a runaway value rather than writing it.
const WEBVIEW_MAX: usize = 8 << 20;

/// Said when the data folder can't be moved.
const MOVE_FAILED: &str = "Hopkeel couldn't reset: its data folder is in use. Nothing was changed. \
Close anything that has a file from it open (another Hopkeel window, a backup or sync tool), then try again.";

/// A reset that can still be undone.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Type)]
pub struct ResetDto {
    /// When it ran, unix seconds. TS `number` (u32 is only how specta is told so).
    #[specta(type = u32)]
    pub at: u64,
    /// When its copy is deleted and Undo goes, unix seconds.
    #[specta(type = u32)]
    pub until: u64,
}

impl AppState {
    /// Locks, then sets the data folder aside with `webview` (the page's settings, a JSON object) inside it.
    /// Only from an unlocked app: Settings is where it is offered. If the move fails the app stays locked and
    /// nothing is lost.
    pub async fn reset_computer(self: &Arc<Self>, webview: String) -> Result<ResetDto> {
        if webview.len() > WEBVIEW_MAX
            || serde_json::from_str::<serde_json::Map<String, serde_json::Value>>(&webview).is_err()
        {
            return Err(AppError::invalid(
                "the page's settings aren't a JSON object",
            ));
        }
        if self.app_status() != AppStatus::Unlocked {
            return Err(AppError::new("Locked", "unlock Hopkeel to reset it"));
        }
        self.lock_app().await?;
        blocking(self, move |s| {
            let _writer = guard(&s.key_file_lock);
            let at = unix_now();
            let saved = s.paths.root.join(WEBVIEW_FILE);
            std::fs::write(&saved, webview).map_err(CoreError::from)?;
            if reset::set_aside(&s.paths.root, at).is_err() {
                // Leave the folder exactly as it was. On Windows a file another program holds open blocks the move.
                let _ = std::fs::remove_file(&saved);
                return Err(AppError::new("Busy", MOVE_FAILED));
            }
            Ok(ResetDto {
                at,
                until: at.saturating_add(reset::KEEP_SECS),
            })
        })
        .await
    }

    /// The reset Undo would put back; offered only while Hopkeel is not set up again.
    pub fn last_reset(&self) -> Result<Option<ResetDto>> {
        if self.app_status() != AppStatus::Setup {
            return Ok(None);
        }
        Ok(
            reset::latest(&self.paths.root, unix_now())?.map(|s| ResetDto {
                at: s.at,
                until: s.at.saturating_add(reset::KEEP_SECS),
            }),
        )
    }

    /// Puts the newest reset back, and returns the page's settings saved with it (once: the file goes).
    /// Anything made since is set aside in turn.
    pub fn undo_reset(&self) -> Result<Option<String>> {
        let _writer = guard(&self.key_file_lock);
        if self.app_status() != AppStatus::Setup {
            return Err(AppError::new(
                "Conflict",
                "Hopkeel is set up again; nothing to undo",
            ));
        }
        let now = unix_now();
        let s = reset::latest(&self.paths.root, now)?
            .ok_or_else(|| AppError::new("NotFound", "no reset to undo"))?;
        reset::undo(&self.paths.root, &s, now)?;
        let file = self.paths.root.join(WEBVIEW_FILE);
        let saved = std::fs::read_to_string(&file).ok();
        let _ = std::fs::remove_file(&file);
        Ok(saved)
    }
}

#[tauri::command]
#[specta::specta]
pub async fn reset_computer(
    app: tauri::AppHandle,
    state: State<'_, Arc<AppState>>,
    webview: String,
) -> Result<ResetDto> {
    let r = state.inner().reset_computer(webview).await;
    // Locked whether or not the move worked: the windows that need an unlocked app go either way.
    crate::commands::guac::close_signin_windows(&app);
    crate::commands::grab::release(&app);
    r
}

#[tauri::command]
#[specta::specta]
pub async fn last_reset(state: State<'_, Arc<AppState>>) -> Result<Option<ResetDto>> {
    blocking(state.inner(), |s| s.last_reset()).await
}

#[tauri::command]
#[specta::specta]
pub async fn undo_reset(state: State<'_, Arc<AppState>>) -> Result<Option<String>> {
    blocking(state.inner(), |s| s.undo_reset()).await
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Set up and unlocked, with its data folder one level down: a reset renames it inside the temp dir.
    async fn unlocked() -> (tempfile::TempDir, Arc<AppState>) {
        let d = tempfile::tempdir().unwrap();
        let mut s = AppState::new(d.path().join("hopkeel"));
        s.paths.known_hosts = Some(d.path().join("known_hosts"));
        s.paths.ssh_dir = d.path().join("ssh");
        s.setup("correct horse battery".into(), "test".into())
            .unwrap();
        (d, Arc::new(s))
    }

    #[tokio::test]
    async fn reset_sets_everything_aside_and_undo_brings_it_back() {
        let (_d, s) = unlocked().await;
        let root = s.paths.root.clone();
        let page = r#"{"hopkeel.theme":"dark"}"#;
        let r = s.reset_computer(page.into()).await.unwrap();
        assert_eq!(r.until - r.at, reset::KEEP_SECS);
        assert!(!root.exists(), "nothing is left where Hopkeel looks");
        assert_eq!(s.app_status(), AppStatus::Setup);
        assert_eq!(s.last_reset().unwrap(), Some(r));
        assert_eq!(s.undo_reset().unwrap().as_deref(), Some(page));
        assert!(!root.join(WEBVIEW_FILE).exists(), "handed back once");
        assert_eq!(
            s.app_status(),
            AppStatus::Locked,
            "the old device key is back"
        );
        assert_eq!(s.last_reset().unwrap(), None);
        s.unlock("correct horse battery".into()).unwrap();
        assert_eq!(
            s.vault_info().unwrap().name,
            "personal",
            "the old vault opens"
        );
    }

    #[tokio::test]
    async fn reset_needs_an_unlocked_app() {
        let (_d, s) = unlocked().await;
        s.lock().await.unwrap();
        let e = s.reset_computer("{}".into()).await.unwrap_err();
        assert_eq!(e.kind, "Locked");
        assert_eq!(s.app_status(), AppStatus::Locked, "nothing moved");
    }

    #[tokio::test]
    async fn reset_refuses_page_settings_that_are_not_a_json_object() {
        let (_d, s) = unlocked().await;
        let e = s.reset_computer("[1]".into()).await.unwrap_err();
        assert_eq!(e.kind, "InvalidInput");
        assert_eq!(
            s.app_status(),
            AppStatus::Unlocked,
            "refused before locking"
        );
    }

    #[tokio::test]
    async fn undo_is_refused_once_hopkeel_is_set_up_again() {
        let (_d, s) = unlocked().await;
        s.reset_computer("{}".into()).await.unwrap();
        s.setup("correct horse battery".into(), "dev".into())
            .unwrap();
        assert_eq!(s.last_reset().unwrap(), None, "not offered");
        let e = s.undo_reset().unwrap_err();
        assert_eq!(e.kind, "Conflict");
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn a_failed_move_leaves_the_data_where_it_was_and_the_app_locked() {
        use std::os::unix::fs::PermissionsExt;
        let (_d, s) = unlocked().await;
        let parent = s.paths.root.parent().unwrap().to_path_buf();
        std::fs::set_permissions(&parent, std::fs::Permissions::from_mode(0o555)).unwrap();
        let r = s.reset_computer("{}".into()).await;
        std::fs::set_permissions(&parent, std::fs::Permissions::from_mode(0o755)).unwrap();
        // Run as root the folder is writable anyway and the move works: nothing to check then.
        if let Err(e) = r {
            assert_eq!((e.kind.as_str(), e.message.as_str()), ("Busy", MOVE_FAILED));
            assert!(s.paths.root.join("device").exists(), "nothing moved");
            assert!(
                !s.paths.root.join(WEBVIEW_FILE).exists(),
                "the folder is as it was"
            );
            assert_eq!(
                s.app_status(),
                AppStatus::Locked,
                "locked, never half-reset"
            );
            assert_eq!(s.last_reset().unwrap(), None);
        }
    }

    /// Windows refuses to move a folder while a program holds a file in it open without sharing.
    #[cfg(windows)]
    #[tokio::test]
    async fn a_file_held_open_on_windows_fails_the_reset_cleanly() {
        use std::os::windows::fs::OpenOptionsExt;
        let (_d, s) = unlocked().await;
        let held = std::fs::OpenOptions::new()
            .read(true)
            .share_mode(0)
            .open(s.paths.keys.join("device.age"))
            .unwrap();
        let e = s.reset_computer("{}".into()).await.unwrap_err();
        drop(held);
        assert_eq!((e.kind.as_str(), e.message.as_str()), ("Busy", MOVE_FAILED));
        assert!(s.paths.root.join("device").exists(), "nothing moved");
        assert!(
            !s.paths.root.join(WEBVIEW_FILE).exists(),
            "the folder is as it was"
        );
        assert_eq!(s.last_reset().unwrap(), None);
    }
}
