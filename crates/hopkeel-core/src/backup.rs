//! Daily backups (owner SS-R3): copies of Hopkeel's data folder kept inside it, in `backups/<unix seconds>`.
//! One is made at each day's first unlock and by Back up now; the newest [`KEEP`] are kept. A copy holds
//! everything but `backups/` itself, keys as they are on disk (locked by the passphrase). Every file and folder of a
//! copy is on disk (fsync) before the rename that gives it its name.
//!
//! Every copy is named by the clock. The daily copy is skipped only when one is dated today or tomorrow, so a copy
//! dated far ahead by a wrong clock never stops it, and the prune counts such a copy as the oldest, so it goes once
//! seven real ones are newer; a prune never drops the copy just made. Back up now replaces the day's earlier Back up
//! now. The copy a restore keeps of what was there is marked, and prune never counts or deletes the newest three.
//!
//! Restore swaps the data folder for a backup with renames only, staged beside it in `<root>.restoring`:
//! 1. the backup is copied to `<root>.restoring-partial`, renamed to `<root>.restoring` once whole;
//! 2. `backups/` moves into it;
//! 3. the data folder itself moves in as its newest backup (what you had before);
//! 4. `<root>.restoring` becomes the data folder.
//!
//! [`recover`] at start finishes or undoes a restore cut short between any two steps.

use std::path::{Path, PathBuf};

use crate::error::{CoreError, Result};

/// How many backups are kept.
pub const KEEP: usize = 7;
const DIR: &str = "backups";
const PARTIAL: &str = ".partial-";
/// Inside a copy made by Back up now. Left out when a backup is restored.
const MANUAL: &str = ".manual";
/// Inside the copy a restore keeps of what was there, holding the restore's number (1, 2, …). Prune never counts
/// or deletes the newest [`KEEP_RESTORES`] such copies, whatever their dates: they hold data that may exist nowhere
/// else.
const BEFORE_RESTORE: &str = ".before-restore";
/// How many restores' copies of what was there are kept: picking the wrong backup twice and then the right one
/// still leaves what you had before the first.
const KEEP_RESTORES: usize = 3;

/// The restore number in `b`, if it is a restore's copy of what was there. A marker that is there but can't be
/// read (cut short by a crash, emptied by a journal replay) counts as the newest: never the one pruned.
fn restore_no(b: &Backup) -> Option<u64> {
    let path = b.path.join(BEFORE_RESTORE);
    if !path.exists() {
        return None;
    }
    Some(
        std::fs::read_to_string(&path)
            .ok()
            .and_then(|t| t.trim().parse().ok())
            .unwrap_or(u64::MAX),
    )
}

/// One backup and when it was made.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Backup {
    pub path: PathBuf,
    /// Unix seconds; also its name.
    pub at: u64,
}

fn dir(root: &Path) -> PathBuf {
    root.join(DIR)
}

/// `<root><suffix>`, beside `root`.
fn beside(root: &Path, suffix: &str) -> Result<PathBuf> {
    match (root.parent(), root.file_name().and_then(|n| n.to_str())) {
        (Some(d), Some(n)) => Ok(d.join(format!("{n}{suffix}"))),
        _ => Err(CoreError::InvalidInput(format!(
            "no folder beside {}",
            root.display()
        ))),
    }
}

/// Every backup of `root`, newest first.
pub fn list(root: &Path) -> Result<Vec<Backup>> {
    let mut out = vec![];
    let entries = match std::fs::read_dir(dir(root)) {
        Ok(e) => e,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(out),
        Err(e) => return Err(e.into()),
    };
    for e in entries {
        let e = e?;
        let Some(at) = e.file_name().to_str().and_then(|n| n.parse::<u64>().ok()) else {
            continue;
        };
        if e.file_type()?.is_dir() {
            out.push(Backup { path: e.path(), at });
        }
    }
    out.sort_by_key(|b| std::cmp::Reverse(b.at));
    Ok(out)
}

