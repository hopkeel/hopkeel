//! Who a secret is sealed to (spec §6.4).

use std::collections::{BTreeMap, BTreeSet, HashSet};

use sha2::Digest;

use super::access::{Level, Policy, Role};
use super::refs::{Index, Node};
use super::Tree;
use crate::change::extract;
use crate::model::EntityId;
use crate::store::{ChangeId, VaultStore};
use crate::Result;

/// Every device and the recovery key of (a) all admins and (b) everyone who can read an area
/// holding a host (or folder settings) that references `secret`, through identities, keys and
/// jump hosts. A secret nothing references goes to `creator` (see [`creator_of`]) and the
/// admins. Sorted and deduplicated; a key that does not parse (a provisional device) is skipped.
pub fn readers_of(
    p: &Policy,
    secret: EntityId,
    tree: &dyn Tree,
    creator: Option<EntityId>,
) -> Result<Vec<age::x25519::Recipient>> {
    let r = Readers::new(p, tree)?;
    let people = r.people(secret, || Ok(creator))?;
    Ok(r.keys(&people).into_values().collect())
}

/// [`readers_of`] for many secrets of one policy and tree: the reference index is built once.
pub(crate) struct Readers<'a> {
    p: &'a Policy,
    idx: Index,
}

impl<'a> Readers<'a> {
    pub(crate) fn new(p: &'a Policy, tree: &dyn Tree) -> Result<Self> {
        Ok(Readers {
            p,
            idx: Index::of(tree)?,
        })
    }

    /// The people who read `secret`. `creator` is asked only for a secret nothing references,
    /// so the history walk behind it runs only when it matters.
    pub(crate) fn people(
        &self,
        secret: EntityId,
        creator: impl FnOnce() -> Result<Option<EntityId>>,
    ) -> Result<BTreeSet<EntityId>> {
        let p = self.p;
        let targets = HashSet::from([Node::Secret(secret)]);
        let mut people: BTreeSet<EntityId> = p
            .members
            .iter()
            .filter(|m| m.role == Role::Admin)
            .map(|m| m.id)
            .collect();
        let referrers = self.idx.referrers(p, &targets);
        if referrers.is_empty() {
            people.extend(creator()?);
        }
        // An area that is admins only (None) adds no one beyond the admins.
        for areas in referrers.into_iter().flatten() {
            people.extend(
                p.members
                    .iter()
                    .filter(|m| areas.iter().any(|a| p.level(m.id, a) >= Level::Viewer))
                    .map(|m| m.id),
            );
        }
        Ok(people)
    }

    /// Every device key and recovery key of `people` that parses, by its text.
    pub(crate) fn keys(
        &self,
        people: &BTreeSet<EntityId>,
    ) -> BTreeMap<String, age::x25519::Recipient> {
        let mut out = BTreeMap::new();
        for m in self.p.members.iter().filter(|m| people.contains(&m.id)) {
            let keys = m
                .devices
                .iter()
                .map(|d| d.age.as_str())
                .chain([m.recovery.as_str()]);
            for k in keys {
                if let Ok(r) = k.parse::<age::x25519::Recipient>() {
                    out.insert(r.to_string(), r);
                }
            }
        }
        out
    }

    /// What references each secret, for showing it: the label and kind of its first referrer.
    pub(crate) fn label(&self, secret: EntityId) -> (String, String) {
        self.idx.label_of(secret).unwrap_or_else(|| {
            let id = secret.to_string();
            (
                format!("unused secret {}", &id[..8.min(id.len())]),
                "secret".into(),
            )
        })
    }
}

/// One secret to rotate after a removal: what it is, never its value.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RotateItem {
    pub secret: EntityId,
    pub label: String,
    pub kind: String,
}

/// The secrets in `tree` the `removed` people or devices could read under `before` (they keep
/// those versions: git history), by label and kind, sorted by label. `after` is the policy
/// without them: a removed device whose person stays still had its own key on everything that
/// person reads, so it is listed too. A secret nothing references is listed whenever anyone is
/// removed, since its creator (who reads it) is not known here and listing too much is safe.
pub fn rotation_list(
    before: &Policy,
    _after: &Policy,
    removed: &[EntityId],
    tree: &dyn Tree,
) -> Result<Vec<RotateItem>> {
    let gone: BTreeSet<EntityId> = before
        .members
        .iter()
        .filter(|m| removed.contains(&m.id) || m.devices.iter().any(|d| removed.contains(&d.id)))
        .map(|m| m.id)
        .collect();
    if gone.is_empty() {
        return Ok(vec![]);
    }
    let r = Readers::new(before, tree)?;
    let mut out = vec![];
    for path in tree.list()? {
        let Some(secret) = secret_of(&path) else {
            continue;
        };
        let mut unreferenced = false;
        let people = r.people(secret, || {
            unreferenced = true;
            Ok(None)
        })?;
        if unreferenced || !people.is_disjoint(&gone) {
            let (label, kind) = r.label(secret);
            out.push(RotateItem {
                secret,
                label,
                kind,
            });
        }
    }
    out.sort_by(|a, b| (&a.label, &a.kind).cmp(&(&b.label, &b.kind)));
    Ok(out)
}

