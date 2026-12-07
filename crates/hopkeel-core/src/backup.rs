//! Daily backups (owner SS-R3): copies of Hopkeel's data folder kept inside it, in `backups/<unix seconds>`.
//! One is made at each day's first unlock and by Back up now; the newest [`KEEP`] are kept. A copy holds
//! everything but `backups/` itself, keys as they are on disk (locked by the passphrase). Every file and folder of a
//! copy is on disk (fsync) before the rename that gives it its name.
//!
//! A new copy is always named after the newest one, so whatever the clock says it is never the one a prune drops.
//! A clock wrong in either direction pauses the daily copy (one already dated today or later) rather than
//! taking and pruning one at every unlock. Back up now replaces the day's earlier Back up now.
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

/// The name for a new copy: `now`, or one past the newest if that is later (a clock set back). The new copy is
/// always the newest, so a prune never drops it.
fn next_at(root: &Path, now: u64) -> Result<u64> {
    Ok(list(root)?.first().map_or(now, |b| now.max(b.at + 1)))
}

/// A backup of `root` now, the newest (see [`next_at`]); `manual` for Back up now.
pub fn take(root: &Path, now: u64, manual: bool) -> Result<Backup> {
    if !root.is_dir() {
        return Err(CoreError::NotFound(format!(
            "nothing to back up: {}",
            root.display()
        )));
    }
    make_dir(root)?;
    let at = next_at(root, now)?;
    let partial = dir(root).join(format!("{PARTIAL}{at}"));
    let _ = std::fs::remove_dir_all(&partial);
    let copied = copy_tree(root, &partial, &[DIR]).and_then(|()| {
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

/// Deletes all but the newest [`KEEP`] backups, and any copy cut short; returns how many backups went. One that
/// can't be deleted is left for next time.
pub fn prune(root: &Path) -> Result<usize> {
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
    for b in list(root)?.into_iter().skip(KEEP) {
        if std::fs::remove_dir_all(&b.path).is_ok() {
            gone += 1;
        }
    }
    Ok(gone)
}

/// The day's backup: taken when none is dated from `day_start` (the local day's first second) on, then the old
/// ones pruned. `None` when today's exists, or one is dated later than today (the clock was ahead, or is now
/// behind): the daily copy waits for the clock to pass it instead of making and pruning a copy at every unlock.
pub fn daily(root: &Path, now: u64, day_start: u64) -> Result<Option<Backup>> {
    if list(root)?.iter().any(|b| b.at >= day_start) {
        return Ok(None);
    }
    let b = take(root, now, false)?;
    prune(root)?;
    Ok(Some(b))
}

/// Back up now: a copy marked manual, replacing the day's earlier Back up now copies (so repeated clicks keep the
/// daily ones), then the old ones pruned.
pub fn manual(root: &Path, now: u64, day_start: u64) -> Result<Backup> {
    let b = take(root, now, true)?;
    for old in list(root)? {
        if old.at != b.at && old.at >= day_start && old.path.join(MANUAL).is_file() {
            let _ = std::fs::remove_dir_all(&old.path);
        }
    }
    prune(root)?;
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
    if let Err(e) = copy_tree(&chosen.path, &partial, &[MANUAL]) {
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
    let before_at = next_at(root, now)?;
    let moved = || -> Result<()> {
        std::fs::rename(dir(root), staged.join(DIR))?;
        std::fs::rename(root, staged.join(DIR).join(before_at.to_string()))?;
        std::fs::rename(&staged, root)?;
        Ok(())
    };
    if let Err(e) = moved() {
        let _ = recover(root);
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

    /// One unlock with the clock 30 days ahead makes one backup dated then. With the clock right again the daily
    /// copy waits for it instead of copying and pruning at every unlock, and nothing is deleted.
    #[test]
    fn a_clock_thirty_days_ahead_once_pauses_the_daily_copy_and_wipes_nothing() {
        let tmp = tempfile::tempdir().unwrap();
        let r = root(&tmp, "k");
        for d in 0..3 {
            daily(&r, T + d * DAY, T + d * DAY - 3600).unwrap();
        }
        let ahead = T + 33 * DAY;
        assert!(daily(&r, ahead, ahead - 3600).unwrap().is_some());
        for unlock in 0..20 {
            let now = T + 3 * DAY + unlock * 60;
            assert_eq!(daily(&r, now, T + 3 * DAY - 3600).unwrap(), None);
        }
        let at: Vec<u64> = list(&r).unwrap().iter().map(|b| b.at).collect();
        assert_eq!(at, vec![ahead, T + 2 * DAY, T + DAY, T]);
        // Once the clock passes it, one a day again.
        assert!(daily(&r, ahead + DAY, ahead + DAY - 3600)
            .unwrap()
            .is_some());
    }

    /// Seven backups and then the clock set back 10 days: no daily copy is made and pruned at each unlock, and a
    /// copy made now (Back up now, or what a restore keeps) is named newest, listed and kept.
    #[test]
    fn a_clock_set_back_keeps_every_new_copy() {
        let tmp = tempfile::tempdir().unwrap();
        let r = root(&tmp, "k");
        for d in 0..KEEP as u64 {
            daily(&r, T + d * DAY, T + d * DAY - 3600).unwrap();
        }
        let back = T - 10 * DAY;
        assert_eq!(daily(&r, back, back - 3600).unwrap(), None);
        let newest = T + 6 * DAY;
        let m = manual(&r, back, back - 3600).unwrap();
        assert_eq!(m.at, newest + 1);
        assert_eq!(list(&r).unwrap().first(), Some(&m));
        let before = restore(&r, T + DAY, back + 5).unwrap();
        assert_eq!(before.at, newest + 2);
        let at: Vec<u64> = list(&r).unwrap().iter().map(|b| b.at).collect();
        assert!(at.starts_with(&[newest + 2, newest + 1]) && at.contains(&(T + DAY)));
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
        assert_eq!(prune(&r).unwrap(), 1);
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
