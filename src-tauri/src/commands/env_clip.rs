//! Copy a sealed environment value to the system clipboard from Rust (P100): the value is read in
//! core and written here, and never crosses to the webview, which gets only Ok or an error. 30 s
//! after the latest copy (and at exit) the clipboard is cleared if it still holds that value
//! (compared by SHA-256, so only a digest is kept), or if reading it fails (fail closed). Content
//! that is not text (an image or a file the user copied since) is left alone. The copy is marked
//! secret (P102), so clipboard history tools that honour the mark skip it.
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

// The same cfgs arboard 3.7.0 exports these traits under.
#[cfg(target_os = "macos")]
use arboard::SetExtApple as _;
#[cfg(all(
    unix,
    not(any(target_os = "macos", target_os = "android", target_os = "emscripten"))
))]
use arboard::SetExtLinux as _;
#[cfg(windows)]
use arboard::SetExtWindows as _;
use secrecy::{ExposeSecret, SecretString};
use sha2::{Digest, Sha256};
use tauri::State;
use zeroize::Zeroizing;

use super::hosts::EnvOwner;
use crate::error::{AppError, Result};
use crate::state::{blocking, guard, AppState};

pub const CLEAR_AFTER: Duration = Duration::from_secs(30);
/// The wait before trying a failed clear again.
const RETRY_AFTER: Duration = Duration::from_secs(5);
/// Copies come from a click on Copy; anything faster is refused, so a script can't pump values out.
pub const MIN_GAP: Duration = Duration::from_millis(500);

/// What reading the clipboard found.
pub enum Read {
    Text(Zeroizing<String>),
    /// Empty, or something that is not text: someone else's, left alone.
    NotText,
    /// The read failed: treated as possibly still ours.
    Failed,
}

/// The system clipboard, as far as copy-and-clear needs it; a fake in tests.
pub trait Clip: Send + Sync {
    /// Writes `text` marked as secret, so clipboard history keeps no copy where the platform allows (P102).
    fn write_secret(&self, text: &str) -> Result<()>;
    fn read(&self) -> Read;
    /// Empties the clipboard; false when it refused.
    fn clear(&self) -> bool;
}

/// arboard's "not available in the requested format" (also its empty clipboard) means "not text".
fn classify(r: std::result::Result<String, arboard::Error>) -> Read {
    match r {
        Ok(t) => Read::Text(Zeroizing::new(t)),
        Err(arboard::Error::ContentNotAvailable) => Read::NotText,
        Err(_) => Read::Failed,
    }
}

/// One clipboard for the app's lifetime: on X11 the copied text is served by arboard's owner, and
/// dropping the last one right after a write could lose it. None until first used, or if it failed to open.
static SYSTEM: Mutex<Option<arboard::Clipboard>> = Mutex::new(None);

/// Runs `f` on the app's clipboard, opening it on first use.
fn with_system<T>(
    f: impl FnOnce(&mut arboard::Clipboard) -> std::result::Result<T, arboard::Error>,
) -> std::result::Result<T, arboard::Error> {
    let mut slot = guard(&SYSTEM);
    if slot.is_none() {
        *slot = Some(arboard::Clipboard::new()?);
    }
    match slot.as_mut() {
        Some(c) => f(c),
        None => Err(arboard::Error::ClipboardNotSupported),
    }
}

/// The system clipboard through arboard, from Rust only (no webview permission).
pub struct SystemClip;

