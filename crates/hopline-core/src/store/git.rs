use std::collections::BTreeMap;
use std::path::{Component, Path, PathBuf};

use git2::{ErrorCode, Index, IndexEntry, IndexTime, Oid, Repository, Signature, Sort};

use super::{ChangeId, VaultStore};
use crate::{CoreError, Result};

/// A git-not-found stays `NotFound` so callers can tell "no repo / no object" from a failure.
impl From<git2::Error> for CoreError {
    fn from(e: git2::Error) -> Self {
        if e.code() == ErrorCode::NotFound {
            CoreError::NotFound(e.message().to_owned())
        } else {
            CoreError::Store(e.message().to_owned())
        }
    }
}

/// The local git repository backing one vault.
pub struct GitStore {
    repo: Repository,
}

fn oid(id: &ChangeId) -> Result<Oid> {
    Ok(Oid::from_str(&id.0)?)
}

fn cid(o: Oid) -> ChangeId {
    ChangeId(o.to_string())
}

fn ignore_not_found(r: std::result::Result<(), git2::Error>) -> Result<()> {
    match r {
        Err(e) if e.code() != ErrorCode::NotFound => Err(e.into()),
        _ => Ok(()),
    }
}

impl GitStore {
    pub fn init(root: &Path) -> Result<GitStore> {
        Ok(GitStore {
            repo: Repository::init(root)?,
        })
    }

    pub fn open(root: &Path) -> Result<GitStore> {
        Ok(GitStore {
            // NO_SEARCH: a vault nested in another repo must not commit into the parent.
            repo: Repository::open_ext(
                root,
                git2::RepositoryOpenFlags::NO_SEARCH,
                [] as [&Path; 0],
            )?,
        })
    }

    fn workdir(&self) -> Result<&Path> {
        self.repo
            .workdir()
            .ok_or_else(|| CoreError::Store("vault repo is bare".into()))
    }

    fn head_commit(&self) -> Result<Option<git2::Commit<'_>>> {
        match self.repo.head() {
            Ok(h) => Ok(Some(h.peel_to_commit()?)),
            Err(e) if e.code() == ErrorCode::UnbornBranch => Ok(None),
            Err(e) => Err(e.into()),
        }
    }

    fn tree_at(&self, id: &ChangeId) -> Result<git2::Tree<'_>> {
        Ok(self.repo.find_commit(oid(id)?)?.tree()?)
    }

    /// The commit tree is built from HEAD in a private in-memory index, so nothing else can
    /// ride along; the repo's real index is then updated for `paths` only. Without `theirs`,
    /// a tree equal to HEAD's makes no commit; with it, a merge commit is always made.
    fn commit_paths(
        &self,
        paths: &[PathBuf],
        message: &str,
        theirs: Option<&git2::Commit<'_>>,
    ) -> Result<ChangeId> {
        let r = &self.repo;
        let root = self.workdir()?;
        let parent = self.head_commit()?;
        let mut tmp = Index::new()?;
        if let Some(p) = &parent {
            tmp.read_tree(&p.tree()?)?;
        }
        for p in paths {
            let abs = root.join(p);
            if abs.symlink_metadata().is_ok() {
                let id = r.blob(&std::fs::read(&abs)?)?;
                tmp.add(&IndexEntry {
                    ctime: IndexTime::new(0, 0),
                    mtime: IndexTime::new(0, 0),
                    dev: 0,
                    ino: 0,
                    mode: 0o100644,
                    uid: 0,
                    gid: 0,
                    file_size: 0,
                    id,
                    flags: 0,
                    flags_extended: 0,
                    path: p.to_string_lossy().replace('\\', "/").into_bytes(),
                })?;
            } else {
                ignore_not_found(tmp.remove_path(p))?;
            }
        }
        let tree_id = tmp.write_tree_to(r)?;
        // Mirror the change into the real index, leaving every other entry alone.
        let mut index = r.index()?;
        // The handle caches its index; pick up anything staged externally since.
        index.read(true)?;
        for p in paths {
            if root.join(p).symlink_metadata().is_ok() {
                index.add_path(p)?;
            } else {
                ignore_not_found(index.remove_path(p))?;
            }
        }
        index.write()?;
        if theirs.is_none() {
            if let Some(p) = &parent {
                if p.tree_id() == tree_id {
                    return Ok(cid(p.id()));
                }
            }
        }
        let sig = r
            .signature()
            .or_else(|_| Signature::now("Hopline", "hopline@localhost"))?;
        let tree = r.find_tree(tree_id)?;
        let parents: Vec<_> = parent.iter().chain(theirs).collect();
        Ok(cid(r.commit(
            Some("HEAD"),
            &sig,
            &sig,
            message,
            &tree,
            &parents,
        )?))
    }
}

