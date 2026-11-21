//! Vault › Changes (§6.5, P114; boards M3Review A–C): the outside changes waiting for review and
//! the recent trusted ones; a change's field-by-field diff; accept for me only (device-local),
//! endorse for the team (a signed empty change, refused in core when the team would not verify
//! it) and keep ignoring (device-local, until a newer change arrives). No secret value or
//! ciphertext ever reaches the webview: the core's diff reads "sealed" / "changed".
use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use hopkeel_core::change::{extract, Kind, Signer};
use hopkeel_core::crypto::KeyStore;
use hopkeel_core::model::EntityId;
use hopkeel_core::policy::{Level, Policy, Role};
use hopkeel_core::store::{ChangeId, VaultStore};
use hopkeel_core::sync::review::{self, Endorsed, FileChange, FileDiff};
use hopkeel_core::sync::INCOMING;
use hopkeel_core::vault::Vault;
use hopkeel_core::verify::{accept, security_relevant, Reason, TrustState};
use serde::{Deserialize, Serialize};
use specta::Type;
use tauri::{AppHandle, State};

use super::session::AppEmitter;
use crate::error::{AppError, Result};
use crate::state::{blocking, parse_id, AppState, Emitter};
use crate::sync_service::{round, Op};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Type)]
#[serde(rename_all = "lowercase")]
pub enum ChangeKind {
    Verified,
    Unverified,
    Accepted,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Type)]
pub struct ChangeDto {
    pub id: String,
    pub short: String,
    pub kind: ChangeKind,
    /// "Priya · laptop-2" when a member signed it.
    pub who: Option<String>,
    /// Why it is not verified, in plain words; None when it is.
    pub reason: Option<String>,
    /// Unix seconds.
    pub time: u32,
    /// One line per file it changed (names and fields, no values).
    pub summary: Vec<String>,
    /// Security-relevant changes, e.g. "prod/api-1: address changed".
    pub security: Vec<String>,
    /// Security-relevant values that changed (never a secret), for the card: "address 10.20.1.5 → 10.20.1.50".
    pub values: Vec<ValueDto>,
    /// What Hopkeel keeps using meanwhile (unverified, security-relevant changes).
    pub note: Option<String>,
    pub can_endorse: bool,
    /// Why this device can't endorse it (shown under the greyed button).
    pub endorse_reason: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Type)]
pub struct ValueDto {
    /// The file as the user knows it ("prod/api-1").
    pub file: String,
    /// The field, in words ("address").
    pub field: String,
    pub before: String,
    pub after: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Type)]
pub struct ChangesDto {
    /// Newest first: those waiting for review, then the recent trusted ones.
    pub changes: Vec<ChangeDto>,
    /// The short id of the trusted head in use.
    pub trusted: Option<String>,
    /// Changes waiting for review (hidden ones included).
    pub waiting: u32,
    /// "You · admin", "You · viewer of prod/, editor of staging/".
    pub me: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Type)]
pub struct FieldRowDto {
    pub field: String,
    pub trusted: String,
    pub incoming: String,
    pub changed: bool,
    pub security: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Type)]
pub struct FieldDiffDto {
    /// What the file is, e.g. "prod/api-1".
    pub host: String,
    pub path: String,
    pub security: bool,
    pub rows: Vec<FieldRowDto>,
    pub file_diff: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Type)]
pub struct ParentDto {
    pub short: String,
    pub trusted: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Type)]
pub struct ChangeDiffDto {
    pub change: ChangeDto,
    pub parents: Vec<ParentDto>,
    pub files: Vec<FieldDiffDto>,
}

/// "Keep ignoring" (device-local, never committed): hidden cards and the incoming tip they were
/// hidden at. A newer tip shows them again.
#[derive(Debug, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Ignored {
    tip: Option<String>,
    ids: BTreeSet<String>,
}

impl Ignored {
    fn path(dir: &Path, vault: EntityId) -> PathBuf {
        dir.join(format!("{vault}.ignored.toml"))
    }

    /// A missing or unreadable file hides nothing.
    fn load(dir: &Path, vault: EntityId) -> Self {
        std::fs::read_to_string(Self::path(dir, vault))
            .ok()
            .and_then(|t| toml::from_str(&t).ok())
            .unwrap_or_default()
    }

    fn hides(&self, id: &ChangeId, tip: Option<&ChangeId>) -> bool {
        self.tip.as_deref() == tip.map(|t| t.0.as_str()) && self.ids.contains(&id.0)
    }
}

