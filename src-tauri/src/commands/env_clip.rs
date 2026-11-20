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
    fn clear(&self);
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
    fn clear(&self) {
        // Best effort: a clipboard that refuses is left as it is.
        let _ = with_system(|c| c.clear());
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

/// Clears the clipboard if it still holds the text `copied` fingerprints, or if reading it failed
/// (fail closed); other text or non-text content is left alone. True when it cleared.
pub fn clear_if_unchanged(clip: &dyn Clip, copied: &Fingerprint) -> bool {
    let ours = match clip.read() {
        Read::Text(t) => fingerprint(&t) == *copied,
        Read::NotText => false,
        Read::Failed => true,
    };
    if ours {
        clip.clear();
    }
    ours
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

/// The clipboard's text for a terminal paste the user asked for (P119): rate limited like a copy,
/// and never a sealed value copied in the last 30 s (matched by fingerprint), so a sealed copy
/// cannot be read back into the webview. No text on the clipboard reads as empty.
pub fn read_for_paste(clip: &dyn Clip, pending: &Mutex<Pending>, now: Instant) -> Result<String> {
    let sealed = {
        let mut p = guard(pending);
        p.claim_read(now)?;
        p.last.map(|(_, fp)| fp)
    };
    match clip.read() {
        Read::Text(t) if sealed.is_some_and(|fp| fingerprint(&t) == fp) => Err(AppError::new(
            "SealedValue",
            "The clipboard holds a sealed value, so it isn't pasted here.",
        )),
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
        tokio::time::sleep(CLEAR_AFTER).await;
        let _ = tauri::async_runtime::spawn_blocking(move || on_timer(&*clip, &PENDING, n)).await;
    });
    Ok(())
}

/// Reads the clipboard's text for a terminal paste (menu, right-click, palette). Called only from
/// a user's action; refuses a pending sealed copy (P119).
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
    /// Content, whether reads fail, and whether the last write asked to be kept out of history.
    struct FakeClip(
        Mutex<Content>,
        std::sync::atomic::AtomicBool,
        std::sync::atomic::AtomicBool,
    );
    impl Default for FakeClip {
        fn default() -> Self {
            Self(
                Mutex::new(Content::Empty),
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
        fn clear(&self) {
            *self.0.lock().unwrap() = Content::Empty;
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
        assert!(!clear_if_unchanged(&clip, &fp));
        assert_eq!(held(&clip), text("something the user copied since"));
        clip.write_secret("hunter2").unwrap();
        assert!(clear_if_unchanged(&clip, &fp));
        assert_eq!(held(&clip), Content::Empty);
        // An image the user copied since is left alone.
        *clip.0.lock().unwrap() = Content::Image;
        assert!(!clear_if_unchanged(&clip, &fp));
        assert_eq!(held(&clip), Content::Image);
        // A read that fails for another reason clears (fail closed).
        clip.write_secret("anything").unwrap();
        clip.1.store(true, std::sync::atomic::Ordering::Relaxed);
        assert!(clear_if_unchanged(&clip, &fp));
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
    fn a_paste_reads_text_but_never_a_pending_sealed_copy() {
        let pending = Mutex::new(Pending::default());
        let clip = FakeClip::default();
        let t0 = Instant::now();
        clip.write_secret("ls -la").unwrap();
        assert_eq!(read_for_paste(&clip, &pending, t0).unwrap(), "ls -la");
        // A sealed value copied and not yet cleared is refused, by its fingerprint.
        clip.write_secret("s3cret").unwrap();
        guard(&pending).record(fingerprint("s3cret"));
        let refused = read_for_paste(&clip, &pending, t0 + MIN_GAP).unwrap_err();
        assert_eq!(refused.kind, "SealedValue");
        assert!(!refused.message.contains("s3cret"));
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
