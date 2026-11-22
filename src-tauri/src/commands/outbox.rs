//! Owner R2, one vault in view: the safety steps. Ready to send (a team vault's changes that add
//! or change a secret, or every change with "Ask before sending changes", wait here until sent),
//! the first-secret confirm (asked once per vault on this device, naming who can open it from the
//! team's verified policy only), and the two per-vault rules in Vault settings. Everything goes
//! through the open `Vault` and the engine (`hopkeel_core::sync::outbox`): no store calls here.
use std::sync::Arc;
use std::time::{SystemTime, UNIX_EPOCH};

use hopkeel_core::change::summary::describe;
use hopkeel_core::model::FolderPath;
use hopkeel_core::sync::outbox;
use hopkeel_core::verify::TeamView;
use serde::Serialize;
use specta::Type;
use tauri::{AppHandle, State};

use super::changes::change_id;
use super::session::AppEmitter;
use super::vaults::SyncStateDto;
use crate::error::{AppError, Result};
use crate::registry::Registry;
use crate::state::{blocking, parse_id, AppState, Emitter};
use crate::sync_service::{round, Op};

/// One change waiting to be sent, in words ("You added key deploy").
#[derive(Debug, Clone, Serialize, Type)]
pub struct OutgoingDto {
    /// Opaque change id: View diff, Discard and Send name it.
    pub id: String,
    pub text: String,
    /// Its files in words, when the text doesn't say it all ("port 22 → 2222 · tags + #db").
    pub detail: Option<String>,
}

/// The first-secret confirm for a team vault (owner R2 D2).
#[derive(Debug, Clone, Serialize, Type)]
pub struct FirstSecretDto {
    pub vault: String,
    /// Who else can open it, by name, from the team's verified policy. None: they can't be named
    /// from what the team has verified now (the confirm says so instead of guessing).
    pub names: Option<Vec<String>>,
}

const MAX_DETAIL: usize = 3;

fn stamp() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs())
}

impl AppState {
    /// The registry entry's flags for team vault `id`; `InvalidInput` for any other vault.
    fn team_entry(&self, id: hopkeel_core::model::EntityId) -> Result<crate::registry::Entry> {
        Registry::load(&self.paths.registry)?
            .get(id)
            .cloned()
            .ok_or_else(|| AppError::invalid("only a team vault has this"))
    }

    /// Team vault `vault_id`'s waiting changes, oldest first, in words.
    pub fn ready_to_send(&self, vault_id: &str) -> Result<Vec<OutgoingDto>> {
        let id = parse_id(vault_id)?;
        let ask = self.team_entry(id)?.ask_before_sending;
        self.with(|u| {
            let o = u.vaults.get_mut(id).ok_or_else(|| self.vault_missing(id))?;
            o.vault.set_hold_all(ask);
            let rows = outbox::waiting(&o.vault, &*u.keys)?;
            let (Some(st), Some(trust)) = (o.vault.store(), o.trust.as_ref()) else {
                return Ok(vec![]);
            };
            let view = TeamView::new(st, trust);
            Ok(rows
                .into_iter()
                .map(|c| {
                    let g = describe(st, &c, &view).ok().flatten();
                    let (text, detail) = match g {
                        Some(g) => {
                            let what = g.text.strip_prefix(&g.who).unwrap_or(&g.text).trim();
                            let items: Vec<String> = g
                                .items
                                .iter()
                                .take(MAX_DETAIL)
                                .map(|i| i.text.clone())
                                .collect();
                            (
                                format!("You {what}"),
                                (!items.is_empty()).then(|| items.join(" \u{b7} ")),
                            )
                        }
                        None => ("You made a change".to_owned(), None),
                    };
                    OutgoingDto {
                        id: c.0,
                        text,
                        detail,
                    }
                })
                .collect())
        })
    }

