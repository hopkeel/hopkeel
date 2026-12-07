use std::collections::BTreeMap;
use std::path::{Component, Path};

use serde::{Deserialize, Serialize};
use ulid::Ulid;

use crate::totp::{Algorithm, TotpParams};
use crate::vault::paths::validate_segment;
use crate::{CoreError, Result};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(transparent)]
pub struct EntityId(Ulid);

impl EntityId {
    pub fn new() -> Self {
        Self(Ulid::generate())
    }
    /// A stable id derived from other bytes (not time-ordered).
    pub(crate) fn from_bytes(b: [u8; 16]) -> Self {
        Self(Ulid::from_bytes(b))
    }
}

impl std::fmt::Display for EntityId {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        self.0.fmt(f)
    }
}

/// A 26-character ULID; anything else is `InvalidInput`.
impl std::str::FromStr for EntityId {
    type Err = crate::CoreError;
    fn from_str(s: &str) -> Result<Self> {
        if s.len() != 26 {
            return Err(crate::CoreError::InvalidInput(format!("not an id: {s:?}")));
        }
        Ulid::from_string(s)
            .map(Self)
            .map_err(|_| crate::CoreError::InvalidInput(format!("not an id: {s:?}")))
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

/// In TOML: an array of segments, root first (`["prod", "db"]`), validated like a directory name.
impl Serialize for FolderPath {
    fn serialize<S: serde::Serializer>(&self, s: S) -> std::result::Result<S::Ok, S::Error> {
        self.0.serialize(s)
    }
}

impl<'de> Deserialize<'de> for FolderPath {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> std::result::Result<Self, D::Error> {
        Self::new(Vec::deserialize(d)?).map_err(serde::de::Error::custom)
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

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ProxyKind {
    Socks5,
    Http,
}

/// A proxy the first hop of a route is dialled through. `password` is a sealed secret id.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Proxy {
    pub kind: ProxyKind,
    pub host: String,
    pub port: u16,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub username: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub password: Option<EntityId>,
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
    pub env: BTreeMap<String, EnvValue>,
    /// Run on connect: a snippet written once after the shell opens. `None` inherits (nearest folder).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub startup_snippet: Option<EntityId>,
    /// Run nothing on connect; stops startup-snippet inheritance from the folders above.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub no_startup_snippet: bool,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub tags: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub terminal: Option<TerminalPrefs>,
    /// One-time codes for keyboard-interactive sign-in. A host resolves its own, then its identity's, then the nearest folder's.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub totp: Option<TotpConfig>,
    /// Run the read-only OS probe after the shell opens. `None` inherits (nearest folder, then the app setting).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub detect_os: Option<bool>,
    /// Forward the local SSH agent to the host's shell. `None` inherits (nearest folder, then off).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub agent_forward: Option<bool>,
    /// Dial the route's first hop through this proxy. `None` inherits (nearest folder).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub proxy: Option<Proxy>,
    /// Connect directly; stops proxy inheritance from the folders above.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub no_proxy: bool,
}

/// An environment variable's value (P94): plain text in the host or folder file, or sealed in
/// `secrets/<id>.age` like a password, written as `NAME = { sealed = "<id>" }`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(untagged, deny_unknown_fields)]
pub enum EnvValue {
    Plain(String),
    Sealed { sealed: EntityId },
}

impl EnvValue {
    /// The secret id of a sealed value; `None` for a plain one.
    pub fn sealed_id(&self) -> Option<EntityId> {
        match self {
            Self::Plain(_) => None,
            Self::Sealed { sealed } => Some(*sealed),
        }
    }
}

impl From<&str> for EnvValue {
    fn from(s: &str) -> Self {
        Self::Plain(s.to_owned())
    }
}

/// `[A-Za-z_][A-Za-z0-9_]*`: a name a shell can export. Checked on save only, so a vault written
/// before the rule still loads.
pub fn check_env_name(name: &str) -> Result<()> {
    let mut cs = name.chars();
    let ok = cs
        .next()
        .is_some_and(|c| c.is_ascii_alphabetic() || c == '_')
        && cs.all(|c| c.is_ascii_alphanumeric() || c == '_');
    if ok {
        Ok(())
    } else {
        Err(CoreError::InvalidInput(format!(
            "{name:?} is not a variable name: use letters, digits and _, not starting with a digit"
        )))
    }
}

fn remap_env<'a>(env: impl IntoIterator<Item = &'a mut EnvValue>, f: &impl Fn(&mut EntityId)) {
    for v in env {
        if let EnvValue::Sealed { sealed } = v {
            f(sealed);
        }
    }
}

/// Which field names a sealed value: under the admin-only rule a value may not move from one role
/// to another (a password becoming a one-time-code key) any more than it may be dropped.
pub type SecretRoles = Vec<(&'static str, EntityId)>;

/// `roles` sorted, so two entities compare by what names what.
fn sorted(mut roles: SecretRoles) -> SecretRoles {
    roles.sort();
    roles
}

/// The roles of a host's or folder's one-time-code key, proxy password and sealed variables.
fn settings_roles<'a>(
    totp: Option<&TotpConfig>,
    proxy: Option<&Proxy>,
    env: impl Iterator<Item = &'a EnvValue>,
) -> SecretRoles {
    sorted(
        totp.map(|t| ("totp", t.secret))
            .into_iter()
            .chain(proxy.and_then(|p| p.password).map(|s| ("proxy", s)))
            .chain(env.filter_map(EnvValue::sealed_id).map(|s| ("env", s)))
            .collect(),
    )
}

/// Every sealed secret a host's or folder's settings name: one-time-code key, proxy password and
/// sealed variables. One list for both, so a new secret field can't be missed in one of them.
fn settings_secret_ids<'a>(
    totp: Option<&TotpConfig>,
    proxy: Option<&Proxy>,
    env: impl Iterator<Item = &'a EnvValue>,
) -> Vec<EntityId> {
    totp.map(|t| t.secret)
        .into_iter()
        .chain(proxy.and_then(|p| p.password))
        .chain(env.filter_map(EnvValue::sealed_id))
        .collect()
}

/// Rewrites every secret id [`settings_secret_ids`] lists.
fn remap_settings<'a>(
    totp: Option<&mut TotpConfig>,
    proxy: Option<&mut Proxy>,
    env: impl Iterator<Item = &'a mut EnvValue>,
    f: &impl Fn(&mut EntityId),
) {
    totp.into_iter().for_each(|t| f(&mut t.secret));
    proxy
        .into_iter()
        .for_each(|p| p.password.iter_mut().for_each(f));
    remap_env(env, f);
}

