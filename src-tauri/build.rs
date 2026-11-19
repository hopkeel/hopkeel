/// Declaring the app's commands makes Tauri check every call against the capability ACL;
/// keep this list in step with `specta_builder` in `main.rs`.
const COMMANDS: &[&str] = &[
    "app_status",
    "setup",
    "unlock",
    "recover",
    "change_passphrase",
    "passphrase_age_days",
    "lock",
    "submit_unlock_code",
    "two_step_status",
    "begin_two_step_setup",
    "confirm_two_step_setup",
    "cancel_two_step_setup",
    "turn_off_two_step",
    "vault_info",
    "vault_load_errors",
    "import_ssh_config",
    "list_views",
    "save_view",
    "delete_view",
    "recent_hosts",
    "list_known_hosts",
    "delete_known_host",
    "list_hosts",
    "get_host",
    "save_host",
    "delete_host",
    "move_host",
    "get_folder_settings",
    "save_folder_settings",
    "list_identities",
    "get_identity",
    "save_identity",
    "list_snippets",
    "save_snippet",
    "delete_snippet",
    "totp_code",
    "set_totp",
    "set_totp_options",
    "remove_totp",
    "list_keys",
    "generate_key",
    "import_key",
    "import_ssh_dir",
    "public_key",
    "rename_key",
    "change_key_passphrase",
    "delete_key",
    "connect",
    "session_write",
    "session_resize",
    "session_ack",
    "session_close",
    "local_info",
    "open_local_session",
    "respond_prompt",
    "prompt_code",
];

fn main() {
    #[expect(
        clippy::expect_used,
        reason = "a build script reports failure by panicking"
    )]
    tauri_build::try_build(
        tauri_build::Attributes::new()
            .app_manifest(tauri_build::AppManifest::new().commands(COMMANDS)),
    )
    .expect("tauri build");
}
