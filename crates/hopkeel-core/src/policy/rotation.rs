//! Credentials to rotate after a removal (owner 2026-11-22). The admin's removal writes the list,
//! in the same signed change, to `.hopkeel/rotate/<removal>.toml`; an item is closed by a mark at
//! `.hopkeel/rotate/<removal>/<secret>.toml`. One file per removal and per mark, so concurrent
//! removals and marks never touch one file. Peers judge both through [`super::may_write`]: a list
//! is an admin's to write; a member may add or update only a mark that names them, for an item of
//! a list already there, of a credential they could change.

use serde::{Deserialize, Serialize};

use super::recipients::rotation_list;
use super::refs::{parse, Index};
use super::{Policy, Tree};
use crate::model::EntityId;
use crate::Result;

/// Where the lists and their marks live.
pub const ROTATE_DIR: &str = ".hopkeel/rotate";

/// What an item is, for the words and the action the UI shows.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CredKind {
    /// A key's private text (its passphrase rides along: rotating the key closes both).
    SshKey,
    /// An identity's login password.
    Password,
    ProxyPassword,
    /// A one-time code secret.
    Totp,
    /// A sealed environment value.
    Env,
    /// A key's passphrase listed without its key.
    Passphrase,
    /// A sealed value nothing references.
    Secret,
}

/// One credential the removed person or device could read: what it is and where it sits, never
/// its value.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RotationItem {
    pub secret: EntityId,
    pub label: String,
    pub kind: CredKind,
    /// What names it: `host:<id>`, `identity:<id>`, `key:<id>` or `folder:<a/b>`; none when
    /// nothing does. With `role`, finds the value that replaced it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub owner: Option<String>,
    /// Its role there: `password`, `totp`, `proxy`, `env:<NAME>`, `secret`, `passphrase`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub role: Option<String>,
    /// Hosts using it when it was listed.
    pub hosts: u32,
}

/// One removal's list.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RotationList {
    /// Unix seconds.
    pub at: i64,
    /// The person removed, or whose device was.
    pub person: EntityId,
    /// Their name then.
    pub name: String,
    /// The device's name, for a device removal.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub device: Option<String>,
    #[serde(default)]
    pub items: Vec<RotationItem>,
}

/// Who closed an item (or, for a key, replaced it and has yet to take the old key off).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RotationMark {
    /// The person; peers refuse a member's mark naming anyone else.
    pub by: EntityId,
    /// Unix seconds.
    pub at: i64,
    /// The key that replaced it (key rotation, old key not removed yet).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub new_key: Option<EntityId>,
    pub done: bool,
}

/// How long someone else's pending mark holds an item before any member who may change the
/// credential may take it over (tiny round, N1).
pub const MARK_TAKEOVER_SECS: i64 = 7 * 24 * 3600;

/// Whether `new` may replace someone else's mark `old`: `old` is pending and at least
/// [`MARK_TAKEOVER_SECS`] older than `new` (each `at` is its writer's clock, as every time in a
/// vault is; a member allowed to take over could change the credential anyway).
#[must_use]
pub fn taken_over(old: &RotationMark, new: &RotationMark) -> bool {
    !old.done && new.at.saturating_sub(old.at) >= MARK_TAKEOVER_SECS
}

/// `.hopkeel/rotate/<removal>.toml`.
#[must_use]
pub fn rotation_list_path(removal: EntityId) -> String {
    format!("{ROTATE_DIR}/{removal}.toml")
}

/// `.hopkeel/rotate/<removal>/<secret>.toml`.
#[must_use]
pub fn rotation_mark_path(removal: EntityId, secret: EntityId) -> String {
    format!("{ROTATE_DIR}/{removal}/{secret}.toml")
}

/// The removal and secret of a mark's path, spelt exactly as [`rotation_mark_path`] spells it;
/// None for any other path.
pub(crate) fn mark_of(path: &str) -> Option<(EntityId, EntityId)> {
    let rest = path.strip_prefix(ROTATE_DIR)?.strip_prefix('/')?;
    let (removal, file) = rest.split_once('/')?;
    let secret = file.strip_suffix(".toml")?;
    let ids: (EntityId, EntityId) = (removal.parse().ok()?, secret.parse().ok()?);
    // Exactly the canonical spelling: an id parses in lower case too (review round 1, M1).
    (path == rotation_mark_path(ids.0, ids.1)).then_some(ids)
}