fn change_id(s: &str) -> Result<ChangeId> {
    if s.len() == 40 && s.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f')) {
        Ok(ChangeId(s.to_owned()))
    } else {
        Err(AppError::invalid("not a change id"))
    }
}

fn short(c: &ChangeId) -> String {
    c.0.chars().take(7).collect()
}

/// A path as the user knows it: `hosts/prod/api-1.toml` → `prod/api-1`.
fn label(path: &str) -> String {
    let p = path.strip_prefix("hosts/").unwrap_or(path);
    p.strip_suffix(".toml").unwrap_or(p).to_owned()
}

fn kind_word(path: &str) -> &'static str {
    match path.split('/').next().unwrap_or_default() {
        "hosts" if path.ends_with("_folder.toml") => "folder settings",
        "hosts" => "host",
        "tunnels" => "tunnel",
        "snippets" => "snippet",
        "identities" => "identity",
        "keys" => "key",
        "known_hosts" => "known host",
        "views" => "view",
        "secrets" => "sealed value",
        ".hopkeel" => "vault settings",
        _ => "file",
    }
}

fn field_word(f: &str) -> &str {
    match f {
        "hostname" => "address",
        "jump" => "jump hosts",
        "proxy.password" => "proxy password",
        "auth.secret" => "password",
        "auth.key" => "key",
        "totp.secret" => "one-time code secret",
        _ => f,
    }
}

fn summary_line(f: &FileDiff) -> String {
    let what = kind_word(&f.path);
    match f.change {
        FileChange::Added => format!("Added {what} {}", label(&f.path)),
        FileChange::Removed => format!("Removed {what} {}", label(&f.path)),
        FileChange::Changed if f.path.ends_with(".age") => "A sealed value changed".into(),
        FileChange::Changed => {
            let fields: Vec<&str> = f
                .rows
                .iter()
                .filter(|r| r.changed)
                .map(|r| field_word(&r.field))
                .collect();
            if fields.is_empty() {
                format!("{} changed", label(&f.path))
            } else {
                format!("{} · {} changed", label(&f.path), fields.join(", "))
            }
        }
    }
}

/// Why a change is not verified, for its card title.
fn reason_text(r: &Reason, merge: bool) -> String {
    match r {
        Reason::NoManifest if merge => "Merged on the git server, not signed by a member".into(),
        Reason::NoManifest => "File edited outside Hopkeel".into(),
        Reason::BadSignature => "Its signature doesn't check out".into(),
        Reason::UnknownDevice => "Signed by a device this vault doesn't list".into(),
        Reason::ParentsMismatch | Reason::ManifestMismatch => {
            "What it says it changed doesn't match what it changed".into()
        }
        Reason::OutsideGrants { person, path } => {
            format!("{person} can't edit {}", area(path))
        }
        Reason::PolicyByNonAdmin => "Changes members or access, not signed by an admin".into(),
        Reason::UntrustedParent => "Builds on a change that isn't trusted yet".into(),
        Reason::BadAnchor => "Starts the vault's history again".into(),
        Reason::AccessChangedSince { person } => {
            format!("{person}'s access changed since this was made")
        }
    }
}

/// The area a path is granted by: `hosts/prod/db/x.toml` → `prod/db/`, `snippets/x` → `snippets/`.
fn area(path: &str) -> String {
    match path.split_once('/') {
        Some(("hosts", rest)) => match rest.rsplit_once('/') {
            Some((dir, _)) => format!("{dir}/"),
            None => "the top folder".into(),
        },
        Some(("snippets" | "views", _)) => format!("{}/", path.split('/').next().unwrap_or("")),
        _ => label(path),
    }
}

/// An admin other than `me` to ask, by name.
fn someone_to_ask(p: &Policy, me: EntityId) -> Option<String> {
    p.members
        .iter()
        .find(|m| m.role == Role::Admin && m.id != me && !m.name.is_empty())
        .map(|m| m.name.clone())
}

/// Why this device can't endorse, for the text under the greyed button (P88).
fn endorse_text(r: &Reason, p: &Policy, me: EntityId) -> String {
    let ask = someone_to_ask(p, me).map_or_else(
        || "Accept it for yourself.".to_owned(),
        |n| format!("Accept it for yourself, or ask {n}."),
    );
    match r {
        Reason::OutsideGrants { path, .. } => {
            format!(
                "Only someone who can edit {} can endorse. {ask}",
                area(path)
            )
        }
        Reason::PolicyByNonAdmin => {
            format!("Only an admin can endorse a change to members or access. {ask}")
        }
        Reason::UntrustedParent => {
            "It builds on another change that isn't trusted yet: accept or endorse that one first."
                .into()
        }
        Reason::UnknownDevice => {
            "This device isn't a member of this vault, so it can't endorse.".into()
        }
        Reason::AccessChangedSince { .. } => {
            format!("Your access changed since this was made. {ask}")
        }
        other => format!("It can't be endorsed: {}. {ask}", reason_text(other, false)),
    }
}

