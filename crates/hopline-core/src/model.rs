use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};
use ulid::Ulid;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(transparent)]
pub struct EntityId(Ulid);

impl EntityId {
    pub fn new() -> Self {
        Self(Ulid::generate())
    }
}

impl Default for EntityId {
    fn default() -> Self {
        Self::new()
    }
}

/// Folder under `hosts/`, one element per directory level.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct FolderPath(pub Vec<String>);

#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TerminalPrefs {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub theme: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub font_family: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub font_size: Option<f32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub encoding: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub term: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Host {
    pub id: EntityId,
    pub slug: String,
    pub label: String,
    pub hostname: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub port: Option<u16>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub identity: Option<EntityId>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub jump: Option<Vec<EntityId>>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub env: BTreeMap<String, String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub startup_snippet: Option<EntityId>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub tags: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub terminal: Option<TerminalPrefs>,
}

/// Stored as `hosts/<folder>/_folder.toml`.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FolderSettings {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub identity: Option<EntityId>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub jump: Option<Vec<EntityId>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub env: Option<BTreeMap<String, String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub startup_snippet: Option<EntityId>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub terminal: Option<TerminalPrefs>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum AuthMethod {
    Password { secret: EntityId },
    Key { key: EntityId },
    Agent,
    KeyboardInteractive,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Identity {
    pub id: EntityId,
    pub slug: String,
    pub label: String,
    pub username: String,
    pub auth: AuthMethod,
}

/// The fingerprint is derived from `public_key` at runtime, not stored.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SshKey {
    pub id: EntityId,
    pub slug: String,
    pub label: String,
    pub key_type: String,
    /// OpenSSH public key line.
    pub public_key: String,
    pub comment: String,
    /// YYYY-MM-DD.
    pub created: String,
    /// Secret holding the private key.
    pub secret: EntityId,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub passphrase: Option<EntityId>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Snippet {
    pub id: EntityId,
    pub slug: String,
    pub label: String,
    pub body: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum TunnelKind {
    Local,
    Remote,
    Dynamic,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Tunnel {
    pub id: EntityId,
    pub slug: String,
    pub label: String,
    pub host: EntityId,
    pub kind: TunnelKind,
    pub bind_addr: String,
    pub bind_port: u16,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub target_host: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub target_port: Option<u16>,
    #[serde(default)]
    pub auto_start: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct KnownHostEntry {
    pub id: EntityId,
    pub slug: String,
    pub host: String,
    pub port: u16,
    pub key_type: String,
    /// OpenSSH public key line.
    pub public_key: String,
}

/// Virtual folder; the query is evaluated in the UI.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct View {
    pub id: EntityId,
    pub slug: String,
    pub label: String,
    pub query: String,
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::CoreError;

    fn host() -> Host {
        Host {
            id: EntityId::new(),
            slug: "web".into(),
            label: "Web".into(),
            hostname: "web.example.com".into(),
            port: Some(2222),
            identity: Some(EntityId::new()),
            jump: Some(vec![EntityId::new(), EntityId::new(), EntityId::new()]),
            env: BTreeMap::from([("LANG".into(), "C".into())]),
            startup_snippet: None,
            tags: vec!["prod".into()],
            terminal: Some(TerminalPrefs {
                font_size: Some(13.5),
                ..Default::default()
            }),
        }
    }

    #[test]
    fn host_roundtrips_through_toml() {
        let h = host();
        let s = toml::to_string(&h).unwrap();
        let back: Host = toml::from_str(&s).unwrap();
        assert_eq!(back, h);
        assert_eq!(back.jump, h.jump);
    }

    #[test]
    fn minimal_host_stays_minimal() {
        let mut h = host();
        h.port = None;
        h.identity = None;
        h.jump = None;
        h.env.clear();
        h.tags.clear();
        h.terminal = None;
        let s = toml::to_string(&h).unwrap();
        assert_eq!(s.lines().count(), 4, "{s}");
    }

    #[test]
    fn auth_method_tagged() {
        let i = Identity {
            id: EntityId::new(),
            slug: "me".into(),
            label: "Me".into(),
            username: "me".into(),
            auth: AuthMethod::Agent,
        };
        let s = toml::to_string(&i).unwrap();
        assert!(s.contains("type = \"agent\""), "{s}");
        assert_eq!(toml::from_str::<Identity>(&s).unwrap(), i);
    }

    #[test]
    fn tunnel_kind_lowercase() {
        let s = toml::to_string(&View {
            id: EntityId::new(),
            slug: "v".into(),
            label: "V".into(),
            query: "tag:prod".into(),
        })
        .unwrap();
        assert_eq!(toml::from_str::<View>(&s).unwrap().query, "tag:prod");
        #[derive(Serialize)]
        struct W {
            k: TunnelKind,
        }
        assert_eq!(
            toml::to_string(&W {
                k: TunnelKind::Dynamic
            })
            .unwrap()
            .trim(),
            "k = \"dynamic\""
        );
    }

    #[test]
    fn unknown_field_rejected_with_name() {
        let s = format!(
            "id = \"{}\"\nslug = \"a\"\nlabel = \"A\"\nhostname = \"h\"\nbogus_field = 1\n",
            EntityId::new().0
        );
        let e = toml::from_str::<Host>(&s)
            .map_err(CoreError::from)
            .unwrap_err();
        assert!(
            matches!(&e, CoreError::Parse(m) if m.contains("bogus_field")),
            "{e}"
        );
    }
}
