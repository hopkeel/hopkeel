//! Owner R2, one vault in view: the safety steps. Ready to send (a team vault's changes that add
//! or change a secret, or every change with "Ask before sending changes", wait here until sent),
//! the first-secret confirm (asked once per vault on this device, naming who can open it from the
//! team's verified policy only), and the two per-vault rules in Vault settings. The waiting changes
//! come from the engine (`hopkeel_core::sync::outbox`); their reads run outside the state lock.
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::{SystemTime, UNIX_EPOCH};

use hopkeel_core::change::summary::describe;
use hopkeel_core::change::Signer;
use hopkeel_core::model::{EntityId, FolderPath};
use hopkeel_core::store::{self as history, ChangeId, VaultStore};
use hopkeel_core::sync::outbox::{self, Scope};
use hopkeel_core::sync::{SyncState, INCOMING};
use hopkeel_core::verify::{TeamView, TrustState};
use serde::{Deserialize, Serialize};
use specta::Type;
use tauri::{AppHandle, State};

use super::changes::change_id;
use super::session::AppEmitter;
use super::vaults::SyncStateDto;
use crate::error::{AppError, Result};
use crate::registry::VaultPrefs;
use crate::state::{blocking, guard, parse_id, AppState, Emitter, OpenVault};
use crate::sync_service::{round, Op};

/// One change waiting to be sent, in words ("You added key deploy").
#[derive(Debug, Clone, Serialize, Type)]
pub struct OutgoingDto {
    /// Opaque change id: View diff, Discard and Send name it.
    pub id: String,
    pub text: String,
    /// Its files in words, when the text doesn't say it all ("port 22 → 2222 · tags + #db").
    pub detail: Option<String>,
    /// When it was saved on this device, unix seconds; None when it can't be read (no made-up time).
    pub time: Option<u32>,
    /// What it touched that can still be edited here (its row's "Edit <thing>…").
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[specta(optional)]
    pub edits: Vec<super::targets::EditRefDto>,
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

/// What decides a vault's waiting changes: HEAD, the last fetch, the sent mark, the trusted head
/// and "Ask before sending". The count is worked out again only when one of them moves.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Key {
    head: Option<ChangeId>,
    incoming: Option<ChangeId>,
    released: Option<ChangeId>,
    trusted: Option<ChangeId>,
    hold_all: bool,
}

/// Each team vault's Ready to send count by its [`Key`] (see `AppState::outbox_counts`).
#[derive(Default)]
pub struct Counts(Mutex<HashMap<EntityId, (Key, u32)>>);

/// A team vault, as read under the lock for work done outside it: None while nothing can be
/// listed (Personal, no trust, or History rewritten). Waiting for review still lists this device's
/// own waiting changes: they are the person's to send or discard.
struct Snap {
    id: EntityId,
    path: PathBuf,
    key: Key,
    trust: TrustState,
}

fn snap(o: &OpenVault) -> Option<Snap> {
    let trust = o.trust.as_ref()?;
    if !o.vault.is_team() {
        return None;
    }
    if matches!(
        o.last.as_ref().map(|l| &l.state),
        Some(SyncState::HistoryRewritten)
    ) {
        return None;
    }
    let st = o.vault.store()?;
    let key = Key {
        head: st.head().ok()?,
        incoming: st.get_ref(INCOMING).ok()?,
        released: st.get_ref(outbox::RELEASED).ok()?,
        trusted: trust.trusted_head.clone(),
        hold_all: o.vault.hold_all(),
    };
    Some(Snap {
        id: o.vault.id(),
        path: o.path.clone(),
        key,
        trust: trust.clone(),
    })
}

/// The waiting changes of `s`, read from its own store (outside the state lock).
fn waiting_at(s: &Snap, signer: &dyn Signer) -> Result<(Box<dyn VaultStore>, Vec<ChangeId>)> {
    let st = history::open(&s.path)?;
    let scope = Scope {
        team: true,
        hold_all: s.key.hold_all,
        trusted: s.trust.trusted_head.as_ref(),
    };
    let rows = outbox::waiting_in(&*st, signer, scope)?;
    Ok((st, rows))
}

