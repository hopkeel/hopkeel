use std::collections::BTreeMap;
use std::path::{Component, Path, PathBuf};

use git2::{ErrorCode, Index, IndexEntry, IndexTime, Oid, Repository, Signature, Sort};

use super::{ChangeId, GpgSig, VaultStore, MAX_FILE_BYTES};
use crate::{CoreError, Result};

/// A git-not-found stays `NotFound` so callers can tell "no repo / no object" from a failure.
impl From<git2::Error> for CoreError {
    fn from(e: git2::Error) -> Self {
        if e.code() == ErrorCode::NotFound {
            CoreError::NotFound(format!(
                "the vault's history doesn't hold it ({})",
                e.message()
            ))
        } else {
            CoreError::Store(e.message().to_owned())
        }
    }
}

/// The git config key marking a team vault's repo (device-local).
const TEAM_KEY: &str = "hopkeel.team";

/// The local git repository backing one vault.
pub struct GitStore {
    repo: Repository,
}

/// The git engine judges its own ids: exactly 40 lowercase hex digits. libgit2 alone would also
/// take a short or upper-case form and name a real commit under a second spelling.
pub(crate) fn oid(id: &ChangeId) -> Result<Oid> {
    let s = &id.0;
    if s.len() != 40 || !s.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f')) {
        return Err(CoreError::InvalidInput("not a change id".into()));
    }
    Ok(Oid::from_str(s)?)
}

fn cid(o: Oid) -> ChangeId {
    ChangeId(o.to_string())
}

/// Vault paths are plain relative `/`-separated names: no `.`/`..`/absolute parts, and
/// nothing that git or a filesystem could read as its own `.git` directory (case, NTFS
/// short names and trailing dots/spaces, ignorable unicode as HFS+ folds them, streams).
fn check_path(p: &str) -> Result<()> {
    let bad = || CoreError::InvalidInput(format!("bad vault path {p:?}"));
    if p.is_empty() || p.contains(['\\', ':']) {
        return Err(bad());
    }
    for c in Path::new(p).components() {
        let Component::Normal(n) = c else {
            return Err(bad());
        };
        let n: String = n
            .to_string_lossy()
            .chars()
            .filter(|c| {
                !matches!(*c, '\u{200c}'..='\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{206a}'..='\u{206f}' | '\u{feff}')
            })
            .collect::<String>()
            .to_lowercase();
        let n = n.trim_end_matches(['.', ' ']);
        let short = n
            .strip_prefix("git~")
            .is_some_and(|d| !d.is_empty() && d.bytes().all(|b| b.is_ascii_digit()));
        if n == ".git" || short {
            return Err(bad());
        }
    }
    Ok(())
}