/// A new folder, owner-only on unix (a copy holds key files; and a read-only source folder must not make the copy
/// refuse its own files).
fn new_dir(p: &Path) -> Result<()> {
    let mut b = std::fs::DirBuilder::new();
    b.recursive(false);
    #[cfg(unix)]
    std::os::unix::fs::DirBuilderExt::mode(&mut b, 0o700);
    b.create(p)?;
    Ok(())
}

/// Puts a folder's entries (new names, renames) on disk. Unix only: Windows can't open a folder to flush it, and
/// NTFS logs its metadata.
fn sync_dir(p: &Path) -> Result<()> {
    #[cfg(unix)]
    std::fs::File::open(p)?.sync_all()?;
    #[cfg(not(unix))]
    let _ = p;
    Ok(())
}

/// Copies one file and puts it on disk before returning, then gives it the source's permissions.
fn copy_file(from: &Path, to: &Path) -> Result<()> {
    let mut src = std::fs::File::open(from)?;
    let mut dest = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(to)?;
    std::io::copy(&mut src, &mut dest)?;
    dest.sync_all()?;
    drop(dest);
    std::fs::set_permissions(to, src.metadata()?.permissions())?;
    Ok(())
}

/// Copies `from` into the new folder `to`, file by file (permissions kept, links skipped), leaving out the names in
/// `skip` at the top. Everything is on disk when it returns.
fn copy_tree(from: &Path, to: &Path, skip: &[&str]) -> Result<()> {
    new_dir(to)?;
    for e in std::fs::read_dir(from)? {
        let e = e?;
        if skip.iter().any(|s| e.file_name() == *s) {
            continue;
        }
        let t = e.file_type()?;
        let dest = to.join(e.file_name());
        if t.is_dir() {
            copy_tree(&e.path(), &dest, &[])?;
        } else if t.is_file() {
            copy_file(&e.path(), &dest)?;
        }
    }
    sync_dir(to)
}

/// Makes `backups/` (owner-only on unix: it holds key files).
fn make_dir(root: &Path) -> Result<()> {
    let d = dir(root);
    if d.is_dir() {
        return Ok(());
    }
    new_dir(&d)
}

/// The first free name from `now` on: a copy is dated by the clock, even when another is dated later.
fn free_at(root: &Path, now: u64) -> u64 {
    let mut at = now;
    while dir(root).join(at.to_string()).exists() {
        at += 1;
    }
    at
}

/// A backup of `root` now, named by the clock ([`free_at`]); `manual` for Back up now.
pub fn take(root: &Path, now: u64, manual: bool) -> Result<Backup> {
    if !root.is_dir() {
        return Err(CoreError::NotFound(format!(
            "nothing to back up: {}",
            root.display()
        )));
    }
    make_dir(root)?;
    let at = free_at(root, now);
    let partial = dir(root).join(format!("{PARTIAL}{at}"));
    let _ = std::fs::remove_dir_all(&partial);
    let copied = copy_tree(root, &partial, &[DIR, BEFORE_RESTORE]).and_then(|()| {
        if manual {
            std::fs::File::create(partial.join(MANUAL))?.sync_all()?;
        }
        Ok(())
    });
    if let Err(e) = copied {
        let _ = std::fs::remove_dir_all(&partial);
        return Err(e);
    }
    let path = dir(root).join(at.to_string());
    // Only a whole copy, on disk, gets a name `list` sees.
    std::fs::rename(&partial, &path)?;
    sync_dir(&dir(root))?;
    Ok(Backup { path, at })
}

