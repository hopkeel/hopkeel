//! Resolve conflict (§6.6, P112; board M3Conflicts): the files a sync left in conflict, one
//! file's fields (mine, theirs, and what merged on its own), and the resolve: Mine, Theirs or an
//! edit per field, written as one signed change through the core's `resolve`, then a sync round
//! (offline, the change queues). A secret field never shows a value or its sealed id, and an edit
//! of one is refused in core; the other side is named only as the team's verifier names it.
use std::path::Path;
use std::sync::Arc;

use hopkeel_core::change::Signer;
use hopkeel_core::merge::Choice;
use hopkeel_core::model::{EntityId, Host};
use hopkeel_core::store::VaultStore;
use hopkeel_core::sync::conflict::{conflict_detail as detail_of, ConflictDetail, Took};
use hopkeel_core::sync::engine;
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
    /// Dotted key path; empty for a file that conflicts as a whole.
    pub key: String,
    pub label: String,
    /// As shown: names for entity ids; "changed" for a secret, "removed" when the side has none.
    pub mine: String,
    pub theirs: String,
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
    pub key: String,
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
    /// The other side as the team's verifier names it ("Priya"); None: say "from the server".
    pub theirs_by: Option<String>,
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
    Edit(String),
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Type)]
pub struct ResolveChoiceDto {
    pub key: String,
    pub choice: ChoiceDto,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Type)]
