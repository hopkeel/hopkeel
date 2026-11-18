use std::collections::BTreeMap;
use std::path::{Component, Path};

use serde::{Deserialize, Serialize};
use ulid::Ulid;

use crate::vault::paths::validate_segment;
use crate::{CoreError, Result};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(transparent)]
pub struct EntityId(Ulid);

impl EntityId {
    pub fn new() -> Self {
        Self(Ulid::generate())
    }
}

impl std::fmt::Display for EntityId {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        self.0.fmt(f)
    }
}

impl Default for EntityId {
    fn default() -> Self {
        Self::new()
    }
}

/// Folder under `hosts/`, one element per directory level.
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord, Default)]
pub struct FolderPath(Vec<String>);

impl FolderPath {
    pub fn root() -> Self {
        Self(Vec::new())
    }

    pub fn new(segments: Vec<String>) -> Result<Self> {
        segments.iter().try_for_each(|s| validate_segment(s))?;
        Ok(Self(segments))
    }

    pub fn segments(&self) -> &[String] {
        &self.0
    }

    /// Build from a path relative to `hosts/` (user-controlled input).
    pub fn from_rel(rel: &Path) -> Result<Self> {
        let mut parts = Vec::new();
        for c in rel.components() {
            match c {
                Component::CurDir => {}
                Component::Normal(s) => parts.push(
                    s.to_str()
                        .ok_or_else(|| CoreError::Parse(format!("non-UTF-8 folder path: {rel:?}")))?
                        .to_owned(),
                ),
                _ => return Err(CoreError::Parse(format!("invalid folder path: {rel:?}"))),
            }
        }
        Self::new(parts)
    }
}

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
    /// Overrides the identity's username.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub username: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub identity: Option<EntityId>,
    /// Sign in with the username only; stops identity inheritance from the folders above.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub no_identity: bool,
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
    /// Sign in with the username only; stops identity inheritance from the folders above.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub no_identity: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub jump: Option<Vec<EntityId>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub env: Option<BTreeMap<String, String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub startup_snippet: Option<EntityId>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub terminal: Option<TerminalPrefs>,
}

/// Serialized as a table with `type = "password" | "key" | "agent" | "keyboard_interactive" | "none"`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(try_from = "AuthRaw", into = "AuthRaw")]
pub enum AuthMethod {
    Password {
        secret: EntityId,
    },
    Key {
        key: EntityId,
    },
    Agent,
    KeyboardInteractive,
    /// Username only; the server accepts SSH `none` authentication.
    None,
}

// serde ignores `deny_unknown_fields` on internally tagged enums, so the wire
// form is a flat strict struct that the enum converts from/to.
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct AuthRaw {
    #[serde(rename = "type")]
    kind: AuthKind,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    secret: Option<EntityId>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    key: Option<EntityId>,
}

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
enum AuthKind {
    Password,
    Key,
    Agent,
    KeyboardInteractive,
    None,
}

impl TryFrom<AuthRaw> for AuthMethod {
    type Error = String;

    fn try_from(r: AuthRaw) -> std::result::Result<Self, String> {
        match (r.kind, r.secret, r.key) {
            (AuthKind::Password, Some(secret), None) => Ok(Self::Password { secret }),
            (AuthKind::Key, None, Some(key)) => Ok(Self::Key { key }),
            (AuthKind::Agent, None, None) => Ok(Self::Agent),
            (AuthKind::KeyboardInteractive, None, None) => Ok(Self::KeyboardInteractive),
            (AuthKind::None, None, None) => Ok(Self::None),
            _ => Err("auth: fields do not match `type` (password needs secret, key needs key, others take none)".into()),
        }
    }
}

impl From<AuthMethod> for AuthRaw {
    fn from(a: AuthMethod) -> Self {
        let (kind, secret, key) = match a {
            AuthMethod::Password { secret } => (AuthKind::Password, Some(secret), None),
            AuthMethod::Key { key } => (AuthKind::Key, None, Some(key)),
            AuthMethod::Agent => (AuthKind::Agent, None, None),
            AuthMethod::KeyboardInteractive => (AuthKind::KeyboardInteractive, None, None),
            AuthMethod::None => (AuthKind::None, None, None),
        };
        Self { kind, secret, key }
    }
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
    /// The stored private key is passphrase-protected; recorded when it is stored, so
    /// listing keys never decrypts them.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub encrypted: bool,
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

    fn host() -> Host {
        Host {
            id: EntityId::new(),
            slug: "web".into(),
            label: "Web".into(),
            hostname: "web.example.com".into(),
            port: Some(2222),
            username: None,
            identity: Some(EntityId::new()),
            no_identity: false,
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
    fn none_auth_and_host_username_roundtrip() {
        let i = Identity {
            id: EntityId::new(),
            slug: "open".into(),
            label: "Open".into(),
            username: "open".into(),
            auth: AuthMethod::None,
        };
        let s = toml::to_string(&i).unwrap();
        assert!(s.contains("type = \"none\""), "{s}");
        assert_eq!(toml::from_str::<Identity>(&s).unwrap(), i);
        let bad = s.replace("type = \"none\"", "type = \"none\", secret = \"x\"");
        assert!(toml::from_str::<Identity>(&bad).is_err());

        let mut h = host();
        h.username = Some("admin".into());
        let s = toml::to_string(&h).unwrap();
        assert!(s.contains("username = \"admin\""), "{s}");
        assert_eq!(toml::from_str::<Host>(&s).unwrap(), h);
    }

    #[test]
    fn auth_unknown_field_rejected() {
        let s = format!(
            "id = \"{}\"\nslug = \"a\"\nlabel = \"A\"\nusername = \"u\"\nauth = {{ type = \"agent\", bogus = 1 }}\n",
            EntityId::new().0
        );
        let e = toml::from_str::<Identity>(&s)
            .map_err(CoreError::from)
            .unwrap_err();
        assert!(
            matches!(&e, CoreError::Parse(m) if m.contains("bogus")),
            "{e}"
        );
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
