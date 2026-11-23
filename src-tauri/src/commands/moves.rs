//! Moves between vaults (owner R3, review F1/F2): never lose data. A move first copies; the
//! originals are removed only once the copy is safe. Into Personal that is at once. Into a team
//! vault it is once the copy's change has gone out: until then the originals stay, and a Discard
//! of that change leaves them where they were. A device-local marker per move (beside the source
//! vault's trust file; ids and names only) keeps track, and is settled after every sync round, at
//! unlock and after a Discard. A move that can't be judged, or whose removal failed, waits for
//! the person: Finish or Keep both.
use std::path::Path;

use hopkeel_core::model::{EntityId, FolderPath};
use hopkeel_core::store::ChangeId;
use hopkeel_core::sync::INCOMING;
use serde::{Deserialize, Serialize};

use super::hosts::{pending_move_path, PendingMoveDto};
use crate::error::{AppError, Result};
use crate::state::{AppState, Unlocked};

/// The markers of moves out of one vault.
#[derive(Debug, Default, Serialize, Deserialize)]
struct MoveFile {
    #[serde(default)]
    moves: Vec<PendingMoveDto>,
}

/// A marker written before the list form (owner-fixes-2): one move, nothing known of its copy.
#[derive(Deserialize)]
struct OldMove {
    from: String,
    from_name: String,
    to: String,
    to_name: String,
    hosts: Vec<String>,
    folders: Vec<Vec<String>>,
}

/// The id of the stand-in for a marker file that can't be read.
const UNREADABLE: &str = "unreadable";

/// The moves out of vault `from` that haven't finished (review R2-2: nothing is ever dropped
/// silently).
/// - Fields later builds added (`id`, `moved`, `copied`) read as empty when missing; such a move
///   has no snapshot (`source_at`), so it is settled only by the person.
/// - A marker of the oldest form (one move) reads as one move whose copy Hopkeel can't check.
/// - A file that can't be read at all reads as one stuck move, offered as Keep both.
pub(crate) fn load_moves(trust: &Path, from: EntityId) -> Vec<PendingMoveDto> {
    let Ok(t) = std::fs::read_to_string(pending_move_path(trust, from)) else {
        return vec![];
    };
    if let Ok(mut table) = t.parse::<toml::Table>() {
        if let Some(toml::Value::Array(ms)) = table.get_mut("moves") {
            for (i, m) in ms.iter_mut().enumerate() {
                if let Some(m) = m.as_table_mut() {
                    m.entry("id")
                        .or_insert_with(|| toml::Value::String(format!("{from}-{i}")));
                    m.entry("moved").or_insert(toml::Value::Integer(0));
                    m.entry("copied").or_insert(toml::Value::Array(vec![]));
                }
            }
            if let Ok(f) = toml::Value::Table(table).try_into::<MoveFile>() {
                return f.moves;
            }
        } else if let Ok(m) = toml::from_str::<OldMove>(&t) {
            return vec![PendingMoveDto {
                id: m.from.clone(),
                from: m.from,
                from_name: m.from_name,
                to: m.to,
                to_name: m.to_name,
                hosts: m.hosts,
                folders: m.folders,
                moved: 0,
                change: None,
                stuck: None,
                source_at: None,
                copied: vec![],
            }];
        }
    }
    vec![PendingMoveDto {
        id: format!("{UNREADABLE}:{from}"),
        from: from.to_string(),
        from_name: String::new(),
        to: String::new(),
        to_name: String::new(),
        hosts: vec![],
        folders: vec![],
        moved: 0,
        change: None,
        stuck: Some(
            "A move record can't be read. Keep both: the copies and the originals stay where they are."
                .into(),
        ),
        source_at: None,
        copied: vec![],
    }]
}

/// The moves out of `from`, to change and write back. A marker file that can't be read is
/// renamed aside first (`<name>.unreadable-<unix seconds>`), never overwritten or deleted, so it
/// can still be looked at (review R3-1); the list then starts empty.
fn moves_for_write(trust: &Path, from: EntityId) -> Result<Vec<PendingMoveDto>> {
    let all = load_moves(trust, from);
    if !all.iter().any(|m| m.id.starts_with(UNREADABLE)) {
        return Ok(all);
    }
    let path = pending_move_path(trust, from);
    let stamp = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs());
    let mut aside = path.clone().into_os_string();
    aside.push(format!(".unreadable-{stamp}"));
    std::fs::rename(&path, &aside).map_err(|e| {
        AppError::new(
            "Internal",
            format!("cannot set the unreadable move record aside: {e}"),
        )
    })?;
    Ok(vec![])
}