pub struct FieldErrorDto {
    /// The field's key; empty for the file as a whole.
    pub key: String,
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
        "startup_snippet" => "Startup snippet".into(),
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

/// "Priya" when every change the other side made to the file verifies for the team as hers;
/// "you on laptop-2" for another of this person's devices; None otherwise.
fn theirs_by(
    st: &dyn VaultStore,
    trust: Option<&TrustState>,
    d: &ConflictDetail,
    me: Option<&str>,
) -> Option<String> {
    let trust = trust?;
    let view = TeamView::new(st, trust);
    let mut who: Option<(String, String)> = None;
    for c in &d.theirs_changes {
        let s = view.signer(st, c).ok()?.ok()?;
        if s.person.is_empty() || who.as_ref().is_some_and(|(p, _)| *p != s.person) {
            return None;
        }
        who = Some((s.person, s.device));
    }
    let (person, device) = who?;
    Some(if Some(person.as_str()) == me {
        format!("you on {device}")
    } else {
        person
    })
}

fn detail_dto(
    v: &Vault,
    trust: Option<&TrustState>,
    me: Option<&str>,
    d: &ConflictDetail,
) -> Result<ConflictDto> {
    let st = v
        .store()
        .ok_or_else(|| AppError::invalid("this vault has no history"))?;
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
        (None, _) => "removed".to_owned(),
        (Some(_), true) => "changed".to_owned(),
        (Some(x), false) => names(v, x),
    };
    let mut fields = vec![];
    let mut auto = vec![];
    for (i, r) in d.rows.iter().enumerate() {
        let key = r.key.join(".");
        let (lbl, at) = (key_label(&r.key), pos(&r.key, i));
        if r.took == Took::Choose {
            let mine = if d.whole_file {
                r.mine.clone().unwrap_or_default()
            } else {
                show(&r.mine, r.secret)
            };
            let theirs = if d.whole_file {
                r.theirs.clone().unwrap_or_default()
            } else {
                show(&r.theirs, r.secret)
            };
            fields.push(ConflictFieldDto {
                editable: !r.secret && is_host(&d.path) && EDITABLE.contains(&key.as_str()),
                key,
                label: lbl,
                mine,
                theirs,
                secret: r.secret,
                pos: at,
            });
        } else {
            let value = match r.took {
                Took::Mine => &r.mine,
                _ => &r.theirs,
            };
            auto.push(ConflictAutoDto {
                key,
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
    let earlier_mine = d
        .earlier
        .iter()
        .map(|e| EarlierMineDto {
            at: secs(st, e.change.as_ref()),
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
    Ok(ConflictDto {
        vault_id: v.id().to_string(),
        path: d.path.clone(),
        host_label,
        place,
        whole_file: d.whole_file,
        fields,
        auto,
        mine_at: secs(st, d.mine_change.as_ref()),
        theirs_by: theirs_by(st, trust, d, me),
        theirs_at: secs(st, d.theirs_changes.first()),
        earlier_mine,
        earlier_dropped: u32::try_from(d.earlier_dropped).unwrap_or(u32::MAX),
        seen: d.seen.clone(),
    })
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

/// An edit's text as the field's value, checked as the host editor checks it.
fn edit_value(v: &Vault, key: &str, text: &str) -> std::result::Result<toml::Value, String> {
    let t = text.trim();
    let s = |x: &str| toml::Value::String(x.to_owned());
    match key {
        "label" | "hostname" if t.is_empty() => {
            Err("Enter a value, or choose mine or theirs".into())
        }
        "label" | "hostname" => Ok(s(t)),
        "username" if t.is_empty() || t.contains(char::is_whitespace) => {
            Err("A username has no spaces".into())
        }
        "username" => Ok(s(t)),
        "port" => match t.parse::<u16>() {
            Ok(p) if p > 0 => Ok(toml::Value::Integer(i64::from(p))),
            _ => Err("A port is a number from 1 to 65535".into()),
        },
        "tags" => Ok(toml::Value::Array(
            t.split([' ', ','])
                .map(|x| x.trim().trim_start_matches('#'))
                .filter(|x| !x.is_empty())
                .map(s)
                .collect(),
        )),
        "jump" | "identity" => {
            let all: Vec<(EntityId, String)> = if key == "jump" {
                v.hosts().map(|(_, h)| (h.id, h.label.clone())).collect()
            } else {
                v.identities().map(|i| (i.id, i.label.clone())).collect()
            };
            if key == "identity" {
                return by_name(&all, t, "identity").map(|id| s(&id.to_string()));
            }
            let sep = if t.contains('›') { '›' } else { ',' };
            let hops = t
                .split(sep)
                .map(str::trim)
                .filter(|x| !x.is_empty())
                .map(|n| by_name(&all, n, "host").map(|id| s(&id.to_string())))
                .collect::<std::result::Result<Vec<_>, _>>()?;
            if hops.is_empty() {
                return Err("Name at least one host, or choose mine or theirs".into());
            }
            Ok(toml::Value::Array(hops))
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

fn key_path(key: &str) -> Vec<String> {
    if key.is_empty() {
        vec![]
    } else {
        key.split('.').map(str::to_owned).collect()
    }
}

/// The choices as the core takes them, or the field errors that refuse them (nothing written).
fn choices(
    v: &Vault,
    d: &ConflictDetail,
    dto: &ConflictDto,
    picked: Vec<ResolveChoiceDto>,
) -> std::result::Result<Vec<(Vec<String>, Choice)>, Vec<FieldErrorDto>> {
    let mut out = vec![];
    let mut errs = vec![];
    for c in picked {
        let Some(f) = dto.fields.iter().find(|f| f.key == c.key) else {
            errs.push(FieldErrorDto {
                message: "That field has no conflict".into(),
                key: c.key,
            });
            continue;
        };
        let choice = match c.choice {
            ChoiceDto::Mine => Choice::Mine,
            ChoiceDto::Theirs => Choice::Theirs,
            // A secret goes to the core as typed, which refuses it (the webview is untrusted).
            ChoiceDto::Edit(text) if f.secret => Choice::Edit(toml::Value::String(text)),
            ChoiceDto::Edit(text) if f.editable => match edit_value(v, &f.key, &text) {
                Ok(x) => Choice::Edit(x),
                Err(message) => {
                    errs.push(FieldErrorDto {
                        key: c.key,
                        message,
                    });
                    continue;
                }
            },
            ChoiceDto::Edit(_) => {
                errs.push(FieldErrorDto {
                    key: c.key,
                    message: "Choose mine or theirs for this field".into(),
                });
                continue;
            }
        };
        out.push((key_path(&f.key), choice));
    }
    // Only an edit is checked as the editor checks a save: Mine and Theirs keep a version someone
    // already wrote, so a check of fields nobody was asked about can never dead-end a resolve.
    let edited = out.iter().any(|(_, c)| matches!(c, Choice::Edit(_)));
    if errs.is_empty() {
        match d.preview(&out) {
            Ok(Some(b)) if edited && is_host(&d.path) => {
                if let Err(e) = check_host(v, &b) {
                    errs.push(FieldErrorDto {
                        key: String::new(),
                        message: e.message,
                    });
                }
            }
            Ok(_) => {}
            Err(e) => {
                let message = e.to_string();
                // The core names the refused key path.
                let key = dto
                    .fields
                    .iter()
                    .find(|f| !f.key.is_empty() && message.contains(&format!("{} ", f.key)))
                    .map(|f| f.key.clone())
                    .unwrap_or_default();
                errs.push(FieldErrorDto { key, message });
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
    /// This person's name, in the personal vault only: there the other side is always another of
    /// their devices (in a team vault two people may share a name).
    fn me_name(u: &crate::state::Unlocked, v: &Vault) -> Option<String> {
        if v.id() != u.vaults.personal().id() {
            return None;
        }
        v.policy().member(u.keys.person()).map(|m| m.name.clone())
    }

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

    pub fn conflict_detail(&self, vault_id: &str, path: &str) -> Result<ConflictDto> {
        let id = parse_id(vault_id)?;
        let dir = self.conflicts_dir(id);
        self.with(|u| {
            let o = u.vaults.get(id).ok_or_else(|| self.vault_missing(id))?;
            let d = detail_of(&o.vault, &dir, path)?;
            let me = Self::me_name(u, &o.vault);
            detail_dto(&o.vault, o.trust.as_ref(), me.as_deref(), &d)
        })
    }

    /// Resolve and push: under the vault's sync slot (`Busy` while a round runs), the choices are
    /// checked (field errors write nothing), the resolution is committed as one signed change, then
    /// a round pushes it; offline it queues.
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
        let mut out = blocking(self, move |s| {
            let _run = s
                .sync
                .begin(id)
                .ok_or_else(|| AppError::new("Busy", "this vault is syncing: try again"))?;
            let dir = s.conflicts_dir(id);
            s.with(|u| {
                let me = Self::me_name(
                    u,
                    &u.vaults
                        .get(id)
                        .ok_or_else(|| AppError::invalid("unknown vault"))?
                        .vault,
                );
                let o = u
                    .vaults
                    .get_mut(id)
                    .ok_or_else(|| AppError::invalid("unknown vault"))?;
                let d = detail_of(&o.vault, &dir, &path)?;
                if d.seen != seen {
                    return Err(AppError::new(
                        "Conflict",
                        "this conflict changed since it was shown",
                    ));
                }
                let dto = detail_dto(&o.vault, o.trust.as_ref(), me.as_deref(), &d)?;
                let ch = match choices(&o.vault, &d, &dto, picked) {
                    Ok(c) => c,
                    Err(field_errors) => {
                        return Ok(ResolveDto {
                            field_errors,
                            next: None,
                            state: None,
                        })
                    }
                };
                engine::resolve(&mut o.vault, &dir, &path, &ch)?;
                Ok(ResolveDto {
                    field_errors: vec![],
                    next: next_conflict(&dir)?,
                    state: None,
                })
            })
        })
        .await?;
        if out.field_errors.is_empty() {
            out.state = round(self, emitter, id, Op::SyncNow).await.ok();
        }
        Ok(out)
    }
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
    use crate::commands::members::{my_bundle, AccessRuleDto};
    use crate::commands::vaults::tests::{app, bare, emitter, form};
    use hopkeel_core::policy::Role;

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

    struct World {
        _dirs: Vec<tempfile::TempDir>,
        url: String,
        a: Arc<AppState>,
        cara: Arc<AppState>,
        vid: String,
        id: EntityId,
        db: String,
    }

    /// A (admin) and Cara (admin) share "Platform" holding prod/db, with a sealed DB_PW.
    async fn world() -> World {
        let (rt, url) = bare();
        let (da, a) = app().await;
        let t = a
            .create_team_vault(emitter(), "Platform".into(), form(&url))
            .await
            .unwrap();
        let id = parse_id(&t.id).unwrap();
        let (dc, cara) = app().await;
        let cb = cara.with(|u| my_bundle(u)).unwrap();
        a.add_person_bundle(emitter(), id, &cb, Role::Admin, &[] as &[AccessRuleDto])
            .unwrap();
        let f: crate::commands::hosts::HostForm = serde_json::from_value(serde_json::json!({
            "vault_id": t.id, "label": "db", "hostname": "db.example.com", "folder": ["prod"],
            "no_identity": false, "tags": [], "no_proxy": false,
            "env": {"DB_PW": {"value": "s3cret", "sealed": true, "keep": null, "unseal": false}},
        }))
        .unwrap();
        let db = a.save_host(f).unwrap();
        round(&a, emitter(), id, Op::SyncNow).await.unwrap();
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

    fn file(s: &AppState, id: EntityId, rel: &str) -> String {
        let p = s
            .with(|u| Ok(u.vaults.get(id).unwrap().path.clone()))
            .unwrap();
        std::fs::read_to_string(p.join(rel)).unwrap()
    }

    fn sealed_id(text: &str) -> String {
        let t: toml::Table = text.parse().unwrap();
        t["env"]["DB_PW"]["sealed"].as_str().unwrap().to_owned()
    }

    async fn sync(s: &Arc<AppState>, id: EntityId) -> SyncStateDto {
        round(s, emitter(), id, Op::SyncNow).await.unwrap()
    }

    const DB: &str = "hosts/prod/db.toml";

    fn choose(key: &str, choice: ChoiceDto) -> Vec<ResolveChoiceDto> {
        vec![ResolveChoiceDto {
            key: key.into(),
            choice,
        }]
    }

    fn cara_name(w: &World) -> String {
        w.cara
            .with(|u| {
                let v = &u.vaults.get(w.id).unwrap().vault;
                Ok(v.policy().member(u.keys.person()).unwrap().name.clone())
            })
            .unwrap()
    }

    /// Both change the sealed DB_PW: the field reads "changed" on both sides, offers no Edit,
    /// and neither sealed id nor value reaches the DTO. An edit is refused by the core and
    /// writes nothing; Mine moves only the sealed reference.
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
        assert_eq!(f.key, "env.DB_PW.sealed");
        assert!(f.secret && !f.editable, "{f:?}");
        assert_eq!((f.mine.as_str(), f.theirs.as_str()), ("changed", "changed"));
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
        let head = git(&w.a.paths.teams.join(&w.vid), &["rev-parse", "HEAD"]);
        let r =
            w.a.resolve_conflict_flow(
                emitter(),
                &w.vid,
                DB.into(),
                choose(&f.key, ChoiceDto::Edit("plain".into())),
                d.seen.clone(),
            )
            .await
            .unwrap();
        assert_eq!(r.field_errors.len(), 1, "{r:?}");
        assert!(
            r.field_errors[0].message.contains("secret reference"),
            "refused by the core: {r:?}"
        );
        assert_eq!(r.field_errors[0].key, f.key);
        assert_eq!(
            git(&w.a.paths.teams.join(&w.vid), &["rev-parse", "HEAD"]),
            head,
            "nothing written"
        );
        assert_eq!(w.a.list_conflicts(&w.vid).unwrap().len(), 1);
        let r =
            w.a.resolve_conflict_flow(
                emitter(),
                &w.vid,
                DB.into(),
                choose(&f.key, ChoiceDto::Mine),
                d.seen,
            )
            .await
            .unwrap();
        assert!(r.field_errors.is_empty(), "{r:?}");
        assert_eq!(
            sealed_id(&file(&w.a, w.id, DB)),
            mine_id,
            "mine's sealed reference"
        );
        assert_eq!(r.state, Some(SyncStateDto::UpToDate));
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
                f.key.as_str(),
                f.label.as_str(),
                f.mine.as_str(),
                f.theirs.as_str()
            ),
            (
                "hostname",
                "Address",
                "anna.example.com",
                "cara.example.com"
            )
        );
        assert!(f.editable && !f.secret);
        assert!(d.mine_at.is_some() && d.theirs_at.is_some());
        let port = d.auto.iter().find(|a| a.key == "port").unwrap();
        assert_eq!(
            (port.from, port.value.as_deref()),
            (AutoFrom::You, Some("2222"))
        );
        assert!(d
            .auto
            .iter()
            .any(|a| a.key == "label" && a.from == AutoFrom::Same));
        assert!(d.earlier_mine.is_empty());

        let dir = w.a.paths.teams.join(&w.vid);
        let head = git(&dir, &["rev-parse", "HEAD"]);
        let go = |c: Vec<ResolveChoiceDto>, seen: String| {
            w.a.resolve_conflict_flow(emitter(), &w.vid, DB.into(), c, seen)
        };
        let r = go(
            choose("hostname", ChoiceDto::Edit(" ".into())),
            d.seen.clone(),
        )
        .await
        .unwrap();
        assert_eq!(r.field_errors[0].key, "hostname", "{r:?}");
        let r = go(choose("label", ChoiceDto::Mine), d.seen.clone())
            .await
            .unwrap();
        assert_eq!(r.field_errors[0].message, "That field has no conflict");
        let e = go(choose("hostname", ChoiceDto::Mine), "0".repeat(64))
            .await
            .unwrap_err();
        assert_eq!(e.kind, "Conflict");
        assert_eq!(git(&dir, &["rev-parse", "HEAD"]), head, "nothing written");
        // An edit of a reference can't name a missing entity.
        w.a.with(|u| {
            let v = &u.vaults.get(w.id).unwrap().vault;
            assert!(edit_value(v, "jump", "nowhere")
                .unwrap_err()
                .contains("No host"));
            assert!(edit_value(v, "identity", "nobody").is_err());
            assert_eq!(
                edit_value(v, "jump", "db").unwrap(),
                toml::Value::Array(vec![toml::Value::String(w.db.clone())])
            );
            assert!(edit_value(v, "port", "0").is_err());
            // The merged host is checked as the host editor checks a save.
            let now = std::fs::read_to_string(u.vaults.get(w.id).unwrap().path.join(DB)).unwrap();
            assert!(check_host(v, now.as_bytes()).is_ok());
            let id = hopkeel_core::model::EntityId::new();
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

        let r = go(
            choose("hostname", ChoiceDto::Edit("both.example.com".into())),
            d.seen,
        )
        .await
        .unwrap();
        assert!(r.field_errors.is_empty(), "{r:?}");
        assert_eq!(
            (r.next.clone(), r.state.clone()),
            (None, Some(SyncStateDto::UpToDate))
        );
        assert_eq!(
            git(&dir, &["rev-list", "--count", &format!("{head}..HEAD")]),
            "1",
            "one change"
        );
        assert_eq!(
            git(Path::new(&w.url), &["rev-parse", "main"]),
            git(&dir, &["rev-parse", "HEAD"])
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

    /// The other side is named only when the team's verifier names it: Cara's signed change
    /// names her; an outside edit this device accepted names no one ("from the server").
    #[tokio::test(flavor = "multi_thread")]
    async fn theirs_name_only_when_team_verified() {
        let w = world().await;
        edit(&w.cara, &w.db, |j| {
            j["hostname"] = "cara.example.com".into()
        });
        edit(&w.a, &w.db, |j| j["hostname"] = "anna.example.com".into());
        sync(&w.cara, w.id).await;
        sync(&w.a, w.id).await;
        let d = w.a.conflict_detail(&w.vid, DB).unwrap();
        assert_eq!(d.theirs_by, Some(cara_name(&w)));
        let r =
            w.a.resolve_conflict_flow(
                emitter(),
                &w.vid,
                DB.into(),
                choose("hostname", ChoiceDto::Mine),
                d.seen,
            )
            .await
            .unwrap();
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
    /// asked about (Cara's jump to a host A deleted rides along with Theirs).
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
        let head = git(&dir, &["rev-parse", "HEAD"]);
        let back = unplug(&w.url);
        let r =
            w.a.resolve_conflict_flow(
                emitter(),
                &w.vid,
                DB.into(),
                choose("hostname", ChoiceDto::Theirs),
                d.seen,
            )
            .await
            .unwrap();
        assert!(r.field_errors.is_empty(), "{r:?}");
        assert!(
            matches!(r.state, Some(SyncStateDto::Offline { .. })),
            "{r:?}"
        );
        assert_eq!(
            git(&dir, &["rev-list", "--count", &format!("{head}..HEAD")]),
            "1",
            "committed, queued"
        );
        assert!(w.a.list_conflicts(&w.vid).unwrap().is_empty());
        back();
        assert_eq!(sync(&w.a, w.id).await, SyncStateDto::UpToDate);
        assert_eq!(
            git(Path::new(&w.url), &["rev-parse", "main"]),
            git(&dir, &["rev-parse", "HEAD"])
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
                f.key.as_str(),
                f.mine.as_str(),
                f.theirs.as_str(),
                f.editable
            ),
            ("", "deleted", "changed", false)
        );
        assert!(!serde_json::to_string(&d)
            .unwrap()
            .contains("cara.example.com"));
        let r =
            w.a.resolve_conflict_flow(
                emitter(),
                &w.vid,
                DB.into(),
                choose("", ChoiceDto::Mine),
                d.seen,
            )
            .await
            .unwrap();
        assert!(r.field_errors.is_empty(), "{r:?}");
        assert_eq!(r.state, Some(SyncStateDto::UpToDate));
        assert!(w.a.get_host(w.db.clone()).is_err(), "deleted, as mine");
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
