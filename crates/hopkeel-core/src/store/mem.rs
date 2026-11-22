//! A test-only storage engine with no git in it (feature `mem-engine`): history, refs and the
//! team flag live in process memory, the working tree stays on disk (the vault reads its files
//! from there). It exists to prove that everything above [`VaultStore`] is engine-neutral.
//!
//! A store is found again through a marker file in its root (`.mem`, as git has `.git`), so
//! reopening one (as the app does per call) sees the same history, also after the directory is
//! renamed. Only roots under a prefix given to [`use_for`] use this engine; everything else stays
//! git. Change ids are `mem-<n>`, deliberately not git-shaped.
use std::any::Any;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::{Component, Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock};

use super::{ChangeId, GpgSig, VaultStore, MAX_FILE_BYTES};
use crate::{CoreError, Result};

/// One vault file set: path → bytes.
pub(crate) type Tree = BTreeMap<String, Vec<u8>>;

#[derive(Clone)]
pub(crate) struct Commit {
    pub(crate) tree: Tree,
    pub(crate) parents: Vec<ChangeId>,
    message: String,
    time: i64,
}

/// One store's history (also a mem remote's: see `sync::mem`).
#[derive(Default)]
pub(crate) struct History {
    pub(crate) commits: HashMap<ChangeId, Commit>,
    pub(crate) refs: BTreeMap<String, ChangeId>,
    head: Option<ChangeId>,
    team: bool,
}

pub(crate) type Shared = Arc<Mutex<History>>;

/// The marker naming a store's history: like `.git`, never part of a change.
const MARKER: &str = ".mem";

#[derive(Default)]
struct Registry {
    prefixes: Vec<PathBuf>,
    /// By marker contents (stores) or by path (remotes).
    stores: HashMap<String, Shared>,
}

fn registry() -> MutexGuard<'static, Registry> {
    static R: OnceLock<Mutex<Registry>> = OnceLock::new();
    R.get_or_init(Mutex::default)
        .lock()
        .unwrap_or_else(|e| e.into_inner())
}

pub(crate) fn lock(h: &Shared) -> MutexGuard<'_, History> {
    h.lock().unwrap_or_else(|e| e.into_inner())
}

/// Every store opened or made under `prefix` from now on is a mem store.
pub fn use_for(prefix: &Path) {
    registry().prefixes.push(prefix.to_owned());
}

pub(crate) fn ours(root: &Path) -> bool {
    registry().prefixes.iter().any(|p| root.starts_with(p))
}

pub(super) fn open(root: &Path) -> Option<Result<Box<dyn VaultStore>>> {
    if !ours(root) {
        return None;
    }
    let key = std::fs::read_to_string(root.join(MARKER)).ok();
    let found = key.and_then(|k| registry().stores.get(&k).cloned());
    Some(match found {
        Some(h) => Ok(Box::new(MemStore {
            root: root.to_owned(),
            h,
        })),
        None => Err(CoreError::NotFound(format!(
            "no vault history at {}",
            root.display()
        ))),
    })
}

pub(super) fn init(root: &Path) -> Option<Result<Box<dyn VaultStore>>> {
    ours(root).then(|| create(root).map(|s| Box::new(s) as Box<dyn VaultStore>))
}

/// A new, empty mem store at `root` (any root: a mem remote clones into one).
pub(crate) fn create(root: &Path) -> Result<MemStore> {
    std::fs::create_dir_all(root)?;
    let key = new_id().0;
    std::fs::write(root.join(MARKER), &key)?;
    let h = Shared::default();
    registry().stores.insert(key, h.clone());
    Ok(MemStore {
        root: root.to_owned(),
        h,
    })
}

/// A history shared by path but with no working tree: a mem remote's.
pub(crate) fn shared(at: &Path) -> Shared {
    let key = at.display().to_string();
    registry().stores.entry(key).or_default().clone()
}

fn new_id() -> ChangeId {
    static N: AtomicU64 = AtomicU64::new(1);
    ChangeId(format!("mem-{}", N.fetch_add(1, Ordering::Relaxed)))
}

fn now() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| i64::try_from(d.as_secs()).unwrap_or(i64::MAX))
}

fn not_found(id: &ChangeId) -> CoreError {
    CoreError::NotFound(format!("no change {}", id.0))
}