/// "You · admin" or "You · viewer of prod/, editor of staging/".
fn me_line(p: &Policy, me: EntityId) -> String {
    match p.member(me) {
        Some(m) if m.role == Role::Admin => "You · admin".into(),
        Some(_) => {
            let rules: Vec<String> = p
                .grants
                .iter()
                .filter(|g| g.person == me)
                .map(|g| {
                    let level = match g.level {
                        Level::Editor => "editor of",
                        Level::Viewer => "viewer of",
                        Level::None => "no access to",
                    };
                    format!("{level} {}", g.area)
                })
                .collect();
            if rules.is_empty() {
                "You · member".into()
            } else {
                format!("You · {}", rules.join(", "))
            }
        }
        None => "You · not a member".into(),
    }
}

/// A field that holds a sealed secret's id: never shown as a value.
fn secret_field(field: &str) -> bool {
    let path: Vec<String> = field.split('.').map(str::to_owned).collect();
    hopkeel_core::merge::is_secret_ref(&path)
}

/// An entity id shown as its name, when this vault knows it.
fn name_of_id(v: &Vault, token: &str) -> String {
    let Ok(id) = token.parse::<EntityId>() else {
        return token.to_owned();
    };
    v.host(id)
        .map(|h| h.label.clone())
        .or_else(|| v.identity(id).map(|e| e.label.clone()))
        .or_else(|| v.key(id).map(|k| k.label.clone()))
        .unwrap_or_else(|| token.to_owned())
}

fn names(v: &Vault, s: &str) -> String {
    let sep = if s.contains(" › ") { " › " } else { ", " };
    s.split(sep)
        .map(|t| name_of_id(v, t))
        .collect::<Vec<_>>()
        .join(sep)
}

struct Ctx<'a> {
    v: &'a Vault,
    st: &'a dyn VaultStore,
    trust: &'a TrustState,
    keys: &'a KeyStore,
}

