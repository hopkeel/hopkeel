//! Tauri commands, split by area. Each `#[tauri::command]` is a thin wrapper over an
//! `AppState` method so tests can call the logic without an `AppHandle`.
pub mod activity;
pub mod changes;
pub mod conflicts;
pub mod devices;
pub mod edit;
pub mod env_clip;
pub mod ext;
pub mod hosts;
pub mod invites;
pub mod keys;
pub mod links;
pub mod local;
pub mod members;
pub mod nearby;
pub mod prompt;
pub mod run;
pub mod session;
pub mod sftp;
pub mod signing;
pub mod snippets;
pub mod sync;
pub mod totp;
pub mod tunnels;
pub mod two_step;
pub mod vault;
pub mod vaults;
