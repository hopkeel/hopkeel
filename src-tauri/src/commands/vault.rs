//! Setup, unlock/lock, views, recent hosts, ssh_config import, load errors.
use std::path::PathBuf;
use std::sync::Arc;

use hopkeel_core::change::Signer;
use hopkeel_core::crypto::{KeyStore, RecoveryKey, UnlockCode};
use hopkeel_core::import::ssh_config::{self, ImportReport};
use hopkeel_core::model::{EntityId, View};
use hopkeel_core::ssh::known_hosts::fingerprint;
use hopkeel_core::ssh::ConnectionPool;
use hopkeel_core::vault::Vault;
use hopkeel_core::CoreError;
use secrecy::{ExposeSecret, SecretString};
use serde::{Deserialize, Serialize};
use specta::Type;
use tauri::State;
use zeroize::Zeroizing;

use crate::error::{AppError, Result};
use crate::state::{blocking, guard, parse_id, AppState};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Type)]
pub enum AppStatus {
    Setup,
    Locked,
    /// Passphrase accepted; two-step unlock waits for a one-time code. Vault commands answer `Locked`.
    NeedsCode,
    Unlocked,
}

/// What a successful recovery changed beyond the passphrase.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Type)]
pub struct Recovered {
    /// Two-step unlock was on and recovery turned it off (its key was sealed to the old device key).
    pub two_step_turned_off: bool,
    /// The old two-step file could not be removed; the next unlock reports it as damaged until it is.
    pub two_step_cleanup_failed: bool,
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
    /// The vault a new view goes in; required without `id`, ignored with it.
    pub vault_id: Option<String>,
    pub label: String,
    pub query: String,
}

/// The one (personal) vault in M1: the UI needs its id for key commands and its name for `vault:` queries.
#[derive(Debug, Clone, Serialize, Type)]
pub struct VaultInfo {
    pub id: String,
    pub name: String,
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

/// A host key saved in the vault, for the Keychain's Known hosts list.
#[derive(Debug, Clone, Serialize, Type)]
pub struct KnownHostSummary {
    pub id: String,
    pub host: String,
    pub port: u16,
    pub key_type: String,
    pub fingerprint: String,
}

const RECENT_MAX: usize = 20;
/// Same rule as the setup screen.
const MIN_PASSPHRASE: usize = 12;

pub(crate) fn check_new_passphrase(p: &SecretString) -> Result<()> {
    if p.expose_secret().chars().count() < MIN_PASSPHRASE {
        return Err(AppError::invalid(format!(
            "the passphrase needs at least {MIN_PASSPHRASE} characters"
        )));
    }
    Ok(())
}

fn open_or_create(
    root: &std::path::Path,
    signer: Option<Arc<dyn Signer + Send + Sync>>,
) -> Result<Vault> {
    if root.join(".hopkeel").join("vault.toml").exists() {
        Ok(Vault::open(root, signer)?)
    } else {
        Ok(Vault::create(root, "personal", signer)?)
    }
}

/// Opens the personal vault signing with `keys`, anchoring it the first time (M3-R5).
fn open_signed(root: &std::path::Path, keys: &Arc<KeyStore>) -> Result<Vault> {
    let mut vault = open_or_create(root, Some(keys.clone()))?;
    // Never fails the open: a failure shows in the vault's load errors and is retried next unlock.
    if let Some(e) = vault.anchor_or_report(&keys.recovery_recipient()) {
        log_anchor_failure(&e);
    }
    Ok(vault)
}

/// One stderr line per failed anchor, the error kind only (ruling P93, RS-14).
#[expect(
    clippy::print_stderr,
    reason = "no logging crate (ruling P93); the owner's diagnostics read stderr"
)]
fn log_anchor_failure(e: &CoreError) {
    eprintln!("hopkeel: vault anchor failed: {}", e.kind());
}

impl AppState {
    pub fn app_status(&self) -> AppStatus {
        if guard(&self.inner).is_some() {
            AppStatus::Unlocked
        } else if guard(&self.needs_code).is_some() {
            AppStatus::NeedsCode
        } else if self.paths.keys.join("device.age").exists() {
            AppStatus::Locked
        } else {
            AppStatus::Setup
        }
    }

