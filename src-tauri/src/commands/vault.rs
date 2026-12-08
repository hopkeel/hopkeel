//! Setup, unlock/lock, views, recent hosts, ssh_config import, load errors.
use std::path::PathBuf;
use std::sync::Arc;

use hopkeel_core::change::Signer;
use hopkeel_core::crypto::{KeyStore, RecoveryKey, UnlockCode};
use hopkeel_core::import::ssh_config::{self, ImportReport};
use hopkeel_core::model::{EntityId, View};
use hopkeel_core::ssh::known_hosts::fingerprint;
use hopkeel_core::ssh::ConnectionPool;
use hopkeel_core::store::ChangeId;
use hopkeel_core::sync::SyncState;
use hopkeel_core::vault::Vault;
use hopkeel_core::verify::TrustState;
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
    /// The personal vault has a remote that could not be reached (or verified) first: changes the
    /// lost device pushed stay only on the remote, and replacing its history drops them.
    pub remote_not_reached: bool,
}

/// Why recovery takes a recovery key.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Accepted {
    /// `recovery.pub` names it.
    File,
    /// The person's personal vault (its local branch: trusted changes and this device's own)
    /// lists it: made on another device after this one last wrote `recovery.pub`.
    Listed,
    /// Neither: only if the fetched, verified personal remote head lists it.
    AtRemoteHead,
}

/// Recovery's refusal when the personal vault lists another of this person's devices.
const OTHER_DEVICES: &str = "Another of your devices is listed. If one still works, pair this computer from it instead; otherwise confirm none of them works.";

