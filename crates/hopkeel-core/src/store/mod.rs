//! The vault's history store. Everything above this module sees commits as opaque
//! [`ChangeId`]s and files as vault-relative `/`-separated paths; only [`GitStore`] knows git.
//! Callers outside the engines open a store with [`open`] / [`init`], which pick the engine.

mod git;
#[cfg(feature = "mem-engine")]
pub mod mem;

use std::any::Any;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use crate::{CoreError, Result};

pub(crate) use git::hopkeel_signature;
pub(crate) use git::oid as git_oid;
pub use git::GitStore;

/// The store already at `root`; `NotFound` when there is none.
pub fn open(root: &Path) -> Result<Box<dyn VaultStore>> {
    #[cfg(feature = "mem-engine")]
    if let Some(s) = mem::open(root) {
        return s;
    }
    Ok(Box::new(GitStore::open(root)?))
}

/// A new, empty store at `root`.
pub fn init(root: &Path) -> Result<Box<dyn VaultStore>> {
    #[cfg(feature = "mem-engine")]
    if let Some(s) = mem::init(root) {
        return s;
    }
    Ok(Box::new(GitStore::init(root)?))
}

/// The largest file a vault holds (small TOML or age blobs); bigger ones are refused unread.
pub const MAX_FILE_BYTES: usize = 4 << 20;

/// Signs a commit: given the commit object's bytes, returns the armored signature git stores
/// in the `gpgsig` header.
pub type GpgSig<'a> = Option<&'a dyn Fn(&[u8]) -> Result<String>>;

/// Opaque id of one change. Only the engine that made it knows its shape (git: 40 hex digits);
/// everyone else stores, compares and passes it on.
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct ChangeId(pub String);

/// The longest change id any engine hands out.
const MAX_CHANGE_ID: usize = 128;

impl ChangeId {
    /// An id as it arrives from outside (the webview, a file, a manifest): plain ASCII letters,
    /// digits, `-` and `_`, at most 128 of them. Whether the id names a change is the store's
    /// call (`NotFound` there), never the caller's.
    pub fn parse(s: &str) -> Result<ChangeId> {
        let ok = !s.is_empty()
            && s.len() <= MAX_CHANGE_ID
            && s.bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_');
        if ok {
            Ok(ChangeId(s.to_owned()))
        } else {
            Err(CoreError::InvalidInput("not a change id".into()))
        }
    }

    /// The short form shown to people (the first seven characters).
    pub fn short(&self) -> String {
        self.0.chars().take(7).collect()
    }
}

/// Versioned storage behind one vault: a working tree plus a history of changes.
pub trait VaultStore: Send + Any {
    /// The engine's own type, for its sync provider (which moves the engine's objects).
    fn as_any(&self) -> &dyn Any;
    fn as_any_mut(&mut self) -> &mut dyn Any;

    /// Mark this store, device-locally (never committed), as a team vault's.
    fn mark_team(&mut self) -> Result<()>;
    /// Whether `mark_team` was called on this store.
    fn is_team(&self) -> Result<bool>;

    /// The first file over [`MAX_FILE_BYTES`] that `id` adds or changes against its first parent
    /// (every file, for a root), judged without reading it.
    fn oversized(&self, id: &ChangeId) -> Result<Option<String>>;

    /// Move HEAD and the working tree to `to`, whatever HEAD was: local changes are dropped, so
    /// the caller keeps a ref to them first.
    fn reset_to(&mut self, to: &ChangeId) -> Result<()>;

    /// A new history (recovery re-genesis): a parentless change of HEAD's files with `paths`
    /// taken from the working tree, and HEAD moved onto it. The caller keeps a ref to the old
    /// history first.
    fn commit_root(
        &mut self,
        paths: &[PathBuf],
        message: &str,
        gpgsig: GpgSig<'_>,
    ) -> Result<ChangeId>;

    /// The current change; None before the first commit.
    fn head(&self) -> Result<Option<ChangeId>>;

