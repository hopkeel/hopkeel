//! "Edit <thing>…" from wherever a thing is named (Activity, the Sync center, Credentials to
//! rotate): which editable things a change or a credential points at, as they exist now.
use hopkeel_core::model::{EntityId, FolderPath};
use hopkeel_core::store::{ChangeId, VaultStore};
use hopkeel_core::vault::{EditRef, Vault};
use serde::Serialize;
use specta::Type;

/// An editable thing that still exists, for the UI to open its editor.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Type)]
#[serde(tag = "kind", rename_all = "lowercase")]
pub enum EditRefDto {
    Host {
        id: String,
        label: String,
    },
    /// A folder's own settings.
    Folder {
        folder: Vec<String>,
    },
    Identity {
        id: String,
        label: String,
    },
    Key {
        id: String,
        label: String,
    },
    Snippet {
        id: String,
        label: String,
    },
    /// Edited in its owner's settings at Tunnels: host `host`'s, else folder `folder`'s.
    Tunnel {
        id: String,
        label: String,
        host: Option<String>,
        folder: Option<Vec<String>>,
    },
}

impl From<EditRef> for EditRefDto {
    fn from(r: EditRef) -> Self {
        match r {
            EditRef::Host { id, label } => Self::Host {
                id: id.to_string(),
                label,
            },
            EditRef::Folder { path } => Self::Folder {
                folder: path.segments().to_vec(),
            },
            EditRef::Identity { id, label } => Self::Identity {
                id: id.to_string(),
                label,
            },
            EditRef::Key { id, label } => Self::Key {
                id: id.to_string(),
                label,
            },
            EditRef::Snippet { id, label } => Self::Snippet {
                id: id.to_string(),
                label,
            },
            EditRef::Tunnel {
                id,
                label,
                host,
                folder,
            } => Self::Tunnel {
                id: id.to_string(),
                label,
                host: host.map(|h| h.to_string()),
                folder: folder.map(|f| f.segments().to_vec()),
            },
        }
    }
}

/// The files change `c` touched (against its first parent); none when its history can't be read.
pub(crate) fn changed_paths(st: &dyn VaultStore, c: &ChangeId) -> Vec<String> {
    let parent = st.parents(c).ok().and_then(|p| p.into_iter().next());
    st.changed_paths(parent.as_ref(), c).unwrap_or_default()
}

/// What of `paths` can be edited in `v` now, each thing once.
pub(crate) fn edits_in(v: &Vault, paths: &[String]) -> Vec<EditRefDto> {
    v.edit_refs(paths.iter().map(String::as_str))
        .into_iter()
        .map(Into::into)
        .collect()
}

/// The place a credential to rotate lives (`host:<id>`, `identity:<id>`, `key:<id>`,
/// `folder:<a/b>`), when it still exists in `v`.
pub(crate) fn place_of(v: &Vault, owner: &str) -> Option<EditRefDto> {
    let (kind, rest) = owner.split_once(':')?;
    let id = || rest.parse::<EntityId>().ok();
    let r = match kind {
        "host" => id().and_then(|i| v.host(i)).map(|h| EditRef::Host {
            id: h.id,
            label: h.label.clone(),
        }),
        "identity" => id()
            .and_then(|i| v.identity(i))
            .map(|e| EditRef::Identity {
                id: e.id,
                label: e.label.clone(),
            }),
        "key" => id().and_then(|i| v.key(i)).map(|e| EditRef::Key {
            id: e.id,
            label: e.label.clone(),
        }),
        "folder" => FolderPath::new(rest.split('/').map(str::to_owned).collect())
            .ok()
            .filter(|f| !f.segments().is_empty() && v.folder_settings(f).is_some())
            .map(|path| EditRef::Folder { path }),
        _ => None,
    };
    r.map(Into::into)
}