    pub fn setup(&self, passphrase: String, device_name: String) -> Result<RecoveryText> {
        let passphrase = SecretString::from(passphrase);
        let _writer = guard(&self.key_file_lock);
        if self.app_status() != AppStatus::Setup {
            return Err(AppError::new("Conflict", "Hopkeel is already set up"));
        }
        check_new_passphrase(&passphrase)?;
        if device_name.trim().is_empty() {
            return Err(AppError::invalid("device name is required"));
        }
        // Vault first: if it fails, no key store exists whose recovery key was never shown.
        open_or_create(&self.paths.vault, None)?;
        #[cfg(test)]
        let created =
            KeyStore::create_with_work_factor(&self.paths.keys, &passphrase, &device_name, 1);
        #[cfg(not(test))]
        let created = KeyStore::create(&self.paths.keys, &passphrase, &device_name);
        let (keys, recovery) = created?;
        let keys = Arc::new(keys);
        let vault = open_signed(&self.paths.vault, &keys)?;
        *guard(&self.inner) = Some(self.open_all(keys, vault));
        guard(&self.prompts).open = true;
        let text = recovery.display();
        Ok(RecoveryText(Zeroizing::new(
            text.expose_secret().to_owned(),
        )))
    }

    /// `Unlocked`, or `NeedsCode` when two-step is on: the key store is then held in memory only and the vault stays
    /// closed until `submit_unlock_code`. A damaged two-step file fails the unlock (`UnlockCodeDamaged`). Only while
    /// `Locked` or `NeedsCode`; in `NeedsCode` a correct passphrase (a double submit) leaves the code wait, and its
    /// failure count, as it is.
    pub fn unlock(&self, passphrase: String) -> Result<AppStatus> {
        let passphrase = SecretString::from(passphrase);
        let _writer = guard(&self.key_file_lock);
        let status = self.app_status();
        if !matches!(status, AppStatus::Locked | AppStatus::NeedsCode) {
            return Err(AppError::new("Conflict", "Hopkeel is not locked"));
        }
        let keys = KeyStore::unlock(&self.paths.keys, &passphrase)?;
        if status == AppStatus::NeedsCode {
            return Ok(AppStatus::NeedsCode);
        }
        if UnlockCode::is_on(&self.paths.keys)? {
            let code = UnlockCode::load(&self.paths.keys, &keys)?;
            *guard(&self.needs_code) = Some(crate::state::NeedsCode {
                keys,
                code,
                failures: 0,
            });
            return Ok(AppStatus::NeedsCode);
        }
        self.open_unlocked(keys)?;
        Ok(AppStatus::Unlocked)
    }

    /// Opens the vault with `keys` and becomes `Unlocked`.
    pub(crate) fn open_unlocked(&self, keys: KeyStore) -> Result<()> {
        self.reopen(Arc::new(keys))
    }

    /// `open_unlocked` with a key store already shared (pairing swaps the personal vault).
    pub(crate) fn reopen(&self, keys: Arc<KeyStore>) -> Result<()> {
        let vault = open_signed(&self.paths.vault, &keys)?;
        *guard(&self.inner) = Some(self.open_all(keys, vault));
        guard(&self.prompts).open = true;
        Ok(())
    }