impl Clip for SystemClip {
    fn write_secret(&self, text: &str) -> Result<()> {
        // RS-10: arboard keeps its own copy of the text to serve it, which is not zeroized.
        // Linux (X11 and Wayland): x-kde-passwordManagerHint=secret; Windows: kept out of clipboard
        // history and the cloud clipboard; macOS: org.nspasteboard.ConcealedType.
        with_system(|c| {
            let set = c.set().exclude_from_history();
            #[cfg(windows)]
            let set = set.exclude_from_cloud();
            set.text(text)
        })
        .map_err(|_| AppError::new("Io", "couldn't write to the clipboard"))
    }
    fn read(&self) -> Read {
        classify(with_system(|c| c.get_text()))
    }
    fn clear(&self) -> bool {
        with_system(|c| c.clear()).is_ok()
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
    /// The last paste read (P119), rate limited like copies but in its own slot.
    read_at: Option<Instant>,
}

/// The app's one pending copy.
pub static PENDING: Mutex<Pending> = Mutex::new(Pending {
    n: 0,
    last: None,
    at: None,
    read_at: None,
});

impl Pending {
    /// Takes the slot for a copy at `now`: refused less than `MIN_GAP` after the last attempt, which
    /// counts whether or not it found a value (checked and set in one step).
    fn claim(&mut self, now: Instant) -> Result<()> {
        if self.at.is_some_and(|at| now.duration_since(at) < MIN_GAP) {
            return Err(AppError::invalid("copy again in a moment"));
        }
        self.at = Some(now);
        Ok(())
    }
    /// Takes the slot for a paste read at `now`, as `claim` does for copies.
    fn claim_read(&mut self, now: Instant) -> Result<()> {
        if self
            .read_at
            .is_some_and(|at| now.duration_since(at) < MIN_GAP)
        {
            return Err(AppError::invalid("paste again in a moment"));
        }
        self.read_at = Some(now);
        Ok(())
    }
    /// Records a copy's fingerprint; returns its number for its timer.
    fn record(&mut self, copied: Fingerprint) -> u64 {
        self.n += 1;
        self.last = Some((self.n, copied));
        self.n
    }
}

/// What a clear found.
#[derive(Debug, PartialEq, Eq)]
pub enum Cleared {
    /// It held our copy (or could not be read: fail closed), and is now empty.
    Yes,
    /// Other text, or content that is not text: left alone.
    NotOurs,
    /// It held our copy, but clearing failed: still ours to clear.
    Failed,
}

/// Clears the clipboard if it still holds the text `copied` fingerprints, or if reading it failed
/// (fail closed); other text or non-text content is left alone.
pub fn clear_if_unchanged(clip: &dyn Clip, copied: &Fingerprint) -> Cleared {
    let ours = match clip.read() {
        Read::Text(t) => fingerprint(&t) == *copied,
        Read::NotText => false,
        Read::Failed => true,
    };
    match (ours, ours && clip.clear()) {
        (false, _) => Cleared::NotOurs,
        (true, true) => Cleared::Yes,
        (true, false) => Cleared::Failed,
    }
}

/// Clears `pending`'s copy if it is copy `n` (any copy, for `None`), under the lock, so a copy made
/// meanwhile waits; a clear that fails keeps the fingerprint for the next try (exit).
fn clear_pending(clip: &dyn Clip, pending: &Mutex<Pending>, n: Option<u64>) -> bool {
    let mut p = guard(pending);
    let Some((m, fp)) = p.last else { return false };
    if n.is_some_and(|n| n != m) {
        return false;
    }
    match clear_if_unchanged(clip, &fp) {
        Cleared::Failed => false,
        done => {
            p.last = None;
            done == Cleared::Yes
        }
    }
}

/// Copy `n`'s timer fired: clear if it is still the latest copy.
pub fn on_timer(clip: &dyn Clip, pending: &Mutex<Pending>, n: u64) -> bool {
    clear_pending(clip, pending, Some(n))
}

/// Whether copy `n` is still the latest and not yet cleared (its timer's clear failed).
fn still_ours(pending: &Mutex<Pending>, n: u64) -> bool {
    guard(pending).last.is_some_and(|(m, _)| m == n)
}

/// At exit (RunEvent::Exit): clear a copy whose timer has not fired yet.
pub fn on_exit(clip: &dyn Clip, pending: &Mutex<Pending>) {
    clear_pending(clip, pending, None);
}

/// The clipboard's text for a terminal paste the user asked for (P119, P120): rate limited like a
/// copy. Pasted text is the user's input whichever way it is pasted, a sealed copy included (a
/// password at a prompt). No text on the clipboard reads as empty.
pub fn read_for_paste(clip: &dyn Clip, pending: &Mutex<Pending>, now: Instant) -> Result<String> {
    guard(pending).claim_read(now)?;
    match clip.read() {
        Read::Text(t) => Ok(t.as_str().to_owned()),
        Read::NotText => Ok(String::new()),
        Read::Failed => Err(AppError::new("Io", "couldn't read the clipboard")),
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
        guard(pending).claim(Instant::now())?;
        let value: SecretString = self.sealed_env_value(owner, name)?;
        clip.write_secret(value.expose_secret())?;
        Ok(guard(pending).record(fingerprint(value.expose_secret())))
    }
}

/// Copies a saved sealed variable to the system clipboard; it clears 30 s after the latest copy
/// if unchanged. The value never reaches the webview (P100).
#[tauri::command]
#[specta::specta]
pub async fn copy_env_value(
    state: State<'_, Arc<AppState>>,
    owner: EnvOwner,
    name: String,
) -> Result<()> {
    let clip: Arc<dyn Clip> = Arc::new(SystemClip);
    let c = clip.clone();
    let n = blocking(state.inner(), move |s| {
        s.copy_env_value(&*c, &PENDING, owner, name)
    })
    .await?;
    tauri::async_runtime::spawn(async move {
        // A clear that fails (clipboard busy) is tried again a few times, then at exit.
        let mut wait = CLEAR_AFTER;
        for _ in 0..4 {
            tokio::time::sleep(wait).await;
            let c = clip.clone();
            let again = tauri::async_runtime::spawn_blocking(move || {
                on_timer(&*c, &PENDING, n);
                still_ours(&PENDING, n)
            })
            .await
            .unwrap_or(false);
            if !again {
                break;
            }
            wait = RETRY_AFTER;
        }
    });
    Ok(())
}

/// Reads the clipboard's text for a terminal paste (menu, right-click, palette). Called only from
/// a user's action (P119, P120).
#[tauri::command]
#[specta::specta]
pub async fn read_clipboard_text() -> Result<String> {
    tauri::async_runtime::spawn_blocking(|| read_for_paste(&SystemClip, &PENDING, Instant::now()))
        .await
        .map_err(|_| AppError::new("Io", "couldn't read the clipboard"))?
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::commands::hosts::{EnvVar, HostForm};
    use crate::state::test_support::*;
    use std::collections::BTreeMap;

    /// Holds text, or other content (an image: `NotText`), or fails to read.
    #[derive(Clone, PartialEq, Debug)]
    enum Content {
        Text(String),
        Image,
        Empty,
    }
    /// Content, whether reads fail, whether the last write asked to be kept out of history, and
    /// whether clears fail.
    struct FakeClip(
        Mutex<Content>,
        std::sync::atomic::AtomicBool,
        std::sync::atomic::AtomicBool,
        std::sync::atomic::AtomicBool,
    );
    impl Default for FakeClip {
        fn default() -> Self {
            Self(
                Mutex::new(Content::Empty),
                Default::default(),
                Default::default(),
                Default::default(),
            )
        }
    }
    impl Clip for FakeClip {
        fn write_secret(&self, text: &str) -> Result<()> {
            *self.0.lock().unwrap() = Content::Text(text.into());
            self.2.store(true, std::sync::atomic::Ordering::Relaxed);
            Ok(())
        }
        fn read(&self) -> Read {
            if self.1.load(std::sync::atomic::Ordering::Relaxed) {
                return Read::Failed;
            }
            match &*self.0.lock().unwrap() {
                Content::Text(t) => Read::Text(Zeroizing::new(t.clone())),
                Content::Image | Content::Empty => Read::NotText,
            }
        }
        fn clear(&self) -> bool {
            if self.3.load(std::sync::atomic::Ordering::Relaxed) {
                return false;
            }
            *self.0.lock().unwrap() = Content::Empty;
            true
        }
    }
    fn held(c: &FakeClip) -> Content {
        c.0.lock().unwrap().clone()
    }
    fn text(s: &str) -> Content {
        Content::Text(s.into())
    }

    #[test]
    fn clears_only_its_own_text_leaves_non_text_and_fails_closed_on_a_failed_read() {
        let clip = FakeClip::default();
        let fp = fingerprint("hunter2");
        clip.write_secret("something the user copied since")
            .unwrap();
        assert_eq!(clear_if_unchanged(&clip, &fp), Cleared::NotOurs);
        assert_eq!(held(&clip), text("something the user copied since"));
        clip.write_secret("hunter2").unwrap();
        assert_eq!(clear_if_unchanged(&clip, &fp), Cleared::Yes);
        assert_eq!(held(&clip), Content::Empty);
        // An image the user copied since is left alone.
        *clip.0.lock().unwrap() = Content::Image;
        assert_eq!(clear_if_unchanged(&clip, &fp), Cleared::NotOurs);
        assert_eq!(held(&clip), Content::Image);
        // A read that fails for another reason clears (fail closed).
        clip.write_secret("anything").unwrap();
        clip.1.store(true, std::sync::atomic::Ordering::Relaxed);
        assert_eq!(clear_if_unchanged(&clip, &fp), Cleared::Yes);
        assert_eq!(held(&clip), Content::Empty);
    }

    #[test]
    fn read_errors_are_classified() {
        assert!(matches!(classify(Ok("x".into())), Read::Text(_)));
        let not_text = arboard::Error::ContentNotAvailable;
        assert!(matches!(classify(Err(not_text)), Read::NotText));
        let busy = arboard::Error::ClipboardOccupied;
        assert!(matches!(classify(Err(busy)), Read::Failed));
    }

    #[test]
    fn a_later_copy_supersedes_the_earlier_timer_and_exit_clears() {
        let pending = Mutex::new(Pending::default());
        let clip = FakeClip::default();
        clip.write_secret("a").unwrap();
        let first = guard(&pending).record(fingerprint("a"));
        clip.write_secret("b").unwrap();
        let second = guard(&pending).record(fingerprint("b"));
        // The first copy's timer does nothing; the second clears 30 s after it.
        assert!(!on_timer(&clip, &pending, first));
        assert_eq!(held(&clip), text("b"));
        assert!(on_timer(&clip, &pending, second));
        assert_eq!(held(&clip), Content::Empty);
        // Exit with a copy still pending clears it.
        clip.write_secret("c").unwrap();
        guard(&pending).record(fingerprint("c"));
        on_exit(&clip, &pending);
        assert_eq!(held(&clip), Content::Empty);
    }

    #[test]
    fn a_paste_reads_the_clipboards_text() {
        let pending = Mutex::new(Pending::default());
        let clip = FakeClip::default();
        let t0 = Instant::now();
        clip.write_secret("ls -la").unwrap();
        assert_eq!(read_for_paste(&clip, &pending, t0).unwrap(), "ls -la");
        // P120: a sealed value copied moments ago pastes like any text (a password at a prompt).
        clip.write_secret("s3cret").unwrap();
        guard(&pending).record(fingerprint("s3cret"));
        assert_eq!(
            read_for_paste(&clip, &pending, t0 + MIN_GAP).unwrap(),
            "s3cret"
        );
        // Something else the user copied since reads normally; no text reads as empty.
        clip.write_secret("echo hi").unwrap();
        assert_eq!(
            read_for_paste(&clip, &pending, t0 + MIN_GAP * 2).unwrap(),
            "echo hi"
        );
        *clip.0.lock().unwrap() = Content::Image;
        assert_eq!(
            read_for_paste(&clip, &pending, t0 + MIN_GAP * 3).unwrap(),
            ""
        );
        // A read that fails is an error, not empty text.
        clip.1.store(true, std::sync::atomic::Ordering::Relaxed);
        assert_eq!(
            read_for_paste(&clip, &pending, t0 + MIN_GAP * 4)
                .unwrap_err()
                .kind,
            "Io"
        );
    }

    #[test]
    fn a_clear_that_fails_keeps_the_fingerprint_so_a_later_clear_still_runs() {
        let pending = Mutex::new(Pending::default());
        let clip = FakeClip::default();
        clip.write_secret("s3cret").unwrap();
        let n = guard(&pending).record(fingerprint("s3cret"));
        clip.3.store(true, std::sync::atomic::Ordering::Relaxed);
        assert!(!on_timer(&clip, &pending, n));
        assert_eq!(held(&clip), text("s3cret"));
        assert_eq!(guard(&pending).last, Some((n, fingerprint("s3cret"))));
        // The timer tries again while the copy is still ours to clear.
        assert!(still_ours(&pending, n));
        assert!(!still_ours(&pending, n + 1));
        // The clipboard frees up; exit clears it.
        clip.3.store(false, std::sync::atomic::Ordering::Relaxed);
        on_exit(&clip, &pending);
        assert_eq!(held(&clip), Content::Empty);
        assert_eq!(guard(&pending).last, None);
        assert!(!still_ours(&pending, n));
        // At exit too, a failed clear keeps it.
        clip.write_secret("again").unwrap();
        let m = guard(&pending).record(fingerprint("again"));
        clip.3.store(true, std::sync::atomic::Ordering::Relaxed);
        on_exit(&clip, &pending);
        assert_eq!(guard(&pending).last, Some((m, fingerprint("again"))));
    }

    #[test]
    fn paste_reads_closer_than_the_gap_are_refused() {
        let pending = Mutex::new(Pending::default());
        let clip = FakeClip::default();
        clip.write_secret("x").unwrap();
        let t0 = Instant::now();
        assert!(read_for_paste(&clip, &pending, t0).is_ok());
        let fast = read_for_paste(&clip, &pending, t0 + MIN_GAP / 2).unwrap_err();
        assert_eq!(fast.kind, "InvalidInput");
        assert!(read_for_paste(&clip, &pending, t0 + MIN_GAP).is_ok());
        // Its own slot: a copy just before does not block a paste.
        assert!(guard(&pending).claim(t0 + MIN_GAP).is_ok());
        assert!(read_for_paste(&clip, &pending, t0 + MIN_GAP * 2).is_ok());
    }

    #[test]
    fn claims_closer_than_the_gap_are_refused_in_one_step() {
        let mut p = Pending::default();
        let t0 = Instant::now();
        assert!(p.claim(t0).is_ok());
        assert_eq!(p.claim(t0 + MIN_GAP / 2).unwrap_err().kind, "InvalidInput");
        assert!(p.claim(t0 + MIN_GAP).is_ok());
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
                        unseal: false,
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
        assert_eq!(held(&clip), text("s3cret"));
        // P102: marked secret, so clipboard history skips it.
        assert!(clip.2.load(std::sync::atomic::Ordering::Relaxed));
        assert_eq!(guard(&pending).last, Some((n, fingerprint("s3cret"))));
        // A failed lookup still takes the slot, so probing names is rate limited too.
        guard(&pending).at = None;
        let missing = s.copy_env_value(&clip, &pending, EnvOwner::Host(id.clone()), "NOPE".into());
        assert_eq!(missing.unwrap_err().kind, "NotFound");
        let fast = s.copy_env_value(&clip, &pending, EnvOwner::Host(id), "PGPASSWORD".into());
        assert_eq!(fast.unwrap_err().kind, "InvalidInput");
    }
}
