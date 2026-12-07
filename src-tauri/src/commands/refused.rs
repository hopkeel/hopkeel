//! Changes a team vault refused (owner, 2026-11-23; board `M3SimpleTeam`, Sync center): a change
//! that isn't a member's to make is refused outright, never applied and never waiting for review,
//! and said plainly. Kept device-local (`<trust>/<vault>.refused.toml`, never committed): every
//! change the last round refused (what the footer counts, review I5: no silent mismatch), and
//! the ones a push took off the remote (kept under `refs/hopkeel/refused/`) until Dismiss. An
//! admin may take the rest off with "Remove refused changes…". Ids, reasons and times only:
//! never a file's content.
use std::path::{Path, PathBuf};
use std::sync::Arc;

use hopkeel_core::model::EntityId;
use hopkeel_core::store::ChangeId;
use hopkeel_core::verify::Reason;
use serde::{Deserialize, Serialize};
use specta::Type;
use tauri::{AppHandle, State};

use super::changes::reason_text;
use super::session::AppEmitter;
use super::vaults::SyncStateDto;
use crate::error::{AppError, Result};
use crate::state::{blocking, guard, parse_id, AppState, Emitter};
use crate::sync_service::{round, Op};

/// The most changes already taken off kept per vault (the newest); every change still blocking is
/// kept, so the list always holds what the footer counts (N5).
const KEEP: usize = 50;

/// Who a refusal is about, for the Sync center's words.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "snake_case")]
pub enum RefusedKind {
    /// Not signed by a member's device: a key the vault doesn't list, no or a broken manifest, or
    /// a file too large for a vault.
    Outside,
    /// A change to who is in the vault, signed by a member who isn't an admin.
    NotAdmin,
    /// A member signed something no member may write (here; a newer build may allow it).
    NotAllowed,
    /// Signed by someone before their access changed (a revoked key's backdated change, or a
    /// member's change this device judges against a head that hasn't caught up yet).
    Stale,
    /// Builds on another refused change.
    Waiting,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct RefusedChangeDto {
    pub id: String,
    /// The first 7 characters of `id`.
    pub short: String,
    pub kind: RefusedKind,
    /// Why, in words ("Signed by a device this vault doesn't list").
    pub why: String,
    /// When this device refused it, Unix seconds.
    pub at: u32,
    /// Taken off the remote (kept under `refs/hopkeel/refused/`): it blocks nothing now.
    #[serde(default)]
    pub removed: bool,
}

/// What the Sync center says about refused changes: the newest first; `kind` is the most serious.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Type)]
pub struct RefusedDto {
    pub kind: RefusedKind,
    pub changes: Vec<RefusedChangeDto>,
    /// Some are still on the remote: nothing past them applies until an admin removes them.
    pub waiting: bool,
}

/// One change "Remove refused changes…" would take off, as its confirm shows it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Type)]
pub struct RemoveItemDto {
    pub id: String,
    /// The first 7 characters of `id`.
    pub short: String,
    /// The member who signed it, or None: no member did.
    pub by: Option<String>,
    pub why: String,
    /// Its commit time as whoever made it wrote it, Unix seconds.
    pub at: u32,
}

/// The confirm's figures and the tip the removal is leased on.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Type)]
pub struct RemovePreviewDto {
    pub tip: String,
    pub changes: Vec<RemoveItemDto>,
}

#[derive(Debug, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Refused {
    #[serde(default)]
    changes: Vec<RefusedChangeDto>,
    /// Ids the person dismissed (only changes already taken off can be).
    #[serde(default)]
    dismissed: Vec<String>,
}

fn path(dir: &Path, vault: EntityId) -> PathBuf {
    dir.join(format!("{vault}.refused.toml"))
}

/// A missing or unreadable file says nothing.
fn load(dir: &Path, vault: EntityId) -> Refused {
    std::fs::read_to_string(path(dir, vault))
        .ok()
        .and_then(|t| toml::from_str(&t).ok())
        .unwrap_or_default()
}