/// The recovery key text, shown once. Zeroized when dropped; tauri's serialized copy of
/// the IPC response is not (see the Task 11 report).
#[derive(Type)]
#[specta(transparent)]
pub struct RecoveryText(#[specta(type = String)] Zeroizing<String>);

impl RecoveryText {
    pub(crate) fn new(text: &str) -> Self {
        Self(Zeroizing::new(text.to_owned()))
    }
}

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

/// One stderr line per failed recovery-key adoption, the error kind only (ruling P93, RS-14).
#[expect(
    clippy::print_stderr,
    reason = "no logging crate (ruling P93); the owner's diagnostics read stderr"
)]
fn log_recovery_failure(e: &CoreError) {
    eprintln!("hopkeel: recovery key update failed: {}", e.kind());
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
        // Before anything opens the data: the day's backup (SS-R3).
        self.daily_backup();
        self.reopen(Arc::new(keys))
    }

    /// `open_unlocked` with a key store already shared (pairing swaps the personal vault).
    pub(crate) fn reopen(&self, keys: Arc<KeyStore>) -> Result<()> {
        let vault = open_signed(&self.paths.vault, &keys)?;
        self.adopt_recovery(&keys, &vault);
        *guard(&self.inner) = Some(self.open_all(keys, vault));
        guard(&self.prompts).open = true;
        // A move whose copy went out before the app stopped finishes now (owner R3).
        self.settle_moves();
        Ok(())
    }

    /// The person's recovery recipient as the personal vault lists it becomes the key store's: a
    /// new one made on another of their devices (regenerate_recovery) arrives with its change, and
    /// one this device made is kept if the key file write was cut short. The personal vault's
    /// branch only ever holds trusted changes and this device's own. Never fails the caller: a
    /// failure is logged (kind only) and retried next time.
    pub(crate) fn adopt_recovery(&self, keys: &KeyStore, personal: &Vault) {
        let Some(m) = personal
            .policy()
            .member(keys.person())
            .filter(|m| m.devices.iter().any(|d| d.id == keys.device()))
        else {
            return;
        };
        let res = keys.adopt_recovery(&self.paths.keys, &m.recovery);
        if let Err(e) = res {
            log_recovery_failure(&e);
        }
    }

    /// Before recovery replaces anything: Hopkeel is locked, the new passphrase is long enough,
    /// `recovery_key` is this person's, the personal vault is writable here, and — when the
    /// personal vault lists other devices of this person — `no_other_device` confirms none of
    /// them still works (else: pair this computer from that device). Returns the personal vault's
    /// id and its registry remote, if it has one.
    fn recover_check(
        &self,
        recovery_key: &SecretString,
        passphrase: &SecretString,
        no_other_device: bool,
    ) -> Result<(
        EntityId,
        Option<crate::registry::Entry>,
        RecoveryKey,
        Accepted,
    )> {
        if !matches!(self.app_status(), AppStatus::Locked | AppStatus::NeedsCode) {
            return Err(AppError::new(
                "Conflict",
                "recovery is only available while locked",
            ));
        }
        check_new_passphrase(passphrase)?;
        let rk = RecoveryKey::from_secret(recovery_key)
            .map_err(|_| AppError::from(CoreError::WrongRecoveryKey))?;
        let vault = open_or_create(&self.paths.vault, None)?;
        let pid = vault.id();
        let entry = crate::registry::Registry::load(&self.paths.registry)?
            .get(pid)
            .cloned();
        // The key `recovery.pub` names, or the one the person's personal vault lists (made on
        // another device, Task 15r ruling); with a remote, the fetched trusted head decides.
        let (_, person) = KeyStore::stored_ids(&self.paths.keys)?;
        let accepted = if KeyStore::is_recovery_key(&self.paths.keys, &rk)? {
            Accepted::File
        } else if vault
            .policy()
            .member(person)
            .is_some_and(|m| m.recovery == rk.recipient().to_string())
        {
            Accepted::Listed
        } else if entry.is_some() {
            Accepted::AtRemoteHead
        } else {
            return Err(CoreError::WrongRecoveryKey.into());
        };
        if vault.read_only() {
            return Err(CoreError::ReadOnlyVault.into());
        }
        if !no_other_device && !self.other_devices(&vault)?.is_empty() {
            return Err(AppError::new("OtherDevices", OTHER_DEVICES));
        }
        Ok((pid, entry, rk, accepted))
    }

    /// The trusted head the fetched personal remote tip verifies to under this vault's trust
    /// (nothing changed), and the store it is read from.
    fn fetched_head(
        &self,
        pid: EntityId,
        fetched: Option<&hopkeel_core::Result<Option<ChangeId>>>,
    ) -> Option<(Box<dyn hopkeel_core::store::VaultStore>, ChangeId)> {
        let Some(Ok(Some(tip))) = fetched else {
            return None;
        };
        let store = hopkeel_core::store::open(&self.paths.vault).ok()?;
        let mut trust = TrustState::load(&self.paths.trust, pid).ok()?;
        let a = hopkeel_core::verify::advance(&*store, &mut trust, tip).ok()?;
        if a.rewritten {
            return None;
        }
        a.new_head.map(|t| (store, t))
    }

    /// This person's devices the personal vault lists, other than this computer's (whose key
    /// recovery replaces), read without unlocking.
    fn other_devices(&self, vault: &Vault) -> Result<Vec<hopkeel_core::policy::Device>> {
        let (me, person) = KeyStore::stored_ids(&self.paths.keys)?;
        Ok(vault
            .policy()
            .member(person)
            .map(|m| m.devices.iter().filter(|d| d.id != me).cloned().collect())
            .unwrap_or_default())
    }

    /// The recovery screen's question (M3Recovery): this person's other devices, as the personal
    /// vault lists them. Only while locked.
    pub fn recovery_devices(&self) -> Result<Vec<crate::commands::devices::DeviceDto>> {
        if !matches!(self.app_status(), AppStatus::Locked | AppStatus::NeedsCode) {
            return Err(AppError::new("Conflict", "only while locked"));
        }
        let vault = open_or_create(&self.paths.vault, None)?;
        Ok(self
            .other_devices(&vault)?
            .iter()
            .map(|d| crate::commands::devices::DeviceDto {
                id: d.id.to_string(),
                name: d.name.clone(),
                fingerprint: ssh_key::PublicKey::from_openssh(&d.ssh)
                    .map(|k| fingerprint(&k))
                    .unwrap_or_default(),
                this: false,
                added: u32::try_from(d.added.max(0)).unwrap_or(u32::MAX),
                // Locked: no team vault is open to compare with.
                missing: vec![],
            })
            .collect())
    }

    /// Forgotten passphrase or a lost device (Task 15 ruling): replaces this device's key using
    /// the recovery key, protects it with `new_passphrase`, and re-enrols the personal vault.
    /// When the personal vault has a remote, its trusted head is fetched first (sign-in with the
    /// token the recovery key opens; anything that fails only sets `remote_not_reached`), so the
    /// lost device's pushed changes are kept. Then the personal vault starts a new history: one
    /// genesis anchor listing only this device, every secret re-sealed to it and the recovery key
    /// (the old history stays here under `refs/hopkeel/pre-recovery/`), and this device's trust is
    /// reset to it. The remote is replaced only after the user confirms "Push my version"
    /// (`replace_remote` on the vault's summary). Team vaults are never re-created: they stay
    /// read-only until an admin re-adds this device. See `recover_with` for the rest.
    pub async fn recover_flow(
        self: &Arc<Self>,
        emitter: Arc<dyn crate::state::Emitter>,
        recovery_key: String,
        new_passphrase: String,
        device_name: String,
        no_other_device: bool,
    ) -> Result<Recovered> {
        let recovery_key = SecretString::from(recovery_key);
        let passphrase = SecretString::from(new_passphrase);
        let (rk2, pass2) = (recovery_key.clone(), passphrase.clone());
        let (pid, entry, rk, accepted) = blocking(self, move |s| {
            s.recover_check(&rk2, &pass2, no_other_device)
        })
        .await?;
        let _held = self
            .sync
            .begin(pid)
            .ok_or_else(|| AppError::new("Busy", "the personal vault is syncing: try again"))?;
        let fetched = match entry {
            Some(e) => Some(self.recovery_fetch(emitter, e, rk, accepted).await),
            None => None,
        };
        blocking(self, move |s| {
            s.recover_with(
                recovery_key,
                passphrase,
                device_name,
                no_other_device,
                fetched,
            )
        })
        .await
    }

    /// The personal vault's remote tip, fetched before the key is replaced (the app is locked:
    /// a token is opened with the recovery key; an ssh identity in the vault can't be used yet).
    async fn recovery_fetch(
        self: &Arc<Self>,
        emitter: Arc<dyn crate::state::Emitter>,
        e: crate::registry::Entry,
        rk: RecoveryKey,
        accepted: Accepted,
    ) -> hopkeel_core::Result<Option<ChangeId>> {
        use crate::commands::vaults::Signin;
        use crate::registry::Auth;
        let not_reached = || CoreError::Timeout;
        let signin = match &e.auth {
            Auth::Agent => Signin::Agent,
            // The credential helper never runs for a key not proven yet.
            Auth::CredentialHelper if accepted == Accepted::AtRemoteHead => {
                return Err(not_reached())
            }
            Auth::CredentialHelper => Signin::CredentialHelper,
            Auth::Identity { .. } => return Err(not_reached()),
            Auth::Token { secret } => {
                let secret = *secret;
                let opened = blocking(self, move |s| {
                    Ok(open_or_create(&s.paths.vault, None)?
                        .get_secret_with(secret, rk.identity())?)
                })
                .await;
                Signin::Token(opened.map_err(|_| not_reached())?)
            }
        };
        let helper = hopkeel_core::sync::transport::ApprovedSlot::default();
        let ctx = self
            .transport(emitter, &e.url, &signin, e.ca_pem.clone(), true, &helper)
            .await
            .map_err(|_| not_reached())?;
        let remote = hopkeel_core::sync::remote(ctx, None);
        // Fetched aside: `refs/hopkeel/incoming` keeps its value until the key is proven
        // (`recover_with` moves it then).
        blocking(self, move |s| {
            let mut store = hopkeel_core::store::open(&s.paths.vault)?;
            let kept = store.get_ref(hopkeel_core::sync::INCOMING)?;
            let got = hopkeel_core::sync::SyncProvider::fetch(&*remote, &mut *store);
            store.set_ref(hopkeel_core::sync::INCOMING, kept.as_ref())?;
            Ok(got)
        })
        .await
        .unwrap_or_else(|_| Err(not_reached()))
    }

    /// Every secret the re-created personal vault will hold opens with `rk`: those in the working
    /// tree and, when a remote tip was fetched, those at the trusted head it verifies to. Checked
    /// before the device key is replaced, so a recovery key retired on another device (whose new
    /// one this computer hasn't seen) changes nothing.
    fn recovery_opens_all(
        &self,
        rk: &RecoveryKey,
        head: Option<&(Box<dyn hopkeel_core::store::VaultStore>, ChangeId)>,
    ) -> Result<()> {
        use hopkeel_core::policy::Tree;
        let is_secret = |p: &str| {
            p.strip_prefix(hopkeel_core::vault::paths::SECRETS_DIR)
                .and_then(|r| r.strip_prefix('/'))
                .is_some_and(|r| r.ends_with(".age") && !r.contains('/'))
        };
        let opens = |b: &[u8]| hopkeel_core::crypto::secrets::open(b, rk.identity()).is_ok();
        let replaced = || {
            AppError::new(
                "RecoveryKeyReplaced",
                "This recovery key was replaced on another of your devices, so it can't open your vault. Nothing was changed.",
            )
        };
        // The trusted head's version of a secret replaces the working tree's once caught up.
        if let Some((store, t)) = head {
            for p in store.list_at(t)? {
                if is_secret(&p) && !store.read_at(t, &p)?.is_some_and(|b| opens(&b)) {
                    return Err(replaced());
                }
            }
        }
        let vault = open_or_create(&self.paths.vault, None)?;
        for p in Tree::list(&vault)? {
            let at_head = match head {
                Some((store, t)) => store.read_at(t, &p)?.is_some(),
                None => false,
            };
            if is_secret(&p) && !at_head && !Tree::read(&vault, &p)?.is_some_and(|b| opens(&b)) {
                return Err(replaced());
            }
        }
        Ok(())
    }

    /// The local part of recovery. Everything that can fail is checked before the device key is
    /// replaced. Works without a one-time code (from `Locked` or `NeedsCode`) and turns two-step
    /// unlock off: right after the device key is replaced, and before re-sealing,
    /// `unlock-totp.age` (sealed to the old key) is removed and any key store waiting for a code
    /// is dropped. So if re-enrolment then fails, the app is `Locked`, the new passphrase unlocks
    /// without a code, and running recover again repairs the vault (every secret is always opened
    /// with the recovery key). `fetched`: the remote tip fetched before (None: no remote).
    pub(crate) fn recover_with(
        &self,
        recovery_key: SecretString,
        passphrase: SecretString,
        device_name: String,
        no_other_device: bool,
        fetched: Option<hopkeel_core::Result<Option<ChangeId>>>,
    ) -> Result<Recovered> {
        let _writer = guard(&self.key_file_lock);
        let (pid, entry, rk, accepted) =
            self.recover_check(&recovery_key, &passphrase, no_other_device)?;
        let (_, person) = KeyStore::stored_ids(&self.paths.keys)?;
        let head = self.fetched_head(pid, fetched.as_ref());
        if accepted == Accepted::AtRemoteHead {
            let listed = head.as_ref().is_some_and(|(st, t)| {
                hopkeel_core::sync::policy_at(&**st, t).is_ok_and(|p| {
                    p.member(person)
                        .is_some_and(|m| m.recovery == rk.recipient().to_string())
                })
            });
            if !listed {
                return Err(CoreError::WrongRecoveryKey.into());
            }
        }
        self.recovery_opens_all(&rk, head.as_ref())?;
        // The key is proven: what was fetched becomes the remote tip on record.
        if let Some(Ok(Some(tip))) = &fetched {
            hopkeel_core::store::open(&self.paths.vault)?
                .set_ref(hopkeel_core::sync::INCOMING, Some(tip))?;
        }
        if accepted != Accepted::File {
            // The person's newer recovery key becomes this computer's, the person id kept.
            KeyStore::write_recovery(&self.paths.keys, person, &rk.recipient())?;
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
        let mut vault = open_signed(&self.paths.vault, &keys)?;
        // (1) The lost device's pushed changes come in first, verified under this vault's trust.
        let mut remote_not_reached = false;
        if let (Some(fetched), Some(_)) = (fetched, &entry) {
            let caught = TrustState::load(&self.paths.trust, pid)
                .map_err(AppError::from)
                .and_then(|mut trust| {
                    let d = crate::commands::vaults::Deferred::new(fetched);
                    let conflicts = self.paths.conflicts.join(pid.to_string());
                    Ok(hopkeel_core::sync::catch_up(
                        &mut vault, &d, &mut trust, &*keys, &conflicts,
                    )?)
                });
            remote_not_reached = !matches!(caught, Ok(SyncState::UpToDate));
        }
        // (3) A new history listing only this device; (4) trust reset to it.
        let genesis = vault.regenesis(rk.identity())?;
        if entry.is_some() {
            let mut trust = hopkeel_core::sync::creator_trust(pid, &*keys);
            let store = vault
                .store()
                .ok_or_else(|| AppError::new("Internal", "the personal vault has no history"))?;
            let a = hopkeel_core::verify::advance(store, &mut trust, &genesis)?;
            if a.new_head.as_ref() != Some(&genesis) {
                return Err(AppError::new(
                    "Internal",
                    "the re-created personal vault does not verify",
                ));
            }
            trust.save(&self.paths.trust)?;
        }
        *guard(&self.inner) = Some(self.open_all(keys, vault));
        guard(&self.prompts).open = true;
        Ok(Recovered {
            two_step_turned_off: two_step_was_on,
            two_step_cleanup_failed,
            remote_not_reached,
        })
    }

    /// `recover_flow` without a remote fetch or the other-devices question, for tests that hold
    /// a bare `AppState`.
    #[cfg(test)]
    pub fn recover(
        &self,
        recovery_key: String,
        new_passphrase: String,
        device_name: String,
    ) -> Result<Recovered> {
        self.recover_with(
            SecretString::from(recovery_key),
            SecretString::from(new_passphrase),
            device_name,
            true,
            None,
        )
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
        crate::commands::guac::SignOuts,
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
        // First: a nearby listener could otherwise hold a request after the maps are cleared.
        self.nearby.clear();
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
        // Remote desktop sign-ins and tunnels end too (final review M5).
        let guac = self.guac_lock();
        (
            guard(&self.sessions).drain().map(|(_, s)| s).collect(),
            runs,
            transfers,
            guac,
        )
    }

    /// Locks (see `lock_now`, run on the blocking pool so a wait never stalls a runtime worker), then stops every
    /// tunnel run and closes every session.
    pub async fn lock_app(self: &Arc<Self>) -> Result<()> {
        let (sessions, runs, transfers, guac) = blocking(self, |s| Ok(s.lock_now())).await?;
        for (server, session) in guac {
            // In the background: a slow server must not hold the lock up.
            crate::commands::guac::sign_out_on_server(server, session);
        }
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
        // Tests reach no remote desktop server: what `lock_app` signs out there is dropped.
        let (sessions, runs, transfers, _guac) = self.lock_now();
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
pub async fn unlock(
    state: State<'_, Arc<AppState>>,
    passphrase: String,
    utc_offset_min: i32,
) -> Result<AppStatus> {
    // For the day's backup (SS-R3): which day it is here.
    crate::commands::backup::set_utc_offset(utc_offset_min)?;
    let status = blocking(state.inner(), move |s| s.unlock(passphrase)).await?;
    state.inner().spawn_backfill_accounts();
    Ok(status)
}

/// Resets a forgotten passphrase with the recovery key, then unlocks. Turns two-step unlock off.
#[tauri::command]
#[specta::specta]
pub async fn recover(
    app: tauri::AppHandle,
    state: State<'_, Arc<AppState>>,
    recovery_key: String,
    new_passphrase: String,
    device_name: String,
    no_other_device: bool,
) -> Result<Recovered> {
    let emitter: Arc<dyn crate::state::Emitter> =
        Arc::new(crate::commands::session::AppEmitter(app));
    let done = state
        .inner()
        .recover_flow(
            emitter,
            recovery_key,
            new_passphrase,
            device_name,
            no_other_device,
        )
        .await?;
    state.inner().spawn_backfill_accounts();
    Ok(done)
}

/// The recovery screen's "does any of these still work?" question: this person's other devices.
#[tauri::command]
#[specta::specta]
pub async fn recovery_devices(
    state: State<'_, Arc<AppState>>,
) -> Result<Vec<crate::commands::devices::DeviceDto>> {
    blocking(state.inner(), |s| s.recovery_devices()).await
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
pub async fn lock(app: tauri::AppHandle, state: State<'_, Arc<AppState>>) -> Result<()> {
    state.inner().lock_app().await?;
    crate::commands::guac::close_signin_windows(&app);
    crate::commands::grab::release(&app);
    Ok(())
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
    use hopkeel_core::store as history;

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
        let rec = Arc::new(RecordingEmitter::default());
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
        let repo = history::open(&d.path().join("vaults").join("personal")).unwrap();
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
