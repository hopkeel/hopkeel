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
//!   load in the main window, lock, the web process ending, and a lease the webview stops
//!   renewing (a hung page). A dead or stuck webview must not hold the keyboard.
use tauri::AppHandle;

use crate::error::Result;

/// Grabs (`on`) or lets go of the keyboard for the main window. Returns whether it is grabbed
/// now: `false` on platforms without an OS-level grab, while the window isn't focused, or when
/// the system refused it (the webview's own capture still works). While it wants the grab, the
/// webview asks again every 2 s (the UI's `LEASE_RENEW_MS`); a grab not renewed for 5 s is let go.
#[tauri::command]
#[specta::specta]
pub async fn guac_grab_keyboard(app: AppHandle, on: bool) -> Result<bool> {
    imp::set(&app, on).await
}

/// Lets go of the keyboard, if this app grabbed it (or is about to). Safe from any thread.
pub fn release(app: &AppHandle) {
    imp::release(app);
}

/// Lets go of the keyboard and leaves OS full screen when the main window's web process ends
/// (a crash or a kill): nothing in the page is left to do it.
pub fn watch_webview(app: &AppHandle) {
    imp::watch_webview(app);
}

#[cfg(target_os = "linux")]
mod imp {
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::{Mutex, PoisonError};
    use std::time::{Duration, Instant};

    use gtk::gdk::prelude::*;
    use gtk::prelude::*;
    use tauri::{AppHandle, Manager};

    use crate::error::{AppError, Result};

    /// A grab the webview doesn't renew in this long is let go: a hung page holds nothing.
    const LEASE: Duration = Duration::from_secs(5);

    /// When a held grab runs out unless the webview renews it. The clock is passed in, so the
    /// timing is tested without waiting.
    pub(super) struct Lease {
        until: Option<Instant>,
    }

    impl Lease {
        pub(super) const fn new() -> Self {
            Self { until: None }
        }
        pub(super) fn renew(&mut self, now: Instant) {
            self.until = Some(now + LEASE);
        }
        pub(super) fn end(&mut self) {
            self.until = None;
        }
        /// Whether the lease ran out by `now`: true once, then it is over.
        pub(super) fn lapsed(&mut self, now: Instant) -> bool {
            match self.until {
                Some(t) if now >= t => {
                    self.until = None;
                    true
                }
                _ => false,
            }
        }
    }

    /// Whether this app holds the grab: only ours is let go, never a grab WebKit's own popups hold.
    static GRABBED: AtomicBool = AtomicBool::new(false);
    static LEASED: Mutex<Lease> = Mutex::new(Lease::new());
    static WATCHING: AtomicBool = AtomicBool::new(false);

    fn lease<T>(f: impl FnOnce(&mut Lease) -> T) -> T {
        f(&mut LEASED.lock().unwrap_or_else(PoisonError::into_inner))
    }