    /// Sends waiting change `upto` (and every one beneath it: history is a line), then syncs now.
    /// `Busy` while a round runs.
    pub async fn send_changes(
        self: &Arc<Self>,
        emitter: Arc<dyn Emitter>,
        vault_id: &str,
        upto: &str,
    ) -> Result<SyncStateDto> {
        let id = parse_id(vault_id)?;
        let c = change_id(upto)?;
        blocking(self, move |s| {
            let ask = s.team_entry(id)?.ask_before_sending;
            s.with(|u| {
                let o = u.vaults.get_mut(id).ok_or_else(|| s.vault_missing(id))?;
                o.vault.set_hold_all(ask);
                Ok(outbox::release(&mut o.vault, &*u.keys, &c)?)
            })
        })
        .await?;
        round(self, emitter, id, Op::SyncNow).await
    }

    /// Drops waiting change `change` (and what was made on top of it) from this device; a
    /// recovery ref keeps it. `Busy` while a round runs.
    pub fn discard_waiting(&self, vault_id: &str, change: &str) -> Result<()> {
        let id = parse_id(vault_id)?;
        let c = change_id(change)?;
        let ask = self.team_entry(id)?.ask_before_sending;
        let _run = self
            .sync
            .begin(id)
            .ok_or_else(|| AppError::new("Busy", "this vault is syncing: try again"))?;
        self.with(|u| {
            let o = u.vaults.get_mut(id).ok_or_else(|| self.vault_missing(id))?;
            o.vault.set_hold_all(ask);
            outbox::discard(&mut o.vault, &*u.keys, &c, stamp())?;
            Ok(())
        })
    }

    /// The first-secret confirm to show before saving a key or password into vault `vault_id`
    /// (for a host in `folder`, when given); None when there is nothing to ask: not a team vault,
    /// or answered on this device before.
    pub fn first_secret(
        &self,
        vault_id: &str,
        folder: Option<Vec<String>>,
    ) -> Result<Option<FirstSecretDto>> {
        let id = parse_id(vault_id)?;
        let area = match folder {
            Some(f) if !f.is_empty() => Some(format!(
                "{}/",
                FolderPath::new(f)
                    .map_err(|_| AppError::invalid("not a folder"))?
                    .segments()
                    .join("/")
            )),
            _ => None,
        };
        let Some(e) = Registry::load(&self.paths.registry)?.get(id).cloned() else {
            return Ok(None);
        };
        if e.first_secret_ok {
            return Ok(None);
        }
        self.with(|u| {
            let o = u.vaults.get(id).ok_or_else(|| self.vault_missing(id))?;
            let Some(trust) = o.trust.as_ref() else {
                return Ok(None);
            };
            Ok(Some(FirstSecretDto {
                vault: o.vault.name().to_owned(),
                names: outbox::secret_readers(&o.vault, trust, &*u.keys, area.as_deref()),
            }))
        })
    }

    /// The first-secret confirm was answered with Save: not asked again for this vault here.
    pub fn first_secret_done(&self, vault_id: &str) -> Result<()> {
        let id = parse_id(vault_id)?;
        self.with(|_| {
            let mut reg = Registry::load(&self.paths.registry)?;
            let e = reg
                .get_mut(id)
                .ok_or_else(|| AppError::invalid("only a team vault has this"))?;
            e.first_secret_ok = true;
            reg.save(&self.paths.registry)
        })
    }

    /// "Ask before sending changes" for team vault `vault_id` on this device.
    pub fn set_send_review(&self, vault_id: &str, ask: bool) -> Result<()> {
        let id = parse_id(vault_id)?;
        self.with(|u| {
            let mut reg = Registry::load(&self.paths.registry)?;
            let e = reg
                .get_mut(id)
                .ok_or_else(|| AppError::invalid("only a team vault has this"))?;
            e.ask_before_sending = ask;
            reg.save(&self.paths.registry)?;
            if let Some(o) = u.vaults.get_mut(id) {
                o.vault.set_hold_all(ask);
            }
            Ok(())
        })
    }

    /// The team rule "Only admins can add keys and passwords" (admins only; a signed change,
    /// sent by the next sync).
    pub fn set_admin_only_secrets(&self, vault_id: &str, on: bool) -> Result<()> {
        let id = parse_id(vault_id)?;
        self.team_entry(id)?;
        self.with(|u| {
            u.vaults
                .get_mut(id)
                .ok_or_else(|| self.vault_missing(id))?
                .vault
                .put_admin_only_secrets(on)?;
            Ok(())
        })
    }
}