/// Writes the moves out of `from` (none: the file goes); atomic (temp file, then rename).
fn save_moves(trust: &Path, from: EntityId, moves: &[PendingMoveDto]) -> Result<()> {
    let path = pending_move_path(trust, from);
    if moves.is_empty() {
        return match std::fs::remove_file(&path) {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(AppError::new(
                "Internal",
                format!("cannot forget the move: {e}"),
            )),
            _ => Ok(()),
        };
    }
    let body = toml::to_string(&MoveFile {
        moves: moves.to_vec(),
    })
    .map_err(|e| AppError::new("Internal", e.to_string()))?;
    let tmp = path.with_extension("toml.tmp");
    std::fs::create_dir_all(trust)
        .and_then(|()| std::fs::write(&tmp, body))
        .and_then(|()| std::fs::rename(&tmp, &path))
        .map_err(|e| AppError::new("Internal", format!("cannot note the move: {e}")))
}

/// Where a move's copy stands in its target vault.
#[derive(Debug, PartialEq, Eq)]
enum Copy {
    /// Safe: in Personal, or gone out from a team vault. The originals may go.
    Out,
    /// Waiting to be sent (or the target is busy or closed): the originals stay for now.
    Waiting,
    /// Not in the target any more (discarded from Ready to send): the originals stay for good.
    Gone,
    /// Its change is no longer in the target's history, but the copies still are (a re-encryption
    /// or squash rewrote it), and they haven't gone out: Hopkeel can't tell, the person decides.
    Rewritten,
}

fn where_is(u: &Unlocked, m: &PendingMoveDto) -> Copy {
    let (Some(c), Ok(to)) = (m.change.as_ref(), crate::state::parse_id(&m.to)) else {
        return Copy::Waiting;
    };
    let Some(o) = u.vaults.get(to) else {
        return Copy::Waiting;
    };
    let Some(st) = o.vault.store() else {
        return Copy::Waiting;
    };
    let team = o.vault.is_team();
    let c = ChangeId(c.clone());
    let incoming = st.get_ref(INCOMING).ok().flatten();
    let under = |r: &Option<ChangeId>| {
        r.as_ref()
            .is_some_and(|r| st.is_ancestor(&c, r).unwrap_or(false))
    };
    if team && under(&incoming) {
        return Copy::Out;
    }
    if under(&st.head().ok().flatten()) {
        return if team { Copy::Waiting } else { Copy::Out };
    }
    // The change left the history: discarded, unless the copies are still there (rewritten).
    let copies: Vec<EntityId> = m
        .copied
        .iter()
        .filter_map(|p| crate::state::parse_id(&p.copy).ok())
        .collect();
    if copies.is_empty() || !copies.iter().any(|h| o.vault.host(*h).is_some()) {
        return Copy::Gone;
    }
    if !team {
        return Copy::Out;
    }
    // Gone out after all, under another change: every copy is in the remote's main.
    let out = incoming.as_ref().is_some_and(|i| {
        copies.iter().all(|h| {
            o.vault
                .host_path(*h)
                .and_then(|p| st.read_at(i, &p.to_string_lossy()).ok().flatten())
                .is_some()
        })
    });
    if out {
        Copy::Out
    } else {
        Copy::Rewritten
    }
}

impl AppState {
    /// Adds or replaces move `m` (by id) among the moves out of `from`.
    pub(crate) fn put_move(&self, from: EntityId, m: &PendingMoveDto) -> Result<()> {
        let mut all = moves_for_write(&self.paths.trust, from)?;
        all.retain(|x| x.id != m.id);
        all.push(m.clone());
        save_moves(&self.paths.trust, from, &all)
    }

    /// Forgets move `id` out of `from`. Best effort: a stale marker only offers a check that
    /// finds nothing to do.
    pub(crate) fn drop_move(&self, from: EntityId, id: &str) {
        let Ok(mut all) = moves_for_write(&self.paths.trust, from) else {
            return;
        };
        all.retain(|x| x.id != id);
        let _ = save_moves(&self.paths.trust, from, &all);
    }

