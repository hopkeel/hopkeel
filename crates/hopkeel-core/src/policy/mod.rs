//! Who is in a team vault and what each person may do (M3-R6, M3-R7), and who may read each
//! secret (spec §6.4). Pure over [`Tree`]: no filesystem access here, so the verifier can
//! evaluate the policy at any change id.

mod access;
mod recipients;
mod refs;
mod write;

use std::collections::BTreeMap;

pub(crate) use access::{access_toml, rules_toml, same_key_text};
pub use access::{Device, Grant, Level, Member, Policy, Role};
pub use recipients::{creator_of, readers_of, rotation_list, RotateItem};
pub(crate) use recipients::{secret_of, Readers};
pub use write::may_write;

use crate::store::{ChangeId, VaultStore};
use crate::Result;

pub const META_FILE: &str = ".hopkeel/vault.toml";
pub const MEMBERS_DIR: &str = ".hopkeel/members";
pub const ACCESS_FILE: &str = ".hopkeel/access.toml";
/// The vault's team rules (admins only), read into [`Policy`].
pub const RULES_FILE: &str = ".hopkeel/rules.toml";
/// Why a member may not add, change or remove a key or password while the admin-only rule is on
/// (UI and core).
pub const ADMIN_ONLY_SECRETS: &str =
    "Only admins can add, change or remove keys and passwords in this vault.";

/// A vault's files at one point: a change, or the working tree. Paths are vault-relative and
/// `/`-separated.
pub trait Tree {
    /// The file's bytes; None if it does not exist.
    fn read(&self, path: &str) -> Result<Option<Vec<u8>>>;
    /// Every file path.
    fn list(&self) -> Result<Vec<String>>;
}

/// The tree as of one change.
impl Tree for (&dyn VaultStore, &ChangeId) {
    fn read(&self, path: &str) -> Result<Option<Vec<u8>>> {
        self.0.read_at(self.1, path)
    }
    fn list(&self) -> Result<Vec<String>> {
        self.0.list_at(self.1)
    }
}

/// An in-memory tree (path → bytes).
impl Tree for BTreeMap<String, Vec<u8>> {
    fn read(&self, path: &str) -> Result<Option<Vec<u8>>> {
        Ok(self.get(path).cloned())
    }
    fn list(&self) -> Result<Vec<String>> {
        Ok(self.keys().cloned().collect())
    }
}

#[cfg(test)]
pub(crate) mod fixture;

/// An age recipient text in its canonical form (parsed, then printed), so two spellings of one
/// key compare equal; text that doesn't parse is kept as it is.
pub(crate) fn canon_age(s: &str) -> String {
    s.trim()
        .parse::<age::x25519::Recipient>()
        .map_or_else(|_| s.to_owned(), |r| r.to_string())
}
