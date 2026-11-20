//! Who a secret is sealed to (spec §6.4).

use std::collections::{BTreeMap, BTreeSet, HashSet};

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
    let targets = HashSet::from([Node::Secret(secret)]);
    let mut people: BTreeSet<EntityId> = p
        .members
        .iter()
        .filter(|m| m.role == Role::Admin)
        .map(|m| m.id)
        .collect();
    let referrers = Index::of(tree)?.referrers(p, &targets);
    if referrers.is_empty() {
        people.extend(creator);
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
    let mut out = BTreeMap::new();
    for m in p.members.iter().filter(|m| people.contains(&m.id)) {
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
    Ok(out.into_values().collect())
}

/// The person whose signed change most recently added `path` as of `at`: the newest change in
/// which the file appears and none of its parents has it. None when that change carries no
/// manifest, or one whose signature does not verify against the device `p` lists for it.
pub fn creator_of(
    p: &Policy,
    store: &dyn VaultStore,
    at: &ChangeId,
    path: &str,
) -> Result<Option<EntityId>> {
    for c in store.range(None, at)?.iter().rev() {
        if store.read_at(c, path)?.is_none() {
            continue;
        }
        // Added here only if no parent had it: a merge that brings it in is not its creator.
        let mut existed = false;
        for parent in store.parents(c)? {
            existed |= store.read_at(&parent, path)?.is_some();
        }
        if existed {
            continue;
        }
        let Some(Ok(signed)) = extract(&store.message(c)?) else {
            return Ok(None);
        };
        let m = &signed.manifest;
        let verified = p
            .member(m.person)
            .and_then(|x| x.devices.iter().find(|d| d.id == m.device))
            .and_then(|d| ssh_key::PublicKey::from_openssh(&d.ssh).ok())
            .is_some_and(|k| signed.verify_signature(&k).is_ok());
        return Ok(verified.then_some(m.person));
    }
    Ok(None)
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
