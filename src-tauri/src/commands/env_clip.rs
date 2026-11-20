//! Copy a sealed environment value to the system clipboard from Rust (P100): the value is read in
//! core and written here, and never crosses to the webview, which gets only Ok or an error. 30 s
//! after the latest copy (and at exit) the clipboard is cleared if it still holds that value
//! (compared by SHA-256, so only a digest is kept), or if it can't be read (fail closed).
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use secrecy::{ExposeSecret, SecretString};
use sha2::{Digest, Sha256};
use tauri::{AppHandle, State};
use tauri_plugin_clipboard_manager::ClipboardExt;
use zeroize::Zeroizing;

use super::hosts::EnvOwner;
use crate::error::{AppError, Result};
use crate::state::{blocking, guard, AppState};

pub const CLEAR_AFTER: Duration = Duration::from_secs(30);
/// Copies come from a click on Copy; anything faster is refused, so a script can't pump values out.
pub const MIN_GAP: Duration = Duration::from_millis(500);

/// The system clipboard, as far as copy-and-clear needs it; a fake in tests.
pub trait Clip: Send + Sync {
    fn write(&self, text: &str) -> Result<()>;
    /// `None` when it holds no text or can't be read.
    fn read(&self) -> Option<Zeroizing<String>>;
    fn clear(&self);
}

/// The Tauri clipboard plugin, called from Rust only (no webview permission).
pub struct SystemClip(pub AppHandle);