impl Host {
    /// A host `label` at `hostname` with a new id and nothing else set: no slug (saving gives it
    /// one), and every setting inherited from its folders. Set fields with struct update syntax.
    #[must_use]
    pub fn new(label: impl Into<String>, hostname: impl Into<String>) -> Self {
        Self {
            id: EntityId::new(),
            slug: String::new(),
            label: label.into(),
            hostname: hostname.into(),
            port: None,
            username: None,
            identity: None,
            no_identity: false,
            jump: None,
            env: BTreeMap::new(),
            startup_snippet: None,
            no_startup_snippet: false,
            tags: vec![],
            terminal: None,
            totp: None,
            detect_os: None,
            agent_forward: None,
            proxy: None,
            no_proxy: false,
        }
    }

    /// [`SecretRoles`] of [`Host::secret_ids`].
    #[must_use]
    pub fn secret_roles(&self) -> SecretRoles {
        settings_roles(self.totp.as_ref(), self.proxy.as_ref(), self.env.values())
    }

    /// Every sealed secret this host names: its one-time-code key, proxy password and sealed variables.
    pub fn secret_ids(&self) -> Vec<EntityId> {
        settings_secret_ids(self.totp.as_ref(), self.proxy.as_ref(), self.env.values())
    }

    /// Rewrites every secret id `secret_ids` lists.
    pub fn remap_secrets(&mut self, f: impl Fn(&mut EntityId)) {
        remap_settings(
            self.totp.as_mut(),
            self.proxy.as_mut(),
            self.env.values_mut(),
            &f,
        );
    }
}

impl FolderSettings {
    /// [`SecretRoles`] of [`FolderSettings::secret_ids`].
    #[must_use]
    pub fn secret_roles(&self) -> SecretRoles {
        settings_roles(
            self.totp.as_ref(),
            self.proxy.as_ref(),
            self.env.iter().flat_map(|e| e.values()),
        )
    }

    /// Every sealed secret these settings name: one-time-code key, proxy password, sealed variables.
    pub fn secret_ids(&self) -> Vec<EntityId> {
        settings_secret_ids(
            self.totp.as_ref(),
            self.proxy.as_ref(),
            self.env.iter().flat_map(|e| e.values()),
        )
    }