    pub async fn set(app: &AppHandle, on: bool) -> Result<bool> {
        if on {
            lease(|l| l.renew(Instant::now()));
            watch_lease(app);
        } else {
            lease(Lease::end);
        }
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

    /// Always queued, even with no grab recorded yet: a grab already on its way to the main
    /// thread lands first (the main loop runs in order), and this undoes it.
    pub fn release(app: &AppHandle) {
        lease(Lease::end);
        let handle = app.clone();
        // Best effort: an app that is shutting down has no main loop left to run it.
        let _ = app.run_on_main_thread(move || {
            let _ = on_main(&handle, false);
        });
    }

    /// Once per run: lets go of a grab whose lease ran out. It runs off the main thread, so a
    /// hung web process can't stop it, and its release goes through GTK's main loop.
    fn watch_lease(app: &AppHandle) {
        if WATCHING.swap(true, Ordering::SeqCst) {
            return;
        }
        let app = app.clone();
        tauri::async_runtime::spawn(async move {
            loop {
                tokio::time::sleep(Duration::from_secs(1)).await;
                // A renewal landing between this lapse and the release is undone by it; the next
                // renewal (2 s) grabs again. Only after a stall of over 5 s (G7 review R2-3).
                if lease(|l| l.lapsed(Instant::now())) {
                    release(&app);
                }
            }
        });
    }

    pub fn watch_webview(app: &AppHandle) {
        let window = app.get_webview_window("main");
        // The main window comes from the config; without it the crash release is gone (R2-4).
        debug_assert!(window.is_some(), "no main window to watch");
        let Some(window) = window else {
            return;
        };
        let handle = app.clone();
        let _ = window.with_webview(move |pw| {
            use webkit2gtk::WebViewExt;
            pw.inner()
                .connect_web_process_terminated(move |view, _reason| {
                    release(&handle);
                    // On the main thread already: GTK directly, no round trip through the runtime.
                    if let Some(top) = view
                        .toplevel()
                        .and_then(|w| w.downcast::<gtk::Window>().ok())
                    {
                        top.unfullscreen();
                    }
                });
        });
    }

    /// Whether a grab (or a renewal) may be taken: a window in the background never takes the
    /// keyboard from the app the user is in. Whether a grab is already held never matters.
    pub(super) const fn may_grab(active: bool) -> bool {
        active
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
        let was = GRABBED.load(Ordering::SeqCst);
        if !may_grab(gtk_window.is_active()) {
            // A renewal of a held grab on a window gone to the background lets go of it.
            if after_grab(was, false).1 {
                GRABBED.store(false, Ordering::SeqCst);
                seat.ungrab();
            }
            return false;
        }
        // Every renewal grabs again (G7 review R2-2): GDK treats a grab on the same window as a
        // refresh, and one the system dropped by itself (unmapped, Wayland's restore keys) comes
        // back, so the answer, and the hint built on it, stay true.
        let status = seat.grab(
            &gdk_window,
            gtk::gdk::SeatCapabilities::KEYBOARD,
            false,
            None,
            None,
            None,
        );
        let ok = status == gtk::gdk::GrabStatus::Success;
        let (held, ungrab) = after_grab(was, ok);
        if ungrab {
            seat.ungrab();
        }
        GRABBED.store(held, Ordering::SeqCst);
        held
    }

    /// After a grab or renewal answered `ok`: whether this app holds the grab now, and whether to
    /// let go of the one it held (G7 review R3-1): a failed renewal must not forget a grab still
    /// in place, or no later release would undo it.
    pub(super) const fn after_grab(was: bool, ok: bool) -> (bool, bool) {
        (ok, was && !ok)
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        #[test]
        fn a_grab_not_renewed_in_five_seconds_runs_out_once() {
            let t0 = Instant::now();
            let s = Duration::from_secs;
            let mut l = Lease::new();
            assert!(!l.lapsed(t0 + s(60)), "no lease, nothing runs out");
            l.renew(t0);
            assert!(!l.lapsed(t0 + s(4)));
            // Renewed every 2 s, it never runs out.
            l.renew(t0 + s(2));
            l.renew(t0 + s(4));
            assert!(!l.lapsed(t0 + s(8)));
            // Renewals stop (a hung page): it runs out 5 s after the last one, and only once.
            assert!(l.lapsed(t0 + s(9)));
            assert!(!l.lapsed(t0 + s(10)));
            // Let go by the webview: nothing runs out later.
            l.renew(t0 + s(10));
            l.end();
            assert!(!l.lapsed(t0 + s(30)));
        }

        /// G7 review R3-1: a failed renewal lets go of the grab it held, and nothing else.
        #[test]
        fn a_failed_renewal_lets_go_of_the_grab_it_held() {
            // (held now, ungrab) for (held before, this grab succeeded)
            assert_eq!(after_grab(true, false), (false, true));
            assert_eq!(after_grab(true, true), (true, false));
            assert_eq!(after_grab(false, true), (true, false));
            assert_eq!(after_grab(false, false), (false, false));
            assert!(may_grab(true) && !may_grab(false));
        }

        #[test]
        fn the_renewal_interval_leaves_room_inside_the_lease() {
            // The UI's LEASE_RENEW_MS: two renewals fit in a lease, so one late call lets go of nothing.
            assert!(Duration::from_millis(2_000) * 2 < LEASE);
        }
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

    pub fn watch_webview(_app: &AppHandle) {}
}
