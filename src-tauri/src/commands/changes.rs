//! Vault › Changes (§6.5, P114; boards M3Review A–C): the outside changes waiting for review and
//! the recent trusted ones; a change's field-by-field diff; accept for me only (device-local),
//! endorse (a signed empty change, refused in core when peers would not verify it) and keep
//! ignoring (device-local, until a newer change arrives). A team vault reviews nothing (owner,
//! 2026-11-23): its changes from outside are refused, so every review action is refused for one
//! here as in core. No secret value or ciphertext ever reaches the webview: the core's diff reads
//! "sealed" / "changed".
use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use hopkeel_core::change::{extract, summary, Kind, Signer};
use hopkeel_core::crypto::KeyStore;
use hopkeel_core::model::EntityId;
use hopkeel_core::policy::{Policy, Role};
use hopkeel_core::store::{ChangeId, VaultStore};
use hopkeel_core::sync::review::{self, Endorsed, FileChange, FileDiff};
use hopkeel_core::sync::INCOMING;
use hopkeel_core::vault::Vault;
use hopkeel_core::verify::{self, security_relevant_from, Reason, TeamView, TrustState};
use hopkeel_core::CoreError;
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
    /// Endorsed on this device; the endorse hasn't reached the team yet (queued for a push).
    Endorsed,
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
    /// Accept for me only is offered (an unverified change); greyed with `accept_reason` when a
    /// change too large for a vault blocks everything fetched.
    pub can_accept: bool,
    pub accept_reason: Option<String>,
    /// Holds a file too large for a vault: it can only be looked at or ignored.
    pub too_large: bool,
    /// Hidden by Keep ignoring (listed only when asked to show ignored changes).
    pub ignored: bool,
    /// Signed by one of this person's own devices (the Sync center never names you as "the team").
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    #[specta(optional)]
    pub mine: bool,
    /// What it touched that can still be edited here (its row's "Edit <thing>…").
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[specta(optional)]
    pub edits: Vec<super::targets::EditRefDto>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Type)]
pub struct AcceptedDto {
    pub id: String,
    pub short: String,
    pub summary: String,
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
    /// Waiting changes hidden by Keep ignoring (until a newer change arrives).
    pub ignored: u32,
    /// Changes accepted on this device that no endorse vouches for yet.
    pub accepted: Vec<AcceptedDto>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Type)]
pub struct FieldRowDto {
    pub field: String,
    pub trusted: String,
    pub incoming: String,
    pub changed: bool,
    pub security: bool,
    /// A secret reference: the values read only "sealed" / "changed".
    pub sealed: bool,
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

/// How many of `o`'s waiting changes Keep ignoring hides: those hidden at the current fetch that
/// still wait for review. A change can stop waiting without being accepted (a signed child trusted
/// once its parent is), so the ids are checked against what waits now. A newer fetch shows them
/// all again. Judged only when something is hidden.
pub(super) fn ignored_waiting(dir: &Path, o: &crate::state::OpenVault) -> u32 {
    let ig = Ignored::load(dir, o.vault.id());
    let (Some(trust), Some(st)) = (o.trust.as_ref(), o.vault.store()) else {
        return 0;
    };
    let tip = st.get_ref(INCOMING).ok().flatten();
    if ig.ids.is_empty() || ig.tip.as_deref() != tip.as_ref().map(|t| t.0.as_str()) {
        return 0;
    }
    let Ok(pending) = review::pending(&o.vault, trust) else {
        return 0;
    };
    let hidden = pending
        .iter()
        .filter(|(c, _)| ig.ids.contains(&c.0))
        .count();
    u32::try_from(hidden).unwrap_or(u32::MAX)
}

/// A change id from the webview: opaque here, its shape checked by core and its existence by the
/// store.
pub(super) fn change_id(s: &str) -> Result<ChangeId> {
    ChangeId::parse(s).map_err(|_| AppError::invalid("not a change id"))
}

/// A path as the user knows it: `hosts/prod/api-1.toml` → `prod/api-1`; a sealed value (named by
/// its id) → "sealed value".
pub(super) fn label(path: &str) -> String {
    if path.starts_with("secrets/") {
        return "sealed value".into();
    }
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
pub(super) fn reason_text(r: &Reason, merge: bool) -> String {
    match r {
        Reason::NoManifest if merge => "Merged in the repository, not signed by a member".into(),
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
        Reason::TooLarge { .. } => "Holds a file too large for a vault".into(),
    }
}

/// The note on a change too large for a vault.
const TOO_LARGE: &str = "It holds a file too large for a vault, so Hopkeel can't read or apply it. Ask whoever sent it to remove it.";
/// Why Accept is greyed while such a change is in the fetch.
const BLOCKED: &str = "A newer change holds a file too large for a vault, so nothing fetched can be applied until it's removed.";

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
            "It builds on another change the team doesn't trust yet: endorse that one first.".into()
        }
        Reason::TooLarge { .. } => TOO_LARGE.into(),
        Reason::UnknownDevice => {
            "This device isn't a member of this vault, so it can't endorse.".into()
        }
        Reason::AccessChangedSince { .. } => {
            format!("Your access changed since this was made. {ask}")
        }
        other => format!("It can't be endorsed: {}. {ask}", reason_text(other, false)),
    }
}

/// "You · admin" or "You · member".
fn me_line(p: &Policy, me: EntityId) -> String {
    match p.member(me) {
        Some(m) if m.role == Role::Admin => "You · admin".into(),
        Some(_) => "You · member".into(),
        None => "You · not a member".into(),
    }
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

pub(super) fn names(v: &Vault, s: &str) -> String {
    let sep = if s.contains(" › ") { " › " } else { ", " };
    s.split(sep)
        .map(|t| name_of_id(v, t))
        .collect::<Vec<_>>()
        .join(sep)
}

/// The endorse on the local branch that vouches for `c` (one this device only accepted vouches
/// for nothing).
fn endorse_of(st: &dyn VaultStore, trust: &TrustState, c: &ChangeId) -> Result<Option<ChangeId>> {
    let Some(h) = &st.head()? else {
        return Ok(None);
    };
    if !st.is_ancestor(c, h)? {
        return Ok(None);
    }
    for e in st.range(Some(c), h)? {
        if trust.accepted.contains(&e) {
            continue;
        }
        if let Some(Ok(s)) = extract(&st.message(&e)?) {
            if s.manifest.kind == Kind::Endorse && s.manifest.endorses.as_deref() == Some(&c.0) {
                return Ok(Some(e));
            }
        }
    }
    Ok(None)
}

/// A change not waiting for review: Verified once the team has it, Endorsed while this device's
/// endorse waits to be pushed, Accepted when only this device trusts it.
pub(super) fn trusted_kind(
    st: &dyn VaultStore,
    trust: &TrustState,
    incoming: Option<&ChangeId>,
    c: &ChangeId,
) -> Result<ChangeKind> {
    Ok(match endorse_of(st, trust, c)? {
        Some(e) => {
            let sent = match incoming {
                Some(t) => st.is_ancestor(&e, t)?,
                None => false,
            };
            if sent {
                ChangeKind::Verified
            } else {
                ChangeKind::Endorsed
            }
        }
        None if trust.accepted.contains(c) => ChangeKind::Accepted,
        None => ChangeKind::Verified,
    })
}

pub(super) struct Ctx<'a> {
    v: &'a Vault,
    pub(super) st: &'a dyn VaultStore,
    trust: &'a TrustState,
    keys: &'a KeyStore,
    /// What waits for review, from the last fetch.
    pending: Vec<(ChangeId, Reason)>,
    /// The history as the team sees it, for naming signers.
    pub(super) view: TeamView,
    /// A change too large for a vault is in the fetch: nothing fetched can be applied.
    blocked: bool,
    incoming: Option<ChangeId>,
}

