use std::collections::HashMap;
use std::path::PathBuf;

use serde::{Deserialize, Serialize};

use super::{Tree, ACCESS_FILE, MEMBERS_DIR, RULES_FILE};
use crate::model::EntityId;
use crate::vault::LoadError;
use crate::{CoreError, Result};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Role {
    Admin,
    /// Also what a file with no `role` gets: never more than it says.
    #[default]
    Member,
}

/// One `[[device]]` of a members file.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Device {
    pub id: EntityId,
    /// Empty in files the first (provisional) anchor wrote.
    #[serde(default)]
    pub name: String,
    /// The device's age recipient. Empty in provisional files: such a device receives no secrets.
    #[serde(default)]
    pub age: String,
    /// OpenSSH public key line; signs this device's changes.
    pub ssh: String,
    /// Unix seconds.
    pub added: i64,
    /// The device that added this one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub added_by: Option<EntityId>,
}

/// `.hopkeel/members/<slug>.toml`. The slug is the file name, not a key in the file.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Member {
    pub id: EntityId,
    #[serde(skip)]
    pub slug: String,
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub role: Role,
    /// The person's recovery age recipient.
    pub recovery: String,
    #[serde(rename = "device", default)]
    pub devices: Vec<Device>,
}

/// The members of a vault at one point. Git team vaults have one fixed rule (owner, 2026-11-23):
/// admins add and remove people and make admins; every member reads and changes everything.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Policy {
    pub members: Vec<Member>,
    /// Files that did not load and were skipped.
    pub errors: Vec<LoadError>,
    /// Made by a test build with folder access: `.hopkeel/access.toml` holds a grant, or
    /// `.hopkeel/rules.toml` turns on the admin-only rule, or either does not parse (fail closed).
    /// Such a team vault opens read-only ([`crate::vault::FOLDER_ACCESS_VAULT`]); it is never
    /// widened silently, since members would then be unable to open values never sealed to them.
    /// An admin's [`crate::vault::Vault::make_standard`] re-seals every value, then drops the files.
    pub folder_access: bool,
}

/// What an old `access.toml` holds, as far as telling it had folder access goes.
#[derive(Deserialize)]
struct OldAccess {
    #[serde(default)]
    grant: Vec<toml::Value>,
}

/// What an old `rules.toml` holds, as far as telling its admin-only rule was on goes.
#[derive(Deserialize)]
struct OldRules {
    #[serde(default)]
    admin_only_secrets: bool,
}

fn parse<T: serde::de::DeserializeOwned>(bytes: &[u8]) -> Result<T> {
    let text = std::str::from_utf8(bytes).map_err(|_| CoreError::Parse("not UTF-8".into()))?;
    Ok(toml::from_str(text)?)
}

impl Member {
    /// The file body; the slug is the file name, so it is not written.
    pub fn to_toml(&self) -> Result<String> {
        toml::to_string(self).map_err(|e| CoreError::Parse(e.to_string()))
    }
    pub(crate) fn parse(bytes: &[u8]) -> Result<Member> {
        parse(bytes)
    }
}

impl Policy {
    /// Never fails over a bad file: it is listed in `errors` and skipped. Errs only when the
    /// tree itself cannot be listed or read.
    pub fn load(tree: &dyn Tree) -> Result<Policy> {
        let mut p = Policy::default();
        let fail = |path: &str, e: CoreError| LoadError {
            path: PathBuf::from(path),
            reason: e.to_string(),
        };
        let mut parsed = vec![];
        for path in tree.list()? {
            let Some(slug) = path
                .strip_prefix(MEMBERS_DIR)
                .and_then(|r| r.strip_prefix('/'))
                .and_then(|r| r.strip_suffix(".toml"))
                .filter(|s| !s.is_empty() && !s.contains('/'))
            else {
                continue;
            };
            let bytes = tree.read(&path)?.unwrap_or_default();
            match Member::parse(&bytes) {
                Ok(mut m) => {
                    m.slug = slug.into();
                    parsed.push((path, m));
                }
                Err(e) => p.errors.push(fail(&path, e)),
            }
        }
        // A duplicated person id makes every file carrying it untrustworthy: load none of them.
        let mut count: HashMap<EntityId, usize> = HashMap::new();
        parsed
            .iter()
            .for_each(|(_, m)| *count.entry(m.id).or_default() += 1);
        for (path, m) in parsed {
            if count[&m.id] > 1 {
                p.errors
                    .push(fail(&path, CoreError::Parse("duplicate person id".into())));
            } else {
                p.members.push(m);
            }
        }
        p.folder_access = Policy::folder_access_in(tree)?;
        Ok(p)
    }

    /// [`Policy::folder_access`] as `tree`'s two old files say, without loading the members.
    pub(crate) fn folder_access_in(tree: &dyn Tree) -> Result<bool> {
        let mut on = false;
        if let Some(bytes) = tree.read(ACCESS_FILE)? {
            on |= parse::<OldAccess>(&bytes).map_or(true, |a| !a.grant.is_empty());
        }
        if let Some(bytes) = tree.read(RULES_FILE)? {
            on |= parse::<OldRules>(&bytes).map_or(true, |r| r.admin_only_secrets);
        }
        Ok(on)
    }