impl Clip for SystemClip {
    fn write(&self, text: &str) -> Result<()> {
        // RS-10: the plugin's write_text keeps its own copies of the text, which are not zeroized.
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

/// The latest copy: its number (a later copy supersedes an earlier timer), fingerprint and time.
#[derive(Default)]
pub struct Pending {
    n: u64,
    last: Option<(u64, Fingerprint)>,
    at: Option<Instant>,
}

/// The app's one pending copy.
pub static PENDING: Mutex<Pending> = Mutex::new(Pending {
    n: 0,
    last: None,
    at: None,
});

impl Pending {
    /// Refuses a copy less than `MIN_GAP` after the last one.
    fn check_gap(&self, now: Instant) -> Result<()> {
        match self.at {
            Some(at) if now.duration_since(at) < MIN_GAP => {
                Err(AppError::invalid("copy again in a moment"))
            }
            _ => Ok(()),
        }
    }
    /// Records a copy; returns its number for its timer.
    fn record(&mut self, copied: Fingerprint, now: Instant) -> u64 {
        self.n += 1;
        self.last = Some((self.n, copied));
        self.at = Some(now);
        self.n
    }
    /// For copy `n`'s timer: its fingerprint, unless a later copy superseded it or it was cleared.
    fn due(&mut self, n: u64) -> Option<Fingerprint> {
        match self.last {
            Some((m, fp)) if m == n => {
                self.last = None;
                Some(fp)
            }
            _ => None,
        }
    }
}

/// Clears the clipboard if it still holds the text `copied` fingerprints, or if it can't be read
/// (fail closed). True when it cleared.
pub fn clear_if_unchanged(clip: &dyn Clip, copied: &Fingerprint) -> bool {
    let keep = clip.read().is_some_and(|t| fingerprint(&t) != *copied);
    if !keep {
        clip.clear();
    }
    !keep
}

/// Copy `n`'s timer fired: clear if it is still the latest copy.
pub fn on_timer(clip: &dyn Clip, pending: &Mutex<Pending>, n: u64) -> bool {
    let due = guard(pending).due(n);
    due.is_some_and(|fp| clear_if_unchanged(clip, &fp))
}

/// At exit (RunEvent::Exit): clear a copy whose timer has not fired yet.
pub fn on_exit(clip: &dyn Clip, pending: &Mutex<Pending>) {
    let last = guard(pending).last.take();
    if let Some((_, fp)) = last {
        clear_if_unchanged(clip, &fp);
    }
}

impl AppState {
    /// Writes `owner`'s sealed variable `name` to `clip`; returns the copy's number for its timer.
    pub fn copy_env_value(
        &self,
        clip: &dyn Clip,
        pending: &Mutex<Pending>,
        owner: EnvOwner,
        name: String,
    ) -> Result<u64> {
        let now = Instant::now();
        guard(pending).check_gap(now)?;
        let value: SecretString = self.sealed_env_value(owner, name)?;
        clip.write(value.expose_secret())?;
        Ok(guard(pending).record(fingerprint(value.expose_secret()), now))
    }
}

/// Copies a saved sealed variable to the system clipboard; it clears 30 s after the latest copy
/// if unchanged. The value never reaches the webview (P100).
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
    let n = blocking(state.inner(), move |s| {
        s.copy_env_value(&*c, &PENDING, owner, name)
    })
    .await?;
    tauri::async_runtime::spawn(async move {
        tokio::time::sleep(CLEAR_AFTER).await;
        let _ = tauri::async_runtime::spawn_blocking(move || on_timer(&*clip, &PENDING, n)).await;
    });
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::commands::hosts::{EnvVar, HostForm};
    use crate::state::test_support::*;
    use std::collections::BTreeMap;

    /// `None` in `unreadable` mode: a clipboard that can't be read.
    #[derive(Default)]
    struct FakeClip(Mutex<Option<String>>, std::sync::atomic::AtomicBool);
    impl Clip for FakeClip {
        fn write(&self, text: &str) -> Result<()> {
            *self.0.lock().unwrap() = Some(text.into());
            Ok(())
        }
        fn read(&self) -> Option<Zeroizing<String>> {
            if self.1.load(std::sync::atomic::Ordering::Relaxed) {
                return None;
            }
            self.0.lock().unwrap().clone().map(Zeroizing::new)
        }
        fn clear(&self) {
            *self.0.lock().unwrap() = None;
        }
    }
    fn held(c: &FakeClip) -> Option<String> {
        c.0.lock().unwrap().clone()
    }

    #[test]
    fn clears_only_if_unchanged_and_fails_closed_when_unreadable() {
        let clip = FakeClip::default();
        let fp = fingerprint("hunter2");
        clip.write("something the user copied since").unwrap();
        assert!(!clear_if_unchanged(&clip, &fp));
        assert_eq!(
            held(&clip).as_deref(),
            Some("something the user copied since")
        );
        clip.write("hunter2").unwrap();
        assert!(clear_if_unchanged(&clip, &fp));
        assert!(held(&clip).is_none());
        clip.write("anything").unwrap();
        clip.1.store(true, std::sync::atomic::Ordering::Relaxed);
        assert!(clear_if_unchanged(&clip, &fp));
        assert!(held(&clip).is_none());
    }

    #[test]
    fn a_later_copy_supersedes_the_earlier_timer_and_exit_clears() {
        let pending = Mutex::new(Pending::default());
        let clip = FakeClip::default();
        let t0 = Instant::now();
        clip.write("a").unwrap();
        let first = guard(&pending).record(fingerprint("a"), t0);
        clip.write("b").unwrap();
        let second = guard(&pending).record(fingerprint("b"), t0 + MIN_GAP);
        // The first copy's timer does nothing; the second clears 30 s after it.
        assert!(!on_timer(&clip, &pending, first));
        assert_eq!(held(&clip).as_deref(), Some("b"));
        assert!(on_timer(&clip, &pending, second));
        assert!(held(&clip).is_none());
        // Exit with a copy still pending clears it.
        clip.write("c").unwrap();
        guard(&pending).record(fingerprint("c"), t0 + MIN_GAP * 2);
        on_exit(&clip, &pending);
        assert!(held(&clip).is_none());
    }

    #[test]
    fn copies_closer_than_the_gap_are_refused() {
        let mut p = Pending::default();
        let t0 = Instant::now();
        assert!(p.check_gap(t0).is_ok());
        p.record(fingerprint("a"), t0);
        assert_eq!(
            p.check_gap(t0 + MIN_GAP / 2).unwrap_err().kind,
            "InvalidInput"
        );
        assert!(p.check_gap(t0 + MIN_GAP).is_ok());
    }

    #[tokio::test]
    async fn copies_the_owners_sealed_value_and_returns_no_text() {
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
        let pending = Mutex::new(Pending::default());
        // The return type carries no text: the value only reaches the clipboard.
        let n: u64 = s
            .copy_env_value(
                &clip,
                &pending,
                EnvOwner::Host(id.clone()),
                "PGPASSWORD".into(),
            )
            .unwrap();
        assert_eq!(held(&clip).as_deref(), Some("s3cret"));
        assert_eq!(guard(&pending).last, Some((n, fingerprint("s3cret"))));
        // Too soon after the last copy: refused before anything is read.
        let fast = s.copy_env_value(&clip, &pending, EnvOwner::Host(id.clone()), "NOPE".into());
        assert_eq!(fast.unwrap_err().kind, "InvalidInput");
        guard(&pending).at = None;
        let missing = s.copy_env_value(&clip, &pending, EnvOwner::Host(id), "NOPE".into());
        assert_eq!(missing.unwrap_err().kind, "NotFound");
    }
}