impl Ctx<'_> {
    /// An endorse on the local branch (trusted, or this device's own) already vouches for `c`.
    fn endorsed(&self, c: &ChangeId) -> Result<bool> {
        let Some(h) = &self.st.head()? else {
            return Ok(false);
        };
        if !self.st.is_ancestor(c, h)? {
            return Ok(false);
        }
        for e in self.st.range(Some(c), h)? {
            // An endorse this device only accepted vouches for nothing.
            if self.trust.accepted.contains(&e) {
                continue;
            }
            if let Some(Ok(s)) = extract(&self.st.message(&e)?) {
                if s.manifest.kind == Kind::Endorse && s.manifest.endorses.as_deref() == Some(&c.0)
                {
                    return Ok(true);
                }
            }
        }
        Ok(false)
    }

    fn card(&self, c: &ChangeId, reason: Option<&Reason>) -> Result<(ChangeDto, Vec<FileDiff>)> {
        let (st, p, me) = (self.st, self.v.policy(), self.keys.person());
        let signed = extract(&st.message(c)?).and_then(|s| s.ok());
        let who = signed.as_ref().and_then(|s| {
            let m = p.member(s.manifest.person)?;
            let d = m.devices.iter().find(|d| d.id == s.manifest.device)?;
            Some(format!("{} · {}", m.name, d.name))
        });
        let merge = st.parents(c)?.len() > 1;
        let diff = review::change_diff(st, c)?;
        let one = diff.len() == 1;
        // A change with a file too large to read can't be checked: say so, never fail the list.
        let security: Vec<String> = match security_relevant(st, c) {
            Ok(sec) => sec
                .into_iter()
                .map(|(path, fields)| {
                    let f: Vec<&str> = fields.iter().map(|f| field_word(f)).collect();
                    match (one, f.is_empty()) {
                        (true, true) => "the whole file changed".to_owned(),
                        (true, false) => format!("{} changed", f.join(", ")),
                        (false, true) => format!("{} changed", label(&path)),
                        (false, false) => format!("{}: {} changed", label(&path), f.join(", ")),
                    }
                })
                .collect(),
            Err(hopkeel_core::CoreError::InvalidInput(_)) => {
                vec!["it holds a file too large to check".to_owned()]
            }
            Err(e) => return Err(e.into()),
        };
        let values = diff
            .iter()
            .flat_map(|f| {
                f.rows
                    .iter()
                    .filter(|r| r.changed && r.security && !secret_field(&r.field))
                    .map(|r| ValueDto {
                        file: label(&f.path),
                        field: field_word(&r.field).to_owned(),
                        before: names(self.v, &r.before),
                        after: names(self.v, &r.after),
                    })
            })
            .collect();
        let accepted = self.trust.accepted.contains(c) && !self.endorsed(c)?;
        let kind = match (reason, accepted) {
            (_, true) => ChangeKind::Accepted,
            (Some(_), false) => ChangeKind::Unverified,
            (None, false) => ChangeKind::Verified,
        };
        let (can_endorse, endorse_reason) = if kind == ChangeKind::Verified {
            (false, None)
        } else {
            match review::endorse_check(self.v, self.trust, c, self.keys) {
                Ok(None) => (true, None),
                Ok(Some(r)) => (false, Some(endorse_text(&r, p, me))),
                Err(hopkeel_core::CoreError::InvalidInput(_)) => (
                    false,
                    Some("It holds a file too large for a vault, so it can't be endorsed.".into()),
                ),
                Err(e) => return Err(e.into()),
            }
        };
        let note = (kind == ChangeKind::Unverified && !security.is_empty()).then(|| {
            let files: Vec<String> = diff.iter().map(|f| label(&f.path)).collect();
            let areas: BTreeSet<String> = diff.iter().map(|f| area(&f.path)).collect();
            format!(
                "Hopkeel keeps using the trusted version of {} until someone who can edit {} endorses this change.",
                files.join(", "),
                areas.into_iter().collect::<Vec<_>>().join(", ")
            )
        });
        let dto = ChangeDto {
            id: c.0.clone(),
            short: short(c),
            kind,
            who,
            reason: reason.map(|r| reason_text(r, merge)),
            time: u32::try_from(st.time(c)?.max(0)).unwrap_or(u32::MAX),
            summary: diff.iter().map(summary_line).collect(),
            security,
            values,
            note,
            can_endorse,
            endorse_reason,
        };
        Ok((dto, diff))
    }
}

/// How many recent trusted changes the list shows below the waiting ones.
const RECENT: usize = 5;

impl AppState {
    /// Runs `f` on vault `id` with its trust state, which is saved when `f` succeeds. Holds the
    /// vault's sync slot (`Busy` while a round runs: the vault is out of `Vaults` then).
    fn review_act<T>(
        &self,
        id: EntityId,
        f: impl FnOnce(&mut Vault, &mut TrustState, &KeyStore, &Path) -> Result<T>,
    ) -> Result<T> {
        let _run = self
            .sync
            .begin(id)
            .ok_or_else(|| AppError::new("Busy", "this vault is syncing: try again"))?;
        let conflicts = self.conflicts_dir(id);
        self.with(|u| {
            let keys = u.keys.clone();
            let o = u
                .vaults
                .get_mut(id)
                .ok_or_else(|| AppError::invalid("unknown vault"))?;
            let trust = o
                .trust
                .as_mut()
                .ok_or_else(|| AppError::invalid("this vault has no remote"))?;
            let out = f(&mut o.vault, trust, &keys, &conflicts)?;
            trust.save(&self.paths.trust)?;
            Ok(out)
        })
    }

    pub fn list_changes(&self, vault_id: &str) -> Result<ChangesDto> {
        let id = parse_id(vault_id)?;
        let ignored = Ignored::load(&self.paths.trust, id);
        self.with(|u| {
            let o = u
                .vaults
                .get(id)
                .ok_or_else(|| AppError::invalid("unknown vault"))?;
            let me = me_line(o.vault.policy(), u.keys.person());
            let (Some(trust), Some(st)) = (o.trust.as_ref(), o.vault.store()) else {
                return Ok(ChangesDto {
                    changes: vec![],
                    trusted: None,
                    waiting: 0,
                    me,
                });
            };
            let cx = Ctx {
                v: &o.vault,
                st,
                trust,
                keys: &u.keys,
            };
            let pending = review::pending(&o.vault, trust)?;
            let tip = st.get_ref(INCOMING)?;
            let mut changes = vec![];
            for (c, r) in pending.iter().rev() {
                if !ignored.hides(c, tip.as_ref()) {
                    changes.push(cx.card(c, Some(r))?.0);
                }
            }
            if let Some(h) = &trust.trusted_head {
                for c in st.range(None, h)?.iter().rev().take(RECENT) {
                    let anchor = matches!(extract(&st.message(c)?), Some(Ok(s)) if s.manifest.kind == Kind::Anchor);
                    if anchor {
                        break; // the vault's history starts here (M3-R5)
                    }
                    changes.push(cx.card(c, None)?.0);
                }
            }
            Ok(ChangesDto {
                changes,
                trusted: trust.trusted_head.as_ref().map(short),
                waiting: u32::try_from(pending.len()).unwrap_or(u32::MAX),
                me,
            })
        })
    }

