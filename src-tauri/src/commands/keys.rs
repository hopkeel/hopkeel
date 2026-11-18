//! The Keychain: SSH keys stored sealed in the vault. Private key material is never returned.
use hopline_core::import::ssh_config;
use hopline_core::keys::{self, KeyKind};
use hopline_core::model::{AuthMethod, EntityId, SshKey};
use hopline_core::ssh::known_hosts::fingerprint;
use secrecy::SecretString;
use serde::{Deserialize, Serialize};
use specta::Type;
use std::sync::Arc;
use tauri::State;

use super::vault::ImportReportDto;
use crate::error::{AppError, Result};
use crate::state::{blocking, parse_id, AppState, Unlocked};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize, Type)]
#[serde(rename_all = "lowercase")]
pub enum KeyType {
    #[default]
    Ed25519,
    Rsa4096,
    Ecdsa256,
}

#[derive(Debug, Clone, Serialize, Type)]
pub struct KeySummary {
    pub id: String,
    pub label: String,
    pub key_type: String,
    pub fingerprint: String,
    pub has_passphrase: bool,
    /// Vault id.
    pub vault: String,
    /// Identity ids that use this key.
    pub used_by: Vec<String>,
    /// YYYY-MM-DD.
    pub created: String,
}

fn secret(s: Option<String>) -> Option<SecretString> {
    s.filter(|s| !s.is_empty()).map(SecretString::from)
}

fn summary(u: &Unlocked, k: &SshKey) -> KeySummary {
    KeySummary {
        id: k.id.to_string(),
        label: k.label.clone(),
        key_type: k.key_type.clone(),
        fingerprint: ssh_key_fingerprint(&k.public_key),
        // Recorded when the key was stored: listing never decrypts.
        has_passphrase: k.encrypted || k.passphrase.is_some(),
        vault: u.vault.id().to_string(),
        used_by: used_by(u, k.id),
        created: k.created.clone(),
    }
}

fn ssh_key_fingerprint(line: &str) -> String {
    ssh_key::PublicKey::from_openssh(line)
        .map(|k| fingerprint(&k))
        .unwrap_or_else(|_| "<unparseable key>".into())
}

fn used_by(u: &Unlocked, id: EntityId) -> Vec<String> {
    u.vault
        .identities()
        .filter(|i| i.auth == AuthMethod::Key { key: id })
        .map(|i| i.id.to_string())
        .collect()
}

/// M1 has one vault: the personal one.
fn check_vault(u: &Unlocked, vault_id: &str) -> Result<()> {
    if vault_id == u.vault.id().to_string() {
        Ok(())
    } else {
        Err(AppError::invalid("unknown vault"))
    }
}

fn key(u: &Unlocked, id: EntityId) -> Result<SshKey> {
    u.vault
        .key(id)
        .cloned()
        .ok_or_else(|| AppError::not_found("key"))
}

impl AppState {
    pub fn list_keys(&self) -> Result<Vec<KeySummary>> {
        self.with(|u| Ok(u.vault.keys().map(|k| summary(u, k)).collect()))
    }

    pub fn generate_key(
        &self,
        label: String,
        key_type: Option<KeyType>,
        passphrase: Option<String>,
        vault_id: String,
    ) -> Result<KeySummary> {
        let passphrase = secret(passphrase);
        let kind = match key_type.unwrap_or_default() {
            KeyType::Ed25519 => KeyKind::Ed25519,
            KeyType::Rsa4096 => KeyKind::Rsa4096,
            KeyType::Ecdsa256 => KeyKind::Ecdsa256,
        };
        self.with(|u| check_vault(u, &vault_id))?;
        // Outside the state lock: RSA-4096 generation takes seconds.
        let new = keys::generate(kind, &label, passphrase)?;
        self.with(|u| {
            check_vault(u, &vault_id)?;
            let k = keys::add_key(&mut u.vault, &u.keys, &label, new)?;
            Ok(summary(u, &k))
        })
    }