    /// Forgotten passphrase: replaces the device key using the recovery key, protects it with
    /// `new_passphrase`, re-seals every secret to the new device key (one commit), and unlocks.
    /// Everything that can fail is checked before the device key is replaced. Works without a
    /// one-time code (from `Locked` or `NeedsCode`) and turns two-step unlock off: right after the
    /// device key is replaced, and before re-sealing, `unlock-totp.age` (sealed to the old key) is
    /// removed and any key store waiting for a code is dropped. So if re-sealing then fails, the
    /// app is `Locked`, the new passphrase unlocks without a code, and running recover again
    /// repairs the vault.
    pub fn recover(
        &self,
        recovery_key: String,
        new_passphrase: String,
        device_name: String,
    ) -> Result<Recovered> {
        let recovery_key = SecretString::from(recovery_key);
        let passphrase = SecretString::from(new_passphrase);
        let _writer = guard(&self.key_file_lock);
        if !matches!(self.app_status(), AppStatus::Locked | AppStatus::NeedsCode) {
            return Err(AppError::new(
                "Conflict",
                "recovery is only available while locked",
            ));
        }
        check_new_passphrase(&passphrase)?;
        let rk = RecoveryKey::from_secret(&recovery_key)
            .map_err(|_| AppError::from(CoreError::WrongRecoveryKey))?;
        if open_or_create(&self.paths.vault, None)?.read_only() {
            return Err(CoreError::ReadOnlyVault.into());
        }
        let name = Some(device_name.trim()).filter(|n| !n.is_empty());
        let two_step_was_on = UnlockCode::is_on(&self.paths.keys)?;
        #[cfg(test)]
        let keys = KeyStore::recover_with_work_factor(
            &self.paths.keys,
            recovery_key,
            &passphrase,
            name,
            1,
        );
        #[cfg(not(test))]
        let keys = KeyStore::recover(&self.paths.keys, recovery_key, &passphrase, name);
        let keys = Arc::new(keys?);
        // The two-step file was sealed to the old device key, so recovery turns two-step off, before anything else can
        // fail. The new key is already committed: a failed removal is reported, not an error (the leftover fails
        // closed as damaged at unlock). A key store waiting for a code holds the old device key: drop it too.
        let two_step_cleanup_failed =
            two_step_was_on && UnlockCode::remove(&self.paths.keys).is_err();
        guard(&self.needs_code).take();
        *guard(&self.code_limit) = crate::state::CodeLimit::default();
        #[cfg(test)]
        if self
            .hooks
            .fail_reseal
            .load(std::sync::atomic::Ordering::SeqCst)
        {
            return Err(AppError::new("Io", "re-seal failed (test hook)"));
        }
        // Anchored (if new) before the reseal, so the reseal is a signed change after it.
        let mut vault = open_signed(&self.paths.vault, &keys)?;
        vault.reseal_all(
            rk.identity(),
            &[keys.device_recipient(), keys.recovery_recipient()],
        )?;
        *guard(&self.inner) = Some(self.open_all(keys, vault));
        guard(&self.prompts).open = true;
        Ok(Recovered {
            two_step_turned_off: two_step_was_on,
            two_step_cleanup_failed,
        })
    }

    /// Re-seals the device key under `new` after proving `current`. Only while unlocked; the vault stays unlocked
    /// and sessions stay open (the in-memory key store is unchanged). Like unlock, wrong attempts are not rate-limited.
    pub fn change_passphrase(&self, current: String, new: String) -> Result<()> {
        let (current, new) = (SecretString::from(current), SecretString::from(new));
        let _writer = guard(&self.key_file_lock);
        self.with(|_| Ok(()))?;
        check_new_passphrase(&new)?;
        if current.expose_secret() == new.expose_secret() {
            return Err(AppError::invalid(
                "the new passphrase must differ from the current one",
            ));
        }
        #[cfg(test)]
        let res = KeyStore::change_passphrase_with_work_factor(&self.paths.keys, &current, &new, 1);
        #[cfg(not(test))]
        let res = KeyStore::change_passphrase(&self.paths.keys, &current, &new);
        res.map_err(|e| match e {
            CoreError::WrongPassphrase => {
                AppError::new("WrongPassphrase", "Current passphrase is incorrect")
            }
            e => e.into(),
        })
    }

    /// Whole days since the passphrase was set or last changed (the key file's mtime). Only while unlocked.
    pub fn passphrase_age_days(&self) -> Result<u32> {
        self.with(|_| Ok(()))?;
        let at = KeyStore::passphrase_set_at(&self.paths.keys)?;
        let secs = at.elapsed().map_or(0, |d| d.as_secs());
        Ok(u32::try_from(secs / 86_400).unwrap_or(u32::MAX))
    }

    /// Drops the key store and vault, and rejects pending prompts (dropping a prompt's sender answers it Reject/None).
    /// Returns the sessions to end. Blocking: it waits for a code submit that holds `needs_code`.
    fn lock_now(
        &self,
    ) -> (
        Vec<crate::state::Session>,
        crate::commands::tunnels::Taken,
        crate::transfers::Taken,
    ) {
        // `needs_code` before `inner`: a code submit holds `needs_code` until it has set `inner`, so this either stops
        // it or waits for it and then locks what it unlocked.
        guard(&self.needs_code).take();
        #[cfg(test)]
        self.hooks
            .lock_steps
            .fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        guard(&self.inner).take();
        guard(&self.two_step_setup).take();
        for (_, setup) in guard(&self.setups).drain() {
            crate::commands::vaults::discard(&self.paths.teams, setup);
        }
        guard(&self.helper_creds).clear();
        self.reencrypts.clear();
        self.joins.clear();
        self.pairings.clear(&self.paths.teams);
        // Before the closes below, so a stalled close cannot delay rejecting a connect.
        *guard(&self.pool) = Arc::new(ConnectionPool::new());
        {
            let mut p = guard(&self.prompts);
            p.open = false;
            p.generation += 1;
            p.waiting.clear();
            p.codes.clear();
        }
        let runs = self.tunnels.take_all();
        // After `inner`: a session or transfer added under its map lock checks `inner` first.
        self.drop_sftp_sessions();
        let transfers = self.transfers.take_all();
        // Dropping a run's stop sender cancels its hosts; after `inner`, as `run_on_hosts` checks it.
        guard(&self.runs).clear();
        (
            guard(&self.sessions).drain().map(|(_, s)| s).collect(),
            runs,
            transfers,
        )
    }

