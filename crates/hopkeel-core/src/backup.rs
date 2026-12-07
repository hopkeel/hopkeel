//! Daily backups (owner SS-R3): copies of Hopkeel's data folder kept inside it, in `backups/<unix seconds>`.
//! One is made at each day's first unlock and by Back up now; the newest [`KEEP`] are kept. A copy holds
//! everything but `backups/` itself, keys as they are on disk (locked by the passphrase).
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

/// Copies `from` into the new folder `to`, file by file (permissions kept, links skipped), leaving out `skip`
/// at the top.
fn copy_tree(from: &Path, to: &Path, skip: Option<&str>) -> Result<()> {
    std::fs::create_dir(to)?;
    std::fs::set_permissions(to, std::fs::metadata(from)?.permissions())?;
    for e in std::fs::read_dir(from)? {
        let e = e?;
        if skip.is_some_and(|s| e.file_name() == s) {
            continue;
        }
        let t = e.file_type()?;
        let dest = to.join(e.file_name());
        if t.is_dir() {
            copy_tree(&e.path(), &dest, None)?;
        } else if t.is_file() {
            std::fs::copy(e.path(), &dest)?;
        }
    }
    Ok(())
}

/// Makes `backups/` (owner-only on unix: it holds key files).
fn make_dir(root: &Path) -> Result<()> {
    let d = dir(root);
    if d.is_dir() {
        return Ok(());
    }
    let mut b = std::fs::DirBuilder::new();
    b.recursive(false);
    #[cfg(unix)]
    std::os::unix::fs::DirBuilderExt::mode(&mut b, 0o700);
    b.create(&d)?;
    Ok(())
}

/// The first free backup name from `now` on. Never after the newest: a backup dated ahead by a wrong clock must not
/// pull every later one ahead with it.
fn free_at(root: &Path, now: u64) -> u64 {
    let mut at = now;
    while dir(root).join(at.to_string()).exists() {
        at += 1;
    }
    at
}

/// A backup of `root` now (a later second if that name is taken).
pub fn take(root: &Path, now: u64) -> Result<Backup> {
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
    if let Err(e) = copy_tree(root, &partial, Some(DIR)) {
        let _ = std::fs::remove_dir_all(&partial);
        return Err(e);
    }
    let path = dir(root).join(at.to_string());
    // Only a whole copy gets a name `list` sees.
    std::fs::rename(&partial, &path)?;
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

/// The day's backup: taken when none was made from `day_start` (the local day's first second) up to `now`, then
/// the old ones pruned. `None` when today's exists.
pub fn daily(root: &Path, now: u64, day_start: u64) -> Result<Option<Backup>> {
    if list(root)?
        .iter()
        .any(|b| (day_start..=now).contains(&b.at))
    {
        return Ok(None);
    }
    let b = take(root, now)?;
    prune(root)?;
    Ok(Some(b))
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
    if let Err(e) = copy_tree(&chosen.path, &partial, None) {
        let _ = std::fs::remove_dir_all(&partial);
        return Err(e);
    }
    std::fs::rename(&partial, &staged)?;
    Ok(())
}

/// Steps 2 to 4, renames only. One refused (on Windows, a file held open) puts back what moved, as a start would,
/// and drops what was staged.
pub fn swap(root: &Path, now: u64) -> Result<Backup> {
    let staged = beside(root, ".restoring")?;
    let before_at = free_at(root, now);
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
        let a = take(&r, T).unwrap();
        let b = take(&r, T).unwrap();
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

    /// One unlock with the clock 30 days ahead makes one backup dated then; the days after, with the clock right,
    /// still back up once a day and lose nothing but what the count of 7 drops.
    #[test]
    fn a_clock_thirty_days_ahead_once_takes_one_backup_and_wipes_nothing() {
        let tmp = tempfile::tempdir().unwrap();
        let r = root(&tmp, "k");
        for d in 0..3 {
            daily(&r, T + d * DAY, T + d * DAY - 3600).unwrap();
        }
        let ahead = T + 33 * DAY;
        assert!(daily(&r, ahead, ahead - 3600).unwrap().is_some());
        for unlock in 0..20 {
            let now = T + 3 * DAY + unlock * 60;
            let made = daily(&r, now, T + 3 * DAY - 3600).unwrap();
            assert_eq!(made.is_some(), unlock == 0, "one a day, not one an unlock");
        }
        let at: Vec<u64> = list(&r).unwrap().iter().map(|b| b.at).collect();
        assert_eq!(at, vec![ahead, T + 3 * DAY, T + 2 * DAY, T + DAY, T]);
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
            take(&r, T + d).unwrap();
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
        let old = take(&r, T).unwrap();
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
        take(&r, T).unwrap();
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
            let b = take(&r, T).unwrap();
            std::fs::write(r.join("device/device.age"), "now").unwrap();
            let staged = beside(&r, ".restoring").unwrap();
            let partial = beside(&r, ".restoring-partial").unwrap();
            copy_tree(&b.path, &partial, None).unwrap();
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
