//! Vault › Activity (§6.5; board M3Summaries B): what each sync round applied, newest round
//! first, in words. Each round's change ids and time go to a device-local, bounded log beside the
//! trust file (`<id>.activity.toml`, never in `TrustFile`); the text is rebuilt on read, so it
//! never holds a value. Only trusted changes appear: unverified ones belong to Changes.
use std::path::{Path, PathBuf};
use std::sync::Arc;

use hopkeel_core::change::summary::{summarise_ids, Group};
use hopkeel_core::model::EntityId;
use hopkeel_core::store::{self as history, ChangeId, VaultStore};
use hopkeel_core::sync::INCOMING;
use hopkeel_core::verify::TrustState;
use serde::{Deserialize, Serialize};
use specta::Type;
use tauri::State;

use super::changes::{change_id, label, trusted_kind, ChangeKind};
use crate::error::Result;
use crate::state::{blocking, parse_id, AppState};

/// Rounds the log keeps, and change ids per round.
const MAX_ROUNDS: usize = 50;
pub(crate) const MAX_IDS: usize = 100;

#[derive(Debug, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Log {
    #[serde(default)]
    round: Vec<Logged>,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Logged {
    /// Unix seconds.
    at: u32,
    ids: Vec<String>,
}

pub(crate) fn log_path(dir: &Path, vault: EntityId) -> PathBuf {
    dir.join(format!("{vault}.activity.toml"))
}

impl Log {
    /// A missing or unreadable log is empty.
    fn load(dir: &Path, vault: EntityId) -> Self {
        std::fs::read_to_string(log_path(dir, vault))
            .ok()
            .and_then(|t| toml::from_str(&t).ok())
            .unwrap_or_default()
    }
}

/// Adds a round that applied `ids` (oldest first) at `at`, keeping the newest rounds and ids.
pub(crate) fn record(dir: &Path, vault: EntityId, at: u32, ids: &[ChangeId]) -> Result<()> {
    if ids.is_empty() {
        return Ok(());
    }
    let mut log = Log::load(dir, vault);
    let skip = ids.len().saturating_sub(MAX_IDS);
    log.round.push(Logged {
        at,
        ids: ids[skip..].iter().map(|c| c.0.clone()).collect(),
    });
    let drop = log.round.len().saturating_sub(MAX_ROUNDS);
    log.round.drain(..drop);
    let text = toml::to_string(&log)
        .map_err(|e| crate::error::AppError::new("Internal", e.to_string()))?;
    std::fs::create_dir_all(dir)?;
    // Atomic: a crash mid-write leaves the old log, never half of one.
    let path = log_path(dir, vault);
    let tmp = path.with_extension("toml.tmp");
    std::fs::write(&tmp, text)?;
    std::fs::rename(&tmp, &path)?;
    Ok(())
}

/// A change group in a sync notice (one notice per group).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Type)]
pub struct SyncGroupDto {
    pub change: String,
    pub short: String,
    /// "Priya changed 3 hosts in prod/".
    pub text: String,
    /// Its security-relevant items, counted in amber.
    pub security: u32,
}

fn count(n: usize) -> u32 {
    u32::try_from(n).unwrap_or(u32::MAX)
}

impl From<&Group> for SyncGroupDto {
    fn from(g: &Group) -> Self {
        Self {
            change: g.change.0.clone(),
            short: g.change.short(),
            text: g.text.clone(),
            security: count(g.security),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Type)]
pub struct ActivityItemDto {
    /// The file as the user knows it ("prod/api-2").
    pub file: String,
    /// "port 22 → 2222".
    pub text: String,
    pub security: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Type)]
pub struct ActivityGroupDto {
    pub id: String,
    pub short: String,
    /// Verified, Accepted (for this device only) or Endorsed (here, not yet sent).
    pub kind: ChangeKind,
    pub text: String,
    /// Commit time, Unix seconds.
    pub time: u32,
    pub items: Vec<ActivityItemDto>,
    /// Its security-relevant files, whether or not items are shown.
    pub security: u32,
    /// The folder holding the hosts it touched, for Show hosts in Hosts ([] is the vault's top);
    /// None when it touched no host.
    pub folder: Option<Vec<String>>,
    /// What it touched that can still be edited here (its row's "Edit <thing>…").
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[specta(optional)]
    pub edits: Vec<super::targets::EditRefDto>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Type)]
