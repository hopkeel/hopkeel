//! Setup, unlock/lock, views, recent hosts, ssh_config import, load errors.
use std::path::PathBuf;
use std::sync::Arc;

use hopline_core::crypto::KeyStore;
use hopline_core::import::ssh_config::{self, ImportReport};
use hopline_core::model::{EntityId, View};
use hopline_core::ssh::ConnectionPool;
use hopline_core::vault::Vault;
use secrecy::{ExposeSecret, SecretString};
use serde::{Deserialize, Serialize};
use specta::Type;
use tauri::State;
use zeroize::Zeroizing;

use crate::error::{AppError, Result};
use crate::state::{guard, parse_id, AppState, Unlocked};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Type)]
pub enum AppStatus {
    Setup,
    Locked,
    Unlocked,
}

/// The recovery key text, shown once. Zeroized when dropped; tauri's serialized copy of
/// the IPC response is not (see the Task 11 report).
#[derive(Type)]
#[specta(transparent)]
pub struct RecoveryText(#[specta(type = String)] Zeroizing<String>);

impl Serialize for RecoveryText {
    fn serialize<S: serde::Serializer>(&self, s: S) -> std::result::Result<S::Ok, S::Error> {
        s.serialize_str(&self.0)
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, Type)]
pub struct ViewForm {
    pub id: Option<String>,
    pub label: String,
    pub query: String,
}

#[derive(Debug, Clone, Serialize, Type)]
pub struct LoadErrorDto {
    pub path: String,
    pub reason: String,
}

/// Mirrors the core report with `u32` counts (TypeScript `number`).
#[derive(Debug, Clone, Serialize, Type)]
pub struct ImportReportDto {
    pub hosts_added: u32,
    pub identities_added: u32,
    pub keys_added: u32,
    pub tunnels_added: u32,
    /// (subject, reason)
    pub skipped: Vec<(String, String)>,
    /// (subject, note)
    pub notes: Vec<(String, String)>,
}

impl From<ImportReport> for ImportReportDto {
    fn from(r: ImportReport) -> Self {
        let n = |x: usize| u32::try_from(x).unwrap_or(u32::MAX);
        Self {
            hosts_added: n(r.hosts_added),
            identities_added: n(r.identities_added),
            keys_added: n(r.keys_added),
            tunnels_added: n(r.tunnels_added),
            skipped: r.skipped,
            notes: r.notes,
        }
    }
}

const RECENT_MAX: usize = 20;

fn open_or_create(root: &std::path::Path) -> Result<Vault> {
    if root.join(".hopline").join("vault.toml").exists() {
        Ok(Vault::open(root)?)
    } else {
        Ok(Vault::create(root, "personal")?)
    }
}

impl AppState {
    pub fn app_status(&self) -> AppStatus {
        if guard(&self.inner).is_some() {
            AppStatus::Unlocked
        } else if self.paths.keys.join("device.age").exists() {
            AppStatus::Locked
        } else {
            AppStatus::Setup
        }
    }

    pub async fn setup(&self, passphrase: String, device_name: String) -> Result<RecoveryText> {
        let passphrase = SecretString::from(passphrase);
        if self.app_status() != AppStatus::Setup {
            return Err(AppError::new("Conflict", "Hopline is already set up"));
        }
        if device_name.trim().is_empty() {
            return Err(AppError::invalid("device name is required"));
        }
        // Vault first: if it fails, no key store exists whose recovery key was never shown.
        let vault = open_or_create(&self.paths.vault)?;
        #[cfg(test)]
        let created =
            KeyStore::create_with_work_factor(&self.paths.keys, &passphrase, &device_name, 1);
        #[cfg(not(test))]
        let created = KeyStore::create(&self.paths.keys, &passphrase, &device_name);
        let (keys, recovery) = created?;
        let known = self.known_hosts(&vault)?;
        *guard(&self.inner) = Some(Unlocked { keys, vault, known });
        let text = recovery.display();
        Ok(RecoveryText(Zeroizing::new(
            text.expose_secret().to_owned(),
        )))
    }

    pub async fn unlock(&self, passphrase: String) -> Result<()> {
        let passphrase = SecretString::from(passphrase);
        let keys = KeyStore::unlock(&self.paths.keys, &passphrase)?;
        let vault = open_or_create(&self.paths.vault)?;
        let known = self.known_hosts(&vault)?;
        *guard(&self.inner) = Some(Unlocked { keys, vault, known });
        Ok(())
    }

    /// Drops the key store and vault, closes every session, and rejects pending prompts
    /// (dropping a prompt's sender answers it Reject/None).
    pub async fn lock(&self) -> Result<()> {
        guard(&self.inner).take();
        // Before the closes below, so a stalled close cannot delay rejecting a connect.
        *guard(&self.pool) = Arc::new(ConnectionPool::new());
        guard(&self.prompts).clear();
        let sessions: Vec<_> = guard(&self.sessions).drain().map(|(_, s)| s).collect();
        for s in sessions {
            let _ = s.shell.close().await;
        }
        Ok(())
    }

    pub fn vault_load_errors(&self) -> Result<Vec<LoadErrorDto>> {
        self.with(|u| {
            Ok(u.vault
                .load_errors()
                .iter()
                .map(|e| LoadErrorDto {
                    path: e.path.display().to_string(),
                    reason: e.reason.clone(),
                })
                .collect())
        })
    }

    pub fn import_ssh_config(&self, path: Option<String>) -> Result<ImportReportDto> {
        let path = path.map_or_else(|| self.paths.ssh_dir.join("config"), PathBuf::from);
        self.with(|u| {
            let r = ssh_config::import_ssh_config(&path, &mut u.vault, &u.keys)?;
            u.known = self.known_hosts(&u.vault)?;
            Ok(r.into())
        })
    }

    pub fn list_views(&self) -> Result<Vec<ViewForm>> {
        self.with(|u| {
            Ok(u.vault
                .views()
                .map(|v| ViewForm {
                    id: Some(v.id.to_string()),
                    label: v.label.clone(),
                    query: v.query.clone(),
                })
                .collect())
        })
    }

    pub fn save_view(&self, view: ViewForm) -> Result<String> {
        let id = view.id.as_deref().map(parse_id).transpose()?;
        self.with(|u| {
            let id = id.unwrap_or_else(EntityId::new);
            u.vault.put_view(View {
                id,
                slug: String::new(),
                label: view.label,
                query: view.query,
            })?;
            Ok(id.to_string())
        })
    }

    pub fn delete_view(&self, id: String) -> Result<()> {
        let id = parse_id(&id)?;
        self.with(|u| {
            u.vault.delete_view(id)?;
            Ok(())
        })
    }

    pub fn recent_hosts(&self) -> Result<Vec<String>> {
        self.with(|_| Ok(self.read_recent()))
    }

    fn read_recent(&self) -> Vec<String> {
        std::fs::read(&self.paths.recent)
            .ok()
            .and_then(|b| serde_json::from_slice(&b).ok())
            .unwrap_or_default()
    }

    /// Most recent first, at most 20, replaced atomically (temp file + rename).
    pub fn record_recent(&self, host_id: &str) -> Result<()> {
        let mut list = self.read_recent();
        list.retain(|x| x != host_id);
        list.insert(0, host_id.to_owned());
        list.truncate(RECENT_MAX);
        let body = serde_json::to_vec(&list).map_err(|e| AppError::new("Io", e.to_string()))?;
        let tmp = self.paths.recent.with_extension("json.tmp");
        if let Some(dir) = self.paths.recent.parent() {
            std::fs::create_dir_all(dir)?;
        }
        std::fs::write(&tmp, body)?;
        std::fs::rename(&tmp, &self.paths.recent)?;
        Ok(())
    }
}

#[tauri::command]
#[specta::specta]
pub async fn app_status(state: State<'_, AppState>) -> Result<AppStatus> {
    Ok(state.app_status())
}

/// Creates the device key store and the personal vault, then unlocks. Returns the recovery
/// key text exactly once.
#[tauri::command]
#[specta::specta]
pub async fn setup(
    state: State<'_, AppState>,
    passphrase: String,
    device_name: String,
) -> Result<RecoveryText> {
    state.setup(passphrase, device_name).await
}

#[tauri::command]
#[specta::specta]
pub async fn unlock(state: State<'_, AppState>, passphrase: String) -> Result<()> {
    state.unlock(passphrase).await
}

#[tauri::command]
#[specta::specta]
pub async fn lock(state: State<'_, AppState>) -> Result<()> {
    state.lock().await
}

#[tauri::command]
#[specta::specta]
pub async fn vault_load_errors(state: State<'_, AppState>) -> Result<Vec<LoadErrorDto>> {
    state.vault_load_errors()
}

/// `path` defaults to `~/.ssh/config`.
#[tauri::command]
#[specta::specta]
pub async fn import_ssh_config(
    state: State<'_, AppState>,
    path: Option<String>,
) -> Result<ImportReportDto> {
    state.import_ssh_config(path)
}

#[tauri::command]
#[specta::specta]
pub async fn list_views(state: State<'_, AppState>) -> Result<Vec<ViewForm>> {
    state.list_views()
}

#[tauri::command]
#[specta::specta]
pub async fn save_view(state: State<'_, AppState>, view: ViewForm) -> Result<String> {
    state.save_view(view)
}

#[tauri::command]
#[specta::specta]
pub async fn delete_view(state: State<'_, AppState>, id: String) -> Result<()> {
    state.delete_view(id)
}

/// Host ids, most recently connected first.
#[tauri::command]
#[specta::specta]
pub async fn recent_hosts(state: State<'_, AppState>) -> Result<Vec<String>> {
    state.recent_hosts()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::state::test_support::*;

    #[tokio::test]
    async fn setup_then_unlock_roundtrip() {
        let (_d, s) = state();
        assert_eq!(s.app_status(), AppStatus::Setup);
        let rec = s.setup("correct horse".into(), "dev".into()).await.unwrap();
        let text = serde_json::to_string(&rec).unwrap();
        assert!(
            text.starts_with("\"AGE-SECRET-KEY-1"),
            "recovery key shown once"
        );
        assert_eq!(s.app_status(), AppStatus::Unlocked);
        let e = s.setup("x".into(), "dev".into()).await.err().unwrap();
        assert_eq!(e.kind, "Conflict", "setup refuses an existing store");

        s.lock().await.unwrap();
        assert_eq!(s.app_status(), AppStatus::Locked);
        let e = s.unlock("wrong".into()).await.unwrap_err();
        assert_eq!(e.kind, "WrongPassphrase");
        s.unlock("correct horse".into()).await.unwrap();
        assert_eq!(s.app_status(), AppStatus::Unlocked);
        assert!(s.list_views().unwrap().is_empty());
    }

    #[tokio::test]
    async fn unlock_reports_damaged_key_file() {
        let (d, s) = unlocked().await;
        s.lock().await.unwrap();
        std::fs::write(d.path().join("device").join("device.age"), b"junk").unwrap();
        assert_eq!(
            s.unlock("correct horse".into()).await.unwrap_err().kind,
            "KeyFileDamaged"
        );
    }

    #[tokio::test]
    async fn recent_keeps_twenty_most_recent_first() {
        let (_d, s) = unlocked().await;
        for i in 0..25 {
            s.record_recent(&format!("h{i}")).unwrap();
        }
        s.record_recent("h3").unwrap();
        let r = s.recent_hosts().unwrap();
        assert_eq!(r.len(), 20);
        assert_eq!(r[0], "h3");
        assert_eq!(r[1], "h24");
    }

    #[tokio::test]
    async fn views_roundtrip() {
        let (_d, s) = unlocked().await;
        let id = s
            .save_view(ViewForm {
                id: None,
                label: "Prod".into(),
                query: "tag:prod".into(),
            })
            .unwrap();
        assert_eq!(s.list_views().unwrap()[0].id.as_deref(), Some(id.as_str()));
        s.delete_view(id).unwrap();
        assert!(s.list_views().unwrap().is_empty());
    }
}
