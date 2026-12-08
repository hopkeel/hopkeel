//! Who a secret is sealed to (spec §6.4). In a team vault every member reads every secret
//! (owner, 2026-11-23): it is sealed to every member's devices and recovery key.

use std::collections::{BTreeMap, BTreeSet};

use super::access::Policy;
use super::refs::Index;
use super::Tree;
use crate::model::EntityId;
use crate::Result;

/// Every device and the recovery key of every member: who reads each secret. Sorted and
/// deduplicated; a key that does not parse (a provisional device) is skipped.
#[must_use]
pub fn readers_of(p: &Policy) -> Vec<age::x25519::Recipient> {
    let all = p.members.iter().map(|m| m.id).collect();
    keys_of(p, &all).into_values().collect()
}

fn keys_of(p: &Policy, people: &BTreeSet<EntityId>) -> BTreeMap<String, age::x25519::Recipient> {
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
    out
}

/// [`readers_of`] for many secrets of one policy and tree, with each secret's label: the
/// reference index is built once.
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

    /// Whether a host, key, identity or folder names `secret` (a team vault's access token is named by none).
    pub(crate) fn in_use(&self, secret: EntityId) -> bool {
        self.idx.label_of(secret).is_some()
    }

    /// The people who read a secret: every member.
    pub(crate) fn people(&self) -> BTreeSet<EntityId> {
        self.p.members.iter().map(|m| m.id).collect()
    }

    /// Every device key and recovery key of `people` that parses, by its text.
    pub(crate) fn keys(
        &self,
        people: &BTreeSet<EntityId>,
    ) -> BTreeMap<String, age::x25519::Recipient> {
        keys_of(self.p, people)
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
/// those versions in the history), by label and kind, sorted by label. Every member reads every
/// secret, so anyone removed (or any of their devices) could read all of them.
pub fn rotation_list(
    before: &Policy,
    removed: &[EntityId],
    tree: &dyn Tree,
) -> Result<Vec<RotateItem>> {
    let gone = before
        .members
        .iter()
        .any(|m| removed.contains(&m.id) || m.devices.iter().any(|d| removed.contains(&d.id)));
    if !gone {
        return Ok(vec![]);
    }
    let r = Readers::new(before, tree)?;
    let mut out = vec![];
    for path in tree.list()? {
        let Some(secret) = secret_of(&path) else {
            continue;
        };
        let (label, kind) = r.label(secret);
        out.push(RotateItem {
            secret,
            label,
            kind,
        });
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::policy::fixture::*;

    #[test]
    fn every_member_reads_every_secret() {
        let w = World::new();
        let mut want: Vec<String> = w
            .policy
            .members
            .iter()
            .flat_map(|m| {
                m.devices
                    .iter()
                    .map(|d| d.age.clone())
                    .chain([m.recovery.clone()])
            })
            .collect();
        want.sort();
        let got: Vec<String> = readers_of(&w.policy)
            .iter()
            .map(ToString::to_string)
            .collect();
        assert_eq!(got, want);
        // A provisional device (no age key) is skipped, not an error.
        let mut p = w.policy.clone();
        p.members.iter_mut().for_each(|m| m.devices[0].age.clear());
        assert_eq!(readers_of(&p).len(), p.members.len(), "recovery keys only");
    }
}