/// Deletes all but the newest [`KEEP`] backups, never `keep` (the copy just made), and any copy cut short; returns
/// how many backups went. A copy dated after tomorrow (a clock that was ahead) counts as older than every other, so
/// it goes first instead of holding a place until the clock reaches it. One that can't be deleted is left for next
/// time.
pub fn prune(root: &Path, keep: Option<u64>, now: u64) -> Result<usize> {
    if let Ok(entries) = std::fs::read_dir(dir(root)) {
        for e in entries.flatten() {
            if e.file_name()
                .to_str()
                .is_some_and(|n| n.starts_with(PARTIAL))
            {
                let _ = std::fs::remove_dir_all(e.path());
            }
        }
    }
    let mut gone = 0;
    let mut all = list(root)?;
    let ahead = now.saturating_add(TODAYISH);
    // A restore's copy dated ahead by a clock that was wrong is kept, so it's moved to now: never dated in the
    // future for good (nor the clock note shown for good). A failed rename leaves it as it was.
    for b in &mut all {
        if b.at > ahead && restore_no(b).is_some() {
            let at = free_at(root, now);
            let path = dir(root).join(at.to_string());
            if std::fs::rename(&b.path, &path).is_ok() {
                *b = Backup { path, at };
            }
        }
    }
    all.sort_by_key(|b| std::cmp::Reverse(b.at));
    // The newest restores' copies of what was there are kept and not counted; older ones go.
    let mut marked: Vec<(u64, u64)> = all
        .iter()
        .filter_map(|b| restore_no(b).map(|n| (n, b.at)))
        .collect();
    marked.sort_unstable_by(|x, y| y.cmp(x));
    marked.truncate(KEEP_RESTORES);
    all.retain(|b| match restore_no(b) {
        None => true,
        Some(n) if marked.contains(&(n, b.at)) => false,
        Some(_) => {
            gone += usize::from(std::fs::remove_dir_all(&b.path).is_ok());
            false
        }
    });
    // Newest first, with copies dated ahead after the rest (`list` is newest first; the sort is stable).
    all.sort_by_key(|b| b.at > ahead);
    let mut kept = 0;
    for b in all {
        if Some(b.at) == keep || kept < KEEP - usize::from(keep.is_some()) {
            kept += usize::from(Some(b.at) != keep);
            continue;
        }
        if std::fs::remove_dir_all(&b.path).is_ok() {
            gone += 1;
        }
    }
    Ok(gone)
}

/// How far after today's start a copy still counts as today's: today and tomorrow (a clock a little ahead).
const TODAYISH: u64 = 2 * 24 * 60 * 60;

/// The day's backup: taken when none is dated today or tomorrow (from `day_start`, the local day's first second),
/// then the old ones pruned. `None` when today's exists. A copy dated further ahead (a clock that was wrong) doesn't
/// count, so it never stops the daily copy.
pub fn daily(root: &Path, now: u64, day_start: u64) -> Result<Option<Backup>> {
    let today = day_start..day_start.saturating_add(TODAYISH);
    if list(root)?.iter().any(|b| today.contains(&b.at)) {
        return Ok(None);
    }
    let b = take(root, now, false)?;
    prune(root, Some(b.at), now)?;
    Ok(Some(b))
}

/// Back up now: a copy marked manual, replacing the day's earlier Back up now copies (so repeated clicks keep the
/// daily ones), then the old ones pruned.
pub fn manual(root: &Path, now: u64, day_start: u64) -> Result<Backup> {
    let b = take(root, now, true)?;
    for old in list(root)? {
        let today = day_start..day_start.saturating_add(TODAYISH);
        if old.at != b.at && today.contains(&old.at) && old.path.join(MANUAL).is_file() {
            let _ = std::fs::remove_dir_all(&old.path);
        }
    }
    prune(root, Some(b.at), now)?;
    Ok(b)
}

/// Puts the backup made at `at` back as `root` (see the module notes): [`stage`], then [`swap`]. What `root` held
/// becomes a backup, which is returned. Every backup stays.
pub fn restore(root: &Path, at: u64, now: u64) -> Result<Backup> {
    stage(root, at)?;
    swap(root, now)
}

/// Step 1: copies the backup made at `at` to `<root>.restoring`. A failure (a full disk) leaves nothing behind.
pub fn stage(root: &Path, at: u64) -> Result<()> {
    let Some(chosen) = list(root)?.into_iter().find(|b| b.at == at) else {
        return Err(CoreError::NotFound(format!("no backup from {at}")));
    };
    let staged = beside(root, ".restoring")?;
    let partial = beside(root, ".restoring-partial")?;
    // Left by a restore cut short before its first rename: never anyone's only copy.
    let _ = std::fs::remove_dir_all(&partial);
    if staged.exists() {
        return Err(CoreError::Conflict(
            "a restore is already under way".to_owned(),
        ));
    }
    if let Err(e) = copy_tree(&chosen.path, &partial, &[MANUAL, BEFORE_RESTORE]) {
        let _ = std::fs::remove_dir_all(&partial);
        return Err(e);
    }
    std::fs::rename(&partial, &staged)?;
    sync_dir(staged.parent().unwrap_or(Path::new(".")))?;
    Ok(())
}