pub struct ActivityRoundDto {
    /// When the round ran, Unix seconds.
    pub at: u32,
    pub groups: Vec<ActivityGroupDto>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Type)]
pub struct ActivityDto {
    /// Newest round first; each round's groups oldest first.
    pub rounds: Vec<ActivityRoundDto>,
}

/// The folder every host `c` touched sits in.
fn folder(st: &dyn VaultStore, c: &ChangeId) -> Result<Option<Vec<String>>> {
    let parent = st.parents(c)?.into_iter().next();
    let mut common: Option<Vec<String>> = None;
    for p in st.changed_paths(parent.as_ref(), c)? {
        let Some(rest) = p.strip_prefix("hosts/") else {
            continue;
        };
        let mut dirs: Vec<String> = rest.split('/').map(str::to_owned).collect();
        dirs.pop();
        common = Some(match common {
            None => dirs,
            Some(c) => c
                .into_iter()
                .zip(dirs)
                .take_while(|(a, b)| a == b)
                .map(|(a, _)| a)
                .collect(),
        });
    }
    Ok(common)
}

/// What reading a vault's history outside the state lock needs: its repo and trust.
pub(crate) fn snapshot(s: &AppState, id: EntityId) -> Result<Option<(PathBuf, TrustState)>> {
    s.with(|u| {
        let o = u.vaults.get(id).ok_or_else(|| s.vault_missing(id))?;
        Ok(o.trust.clone().map(|t| (o.path.clone(), t)))
    })
}

/// Rounds worded per listing: the log holds at most this many.
const MAX_LISTED: usize = MAX_ROUNDS;

impl AppState {
    /// Read outside the state lock: a read-only open of the vault's repo, as of its trust state
    /// when called.
    pub fn list_activity(&self, vault_id: &str) -> Result<ActivityDto> {
        let id = parse_id(vault_id)?;
        let log = Log::load(&self.paths.trust, id);
        let mut rounds = vec![];
        let Some((path, trust)) = snapshot(self, id)? else {
            return Ok(ActivityDto { rounds });
        };
        let st = history::open(&path)?;
        let incoming = st.get_ref(INCOMING)?;
        // Each listed group's files, in listing order, for its edits (read under the lock below).
        let mut touched: Vec<Vec<String>> = vec![];
        // A round or group that can't be read (a history rewritten since) is left out, never
        // the whole page; an unreadable id never drops its round.
        for r in log.round.iter().rev().take(MAX_LISTED) {
            let ids: Vec<ChangeId> = r.ids.iter().filter_map(|s| change_id(s).ok()).collect();
            let mut groups = vec![];
            for g in summarise_ids(&*st, &trust, &ids).unwrap_or_default() {
                let c = &g.change;
                let (Ok(kind), Ok(time), Ok(folder)) = (
                    trusted_kind(&*st, &trust, incoming.as_ref(), c),
                    st.time(c),
                    folder(&*st, c),
                ) else {
                    continue;
                };
                groups.push(ActivityGroupDto {
                    id: c.0.clone(),
                    short: c.short(),
                    kind,
                    time: u32::try_from(time.max(0)).unwrap_or(u32::MAX),
                    folder,
                    security: count(g.security),
                    items: g
                        .items
                        .iter()
                        .map(|i| ActivityItemDto {
                            file: label(&i.path),
                            text: i.text.clone(),
                            security: i.security,
                        })
                        .collect(),
                    text: g.text,
                    edits: vec![],
                });
                touched.push(super::targets::changed_paths(&*st, c));
            }
            if !groups.is_empty() {
                rounds.push(ActivityRoundDto { at: r.at, groups });
            }
        }
        // What each change touched that can still be edited, as the vault is now.
        self.with(|u| {
            if let Some(o) = u.vaults.get(id) {
                let groups = rounds.iter_mut().flat_map(|r| r.groups.iter_mut());
                for (g, paths) in groups.zip(&touched) {
                    g.edits = super::targets::edits_in(&o.vault, paths);
                }
            }
            Ok(())
        })?;
        Ok(ActivityDto { rounds })
    }
}

#[tauri::command]
#[specta::specta]
pub async fn list_activity(
    state: State<'_, Arc<AppState>>,
    vault_id: String,
) -> Result<ActivityDto> {
    blocking(state.inner(), move |s| s.list_activity(&vault_id)).await
}
