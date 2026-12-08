//! In-app updates (plan 0.2 T9b): the webview asks at launch and once a day; nothing installs until the
//! person chooses Install and restart. The updater plugin is used from Rust only, so the webview has no
//! updater permission, only these two commands (TB-04).
//!
//! Every download is checked against `plugins.updater.pubkey` before it is installed. The repository
//! holds a placeholder there, never a key; the release workflow puts the owner's public key and the
//! release feed in. A build with the placeholder or no feed checks nothing and installs nothing.
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use serde::Serialize;
use specta::Type;
use tauri::{ipc::Channel, AppHandle, State};
use tauri_plugin_updater::{Update, UpdaterExt};

use crate::error::{AppError, Result};
use crate::state::{guard, AppState};

/// The public key the repository ships: a name, not a key. Release builds replace it.
pub const PLACEHOLDER_PUBKEY: &str = "HOPKEEL_UPDATER_PUBKEY_PLACEHOLDER";

const NOT_SET_UP: &str =
    "This build of Hopkeel can't install updates: it has no update signing key. \
Get new versions from the releases page.";
const NO_UPDATE: &str = "There's no update to install. Check for updates first.";
const INSTALLING: &str = "The update is already installing.";
const BAD_SIGNATURE: &str =
    "The download's signature doesn't match the key built into Hopkeel, so it wasn't installed.";

/// The update the last check found, kept for Install and restart, and whether an install is running.
#[derive(Default)]
pub struct Pending {
    found: Mutex<Option<Update>>,
    installing: AtomicBool,
}

/// Held while one install runs; dropping it (done or failed) lets the next one start.
struct Installing<'a>(&'a AtomicBool);

impl Drop for Installing<'_> {
    fn drop(&mut self) {
        self.0.store(false, Ordering::Release);
    }
}

impl Pending {
    /// One install at a time: a second Install and restart while one runs is refused.
    fn begin(&self) -> Result<Installing<'_>> {
        self.installing
            .compare_exchange(false, true, Ordering::Acquire, Ordering::Relaxed)
            .map_err(|_| AppError::new("Busy", INSTALLING))?;
        Ok(Installing(&self.installing))
    }
}

/// What a check found.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Type)]
#[serde(tag = "kind")]
pub enum UpdateCheck {
    /// This build has no update key or no feed, so it neither checks nor installs.
    NotSetUp {
        message: String,
    },
    UpToDate,
    /// `notes` come from the feed, which isn't signed: the UI draws only headings, bullets and bold, never HTML.
    Ready {
        version: String,
        notes: String,
    },
}

/// Install progress, sent while Install and restart runs.
#[derive(Debug, Clone, Serialize, Type)]
#[serde(tag = "kind")]
pub enum InstallEvent {
    /// Download progress, 0 to 100, when the server says how big the download is.
    Downloading {
        percent: u8,
    },
    /// Downloaded, and its signature matches the key built in.
    Verified,
    Restarting,
}

/// Refuses unless the updater config has a real key and a feed. Both commands ask this first, so a
/// placeholder build never reaches the network or the installer.
pub fn set_up(updater: Option<&serde_json::Value>) -> Result<()> {
    let key = updater
        .and_then(|u| u.get("pubkey"))
        .and_then(|k| k.as_str())
        .unwrap_or_default()
        .trim();
    let feed = updater
        .and_then(|u| u.get("endpoints"))
        .and_then(|e| e.as_array())
        .is_some_and(|e| !e.is_empty());
    if key.is_empty() || key == PLACEHOLDER_PUBKEY || !feed {
        return Err(AppError::new("NotSetUp", NOT_SET_UP));
    }
    Ok(())
}

fn app_set_up(app: &AppHandle) -> Result<()> {
    set_up(app.config().plugins.0.get("updater"))
}

/// A signature that doesn't verify says so; anything else keeps the plugin's words.
fn failed(e: tauri_plugin_updater::Error) -> AppError {
    use tauri_plugin_updater::Error as E;
    match e {
        E::Minisign(_)
        | E::Base64(_)
        | E::SignatureUtf8(_)
        | E::SignedVersionMismatch { .. }
        | E::MissingSignedVersion => AppError::new("BadSignature", BAD_SIGNATURE),
        e => AppError::new("Update", e.to_string()),
    }
}