fn save(dir: &Path, vault: EntityId, r: &Refused) -> Result<()> {
    let text = toml::to_string(r).map_err(|e| AppError::new("Internal", e.to_string()))?;
    std::fs::create_dir_all(dir)?;
    std::fs::write(path(dir, vault), text)?;
    Ok(())
}

fn kind_of(r: &Reason) -> RefusedKind {
    match r {
        Reason::NoManifest
        | Reason::BadSignature
        | Reason::UnknownDevice
        | Reason::ParentsMismatch
        | Reason::ManifestMismatch
        | Reason::BadAnchor
        | Reason::TooLarge { .. } => RefusedKind::Outside,
        Reason::PolicyByNonAdmin => RefusedKind::NotAdmin,
        Reason::OutsideGrants { .. } => RefusedKind::NotAllowed,
        Reason::AccessChangedSince { .. } => RefusedKind::Stale,
        Reason::UntrustedParent => RefusedKind::Waiting,
    }
}

/// Worth a notice: a change no member's own judgement explains (not one waiting on another, nor
/// one this device may judge differently once its head catches up).
fn said(k: RefusedKind) -> bool {
    !matches!(k, RefusedKind::Stale | RefusedKind::Waiting)
}

/// Keeps what a round of team vault `vault` refused: this round's set replaces the last one,
/// and `removed` (the round took them off the remote) marks them so. Changes taken off earlier
/// stay until dismissed. Returns how many new ones are worth a notice. Best effort: a write that
/// fails keeps nothing new.
pub(crate) fn record(
    dir: &Path,
    vault: EntityId,
    at: u32,
    refused: &[(ChangeId, Reason)],
    removed: bool,
) -> u32 {
    let mut r = load(dir, vault);
    let before = r.changes.clone();
    r.changes
        .retain(|c| c.removed || refused.iter().any(|(x, _)| x.0 == c.id));
    let mut new = 0u32;
    for (c, reason) in refused {
        if let Some(kept) = r.changes.iter_mut().find(|x| x.id == c.0) {
            kept.removed |= removed;
            continue;
        }
        let kind = kind_of(reason);
        r.changes.insert(
            0,
            RefusedChangeDto {
                id: c.0.clone(),
                short: c.0.get(..7).unwrap_or(&c.0).to_owned(),
                kind,
                why: reason_text(reason, false),
                at,
                removed,
            },
        );
        new += u32::from(said(kind));
    }
    let mut off = 0;
    r.changes.retain(|c| {
        off += usize::from(c.removed);
        !c.removed || off <= KEEP
    });
    let kept: Vec<String> = r.changes.iter().map(|c| c.id.clone()).collect();
    r.dismissed.retain(|d| kept.contains(d));
    if r.changes == before {
        return 0;
    }
    // shortcut: a failed write loses this round's record; the next round writes again.
    match save(dir, vault, &r) {
        Ok(()) => new,
        Err(_) => 0,
    }
}

/// The refused changes to say, newest first; None when there are none.
pub(crate) fn shown(dir: &Path, vault: EntityId) -> Option<RefusedDto> {
    let r = load(dir, vault);
    let changes: Vec<RefusedChangeDto> = r
        .changes
        .into_iter()
        .filter(|c| !r.dismissed.contains(&c.id))
        .collect();
    let rank = |k: RefusedKind| match k {
        RefusedKind::Outside => 0,
        RefusedKind::NotAdmin => 1,
        RefusedKind::NotAllowed => 2,
        RefusedKind::Stale => 3,
        RefusedKind::Waiting => 4,
    };
    let kind = changes.iter().map(|c| c.kind).min_by_key(|k| rank(*k))?;
    let waiting = changes.iter().any(|c| !c.removed);
    Some(RefusedDto {
        kind,
        changes,
        waiting,
    })
}