    /// Rewrites every secret id `secret_ids` lists.
    pub fn remap_secrets(&mut self, f: impl Fn(&mut EntityId)) {
        remap_settings(
            self.totp.as_mut(),
            self.proxy.as_mut(),
            self.env.iter_mut().flat_map(|e| e.values_mut()),
            &f,
        );
    }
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
    pub env: Option<BTreeMap<String, EnvValue>>,
    /// Run on connect: a snippet written once after the shell opens. `None` inherits (nearest folder).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub startup_snippet: Option<EntityId>,
    /// Run nothing on connect; stops startup-snippet inheritance from the folders above.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub no_startup_snippet: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub terminal: Option<TerminalPrefs>,
    /// One-time codes for keyboard-interactive sign-in. A host resolves its own, then its identity's, then the nearest folder's.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub totp: Option<TotpConfig>,
    /// Run the read-only OS probe after the shell opens. `None` inherits (nearest folder, then the app setting).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub detect_os: Option<bool>,
    /// Forward the local SSH agent to the host's shell. `None` inherits (nearest folder, then off).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub agent_forward: Option<bool>,
    /// Dial the route's first hop through this proxy. `None` inherits (nearest folder).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub proxy: Option<Proxy>,
    /// Connect directly; stops proxy inheritance from the folders above.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub no_proxy: bool,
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

/// A one-time-code generator. The key is a sealed vault secret, stored like a password.
/// Serialized flat: `secret`, `digits`, `period`, `algorithm`, `autofill`, `auto_send`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(try_from = "TotpRaw", into = "TotpRaw")]
pub struct TotpConfig {
    pub secret: EntityId,
    pub params: TotpParams,
    /// Fill in the code when the server asks for one.
    pub autofill: bool,
    /// Send the filled code without showing the prompt.
    pub auto_send: bool,
}

// Strict wire form, like `AuthRaw`; the conversion validates digits and period.
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct TotpRaw {
    secret: EntityId,
    digits: u8,
    period: u32,
    algorithm: Algorithm,
    #[serde(default = "yes")]
    autofill: bool,
    #[serde(default)]
    auto_send: bool,
}

fn yes() -> bool {
    true
}

impl TryFrom<TotpRaw> for TotpConfig {
    type Error = String;

