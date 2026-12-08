#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod commands;
mod error;
mod menu;
mod registry;
mod state;
mod sync_service;
mod transfers;

#[cfg(test)]
mod storage_seam;

use commands::{
    activity, backup, changes, conflicts, devices, edit, env_clip, ext, grab, guac, hosts, invites,
    keys, links, local, members, nearby, outbox, prompt, refused, reset, rotation, run,
    run_on_connect, session, sftp, signing, snippets, sync, totp, tunnels, two_step, update, vault,
    vaults,
};
use tauri_specta::{collect_commands, Builder};

/// Every command the webview may call; `build.rs` lists the same names for the ACL.
fn specta_builder() -> Builder<tauri::Wry> {
    Builder::<tauri::Wry>::new()
        .commands(collect_commands![
            vault::app_status,
            vault::setup,
            vault::unlock,
            vault::recover,
            vault::recovery_devices,
            vault::change_passphrase,
            vault::passphrase_age_days,
            vault::lock,
            update::check_update,
            update::install_update,
            reset::reset_computer,
            reset::last_reset,
            reset::undo_reset,
            backup::list_backups,
            backup::back_up_now,
            backup::backup_running,
            backup::restore_backup,
            two_step::submit_unlock_code,
            two_step::two_step_status,
            two_step::begin_two_step_setup,
            two_step::confirm_two_step_setup,
            two_step::cancel_two_step_setup,
            two_step::turn_off_two_step,
            vault::vault_info,
            vault::vault_load_errors,
            vault::import_ssh_config,
            vault::list_views,
            vault::save_view,
            vault::delete_view,
            vault::recent_hosts,
            vault::list_known_hosts,
            vault::delete_known_host,
            hosts::list_hosts,
            hosts::get_host,
            hosts::save_host,
            hosts::delete_host,
            hosts::export_ssh_config,
            hosts::move_host,
            hosts::move_folder,
            hosts::rename_folder,
            hosts::check_folder_name,
            hosts::check_new_folder,
            env_clip::copy_env_value,
            hosts::delete_hosts,
            hosts::delete_folder,
            hosts::copy_entries,
            hosts::copy_to_vault,
            hosts::pending_moves,
            hosts::copy_destinations,
            hosts::finish_move,
            hosts::get_folder_settings,
            hosts::save_folder_settings,
            hosts::list_identities,
            hosts::get_identity,
            hosts::save_identity,
            snippets::list_snippets,
            snippets::save_snippet,
            snippets::delete_snippet,
            tunnels::list_tunnels,
            tunnels::save_tunnel,
            tunnels::delete_tunnel,
            tunnels::start_tunnel,
            tunnels::stop_tunnel,
            totp::totp_code,
            totp::set_totp,
            totp::set_totp_options,
            totp::remove_totp,
            keys::list_keys,
            keys::generate_key,
            keys::import_key,
            keys::import_ssh_dir,
            keys::public_key,
            keys::rename_key,
            keys::change_key_passphrase,
            keys::delete_key,
            session::connect,
            session::session_write,
            session::session_resize,
            session::session_ack,
            session::session_close,
            run_on_connect::run_on_connect,
            run_on_connect::trust_run_on_connect,
            session::start_output_save,
            session::stop_output_save,
            session::cancel_connect,
            sftp::sftp_open,
            sftp::sftp_close,
            sftp::sftp_list,
            sftp::sftp_stat,
            sftp::sftp_mkdir,
            sftp::sftp_rename,
            sftp::sftp_remove,
            sftp::sftp_chmod,
            sftp::sftp_upload,
            sftp::sftp_download,
            sftp::transfer_pause,
            sftp::transfer_resume,
            sftp::transfer_cancel,
            sftp::transfer_resolve,
            edit::sftp_edit,
            edit::sftp_edit_stop,
            local::local_info,
            local::open_local_session,
            prompt::respond_prompt,
            prompt::prompt_code,
            run::run_on_hosts,
            run::cancel_run,
            keys::install_key,
            keys::rotate_key,
            ext::ext_exec,
            vaults::list_vaults,
            vaults::add_team_vault,
            vaults::create_team_vault,
            vaults::set_personal_remote,
            vaults::remove_personal_remote,
            vaults::first_use,
            vaults::trust_first_use,
            vaults::cancel_vault_setup,
            vaults::remove_vault,
            vaults::token_moves,
            vaults::choose_token,
            vaults::vault_overview,
            vaults::vault_settings,
            vaults::put_vault_settings,
            sync::sync_now,
            sync::pause_sync,
            outbox::ready_to_send,
            outbox::send_changes,
            outbox::discard_waiting,
            outbox::first_secret,
            outbox::first_secret_done,
            outbox::set_send_review,
            refused::dismiss_refused,
            refused::preview_remove_refused,
            refused::remove_refused_changes,
            rotation::rotation_lists,
            rotation::mark_rotated,
            keys::remove_old_key,
            sync::resume_sync,
            sync::push_my_version,
            sync::discard_local_changes,
            sync::get_sync_settings,
            sync::put_sync_settings,
            members::list_members,
            changes::list_changes,
            changes::change_diff,
            changes::accept_up_to,
            changes::endorse_change,
            changes::keep_ignoring,
            conflicts::list_conflicts,
            conflicts::conflict_detail,
            conflicts::resolve_conflict,
            activity::list_activity,
            signing::commit_signing,
            members::set_member_role,
            members::rename_member,
            members::add_person,
            members::remove_person,
            members::export_my_keys,
            members::read_key_bundle,
            members::preview_replace_devices,
            members::replace_devices,
            members::my_keys,
            members::preview_remove,
            invites::read_invite,
            invites::create_invite,
            invites::list_invites,
            invites::revoke_invite,
            invites::approve_join,
            invites::join_vault,
            devices::list_devices,
            devices::regenerate_recovery,
            devices::pending_recovery_updates,
            devices::retry_recovery_update,
            devices::rename_device,
            devices::revoke_device,
            devices::preview_revoke_device,
            devices::start_pairing,
            devices::pairing_status,
            devices::confirm_pairing,
            devices::cancel_pairing,
            devices::find_pairing,
            devices::approve_pairing,
            devices::listed_team_vaults,
            devices::add_my_device,
            nearby::get_nearby_setting,
            nearby::put_nearby_setting,
            nearby::start_nearby,
            nearby::stop_nearby,
            links::pending_deep_link,
            guac::guac_servers,
            guac::guac_add_server,
            guac::guac_remove_server,
            guac::guac_set_server_options,
            guac::guac_sign_in,
            guac::guac_sign_out,
            guac::guac_connections,
            guac::guac_sign_in_method,
            guac::guac_cancel_sign_in,
            guac::guac_open,
            guac::guac_send,
            guac::guac_ack,
            guac::guac_close,
            grab::guac_grab_keyboard,
        ])
        // Not in any command signature, but the UI needs them: errors and the `prompt` event.
        .disable_serde_phases()
        .typ::<error::AppError>()
        .typ::<prompt::PromptRequest>()
        .typ::<state::RouteTarget>()
        .typ::<tunnels::TunnelStatus>()
        .typ::<vaults::VaultProgress>()
        .typ::<sync_service::SyncEvent>()
        .typ::<members::ReencryptEvent>()
        .typ::<invites::JoinEvent>()
        .typ::<devices::PairingEvent>()
        .typ::<nearby::NearbyEvent>()
        .typ::<vaults::RecoveryChangedEvent>()
        .typ::<links::LinkEvent>()
        .typ::<guac::GuacEvent>()
        .constant("PROMPT_EVENT", prompt::PROMPT_EVENT)
        .constant("MENU_SETTINGS_EVENT", menu::MENU_SETTINGS_EVENT)
        .constant("TUNNEL_EVENT", tunnels::TUNNEL_EVENT)
        .constant("VAULT_EVENT", vaults::VAULT_EVENT)
        .constant("VAULT_SETUP_STEPS", vaults::STEPS)
        .constant("SYNC_EVENT", sync_service::SYNC_EVENT)
        .constant("REENCRYPT_EVENT", members::REENCRYPT_EVENT)
        .constant("JOIN_EVENT", invites::JOIN_EVENT)
        .constant("PAIRING_EVENT", devices::PAIRING_EVENT)
        .constant("NEARBY_EVENT", nearby::NEARBY_EVENT)
        .constant("RECOVERY_EVENT", vaults::RECOVERY_EVENT)
        .constant("LINK_EVENT", links::LINK_EVENT)
        .constant("GUAC_EVENT", guac::GUAC_EVENT)
}

