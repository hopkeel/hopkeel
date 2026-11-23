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

/// Ordered: `None < Viewer < Editor`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Level {
    None,
    Viewer,
    Editor,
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

/// One `[[grant]]` of `.hopkeel/access.toml`. `area` is a host folder (`"prod/"`,
/// `"prod/databases/"`), `"snippets/"` or `"views/"`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Grant {
    pub person: EntityId,
    pub area: String,
    pub level: Level,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct AccessFile {
    #[serde(rename = "grant", default)]
    grants: Vec<Grant>,
}

/// The members and grants of a vault at one point.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Policy {
    pub members: Vec<Member>,
    pub grants: Vec<Grant>,
    /// Files that did not load and were skipped. A bad `access.toml` gives no grants at all:
    /// dropping only the bad rule could leave a wider one nearer the root in force.
    pub errors: Vec<LoadError>,
    /// "Only admins can add, change or remove keys and passwords" (`.hopkeel/rules.toml`, off by
    /// default): a member's change touches no sealed value at all (no add, change, removal or
    /// re-seal: an admin's device re-encrypts). A rules file that doesn't load turns it on.
    pub admin_only_secrets: bool,
    /// The rule is written in its strict form (`version = 2`, review I3). A v1 rule, as R2 wrote
    /// it, keeps its old meaning when history is judged: only adding a sealed value is admins only.
    /// A rules file that doesn't load counts as strict.
    pub admin_only_strict: bool,
}

/// `.hopkeel/rules.toml`: the vault's team rules. Unknown keys are ignored so a newer build's
/// rule never makes an older build drop the ones it knows.
#[derive(Serialize, Deserialize)]
struct RulesFile {
    #[serde(default)]
    admin_only_secrets: bool,
    /// 2: the strict admin-only rule (no add, change, removal or re-seal by a member). Absent (1):
    /// R2's add-only meaning.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    version: Option<u32>,
}

/// The strict form of the admin-only rule.
const RULES_STRICT: u32 = 2;