    /// Locks (see `lock_now`, run on the blocking pool so a wait never stalls a runtime worker), then stops every
    /// tunnel run and closes every session.
    pub async fn lock_app(self: &Arc<Self>) -> Result<()> {
        let (sessions, runs, transfers) = blocking(self, |s| Ok(s.lock_now())).await?;
        runs.finish().await;
        transfers.finish().await;
        for s in sessions {
            s.end().await;
        }
        Ok(())
    }

    /// `lock_app` inline, for tests that hold a bare `AppState`.
    #[cfg(test)]
    pub async fn lock(&self) -> Result<()> {
        let (sessions, runs, transfers) = self.lock_now();
        runs.finish().await;
        transfers.finish().await;
        for s in sessions {
            s.end().await;
        }
        Ok(())
    }

    pub fn vault_info(&self) -> Result<VaultInfo> {
        self.with(|u| {
            Ok(VaultInfo {
                id: u.vaults.personal().id().to_string(),
                name: u.vaults.personal().name().to_owned(),
            })
        })
    }

    pub fn vault_load_errors(&self) -> Result<Vec<LoadErrorDto>> {
        self.with(|u| {
            Ok(u.vaults
                .iter()
                .flat_map(|o| o.vault.load_errors())
                .map(|e| LoadErrorDto {
                    path: e.path.display().to_string(),
                    reason: e.reason.clone(),
                })
                .collect())
        })
    }

    pub fn import_ssh_config(
        &self,
        vault_id: String,
        path: Option<String>,
    ) -> Result<ImportReportDto> {
        let vid = parse_id(&vault_id)?;
        let path = path.map_or_else(|| self.paths.ssh_dir.join("config"), PathBuf::from);
        self.with(|u| {
            let v = u.vaults.vault_mut(vid)?;
            Ok(ssh_config::import_ssh_config(&path, v, &u.keys)?.into())
        })
    }

    pub fn list_known_hosts(&self) -> Result<Vec<KnownHostSummary>> {
        self.with(|u| {
            Ok(u.vaults
                .personal()
                .known_hosts()
                .map(|e| KnownHostSummary {
                    id: e.id.to_string(),
                    host: e.host.clone(),
                    port: e.port,
                    key_type: e.key_type.clone(),
                    fingerprint: ssh_key::PublicKey::from_openssh(&e.public_key)
                        .map_or_else(|_| "<unparseable key>".into(), |k| fingerprint(&k)),
                })
                .collect())
        })
    }

    /// Forgets a saved host key (one commit). The pool is replaced, as on lock, so no
    /// connection verified against the old pin is reused for a new tab.
    pub fn delete_known_host(&self, id: String) -> Result<()> {
        let id = parse_id(&id)?;
        self.with(|u| {
            // Pins live in the personal vault.
            u.vaults.personal_mut().delete_known_host(id)?;
            Ok(())
        })?;
        *guard(&self.pool) = Arc::new(ConnectionPool::new());
        Ok(())
    }

    pub fn list_views(&self) -> Result<Vec<ViewForm>> {
        self.with(|u| {
            Ok(u.vaults
                .iter()
                .flat_map(|o| o.vault.views().map(move |v| (o.vault.id(), v)))
                .map(|(vid, v)| ViewForm {
                    id: Some(v.id.to_string()),
                    vault_id: Some(vid.to_string()),
                    label: v.label.clone(),
                    query: v.query.clone(),
                })
                .collect())
        })
    }

