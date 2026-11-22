//! Resolve conflict (§6.6, P112; board M3Conflicts): the files a sync left in conflict, one
//! file's fields (mine, theirs, and what merged on its own), and the resolve: Mine, Theirs or an
//! edit per field, written as one signed change through the core's `resolve_checked`, then a sync
//! round (offline, the change queues). A secret field never shows a value or its sealed id, and an
//! edit of one is refused in core; the other side is named only as the team's verifier names it.
use std::path::Path;
use std::sync::Arc;

use hopkeel_core::crypto::KeyStore;
use hopkeel_core::merge::Choice;
use hopkeel_core::model::{EntityId, Host};
use hopkeel_core::store::{self as history, VaultStore};
use hopkeel_core::sync::conflict::{conflict_detail as detail_of, ConflictDetail, Took};
use hopkeel_core::sync::{engine, Resolved};
use hopkeel_core::vault::Vault;
use hopkeel_core::verify::{TeamView, TrustState};
use serde::{Deserialize, Serialize};
use specta::Type;
use tauri::{AppHandle, State};

use super::changes::{label, names};
use super::hosts::{check_host_text, check_refs};
use super::session::AppEmitter;
use crate::commands::vaults::SyncStateDto;
use crate::error::{AppError, Result};
use crate::state::{blocking, parse_id, AppState, Emitter};
use crate::sync_service::{round, Op};

/// A file waiting for a resolution.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Type)]
pub struct ConflictItemDto {
    pub path: String,
    /// The host's name (or the file as the user knows it).
    pub label: String,
    /// The host it is, when it is one (its row shows the conflict icon).
    pub host_id: Option<String>,
}

/// A field to choose.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Type)]
pub struct ConflictFieldDto {
    /// The key path; empty for a file that conflicts as a whole.
    pub key: Vec<String>,
    pub label: String,
    /// As shown: names for entity ids; "changed" for a secret, "removed" when the side has none.
    pub mine: String,
    pub theirs: String,
    /// The value as an edit starts from (names for ids); None when the side has none, or for a
    /// secret.
    pub mine_raw: Option<String>,
    pub theirs_raw: Option<String>,
    pub secret: bool,
    /// Edit is offered (host fields the host editor validates); never for a secret.
    pub editable: bool,
    /// Where it sits in the whole file (the Whole host order).
    pub pos: u32,
}

/// Who a field that merged on its own came from.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Type)]
#[serde(rename_all = "lowercase")]
pub enum AutoFrom {
    Same,
    You,
    /// The other side (`ConflictDto.theirs_by`, else the server).
    Theirs,
    Both,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Type)]
pub struct ConflictAutoDto {
    pub key: Vec<String>,
    pub label: String,
    /// The merged value as shown ("sealed" for a secret); None when the field is gone.
    pub value: Option<String>,
    pub from: AutoFrom,
    pub secret: bool,
    pub pos: u32,
}

/// An earlier local version kept by repeat conflicts, to recover a lost edit by hand.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Type)]
pub struct EarlierMineDto {
    /// Unix seconds of the change that wrote it, when found.
    pub at: Option<u32>,
    pub deleted: bool,
    /// What it held that the newest local version doesn't.
    pub fields: Vec<EarlierFieldDto>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Type)]
pub struct EarlierFieldDto {
    pub label: String,
    pub value: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Type)]
pub struct ConflictDto {
    pub vault_id: String,
    pub path: String,
    pub host_label: String,
    /// The breadcrumb: "Platform team / prod / databases / db-1".
    pub place: String,
    pub whole_file: bool,
    pub fields: Vec<ConflictFieldDto>,
    pub auto: Vec<ConflictAutoDto>,
    /// Unix seconds of the local change, when known.
    pub mine_at: Option<u32>,
    /// The other side as the team's verifier names it: the person ("Priya"), or in the personal
    /// vault the other device ("laptop-2", `theirs_own`). None: say "from the server".
    pub theirs_by: Option<String>,
    /// `theirs_by` is another of this person's devices.
    pub theirs_own: bool,
    pub theirs_at: Option<u32>,
    pub earlier_mine: Vec<EarlierMineDto>,
    pub earlier_dropped: u32,
    /// Hands back to `resolve_conflict`: a conflict that changed since is refused.
    pub seen: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Type)]
#[serde(rename_all = "lowercase")]
pub enum ChoiceDto {
    Mine,
    Theirs,
    /// The typed value; empty clears an optional field.
    Edit(String),
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Type)]
pub struct ResolveChoiceDto {
    pub key: Vec<String>,
    pub choice: ChoiceDto,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Type)]
pub struct FieldErrorDto {
    /// The field's key path; empty for the file as a whole.
    pub key: Vec<String>,
    pub message: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Type)]
pub struct ResolveDto {
    /// Nothing was written when any is set.
    pub field_errors: Vec<FieldErrorDto>,
    /// The next file waiting, which the flyover opens.
    pub next: Option<String>,
    /// The round after the resolve (None if it couldn't run).
    pub state: Option<SyncStateDto>,
}

/// Host fields an edit may set, each checked as the host editor checks it.
const EDITABLE: [&str; 7] = [
    "label", "hostname", "port", "username", "jump", "identity", "tags",
];
/// The Whole host order (the editor's), then the rest by key.
const ORDER: [&str; 10] = [
    "label", "hostname", "port", "username", "jump", "proxy", "auth", "env", "tags", "identity",
];

fn is_host(path: &str) -> bool {
    path.starts_with("hosts/") && !path.ends_with("_folder.toml")
}

fn editable(path: &str, key: &[String]) -> bool {
    is_host(path) && matches!(key, [k] if EDITABLE.contains(&k.as_str()))
}

fn key_label(k: &[String]) -> String {
    match k.join(".").as_str() {
        "" => "Whole file".into(),
        "label" => "Name".into(),
        "hostname" => "Address".into(),
        "port" => "Port".into(),
        "username" => "Username".into(),
        "jump" => "Jump through".into(),
        "identity" => "Identity".into(),
        "tags" => "Tags".into(),
        "proxy.password" | "auth.secret" => "Password".into(),
        "totp.secret" => "One-time code secret".into(),
        "startup_snippet" => "Run on connect".into(),
        "no_startup_snippet" => "No Run on connect".into(),
        other => {
            let mut c = other.replace(['_', '.'], " ");
            if let Some(f) = c.get(..1) {
                c.replace_range(..1, &f.to_uppercase());
            }
            c
        }
    }
}

fn pos(k: &[String], i: usize) -> u32 {
    let rank = k
        .first()
        .and_then(|f| ORDER.iter().position(|o| o == f))
        .unwrap_or(ORDER.len());
    u32::try_from(rank * 1000 + i).unwrap_or(u32::MAX)
}

fn secs(st: &dyn VaultStore, c: Option<&hopkeel_core::store::ChangeId>) -> Option<u32> {
    c.and_then(|c| st.time(c).ok())
        .map(|t| u32::try_from(t.max(0)).unwrap_or(u32::MAX))
}