/// Plain relative `/` paths only, never under a `.git` name.
fn check_path(p: &str) -> Result<()> {
    let ok = !p.is_empty()
        && !p.contains('\\')
        && Path::new(p).components().all(|c| match c {
            Component::Normal(n) => {
                let n = n.to_string_lossy();
                !n.eq_ignore_ascii_case(".git") && n != MARKER
            }
            _ => false,
        });
    if ok {
        Ok(())
    } else {
        Err(CoreError::InvalidInput(format!("bad vault path {p:?}")))
    }
}

impl History {
    pub(crate) fn get(&self, id: &ChangeId) -> Result<&Commit> {
        self.commits.get(id).ok_or_else(|| not_found(id))
    }

    /// `id` and everything reachable from it.
    fn ancestors(&self, id: &ChangeId) -> Result<HashSet<ChangeId>> {
        let mut seen = HashSet::new();
        let mut todo = vec![id.clone()];
        while let Some(c) = todo.pop() {
            let parents = &self.get(&c)?.parents;
            if seen.insert(c) {
                todo.extend(parents.iter().cloned());
            }
        }
        Ok(seen)
    }

    fn tree_of(&self, id: Option<&ChangeId>) -> Result<Tree> {
        Ok(match id {
            Some(i) => self.get(i)?.tree.clone(),
            None => Tree::new(),
        })
    }

    pub(crate) fn add(
        &mut self,
        tree: Tree,
        parents: Vec<ChangeId>,
        message: &str,
        gpgsig: GpgSig<'_>,
    ) -> Result<ChangeId> {
        if let Some(sign) = gpgsig {
            // Signed like git's gpgsig: over the change's content (kept nowhere; nothing reads it).
            let mut buf = format!("{parents:?}\n{message}\n").into_bytes();
            for (p, b) in &tree {
                buf.extend_from_slice(p.as_bytes());
                buf.extend_from_slice(b);
            }
            sign(&buf)?;
        }
        let id = new_id();
        self.commits.insert(
            id.clone(),
            Commit {
                tree,
                parents,
                message: message.to_owned(),
                time: now(),
            },
        );
        Ok(id)
    }
}

/// The mem engine's [`VaultStore`].
pub struct MemStore {
    root: PathBuf,
    h: Shared,
}

impl MemStore {
    pub(crate) fn history(&self) -> &Shared {
        &self.h
    }