/// The removal of a list's path; None for any other path.
pub(crate) fn list_of(path: &str) -> Option<EntityId> {
    let rest = path.strip_prefix(ROTATE_DIR)?.strip_prefix('/')?;
    let id: EntityId = rest.strip_suffix(".toml")?.parse().ok()?;
    (path == rotation_list_path(id)).then_some(id)
}

pub(crate) fn read_list(t: &dyn Tree, removal: EntityId) -> Result<Option<RotationList>> {
    Ok(t.read(&rotation_list_path(removal))?
        .and_then(|b| parse(&b)))
}

pub(crate) fn read_mark(
    t: &dyn Tree,
    removal: EntityId,
    secret: EntityId,
) -> Result<Option<RotationMark>> {
    Ok(t.read(&rotation_mark_path(removal, secret))?
        .and_then(|b| parse(&b)))
}

/// What the `removed` people or devices could read in `tree` under `before` (see
/// [`rotation_list`]), with where each sits and how many hosts use it. A key's passphrase is left
/// out when its key is listed: rotating the key replaces both.
pub(crate) fn items_for(
    before: &Policy,
    removed: &[EntityId],
    tree: &dyn Tree,
) -> Result<Vec<RotationItem>> {
    let listed = rotation_list(before, before, removed, tree)?;
    let idx = Index::of(tree)?;
    let mut out = vec![];
    for r in &listed {
        let (owner, role, kind) = match idx.owner_of(r.secret) {
            Some((o, role, k)) => (Some(o), Some(role), k),
            None => (None, None, CredKind::Secret),
        };
        if kind == CredKind::Passphrase {
            let key_listed = owner.as_deref().is_some_and(|o| {
                listed.iter().any(|x| {
                    idx.owner_of(x.secret)
                        .is_some_and(|(xo, xr, _)| xo == o && xr == "secret")
                })
            });
            if key_listed {
                continue;
            }
        }
        out.push(RotationItem {
            secret: r.secret,
            label: r.label.clone(),
            kind,
            hosts: idx.hosts_reaching(r.secret),
            owner,
            role,
        });
    }
    Ok(out)
}

/// The credential a mark on `item` is judged against in `tree` (review round 1, I1): the value in
/// the item's place now, or, for a key whose mark already links a new key (`linked`), the new
/// key's. None when that place is gone or nothing uses it any more: then only an admin may mark.
pub(crate) fn mark_target(
    tree: &dyn Tree,
    item: &RotationItem,
    linked: Option<EntityId>,
) -> Result<Option<EntityId>> {
    let idx = Index::of(tree)?;
    let place = match (item.kind, linked, &item.owner, &item.role) {
        (CredKind::SshKey, Some(k), _, _) => Some((format!("key:{k}"), "secret".to_owned())),
        (_, _, Some(o), Some(r)) => Some((o.clone(), r.clone())),
        _ => None,
    };
    Ok(place
        .and_then(|(o, r)| idx.secret_at(&o, &r))
        .filter(|s| idx.referenced(*s)))
}

/// Whether the change from `before` to `after` is a key rotation from `old_owner` (`key:<id>`)
/// to key `new`: `new` is added here, the identities that used the old key now use it, and none
/// uses the old one. Only such a change may link a new key to an item (review round 1, I2).
pub(crate) fn switches_to(
    before: &dyn Tree,
    after: &dyn Tree,
    old_owner: Option<&str>,
    new: EntityId,
) -> Result<bool> {
    let Some(old) = old_owner
        .and_then(|o| o.strip_prefix("key:"))
        .and_then(|k| k.parse::<EntityId>().ok())
    else {
        return Ok(false);
    };
    let (b, a) = (Index::of(before)?, Index::of(after)?);
    Ok(old != new
        && !b.has(&super::refs::Node::Key(new))
        && a.has(&super::refs::Node::Key(new))
        && b.key_users(old) > 0
        && a.key_users(old) == 0
        && a.key_users(new) >= b.key_users(old))
}

/// The secret that `owner`'s `role` names in `tree` now; None when it is gone.
pub(crate) fn current_secret(tree: &dyn Tree, owner: &str, role: &str) -> Result<Option<EntityId>> {
    Ok(Index::of(tree)?.secret_at(owner, role))
}