/// Steps 2 to 4, renames only. One refused (on Windows, a file held open) puts back what moved, as a start would,
/// and drops what was staged.
pub fn swap(root: &Path, now: u64) -> Result<Backup> {
    let staged = beside(root, ".restoring")?;
    let before_at = free_at(root, now);
    let n = list(root)?
        .iter()
        .filter_map(restore_no)
        .filter(|n| *n != u64::MAX)
        .max()
        .unwrap_or(0)
        + 1;
    // Marked and flushed before anything moves, so it moves with the folder: a crash at any step leaves what was
    // there marked, and a full disk fails here with nothing moved. Closed before the renames: Windows won't move a
    // folder with a file open in it. Backups and restores leave the marker out of what they copy.
    let marker = root.join(BEFORE_RESTORE);
    {
        let mut f = std::fs::File::create(&marker)?;
        std::io::Write::write_all(&mut f, n.to_string().as_bytes())?;
        f.sync_all()?;
    }
    sync_dir(root)?;
    let moved = || -> Result<()> {
        std::fs::rename(dir(root), staged.join(DIR))?;
        std::fs::rename(root, staged.join(DIR).join(before_at.to_string()))?;
        std::fs::rename(&staged, root)?;
        Ok(())
    };
    if let Err(e) = moved() {
        let _ = recover(root);
        // What was there is back in place: it is no restore's copy.
        let _ = std::fs::remove_file(&marker);
        return Err(e);
    }
    // Done: a failed flush here can't be undone, and the next start's `recover` has nothing left to finish.
    let _ = sync_dir(&dir(root));
    let _ = sync_dir(root.parent().unwrap_or(Path::new(".")));
    Ok(Backup {
        path: dir(root).join(before_at.to_string()),
        at: before_at,
    })
}

