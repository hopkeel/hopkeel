//! macOS application menu: Tauri's `Menu::default` minus its two Close Window items. Their ⌘W
//! (`performClose:`) would close the window, and every session with it, before the webview saw
//! the key; in Hopkeel ⌘W closes the active tab. Linux and Windows install no menu. The app menu
//! also has Settings… ⌘, (F5), sent to the page as [`MENU_SETTINGS_EVENT`].

use tauri::menu::{AboutMetadata, Menu, MenuItem, PredefinedMenuItem, Submenu};
use tauri::{AppHandle, Emitter, Runtime};

/// The app menu's Settings… item: its id, and the event the page opens Settings on (only while unlocked).
pub const MENU_SETTINGS_EVENT: &str = "menu-settings";

/// Sends the page the menu items it acts on.
#[cfg_attr(
    not(target_os = "macos"),
    expect(dead_code, reason = "only macOS installs a menu")
)]
pub fn on_menu<R: Runtime>(h: &AppHandle<R>, id: &str) {
    if id == MENU_SETTINGS_EVENT {
        let _ = h.emit(MENU_SETTINGS_EVENT, ());
    }
}

/// Mirrors tauri 2.12 `Menu::default` on macOS: app, Edit, View and Window submenus. The File
/// submenu (only Close Window there) and the empty Help submenu are dropped.
#[cfg_attr(
    not(target_os = "macos"),
    expect(
        dead_code,
        reason = "only macOS installs it; compiled everywhere so every CI build checks it"
    )
)]
pub fn app_menu<R: Runtime>(h: &AppHandle<R>) -> tauri::Result<Menu<R>> {
    let pkg = h.package_info();
    let about = AboutMetadata {
        name: Some(pkg.name.clone()),
        version: Some(pkg.version.to_string()),
        copyright: h.config().bundle.copyright.clone(),
        authors: h.config().bundle.publisher.clone().map(|p| vec![p]),
        ..Default::default()
    };
    Menu::with_items(
        h,
        &[
            &Submenu::with_items(
                h,
                pkg.name.clone(),
                true,
                &[
                    &PredefinedMenuItem::about(h, None, Some(about))?,
                    &PredefinedMenuItem::separator(h)?,
                    &MenuItem::with_id(
                        h,
                        MENU_SETTINGS_EVENT,
                        "Settings…",
                        true,
                        Some("CmdOrCtrl+,"),
                    )?,
                    &PredefinedMenuItem::separator(h)?,
                    &PredefinedMenuItem::services(h, None)?,
                    &PredefinedMenuItem::separator(h)?,
                    &PredefinedMenuItem::hide(h, None)?,
                    &PredefinedMenuItem::hide_others(h, None)?,
                    &PredefinedMenuItem::separator(h)?,
                    &PredefinedMenuItem::quit(h, None)?,
                ],
            )?,
            &Submenu::with_items(
                h,
                "Edit",
                true,
                &[
                    &PredefinedMenuItem::undo(h, None)?,
                    &PredefinedMenuItem::redo(h, None)?,
                    &PredefinedMenuItem::separator(h)?,
                    &PredefinedMenuItem::cut(h, None)?,
                    &PredefinedMenuItem::copy(h, None)?,
                    &PredefinedMenuItem::paste(h, None)?,
                    &PredefinedMenuItem::select_all(h, None)?,
                ],
            )?,
            &Submenu::with_items(
                h,
                "View",
                true,
                &[&PredefinedMenuItem::fullscreen(h, None)?],
            )?,
            &Submenu::with_items(
                h,
                "Window",
                true,
                &[
                    &PredefinedMenuItem::minimize(h, None)?,
                    &PredefinedMenuItem::maximize(h, None)?,
                ],
            )?,
        ],
    )
}