#[tauri::command]
#[specta::specta]
pub async fn ready_to_send(
    state: State<'_, Arc<AppState>>,
    vault_id: String,
) -> Result<Vec<OutgoingDto>> {
    blocking(state.inner(), move |s| s.ready_to_send(&vault_id)).await
}

/// Sends `upto` and everything waiting beneath it, then syncs (may prompt: the user asked).
#[tauri::command]
#[specta::specta]
pub async fn send_changes(
    app: AppHandle,
    state: State<'_, Arc<AppState>>,
    vault_id: String,
    upto: String,
) -> Result<SyncStateDto> {
    let emitter: Arc<dyn Emitter> = Arc::new(AppEmitter(app));
    state.inner().send_changes(emitter, &vault_id, &upto).await
}

#[tauri::command]
#[specta::specta]
pub async fn discard_waiting(
    state: State<'_, Arc<AppState>>,
    vault_id: String,
    change_id: String,
) -> Result<()> {
    blocking(state.inner(), move |s| {
        s.discard_waiting(&vault_id, &change_id)
    })
    .await
}

#[tauri::command]
#[specta::specta]
pub async fn first_secret(
    state: State<'_, Arc<AppState>>,
    vault_id: String,
    folder: Option<Vec<String>>,
) -> Result<Option<FirstSecretDto>> {
    blocking(state.inner(), move |s| s.first_secret(&vault_id, folder)).await
}

#[tauri::command]
#[specta::specta]
pub async fn first_secret_done(state: State<'_, Arc<AppState>>, vault_id: String) -> Result<()> {
    blocking(state.inner(), move |s| s.first_secret_done(&vault_id)).await
}

#[tauri::command]
#[specta::specta]
pub async fn set_send_review(
    state: State<'_, Arc<AppState>>,
    vault_id: String,
    ask: bool,
) -> Result<()> {
    blocking(state.inner(), move |s| s.set_send_review(&vault_id, ask)).await
}

#[tauri::command]
#[specta::specta]
pub async fn set_admin_only_secrets(
    state: State<'_, Arc<AppState>>,
    vault_id: String,
    on: bool,
) -> Result<()> {
    blocking(state.inner(), move |s| {
        s.set_admin_only_secrets(&vault_id, on)
    })
    .await
}

#[cfg(test)]
mod tests {
    use hopkeel_core::model::EntityId;
    use secrecy::SecretString;

    use super::*;
    use crate::commands::vaults::tests::{app, bare, emitter, form};
    use crate::state::guard;

    async fn team(s: &Arc<AppState>, url: &str) -> EntityId {
        let v = s
            .create_team_vault(emitter(), "Platform team".into(), form(url))
            .await
            .unwrap();
        parse_id(&v.id).unwrap()
    }

    /// The remote's main, read with the command-line tool.
    fn remote_main(url: &str) -> String {
        let out = std::process::Command::new("git")
            .args(["--git-dir", url, "rev-parse", "main"])
            .output()
            .unwrap();
        String::from_utf8(out.stdout).unwrap().trim().to_owned()
    }

