//! The mem engine's remote (feature `mem-engine`, tests only): a history in process memory,
//! found by its path, that mem stores fetch from and push to. See `store::mem`.
use std::path::Path;

use super::{BeforePush, PushOutcome, RefPayload, SyncProvider, INCOMING, MAX_REF_BYTES};
use crate::store::mem::{self as store, lock, MemStore, Shared, Tree};
use crate::store::{ChangeId, VaultStore};
use crate::{CoreError, Result};

/// The remote's line of history; the other refs are `push_ref` payloads.
const MAIN: &str = "main";
const DATA: &str = "data";

/// Every remote under `prefix` from now on is a mem remote.
pub fn use_for(prefix: &Path) {
    store::use_for(prefix);
}

/// The mem remote at `path`, when that path is under a [`use_for`] prefix.
pub(crate) fn remote(path: &Path, before_push: Option<BeforePush>) -> Option<MemRemote> {
    store::ours(path).then(|| MemRemote {
        h: store::shared(path),
        before_push,
    })
}

pub struct MemRemote {
    h: Shared,
    before_push: Option<BeforePush>,
}

fn mem(s: &dyn VaultStore) -> Result<&MemStore> {
    s.as_any().downcast_ref().ok_or_else(mismatch)
}

fn mismatch() -> CoreError {
    CoreError::InvalidInput("this vault's storage does not match its sync setup".into())
}

/// Copy every change `from` holds into `to` (both histories are small: tests only).
fn copy(from: &Shared, to: &Shared) {
    let commits = lock(from).commits.clone();
    lock(to).commits.extend(commits);
}

fn check_ref(name: &str) -> Result<()> {
    if name.starts_with("refs/hopkeel/") && name != INCOMING {
        Ok(())
    } else {
        Err(CoreError::InvalidInput(format!(
            "not a Hopkeel ref: {name:?}"
        )))
    }
}

impl MemRemote {
    /// `push`, also setting `keep` to the lease when given (see `push_keeping`).
    fn push_with(
        &self,
        s: &dyn VaultStore,
        head: &ChangeId,
        force_with_lease: Option<&ChangeId>,
        keep: Option<&str>,
    ) -> Result<PushOutcome> {
        let local = mem(s)?.history();
        let tip = self.tip()?;
        match force_with_lease {
            Some(lease) if tip.as_ref() != Some(lease) => return Ok(PushOutcome::RemoteAhead),
            Some(_) => {}
            None => {
                if tip.as_ref() == Some(head) {
                    return Ok(PushOutcome::Pushed);
                }
                if let Some(t) = &tip {
                    let known = lock(local).commits.contains_key(t);
                    if !known || !s.is_ancestor(t, head)? {
                        return Ok(PushOutcome::RemoteAhead);
                    }
                }
            }
        }
        if let Some(f) = &self.before_push {
            f();
        }
        copy(local, &self.h);
        {
            let mut r = lock(&self.h);
            // The keep ref first, as the git remote's push sets it.
            if let (Some(k), Some(l)) = (keep, force_with_lease) {
                r.refs.insert(k.into(), l.clone());
            }
            // Compare-and-swap, as the git remote's push is.
            if r.refs.get(MAIN) != tip.as_ref() {
                return Ok(PushOutcome::RemoteAhead);
            }
            r.refs.insert(MAIN.into(), head.clone());
        }
        lock(local).refs.insert(INCOMING.into(), head.clone());
        Ok(PushOutcome::Pushed)
    }
}

impl SyncProvider for MemRemote {
    fn tip(&self) -> Result<Option<ChangeId>> {
        Ok(lock(&self.h).refs.get(MAIN).cloned())
    }

    fn fetch(&self, s: &mut dyn VaultStore) -> Result<Option<ChangeId>> {
        copy(&self.h, mem(s)?.history());
        let tip = self.tip()?;
        s.set_ref(INCOMING, tip.as_ref())?;
        Ok(tip)
    }

    fn push(
        &self,
        s: &dyn VaultStore,
        head: &ChangeId,
        force_with_lease: Option<&ChangeId>,
    ) -> Result<PushOutcome> {
        self.push_with(s, head, force_with_lease, None)
    }

    fn push_keeping(
        &self,
        s: &dyn VaultStore,
        head: &ChangeId,
        lease: &ChangeId,
        keep: &str,
    ) -> Result<PushOutcome> {
        check_ref(keep)?;
        self.push_with(s, head, Some(lease), Some(keep))
    }

    fn clone_into(&self, dir: &Path) -> Result<Box<dyn VaultStore>> {
        let mut s = store::create(dir)?;
        self.fetch(&mut s)?;
        Ok(Box::new(s))
    }

    fn is_empty(&self) -> Result<bool> {
        Ok(self.tip()?.is_none())
    }

    fn push_ref(&self, _: &dyn VaultStore, name: &str, bytes: &[u8]) -> Result<()> {
        check_ref(name)?;
        if bytes.len() > MAX_REF_BYTES {
            return Err(CoreError::InvalidInput("ref payload too large".into()));
        }
        let mut r = lock(&self.h);
        let tree = Tree::from([(DATA.to_owned(), bytes.to_vec())]);
        let id = r.add(tree, vec![], "hopkeel ref", None)?;
        r.refs.insert(name.to_owned(), id);
        Ok(())
    }

    fn fetch_refs(&self, _: &mut dyn VaultStore, prefix: &str) -> Result<Vec<RefPayload>> {
        if !prefix.ends_with('/') {
            return Err(CoreError::InvalidInput(format!(
                "ref prefix must end in '/': {prefix:?}"
            )));
        }
        let r = lock(&self.h);
        Ok(r.refs
            .iter()
            .filter(|(n, _)| n.starts_with(prefix))
            .map(|(n, id)| {
                let data = r.get(id).ok().and_then(|c| c.tree.get(DATA).cloned());
                (n.clone(), data)
            })
            .collect())
    }

    fn delete_ref(&self, name: &str) -> Result<()> {
        check_ref(name)?;
        lock(&self.h).refs.remove(name);
        Ok(())
    }
}
