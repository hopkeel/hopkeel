//! OS-level keyboard capture for a remote desktop tab (M3b G7): while its display has focus and
//! captures the keyboard, the main window grabs the keyboard so the desktop's own shortcuts
//! (Super, Alt+Tab, the compositor's keys) reach the webview, and from there the remote.
//!
//! - **Linux:** a GDK seat grab with the keyboard capability only, on the main window's toplevel.
//!   On X11 that is an active keyboard grab. On Wayland GTK 3 turns a keyboard-only grab on a
//!   toplevel into the compositor's keyboard-shortcuts-inhibit protocol, where the compositor
//!   offers it (GNOME asks the user once); without it, the grab changes nothing.
//! - **Elsewhere:** nothing here; the webview's own capture stays (no safe OS-level grab).
//! - The grab is let go on every way out: the webview asks, the window loses focus, a page
//!   load in the main window, and lock. A dead webview must not hold the keyboard.
use tauri::AppHandle;

use crate::error::Result;

/// Grabs (`on`) or lets go of the keyboard for the main window. Returns whether it is grabbed
/// now: `false` on platforms without an OS-level grab, while the window isn't focused, or when
/// the system refused it (the webview's own capture still works).
#[tauri::command]
#[specta::specta]
pub async fn guac_grab_keyboard(app: AppHandle, on: bool) -> Result<bool> {
    imp::set(&app, on).await
}

/// Lets go of the keyboard, if this app grabbed it. Safe from any thread.
pub fn release(app: &AppHandle) {
    imp::release(app);
}

#[cfg(target_os = "linux")]
mod imp {
    use std::sync::atomic::{AtomicBool, Ordering};

    use gtk::gdk::prelude::*;
    use gtk::prelude::*;
    use tauri::{AppHandle, Manager};

    use crate::error::{AppError, Result};

    /// Whether this app holds the grab: only ours is let go, never a grab WebKit's own popups hold.
    static GRABBED: AtomicBool = AtomicBool::new(false);

    pub async fn set(app: &AppHandle, on: bool) -> Result<bool> {
        let (tx, rx) = tokio::sync::oneshot::channel();
        let handle = app.clone();
        app.run_on_main_thread(move || {
            // The receiver waits for this answer.
            let _ = tx.send(on_main(&handle, on));
        })
        .map_err(|e| AppError::new("Internal", e.to_string()))?;
        rx.await
            .map_err(|_| AppError::new("Internal", "the window didn't answer"))
    }

    pub fn release(app: &AppHandle) {
        if !GRABBED.load(Ordering::SeqCst) {
            return;
        }
        let handle = app.clone();
        // Best effort: an app that is shutting down has no main loop left to run it.
        let _ = app.run_on_main_thread(move || {
            let _ = on_main(&handle, false);
        });
    }

    /// GTK work, on the main thread only.
    fn on_main(app: &AppHandle, on: bool) -> bool {
        let Some(window) = app.get_webview_window("main") else {
            return false;
        };
        let Ok(gtk_window) = window.gtk_window() else {
            return false;
        };
        let Some(gdk_window) = gtk_window.window() else {
            return false;
        };
        let Some(seat) = gdk_window.display().default_seat() else {
            return false;
        };
        if !on {
            if GRABBED.swap(false, Ordering::SeqCst) {
                seat.ungrab();
            }
            return false;
        }
        // A window in the background never takes the keyboard from the app the user is in.
        if !gtk_window.is_active() {
            return false;
        }
        let status = seat.grab(
            &gdk_window,
            gtk::gdk::SeatCapabilities::KEYBOARD,
            false,
            None,
            None,
            None,
        );
        let ok = status == gtk::gdk::GrabStatus::Success;
        GRABBED.store(ok, Ordering::SeqCst);
        ok
    }
}

#[cfg(not(target_os = "linux"))]
mod imp {
    use tauri::AppHandle;

    use crate::error::Result;

    // shortcut: no OS-level grab on Windows and macOS (macOS needs an event tap and the
    // Accessibility permission); the webview's own capture stays. Recorded in deferred.md.
    pub async fn set(_app: &AppHandle, _on: bool) -> Result<bool> {
        Ok(false)
    }

    pub fn release(_app: &AppHandle) {}
}