/// Refuse when `rel` or any existing directory above it (below `root`) is a symlink, so a
/// write or delete can never be redirected out of the vault.
fn no_symlinks(root: &Path, rel: &str) -> Result<()> {
    let mut cur = root.to_owned();
    for c in Path::new(rel).components() {
        cur.push(c);
        match cur.symlink_metadata() {
            Ok(m) if m.file_type().is_symlink() => {
                return Err(CoreError::InvalidInput(format!(
                    "{rel:?} passes through a symlink"
                )))
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => break,
            Err(e) => return Err(e.into()),
            Ok(_) => {}
        }
    }
    Ok(())
}

fn ignore_not_found(r: std::result::Result<(), git2::Error>) -> Result<()> {
    match r {
        Err(e) if e.code() != ErrorCode::NotFound => Err(e.into()),
        _ => Ok(()),
    }
}

/// Vault files are bytes, never text: no line-ending or keyword conversion on checkout, reset or
/// staging, whatever the user's git config says (Git for Windows sets `core.autocrlf=true`
/// system-wide). Repo attributes outrank every config level and any in-tree `.gitattributes`.
const NO_CONVERSION: &str = "* -text -ident\n";

fn without_conversion(repo: Repository) -> GitStore {
    // Best effort: a repo whose `.git` can't be written can't be checked out or committed to
    // either, and a read-only vault must still open for reading.
    let file = repo.path().join("info").join("attributes");
    // Unreadable (not UTF-8, no permission): left alone rather than overwritten.
    let now = match std::fs::read_to_string(&file) {
        Ok(t) => Some(t),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Some(String::new()),
        Err(_) => None,
    };
    if let Some(now) = now.filter(|t| !t.lines().any(|l| l.trim() == NO_CONVERSION.trim())) {
        let sep = if now.is_empty() || now.ends_with('\n') {
            ""
        } else {
            "\n"
        };
        let _ = std::fs::create_dir_all(repo.path().join("info"))
            .and_then(|()| std::fs::write(&file, format!("{now}{sep}{NO_CONVERSION}")));
    }
    GitStore { repo }
}

impl GitStore {
    pub fn init(root: &Path) -> Result<GitStore> {
        Ok(without_conversion(Repository::init(root)?))
    }

    pub fn open(root: &Path) -> Result<GitStore> {
        // NO_SEARCH: a vault nested in another repo must not commit into the parent.
        Ok(without_conversion(Repository::open_ext(
            root,
            git2::RepositoryOpenFlags::NO_SEARCH,
            [] as [&Path; 0],
        )?))
    }

    fn object_size(&self, id: Oid) -> Result<usize> {
        Ok(self.repo.odb()?.read_header(id)?.0)
    }

    /// The first file over [`MAX_FILE_BYTES`] that `id` adds or changes against its first parent
    /// (every file, for a root), checked from object headers without inflating anything.
    fn oversized_git(&self, id: &ChangeId) -> Result<Option<String>> {
        let c = self.repo.find_commit(oid(id)?)?;
        let old = match c.parent_ids().next() {
            Some(p) => Some(self.repo.find_commit(p)?.tree()?),
            None => None,
        };
        let diff = self
            .repo
            .diff_tree_to_tree(old.as_ref(), Some(&c.tree()?), None)?;
        for d in diff.deltas().filter(|d| d.status() != git2::Delta::Deleted) {
            let f = d.new_file();
            if f.mode() != git2::FileMode::Tree && self.object_size(f.id())? > MAX_FILE_BYTES {
                let path = f.path().map(|p| p.to_string_lossy().into_owned());
                return Ok(Some(path.unwrap_or_default()));
            }
        }
        Ok(None)
    }

    /// Mark this repo, device-locally (its git config, never committed), as a team vault's.
    fn mark_team_git(&self) -> Result<()> {
        let mut c = self.repo.config()?.open_level(git2::ConfigLevel::Local)?;
        Ok(c.set_bool(TEAM_KEY, true)?)
    }

    /// Whether `mark_team` was called on this repo.
    fn is_team_git(&self) -> Result<bool> {
        // The repo's own config only: a global or system setting never marks a vault.
        let c = self.repo.config()?.open_level(git2::ConfigLevel::Local)?;
        match c.get_bool(TEAM_KEY) {
            Ok(b) => Ok(b),
            Err(e) if e.code() == ErrorCode::NotFound => Ok(false),
            Err(e) => Err(e.into()),
        }
    }

    /// The repository itself, for the sync transports (`crate::sync`).
    pub(crate) fn repo(&self) -> &Repository {
        &self.repo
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

    /// Vault files are regular files: never materialise a symlink or submodule, or anything
    /// under a `.git` name, from a tree that may have come from a remote.
    fn check_checkout(&self, old: Option<&git2::Tree<'_>>, new: &git2::Tree<'_>) -> Result<()> {
        let diff = self.repo.diff_tree_to_tree(old, Some(new), None)?;
        for d in diff.deltas().filter(|d| d.status() != git2::Delta::Deleted) {
            let f = d.new_file();
            let path = f
                .path()
                .map(|p| p.to_string_lossy().into_owned())
                .unwrap_or_default();
            check_path(&path)?;
            if matches!(f.mode(), git2::FileMode::Link | git2::FileMode::Commit) {
                return Err(CoreError::InvalidInput(format!(
                    "refusing {path:?}: not a regular file"
                )));
            }
        }
        Ok(())
    }

    /// Move HEAD, the index and the working tree to `to`, whatever HEAD was: local changes on
    /// the branch are dropped, so the caller keeps a ref to them first. Same path checks as
    /// `fast_forward`.
    fn reset_to_git(&mut self, to: &ChangeId) -> Result<()> {
        let commit = self.repo.find_commit(oid(to)?)?;
        let old = self.head()?.map(|h| self.tree_at(&h)).transpose()?;
        self.check_checkout(old.as_ref(), &commit.tree()?)?;
        self.repo
            .reset(commit.as_object(), git2::ResetType::Hard, None)?;
        Ok(())
    }

    /// The commit tree is built from HEAD in a private in-memory index, so nothing else can
    /// ride along; the repo's real index is then updated for `paths` only. Without `theirs`,
    /// a tree equal to HEAD's makes no commit; with it, a merge commit is always made.
    /// A new history (recovery re-genesis): a parentless commit of HEAD's tree with `paths`
    /// taken from the working tree, and the branch HEAD names moved onto it whatever it held. The
    /// caller keeps a ref to the old history first.
    fn commit_root_git(
        &mut self,
        paths: &[PathBuf],
        message: &str,
        gpgsig: GpgSig<'_>,
    ) -> Result<ChangeId> {
        self.commit_inner(paths, message, None, gpgsig, true, false)
    }

    fn commit_paths(
        &self,
        paths: &[PathBuf],
        message: &str,
        theirs: Option<&git2::Commit<'_>>,
        gpgsig: GpgSig<'_>,
    ) -> Result<ChangeId> {
        self.commit_inner(paths, message, theirs, gpgsig, false, false)
    }

    fn commit_inner(
        &self,
        paths: &[PathBuf],
        message: &str,
        theirs: Option<&git2::Commit<'_>>,
        gpgsig: GpgSig<'_>,
        orphan: bool,
        empty: bool,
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
        if theirs.is_none() && !orphan && !empty {
            if let Some(p) = &parent {
                if p.tree_id() == tree_id {
                    return Ok(cid(p.id()));
                }
            }
        }
        let sig = hopkeel_signature()?;
        let tree = r.find_tree(tree_id)?;
        let parents: Vec<_> = if orphan {
            vec![]
        } else {
            parent.iter().chain(theirs).collect()
        };
        if orphan {
            let id = match gpgsig {
                None => r.commit(None, &sig, &sig, message, &tree, &[])?,
                Some(sign) => {
                    let buf = r.commit_create_buffer(&sig, &sig, message, &tree, &[])?;
                    let signature = sign(&buf)?;
                    r.commit_signed(buf.as_str()?, signature.trim_end(), Some("gpgsig"))?
                }
            };
            let head = r.find_reference("HEAD")?;
            match head.symbolic_target()? {
                Some(branch) => {
                    r.reference(branch, id, true, "hopkeel: new history")?;
                }
                None => r.set_head_detached(id)?,
            }
            return Ok(cid(id));
        }
        let Some(sign) = gpgsig else {
            return Ok(cid(r.commit(
                Some("HEAD"),
                &sig,
                &sig,
                message,
                &tree,
                &parents,
            )?));
        };
        let buf = r.commit_create_buffer(&sig, &sig, message, &tree, &parents)?;
        let text = buf.as_str()?;
        let signature = sign(&buf)?;
        let id = r.commit_signed(text, signature.trim_end(), Some("gpgsig"))?;
        // commit_signed writes only the object: move the branch HEAD names, as `commit` would,
        // and only if it still points at the parent we built on.
        let head = r.find_reference("HEAD")?;
        match (head.symbolic_target()?, &parent) {
            (Some(branch), Some(p)) => {
                r.reference_matching(branch, id, true, p.id(), "hopkeel: commit")?;
            }
            (Some(branch), None) => {
                r.reference(branch, id, false, "hopkeel: commit")?;
            }
            (None, _) => r.set_head_detached(id)?,
        }
        Ok(cid(id))
    }
}

impl VaultStore for GitStore {
    fn as_any(&self) -> &dyn std::any::Any {
        self
    }

    fn as_any_mut(&mut self) -> &mut dyn std::any::Any {
        self
    }

    fn mark_team(&mut self) -> Result<()> {
        self.mark_team_git()
    }

    fn is_team(&self) -> Result<bool> {
        self.is_team_git()
    }

    fn oversized(&self, id: &ChangeId) -> Result<Option<String>> {
        self.oversized_git(id)
    }

    fn reset_to(&mut self, to: &ChangeId) -> Result<()> {
        self.reset_to_git(to)
    }

    fn commit_root(
        &mut self,
        paths: &[PathBuf],
        message: &str,
        gpgsig: GpgSig<'_>,
    ) -> Result<ChangeId> {
        self.commit_root_git(paths, message, gpgsig)
    }

    fn head(&self) -> Result<Option<ChangeId>> {
        Ok(self.head_commit()?.map(|c| cid(c.id())))
    }

    fn commit(&mut self, paths: &[PathBuf], message: &str, gpgsig: GpgSig<'_>) -> Result<ChangeId> {
        self.commit_paths(paths, message, None, gpgsig)
    }

    fn commit_empty(&mut self, message: &str, gpgsig: GpgSig<'_>) -> Result<ChangeId> {
        if self.head_commit()?.is_none() {
            return Err(CoreError::Conflict("the vault has no history yet".into()));
        }
        self.commit_inner(&[], message, None, gpgsig, false, true)
    }

    fn commit_merge(
        &mut self,
        theirs: &ChangeId,
        files: &BTreeMap<String, Option<Vec<u8>>>,
        message: &str,
        gpgsig: GpgSig<'_>,
    ) -> Result<ChangeId> {
        let theirs = self.repo.find_commit(oid(theirs)?)?;
        let root = self.workdir()?.to_owned();
        // The paths may come from a remote: check all of them before writing any.
        for p in files.keys() {
            check_path(p)?;
            no_symlinks(&root, p)?;
        }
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
        self.commit_paths(&paths, message, Some(&theirs), gpgsig)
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
            Ok(e) => {
                // Sized from the object header before anything is inflated: a hostile remote's
                // compression bomb is refused, never loaded.
                if self.object_size(e.id())? > MAX_FILE_BYTES {
                    return Err(CoreError::InvalidInput(format!(
                        "{path:?} is larger than a vault file may be"
                    )));
                }
                Ok(Some(self.repo.find_blob(e.id())?.content().to_vec()))
            }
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
        if a == b {
            return Ok(true);
        }
        // libgit2 reports a missing commit here as a generic error: look it up to say NotFound.
        self.repo.graph_descendant_of(b, a).or_else(|e| {
            self.repo.find_commit(a)?;
            self.repo.find_commit(b)?;
            Err(e.into())
        })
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
        // An unborn HEAD (a fresh clone) is the first checkout: the whole tree is checked.
        let head = self.head()?;
        if let Some(h) = &head {
            if !self.is_ancestor(h, to)? {
                return Err(CoreError::Conflict(
                    "cannot fast-forward: HEAD is not an ancestor".into(),
                ));
            }
        }
        let commit = self.repo.find_commit(oid(to)?)?;
        let old = head.as_ref().map(|h| self.tree_at(h)).transpose()?;
        self.check_checkout(old.as_ref(), &commit.tree()?)?;
        // Safe checkout: refuses to overwrite local edits rather than losing them. No filters: the
        // committed bytes, whatever line-ending config the user's git has (commits store raw bytes).
        self.repo.checkout_tree(
            commit.as_object(),
            Some(
                git2::build::CheckoutBuilder::new()
                    .safe()
                    .disable_filters(true),
            ),
        )?;
        match head {
            Some(_) => {
                self.repo
                    .head()?
                    .set_target(commit.id(), "hopkeel: fast-forward")?;
            }
            None => {
                let head_ref = self.repo.find_reference("HEAD")?;
                let branch = head_ref
                    .symbolic_target()?
                    .ok_or_else(|| {
                        CoreError::Store("it is not on its usual line of changes".into())
                    })?
                    .to_owned();
                self.repo
                    .reference(&branch, commit.id(), false, "hopkeel: first checkout")?;
            }
        }
        Ok(())
    }

    fn refs_under(&self, prefix: &str) -> Result<Vec<(String, ChangeId)>> {
        let mut out = vec![];
        for r in self.repo.references_glob(&format!("{prefix}*"))? {
            let r = r?;
            if let Ok(name) = r.name() {
                out.push((name.to_owned(), cid(r.peel_to_commit()?.id())));
            }
        }
        out.sort();
        Ok(out)
    }

    fn get_ref(&self, name: &str) -> Result<Option<ChangeId>> {
        match self.repo.find_reference(name) {
            Ok(r) => Ok(Some(cid(r.peel_to_commit()?.id()))),
            Err(e) if e.code() == ErrorCode::NotFound => Ok(None),
            Err(e) => Err(e.into()),
        }
    }

    fn pack(&self, to: &ChangeId) -> Result<Vec<u8>> {
        let mut w = self.repo.revwalk()?;
        w.push(oid(to)?)?;
        let mut pb = self.repo.packbuilder()?;
        pb.insert_walk(&mut w)?;
        let mut buf = git2::Buf::new();
        pb.write_buf(&mut buf)?;
        Ok(buf.to_vec())
    }

    fn unpack(&mut self, pack: &[u8]) -> Result<()> {
        use std::io::Write as _;
        let odb = self.repo.odb()?;
        let mut w = odb.packwriter()?;
        w.write_all(pack)?;
        w.commit()?;
        Ok(())
    }

    fn set_ref(&mut self, name: &str, to: Option<&ChangeId>) -> Result<()> {
        match to {
            Some(t) => {
                self.repo.reference(name, oid(t)?, true, "hopkeel")?;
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

/// The author and committer of every commit Hopkeel writes: never the person's git identity or
/// time zone, which the server would learn (owner, 2026-12-07). Who made a change is in its
/// signed manifest.
pub(crate) fn hopkeel_signature() -> Result<Signature<'static>> {
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| i64::try_from(d.as_secs()).unwrap_or(i64::MAX));
    Ok(Signature::new(
        "Hopkeel",
        "hopkeel@localhost",
        &git2::Time::new(now, 0),
    )?)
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
        let c1 = s.commit(&[put(&d, "a", "1")], "c1", None).unwrap();
        let s1 = s.commit(&[put(&d, "side", "x")], "s1", None).unwrap();
        // Rewind HEAD, the index and the tree to c1, then build c2 there.
        reset_hard(&s, &c1);
        let c2 = s.commit(&[put(&d, "b", "1")], "c2", None).unwrap();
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
    fn only_the_canonical_id_names_a_change() {
        let d = TempDir::new().unwrap();
        let mut s = GitStore::init(d.path()).unwrap();
        let c = s.commit(&[put(&d, "a", "1")], "c1", None).unwrap();
        assert!(s.is_ancestor(&c, &c).unwrap());
        for other in [c.0[..7].to_owned(), c.0.to_uppercase(), format!("{}0", c.0)] {
            let e = s.message(&ChangeId(other.clone())).unwrap_err();
            assert!(matches!(e, CoreError::InvalidInput(_)), "{other}: {e:?}");
        }
        // A well-formed id the history doesn't hold is said in plain words.
        let e = s.message(&ChangeId("0".repeat(40))).unwrap_err();
        assert!(matches!(e, CoreError::NotFound(_)), "{e:?}");
        assert!(
            e.to_string()
                .contains("the vault's history doesn't hold it"),
            "{e}"
        );
    }

    #[test]
    fn fast_forward_moves_head_tree_and_index() {
        let d = TempDir::new().unwrap();
        let mut s = GitStore::init(d.path()).unwrap();
        let c1 = s.commit(&[put(&d, "a", "1")], "c1", None).unwrap();
        let c2 = s.commit(&[put(&d, "b", "1")], "c2", None).unwrap();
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
        let m = s.commit_merge(&s1, &files, "merge", None).unwrap();
        assert_eq!(s.parents(&m).unwrap(), vec![c2, s1]);
        assert_eq!(s.message(&m).unwrap(), "merge");
        assert_eq!(s.head().unwrap(), Some(m.clone()));
        let mut l = s.list_at(&m).unwrap();
        l.sort();
        assert_eq!(l, vec!["a", "deep/er", "side"]);
        assert!(d.path().join("deep/er").exists() && !d.path().join("b").exists());
        let bad = BTreeMap::from([("../escape".to_string(), Some(vec![]))]);
        assert!(matches!(
            s.commit_merge(&m, &bad, "x", None),
            Err(CoreError::InvalidInput(_))
        ));
    }

    /// Changes never carry the person's git identity: the repository's config (and so the user's
    /// ~/.gitconfig) is ignored, and the time is in UTC, so the server learns no name, email or
    /// time zone (owner, 2026-12-07).
    #[test]
    fn commits_carry_no_git_identity_or_time_zone() {
        let d = TempDir::new().unwrap();
        let mut s = GitStore::init(d.path()).unwrap();
        let mut cfg = s.repo.config().unwrap();
        cfg.set_str("user.name", "Real Name").unwrap();
        cfg.set_str("user.email", "real@example.com").unwrap();
        let c = s.commit(&[put(&d, "a", "1")], "c", None).unwrap();
        let commit = s.repo.find_commit(oid(&c).unwrap()).unwrap();
        for sig in [commit.author(), commit.committer()] {
            assert_eq!(
                (sig.name().ok(), sig.email().ok()),
                (Some("Hopkeel"), Some("hopkeel@localhost"))
            );
            assert_eq!(sig.when().offset_minutes(), 0);
        }
    }

    #[test]
    fn commit_empty_always_commits_head_tree() {
        let d = TempDir::new().unwrap();
        let mut s = GitStore::init(d.path()).unwrap();
        assert!(matches!(
            s.commit_empty("e", None),
            Err(CoreError::Conflict(_))
        ));
        let c1 = s.commit(&[put(&d, "a", "1")], "c1", None).unwrap();
        let sign = |_: &[u8]| -> Result<String> { Ok("SIG".into()) };
        let e = s.commit_empty("endorse", Some(&sign)).unwrap();
        assert_ne!(e, c1);
        assert_eq!(s.parents(&e).unwrap(), vec![c1.clone()]);
        assert!(s.changed_paths(Some(&c1), &e).unwrap().is_empty());
        assert_eq!(s.head().unwrap(), Some(e.clone()));
        assert_eq!(s.message(&e).unwrap(), "endorse");
        let e2 = s.commit_empty("again", None).unwrap();
        assert_eq!(s.parents(&e2).unwrap(), vec![e]);
    }

    /// Write a tree object straight into the odb, so tests can build entries git2's builders
    /// refuse (`.git` names) or that the store must refuse (symlinks, gitlinks).
    /// `entries` are (mode, name, oid); nested paths are built by the caller.
    fn raw_tree(s: &GitStore, entries: &[(&str, &str, Oid)]) -> Oid {
        let mut sorted = entries.to_vec();
        sorted.sort_by_key(|e| e.1.to_owned());
        let mut bytes = vec![];
        for (mode, name, id) in sorted {
            bytes.extend_from_slice(format!("{mode} {name}\0").as_bytes());
            bytes.extend_from_slice(id.as_bytes());
        }
        s.repo
            .odb()
            .unwrap()
            .write(git2::ObjectType::Tree, &bytes)
            .unwrap()
    }

    fn blob(s: &GitStore, text: &str) -> Oid {
        s.repo.blob(text.as_bytes()).unwrap()
    }

    /// A commit with the given tree and parents and an explicit time; HEAD is not moved.
    fn mk(s: &GitStore, tree: Oid, parents: &[&ChangeId], time: i64) -> ChangeId {
        let sig = Signature::new("t", "t@localhost", &git2::Time::new(time, 0)).unwrap();
        let tree = s.repo.find_tree(tree).unwrap();
        let ps: Vec<_> = parents
            .iter()
            .map(|p| s.repo.find_commit(oid(p).unwrap()).unwrap())
            .collect();
        let ps: Vec<_> = ps.iter().collect();
        cid(s.repo.commit(None, &sig, &sig, "m", &tree, &ps).unwrap())
    }

    /// Flat tree of regular files.
    fn files(s: &GitStore, names: &[(&str, &str)]) -> Oid {
        let e: Vec<_> = names
            .iter()
            .map(|(n, t)| ("100644", *n, blob(s, t)))
            .collect();
        raw_tree(s, &e)
    }

    /// Branchy graph whose timestamps contradict its topology: parents are NEWER than children.
    ///   c1(t=3000) -> c2(t=1000, drops b) --\
    ///            \-> s1(t=2000, adds side) --> m(t=500, merge, tree {a, side})
    fn branchy() -> (TempDir, GitStore, [ChangeId; 4]) {
        let d = TempDir::new().unwrap();
        let s = GitStore::init(d.path()).unwrap();
        let c1 = mk(&s, files(&s, &[("a", "1"), ("b", "1")]), &[], 3000);
        let c2 = mk(&s, files(&s, &[("a", "1")]), &[&c1], 1000);
        let s1 = mk(
            &s,
            files(&s, &[("a", "1"), ("b", "1"), ("side", "x")]),
            &[&c1],
            2000,
        );
        let m = mk(
            &s,
            files(&s, &[("a", "1"), ("side", "x")]),
            &[&c2, &s1],
            500,
        );
        (d, s, [c1, c2, s1, m])
    }

    fn pos(v: &[ChangeId], id: &ChangeId) -> usize {
        v.iter().position(|x| x == id).unwrap()
    }

    #[test]
    fn pack_and_unpack_carry_the_whole_history_and_move_no_ref() {
        let (_d, s, [_, _, _, m]) = branchy();
        let pack = s.pack(&m).unwrap();
        let d2 = TempDir::new().unwrap();
        let mut t = GitStore::init(d2.path()).unwrap();
        t.unpack(&pack).unwrap();
        assert_eq!(t.head().unwrap(), None, "nothing checked out");
        assert!(t.refs_under("refs/").unwrap().is_empty());
        assert_eq!(t.range(None, &m).unwrap(), s.range(None, &m).unwrap());
        assert_eq!(
            t.read_at(&m, "side").unwrap(),
            s.read_at(&m, "side").unwrap()
        );
        // A truncated pack is refused.
        let d3 = TempDir::new().unwrap();
        let mut u = GitStore::init(d3.path()).unwrap();
        assert!(u.unpack(&pack[..pack.len() / 2]).is_err());
    }

    #[test]
    fn range_over_a_merge_is_topological_not_chronological() {
        let (_d, s, [c1, c2, s1, m]) = branchy();
        let all = s.range(None, &m).unwrap();
        assert_eq!(all.len(), 4);
        assert_eq!(all[0], c1, "the root comes first");
        assert_eq!(all[3], m, "the merge comes last");
        assert!(pos(&all, &c1) < pos(&all, &c2) && pos(&all, &c1) < pos(&all, &s1));
        assert!(pos(&all, &c2) < pos(&all, &m) && pos(&all, &s1) < pos(&all, &m));
        // `from` hides everything reachable from it, including via the other parent.
        assert_eq!(s.range(Some(&c2), &m).unwrap(), vec![s1.clone(), m.clone()]);
        assert_eq!(s.range(Some(&s1), &m).unwrap(), vec![c2.clone(), m.clone()]);
        assert_eq!(s.range(Some(&c1), &m).unwrap().len(), 3);
        assert!(s.range(Some(&m), &m).unwrap().is_empty());
    }

    #[test]
    fn changed_paths_sees_deletions_and_crosses_merges() {
        let (_d, s, [c1, c2, s1, m]) = branchy();
        assert_eq!(
            s.changed_paths(Some(&c1), &c2).unwrap(),
            vec!["b"],
            "deletion"
        );
        assert_eq!(s.changed_paths(Some(&c2), &m).unwrap(), vec!["side"]);
        assert_eq!(s.changed_paths(Some(&s1), &m).unwrap(), vec!["b"]);
        assert_eq!(s.changed_paths(Some(&c1), &m).unwrap(), vec!["b", "side"]);
        assert_eq!(s.changed_paths(None, &m).unwrap(), vec!["a", "side"]);
    }

    #[test]
    fn read_at_and_parents_across_a_merge() {
        let (_d, s, [c1, c2, s1, m]) = branchy();
        assert_eq!(s.parents(&m).unwrap(), vec![c2.clone(), s1.clone()]);
        assert_eq!(s.read_at(&m, "side").unwrap(), Some(b"x".to_vec()));
        assert_eq!(s.read_at(&m, "b").unwrap(), None);
        assert_eq!(s.read_at(&s1, "b").unwrap(), Some(b"1".to_vec()));
        assert_eq!(s.read_at(&c2, "side").unwrap(), None);
        assert_eq!(s.merge_base(&c2, &s1).unwrap(), Some(c1));
        assert!(s.is_ancestor(&s1, &m).unwrap() && !s.is_ancestor(&m, &s1).unwrap());
    }

    #[test]
    fn merge_base_of_unrelated_histories_is_none() {
        let d = TempDir::new().unwrap();
        let s = GitStore::init(d.path()).unwrap();
        let x = mk(&s, files(&s, &[("a", "1")]), &[], 1);
        let y = mk(&s, files(&s, &[("b", "1")]), &[], 2);
        assert_eq!(s.merge_base(&x, &y).unwrap(), None);
        assert!(!s.is_ancestor(&x, &y).unwrap());
    }

    #[test]
    fn commit_merge_refuses_git_dir_and_odd_paths() {
        let (d, mut s, _c1, _c2, s1) = diverged();
        for bad in [
            ".git/hooks/pre-commit",
            ".git/config",
            ".GIT/config",
            "a/.git/x",
            "git~1/x",
            "GIT~2/x",
            ".git./x",
            ".git /x",
            ".g\u{200c}it/x",
            ".git::$INDEX_ALLOCATION/x",
            "a\\b",
            "",
            "/abs",
            "../up",
        ] {
            let f = BTreeMap::from([(bad.to_string(), Some(b"x".to_vec()))]);
            assert!(
                matches!(
                    s.commit_merge(&s1, &f, "m", None),
                    Err(CoreError::InvalidInput(_))
                ),
                "{bad:?}"
            );
        }
        assert!(!d.path().join(".git/hooks/pre-commit").exists());
        assert!(!d.path().join(".git/config.bak").exists());
        // A legitimate dot-prefixed name still works.
        let ok = BTreeMap::from([(".hopkeel/x".to_string(), Some(b"x".to_vec()))]);
        s.commit_merge(&s1, &ok, "m", None).unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn commit_merge_never_follows_symlinks() {
        use std::os::unix::fs::symlink;
        let (d, mut s, _c1, _c2, s1) = diverged();
        let out = TempDir::new().unwrap();
        fs::write(out.path().join("target"), "keep").unwrap();
        symlink(out.path(), d.path().join("link")).unwrap();
        symlink(out.path().join("target"), d.path().join("f")).unwrap();
        for (path, bytes) in [
            ("link/x", Some(b"pwn".to_vec())),
            ("link/target", None),
            ("f", Some(b"pwn".to_vec())),
            ("f", None),
        ] {
            let f = BTreeMap::from([(path.to_string(), bytes)]);
            assert!(s.commit_merge(&s1, &f, "m", None).is_err(), "{path}");
        }
        assert!(!out.path().join("x").exists());
        assert_eq!(
            fs::read_to_string(out.path().join("target")).unwrap(),
            "keep"
        );
    }

    #[test]
    fn fast_forward_refuses_symlinks_gitlinks_and_git_paths() {
        for (what, mode, name, nested_git) in [
            ("symlink", "120000", "evil", false),
            ("gitlink", "160000", "sub", false),
            ("dotgit", "100644", "config", true),
        ] {
            let d = TempDir::new().unwrap();
            let mut s = GitStore::init(d.path()).unwrap();
            let c1 = s.commit(&[put(&d, "a", "1")], "c1", None).unwrap();
            let id = blob(&s, "payload");
            let leaf = raw_tree(&s, &[(mode, name, id)]);
            let top = if nested_git {
                raw_tree(
                    &s,
                    &[("100644", "a", blob(&s, "1")), ("40000", ".git", leaf)],
                )
            } else {
                raw_tree(&s, &[("100644", "a", blob(&s, "1")), (mode, name, id)])
            };
            let t = mk(&s, top, &[&c1], 10);
            let e = s.fast_forward(&t).unwrap_err();
            assert!(matches!(e, CoreError::InvalidInput(_)), "{what}: {e:?}");
            assert!(e.to_string().contains(name), "{what}: names the path: {e}");
            assert_eq!(s.head().unwrap(), Some(c1), "{what}: head untouched");
            assert!(
                !d.path().join(name).exists(),
                "{what}: nothing materialised"
            );
        }
    }

    #[test]
    fn first_checkout_from_an_unborn_head_checks_the_whole_tree() {
        let d = TempDir::new().unwrap();
        let mut s = GitStore::init(d.path()).unwrap();
        let t = mk(&s, files(&s, &[("a", "1"), ("b", "2")]), &[], 10);
        s.fast_forward(&t).unwrap();
        assert_eq!(s.head().unwrap(), Some(t));
        assert_eq!(fs::read_to_string(d.path().join("b")).unwrap(), "2");

        let d = TempDir::new().unwrap();
        let mut s = GitStore::init(d.path()).unwrap();
        let id = blob(&s, "payload");
        let t = mk(&s, raw_tree(&s, &[("120000", "evil", id)]), &[], 10);
        assert!(matches!(
            s.fast_forward(&t),
            Err(CoreError::InvalidInput(_))
        ));
        assert_eq!(s.head().unwrap(), None);
        assert!(d.path().join("evil").symlink_metadata().is_err());
    }

    /// Git for Windows ships `core.autocrlf=true` system-wide; checkout, reset and staging must
    /// still keep the committed bytes, or the next commit (which stores raw file bytes) changes
    /// every file, and a staged entry that differs from HEAD blocks the next safe checkout.
    #[test]
    fn checkout_writes_the_committed_bytes_whatever_the_line_ending_config() {
        let d = TempDir::new().unwrap();
        let mut s = GitStore::init(d.path()).unwrap();
        let mut c = s
            .repo
            .config()
            .unwrap()
            .open_level(git2::ConfigLevel::Local)
            .unwrap();
        c.set_bool("core.autocrlf", true).unwrap();
        let t = mk(&s, files(&s, &[("a", "line\nnext\n")]), &[], 10);
        s.fast_forward(&t).unwrap();
        assert_eq!(fs::read(d.path().join("a")).unwrap(), b"line\nnext\n");
        // The reset path too, and a staged file keeps its exact bytes in the index.
        let u = mk(&s, files(&s, &[("a", "other\nlines\n")]), &[&t], 20);
        s.reset_to(&u).unwrap();
        assert_eq!(fs::read(d.path().join("a")).unwrap(), b"other\nlines\n");
        fs::write(d.path().join("b"), b"crlf\r\nhere\r\n").unwrap();
        let mut idx = s.repo.index().unwrap();
        idx.add_path(Path::new("b")).unwrap();
        let staged = idx.get_path(Path::new("b"), 0).unwrap().id;
        assert_eq!(staged, s.repo.blob(b"crlf\r\nhere\r\n").unwrap());
    }

    /// The no-conversion line is added once, after what the repo's attributes already say.
    #[test]
    fn open_adds_the_no_conversion_line_once_keeping_existing_attributes() {
        let d = TempDir::new().unwrap();
        let s = GitStore::init(d.path()).unwrap();
        let file = s.repo.path().join("info").join("attributes");
        fs::write(&file, "*.bin binary").unwrap();
        drop(s);
        GitStore::open(d.path()).unwrap();
        GitStore::open(d.path()).unwrap();
        assert_eq!(
            fs::read_to_string(&file).unwrap(),
            format!("*.bin binary\n{NO_CONVERSION}")
        );
    }

    #[test]
    fn the_team_mark_is_the_repos_own() {
        let d = TempDir::new().unwrap();
        let mut s = GitStore::init(d.path()).unwrap();
        assert!(!s.is_team().unwrap());
        s.mark_team().unwrap();
        assert!(s.is_team().unwrap());
        assert!(GitStore::open(d.path()).unwrap().is_team().unwrap());
    }

    #[test]
    fn oversized_files_are_refused_from_the_header_without_inflating() {
        let d = TempDir::new().unwrap();
        let s = GitStore::init(d.path()).unwrap();
        // Zeros compress to almost nothing: only the header shows the size.
        let big = s.repo.blob(&vec![0u8; MAX_FILE_BYTES + 1]).unwrap();
        let ok = blob(&s, "small");
        let t = mk(
            &s,
            raw_tree(&s, &[("100644", "big", big), ("100644", "ok", ok)]),
            &[],
            10,
        );
        assert!(matches!(
            s.read_at(&t, "big"),
            Err(CoreError::InvalidInput(_))
        ));
        assert_eq!(s.read_at(&t, "ok").unwrap(), Some(b"small".to_vec()));
        assert_eq!(s.oversized(&t).unwrap(), Some("big".to_string()));
        let t2 = mk(
            &s,
            raw_tree(&s, &[("100644", "big", big), ("100644", "ok", big)]),
            &[&t],
            11,
        );
        assert_eq!(s.oversized(&t2).unwrap(), Some("ok".to_string()));
        let t3 = mk(&s, raw_tree(&s, &[("100644", "ok", ok)]), &[&t], 12);
        assert_eq!(s.oversized(&t3).unwrap(), None, "a deletion adds nothing");
    }

    #[test]
    fn signed_commit_moves_head_from_unborn_and_carries_gpgsig() {
        let d = TempDir::new().unwrap();
        let mut s = GitStore::init(d.path()).unwrap();
        let seen = std::cell::RefCell::new(vec![]);
        let hook = |buf: &[u8]| -> Result<String> {
            seen.borrow_mut().push(buf.to_vec());
            Ok("SIG LINE 1\nSIG LINE 2\n".into())
        };
        let c1 = s.commit(&[put(&d, "a", "1")], "c1", Some(&hook)).unwrap();
        assert_eq!(s.head().unwrap(), Some(c1.clone()));
        let c2 = s.commit(&[put(&d, "b", "1")], "c2", Some(&hook)).unwrap();
        assert_eq!(s.head().unwrap(), Some(c2.clone()));
        assert_eq!(s.parents(&c2).unwrap(), vec![c1]);
        assert_eq!(s.message(&c2).unwrap(), "c2");
        let (sig, data) = s.repo.extract_signature(&oid(&c2).unwrap(), None).unwrap();
        assert_eq!(&*sig, b"SIG LINE 1\nSIG LINE 2");
        assert_eq!(
            seen.borrow()[1],
            data.to_vec(),
            "the hook signs the commit buffer"
        );
        // A no-op commit signs nothing and makes no commit.
        assert_eq!(
            s.commit(&[PathBuf::from("b")], "noop", Some(&hook))
                .unwrap(),
            c2
        );
        assert_eq!(seen.borrow().len(), 2);
        let idx = s.repo.index().unwrap();
        assert!(idx.get_path(Path::new("b"), 0).is_some());
    }

    #[test]
    fn refs_round_trip() {
        let d = TempDir::new().unwrap();
        let mut s = GitStore::init(d.path()).unwrap();
        let c1 = s.commit(&[put(&d, "a", "1")], "c1", None).unwrap();
        assert_eq!(s.get_ref("refs/hopkeel/x").unwrap(), None);
        s.set_ref("refs/hopkeel/x", Some(&c1)).unwrap();
        assert_eq!(s.get_ref("refs/hopkeel/x").unwrap(), Some(c1));
        s.set_ref("refs/hopkeel/x", None).unwrap();
        assert_eq!(s.get_ref("refs/hopkeel/x").unwrap(), None);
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
        let c = s.commit(&[put(&d, "a", "1")], "add a", None).unwrap();
        let idx = GitStore::open(d.path()).unwrap().repo.index().unwrap();
        assert_eq!(idx.get_path(Path::new("other.txt"), 0).unwrap().id, blob);
        assert!(idx.get_path(Path::new("a"), 0).is_some());
        assert_eq!(s.list_at(&c).unwrap(), vec!["a"]);
    }
}