    pub fn save_view(&self, view: ViewForm) -> Result<String> {
        let id = view.id.as_deref().map(parse_id).transpose()?;
        self.with(|u| {
            let (vid, id) = match id {
                Some(id) => (
                    u.vaults
                        .find_view(id)?
                        .map(|(v, _)| v)
                        .ok_or_else(|| AppError::not_found("view"))?,
                    id,
                ),
                None => (
                    crate::commands::hosts::create_vault(view.vault_id.as_deref())?,
                    EntityId::new(),
                ),
            };
            u.vaults.vault_mut(vid)?.put_view(View {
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
            u.vaults.of_mut(id)?.delete_view(id)?;
            Ok(())
        })
    }

    pub fn recent_hosts(&self) -> Result<Vec<String>> {
        self.with(|_| Ok(self.read_recent()))
    }

    pub(crate) fn read_recent(&self) -> Vec<String> {
        std::fs::read(&self.paths.recent)
            .ok()
            .and_then(|b| serde_json::from_slice(&b).ok())
            .unwrap_or_default()
    }

    /// Most recent first, at most 20. Read-modify-write under `recent_lock`; replaced
    /// atomically through a unique, fsynced temp file.
    pub fn record_recent(&self, host_id: &str) -> Result<()> {
        use std::io::Write;
        let _one_writer = guard(&self.recent_lock);
        let mut list = self.read_recent();
        list.retain(|x| x != host_id);
        list.insert(0, host_id.to_owned());
        list.truncate(RECENT_MAX);
        let body = serde_json::to_vec(&list).map_err(|e| AppError::new("Io", e.to_string()))?;
        let dir = self
            .paths
            .recent
            .parent()
            .unwrap_or(std::path::Path::new("."));
        std::fs::create_dir_all(dir)?;
        let tmp = dir.join(format!(".recent.json.{}.tmp", EntityId::new()));
        let res = (|| -> std::io::Result<()> {
            let mut f = std::fs::OpenOptions::new()
                .write(true)
                .create_new(true)
                .open(&tmp)?;
            f.write_all(&body)?;
            f.sync_all()?;
            std::fs::rename(&tmp, &self.paths.recent)
        })();
        if res.is_err() {
            let _ = std::fs::remove_file(&tmp);
        }
        Ok(res?)
    }
}

#[tauri::command]
#[specta::specta]
pub async fn app_status(state: State<'_, Arc<AppState>>) -> Result<AppStatus> {
    Ok(state.app_status())
}

/// Creates the device key store and the personal vault, then unlocks. Returns the recovery
/// key text exactly once.
#[tauri::command]
#[specta::specta]
pub async fn setup(
    state: State<'_, Arc<AppState>>,
    passphrase: String,
    device_name: String,
) -> Result<RecoveryText> {
    blocking(state.inner(), move |s| s.setup(passphrase, device_name)).await
}

#[tauri::command]
#[specta::specta]
pub async fn unlock(state: State<'_, Arc<AppState>>, passphrase: String) -> Result<AppStatus> {
    blocking(state.inner(), move |s| s.unlock(passphrase)).await
}

/// Resets a forgotten passphrase with the recovery key, then unlocks. Turns two-step unlock off.
#[tauri::command]
#[specta::specta]
pub async fn recover(
    state: State<'_, Arc<AppState>>,
    recovery_key: String,
    new_passphrase: String,
    device_name: String,
) -> Result<Recovered> {
    blocking(state.inner(), move |s| {
        s.recover(recovery_key, new_passphrase, device_name)
    })
    .await
}

/// Changes the vault passphrase (re-seals this device's key). Does not lock or close sessions.
#[tauri::command]
#[specta::specta]
pub async fn change_passphrase(
    state: State<'_, Arc<AppState>>,
    current_passphrase: String,
    new_passphrase: String,
) -> Result<()> {
    blocking(state.inner(), move |s| {
        s.change_passphrase(current_passphrase, new_passphrase)
    })
    .await
}

/// Whole days since the vault passphrase was set or last changed.
#[tauri::command]
#[specta::specta]
pub async fn passphrase_age_days(state: State<'_, Arc<AppState>>) -> Result<u32> {
    blocking(state.inner(), move |s| s.passphrase_age_days()).await
}

#[tauri::command]
#[specta::specta]
pub async fn lock(state: State<'_, Arc<AppState>>) -> Result<()> {
    state.inner().lock_app().await
}

#[tauri::command]
#[specta::specta]
pub async fn vault_info(state: State<'_, Arc<AppState>>) -> Result<VaultInfo> {
    blocking(state.inner(), move |s| s.vault_info()).await
}

#[tauri::command]
#[specta::specta]
pub async fn vault_load_errors(state: State<'_, Arc<AppState>>) -> Result<Vec<LoadErrorDto>> {
    blocking(state.inner(), move |s| s.vault_load_errors()).await
}

/// `path` defaults to `~/.ssh/config`.
#[tauri::command]
#[specta::specta]
pub async fn import_ssh_config(
    state: State<'_, Arc<AppState>>,
    vault_id: String,
    path: Option<String>,
) -> Result<ImportReportDto> {
    blocking(state.inner(), move |s| s.import_ssh_config(vault_id, path)).await
}

#[tauri::command]
#[specta::specta]
pub async fn list_views(state: State<'_, Arc<AppState>>) -> Result<Vec<ViewForm>> {
    blocking(state.inner(), move |s| s.list_views()).await
}

#[tauri::command]
#[specta::specta]
pub async fn save_view(state: State<'_, Arc<AppState>>, view: ViewForm) -> Result<String> {
    blocking(state.inner(), move |s| s.save_view(view)).await
}

#[tauri::command]
#[specta::specta]
pub async fn delete_view(state: State<'_, Arc<AppState>>, id: String) -> Result<()> {
    blocking(state.inner(), move |s| s.delete_view(id)).await
}

#[tauri::command]
#[specta::specta]
pub async fn list_known_hosts(state: State<'_, Arc<AppState>>) -> Result<Vec<KnownHostSummary>> {
    blocking(state.inner(), move |s| s.list_known_hosts()).await
}

#[tauri::command]
#[specta::specta]
pub async fn delete_known_host(state: State<'_, Arc<AppState>>, id: String) -> Result<()> {
    blocking(state.inner(), move |s| s.delete_known_host(id)).await
}

/// Host ids, most recently connected first.
#[tauri::command]
#[specta::specta]
pub async fn recent_hosts(state: State<'_, Arc<AppState>>) -> Result<Vec<String>> {
    blocking(state.inner(), move |s| s.recent_hosts()).await
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::state::test_support::*;
    use hopkeel_core::store::{GitStore, VaultStore};

    #[tokio::test]
    async fn setup_then_unlock_roundtrip() {
        let (_d, s) = state();
        assert_eq!(s.app_status(), AppStatus::Setup);
        let rec = s
            .setup("correct horse battery".into(), "dev".into())
            .unwrap();
        let text = serde_json::to_string(&rec).unwrap();
        assert!(
            text.starts_with("\"AGE-SECRET-KEY-1"),
            "recovery key shown once"
        );
        assert_eq!(s.app_status(), AppStatus::Unlocked);
        let e = s.setup("x".into(), "dev".into()).err().unwrap();
        assert_eq!(e.kind, "Conflict", "setup refuses an existing store");

        s.lock().await.unwrap();
        assert_eq!(s.app_status(), AppStatus::Locked);
        let e = s.unlock("wrong".into()).unwrap_err();
        assert_eq!(e.kind, "WrongPassphrase");
        s.unlock("correct horse battery".into()).unwrap();
        assert_eq!(s.app_status(), AppStatus::Unlocked);
        assert!(s.list_views().unwrap().is_empty());
    }

    #[tokio::test]
    async fn vault_info_names_the_personal_vault() {
        let (_d, s) = unlocked().await;
        let v = s.vault_info().unwrap();
        assert_eq!(v.name, "personal");
        assert!(!v.id.is_empty());
    }

    #[tokio::test]
    async fn setup_rejects_short_passphrase() {
        let (_d, s) = state();
        let e = s.setup("elevenchars".into(), "dev".into()).err().unwrap();
        assert_eq!(e.kind, "InvalidInput");
        assert_eq!(s.app_status(), AppStatus::Setup);
    }

    #[test]
    fn recent_survives_concurrent_writers() {
        let (_d, s) = state();
        let s = std::sync::Arc::new(s);
        let threads: Vec<_> = (0..8)
            .map(|i| {
                let s = s.clone();
                std::thread::spawn(move || {
                    for j in 0..10 {
                        s.record_recent(&format!("t{i}-{j}")).unwrap();
                    }
                })
            })
            .collect();
        threads.into_iter().for_each(|t| t.join().unwrap());
        assert_eq!(s.read_recent().len(), 20, "no lost or torn writes");
    }

    #[tokio::test]
    async fn unlock_reports_damaged_key_file() {
        let (d, s) = unlocked().await;
        s.lock().await.unwrap();
        std::fs::write(d.path().join("device").join("device.age"), b"junk").unwrap();
        assert_eq!(
            s.unlock("correct horse battery".into()).unwrap_err().kind,
            "KeyFileDamaged"
        );
    }

    /// I4: an unreadable user known_hosts must not break setup or unlock; connect fails.
    #[cfg(unix)]
    #[tokio::test]
    async fn unreadable_user_known_hosts_fails_connect_not_setup() {
        use std::os::unix::fs::PermissionsExt;
        let (_d, s) = state();
        let s = Arc::new(s);
        let p = s.paths.known_hosts.clone().unwrap();
        std::fs::write(&p, "").unwrap();
        std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o0)).unwrap();
        if std::fs::read(&p).is_ok() {
            return; // running as root
        }
        s.setup("correct horse battery".into(), "dev".into())
            .unwrap();
        s.lock().await.unwrap();
        s.unlock("correct horse battery".into()).unwrap();
        let rec = Arc::new(Recorder(std::sync::Mutex::new(vec![])));
        let e = s
            .connect(
                rec,
                None,
                Some("test@127.0.0.1:1".into()),
                80,
                24,
                true,
                Arc::new(|_| {}),
                Arc::new(|_| {}),
            )
            .await
            .unwrap_err();
        assert_eq!(e.kind, "Io");
        assert!(e.message.contains("known_hosts"), "{}", e.message);
    }

