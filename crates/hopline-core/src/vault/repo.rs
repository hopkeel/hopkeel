use std::path::{Path, PathBuf};

use git2::{ErrorCode, Index, IndexEntry, IndexTime, Oid, Repository, Signature};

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

    /// Commit exactly `paths` (vault-relative; a missing file is a deletion). The commit
    /// tree is built from HEAD in a private in-memory index, so nothing else can ride
    /// along; the repo's real index is then updated for those paths only. If the tree
    /// equals HEAD no commit is made and HEAD's id is returned.
    pub fn commit_paths(&self, paths: &[PathBuf], message: &str) -> Result<Oid> {
        let r = &self.repo;
        let root = r
            .workdir()
            .ok_or_else(|| git2::Error::from_str("vault repo is bare"))?;
        let parent = match r.head() {
            Ok(h) => Some(h.peel_to_commit()?),
            Err(e) if e.code() == ErrorCode::UnbornBranch => None,
            Err(e) => return Err(e.into()),
        };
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

fn ignore_not_found(
    r: std::result::Result<(), git2::Error>,
) -> std::result::Result<(), git2::Error> {
    match r {
        Err(e) if e.code() != ErrorCode::NotFound => Err(e),
        _ => Ok(()),
    }
}