impl<'a> Ctx<'a> {
    pub(super) fn new(
        v: &'a Vault,
        trust: &'a TrustState,
        keys: &'a KeyStore,
    ) -> Result<Option<Self>> {
        let Some(st) = v.store() else {
            return Ok(None);
        };
        let pending = review::pending(v, trust)?;
        Ok(Some(Ctx {
            v,
            st,
            trust,
            keys,
            view: TeamView::new(st, trust),
            blocked: pending
                .iter()
                .any(|(_, r)| matches!(r, Reason::TooLarge { .. })),
            pending,
            incoming: st.get_ref(INCOMING)?,
        }))
    }

    fn reason(&self, c: &ChangeId) -> Option<&Reason> {
        self.pending.iter().find(|(x, _)| x == c).map(|(_, r)| r)
    }

    fn endorse_of(&self, c: &ChangeId) -> Result<Option<ChangeId>> {
        endorse_of(self.st, self.trust, c)
    }

    /// Verified only once the team has it: an endorse still waiting to be pushed is Endorsed.
    pub(super) fn kind_of(&self, c: &ChangeId) -> Result<ChangeKind> {
        if let Some(r) = self.reason(c) {
            let accepted = self.trust.accepted.contains(c) && !matches!(r, Reason::TooLarge { .. });
            return Ok(if accepted {
                ChangeKind::Accepted
            } else {
                ChangeKind::Unverified
            });
        }
        trusted_kind(self.st, self.trust, self.incoming.as_ref(), c)
    }

    /// Accept and Endorse act only on a change waiting for review (not one too large to read), or
    /// one this device accepted that no endorse vouches for yet.
    fn actionable(&self, c: &ChangeId) -> Result<bool> {
        Ok(match self.reason(c) {
            Some(Reason::TooLarge { .. }) => false,
            Some(_) => true,
            None => self.trust.accepted.contains(c) && self.endorse_of(c)?.is_none(),
        })
    }

    fn card(&self, c: &ChangeId) -> Result<(ChangeDto, Vec<FileDiff>)> {
        let (st, p, me) = (self.st, self.v.policy(), self.keys.person());
        let reason = self.reason(c);
        let too_large = matches!(reason, Some(Reason::TooLarge { .. }));
        let merge = st.parents(c)?.len() > 1;
        // A signer is named only when the change verifies in its own right: one trusted only
        // because it was accepted or endorsed may carry a forged manifest naming anyone. A change
        // too large to read can't be judged.
        let own = match self.view.signer(st, c) {
            Ok(r) => r,
            Err(hopkeel_core::CoreError::InvalidInput(_)) => Err(Reason::ManifestMismatch),
            Err(e) => return Err(e.into()),
        };
        // A parentless change (a whole tree) is shown against the trusted head, never as all new.
        let head = self.trust.trusted_head.as_ref();
        let diff = review::change_diff_or(st, c, head)?;
        let base = st.parents(c)?.into_iter().next().or_else(|| head.cloned());
        let one = diff.len() == 1;
        // A change with a file too large to read can't be checked: say so, never fail the list.
        let security: Vec<String> = match security_relevant_from(st, base.as_ref(), c) {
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
            Err(hopkeel_core::CoreError::InvalidInput(_)) => vec![],
            Err(e) => return Err(e.into()),
        };
        let values = diff
            .iter()
            .flat_map(|f| {
                f.rows
                    .iter()
                    .filter(|r| r.changed && r.security && !r.sealed)
                    .map(|r| ValueDto {
                        file: label(&f.path),
                        field: field_word(&r.field).to_owned(),
                        before: names(self.v, &r.before),
                        after: names(self.v, &r.after),
                    })
            })
            .collect();
        let kind = self.kind_of(c)?;
        let (can_endorse, endorse_reason) = match kind {
            ChangeKind::Unverified | ChangeKind::Accepted if !too_large => {
                match review::endorse_check(self.v, self.trust, c, self.keys) {
                    Ok(None) => (true, None),
                    Ok(Some(r)) => (false, Some(endorse_text(&r, p, me))),
                    Err(hopkeel_core::CoreError::InvalidInput(_)) => {
                        (false, Some(TOO_LARGE.into()))
                    }
                    Err(e) => return Err(e.into()),
                }
            }
            _ => (false, None),
        };
        let can_accept = kind == ChangeKind::Unverified && !too_large;
        let accept_reason = (can_accept && self.blocked).then(|| BLOCKED.to_owned());
        let others_wait = self.pending.iter().any(|(x, _)| x != c);
        let note = match kind {
            _ if too_large => Some(TOO_LARGE.to_owned()),
            ChangeKind::Endorsed if others_wait => Some(
                "Endorsed. It reaches the team once the other waiting changes are reviewed."
                    .to_owned(),
            ),
            ChangeKind::Endorsed => {
                Some("Endorsed. It reaches the team at the next sync.".to_owned())
            }
            ChangeKind::Unverified if !security.is_empty() => {
                let files: Vec<String> = diff.iter().map(|f| label(&f.path)).collect();
                let who = if diff.iter().any(|f| f.path.starts_with(".hopkeel/")) {
                    "an admin".to_owned()
                } else {
                    let areas: BTreeSet<String> = diff.iter().map(|f| area(&f.path)).collect();
                    format!(
                        "someone who can edit {}",
                        areas.into_iter().collect::<Vec<_>>().join(", ")
                    )
                };
                Some(format!(
                    "Hopkeel keeps using the trusted version of {} until {who} endorses this change.",
                    files.join(", ")
                ))
            }
            _ => None,
        };
        // An outside change trusted here (accepted, endorsed) still says what it is. A signer is
        // named only beside no reason, or AccessChangedSince (signed, but access changed since).
        let why = reason.or(own.as_ref().err());
        let who = match (why, &own) {
            (None | Some(Reason::AccessChangedSince { .. }), Ok(s)) => {
                Some(match s.device.as_str() {
                    "" => s.person.clone(),
                    d => format!("{} · {d}", s.person),
                })
            }
            _ => None,
        };
        let dto = ChangeDto {
            id: c.0.clone(),
            short: c.short(),
            kind,
            who,
            reason: why.map(|r| reason_text(r, merge)),
            time: u32::try_from(st.time(c)?.max(0)).unwrap_or(u32::MAX),
            summary: self.summary(c, &diff),
            security,
            values,
            note,
            can_endorse,
            endorse_reason,
            can_accept,
            accept_reason,
            too_large,
            ignored: false,
            mine: own.as_ref().is_ok_and(|s| s.id == me),
            edits: super::targets::edits_in(
                self.v,
                &diff.iter().map(|f| f.path.clone()).collect::<Vec<_>>(),
            ),
        };
        Ok((dto, diff))
    }

