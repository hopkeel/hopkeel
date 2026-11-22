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
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Prefs {
    /// "Ask before sending changes": every change waits in Ready to send.
    #[serde(default)]
    pub ask_before_sending: bool,
    /// The first-secret confirm was answered with Save on this device: not asked again.
    #[serde(default)]
    pub first_secret_ok: bool,
}

/// `<data>/vault-prefs.toml`: [`Prefs`] by vault id, kept apart from `vaults.toml` so a build
/// that predates them still reads the registry (its entries reject unknown fields). Unknown keys
/// here are ignored; a missing or unreadable file is every vault's defaults.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct VaultPrefs {
    #[serde(default, rename = "vault")]
    vaults: std::collections::BTreeMap<String, Prefs>,
}

impl VaultPrefs {
    /// Beside the registry at `registry`.
    pub fn path(registry: &Path) -> PathBuf {
        registry.with_file_name("vault-prefs.toml")
    }

    /// Never fails: anything but a readable file is the defaults (the confirm then asks again;
    /// "Ask before sending" is off, as for a new vault).
    pub fn load(registry: &Path) -> VaultPrefs {
        std::fs::read_to_string(Self::path(registry))
            .ok()
            .and_then(|t| toml::from_str(&t).ok())
            .unwrap_or_default()
    }

    pub fn get(&self, id: EntityId) -> Prefs {
        self.vaults
            .get(&id.to_string())
            .copied()
            .unwrap_or_default()
    }

    /// Changes vault `id`'s prefs with `f` and saves the file (atomic replace).
    pub fn update(registry: &Path, id: EntityId, f: impl FnOnce(&mut Prefs)) -> Result<()> {
        let mut all = Self::load(registry);
        f(all.vaults.entry(id.to_string()).or_default());
        let body = toml::to_string(&all).map_err(|e| AppError::new("Internal", e.to_string()))?;
        let path = Self::path(registry);
        let tmp = path.with_extension("toml.tmp");
        let io = |e: std::io::Error| AppError::from(hopkeel_core::CoreError::from(e));
        if let Some(d) = path.parent() {
            std::fs::create_dir_all(d).map_err(io)?;
        }
        std::fs::write(&tmp, body).map_err(io)?;
        std::fs::rename(&tmp, path).map_err(io)
    }

    /// A removed vault's choices go with it (best effort).
    pub fn forget(registry: &Path, id: EntityId) {
        let mut all = Self::load(registry);
        if all.vaults.remove(&id.to_string()).is_some() {
            let _ = toml::to_string(&all)
                .ok()
                .map(|b| std::fs::write(Self::path(registry), b));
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