    /// I3: known hosts can be listed and deleted (one commit), and deletion evicts the pool.
    #[tokio::test]
    async fn known_hosts_list_and_delete() {
        let (d, s) = unlocked().await;
        let key =
            "ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAIC8RUSxlzcvuUYzbvjLo/ZYp6kBW4u8nCfE9t4x9LBZD";
        s.persist_host_keys(vec![hopkeel_core::model::KnownHostEntry {
            id: EntityId::new(),
            slug: "h-example-2222".into(),
            host: "h.example".into(),
            port: 2222,
            key_type: "ssh-ed25519".into(),
            public_key: key.into(),
        }])
        .unwrap();
        let list = s.list_known_hosts().unwrap();
        assert_eq!(list.len(), 1);
        let k = &list[0];
        assert_eq!((k.host.as_str(), k.port), ("h.example", 2222));
        assert_eq!(k.key_type, "ssh-ed25519");
        assert_eq!(
            k.fingerprint,
            "SHA256:SGFkfTzv+/KJTTuk9guMNdtdpCTlxwHwdF4ZE9AVGvU"
        );

        let pool = guard(&s.pool).clone();
        s.delete_known_host(k.id.clone()).unwrap();
        assert!(s.list_known_hosts().unwrap().is_empty());
        assert!(!Arc::ptr_eq(&pool, &guard(&s.pool)), "pool replaced");
        let repo = GitStore::open(&d.path().join("vaults").join("personal")).unwrap();
        let head = repo.message(&repo.head().unwrap().unwrap()).unwrap();
        // The summary line, then the signed manifest (the app opens the vault with its signer).
        assert_eq!(
            head.lines().next(),
            Some("known_host: delete h-example-2222")
        );
        assert!(matches!(hopkeel_core::change::extract(&head), Some(Ok(_))));
        assert_eq!(
            s.delete_known_host(k.id.clone()).unwrap_err().kind,
            "NotFound"
        );
    }