/// The host a conflicted file is: its `id` in the file as it is now.
fn host_of(v: &Vault, path: &str) -> Option<EntityId> {
    let b = <Vault as hopkeel_core::policy::Tree>::read(v, path).ok()??;
    let t: toml::Table = std::str::from_utf8(&b).ok()?.parse().ok()?;
    let id: EntityId = t.get("id")?.as_str()?.parse().ok()?;
    v.host(id).map(|_| id)
}

fn item(v: &Vault, path: String) -> ConflictItemDto {
    let host = host_of(v, &path);
    ConflictItemDto {
        label: host
            .and_then(|h| v.host(h))
            .map_or_else(|| label(&path), |h| h.label.clone()),
        host_id: host.map(|h| h.to_string()),
        path,
    }
}

/// Who wrote the other side, as the team's verifier names it: every change the other side made to
/// the file must verify for the team under one person (one device, in the personal vault, where
/// the other side is another device of this person's). None when any doesn't, or the walk couldn't
/// see them all.
fn theirs_by(
    st: &dyn VaultStore,
    trust: Option<&TrustState>,
    d: &ConflictDetail,
    personal: bool,
    keys: &KeyStore,
) -> Option<String> {
    if !d.theirs_complete {
        return None;
    }
    let view = TeamView::new(st, trust?, Some(keys.device_identity()));
    let mut who: Option<String> = None;
    for c in &d.theirs_changes {
        let s = view.signer(st, c).ok()?.ok()?;
        let name = if personal { s.device } else { s.person };
        if name.is_empty() || who.as_ref().is_some_and(|w| *w != name) {
            return None;
        }
        who = Some(name);
    }
    who
}

fn detail_dto(
    v: &Vault,
    st: Option<&dyn VaultStore>,
    d: &ConflictDetail,
    by: Option<String>,
    personal: bool,
) -> ConflictDto {
    let host_label = item(v, d.path.clone()).label;
    let folders: Vec<&str> = d
        .path
        .strip_prefix("hosts/")
        .map(|p| p.split('/').collect::<Vec<_>>())
        .map(|s| s[..s.len().saturating_sub(1)].to_vec())
        .unwrap_or_default();
    let place = std::iter::once(v.name())
        .chain(folders)
        .chain(std::iter::once(host_label.as_str()))
        .collect::<Vec<_>>()
        .join(" / ");
    let show = |s: &Option<String>, secret: bool| match (s, secret) {
        _ if d.whole_file => s.clone().unwrap_or_default(),
        (None, _) => "removed".to_owned(),
        (Some(_), true) => "changed".to_owned(),
        (Some(x), false) => names(v, x),
    };
    let raw = |s: &Option<String>, secret: bool| {
        s.as_ref()
            .filter(|_| !secret && !d.whole_file)
            .map(|x| names(v, x))
    };
    let mut fields = vec![];
    let mut auto = vec![];
    for (i, r) in d.rows.iter().enumerate() {
        let (lbl, at) = (key_label(&r.key), pos(&r.key, i));
        if r.took == Took::Choose {
            fields.push(ConflictFieldDto {
                editable: !r.secret && !d.whole_file && editable(&d.path, &r.key),
                key: r.key.clone(),
                label: lbl,
                mine: show(&r.mine, r.secret),
                theirs: show(&r.theirs, r.secret),
                mine_raw: raw(&r.mine, r.secret),
                theirs_raw: raw(&r.theirs, r.secret),
                secret: r.secret,
                pos: at,
            });
        } else {
            let value = match r.took {
                Took::Mine => &r.mine,
                _ => &r.theirs,
            };
            auto.push(ConflictAutoDto {
                key: r.key.clone(),
                label: lbl,
                value: value.as_ref().map(|x| {
                    if r.secret {
                        "sealed".into()
                    } else {
                        names(v, x)
                    }
                }),
                from: match r.took {
                    Took::Same => AutoFrom::Same,
                    Took::Mine => AutoFrom::You,
                    Took::Both => AutoFrom::Both,
                    _ => AutoFrom::Theirs,
                },
                secret: r.secret,
                pos: at,
            });
        }
    }
    fields.sort_by_key(|f| f.pos);
    auto.sort_by_key(|a| a.pos);
    let at = |c| st.and_then(|st| secs(st, c));
    let earlier_mine = d
        .earlier
        .iter()
        .map(|e| EarlierMineDto {
            at: at(e.change.as_ref()),
            deleted: e.deleted,
            fields: e
                .fields
                .iter()
                .map(|(k, x)| EarlierFieldDto {
                    label: key_label(k),
                    value: if x == "sealed" {
                        "changed".into()
                    } else {
                        names(v, x)
                    },
                })
                .collect(),
        })
        .collect();
    ConflictDto {
        vault_id: v.id().to_string(),
        path: d.path.clone(),
        host_label,
        place,
        whole_file: d.whole_file,
        fields,
        auto,
        mine_at: at(d.mine_change.as_ref()),
        theirs_own: personal && by.is_some(),
        theirs_by: by,
        theirs_at: at(d.theirs_changes.first()),
        earlier_mine,
        earlier_dropped: u32::try_from(d.earlier_dropped).unwrap_or(u32::MAX),
        seen: d.seen.clone(),
    }
}

/// The unique entity called `name` (or with that id) among `all`.
fn by_name(
    all: &[(EntityId, String)],
    name: &str,
    what: &str,
) -> std::result::Result<EntityId, String> {
    if let Ok(id) = name.parse::<EntityId>() {
        if all.iter().any(|(i, _)| *i == id) {
            return Ok(id);
        }
    }
    let hits: Vec<_> = all.iter().filter(|(_, l)| l == name).collect();
    match hits.as_slice() {
        [(id, _)] => Ok(*id),
        [] => Err(format!("No {what} called {name} in this vault")),
        _ => Err(format!("More than one {what} is called {name}")),
    }
}

/// An edit's text as the field's value, checked as the host editor checks it; None clears an
/// optional field (the text was empty).
fn edit_value(
    v: &Vault,
    key: &str,
    text: &str,
) -> std::result::Result<Option<toml::Value>, String> {
    let t = text.trim();
    let s = |x: &str| toml::Value::String(x.to_owned());
    match key {
        "label" if t.is_empty() => Err("Enter a name, or choose mine or theirs".into()),
        "hostname" if t.is_empty() => Err("Enter an address, or choose mine or theirs".into()),
        "label" | "hostname" => Ok(Some(s(t))),
        _ if t.is_empty() => Ok(None),
        "username" if t.contains(char::is_whitespace) => {
            Err("A username can't contain spaces".into())
        }
        "username" => Ok(Some(s(t))),
        "port" => match t.parse::<u16>() {
            Ok(p) if p > 0 => Ok(Some(toml::Value::Integer(i64::from(p)))),
            _ => Err("A port is a number from 1 to 65535".into()),
        },
        "tags" => Ok(Some(toml::Value::Array(
            t.split([' ', ','])
                .map(|x| x.trim().trim_start_matches('#'))
                .filter(|x| !x.is_empty())
                .map(s)
                .collect(),
        ))),
        "identity" => {
            let all: Vec<(EntityId, String)> =
                v.identities().map(|i| (i.id, i.label.clone())).collect();
            by_name(&all, t, "identity").map(|id| Some(s(&id.to_string())))
        }
        "jump" => {
            let all: Vec<(EntityId, String)> =
                v.hosts().map(|(_, h)| (h.id, h.label.clone())).collect();
            let sep = if t.contains('›') { '›' } else { ',' };
            let hops = t
                .split(sep)
                .map(str::trim)
                .filter(|x| !x.is_empty())
                .map(|n| by_name(&all, n, "host").map(|id| s(&id.to_string())))
                .collect::<std::result::Result<Vec<_>, _>>()?;
            Ok(Some(toml::Value::Array(hops)))
        }
        _ => Err("Choose mine or theirs for this field".into()),
    }
}

