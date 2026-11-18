use std::path::{Path, PathBuf};

use git2::{ErrorCode, Oid, Repository, Signature};

use crate::Result;

/// The local git repository backing one vault.
pub struct VaultRepo {
    repo: Repository,
}

impl VaultRepo {
    pub fn init(root: &Path) -> Result<VaultRepo> {
        Ok(VaultRepo {
            repo: Repository::init(root)?,
        })
    }

    pub fn open(root: &Path) -> Result<VaultRepo> {
        Ok(VaultRepo {
            // NO_SEARCH: a vault nested in another repo must not commit into the parent.
            repo: Repository::open_ext(
                root,
                git2::RepositoryOpenFlags::NO_SEARCH,
                [] as [&Path; 0],
            )?,
        })
    }

    /// Commit exactly `paths` (vault-relative; a missing file is staged as a deletion).
    /// The index is reset to HEAD first, so nothing else can ride along. If the result
    /// equals HEAD no commit is made and HEAD's id is returned.
    pub fn commit_paths(&self, paths: &[PathBuf], message: &str) -> Result<Oid> {
        let r = &self.repo;
        let parent = match r.head() {
            Ok(h) => Some(h.peel_to_commit()?),
            Err(e) if e.code() == ErrorCode::UnbornBranch => None,
            Err(e) => return Err(e.into()),
        };
        let mut index = r.index()?;
        match &parent {
            Some(p) => index.read_tree(&p.tree()?)?,
            None => index.clear()?,
        }
        let root = r.workdir().expect("vault repos are not bare");
        for p in paths {
            if root.join(p).symlink_metadata().is_ok() {
                index.add_path(p)?;
            } else {
                match index.remove_path(p) {
                    Err(e) if e.code() != ErrorCode::NotFound => return Err(e.into()),
                    _ => {}
                }
            }
        }
        index.write()?;
        let tree_id = index.write_tree()?;
        if let Some(p) = &parent {
            if p.tree_id() == tree_id {
                return Ok(p.id());
            }
        }
        let sig = r
            .signature()
            .or_else(|_| Signature::now("Hopline", "hopline@localhost"))?;
        let tree = r.find_tree(tree_id)?;
        let parents: Vec<_> = parent.iter().collect();
        Ok(r.commit(Some("HEAD"), &sig, &sig, message, &tree, &parents)?)
    }
}