    /// Every move out of an open vault that hasn't finished; `clear` (a move id) forgets that one
    /// first (Keep both: the copy and the originals both stay). Only while unlocked.
    pub fn pending_moves(&self, clear: Option<String>) -> Result<Vec<PendingMoveDto>> {
        self.with(|u| {
            let mut out = vec![];
            for o in u.vaults.iter() {
                let from = o.vault.id();
                let mut all = load_moves(&self.paths.trust, from);
                if let Some(id) = &clear {
                    if all.iter().any(|m| &m.id == id) {
                        // An unreadable record is set aside (renamed, never deleted).
                        all = moves_for_write(&self.paths.trust, from)?;
                        all.retain(|m| &m.id != id);
                        save_moves(&self.paths.trust, from, &all)?;
                    }
                }
                // An unreadable record names its vault here.
                let name = o.vault.name();
                out.extend(all.into_iter().map(|m| PendingMoveDto {
                    from_name: if m.from_name.is_empty() {
                        name.to_owned()
                    } else {
                        m.from_name
                    },
                    ..m
                }));
            }
            Ok(out)
        })
    }

    /// Removes the originals of move `id` now, if its copy is safe (Finish): only what hasn't
    /// changed since the move; what did stays, and the answer names it. Refused, with why, while
    /// the copy waits to be sent or when Hopkeel can't tell where it is.
    pub fn finish_move(&self, id: &str) -> Result<Option<String>> {
        let sessions = self.session_hosts();
        self.with(|u| {
            let found = u.vaults.iter().find_map(|o| {
                load_moves(&self.paths.trust, o.vault.id())
                    .into_iter()
                    .find(|m| m.id == id)
                    .map(|m| (o.vault.id(), m))
            });
            let Some((from, m)) = found else {
                return Err(AppError::new("NotFound", "that move is already settled"));
            };
            if m.change.is_none() {
                return Err(AppError::invalid(format!(
                    "Hopkeel stopped before it could check the copy in {}. Look there, then choose Keep both.",
                    m.to_name
                )));
            }
            if m.source_at.is_none() {
                return Err(AppError::invalid(NO_SNAPSHOT));
            }
            match where_is(u, &m) {
                Copy::Waiting | Copy::Rewritten => Err(AppError::invalid(format!(
                    "The copy hasn't gone out from {} yet. Send it from the Sync center first.",
                    m.to_name
                ))),
                Copy::Gone => {
                    self.drop_move(from, &m.id);
                    Ok(None)
                }
                Copy::Out => match self.remove_originals(u, from, &m, &sessions, true) {
                    Removed::Done(note) => Ok(note),
                    Removed::Stuck(why) => Err(AppError::new("Conflict", why)),
                    Removed::Later => Err(AppError::new(
                        "Busy",
                        format!("{} is syncing: try again", m.from_name),
                    )),
                },
            }
        })
    }

    /// Settles every move whose copy is out (removes the originals) or gone (forgets it). Run
    /// after each sync round, at unlock and after a Discard; never fails its caller. A move whose
    /// removal fails is marked stuck and waits for the person.
    pub(crate) fn settle_moves(&self) {
        let sessions = self.session_hosts();
        let _ = self.with(|u| {
            let froms: Vec<EntityId> = u.vaults.iter().map(|o| o.vault.id()).collect();
            for from in froms {
                for m in load_moves(&self.paths.trust, from) {
                    if m.stuck.is_some() || m.change.is_none() {
                        continue;
                    }
                    // Recorded without a snapshot (an older build): never "remove whatever is there".
                    if m.source_at.is_none() {
                        let _ = self.put_move(
                            from,
                            &PendingMoveDto {
                                stuck: Some(NO_SNAPSHOT.into()),
                                ..m.clone()
                            },
                        );
                        continue;
                    }
                    match where_is(u, &m) {
                        Copy::Waiting => {}
                        Copy::Gone => self.drop_move(from, &m.id),
                        Copy::Rewritten => {
                            let why = format!(
                                "Hopkeel can't tell whether the copy went out from {}: its change was rewritten. Check {}, then Finish or Keep both.",
                                m.to_name, m.to_name
                            );
                            let _ = self.put_move(
                                from,
                                &PendingMoveDto {
                                    stuck: Some(why),
                                    ..m.clone()
                                },
                            );
                        }
                        Copy::Out => {
                            // Stuck ones wait for the person; Later ones for the next settle.
                            let _ = self.remove_originals(u, from, &m, &sessions, false);
                        }
                    }
                }
            }
            Ok(())
        });
    }

    /// The hosts with a running session, read before the state lock (never inside it).
    pub(crate) fn session_hosts(&self) -> Vec<EntityId> {
        crate::state::guard(&self.sessions)
            .values()
            .filter_map(|x| x.host)
            .collect()
    }

