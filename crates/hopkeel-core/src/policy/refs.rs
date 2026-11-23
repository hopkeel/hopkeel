//! What references what: hosts and folder settings (the referrers) reach identities, keys,
//! secrets, `known_hosts` entries and, through `jump`, other hosts.

use std::collections::{HashMap, HashSet};

use super::access::{normalise, Policy};
use super::rotation::CredKind;
use super::Tree;
use crate::model::*;
use crate::vault::paths::{FOLDER_SETTINGS_FILE, HOSTS_DIR, IDENTITIES_DIR, KEYS_DIR};
use crate::Result;

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub(super) enum Node {
    Host(EntityId),
    Identity(EntityId),
    Key(EntityId),
    Secret(EntityId),
    /// A `known_hosts` entry by lowercased address and port.
    Known(String, u16),
}

/// The entities of one tree that references run through. Files that do not parse are skipped.
pub(super) struct Index {
    /// Folder segments (under `hosts/`) and the host.
    hosts: Vec<(Vec<String>, Host)>,
    folders: Vec<(Vec<String>, FolderSettings)>,
    identities: HashMap<EntityId, Identity>,
    keys: HashMap<EntityId, SshKey>,
}

pub(super) fn parse<T: serde::de::DeserializeOwned>(bytes: &[u8]) -> Option<T> {
    toml::from_str(std::str::from_utf8(bytes).ok()?).ok()
}

/// The area of host folder `segs`: `"prod/databases/"`. None (admins only) for the root and for
/// a top-level folder named `snippets` or `views`, whose area names belong to those kinds.
pub(super) fn host_area(segs: &[String]) -> Option<String> {
    match segs.first().map(|s| s.to_lowercase()).as_deref() {
        None | Some("snippets" | "views") => None,
        Some(_) => Some(normalise(&segs.join("/"))),
    }
}

/// The areas a change to folder `segs`'s settings reaches: the folder and every area below it
/// with a rule of its own, since those inherit the settings. None: admins only.
pub(super) fn folder_areas(p: &Policy, segs: &[String]) -> Option<Vec<String>> {
    let area = host_area(segs)?;
    let mut out = p.areas_below(&area);
    out.insert(0, area);
    Some(out)
}

impl Index {
    pub(super) fn of(tree: &dyn Tree) -> Result<Index> {
        let mut idx = Index {
            hosts: vec![],
            folders: vec![],
            identities: HashMap::new(),
            keys: HashMap::new(),
        };
        for path in tree.list()? {
            let Some((dir, rest)) = path.split_once('/') else {
                continue;
            };
            if !rest.ends_with(".toml") || ![HOSTS_DIR, IDENTITIES_DIR, KEYS_DIR].contains(&dir) {
                continue;
            }
            let Some(bytes) = tree.read(&path)? else {
                continue;
            };
            let mut segs: Vec<String> = rest.split('/').map(str::to_owned).collect();
            let file = segs.pop().unwrap_or_default();
            match dir {
                HOSTS_DIR if file == FOLDER_SETTINGS_FILE => {
                    idx.folders.extend(parse(&bytes).map(|f| (segs, f)));
                }
                HOSTS_DIR => idx.hosts.extend(parse(&bytes).map(|h| (segs, h))),
                IDENTITIES_DIR => {
                    if let Some(i) = parse::<Identity>(&bytes) {
                        idx.identities.insert(i.id, i);
                    }
                }
                _ => {
                    if let Some(k) = parse::<SshKey>(&bytes) {
                        idx.keys.insert(k.id, k);
                    }
                }
            }
        }
        Ok(idx)
    }

    /// The areas of every host file carrying `id` (a duplicated id may sit in several folders);
    /// None when there is none or any of them is admins only.
    pub(super) fn host_areas(&self, id: EntityId) -> Option<Vec<String>> {
        let areas: Option<Vec<String>> = self
            .hosts
            .iter()
            .filter(|(_, h)| h.id == id)
            .map(|(f, _)| host_area(f))
            .collect();
        areas.filter(|a| !a.is_empty())
    }

    /// What `n` points at directly.
    fn next(&self, n: &Node) -> Vec<Node> {
        match n {
            Node::Host(id) => self
                .hosts
                .iter()
                .filter(|(_, h)| h.id == *id)
                .flat_map(|(_, h)| host_refs(h))
                .collect(),
            Node::Identity(id) => self.identities.get(id).map_or_else(Vec::new, identity_refs),
            Node::Key(id) => self.keys.get(id).map_or_else(Vec::new, key_refs),
            Node::Secret(_) | Node::Known(..) => vec![],
        }
    }

    /// Whether this tree holds the host, identity or key `n` (secrets and `known_hosts` are not
    /// indexed: false).
    pub(super) fn has(&self, n: &Node) -> bool {
        match n {
            Node::Host(id) => self.hosts.iter().any(|(_, h)| h.id == *id),
            Node::Identity(id) => self.identities.contains_key(id),
            Node::Key(id) => self.keys.contains_key(id),
            Node::Secret(_) | Node::Known(..) => false,
        }
    }