/// Hides the refused changes already taken off the remote; one still blocking stays said.
fn dismiss(dir: &Path, vault: EntityId) -> Result<()> {
    let mut r = load(dir, vault);
    r.dismissed = r
        .changes
        .iter()
        .filter(|c| c.removed)
        .map(|c| c.id.clone())
        .collect();
    save(dir, vault, &r)
}

impl AppState {
    /// Dismiss in the Sync center (behind unlock).
    pub fn dismiss_refused(&self, vault_id: &str) -> Result<()> {
        let id = parse_id(vault_id)?;
        self.with(|_| Ok(()))?;
        dismiss(&self.paths.trust, id)
    }

    /// "Remove refused changes…"'s confirm: what goes (who signed each change, or no member,
    /// and when), judged against the last fetch. Admins of a writable team vault only.
    pub fn preview_remove_refused(&self, vault_id: &str) -> Result<RemovePreviewDto> {
        let id = parse_id(vault_id)?;
        self.with(|u| {
            let o = u.vaults.get(id).ok_or_else(|| self.vault_missing(id))?;
            o.vault.check_admin()?;
            let trust = o
                .trust
                .as_ref()
                .ok_or_else(|| AppError::invalid("this vault has no repository"))?;
            let (tip, items) = hopkeel_core::sync::refused_preview(&o.vault, trust)?
                .ok_or_else(|| AppError::new("Conflict", "nothing is refused now: sync first"))?;
            guard(&self.remove_refused).insert(id, tip.clone());
            let n = |x: i64| u32::try_from(x.max(0)).unwrap_or(u32::MAX);
            Ok(RemovePreviewDto {
                tip: tip.0,
                changes: items
                    .iter()
                    .map(|i| RemoveItemDto {
                        id: i.id.0.clone(),
                        short: i.id.0.get(..7).unwrap_or(&i.id.0).to_owned(),
                        by: i.by.clone(),
                        why: reason_text(&i.reason, false),
                        at: n(i.at),
                    })
                    .collect(),
            })
        })
    }

    /// Removes the refused changes shown (`tip`, from the preview: the exact lease), keeping
    /// them under `refs/hopkeel/refused/<tip>` on the remote and here, then one round.
    pub async fn remove_refused_changes(
        self: &Arc<Self>,
        emitter: Arc<dyn Emitter>,
        vault_id: &str,
        tip: &str,
        confirm: bool,
    ) -> Result<SyncStateDto> {
        let id = parse_id(vault_id)?;
        if !confirm {
            return Err(AppError::invalid("confirm removing the refused changes"));
        }
        let tip = ChangeId::parse(tip).map_err(|_| AppError::invalid("not a change id"))?;
        blocking(self, move |s| {
            s.with(|u| {
                u.vaults
                    .get(id)
                    .ok_or_else(|| s.vault_missing(id))?
                    .vault
                    .check_admin()?;
                Ok(())
            })?;
            let shown = guard(&s.remove_refused).get(&id).cloned();
            if shown.as_ref() != Some(&tip) {
                return Err(AppError::new(
                    "Conflict",
                    "the refused changes changed since they were shown: look again",
                ));
            }
            Ok(())
        })
        .await?;
        round(self, emitter, id, Op::RemoveRefused).await
    }
}

#[tauri::command]
#[specta::specta]
pub async fn dismiss_refused(state: State<'_, Arc<AppState>>, vault_id: String) -> Result<()> {
    blocking(state.inner(), move |s| s.dismiss_refused(&vault_id)).await
}

#[tauri::command]
#[specta::specta]
pub async fn preview_remove_refused(
    state: State<'_, Arc<AppState>>,
    vault_id: String,
) -> Result<RemovePreviewDto> {
    blocking(state.inner(), move |s| s.preview_remove_refused(&vault_id)).await
}