impl VaultStore for GitStore {
    fn head(&self) -> Result<Option<ChangeId>> {
        Ok(self.head_commit()?.map(|c| cid(c.id())))
    }

    fn commit(&mut self, paths: &[PathBuf], message: &str) -> Result<ChangeId> {
        self.commit_paths(paths, message, None)
    }

    fn commit_merge(
        &mut self,
        theirs: &ChangeId,
        files: &BTreeMap<String, Option<Vec<u8>>>,
        message: &str,
    ) -> Result<ChangeId> {
        let theirs = self.repo.find_commit(oid(theirs)?)?;
        // The paths may come from a remote: nothing may leave the vault dir.
        if let Some(bad) = files.keys().find(|p| {
            !Path::new(p)
                .components()
                .all(|c| matches!(c, Component::Normal(_)))
        }) {
            return Err(CoreError::InvalidInput(format!("bad vault path {bad:?}")));
        }
        let root = self.workdir()?.to_owned();
        for (p, bytes) in files {
            let abs = root.join(p);
            match bytes {
                Some(b) => {
                    if let Some(dir) = abs.parent() {
                        std::fs::create_dir_all(dir)?;
                    }
                    std::fs::write(&abs, b)?;
                }
                None => match std::fs::remove_file(&abs) {
                    Err(e) if e.kind() != std::io::ErrorKind::NotFound => return Err(e.into()),
                    _ => {}
                },
            }
        }
        let paths: Vec<PathBuf> = files.keys().map(PathBuf::from).collect();
        self.commit_paths(&paths, message, Some(&theirs))
    }

    fn message(&self, id: &ChangeId) -> Result<String> {
        let c = self.repo.find_commit(oid(id)?)?;
        Ok(String::from_utf8_lossy(c.message_bytes()).into_owned())
    }

    fn parents(&self, id: &ChangeId) -> Result<Vec<ChangeId>> {
        let c = self.repo.find_commit(oid(id)?)?;
        Ok(c.parent_ids().map(cid).collect())
    }

    fn time(&self, id: &ChangeId) -> Result<i64> {
        Ok(self.repo.find_commit(oid(id)?)?.time().seconds())
    }

    fn read_at(&self, id: &ChangeId, path: &str) -> Result<Option<Vec<u8>>> {
        let tree = self.tree_at(id)?;
        match tree.get_path(Path::new(path)) {
            Ok(e) => Ok(Some(self.repo.find_blob(e.id())?.content().to_vec())),
            Err(e) if e.code() == ErrorCode::NotFound => Ok(None),
            Err(e) => Err(e.into()),
        }
    }

    fn changed_paths(&self, from: Option<&ChangeId>, to: &ChangeId) -> Result<Vec<String>> {
        let old = from.map(|f| self.tree_at(f)).transpose()?;
        let diff = self
            .repo
            .diff_tree_to_tree(old.as_ref(), Some(&self.tree_at(to)?), None)?;
        Ok(diff
            .deltas()
            .filter_map(|d| d.new_file().path().or_else(|| d.old_file().path()))
            .map(|p| p.to_string_lossy().into_owned())
            .collect())
    }

    fn list_at(&self, id: &ChangeId) -> Result<Vec<String>> {
        let mut out = vec![];
        self.tree_at(id)?
            .walk(git2::TreeWalkMode::PreOrder, |dir, e| {
                if e.kind() == Some(git2::ObjectType::Blob) {
                    out.push(format!("{dir}{}", String::from_utf8_lossy(e.name_bytes())));
                }
                0
            })?;
        Ok(out)
    }