/// What the app does as it exits: on a normal exit, and before an update's installer ends it (Windows).
pub fn before_exit(state: &state::AppState) {
    state.end_local_shells();
    state.stop_edits();
    // A sealed value copied in the last 30 s does not outlive the app.
    env_clip::on_exit(&env_clip::SystemClip, &env_clip::PENDING);
}

fn main() {
    #[expect(
        clippy::expect_used,
        reason = "startup: with no data directory there is nowhere to keep the vault, and the panic says why"
    )]
    let root = dirs::data_dir()
        .expect("no data directory on this platform")
        .join("hopkeel");
    let mut app_state = state::AppState::new(root);
    if let Some(d) = hopkeel_core::crypto::KeyStore::default_dir() {
        app_state.paths.keys = d;
    }
    if let Some(c) = dirs::cache_dir() {
        app_state.paths.edit = c.join("hopkeel").join("edit");
        app_state.paths.guac_signin = c.join("hopkeel").join("guac-signin");
    }
    // A restore cut short (SS-R3) is finished or undone before anything reads the data folder.
    let _ = hopkeel_core::backup::recover(&app_state.paths.root);
    // Resets past their 7 days (SS-R2); one that can't be deleted waits for the next start.
    let _ = hopkeel_core::reset::sweep(&app_state.paths.root, commands::totp::unix_now());
    // Before anything can start an edit: copies a crashed run left behind.
    commands::edit::sweep(&app_state.paths.edit);
    // Sign-in window data from a crashed run, and of servers that don't stay signed in.
    let stale_stores =
        match hopkeel_core::guac::servers::Servers::in_dir(&app_state.paths.root).list() {
            Ok(list) => commands::guac::sweep(&app_state.paths.guac_signin, &list),
            Err(_) => vec![],
        };
    let state = std::sync::Arc::new(app_state);
    let builder = specta_builder();
    let forwarded = state.clone();
    let app = tauri::Builder::default();
    #[cfg(target_os = "macos")]
    let app = app
        .menu(menu::app_menu)
        .on_menu_event(|h, e| menu::on_menu(h, e.id().as_ref()));
    #[expect(
        clippy::expect_used,
        reason = "startup: if the Tauri runtime cannot start there is no app, and the panic says why"
    )]
    let app = app
        // First: a second launch exits here, its arguments forwarded to this window.
        .plugin(tauri_plugin_single_instance::init(
            move |app, argv, _cwd| {
                links::handle_args(&forwarded.links, &links::AppSink(app.clone()), &argv);
                if let Some(w) = tauri::Manager::get_webview_window(app, "main") {
                    let _ = w.unminimize();
                    let _ = w.set_focus();
                }
            },
        ))
        .plugin(tauri_plugin_deep_link::init())
        .plugin(tauri_plugin_dialog::init())
        .plugin(tauri_plugin_opener::init())
        .plugin(tauri_plugin_notification::init())
        .plugin(tauri_plugin_updater::Builder::new().build())
        .manage(state.clone())
        .manage(update::Pending::default())
        // A page load in the main window leaves no tab to read the remote desktop sessions
        // (a reload, a crash recovery): end them rather than hold them for acks that never come.
        .on_page_load(|w, p| {
            if w.label() == "main" && p.event() == tauri::webview::PageLoadEvent::Started {
                // No tab is left to let go of the keyboard.
                grab::release(tauri::Manager::app_handle(w));
                if let Some(st) = tauri::Manager::try_state::<std::sync::Arc<state::AppState>>(w) {
                    st.guac_close_all();
                }
            }
        })
        .invoke_handler(builder.invoke_handler())
        .build(tauri::generate_context!())
        .expect("error while building Hopkeel");
    links::listen(app.handle(), &state);
    grab::watch_webview(app.handle());
    commands::guac::forget_stores(app.handle(), stale_stores);
    let emitter: std::sync::Arc<dyn state::Emitter> =
        std::sync::Arc::new(session::AppEmitter(app.handle().clone()));
    tauri::async_runtime::spawn(sync_service::run(state.clone(), emitter.clone()));
    // Nothing is dropped at process exit, so local shells are ended here rather than left orphaned.
    app.run(move |_app, ev| match ev {
        tauri::RunEvent::Exit => before_exit(&state),
        tauri::RunEvent::WindowEvent {
            event: tauri::WindowEvent::Focused(true),
            ..
        } => sync_service::tick(&state, &emitter, sync_service::Trigger::Focus),
        // A remote desktop's keyboard grab never outlives the window's focus (M3b G7).
        tauri::RunEvent::WindowEvent {
            label,
            event: tauri::WindowEvent::Focused(false) | tauri::WindowEvent::Destroyed,
            ..
        } if label == "main" => grab::release(_app),
        _ => {}
    });
}

#[cfg(test)]
mod tests {
    /// Regenerates `ui/src/bindings.ts`; CI fails if the committed file differs.
    #[test]
    fn export_bindings() {
        let out = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../ui/src/bindings.ts");
        super::specta_builder()
            .export(specta_typescript::Typescript::default(), out)
            .expect("export bindings");
        let ts = std::fs::read_to_string(
            std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../ui/src/bindings.ts"),
        )
        .unwrap();
        assert!(
            ts.contains("onData: Channel<ArrayBuffer>"),
            "terminal bytes go raw"
        );
    }
}