/// Admins: takes the refused changes shown off the remote, keeping them under a ref.
#[tauri::command]
#[specta::specta]
pub async fn remove_refused_changes(
    app: AppHandle,
    state: State<'_, Arc<AppState>>,
    vault_id: String,
    tip: String,
    confirm: bool,
) -> Result<SyncStateDto> {
    let emitter: Arc<dyn Emitter> = Arc::new(AppEmitter(app));
    state
        .inner()
        .remove_refused_changes(emitter, &vault_id, &tip, confirm)
        .await
}

#[cfg(test)]
mod tests {
    use super::*;

    fn id(c: char) -> ChangeId {
        ChangeId(c.to_string().repeat(40))
    }

    /// Every change the round refused is listed (what the footer counts, a change built on one
    /// and a change signed before its signer's access changed included); only the ones worth it
    /// are said; one that verifies later leaves the list; ones taken off stay until Dismiss,
    /// which hides only those (review I5).
    #[test]
    fn refusals_list_what_the_round_refused_and_dismiss_hides_only_removed_ones() {
        let d = tempfile::tempdir().unwrap();
        let v = EntityId::new();
        assert!(shown(d.path(), v).is_none());
        let stale = Reason::AccessChangedSince {
            person: "Marco".into(),
        };
        let first = [
            (id('a'), Reason::UnknownDevice),
            (id('b'), Reason::UntrustedParent),
            (id('c'), stale.clone()),
        ];
        assert_eq!(record(d.path(), v, 10, &first, false), 1, "said once");
        assert_eq!(record(d.path(), v, 11, &first, false), 0, "already kept");
        let s = shown(d.path(), v).unwrap();
        assert_eq!(
            (s.kind, s.changes.len(), s.waiting),
            (RefusedKind::Outside, 3, true)
        );
        let kinds: Vec<RefusedKind> = s.changes.iter().map(|c| c.kind).collect();
        assert!(kinds.contains(&RefusedKind::Stale) && kinds.contains(&RefusedKind::Waiting));
        assert!(s
            .changes
            .iter()
            .any(|c| c.why == "Marco's access changed since this was made"));
        let text = std::fs::read_to_string(path(d.path(), v)).unwrap();
        assert!(!text.contains("hosts/"), "{text}");
        // Still blocking: Dismiss hides nothing.
        dismiss(d.path(), v).unwrap();
        assert_eq!(shown(d.path(), v).unwrap().changes.len(), 3);
        // The stale one verifies once the head catches up: it leaves the list.
        assert_eq!(record(d.path(), v, 12, &first[..2], false), 0);
        assert_eq!(shown(d.path(), v).unwrap().changes.len(), 2);
        // Taken off the remote: kept, not blocking, and then dismissed.
        assert_eq!(record(d.path(), v, 13, &first[..2], true), 0);
        let s = shown(d.path(), v).unwrap();
        assert!(!s.waiting && s.changes.iter().all(|c| c.removed));
        assert_eq!(record(d.path(), v, 14, &[], false), 0, "kept after it left");
        dismiss(d.path(), v).unwrap();
        assert!(shown(d.path(), v).is_none());
        // N5: every blocking change is kept, however many; only removed ones are capped.
        let many: Vec<(ChangeId, Reason)> = (0..KEEP + 7)
            .map(|i| (ChangeId(format!("{i:040}")), Reason::UnknownDevice))
            .collect();
        record(d.path(), v, 20, &many, false);
        assert_eq!(shown(d.path(), v).unwrap().changes.len(), KEEP + 7);
        record(d.path(), v, 21, &many, true);
        assert_eq!(record(d.path(), v, 22, &[], false), 0);
        assert_eq!(shown(d.path(), v).unwrap().changes.len(), KEEP);
        dismiss(d.path(), v).unwrap();
        assert_eq!(
            record(
                d.path(),
                v,
                15,
                &[(id('d'), Reason::PolicyByNonAdmin)],
                false
            ),
            1
        );
        let s = shown(d.path(), v).unwrap();
        assert_eq!((s.kind, s.changes.len()), (RefusedKind::NotAdmin, 1));
    }
}
