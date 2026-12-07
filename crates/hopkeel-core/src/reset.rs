//! Reset this computer (owner SS-R2): Hopkeel's data folder is set aside beside itself, never deleted at
//! once. A set-aside folder is `<root>.reset-<unix seconds>`; Undo puts the newest back, and folders older
//! than [`KEEP_SECS`] are deleted at start.

use std::path::{Path, PathBuf};

use crate::error::{CoreError, Result};

/// How long a reset can be undone: 7 days.
pub const KEEP_SECS: u64 = 7 * 24 * 60 * 60;
const TAG: &str = ".reset-";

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

/// The copy Undo would put back: the newest one still inside its 7 days.
pub fn latest(root: &Path, now: u64) -> Result<Option<SetAside>> {
    Ok(list(root)?
        .into_iter()
        .find(|s| s.at.saturating_add(KEEP_SECS) > now))
}

/// Deletes the copies past their 7 days; returns how many. One that can't be deleted is left for the next start.
pub fn sweep(root: &Path, now: u64) -> Result<usize> {
    let mut gone = 0;
    for s in list(root)? {
        if s.at.saturating_add(KEEP_SECS) <= now && std::fs::remove_dir_all(&s.path).is_ok() {
            gone += 1;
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
        assert_eq!(sweep(&root, now).unwrap(), 1);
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
}
