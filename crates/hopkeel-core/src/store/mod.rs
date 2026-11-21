//! The vault's history store. Everything above this module sees commits as opaque
//! [`ChangeId`]s and files as vault-relative `/`-separated paths; only [`GitStore`] knows git.

mod git;

use std::collections::BTreeMap;
use std::path::PathBuf;

use crate::Result;

pub use git::GitStore;

/// The largest file a vault holds (small TOML or age blobs); bigger ones are refused unread.
pub const MAX_FILE_BYTES: usize = 4 << 20;

/// Signs a commit: given the commit object's bytes, returns the armored signature git stores
/// in the `gpgsig` header.
pub type GpgSig<'a> = Option<&'a dyn Fn(&[u8]) -> Result<String>>;

/// Opaque id of one change (git: 40 hex digits).
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct ChangeId(pub String);

/// Versioned storage behind one vault: a working tree plus a history of changes.
pub trait VaultStore: Send {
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
}
