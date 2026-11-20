//! [`SyncProvider`] over git: libgit2 with the Hopkeel transports, or its local transport.
use std::path::{Path, PathBuf};
use std::sync::Arc;

use git2::{
    AutotagOption, Direction, ErrorCode, FetchOptions, Oid, PushOptions, Reference, Remote,
    RemoteCallbacks, Repository, Signature,
};

use super::transport::{register_transports, with_ctx, TransportCtx};
use super::{PushOutcome, SyncProvider, INCOMING};
use crate::store::{ChangeId, GitStore, VaultStore};
use crate::{CoreError, Result};

const MAIN: &str = "refs/heads/main";
/// Where `fetch_refs` lands remote refs for the moment it reads them.
const FETCHED: &str = "refs/hopkeel/fetched/";
/// The one file in a `push_ref` payload commit (ruling S5).
const DATA: &str = "data";

/// A git remote reached through [`TransportCtx`].
pub struct GitRemote {
    ctx: Arc<TransportCtx>,
}

/// A throwaway bare repo for remote operations that have no store; removed on drop.
struct Scratch(PathBuf);

impl Scratch {
    fn new() -> Result<(Scratch, Repository)> {
        let dir = std::env::temp_dir().join(format!("hopkeel-sync-{}", ulid::Ulid::generate()));
        let repo = Repository::init_bare(&dir)?;
        Ok((Scratch(dir), repo))
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        // Best effort: a leftover temp dir holds no secrets.
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn remote_tip(remote: &Remote<'_>, name: &str) -> Result<Option<Oid>> {
    Ok(remote
        .list()?
        .iter()
        .find(|h| h.name() == name)
        .map(|h| h.oid()))
}

fn fetch_opts() -> FetchOptions<'static> {
    let mut o = FetchOptions::new();
    o.download_tags(AutotagOption::None);
    o
}

/// `name` must be a valid ref under `refs/hopkeel/`, and not one Hopkeel keeps for itself.
fn check_ref(name: &str) -> Result<()> {
    let ok = name.starts_with("refs/hopkeel/")
        && Reference::is_valid_name(name)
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

/// The payload of a `push_ref` commit: parentless, one blob named `data`; else None.
fn payload(repo: &Repository, id: Oid) -> Option<Vec<u8>> {
    let commit = repo.find_commit(id).ok()?;
    let tree = commit.tree().ok()?;
    if commit.parent_count() != 0 || tree.len() != 1 {
        return None;
    }
    let blob = repo.find_blob(tree.get_name(DATA)?.id()).ok()?;
    Some(blob.content().to_vec())
}

/// `rejected` text from the server that means "fetch first".
fn behind(msg: &str) -> bool {
    ["fast-forward", "fastforward", "fetch first", "stale"]
        .iter()
        .any(|m| msg.contains(m))
}

impl GitRemote {
    pub fn new(ctx: TransportCtx) -> GitRemote {
        GitRemote { ctx: Arc::new(ctx) }
    }

    /// Run `f` with the libgit2 URL for this remote. A typed failure the transport recorded
    /// (401, TLS, redirect) wins over libgit2's flattened text.
    fn call<T>(&self, f: impl FnOnce(&str) -> Result<T>) -> Result<T> {
        register_transports()?;
        let (url, guard) = with_ctx(self.ctx.clone());
        f(&url).map_err(|e| guard.take_failure().unwrap_or(e))
    }

    /// Push `specs` from `repo`; the server's per-ref refusal, if any.
    fn push_specs(repo: &Repository, url: &str, specs: &[String]) -> Result<Option<String>> {
        let mut remote = repo.remote_anonymous(url)?;
        let mut rejected = None;
        {
            let mut cb = RemoteCallbacks::new();
            cb.push_update_reference(|_, status| {
                if let Some(m) = status {
                    rejected = Some(m.to_owned());
                }
                Ok(())
            });
            let mut po = PushOptions::new();
            po.remote_callbacks(cb);
            match remote.push(specs, Some(&mut po)) {
                // libgit2's own fast-forward check, whatever its wording.
                Err(e) if e.code() == ErrorCode::NotFastForward => {
                    return Err(CoreError::Conflict("non-fast-forward".into()))
                }
                r => r?,
            }
        }
        Ok(rejected)
    }
}

impl SyncProvider for GitRemote {
    type Store = GitStore;

    fn fetch(&self, s: &mut GitStore) -> Result<Option<ChangeId>> {
        let tip = self.call(|url| {
            let mut remote = s.repo().remote_anonymous(url)?;
            remote.fetch(
                &[format!("+{MAIN}:{INCOMING}")],
                Some(&mut fetch_opts()),
                None,
            )?;
            // The advertised refs stay readable after the fetch disconnects.
            remote_tip(&remote, MAIN)
        })?;
        match tip {
            Some(o) => Ok(Some(ChangeId(o.to_string()))),
            None => {
                s.set_ref(INCOMING, None)?;
                Ok(None)
            }
        }
    }

    fn push(
        &self,
        s: &GitStore,
        head: &ChangeId,
        force_with_lease: Option<&ChangeId>,
    ) -> Result<PushOutcome> {
        let repo = s.repo();
        let head = Oid::from_str(&head.0)?;
        self.call(|url| {
            let mut remote = repo.remote_anonymous(url)?;
            remote.connect(Direction::Push)?;
            let tip = remote_tip(&remote, MAIN)?;
            remote.disconnect()?;
            // shortcut: the lease is checked, then the push sent; libgit2 has no atomic lease, so
            // a write landing in between is overwritten. Upgrade if the window ever matters.
            let force = match force_with_lease {
                Some(lease) => {
                    if tip.map(|t| t.to_string()).as_deref() != Some(lease.0.as_str()) {
                        return Ok(PushOutcome::RemoteAhead);
                    }
                    true
                }
                None => {
                    if let Some(t) = tip {
                        if t == head {
                            return Ok(PushOutcome::Pushed);
                        }
                        let known = repo.find_commit(t).is_ok();
                        if !known || !repo.graph_descendant_of(head, t)? {
                            return Ok(PushOutcome::RemoteAhead);
                        }
                    }
                    false
                }
            };
            let spec = format!("{}{head}:{MAIN}", if force { "+" } else { "" });
            match Self::push_specs(repo, url, &[spec]) {
                Err(CoreError::Store(m)) | Err(CoreError::Conflict(m)) if behind(&m) => {
                    Ok(PushOutcome::RemoteAhead)
                }
                Err(e) => Err(e),
                Ok(Some(m)) if behind(&m) => Ok(PushOutcome::RemoteAhead),
                Ok(Some(m)) => Ok(PushOutcome::Rejected(m)),
                Ok(None) => Ok(PushOutcome::Pushed),
            }
        })
    }

    fn clone_into(&self, dir: &Path) -> Result<GitStore> {
        let existed = dir.exists();
        let r = GitStore::init(dir).and_then(|mut s| self.fetch(&mut s).map(|_| s));
        if r.is_err() && !existed {
            // Nothing half-made is left behind; best effort.
            let _ = std::fs::remove_dir_all(dir);
        }
        r
    }

    fn is_empty(&self) -> Result<bool> {
        self.call(|url| {
            let mut remote = Remote::create_detached(url)?;
            remote.connect(Direction::Fetch)?;
            Ok(remote_tip(&remote, MAIN)?.is_none())
        })
    }

    fn push_ref(&self, s: &GitStore, name: &str, bytes: &[u8]) -> Result<()> {
        check_ref(name)?;
        let repo = s.repo();
        let blob = repo.blob(bytes)?;
        let mut tb = repo.treebuilder(None)?;
        tb.insert(DATA, blob, 0o100_644)?;
        let tree = repo.find_tree(tb.write()?)?;
        let sig = Signature::now("Hopkeel", "hopkeel@localhost")?;
        // Unsigned for now (ruling S5 allows it until a signer is wired in).
        let id = repo.commit(None, &sig, &sig, "hopkeel ref", &tree, &[])?;
        match self.call(|url| Self::push_specs(repo, url, &[format!("+{id}:{name}")]))? {
            Some(m) => Err(CoreError::Conflict(format!("remote refused {name}: {m}"))),
            None => Ok(()),
        }
    }

    fn fetch_refs(&self, s: &mut GitStore, prefix: &str) -> Result<Vec<(String, Vec<u8>)>> {
        if !prefix.ends_with('/') {
            return Err(CoreError::InvalidInput(format!(
                "ref prefix must end in '/': {prefix:?}"
            )));
        }
        check_ref(&format!("{prefix}x"))?;
        let repo = s.repo();
        let heads = self.call(|url| {
            let mut remote = repo.remote_anonymous(url)?;
            let spec = format!("+{prefix}*:{FETCHED}*");
            remote.fetch(&[spec], Some(&mut fetch_opts()), None)?;
            Ok(remote
                .list()?
                .iter()
                .filter(|h| h.name().starts_with(prefix))
                .map(|h| (h.name().to_owned(), h.oid()))
                .collect::<Vec<_>>())
        })?;
        let mut out: Vec<_> = heads
            .into_iter()
            .filter_map(|(name, id)| payload(repo, id).map(|b| (name, b)))
            .collect();
        out.sort();
        // The landing refs were only needed to bring the objects in.
        let landed: Vec<String> = repo
            .references_glob(&format!("{FETCHED}*"))?
            .filter_map(|r| r.ok().and_then(|r| r.name().ok().map(str::to_owned)))
            .collect();
        for n in landed {
            s.set_ref(&n, None)?;
        }
        Ok(out)
    }

    fn delete_ref(&self, name: &str) -> Result<()> {
        check_ref(name)?;
        let (_scratch, repo) = Scratch::new()?;
        match self.call(|url| Self::push_specs(&repo, url, &[format!(":{name}")]))? {
            Some(m) => Err(CoreError::Conflict(format!(
                "remote refused deleting {name}: {m}"
            ))),
            None => Ok(()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_hopkeel_refs_are_accepted() {
        for ok in ["refs/hopkeel/pairing/01H/request", "refs/hopkeel/x"] {
            assert!(check_ref(ok).is_ok(), "{ok}");
        }
        for bad in [
            "refs/heads/main",
            "refs/hopkeel/",
            "refs/hopkeel/incoming",
            "refs/hopkeel/fetched/x",
            "refs/hopkeel/../heads/main",
            "refs/hopkeel/a b",
            "refs/hopkeel/x.lock",
        ] {
            assert!(check_ref(bad).is_err(), "{bad}");
        }
    }
}