    /// One line per file: the human summary's items ("prod/api-2 · port 22 → 2222"), or the
    /// file lines when it has none (one file added or removed, a merge).
    fn summary(&self, c: &ChangeId, diff: &[FileDiff]) -> Vec<String> {
        match summary::describe(self.st, c, &self.view) {
            Ok(Some(g)) if !g.items.is_empty() => g
                .items
                .iter()
                .map(|i| format!("{} · {}", label(&i.path), i.text))
                .collect(),
            _ => diff.iter().map(summary_line).collect(),
        }
    }

    /// The changes this device accepted that no endorse vouches for yet.
    fn accepted(&self) -> Result<Vec<AcceptedDto>> {
        let mut out = vec![];
        for c in &self.trust.accepted {
            // An id the history no longer holds (a rewritten remote) is left out.
            if self.st.parents(c).is_err() || self.kind_of(c)? != ChangeKind::Accepted {
                continue;
            }
            let diff = review::change_diff_or(self.st, c, self.trust.trusted_head.as_ref())?;
            let summary = self
                .summary(c, &diff)
                .into_iter()
                .next()
                .unwrap_or_default();
            out.push(AcceptedDto {
                id: c.0.clone(),
                short: c.short(),
                summary,
            });
        }
        Ok(out)
    }
}

/// How many recent trusted changes the list shows below the waiting ones.
const RECENT: usize = 5;

impl AppState {
    /// "The vault is out": a round holds it (`Busy`), or it is gone.
    pub(super) fn vault_missing(&self, id: EntityId) -> AppError {
        if self.sync.running(id) {
            AppError::new("Busy", "this vault is syncing: try again")
        } else {
            AppError::invalid("unknown vault")
        }
    }