    pub fn member(&self, person: EntityId) -> Option<&Member> {
        self.members.iter().find(|m| m.id == person)
    }

    /// The one device whose `ssh` key is `key` (compared without the comment). None when no
    /// device or more than one has it.
    pub fn device_by_key(&self, key: &ssh_key::PublicKey) -> Option<(&Member, &Device)> {
        let mut hits = self.members.iter().flat_map(|m| {
            m.devices
                .iter()
                .filter(|d| same_key(&d.ssh, key))
                .map(move |d| (m, d))
        });
        let first = hits.next()?;
        hits.next().is_none().then_some(first)
    }
}

/// Two OpenSSH public key lines hold the same key (comments ignored); false if either is bad.
pub(crate) fn same_key_text(a: &str, b: &str) -> bool {
    ssh_key::PublicKey::from_openssh(b).is_ok_and(|k| same_key(a, &k))
}

pub(super) fn same_key(ssh: &str, key: &ssh_key::PublicKey) -> bool {
    ssh_key::PublicKey::from_openssh(ssh).is_ok_and(|k| k.key_data() == key.key_data())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::policy::fixture::*;

    /// A vault a test build gave folder access is told apart by what its files say (an empty
    /// grants file is what removals wrote before), and a file that doesn't parse counts (fail
    /// closed).
    #[test]
    fn folder_access_is_told_from_grants_or_the_admin_only_rule() {
        let w = World::new();
        assert!(!w.policy.folder_access);
        let with = |path: &str, body: &str| {
            let mut t = w.tree.clone();
            t.insert(path.into(), body.as_bytes().to_vec());
            Policy::load(&t).unwrap().folder_access
        };
        assert!(!with(ACCESS_FILE, ""));
        assert!(!with(RULES_FILE, "admin_only_secrets = false\n"));
        let grant = format!(
            "[[grant]]\nperson = \"{}\"\narea = \"prod/\"\nlevel = \"viewer\"\n",
            w.prod.id
        );
        assert!(with(ACCESS_FILE, &grant));
        assert!(with(RULES_FILE, "admin_only_secrets = true\nversion = 2\n"));
        assert!(with(ACCESS_FILE, "[[grant"));
        assert!(with(RULES_FILE, "admin_only_secrets = ["));
    }

    #[test]
    fn device_by_key_ignores_comment_and_refuses_ambiguity() {
        let w = World::new();
        let mut key = w.prod_key.public_key().clone();
        key.set_comment("other comment");
        let (m, d) = w.policy.device_by_key(&key).unwrap();
        assert_eq!((m.id, d.id), (w.prod.id, w.prod.devices[0].id));
        let mut twice = w.policy.clone();
        twice.members[0].devices.push(w.prod.devices[0].clone());
        assert!(twice.device_by_key(&key).is_none());
    }

    #[test]
    fn bad_member_file_is_a_load_error_not_a_failure() {
        let w = World::new();
        let mut t = w.tree.clone();
        t.insert(format!("{MEMBERS_DIR}/broken.toml"), b"id = [".to_vec());
        t.insert(
            format!("{MEMBERS_DIR}/extra.toml"),
            format!("{}bogus = 1\n", w.viewer.to_toml().unwrap())
                .replace(&w.viewer.id.to_string(), &EntityId::new().to_string())
                .into_bytes(),
        );
        // Two files claiming one person: neither loads.
        let mut dup = w.staging.clone();
        dup.role = Role::Admin;
        t.insert(
            format!("{MEMBERS_DIR}/dup.toml"),
            dup.to_toml().unwrap().into_bytes(),
        );
        let p = Policy::load(&t).unwrap();
        let bad: Vec<_> = p.errors.iter().map(|e| e.path.clone()).collect();
        assert_eq!(bad.len(), 4, "{:?}", p.errors);
        assert!(p.member(w.staging.id).is_none());
        assert!(p.member(w.admin.id).is_some() && p.member(w.prod.id).is_some());

        // A provisional file (Task 2's anchor: no names, no age keys) still loads, as a member
        // when it has no role.
        let provisional = format!(
            "id = \"{}\"\nrecovery = \"{}\"\n\n[[device]]\nid = \"{}\"\nssh = \"{}\"\nadded = 1\n",
            EntityId::new(),
            w.admin.recovery,
            EntityId::new(),
            w.admin.devices[0].ssh
        );
        let mut t = BTreeMap::new();
        t.insert(format!("{MEMBERS_DIR}/p.toml"), provisional.into_bytes());
        let p = Policy::load(&t).unwrap();
        assert!(p.errors.is_empty(), "{:?}", p.errors);
        let m = &p.members[0];
        assert_eq!(
            (m.role, m.slug.as_str(), m.name.as_str()),
            (Role::Member, "p", "")
        );
        assert_eq!(m.devices[0].age, "");
    }

    use std::collections::BTreeMap;
}
