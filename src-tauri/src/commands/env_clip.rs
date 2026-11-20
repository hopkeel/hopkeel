//! Copy a sealed environment value to the system clipboard from Rust (P100): the value is read in
//! core and written here, and never crosses to the webview, which gets only Ok or an error. After
//! 30 s the clipboard is cleared, but only if it still holds that value (compared by SHA-256, so
//! nothing but a digest is kept).
use std::sync::Arc;
use std::time::Duration;

use secrecy::{ExposeSecret, SecretString};
use sha2::{Digest, Sha256};
use tauri::{AppHandle, State};
use tauri_plugin_clipboard_manager::ClipboardExt;
use zeroize::Zeroizing;

use super::hosts::EnvOwner;
use crate::error::{AppError, Result};
use crate::state::{blocking, AppState};

pub const CLEAR_AFTER: Duration = Duration::from_secs(30);

/// The system clipboard, as far as copy-and-clear needs it; a fake in tests.
pub trait Clip: Send + Sync {
    fn write(&self, text: &str) -> Result<()>;
    /// `None` when it holds no text (or can't be read).
    fn read(&self) -> Option<Zeroizing<String>>;
    fn clear(&self);
}

/// The Tauri clipboard plugin, called from Rust only (no webview permission).
struct SystemClip(AppHandle);

impl Clip for SystemClip {
    fn write(&self, text: &str) -> Result<()> {
        self.0
            .clipboard()
            .write_text(text)
            .map_err(|_| AppError::new("Io", "couldn't write to the clipboard"))
    }
    fn read(&self) -> Option<Zeroizing<String>> {
        self.0.clipboard().read_text().ok().map(Zeroizing::new)
    }
    fn clear(&self) {
        // Best effort: a clipboard that refuses is left as it is.
        let _ = self.0.clipboard().clear();
    }
}

type Fingerprint = [u8; 32];

fn fingerprint(text: &str) -> Fingerprint {
    Sha256::digest(text.as_bytes()).into()
}

/// Clears the clipboard if it still holds the text `copied` fingerprints; true when it did.
pub fn clear_if_unchanged(clip: &dyn Clip, copied: &Fingerprint) -> bool {
    let same = clip.read().is_some_and(|t| fingerprint(&t) == *copied);
    if same {
        clip.clear();
    }
    same
}

impl AppState {
    /// Writes `owner`'s sealed variable `name` to `clip`; returns its fingerprint for the timed clear.
    pub fn copy_env_value(
        &self,
        clip: &dyn Clip,
        owner: EnvOwner,
        name: String,
    ) -> Result<Fingerprint> {
        let value: SecretString = self.sealed_env_value(owner, name)?;
        clip.write(value.expose_secret())?;
        Ok(fingerprint(value.expose_secret()))
    }
}

/// Copies a saved sealed variable to the system clipboard; it clears after 30 s if unchanged.
/// The value never reaches the webview (P100).
#[tauri::command]
#[specta::specta]
pub async fn copy_env_value(
    app: AppHandle,
    state: State<'_, Arc<AppState>>,
    owner: EnvOwner,
    name: String,
) -> Result<()> {
    let clip: Arc<dyn Clip> = Arc::new(SystemClip(app));
    let c = clip.clone();
    let copied = blocking(state.inner(), move |s| s.copy_env_value(&*c, owner, name)).await?;
    tauri::async_runtime::spawn(async move {
        tokio::time::sleep(CLEAR_AFTER).await;
        let _ =
            tauri::async_runtime::spawn_blocking(move || clear_if_unchanged(&*clip, &copied)).await;
    });
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::commands::hosts::{EnvVar, HostForm};
    use crate::state::test_support::*;
    use std::collections::BTreeMap;
    use std::sync::Mutex;

    #[derive(Default)]
    struct FakeClip(Mutex<Option<String>>);
    impl Clip for FakeClip {
        fn write(&self, text: &str) -> Result<()> {
            *self.0.lock().unwrap() = Some(text.into());
            Ok(())
        }
        fn read(&self) -> Option<Zeroizing<String>> {
            self.0.lock().unwrap().clone().map(Zeroizing::new)
        }
        fn clear(&self) {
            *self.0.lock().unwrap() = None;
        }
    }

    #[test]
    fn clears_only_if_the_clipboard_still_holds_the_value() {
        let clip = FakeClip::default();
        clip.write("hunter2").unwrap();
        let fp = fingerprint("hunter2");
        clip.write("something the user copied since").unwrap();
        assert!(!clear_if_unchanged(&clip, &fp));
        assert_eq!(
            clip.read().as_deref().map(String::as_str),
            Some("something the user copied since")
        );
        clip.write("hunter2").unwrap();
        assert!(clear_if_unchanged(&clip, &fp));
        assert!(clip.read().is_none());
        // Empty clipboard: nothing to do.
        assert!(!clear_if_unchanged(&clip, &fp));
    }

    #[tokio::test]
    async fn copies_the_owners_sealed_value_and_returns_only_a_fingerprint() {
        let (_d, s) = unlocked().await;
        let id = s
            .save_host(HostForm {
                id: None,
                label: "db".into(),
                hostname: "db.example.com".into(),
                port: None,
                username: None,
                folder: vec![],
                identity: None,
                no_identity: false,
                jump: None,
                env: BTreeMap::from([(
                    "PGPASSWORD".into(),
                    EnvVar {
                        value: Some("s3cret".into()),
                        sealed: true,
                        keep: None,
                    },
                )]),
                startup_snippet: None,
                tags: vec![],
                terminal: None,
                detect_os: None,
                agent_forward: None,
                proxy: None,
                no_proxy: false,
            })
            .unwrap();
        let clip = FakeClip::default();
        // The return type carries no text: the value only reaches the clipboard.
        let fp: Fingerprint = s
            .copy_env_value(&clip, EnvOwner::Host(id.clone()), "PGPASSWORD".into())
            .unwrap();
        assert_eq!(fp, fingerprint("s3cret"));
        assert_eq!(clip.read().as_deref().map(String::as_str), Some("s3cret"));
        let missing = s.copy_env_value(&clip, EnvOwner::Host(id), "NOPE".into());
        assert_eq!(missing.unwrap_err().kind, "NotFound");
    }
}