    /// Commit exactly `paths` (vault-relative; a missing file is a deletion), with `message`
    /// as the whole commit message. Nothing else in the working tree rides along. If the
    /// result equals HEAD no commit is made and HEAD is returned. With `gpgsig` the commit
    /// carries its signature over the commit object.
    fn commit(&mut self, paths: &[PathBuf], message: &str, gpgsig: GpgSig<'_>) -> Result<ChangeId>;

    /// Commit HEAD's tree again on top of HEAD: a change with no file changes (an endorse,
    /// M3-R8). Always makes a commit; `Conflict` before the first one.
    fn commit_empty(&mut self, message: &str, gpgsig: GpgSig<'_>) -> Result<ChangeId>;

    /// Write `files` (`None` deletes) to the working tree and commit them on top of HEAD with
    /// parents [HEAD, `theirs`]. `files` must hold every path where the merge result differs
    /// from HEAD. Always makes a commit, even when the tree equals HEAD's.
    fn commit_merge(
        &mut self,
        theirs: &ChangeId,
        files: &BTreeMap<String, Option<Vec<u8>>>,
        message: &str,
        gpgsig: GpgSig<'_>,
    ) -> Result<ChangeId>;

    fn message(&self, id: &ChangeId) -> Result<String>;
    fn parents(&self, id: &ChangeId) -> Result<Vec<ChangeId>>;
    /// Commit time, seconds since the epoch.
    fn time(&self, id: &ChangeId) -> Result<i64>;

    /// The file's bytes as of `id`; None if it did not exist then. A file over
    /// [`MAX_FILE_BYTES`] is `InvalidInput`, never read.
    fn read_at(&self, id: &ChangeId, path: &str) -> Result<Option<Vec<u8>>>;
    /// Paths that differ between `from` and `to`; with `from: None`, every path in `to`.
    fn changed_paths(&self, from: Option<&ChangeId>, to: &ChangeId) -> Result<Vec<String>>;
    /// Every file path as of `id`.
    fn list_at(&self, id: &ChangeId) -> Result<Vec<String>>;

    fn merge_base(&self, a: &ChangeId, b: &ChangeId) -> Result<Option<ChangeId>>;
    /// True when `a == b` or `a` is reachable from `b`.
    fn is_ancestor(&self, a: &ChangeId, b: &ChangeId) -> Result<bool>;
    /// Changes reachable from `to` but not from `from` (`git rev-list from..to`), oldest
    /// first, parents before children. `from: None` starts at the root.
    fn range(&self, from: Option<&ChangeId>, to: &ChangeId) -> Result<Vec<ChangeId>>;

    /// Move HEAD, the working tree and the index to `to`. Refuses unless HEAD is an ancestor; an
    /// unborn HEAD (a fresh clone) checks `to` out as the first commit.
    fn fast_forward(&mut self, to: &ChangeId) -> Result<()>;

    /// Named pointers (git: full ref names such as `refs/hopkeel/x`).
    fn get_ref(&self, name: &str) -> Result<Option<ChangeId>>;
    /// Every ref whose full name starts with `prefix`, sorted by name.
    fn refs_under(&self, prefix: &str) -> Result<Vec<(String, ChangeId)>>;
    /// Point `name` at `to`; `None` deletes it.
    fn set_ref(&mut self, name: &str, to: Option<&ChangeId>) -> Result<()>;

    /// The whole history up to `to` as one blob (git: a pack), for a pairing's first copy
    /// (SS-R5). An engine that can't refuses.
    fn pack(&self, to: &ChangeId) -> Result<Vec<u8>> {
        let _ = to;
        Err(CoreError::InvalidInput(
            "this vault's storage can't be copied to another device".into(),
        ))
    }

    /// Adds what a [`VaultStore::pack`] holds; no ref moves and nothing is checked out.
    fn unpack(&mut self, pack: &[u8]) -> Result<()> {
        let _ = pack;
        Err(CoreError::InvalidInput(
            "this vault's storage can't take a copy from another device".into(),
        ))
    }

    /// The change that last set TOML key `field` of file `path` to its value at `head`, for
    /// display only ("Set by"): walking back, a change keeps the blame only when no parent already
    /// had the same value (a merge carrying someone else's edit is not its setter); a file missing
    /// at a parent counts as a different value. None past `max` steps: no one can be named with
    /// confidence. Every engine gets it from `parents` and `read_at`.
    fn last_change_setting(
        &self,
        head: &ChangeId,
        path: &str,
        field: &str,
        max: usize,
    ) -> Result<Option<ChangeId>> {
        let get = |c: &ChangeId| -> Result<Option<toml::Value>> {
            Ok(self
                .read_at(c, path)?
                .and_then(|b| String::from_utf8(b).ok())
                .and_then(|t| t.parse::<toml::Table>().ok())
                .and_then(|t| t.get(field).cloned()))
        };
        let want = get(head)?;
        let mut cur = head.clone();
        for _ in 0..max {
            let mut next = None;
            for p in self.parents(&cur)? {
                if get(&p)? == want {
                    next = Some(p);
                    break;
                }
            }
            match next {
                Some(p) => cur = p,
                None => return Ok(Some(cur)),
            }
        }
        Ok(None)
    }
}