    fn merge_base(&self, a: &ChangeId, b: &ChangeId) -> Result<Option<ChangeId>> {
        match self.repo.merge_base(oid(a)?, oid(b)?) {
            Ok(o) => Ok(Some(cid(o))),
            Err(e) if e.code() == ErrorCode::NotFound => Ok(None),
            Err(e) => Err(e.into()),
        }
    }

    fn is_ancestor(&self, a: &ChangeId, b: &ChangeId) -> Result<bool> {
        let (a, b) = (oid(a)?, oid(b)?);
        Ok(a == b || self.repo.graph_descendant_of(b, a)?)
    }

    fn range(&self, from: Option<&ChangeId>, to: &ChangeId) -> Result<Vec<ChangeId>> {
        let mut w = self.repo.revwalk()?;
        w.set_sorting(Sort::TOPOLOGICAL | Sort::REVERSE)?;
        w.push(oid(to)?)?;
        if let Some(f) = from {
            w.hide(oid(f)?)?;
        }
        w.map(|o| Ok(cid(o?))).collect()
    }

    fn fast_forward(&mut self, to: &ChangeId) -> Result<()> {
        let head = self
            .head()?
            .ok_or_else(|| CoreError::Conflict("no commits to fast-forward from".into()))?;
        if !self.is_ancestor(&head, to)? {
            return Err(CoreError::Conflict(
                "cannot fast-forward: HEAD is not an ancestor".into(),
            ));
        }
        let commit = self.repo.find_commit(oid(to)?)?;
        // Safe checkout: refuses to overwrite local edits rather than losing them.
        self.repo.checkout_tree(
            commit.as_object(),
            Some(git2::build::CheckoutBuilder::new().safe()),
        )?;
        self.repo
            .head()?
            .set_target(commit.id(), "hopline: fast-forward")?;
        Ok(())
    }

    fn get_ref(&self, name: &str) -> Result<Option<ChangeId>> {
        match self.repo.find_reference(name) {
            Ok(r) => Ok(Some(cid(r.peel_to_commit()?.id()))),
            Err(e) if e.code() == ErrorCode::NotFound => Ok(None),
            Err(e) => Err(e.into()),
        }
    }