    /// Runs `f` on vault `id` with its trust state, which is saved when `f` succeeds. Holds the
    /// vault's sync slot first (`Busy` while a round runs: the vault is out of `Vaults` then).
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
            review::review_allowed(&o.vault)?;
            let trust = o
                .trust
                .as_mut()
                .ok_or_else(|| AppError::invalid("this vault has no repository"))?;
            let before = trust.accepted.clone();
            let out = f(&mut o.vault, trust, &keys, &conflicts);
            // Saved even when `f` failed after moving the trusted head. An acceptance that can't be
            // saved is undone here too: it would vanish at restart, and the person is told it failed.
            if let Err(e) = o.keep_trust(&self.paths.trust) {
                if let Some(t) = o.trust.as_mut() {
                    t.accepted = before;
                }
                return Err(e);
            }
            out
        })
    }

    /// Vault › Changes. `show_ignored` also lists the cards Keep ignoring hides.
    pub fn list_changes(&self, vault_id: &str, show_ignored: bool) -> Result<ChangesDto> {
        let id = parse_id(vault_id)?;
        let ignored = Ignored::load(&self.paths.trust, id);
        self.with(|u| {
            let o = u.vaults.get(id).ok_or_else(|| self.vault_missing(id))?;
            let me = me_line(o.vault.policy(), u.keys.person());
            let empty = ChangesDto {
                changes: vec![],
                trusted: None,
                waiting: 0,
                me: me.clone(),
                ignored: 0,
                accepted: vec![],
            };
            let Some(trust) = o.trust.as_ref() else {
                return Ok(empty);
            };
            let Some(cx) = Ctx::new(&o.vault, trust, &u.keys)? else {
                return Ok(empty);
            };
            let mut changes = vec![];
            let mut hidden = 0;
            for (c, _) in cx.pending.iter().rev() {
                let hide = ignored.hides(c, cx.incoming.as_ref());
                if hide {
                    hidden += 1;
                }
                if !hide || show_ignored {
                    let mut card = cx.card(c)?.0;
                    card.ignored = hide;
                    changes.push(card);
                }
            }
            // The newest trusted changes along first parents, down to the vault's anchor.
            let mut cur = trust.trusted_head.clone();
            for _ in 0..RECENT {
                let Some(c) = cur else { break };
                if matches!(extract(&cx.st.message(&c)?), Some(Ok(s)) if s.manifest.kind == Kind::Anchor)
                {
                    break; // the vault's history starts here (M3-R5)
                }
                changes.push(cx.card(&c)?.0);
                cur = cx.st.parents(&c)?.into_iter().next();
            }
            Ok(ChangesDto {
                changes,
                trusted: trust.trusted_head.as_ref().map(ChangeId::short),
                waiting: u32::try_from(cx.pending.len()).unwrap_or(u32::MAX),
                me,
                ignored: hidden,
                accepted: cx.accepted()?,
            })
        })
    }

    pub fn change_diff(&self, vault_id: &str, change: &str) -> Result<ChangeDiffDto> {
        let id = parse_id(vault_id)?;
        let c = change_id(change)?;
        self.with(|u| {
            let o = u.vaults.get(id).ok_or_else(|| self.vault_missing(id))?;
            let trust = o
                .trust
                .as_ref()
                .ok_or_else(|| AppError::invalid("this vault has no repository"))?;
            let cx = Ctx::new(&o.vault, trust, &u.keys)?
                .ok_or_else(|| AppError::invalid("this vault has no history"))?;
            let st = cx.st;
            let in_history = [cx.incoming.clone(), st.head()?]
                .into_iter()
                .flatten()
                .any(|t| st.is_ancestor(&c, &t).unwrap_or(false));
            if !in_history {
                return Err(AppError::not_found("that change is not in this vault"));
            }
            let (dto, diff) = cx.card(&c)?;
            let parents = st
                .parents(&c)?
                .iter()
                .map(|p| ParentDto {
                    short: p.short(),
                    trusted: cx.reason(p).is_none()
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
                    security: f.rows.iter().any(|r| r.security),
                    rows: f
                        .rows
                        .into_iter()
                        .map(|r| FieldRowDto {
                            trusted: names(&o.vault, &r.before),
                            incoming: names(&o.vault, &r.after),
                            field: r.field,
                            changed: r.changed,
                            security: r.security,
                            sealed: r.sealed,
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

    /// Accept for me only: device-local, never committed. Then a round from the new trusted head;
    /// offline first, a round that can't reach the server applies it from the last fetch. Refused
    /// while an earlier change waits. Tests only since the Sync center: the app accepts through
    /// [`Self::accept_up_to_flow`] (no single-accept command any more).
    #[cfg(test)]
    pub async fn accept_change_flow(
        self: &Arc<Self>,
        emitter: Arc<dyn Emitter>,
        vault_id: &str,
        change: &str,
    ) -> Result<()> {
        let id = parse_id(vault_id)?;
        let c = change_id(change)?;
        blocking(self, move |s| {
            s.review_act(id, |v, trust, keys, _| {
                {
                    let cx = Ctx::new(v, trust, keys)?
                        .ok_or_else(|| AppError::invalid("this vault has no history"))?;
                    if cx.blocked {
                        return Err(AppError::new("Forbidden", BLOCKED));
                    }
                    if !matches!(cx.kind_of(&c)?, ChangeKind::Unverified) || !cx.actionable(&c)? {
                        return Err(AppError::invalid("that change isn't waiting for review"));
                    }
                }
                // In order only, whichever screen asks (Sync center round 1, I2).
                let (st, tip) = incoming(v)?;
                verify::accept_one(st, trust, &tip, &c).map_err(said)
            })
        })
        .await?;
        let _ = round(self, emitter, id, Op::SyncNow).await;
        Ok(())
    }

    /// Accept up to here (Sync center): `change` and every change it builds on that still waits
    /// for review, in one step, then one round. Returns how many were accepted.
    pub async fn accept_up_to_flow(
        self: &Arc<Self>,
        emitter: Arc<dyn Emitter>,
        vault_id: &str,
        change: Option<&str>,
    ) -> Result<u32> {
        let id = parse_id(vault_id)?;
        let c = change.map(change_id).transpose()?;
        let n = blocking(self, move |s| {
            s.review_act(id, |v, trust, keys, _| {
                {
                    let cx = Ctx::new(v, trust, keys)?
                        .ok_or_else(|| AppError::invalid("this vault has no history"))?;
                    if cx.blocked {
                        return Err(AppError::new("Forbidden", BLOCKED));
                    }
                    if let Some(c) = &c {
                        if !matches!(cx.kind_of(c)?, ChangeKind::Unverified) || !cx.actionable(c)? {
                            return Err(AppError::invalid("that change isn't waiting for review"));
                        }
                    }
                }
                let (st, tip) = incoming(v)?;
                // None: Accept all, every waiting change on every branch, as core sees the fetch.
                let ids = match &c {
                    Some(c) => verify::accept_up_to(st, trust, &tip, c),
                    None => verify::accept_all(st, trust, &tip),
                }
                .map_err(said)?;
                Ok(u32::try_from(ids.len()).unwrap_or(u32::MAX))
            })
        })
        .await?;
        let _ = round(self, emitter, id, Op::SyncNow).await;
        Ok(n)
    }

    /// Endorse for the team, in one step under the vault's slot: refused (`Forbidden`, with why)
    /// when the team would not verify it, with nothing changed; otherwise the change is accepted
    /// here, applied from the last fetch if it wasn't, and the signed empty endorse is committed.
    /// The round after pushes it; offline, it stays queued for the next round that reaches the
    /// server. Returns the endorse's id.
    pub async fn endorse_change_flow(
        self: &Arc<Self>,
        emitter: Arc<dyn Emitter>,
        vault_id: &str,
        change: &str,
    ) -> Result<String> {
        let id = parse_id(vault_id)?;
        let c = change_id(change)?;
        let (e, applied) = blocking(self, move |s| {
            s.review_act(id, |v, trust, keys, conflicts| {
                {
                    let cx = Ctx::new(v, trust, keys)?
                        .ok_or_else(|| AppError::invalid("this vault has no history"))?;
                    if !cx.actionable(&c)? {
                        return Err(AppError::invalid("that change isn't waiting for review"));
                    }
                }
                match review::endorse(v, trust, &c, keys, conflicts)? {
                    Endorsed::Made { id, applied } => Ok((id.0, applied)),
                    Endorsed::Refused(r) => Err(AppError::new(
                        "Forbidden",
                        endorse_text(&r, v.policy(), keys.person()),
                    )),
                }
            })
        })
        .await?;
        // The local round that applied the change: its notices, as for any round.
        if let Some(out) = applied {
            let helper = self.helper_slot(id);
            if let Ok(r) = self
                .finish_round(emitter.clone(), id, Op::SyncNow, &helper, Ok(out))
                .await
            {
                if let Some(ev) = self.reencrypts.after_round(
                    id,
                    &r.state,
                    &super::members::RoundReseal {
                        resealed: &r.resealed,
                        refused: r.reseal_refused,
                        recovered: r.recovered,
                        kept_aside: r.kept_aside,
                    },
                    crate::sync_service::now_secs(),
                ) {
                    emitter.reencrypt(&ev);
                }
            }
        }
        let _ = round(self, emitter, id, Op::SyncNow).await;
        Ok(e)
    }

    /// Hides a waiting change's card on this device until a newer change arrives.
    pub fn keep_ignoring(&self, vault_id: &str, change: &str) -> Result<()> {
        let id = parse_id(vault_id)?;
        let c = change_id(change)?;
        let tip = self.with(|u| {
            let o = u.vaults.get(id).ok_or_else(|| self.vault_missing(id))?;
            review::review_allowed(&o.vault)?;
            let trust = o
                .trust
                .as_ref()
                .ok_or_else(|| AppError::invalid("this vault has no repository"))?;
            if !review::pending(&o.vault, trust)?
                .iter()
                .any(|(x, _)| *x == c)
            {
                return Err(AppError::invalid("that change isn't waiting for review"));
            }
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
pub async fn list_changes(
    state: State<'_, Arc<AppState>>,
    vault_id: String,
    show_ignored: bool,
) -> Result<ChangesDto> {
    blocking(state.inner(), move |s| {
        s.list_changes(&vault_id, show_ignored)
    })
    .await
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

/// The vault's store and the last fetch's tip: what accepting is judged against.
fn incoming(v: &Vault) -> Result<(&dyn VaultStore, ChangeId)> {
    let st = v
        .store()
        .ok_or_else(|| AppError::invalid("this vault has no history"))?;
    let tip = st
        .get_ref(INCOMING)?
        .ok_or_else(|| AppError::invalid("nothing has been fetched"))?;
    Ok((st, tip))
}

/// A refusal the person reads as is ("Accept the earlier changes first.").
fn said(e: CoreError) -> AppError {
    match e {
        CoreError::Forbidden(m) => AppError::new("Forbidden", m),
        CoreError::NotFound(m) => AppError::invalid(m),
        e => e.into(),
    }
}

/// Accept up to here (Sync center): the change and every earlier one still waiting, in order;
/// no change: Accept all.
#[tauri::command]
#[specta::specta]
pub async fn accept_up_to(
    app: AppHandle,
    state: State<'_, Arc<AppState>>,
    vault_id: String,
    change_id: Option<String>,
) -> Result<u32> {
    state
        .inner()
        .accept_up_to_flow(Arc::new(AppEmitter(app)), &vault_id, change_id.as_deref())
        .await
}

/// Returns the endorse change's short id, for display (ids stay opaque to the webview).
#[tauri::command]
#[specta::specta]
pub async fn endorse_change(
    app: AppHandle,
    state: State<'_, Arc<AppState>>,
    vault_id: String,
    change_id: String,
) -> Result<String> {
    let e = state
        .inner()
        .endorse_change_flow(Arc::new(AppEmitter(app)), &vault_id, &change_id)
        .await?;
    Ok(ChangeId(e).short())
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

    /// The personal vault with a remote: review stays for it (a team vault reviews nothing,
    /// owner 2026-11-23).
    async fn setup() -> (
        tempfile::TempDir,
        tempfile::TempDir,
        Arc<AppState>,
        String,
        String,
    ) {
        let (r, url) = bare();
        let (d, s) = app().await;
        let p = crate::state::test_support::pv(&s);
        s.save_host(host(&p, "db")).unwrap();
        s.set_personal_remote(emitter(), form(&url)).await.unwrap();
        let id = parse_id(&p).unwrap();
        assert_eq!(
            round(&s, emitter(), id, Op::SyncNow).await.unwrap(),
            SyncStateDto::UpToDate
        );
        (r, d, s, p, url)
    }

    /// Ana's team vault "Platform" with Ben, a member, both in step, and host db.
    async fn team_pair() -> (
        Vec<tempfile::TempDir>,
        Arc<AppState>,
        Arc<AppState>,
        String,
        String,
    ) {
        let (r, url) = bare();
        let (da, a) = app().await;
        let v = a
            .create_team_vault(emitter(), "Platform".into(), form(&url))
            .await
            .unwrap();
        a.save_host(host(&v.id, "db")).unwrap();
        let id = parse_id(&v.id).unwrap();
        let (db, b) = app().await;
        let file = db.path().join("ben.hopkeel-keys");
        let file = file.to_str().unwrap().to_owned();
        b.export_my_keys(&file, None).unwrap();
        a.add_person(
            emitter(),
            &v.id,
            &file,
            crate::commands::members::MemberRole::Member,
        )
        .unwrap();
        assert_eq!(sync(&a, &v.id).await, SyncStateDto::UpToDate);
        b.add_team_vault(emitter(), form(&url)).await.unwrap();
        b.trust_first_use(v.id.clone()).unwrap();
        assert_eq!(
            round(&b, emitter(), id, Op::SyncNow).await.unwrap(),
            SyncStateDto::UpToDate
        );
        (vec![r, da, db], a, b, v.id, url)
    }

    /// Activity (§6.5) lists what rounds applied, in words: a change from outside the team is
    /// refused and never appears, a member's appears; removing the vault removes the log
    /// (review I2).
    #[tokio::test(flavor = "multi_thread")]
    async fn activity_lists_applied_rounds_never_refused_and_goes_with_the_vault() {
        let (_d, a, b, vid, url) = team_pair().await;
        let id = parse_id(&vid).unwrap();
        let before = a.list_activity(&vid).unwrap().rounds.len();
        let u = outside(&url, "db.example.com", "evil.example.com");
        let r = a.sync_vault(emitter(), id, Op::SyncNow).await.unwrap();
        assert!(r.groups.is_empty(), "refused: no notice of a change {r:?}");
        let listed = serde_json::to_string(&a.list_activity(&vid).unwrap()).unwrap();
        assert!(!listed.contains(&u) && !listed.contains("evil.example.com"));
        assert_eq!(a.list_activity(&vid).unwrap().rounds.len(), before);
        // Ben's edit applies on Ana's device and is listed.
        let _ = round(&b, emitter(), id, Op::SyncNow).await.unwrap();
        let mut f = host(&vid, "db");
        f.hostname = "db2.example.com".into();
        f.id = Some(
            b.list_hosts()
                .unwrap()
                .into_iter()
                .find(|h| h.label == "db")
                .unwrap()
                .id,
        );
        b.save_host(f).unwrap();
        assert_eq!(
            round(&b, emitter(), id, Op::SyncNow).await.unwrap(),
            SyncStateDto::UpToDate
        );
        let r = a.sync_vault(emitter(), id, Op::SyncNow).await.unwrap();
        assert_eq!(r.groups.len(), 1, "{r:?}");
        let act = a.list_activity(&vid).unwrap();
        let text = serde_json::to_string(&act).unwrap();
        assert!(text.contains("db2.example.com"), "{text}");
        // Its group offers "Edit host…" on the host it touched, which still exists here.
        let db = a
            .list_hosts()
            .unwrap()
            .into_iter()
            .find(|h| h.label == "db");
        assert_eq!(
            act.rounds[0].groups[0].edits,
            vec![super::super::targets::EditRefDto::Host {
                id: db.unwrap().id,
                label: "db".into()
            }]
        );
        assert!(!text.contains("evil.example.com"));
        let log = super::super::activity::log_path(&a.paths.trust, id);
        assert!(log.exists());
        a.remove_vault(vid.clone()).unwrap();
        assert!(!log.exists(), "the log goes with the vault");
    }

    /// I-1: when only the push was offline, the round keeps what it fetched and applied (a
    /// member's change), and no second, local pass replaces it (review I2).
    // Unplugging renames the remote mid-round, while the fetch still holds it open: Windows
    // refuses that rename, so the push can't be taken offline this way there.
    #[cfg(unix)]
    #[tokio::test(flavor = "multi_thread")]
    async fn a_push_only_offline_round_still_reports_what_it_applied() {
        let (_d, a, b, vid, url) = team_pair().await;
        let id = parse_id(&vid).unwrap();
        b.save_host(host(&vid, "from-ben")).unwrap();
        assert_eq!(
            round(&b, emitter(), id, Op::SyncNow).await.unwrap(),
            SyncStateDto::UpToDate
        );
        a.save_host(host(&vid, "local")).unwrap();
        let back = std::sync::Mutex::new(None);
        let url2 = url.clone();
        let hook: Arc<dyn Fn() + Send + Sync> = Arc::new(move || {
            crate::state::guard(&back).replace(unplug(&url2));
        });
        *crate::state::guard(&a.hooks.before_push) = Some(hook.clone());
        let r = a.sync_vault(emitter(), id, Op::SyncNow).await.unwrap();
        *crate::state::guard(&a.hooks.before_push) = None;
        assert!(
            matches!(r.state, SyncStateDto::Offline { .. }),
            "{:?}",
            r.state
        );
        assert!(
            r.applied >= 1,
            "Ben's change it applied is reported: {}",
            r.applied
        );
        let restore = std::path::PathBuf::from(format!("{url}.away"));
        std::fs::rename(restore, &url).unwrap();
        drop(hook);
        assert_eq!(sync(&a, &vid).await, SyncStateDto::UpToDate);
    }

    /// Review I5: a file too large for a vault freezes a team vault until an admin removes it:
    /// a member can't (not even see the confirm), the admin sees what goes, and a stale tip is
    /// refused; then the change is kept under a ref and the vault moves on.
    #[tokio::test(flavor = "multi_thread")]
    async fn an_admin_removes_refused_changes_and_a_member_cant() {
        let (_d, a, b, vid, url) = team_pair().await;
        let id = parse_id(&vid).unwrap();
        let tmp = tempfile::tempdir().unwrap();
        let c = tmp.path().join("c");
        git(tmp.path(), &["clone", "-q", &url, c.to_str().unwrap()]);
        std::fs::create_dir_all(c.join("snippets")).unwrap();
        std::fs::write(
            c.join("snippets/big.toml"),
            vec![b'a'; hopkeel_core::store::MAX_FILE_BYTES + 1],
        )
        .unwrap();
        let who = ["-c", "user.name=web", "-c", "user.email=web@example.com"];
        git(&c, &["add", "snippets/big.toml"]);
        git(&c, &[&who[..], &["commit", "-qm", "big"]].concat());
        git(&c, &["push", "-q", "origin", "HEAD:main"]);
        let u = git(&c, &["rev-parse", "HEAD"]);
        for s in [&a, &b] {
            assert_eq!(
                round(s, emitter(), id, Op::SyncNow).await.unwrap(),
                SyncStateDto::ChangesRefused { refused: 1 }
            );
        }
        let row = |s: &AppState| {
            s.list_vaults()
                .unwrap()
                .into_iter()
                .find(|x| x.id == vid)
                .unwrap()
                .refused
                .unwrap()
        };
        assert!(row(&b).waiting);
        assert_eq!(
            b.preview_remove_refused(&vid).unwrap_err().kind,
            "Forbidden"
        );
        let e = b
            .remove_refused_changes(emitter(), &vid, &u, true)
            .await
            .unwrap_err();
        assert_eq!(e.kind, "Forbidden", "{e:?}");
        let p = a.preview_remove_refused(&vid).unwrap();
        assert_eq!(p.tip, u);
        assert_eq!(p.changes.len(), 1);
        assert_eq!(
            (p.changes[0].by.clone(), p.changes[0].why.as_str()),
            (None, "Holds a file too large for a vault")
        );
        let e = a
            .remove_refused_changes(emitter(), &vid, &u, false)
            .await
            .unwrap_err();
        assert_eq!(e.kind, "InvalidInput", "needs the confirm");
        assert_eq!(
            a.remove_refused_changes(emitter(), &vid, &u, true)
                .await
                .unwrap(),
            SyncStateDto::UpToDate
        );
        let kept = format!("{}{u}", hopkeel_core::sync::REFUSED_PREFIX);
        assert_eq!(
            git(Path::new(&url), &["rev-parse", &kept]),
            u,
            "kept on the remote"
        );
        assert!(!row(&a).waiting);
        a.save_host(host(&vid, "after")).unwrap();
        assert_eq!(sync(&a, &vid).await, SyncStateDto::UpToDate);
        assert_eq!(
            round(&b, emitter(), id, Op::SyncNow).await.unwrap(),
            SyncStateDto::UpToDate
        );
        assert!(b.list_hosts().unwrap().iter().any(|h| h.label == "after"));
    }

    /// A team vault reviews nothing: a change from outside it is refused, said in the Sync
    /// center until Dismiss, and every review action is refused here as in core.
    #[tokio::test(flavor = "multi_thread")]
    async fn team_vault_refuses_outside_changes_and_every_review_action() {
        let (_r, url) = bare();
        let (_d, s) = app().await;
        let v = s
            .create_team_vault(emitter(), "Platform team".into(), form(&url))
            .await
            .unwrap();
        s.save_host(host(&v.id, "db")).unwrap();
        let id = parse_id(&v.id).unwrap();
        assert_eq!(sync(&s, &v.id).await, SyncStateDto::UpToDate);
        let u = outside(&url, "db.example.com", "evil.example.com");
        let r = s.sync_vault(emitter(), id, Op::SyncNow).await.unwrap();
        assert_eq!(r.refused_new, 1, "said once");
        assert_eq!(r.state, SyncStateDto::UpToDate);
        let row = |s: &AppState| {
            s.list_vaults()
                .unwrap()
                .into_iter()
                .find(|x| x.id == v.id)
                .unwrap()
        };
        let shown = row(&s).refused.unwrap();
        assert_eq!(shown.kind, crate::commands::refused::RefusedKind::Outside);
        assert_eq!(shown.changes[0].id, u);
        assert_eq!(shown.changes[0].why, "File edited outside Hopkeel");
        assert_eq!(row(&s).unverified, 0, "nothing waits for review");
        let host_now = s
            .list_hosts()
            .unwrap()
            .into_iter()
            .find(|h| h.label == "db")
            .unwrap();
        assert_eq!(host_now.hostname, "db.example.com", "never applied");
        let e = s
            .accept_up_to_flow(emitter(), &v.id, Some(&u))
            .await
            .unwrap_err();
        assert_eq!(e.kind, "Forbidden", "{e:?}");
        let e = s
            .accept_up_to_flow(emitter(), &v.id, None)
            .await
            .unwrap_err();
        assert_eq!(e.kind, "Forbidden", "{e:?}");
        let e = s
            .endorse_change_flow(emitter(), &v.id, &u)
            .await
            .unwrap_err();
        assert_eq!(e.kind, "Forbidden", "{e:?}");
        assert_eq!(s.keep_ignoring(&v.id, &u).unwrap_err().kind, "Forbidden");
        s.dismiss_refused(&v.id).unwrap();
        assert!(row(&s).refused.is_none());
    }

    async fn sync(s: &Arc<AppState>, vid: &str) -> SyncStateDto {
        round(s, emitter(), parse_id(vid).unwrap(), Op::SyncNow)
            .await
            .unwrap()
    }

    /// A card names a signer only when the change verifies in its own right: an accepted change
    /// whose manifest claims this vault's admin but was signed by another key names no one and
    /// says why; its summary in Activity says "Someone".
    #[tokio::test(flavor = "multi_thread")]
    async fn accepted_forged_manifest_names_no_one_and_shows_its_reason() {
        use hopkeel_core::change::{embed, FileHash, Manifest, Signed};
        use sha2::{Digest, Sha256};
        let (_r, _d, s, vid, url) = setup().await;
        let id = parse_id(&vid).unwrap();
        let (me, device, name) = s
            .with(|u| {
                let p = u.vaults.get(id).unwrap().vault.policy();
                let me = u.keys.person();
                Ok((me, u.keys.device(), p.member(me).unwrap().name.clone()))
            })
            .unwrap();
        assert!(!name.is_empty());
        let by = |s: &Arc<AppState>| {
            s.vault_overview(vid.clone())
                .unwrap()
                .trusted_head
                .unwrap()
                .by
        };
        assert_eq!(
            by(&s),
            Some(name.clone()),
            "a verified head names its signer"
        );
        let kd = tempfile::tempdir().unwrap();
        let (mallory, _) = KeyStore::create_with_work_factor(
            kd.path(),
            &secrecy::SecretString::from("p"),
            "mallory",
            1,
        )
        .unwrap();
        let d = tempfile::tempdir().unwrap();
        let c = d.path().join("c");
        git(d.path(), &["clone", "-q", &url, c.to_str().unwrap()]);
        let rel = "hosts/db.toml";
        let t = std::fs::read_to_string(c.join(rel))
            .unwrap()
            .replace("db.example.com", "forged.example.com");
        std::fs::write(c.join(rel), &t).unwrap();
        let tip = git(&c, &["rev-parse", "HEAD"]);
        let m = Manifest {
            format: 1,
            kind: Kind::Change,
            vault: id,
            person: me,
            device,
            time: 1,
            summary: "edit db".into(),
            parents: vec![tip],
            files: vec![FileHash {
                path: rel.into(),
                sha256: Some(
                    Sha256::digest(t.as_bytes())
                        .iter()
                        .map(|x| format!("{x:02x}"))
                        .collect(),
                ),
            }],
            endorses: None,
        };
        let forged = Signed::sign(m, &mallory).unwrap();
        let msg = d.path().join("msg");
        std::fs::write(&msg, embed("edit db", &forged)).unwrap();
        let who = ["-c", "user.name=web", "-c", "user.email=web@example.com"];
        git(
            &c,
            &[&who[..], &["commit", "-qa", "-F", msg.to_str().unwrap()]].concat(),
        );
        git(&c, &["push", "-q", "origin", "HEAD:main"]);
        let u = git(&c, &["rev-parse", "HEAD"]);
        assert_eq!(
            sync(&s, &vid).await,
            SyncStateDto::WaitingForReview { unverified: 1 }
        );
        s.accept_change_flow(emitter(), &vid, &u).await.unwrap();
        let card = s
            .list_changes(&vid, false)
            .unwrap()
            .changes
            .into_iter()
            .find(|x| x.id == u)
            .unwrap();
        assert_eq!(card.kind, ChangeKind::Accepted);
        assert_eq!(card.who, None, "{card:?}");
        assert_eq!(
            card.reason.as_deref(),
            Some("Its signature doesn't check out")
        );
        assert!(!format!("{card:?}").contains(&name), "{card:?}");
        let a = s.list_activity(&vid).unwrap();
        let g = &a.rounds[0].groups[0];
        assert_eq!(g.text, "Someone changed host db", "{a:?}");
        assert_eq!(g.security, 1);
        // Overview's "You're using" names no one for it either.
        assert_eq!(by(&s), None);
        // An id the history doesn't hold is skipped, never its round.
        let log = super::super::activity::log_path(&s.paths.trust, id);
        let text = std::fs::read_to_string(&log).unwrap();
        std::fs::write(
            &log,
            text.replace(&u, &format!("{}\", \"{u}", "0".repeat(40))),
        )
        .unwrap();
        let a = s.list_activity(&vid).unwrap();
        assert_eq!(a.rounds.len(), 1, "{a:?}");
        assert_eq!(a.rounds[0].groups.len(), 1);
        // A change this device signed itself still names its signer.
        let mine = s
            .list_changes(&vid, false)
            .unwrap()
            .changes
            .into_iter()
            .find(|x| x.id != u)
            .unwrap();
        assert!(
            mine.who.as_deref().is_some_and(|w| w.starts_with(&name)),
            "{mine:?}"
        );
        assert_eq!(mine.reason, None);
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn keep_ignoring_resets_when_a_newer_change_arrives() {
        let (_r, _d, s, vid, url) = setup().await;
        let u1 = outside(&url, "db.example.com", "one.example.com");
        let _ = sync(&s, &vid).await;
        s.keep_ignoring(&vid, &u1).unwrap();
        let l = s.list_changes(&vid, false).unwrap();
        assert!(l.changes.iter().all(|c| c.id != u1));
        assert_eq!(l.waiting, 1, "still waiting: only the card is hidden");
        assert_eq!(l.ignored, 1);
        // Sync center round 1: the vault list says how many of its waiting changes are ignored,
        // so the badge and the nav dot leave them out.
        let team = |s: &AppState| {
            s.list_vaults()
                .unwrap()
                .into_iter()
                .find(|v| v.id == vid)
                .unwrap()
        };
        assert_eq!((team(&s).unverified, team(&s).ignored), (1, 1));
        let shown = s.list_changes(&vid, true).unwrap();
        assert!(shown.changes.iter().any(|c| c.id == u1 && c.ignored));
        // The card offers "Edit host…" on the host it touched, which still exists here.
        let db = s.list_hosts().unwrap().remove(0);
        assert_eq!(
            shown
                .changes
                .iter()
                .find(|c| c.id == u1)
                .map(|c| c.edits.clone()),
            Some(vec![super::super::targets::EditRefDto::Host {
                id: db.id,
                label: "db".into()
            }])
        );
        // Only a waiting change can be ignored.
        let trusted = l.changes[0].id.clone();
        assert!(s.keep_ignoring(&vid, &trusted).is_err());
        let u2 = outside(&url, "one.example.com", "two.example.com");
        let _ = sync(&s, &vid).await;
        let ids: Vec<String> = s
            .list_changes(&vid, false)
            .unwrap()
            .changes
            .into_iter()
            .map(|c| c.id)
            .collect();
        assert_eq!(ids[..2], [u2, u1]);
        assert_eq!(s.list_changes(&vid, false).unwrap().ignored, 0);
        assert_eq!(team(&s).ignored, 0, "a newer change shows them again");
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
        let l = s.list_changes(&vid, false).unwrap();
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

    /// Takes the bare remote away (`back` puts it back): every round is offline meanwhile.
    fn unplug(url: &str) -> impl FnOnce() {
        let (from, to) = (PathBuf::from(url), PathBuf::from(format!("{url}.away")));
        std::fs::rename(&from, &to).unwrap();
        move || std::fs::rename(&to, &from).unwrap()
    }

    /// Sync center tiny round (N3): when the trust file can't be saved, the accept is undone in
    /// memory too, so "Nothing was accepted" stays true. (N2) Accept all takes every waiting change.
    #[tokio::test(flavor = "multi_thread")]
    async fn an_unsaved_accept_is_undone_and_accept_all_takes_every_waiting_change() {
        let (_r, _d, s, vid, url) = setup().await;
        let _u1 = outside(&url, "db.example.com", "one.example.com");
        let _u2 = outside(&url, "one.example.com", "two.example.com");
        let _ = sync(&s, &vid).await;
        // The failed save comes from a read-only (0o500) trust dir: unix permissions only.
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let dir = s.paths.trust.clone();
            let mode = std::fs::metadata(&dir).unwrap().permissions().mode();
            std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o500)).unwrap();
            let e = s.accept_up_to_flow(emitter(), &vid, None).await;
            std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(mode)).unwrap();
            assert!(e.is_err(), "the save failed");
            let l = s.list_changes(&vid, false).unwrap();
            assert!(l.accepted.is_empty(), "undone: {:?}", l.accepted);
        }
        assert_eq!(s.list_changes(&vid, false).unwrap().waiting, 2);
        assert_eq!(s.accept_up_to_flow(emitter(), &vid, None).await.unwrap(), 2);
        assert_eq!(s.list_changes(&vid, false).unwrap().waiting, 0);
    }

    /// Sync center round 1 (I1, I2): accepting up to a change takes the earlier ones with it in
    /// one step; accepting one change alone is refused while an earlier one still waits.
    #[tokio::test(flavor = "multi_thread")]
    async fn accept_up_to_takes_earlier_changes_and_one_alone_waits_its_turn() {
        let (_r, _d, s, vid, url) = setup().await;
        let u1 = outside(&url, "db.example.com", "one.example.com");
        let u2 = outside(&url, "one.example.com", "two.example.com");
        let _ = sync(&s, &vid).await;
        let e = s
            .accept_change_flow(emitter(), &vid, &u2)
            .await
            .unwrap_err();
        assert_eq!(e.message, "Accept the earlier changes first.");
        assert!(s.list_changes(&vid, false).unwrap().accepted.is_empty());
        let n = s
            .accept_up_to_flow(emitter(), &vid, Some(&u2))
            .await
            .unwrap();
        assert_eq!(n, 2);
        let l = s.list_changes(&vid, false).unwrap();
        assert!(
            l.changes.iter().all(|c| c.kind != ChangeKind::Unverified),
            "{:?}",
            l.changes
        );
        let mut got: Vec<_> = l.accepted.iter().map(|a| a.id.clone()).collect();
        got.sort();
        let mut want = vec![u1, u2.clone()];
        want.sort();
        assert_eq!(got, want);
        // Nothing waits any more: a second accept up to it is refused.
        assert!(s
            .accept_up_to_flow(emitter(), &vid, Some(&u2))
            .await
            .is_err());
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn accepted_panel_lists_accepted_changes_from_the_trust_state() {
        let (_r, _d, s, vid, url) = setup().await;
        let u1 = outside(&url, "db.example.com", "one.example.com");
        let _ = sync(&s, &vid).await;
        s.accept_change_flow(emitter(), &vid, &u1).await.unwrap();
        let l = s.list_changes(&vid, false).unwrap();
        assert_eq!(
            l.accepted.iter().map(|a| a.id.as_str()).collect::<Vec<_>>(),
            [u1.as_str()]
        );
        // Sync center round 1: this device's person's own changes say so ("from the team" never
        // names you); an outside change is not theirs.
        assert!(l.changes.iter().any(|c| c.mine), "{:?}", l.changes);
        assert!(l.changes.iter().filter(|c| c.id == u1).all(|c| !c.mine));
        assert_eq!(
            l.accepted[0].summary,
            "db · address db.example.com → one.example.com"
        );
    }

    /// Parks the next round reaching `at`: told on the first channel, released by the second.
    fn park_at(
        s: &AppState,
        at: &'static str,
    ) -> (
        tokio::sync::oneshot::Receiver<()>,
        tokio::sync::oneshot::Sender<()>,
    ) {
        let (parked_tx, parked) = tokio::sync::oneshot::channel();
        let (resume, resume_rx) = tokio::sync::oneshot::channel();
        crate::state::guard(&s.hooks.park_at).insert(at, (parked_tx, resume_rx));
        (parked, resume)
    }

    /// A personal vault with a remote and one local edit not pushed yet; its id.
    async fn personal_with_edit(s: &Arc<AppState>, url: &str) -> (EntityId, String) {
        s.set_personal_remote(emitter(), form(url)).await.unwrap();
        let pid = s.list_vaults().unwrap()[0].id.clone();
        s.save_host(host(&pid, "edit")).unwrap();
        (parse_id(&pid).unwrap(), pid)
    }

    /// C-1: the personal vault's push is sent after its engine round. When that push is lost
    /// (net-down), nothing may record the unsent head as the remote's: an offline round must not
    /// trust it, and reconnecting syncs normally, never "history rewritten".
    #[tokio::test(flavor = "multi_thread")]
    async fn a_lost_personal_push_then_an_offline_round_never_rewrites_history() {
        let (_r, url) = bare();
        let (_d, s) = app().await;
        let (id, _) = personal_with_edit(&s, &url).await;
        let (parked, resume) = park_at(&s, "personal-push");
        let first = tokio::spawn({
            let s = s.clone();
            async move { round(&s, emitter(), id, Op::SyncNow).await }
        });
        parked.await.unwrap();
        let back = unplug(&url);
        resume.send(()).unwrap();
        assert!(matches!(
            first.await.unwrap().unwrap(),
            SyncStateDto::Offline { .. }
        ));
        // Still offline: the edit stays queued.
        assert_eq!(
            round(&s, emitter(), id, Op::SyncNow).await.unwrap(),
            SyncStateDto::Offline { queued: 1 }
        );
        back();
        assert_eq!(
            round(&s, emitter(), id, Op::SyncNow).await.unwrap(),
            SyncStateDto::UpToDate
        );
        let local = git(&s.paths.vault, &["rev-parse", "HEAD"]);
        assert_eq!(
            git(Path::new(&url), &["rev-parse", "main"]),
            local,
            "the edit went out"
        );
    }

    /// C-1, the remote moved on meanwhile: the push is refused (RemoteAhead), an offline round
    /// follows, and the next round reaching the server judges the newer remote as such.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_refused_personal_push_then_an_offline_round_never_rewrites_history() {
        let (_r, url) = bare();
        let (_d, s) = app().await;
        let (id, _) = personal_with_edit(&s, &url).await;
        let (parked, resume) = park_at(&s, "personal-push");
        let first = tokio::spawn({
            let s = s.clone();
            async move { round(&s, emitter(), id, Op::SyncNow).await }
        });
        parked.await.unwrap();
        // Someone else's (outside) commit lands on the remote first.
        let d = tempfile::tempdir().unwrap();
        let c = d.path().join("c");
        git(d.path(), &["clone", "-q", &url, c.to_str().unwrap()]);
        std::fs::write(c.join("notes.txt"), "x").unwrap();
        git(&c, &["add", "notes.txt"]);
        let who = ["-c", "user.name=web", "-c", "user.email=web@example.com"];
        git(&c, &[&who[..], &["commit", "-qm", "web"]].concat());
        git(&c, &["push", "-q", "origin", "HEAD:main"]);
        resume.send(()).unwrap();
        assert!(matches!(
            first.await.unwrap().unwrap(),
            SyncStateDto::PushFailed { .. }
        ));
        let back = unplug(&url);
        let off = round(&s, emitter(), id, Op::SyncNow).await.unwrap();
        assert!(
            matches!(off, SyncStateDto::Offline { queued: 1 }),
            "{off:?}"
        );
        back();
        let on = round(&s, emitter(), id, Op::SyncNow).await.unwrap();
        assert_ne!(on, SyncStateDto::HistoryRewritten);
        assert_eq!(
            on,
            SyncStateDto::WaitingForReview { unverified: 1 },
            "the web commit waits"
        );
    }

    /// C3: the personal vault with a remote keeps its working Changes page (review stays there).
    #[tokio::test(flavor = "multi_thread")]
    async fn personal_vault_changes_page_works() {
        use crate::state::test_support::pv;
        let (_r, url) = bare();
        let (_d, s) = app().await;
        let p = pv(&s);
        s.save_host(host(&p, "db")).unwrap();
        s.set_personal_remote(emitter(), form(&url)).await.unwrap();
        let u = outside(&url, "db.example.com", "evil.example.com");
        assert_eq!(
            sync(&s, &p).await,
            SyncStateDto::WaitingForReview { unverified: 1 }
        );
        let l = s.list_changes(&p, false).unwrap();
        assert_eq!((l.waiting, l.changes[0].id.as_str()), (1, u.as_str()));
        assert!(!s.change_diff(&p, &u).unwrap().files.is_empty());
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
