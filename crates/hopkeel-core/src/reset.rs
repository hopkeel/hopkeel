//! Reset this computer (owner SS-R2): Hopkeel's data folder is set aside beside itself, never deleted at
//! once. A set-aside folder is `<root>.reset-<unix seconds>`; Undo puts the newest back, and folders older
//! than [`KEEP_SECS`] are deleted at start, and only once a later start agrees (see [`sweep`]).

use std::path::{Path, PathBuf};

use crate::error::{CoreError, Result};

/// How long a reset can be undone: 7 days.
pub const KEEP_SECS: u64 = 7 * 24 * 60 * 60;
const TAG: &str = ".reset-";
/// Only a copy holding the device key is a reset's data; anything else set aside (an Undo's empty setup) is not
/// offered.
const KEY_FILE: &str = "device/device.age";
/// Inside a copy past its 7 days: when a start first found it so. It is deleted only at a start a day later.
const SEEN: &str = ".expired-seen";
/// How long the clock must keep agreeing that a copy is past its 7 days before it is deleted.
const CONFIRM_SECS: u64 = 24 * 60 * 60;

/// A data folder set aside by a reset, and when.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SetAside {
    pub path: PathBuf,
    /// Unix seconds.
    pub at: u64,
}

/// The folder holding `root`, and the name prefix its set-aside copies share.
fn parts(root: &Path) -> Result<(&Path, String)> {
    match (root.parent(), root.file_name().and_then(|n| n.to_str())) {
        (Some(dir), Some(name)) => Ok((dir, format!("{name}{TAG}"))),
        _ => Err(CoreError::InvalidInput(format!(
            "no folder to reset beside: {}",
            root.display()
        ))),
    }
}

/// Moves `root` aside as `<root>.reset-<now>` (a later second if that name is taken) and returns where.
pub fn set_aside(root: &Path, now: u64) -> Result<PathBuf> {
    let (dir, prefix) = parts(root)?;
    if !root.is_dir() {
        return Err(CoreError::NotFound(format!(
            "nothing to reset: {}",
            root.display()
        )));
    }
    let mut at = now;
    loop {
        let to = dir.join(format!("{prefix}{at}"));
        if !to.exists() {
            // A rename, never a copy: on the same disk it is all or nothing.
            std::fs::rename(root, &to)?;
            return Ok(to);
        }
        at += 1;
    }
}

/// Every set-aside copy of `root`, newest first.
pub fn list(root: &Path) -> Result<Vec<SetAside>> {
    let (dir, prefix) = parts(root)?;
    let mut out = vec![];
    let entries = match std::fs::read_dir(dir) {
        Ok(e) => e,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(out),
        Err(e) => return Err(e.into()),
    };
    for e in entries {
        let e = e?;
        let Some(at) = e
            .file_name()
            .to_str()
            .and_then(|n| n.strip_prefix(&prefix))
            .and_then(|s| s.parse::<u64>().ok())
        else {
            continue;
        };
        if e.file_type()?.is_dir() {
            out.push(SetAside { path: e.path(), at });
        }
    }
    out.sort_by_key(|s| std::cmp::Reverse(s.at));
    Ok(out)
}

/// The copy Undo would put back: the newest one still inside its 7 days that holds a device key.
pub fn latest(root: &Path, now: u64) -> Result<Option<SetAside>> {
    Ok(list(root)?
        .into_iter()
        .find(|s| s.at.saturating_add(KEEP_SECS) > now && s.path.join(KEY_FILE).is_file()))
}