    /// Everything reachable from `start`, `jump` cycles included.
    pub(super) fn reach(&self, start: Vec<Node>) -> HashSet<Node> {
        let mut seen = HashSet::new();
        let mut todo = start;
        while let Some(n) = todo.pop() {
            if seen.insert(n.clone()) {
                todo.extend(self.next(&n));
            }
        }
        seen
    }

    /// How `secret` is shown: the label and kind of the first file that names it directly (an
    /// SSH key, an identity's password or one-time code, a host's or folder's own secret).
    pub(super) fn label_of(&self, secret: EntityId) -> Option<(String, String)> {
        let mut keys: Vec<&SshKey> = self.keys.values().collect();
        keys.sort_by_key(|k| k.id);
        for k in keys {
            if k.secret == secret {
                return Some((k.label.clone(), "SSH key".to_owned()));
            }
            if k.passphrase == Some(secret) {
                return Some((k.label.clone(), "key passphrase".to_owned()));
            }
        }
        let mut ids: Vec<&Identity> = self.identities.values().collect();
        ids.sort_by_key(|i| i.id);
        for i in ids {
            if matches!(i.auth, AuthMethod::Password { secret: s } if s == secret) {
                return Some((i.label.clone(), "password".to_owned()));
            }
            if i.totp.as_ref().is_some_and(|t| t.secret == secret) {
                return Some((i.label.clone(), "one-time code".to_owned()));
            }
        }
        let own = |totp: Option<&TotpConfig>,
                   proxy: Option<&Proxy>,
                   env: &mut dyn Iterator<Item = (&String, &EnvValue)>| {
            if totp.is_some_and(|t| t.secret == secret) {
                return Some("one-time code".to_owned());
            }
            if proxy.and_then(|p| p.password) == Some(secret) {
                return Some("proxy password".to_owned());
            }
            for (k, v) in env {
                if v.sealed_id() == Some(secret) {
                    return Some(format!("variable {k}"));
                }
            }
            None
        };
        for (_, h) in &self.hosts {
            if let Some(k) = own(h.totp.as_ref(), h.proxy.as_ref(), &mut h.env.iter()) {
                return Some((h.label.clone(), k));
            }
        }
        for (segs, f) in &self.folders {
            let mut env = f.env.iter().flat_map(|e| e.iter());
            if let Some(k) = own(f.totp.as_ref(), f.proxy.as_ref(), &mut env) {
                return Some((format!("{}/", segs.join("/")), k));
            }
        }
        None
    }

    /// Where `secret` sits: its first namer (as [`Index::label_of`] orders them) as
    /// `kind:<id>` (`folder:<a/b>`), the role there, and what kind of credential that makes it.
    pub(super) fn owner_of(&self, secret: EntityId) -> Option<(String, String, CredKind)> {
        self.namings()
            .into_iter()
            .find(|(_, _, s, _)| *s == secret)
            .map(|(o, r, _, k)| (o, r, k))
    }

    /// The secret `owner`'s `role` names in this tree (see [`Index::owner_of`]).
    pub(super) fn secret_at(&self, owner: &str, role: &str) -> Option<EntityId> {
        self.namings()
            .into_iter()
            .find(|(o, r, _, _)| o == owner && r == role)
            .map(|(_, _, s, _)| s)
    }

    /// Every (owner, role, secret, kind) this tree names, keys first, then identities, hosts and
    /// folder settings, each sorted as `label_of` sorts them.
    fn namings(&self) -> Vec<(String, String, EntityId, CredKind)> {
        let mut out = vec![];
        let mut keys: Vec<&SshKey> = self.keys.values().collect();
        keys.sort_by_key(|k| k.id);
        for k in keys {
            let o = format!("key:{}", k.id);
            out.push((o.clone(), "secret".into(), k.secret, CredKind::SshKey));
            if let Some(p) = k.passphrase {
                out.push((o, "passphrase".into(), p, CredKind::Passphrase));
            }
        }
        let mut ids: Vec<&Identity> = self.identities.values().collect();
        ids.sort_by_key(|i| i.id);
        for i in ids {
            let o = format!("identity:{}", i.id);
            if let AuthMethod::Password { secret } = i.auth {
                out.push((o.clone(), "password".into(), secret, CredKind::Password));
            }
            if let Some(t) = &i.totp {
                out.push((o, "totp".into(), t.secret, CredKind::Totp));
            }
        }
        let own = |o: String,
                   totp: Option<&TotpConfig>,
                   proxy: Option<&Proxy>,
                   env: &mut dyn Iterator<Item = (&String, &EnvValue)>,
                   out: &mut Vec<(String, String, EntityId, CredKind)>| {
            if let Some(t) = totp {
                out.push((o.clone(), "totp".into(), t.secret, CredKind::Totp));
            }
            if let Some(p) = proxy.and_then(|p| p.password) {
                out.push((o.clone(), "proxy".into(), p, CredKind::ProxyPassword));
            }
            for (k, v) in env {
                if let Some(s) = v.sealed_id() {
                    out.push((o.clone(), format!("env:{k}"), s, CredKind::Env));
                }
            }
        };
        for (_, h) in &self.hosts {
            let o = format!("host:{}", h.id);
            own(
                o,
                h.totp.as_ref(),
                h.proxy.as_ref(),
                &mut h.env.iter(),
                &mut out,
            );
        }
        for (segs, f) in &self.folders {
            let o = format!("folder:{}", segs.join("/"));
            let mut env = f.env.iter().flat_map(|e| e.iter());
            own(o, f.totp.as_ref(), f.proxy.as_ref(), &mut env, &mut out);
        }
        out
    }

