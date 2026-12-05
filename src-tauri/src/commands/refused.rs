//! Changes a team vault refused (owner, 2026-11-23; board `M3SimpleTeam`, Sync center): a change
//! that isn't a member's to make is refused outright, never applied and never waiting for review,
//! and said plainly. Kept device-local (`<trust>/<vault>.refused.toml`, never committed) so the
//! Sync center can say so after the change has left the remote, until Dismiss. Ids, reasons and
//! times only: never a file's content.
use std::path::{Path, PathBuf};
use std::sync::Arc;

use hopkeel_core::model::EntityId;
use hopkeel_core::store::ChangeId;
use hopkeel_core::verify::Reason;
use serde::{Deserialize, Serialize};
use specta::Type;
use tauri::State;

use super::changes::reason_text;
use crate::error::Result;
use crate::state::{blocking, parse_id, AppState};

/// The most refused changes kept per vault (the newest).
const KEEP: usize = 20;

/// Who a refusal is about, for the Sync center's words.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "snake_case")]
pub enum RefusedKind {
    /// Not signed by a member's device: a key the vault doesn't list, no or a broken manifest.
    Outside,
    /// A change to who is in the vault, signed by a member who isn't an admin.
    NotAdmin,
    /// A member signed something no member may write (vault settings, another person's list).
    NotAllowed,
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
}

/// What the Sync center says about refused changes: the newest first; `kind` is the most serious.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Type)]
pub struct RefusedDto {
    pub kind: RefusedKind,
    pub changes: Vec<RefusedChangeDto>,
}

#[derive(Debug, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Refused {
    #[serde(default)]
    changes: Vec<RefusedChangeDto>,
    /// Ids the person dismissed (a refusal seen again stays dismissed).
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
    let text =
        toml::to_string(r).map_err(|e| crate::error::AppError::new("Internal", e.to_string()))?;
    std::fs::create_dir_all(dir)?;
    std::fs::write(path(dir, vault), text)?;
    Ok(())
}

/// The refusal worth saying, or None for one every member judges the same way only once their
/// trusted head catches up (`AccessChangedSince`) or that only builds on another refused change.
fn kind_of(r: &Reason) -> Option<RefusedKind> {
    Some(match r {
        Reason::NoManifest
        | Reason::BadSignature
        | Reason::UnknownDevice
        | Reason::ParentsMismatch
        | Reason::ManifestMismatch
        | Reason::BadAnchor
        | Reason::TooLarge { .. } => RefusedKind::Outside,
        Reason::PolicyByNonAdmin => RefusedKind::NotAdmin,
        Reason::OutsideGrants { .. } => RefusedKind::NotAllowed,
        Reason::UntrustedParent | Reason::AccessChangedSince { .. } => return None,
    })
}

/// Keeps what a round of team vault `vault` refused; returns how many it hadn't kept yet (a
/// notice says so when above 0). Best effort: a write that fails keeps nothing new.
pub(crate) fn record(dir: &Path, vault: EntityId, at: u32, refused: &[(ChangeId, Reason)]) -> u32 {
    let mut r = load(dir, vault);
    let mut new = 0u32;
    for (c, reason) in refused {
        let Some(kind) = kind_of(reason) else {
            continue;
        };
        if r.changes.iter().any(|x| x.id == c.0) {
            continue;
        }
        r.changes.insert(
            0,
            RefusedChangeDto {
                id: c.0.clone(),
                short: c.0.get(..7).unwrap_or(&c.0).to_owned(),
                kind,
                why: reason_text(reason, false),
                at,
            },
        );
        new += u32::from(!r.dismissed.contains(&c.0));
    }
    if new == 0 {
        return 0;
    }
    r.changes.truncate(KEEP);
    let kept: Vec<&String> = r.changes.iter().map(|c| &c.id).collect();
    r.dismissed.retain(|d| kept.contains(&d));
    // shortcut: a failed write loses this round's record; the next refusal writes again.
    match save(dir, vault, &r) {
        Ok(()) => new,
        Err(_) => 0,
    }
}

/// The refused changes not dismissed, newest first; None when there are none.
pub(crate) fn shown(dir: &Path, vault: EntityId) -> Option<RefusedDto> {
    let r = load(dir, vault);
    let changes: Vec<RefusedChangeDto> = r
        .changes
        .into_iter()
        .filter(|c| !r.dismissed.contains(&c.id))
        .collect();
    let kind = if changes.iter().any(|c| c.kind == RefusedKind::Outside) {
        RefusedKind::Outside
    } else if changes.iter().any(|c| c.kind == RefusedKind::NotAdmin) {
        RefusedKind::NotAdmin
    } else {
        changes.first()?.kind
    };
    Some(RefusedDto { kind, changes })
}

/// Hides every refused change kept now; a newer refusal is said again.
fn dismiss(dir: &Path, vault: EntityId) -> Result<()> {
    let mut r = load(dir, vault);
    r.dismissed = r.changes.iter().map(|c| c.id.clone()).collect();
    save(dir, vault, &r)
}

impl AppState {
    /// Dismiss in the Sync center (behind unlock).
    pub fn dismiss_refused(&self, vault_id: &str) -> Result<()> {
        let id = parse_id(vault_id)?;
        self.with(|_| Ok(()))?;
        dismiss(&self.paths.trust, id)
    }
}

#[tauri::command]
#[specta::specta]
pub async fn dismiss_refused(state: State<'_, Arc<AppState>>, vault_id: String) -> Result<()> {
    blocking(state.inner(), move |s| s.dismiss_refused(&vault_id)).await
}

#[cfg(test)]
mod tests {
    use super::*;

    fn id(c: char) -> ChangeId {
        ChangeId(c.to_string().repeat(40))
    }

    /// Kept once, said once; a refusal every member only judges once their head catches up is
    /// never said; Dismiss hides them until a newer one; the newest come first.
    #[test]
    fn refusals_are_kept_once_and_dismissed() {
        let d = tempfile::tempdir().unwrap();
        let v = EntityId::new();
        assert!(shown(d.path(), v).is_none());
        let first = [
            (id('a'), Reason::UnknownDevice),
            (id('b'), Reason::UntrustedParent),
            (
                id('c'),
                Reason::AccessChangedSince {
                    person: "Marco".into(),
                },
            ),
        ];
        assert_eq!(record(d.path(), v, 10, &first), 1);
        assert_eq!(record(d.path(), v, 11, &first), 0, "already kept");
        let s = shown(d.path(), v).unwrap();
        assert_eq!(s.kind, RefusedKind::Outside);
        assert_eq!(s.changes.len(), 1);
        assert_eq!(
            (s.changes[0].short.as_str(), s.changes[0].at),
            ("aaaaaaa", 10)
        );
        assert_eq!(
            s.changes[0].why,
            "Signed by a device this vault doesn't list"
        );
        let text = std::fs::read_to_string(path(d.path(), v)).unwrap();
        assert!(!text.contains("hosts/"), "{text}");
        dismiss(d.path(), v).unwrap();
        assert!(shown(d.path(), v).is_none());
        assert_eq!(
            record(d.path(), v, 12, &[(id('d'), Reason::PolicyByNonAdmin)]),
            1
        );
        let s = shown(d.path(), v).unwrap();
        assert_eq!((s.kind, s.changes.len()), (RefusedKind::NotAdmin, 1));
    }
}