/// Asks the release feed for a newer version.
#[tauri::command]
#[specta::specta]
pub async fn check_update(
    app: AppHandle,
    state: State<'_, Arc<AppState>>,
    pending: State<'_, Pending>,
) -> Result<UpdateCheck> {
    if let Err(e) = app_set_up(&app) {
        return Ok(UpdateCheck::NotSetUp { message: e.message });
    }
    let st = state.inner().clone();
    let found = app
        .updater_builder()
        // Windows: the installer ends the app itself, so the usual exit cleanup runs here first.
        .on_before_exit({
            let app = app.clone();
            move || {
                crate::before_exit(&st);
                app.cleanup_before_exit();
            }
        })
        .build()
        .map_err(failed)?
        .check()
        .await
        .map_err(failed)?;
    let out = match &found {
        Some(u) => UpdateCheck::Ready {
            version: u.version.clone(),
            notes: u.body.clone().unwrap_or_default(),
        },
        None => UpdateCheck::UpToDate,
    };
    *guard(&pending.found) = found;
    Ok(out)
}

/// Downloads the update the last check found, checks its signature, installs it and restarts. Only
/// ever called from Install and restart.
#[tauri::command]
#[specta::specta]
pub async fn install_update(
    app: AppHandle,
    pending: State<'_, Pending>,
    on_event: Channel<InstallEvent>,
) -> Result<()> {
    app_set_up(&app)?;
    let installing = pending.begin()?;
    let update = guard(&pending.found)
        .clone()
        .ok_or_else(|| AppError::new("NoUpdate", NO_UPDATE))?;
    let mut got: u64 = 0;
    let bytes = update
        .download(
            |n, total| {
                got += n as u64;
                if let Some(t) = total.filter(|t| *t > 0) {
                    let percent = u8::try_from((got * 100 / t).min(100)).unwrap_or(100);
                    let _ = on_event.send(InstallEvent::Downloading { percent });
                }
            },
            || {},
        )
        .await
        .map_err(failed)?;
    let _ = on_event.send(InstallEvent::Verified);
    // `install` checks the signature again before it writes anything.
    tauri::async_runtime::spawn_blocking(move || update.install(bytes))
        .await
        .map_err(|e| AppError::new("Internal", e.to_string()))?
        .map_err(failed)?;
    let _ = on_event.send(InstallEvent::Restarting);
    // Installed: the flag stays set until the restart, so nothing installs again meanwhile.
    std::mem::forget(installing);
    // Through the event loop, so the app's exit cleanup runs (local shells, edits, the clipboard).
    app.request_restart();
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn shipped() -> serde_json::Value {
        let conf: serde_json::Value =
            serde_json::from_str(include_str!("../../tauri.conf.json")).unwrap();
        conf["plugins"]["updater"].clone()
    }

    /// The repository never holds a key: only the placeholder, which installs nothing.
    #[test]
    fn the_shipped_config_holds_the_placeholder_and_refuses_to_install() {
        let u = shipped();
        assert_eq!(u["pubkey"], PLACEHOLDER_PUBKEY);
        assert_eq!(u["requireSignedVersion"], true);
        assert!(u.get("dangerousInsecureTransportProtocol").is_none());
        assert!(u.get("allowDowngrades").is_none());
        let e = set_up(Some(&u)).unwrap_err();
        assert_eq!(e.kind, "NotSetUp");
        assert!(e.message.contains("can't install updates"), "{}", e.message);
    }

    #[test]
    fn a_second_install_is_refused_while_one_runs() {
        let p = Pending::default();
        let first = p.begin().unwrap();
        let e = p.begin().map(|_| ()).unwrap_err();
        assert_eq!(e.kind, "Busy");
        // Done or failed, the next Install and restart can start.
        drop(first);
        assert!(p.begin().is_ok());
    }

    #[test]
    fn the_placeholder_refuses_even_with_a_feed() {
        let u = serde_json::json!({
            "pubkey": PLACEHOLDER_PUBKEY,
            "endpoints": ["https://example.com/latest.json"],
        });
        assert_eq!(set_up(Some(&u)).unwrap_err().kind, "NotSetUp");
    }

    #[test]
    fn a_key_without_a_feed_or_no_config_refuses() {
        let no_feed = serde_json::json!({ "pubkey": "a-real-key", "endpoints": [] });
        assert!(set_up(Some(&no_feed)).is_err());
        assert!(set_up(Some(&serde_json::json!({ "pubkey": " " }))).is_err());
        assert!(set_up(None).is_err());
    }

    #[test]
    fn a_key_and_a_feed_are_set_up() {
        let u = serde_json::json!({
            "pubkey": "a-real-key",
            "endpoints": ["https://example.com/latest.json"],
        });
        assert!(set_up(Some(&u)).is_ok());
    }

    #[test]
    fn a_bad_signature_says_so() {
        let e = failed(tauri_plugin_updater::Error::MissingSignedVersion);
        assert_eq!(
            (e.kind.as_str(), e.message.as_str()),
            ("BadSignature", BAD_SIGNATURE)
        );
        assert_eq!(
            failed(tauri_plugin_updater::Error::ReleaseNotFound).kind,
            "Update"
        );
    }
}