    /// Whether any host or folder settings reach `secret` (through identities, keys and jumps).
    pub(super) fn referenced(&self, secret: EntityId) -> bool {
        let target = Node::Secret(secret);
        self.hosts
            .iter()
            .any(|(_, h)| self.reach(vec![Node::Host(h.id)]).contains(&target))
            || self.folders.iter().any(|(_, s)| {
                self.reach(settings(s.identity, s.jump.as_deref(), s.secret_ids()))
                    .contains(&target)
            })
    }

    /// How many identities sign in with key `key`.
    pub(super) fn key_users(&self, key: EntityId) -> usize {
        self.identities
            .values()
            .filter(|i| i.auth == AuthMethod::Key { key })
            .count()
    }

    /// How many hosts use `secret`: through their own settings, identity, keys and jumps, or
    /// through the settings of a folder they sit in.
    // shortcut: counts a folder's settings for every host below it, even one that overrides them; resolve per host if the figure must be exact.
    pub(super) fn hosts_reaching(&self, secret: EntityId) -> u32 {
        let target = Node::Secret(secret);
        let folders: Vec<&Vec<String>> = self
            .folders
            .iter()
            .filter(|(_, s)| {
                self.reach(settings(s.identity, s.jump.as_deref(), s.secret_ids()))
                    .contains(&target)
            })
            .map(|(f, _)| f)
            .collect();
        let n = self
            .hosts
            .iter()
            .filter(|(segs, h)| {
                self.reach(vec![Node::Host(h.id)]).contains(&target)
                    || folders.iter().any(|f| segs.starts_with(f))
            })
            .count();
        u32::try_from(n).unwrap_or(u32::MAX)
    }

    /// For every referrer that reaches any of `targets`, the areas it sits in (None: admins
    /// only). A host's area is its folder's; a folder's settings reach the areas `folder_areas`
    /// lists.
    // shortcut: one walk per referrer (quadratic in hosts with jumps); index reverse edges if vaults grow large.
    pub(super) fn referrers(
        &self,
        p: &Policy,
        targets: &HashSet<Node>,
    ) -> Vec<Option<Vec<String>>> {
        let hits = |start: Vec<Node>| !self.reach(start).is_disjoint(targets);
        let hosts = self
            .hosts
            .iter()
            .filter(|(_, h)| hits(vec![Node::Host(h.id)]))
            .map(|(f, _)| host_area(f).map(|a| vec![a]));
        let folders = self
            .folders
            .iter()
            .filter(|(_, s)| hits(settings(s.identity, s.jump.as_deref(), s.secret_ids())))
            .map(|(f, _)| folder_areas(p, f));
        hosts.chain(folders).collect()
    }
}

/// What a host file references itself: its settings and its address (for `known_hosts`).
pub(super) fn host_refs(h: &Host) -> Vec<Node> {
    let mut out = settings(h.identity, h.jump.as_deref(), h.secret_ids());
    out.push(Node::Known(
        h.hostname.to_ascii_lowercase(),
        h.port.unwrap_or(22),
    ));
    out
}

pub(super) fn identity_refs(i: &Identity) -> Vec<Node> {
    let auth = match i.auth {
        AuthMethod::Password { secret } => Some(Node::Secret(secret)),
        AuthMethod::Key { key } => Some(Node::Key(key)),
        _ => None,
    };
    auth.into_iter()
        .chain(i.totp.as_ref().map(|t| Node::Secret(t.secret)))
        .collect()
}

pub(super) fn key_refs(k: &SshKey) -> Vec<Node> {
    std::iter::once(k.secret)
        .chain(k.passphrase)
        .map(Node::Secret)
        .collect()
}

/// The references a host or folder settings file makes itself (not its address).
pub(super) fn settings(
    identity: Option<EntityId>,
    jump: Option<&[EntityId]>,
    secrets: Vec<EntityId>,
) -> Vec<Node> {
    identity
        .map(Node::Identity)
        .into_iter()
        .chain(jump.unwrap_or_default().iter().copied().map(Node::Host))
        .chain(secrets.into_iter().map(Node::Secret))
        .collect()
}