    fn try_from(r: TotpRaw) -> std::result::Result<Self, String> {
        Ok(Self {
            secret: r.secret,
            params: TotpParams::new(r.algorithm, r.digits, r.period)
                .map_err(|e| format!("totp: {e}"))?,
            autofill: r.autofill,
            auto_send: r.auto_send,
        })
    }
}

impl From<TotpConfig> for TotpRaw {
    fn from(c: TotpConfig) -> Self {
        Self {
            secret: c.secret,
            digits: c.params.digits(),
            period: c.params.period(),
            algorithm: c.params.algorithm(),
            autofill: c.autofill,
            auto_send: c.auto_send,
        }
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
    /// One-time codes for keyboard-interactive sign-in. A host resolves its own, then its identity's, then the nearest folder's.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub totp: Option<TotpConfig>,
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

impl Identity {
    /// [`SecretRoles`] of [`Identity::secret_ids`].
    #[must_use]
    pub fn secret_roles(&self) -> SecretRoles {
        let password = match self.auth {
            AuthMethod::Password { secret } => Some(("password", secret)),
            _ => None,
        };
        sorted(
            password
                .into_iter()
                .chain(self.totp.as_ref().map(|t| ("totp", t.secret)))
                .collect(),
        )
    }

    /// Every sealed secret this identity names: its password and one-time-code key.
    #[must_use]
    pub fn secret_ids(&self) -> Vec<EntityId> {
        let password = match self.auth {
            AuthMethod::Password { secret } => Some(secret),
            _ => None,
        };
        password
            .into_iter()
            .chain(self.totp.as_ref().map(|t| t.secret))
            .collect()
    }
}

impl SshKey {
    /// [`SecretRoles`] of [`SshKey::secret_ids`].
    #[must_use]
    pub fn secret_roles(&self) -> SecretRoles {
        sorted(
            std::iter::once(("secret", self.secret))
                .chain(self.passphrase.map(|p| ("passphrase", p)))
                .collect(),
        )
    }

    /// Every sealed secret this key names: the private key and its passphrase.
    #[must_use]
    pub fn secret_ids(&self) -> Vec<EntityId> {
        std::iter::once(self.secret)
            .chain(self.passphrase)
            .collect()
    }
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

/// A port forward defined on a host, or on a folder for every host below it: exactly one of
/// `host` and `folder` is set (a file with neither or both does not parse).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(try_from = "TunnelToml")]
pub struct Tunnel {
    pub id: EntityId,
    pub slug: String,
    pub label: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub host: Option<EntityId>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub folder: Option<FolderPath>,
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

impl Tunnel {
    /// Exactly one owner: a host or a folder.
    pub fn check_owner(&self) -> Result<()> {
        if self.host.is_some() == self.folder.is_some() {
            return Err(CoreError::Parse(format!(
                "tunnel {}: set exactly one of host or folder",
                self.label
            )));
        }
        Ok(())
    }
}

/// `Tunnel` as written, before the owner check.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct TunnelToml {
    id: EntityId,
    slug: String,
    label: String,
    #[serde(default)]
    host: Option<EntityId>,
    #[serde(default)]
    folder: Option<FolderPath>,
    kind: TunnelKind,
    bind_addr: String,
    bind_port: u16,
    #[serde(default)]
    target_host: Option<String>,
    #[serde(default)]
    target_port: Option<u16>,
    #[serde(default)]
    auto_start: bool,
}

impl TryFrom<TunnelToml> for Tunnel {
    type Error = CoreError;
    fn try_from(t: TunnelToml) -> Result<Self> {
        let t = Tunnel {
            id: t.id,
            slug: t.slug,
            label: t.label,
            host: t.host,
            folder: t.folder,
            kind: t.kind,
            bind_addr: t.bind_addr,
            bind_port: t.bind_port,
            target_host: t.target_host,
            target_port: t.target_port,
            auto_start: t.auto_start,
        };
        t.check_owner()?;
        Ok(t)
    }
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
            detect_os: None,
            agent_forward: None,
            totp: None,
            id: EntityId::new(),
            slug: "web".into(),
            label: "Web".into(),
            hostname: "web.example.com".into(),
            port: Some(2222),
            username: None,
            identity: Some(EntityId::new()),
            no_identity: false,
            proxy: None,
            no_proxy: false,
            no_startup_snippet: false,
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

    /// A host and a folder with the same settings name the same secrets, and remap them alike.
    #[test]
    fn host_and_folder_settings_share_their_secret_ids() {
        let (totp, proxy, var) = (EntityId::new(), EntityId::new(), EntityId::new());
        let env = BTreeMap::from([
            ("A".into(), EnvValue::Plain("x".into())),
            ("B".into(), EnvValue::Sealed { sealed: var }),
        ]);
        let t = TotpConfig {
            secret: totp,
            params: TotpParams::new(Algorithm::Sha256, 8, 60).unwrap(),
            autofill: false,
            auto_send: false,
        };
        let p = Proxy {
            kind: ProxyKind::Socks5,
            host: "p".into(),
            port: 1080,
            username: None,
            password: Some(proxy),
        };
        let mut h = Host {
            totp: Some(t.clone()),
            proxy: Some(p.clone()),
            env: env.clone(),
            ..Host::new("h", "h")
        };
        let mut f = FolderSettings {
            totp: Some(t),
            proxy: Some(p),
            env: Some(env),
            ..Default::default()
        };
        assert_eq!(h.secret_ids(), vec![totp, proxy, var]);
        assert_eq!(f.secret_ids(), h.secret_ids());
        let to = EntityId::new();
        h.remap_secrets(|id| *id = to);
        f.remap_secrets(|id| *id = to);
        assert_eq!(h.secret_ids(), vec![to; 3]);
        assert_eq!(f.secret_ids(), h.secret_ids());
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
            totp: None,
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
            totp: None,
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

    fn totp() -> TotpConfig {
        TotpConfig {
            secret: EntityId::new(),
            params: TotpParams::new(Algorithm::Sha256, 8, 60).unwrap(),
            autofill: true,
            auto_send: false,
        }
    }

    #[test]
    fn totp_roundtrips_on_host_folder_and_identity() {
        let mut h = host();
        h.totp = Some(totp());
        let s = toml::to_string(&h).unwrap();
        assert!(
            s.contains("[totp]") && s.contains("algorithm = \"sha256\""),
            "{s}"
        );
        assert_eq!(toml::from_str::<Host>(&s).unwrap(), h);

        let f = FolderSettings {
            totp: Some(totp()),
            ..Default::default()
        };
        let s = toml::to_string(&f).unwrap();
        assert_eq!(toml::from_str::<FolderSettings>(&s).unwrap(), f);

        let i = Identity {
            id: EntityId::new(),
            slug: "me".into(),
            label: "Me".into(),
            username: "me".into(),
            auth: AuthMethod::Agent,
            totp: Some(totp()),
        };
        let s = toml::to_string(&i).unwrap();
        assert_eq!(toml::from_str::<Identity>(&s).unwrap(), i);
    }

    #[test]
    fn old_files_without_totp_load_and_write_unchanged() {
        let id = EntityId::new();
        let old = format!(
            "id = \"{id}\"\nslug = \"web\"\nlabel = \"Web\"\nhostname = \"web.example.com\"\n"
        );
        let h: Host = toml::from_str(&old).unwrap();
        assert_eq!(h.totp, None);
        assert_eq!(toml::to_string(&h).unwrap(), old);
        let old = format!(
            "id = \"{id}\"\nslug = \"me\"\nlabel = \"Me\"\nusername = \"me\"\n\n[auth]\ntype = \"agent\"\n"
        );
        let i: Identity = toml::from_str(&old).unwrap();
        assert_eq!(i.totp, None);
        assert_eq!(toml::to_string(&i).unwrap(), old);
        let f: FolderSettings = toml::from_str("").unwrap();
        assert_eq!(f, FolderSettings::default());
    }

    /// I3: the OS-probe override is optional and strict; an old file still loads and writes unchanged.
    #[test]
    fn detect_os_roundtrips_and_old_files_are_unchanged() {
        let mut h = host();
        let plain = toml::to_string(&h).unwrap();
        assert!(!plain.contains("detect_os"), "{plain}");
        h.detect_os = Some(false);
        let s = toml::to_string(&h).unwrap();
        assert!(s.contains("detect_os = false"), "{s}");
        assert_eq!(toml::from_str::<Host>(&s).unwrap(), h);
        let f = FolderSettings {
            detect_os: Some(true),
            ..Default::default()
        };
        let s = toml::to_string(&f).unwrap();
        assert_eq!(s, "detect_os = true\n");
        assert_eq!(toml::from_str::<FolderSettings>(&s).unwrap(), f);
        assert!(toml::from_str::<FolderSettings>("detect_os = \"yes\"\n").is_err());
        assert_eq!(
            toml::from_str::<FolderSettings>("").unwrap().detect_os,
            None
        );
    }

    #[test]
    fn totp_strict_fields_and_values() {
        let s = toml::to_string(&FolderSettings {
            totp: Some(totp()),
            ..Default::default()
        })
        .unwrap();
        let reject = |s: &str, want: &str| {
            let e = toml::from_str::<FolderSettings>(s)
                .map_err(CoreError::from)
                .unwrap_err();
            assert!(matches!(&e, CoreError::Parse(m) if m.contains(want)), "{e}");
        };
        reject(&s.replace("digits = 8", "digits = 8\nbogus = 1"), "bogus");
        reject(&s.replace("digits = 8", "digits = 7"), "6 or 8 digits");
        reject(&s.replace("period = 60", "period = 0"), "period");
        reject(&s.replace("\"sha256\"", "\"md5\""), "md5");
        // autofill defaults on, auto_send off.
        let min = s
            .replace("autofill = true\n", "")
            .replace("auto_send = false\n", "");
        let t = toml::from_str::<FolderSettings>(&min)
            .unwrap()
            .totp
            .unwrap();
        assert!(t.autofill && !t.auto_send);
    }

    #[test]
    fn sealed_env_value_is_an_id_in_the_file() {
        let mut h = host();
        let id = EntityId::new();
        h.env
            .insert("DB_PASSWORD".into(), EnvValue::Sealed { sealed: id });
        let s = toml::to_string(&h).unwrap();
        assert!(
            s.contains(&format!("[env.DB_PASSWORD]\nsealed = \"{id}\"")),
            "{s}"
        );
        assert!(s.contains("LANG = \"C\""), "{s}");
        assert_eq!(toml::from_str::<Host>(&s).unwrap(), h);
        assert_eq!(h.secret_ids(), vec![id]);
        let bad = s.replace(
            &format!("sealed = \"{id}\""),
            &format!("sealed = \"{id}\"\nextra = 1"),
        );
        assert!(toml::from_str::<Host>(&bad).is_err(), "{bad}");
    }

    #[test]
    fn remap_secrets_reaches_sealed_env() {
        let mut h = host();
        let (a, b) = (EntityId::new(), EntityId::new());
        h.env.insert("TOKEN".into(), EnvValue::Sealed { sealed: a });
        h.remap_secrets(|id| {
            if *id == a {
                *id = b;
            }
        });
        assert_eq!(h.env["TOKEN"], EnvValue::Sealed { sealed: b });
        assert_eq!(h.env["LANG"], EnvValue::from("C"));
    }

    #[test]
    fn env_names() {
        for ok in ["A", "_x", "DB_PASSWORD", "a1_"] {
            assert!(check_env_name(ok).is_ok(), "{ok}");
        }
        for bad in ["", "1A", "A-B", "A B", "É", "A=B"] {
            assert!(check_env_name(bad).is_err(), "{bad}");
        }
    }
}