    /// I5: the recovery key resets the passphrase and keeps every secret readable.
    #[tokio::test]
    async fn recover_resets_passphrase_and_keeps_secrets() {
        let (_d, s) = state();
        let rec = s
            .setup("correct horse battery".into(), "dev".into())
            .unwrap();
        let rk = rec.0.to_string();
        let sid = s
            .with(|u| {
                let to = [u.keys.device_recipient(), u.keys.recovery_recipient()];
                Ok(u.vaults
                    .personal_mut()
                    .put_secret("s3cret".to_owned().into(), &to)?
                    .0)
            })
            .unwrap();
        let e = s
            .recover(rk.clone(), "new passphrase!".into(), "laptop".into())
            .unwrap_err();
        assert_eq!(e.kind, "Conflict", "only while locked");
        s.lock().await.unwrap();

        let other = state()
            .1
            .setup("another passphrase".into(), "o".into())
            .unwrap();
        for bad in ["garbage".to_string(), other.0.to_string()] {
            let e = s
                .recover(bad, "new passphrase!".into(), "laptop".into())
                .unwrap_err();
            assert_eq!(e.kind, "WrongRecoveryKey");
        }
        let e = s
            .recover(rk.clone(), "short".into(), "laptop".into())
            .unwrap_err();
        assert_eq!(e.kind, "InvalidInput");
        assert_eq!(s.app_status(), AppStatus::Locked);
        s.unlock("correct horse battery".into()).unwrap();
        s.lock().await.unwrap();

        s.recover(rk, "new passphrase!".into(), "laptop".into())
            .unwrap();
        assert_eq!(s.app_status(), AppStatus::Unlocked);
        let name = s.with(|u| Ok(u.keys.device_name().to_owned())).unwrap();
        assert_eq!(name, "laptop");
        s.lock().await.unwrap();
        assert_eq!(
            s.unlock("correct horse battery".into()).unwrap_err().kind,
            "WrongPassphrase"
        );
        s.unlock("new passphrase!".into()).unwrap();
        let got = s
            .with(|u| {
                Ok(u.vaults
                    .personal()
                    .get_secret(sid, &u.keys)?
                    .expose_secret()
                    .to_owned())
            })
            .unwrap();
        assert_eq!(got, "s3cret");
    }

