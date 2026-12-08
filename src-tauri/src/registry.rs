//! The device-local vault registry, `<data>/vaults.toml` (M3-R13): where each team vault lives on
//! this device and how it reaches its remote. Never committed; secrets (identity keys, tokens)
//! stay in the personal vault and are named here by id.
use std::path::{Path, PathBuf};

use hopkeel_core::model::EntityId;
use serde::{Deserialize, Serialize};

use crate::error::{AppError, Result};

/// How this device signs in to a vault's remote.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum Auth {
    /// ssh through the agent.
    Agent,
    /// ssh with a personal-vault identity.
    Identity { id: EntityId },
    /// https through `git credential`.
    CredentialHelper,
    /// https with an access token sealed in the personal vault as secret `secret`.
    Token { secret: EntityId },
}

impl Auth {
    /// The kind alone, as the personal vault's team list records it (M3-R13).
    pub fn kind(&self) -> &'static str {
        match self {
            Auth::Agent => "agent",
            Auth::Identity { .. } => "identity",
            Auth::CredentialHelper => "credential_helper",
            Auth::Token { .. } => "token",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Entry {
    pub id: EntityId,
    /// The local clone.
    pub path: PathBuf,
    pub url: String,
    pub auth: Auth,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ca_pem: Option<String>,
    #[serde(default)]
    pub paused: bool,
    /// Joined with an invite and not approved yet (M3-R20).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub joining: Option<Joining>,
}

/// The joiner's "awaiting approval" marker: the join request's ref, and whether it disappeared
/// without the approval (declined, revoked or expired).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Joining {
    pub request: String,
    #[serde(default)]
    pub declined: bool,
}

/// Team vaults in opening order (M3-R12: personal first, then these).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Registry {
    #[serde(default, rename = "vault")]
    pub vaults: Vec<Entry>,
}

impl Registry {
    /// A missing file is an empty registry; one that does not parse is an error (never reset).
    pub fn load(path: &Path) -> Result<Registry> {
        match std::fs::read_to_string(path) {
            Ok(t) => toml::from_str(&t)
                .map_err(|e| AppError::new("Parse", format!("vaults.toml: {}", e.message()))),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Registry::default()),
            Err(e) => Err(hopkeel_core::CoreError::from(e).into()),
        }
    }

    /// Written to a temp file and renamed over, so a crash never leaves half a registry.
    pub fn save(&self, path: &Path) -> Result<()> {
        let body = toml::to_string(self).map_err(|e| AppError::new("Internal", e.to_string()))?;
        let tmp = path.with_extension("toml.tmp");
        let io = |e: std::io::Error| AppError::from(hopkeel_core::CoreError::from(e));
        if let Some(d) = path.parent() {
            std::fs::create_dir_all(d).map_err(io)?;
        }
        std::fs::write(&tmp, body).map_err(io)?;
        std::fs::rename(&tmp, path).map_err(io)
    }

    pub fn get(&self, id: EntityId) -> Option<&Entry> {
        self.vaults.iter().find(|e| e.id == id)
    }

    pub fn get_mut(&mut self, id: EntityId) -> Option<&mut Entry> {
        self.vaults.iter_mut().find(|e| e.id == id)
    }
}

/// One vault's device-local choices (owner R2).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Prefs {
    /// "Ask before sending changes": every change waits in the Sync center.
    #[serde(default)]
    pub ask_before_sending: bool,
    /// The first-secret confirm was answered with Save on this device: not asked again.
    #[serde(default)]
    pub first_secret_ok: bool,
    /// The account the sealed token signs in as, from the server's who-am-I when the sign-in was
    /// set (R02); none for any other sign-in, or when the server didn't say.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub account: Option<String>,
    /// The sign-in `account` was last asked for: the sealed token's secret id, or `helper`. A
    /// sign-in already asked is not asked again on unlock or sync, whatever the server said.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub account_tried: Option<String>,
}

/// `<data>/vault-prefs.toml`: [`Prefs`] by vault id, kept apart from `vaults.toml` so a build
/// that predates them still reads the registry (its entries reject unknown fields). Unknown keys
/// here are ignored; a missing file is every vault's defaults. A file that can't be read or parsed
/// is kept as it is (never rewritten) and fails safe: "Ask before sending" on, the confirm asks.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct VaultPrefs {
    #[serde(default, rename = "vault")]
    vaults: std::collections::BTreeMap<String, Prefs>,
    /// Why the file couldn't be read; set only by `load`.
    #[serde(skip)]
    broken: Option<String>,
}