    /// Exactly one of `pem` (key text) or `path` (a file the user picked).
    pub fn import_key(
        &self,
        label: String,
        pem: Option<String>,
        path: Option<String>,
        passphrase: Option<String>,
        vault_id: String,
    ) -> Result<KeySummary> {
        self.with(|u| check_vault(u, &vault_id))?;
        let text = match (pem, path) {
            (Some(p), None) => SecretString::from(p),
            // Read in core, which refuses symlinks and non-regular files.
            (None, Some(path)) => keys::read_key_file(std::path::Path::new(&path))?,
            _ => return Err(AppError::invalid("give either pem or path")),
        };
        let passphrase = secret(passphrase);
        self.with(|u| {
            check_vault(u, &vault_id)?;
            let k = keys::import_key(&mut u.vault, &u.keys, &label, text, passphrase)?;
            Ok(summary(u, &k))
        })
    }

    pub fn import_ssh_dir(&self) -> Result<ImportReportDto> {
        self.with(|u| {
            Ok(ssh_config::import_ssh_dir(&self.paths.ssh_dir, &mut u.vault, &u.keys)?.into())
        })
    }

    pub fn public_key(&self, id: String) -> Result<String> {
        let id = parse_id(&id)?;
        self.with(|u| Ok(key(u, id)?.public_key))
    }

    pub fn rename_key(&self, id: String, label: String) -> Result<KeySummary> {
        let id = parse_id(&id)?;
        self.with(|u| {
            let mut k = key(u, id)?;
            k.label = label;
            k.slug = String::new();
            u.vault.put_key(k)?;
            Ok(summary(u, &key(u, id)?))
        })
    }

    /// `old` None uses the stored passphrase (if any); `new` None removes the passphrase.
    pub fn change_key_passphrase(
        &self,
        id: String,
        old: Option<String>,
        new: Option<String>,
    ) -> Result<KeySummary> {
        let id = parse_id(&id)?;
        let (old, new) = (secret(old), secret(new));
        self.with(|u| {
            let k = keys::change_passphrase(&mut u.vault, &u.keys, id, old, new)?;
            Ok(summary(u, &k))
        })
    }

    /// Removes the key and its sealed secrets in one commit.
    pub fn delete_key(&self, id: String) -> Result<()> {
        let id = parse_id(&id)?;
        self.with(|u| {
            let k = key(u, id)?;
            if !used_by(u, id).is_empty() {
                return Err(AppError::new(
                    "KeyInUse",
                    "an identity uses this key; change it first",
                ));
            }
            u.vault.batch(
                |_: &()| format!("key: delete {}", k.slug),
                |v| {
                    v.delete_key(id)?;
                    v.delete_secret(k.secret)?;
                    if let Some(p) = k.passphrase {
                        v.delete_secret(p)?;
                    }
                    Ok(())
                },
            )?;
            Ok(())
        })
    }
}

#[tauri::command]
#[specta::specta]
pub async fn list_keys(state: State<'_, Arc<AppState>>) -> Result<Vec<KeySummary>> {
    blocking(state.inner(), move |s| s.list_keys()).await
}

/// `key_type` defaults to ed25519. A passphrase encrypts the stored key and is itself
/// sealed, so connecting needs no prompt.
#[tauri::command]
#[specta::specta]
pub async fn generate_key(
    state: State<'_, Arc<AppState>>,
    label: String,
    key_type: Option<KeyType>,
    passphrase: Option<String>,
    vault_id: String,
) -> Result<KeySummary> {
    blocking(state.inner(), move |s| {
        s.generate_key(label, key_type, passphrase, vault_id)
    })
    .await
}

#[tauri::command]
#[specta::specta]
pub async fn import_key(
    state: State<'_, Arc<AppState>>,
    label: String,
    pem: Option<String>,
    path: Option<String>,
    passphrase: Option<String>,
    vault_id: String,
) -> Result<KeySummary> {
    blocking(state.inner(), move |s| {
        s.import_key(label, pem, path, passphrase, vault_id)
    })
    .await
}

/// Imports `~/.ssh/id_*` (not `.pub`, not symlinks), skipping keys already present.
#[tauri::command]
#[specta::specta]
pub async fn import_ssh_dir(state: State<'_, Arc<AppState>>) -> Result<ImportReportDto> {
    blocking(state.inner(), move |s| s.import_ssh_dir()).await
}