    #[tokio::test]
    async fn change_passphrase_keeps_the_vault_unlocked() {
        let (_d, s) = state();
        s.setup("correct horse battery".into(), "dev".into())
            .unwrap();
        let sid = s
            .with(|u| {
                let to = [u.keys.device_recipient(), u.keys.recovery_recipient()];
                Ok(u.vaults
                    .personal_mut()
                    .put_secret("s3cret".to_owned().into(), &to)?
                    .0)
            })
            .unwrap();
        let new = "a brand new passphrase";
        let e = s
            .change_passphrase("wrong one".into(), new.into())
            .unwrap_err();
        assert_eq!(e.kind, "WrongPassphrase");
        assert_eq!(e.message, "Current passphrase is incorrect");
        for bad in ["short", "correct horse battery"] {
            let e = s
                .change_passphrase("correct horse battery".into(), bad.into())
                .unwrap_err();
            assert_eq!(e.kind, "InvalidInput", "{bad}");
        }
        s.change_passphrase("correct horse battery".into(), new.into())
            .unwrap();
        assert_eq!(s.app_status(), AppStatus::Unlocked, "not locked");
        assert_eq!(s.passphrase_age_days().unwrap(), 0);
        s.lock().await.unwrap();
        assert_eq!(
            s.unlock("correct horse battery".into()).unwrap_err().kind,
            "WrongPassphrase"
        );
        s.unlock(new.into()).unwrap();
        let got = s
            .with(|u| {
                Ok(u.vaults
                    .personal()
                    .get_secret(sid, &u.keys)?
                    .expose_secret()
                    .to_owned())
            })
            .unwrap();
        assert_eq!(got, "s3cret", "same device key");
        s.lock().await.unwrap();
        let e = s
            .change_passphrase(new.into(), "another long passphrase".into())
            .unwrap_err();
        assert_eq!(e.kind, "Locked");
        assert_eq!(s.passphrase_age_days().unwrap_err().kind, "Locked");
    }

    /// Two overlapping changes from the same current passphrase: the key-file lock serialises them, so the second
    /// proves the old passphrase against the new file and fails; exactly one new passphrase is in effect.
    #[tokio::test]
    async fn overlapping_changes_cannot_both_succeed() {
        let (_d, s) = unlocked().await;
        let s = Arc::new(s);
        let threads: Vec<_> = ["first new passphrase", "second new passphrase"]
            .into_iter()
            .map(|new| {
                let s = s.clone();
                std::thread::spawn(move || {
                    (
                        new,
                        s.change_passphrase("correct horse battery".into(), new.into()),
                    )
                })
            })
            .collect();
        let results: Vec<_> = threads.into_iter().map(|t| t.join().unwrap()).collect();
        let won: Vec<_> = results.iter().filter(|(_, r)| r.is_ok()).collect();
        assert_eq!(won.len(), 1, "exactly one change succeeds");
        let lost = results.iter().find(|(_, r)| r.is_err()).unwrap();
        assert_eq!(lost.1.as_ref().unwrap_err().kind, "WrongPassphrase");
        s.lock().await.unwrap();
        s.unlock(won[0].0.into()).unwrap();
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
                vault_id: pid(&s),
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