/// Deletes the copies past their 7 days; returns how many. A copy is deleted only when two starts at least a day
/// apart both find it past its 7 days, and never while any copy is dated after `now` (the clock went back): one
/// wrong clock at one start (a dead battery, a resumed VM, a wrong date) deletes nothing. One that can't be deleted
/// is left for the next start.
pub fn sweep(root: &Path, now: u64) -> Result<usize> {
    let copies = list(root)?;
    if copies.iter().any(|s| s.at > now) {
        return Ok(0);
    }
    let mut gone = 0;
    for s in copies {
        let seen = s.path.join(SEEN);
        if s.at.saturating_add(KEEP_SECS) > now {
            // Not past 7 days by this clock: a note says a wrong clock was here before. Forget it.
            let _ = std::fs::remove_file(&seen);
            continue;
        }
        let first = std::fs::read_to_string(&seen)
            .ok()
            .and_then(|t| t.trim().parse::<u64>().ok())
            .filter(|&t| t <= now);
        match first {
            Some(t) if now >= t.saturating_add(CONFIRM_SECS) => {
                if std::fs::remove_dir_all(&s.path).is_ok() {
                    gone += 1;
                }
            }
            Some(_) => {}
            // First sighting, or the clock went back since: start counting from now.
            None => {
                let _ = std::fs::write(&seen, now.to_string());
            }
        }
    }
    Ok(gone)
}