    pub fn change_diff(&self, vault_id: &str, change: &str) -> Result<ChangeDiffDto> {
        let id = parse_id(vault_id)?;
        let c = change_id(change)?;
        self.with(|u| {
            let o = u
                .vaults
                .get(id)
                .ok_or_else(|| AppError::invalid("unknown vault"))?;
            let (Some(trust), Some(st)) = (o.trust.as_ref(), o.vault.store()) else {
                return Err(AppError::invalid("this vault has no remote"));
            };
            let in_history = [st.get_ref(INCOMING)?, st.head()?]
                .into_iter()
                .flatten()
                .any(|t| st.is_ancestor(&c, &t).unwrap_or(false));
            if !in_history {
                return Err(AppError::not_found("that change is not in this vault"));
            }
            let pending = review::pending(&o.vault, trust)?;
            let reason = pending.iter().find(|(x, _)| *x == c).map(|(_, r)| r);
            let cx = Ctx {
                v: &o.vault,
                st,
                trust,
                keys: &u.keys,
            };
            let (dto, diff) = cx.card(&c, reason)?;
            let untrusted: BTreeSet<&ChangeId> = pending.iter().map(|(x, _)| x).collect();
            let parents = st
                .parents(&c)?
                .iter()
                .map(|p| ParentDto {
                    short: short(p),
                    trusted: !untrusted.contains(p)
                        && trust
                            .trusted_head
                            .as_ref()
                            .is_some_and(|h| st.is_ancestor(p, h).unwrap_or(false)),
                })
                .collect();
            let files = diff
                .into_iter()
                .map(|f| FieldDiffDto {
                    host: label(&f.path),
                    security: f.rows.iter().any(|r| r.security)
                        || (f.rows.is_empty()
                            && dto.security.iter().any(|s| s.starts_with(&label(&f.path)))),
                    rows: f
                        .rows
                        .into_iter()
                        .map(|r| FieldRowDto {
                            trusted: names(&o.vault, &r.before),
                            incoming: names(&o.vault, &r.after),
                            field: r.field,
                            changed: r.changed,
                            security: r.security,
                        })
                        .collect(),
                    path: f.path,
                    file_diff: f.file_diff,
                })
                .collect();
            Ok(ChangeDiffDto {
                change: dto,
                parents,
                files,
            })
        })
    }

    /// The change waits for review, or this device accepted it and no endorse vouches for it yet:
    /// the only changes Accept and Endorse act on.
    fn actionable(
        &self,
        o: &crate::state::OpenVault,
        keys: &KeyStore,
        c: &ChangeId,
    ) -> Result<bool> {
        let (Some(trust), Some(st)) = (o.trust.as_ref(), o.vault.store()) else {
            return Ok(false);
        };
        if review::pending(&o.vault, trust)?
            .iter()
            .any(|(x, _)| x == c)
        {
            return Ok(true);
        }
        let cx = Ctx {
            v: &o.vault,
            st,
            trust,
            keys,
        };
        Ok(trust.accepted.contains(c) && !cx.endorsed(c)?)
    }

    /// Records `c` as accepted on this device (never committed) and saves the trust state; the
    /// round that follows moves the trusted head and the vault onto it.
    fn accept_only(&self, id: EntityId, c: &ChangeId) -> Result<()> {
        let ok = self.with(|u| {
            let o = u
                .vaults
                .get(id)
                .ok_or_else(|| AppError::invalid("unknown vault"))?;
            self.actionable(o, &u.keys, c)
        })?;
        if !ok {
            return Err(AppError::invalid("that change isn't waiting for review"));
        }
        self.review_act(id, |_, trust, _, _| {
            accept(trust, c);
            Ok(())
        })
    }

