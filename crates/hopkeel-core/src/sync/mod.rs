//! Syncing a vault's history with a remote (M3). [`SyncProvider`] is the engine's view of a
//! remote; [`GitRemote`] is the git one, over the transports in [`transport`].
pub mod engine;
mod git_remote;
pub mod transport;

use std::path::Path;

pub use engine::{
    checkout_trusted, clone_remote, creator_trust, discard_local, pending_conflicts, policy_at,
    push_my_version, resolve, sync, Cloned, PendingConflict, SyncOutcome, SyncState, DISCARDED,
};
pub use git_remote::GitRemote;

use crate::store::{ChangeId, VaultStore};
use crate::Result;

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
    /// Refs that do not hold a `push_ref` payload, or hold one over `MAX_REF_BYTES`, are skipped
    /// (they read as "no request"); more than `MAX_REFS` refs under the prefix is an error.
    fn fetch_refs(&self, s: &mut Self::Store, prefix: &str) -> Result<Vec<(String, Vec<u8>)>>;
    /// Delete ref `name` (under `refs/hopkeel/`) on the remote.
    fn delete_ref(&self, name: &str) -> Result<()>;
}