/// The secret id of a `secrets/<id>.age` path.
pub(crate) fn secret_of(path: &str) -> Option<EntityId> {
    let name = path.strip_prefix("secrets/")?.strip_suffix(".age")?;
    let id = ulid::Ulid::from_string(name).ok()?;
    Some(EntityId::from_bytes(id.to_bytes()))
}

/// The person who added `path` as of `at`, when that is certain. The adders are the changes
/// that have the file while none of their parents does (signed or not). There must be one
/// adder that is an ancestor of every other (with forks, the order of unrelated changes is up to
/// whoever made them), and it must carry a manifest bound to it: listing `path` with the
/// change's own sha256 of it and the change's own parents, signed by the device `p` lists for
/// it. Otherwise None (the admins only). So deleting and re-adding a file, adding it on a fork,
/// or copying a manifest onto another change never makes someone its creator. A manifest on that
/// earliest adder that does not parse is an error.
pub fn creator_of(
    p: &Policy,
    store: &dyn VaultStore,
    at: &ChangeId,
    path: &str,
) -> Result<Option<EntityId>> {
    let mut adders = vec![];
    for c in store.range(None, at)? {
        if store.read_at(&c, path)?.is_none() {
            continue;
        }
        let mut existed = false;
        for parent in store.parents(&c)? {
            existed |= store.read_at(&parent, path)?.is_some();
        }
        if !existed {
            adders.push(c);
        }
    }
    let mut first = None;
    for e in &adders {
        let mut earliest = true;
        for o in &adders {
            earliest &= store.is_ancestor(e, o)?;
        }
        if earliest {
            first = Some(e);
            break;
        }
    }
    let Some(e) = first else {
        return Ok(None);
    };
    let Some(signed) = extract(&store.message(e)?).transpose()? else {
        return Ok(None);
    };
    let m = &signed.manifest;
    let bytes = store.read_at(e, path)?.unwrap_or_default();
    let sha = data_encoding::HEXLOWER.encode(&sha2::Sha256::digest(&bytes));
    let parents = store.parents(e)?;
    let bound = m.parents.iter().eq(parents.iter().map(|x| &x.0))
        && m.files
            .iter()
            .any(|f| f.path == path && f.sha256.as_deref() == Some(sha.as_str()));
    let verified = bound
        && p.member(m.person)
            .and_then(|x| x.devices.iter().find(|d| d.id == m.device))
            .and_then(|d| ssh_key::PublicKey::from_openssh(&d.ssh).ok())
            .is_some_and(|k| signed.verify_signature(&k).is_ok());
    Ok(verified.then_some(m.person))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::policy::fixture::*;
    use crate::policy::Member;

    fn keys_of(ms: &[&Member]) -> Vec<String> {
        let mut out: Vec<String> = ms
            .iter()
            .flat_map(|m| {
                m.devices
                    .iter()
                    .map(|d| d.age.clone())
                    .chain([m.recovery.clone()])
            })
            .collect();
        out.sort();
        out
    }

    fn readers(w: &World, secret: EntityId, creator: Option<EntityId>) -> Vec<String> {
        readers_of(&w.policy, secret, &w.tree, creator)
            .unwrap()
            .iter()
            .map(ToString::to_string)
            .collect()
    }

    #[test]
    fn readers_of_follows_host_identity_secret_chain() {
        let w = World::new();
        // web (prod/) → identity → key → secret: admins, the prod editor and the prod viewer.
        let want = keys_of(&[&w.admin, &w.prod, &w.viewer]);
        assert_eq!(readers(&w, w.prod_key_secret, None), want);
        assert_eq!(readers(&w, w.prod_totp_secret, None), want);
        // app (staging/) → identity → password.
        assert_eq!(
            readers(&w, w.stg_secret, Some(w.prod.id)),
            keys_of(&[&w.admin, &w.staging])
        );
        // A provisional device (no age key) is skipped, not an error.
        let mut p = w.policy.clone();
        p.members.iter_mut().for_each(|m| m.devices[0].age.clear());
        let got = readers_of(&p, w.stg_secret, &w.tree, None).unwrap();
        assert_eq!(got.len(), 2, "two recovery keys");
    }

    #[test]
    fn unreferenced_secret_goes_to_creator_and_admins() {
        let w = World::new();
        let lone = EntityId::new();
        assert_eq!(
            readers(&w, lone, Some(w.staging.id)),
            keys_of(&[&w.admin, &w.staging])
        );
        assert_eq!(readers(&w, lone, None), keys_of(&[&w.admin]));
    }
}