    /// Removes what move `m` still names in source `from` (judged by its own rules now), as it
    /// was at the move (`source_at`): if anything there changed or was added since, nothing is
    /// removed and the move is stuck, naming it; with `rest` (Finish) the unchanged rest goes and
    /// the changed stays, named in the answer. The marker goes when it is done. A source busy
    /// with a sync round (or a registry that can't be read) is left for the next settle.
    pub(super) fn remove_originals(
        &self,
        u: &mut Unlocked,
        from: EntityId,
        m: &PendingMoveDto,
        sessions: &[EntityId],
        rest: bool,
    ) -> Removed {
        let Ok(held) = super::hosts::held_outside(self, u, sessions) else {
            return Removed::Later;
        };
        let copies_ok = copies_there(u, m);
        let Some(o) = u.vaults.get_mut(from) else {
            return Removed::Later;
        };
        let src = &mut o.vault;
        let hosts: Vec<EntityId> = m
            .hosts
            .iter()
            .filter_map(|h| crate::state::parse_id(h).ok())
            .filter(|h| src.host(*h).is_some())
            .collect();
        let there = src.folder_paths();
        let folders: Vec<FolderPath> = m
            .folders
            .iter()
            .filter_map(|f| FolderPath::new(f.clone()).ok())
            .filter(|f| there.contains(f))
            .collect();
        let at = m.source_at.clone().map(ChangeId);
        let mut note = None;
        // An original whose copy is no longer in the target (deleted there, or never out) stays,
        // and is named (review R2-1).
        let lost: Vec<(EntityId, String)> = m
            .copied
            .iter()
            .filter(|p| !copies_ok.contains(&p.copy))
            .filter_map(|p| crate::state::parse_id(&p.original).ok())
            .filter_map(|h| src.host(h).map(|x| (h, x.label.clone())))
            .collect();
        let why = if hosts.is_empty() && folders.is_empty() {
            None
        } else if !lost.is_empty() && !rest {
            Some(format!(
                "The copy of {} is no longer in {}, so nothing was removed. Keep both, or Finish to remove the rest.",
                lost.iter().map(|(_, l)| l.as_str()).collect::<Vec<_>>().join(", "),
                m.to_name
            ))
        } else {
            let sel = hopkeel_core::vault::Selection {
                hosts: &hosts,
                folders: &folders,
                also: &[],
                held: &held,
                keep_run: None,
            };
            let keep: Vec<EntityId> = lost.iter().map(|(h, _)| *h).collect();
            match hopkeel_core::vault::remove_moved(src, &sel, &m.to_name, at.as_ref(), rest, &keep)
            {
                Ok(done) if done.kept.is_some() => done.kept,
                Ok(done) if done.changed.is_empty() => None,
                Ok(done) if rest => {
                    note = Some(format!(
                        "Kept in {}: {} (changed since the move, or its copy is gone).",
                        m.from_name,
                        done.changed.join(", ")
                    ));
                    None
                }
                Ok(done) => Some(format!(
                    "{} changed in {} since the move, so nothing was removed. Keep both, or Finish to remove the rest.",
                    capital(&done.changed.join(", ")),
                    m.from_name
                )),
                Err(e) => Some(format!(
                    "The originals are still in {}: {}",
                    m.from_name,
                    AppError::from(e).message
                )),
            }
        };
        match why {
            None => {
                self.drop_move(from, &m.id);
                Removed::Done(note)
            }
            Some(w) => {
                let stuck = PendingMoveDto {
                    stuck: Some(w.clone()),
                    ..m.clone()
                };
                let _ = self.put_move(from, &stuck);
                Removed::Stuck(w)
            }
        }
    }
}

/// The copies of move `m` still in its target: in its head and, for a team vault, in the remote's
/// main too (the copy that went out). An original whose copy isn't here stays (review R2-1).
fn copies_there(u: &Unlocked, m: &PendingMoveDto) -> std::collections::HashSet<String> {
    let Some(o) = crate::state::parse_id(&m.to)
        .ok()
        .and_then(|t| u.vaults.get(t))
    else {
        return std::collections::HashSet::new();
    };
    let incoming = o
        .vault
        .store()
        .and_then(|st| st.get_ref(INCOMING).ok().flatten());
    m.copied
        .iter()
        .filter(|p| {
            let Ok(c) = crate::state::parse_id(&p.copy) else {
                return false;
            };
            if o.vault.host(c).is_none() {
                return false;
            }
            if !o.vault.is_team() {
                return true;
            }
            let (Some(st), Some(i), Some(path)) =
                (o.vault.store(), incoming.as_ref(), o.vault.host_path(c))
            else {
                return false;
            };
            st.read_at(i, &path.to_string_lossy())
                .ok()
                .flatten()
                .is_some()
        })
        .map(|p| p.copy.clone())
        .collect()
}

/// Why a move without a snapshot is left to the person.
const NO_SNAPSHOT: &str = "This move was recorded by an older build, without a record of what was copied. Check both vaults, then choose Keep both and remove the originals yourself if you're sure.";

