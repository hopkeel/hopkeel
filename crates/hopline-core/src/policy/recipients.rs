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

/// The person who first added `path` as of `at`: the OLDEST change in which the file appears
/// while no parent has it and that carries a manifest bound to that change (listing `path` with
/// the change's own sha256 of it, and the change's own parents). Unsigned or unbound changes
/// are skipped, so deleting and re-adding a file, or copying a manifest onto another change,
/// never makes someone its creator. None when no such change exists or its signature does not
/// verify against the device `p` lists for it; a manifest that does not parse is an error.
pub fn creator_of(
    p: &Policy,
    store: &dyn VaultStore,
    at: &ChangeId,
    path: &str,
) -> Result<Option<EntityId>> {
    for c in store.range(None, at)? {
        let Some(bytes) = store.read_at(&c, path)? else {
            continue;
        };
        let parents = store.parents(&c)?;
        let mut existed = false;
        for parent in &parents {
            existed |= store.read_at(parent, path)?.is_some();
        }
        if existed {
            continue;
        }
        let signed = match extract(&store.message(&c)?) {
            None => continue,
            Some(s) => s?,
        };
        let m = &signed.manifest;
        let sha = data_encoding::HEXLOWER.encode(&sha2::Sha256::digest(&bytes));
        let bound = m.parents.iter().eq(parents.iter().map(|x| &x.0))
            && m.files
                .iter()
                .any(|f| f.path == path && f.sha256.as_deref() == Some(sha.as_str()));
        if !bound {
            continue;
        }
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
