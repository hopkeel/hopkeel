//! What a vault file holds, as something the person can open an editor on: the Sync center and
//! Activity rows name files, and offer "Edit <thing>…" for what still exists.

use std::path::{Path, PathBuf};

use super::{Entity, Store, Vault};
use crate::model::{EntityId, FolderPath};
use crate::vault::paths::{FOLDER_SETTINGS_FILE, HOSTS_DIR};

/// An editable thing a vault file holds now.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum EditRef {
    /// A saved host (`hosts/<folder>/<slug>.toml`), named by its label.
    Host { id: EntityId, label: String },
    /// A folder's own settings (`hosts/<folder>/_folder.toml`); never the top level's.
    Folder { path: FolderPath },
    /// An identity (`identities/`), named by its label.
    Identity { id: EntityId, label: String },
    /// A key (`keys/`), named by its label; it is edited in the Keychain, not a flyover.
    Key { id: EntityId, label: String },
    /// A snippet (`snippets/`), named by its label; it is edited in the Snippets tab.
    Snippet { id: EntityId, label: String },
    /// A tunnel is edited in its owner's settings, at Tunnels: a host's, else a folder's.
    Tunnel {
        id: EntityId,
        label: String,
        host: Option<EntityId>,
        folder: Option<FolderPath>,
    },
}

/// `a/b/c.toml` as a relative path, whatever the platform's separator.
fn rel(path: &str) -> PathBuf {
    path.split('/').collect()
}

fn find<'a, T: Entity>(s: &'a Store<T>, at: &Path) -> Option<&'a T> {
    s.items
        .iter()
        .find(|(f, t)| s.rel(f, t.slug()) == at)
        .map(|(_, t)| t)
}

impl Vault {
    /// The editable thing vault file `path` (vault-relative, `/`-separated) holds now; None when
    /// it holds nothing editable (a sealed value, members, a known host) or no longer exists.
    #[must_use]
    pub fn edit_ref(&self, path: &str) -> Option<EditRef> {
        let at = rel(path);
        if let Some(dir) = path
            .strip_prefix(HOSTS_DIR)
            .and_then(|p| p.strip_prefix('/'))
            .and_then(|p| p.strip_suffix(FOLDER_SETTINGS_FILE))
        {
            let segs: Vec<String> = dir
                .trim_end_matches('/')
                .split('/')
                .filter(|s| !s.is_empty())
                .map(str::to_owned)
                .collect();
            let f = FolderPath::new(segs).ok()?;
            return (!f.segments().is_empty() && self.folders.contains_key(&f))
                .then_some(EditRef::Folder { path: f });
        }
        let named = |id: EntityId, label: &str| (id, label.to_owned());
        if let Some(h) = find(&self.hosts, &at) {
            let (id, label) = named(h.id, &h.label);
            return Some(EditRef::Host { id, label });
        }
        if let Some(e) = find(&self.identities, &at) {
            let (id, label) = named(e.id, &e.label);
            return Some(EditRef::Identity { id, label });
        }
        if let Some(e) = find(&self.keys, &at) {
            let (id, label) = named(e.id, &e.label);
            return Some(EditRef::Key { id, label });
        }
        if let Some(e) = find(&self.snippets, &at) {
            let (id, label) = named(e.id, &e.label);
            return Some(EditRef::Snippet { id, label });
        }
        find(&self.tunnels, &at).map(|t| EditRef::Tunnel {
            id: t.id,
            label: t.label.clone(),
            host: t.host.filter(|h| self.host(*h).is_some()),
            folder: t.folder.clone(),
        })
    }

    /// [`Vault::edit_ref`] for each path, in order, each thing once.
    #[must_use]
    pub fn edit_refs<'a>(&self, paths: impl IntoIterator<Item = &'a str>) -> Vec<EditRef> {
        let mut out: Vec<EditRef> = vec![];
        for r in paths.into_iter().filter_map(|p| self.edit_ref(p)) {
            if !out.contains(&r) {
                out.push(r);
            }
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{AuthMethod, FolderSettings, Host, Identity, Snippet};

    fn host(label: &str) -> Host {
        Host {
            detect_os: None,
            agent_forward: None,
            totp: None,
            id: EntityId::new(),
            slug: String::new(),
            label: label.into(),
            hostname: "h.example.com".into(),
            port: None,
            username: None,
            identity: None,
            no_identity: false,
            proxy: None,
            no_proxy: false,
            no_startup_snippet: false,
            jump: None,
            env: Default::default(),
            startup_snippet: None,
            tags: vec![],
            terminal: None,
        }
    }

    fn path(p: Vec<PathBuf>) -> String {
        p.last()
            .unwrap()
            .components()
            .map(|c| c.as_os_str().to_string_lossy().into_owned())
            .collect::<Vec<_>>()
            .join("/")
    }

    #[test]
    fn names_hosts_folders_identities_and_snippets_that_still_exist() {
        let d = tempfile::TempDir::new().unwrap();
        let mut v = Vault::create(&d.path().join("v"), "t", None).unwrap();
        let prod = FolderPath::new(vec!["prod".into()]).unwrap();
        let h = host("api 2");
        let hid = h.id;
        let hp = path(v.put_host(&prod, h).unwrap());
        assert_eq!(hp, "hosts/prod/api-2.toml");
        assert_eq!(
            v.edit_ref(&hp),
            Some(EditRef::Host {
                id: hid,
                label: "api 2".into()
            })
        );

        let fp = path(
            v.put_folder_settings(&prod, FolderSettings::default())
                .unwrap(),
        );
        assert_eq!(v.edit_ref(&fp), Some(EditRef::Folder { path: prod }));

        let i = Identity {
            id: EntityId::new(),
            slug: String::new(),
            label: "ops".into(),
            username: "ops".into(),
            auth: AuthMethod::Agent,
            totp: None,
        };
        let iid = i.id;
        let ip = path(v.put_identity(i).unwrap());
        let s = Snippet {
            id: EntityId::new(),
            slug: String::new(),
            label: "uptime".into(),
            body: "uptime".into(),
        };
        let sid = s.id;
        let sp = path(v.put_snippet(s).unwrap());
        // Each thing once, in order; files that hold nothing editable are left out.
        assert_eq!(
            v.edit_refs([ip.as_str(), "secrets/x.age", sp.as_str(), ip.as_str()]),
            vec![
                EditRef::Identity {
                    id: iid,
                    label: "ops".into()
                },
                EditRef::Snippet {
                    id: sid,
                    label: "uptime".into()
                },
            ]
        );

        v.delete_hosts(&[hid]).unwrap();
        assert_eq!(v.edit_ref(&hp), None, "a deleted host has nothing to edit");
        assert_eq!(
            v.edit_ref("hosts/_folder.toml"),
            None,
            "no top-level folder"
        );
    }
}