    /// Accept for me only, then a round from the new trusted head (the vault applies it then; while
    /// the server can't be reached it applies at the next round that reaches it).
    pub async fn accept_change_flow(
        self: &Arc<Self>,
        emitter: Arc<dyn Emitter>,
        vault_id: &str,
        change: &str,
    ) -> Result<()> {
        let id = parse_id(vault_id)?;
        let c = change_id(change)?;
        blocking(self, move |s| s.accept_only(id, &c)).await?;
        let _ = round(self, emitter, id, Op::SyncNow).await;
        Ok(())
    }

    /// Endorse for the team. Refused (`Forbidden`, with why) when the team would not verify it,
    /// with nothing changed. Otherwise the change is accepted here and a round applies it; then the
    /// signed empty endorse is committed and a second round pushes it. Returns the endorse's id.
    pub async fn endorse_change_flow(
        self: &Arc<Self>,
        emitter: Arc<dyn Emitter>,
        vault_id: &str,
        change: &str,
    ) -> Result<String> {
        let id = parse_id(vault_id)?;
        let c = change_id(change)?;
        let c2 = c.clone();
        let applied = blocking(self, move |s| {
            let (ok, refusal, applied) = s.with(|u| {
                let o = u
                    .vaults
                    .get(id)
                    .ok_or_else(|| AppError::invalid("unknown vault"))?;
                let trust = o
                    .trust
                    .as_ref()
                    .ok_or_else(|| AppError::invalid("this vault has no remote"))?;
                let refusal = review::endorse_check(&o.vault, trust, &c2, &*u.keys)?
                    .map(|r| endorse_text(&r, o.vault.policy(), u.keys.person()));
                Ok((
                    s.actionable(o, &u.keys, &c2)?,
                    refusal,
                    review::applied(&o.vault, &c2)?,
                ))
            })?;
            if !ok {
                return Err(AppError::invalid("that change isn't waiting for review"));
            }
            if let Some(why) = refusal {
                return Err(AppError::new("Forbidden", why));
            }
            if !applied {
                s.review_act(id, |_, trust, _, _| {
                    accept(trust, &c2);
                    Ok(())
                })?;
            }
            Ok(applied)
        })
        .await?;
        if !applied {
            let _ = round(self, emitter.clone(), id, Op::SyncNow).await;
        }
        let e = blocking(self, move |s| {
            s.review_act(id, |v, trust, keys, conflicts| {
                if !review::applied(v, &c)? {
                    return Err(AppError::new(
                        "Offline",
                        "It's accepted for you, but couldn't be applied yet: endorse it again once the vault syncs.",
                    ));
                }
                match review::endorse(v, trust, &c, keys, conflicts)? {
                    Endorsed::Made(e) => Ok(e.0),
                    Endorsed::Refused(r) => Err(AppError::new(
                        "Forbidden",
                        endorse_text(&r, v.policy(), keys.person()),
                    )),
                }
            })
        })
        .await?;
        let _ = round(self, emitter, id, Op::SyncNow).await;
        Ok(e)
    }

    /// Hides `change`'s card on this device until a newer change arrives.
    pub fn keep_ignoring(&self, vault_id: &str, change: &str) -> Result<()> {
        let id = parse_id(vault_id)?;
        let c = change_id(change)?;
        let tip = self.with(|u| {
            let o = u
                .vaults
                .get(id)
                .ok_or_else(|| AppError::invalid("unknown vault"))?;
            let st = o
                .vault
                .store()
                .ok_or_else(|| AppError::invalid("this vault has no history"))?;
            Ok(st.get_ref(INCOMING)?.map(|t| t.0))
        })?;
        let mut ig = Ignored::load(&self.paths.trust, id);
        if ig.tip != tip {
            ig = Ignored {
                tip,
                ids: BTreeSet::new(),
            };
        }
        ig.ids.insert(c.0);
        let text = toml::to_string(&ig).map_err(|e| AppError::new("Internal", e.to_string()))?;
        std::fs::create_dir_all(&self.paths.trust)?;
        std::fs::write(Ignored::path(&self.paths.trust, id), text)?;
        Ok(())
    }
}

#[tauri::command]
#[specta::specta]
pub async fn list_changes(state: State<'_, Arc<AppState>>, vault_id: String) -> Result<ChangesDto> {
    blocking(state.inner(), move |s| s.list_changes(&vault_id)).await
}