    fn put_secret(s: &AppState, id: EntityId) {
        s.with(|u| {
            let to = [u.keys.device_recipient(), u.keys.recovery_recipient()];
            u.vaults
                .vault_mut(id)?
                .put_secret(SecretString::from("pw"), &to)?;
            Ok(())
        })
        .unwrap();
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn first_secret_confirm_once_per_vault_device_names_from_teamview() {
        let (_r, url) = bare();
        let (_d, s) = app().await;
        let id = team(&s, &url).await;
        let vid = id.to_string();
        // Personal: never asked.
        let personal = s
            .with(|u| Ok(u.vaults.personal().id().to_string()))
            .unwrap();
        assert!(s.first_secret(&personal, None).unwrap().is_none());
        round(&s, emitter(), id, Op::SyncNow).await.unwrap();
        // The creator is the only admin: nobody else is named.
        let ask = s
            .first_secret(&vid, Some(vec!["prod".into()]))
            .unwrap()
            .unwrap();
        assert_eq!(
            (ask.vault.as_str(), ask.names),
            ("Platform team", Some(vec![]))
        );
        assert!(s.first_secret(&vid, Some(vec!["..".into()])).is_err());
        s.first_secret_done(&vid).unwrap();
        assert!(s.first_secret(&vid, None).unwrap().is_none(), "asked once");
        assert!(s.first_secret_done(&personal).is_err());
    }

    /// IT (a bare remote here; Gitea in core's it_sync): a waiting change is not pushed by a
    /// background round nor by Sync now, and goes out after Send.
    #[tokio::test(flavor = "multi_thread")]
    async fn waiting_change_not_pushed_by_background_round_pushed_after_send() {
        let (_r, url) = bare();
        let (_d, s) = app().await;
        let id = team(&s, &url).await;
        let vid = id.to_string();
        round(&s, emitter(), id, Op::SyncNow).await.unwrap();
        let sent = remote_main(&url);
        put_secret(&s, id);
        round(&s, emitter(), id, Op::Background).await.unwrap();
        round(&s, emitter(), id, Op::SyncNow).await.unwrap();
        assert_eq!(remote_main(&url), sent, "nothing left the device");
        let rows = s.ready_to_send(&vid).unwrap();
        assert_eq!(rows.len(), 1, "{rows:?}");
        assert!(rows[0].text.starts_with("You "), "{rows:?}");
        assert_eq!(s.list_vaults().unwrap()[1].ready_to_send, 1);
        assert!(s.ready_to_send("not-an-id").is_err());
        assert!(s.send_changes(emitter(), &vid, "zz").await.is_err());
        s.send_changes(emitter(), &vid, &rows[0].id).await.unwrap();
        assert_eq!(remote_main(&url), rows[0].id);
        assert!(s.ready_to_send(&vid).unwrap().is_empty());
        // Ask before sending: an edit waits too; Discard drops it.
        s.set_send_review(&vid, true).unwrap();
        assert!(
            Registry::load(&s.paths.registry)
                .unwrap()
                .get(id)
                .unwrap()
                .ask_before_sending
        );
        s.with(|u| {
            u.vaults.vault_mut(id)?.rename("Renamed")?;
            Ok(())
        })
        .unwrap();
        round(&s, emitter(), id, Op::Background).await.unwrap();
        let held = s.ready_to_send(&vid).unwrap();
        assert_eq!(held.len(), 1);
        s.discard_waiting(&vid, &held[0].id).unwrap();
        assert!(s.ready_to_send(&vid).unwrap().is_empty());
        assert_eq!(
            s.with(|u| Ok(u.vaults.vault(id)?.name().to_owned()))
                .unwrap(),
            "Platform team"
        );
        assert_eq!(remote_main(&url), rows[0].id, "the edit never left");
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn admin_only_rule_is_set_by_an_admin_and_listed() {
        let (_r, url) = bare();
        let (_d, s) = app().await;
        let id = team(&s, &url).await;
        let vid = id.to_string();
        round(&s, emitter(), id, Op::SyncNow).await.unwrap();
        assert!(!s.list_vaults().unwrap()[1].admin_only_secrets);
        s.set_admin_only_secrets(&vid, true).unwrap();
        assert!(s.list_vaults().unwrap()[1].admin_only_secrets);
        let personal = s
            .with(|u| Ok(u.vaults.personal().id().to_string()))
            .unwrap();
        assert!(s.set_admin_only_secrets(&personal, true).is_err());
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn helper_vault_says_sign_in_until_a_credential_is_held() {
        let (_r, url) = bare();
        let (_d, s) = app().await;
        let id = team(&s, &url).await;
        assert!(!s.list_vaults().unwrap()[1].helper_sign_in);
        let mut reg = Registry::load(&s.paths.registry).unwrap();
        let e = reg.get_mut(id).unwrap();
        e.url = "https://127.0.0.1:1/team/v.git".into();
        e.auth = crate::registry::Auth::CredentialHelper;
        reg.save(&s.paths.registry).unwrap();
        assert!(s.list_vaults().unwrap()[1].helper_sign_in);
        guard(&s.helper_slot(id)).replace(("u".into(), SecretString::from("p")));
        assert!(!s.list_vaults().unwrap()[1].helper_sign_in);
    }
}
