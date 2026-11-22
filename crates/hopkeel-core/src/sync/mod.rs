//! Syncing a vault's history with a remote (M3). [`SyncProvider`] is the engine's view of a
//! remote; [`GitRemote`] is the git one, over the transports in [`transport`].
pub mod conflict;
pub mod engine;
mod git_remote;
pub mod outbox;
pub mod review;
pub mod transport;

use std::path::Path;

pub use engine::{
    catch_up, checkout_trusted, clone_remote, creator_trust, discard_local, pending_conflicts,
    policy_at, push_my_version, resolve, resolve_checked, sync, Cloned, PendingConflict, Refusal,
    Resolved, SyncOutcome, SyncState, DISCARDED,
};
pub use git_remote::GitRemote;
pub(crate) use git_remote::MAX_REF_BYTES;

use crate::store::{ChangeId, VaultStore};
use crate::Result;

/// A ref's name and its `push_ref` payload; None when it holds none (or an oversized one).
pub type RefPayload = (String, Option<Vec<u8>>);

/// Where the remote's `main` lands on fetch; `main` itself moves only to verified changes (M3-R3).
pub const INCOMING: &str = "refs/hopkeel/incoming";

#[derive(Debug, Clone, PartialEq, Eq)]
#[must_use]
pub enum PushOutcome {
    Pushed,
    /// The remote has changes this push did not build on (or the lease no longer holds).
    RemoteAhead,
    /// The remote refused the update; the text is the server's reason.
    Rejected(String),
}

/// A remote holding a vault's history. Every method blocks on the network: call it from
/// `spawn_blocking`, never from async code.
pub trait SyncProvider: Send + Sync {
    type Store: VaultStore;

    /// Fetch the remote's `main` into [`INCOMING`]; None (and no [`INCOMING`]) when the remote
    /// has no `main`.
    fn fetch(&self, s: &mut Self::Store) -> Result<Option<ChangeId>>;
    /// Make the remote's `main` point at `head`. Without a lease only a fast-forward is pushed;
    /// with one, `main` is overwritten only while it still equals the lease.
    fn push(
        &self,
        s: &Self::Store,
        head: &ChangeId,
        force_with_lease: Option<&ChangeId>,
    ) -> Result<PushOutcome>;
    /// A new store at `dir` with the remote's `main` fetched into [`INCOMING`] and nothing checked
    /// out: the engine verifies before anything reaches the working tree.
    fn clone_into(&self, dir: &Path) -> Result<Self::Store>;
    /// True when the remote has no `main`.
    fn is_empty(&self) -> Result<bool>;
    /// Store `bytes` on the remote at ref `name` (under `refs/hopkeel/`), replacing what is there.
    fn push_ref(&self, s: &Self::Store, name: &str, bytes: &[u8]) -> Result<()>;
    /// Every remote ref under `prefix` (`refs/hopkeel/…/`) with the bytes `push_ref` stored.
    /// A ref that does not hold a `push_ref` payload, or holds one over `MAX_REF_BYTES`, comes
    /// back with `None` (rejected unread: the caller may delete it); more than `MAX_REFS` refs
    /// under the prefix is an error.
    fn fetch_refs(&self, s: &mut Self::Store, prefix: &str) -> Result<Vec<RefPayload>>;
    /// Delete ref `name` (under `refs/hopkeel/`) on the remote.
    fn delete_ref(&self, name: &str) -> Result<()>;
}