#[tauri::command]
#[specta::specta]
pub async fn change_diff(
    state: State<'_, Arc<AppState>>,
    vault_id: String,
    change_id: String,
) -> Result<ChangeDiffDto> {
    blocking(state.inner(), move |s| s.change_diff(&vault_id, &change_id)).await
}

#[tauri::command]
#[specta::specta]
pub async fn accept_change(
    app: AppHandle,
    state: State<'_, Arc<AppState>>,
    vault_id: String,
    change_id: String,
) -> Result<()> {
    state
        .inner()
        .accept_change_flow(Arc::new(AppEmitter(app)), &vault_id, &change_id)
        .await
}

/// Returns the endorse change's id.
#[tauri::command]
#[specta::specta]
pub async fn endorse_change(
    app: AppHandle,
    state: State<'_, Arc<AppState>>,
    vault_id: String,
    change_id: String,
) -> Result<String> {
    state
        .inner()
        .endorse_change_flow(Arc::new(AppEmitter(app)), &vault_id, &change_id)
        .await
}

#[tauri::command]
#[specta::specta]
pub async fn keep_ignoring(
    state: State<'_, Arc<AppState>>,
    vault_id: String,
    change_id: String,
) -> Result<()> {
    blocking(state.inner(), move |s| {
        s.keep_ignoring(&vault_id, &change_id)
    })
    .await
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::commands::vaults::tests::{app, bare, emitter, form, host};
    use crate::commands::vaults::SyncStateDto;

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

    /// A forge-style edit (no manifest) of `hosts/db.toml` on the remote's main.
    fn outside(url: &str, from: &str, to: &str) -> String {
        let d = tempfile::tempdir().unwrap();
        let c = d.path().join("c");
        git(d.path(), &["clone", "-q", url, c.to_str().unwrap()]);
        let f = c.join("hosts/db.toml");
        let t = std::fs::read_to_string(&f).unwrap();
        assert!(t.contains(from));
        std::fs::write(&f, t.replace(from, to)).unwrap();
        let id = ["-c", "user.name=web", "-c", "user.email=web@example.com"];
        git(&c, &[&id[..], &["commit", "-qam", "web edit"]].concat());
        git(&c, &["push", "-q", "origin", "HEAD:main"]);
        git(&c, &["rev-parse", "HEAD"])
    }

    async fn setup() -> (
        tempfile::TempDir,
        tempfile::TempDir,
        Arc<AppState>,
        String,
        String,
    ) {
        let (r, url) = bare();
        let (d, s) = app().await;
        let v = s
            .create_team_vault(emitter(), "Platform team".into(), form(&url))
            .await
            .unwrap();
        s.save_host(host(&v.id, "db")).unwrap();
        let id = parse_id(&v.id).unwrap();
        assert_eq!(
            round(&s, emitter(), id, Op::SyncNow).await.unwrap(),
            SyncStateDto::UpToDate
        );
        (r, d, s, v.id, url)
    }

    async fn sync(s: &Arc<AppState>, vid: &str) -> SyncStateDto {
        round(s, emitter(), parse_id(vid).unwrap(), Op::SyncNow)
            .await
            .unwrap()
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn accept_is_local_moves_the_head_and_survives_lock_unlock() {
        let (_r, _d, s, vid, url) = setup().await;
        let u = outside(&url, "db.example.com", "evil.example.com");
        assert_eq!(
            sync(&s, &vid).await,
            SyncStateDto::WaitingForReview { unverified: 1 }
        );
        let l = s.list_changes(&vid).unwrap();
        assert_eq!(l.waiting, 1);
        let card = &l.changes[0];
        assert_eq!(
            (card.id.as_str(), card.kind),
            (u.as_str(), ChangeKind::Unverified)
        );
        assert_eq!(card.reason.as_deref(), Some("File edited outside Hopkeel"));
        assert_eq!(card.security, vec!["address changed".to_string()]);
        assert_eq!(card.values.len(), 1);
        let v = &card.values[0];
        assert_eq!(
            (
                v.file.as_str(),
                v.field.as_str(),
                v.before.as_str(),
                v.after.as_str()
            ),
            ("db", "address", "db.example.com", "evil.example.com")
        );
        assert!(
            card.can_endorse && card.endorse_reason.is_none(),
            "{card:?}"
        );
        assert!(card.note.is_some());
        assert_eq!(l.me, "You · admin");
        assert!(l.changes[1..]
            .iter()
            .all(|c| c.kind == ChangeKind::Verified));

        s.accept_change_flow(emitter(), &vid, &u).await.unwrap();
        let clone = s.paths.teams.join(&vid);
        assert_eq!(
            git(&clone, &["rev-parse", "HEAD"]),
            u,
            "no commit of its own"
        );
        assert_eq!(
            git(Path::new(&url), &["rev-parse", "main"]),
            u,
            "nothing pushed"
        );
        let l = s.list_changes(&vid).unwrap();
        assert_eq!(
            (l.waiting, l.trusted.clone()),
            (0, Some(u[..7].to_string()))
        );
        assert_eq!(l.changes[0].kind, ChangeKind::Accepted);
        assert!(s
            .accept_change_flow(emitter(), &vid, &"0".repeat(40))
            .await
            .is_err());
        assert_eq!(
            sync(&s, &vid).await,
            SyncStateDto::UpToDate,
            "the engine goes on from U"
        );

        s.lock().await.unwrap();
        s.unlock("correct horse battery".into()).unwrap();
        let l = s.list_changes(&vid).unwrap();
        assert_eq!(l.changes[0].kind, ChangeKind::Accepted, "{l:?}");
        assert_eq!(l.trusted, Some(u[..7].to_string()));
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn keep_ignoring_resets_when_a_newer_change_arrives() {
        let (_r, _d, s, vid, url) = setup().await;
        let u1 = outside(&url, "db.example.com", "one.example.com");
        let _ = sync(&s, &vid).await;
        s.keep_ignoring(&vid, &u1).unwrap();
        let l = s.list_changes(&vid).unwrap();
        assert!(l.changes.iter().all(|c| c.id != u1));
        assert_eq!(l.waiting, 1, "still waiting: only the card is hidden");
        let u2 = outside(&url, "one.example.com", "two.example.com");
        let _ = sync(&s, &vid).await;
        let ids: Vec<String> = s
            .list_changes(&vid)
            .unwrap()
            .changes
            .into_iter()
            .map(|c| c.id)
            .collect();
        assert_eq!(ids[..2], [u2, u1]);
        assert!(s.keep_ignoring(&vid, "nope").is_err());
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn endorse_makes_a_signed_change_the_next_round_pushes() {
        let (_r, _d, s, vid, url) = setup().await;
        let u = outside(&url, "db.example.com", "web.example.com");
        let _ = sync(&s, &vid).await;
        let d = s.change_diff(&vid, &u).unwrap();
        assert_eq!(d.parents.len(), 1);
        assert!(d.parents[0].trusted);
        let f = &d.files[0];
        assert_eq!((f.host.as_str(), f.security), ("db", true));
        let row = f.rows.iter().find(|r| r.field == "hostname").unwrap();
        assert_eq!(
            (row.trusted.as_str(), row.incoming.as_str()),
            ("db.example.com", "web.example.com")
        );
        assert!(f.file_diff.contains("+hostname = \"web.example.com\""));

        let e = s.endorse_change_flow(emitter(), &vid, &u).await.unwrap();
        assert_eq!(git(Path::new(&url), &["rev-parse", "main"]), e);
        let l = s.list_changes(&vid).unwrap();
        let card = l.changes.iter().find(|c| c.id == u).unwrap();
        assert_eq!(
            card.kind,
            ChangeKind::Verified,
            "endorsed: not 'accepted for me only'"
        );
        assert!(s
            .endorse_change_flow(emitter(), &vid, &"0".repeat(40))
            .await
            .is_err());
        assert!(
            s.endorse_change_flow(emitter(), &vid, &u).await.is_err(),
            "endorsed once"
        );
    }

    #[test]
    fn viewer_reason_names_the_area_and_who_to_ask() {
        let me = EntityId::new();
        let mut p = Policy::default();
        p.members.push(hopkeel_core::policy::Member {
            id: EntityId::new(),
            slug: "priya".into(),
            name: "Priya".into(),
            role: Role::Admin,
            recovery: String::new(),
            devices: vec![],
        });
        let r = Reason::OutsideGrants {
            person: "Marco".into(),
            path: "hosts/prod/api-1.toml".into(),
        };
        assert_eq!(
            endorse_text(&r, &p, me),
            "Only someone who can edit prod/ can endorse. Accept it for yourself, or ask Priya."
        );
        let r = Reason::OutsideGrants {
            person: "Marco".into(),
            path: "snippets/rotate-logs.toml".into(),
        };
        assert!(endorse_text(&r, &p, me).starts_with("Only someone who can edit snippets/ can"));
        assert_eq!(label("hosts/prod/api-1.toml"), "prod/api-1");
    }
}