/// The merged host as the host editor would accept it.
fn check_host(v: &Vault, bytes: &[u8]) -> Result<()> {
    let h: Host = std::str::from_utf8(bytes)
        .ok()
        .and_then(|s| toml::from_str(s).ok())
        .ok_or_else(|| AppError::invalid("the result isn't a valid host"))?;
    check_host_text(&h.label, &h.hostname, h.username.as_deref())?;
    if h.identity.is_some() && h.no_identity {
        return Err(AppError::invalid("choose an identity or none, not both"));
    }
    check_refs(v, h.identity, &h.jump, h.startup_snippet)
}

/// Key paths are a few short segments (TB-06).
fn check_key(k: &[String]) -> Result<()> {
    if k.len() > 8 || k.iter().any(|s| s.is_empty() || s.len() > 128) {
        return Err(AppError::invalid("not a field"));
    }
    Ok(())
}

/// The choices as the core takes them, or the field errors that refuse them (nothing written).
/// The core checks their shape again (and refuses an edit of a secret); this adds the host
/// editor's checks to an edit.
fn choices(
    v: &Vault,
    d: &ConflictDetail,
    picked: Vec<ResolveChoiceDto>,
) -> std::result::Result<Vec<(Vec<String>, Choice)>, Vec<FieldErrorDto>> {
    let mut out = vec![];
    let mut errs = vec![];
    for c in picked {
        let row = d
            .rows
            .iter()
            .find(|r| r.key == c.key && r.took == Took::Choose);
        let choice = match (c.choice, row) {
            (ChoiceDto::Mine, _) => Choice::Mine,
            (ChoiceDto::Theirs, _) => Choice::Theirs,
            // A secret (or a key with no conflict) goes to the core as typed, which refuses it.
            (ChoiceDto::Edit(text), Some(r)) if !r.secret && editable(&d.path, &r.key) => {
                match edit_value(v, &r.key.join("."), &text) {
                    Ok(Some(x)) => Choice::Edit(x),
                    Ok(None) => Choice::Clear,
                    Err(message) => {
                        errs.push(FieldErrorDto {
                            key: c.key,
                            message,
                        });
                        continue;
                    }
                }
            }
            (ChoiceDto::Edit(_), Some(r)) if !r.secret && !d.whole_file => {
                errs.push(FieldErrorDto {
                    key: c.key,
                    message: "Choose mine or theirs for this field".into(),
                });
                continue;
            }
            (ChoiceDto::Edit(text), _) => Choice::Edit(toml::Value::String(text)),
        };
        out.push((c.key, choice));
    }
    // Only an edit is checked as the editor checks a save: Mine and Theirs keep a version someone
    // already wrote, so a check of fields nobody was asked about can never dead-end a resolve.
    let edited = out
        .iter()
        .find(|(_, c)| matches!(c, Choice::Edit(_) | Choice::Clear))
        .map(|(k, _)| k.clone());
    if let (true, Some(key)) = (errs.is_empty() && is_host(&d.path), edited) {
        if let Ok(Some(b)) = d.preview(&out) {
            if let Err(e) = check_host(v, &b) {
                errs.push(FieldErrorDto {
                    key,
                    message: format!("With this edit the host isn't valid: {}", e.message),
                });
            }
        }
    }
    if errs.is_empty() {
        Ok(out)
    } else {
        Err(errs)
    }
}

impl AppState {
    /// The files of vault `vault_id` waiting for a resolution, in path order.
    pub fn list_conflicts(&self, vault_id: &str) -> Result<Vec<ConflictItemDto>> {
        let id = parse_id(vault_id)?;
        let dir = self.conflicts_dir(id);
        self.with(|u| {
            let o = u.vaults.get(id).ok_or_else(|| self.vault_missing(id))?;
            Ok(engine::pending_conflicts(&dir)?
                .into_iter()
                .map(|c| item(&o.vault, c.path))
                .collect())
        })
    }

    /// One conflict as the flyover shows it. The history walks and the team's verifier run
    /// outside the state lock, on a read-only open of the vault's repository; only the names are
    /// read under it.
    pub fn conflict_detail(&self, vault_id: &str, path: &str) -> Result<ConflictDto> {
        let id = parse_id(vault_id)?;
        let dir = self.conflicts_dir(id);
        let (root, trust, personal, keys) = self.with(|u| {
            let o = u.vaults.get(id).ok_or_else(|| self.vault_missing(id))?;
            Ok((
                o.path.clone(),
                o.trust.clone(),
                id == u.vaults.personal().id(),
                u.keys.clone(),
            ))
        })?;
        let st = history::open(&root)?;
        let d = detail_of(&root, Some(&*st), &dir, path)?;
        let by = theirs_by(&*st, trust.as_ref(), &d, personal, &keys);
        self.with(|u| {
            let o = u.vaults.get(id).ok_or_else(|| self.vault_missing(id))?;
            Ok(detail_dto(&o.vault, Some(&*st), &d, by, personal))
        })
    }

    /// Resolve and push: under the vault's sync slot (`Busy` while a round runs), the choices are
    /// checked (field errors write nothing; a view that changed since is `Conflict`), the
    /// resolution is committed as one signed change, then a round pushes it; offline it queues.
    pub async fn resolve_conflict_flow(
        self: &Arc<Self>,
        emitter: Arc<dyn Emitter>,
        vault_id: &str,
        path: String,
        picked: Vec<ResolveChoiceDto>,
        seen: String,
    ) -> Result<ResolveDto> {
        let id = parse_id(vault_id)?;
        if picked.len() > 1000 {
            return Err(AppError::invalid("too many choices"));
        }
        for c in &picked {
            check_key(&c.key)?;
        }
        let mut out = blocking(self, move |s| {
            let _run = s
                .sync
                .begin(id)
                .ok_or_else(|| AppError::new("Busy", "this vault is syncing: try again"))?;
            let dir = s.conflicts_dir(id);
            s.with(|u| {
                let o = u
                    .vaults
                    .get_mut(id)
                    .ok_or_else(|| AppError::invalid("unknown vault"))?;
                let d = detail_of(&o.path, None, &dir, &path)?;
                if d.seen != seen {
                    return Err(stale());
                }
                let refused = |field_errors| ResolveDto {
                    field_errors,
                    next: None,
                    state: None,
                };
                let ch = match choices(&o.vault, &d, picked) {
                    Ok(c) => c,
                    Err(e) => return Ok(refused(e)),
                };
                match engine::resolve_checked(&mut o.vault, &dir, &path, &ch, Some(&seen))? {
                    Resolved::Refused(r) => Ok(refused(vec![FieldErrorDto {
                        key: r.key,
                        message: r.message,
                    }])),
                    Resolved::Stale => Err(stale()),
                    Resolved::Made(_) => Ok(ResolveDto {
                        field_errors: vec![],
                        next: next_conflict(&dir)?,
                        state: None,
                    }),
                }
            })
        })
        .await?;
        if out.field_errors.is_empty() {
            out.state = round(self, emitter, id, Op::SyncNow).await.ok();
        }
        Ok(out)
    }
}