    fn set_ref(&mut self, name: &str, to: Option<&ChangeId>) -> Result<()> {
        match to {
            Some(t) => {
                self.repo.reference(name, oid(t)?, true, "hopline")?;
            }
            None => match self.repo.find_reference(name) {
                Ok(mut r) => r.delete()?,
                Err(e) if e.code() == ErrorCode::NotFound => {}
                Err(e) => return Err(e.into()),
            },
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use tempfile::TempDir;

    fn put(d: &TempDir, name: &str, text: &str) -> PathBuf {
        fs::write(d.path().join(name), text).unwrap();
        PathBuf::from(name)
    }

    fn reset_hard(s: &GitStore, to: &ChangeId) {
        let obj = s.repo.find_object(oid(to).unwrap(), None).unwrap();
        s.repo.reset(&obj, git2::ResetType::Hard, None).unwrap();
    }

    /// c1, then c2 on main; `side` is a commit on c1 reached through a ref, so HEAD (c2) and
    /// side have c1 as their merge base.
    fn diverged() -> (TempDir, GitStore, ChangeId, ChangeId, ChangeId) {
        let d = TempDir::new().unwrap();
        let mut s = GitStore::init(d.path()).unwrap();
        let c1 = s.commit(&[put(&d, "a", "1")], "c1").unwrap();
        let s1 = s.commit(&[put(&d, "side", "x")], "s1").unwrap();
        // Rewind HEAD, the index and the tree to c1, then build c2 there.
        reset_hard(&s, &c1);
        let c2 = s.commit(&[put(&d, "b", "1")], "c2").unwrap();
        (d, s, c1, c2, s1)
    }

    #[test]
    fn fast_forward_refuses_non_descendant() {
        let (d, mut s, c1, c2, s1) = diverged();
        assert!(matches!(s.fast_forward(&s1), Err(CoreError::Conflict(_))));
        assert_eq!(s.head().unwrap(), Some(c2.clone()), "head untouched");
        assert!(!d.path().join("side").exists());
        assert_eq!(s.merge_base(&c2, &s1).unwrap(), Some(c1.clone()));
        assert!(s.is_ancestor(&c1, &c2).unwrap() && !s.is_ancestor(&c2, &c1).unwrap());
        assert!(!s.is_ancestor(&c2, &s1).unwrap());
    }

    #[test]
    fn fast_forward_moves_head_tree_and_index() {
        let d = TempDir::new().unwrap();
        let mut s = GitStore::init(d.path()).unwrap();
        let c1 = s.commit(&[put(&d, "a", "1")], "c1").unwrap();
        let c2 = s.commit(&[put(&d, "b", "1")], "c2").unwrap();
        reset_hard(&s, &c1);
        assert!(!d.path().join("b").exists());
        s.fast_forward(&c2).unwrap();
        assert_eq!(s.head().unwrap(), Some(c2));
        assert_eq!(fs::read_to_string(d.path().join("b")).unwrap(), "1");
        assert!(s
            .repo
            .index()
            .unwrap()
            .get_path(Path::new("b"), 0)
            .is_some());
    }

    #[test]
    fn commit_merge_has_two_parents() {
        let (d, mut s, _c1, c2, s1) = diverged();
        let files = BTreeMap::from([
            ("side".to_string(), Some(b"x".to_vec())),
            ("deep/er".to_string(), Some(b"y".to_vec())),
            ("b".to_string(), None),
        ]);
        let m = s.commit_merge(&s1, &files, "merge").unwrap();
        assert_eq!(s.parents(&m).unwrap(), vec![c2, s1]);
        assert_eq!(s.message(&m).unwrap(), "merge");
        assert_eq!(s.head().unwrap(), Some(m.clone()));
        let mut l = s.list_at(&m).unwrap();
        l.sort();
        assert_eq!(l, vec!["a", "deep/er", "side"]);
        assert!(d.path().join("deep/er").exists() && !d.path().join("b").exists());
        let bad = BTreeMap::from([("../escape".to_string(), Some(vec![]))]);
        assert!(matches!(
            s.commit_merge(&m, &bad, "x"),
            Err(CoreError::InvalidInput(_))
        ));
    }

    #[test]
    fn refs_round_trip() {
        let d = TempDir::new().unwrap();
        let mut s = GitStore::init(d.path()).unwrap();
        let c1 = s.commit(&[put(&d, "a", "1")], "c1").unwrap();
        assert_eq!(s.get_ref("refs/hopline/x").unwrap(), None);
        s.set_ref("refs/hopline/x", Some(&c1)).unwrap();
        assert_eq!(s.get_ref("refs/hopline/x").unwrap(), Some(c1));
        s.set_ref("refs/hopline/x", None).unwrap();
        assert_eq!(s.get_ref("refs/hopline/x").unwrap(), None);
    }

    #[test]
    fn open_without_repo_is_not_found_and_user_staged_entries_survive() {
        let d = TempDir::new().unwrap();
        assert!(matches!(
            GitStore::open(d.path()),
            Err(CoreError::NotFound(_))
        ));
        let mut s = GitStore::init(d.path()).unwrap();
        put(&d, "other.txt", "x");
        let mut idx = s.repo.index().unwrap();
        idx.add_path(Path::new("other.txt")).unwrap();
        idx.write().unwrap();
        let blob = idx.get_path(Path::new("other.txt"), 0).unwrap().id;
        let c = s.commit(&[put(&d, "a", "1")], "add a").unwrap();
        let idx = GitStore::open(d.path()).unwrap().repo.index().unwrap();
        assert_eq!(idx.get_path(Path::new("other.txt"), 0).unwrap().id, blob);
        assert!(idx.get_path(Path::new("a"), 0).is_some());
        assert_eq!(s.list_at(&c).unwrap(), vec!["a"]);
    }
}
