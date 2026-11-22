//! Sync commands (M3 Task 11): Sync now, pause and resume, the admin's "Push my version" after a
//! rewritten history (M3-R11), discarding local changes the vault refuses, and the global sync
//! settings. The rounds themselves are `sync_service`'s.
use std::sync::Arc;
use std::time::{SystemTime, UNIX_EPOCH};

use hopkeel_core::sync::{self as engine, SyncState};
use tauri::{AppHandle, State};

use super::session::AppEmitter;
use super::vaults::SyncStateDto;
use crate::error::{AppError, Result};
use crate::registry::Registry;
use crate::state::{blocking, parse_id, AppState, Emitter};
use crate::sync_service::{round, Op, SyncSettings};

impl AppState {
    /// Pauses or resumes sync for team vault `id` on this computer (device-local, M3-R13).
    pub fn set_paused(&self, vault_id: &str, paused: bool) -> Result<()> {
        let id = parse_id(vault_id)?;
        // Read, changed and saved under the state lock, as `put_vault_settings` does.
        self.with(|_| {
            let mut reg = Registry::load(&self.paths.registry)?;
            let e = reg
                .get_mut(id)
                .ok_or_else(|| AppError::invalid("only a team vault syncs"))?;
            e.paused = paused;
            reg.save(&self.paths.registry)
        })?;
        if !paused {
            self.sync.forget(id);
        }
        Ok(())
    }

    /// "Push my version" (M3-R11): needs `confirm`, an admin, sync not paused and a rewritten
    /// history (checked again inside the round).
    pub async fn push_my_version(
        self: &Arc<Self>,
        emitter: Arc<dyn Emitter>,
        vault_id: &str,
        confirm: bool,
    ) -> Result<SyncStateDto> {
        let id = parse_id(vault_id)?;
        if !confirm {
            return Err(AppError::invalid("confirm sending your version"));
        }
        // Refused before the round, so a refusal is the caller's error, not a notice.
        blocking(self, move |s| s.can_push_mine(id)).await?;
        round(self, emitter, id, Op::PushMine).await
    }

    /// Resets team vault `id` to its trusted head, dropping the local changes it refuses
    /// (`LocalChangesRefused`). They stay under `refs/hopkeel/discarded/<unix time>`: nothing is
    /// deleted. Returns that ref. Waits for no round: `Busy` while one runs.
    pub fn discard_local_changes(&self, vault_id: &str, confirm: bool) -> Result<String> {
        let id = parse_id(vault_id)?;
        if !confirm {
            return Err(AppError::invalid("confirm discarding your local changes"));
        }
        let _run = self
            .sync
            .begin(id)
            .ok_or_else(|| AppError::new("Busy", "this vault is syncing: try again"))?;
        let stamp = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |d| d.as_secs());
        self.with(|u| {
            let refused = u.vaults.get(id).is_some_and(|o| {
                matches!(
                    o.last.as_ref().map(|l| &l.state),
                    Some(SyncState::LocalChangesRefused { .. })
                )
            });
            if !refused {
                return Err(AppError::new(
                    "Conflict",
                    "only local changes the vault refuses can be discarded",
                ));
            }
            let o = u
                .vaults
                .get_mut(id)
                .ok_or_else(|| AppError::invalid("unknown vault"))?;
            let trust = o
                .trust
                .as_ref()
                .ok_or_else(|| AppError::invalid("not a team vault"))?;
            let r = engine::discard_local(&mut o.vault, trust, stamp)?.ok_or_else(|| {
                AppError::new("Conflict", "there are no local changes to discard")
            })?;
            o.last = None;
            Ok(r)
        })
    }
}

/// Syncs a team vault now (may prompt: the user started it). `Busy` while a round runs.
#[tauri::command]
#[specta::specta]
pub async fn sync_now(
    app: AppHandle,
    state: State<'_, Arc<AppState>>,
    vault_id: String,
) -> Result<SyncStateDto> {
    let id = parse_id(&vault_id)?;
    let emitter: Arc<dyn Emitter> = Arc::new(AppEmitter(app));
    round(state.inner(), emitter, id, Op::SyncNow).await
}

#[tauri::command]
#[specta::specta]
pub async fn pause_sync(state: State<'_, Arc<AppState>>, vault_id: String) -> Result<()> {
    blocking(state.inner(), move |s| s.set_paused(&vault_id, true)).await
}