    fn h(&self) -> MutexGuard<'_, History> {
        lock(&self.h)
    }

    /// `tree` with `paths` taken from the working tree (a missing file is a deletion).
    fn with_paths(&self, mut tree: Tree, paths: &[PathBuf]) -> Result<Tree> {
        for p in paths {
            let rel = p.to_string_lossy().replace('\\', "/");
            check_path(&rel)?;
            match std::fs::read(self.root.join(&rel)) {
                Ok(b) => {
                    tree.insert(rel, b);
                }
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                    tree.remove(&rel);
                }
                Err(e) => return Err(e.into()),
            }
        }
        Ok(tree)
    }

    /// Make the working tree go from `old` to `new`. `safe` refuses to overwrite a local edit.
    fn checkout(&self, old: &Tree, new: &Tree, safe: bool) -> Result<()> {
        let changed: Vec<&String> = old
            .keys()
            .chain(new.keys())
            .filter(|p| old.get(*p) != new.get(*p))
            .collect();
        for p in &changed {
            check_path(p)?;
            if safe {
                let disk = std::fs::read(self.root.join(p)).ok();
                if disk.as_ref() != old.get(*p) && disk.as_ref() != new.get(*p) {
                    return Err(CoreError::Conflict(format!("{p:?} has local edits")));
                }
            }
        }
        for p in changed {
            let abs = self.root.join(p);
            match new.get(p) {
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
        Ok(())
    }
}

impl VaultStore for MemStore {
    fn as_any(&self) -> &dyn Any {
        self
    }

    fn as_any_mut(&mut self) -> &mut dyn Any {
        self
    }

    fn mark_team(&mut self) -> Result<()> {
        self.h().team = true;
        Ok(())
    }

    fn is_team(&self) -> Result<bool> {
        Ok(self.h().team)
    }

    fn oversized(&self, id: &ChangeId) -> Result<Option<String>> {
        let h = self.h();
        let c = h.get(id)?;
        let old = h.tree_of(c.parents.first())?;
        Ok(c.tree
            .iter()
            .find(|(p, b)| b.len() > MAX_FILE_BYTES && old.get(*p) != Some(b))
            .map(|(p, _)| p.clone()))
    }

    fn reset_to(&mut self, to: &ChangeId) -> Result<()> {
        let mut h = self.h();
        let new = h.tree_of(Some(to))?;
        let old = h.tree_of(h.head.as_ref())?;
        self.checkout(&old, &new, false)?;
        h.head = Some(to.clone());
        Ok(())
    }

    fn commit_root(
        &mut self,
        paths: &[PathBuf],
        message: &str,
        gpgsig: GpgSig<'_>,
    ) -> Result<ChangeId> {
        let mut h = self.h();
        let tree = self.with_paths(h.tree_of(h.head.as_ref())?, paths)?;
        let id = h.add(tree, vec![], message, gpgsig)?;
        h.head = Some(id.clone());
        Ok(id)
    }

    fn head(&self) -> Result<Option<ChangeId>> {
        Ok(self.h().head.clone())
    }

    fn commit(&mut self, paths: &[PathBuf], message: &str, gpgsig: GpgSig<'_>) -> Result<ChangeId> {
        let mut h = self.h();
        let base = h.tree_of(h.head.as_ref())?;
        let tree = self.with_paths(base.clone(), paths)?;
        if let Some(head) = &h.head {
            if tree == base {
                return Ok(head.clone());
            }
        }
        let parents = h.head.iter().cloned().collect();
        let id = h.add(tree, parents, message, gpgsig)?;
        h.head = Some(id.clone());
        Ok(id)
    }

    fn commit_empty(&mut self, message: &str, gpgsig: GpgSig<'_>) -> Result<ChangeId> {
        let mut h = self.h();
        let head = h
            .head
            .clone()
            .ok_or_else(|| CoreError::Conflict("the vault has no history yet".into()))?;
        let tree = h.tree_of(Some(&head))?;
        let id = h.add(tree, vec![head], message, gpgsig)?;
        h.head = Some(id.clone());
        Ok(id)
    }

    fn commit_merge(
        &mut self,
        theirs: &ChangeId,
        files: &BTreeMap<String, Option<Vec<u8>>>,
        message: &str,
        gpgsig: GpgSig<'_>,
    ) -> Result<ChangeId> {
        let mut h = self.h();
        h.get(theirs)?;
        for p in files.keys() {
            check_path(p)?;
        }
        let mut new = h.tree_of(h.head.as_ref())?;
        // Written over whatever the working tree holds, as git's merge commit does.
        for (p, b) in files {
            let abs = self.root.join(p);
            match b {
                Some(b) => {
                    if let Some(dir) = abs.parent() {
                        std::fs::create_dir_all(dir)?;
                    }
                    std::fs::write(&abs, b)?;
                    new.insert(p.clone(), b.clone());
                }
                None => {
                    match std::fs::remove_file(&abs) {
                        Err(e) if e.kind() != std::io::ErrorKind::NotFound => return Err(e.into()),
                        _ => {}
                    }
                    new.remove(p);
                }
            }
        }
        let parents = h.head.iter().cloned().chain([theirs.clone()]).collect();
        let id = h.add(new, parents, message, gpgsig)?;
        h.head = Some(id.clone());
        Ok(id)
    }

    fn message(&self, id: &ChangeId) -> Result<String> {
        Ok(self.h().get(id)?.message.clone())
    }

    fn parents(&self, id: &ChangeId) -> Result<Vec<ChangeId>> {
        Ok(self.h().get(id)?.parents.clone())
    }

    fn time(&self, id: &ChangeId) -> Result<i64> {
        Ok(self.h().get(id)?.time)
    }

    fn read_at(&self, id: &ChangeId, path: &str) -> Result<Option<Vec<u8>>> {
        match self.h().get(id)?.tree.get(path) {
            Some(b) if b.len() > MAX_FILE_BYTES => Err(CoreError::InvalidInput(format!(
                "{path:?} is larger than a vault file may be"
            ))),
            b => Ok(b.cloned()),
        }
    }

    fn changed_paths(&self, from: Option<&ChangeId>, to: &ChangeId) -> Result<Vec<String>> {
        let h = self.h();
        let old = h.tree_of(from)?;
        let new = h.tree_of(Some(to))?;
        let mut out: Vec<String> = old
            .keys()
            .chain(new.keys())
            .filter(|p| old.get(*p) != new.get(*p))
            .cloned()
            .collect();
        out.sort();
        out.dedup();
        Ok(out)
    }

    fn list_at(&self, id: &ChangeId) -> Result<Vec<String>> {
        Ok(self.h().get(id)?.tree.keys().cloned().collect())
    }

    fn merge_base(&self, a: &ChangeId, b: &ChangeId) -> Result<Option<ChangeId>> {
        let h = self.h();
        let of_a = h.ancestors(a)?;
        // Nearest first: a breadth-first walk back from `b`.
        let mut queue = std::collections::VecDeque::from([b.clone()]);
        let mut seen = HashSet::new();
        while let Some(c) = queue.pop_front() {
            if of_a.contains(&c) {
                return Ok(Some(c));
            }
            if seen.insert(c.clone()) {
                queue.extend(h.get(&c)?.parents.iter().cloned());
            }
        }
        Ok(None)
    }

    fn is_ancestor(&self, a: &ChangeId, b: &ChangeId) -> Result<bool> {
        let h = self.h();
        h.get(a)?;
        Ok(h.ancestors(b)?.contains(a))
    }

    fn range(&self, from: Option<&ChangeId>, to: &ChangeId) -> Result<Vec<ChangeId>> {
        let h = self.h();
        let hide = match from {
            Some(f) => h.ancestors(f)?,
            None => HashSet::new(),
        };
        // Depth-first, parents before children.
        let mut out = vec![];
        let mut done = HashSet::new();
        let mut stack = vec![(to.clone(), false)];
        while let Some((c, expanded)) = stack.pop() {
            if hide.contains(&c) || done.contains(&c) {
                continue;
            }
            if expanded {
                done.insert(c.clone());
                out.push(c);
            } else {
                stack.push((c.clone(), true));
                for p in h.get(&c)?.parents.iter().rev() {
                    stack.push((p.clone(), false));
                }
            }
        }
        Ok(out)
    }

    fn fast_forward(&mut self, to: &ChangeId) -> Result<()> {
        let mut h = self.h();
        if let Some(head) = &h.head {
            if !h.ancestors(to)?.contains(head) {
                return Err(CoreError::Conflict(
                    "cannot fast-forward: HEAD is not an ancestor".into(),
                ));
            }
        }
        let new = h.tree_of(Some(to))?;
        let old = h.tree_of(h.head.as_ref())?;
        self.checkout(&old, &new, true)?;
        h.head = Some(to.clone());
        Ok(())
    }

    fn get_ref(&self, name: &str) -> Result<Option<ChangeId>> {
        Ok(self.h().refs.get(name).cloned())
    }

    fn refs_under(&self, prefix: &str) -> Result<Vec<(String, ChangeId)>> {
        Ok(self
            .h()
            .refs
            .iter()
            .filter(|(n, _)| n.starts_with(prefix))
            .map(|(n, c)| (n.clone(), c.clone()))
            .collect())
    }

    fn set_ref(&mut self, name: &str, to: Option<&ChangeId>) -> Result<()> {
        let mut h = self.h();
        match to {
            Some(c) => {
                h.get(c)?;
                h.refs.insert(name.to_owned(), c.clone());
            }
            None => {
                h.refs.remove(name);
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mem_store_commits_reopens_and_fast_forwards() {
        let d = tempfile::TempDir::new().unwrap();
        use_for(d.path());
        let root = d.path().join("v");
        let mut s = super::super::init(&root).unwrap();
        std::fs::write(root.join("a"), "1").unwrap();
        let c1 = s.commit(&["a".into()], "c1", None).unwrap();
        assert!(c1.0.starts_with("mem-"), "not git-shaped: {}", c1.0);
        assert_eq!(s.commit(&["a".into()], "same", None).unwrap(), c1, "no-op");
        std::fs::write(root.join("b"), "2").unwrap();
        let c2 = s.commit(&["b".into()], "c2", None).unwrap();
        let mut again = super::super::open(&root).unwrap();
        assert_eq!(again.head().unwrap(), Some(c2.clone()), "found by path");
        assert_eq!(
            again.range(None, &c2).unwrap(),
            vec![c1.clone(), c2.clone()]
        );
        assert_eq!(again.changed_paths(Some(&c1), &c2).unwrap(), vec!["b"]);
        again.reset_to(&c1).unwrap();
        assert!(!root.join("b").exists());
        again.fast_forward(&c2).unwrap();
        assert_eq!(std::fs::read_to_string(root.join("b")).unwrap(), "2");
        assert!(again.fast_forward(&c1).is_err(), "not a descendant");
        assert!(matches!(
            super::super::open(&d.path().join("none")),
            Err(CoreError::NotFound(_))
        ));
    }
}