/// Run at start, before anything opens `root`: finishes a restore cut short after the data folder moved (step 3),
/// puts `backups/` back if it stopped after step 2, and otherwise drops what it had staged.
pub fn recover(root: &Path) -> Result<()> {
    let staged = beside(root, ".restoring")?;
    let _ = std::fs::remove_dir_all(beside(root, ".restoring-partial")?);
    if !staged.is_dir() {
        return Ok(());
    }
    if !root.exists() {
        std::fs::rename(&staged, root)?;
    } else if !dir(root).exists() && staged.join(DIR).is_dir() {
        std::fs::rename(staged.join(DIR), dir(root))?;
        std::fs::remove_dir_all(&staged)?;
    } else {
        std::fs::remove_dir_all(&staged)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    const DAY: u64 = 24 * 60 * 60;
    const T: u64 = 1_765_000_000;

    /// A data folder `<tmp>/hopkeel` holding a key file and a vault file.
    fn root(tmp: &tempfile::TempDir, key: &str) -> PathBuf {
        let r = tmp.path().join("hopkeel");
        std::fs::create_dir_all(r.join("device")).unwrap();
        std::fs::write(r.join("device/device.age"), key).unwrap();
        std::fs::write(r.join("vault.txt"), "hosts").unwrap();
        r
    }
    fn read(p: &Path) -> String {
        std::fs::read_to_string(p).unwrap()
    }

    #[test]
    fn a_backup_copies_everything_but_the_backups() {
        let tmp = tempfile::tempdir().unwrap();
        let r = root(&tmp, "key1");
        let a = take(&r, T, false).unwrap();
        let b = take(&r, T, false).unwrap();
        assert_eq!(
            (a.at, b.at),
            (T, T + 1),
            "the same second still makes a newer one"
        );
        assert_eq!(read(&b.path.join("device/device.age")), "key1");
        assert_eq!(read(&b.path.join("vault.txt")), "hosts");
        assert!(!b.path.join(DIR).exists(), "no backup inside a backup");
        assert_eq!(list(&r).unwrap(), vec![b, a]);
    }

    #[test]
    fn one_backup_a_day_and_the_newest_seven_are_kept() {
        let tmp = tempfile::tempdir().unwrap();
        let r = root(&tmp, "k");
        assert!(daily(&r, T, T - 3600).unwrap().is_some());
        assert_eq!(
            daily(&r, T + 60, T - 3600).unwrap(),
            None,
            "today's is made"
        );
        for d in 1..=9 {
            assert!(daily(&r, T + d * DAY, T + d * DAY - 3600)
                .unwrap()
                .is_some());
        }
        let left: Vec<u64> = list(&r).unwrap().iter().map(|b| b.at).collect();
        assert_eq!(left, (3..=9).rev().map(|d| T + d * DAY).collect::<Vec<_>>());
    }

    /// A copy dated 400 days ahead (one unlock with a clock a year wrong) never stops the daily copy, Back up now and
    /// a restore's copy are dated by the clock, not after it, and it goes once seven real copies are newer.
    #[test]
    fn a_copy_dated_far_ahead_doesnt_stop_the_daily_copy_and_goes_in_a_week() {
        let tmp = tempfile::tempdir().unwrap();
        let r = root(&tmp, "k");
        let ahead = T + 400 * DAY;
        assert!(daily(&r, ahead, ahead - 3600).unwrap().is_some());
        for d in 0..3 {
            let start = T + d * DAY - 3600;
            assert!(daily(&r, T + d * DAY, start).unwrap().is_some(), "day {d}");
            assert_eq!(
                daily(&r, T + d * DAY + 60, start).unwrap(),
                None,
                "once a day"
            );
        }
        let start = T + 2 * DAY - 3600;
        let m = manual(&r, T + 2 * DAY + 90, start).unwrap();
        assert_eq!(m.at, T + 2 * DAY + 90, "named by the clock");
        assert_eq!(
            manual(&r, T + 2 * DAY + 95, start).unwrap().at,
            T + 2 * DAY + 95
        );
        assert!(
            !list(&r).unwrap().contains(&m),
            "replaced, not kept beside it"
        );
        let before = restore(&r, T + DAY, T + 2 * DAY + 100).unwrap();
        assert_eq!(before.at, T + 2 * DAY + 100);
        let at: Vec<u64> = list(&r).unwrap().iter().map(|b| b.at).collect();
        assert!(
            at.contains(&ahead),
            "kept while there are fewer than seven others"
        );
        for d in 3..10 {
            assert!(
                daily(&r, T + d * DAY, T + d * DAY - 3600)
                    .unwrap()
                    .is_some(),
                "day {d}"
            );
        }
        let at: Vec<u64> = list(&r).unwrap().iter().map(|b| b.at).collect();
        assert_eq!(at.len(), KEEP + 1, "seven and the restore's copy");
        assert!(at.contains(&before.at));
        assert!(
            !at.contains(&ahead),
            "gone once seven real copies are newer"
        );
        assert_eq!(at[0], T + 9 * DAY);
    }

    /// Seven backups and then the clock set back 10 days: the daily copy is made once and kept (not made and pruned
    /// at each unlock), Back up now is kept, and the copies dated later go one at a time, oldest first.
    #[test]
    fn a_clock_set_back_keeps_every_new_copy() {
        let tmp = tempfile::tempdir().unwrap();
        let r = root(&tmp, "k");
        for d in 0..KEEP as u64 {
            daily(&r, T + d * DAY, T + d * DAY - 3600).unwrap();
        }
        let back = T - 10 * DAY;
        let made = daily(&r, back, back - 3600).unwrap().unwrap();
        assert_eq!(made.at, back);
        assert_eq!(daily(&r, back + 60, back - 3600).unwrap(), None);
        assert!(list(&r).unwrap().contains(&made), "the prune kept it");
        let m = manual(&r, back, back - 3600).unwrap();
        assert_eq!(m.at, back + 1, "the clock's second, taken: the next one");
        let at: Vec<u64> = list(&r).unwrap().iter().map(|b| b.at).collect();
        assert!(at.contains(&m.at) && at.contains(&made.at));
        assert_eq!(at.len(), KEEP);
        assert!(
            !at.contains(&T) && at.contains(&(T + 6 * DAY)),
            "the oldest of those dated later went"
        );
        let before = restore(&r, T + 2 * DAY, back + 5).unwrap();
        assert_eq!(before.at, back + 5);
        assert!(list(&r).unwrap().contains(&before));
    }

    /// The copy a restore keeps of what was there survives every later prune, with the clock far ahead or set
    /// back at the restore, until three newer restores have kept theirs.
    #[test]
    fn a_restores_copy_of_what_was_there_outlives_the_prunes_whatever_the_clock() {
        for at_restore in [T + 400 * DAY, T - 10 * DAY] {
            let tmp = tempfile::tempdir().unwrap();
            let r = root(&tmp, "k");
            for d in 0..KEEP as u64 {
                daily(&r, T + d * DAY, T + d * DAY - 3600).unwrap();
            }
            std::fs::write(r.join("vault.txt"), "only here").unwrap();
            restore(&r, T + 3 * DAY, at_restore).unwrap();
            assert!(
                !r.join(BEFORE_RESTORE).exists(),
                "the marker stays in the copy"
            );
            for d in 7..30 {
                daily(&r, T + d * DAY, T + d * DAY - 3600).unwrap();
                manual(&r, T + d * DAY + 60, T + d * DAY - 3600).unwrap();
            }
            let all = list(&r).unwrap();
            // Dated ahead by a wrong clock, it was moved to the day the clock was right again.
            let before = all
                .iter()
                .find(|b| restore_no(b) == Some(1))
                .cloned()
                .expect("kept");
            assert!(
                before.at <= T + 30 * DAY,
                "never left dated in the future: {}",
                before.at
            );
            assert_eq!(
                read(&before.path.join("vault.txt")),
                "only here",
                "kept at {at_restore}"
            );
            assert_eq!(all.len(), KEEP + 1, "not counted among the seven");
            // The wrong backup picked twice, then the right one: what was there before the first is still kept.
            let again = restore(&r, T + 29 * DAY, T + 30 * DAY).unwrap();
            let third = restore(&r, T + 28 * DAY, T + 30 * DAY + 5).unwrap();
            daily(&r, T + 31 * DAY, T + 31 * DAY - 3600).unwrap();
            let all = list(&r).unwrap();
            assert!(
                [&before, &again, &third].iter().all(|b| all.contains(b)),
                "the last {KEEP_RESTORES} restores' copies are kept"
            );
            assert_eq!(all.len(), KEEP + KEEP_RESTORES);
            restore(&r, T + 27 * DAY, T + 31 * DAY + 10).unwrap();
            daily(&r, T + 32 * DAY, T + 32 * DAY - 3600).unwrap();
            assert!(
                !list(&r).unwrap().contains(&before),
                "a fourth restore's copy replaces the oldest"
            );
            let restored_twice = restore(&r, again.at, T + 33 * DAY).unwrap();
            assert!(
                !r.join(BEFORE_RESTORE).exists(),
                "restoring the copy leaves its marker behind"
            );
            assert!(restored_twice.path.join(BEFORE_RESTORE).is_file());
        }
    }

    /// A marker cut short (empty or garbled after a crash) counts as the newest restore's copy, so prune never takes
    /// it for the oldest.
    #[test]
    fn an_unreadable_marker_is_the_newest_restores_copy() {
        let tmp = tempfile::tempdir().unwrap();
        let r = root(&tmp, "k");
        for d in 0..3 {
            daily(&r, T + d * DAY, T + d * DAY - 3600).unwrap();
        }
        let mut kept = vec![];
        for i in 0..KEEP_RESTORES as u64 {
            kept.push(restore(&r, T, T + (3 + i) * DAY).unwrap());
        }
        std::fs::write(kept[0].path.join(BEFORE_RESTORE), b"").unwrap();
        std::fs::write(kept[1].path.join(BEFORE_RESTORE), b"\0\0").unwrap();
        assert_eq!(restore_no(&kept[0]), Some(u64::MAX));
        // A fourth restore drops the oldest readable one (kept[2] is restore 3), never the cut-short ones.
        let fourth = restore(&r, T, T + 9 * DAY).unwrap();
        assert_eq!(
            restore_no(&fourth),
            Some(4),
            "numbered past the readable ones"
        );
        daily(&r, T + 10 * DAY, T + 10 * DAY - 3600).unwrap();
        let all = list(&r).unwrap();
        assert!(all.contains(&kept[0]) && all.contains(&kept[1]), "{all:?}");
        assert!(!all.contains(&kept[2]), "{all:?}");
    }

    /// The marker is written before anything moves: a swap that fails puts what was there back unmarked.
    #[test]
    fn a_swap_that_fails_leaves_the_data_folder_unmarked() {
        let tmp = tempfile::tempdir().unwrap();
        let r = root(&tmp, "k");
        daily(&r, T, T - 3600).unwrap();
        // Nothing staged: the first rename fails.
        assert!(swap(&r, T + DAY).is_err());
        assert!(!r.join(BEFORE_RESTORE).exists());
        assert!(r.join("vault.txt").is_file() && dir(&r).is_dir());
    }

    /// Back up now clicked again and again keeps one manual copy a day, so the daily ones stay.
    #[test]
    fn back_up_now_replaces_the_days_earlier_one() {
        let tmp = tempfile::tempdir().unwrap();
        let r = root(&tmp, "k");
        for d in 0..6 {
            daily(&r, T + d * DAY, T + d * DAY - 3600).unwrap();
        }
        let today = T + 5 * DAY - 3600;
        for click in 1..=10 {
            manual(&r, T + 5 * DAY + click, today).unwrap();
        }
        let all = list(&r).unwrap();
        assert_eq!(all.len(), KEEP);
        assert_eq!(
            all.iter().filter(|b| b.path.join(MANUAL).is_file()).count(),
            1
        );
        // Restoring a manual copy doesn't bring its mark into the data folder.
        restore(&r, all[0].at, T + 6 * DAY).unwrap();
        assert!(!r.join(MANUAL).exists());
    }

    /// A copy that fails partway (here an unreadable file; a full disk in life) leaves no backup and nothing half
    /// made.
    #[cfg(unix)]
    #[test]
    fn a_copy_that_fails_partway_leaves_nothing() {
        use std::os::unix::fs::PermissionsExt;
        let tmp = tempfile::tempdir().unwrap();
        let r = root(&tmp, "k");
        let locked = r.join("vault.txt");
        std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o000)).unwrap();
        // Root reads anything: nothing to test there.
        if std::fs::read(&locked).is_ok() {
            return;
        }
        assert!(take(&r, T, false).is_err());
        std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o644)).unwrap();
        assert_eq!(list(&r).unwrap(), vec![]);
        assert_eq!(std::fs::read_dir(dir(&r)).unwrap().count(), 0);
    }

    /// Links are left out, never followed; a read-only folder is copied and its files with it.
    #[cfg(unix)]
    #[test]
    fn links_are_skipped_and_read_only_folders_copy() {
        use std::os::unix::fs::PermissionsExt;
        let tmp = tempfile::tempdir().unwrap();
        let r = root(&tmp, "k");
        std::os::unix::fs::symlink("/etc", r.join("elsewhere")).unwrap();
        std::fs::create_dir(r.join("ro")).unwrap();
        std::fs::write(r.join("ro/f"), "x").unwrap();
        std::fs::set_permissions(r.join("ro"), std::fs::Permissions::from_mode(0o555)).unwrap();
        let b = take(&r, T, false).unwrap();
        std::fs::set_permissions(r.join("ro"), std::fs::Permissions::from_mode(0o755)).unwrap();
        assert!(std::fs::symlink_metadata(b.path.join("elsewhere")).is_err());
        assert_eq!(read(&b.path.join("ro/f")), "x");
    }

    #[test]
    fn prune_drops_a_copy_cut_short_and_read_only_files() {
        let tmp = tempfile::tempdir().unwrap();
        let r = root(&tmp, "k");
        // A read-only file, like a git object: deleting it must still work (Windows).
        let ro = r.join("object");
        std::fs::write(&ro, "x").unwrap();
        let mut p = std::fs::metadata(&ro).unwrap().permissions();
        p.set_readonly(true);
        std::fs::set_permissions(&ro, p).unwrap();
        for d in 0..=KEEP as u64 {
            take(&r, T + d, false).unwrap();
        }
        std::fs::create_dir(dir(&r).join(format!("{PARTIAL}{T}"))).unwrap();
        assert_eq!(prune(&r, None, T).unwrap(), 1);
        assert_eq!(list(&r).unwrap().len(), KEEP);
        assert_eq!(std::fs::read_dir(dir(&r)).unwrap().count(), KEEP);
    }

    #[test]
    fn restore_puts_a_backup_back_and_keeps_what_was_there_as_the_newest() {
        let tmp = tempfile::tempdir().unwrap();
        let r = root(&tmp, "old-key");
        let old = take(&r, T, false).unwrap();
        std::fs::write(r.join("device/device.age"), "new-key").unwrap();
        std::fs::write(r.join("since.txt"), "made later").unwrap();
        let before = restore(&r, old.at, T + 50).unwrap();
        assert_eq!(read(&r.join("device/device.age")), "old-key");
        assert!(!r.join("since.txt").exists());
        assert_eq!(read(&before.path.join("device/device.age")), "new-key");
        assert_eq!(read(&before.path.join("since.txt")), "made later");
        let at: Vec<u64> = list(&r).unwrap().iter().map(|b| b.at).collect();
        assert_eq!(at, vec![T + 50, T], "the restored one stays too");
        assert!(!beside(&r, ".restoring").unwrap().exists());
        // And back again: what was there before is a backup like any other.
        restore(&r, T + 50, T + 60).unwrap();
        assert_eq!(read(&r.join("since.txt")), "made later");
    }

    #[test]
    fn restore_refuses_a_backup_that_isnt_there() {
        let tmp = tempfile::tempdir().unwrap();
        let r = root(&tmp, "k");
        take(&r, T, false).unwrap();
        assert!(matches!(
            restore(&r, T + 1, T + 9),
            Err(CoreError::NotFound(_))
        ));
        assert_eq!(read(&r.join("device/device.age")), "k");
    }

    /// A restore cut short after `steps` of its four, then `recover`: the data is the old one before step 3, the
    /// backup's from step 3 on, and every backup is still listed.
    #[test]
    fn a_restore_cut_short_anywhere_is_finished_or_undone_at_start() {
        for steps in 0..=3 {
            let tmp = tempfile::tempdir().unwrap();
            let r = root(&tmp, "old");
            let b = take(&r, T, false).unwrap();
            std::fs::write(r.join("device/device.age"), "now").unwrap();
            let staged = beside(&r, ".restoring").unwrap();
            let partial = beside(&r, ".restoring-partial").unwrap();
            copy_tree(&b.path, &partial, &[]).unwrap();
            if steps >= 1 {
                std::fs::rename(&partial, &staged).unwrap();
            }
            if steps >= 2 {
                std::fs::rename(dir(&r), staged.join(DIR)).unwrap();
            }
            if steps >= 3 {
                std::fs::rename(&r, staged.join(DIR).join((T + 9).to_string())).unwrap();
            }
            recover(&r).unwrap();
            let want = if steps >= 3 { "old" } else { "now" };
            assert_eq!(
                read(&r.join("device/device.age")),
                want,
                "after {steps} steps"
            );
            assert!(!staged.exists() && !partial.exists(), "after {steps} steps");
            assert_eq!(list(&r).unwrap().len(), if steps >= 3 { 2 } else { 1 });
        }
    }
}