/// A waiting change in words: "You added key deploy", with its items.
fn words(st: &dyn VaultStore, view: &TeamView, c: ChangeId) -> OutgoingDto {
    let (text, detail) = match describe(st, &c, view).ok().flatten() {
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
    let time = st
        .time(&c)
        .ok()
        .map(|t| u32::try_from(t.max(0)).unwrap_or(u32::MAX));
    OutgoingDto {
        id: c.0,
        text,
        detail,
        time,
        edits: vec![],
    }
}

impl AppState {
    /// Team vault `id` and this device's choices for it; `InvalidInput` for Personal or any vault
    /// that isn't a team vault open here.
    fn team_vault(&self, id: EntityId) -> Result<()> {
        self.with(|u| {
            let o = u.vaults.get(id).ok_or_else(|| self.vault_missing(id))?;
            if !o.vault.is_team() || o.trust.is_none() {
                return Err(AppError::invalid("only a team vault has this"));
            }
            Ok(())
        })
    }

    /// Every team vault's Ready to send count. Keys are read under the lock; a vault whose key
    /// moved is classified again outside it (opening sealed values to compare them).
    pub(crate) fn outbox_counts(&self) -> HashMap<EntityId, u32> {
        let mut out = HashMap::new();
        let mut misses = vec![];
        let signer = self
            .with(|u| {
                let cache = guard(&self.outbox_counts.0);
                for o in u.vaults.iter() {
                    let Some(s) = snap(o) else { continue };
                    match cache.get(&s.id).filter(|(k, _)| *k == s.key) {
                        Some((_, n)) => {
                            out.insert(s.id, *n);
                        }
                        None => misses.push(s),
                    }
                }
                Ok(u.keys.clone())
            })
            .ok();
        let Some(signer) = signer else {
            return out;
        };
        for s in misses {
            let Ok((_, rows)) = waiting_at(&s, &*signer) else {
                continue;
            };
            let n = u32::try_from(rows.len()).unwrap_or(u32::MAX);
            guard(&self.outbox_counts.0).insert(s.id, (s.key.clone(), n));
            out.insert(s.id, n);
        }
        out
    }

    /// Team vault `vault_id`'s waiting changes, oldest first, in words; none while its state isn't
    /// verified. Read outside the state lock.
    pub fn ready_to_send(&self, vault_id: &str) -> Result<Vec<OutgoingDto>> {
        let id = parse_id(vault_id)?;
        self.team_vault(id)?;
        let (s, signer, moves) = self.with(|u| {
            let o = u.vaults.get(id).ok_or_else(|| self.vault_missing(id))?;
            // Moves into this vault waiting for their copy to go out (owner R3).
            let moves: Vec<super::hosts::PendingMoveDto> = u
                .vaults
                .iter()
                .flat_map(|x| super::moves::load_moves(&self.paths.trust, x.vault.id()))
                .filter(|m| m.to == vault_id && m.change.is_some())
                .collect();
            Ok((snap(o), u.keys.clone(), moves))
        })?;
        let Some(s) = s else {
            return Ok(vec![]);
        };
        let (st, rows) = waiting_at(&s, &*signer)?;
        let view = TeamView::new(&*st, &s.trust);
        let touched: Vec<Vec<String>> = rows
            .iter()
            .map(|c| super::targets::changed_paths(&*st, c))
            .collect();
        let mut rows: Vec<OutgoingDto> = rows
            .into_iter()
            .map(|c| {
                let mut row = words(&*st, &view, c);
                if let Some(m) = moves.iter().find(|m| m.change.as_deref() == Some(&row.id)) {
                    let n = m.moved;
                    row.text = format!(
                        "Move: {n} {} from {} (originals removed once sent)",
                        if n == 1 { "host" } else { "hosts" },
                        m.from_name
                    );
                }
                row
            })
            .collect();
        // What each touched that can still be edited, as the vault is now.
        self.with(|u| {
            if let Some(o) = u.vaults.get(id) {
                for (row, paths) in rows.iter_mut().zip(&touched) {
                    row.edits = super::targets::edits_in(&o.vault, paths);
                }
            }
            Ok(())
        })?;
        Ok(rows)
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
            s.team_vault(id)?;
            s.with(|u| {
                let o = u.vaults.get_mut(id).ok_or_else(|| s.vault_missing(id))?;
                if snap(o).is_none() {
                    return Err(AppError::invalid(
                        "nothing can be sent while the remote's history is rewritten",
                    ));
                }
                let trusted = o.trust.as_ref().and_then(|t| t.trusted_head.clone());
                Ok(outbox::release(
                    &mut o.vault,
                    &*u.keys,
                    trusted.as_ref(),
                    &c,
                )?)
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
        self.team_vault(id)?;
        let _run = self
            .sync
            .begin(id)
            .ok_or_else(|| AppError::new("Busy", "this vault is syncing: try again"))?;
        self.with(|u| {
            let o = u.vaults.get_mut(id).ok_or_else(|| self.vault_missing(id))?;
            if snap(o).is_none() {
                return Err(AppError::invalid(
                    "nothing can be discarded while the remote's history is rewritten",
                ));
            }
            let trusted = o.trust.as_ref().and_then(|t| t.trusted_head.clone());
            outbox::discard(&mut o.vault, &*u.keys, trusted.as_ref(), &c, stamp())?;
            Ok(())
        })?;
        // A discarded move's copy: its originals simply stay (owner R3).
        self.settle_moves();
        Ok(())
    }

    /// The first-secret confirm to show before saving a secret into vault `vault_id` (for a host
    /// in `folder`, when given); None when there is nothing to ask: Personal or any vault that
    /// isn't a team vault, or answered on this device before.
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
        if VaultPrefs::load(&self.paths.registry)
            .get(id)
            .first_secret_ok
        {
            return Ok(None);
        }
        self.with(|u| {
            let o = u.vaults.get(id).ok_or_else(|| self.vault_missing(id))?;
            let (Some(trust), true) = (o.trust.as_ref(), o.vault.is_team()) else {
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
        self.team_vault(id)?;
        VaultPrefs::update(&self.paths.registry, id, |p| p.first_secret_ok = true)
    }

    /// "Ask before sending changes" for team vault `vault_id` on this device.
    pub fn set_send_review(&self, vault_id: &str, ask: bool) -> Result<()> {
        let id = parse_id(vault_id)?;
        self.team_vault(id)?;
        self.with(|u| {
            VaultPrefs::update(&self.paths.registry, id, |p| p.ask_before_sending = ask)?;
            if let Some(o) = u.vaults.get_mut(id) {
                o.vault.set_hold_all(ask);
            }
            Ok(())
        })
    }

    /// The team rule "Only admins can add, change or remove keys and passwords" (admins only; a
    /// signed change, sent by the next sync; refused while changes wait to be sent).
    pub fn set_admin_only_secrets(&self, vault_id: &str, on: bool) -> Result<()> {
        let id = parse_id(vault_id)?;
        self.team_vault(id)?;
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

/// An edit the UI asks about before offering it (re-review N2/N3): would the admin-only rule
/// refuse it here? Nothing is written.
#[derive(Debug, Clone, Deserialize, Type)]
#[serde(tag = "type")]
pub enum AdminOnlyProbe {
    /// A host saved (`host_id` None: a new one) in `folder` with this identity and route.
    SaveHost {
        host_id: Option<String>,
        folder: Vec<String>,
        identity: Option<String>,
        no_identity: bool,
        jump: Option<Vec<String>>,
    },
    DeleteHosts {
        ids: Vec<String>,
    },
    MoveFolder {
        from: Vec<String>,
        to: Vec<String>,
    },
    DeleteFolder {
        folder: Vec<String>,
    },
}

/// The most hosts one probe names (a selection), and the most hops in a route.
const PROBE_MAX: usize = 10_000;

fn probe_ids(ids: &[String]) -> Result<Vec<EntityId>> {
    if ids.len() > PROBE_MAX {
        return Err(AppError::invalid("too many hosts"));
    }
    ids.iter().map(|i| parse_id(i)).collect()
}

impl AppState {
    /// Why vault `vault_id`'s admin-only rule would refuse `probe` here (the reason shown on the
    /// greyed control), None when it wouldn't.
    pub fn admin_only_probe(
        &self,
        vault_id: &str,
        probe: AdminOnlyProbe,
    ) -> Result<Option<String>> {
        let vid = parse_id(vault_id)?;
        let folder = |segs: Vec<String>| FolderPath::new(segs).map_err(AppError::from);
        self.with(|u| {
            let v = u.vaults.vault(vid)?;
            let p = match probe {
                AdminOnlyProbe::SaveHost {
                    host_id,
                    folder: f,
                    identity,
                    no_identity,
                    jump,
                } => {
                    let mut host = match host_id.as_deref().map(parse_id).transpose()? {
                        Some(id) => v
                            .host(id)
                            .cloned()
                            .ok_or_else(|| AppError::not_found("host"))?,
                        None => new_probe_host(),
                    };
                    host.identity = identity.as_deref().map(parse_id).transpose()?;
                    host.no_identity = no_identity;
                    host.jump = jump.as_deref().map(probe_ids).transpose()?;
                    hopkeel_core::vault::Probe::SaveHost {
                        folder: folder(f)?,
                        host: Box::new(host),
                    }
                }
                AdminOnlyProbe::DeleteHosts { ids } => {
                    hopkeel_core::vault::Probe::DeleteHosts(probe_ids(&ids)?)
                }
                AdminOnlyProbe::MoveFolder { from, to } => hopkeel_core::vault::Probe::MoveFolder {
                    from: folder(from)?,
                    to: folder(to)?,
                },
                AdminOnlyProbe::DeleteFolder { folder: f } => {
                    hopkeel_core::vault::Probe::DeleteFolder(folder(f)?)
                }
            };
            Ok(v.admin_only_probe(&p)?)
        })
    }
}

/// A new host as the editor starts one: no name, no secrets.
fn new_probe_host() -> hopkeel_core::model::Host {
    hopkeel_core::model::Host {
        detect_os: None,
        agent_forward: None,
        totp: None,
        id: EntityId::new(),
        slug: String::new(),
        label: "new host".into(),
        hostname: "new-host".into(),
        port: None,
        username: None,
        identity: None,
        no_identity: false,
        proxy: None,
        no_proxy: false,
        no_startup_snippet: false,
        jump: None,
        env: std::collections::BTreeMap::new(),
        startup_snippet: None,
        tags: vec![],
        terminal: None,
    }
}

#[tauri::command]
#[specta::specta]
pub async fn admin_only_probe(
    state: State<'_, Arc<AppState>>,
    vault_id: String,
    probe: AdminOnlyProbe,
) -> Result<Option<String>> {
    blocking(state.inner(), move |s| s.admin_only_probe(&vault_id, probe)).await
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
        // When it was saved here (owner, 2026-11-23: every Sync center row says when).
        let now = u32::try_from(stamp()).unwrap();
        assert!(rows[0].time.is_some_and(|t| t > 0 && t <= now), "{rows:?}");
        assert_eq!(s.list_vaults().unwrap()[1].ready_to_send, 1);
        assert!(s.ready_to_send("not-an-id").is_err());
        assert!(s.send_changes(emitter(), &vid, "zz").await.is_err());
        s.send_changes(emitter(), &vid, &rows[0].id).await.unwrap();
        assert_eq!(remote_main(&url), rows[0].id);
        assert!(s.ready_to_send(&vid).unwrap().is_empty());
        // Ask before sending: an edit waits too; Discard drops it.
        s.set_send_review(&vid, true).unwrap();
        assert!(
            VaultPrefs::load(&s.paths.registry)
                .get(id)
                .ask_before_sending
        );
        s.save_host(crate::commands::vaults::tests::host(&vid, "web"))
            .unwrap();
        round(&s, emitter(), id, Op::Background).await.unwrap();
        let held = s.ready_to_send(&vid).unwrap();
        assert_eq!(held.len(), 1);
        s.discard_waiting(&vid, &held[0].id).unwrap();
        assert!(s.ready_to_send(&vid).unwrap().is_empty());
        assert_eq!(
            s.with(|u| Ok(u.vaults.vault(id)?.hosts().count())).unwrap(),
            0
        );
        assert_eq!(remote_main(&url), rows[0].id, "the edit never left");
    }

    /// F3: both flags live in their own file; `vaults.toml` stays byte for byte what m3 wrote.
    #[tokio::test(flavor = "multi_thread")]
    async fn m3_registry_round_trips_unchanged_after_both_flags() {
        let (_r, url) = bare();
        let (_d, s) = app().await;
        let id = team(&s, &url).await;
        let vid = id.to_string();
        round(&s, emitter(), id, Op::SyncNow).await.unwrap();
        let before = std::fs::read_to_string(&s.paths.registry).unwrap();
        s.set_send_review(&vid, true).unwrap();
        s.first_secret_done(&vid).unwrap();
        assert_eq!(std::fs::read_to_string(&s.paths.registry).unwrap(), before);
        let p = VaultPrefs::load(&s.paths.registry).get(id);
        assert!(p.ask_before_sending && p.first_secret_ok);
        // What an m3 build parses: every entry with only the fields it knows.
        let reg: toml::Table = before.parse().unwrap();
        for v in reg["vault"].as_array().unwrap() {
            let keys: Vec<&String> = v.as_table().unwrap().keys().collect();
            assert!(
                keys.iter().all(
                    |k| ["id", "path", "url", "auth", "ca_pem", "paused", "joining"]
                        .contains(&k.as_str())
                ),
                "{keys:?}"
            );
        }
        // Personal never gets the confirm, nor rules.
        let personal = s
            .with(|u| Ok(u.vaults.personal().id().to_string()))
            .unwrap();
        assert!(s.first_secret(&personal, None).unwrap().is_none());
        assert!(s.set_send_review(&personal, true).is_err());
    }

    /// Two people in one team vault: Anna (admin, creator) and Cara.
    async fn pair(url: &str) -> (Vec<tempfile::TempDir>, Arc<AppState>, EntityId, String) {
        let named = |name: &str| {
            let (d, s) = crate::state::test_support::state();
            s.setup("correct horse battery".into(), name.into())
                .unwrap();
            (d, Arc::new(s))
        };
        let (da, a) = named("anna");
        let id = team(&a, url).await;
        let (dc, cara) = named("cara");
        let b = cara
            .with(|u| crate::commands::members::my_bundle(u))
            .unwrap();
        a.add_person_bundle(
            emitter(),
            id,
            &b,
            hopkeel_core::policy::Role::Member,
            &[] as &[crate::commands::members::AccessRuleDto],
        )
        .unwrap();
        round(&a, emitter(), id, Op::SyncNow).await.unwrap();
        let person = cara.with(|u| Ok(u.keys.person().to_string())).unwrap();
        (vec![da, dc], a, id, person)
    }

    fn head_of(s: &AppState, id: EntityId) -> String {
        s.with(|u| Ok(u.vaults.vault(id)?.store().unwrap().head()?.unwrap().0))
            .unwrap()
    }

    /// F2: a removal never waits, even with "Ask before sending": a background round sends it.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_removal_goes_out_on_a_background_round_without_send() {
        let (_r, url) = bare();
        let (_d, a, id, cara) = pair(&url).await;
        let vid = id.to_string();
        a.set_send_review(&vid, true).unwrap();
        a.remove_person(emitter(), &vid, &cara).unwrap();
        assert!(a.ready_to_send(&vid).unwrap().is_empty());
        round(&a, emitter(), id, Op::Background).await.unwrap();
        assert_eq!(remote_main(&url), head_of(&a, id), "the removal went out");
    }

    /// F2: behind a waiting change a removal would wait too: refused, naming the count.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_removal_is_refused_while_a_secret_waits() {
        let (_r, url) = bare();
        let (_d, a, id, cara) = pair(&url).await;
        let vid = id.to_string();
        put_secret(&a, id);
        let e = a.remove_person(emitter(), &vid, &cara).unwrap_err();
        assert_eq!(
            (e.kind.as_str(), e.message.as_str()),
            (
                "WaitingToSend",
                "Send or discard the 1 change waiting to be sent first."
            )
        );
        let e = a.set_admin_only_secrets(&vid, true).unwrap_err();
        assert_eq!(e.kind, "WaitingToSend");
    }

    /// An unsigned commit pushed straight to the remote: every round then waits for review.
    fn outside_commit(url: &str) {
        let d = tempfile::tempdir().unwrap();
        let run = |args: &[&str]| {
            let out = std::process::Command::new("git")
                .arg("-C")
                .arg(d.path())
                .args(args)
                .output()
                .unwrap();
            assert!(out.status.success(), "{out:?}");
        };
        run(&["clone", "-q", url, "c"]);
        std::fs::write(d.path().join("c/outside.txt"), "x").unwrap();
        let c = d.path().join("c");
        let c = c.to_str().unwrap();
        run(&["-C", c, "add", "outside.txt"]);
        run(&[
            "-C",
            c,
            "-c",
            "user.name=o",
            "-c",
            "user.email=o@x",
            "commit",
            "-q",
            "-m",
            "outside",
        ]);
        run(&["-C", c, "push", "-q", "origin", "HEAD:main"]);
    }

    /// R1-1: Waiting for review never hides this device's own waiting change: it is listed and
    /// counted, Send marks it sent (it goes out once the review clears), and a revoke then works.
    /// To send rows name what they touched that can still be edited (its "Edit host…").
    #[tokio::test(flavor = "multi_thread")]
    async fn a_waiting_row_names_the_host_it_touched_while_it_exists() {
        let (_r, url) = bare();
        let (_d, s) = app().await;
        let id = team(&s, &url).await;
        let vid = id.to_string();
        round(&s, emitter(), id, Op::SyncNow).await.unwrap();
        s.set_send_review(&vid, true).unwrap();
        let hid = s
            .save_host(crate::commands::vaults::tests::host(&vid, "web"))
            .unwrap();
        let rows = s.ready_to_send(&vid).unwrap();
        assert_eq!(
            rows.last().map(|r| r.edits.clone()),
            Some(vec![super::super::targets::EditRefDto::Host {
                id: hid.clone(),
                label: "web".into()
            }]),
            "{rows:?}"
        );
        s.delete_hosts(vec![hid]).unwrap();
        let rows = s.ready_to_send(&vid).unwrap();
        assert!(rows.iter().all(|r| r.edits.is_empty()), "gone: {rows:?}");
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn waiting_for_review_lists_own_changes_and_send_works() {
        let (_r, url) = bare();
        let (_d, a, id, cara) = pair(&url).await;
        let vid = id.to_string();
        put_secret(&a, id);
        outside_commit(&url);
        assert!(matches!(
            round(&a, emitter(), id, Op::SyncNow).await.unwrap(),
            SyncStateDto::WaitingForReview { .. }
        ));
        let rows = a.ready_to_send(&vid).unwrap();
        assert_eq!(rows.len(), 1, "{rows:?}");
        assert_eq!(a.list_vaults().unwrap()[1].ready_to_send, 1);
        let e = a.remove_person(emitter(), &vid, &cara).unwrap_err();
        assert_eq!(e.kind, "WaitingToSend");
        a.send_changes(emitter(), &vid, &rows[0].id).await.unwrap();
        assert!(a.ready_to_send(&vid).unwrap().is_empty());
        a.remove_person(emitter(), &vid, &cara).unwrap();
    }

    /// R2-1: right after an accept (which moves and saves the trusted head) the revoke refusal
    /// counts exactly what Ready to send lists.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_revoke_refusal_after_an_accept_counts_the_list() {
        let (_r, url) = bare();
        let (_d, a, id, cara) = pair(&url).await;
        let vid = id.to_string();
        put_secret(&a, id);
        outside_commit(&url);
        round(&a, emitter(), id, Op::SyncNow).await.unwrap();
        let u = a.list_changes(&vid, false).unwrap().changes[0].id.clone();
        a.accept_change_flow(emitter(), &vid, &u).await.unwrap();
        let trusted = a
            .with(|u| {
                Ok(u.vaults
                    .get(id)
                    .unwrap()
                    .trust
                    .as_ref()
                    .unwrap()
                    .trusted_head
                    .clone())
            })
            .unwrap();
        assert!(
            trusted.is_some_and(|t| t.0 == u),
            "the accept moved the trusted head"
        );
        let n = a.ready_to_send(&vid).unwrap().len();
        assert_eq!(n, 1);
        let e = a.remove_person(emitter(), &vid, &cara).unwrap_err();
        assert_eq!(
            e.message,
            format!("Send or discard the {n} change waiting to be sent first.")
        );
    }

    /// R1-3: a `vault-prefs.toml` that doesn't parse is kept as it is, fails safe ("Ask before
    /// sending" on, the first-secret confirm asks), and Vault settings says so.
    #[tokio::test(flavor = "multi_thread")]
    async fn unreadable_vault_prefs_fail_safe_and_are_kept() {
        let (_r, url) = bare();
        let (_d, s) = app().await;
        let id = team(&s, &url).await;
        let vid = id.to_string();
        round(&s, emitter(), id, Op::SyncNow).await.unwrap();
        let path = VaultPrefs::path(&s.paths.registry);
        std::fs::write(&path, "not [toml").unwrap();
        assert!(s.set_send_review(&vid, false).is_err());
        assert!(s.first_secret_done(&vid).is_err());
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "not [toml");
        let set = s.vault_settings(vid.clone()).unwrap();
        assert!(set.ask_before_sending);
        // The vault list says so too: the Sync center words its lead line from it.
        assert!(s.list_vaults().unwrap()[1].ask_before_sending);
        assert!(set.prefs_error.is_some());
        assert!(s.first_secret(&vid, None).unwrap().is_some());
        // The engine holds a plain edit too.
        s.save_host(crate::commands::vaults::tests::host(&vid, "web"))
            .unwrap();
        round(&s, emitter(), id, Op::Background).await.unwrap();
        assert_eq!(s.ready_to_send(&vid).unwrap().len(), 1);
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
        let mut reg = crate::registry::Registry::load(&s.paths.registry).unwrap();
        let e = reg.get_mut(id).unwrap();
        e.url = "https://127.0.0.1:1/team/v.git".into();
        e.auth = crate::registry::Auth::CredentialHelper;
        reg.save(&s.paths.registry).unwrap();
        assert!(s.list_vaults().unwrap()[1].helper_sign_in);
        guard(&s.helper_slot(id)).replace(("u".into(), SecretString::from("p")));
        assert!(!s.list_vaults().unwrap()[1].helper_sign_in);
    }
}
