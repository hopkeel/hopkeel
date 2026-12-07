//! Reset this computer, and its Undo (owner SS-R2, plan 0.2 T2): the data folder is set aside beside
//! itself for 7 days, never deleted at once. Startup sweeps copies past their 7 days.
use std::sync::Arc;

use hopkeel_core::reset;
use serde::Serialize;
use specta::Type;
use tauri::State;

use crate::commands::totp::unix_now;
use crate::commands::vault::AppStatus;
use crate::error::{AppError, Result};
use crate::state::{blocking, guard, AppState};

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
    /// Locks, then sets the data folder aside. Only from an unlocked app: Settings is where it is offered.
    pub async fn reset_computer(self: &Arc<Self>) -> Result<ResetDto> {
        if self.app_status() != AppStatus::Unlocked {
            return Err(AppError::new("Locked", "unlock Hopkeel to reset it"));
        }
        self.lock_app().await?;
        blocking(self, |s| {
            let _writer = guard(&s.key_file_lock);
            let at = unix_now();
            reset::set_aside(&s.paths.root, at)?;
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

    /// Puts the newest reset back. Anything made since is set aside in turn.
    pub fn undo_reset(&self) -> Result<()> {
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
        Ok(())
    }
}

#[tauri::command]
#[specta::specta]
pub async fn reset_computer(
    app: tauri::AppHandle,
    state: State<'_, Arc<AppState>>,
) -> Result<ResetDto> {
    let r = state.inner().reset_computer().await?;
    crate::commands::guac::close_signin_windows(&app);
    crate::commands::grab::release(&app);
    Ok(r)
}

#[tauri::command]
#[specta::specta]
pub async fn last_reset(state: State<'_, Arc<AppState>>) -> Result<Option<ResetDto>> {
    blocking(state.inner(), |s| s.last_reset()).await
}

#[tauri::command]
#[specta::specta]
pub async fn undo_reset(state: State<'_, Arc<AppState>>) -> Result<()> {
    blocking(state.inner(), |s| s.undo_reset()).await
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::state::test_support::*;

    #[tokio::test]
    async fn reset_sets_everything_aside_and_undo_brings_it_back_locked() {
        let (_d, s) = unlocked().await;
        let s = Arc::new(s);
        let root = s.paths.root.clone();
        let r = s.reset_computer().await.unwrap();
        assert_eq!(r.until - r.at, reset::KEEP_SECS);
        assert!(!root.exists(), "nothing is left where Hopkeel looks");
        assert_eq!(s.app_status(), AppStatus::Setup);
        assert_eq!(s.last_reset().unwrap(), Some(r));
        s.undo_reset().unwrap();
        assert_eq!(
            s.app_status(),
            AppStatus::Locked,
            "the old device key is back"
        );
        assert_eq!(s.last_reset().unwrap(), None);
    }

    #[tokio::test]
    async fn reset_needs_an_unlocked_app() {
        let (_d, s) = unlocked().await;
        let s = Arc::new(s);
        s.lock().await.unwrap();
        let e = s.reset_computer().await.unwrap_err();
        assert_eq!(e.kind, "Locked");
        assert_eq!(s.app_status(), AppStatus::Locked, "nothing moved");
    }

    #[tokio::test]
    async fn undo_is_refused_once_hopkeel_is_set_up_again() {
        let (_d, s) = unlocked().await;
        let s = Arc::new(s);
        s.reset_computer().await.unwrap();
        s.setup("correct horse battery".into(), "dev".into())
            .unwrap();
        assert_eq!(s.last_reset().unwrap(), None, "not offered");
        let e = s.undo_reset().unwrap_err();
        assert_eq!(e.kind, "Conflict");
    }
}