impl VaultPrefs {
    /// Beside the registry at `registry`.
    pub fn path(registry: &Path) -> PathBuf {
        registry.with_file_name("vault-prefs.toml")
    }

    /// Never fails: a missing file is the defaults; one that can't be read or parsed is noted
    /// ([`VaultPrefs::error`]) and every vault reads fail-safe from it.
    pub fn load(registry: &Path) -> VaultPrefs {
        match std::fs::read_to_string(Self::path(registry)) {
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => VaultPrefs::default(),
            Err(e) => VaultPrefs::broken(e.to_string()),
            Ok(t) => toml::from_str(&t)
                .unwrap_or_else(|e: toml::de::Error| VaultPrefs::broken(e.message().to_owned())),
        }
    }

    fn broken(why: String) -> VaultPrefs {
        VaultPrefs {
            broken: Some(why),
            ..VaultPrefs::default()
        }
    }

    /// Why the file can't be read, for Vault settings; None when it reads (or is missing).
    pub fn error(&self) -> Option<String> {
        self.broken
            .as_ref()
            .map(|why| format!("This device's vault choices can't be read ({why}). Until vault-prefs.toml is fixed or removed, every change waits in the Sync center."))
    }

    pub fn get(&self, id: EntityId) -> Prefs {
        if self.broken.is_some() {
            return Prefs {
                ask_before_sending: true,
                first_secret_ok: false,
                account: None,
                account_tried: None,
            };
        }
        self.vaults
            .get(&id.to_string())
            .cloned()
            .unwrap_or_default()
    }

    /// Changes vault `id`'s prefs with `f` and saves the file (atomic replace). Refused, with the
    /// file untouched, while it can't be read: rewriting it would drop every other vault's.
    pub fn update(registry: &Path, id: EntityId, f: impl FnOnce(&mut Prefs)) -> Result<()> {
        let mut all = Self::load(registry);
        if let Some(e) = all.error() {
            return Err(AppError::new("Parse", e));
        }
        f(all.vaults.entry(id.to_string()).or_default());
        all.save(registry)
    }

    fn save(&self, registry: &Path) -> Result<()> {
        let body = toml::to_string(self).map_err(|e| AppError::new("Internal", e.to_string()))?;
        let path = Self::path(registry);
        let tmp = path.with_extension("toml.tmp");
        let io = |e: std::io::Error| AppError::from(hopkeel_core::CoreError::from(e));
        if let Some(d) = path.parent() {
            std::fs::create_dir_all(d).map_err(io)?;
        }
        std::fs::write(&tmp, body).map_err(io)?;
        std::fs::rename(&tmp, path).map_err(io)
    }

    /// A removed vault's choices go with it (best effort, atomic; a file that can't be read is
    /// left alone).
    pub fn forget(registry: &Path, id: EntityId) {
        let mut all = Self::load(registry);
        if all.broken.is_none() && all.vaults.remove(&id.to_string()).is_some() {
            let _ = all.save(registry);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn round_trips_and_a_missing_file_is_empty() {
        let d = tempfile::tempdir().unwrap();
        let p = d.path().join("vaults.toml");
        assert_eq!(Registry::load(&p).unwrap(), Registry::default());
        let r = Registry {
            vaults: vec![
                Entry {
                    id: EntityId::new(),
                    path: d.path().join("v1"),
                    url: "git@h:team.git".into(),
                    auth: Auth::Identity {
                        id: EntityId::new(),
                    },
                    ca_pem: None,
                    paused: false,
                    joining: None,
                },
                Entry {
                    id: EntityId::new(),
                    path: d.path().join("v2"),
                    url: "https://h/team.git".into(),
                    auth: Auth::Token {
                        secret: EntityId::new(),
                    },
                    ca_pem: Some("-----BEGIN CERTIFICATE-----".into()),
                    paused: true,
                    joining: None,
                },
            ],
        };
        r.save(&p).unwrap();
        assert_eq!(Registry::load(&p).unwrap(), r);
        std::fs::write(&p, "nonsense = [").unwrap();
        assert_eq!(Registry::load(&p).unwrap_err().kind, "Parse");
    }
}