/// "host gpu-3" -> "Host gpu-3": a sentence's start.
fn capital(s: &str) -> String {
    let mut c = s.chars();
    c.next()
        .map(|f| f.to_uppercase().chain(c).collect())
        .unwrap_or_default()
}

/// What removing a move's originals did.
pub(super) enum Removed {
    /// Done; with Finish, what stayed because it changed.
    Done(Option<String>),
    /// It failed: the marker keeps why, for the person.
    Stuck(String),
    /// Not now (the source is busy): the next settle tries again.
    Later,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_older_marker_reads_as_a_move_to_settle_by_hand() {
        let d = tempfile::tempdir().unwrap();
        let from = EntityId::new();
        std::fs::write(
            pending_move_path(d.path(), from),
            format!(
                "from = \"{from}\"\nfrom_name = \"Personal\"\nto = \"t\"\nto_name = \"ARIA\"\n\
                 hosts = []\nfolders = [[\"prod\"]]\n"
            ),
        )
        .unwrap();
        let ms = load_moves(d.path(), from);
        assert_eq!(ms.len(), 1);
        assert_eq!(
            (ms[0].id.clone(), ms[0].change.clone()),
            (from.to_string(), None)
        );
        // Written back in the list form, and gone with the last one.
        save_moves(d.path(), from, &ms).unwrap();
        assert_eq!(load_moves(d.path(), from), ms);
        save_moves(d.path(), from, &[]).unwrap();
        assert!(!pending_move_path(d.path(), from).exists());
    }

    /// Review R3-1: an unreadable record is renamed aside, never deleted or overwritten: by a new
    /// move out of the vault, and by Keep both (the list then starts empty).
    #[test]
    fn an_unreadable_record_is_set_aside_not_lost() {
        let d = tempfile::tempdir().unwrap();
        let from = EntityId::new();
        let path = pending_move_path(d.path(), from);
        let aside = || {
            std::fs::read_dir(d.path())
                .unwrap()
                .filter_map(|e| e.ok())
                .filter(|e| e.file_name().to_string_lossy().contains(".unreadable-"))
                .map(|e| std::fs::read_to_string(e.path()).unwrap())
                .collect::<Vec<_>>()
        };
        std::fs::write(&path, "this is not = [ a move").unwrap();
        let mut all = moves_for_write(d.path(), from).unwrap();
        assert!(all.is_empty());
        assert_eq!(aside(), ["this is not = [ a move"]);
        assert!(!path.exists());
        all.push(PendingMoveDto {
            id: "m1".into(),
            from: from.to_string(),
            from_name: "Personal".into(),
            to: "t".into(),
            to_name: "ARIA".into(),
            hosts: vec![],
            folders: vec![],
            moved: 0,
            change: None,
            stuck: None,
            source_at: None,
            copied: vec![],
        });
        save_moves(d.path(), from, &all).unwrap();
        assert_eq!(load_moves(d.path(), from), all);
        // A readable list is changed in place.
        assert_eq!(moves_for_write(d.path(), from).unwrap(), all);
        assert_eq!(aside().len(), 1);
    }

    /// Review R2-2: a list written by an earlier build (no `copied`, no snapshot) still reads, as
    /// a move without a snapshot; a file that can't be read reads as one stuck move.
    #[test]
    fn earlier_and_unreadable_markers_are_never_dropped() {
        let d = tempfile::tempdir().unwrap();
        let from = EntityId::new();
        std::fs::write(
            pending_move_path(d.path(), from),
            format!(
                "[[moves]]\nid = \"m1\"\nfrom = \"{from}\"\nfrom_name = \"Personal\"\nto = \"t\"\n\
                 to_name = \"ARIA\"\nhosts = []\nfolders = [[\"prod\"]]\nmoved = 1\n\
                 change = \"{}\"\n",
                "c".repeat(40)
            ),
        )
        .unwrap();
        let ms = load_moves(d.path(), from);
        assert_eq!(ms.len(), 1);
        assert_eq!(ms[0].id, "m1");
        assert!(ms[0].change.is_some() && ms[0].source_at.is_none() && ms[0].copied.is_empty());

        std::fs::write(pending_move_path(d.path(), from), "this is not = [ a move").unwrap();
        let ms = load_moves(d.path(), from);
        assert_eq!(ms.len(), 1);
        assert!(ms[0].id.starts_with(UNREADABLE));
        assert!(ms[0]
            .stuck
            .as_deref()
            .unwrap_or_default()
            .contains("can't be read"));
    }
}