/// Resumes sync; the next round starts within a second.
#[tauri::command]
#[specta::specta]
pub async fn resume_sync(state: State<'_, Arc<AppState>>, vault_id: String) -> Result<()> {
    blocking(state.inner(), move |s| s.set_paused(&vault_id, false)).await
}

/// "Push my version" (M3-R11): an admin, after confirming, force-pushes their trusted head over
/// a rewritten remote history, then syncs. Offered only on `HistoryRewritten`.
#[tauri::command]
#[specta::specta]
pub async fn push_my_version(
    app: AppHandle,
    state: State<'_, Arc<AppState>>,
    vault_id: String,
    confirm: bool,
) -> Result<SyncStateDto> {
    let emitter: Arc<dyn Emitter> = Arc::new(AppEmitter(app));
    state
        .inner()
        .push_my_version(emitter, &vault_id, confirm)
        .await
}

/// Drops the local changes a team vault refuses, keeping a recovery ref; returns its name.
#[tauri::command]
#[specta::specta]
pub async fn discard_local_changes(
    state: State<'_, Arc<AppState>>,
    vault_id: String,
    confirm: bool,
) -> Result<String> {
    blocking(state.inner(), move |s| {
        s.discard_local_changes(&vault_id, confirm)
    })
    .await
}

#[tauri::command]
#[specta::specta]
pub async fn get_sync_settings(state: State<'_, Arc<AppState>>) -> Result<SyncSettings> {
    Ok(state.sync.settings())
}