/// Its own kind: the UI shows the conflict again, and never mistakes another failure for this.
fn stale() -> AppError {
    AppError::new("Stale", "this conflict changed since it was shown")
}

fn next_conflict(dir: &Path) -> Result<Option<String>> {
    Ok(engine::pending_conflicts(dir)?
        .into_iter()
        .next()
        .map(|c| c.path))
}

#[tauri::command]
#[specta::specta]
pub async fn list_conflicts(
    state: State<'_, Arc<AppState>>,
    vault_id: String,
) -> Result<Vec<ConflictItemDto>> {
    blocking(state.inner(), move |s| s.list_conflicts(&vault_id)).await
}

#[tauri::command]
#[specta::specta]
pub async fn conflict_detail(
    state: State<'_, Arc<AppState>>,
    vault_id: String,
    path: String,
) -> Result<ConflictDto> {
    blocking(state.inner(), move |s| s.conflict_detail(&vault_id, &path)).await
}

#[tauri::command]
#[specta::specta]
pub async fn resolve_conflict(
    app: AppHandle,
    state: State<'_, Arc<AppState>>,
    vault_id: String,
    path: String,
    choices: Vec<ResolveChoiceDto>,
    seen: String,
) -> Result<ResolveDto> {
    state
        .inner()
        .resolve_conflict_flow(Arc::new(AppEmitter(app)), &vault_id, path, choices, seen)
        .await
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::commands::members::{my_bundle, AccessRuleDto, LevelDto};
    use crate::commands::vaults::tests::{bare, emitter, form, send};
    use hopkeel_core::change::Signer;
    use hopkeel_core::policy::Role;
    use secrecy::ExposeSecret;

    fn git(dir: &Path, args: &[&str]) -> String {
        let out = std::process::Command::new("git")
            .arg("-C")
            .arg(dir)
            .args(args)
            .output()
            .unwrap();
        assert!(out.status.success(), "{out:?}");
        String::from_utf8(out.stdout).unwrap().trim().to_owned()
    }

    /// A set-up app whose person and device are named `name`.
    fn named(name: &str) -> (tempfile::TempDir, Arc<AppState>) {
        let (d, s) = crate::state::test_support::state();
        s.setup("correct horse battery".into(), name.into())
            .unwrap();
        (d, Arc::new(s))
    }

    struct World {
        _dirs: Vec<tempfile::TempDir>,
        url: String,
        a: Arc<AppState>,
        cara: Arc<AppState>,
        vid: String,
        id: EntityId,
        db: String,
    }

    /// Anna (admin) and Cara (admin) share "Platform" holding prod/db, with a sealed DB_PW.
    async fn world() -> World {
        let (rt, url) = bare();
        let (da, a) = named("anna");
        let t = a
            .create_team_vault(emitter(), "Platform".into(), form(&url))
            .await
            .unwrap();
        let id = parse_id(&t.id).unwrap();
        let (dc, cara) = named("cara");
        let mut cb = cara.with(|u| my_bundle(u)).unwrap();
        // Her person's name differs from her device's ("cara"), so naming by device is caught.
        cb.name = "Cara Jones".into();
        a.add_person_bundle(emitter(), id, &cb, Role::Admin, &[] as &[AccessRuleDto])
            .unwrap();
        let f: crate::commands::hosts::HostForm = serde_json::from_value(serde_json::json!({
            "vault_id": t.id, "label": "db", "hostname": "db.example.com", "folder": ["prod"],
            "no_identity": false, "tags": [], "no_proxy": false,
            "env": {"DB_PW": {"value": "s3cret", "sealed": true, "keep": null, "unseal": false}},
        }))
        .unwrap();
        let db = a.save_host(f).unwrap();
        send(&a, id).await.unwrap();
        cara.add_team_vault(emitter(), form(&url)).await.unwrap();
        cara.trust_first_use(t.id.clone()).unwrap();
        assert_eq!(
            round(&cara, emitter(), id, Op::SyncNow).await.unwrap(),
            SyncStateDto::UpToDate
        );
        World {
            _dirs: vec![rt, da, dc],
            url,
            a,
            cara,
            vid: t.id,
            id,
            db,
        }
    }

    /// Edits host `id` through the host editor's save.
    fn edit(s: &AppState, id: &str, f: impl FnOnce(&mut serde_json::Value)) {
        let mut j = serde_json::to_value(s.get_host(id.into()).unwrap()).unwrap();
        f(&mut j);
        s.save_host(serde_json::from_value(j).unwrap()).unwrap();
    }

    fn sealed(v: &str) -> impl FnOnce(&mut serde_json::Value) + '_ {
        move |j| j["env"] = serde_json::json!({"DB_PW": {"value": v, "sealed": true, "keep": null, "unseal": false}})
    }

    fn root(s: &AppState, id: EntityId) -> std::path::PathBuf {
        s.with(|u| Ok(u.vaults.get(id).unwrap().path.clone()))
            .unwrap()
    }

    fn file(s: &AppState, id: EntityId, rel: &str) -> String {
        std::fs::read_to_string(root(s, id).join(rel)).unwrap()
    }

    fn sealed_id(text: &str) -> String {
        let t: toml::Table = text.parse().unwrap();
        t["env"]["DB_PW"]["sealed"].as_str().unwrap().to_owned()
    }

    /// The DB_PW value `s` opens with its own key, from its copy of the vault.
    fn opens(s: &AppState, id: EntityId) -> String {
        let rel = format!("secrets/{}.age", sealed_id(&file(s, id, DB)));
        let blob = std::fs::read(root(s, id).join(rel)).unwrap();
        s.with(|u| {
            let v =
                hopkeel_core::crypto::secrets::open(&blob, u.keys.age_identity().unwrap()).unwrap();
            Ok(String::from_utf8(v.expose_secret().to_vec()).unwrap())
        })
        .unwrap()
    }

    async fn sync(s: &Arc<AppState>, id: EntityId) -> SyncStateDto {
        send(s, id).await.unwrap()
    }

    const DB: &str = "hosts/prod/db.toml";

    fn kp(key: &str) -> Vec<String> {
        if key.is_empty() {
            vec![]
        } else {
            key.split('.').map(str::to_owned).collect()
        }
    }

    fn choose(key: &str, choice: ChoiceDto) -> Vec<ResolveChoiceDto> {
        vec![ResolveChoiceDto {
            key: kp(key),
            choice,
        }]
    }

    fn name_in(s: &AppState, id: EntityId) -> String {
        s.with(|u| {
            let v = &u.vaults.get(id).unwrap().vault;
            Ok(v.policy().member(u.keys.person()).unwrap().name.clone())
        })
        .unwrap()
    }

    fn head(s: &AppState, id: &str) -> String {
        git(&s.paths.teams.join(id), &["rev-parse", "HEAD"])
    }

    impl World {
        async fn resolve(&self, key: &str, c: ChoiceDto, seen: String) -> ResolveDto {
            self.a
                .resolve_conflict_flow(emitter(), &self.vid, DB.into(), choose(key, c), seen)
                .await
                .unwrap()
        }
    }

    /// Both change the sealed DB_PW: the field reads "changed" on both sides, offers no Edit,
    /// and neither sealed id nor value reaches the DTO. An edit is refused by the core and
    /// writes nothing; Mine moves only the sealed reference. The next time, Theirs moves it the
    /// other way, and both members open the value it names.
    #[tokio::test(flavor = "multi_thread")]
    async fn secret_field_has_no_edit_and_never_shows_value() {
        let w = world().await;
        edit(&w.cara, &w.db, sealed("cara-pw"));
        edit(&w.a, &w.db, sealed("anna-pw"));
        let mine_id = sealed_id(&file(&w.a, w.id, DB));
        assert_eq!(sync(&w.cara, w.id).await, SyncStateDto::UpToDate);
        let theirs_id = sealed_id(&file(&w.cara, w.id, DB));
        assert_eq!(
            sync(&w.a, w.id).await,
            SyncStateDto::Conflicts {
                paths: vec![DB.into()]
            }
        );
        let d = w.a.conflict_detail(&w.vid, DB).unwrap();
        assert_eq!(d.fields.len(), 1, "{d:?}");
        let f = &d.fields[0];
        assert_eq!(f.key, kp("env.DB_PW.sealed"));
        assert!(f.secret && !f.editable, "{f:?}");
        assert_eq!((f.mine.as_str(), f.theirs.as_str()), ("changed", "changed"));
        assert_eq!(
            (f.mine_raw.as_deref(), f.theirs_raw.as_deref()),
            (None, None)
        );
        let json = serde_json::to_string(&d).unwrap();
        for leak in [
            &mine_id,
            &theirs_id,
            "cara-pw",
            "anna-pw",
            "s3cret",
            "age-encryption",
        ] {
            assert!(!json.contains(leak), "{leak} in {json}");
        }
        let before = head(&w.a, &w.vid);
        let key = "env.DB_PW.sealed";
        for c in [
            ChoiceDto::Edit("plain".into()),
            ChoiceDto::Edit(String::new()),
        ] {
            let r = w.resolve(key, c, d.seen.clone()).await;
            assert_eq!(r.field_errors.len(), 1, "{r:?}");
            assert_eq!(r.field_errors[0].key, kp(key), "refused by the core: {r:?}");
            assert!(r.field_errors[0].message.contains("secret"), "{r:?}");
        }
        assert_eq!(head(&w.a, &w.vid), before, "nothing written");
        assert_eq!(w.a.list_conflicts(&w.vid).unwrap().len(), 1);
        let r = w.resolve(key, ChoiceDto::Mine, d.seen).await;
        assert!(r.field_errors.is_empty(), "{r:?}");
        assert_eq!(
            sealed_id(&file(&w.a, w.id, DB)),
            mine_id,
            "mine's sealed reference"
        );
        assert_eq!(r.state, Some(SyncStateDto::UpToDate));

        // Theirs, the next time.
        sync(&w.cara, w.id).await;
        edit(&w.cara, &w.db, sealed("cara-pw-2"));
        edit(&w.a, &w.db, sealed("anna-pw-2"));
        sync(&w.cara, w.id).await;
        let theirs_id = sealed_id(&file(&w.cara, w.id, DB));
        sync(&w.a, w.id).await;
        let d = w.a.conflict_detail(&w.vid, DB).unwrap();
        let r = w.resolve(key, ChoiceDto::Theirs, d.seen).await;
        assert!(r.field_errors.is_empty(), "{r:?}");
        assert_eq!(
            sealed_id(&file(&w.a, w.id, DB)),
            theirs_id,
            "theirs' sealed reference"
        );
        sync(&w.cara, w.id).await;
        assert_eq!(
            (opens(&w.a, w.id), opens(&w.cara, w.id)),
            ("cara-pw-2".into(), "cara-pw-2".into())
        );
    }

    /// Resolve and push writes one change, clears the conflict, and the round pushes it: the
    /// other member gets the result. A bad edit is a field error; a stale view is refused.
    #[tokio::test(flavor = "multi_thread")]
    async fn resolve_and_push_clears_conflict() {
        let w = world().await;
        edit(&w.cara, &w.db, |j| {
            j["hostname"] = "cara.example.com".into()
        });
        edit(&w.a, &w.db, |j| {
            j["hostname"] = "anna.example.com".into();
            j["port"] = 2222.into();
        });
        sync(&w.cara, w.id).await;
        sync(&w.a, w.id).await;
        let l = w.a.list_conflicts(&w.vid).unwrap();
        assert_eq!(
            l,
            vec![ConflictItemDto {
                path: DB.into(),
                label: "db".into(),
                host_id: Some(w.db.clone()),
            }]
        );
        let d = w.a.conflict_detail(&w.vid, DB).unwrap();
        assert_eq!(d.place, "Platform / prod / db");
        assert_eq!(d.fields.len(), 1);
        let f = &d.fields[0];
        assert_eq!(
            (
                f.key.clone(),
                f.label.as_str(),
                f.mine.as_str(),
                f.theirs.as_str()
            ),
            (
                kp("hostname"),
                "Address",
                "anna.example.com",
                "cara.example.com"
            )
        );
        assert_eq!(f.theirs_raw.as_deref(), Some("cara.example.com"));
        assert!(f.editable && !f.secret);
        assert!(d.mine_at.is_some() && d.theirs_at.is_some());
        let port = d.auto.iter().find(|a| a.key == kp("port")).unwrap();
        assert_eq!(
            (port.from, port.value.as_deref()),
            (AutoFrom::You, Some("2222"))
        );
        assert!(d
            .auto
            .iter()
            .any(|a| a.key == kp("label") && a.from == AutoFrom::Same));
        assert!(d.earlier_mine.is_empty());

        let dir = w.a.paths.teams.join(&w.vid);
        let before = head(&w.a, &w.vid);
        let r = w
            .resolve("hostname", ChoiceDto::Edit(" ".into()), d.seen.clone())
            .await;
        assert_eq!(r.field_errors[0].key, kp("hostname"), "{r:?}");
        let r = w.resolve("label", ChoiceDto::Mine, d.seen.clone()).await;
        assert_eq!(r.field_errors[0].key, kp("label"), "{r:?}");
        let e =
            w.a.resolve_conflict_flow(
                emitter(),
                &w.vid,
                DB.into(),
                choose("hostname", ChoiceDto::Mine),
                "0".repeat(64),
            )
            .await
            .unwrap_err();
        assert_eq!(e.kind, "Stale");
        assert_eq!(head(&w.a, &w.vid), before, "nothing written");
        // An edit of a reference can't name a missing entity; the merged host is checked as the
        // host editor checks a save.
        w.a.with(|u| {
            let v = &u.vaults.get(w.id).unwrap().vault;
            assert!(edit_value(v, "jump", "nowhere")
                .unwrap_err()
                .contains("No host"));
            assert!(edit_value(v, "identity", "nobody").is_err());
            assert_eq!(
                edit_value(v, "jump", "db").unwrap(),
                Some(toml::Value::Array(vec![toml::Value::String(w.db.clone())]))
            );
            assert!(edit_value(v, "port", "0").is_err());
            assert_eq!(edit_value(v, "port", "").unwrap(), None, "clears");
            assert_eq!(
                edit_value(v, "username", "a b").unwrap_err(),
                "A username can't contain spaces"
            );
            let now = std::fs::read_to_string(u.vaults.get(w.id).unwrap().path.join(DB)).unwrap();
            assert!(check_host(v, now.as_bytes()).is_ok());
            let id = EntityId::new();
            let bad = [
                now.replace("cara.example.com", " "),
                format!("identity = \"{id}\"\n{now}"),
                format!("username = \"a b\"\n{now}"),
                now.replace("hostname", "host_name"),
            ];
            for b in bad {
                assert!(check_host(v, b.as_bytes()).is_err(), "{b}");
            }
            Ok(())
        })
        .unwrap();

        let r = w
            .resolve(
                "hostname",
                ChoiceDto::Edit("both.example.com".into()),
                d.seen,
            )
            .await;
        assert!(r.field_errors.is_empty(), "{r:?}");
        assert_eq!(
            (r.next.clone(), r.state.clone()),
            (None, Some(SyncStateDto::UpToDate))
        );
        assert_eq!(
            git(&dir, &["rev-list", "--count", &format!("{before}..HEAD")]),
            "1",
            "one change"
        );
        assert_eq!(
            git(Path::new(&w.url), &["rev-parse", "main"]),
            head(&w.a, &w.vid)
        );
        assert!(w.a.list_conflicts(&w.vid).unwrap().is_empty());
        assert!(w.a.conflict_detail(&w.vid, DB).is_err());
        assert_eq!(sync(&w.cara, w.id).await, SyncStateDto::UpToDate);
        let h = w.cara.get_host(w.db.clone()).unwrap();
        assert_eq!(
            (h.hostname.as_str(), h.port),
            ("both.example.com", Some(2222))
        );
    }

    /// An edit starts from the side's value, never from "removed": a side with no value has no
    /// raw value, and an empty edit clears the optional field.
    #[tokio::test(flavor = "multi_thread")]
    async fn an_empty_edit_clears_an_optional_field() {
        let w = world().await;
        edit(&w.a, &w.db, |j| j["username"] = "u0".into());
        sync(&w.a, w.id).await;
        sync(&w.cara, w.id).await;
        edit(&w.cara, &w.db, |j| j["username"] = serde_json::Value::Null);
        edit(&w.a, &w.db, |j| j["username"] = "anna".into());
        sync(&w.cara, w.id).await;
        sync(&w.a, w.id).await;
        let d = w.a.conflict_detail(&w.vid, DB).unwrap();
        let f = &d.fields[0];
        assert_eq!(f.key, kp("username"));
        assert_eq!(
            (f.theirs.as_str(), f.theirs_raw.as_deref()),
            ("removed", None)
        );
        assert_eq!(f.mine_raw.as_deref(), Some("anna"));
        let r = w
            .resolve("username", ChoiceDto::Edit(String::new()), d.seen)
            .await;
        assert!(r.field_errors.is_empty(), "{r:?}");
        let text = file(&w.a, w.id, DB);
        assert!(
            !text.contains("username") && !text.contains("removed"),
            "{text}"
        );
    }

    /// The other side is named only when the team's verifier names it: Cara's signed change
    /// names her (not Anna); an outside edit this device accepted names no one.
    #[tokio::test(flavor = "multi_thread")]
    async fn theirs_name_only_when_team_verified() {
        let w = world().await;
        let (anna, cara) = (name_in(&w.a, w.id), name_in(&w.cara, w.id));
        assert_ne!(anna, cara);
        edit(&w.cara, &w.db, |j| {
            j["hostname"] = "cara.example.com".into()
        });
        edit(&w.a, &w.db, |j| j["hostname"] = "anna.example.com".into());
        sync(&w.cara, w.id).await;
        sync(&w.a, w.id).await;
        assert_eq!(cara, "Cara Jones");
        let d = w.a.conflict_detail(&w.vid, DB).unwrap();
        assert_eq!((d.theirs_by.clone(), d.theirs_own), (Some(cara), false));
        let r = w.resolve("hostname", ChoiceDto::Mine, d.seen).await;
        assert!(r.field_errors.is_empty());
        sync(&w.cara, w.id).await;

        // An outside edit (no member signed it), accepted here while a local edit waits.
        let tmp = tempfile::tempdir().unwrap();
        let c = tmp.path().join("c");
        git(tmp.path(), &["clone", "-q", &w.url, c.to_str().unwrap()]);
        let f = c.join(DB);
        let t = std::fs::read_to_string(&f).unwrap();
        std::fs::write(&f, t.replace("anna.example.com", "web.example.com")).unwrap();
        git(
            &c,
            &[
                "-c",
                "user.name=web",
                "-c",
                "user.email=w@example.com",
                "commit",
                "-qam",
                "web",
            ],
        );
        git(&c, &["push", "-q", "origin", "HEAD:main"]);
        let u = git(&c, &["rev-parse", "HEAD"]);
        edit(&w.a, &w.db, |j| j["hostname"] = "anna-2.example.com".into());
        assert_eq!(
            sync(&w.a, w.id).await,
            SyncStateDto::WaitingForReview { unverified: 1 }
        );
        w.a.accept_change_flow(emitter(), &w.vid, &u).await.unwrap();
        let d = w.a.conflict_detail(&w.vid, DB).unwrap();
        assert_eq!(d.fields[0].theirs, "web.example.com");
        assert_eq!(d.theirs_by, None, "not team-verified: from the server");
    }

    /// A repeat conflict keeps the earlier local version, exposed as "Earlier versions of mine".
    #[tokio::test(flavor = "multi_thread")]
    async fn earlier_mine_exposed_and_bounded() {
        let w = world().await;
        for (a, c) in [("anna-1", "cara-1"), ("anna-2", "cara-2")] {
            edit(&w.cara, &w.db, |j| {
                j["hostname"] = format!("{c}.example.com").into()
            });
            edit(&w.a, &w.db, |j| {
                j["hostname"] = format!("{a}.example.com").into()
            });
            sync(&w.cara, w.id).await;
            sync(&w.a, w.id).await;
        }
        let d = w.a.conflict_detail(&w.vid, DB).unwrap();
        assert_eq!(d.fields[0].mine, "anna-2.example.com");
        assert_eq!(d.earlier_mine.len(), 1, "{d:?}");
        let e = &d.earlier_mine[0];
        assert!(e.at.is_some() && !e.deleted);
        assert_eq!(
            e.fields,
            vec![EarlierFieldDto {
                label: "Address".into(),
                value: "anna-1.example.com".into()
            }]
        );
        assert_eq!(d.earlier_dropped, 0);
    }

    /// The view changes under the flyover (the other side edits again and a round brings it):
    /// the resolve made for the old view is refused, nothing written; the new view shows it.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_resolve_for_a_view_that_changed_is_refused() {
        let w = world().await;
        edit(&w.cara, &w.db, |j| {
            j["hostname"] = "cara.example.com".into()
        });
        edit(&w.a, &w.db, |j| j["hostname"] = "anna.example.com".into());
        sync(&w.cara, w.id).await;
        sync(&w.a, w.id).await;
        let d = w.a.conflict_detail(&w.vid, DB).unwrap();
        edit(&w.cara, &w.db, |j| {
            j["hostname"] = "cara-2.example.com".into()
        });
        sync(&w.cara, w.id).await;
        sync(&w.a, w.id).await;
        let before = head(&w.a, &w.vid);
        let e =
            w.a.resolve_conflict_flow(
                emitter(),
                &w.vid,
                DB.into(),
                choose("hostname", ChoiceDto::Theirs),
                d.seen,
            )
            .await
            .unwrap_err();
        assert_eq!(e.kind, "Stale");
        assert_eq!(head(&w.a, &w.vid), before);
        let d = w.a.conflict_detail(&w.vid, DB).unwrap();
        assert_eq!(d.fields[0].theirs, "cara-2.example.com");
    }

    fn unplug(url: &str) -> impl FnOnce() {
        let (from, to) = (
            std::path::PathBuf::from(url),
            std::path::PathBuf::from(format!("{url}.away")),
        );
        std::fs::rename(&from, &to).unwrap();
        move || std::fs::rename(&to, &from).unwrap()
    }

    /// Offline first: the resolve is committed and queued, the conflict cleared; the next round
    /// that reaches the server pushes it. Mine / Theirs are never refused for a field nobody was
    /// asked about (Cara's jump to a host Anna deleted rides along with Theirs).
    #[tokio::test(flavor = "multi_thread")]
    async fn offline_resolve_queues_and_mine_or_theirs_is_never_dead_ended() {
        let w = world().await;
        let mut hop = crate::commands::vaults::tests::host(&w.vid, "hop");
        hop.folder = vec!["prod".into()];
        let hop = w.a.save_host(hop).unwrap();
        sync(&w.a, w.id).await;
        sync(&w.cara, w.id).await;
        edit(&w.cara, &w.db, |j| {
            j["hostname"] = "cara.example.com".into();
            j["jump"] = serde_json::json!([hop]);
        });
        w.a.delete_host(hop.clone()).unwrap();
        edit(&w.a, &w.db, |j| j["hostname"] = "anna.example.com".into());
        sync(&w.cara, w.id).await;
        sync(&w.a, w.id).await;
        let d = w.a.conflict_detail(&w.vid, DB).unwrap();
        assert_eq!(d.fields.len(), 1, "{d:?}");
        let dir = w.a.paths.teams.join(&w.vid);
        let before = head(&w.a, &w.vid);
        let back = unplug(&w.url);
        let r = w.resolve("hostname", ChoiceDto::Theirs, d.seen).await;
        assert!(r.field_errors.is_empty(), "{r:?}");
        assert!(
            matches!(r.state, Some(SyncStateDto::Offline { .. })),
            "{r:?}"
        );
        assert_eq!(
            git(&dir, &["rev-list", "--count", &format!("{before}..HEAD")]),
            "1",
            "committed, queued"
        );
        assert!(w.a.list_conflicts(&w.vid).unwrap().is_empty());
        back();
        assert_eq!(sync(&w.a, w.id).await, SyncStateDto::UpToDate);
        assert_eq!(
            git(Path::new(&w.url), &["rev-parse", "main"]),
            head(&w.a, &w.vid)
        );
    }

    /// A delete against an edit conflicts as a whole file: one row, Mine / Theirs only, no
    /// bytes shown; Mine (the delete) resolves it.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_whole_file_conflict_is_mine_or_theirs() {
        let w = world().await;
        edit(&w.cara, &w.db, |j| {
            j["hostname"] = "cara.example.com".into()
        });
        w.a.delete_host(w.db.clone()).unwrap();
        sync(&w.cara, w.id).await;
        sync(&w.a, w.id).await;
        let d = w.a.conflict_detail(&w.vid, DB).unwrap();
        assert!(d.whole_file);
        assert_eq!(d.fields.len(), 1);
        let f = &d.fields[0];
        assert_eq!(
            (
                f.key.clone(),
                f.mine.as_str(),
                f.theirs.as_str(),
                f.editable
            ),
            (vec![], "deleted", "changed", false)
        );
        assert!(!serde_json::to_string(&d)
            .unwrap()
            .contains("cara.example.com"));
        let r = w.resolve("", ChoiceDto::Mine, d.seen).await;
        assert!(r.field_errors.is_empty(), "{r:?}");
        assert_eq!(r.state, Some(SyncStateDto::UpToDate));
        assert!(w.a.get_host(w.db.clone()).is_err(), "deleted, as mine");
    }

    /// Delete against edit with a sealed value: the delete took the host's sealed file with it.
    /// Keeping the edited host (Mine here, Theirs the other way round) brings the sealed file
    /// back from that side, re-sealed for today's readers: the other member opens it. With the
    /// sealed file on neither side, the resolve is refused and nothing written.
    #[tokio::test(flavor = "multi_thread")]
    async fn keeping_an_edited_host_brings_back_its_sealed_value() {
        // Mine: Cara deletes, Anna edits and keeps hers.
        let w = world().await;
        w.cara.delete_host(w.db.clone()).unwrap();
        edit(&w.a, &w.db, |j| j["hostname"] = "anna.example.com".into());
        sync(&w.cara, w.id).await;
        sync(&w.a, w.id).await;
        let d = w.a.conflict_detail(&w.vid, DB).unwrap();
        assert!(d.whole_file, "{d:?}");
        let r = w.resolve("", ChoiceDto::Mine, d.seen).await;
        assert!(r.field_errors.is_empty(), "{r:?}");
        assert_eq!(r.state, Some(SyncStateDto::UpToDate));
        assert_eq!(opens(&w.a, w.id), "s3cret");
        // The restored sealed file is a secret added back: it waits in Ready to send (owner R2).
        sync(&w.a, w.id).await;
        assert_eq!(sync(&w.cara, w.id).await, SyncStateDto::UpToDate);
        assert_eq!(
            opens(&w.cara, w.id),
            "s3cret",
            "Cara opens the restored value"
        );

        // Theirs: Anna deletes, Cara edits; Anna keeps Cara's.
        let w = world().await;
        edit(&w.cara, &w.db, |j| {
            j["hostname"] = "cara.example.com".into()
        });
        w.a.delete_host(w.db.clone()).unwrap();
        sync(&w.cara, w.id).await;
        sync(&w.a, w.id).await;
        let d = w.a.conflict_detail(&w.vid, DB).unwrap();
        let r = w.resolve("", ChoiceDto::Theirs, d.seen).await;
        assert!(r.field_errors.is_empty(), "{r:?}");
        assert_eq!(opens(&w.a, w.id), "s3cret");
        sync(&w.a, w.id).await;
        sync(&w.cara, w.id).await;
        assert_eq!(opens(&w.cara, w.id), "s3cret");

        // Gone on both sides: the saved heads point before the host existed.
        let w = world().await;
        w.cara.delete_host(w.db.clone()).unwrap();
        edit(&w.a, &w.db, |j| j["hostname"] = "anna.example.com".into());
        sync(&w.cara, w.id).await;
        sync(&w.a, w.id).await;
        let dir = w.a.paths.teams.join(&w.vid);
        let first = git(&dir, &["rev-list", "--max-parents=0", "HEAD"]);
        let kept = w.a.conflicts_dir(w.id).join(format!("{DB}.toml"));
        let text = std::fs::read_to_string(&kept).unwrap();
        let t: toml::Table = text.parse().unwrap();
        let text = text
            .replace(t["mine_head"].as_str().unwrap(), &first)
            .replace(t["theirs_head"].as_str().unwrap(), &first);
        std::fs::write(&kept, text).unwrap();
        let d = w.a.conflict_detail(&w.vid, DB).unwrap();
        let before = head(&w.a, &w.vid);
        let r = w.resolve("", ChoiceDto::Mine, d.seen).await;
        assert_eq!(r.field_errors.len(), 1, "{r:?}");
        assert_eq!(r.field_errors[0].key, kp("env.DB_PW.sealed"));
        assert_eq!(head(&w.a, &w.vid), before, "nothing written");
    }

    /// A choice peers would refuse (M3-R7) is a field error before any commit: Ben, an editor of
    /// prod/ only, can't make his edit jump through a staging host; through a prod host he can.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_choice_the_team_would_refuse_is_a_field_error() {
        let w = world().await;
        let mut ids = vec![];
        for (label, folder) in [("p1", "prod"), ("p2", "prod"), ("stg", "staging")] {
            let mut h = crate::commands::vaults::tests::host(&w.vid, label);
            h.folder = vec![folder.into()];
            ids.push(w.a.save_host(h).unwrap());
        }
        let (_dben, ben) = named("ben");
        let bb = ben.with(|u| my_bundle(u)).unwrap();
        let rules = [AccessRuleDto {
            area: "prod".into(),
            level: LevelDto::Editor,
        }];
        w.a.add_person_bundle(emitter(), w.id, &bb, Role::Member, &rules)
            .unwrap();
        sync(&w.a, w.id).await;
        ben.add_team_vault(emitter(), form(&w.url)).await.unwrap();
        ben.trust_first_use(w.vid.clone()).unwrap();
        assert_eq!(sync(&ben, w.id).await, SyncStateDto::UpToDate);
        edit(&w.a, &w.db, |j| j["jump"] = serde_json::json!([ids[0]]));
        edit(&ben, &w.db, |j| j["jump"] = serde_json::json!([ids[1]]));
        sync(&w.a, w.id).await;
        assert!(matches!(
            sync(&ben, w.id).await,
            SyncStateDto::Conflicts { .. }
        ));
        let d = ben.conflict_detail(&w.vid, DB).unwrap();
        assert_eq!(d.fields[0].key, kp("jump"));
        let before = head(&ben, &w.vid);
        let go = |c: ChoiceDto| {
            ben.resolve_conflict_flow(
                emitter(),
                &w.vid,
                DB.into(),
                choose("jump", c),
                d.seen.clone(),
            )
        };
        let r = go(ChoiceDto::Edit("stg".into())).await.unwrap();
        assert_eq!(r.field_errors.len(), 1, "{r:?}");
        assert_eq!(r.field_errors[0].key, kp("jump"));
        assert!(
            r.field_errors[0].message.contains("team wouldn't accept"),
            "{r:?}"
        );
        assert_eq!(head(&ben, &w.vid), before, "nothing written");
        let r = go(ChoiceDto::Edit("p1 › p2".into())).await.unwrap();
        assert!(r.field_errors.is_empty(), "{r:?}");
        assert_eq!(r.state, Some(SyncStateDto::UpToDate), "peers accept it");
    }

    /// A malformed or unknown saved head only leaves a side untimed and unnamed: the detail, the
    /// list and the resolve still work. A damaged file never quotes its text in the error.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_bad_saved_head_never_breaks_the_conflict() {
        let w = world().await;
        edit(&w.cara, &w.db, |j| {
            j["hostname"] = "cara.example.com".into()
        });
        edit(&w.a, &w.db, |j| j["hostname"] = "anna.example.com".into());
        sync(&w.cara, w.id).await;
        sync(&w.a, w.id).await;
        let kept = w.a.conflicts_dir(w.id).join(format!("{DB}.toml"));
        let text = std::fs::read_to_string(&kept).unwrap();
        let t: toml::Table = text.parse().unwrap();
        let text = text
            .replace(t["mine_head"].as_str().unwrap(), &"0".repeat(40))
            .replace(t["theirs_head"].as_str().unwrap(), "zz");
        std::fs::write(&kept, &text).unwrap();
        assert_eq!(w.a.list_conflicts(&w.vid).unwrap().len(), 1);
        let d = w.a.conflict_detail(&w.vid, DB).unwrap();
        assert_eq!(
            (d.theirs_by.clone(), d.mine_at, d.theirs_at),
            (None, None, None)
        );
        let r = w.resolve("hostname", ChoiceDto::Theirs, d.seen).await;
        assert!(r.field_errors.is_empty(), "{r:?}");
        // Damaged: the error is the fixed text.
        std::fs::create_dir_all(kept.parent().unwrap()).unwrap();
        std::fs::write(&kept, "path = \"hosts/prod/db.toml\"\nmine = SECRET-LINE\n").unwrap();
        let e = w.a.conflict_detail(&w.vid, DB).unwrap_err();
        assert!(!e.message.contains("SECRET-LINE"), "{e:?}");
        assert!(e.message.contains("is damaged"), "{e:?}");
    }

    /// While a round holds the vault, every conflict command is Busy, never "unknown vault".
    #[tokio::test(flavor = "multi_thread")]
    async fn conflicts_are_busy_while_a_round_holds_the_vault() {
        let w = world().await;
        let (parked_tx, parked) = tokio::sync::oneshot::channel();
        let (resume, resume_rx) = tokio::sync::oneshot::channel();
        crate::state::guard(&w.a.hooks.park_at).insert("sync", (parked_tx, resume_rx));
        let first = tokio::spawn({
            let s = w.a.clone();
            let id = w.id;
            async move { round(&s, emitter(), id, Op::Background).await }
        });
        parked.await.unwrap();
        assert_eq!(w.a.list_conflicts(&w.vid).unwrap_err().kind, "Busy");
        assert_eq!(w.a.conflict_detail(&w.vid, DB).unwrap_err().kind, "Busy");
        let e =
            w.a.resolve_conflict_flow(emitter(), &w.vid, DB.into(), vec![], String::new())
                .await
                .unwrap_err();
        assert_eq!(e.kind, "Busy");
        resume.send(()).unwrap();
        let _ = first.await.unwrap();
    }
}