#[tauri::command]
#[specta::specta]
pub async fn public_key(state: State<'_, Arc<AppState>>, id: String) -> Result<String> {
    blocking(state.inner(), move |s| s.public_key(id)).await
}

#[tauri::command]
#[specta::specta]
pub async fn rename_key(
    state: State<'_, Arc<AppState>>,
    id: String,
    label: String,
) -> Result<KeySummary> {
    blocking(state.inner(), move |s| s.rename_key(id, label)).await
}

/// `new` is reserved in TypeScript, hence the longer argument names.
#[tauri::command]
#[specta::specta]
pub async fn change_key_passphrase(
    state: State<'_, Arc<AppState>>,
    id: String,
    old_passphrase: Option<String>,
    new_passphrase: Option<String>,
) -> Result<KeySummary> {
    blocking(state.inner(), move |s| {
        s.change_key_passphrase(id, old_passphrase, new_passphrase)
    })
    .await
}

/// Refused with `KeyInUse` while an identity uses the key.
#[tauri::command]
#[specta::specta]
pub async fn delete_key(state: State<'_, Arc<AppState>>, id: String) -> Result<()> {
    blocking(state.inner(), move |s| s.delete_key(id)).await
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::commands::hosts::{AuthType, IdentityForm};
    use crate::state::test_support::*;

    fn vault_id(s: &AppState) -> String {
        s.with(|u| Ok(u.vault.id().to_string())).unwrap()
    }

    #[tokio::test]
    async fn delete_key_in_use_refused() {
        let (_d, s) = unlocked().await;
        let k = s
            .generate_key("deploy".into(), None, None, vault_id(&s))
            .unwrap();
        let ident = s
            .save_identity(IdentityForm {
                id: None,
                label: "Deploy".into(),
                username: "deploy".into(),
                auth_type: AuthType::Key,
                password: None,
                key_id: Some(k.id.clone()),
            })
            .unwrap();
        assert_eq!(s.list_keys().unwrap()[0].used_by, vec![ident.clone()]);
        assert_eq!(s.delete_key(k.id.clone()).unwrap_err().kind, "KeyInUse");
        s.save_identity(IdentityForm {
            id: Some(ident),
            label: "Deploy".into(),
            username: "deploy".into(),
            auth_type: AuthType::Agent,
            password: None,
            key_id: None,
        })
        .unwrap();
        s.delete_key(k.id).unwrap();
        assert!(s.list_keys().unwrap().is_empty());
    }

    fn ed25519(pass: Option<&str>) -> String {
        let k = ssh_key::PrivateKey::random(
            &mut ssh_key::rand_core::OsRng,
            ssh_key::Algorithm::Ed25519,
        )
        .unwrap();
        let k = match pass {
            Some(p) => k.encrypt(&mut ssh_key::rand_core::OsRng, p).unwrap(),
            None => k,
        };
        k.to_openssh(ssh_key::LineEnding::LF).unwrap().to_string()
    }

    #[tokio::test]
    async fn import_key_path_goes_through_core_loader() {
        let (d, s) = state();
        let e = s
            .import_key(
                "k".into(),
                None,
                Some("/nonexistent".into()),
                None,
                "v".into(),
            )
            .unwrap_err();
        assert_eq!(e.kind, "Locked", "locked check before any read");
        let (d2, s) = unlocked().await;
        drop(d);
        let real = d2.path().join("real_key");
        std::fs::write(&real, ed25519(None)).unwrap();
        #[cfg(unix)]
        {
            let link = d2.path().join("link_key");
            std::os::unix::fs::symlink(&real, &link).unwrap();
            let e = s
                .import_key(
                    "k".into(),
                    None,
                    Some(link.display().to_string()),
                    None,
                    vault_id(&s),
                )
                .unwrap_err();
            assert_eq!(e.kind, "InvalidKey", "{}", e.message);
        }
        s.import_key(
            "k".into(),
            None,
            Some(real.display().to_string()),
            None,
            vault_id(&s),
        )
        .unwrap();
    }

    #[tokio::test]
    async fn list_keys_never_decrypts() {
        let (d, s) = unlocked().await;
        let ssh = d.path().join("ssh");
        std::fs::create_dir_all(&ssh).unwrap();
        // Encrypted, imported without its passphrase: only the stored flag knows.
        std::fs::write(ssh.join("id_enc"), ed25519(Some("pw"))).unwrap();
        assert_eq!(s.import_ssh_dir().unwrap().keys_added, 1);
        std::fs::remove_dir_all(s.paths.vault.join("secrets")).unwrap();
        let keys = s.list_keys().unwrap();
        assert!(keys[0].has_passphrase);
    }

    #[tokio::test]
    async fn keys_flow_never_returns_private_material() {
        let (d, s) = unlocked().await;
        let vid = vault_id(&s);
        assert_eq!(
            s.generate_key("x".into(), None, None, "nope".into())
                .unwrap_err()
                .kind,
            "InvalidInput"
        );
        let k = s
            .generate_key(
                "ecdsa".into(),
                Some(KeyType::Ecdsa256),
                Some("pw".into()),
                vid.clone(),
            )
            .unwrap();
        assert!(k.has_passphrase);
        assert!(k.fingerprint.starts_with("SHA256:"));
        let json = serde_json::to_string(&s.list_keys().unwrap()).unwrap();
        assert!(!json.contains("PRIVATE KEY"));
        assert!(s
            .public_key(k.id.clone())
            .unwrap()
            .starts_with("ecdsa-sha2-nistp256 "));
        let k = s
            .change_key_passphrase(k.id, Some("pw".into()), None)
            .unwrap();
        assert!(!k.has_passphrase);
        assert_eq!(
            s.rename_key(k.id, "renamed".into()).unwrap().label,
            "renamed"
        );

        let e = s
            .import_key("bad".into(), Some("junk".into()), None, None, vid.clone())
            .unwrap_err();
        assert_eq!(e.kind, "InvalidKey");
        let sec1 = "-----BEGIN EC PRIVATE KEY-----\nAAAA\n-----END EC PRIVATE KEY-----\n";
        let e = s
            .import_key("ec".into(), Some(sec1.into()), None, None, vid.clone())
            .unwrap_err();
        assert!(
            e.message.contains("ssh-keygen -p -m PKCS8"),
            "{}",
            e.message
        );

        // import_ssh_dir: id_* only, no .pub, no symlinks.
        let ssh = d.path().join("ssh");
        std::fs::create_dir_all(&ssh).unwrap();
        let pk = ssh_key::PrivateKey::random(
            &mut ssh_key::rand_core::OsRng,
            ssh_key::Algorithm::Ed25519,
        )
        .unwrap();
        let text = pk.to_openssh(ssh_key::LineEnding::LF).unwrap();
        std::fs::write(ssh.join("id_ed25519"), text.as_bytes()).unwrap();
        std::fs::write(ssh.join("id_ed25519.pub"), "ssh-ed25519 AAAA x").unwrap();
        std::fs::write(ssh.join("config"), "").unwrap();
        // The symlink points at a different key, so skipping it is observable.
        let other = d.path().join("elsewhere_key");
        std::fs::write(&other, ed25519(None)).unwrap();
        #[cfg(unix)]
        std::os::unix::fs::symlink(&other, ssh.join("id_link")).unwrap();
        let r = s.import_ssh_dir().unwrap();
        assert_eq!(r.keys_added, 1);
        #[cfg(unix)]
        assert!(
            r.skipped
                .iter()
                .any(|(f, why)| f.ends_with("id_link") && why.contains("symlink")),
            "{:?}",
            r.skipped
        );
        assert_eq!(s.import_ssh_dir().unwrap().keys_added, 0, "deduped");
        // The same key pasted as text is a conflict.
        let e = s
            .import_key("dup".into(), Some(text.to_string()), None, None, vid)
            .unwrap_err();
        assert_eq!(e.kind, "Conflict");
    }
}