/// The UI holds the settings (device-local) and hands them over at startup and on change.
#[tauri::command]
#[specta::specta]
pub async fn put_sync_settings(
    state: State<'_, Arc<AppState>>,
    settings: SyncSettings,
) -> Result<()> {
    state.sync.set_settings(settings)
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicU32, Ordering};
    use std::sync::Mutex;

    use hopkeel_core::model::EntityId;
    use hopkeel_core::store::ChangeId;
    use hopkeel_core::verify::TrustState;

    use super::*;
    use crate::commands::prompt::PromptRequest;
    use crate::commands::vaults::tests::{app, bare, emitter, form};
    use crate::state::{guard, LastSync};
    use crate::sync_service::{SyncAction, SyncEvent};

    /// Counts prompts and keeps sync events.
    #[derive(Default)]
    struct Rec {
        prompts: AtomicU32,
        events: Mutex<Vec<SyncEvent>>,
    }

    impl Emitter for Rec {
        fn prompt(&self, _: &PromptRequest) {
            self.prompts.fetch_add(1, Ordering::SeqCst);
        }
        fn sync(&self, e: &SyncEvent) {
            guard(&self.events).push(e.clone());
        }
    }

    impl Rec {
        fn last(&self) -> SyncEvent {
            guard(&self.events).last().cloned().unwrap()
        }
        fn count(&self) -> usize {
            guard(&self.events).len()
        }
    }

    async fn team(s: &Arc<AppState>, url: &str) -> EntityId {
        let v = s
            .create_team_vault(emitter(), "Platform team".into(), form(url))
            .await
            .unwrap();
        parse_id(&v.id).unwrap()
    }

    fn git(dir: &std::path::Path, args: &[&str]) -> String {
        let out = std::process::Command::new("git")
            .arg("-C")
            .arg(dir)
            .args(args)
            .output()
            .unwrap();
        assert!(out.status.success(), "{out:?}");
        String::from_utf8(out.stdout).unwrap().trim().to_owned()
    }

    fn set_url(s: &AppState, id: EntityId, url: &str) {
        let mut reg = Registry::load(&s.paths.registry).unwrap();
        reg.get_mut(id).unwrap().url = url.into();
        reg.save(&s.paths.registry).unwrap();
    }

    /// Holds the next sync round once its vault is out: told on the first, released by the second.
    fn park(
        s: &AppState,
    ) -> (
        tokio::sync::oneshot::Receiver<()>,
        tokio::sync::oneshot::Sender<()>,
    ) {
        let (parked_tx, parked_rx) = tokio::sync::oneshot::channel();
        let (resume_tx, resume_rx) = tokio::sync::oneshot::channel();
        guard(&s.hooks.park_at).insert("sync", (parked_tx, resume_rx));
        (parked_rx, resume_tx)
    }

    fn head(s: &AppState, id: EntityId) -> (Option<ChangeId>, Option<ChangeId>) {
        s.with(|u| {
            let o = u.vaults.get(id).unwrap();
            Ok((
                o.vault.store().unwrap().head()?,
                o.trust.as_ref().unwrap().trusted_head.clone(),
            ))
        })
        .unwrap()
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn one_sync_at_a_time_per_vault() {
        let (_r, url) = bare();
        let (_d, s) = app().await;
        let id = team(&s, &url).await;
        let rec = Arc::new(Rec::default());
        let (parked, resume) = park(&s);
        let first = tokio::spawn({
            let (s, rec) = (s.clone(), rec.clone());
            async move { round(&s, rec, id, Op::Background).await }
        });
        parked.await.unwrap();
        let e = round(&s, rec.clone(), id, Op::SyncNow).await.unwrap_err();
        assert_eq!(e.kind, "Busy");
        let e = s.discard_local_changes(&id.to_string(), true).unwrap_err();
        assert_eq!(e.kind, "Busy");
        let e = s
            .push_my_version(rec.clone(), &id.to_string(), true)
            .await
            .unwrap_err();
        assert_eq!(e.kind, "Busy");
        resume.send(()).unwrap();
        assert_eq!(first.await.unwrap().unwrap(), SyncStateDto::UpToDate);
        assert_eq!(
            round(&s, rec.clone(), id, Op::SyncNow).await.unwrap(),
            SyncStateDto::UpToDate
        );
        assert_eq!(
            rec.count(),
            2,
            "one event per round, none for the refused ones"
        );
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn offline_is_not_an_error_notice() {
        let (r, url) = bare();
        let (_d, s) = app().await;
        let id = team(&s, &url).await;
        let rec = Arc::new(Rec::default());
        // The engine's path: the remote is gone.
        std::fs::remove_dir_all(r.path()).unwrap();
        assert_eq!(
            round(&s, rec.clone(), id, Op::Background).await.unwrap(),
            SyncStateDto::Offline { queued: 0 }
        );
        let e = rec.last();
        assert!(
            e.attention.is_none() && e.action.is_none() && e.detail.is_empty(),
            "{e:?}"
        );
        // The dial's path: nothing listens there. A local edit stays queued.
        set_url(&s, id, "ssh://git@127.0.0.1:1/v.git");
        s.save_host(crate::commands::vaults::tests::host(&id.to_string(), "db"))
            .unwrap();
        assert_eq!(
            round(&s, rec.clone(), id, Op::Background).await.unwrap(),
            SyncStateDto::Offline { queued: 1 }
        );
        let e = rec.last();
        assert!(
            e.attention.is_none() && e.action.is_none() && e.detail.is_empty(),
            "{e:?}"
        );
        assert_eq!(rec.prompts.load(Ordering::SeqCst), 0);
        assert_eq!(
            s.list_vaults().unwrap()[1].state,
            SyncStateDto::Offline { queued: 1 }
        );
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn paused_vault_never_syncs() {
        let (r, url) = bare();
        let (_d, s) = app().await;
        let id = team(&s, &url).await;
        let rec = Arc::new(Rec::default());
        s.set_paused(&id.to_string(), true).unwrap();
        // Were the network tried, the missing remote would make it Offline.
        std::fs::remove_dir_all(r.path()).unwrap();
        for op in [Op::Background, Op::SyncNow] {
            assert_eq!(
                round(&s, rec.clone(), id, op).await.unwrap(),
                SyncStateDto::Paused
            );
        }
        assert_eq!(
            rec.count(),
            1,
            "a background round of a paused vault says nothing"
        );
        assert_eq!(s.list_vaults().unwrap()[1].state, SyncStateDto::Paused);
        s.set_paused(&id.to_string(), false).unwrap();
        assert_eq!(
            round(&s, rec.clone(), id, Op::Background).await.unwrap(),
            SyncStateDto::Offline { queued: 0 }
        );
        assert!(s.set_paused(&EntityId::new().to_string(), true).is_err());
    }

    /// A background round meets an unknown git host key: refused without a prompt, nothing
    /// pinned, and a "Sign in to sync" action item. Sync now asks.
    #[tokio::test(flavor = "multi_thread")]
    async fn background_sync_never_prompts_posts_action_notice() {
        use crate::commands::session::tests::{live, AutoAnswer};
        if !live() {
            return;
        }
        let (_r, url) = bare();
        let (_d, s) = app().await;
        let id = team(&s, &url).await;
        set_url(&s, id, "ssh://git@127.0.0.1:2201/home/git/vault.git");
        let rec = Arc::new(Rec::default());
        let e = round(&s, rec.clone(), id, Op::Background)
            .await
            .unwrap_err();
        assert_eq!(e.kind, "HostKeyRejected", "{e:?}");
        let ev = rec.last();
        assert_eq!(
            (ev.action, ev.detail.as_str()),
            (Some(SyncAction::SignIn), "Sign in to sync Platform team")
        );
        assert_eq!(
            ev.attention,
            Some(crate::sync_service::SyncAttention::SignIn)
        );
        assert_eq!(
            s.list_vaults().unwrap()[1].attention,
            Some(crate::sync_service::SyncAttention::SignIn)
        );
        assert_eq!(rec.prompts.load(Ordering::SeqCst), 0);
        let pins = s
            .with(|u| Ok(u.vaults.personal().known_hosts().count()))
            .unwrap();
        assert_eq!(pins, 0);
        assert_eq!(s.list_vaults().unwrap().len(), 2, "the vault is back");
        // Sync now may ask (whatever the agent then does).
        let auto = Arc::new(AutoAnswer {
            pending: s.prompts.clone(),
            host_key_prompts: Default::default(),
        });
        let _ = round(&s, auto.clone(), id, Op::SyncNow).await;
        assert_eq!(auto.host_key_prompts.load(Ordering::SeqCst), 1);
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn push_my_version_requires_admin_and_confirm_and_resets_pending_after_success() {
        let (r, url) = bare();
        let bare_dir = std::path::PathBuf::from(&url);
        let (_d, s) = app().await;
        let id = team(&s, &url).await;
        let rec = Arc::new(Rec::default());
        let (_, old) = head(&s, id);
        s.save_host(crate::commands::vaults::tests::host(&id.to_string(), "db"))
            .unwrap();
        round(&s, rec.clone(), id, Op::SyncNow).await.unwrap();
        // The pushed change becomes the trusted head when it comes back.
        round(&s, rec.clone(), id, Op::SyncNow).await.unwrap();
        let (_, mine) = head(&s, id);
        assert_ne!(mine, old);
        let vid = id.to_string();
        let e = s
            .push_my_version(rec.clone(), &vid, false)
            .await
            .unwrap_err();
        assert_eq!(e.kind, "InvalidInput");
        let e = s
            .push_my_version(rec.clone(), &vid, true)
            .await
            .unwrap_err();
        assert_eq!(e.kind, "Conflict", "not offered unless rewritten: {e:?}");
        let events = rec.count();
        // A member who is not an admin (here: not a member at all) is refused.
        let (_d2, b) = app().await;
        let f = b.add_team_vault(emitter(), form(&url)).await.unwrap();
        b.trust_first_use(f.vault_id.clone()).unwrap();
        let e = b
            .push_my_version(rec.clone(), &vid, true)
            .await
            .unwrap_err();
        assert_eq!(e.kind, "Forbidden", "{e:?}");
        assert_eq!(
            rec.count(),
            events,
            "a refusal is the caller's error, not a notice"
        );
        // The remote is rolled back.
        let old = old.unwrap();
        git(&bare_dir, &["update-ref", "refs/heads/main", &old.0]);
        assert_eq!(
            round(&s, rec.clone(), id, Op::SyncNow).await.unwrap(),
            SyncStateDto::HistoryRewritten
        );
        s.with(|u| {
            let o = u.vaults.get_mut(id).unwrap();
            o.trust.as_mut().unwrap().pending_policy = vec![ChangeId("ef".repeat(20))];
            Ok(())
        })
        .unwrap();
        // Paused: refused, nothing pushed.
        s.set_paused(&vid, true).unwrap();
        let e = s
            .push_my_version(rec.clone(), &vid, true)
            .await
            .unwrap_err();
        assert_eq!(e.kind, "Paused");
        s.set_paused(&vid, false).unwrap();
        assert_eq!(git(&bare_dir, &["rev-parse", "refs/heads/main"]), old.0);
        assert_eq!(
            s.push_my_version(rec.clone(), &vid, true).await.unwrap(),
            SyncStateDto::UpToDate
        );
        let mine = mine.unwrap();
        assert_eq!(git(&bare_dir, &["rev-parse", "refs/heads/main"]), mine.0);
        let saved = TrustState::load(&s.paths.trust, id).unwrap();
        assert!(saved.pending_policy.is_empty());
        assert_eq!(saved.trusted_head, Some(mine));
        drop(r);
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn discard_keeps_a_recovery_ref() {
        let (_r, url) = bare();
        let (_d, s) = app().await;
        let id = team(&s, &url).await;
        let vid = id.to_string();
        s.save_host(crate::commands::vaults::tests::host(&vid, "db"))
            .unwrap();
        let (local, trusted) = head(&s, id);
        let e = s.discard_local_changes(&vid, true).unwrap_err();
        assert_eq!(e.kind, "Conflict", "only refused changes: {e:?}");
        s.with(|u| {
            u.vaults.set_last(
                id,
                LastSync {
                    state: SyncState::LocalChangesRefused {
                        count: 1,
                        reason: "x".into(),
                    },
                    unverified: 0,
                },
            );
            Ok(())
        })
        .unwrap();
        let e = s.discard_local_changes(&vid, false).unwrap_err();
        assert_eq!(e.kind, "InvalidInput");
        let r = s.discard_local_changes(&vid, true).unwrap();
        assert!(r.starts_with("refs/hopkeel/discarded/"), "{r}");
        let clone = s.paths.teams.join(&vid);
        assert_eq!(Some(ChangeId(git(&clone, &["rev-parse", &r]))), local);
        assert_eq!(head(&s, id).0, trusted);
        let hosts = s.with(|u| Ok(u.vaults.vault(id)?.hosts().count())).unwrap();
        assert_eq!(hosts, 0, "the vault reloaded");
        assert_eq!(s.list_vaults().unwrap()[1].state, SyncStateDto::NotSynced);
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn remove_during_sync_is_not_resurrected() {
        let (_r, url) = bare();
        let (_d, s) = app().await;
        let id = team(&s, &url).await;
        let rec = Arc::new(Rec::default());
        let (parked, resume) = park(&s);
        let first = tokio::spawn({
            let s = s.clone();
            let rec = rec.clone();
            async move { round(&s, rec, id, Op::Background).await }
        });
        parked.await.unwrap();
        s.remove_vault(id.to_string()).unwrap();
        assert_eq!(s.list_vaults().unwrap().len(), 1);
        assert!(s.remove_vault(id.to_string()).is_err(), "removed once");
        resume.send(()).unwrap();
        assert_eq!(first.await.unwrap().unwrap_err().kind, "Removed");
        assert_eq!(s.list_vaults().unwrap().len(), 1, "not put back");
        assert_eq!(rec.count(), 0, "a removal is no error notice");
        assert!(!s.paths.teams.join(id.to_string()).exists());
        assert!(!s.paths.trust.join(format!("{id}.toml")).exists());
        assert!(Registry::load(&s.paths.registry).unwrap().get(id).is_none());
        s.lock().await.unwrap();
        s.unlock("correct horse battery".into()).unwrap();
        assert_eq!(s.list_vaults().unwrap().len(), 1);
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn empty_registry_file_sweeps_nothing() {
        let (_r, url) = bare();
        let (_d, s) = app().await;
        let id = team(&s, &url).await;
        Registry::default().save(&s.paths.registry).unwrap();
        assert!(s.paths.registry.exists());
        s.lock().await.unwrap();
        s.unlock("correct horse battery".into()).unwrap();
        assert!(
            s.paths.teams.join(id.to_string()).exists(),
            "the clone is kept"
        );
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn local_changes_mark_only_team_vaults_and_a_round_marks_nothing() {
        let (r, url) = bare();
        let (_d, s) = app().await;
        let id = team(&s, &url).await;
        let changed = || s.with(|u| Ok(u.vaults.take_changed())).unwrap();
        let _ = changed();
        s.with(|u| {
            u.vaults.vault_mut(id)?;
            Ok(())
        })
        .unwrap();
        assert!(changed().is_empty(), "handing a vault out is no write");
        s.save_host(crate::commands::vaults::tests::host(&id.to_string(), "db"))
            .unwrap();
        assert_eq!(changed(), vec![id]);
        s.save_host(crate::commands::vaults::tests::host(
            &crate::state::test_support::pv(&s),
            "mine",
        ))
        .unwrap();
        assert!(changed().is_empty(), "the personal vault does not sync");
        round(&s, emitter(), id, Op::Background).await.unwrap();
        assert!(changed().is_empty(), "a round never triggers another");
        std::fs::remove_dir_all(r.path()).unwrap();
        set_url(&s, id, "ssh://git@127.0.0.1:1/v.git");
        round(&s, emitter(), id, Op::Background).await.unwrap();
        assert!(changed().is_empty(), "nor does an offline one");
    }

    fn set_auth(s: &AppState, id: EntityId, url: &str, auth: crate::registry::Auth) {
        let mut reg = Registry::load(&s.paths.registry).unwrap();
        let e = reg.get_mut(id).unwrap();
        e.url = url.into();
        e.auth = auth;
        reg.save(&s.paths.registry).unwrap();
    }

    /// A background round never runs the credential helper: with nothing held from a Sync now it
    /// asks the user to sign in (shown by `list_vaults` too), before any network; with a held
    /// credential it signs in with that. Lock forgets it.
    #[tokio::test(flavor = "multi_thread")]
    async fn background_helper_round_never_runs_the_helper() {
        use crate::sync_service::SyncAttention;
        use hopkeel_core::sync::transport::Credential;
        let (_r, url) = bare();
        let (_d, s) = app().await;
        let id = team(&s, &url).await;
        // Nothing listens here: a dial would come back Offline, not sign-in.
        let https = "https://127.0.0.1:1/team/v.git";
        set_auth(&s, id, https, crate::registry::Auth::CredentialHelper);
        let rec = Arc::new(Rec::default());
        let e = round(&s, rec.clone(), id, Op::Background)
            .await
            .unwrap_err();
        assert_eq!(e.kind, "AuthFailed", "{e:?}");
        let ev = rec.last();
        assert_eq!(ev.action, Some(SyncAction::SignIn));
        assert_eq!(ev.attention, Some(SyncAttention::SignIn));
        let listed = s.list_vaults().unwrap();
        assert_eq!(listed[1].attention, Some(SyncAttention::SignIn));
        // Held from an earlier user-started round: used as a token, the helper never runs.
        s.helper_slot(id)
            .lock()
            .unwrap()
            .replace(("u".into(), "p".into()));
        let ctx = s
            .transport(
                rec.clone(),
                https,
                &crate::commands::vaults::Signin::CredentialHelper,
                None,
                false,
                &s.helper_slot(id),
            )
            .await
            .unwrap();
        let Some(Credential::Token { user, token }) = ctx.https.map(|h| h.cred) else {
            panic!("a held credential signs in as a token");
        };
        assert_eq!(
            (user.as_str(), secrecy::ExposeSecret::expose_secret(&token)),
            ("u", "p")
        );
        // An unreachable remote with a held credential is Offline, and clears the sign-in.
        assert_eq!(
            round(&s, rec.clone(), id, Op::Background).await.unwrap(),
            SyncStateDto::Offline { queued: 0 }
        );
        assert_eq!(s.list_vaults().unwrap()[1].attention, None);
        s.lock().await.unwrap();
        assert!(
            guard(&s.helper_creds).is_empty(),
            "lock forgets held credentials"
        );
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_failed_round_is_kept_for_list_vaults() {
        use crate::sync_service::SyncAttention;
        let (_r, url) = bare();
        let (_d, s) = app().await;
        let id = team(&s, &url).await;
        let rec = Arc::new(Rec::default());
        // A URL that does not parse: an error, not offline.
        set_url(&s, id, "ssh:///v.git");
        let e = round(&s, rec.clone(), id, Op::Background).await;
        let att = s.list_vaults().unwrap()[1].attention.clone();
        match e {
            Err(e) => assert_eq!(
                att,
                Some(SyncAttention::Error {
                    kind: e.kind.clone(),
                    message: e.message.clone()
                })
            ),
            Ok(st) => panic!("expected a failure, got {st:?}"),
        }
        assert_eq!(rec.last().attention, att);
    }
}