/// The rules as `rules.toml` holds them; the rule is written in its strict form.
pub(crate) fn rules_toml(admin_only_secrets: bool) -> Result<String> {
    toml::to_string(&RulesFile {
        admin_only_secrets,
        version: admin_only_secrets.then_some(RULES_STRICT),
    })
    .map_err(|e| CoreError::Parse(e.to_string()))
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

/// The grants as `access.toml` holds them.
pub(crate) fn access_toml(grants: &[Grant]) -> Result<String> {
    toml::to_string(&AccessFile {
        grants: grants.to_vec(),
    })
    .map_err(|e| CoreError::Parse(e.to_string()))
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
        if let Some(bytes) = tree.read(ACCESS_FILE)? {
            match parse::<AccessFile>(&bytes) {
                Ok(a) => p.grants = a.grants,
                Err(e) => p.errors.push(fail(ACCESS_FILE, e)),
            }
        }
        if let Some(bytes) = tree.read(RULES_FILE)? {
            match parse::<RulesFile>(&bytes) {
                Ok(r) => {
                    p.admin_only_secrets = r.admin_only_secrets;
                    p.admin_only_strict =
                        r.admin_only_secrets && r.version.unwrap_or(1) >= RULES_STRICT;
                }
                Err(e) => {
                    p.admin_only_secrets = true;
                    p.admin_only_strict = true;
                    p.errors.push(fail(RULES_FILE, e));
                }
            }
        }
        Ok(p)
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

    /// `person`'s level on `area`: admins are editors everywhere; otherwise the grant on the
    /// nearest enclosing area wins (the most restrictive if one area has several), and with no
    /// rule anywhere on the path it is `None`. The root (`""`) has no rules: admins only.
    pub fn level(&self, person: EntityId, area: &str) -> Level {
        match self.member(person).map(|m| m.role) {
            Some(Role::Admin) => return Level::Editor,
            Some(Role::Member) => {}
            None => return Level::None,
        }
        let mut cur = normalise(area);
        while !cur.is_empty() {
            let here = self
                .grants
                .iter()
                .filter(|g| g.person == person && normalise(&g.area) == cur)
                .map(|g| g.level)
                .min();
            if let Some(l) = here {
                return l;
            }
            cur = parent(&cur);
        }
        Level::None
    }

    /// Every area a grant names that lies strictly below `area`.
    pub(super) fn areas_below(&self, area: &str) -> Vec<String> {
        let area = normalise(area);
        let mut out: Vec<String> = self
            .grants
            .iter()
            .map(|g| normalise(&g.area))
            .filter(|a| a.len() > area.len() && a.starts_with(&area))
            .collect();
        out.sort();
        out.dedup();
        out
    }
}

/// Two OpenSSH public key lines hold the same key (comments ignored); false if either is bad.
pub(crate) fn same_key_text(a: &str, b: &str) -> bool {
    ssh_key::PublicKey::from_openssh(b).is_ok_and(|k| same_key(a, &k))
}

pub(super) fn same_key(ssh: &str, key: &ssh_key::PublicKey) -> bool {
    ssh_key::PublicKey::from_openssh(ssh).is_ok_and(|k| k.key_data() == key.key_data())
}

/// `"prod"`, `"prod/"` and `"Prod/"` are the same area (case-folded, as a case-insensitive
/// checkout would put them in one directory); `""` is the root.
pub(super) fn normalise(area: &str) -> String {
    let a = area.trim_end_matches('/').to_lowercase();
    let a = a.as_str();
    if a.is_empty() {
        String::new()
    } else {
        format!("{a}/")
    }
}

/// `"prod/databases/"` → `"prod/"` → `""`.
fn parent(area: &str) -> String {
    let t = area.trim_end_matches('/');
    t.rfind('/')
        .map_or_else(String::new, |i| t[..=i].to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::policy::fixture::*;

    #[test]
    fn nearest_area_rule_wins_and_admin_is_editor_everywhere() {
        let w = World::new();
        let p = &w.policy;
        // prod/ editor, prod/databases/ viewer: nearest wins, folders inherit.
        assert_eq!(p.level(w.prod.id, "prod/"), Level::Editor);
        assert_eq!(p.level(w.prod.id, "prod/web/"), Level::Editor);
        assert_eq!(p.level(w.prod.id, "prod/databases/"), Level::Viewer);
        assert_eq!(p.level(w.prod.id, "prod/databases/pg/"), Level::Viewer);
        assert_eq!(p.level(w.prod.id, "prod/databases"), Level::Viewer);
        // Whole segments: prod/ does not cover production/.
        assert_eq!(p.level(w.prod.id, "production/"), Level::None);
        assert_eq!(p.level(w.prod.id, "staging/"), Level::None);
        assert_eq!(p.level(w.staging.id, "staging/"), Level::Editor);
        assert_eq!(p.level(w.viewer.id, "prod/databases/"), Level::Viewer);
        // A `none` rule nearer the leaf beats an editor rule above it.
        assert_eq!(p.level(w.viewer.id, "prod/secret/"), Level::None);
        // No rule anywhere on the path.
        assert_eq!(p.level(w.viewer.id, "snippets/"), Level::None);
        // Root: admins only.
        assert_eq!(p.level(w.prod.id, ""), Level::None);
        for a in [
            "",
            "prod/",
            "prod/databases/",
            "snippets/",
            "views/",
            "nowhere/",
        ] {
            assert_eq!(p.level(w.admin.id, a), Level::Editor, "{a}");
        }
        // Someone not in the members files has nothing, whatever grants name them.
        assert_eq!(p.level(EntityId::new(), "prod/"), Level::None);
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
        assert_eq!(p.grants, w.policy.grants);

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

        // A bad access.toml gives no grants at all; nothing else is lost.
        let mut t = w.tree.clone();
        t.insert(
            ACCESS_FILE.into(),
            b"[[grant]]\nperson = \"x\"\narea = \"prod/\"\nlevel = \"editor\"\n".to_vec(),
        );
        let p = Policy::load(&t).unwrap();
        assert!(p.grants.is_empty());
        assert_eq!(p.members.len(), w.policy.members.len());
        assert_eq!(p.errors.len(), 1);
    }

    use std::collections::BTreeMap;
}
