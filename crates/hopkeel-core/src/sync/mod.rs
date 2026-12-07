//! Syncing a vault's history with a remote (M3). [`SyncProvider`] is the engine's view of a
//! remote; [`GitRemote`] is the git one, over the transports in [`transport`].
pub mod conflict;
pub mod engine;
mod git_remote;
#[cfg(feature = "mem-engine")]
pub mod mem;
pub mod outbox;
pub mod review;
pub mod transport;

use std::path::Path;
use std::sync::Arc;

pub use engine::{
    catch_up, checkout_trusted, clone_remote, creator_trust, discard_local, pending_conflicts,
    policy_at, push_my_version, refused_preview, remove_refused, resolve, resolve_checked, sync,
    Cloned, PendingConflict, Refusal, RefusedItem, Resolved, SyncOutcome, SyncState, DISCARDED,
};
pub use git_remote::GitRemote;
pub(crate) use git_remote::MAX_REF_BYTES;

use crate::store::{ChangeId, VaultStore};
use crate::{CoreError, Result};
use transport::TransportCtx;

/// A hook run between a push's check of the remote and its send. For tests only.
pub type BeforePush = Arc<dyn Fn() + Send + Sync>;

/// The provider for a vault's sync setup (`ctx`), which picks the engine. `before_push` is a
/// test hook (see [`BeforePush`]).
pub fn remote(ctx: TransportCtx, before_push: Option<BeforePush>) -> Box<dyn SyncProvider> {
    #[cfg(feature = "mem-engine")]
    if let transport::RemoteUrl::Local(path) = &ctx.url {
        if let Some(r) = mem::remote(path, before_push.clone()) {
            return Box::new(r);
        }
    }
    let r = GitRemote::new(ctx);
    Box::new(match before_push {
        Some(f) => r.before_push(move || f()),
        None => r,
    })
}

/// A ref's name and its `push_ref` payload; None when it holds none (or an oversized one).
pub type RefPayload = (String, Option<Vec<u8>>);

/// Where the remote's `main` lands on fetch; `main` itself moves only to verified changes (M3-R3).
pub const INCOMING: &str = "refs/hopkeel/incoming";

/// Where a tip of refused changes that a push took off the remote is kept, on the remote and on
/// the device that pushed: `<REFUSED_PREFIX><tip id>`. Never deleted by Hopkeel.
pub const REFUSED_PREFIX: &str = "refs/hopkeel/refused/";

/// Where `fetch_refs` lands remote refs for the moment it reads them.
pub(crate) const FETCHED: &str = "refs/hopkeel/fetched/";

/// `name` must be a valid ref under `refs/hopkeel/`, and not one Hopkeel keeps for itself.
pub(crate) fn check_ref(name: &str) -> Result<()> {
    let ok = name.starts_with("refs/hopkeel/")
        && git2::Reference::is_valid_name(name)
        && name != INCOMING
        && !name.starts_with(FETCHED);
    if ok {
        Ok(())
    } else {
        Err(CoreError::InvalidInput(format!(
            "not a Hopkeel ref: {name:?}"
        )))
    }
}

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
    /// The remote's `main` as it advertises it, without downloading anything: a caller can then
    /// judge it against its own history before fetching a foreign repository's objects.
    fn tip(&self) -> Result<Option<ChangeId>>;
    /// Fetch the remote's `main` into [`INCOMING`]; None (and no [`INCOMING`]) when the remote
    /// has no `main`.
    fn fetch(&self, s: &mut dyn VaultStore) -> Result<Option<ChangeId>>;
    /// Make the remote's `main` point at `head`. Without a lease only a fast-forward is pushed;
    /// with one, `main` is overwritten only while it still equals the lease.
    fn push(
        &self,
        s: &dyn VaultStore,
        head: &ChangeId,
        force_with_lease: Option<&ChangeId>,
    ) -> Result<PushOutcome>;
    /// A new store at `dir` with the remote's `main` fetched into [`INCOMING`] and nothing checked
    /// out: the engine verifies before anything reaches the working tree.
    fn clone_into(&self, dir: &Path) -> Result<Box<dyn VaultStore>>;
    /// True when the remote has no `main`.
    fn is_empty(&self) -> Result<bool>;
    /// `push` with the lease `lease` (the tip just fetched), first setting ref `keep` (under
    /// `refs/hopkeel/`) to `lease` on the remote on its own, so the tip it replaces is kept, never
    /// lost: `main` moves only once the server has `keep`. A server that refuses `keep` gets
    /// nothing (`Rejected`, saying so); a remote with no refs to keep refuses (`InvalidInput`).
    fn push_keeping(
        &self,
        s: &dyn VaultStore,
        head: &ChangeId,
        lease: &ChangeId,
        keep: &str,
    ) -> Result<PushOutcome> {
        let _ = (s, head, lease, keep);
        Err(crate::CoreError::InvalidInput(
            "this repository can't keep the tip a push replaces".into(),
        ))
    }
    /// Store `bytes` on the remote at ref `name` (under `refs/hopkeel/`), replacing what is there.
    fn push_ref(&self, s: &dyn VaultStore, name: &str, bytes: &[u8]) -> Result<()>;
    /// Every remote ref under `prefix` (`refs/hopkeel/…/`) with the bytes `push_ref` stored.
    /// A ref that does not hold a `push_ref` payload, or holds one over `MAX_REF_BYTES`, comes
    /// back with `None` (rejected unread: the caller may delete it); more than `MAX_REFS` refs
    /// under the prefix is an error.
    fn fetch_refs(&self, s: &mut dyn VaultStore, prefix: &str) -> Result<Vec<RefPayload>>;
    /// Delete ref `name` (under `refs/hopkeel/`) on the remote.
    fn delete_ref(&self, name: &str) -> Result<()>;
}