/// Puts `aside` back as `root`. Anything made at `root` since the reset is set aside in turn, so Undo loses nothing.
pub fn undo(root: &Path, aside: &SetAside, now: u64) -> Result<()> {
    let (_, prefix) = parts(root)?;
    let ours = aside.path.parent() == root.parent()
        && aside
            .path
            .file_name()
            .and_then(|n| n.to_str())
            .is_some_and(|n| n.strip_prefix(&prefix) == Some(&aside.at.to_string()));
    if !ours || !aside.path.is_dir() {
        return Err(CoreError::NotFound(
            "that reset can no longer be undone".into(),
        ));
    }
    if root.exists() {
        set_aside(root, now.max(aside.at.saturating_add(1)))?;
    }
    std::fs::rename(&aside.path, root)?;
    let _ = std::fs::remove_file(root.join(SEEN));
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn data(t: &tempfile::TempDir) -> PathBuf {
        let root = t.path().join("hopkeel");
        std::fs::create_dir_all(root.join("device")).unwrap();
        std::fs::write(root.join("device/device.age"), b"key").unwrap();
        root
    }

    #[test]
    fn reset_moves_the_folder_aside_and_undo_puts_it_back() {
        let t = tempfile::tempdir().unwrap();
        let root = data(&t);
        let to = set_aside(&root, 1_000).unwrap();
        assert!(!root.exists());
        assert_eq!(std::fs::read(to.join("device/device.age")).unwrap(), b"key");
        let s = latest(&root, 2_000).unwrap().unwrap();
        assert_eq!(
            s,
            SetAside {
                path: to,
                at: 1_000
            }
        );
        undo(&root, &s, 2_000).unwrap();
        assert_eq!(
            std::fs::read(root.join("device/device.age")).unwrap(),
            b"key"
        );
        assert!(list(&root).unwrap().is_empty());
    }

    #[test]
    fn undo_sets_aside_what_was_made_since_and_loses_nothing() {
        let t = tempfile::tempdir().unwrap();
        let root = data(&t);
        set_aside(&root, 1_000).unwrap();
        std::fs::create_dir_all(&root).unwrap();
        std::fs::write(root.join("new.txt"), b"since").unwrap();
        let s = latest(&root, 1_000).unwrap().unwrap();
        undo(&root, &s, 1_000).unwrap();
        assert!(root.join("device/device.age").exists());
        let rest = list(&root).unwrap();
        assert_eq!(rest.len(), 1);
        assert_eq!(
            std::fs::read(rest[0].path.join("new.txt")).unwrap(),
            b"since"
        );
    }

    #[test]
    fn copies_past_seven_days_are_swept_and_no_longer_offered() {
        let t = tempfile::tempdir().unwrap();
        let root = data(&t);
        let old = set_aside(&root, 1_000).unwrap();
        let now = 1_000 + KEEP_SECS;
        assert_eq!(latest(&root, now).unwrap(), None);
        std::fs::create_dir_all(&root).unwrap();
        let young = set_aside(&root, now - 10).unwrap();
        // Unrelated neighbours are never touched.
        std::fs::create_dir_all(t.path().join("hopkeel.reset-notanumber")).unwrap();
        std::fs::create_dir_all(t.path().join("other.reset-5")).unwrap();
        assert_eq!(
            sweep(&root, now).unwrap(),
            0,
            "the first start past 7 days only notes it"
        );
        assert!(old.exists());
        assert_eq!(sweep(&root, now + CONFIRM_SECS - 1).unwrap(), 0);
        assert_eq!(
            sweep(&root, now + CONFIRM_SECS).unwrap(),
            1,
            "a start a day later agrees"
        );
        assert!(!old.exists());
        assert!(young.exists());
        assert!(t.path().join("hopkeel.reset-notanumber").exists());
        assert!(t.path().join("other.reset-5").exists());
    }

    #[test]
    fn two_resets_in_one_second_keep_both() {
        let t = tempfile::tempdir().unwrap();
        let root = data(&t);
        let a = set_aside(&root, 7).unwrap();
        std::fs::create_dir_all(&root).unwrap();
        let b = set_aside(&root, 7).unwrap();
        assert_ne!(a, b);
        assert_eq!(list(&root).unwrap().len(), 2);
    }

    #[test]
    fn undo_refuses_a_folder_that_is_not_a_reset_of_this_root() {
        let t = tempfile::tempdir().unwrap();
        let root = data(&t);
        let stray = SetAside {
            path: t.path().join("elsewhere"),
            at: 1,
        };
        std::fs::create_dir_all(&stray.path).unwrap();
        assert!(undo(&root, &stray, 2).is_err());
        assert!(root.join("device/device.age").exists());
    }

    #[test]
    fn a_clock_thirty_days_ahead_deletes_nothing_and_going_back_starts_again() {
        let t = tempfile::tempdir().unwrap();
        let root = data(&t);
        let real = 1_000_000;
        let copy = set_aside(&root, real).unwrap();
        let ahead = real + 30 * 24 * 60 * 60;
        assert_eq!(
            sweep(&root, ahead).unwrap(),
            0,
            "one start with a wrong clock deletes nothing"
        );
        assert!(copy.exists());
        // The clock is put right: the note from the future no longer counts.
        assert_eq!(sweep(&root, real + 60).unwrap(), 0);
        assert_eq!(
            sweep(&root, ahead + CONFIRM_SECS).unwrap(),
            0,
            "counting started again at the right time"
        );
        assert!(copy.exists());
        assert!(
            latest(&root, real + 60).unwrap().is_some(),
            "still offered for Undo"
        );
    }

    #[test]
    fn nothing_is_swept_while_a_copy_is_dated_after_now() {
        let t = tempfile::tempdir().unwrap();
        let root = data(&t);
        let old = set_aside(&root, 1_000).unwrap();
        std::fs::create_dir_all(&root).unwrap();
        set_aside(&root, 5 * KEEP_SECS).unwrap();
        // The clock went back below the newest copy: no deletion can be trusted.
        for now in [2 * KEEP_SECS, 2 * KEEP_SECS + CONFIRM_SECS] {
            assert_eq!(sweep(&root, now).unwrap(), 0);
        }
        assert!(old.exists());
    }

    #[test]
    fn an_undo_cut_short_between_its_two_moves_still_offers_the_real_data() {
        let t = tempfile::tempdir().unwrap();
        let root = data(&t);
        let real = set_aside(&root, 1_000).unwrap();
        // Set up again partly, then Undo's first move ran and the app stopped before its second.
        std::fs::create_dir_all(&root).unwrap();
        std::fs::write(root.join("vaults.toml"), b"").unwrap();
        set_aside(&root, 1_001).unwrap();
        assert!(!root.exists());
        let s = latest(&root, 1_002).unwrap().unwrap();
        assert_eq!(
            s.path, real,
            "the copy without a device key is never offered"
        );
        undo(&root, &s, 1_002).unwrap();
        assert!(root.join("device/device.age").exists());
    }
}
