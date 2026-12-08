//! Settings › Devices and pairing (spec §6.3, M3-R15, P111). The person's devices are listed from
//! the personal vault. Rename and revoke change this person's own members file in every vault they
//! belong to (M3-R7's self-service exception), one signed commit each, revoke re-sealing so the
//! device can't open what is sealed from then on.
//!
//! Pairing goes through the personal vault's remote; the code never leaves the new device but by
//! the user typing it. The new device starts from the start screen (`start_pairing`): its keys
//! are made in memory only, never with a recovery key of its own; it clones the remote into a
//! swept `pending-` directory and pushes its request. Any current device of the person
//! (`find_pairing`) finds the request the typed code checks and shows its compare words; Approve
//! (`approve_pairing`, bound to the digest of the request the user compared) adds the device to
//! every vault the person belongs to, pushes, and only once the personal vault's push has landed
//! writes the approval naming its own device and signing-key fingerprint. The new device
//! (`pairing_status`) shows that, and only after the user confirms it (`confirm_pairing`) does it
//! trust anything: the history verifies from its genesis anchor (that signer is the pin), and the
//! change adding this device must be signed by exactly the confirmed key, a device of the same
//! person. Then its key store is written for that person with their recovery recipient, and the
//! clone becomes its personal vault. Cancelled or expired, it is back at the start screen.
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use hopkeel_core::change::Signer;
use hopkeel_core::crypto::{KeyStore, PendingDevice};
use hopkeel_core::invite;
use hopkeel_core::model::{EntityId, KnownHostEntry};
use hopkeel_core::nearby;
use hopkeel_core::pairing::{self, Approval, Found, LongCode, PairDevice, PairingCode, PairingKey};
use hopkeel_core::store as history;
use hopkeel_core::sync::transport::ApprovedSlot;
use hopkeel_core::sync::{self as engine, SyncState};
use secrecy::{ExposeSecret, SecretString};
use serde::Serialize;
use specta::Type;
use ssh_key::HashAlg;
use tauri::{AppHandle, State};

use super::members::{progress, ReencryptEvent, ReencryptPhase, RotateItemDto};
use super::session::AppEmitter;
use super::vault::AppStatus;
use super::vaults::{check_form, remove_under, AddVaultForm, Signin, SyncStateDto};
use crate::error::{AppError, Result};
use crate::registry::{Auth, Entry, Registry};
use crate::state::{blocking, guard, AppState, Emitter, Unlocked};
use crate::sync_service::{round, Op};
use hopkeel_core::vault::{DeviceChange, Vault};

/// Revoke… is refused on this device with the board's reason (M3Devices A).
pub const THIS_DEVICE: &str =
    "This is the device you're using. Revoke it from another of your devices.";

/// How long a device change waits for a vault's running sync round before reporting it.
const ROUND_WAIT: std::time::Duration = std::time::Duration::from_secs(30);

/// One vault's part of a device change: `(secrets re-encrypted, waiting)`, or None when it doesn't
/// apply to that vault.
type VaultChange =
    dyn Fn(&AppState, &mut Vault, EntityId) -> Result<Option<(u32, u32)>> + Send + Sync;

/// Pairing requests shown and gone (`PairingEvent`).
pub const PAIRING_EVENT: &str = "pairing";

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Type)]
#[serde(tag = "type")]
pub enum PairingEvent {
    /// A request shown before is gone (left the remote, expired, or replaced by another find):
    /// drop its card.
    Withdrawn { request_id: String },
}

fn secs(t: i64) -> u32 {
    u32::try_from(t.max(0)).unwrap_or(u32::MAX)
}

fn n32(x: usize) -> u32 {
    u32::try_from(x).unwrap_or(u32::MAX)
}

fn fp(ssh: &str) -> String {
    ssh_key::PublicKey::from_openssh(ssh)
        .map(|k| k.fingerprint(HashAlg::Sha256).to_string())
        .unwrap_or_default()
}

/// A request its long code checks, held in Rust: Approve re-checks these bytes and never takes a
/// device from the webview. The long code's key is kept only to key the approval and the file.
struct Held {
    name: String,
    bytes: Vec<u8>,
    device: PairDevice,
    key: Arc<PairingKey>,
}

/// An approval made and waiting to reach the new device (SS-R5, SS-R9): the pairing file's bytes,
/// handed to it nearby when it asks, or saved as a file. Kept until it expires or the app locks.
pub(crate) struct Ready {
    pub(crate) file: Vec<u8>,
    pub(crate) expires: i64,
}

/// What a request its long code checks shows, and what is held of it for Approve: the same for
/// one fetched from the remote and one received nearby (M3-R21).
fn found_request(
    code: &LongCode,
    key: &Arc<PairingKey>,
    name: &str,
    bytes: Vec<u8>,
    r: pairing::Request,
) -> Result<(String, PairingRequestDto, Held)> {
    let id = pairing::request_id(name).unwrap_or_default().to_owned();
    let dto = PairingRequestDto {
        request_id: id.clone(),
        digest: pairing::digest(&bytes),
        words: pairing::words(code, &bytes)
            .iter()
            .map(|w| (*w).to_owned())
            .collect(),
        name: r.device.name.clone(),
        os: r.device.os.clone(),
        fingerprint: r.device.fingerprint()?,
    };
    let held = Held {
        name: name.to_owned(),
        bytes,
        device: r.device,
        key: key.clone(),
    };
    Ok((id, dto, held))
}

/// The personal vault's repository, when the new device was given one: its clone
/// (`teams/pending-…`, swept at unlock) and how to reach it.
pub(crate) struct Repo {
    dir: PathBuf,
    vault: EntityId,
    url: String,
    signin: Signin,
    ca: Option<String>,
    helper: ApprovedSlot,
}

/// An approval that came nearby or in a pairing file, already verified as `confirm_pairing`
/// verifies a fetched one: the history in `dir` (`teams/pending-…`) verifies from its anchor and
/// the change adding this device is signed by exactly `approval`'s key. Trusted only once the
/// user confirms it, before `until`.
pub(crate) struct Verified {
    pub(crate) dir: PathBuf,
    pub(crate) trust: hopkeel_core::verify::TrustState,
    pub(crate) person: EntityId,
    pub(crate) recovery: String,
    pub(crate) approval: Approval,
    pub(crate) until: i64,
}

/// The new device's pairing in progress. Nothing of it is on disk but the clone (or a verified
/// copy): its keys become a key store only once paired.
pub(crate) struct Mine {
    pub(crate) pending: PendingDevice,
    repo: Option<Repo>,
    pub(crate) request: String,
    pub(crate) bytes: Vec<u8>,
    /// The long code (SS-R5): shown to copy, sent nearby inside the short code's channel.
    pub(crate) long: LongCode,
    /// `K(long)`: the request's check, the approval's and the pairing file's.
    pub(crate) key: Arc<PairingKey>,
    /// `K(short code)`: only the nearby channel's password.
    pub(crate) short: Arc<PairingKey>,
    /// The code's 10 minutes.
    pub(crate) expires: i64,
    /// What `pairing_status` showed from the repository; `confirm_pairing` trusts nothing else.
    approval: Option<Approval>,
    pub(crate) verified: Option<Verified>,
}

impl Mine {
    /// After the code's 10 minutes, a pairing file saved in them can still be opened for its 30
    /// (SS-R9): the keys are kept that long.
    pub(crate) fn keep_until(&self) -> i64 {
        self.expires
            .saturating_add(hopkeel_core::pairing_file::WINDOW_SECS)
    }

    /// Every directory it holds.
    fn dirs(&self) -> impl Iterator<Item = &PathBuf> {
        self.repo
            .as_ref()
            .map(|r| &r.dir)
            .into_iter()
            .chain(self.verified.as_ref().map(|v| &v.dir))
    }
}

#[derive(Default)]
pub struct Pairings {
    found: Mutex<HashMap<String, Held>>,
    pub(crate) mine: Mutex<Option<Mine>>,
    /// Approvals made here and waiting for their new device, by request digest.
    pub(crate) ready: Mutex<HashMap<String, Ready>>,
    /// Host keys the user accepted (and asked to save) before setup: held here, used by the
    /// pairing's later dials, and saved into the personal vault once paired.
    pub(crate) host_keys: Mutex<Vec<KnownHostEntry>>,
    /// Tests move the clock.
    #[cfg(test)]
    pub(crate) skew: std::sync::atomic::AtomicI64,
}

impl Pairings {
    /// Lock: found requests and keys go; a pairing in progress is dropped with its clone.
    pub fn clear(&self, teams: &std::path::Path) {
        guard(&self.found).clear();
        guard(&self.ready).clear();
        if let Some(m) = guard(&self.mine).take() {
            m.dirs().for_each(|d| remove_under(teams, d));
        }
    }

    pub(crate) fn now(&self) -> i64 {
        let t = i64::from(crate::sync_service::now_secs());
        #[cfg(test)]
        let t = t + self.skew.load(std::sync::atomic::Ordering::SeqCst);
        t
    }

    /// Holds accepted host keys, one per (host, port).
    pub(crate) fn hold_host_keys(&self, entries: Vec<KnownHostEntry>) {
        let mut held = guard(&self.host_keys);
        for e in entries {
            let k = (e.host.to_ascii_lowercase(), e.port);
            if !held
                .iter()
                .any(|h| (h.host.to_ascii_lowercase(), h.port) == k)
            {
                held.push(e);
            }
        }
    }
}

#[derive(Debug, Clone, Serialize, Type)]
pub struct DeviceDto {
    pub id: String,
    pub name: String,
    pub fingerprint: String,
    /// The device this is.
    pub this: bool,
    /// Unix seconds; 0 when not recorded.
    pub added: u32,
    /// Team vaults on this computer that list this person but not this device (an Approve whose
    /// change never reached the server): Settings › Devices offers Add for each.
    pub missing: Vec<MissingVaultDto>,
}

/// A team vault a device of this person is missing from.
#[derive(Debug, Clone, Serialize, Type)]
pub struct MissingVaultDto {
    pub vault_id: String,
    pub name: String,
}

/// What a vault did for a device change.
#[derive(Debug, Clone, Serialize, Type)]
pub struct DeviceVaultDto {
    pub vault_id: String,
    pub name: String,
    /// Secrets re-encrypted in its commit.
    pub secrets: u32,
    /// Secrets only an admin or an editor may re-encrypt (a member's viewer folders), left for
    /// one: a new device can't open them yet; a revoked one still can.
    pub waiting: u32,
    /// Why the change failed in this vault; None when it was made.
    pub error: Option<String>,
    /// After its push (Approve only); None when not synced here.
    pub state: Option<SyncStateDto>,
    /// Revoke only: this person's recovery key here was last set by the revoked device, so it may
    /// know it: make a new recovery key next.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    #[specta(optional)]
    pub recovery_set_by_revoked: bool,
    /// Revoke…'s preview only: this device isn't an admin here, so it re-encrypts only what it may
    /// change; the rest waits for an admin or an editor.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    #[specta(optional)]
    pub limited: bool,
}

/// What Approve compares: the new device and the six words.
#[derive(Debug, Clone, Serialize, Type)]
pub struct PairingRequestDto {
    pub request_id: String,
    /// SHA-256 of exactly the request compared: Approve passes it back.
    pub digest: String,
    pub words: Vec<String>,
    pub name: String,
    pub os: String,
    pub fingerprint: String,
}

#[derive(Debug, Clone, Serialize, Type)]
pub struct PairingApprovedDto {
    pub vaults: Vec<DeviceVaultDto>,
    /// The approval is on the remote (the personal vault's push landed): the new device can go on.
    pub approved: bool,
    /// The approval with the personal vault's first copy is made, for the new device to take
    /// nearby or in a pairing file, until then (Unix seconds); None when it couldn't be made.
    pub file_until: Option<u32>,
    /// Why it couldn't be made (the vault too large, say).
    pub file_error: Option<String>,
}

#[derive(Debug, Clone, Serialize, Type)]
pub struct RevokedDto {
    pub vaults: Vec<DeviceVaultDto>,
    /// What the device could read before, to rotate (git history keeps it).
    pub rotate: Vec<RotateItemDto>,
    /// The team vaults whose access token the device could open, to replace (board
    /// UsabilityTokenFollows 3).
    pub tokens: Vec<TokenToReplaceDto>,
}

/// A team vault's access token a revoked device could open: names only, never the token.
#[derive(Debug, Clone, Serialize, Type)]
pub struct TokenToReplaceDto {
    pub vault_id: String,
    pub name: String,
    /// The repository's address, to name its server.
    pub url: String,
    /// The vault is on this computer, so its sign-in can be changed here.
    pub here: bool,
}

/// A new recovery key, shown once, and what each vault did.
#[derive(Serialize, Type)]
pub struct RegeneratedDto {
    pub recovery_key: super::vault::RecoveryText,
    pub vaults: Vec<DeviceVaultDto>,
    /// This computer's `recovery.pub` holds the new key. False: writing it failed after the
    /// vaults took the key (the key above is still the one; the next unlock adopts it).
    pub key_file_saved: bool,
}

/// The new device's side, shown once: the code to type on the other device, and the words.
#[derive(Serialize, Type)]
pub struct PairingStartedDto {
    /// `K7F 4QX`.
    pub code: String,
    /// The long code (SS-R5), to copy and paste on the other device for the repository route;
    /// None without a repository.
    pub long_code: Option<String>,
    pub words: Vec<String>,
    /// Unix seconds.
    pub expires: u32,
    /// The code as a QR code's modules, row-major, `true` = dark (no quiet zone).
    pub qr_width: u32,
    pub qr_dark: Vec<bool>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Type)]
#[serde(tag = "state", rename_all = "snake_case")]
pub enum PairingStatusDto {
    Waiting,
    /// "Approved by <name> · <fingerprint>": the user confirms it matches Settings › Devices on
    /// that device before anything is trusted.
    Approved {
        name: String,
        fingerprint: String,
        /// Confirm before this (Unix seconds): the code's expiry, or a nearby approval's.
        until: u32,
    },
    /// The request is gone without an approval, or the code expired (a pairing file saved in
    /// time can still be opened).
    Expired,
}

/// A team vault the personal vault lists that is not on this computer: "Sign in to sync" (M3-R13).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Type)]
pub struct ListedVaultDto {
    pub id: String,
    pub name: String,
    pub url: String,
    pub auth_kind: String,
    pub ca_pem: Option<String>,
    /// The personal vault names its access token for every device: adding it here types none.
    pub token_named: bool,
}

/// Why a device change can't be made in read-only vault `v` (a row's error).
fn read_only_row(s: &AppState, v: &Vault) -> AppError {
    let why = if v.newer_format() {
        "this vault is read-only here (written by a newer version of Hopkeel)"
    } else if KeyStore::recovered_pending(&s.paths.keys, v.id()) {
        super::vaults::RECOVERED
    } else {
        "this device isn't listed in this vault any more: ask an admin to re-add it"
    };
    AppError::new("ReadOnlyVault", why)
}

/// A vault the personal vault lists that isn't on this computer (a device change's row).
const NOT_HERE: &str =
    "Not on this computer: add the vault here, then add the device from Settings › Devices";

/// The pairing device's request payload.
fn this_device(k: &PendingDevice) -> Result<PairDevice> {
    Ok(PairDevice {
        id: k.id(),
        name: k.name().to_owned(),
        os: std::env::consts::OS.to_owned(),
        age: k.age_recipient().to_string(),
        ssh: k
            .public_key()
            .to_openssh()
            .map_err(|e| AppError::new("Crypto", e.to_string()))?,
    })
}

/// One stderr line when a revoke's token note isn't written, the error kind only (ruling P93, RS-14).
#[expect(
    clippy::print_stderr,
    reason = "no logging crate (ruling P93); the owner's diagnostics read stderr"
)]
fn log_token_note_failure(e: &hopkeel_core::CoreError) {
    eprintln!("hopkeel: token note not written: {}", e.kind());
}

/// What to say per team vault: two pending tokens of one vault are one "Replace the token…".
fn one_per_vault(found: Vec<(EntityId, EntityId, TokenToReplaceDto)>) -> Vec<TokenToReplaceDto> {
    let mut out: Vec<TokenToReplaceDto> = vec![];
    for (_, _, t) in found {
        if !out.iter().any(|o| o.vault_id == t.vault_id) {
            out.push(t);
        }
    }
    out
}

impl AppState {
    /// The personal vault's registry remote: pairing goes through it.
    fn personal_remote(&self) -> Result<(EntityId, Entry)> {
        let pid = self.with(|u| Ok(u.vaults.personal().id()))?;
        let e = Registry::load(&self.paths.registry)?
            .get(pid)
            .cloned()
            .ok_or_else(|| {
                AppError::new(
                    "Conflict",
                    "Set up sync for your personal vault first: a new device pairs through it",
                )
            })?;
        Ok((pid, e))
    }

    /// This person's devices, as the personal vault lists them (this one always included).
    pub fn list_devices(&self) -> Result<Vec<DeviceDto>> {
        self.with(|u| {
            let k = &u.keys;
            let listed = u
                .vaults
                .personal()
                .policy()
                .member(k.person())
                .map(|m| m.devices.clone())
                .unwrap_or_default();
            let missing = |id: EntityId| -> Vec<MissingVaultDto> {
                u.vaults
                    .iter()
                    .filter(|o| o.vault.is_team())
                    .filter(|o| {
                        o.vault
                            .policy()
                            .member(k.person())
                            .is_some_and(|m| !m.devices.iter().any(|d| d.id == id))
                    })
                    .map(|o| MissingVaultDto {
                        vault_id: o.vault.id().to_string(),
                        name: o.vault.name().to_owned(),
                    })
                    .collect()
            };
            let mut out: Vec<DeviceDto> = listed
                .iter()
                .map(|d| DeviceDto {
                    id: d.id.to_string(),
                    name: d.name.clone(),
                    fingerprint: fp(&d.ssh),
                    this: d.id == k.device(),
                    added: secs(d.added),
                    missing: missing(d.id),
                })
                .collect();
            if !out.iter().any(|d| d.this) {
                out.insert(
                    0,
                    DeviceDto {
                        id: k.device().to_string(),
                        name: k.device_name().to_owned(),
                        fingerprint: k.public_key().fingerprint(HashAlg::Sha256).to_string(),
                        this: true,
                        added: 0,
                        missing: vec![],
                    },
                );
            }
            Ok(out)
        })
    }

    /// The vaults a device change goes through, personal first: the team vaults on this computer,
    /// then those the personal vault lists that are not (id, name, here).
    fn targets(&self) -> Result<Vec<(EntityId, String, bool)>> {
        let reg = Registry::load(&self.paths.registry)?;
        self.with(|u| {
            let pid = u.vaults.personal().id();
            let listed = u.vaults.personal().team_list()?;
            let name_of = |id: EntityId| {
                u.vaults
                    .get(id)
                    .map(|o| o.vault.name().to_owned())
                    .or_else(|| listed.iter().find(|l| l.id == id).map(|l| l.name.clone()))
                    .unwrap_or_default()
            };
            let mut out = vec![(pid, name_of(pid), true)];
            for e in reg.vaults.iter().filter(|e| e.id != pid) {
                out.push((e.id, name_of(e.id), true));
            }
            for l in &listed {
                if !out.iter().any(|(i, ..)| *i == l.id) {
                    out.push((l.id, l.name.clone(), false));
                }
            }
            Ok(out)
        })
    }

    /// Runs `f` on vault `id` while no sync round can take it, waiting up to `ROUND_WAIT` for one
    /// that is running.
    async fn on_vault<T: Send + 'static>(
        self: &Arc<Self>,
        id: EntityId,
        f: impl FnOnce(&AppState, &mut Unlocked) -> Result<T> + Send + 'static,
    ) -> Result<T> {
        let deadline = std::time::Instant::now() + ROUND_WAIT;
        let held = loop {
            if let Some(r) = self.sync.begin(id) {
                break r;
            }
            if std::time::Instant::now() >= deadline {
                return Err(AppError::new(
                    "Busy",
                    "this vault is still syncing: try again in a moment",
                ));
            }
            tokio::time::sleep(std::time::Duration::from_millis(100)).await;
        };
        let out = blocking(self, move |s| s.with(|u| f(s, u))).await;
        drop(held);
        out
    }

    /// Runs `change` on each vault this person may be in (`targets`), one at a time, each held
    /// from sync rounds, and returns a row per vault it applied to (`change` returned Some) or
    /// failed in. A vault not on this computer is a failed row. With `personal_first`, a failure
    /// in the personal vault stops it and is returned.
    async fn each_vault(
        self: &Arc<Self>,
        change: Arc<VaultChange>,
        personal_first: bool,
    ) -> Result<Vec<DeviceVaultDto>> {
        let targets = blocking(self, |s| s.targets()).await?;
        let mut rows = vec![];
        for (i, (vid, name, here)) in targets.into_iter().enumerate() {
            let row = |error: Option<String>, (secrets, waiting): (u32, u32)| DeviceVaultDto {
                vault_id: vid.to_string(),
                name: name.clone(),
                secrets,
                waiting,
                error,
                state: None,
                recovery_set_by_revoked: false,
                limited: false,
            };
            if !here {
                rows.push(row(Some(NOT_HERE.into()), (0, 0)));
                continue;
            }
            let f = change.clone();
            let res = self
                .on_vault(vid, move |s, u| {
                    let me = u.keys.person();
                    let v = u.vaults.vault_mut(vid)?;
                    if v.policy().member(me).is_none() {
                        return Ok(None);
                    }
                    if v.read_only() {
                        return Err(read_only_row(s, v));
                    }
                    f(s, v, me)
                })
                .await;
            match res {
                Ok(Some(n)) => rows.push(row(None, n)),
                Ok(None) => {}
                Err(e) if personal_first && i == 0 => return Err(e),
                Err(e) => rows.push(row(Some(e.message), (0, 0))),
            }
        }
        Ok(rows)
    }

    /// Renames one of this person's devices in every vault that lists it, one commit each; a row
    /// per vault, an error in one never stops the others.
    pub async fn rename_device(
        self: &Arc<Self>,
        id: String,
        name: String,
    ) -> Result<Vec<DeviceVaultDto>> {
        let id = crate::state::parse_id(&id)?;
        let rows = self
            .each_vault(
                Arc::new(move |_, v, me| {
                    let listed = v
                        .policy()
                        .member(me)
                        .is_some_and(|m| m.devices.iter().any(|d| d.id == id));
                    if !listed {
                        return Ok(None);
                    }
                    v.rename_own_device(id, &name)?;
                    Ok(Some((0, 0)))
                }),
                false,
            )
            .await?;
        if rows.is_empty() {
            return Err(AppError::not_found("device"));
        }
        Ok(rows)
    }

    /// Records a committed re-encryption for its vault's next round to report.
    fn record_reseal(
        &self,
        vault: EntityId,
        subject: &str,
        secrets: u32,
        people: usize,
        rotate: &[RotateItemDto],
    ) {
        if secrets > 0 || !rotate.is_empty() {
            self.reencrypts.record(
                vault,
                ReencryptEvent {
                    vault_id: vault.to_string(),
                    subject: subject.to_owned(),
                    secrets,
                    people: n32(people),
                    rotate: rotate.to_vec(),
                    queued: false,
                    recovered: false,
                    kept_aside: false,
                    phase: ReencryptPhase::Running {
                        done: secrets,
                        total: secrets,
                    },
                },
            );
        }
    }

    /// Revokes one of this person's devices: refused for this device; otherwise removed from every
    /// vault that lists it and re-sealed there, one commit each (pushed by the next rounds). A row
    /// per vault (a vault it can't reach is a row with its error); what the device could read
    /// before, to rotate, merged over every vault it was removed from, even when another failed.
    pub async fn revoke_device(
        self: &Arc<Self>,
        emitter: Arc<dyn Emitter>,
        id: String,
    ) -> Result<RevokedDto> {
        let id = crate::state::parse_id(&id)?;
        if blocking(self, move |s| s.with(|u| Ok(u.keys.device() == id))).await? {
            return Err(AppError::new("Conflict", THIS_DEVICE));
        }
        let rotate: Arc<Mutex<Vec<RotateItemDto>>> = Arc::default();
        let merged = rotate.clone();
        let set_by: Arc<Mutex<Vec<EntityId>>> = Arc::default();
        let set_by2 = set_by.clone();
        let gone_name: Arc<Mutex<String>> = Arc::default();
        let gone_name2 = gone_name.clone();
        let mut rows = self
            .each_vault(
                Arc::new(move |s, v, me| {
                    let Some(gone) = v
                        .policy()
                        .member(me)
                        .and_then(|m| m.devices.iter().find(|d| d.id == id))
                        .map(|d| d.name.clone())
                    else {
                        return Ok(None);
                    };
                    let vid = v.id();
                    // A recovery key the revoked device set may be known to it (Task 15r ruling).
                    let planted = match v.store().map(|st| (st.head(), st)) {
                        Some((Ok(Some(h)), st)) => {
                            hopkeel_core::vault::recovery_set_by(st, &h, me)? == Some(id)
                        }
                        _ => false,
                    };
                    if planted {
                        guard(&set_by2).push(vid);
                    }
                    gone.clone_into(&mut guard(&gone_name2));
                    let ch =
                        v.remove_own_device(id, &progress(emitter.clone(), base(vid, &gone)))?;
                    let mine: Vec<RotateItemDto> = ch.rotate.iter().map(Into::into).collect();
                    let secrets = sealed(&ch);
                    s.record_reseal(vid, &gone, secrets, v.policy().members.len(), &mine);
                    let mut all = guard(&merged);
                    for r in mine {
                        if !all.iter().any(|x| x.secret == r.secret) {
                            all.push(r);
                        }
                    }
                    Ok(Some((secrets, ch.waiting)))
                }),
                false,
            )
            .await?;
        if rows.is_empty() {
            return Err(AppError::not_found("device"));
        }
        let set_by = std::mem::take(&mut *guard(&set_by));
        for r in &mut rows {
            r.recovery_set_by_revoked = set_by.iter().any(|v| v.to_string() == r.vault_id);
        }
        let mut rotate = std::mem::take(&mut *guard(&rotate));
        let gone = std::mem::take(&mut *guard(&gone_name));
        let tokens = self.with(|u| {
            let found = self.name_tokens(u, &mut rotate);
            // Synced, so every device of the person shows it until the token is replaced (pushed by
            // the next round). A note that can't be written leaves the revoke done.
            for (vault, secret, _) in &found {
                if let Err(e) = u
                    .vaults
                    .personal_mut()
                    .put_token_note(vault, secret, &id, &gone)
                {
                    log_token_note_failure(&e);
                }
            }
            Ok(one_per_vault(found))
        })?;
        Ok(RevokedDto {
            vaults: rows,
            rotate,
            tokens,
        })
    }

    /// A team vault's access token in a rotation list is said as one (board UsabilityTokenFollows 3),
    /// not as "unused secret …": the revoked device could open it, so it is replaced on the server.
    /// Returns the ones the personal vault names for a team vault it lists: (vault, token, words).
    fn name_tokens(
        &self,
        u: &Unlocked,
        rotate: &mut [RotateItemDto],
    ) -> Vec<(EntityId, EntityId, TokenToReplaceDto)> {
        let p = u.vaults.personal();
        let mut names: Vec<(String, String)> = vec![];
        let mut found = vec![];
        for l in p.team_list().unwrap_or_default() {
            for t in p.tokens_of(&l.id).unwrap_or_default() {
                names.push((t.to_string(), l.name.clone()));
                if rotate.iter().any(|r| r.secret == t.to_string()) {
                    found.push((
                        l.id,
                        t,
                        TokenToReplaceDto {
                            vault_id: l.id.to_string(),
                            name: l.name.clone(),
                            url: l.url.clone(),
                            here: u.vaults.get(l.id).is_some(),
                        },
                    ));
                }
            }
        }
        for e in Registry::load(&self.paths.registry)
            .map(|r| r.vaults)
            .unwrap_or_default()
        {
            if let Auth::Token { secret } = e.auth {
                let name = u
                    .vaults
                    .get(e.id)
                    .map(|o| o.vault.name().to_owned())
                    .unwrap_or_default();
                names.push((secret.to_string(), name));
            }
        }
        for r in rotate.iter_mut() {
            if let Some((_, name)) = names.iter().find(|(s, n)| *s == r.secret && !n.is_empty()) {
                r.label = format!("Access token for {name}");
                r.kind = "access token".into();
            }
        }
        found
    }

    /// What Revoke… would do (M3Devices B), changing nothing: a row per vault on this computer
    /// that lists the device (the secrets this person reads there, each re-encrypted without it;
    /// a vault that can't preview is a row with its error) and the merged rotation list, label
    /// and kind only. Refused for this device, like the revoke.
    pub fn preview_revoke_device(&self, id: &str) -> Result<RevokedDto> {
        let id = crate::state::parse_id(id)?;
        if self.with(|u| Ok(u.keys.device() == id))? {
            return Err(AppError::new("Conflict", THIS_DEVICE));
        }
        // The vaults the revoke goes through, in its order.
        let targets = self.targets()?;
        self.with(|u| {
            let me = u.keys.person();
            let (mut vaults, mut rotate, mut found) = (vec![], Vec::<RotateItemDto>::new(), false);
            for (vid, name, here) in targets {
                let row = |secrets, error, limited| DeviceVaultDto {
                    vault_id: vid.to_string(),
                    name: name.clone(),
                    secrets,
                    waiting: 0,
                    error,
                    state: None,
                    recovery_set_by_revoked: false,
                    limited,
                };
                let Some(v) = here.then(|| u.vaults.get(vid)).flatten().map(|o| &o.vault) else {
                    vaults.push(row(0, Some(NOT_HERE.to_owned()), false));
                    continue;
                };
                let Some(m) = v.policy().member(me) else {
                    continue;
                };
                if !m.devices.iter().any(|d| d.id == id) && !v.read_only() {
                    continue;
                }
                found = true;
                if v.read_only() {
                    vaults.push(row(0, Some(read_only_row(self, v).message), false));
                    continue;
                }
                vaults.push(match v.preview_remove_own_device(id) {
                    Ok((n, rot, all)) => {
                        for r in rot.iter().map(RotateItemDto::from) {
                            if !rotate.iter().any(|x| x.secret == r.secret) {
                                rotate.push(r);
                            }
                        }
                        row(n, None, !all)
                    }
                    Err(e) => row(0, Some(AppError::from(e).message), false),
                });
            }
            if !found {
                return Err(AppError::not_found("device"));
            }
            let tokens = one_per_vault(self.name_tokens(u, &mut rotate));
            Ok(RevokedDto {
                vaults,
                rotate,
                tokens,
            })
        })
    }

    /// Makes a new recovery key (Task 15 ruling): this person's recovery recipient is replaced
    /// in the personal vault and in every team vault they belong to, one signed commit each with
    /// its re-encryption (M3-R7's self-service exception), a row per vault. The personal vault
    /// goes first: if it fails nothing changed and the error is returned. Only after it succeeded
    /// is the key store's `recovery.pub` replaced (the old one kept as `.bak` until every vault
    /// has the new key). The key is returned once, here, and never logged or stored.
    pub async fn regenerate_recovery(
        self: &Arc<Self>,
        emitter: Arc<dyn Emitter>,
        confirm_pending: bool,
    ) -> Result<RegeneratedDto> {
        // Vaults still on the previous key: retry them first, or confirm making another one.
        let pending = self.pending_recovery_updates(emitter.clone()).await?;
        if !pending.is_empty() && !confirm_pending {
            return Err(AppError::new(
                "PendingRecoveryUpdate",
                format!(
                    "{} still {} your previous recovery key: update {} first, or confirm making another new key",
                    pending.iter().map(|p| p.name.as_str()).collect::<Vec<_>>().join(", "),
                    if pending.len() == 1 { "has" } else { "have" },
                    if pending.len() == 1 { "it" } else { "them" },
                ),
            ));
        }
        // The personal vault must take the new key first: refused here when it doesn't list this
        // device's person, so no team vault is ever sealed to a key the person can't keep.
        blocking(self, |s| {
            s.with(|u| {
                let listed = u
                    .vaults
                    .personal()
                    .policy()
                    .member(u.keys.person())
                    .is_some();
                if listed {
                    Ok(())
                } else {
                    Err(AppError::new(
                        "Conflict",
                        "your personal vault doesn't list you yet: unlock again, then retry",
                    ))
                }
            })
        })
        .await?;
        let rk = Arc::new(hopkeel_core::crypto::RecoveryKey::generate());
        let new = rk.recipient();
        let to = new.clone();
        let rows = self
            .each_vault(
                Arc::new(move |s, v, _| {
                    let vid = v.id();
                    let Some(ch) = v.change_own_recovery(
                        &to,
                        &progress(emitter.clone(), base(vid, "recovery key")),
                    )?
                    else {
                        return Ok(Some((0, 0)));
                    };
                    let secrets = sealed(&ch);
                    s.record_reseal(vid, "recovery key", secrets, v.policy().members.len(), &[]);
                    Ok(Some((secrets, ch.waiting)))
                }),
                true,
            )
            .await?;
        let all_done = rows.iter().all(|r| r.error.is_none());
        // From here the vaults are sealed to the new key: it is returned whatever happens to the
        // key file (a failed write is reported; the next unlock adopts it from the personal vault).
        let saved = blocking(self, move |s| {
            s.with(|u| {
                #[cfg(test)]
                if s.hooks
                    .fail_recovery_file
                    .load(std::sync::atomic::Ordering::SeqCst)
                {
                    return Err(AppError::new("Io", "key file write failed (test hook)"));
                }
                u.keys.set_recovery(&s.paths.keys, &new)?;
                if all_done {
                    KeyStore::drop_recovery_backup(&s.paths.keys)?;
                }
                Ok(())
            })
        })
        .await
        .is_ok();
        let text = rk.display();
        Ok(RegeneratedDto {
            recovery_key: super::vault::RecoveryText::new(text.expose_secret()),
            vaults: rows,
            key_file_saved: saved,
        })
    }

    /// The personal vault synced (when it has a remote) and its recovery key adopted, so this
    /// computer's key store is the person's current one before anything is compared with it. A
    /// failed round only leaves the key store as it was.
    /// Ok(true): the personal vault synced, so the key store now holds the person's current key.
    async fn refresh_recovery(self: &Arc<Self>, emitter: Arc<dyn Emitter>) -> Result<bool> {
        let (pid, remote) = blocking(self, |s| {
            s.with(|u| {
                let p = u.vaults.personal().id();
                Ok((p, u.vaults.get(p).is_some_and(|o| o.trust.is_some())))
            })
        })
        .await?;
        let synced = remote
            && matches!(
                round(self, emitter, pid, Op::SyncNow).await,
                Ok(SyncStateDto::UpToDate)
            );
        blocking(self, |s| {
            s.with(|u| {
                s.adopt_recovery(&u.keys, u.vaults.personal());
                Ok(())
            })
        })
        .await?;
        Ok(synced)
    }

    /// The vaults on this computer that list this device but still name another recovery key for
    /// this person than the key store's (a regenerate that failed there), after `refresh_recovery`.
    pub async fn pending_recovery_updates(
        self: &Arc<Self>,
        emitter: Arc<dyn Emitter>,
    ) -> Result<Vec<ListedVaultDto>> {
        let synced = self.refresh_recovery(emitter).await?;
        blocking(self, move |s| s.pending_now(!synced)).await
    }

    /// Why vault `v`'s recovery key for this person isn't this device's to replace: it was set by
    /// another of their devices (adopt theirs, never push mine back over it). `strict` (the
    /// personal vault couldn't be synced, so this key store may be stale): set by any signer but
    /// this device, an admin's Replace devices included.
    fn set_elsewhere(u: &Unlocked, v: &Vault, strict: bool) -> Result<Option<String>> {
        let (me, person) = (u.keys.device(), u.keys.person());
        let Some(st) = v.store() else { return Ok(None) };
        let Some(h) = st.head()? else { return Ok(None) };
        let Some(by) = hopkeel_core::vault::recovery_set_by(st, &h, person)? else {
            return Ok(None);
        };
        if by == me {
            return Ok(None);
        }
        let own = [v.policy(), u.vaults.personal().policy()]
            .into_iter()
            .filter_map(|p| p.member(person))
            .flat_map(|m| m.devices.iter())
            .find(|d| d.id == by)
            .map(|d| d.name.clone());
        Ok(own.or_else(|| strict.then(|| "another device".to_owned())))
    }

    /// `pending_recovery_updates` without the refresh (`strict`: see `set_elsewhere`).
    fn pending_now(&self, strict: bool) -> Result<Vec<ListedVaultDto>> {
        let reg = Registry::load(&self.paths.registry)?;
        self.with(|u| {
            let (me, person) = (u.keys.device(), u.keys.person());
            let current = u.keys.recovery_recipient().to_string();
            let mut out = vec![];
            for o in u.vaults.iter().filter(|o| !o.vault.read_only()) {
                let stale =
                    o.vault.policy().member(person).is_some_and(|m| {
                        m.devices.iter().any(|d| d.id == me) && m.recovery != current
                    });
                if !stale || Self::set_elsewhere(u, &o.vault, strict)?.is_some() {
                    continue;
                }
                let e = reg.get(o.vault.id());
                out.push(ListedVaultDto {
                    id: o.vault.id().to_string(),
                    name: o.vault.name().to_owned(),
                    url: e.map(|e| e.url.clone()).unwrap_or_default(),
                    auth_kind: e.map(|e| e.auth.kind().to_owned()).unwrap_or_default(),
                    ca_pem: e.and_then(|e| e.ca_pem.clone()),
                    token_named: false,
                });
            }
            Ok(out)
        })
    }

    /// Writes this computer's current recovery key (no new key) into vault `vault_id`, where a
    /// regenerate failed: one signed commit with its re-encryption. Once no vault is pending the
    /// old key's `.bak` goes.
    pub async fn retry_recovery_update(
        self: &Arc<Self>,
        emitter: Arc<dyn Emitter>,
        vault_id: String,
    ) -> Result<DeviceVaultDto> {
        let vid = crate::state::parse_id(&vault_id)?;
        let strict = !self.refresh_recovery(emitter.clone()).await?;
        let row = self
            .on_vault(vid, move |s, u| {
                let current = u.keys.recovery_recipient();
                if let Some(by) = Self::set_elsewhere(u, u.vaults.vault(vid)?, strict)? {
                    return Err(AppError::new(
                        "Conflict",
                        format!(
                            "Your recovery key here was set on {by}: sync your personal vault to take it. Nothing was changed."
                        ),
                    ));
                }
                let v = u.vaults.vault_mut(vid)?;
                let ch = v
                    .change_own_recovery(&current, &progress(emitter, base(vid, "recovery key")))?
                    .ok_or_else(|| {
                        AppError::new("Conflict", "this vault already has your recovery key")
                    })?;
                let secrets = sealed(&ch);
                s.record_reseal(vid, "recovery key", secrets, v.policy().members.len(), &[]);
                Ok(DeviceVaultDto {
                    vault_id: vid.to_string(),
                    name: v.name().to_owned(),
                    secrets,
                    waiting: ch.waiting,
                    error: None,
                    state: None,
                    recovery_set_by_revoked: false,
                    limited: false,
                })
            })
            .await?;
        blocking(self, move |s| {
            if s.pending_now(strict)?.is_empty() {
                KeyStore::drop_recovery_backup(&s.paths.keys)?;
            }
            Ok(())
        })
        .await?;
        Ok(row)
    }

    /// Adds one of this person's devices (listed in the personal vault) to vault `vault_id`,
    /// which doesn't list it yet: Settings › Devices' retry after an Approve missed a vault.
    pub async fn add_my_device(
        self: &Arc<Self>,
        emitter: Arc<dyn Emitter>,
        vault_id: String,
        device_id: String,
    ) -> Result<DeviceVaultDto> {
        let (vid, did) = (
            crate::state::parse_id(&vault_id)?,
            crate::state::parse_id(&device_id)?,
        );
        let device = blocking(self, move |s| {
            s.with(|u| {
                let d = u
                    .vaults
                    .personal()
                    .policy()
                    .member(u.keys.person())
                    .and_then(|m| m.devices.iter().find(|d| d.id == did))
                    .cloned()
                    .ok_or_else(|| AppError::not_found("device"))?;
                Ok(PairDevice {
                    id: d.id,
                    name: d.name,
                    os: "unknown".into(),
                    age: d.age,
                    ssh: d.ssh,
                })
            })
        })
        .await?;
        self.on_vault(vid, move |s, u| {
            let me = u.keys.person();
            let v = u.vaults.vault_mut(vid)?;
            if v.policy()
                .member(me)
                .is_some_and(|m| m.devices.iter().any(|d| d.id == did))
            {
                return Err(AppError::new(
                    "Conflict",
                    "this vault already lists that device",
                ));
            }
            let ch = v.add_own_device(&device, &progress(emitter, base(vid, &device.name)))?;
            let secrets = sealed(&ch);
            s.record_reseal(vid, &device.name, secrets, v.policy().members.len(), &[]);
            Ok(DeviceVaultDto {
                vault_id: vid.to_string(),
                name: v.name().to_owned(),
                secrets,
                waiting: ch.waiting,
                error: None,
                state: None,
                recovery_set_by_revoked: false,
                limited: false,
            })
        })
        .await
    }

    /// Existing device (Add device, nearby): a pairing request received nearby, judged by the same
    /// `match_request` as a fetched one and held beside those `find_pairing` found, so Approve
    /// and its digest are unchanged (M3-R21). `None`: refused; `Some(None)`: already found with
    /// these bytes; `Some(Some(request))`: found now.
    pub(crate) fn receive_pairing(
        &self,
        long: &LongCode,
        name: &str,
        bytes: Vec<u8>,
    ) -> Option<Option<PairingRequestDto>> {
        self.with(|_| Ok(())).ok()?;
        let key = Arc::new(long.key().ok()?);
        let Found::Match(r) = pairing::match_request(name, &bytes, &key, self.pairings.now())
        else {
            return None;
        };
        let (id, dto, held) = found_request(long, &key, name, bytes, r).ok()?;
        let mut found = guard(&self.pairings.found);
        match found.get(&id) {
            // Found already (by a find, or an earlier nearby try): delivered, nothing new.
            Some(h) if h.bytes == held.bytes && h.name == held.name => Some(None),
            Some(_) => None,
            None => {
                found.insert(id, held);
                Some(Some(dto))
            }
        }
    }

    /// New device (Pair this device, nearby): the short code's channel password, its request with
    /// its long code (as it goes nearby), and how it asks for its approval after.
    pub(crate) fn outgoing_pairing(&self) -> Result<(nearby::Password, Vec<u8>, Vec<u8>)> {
        let m = guard(&self.pairings.mine);
        let m = m.as_ref().ok_or_else(|| AppError::not_found("pairing"))?;
        Ok((
            nearby::Password::pairing(&m.short)?,
            pairing::nearby_request(&m.long, &m.request, &m.bytes),
            pairing::nearby_poll(&pairing::digest(&m.bytes)),
        ))
    }

    /// Existing device: the pairing requests on the personal vault's remote that the long code
    /// `code` checks, with their compare words. Expired requests, junk, and approvals whose
    /// request is gone are deleted. Nothing is approved here. The short code is refused: a
    /// repository only ever holds what the long code keys (SS-R5).
    pub async fn find_pairing(
        self: &Arc<Self>,
        emitter: Arc<dyn Emitter>,
        code: String,
    ) -> Result<Vec<PairingRequestDto>> {
        let code = LongCode::parse(&code)?;
        let (pid, e) = blocking(self, |s| s.personal_remote()).await?;
        let signin = self.signin_of(&e).await?;
        let tell = emitter.clone();
        let ctx = self
            .transport(
                emitter,
                &e.url,
                &signin,
                e.ca_pem.clone(),
                true,
                &self.helper_slot(pid),
            )
            .await?;
        blocking(self, move |s| {
            let key = Arc::new(code.key()?);
            let remote = engine::remote(ctx, None);
            let mut store = history::open(&s.paths.vault)?;
            let refs = remote.fetch_refs(&mut *store, pairing::PAIRING_PREFIX)?;
            let t = s.pairings.now();
            let mut out = vec![];
            // Replaces what an earlier code found: its requests and key don't linger.
            let mut found = HashMap::new();
            for (name, bytes) in &refs {
                if name.ends_with("/approved") {
                    let req = name.trim_end_matches("/approved").to_owned() + "/request";
                    if !refs.iter().any(|(n, _)| *n == req) {
                        let _ = remote.delete_ref(name);
                    }
                    continue;
                }
                let f = match bytes {
                    Some(b) => pairing::match_request(name, b, &key, t),
                    None => Found::Delete,
                };
                match f {
                    Found::Match(r) => {
                        let bytes = bytes.clone().unwrap_or_default();
                        let (id, dto, held) = found_request(&code, &key, name, bytes, r)?;
                        out.push(dto);
                        found.insert(id, held);
                    }
                    Found::Delete => {
                        let _ = remote.delete_ref(name);
                        let _ = remote.delete_ref(&pairing::approved_ref(name));
                    }
                    Found::Ignore => {}
                }
            }
            let old = std::mem::replace(&mut *guard(&s.pairings.found), found);
            let now_found = guard(&s.pairings.found);
            for id in old.into_keys().filter(|id| !now_found.contains_key(id)) {
                tell.pairing(&PairingEvent::Withdrawn { request_id: id });
            }
            Ok(out)
        })
        .await
    }

    /// Approves the request `request_id` showing `digest` (what the user compared the words of).
    /// It is taken out first (a concurrent Approve finds none) and re-checked; the device is added
    /// to every vault the person belongs to (one commit each), each is pushed, and once the
    /// personal vault's push has landed the approval is written. If it can't be, the request is
    /// put back and Approve can be run again (vaults that have the device are left as they are).
    pub async fn approve_pairing(
        self: &Arc<Self>,
        emitter: Arc<dyn Emitter>,
        request_id: String,
        digest: String,
        confirm: bool,
    ) -> Result<PairingApprovedDto> {
        if !confirm {
            return Err(AppError::invalid("compare the words on both devices first"));
        }
        let held = guard(&self.pairings.found)
            .remove(&request_id)
            .ok_or_else(|| AppError::not_found("pairing request"))?;
        let put_back = |s: &AppState, h: Held| {
            guard(&s.pairings.found).insert(request_id.clone(), h);
        };
        if pairing::digest(&held.bytes) != digest {
            put_back(self, held);
            return Err(AppError::new(
                "Conflict",
                "this request changed since it was shown: look at it again",
            ));
        }
        // Expiry, checked again right before the commits.
        let time =
            match pairing::match_request(&held.name, &held.bytes, &held.key, self.pairings.now()) {
                Found::Match(r) if r.device == held.device => Some(r.time),
                _ => None,
            };
        let Some(time) = time else {
            emitter.pairing(&PairingEvent::Withdrawn { request_id });
            return Err(AppError::new(
                "Conflict",
                "this pairing request has expired: start again on the new device",
            ));
        };
        let deadline = time.saturating_add(pairing::EXPIRY_SECS);
        let device = held.device.clone();
        let em = emitter.clone();
        let added = self
            .each_vault(
                Arc::new(move |s, v, me| {
                    if s.pairings.now() >= deadline {
                        return Err(AppError::new(
                            "Conflict",
                            "this pairing request has expired: start again on the new device",
                        ));
                    }
                    if v.policy()
                        .member(me)
                        .is_some_and(|m| m.devices.iter().any(|d| d.id == device.id))
                    {
                        return Ok(Some((0, 0)));
                    }
                    let vid = v.id();
                    let ch =
                        v.add_own_device(&device, &progress(em.clone(), base(vid, &device.name)))?;
                    let secrets = sealed(&ch);
                    s.record_reseal(vid, &device.name, secrets, v.policy().members.len(), &[]);
                    Ok(Some((secrets, ch.waiting)))
                }),
                true,
            )
            .await;
        let mut vaults = match added {
            Ok(x) => x,
            Err(e) => {
                put_back(self, held);
                return Err(e);
            }
        };
        let (pid, has_repo) = blocking(self, |s| {
            Ok((
                s.with(|u| Ok(u.vaults.personal().id()))?,
                s.personal_remote().is_ok(),
            ))
        })
        .await?;
        let mut approved = false;
        for row in vaults.iter_mut().filter(|r| r.error.is_none()) {
            let Ok(id) = crate::state::parse_id(&row.vault_id) else {
                continue;
            };
            // Personal with no repository: its change stays here and goes in the first copy.
            if id == pid && !has_repo {
                continue;
            }
            let state = round(self, emitter.clone(), id, Op::SyncNow).await;
            if id == pid {
                approved = matches!(
                    state,
                    Ok(SyncStateDto::UpToDate | SyncStateDto::Conflicts { .. })
                ) && self.write_approval(emitter.clone(), &held).await.is_ok();
            }
            row.state = state.ok();
        }
        let (bytes, device, key) = (held.bytes.clone(), held.device.clone(), held.key.clone());
        let made = blocking(self, move |s| s.make_ready(&bytes, &device, &key)).await;
        let (file_until, file_error) = match made {
            Ok(t) => (Some(secs(t)), None),
            Err(e) => (None, Some(e.message)),
        };
        if !approved && file_until.is_none() {
            put_back(self, held);
        }
        Ok(PairingApprovedDto {
            vaults,
            approved,
            file_until,
            file_error,
        })
    }

    /// The approval for request `req` with the personal vault's first copy (SS-R5, SS-R9),
    /// encrypted to the new device's key, keyed by its long code and signed by this device, held
    /// for it to take nearby or to save as a file. Returns until when it is valid.
    fn make_ready(&self, req: &[u8], device: &PairDevice, key: &PairingKey) -> Result<i64> {
        let now = self.pairings.now();
        let expires = now.saturating_add(hopkeel_core::pairing_file::WINDOW_SECS);
        let to = device.recipient()?;
        let file = self.with(|u| {
            let v = u.vaults.personal();
            let store = history::open(&self.paths.vault)?;
            let tip = store
                .head()?
                .ok_or_else(|| AppError::not_found("the personal vault's history"))?;
            let pack = store.pack(&tip)?;
            Ok(hopkeel_core::pairing_file::make(
                key,
                req,
                &to,
                &*u.keys,
                &self.approver_name(u),
                v.id(),
                &tip,
                &pack,
                expires,
            )?)
        })?;
        let mut ready = guard(&self.pairings.ready);
        ready.retain(|_, r| r.expires > now);
        ready.insert(pairing::digest(req), Ready { file, expires });
        Ok(expires)
    }

    /// The name this device's vaults call it now (Rename), else the key store's.
    fn approver_name(&self, u: &Unlocked) -> String {
        let k = &u.keys;
        u.vaults
            .personal()
            .policy()
            .member(k.person())
            .and_then(|m| m.devices.iter().find(|d| d.id == k.device()))
            .map(|d| d.name.clone())
            .filter(|n| !n.is_empty())
            .unwrap_or_else(|| k.device_name().to_owned())
    }

    /// `…/<id>/approved` on the personal vault's remote: this device's name and fingerprint.
    async fn write_approval(self: &Arc<Self>, emitter: Arc<dyn Emitter>, h: &Held) -> Result<()> {
        let (pid, e) = blocking(self, |s| s.personal_remote()).await?;
        let signin = self.signin_of(&e).await?;
        let ctx = self
            .transport(
                emitter,
                &e.url,
                &signin,
                e.ca_pem.clone(),
                true,
                &self.helper_slot(pid),
            )
            .await?;
        let (name, req, key) = (h.name.clone(), h.bytes.clone(), h.key.clone());
        blocking(self, move |s| {
            let (me, fingerprint) = s.with(|u| {
                Ok((
                    s.approver_name(u),
                    u.keys.public_key().fingerprint(HashAlg::Sha256).to_string(),
                ))
            })?;
            let bytes = pairing::approval(&key, &req, &me, &fingerprint)?;
            let store = history::open(&s.paths.vault)?;
            Ok(engine::remote(ctx, None).push_ref(
                &*store,
                &pairing::approved_ref(&name),
                &bytes,
            )?)
        })
        .await
    }

    /// New device, from the start screen ("Pair this device"): makes this device's keys in memory
    /// (sealed under `passphrase`; no recovery key is made, ever) and its two codes (SS-R5): the
    /// short one to type nearby and the long one for the repository. Given the personal vault's
    /// repository (`form`), it clones it and pushes a pairing request checked by the long code;
    /// without one, the request only goes nearby. Nothing is written but the clone (a swept
    /// `pending-` directory) until paired.
    pub async fn start_pairing(
        self: &Arc<Self>,
        emitter: Arc<dyn Emitter>,
        passphrase: String,
        device_name: String,
        form: Option<AddVaultForm>,
    ) -> Result<PairingStartedDto> {
        let passphrase = SecretString::from(passphrase);
        super::vault::check_new_passphrase(&passphrase)?;
        let name = device_name.trim().to_owned();
        if name.is_empty() {
            return Err(AppError::invalid("device name is required"));
        }
        if self.app_status() != AppStatus::Setup {
            return Err(AppError::new(
                "Conflict",
                "Pair this device only on a new install: this one is already set up",
            ));
        }
        let form = form.map(check_form).transpose()?;
        if matches!(&form, Some((_, Signin::Identity(_), _))) {
            return Err(AppError::invalid(
                "a new device signs in with the ssh agent, a token or the credential helper",
            ));
        }
        // Host key confirms work before setup (the keys are held, see `hold_host_keys`).
        guard(&self.prompts).open = true;
        // scrypt (sealing the device key, the short code's key): on the blocking pool (RS-11).
        let (pending, code, short) = blocking(self, move |_| {
            #[cfg(test)]
            let p = PendingDevice::new_with_work_factor(&passphrase, &name, 1);
            #[cfg(not(test))]
            let p = PendingDevice::new(&passphrase, &name);
            let code = PairingCode::generate();
            let short = code.key()?;
            Ok((p?, code, short))
        })
        .await?;
        let long = LongCode::generate();
        let key = long.key()?;
        let (request, bytes) =
            pairing::request(&this_device(&pending)?, &key, self.pairings.now())?;
        let repo = match form {
            None => None,
            Some((url, signin, ca)) => {
                let helper = ApprovedSlot::default();
                let ctx = self
                    .transport(emitter, &url, &signin, ca.clone(), true, &helper)
                    .await?;
                let dir = self
                    .paths
                    .teams
                    .join(format!("pending-{}", EntityId::new()));
                let (d, me, name, b) = (
                    dir.clone(),
                    pending.public_key(),
                    request.clone(),
                    bytes.clone(),
                );
                let res = blocking(self, move |_| {
                    let remote = engine::remote(ctx, None);
                    let cloned = engine::clone_remote(&*remote, &d, Some(&me))?;
                    remote.push_ref(&*cloned.store, &name, &b)?;
                    Ok(cloned.vault)
                })
                .await;
                match res {
                    Ok(vault) => Some(Repo {
                        dir,
                        vault,
                        url,
                        signin,
                        ca,
                        helper,
                    }),
                    Err(e) => {
                        remove_under(&self.paths.teams, &dir);
                        return Err(e);
                    }
                }
            }
        };
        let expires = self.pairings.now().saturating_add(pairing::EXPIRY_SECS);
        let shown = code.shown();
        let qr = match hopkeel_core::crypto::qr_matrix(shown.expose_secret().as_bytes()) {
            Ok(q) => q,
            Err(e) => {
                if let Some(r) = &repo {
                    remove_under(&self.paths.teams, &r.dir);
                }
                return Err(e.into());
            }
        };
        let out = PairingStartedDto {
            code: shown.expose_secret().to_owned(),
            long_code: repo
                .is_some()
                .then(|| long.shown().expose_secret().to_owned()),
            qr_width: u32::try_from(qr.width).unwrap_or(0),
            qr_dark: qr.dark,
            words: pairing::words(&long, &bytes)
                .iter()
                .map(|w| (*w).to_owned())
                .collect(),
            expires: secs(expires),
        };
        let old = guard(&self.pairings.mine).replace(Mine {
            pending,
            repo,
            request,
            bytes,
            long,
            key: Arc::new(key),
            short: Arc::new(short),
            expires,
            approval: None,
            verified: None,
        });
        if let Some(m) = old {
            m.dirs().for_each(|d| remove_under(&self.paths.teams, d));
        }
        Ok(out)
    }

    /// New device: is the request approved yet? An approval that came nearby or in a pairing
    /// file (already verified) counts first; then one on the repository counts only if the long
    /// code's key checks it and it names exactly this request. Once the code expired it says
    /// so, but the keys stay for a pairing file saved in time (`Mine::keep_until`).
    pub async fn pairing_status(
        self: &Arc<Self>,
        emitter: Arc<dyn Emitter>,
    ) -> Result<PairingStatusDto> {
        let now = self.pairings.now();
        let (repo, request, bytes, key, expires) = {
            let m = guard(&self.pairings.mine);
            let m = m.as_ref().ok_or_else(|| AppError::not_found("pairing"))?;
            if let Some(v) = &m.verified {
                return Ok(PairingStatusDto::Approved {
                    name: v.approval.name.clone(),
                    fingerprint: v.approval.fingerprint.clone(),
                    until: secs(v.until),
                });
            }
            let repo = m.repo.as_ref().map(|r| {
                (
                    r.url.clone(),
                    r.signin.clone(),
                    r.ca.clone(),
                    r.helper.clone(),
                    r.dir.clone(),
                )
            });
            (
                repo,
                m.request.clone(),
                m.bytes.clone(),
                m.key.clone(),
                m.expires,
            )
        };
        if now >= expires {
            let gone = guard(&self.pairings.mine)
                .as_ref()
                .is_some_and(|m| now >= m.keep_until());
            if gone {
                self.drop_pairing(&request);
            }
            return Ok(PairingStatusDto::Expired);
        }
        let Some((url, signin, ca, helper, dir)) = repo else {
            return Ok(PairingStatusDto::Waiting);
        };
        let ctx = self
            .transport(emitter, &url, &signin, ca, true, &helper)
            .await?;
        let req = request.clone();
        let (approval, present) = blocking(self, move |_| {
            let mut store = history::open(&dir)?;
            let prefix = format!("{}/", req.trim_end_matches("/request"));
            let refs = engine::remote(ctx, None).fetch_refs(&mut *store, &prefix)?;
            let approved = pairing::approved_ref(&req);
            let approval = refs
                .iter()
                .find(|(n, _)| *n == approved)
                .and_then(|(_, b)| b.as_deref())
                .and_then(|b| pairing::read_approval(&key, &bytes, b));
            Ok((approval, refs.iter().any(|(n, _)| *n == req)))
        })
        .await?;
        let mut mine = guard(&self.pairings.mine);
        let Some(m) = mine.as_mut().filter(|m| m.request == request) else {
            return Err(AppError::not_found("pairing"));
        };
        Ok(match approval {
            Some(a) => {
                m.approval = Some(a.clone());
                PairingStatusDto::Approved {
                    name: a.name,
                    fingerprint: a.fingerprint,
                    until: secs(expires),
                }
            }
            None if !present => {
                drop(mine);
                self.drop_pairing(&request);
                PairingStatusDto::Expired
            }
            None => PairingStatusDto::Waiting,
        })
    }

    /// Expired or gone: the pairing ends and the device is back at the start screen.
    fn drop_pairing(&self, request: &str) {
        let mut mine = guard(&self.pairings.mine);
        if mine.as_ref().is_some_and(|m| m.request == request) {
            if let Some(m) = mine.take() {
                m.dirs().for_each(|d| remove_under(&self.paths.teams, d));
            }
            guard(&self.pairings.host_keys).clear();
        }
    }

    /// New device, after the user confirmed "Approved by <name> · <fingerprint>" matches that
    /// device's Settings › Devices. An approval that came nearby or in a pairing file was verified
    /// when it came (`verify_paired_history`); one on the repository is verified now, after a
    /// fetch. Either way nothing is written unless the history verifies from its anchor and the
    /// change adding this device is signed by exactly the confirmed key (else `PinMismatch`).
    /// Then this device's key store is written for that person with their recovery recipient (it
    /// never had one of its own), the copy becomes the personal vault, and the app is unlocked.
    /// Returns the team vaults the personal vault lists, to sign in to (M3-R13).
    pub async fn confirm_pairing(
        self: &Arc<Self>,
        emitter: Arc<dyn Emitter>,
        fingerprint: String,
        confirm: bool,
    ) -> Result<Vec<ListedVaultDto>> {
        if !confirm {
            return Err(AppError::invalid(
                "confirm the fingerprint matches the other device first",
            ));
        }
        let other = || AppError::new("Conflict", "that is not the fingerprint the approval shows");
        let copied = {
            let mut mine = guard(&self.pairings.mine);
            let m = mine
                .as_ref()
                .ok_or_else(|| AppError::not_found("pairing"))?;
            match &m.verified {
                Some(v) if v.approval.fingerprint != fingerprint => return Err(other()),
                Some(v) if self.pairings.now() >= v.until => {
                    return Err(AppError::new(
                        "Conflict",
                        "this approval has expired: show a new code and approve again",
                    ))
                }
                Some(_) => mine.take(),
                None => None,
            }
        };
        if let Some(m) = copied {
            let Some(v) = m.verified else {
                return Err(AppError::not_found("pairing"));
            };
            let vault = v.trust.vault;
            let (link, helper) = match m.repo {
                Some(r) => {
                    // The copy is that repository's history: its clone isn't needed.
                    remove_under(&self.paths.teams, &r.dir);
                    (Some((r.url, r.signin, r.ca)), Some(r.helper))
                }
                None => (None, None),
            };
            let pending = m.pending;
            blocking(self, move |s| {
                s.become_paired(v.dir, v.trust, v.person, &v.recovery, pending, link)
            })
            .await?;
            if let Some(h) = helper {
                guard(&self.helper_creds).insert(vault, h);
            }
            return blocking(self, |s| s.listed_team_vaults()).await;
        }
        let (dir, vault, url, signin, ca, helper, me, me_key) = {
            let m = guard(&self.pairings.mine);
            let m = m.as_ref().ok_or_else(|| AppError::not_found("pairing"))?;
            let not_yet = || AppError::new("Conflict", "not approved yet");
            match &m.approval {
                Some(a) if a.fingerprint == fingerprint => {}
                Some(_) => return Err(other()),
                None => return Err(not_yet()),
            }
            let r = m.repo.as_ref().ok_or_else(not_yet)?;
            (
                r.dir.clone(),
                r.vault,
                r.url.clone(),
                r.signin.clone(),
                r.ca.clone(),
                r.helper.clone(),
                m.pending.id(),
                m.pending.public_key(),
            )
        };
        let ctx = self
            .transport(emitter, &url, &signin, ca.clone(), true, &helper)
            .await?;
        let d = dir.clone();
        let approver = fingerprint.clone();
        let (trust, person, recovery) = blocking(self, move |_| {
            let mut store = history::open(&d)?;
            engine::remote(ctx, None).fetch(&mut *store)?;
            verify_paired_history(&mut *store, vault, me, &me_key, &approver)
        })
        .await?;
        let pending = guard(&self.pairings.mine)
            .take()
            .ok_or_else(|| AppError::not_found("pairing"))?
            .pending;
        blocking(self, move |s| {
            s.become_paired(
                dir,
                trust,
                person,
                &recovery,
                pending,
                Some((url, signin, ca)),
            )
        })
        .await?;
        guard(&self.helper_creds).insert(vault, helper);
        blocking(self, |s| s.listed_team_vaults()).await
    }

    /// Makes the verified copy at `dir` the personal vault and writes this device's key store for
    /// `person`, then unlocks. Only from the start screen. `link`: the personal vault's
    /// repository and its sign-in, when it has one (none: no registry entry, "Not backed up").
    /// If the key store can't be written, the copy is moved back and the device stays at the
    /// start screen.
    fn become_paired(
        &self,
        dir: PathBuf,
        trust: hopkeel_core::verify::TrustState,
        person: EntityId,
        recovery: &str,
        pending: PendingDevice,
        link: Option<(String, Signin, Option<String>)>,
    ) -> Result<()> {
        let _writer = guard(&self.key_file_lock);
        if self.app_status() != AppStatus::Setup {
            remove_under(&self.paths.teams, &dir);
            return Err(AppError::new("Conflict", "Hopkeel is already set up"));
        }
        let vid = trust.vault;
        // A vault a failed setup left behind is kept aside, and put back if this fails.
        let aside = self
            .paths
            .teams
            .join(format!("personal-before-pairing-{}", EntityId::new()));
        let had = self.paths.vault.exists();
        if had {
            std::fs::rename(&self.paths.vault, &aside)?;
        }
        let undo = |placed: bool| {
            remove_under(
                &self.paths.teams,
                if placed { &self.paths.vault } else { &dir },
            );
            if had {
                let _ = std::fs::rename(&aside, &self.paths.vault);
            }
            let _ = std::fs::remove_file(self.paths.trust.join(format!("{vid}.toml")));
            if let Ok(mut reg) = Registry::load(&self.paths.registry) {
                if reg.get(vid).is_some() {
                    reg.vaults.retain(|e| e.id != vid);
                    let _ = reg.save(&self.paths.registry);
                }
            }
        };
        if let Err(e) = std::fs::rename(&dir, &self.paths.vault) {
            undo(false);
            return Err(e.into());
        }
        // Trust and the registry entry first: `device.age` is the commit point. A token is sealed
        // into the vault, which needs the key store: its entry is written after.
        let entry = |auth: Auth| {
            link.as_ref().map(|(url, _, ca)| Entry {
                id: vid,
                path: self.paths.vault.clone(),
                url: url.clone(),
                auth,
                ca_pem: ca.clone(),
                paused: false,
                joining: None,
            })
        };
        let signin = link.as_ref().map(|(_, s, _)| s);
        let early = match signin {
            Some(Signin::Agent) => entry(Auth::Agent),
            Some(Signin::Identity(id)) => entry(Auth::Identity { id: *id }),
            Some(Signin::CredentialHelper) => entry(Auth::CredentialHelper),
            Some(Signin::Token(_)) | None => None,
        };
        let saved = trust
            .save(&self.paths.trust)
            .map_err(AppError::from)
            .and_then(|()| {
                if let Some(e) = early {
                    let mut reg = Registry::load(&self.paths.registry)?;
                    reg.vaults.retain(|e| e.id != vid);
                    reg.vaults.push(e);
                    reg.save(&self.paths.registry)?;
                }
                Ok(())
            });
        let new_keys = saved.and_then(|()| {
            Ok(KeyStore::create_paired(
                &self.paths.keys,
                pending,
                person,
                recovery,
            )?)
        });
        let new_keys = match new_keys {
            Ok(k) => k,
            Err(e) => {
                undo(true);
                return Err(e);
            }
        };
        self.reopen(Arc::new(new_keys))?;
        self.with(|u| {
            let keys = u.keys.clone();
            let o = u.vaults.get_mut(vid).ok_or_else(|| {
                AppError::new("Conflict", "the paired vault is not the personal one")
            })?;
            if let Some(Signin::Token(t)) = signin {
                let r = [keys.device_recipient(), keys.recovery_recipient()];
                let secret = o.vault.put_secret(t.clone(), &r)?.0;
                let mut reg = Registry::load(&self.paths.registry)?;
                reg.vaults.retain(|e| e.id != vid);
                reg.vaults.extend(entry(Auth::Token { secret }));
                reg.save(&self.paths.registry)?;
            }
            o.trust = Some(trust);
            Ok(())
        })?;
        // Host keys the user accepted while pairing: no second confirm after setup.
        let held = std::mem::take(&mut *guard(&self.pairings.host_keys));
        self.persist_host_keys(held)
    }

    /// Team vaults the personal vault lists (M3-R13) that are not on this computer.
    pub fn listed_team_vaults(&self) -> Result<Vec<ListedVaultDto>> {
        self.with(|u| {
            Ok(u.vaults
                .personal()
                .team_list()?
                .into_iter()
                .filter(|l| u.vaults.get(l.id).is_none())
                .map(|l| ListedVaultDto {
                    token_named: u.vaults.personal().token_of(&l.id).ok().flatten().is_some(),
                    id: l.id.to_string(),
                    name: l.name,
                    url: l.url,
                    auth_kind: l.auth_kind,
                    ca_pem: l.ca_pem,
                })
                .collect())
        })
    }

    /// New device: stops pairing; the request is deleted from the remote when it can be.
    pub async fn cancel_pairing(self: &Arc<Self>, emitter: Arc<dyn Emitter>) -> Result<()> {
        let Some(m) = guard(&self.pairings.mine).take() else {
            guard(&self.pairings.host_keys).clear();
            return Ok(());
        };
        if let Some(r) = &m.repo {
            if let Ok(ctx) = self
                .transport(emitter, &r.url, &r.signin, r.ca.clone(), false, &r.helper)
                .await
            {
                let name = m.request.clone();
                let _ = blocking(self, move |_| {
                    Ok(engine::remote(ctx, None).delete_ref(&name)?)
                })
                .await;
            }
        }
        m.dirs().for_each(|d| remove_under(&self.paths.teams, d));
        guard(&self.pairings.host_keys).clear();
        Ok(())
    }
}

/// The new device's checks on a personal vault's history fetched or copied into `store` (at
/// `INCOMING`), before anything of it is trusted: it verifies from its genesis anchor (that
/// signer is the pin, as for any trust setup), and the change adding this device (`me`, `me_key`)
/// is signed by exactly `approver`'s key, a device of the same person (`pairing::approved_in`).
/// Anything else is `PinMismatch`. Returns the trust to save, the person and their recovery
/// recipient.
pub(crate) fn verify_paired_history(
    store: &mut dyn history::VaultStore,
    vault: EntityId,
    me: EntityId,
    me_key: &ssh_key::PublicKey,
    approver: &str,
) -> Result<(hopkeel_core::verify::TrustState, EntityId, String)> {
    let pin_failed = |e: AppError| AppError::new("PinMismatch", e.message);
    let tip = store
        .get_ref(hopkeel_core::sync::INCOMING)?
        .ok_or_else(|| AppError::not_found("the personal vault"))?;
    let fu = hopkeel_core::verify::first_use(&*store, &tip, Some(me_key))?;
    // The genesis anchor's signer is the vault's pin, as for any trust setup.
    let anchor = fu.anchor_signer.clone().ok_or_else(|| {
        pin_failed(AppError::new(
            "Forbidden",
            "the vault's anchor names no device",
        ))
    })?;
    let mut trust = invite::pin_trust(vault, &fu, &anchor).map_err(|e| pin_failed(e.into()))?;
    let out = engine::checkout_trusted(store, &mut trust, false)?;
    let head = trust
        .trusted_head
        .clone()
        .filter(|_| out.state != SyncState::HistoryRewritten)
        .ok_or_else(|| {
            pin_failed(AppError::new(
                "Forbidden",
                "this vault's history doesn't verify from its anchor",
            ))
        })?;
    // The reverse check: added by exactly the device the user confirms.
    let (person, recovery) = pairing::approved_in(&*store, vault, &head, me, me_key, approver)
        .map_err(|e| pin_failed(e.into()))?;
    Ok((trust, person, recovery))
}

fn base(vault: EntityId, subject: &str) -> ReencryptEvent {
    ReencryptEvent {
        vault_id: vault.to_string(),
        subject: subject.to_owned(),
        secrets: 0,
        people: 0,
        rotate: vec![],
        queued: false,
        recovered: false,
        kept_aside: false,
        phase: ReencryptPhase::Running { done: 0, total: 0 },
    }
}

/// Secrets a device change re-encrypted.
fn sealed(ch: &DeviceChange) -> u32 {
    n32(ch
        .paths
        .iter()
        .filter(|p| p.starts_with(hopkeel_core::vault::paths::SECRETS_DIR))
        .count())
}

/// Makes a new recovery key for every vault this person belongs to; the key is shown once.
#[tauri::command]
#[specta::specta]
pub async fn regenerate_recovery(
    app: AppHandle,
    state: State<'_, Arc<AppState>>,
    confirm_pending: bool,
) -> Result<RegeneratedDto> {
    let emitter: Arc<dyn Emitter> = Arc::new(AppEmitter(app));
    state
        .inner()
        .regenerate_recovery(emitter, confirm_pending)
        .await
}

/// The vaults here still on the previous recovery key (a regenerate failed there).
#[tauri::command]
#[specta::specta]
pub async fn pending_recovery_updates(
    app: AppHandle,
    state: State<'_, Arc<AppState>>,
) -> Result<Vec<ListedVaultDto>> {
    let emitter: Arc<dyn Emitter> = Arc::new(AppEmitter(app));
    state.inner().pending_recovery_updates(emitter).await
}

/// Writes the current recovery key into a vault a regenerate missed (no new key).
#[tauri::command]
#[specta::specta]
pub async fn retry_recovery_update(
    app: AppHandle,
    state: State<'_, Arc<AppState>>,
    vault_id: String,
) -> Result<DeviceVaultDto> {
    let emitter: Arc<dyn Emitter> = Arc::new(AppEmitter(app));
    state.inner().retry_recovery_update(emitter, vault_id).await
}

#[tauri::command]
#[specta::specta]
pub async fn list_devices(state: State<'_, Arc<AppState>>) -> Result<Vec<DeviceDto>> {
    blocking(state.inner(), |s| s.list_devices()).await
}

#[tauri::command]
#[specta::specta]
pub async fn rename_device(
    state: State<'_, Arc<AppState>>,
    id: String,
    name: String,
) -> Result<Vec<DeviceVaultDto>> {
    state.rename_device(id, name).await
}

/// What revoking one of this person's devices would re-encrypt and what it could read, per vault.
/// Commits nothing.
#[tauri::command]
#[specta::specta]
pub async fn preview_revoke_device(
    state: State<'_, Arc<AppState>>,
    id: String,
) -> Result<RevokedDto> {
    blocking(state.inner(), move |s| s.preview_revoke_device(&id)).await
}

/// Revokes one of this person's devices (never this one); returns what to rotate.
#[tauri::command]
#[specta::specta]
pub async fn revoke_device(
    app: AppHandle,
    state: State<'_, Arc<AppState>>,
    id: String,
) -> Result<RevokedDto> {
    let emitter: Arc<dyn Emitter> = Arc::new(AppEmitter(app));
    state.revoke_device(emitter, id).await
}

/// New device, from the start screen: make device keys (no recovery key) and the two codes; with
/// the personal vault's repository (`form`), clone it and push the pairing request.
#[tauri::command]
#[specta::specta]
pub async fn start_pairing(
    app: AppHandle,
    state: State<'_, Arc<AppState>>,
    passphrase: String,
    device_name: String,
    form: Option<AddVaultForm>,
) -> Result<PairingStartedDto> {
    let emitter: Arc<dyn Emitter> = Arc::new(AppEmitter(app));
    state
        .start_pairing(emitter, passphrase, device_name, form)
        .await
}

#[tauri::command]
#[specta::specta]
pub async fn pairing_status(
    app: AppHandle,
    state: State<'_, Arc<AppState>>,
) -> Result<PairingStatusDto> {
    let emitter: Arc<dyn Emitter> = Arc::new(AppEmitter(app));
    state.pairing_status(emitter).await
}

/// New device: the user confirmed the approver's fingerprint; trust and become paired.
#[tauri::command]
#[specta::specta]
pub async fn confirm_pairing(
    app: AppHandle,
    state: State<'_, Arc<AppState>>,
    fingerprint: String,
    confirm: bool,
) -> Result<Vec<ListedVaultDto>> {
    let emitter: Arc<dyn Emitter> = Arc::new(AppEmitter(app));
    let s = state.inner();
    let listed = s.confirm_pairing(emitter, fingerprint, confirm).await?;
    // The personal vault came with its sign-in: ask once which account it is (R02).
    if let Ok(id) = blocking(s, |s| s.with(|u| Ok(u.vaults.personal().id()))).await {
        s.learn_account(id).await;
    }
    Ok(listed)
}

#[tauri::command]
#[specta::specta]
pub async fn cancel_pairing(app: AppHandle, state: State<'_, Arc<AppState>>) -> Result<()> {
    let emitter: Arc<dyn Emitter> = Arc::new(AppEmitter(app));
    state.cancel_pairing(emitter).await
}

/// Existing device: the requests the typed code checks, with their words.
#[tauri::command]
#[specta::specta]
pub async fn find_pairing(
    app: AppHandle,
    state: State<'_, Arc<AppState>>,
    code: String,
) -> Result<Vec<PairingRequestDto>> {
    let emitter: Arc<dyn Emitter> = Arc::new(AppEmitter(app));
    state.find_pairing(emitter, code).await
}

/// Existing device: approve the request whose words the user compared.
#[tauri::command]
#[specta::specta]
pub async fn approve_pairing(
    app: AppHandle,
    state: State<'_, Arc<AppState>>,
    request_id: String,
    digest: String,
    confirm: bool,
) -> Result<PairingApprovedDto> {
    let emitter: Arc<dyn Emitter> = Arc::new(AppEmitter(app));
    state
        .approve_pairing(emitter, request_id, digest, confirm)
        .await
}

#[tauri::command]
#[specta::specta]
pub async fn listed_team_vaults(state: State<'_, Arc<AppState>>) -> Result<Vec<ListedVaultDto>> {
    blocking(state.inner(), |s| s.listed_team_vaults()).await
}

/// Adds one of this person's devices to a vault that doesn't list it (an Approve missed it).
#[tauri::command]
#[specta::specta]
pub async fn add_my_device(
    app: AppHandle,
    state: State<'_, Arc<AppState>>,
    vault_id: String,
    device_id: String,
) -> Result<DeviceVaultDto> {
    let emitter: Arc<dyn Emitter> = Arc::new(AppEmitter(app));
    state.add_my_device(emitter, vault_id, device_id).await
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::commands::vault::AppStatus;
    use crate::commands::vaults::tests::{app, bare, emitter, form, host, send};
    use hopkeel_core::policy::Role;
    use secrecy::SecretString;

    fn git(dir: &std::path::Path, args: &[&str]) -> String {
        let out = std::process::Command::new("git")
            .arg("-C")
            .arg(dir)
            .args(args)
            .output()
            .unwrap();
        assert!(out.status.success(), "{out:?}");
        String::from_utf8(out.stdout).unwrap()
    }

    fn commits(dir: &std::path::Path) -> usize {
        git(dir, &["rev-list", "--count", "HEAD"])
            .trim()
            .parse()
            .unwrap()
    }

    fn keys(s: &AppState) -> Arc<KeyStore> {
        s.with(|u| Ok(u.keys.clone())).unwrap()
    }

    fn fp_of(s: &AppState) -> String {
        keys(s)
            .public_key()
            .fingerprint(HashAlg::Sha256)
            .to_string()
    }

    const PASS: &str = "correct horse battery";

    /// A fresh install at the start screen (nothing set up).
    fn fresh() -> (tempfile::TempDir, Arc<AppState>) {
        let (d, s) = crate::state::test_support::state();
        (d, Arc::new(s))
    }

    /// The pairing device's id and fingerprint, while it pairs.
    fn pending(s: &AppState) -> (EntityId, String) {
        let m = guard(&s.pairings.mine);
        let p = &m.as_ref().unwrap().pending;
        (
            p.id(),
            p.public_key().fingerprint(HashAlg::Sha256).to_string(),
        )
    }

    async fn start(s: &Arc<AppState>, url: &str) -> PairingStartedDto {
        s.start_pairing(emitter(), PASS.into(), "b-laptop".into(), Some(form(url)))
            .await
            .unwrap()
    }

    fn personal_id(s: &AppState) -> EntityId {
        s.with(|u| Ok(u.vaults.personal().id())).unwrap()
    }

    /// Ana with a synced personal vault holding one secret, and a team vault ("Platform"); a
    /// fresh install `b` beside her.
    struct World {
        _rp: tempfile::TempDir,
        _rt: tempfile::TempDir,
        purl: String,
        turl: String,
        a: Arc<AppState>,
        _da: tempfile::TempDir,
        tid: String,
        secret: EntityId,
        b: Arc<AppState>,
        _db: tempfile::TempDir,
        /// Ana's recovery key (text).
        rk: String,
    }

    async fn world() -> World {
        let (rp, purl) = bare();
        let (rt, turl) = bare();
        let (da, a) = crate::state::test_support::state();
        let rec = a.setup(PASS.into(), "test".into()).unwrap();
        let rk: String = serde_json::from_value(serde_json::to_value(&rec).unwrap()).unwrap();
        let a = Arc::new(a);
        a.set_personal_remote(emitter(), form(&purl)).await.unwrap();
        let secret = a
            .with(|u| {
                Ok(u.vaults
                    .personal_mut()
                    .put_secret(SecretString::from("pw-1"), &[])?
                    .0)
            })
            .unwrap();
        let t = a
            .create_team_vault(emitter(), "Platform".into(), form(&turl))
            .await
            .unwrap();
        round(&a, emitter(), personal_id(&a), Op::SyncNow)
            .await
            .unwrap();
        let (db, b) = fresh();
        World {
            _rp: rp,
            _rt: rt,
            purl,
            turl,
            a,
            _da: da,
            tid: t.id,
            secret,
            b,
            _db: db,
            rk,
        }
    }

    /// The new device's screen shows the code as a QR code too: exactly the code's modules.
    /// Board UsabilityTokenFollows 3: a team vault's access token the revoked device could open is
    /// listed as that vault's access token, never as "unused secret …".
    #[tokio::test]
    async fn a_revoke_lists_a_team_vaults_token_by_its_vault() {
        let w = world().await;
        paired(&w).await;
        let tid: EntityId = w.tid.parse().unwrap();
        let token =
            w.a.with(|u| {
                let r = [u.keys.device_recipient(), u.keys.recovery_recipient()];
                let p = u.vaults.personal_mut();
                let (t, _) = p.put_secret("tok".to_string().into(), &r)?;
                p.set_token_of(&tid, Some(&t))?;
                Ok(t)
            })
            .unwrap();
        let p =
            w.a.preview_revoke_device(&keys(&w.b).device().to_string())
                .unwrap();
        let item = p
            .rotate
            .iter()
            .find(|x| x.secret == token.to_string())
            .expect("listed");
        assert!(item.label.starts_with("Access token for "), "{item:?}");
        assert_eq!(item.kind, "access token");
        assert!(!serde_json::to_string(&p).unwrap().contains("\"tok\""));
    }

    /// Board UsabilityTokenFollows 3: revoking a device that could open a team vault's access token
    /// offers to replace it and notes it in the personal vault; the note syncs to the person's other
    /// device, shows in that vault's footer there, and a replace on that device ends it everywhere.
    /// The token's value is in no DTO.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_revoked_devices_token_note_syncs_and_a_replace_ends_it() {
        const TOKEN: &str = "glpat-revoke-note-value";
        let w = world().await;
        paired(&w).await;
        let tid: EntityId = w.tid.parse().unwrap();
        let pid = personal_id(&w.a);
        w.a.with(|u| {
            let r = [u.keys.device_recipient(), u.keys.recovery_recipient()];
            let p = u.vaults.personal_mut();
            let (t, _) = p.put_secret(TOKEN.to_string().into(), &r)?;
            p.set_token_of(&tid, Some(&t))?;
            Ok(())
        })
        .unwrap();
        round(&w.a, emitter(), pid, Op::SyncNow).await.unwrap();
        // b opens Platform too, signing in with the token the personal vault names (types none).
        round(&w.b, emitter(), pid, Op::SyncNow).await.unwrap();
        let mut f = form(&w.turl);
        f.auth = crate::commands::vaults::AuthDto::Token;
        w.b.add_team_vault(emitter(), f).await.unwrap();
        w.b.trust_first_use(w.tid.clone()).unwrap();
        // A third device, old-laptop, pairs; then Ana revokes it.
        let (_dc, c) = fresh();
        let started = c
            .start_pairing(
                emitter(),
                PASS.into(),
                "old-laptop".into(),
                Some(form(&w.purl)),
            )
            .await
            .unwrap();
        let req =
            w.a.find_pairing(emitter(), started.long_code.clone().unwrap())
                .await
                .unwrap()
                .remove(0);
        w.a.approve_pairing(emitter(), req.request_id, req.digest, true)
            .await
            .unwrap();
        let old = pending(&c).0;
        round(&w.b, emitter(), pid, Op::SyncNow).await.unwrap();
        let r = w.a.revoke_device(emitter(), old.to_string()).await.unwrap();
        assert_eq!(r.tokens.len(), 1, "{r:?}");
        assert_eq!(r.tokens[0].vault_id, w.tid);
        assert_eq!(r.tokens[0].name, "Platform");
        assert!(r.tokens[0].here);
        let json = serde_json::to_string(&r).unwrap();
        assert!(!json.contains(TOKEN));
        let note = |s: &AppState| {
            let all = s.list_vaults().unwrap();
            assert!(!serde_json::to_string(&all).unwrap().contains(TOKEN));
            all.into_iter()
                .find(|v| v.id == w.tid)
                .unwrap()
                .token_readable_by
        };
        let personal_conflicts = |s: &AppState| {
            s.list_vaults()
                .unwrap()
                .into_iter()
                .find(|v| v.id == pid.to_string())
                .unwrap()
                .conflicts
        };
        assert_eq!(note(&w.a), ["old-laptop"]);
        // Review 2026-12-07: before that syncs, b notes the same token for another revoked device
        // (as its own revoke would): two notes are two files, merged with no conflict.
        w.b.with(|u| {
            let p = u.vaults.personal_mut();
            let x = p.token_of(&tid)?.expect("named");
            p.put_token_note(&tid, &x, &EntityId::new(), "spare-pc")?;
            Ok(())
        })
        .unwrap();
        for s in [&w.a, &w.b, &w.a] {
            assert_eq!(
                round(s, emitter(), pid, Op::SyncNow).await.unwrap(),
                SyncStateDto::UpToDate
            );
        }
        assert_eq!(personal_conflicts(&w.a), 0);
        assert_eq!(personal_conflicts(&w.b), 0);
        // Synced: both devices show both.
        assert_eq!(note(&w.a), ["old-laptop", "spare-pc"]);
        assert_eq!(note(&w.b), ["old-laptop", "spare-pc"]);
        // Saving b's settings without a new token keeps them; a refused token names no value.
        let form_with = |token: Option<&str>| crate::commands::vaults::VaultSettingsForm {
            name: "Platform".into(),
            auth: crate::commands::vaults::AuthDto::Token,
            token: token.map(str::to_owned),
            ca_pem: None,
            paused: false,
        };
        w.b.put_vault_settings(w.tid.clone(), form_with(None))
            .unwrap();
        assert_eq!(note(&w.b), ["old-laptop", "spare-pc"], "kept token");
        let e =
            w.b.put_vault_settings(w.tid.clone(), form_with(Some("bad\u{7}token")))
                .unwrap_err();
        assert!(!format!("{e:?}").contains("bad\u{7}token"));
        assert_eq!(note(&w.b), ["old-laptop", "spare-pc"]);
        // b replaces the token it signs in with: gone on b, and on Ana's computer after a sync.
        w.b.put_vault_settings(w.tid.clone(), form_with(Some("glpat-new-value")))
            .unwrap();
        assert!(note(&w.b).is_empty());
        round(&w.b, emitter(), pid, Op::SyncNow).await.unwrap();
        round(&w.a, emitter(), pid, Op::SyncNow).await.unwrap();
        assert!(note(&w.a).is_empty());
    }

    #[tokio::test]
    async fn the_pairing_code_comes_with_its_qr_code() {
        let w = world().await;
        let started = start(&w.b, &w.purl).await;
        let qr = hopkeel_core::crypto::qr_matrix(started.code.as_bytes()).unwrap();
        assert_eq!(started.qr_width as usize, qr.width);
        assert_eq!(started.qr_dark, qr.dark);
        assert_eq!(started.qr_dark.len(), qr.width * qr.width);
    }

    /// `b` starts pairing; Ana types the code and finds the one request.
    async fn found(w: &World) -> (PairingStartedDto, PairingRequestDto) {
        let started = start(&w.b, &w.purl).await;
        let mut f =
            w.a.find_pairing(emitter(), started.long_code.clone().unwrap().to_lowercase())
                .await
                .unwrap();
        assert_eq!(f.len(), 1, "{f:?}");
        (started, f.remove(0))
    }

    /// Ana approves, `b` sees the approval and confirms it: paired.
    async fn paired(w: &World) -> Vec<ListedVaultDto> {
        let (_, req) = found(w).await;
        let done =
            w.a.approve_pairing(emitter(), req.request_id, req.digest, true)
                .await
                .unwrap();
        assert!(done.approved, "{done:?}");
        let PairingStatusDto::Approved { fingerprint, .. } =
            w.b.pairing_status(emitter()).await.unwrap()
        else {
            panic!("approved");
        };
        w.b.confirm_pairing(emitter(), fingerprint, true)
            .await
            .unwrap()
    }

    /// A conflict in the personal vault is with another of this person's devices: the flyover
    /// names that device ("b-laptop"), never "you".
    #[tokio::test(flavor = "multi_thread")]
    async fn a_personal_conflict_names_the_other_device() {
        let w = world().await;
        paired(&w).await;
        let pid = personal_id(&w.a);
        let host =
            w.a.save_host(crate::commands::vaults::tests::host(
                &pid.to_string(),
                "web",
            ))
            .unwrap();
        round(&w.a, emitter(), pid, Op::SyncNow).await.unwrap();
        round(&w.b, emitter(), pid, Op::SyncNow).await.unwrap();
        for (s, name) in [(&w.b, "b.example.com"), (&w.a, "a.example.com")] {
            let mut f = s.get_host(host.clone()).unwrap();
            f.hostname = name.into();
            s.save_host(f).unwrap();
        }
        round(&w.b, emitter(), pid, Op::SyncNow).await.unwrap();
        assert!(matches!(
            round(&w.a, emitter(), pid, Op::SyncNow).await.unwrap(),
            SyncStateDto::Conflicts { .. }
        ));
        let d =
            w.a.conflict_detail(&pid.to_string(), "hosts/web.toml")
                .unwrap();
        assert_eq!(
            (d.theirs_by.as_deref(), d.theirs_own),
            (Some("b-laptop"), true),
            "{d:?}"
        );
    }

    /// The bytes at a ref of bare remote `url`: the one file `push_ref` stored.
    fn ref_bytes(url: &str, name: &str) -> Vec<u8> {
        let dir = std::path::Path::new(url);
        let blob = git(dir, &["ls-tree", name]);
        let id = blob.split_whitespace().nth(2).unwrap().to_owned();
        std::process::Command::new("git")
            .arg("-C")
            .arg(dir)
            .args(["cat-file", "blob", &id])
            .output()
            .unwrap()
            .stdout
    }

    /// The new device sends nearby exactly what it pushed, with its long code; the existing
    /// device's Add device listener holds it as `find_pairing` would (same words, digest), and
    /// the Approve bound to that digest pairs it. A request its long code doesn't check, or a
    /// changed digest, is refused. Asked before Approve it says wait; after, it hands over the
    /// approval with the first copy.
    #[tokio::test(flavor = "multi_thread")]
    async fn nearby_join_and_pairing_payloads_equal_repo_path_payloads_pairing() {
        use hopkeel_core::nearby::Answer;
        let w = world().await;
        let started = start(&w.b, &w.purl).await;
        let (_pw, payload, poll) = w.b.outgoing_pairing().unwrap();
        let Some(pairing::Nearby::Request { name, bytes, .. }) = pairing::read_nearby(&payload)
        else {
            panic!("a request");
        };
        assert_eq!(
            bytes,
            ref_bytes(&w.purl, &name),
            "the repo path's exact bytes"
        );

        let rec = Arc::new(crate::state::test_support::RecordingEmitter::default());
        let mut listen = w.a.pairing_handler(rec.clone(), 1);
        // Another long code: it doesn't check this request.
        let forged = pairing::nearby_request(&LongCode::generate(), &name, &bytes);
        assert_eq!(listen(&forged), Answer::Refuse);
        assert_eq!(listen(b"junk"), Answer::Refuse);
        assert_eq!(listen(&payload), Answer::More(b"held".to_vec()));
        // Sent again: held, nothing new to tell.
        assert_eq!(listen(&payload), Answer::More(b"held".to_vec()));
        assert_eq!(listen(&poll), Answer::More(b"wait".to_vec()));
        let got: Vec<PairingRequestDto> = guard(&rec.nearby)
            .iter()
            .filter_map(|e| match &e.change {
                crate::commands::nearby::NearbyChange::Pairing { request } => Some(request.clone()),
                _ => None,
            })
            .collect();
        assert_eq!(got.len(), 1);
        let req = got[0].clone();
        assert_eq!(req.words, started.words);
        assert_eq!(req.digest, pairing::digest(&bytes));
        // The same as a find over the repo shows.
        let found =
            w.a.find_pairing(emitter(), started.long_code.clone().unwrap())
                .await
                .unwrap();
        assert_eq!(found.len(), 1);
        assert_eq!(
            (&found[0].request_id, &found[0].digest),
            (&req.request_id, &req.digest)
        );
        let e =
            w.a.approve_pairing(emitter(), req.request_id.clone(), "0".repeat(64), true)
                .await
                .unwrap_err();
        assert_eq!(e.kind, "Conflict");
        let done =
            w.a.approve_pairing(emitter(), req.request_id, req.digest, true)
                .await
                .unwrap();
        assert!(done.approved);
        assert!(done.file_until.is_some(), "{done:?}");
        let Answer::Done(file) = listen(&poll) else {
            panic!("the approval");
        };
        assert!(matches!(
            w.b.receive_approval(&file).unwrap(),
            super::super::pairing_file::PairingFileDto::Opened { .. }
        ));
        assert!(matches!(
            w.b.pairing_status(emitter()).await.unwrap(),
            PairingStatusDto::Approved { .. }
        ));
    }

    /// The new device and the existing one show the same words and the new device's name and key;
    /// Approve adds it everywhere and writes the approval; the new device confirms the approver's
    /// fingerprint, becomes Ana's, opens her secrets, and its own changes verify on Ana's device.
    #[tokio::test(flavor = "multi_thread")]
    async fn pairing_round_trip_over_bare_remote() {
        let w = world().await;
        let (started, req) = found(&w).await;
        assert_eq!((started.code.len(), &started.code[3..4]), (7, " "));
        assert_eq!(req.words, started.words, "both devices show the same words");
        assert_eq!(req.words.len(), 6);
        assert_eq!(req.fingerprint, pending(&w.b).1);
        assert_eq!(req.name, "b-laptop");
        assert_eq!(
            w.b.pairing_status(emitter()).await.unwrap(),
            PairingStatusDto::Waiting
        );
        let done =
            w.a.approve_pairing(emitter(), req.request_id, req.digest, true)
                .await
                .unwrap();
        assert!(done.approved);
        assert_eq!(done.vaults.len(), 2, "personal and Platform: {done:?}");
        assert!(done
            .vaults
            .iter()
            .all(|v| v.error.is_none() && matches!(v.state, Some(SyncStateDto::UpToDate))));
        let a_name = keys(&w.a).device_name().to_owned();
        assert_eq!(
            w.b.pairing_status(emitter()).await.unwrap(),
            PairingStatusDto::Approved {
                name: a_name,
                fingerprint: fp_of(&w.a),
                until: started.expires,
            }
        );
        let listed =
            w.b.confirm_pairing(emitter(), fp_of(&w.a), true)
                .await
                .unwrap();
        assert_eq!(listed.len(), 1);
        // This device is Ana's now: her person, her personal vault, her secrets.
        let (ka, kb) = (keys(&w.a), keys(&w.b));
        assert_eq!(kb.person(), ka.person());
        assert_eq!(
            kb.recovery_recipient().to_string(),
            ka.recovery_recipient().to_string()
        );
        assert_eq!(personal_id(&w.b), personal_id(&w.a));
        let pw =
            w.b.with(|u| Ok(u.vaults.personal().get_secret(w.secret, &u.keys)?))
                .unwrap();
        assert_eq!(pw.expose_secret(), "pw-1");
        // Both devices list both devices.
        assert_eq!(w.a.list_devices().unwrap().len(), 2);
        let mine = w.b.list_devices().unwrap();
        assert_eq!(mine.len(), 2);
        assert!(mine.iter().any(|d| d.this && d.fingerprint == fp_of(&w.b)));
        // A change on the new device syncs and verifies on Ana's.
        let pid = personal_id(&w.b);
        w.b.save_host(host(&pid.to_string(), "from-b")).unwrap();
        assert_eq!(
            round(&w.b, emitter(), pid, Op::SyncNow).await.unwrap(),
            SyncStateDto::UpToDate
        );
        assert_eq!(
            round(&w.a, emitter(), pid, Op::SyncNow).await.unwrap(),
            SyncStateDto::UpToDate
        );
        let labels =
            w.a.with(|u| {
                Ok(u.vaults
                    .personal()
                    .hosts()
                    .map(|(_, h)| h.label.clone())
                    .collect::<Vec<_>>())
            })
            .unwrap();
        assert!(labels.contains(&"from-b".to_string()), "{labels:?}");
        // Unlock again on the new device: the key store kept the person.
        drop(kb);
        w.b.lock().await.unwrap();
        w.b.unlock(PASS.into()).unwrap();
        assert_eq!(keys(&w.b).person(), ka.person());
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn paired_device_lists_team_vaults_from_personal_vault() {
        let w = world().await;
        let listed = paired(&w).await;
        assert_eq!(
            listed
                .iter()
                .map(|l| (l.id.as_str(), l.name.as_str()))
                .collect::<Vec<_>>(),
            [(w.tid.as_str(), "Platform")]
        );
        assert_eq!(listed, w.b.listed_team_vaults().unwrap());
        // On Ana's device the team vault is open, so nothing is listed to sign in to.
        assert!(w.a.listed_team_vaults().unwrap().is_empty());
    }

    /// The newly paired device adds the listed team vault without the trust prompt: its admins
    /// are the ones Ana's device recorded, apart from this person's own devices (pairing added
    /// the new one).
    #[tokio::test(flavor = "multi_thread")]
    async fn a_paired_device_adds_a_listed_team_vault_without_asking() {
        let w = world().await;
        paired(&w).await;
        let tid = crate::state::parse_id(&w.tid).unwrap();
        assert!(
            team_record(&w.b, tid).is_some(),
            "the record came with the personal vault"
        );
        let out =
            w.b.add_team_vault_checked(emitter(), form(&w.turl))
                .await
                .unwrap();
        assert!(
            matches!(out, crate::commands::vaults::AddTeamVaultDto::Added { ref vault, .. } if vault.id == w.tid),
            "{out:?}"
        );
        assert!(w.b.listed_team_vaults().unwrap().is_empty());
    }

    fn team_record(s: &AppState, tid: EntityId) -> Option<Vec<String>> {
        s.with(|u| Ok(u.vaults.personal().team_admins(tid)?))
            .unwrap()
            .map(|r| r.admins)
    }

    /// A key the team vault lists as one of this person's devices, but that the personal vault
    /// (signed by this person's devices) doesn't list, is a change: never a pass to auto-add.
    #[tokio::test(flavor = "multi_thread")]
    async fn an_own_device_the_personal_vault_does_not_list_is_a_change() {
        let w = world().await;
        paired(&w).await;
        let tid = crate::state::parse_id(&w.tid).unwrap();
        let stranger = ssh_key::PrivateKey::random(
            &mut ssh_key::rand_core::OsRng,
            ssh_key::Algorithm::Ed25519,
        )
        .unwrap();
        let person = keys(&w.a).person();
        w.a.with(|u| {
            let v = u.vaults.vault_mut(tid)?;
            let mut m = v.policy().member(person).unwrap().clone();
            let mut d = m.devices[0].clone();
            d.id = EntityId::new();
            d.name = "not mine".into();
            d.ssh = stranger.public_key().to_openssh().unwrap();
            m.devices.push(d);
            v.put_members(&m)?;
            Ok(())
        })
        .unwrap();
        assert_eq!(
            round(&w.a, emitter(), tid, Op::SyncNow).await.unwrap(),
            SyncStateDto::UpToDate
        );
        let out =
            w.b.add_team_vault_checked(emitter(), form(&w.turl))
                .await
                .unwrap();
        let crate::commands::vaults::AddTeamVaultDto::Trust(dto) = out else {
            panic!("added with a device the personal vault doesn't list: {out:?}");
        };
        let stranger_fp = stranger
            .public_key()
            .fingerprint(HashAlg::Sha256)
            .to_string();
        let crate::commands::vaults::AdminRecord::Changed { new_admins, .. } = &dto.recorded else {
            panic!("{:?}", dto.recorded);
        };
        // Only the stranger is new: B's own listed device isn't.
        assert_eq!(new_admins, &vec![stranger_fp]);
        assert!(dto.admins.iter().any(|a| a.device == "not mine"));
    }

    /// Pairing is an admin change the approving device verifies: its record follows, so the
    /// next device isn't told the admins changed.
    #[tokio::test(flavor = "multi_thread")]
    async fn the_record_follows_an_admin_change_the_device_verified() {
        let w = world().await;
        let tid = crate::state::parse_id(&w.tid).unwrap();
        assert_eq!(team_record(&w.a, tid), Some(vec![fp_of(&w.a)]));
        paired(&w).await;
        // The approval sent the change; the next round takes it back as verified.
        round(&w.a, emitter(), tid, Op::SyncNow).await.unwrap();
        let rec = team_record(&w.a, tid).unwrap();
        let mut both = vec![fp_of(&w.a), fp_of(&w.b)];
        both.sort();
        assert_eq!(rec, both);
    }

    /// A team vault added before records existed gets one from the next personal round.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_personal_round_backfills_a_missing_admin_record() {
        let w = world().await;
        let tid = crate::state::parse_id(&w.tid).unwrap();
        let before = team_record(&w.a, tid).expect("recorded at create");
        w.a.with(|u| Ok(u.vaults.personal_mut().remove_team_admins(tid)?))
            .unwrap();
        assert_eq!(team_record(&w.a, tid), None);
        let pid = personal_id(&w.a);
        assert_eq!(
            round(&w.a, emitter(), pid, Op::SyncNow).await.unwrap(),
            SyncStateDto::UpToDate
        );
        assert_eq!(team_record(&w.a, tid), Some(before));
    }

    /// Two devices backfill the same vault before either syncs: the admins file is the same bytes
    /// and each device names itself at its own path, so the personal vault merges cleanly.
    #[tokio::test(flavor = "multi_thread")]
    async fn two_devices_backfilling_at_once_merge_without_a_conflict() {
        let w = world().await;
        paired(&w).await;
        let tid = crate::state::parse_id(&w.tid).unwrap();
        let pid = personal_id(&w.a);
        w.b.add_team_vault_checked(emitter(), form(&w.turl))
            .await
            .unwrap();
        for s in [&w.a, &w.b, &w.a] {
            round(s, emitter(), pid, Op::SyncNow).await.unwrap();
            round(s, emitter(), tid, Op::SyncNow).await.unwrap();
        }
        // The record goes, as if the vault was added on an older build. A's round sends that,
        // then backfills (not yet sent); B's round takes it, then backfills too: both devices
        // now hold a record the other hasn't seen.
        w.a.with(|u| Ok(u.vaults.personal_mut().remove_team_admins(tid)?))
            .unwrap();
        for s in [&w.a, &w.b] {
            assert_eq!(
                round(s, emitter(), pid, Op::SyncNow).await.unwrap(),
                SyncStateDto::UpToDate
            );
        }
        let a = team_record(&w.a, tid).expect("A backfilled");
        assert_eq!(team_record(&w.b, tid), Some(a.clone()), "B backfilled");
        // Each sends its own: the merge has no conflict.
        for s in [&w.a, &w.b, &w.a] {
            let state = round(s, emitter(), pid, Op::SyncNow).await.unwrap();
            assert_eq!(state, SyncStateDto::UpToDate, "no conflict: {state:?}");
        }
        assert_eq!(team_record(&w.a, tid), Some(a.clone()));
        assert_eq!(team_record(&w.b, tid), Some(a));
        let name = |s: &AppState| {
            s.with(|u| Ok(u.vaults.personal().team_admins_added_on(tid)))
                .unwrap()
        };
        assert!(name(&w.a).is_some());
        assert_eq!(name(&w.a), name(&w.b), "every device names the same one");
    }

    /// Nothing is trusted before the user confirms exactly the fingerprint the approval shows.
    #[tokio::test(flavor = "multi_thread")]
    async fn new_device_requires_approver_fingerprint_confirm() {
        let w = world().await;
        let (_, req) = found(&w).await;
        assert_eq!(w.b.app_status(), AppStatus::Setup);
        let e =
            w.b.confirm_pairing(emitter(), fp_of(&w.a), true)
                .await
                .unwrap_err();
        assert_eq!(e.kind, "Conflict", "not approved yet: {e:?}");
        w.a.approve_pairing(emitter(), req.request_id, req.digest, true)
            .await
            .unwrap();
        let e =
            w.b.confirm_pairing(emitter(), fp_of(&w.a), false)
                .await
                .unwrap_err();
        assert_eq!(e.kind, "InvalidInput");
        let e =
            w.b.confirm_pairing(emitter(), fp_of(&w.a), true)
                .await
                .unwrap_err();
        assert_eq!(e.kind, "Conflict", "the approval was never shown: {e:?}");
        assert!(matches!(
            w.b.pairing_status(emitter()).await.unwrap(),
            PairingStatusDto::Approved { .. }
        ));
        let other = "SHA256:BBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBB";
        let e =
            w.b.confirm_pairing(emitter(), other.into(), true)
                .await
                .unwrap_err();
        assert_eq!(e.kind, "Conflict", "{e:?}");
        assert_eq!(
            w.b.app_status(),
            AppStatus::Setup,
            "nothing trusted or written"
        );
        w.b.confirm_pairing(emitter(), fp_of(&w.a), true)
            .await
            .unwrap();
        assert_eq!(personal_id(&w.b), personal_id(&w.a));
    }

    /// An approval the remote made (without the code) is never shown; nor one for another request.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_forged_approval_is_not_shown() {
        let w = world().await;
        let _ = found(&w).await;
        let request = guard(&w.b.pairings.mine).as_ref().unwrap().request.clone();
        let wrong = PairingCode::generate().key().unwrap();
        let bytes = pairing::approval(&wrong, b"x", "evil", &fp_of(&w.a)).unwrap();
        let ctx = hopkeel_core::sync::transport::TransportCtx {
            url: hopkeel_core::sync::transport::RemoteUrl::parse(&w.purl).unwrap(),
            ssh: None,
            https: None,
            rt: tokio::runtime::Handle::current(),
        };
        let dir = w.a.paths.vault.clone();
        tokio::task::spawn_blocking(move || {
            engine::remote(ctx, None)
                .push_ref(
                    &*history::open(&dir).unwrap(),
                    &pairing::approved_ref(&request),
                    &bytes,
                )
                .unwrap()
        })
        .await
        .unwrap();
        assert_eq!(
            w.b.pairing_status(emitter()).await.unwrap(),
            PairingStatusDto::Waiting
        );
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn approve_adds_device_to_every_vault_in_one_commit_each() {
        let w = world().await;
        let (_, req) = found(&w).await;
        let team_dir = w.a.paths.teams.join(&w.tid);
        let before = (commits(&w.a.paths.vault), commits(&team_dir));
        w.a.approve_pairing(emitter(), req.request_id, req.digest, true)
            .await
            .unwrap();
        assert_eq!(
            (commits(&w.a.paths.vault), commits(&team_dir)),
            (before.0 + 1, before.1 + 1)
        );
        let me = keys(&w.a).person();
        let b_dev = pending(&w.b).0;
        let tid = crate::state::parse_id(&w.tid).unwrap();
        for vid in [personal_id(&w.a), tid] {
            let has =
                w.a.with(|u| {
                    Ok(u.vaults
                        .vault(vid)?
                        .policy()
                        .member(me)
                        .is_some_and(|m| m.devices.iter().any(|d| d.id == b_dev)))
                })
                .unwrap();
            assert!(has, "{vid}");
        }
    }

    /// Approve carries the digest of the request the user compared: any other is refused.
    #[tokio::test(flavor = "multi_thread")]
    async fn approve_is_bound_to_the_request_the_user_compared() {
        let w = world().await;
        let (_, req) = found(&w).await;
        let before = commits(&w.a.paths.vault);
        let e =
            w.a.approve_pairing(emitter(), req.request_id.clone(), "00".repeat(32), true)
                .await
                .unwrap_err();
        assert_eq!(e.kind, "Conflict", "{e:?}");
        let e =
            w.a.approve_pairing(emitter(), req.request_id.clone(), req.digest.clone(), false)
                .await
                .unwrap_err();
        assert_eq!(e.kind, "InvalidInput");
        assert_eq!(commits(&w.a.paths.vault), before, "nothing committed");
        w.a.approve_pairing(emitter(), req.request_id, req.digest, true)
            .await
            .unwrap();
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn wrong_code_finds_nothing() {
        let w = world().await;
        let started = start(&w.b, &w.purl).await;
        let wrong = LongCode::generate().shown().expose_secret().to_owned();
        assert!(w.a.find_pairing(emitter(), wrong).await.unwrap().is_empty());
        // The short code never reaches the repository route (SS-R5): refused as no long code.
        let e = w.a.find_pairing(emitter(), started.code).await.unwrap_err();
        assert_eq!(e.kind, "InvalidInput", "{}", e.message);
        let e =
            w.a.approve_pairing(emitter(), "ab".repeat(16), "00".into(), true)
                .await
                .unwrap_err();
        assert_eq!(e.kind, "NotFound");
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn concurrent_approves_add_one_device() {
        let w = world().await;
        let (_, req) = found(&w).await;
        let before = commits(&w.a.paths.vault);
        let (a1, a2) = (w.a.clone(), w.a.clone());
        let (r1, r2) = (req.clone(), req);
        let (x, y) = tokio::join!(
            async move {
                a1.approve_pairing(emitter(), r1.request_id, r1.digest, true)
                    .await
            },
            async move {
                a2.approve_pairing(emitter(), r2.request_id, r2.digest, true)
                    .await
            }
        );
        assert_eq!(
            [x.is_ok(), y.is_ok()].iter().filter(|o| **o).count(),
            1,
            "{x:?} {y:?}"
        );
        assert_eq!(commits(&w.a.paths.vault), before + 1);
        assert_eq!(w.a.list_devices().unwrap().len(), 2);
    }

    /// Ben, a member (not an admin) of Ana's team vault, pairs a phone: it joins the team vault by
    /// the self-service rule, and Ana's device takes that change as verified.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_non_admin_member_pairs_a_device_into_a_team_vault() {
        let (_rt, turl) = bare();
        let (_rp, purl) = bare();
        let (_da, a) = app().await;
        let t = a
            .create_team_vault(emitter(), "Platform".into(), form(&turl))
            .await
            .unwrap();
        let tid = crate::state::parse_id(&t.id).unwrap();
        let (_db, ben) = app().await;
        let bundle = ben
            .with(|u| crate::commands::members::my_bundle(u))
            .unwrap();
        a.add_person_bundle(emitter(), tid, &bundle, Role::Member)
            .unwrap();
        // A prod host with a sealed variable: Ben may read it, but only an admin or a prod
        // editor may rewrite it.
        let db: crate::commands::hosts::HostForm = serde_json::from_value(serde_json::json!({
            "vault_id": t.id, "label": "db", "hostname": "db.example.com", "folder": ["prod"],
            "no_identity": false, "tags": [], "no_proxy": false,
            "env": {"DB_PW": {"value": "s3cret", "sealed": true, "keep": null, "unseal": false}},
        }))
        .unwrap();
        a.save_host(db).unwrap();
        send(&a, tid).await.unwrap();
        ben.add_team_vault(emitter(), form(&turl)).await.unwrap();
        ben.trust_first_use(t.id.clone()).unwrap();
        ben.set_personal_remote(emitter(), form(&purl))
            .await
            .unwrap();
        let (_dp, phone) = fresh();
        let started = start(&phone, &purl).await;
        let phone_dev = pending(&phone).0;
        let req = ben
            .find_pairing(emitter(), started.long_code.clone().unwrap())
            .await
            .unwrap()
            .remove(0);
        let done = ben
            .approve_pairing(emitter(), req.request_id, req.digest, true)
            .await
            .unwrap();
        assert!(done.approved);
        let team = done.vaults.iter().find(|v| v.vault_id == t.id).unwrap();
        assert_eq!(team.error, None);
        assert_eq!(
            team.waiting, 0,
            "a member re-seals every secret for the new device: {team:?}"
        );
        assert_eq!(team.state, Some(SyncStateDto::UpToDate), "{team:?}");
        // Ana's round takes Ben's change as verified (nothing waits for review).
        assert_eq!(
            round(&a, emitter(), tid, Op::SyncNow).await.unwrap(),
            SyncStateDto::UpToDate
        );
        let ben_row = a
            .list_members(&t.id)
            .unwrap()
            .members
            .into_iter()
            .find(|m| m.id == keys(&ben).person().to_string())
            .unwrap();
        assert_eq!(ben_row.devices, 2);
        // Ben revokes the phone: the same rule, and the push goes through.
        let r = ben
            .revoke_device(emitter(), phone_dev.to_string())
            .await
            .unwrap();
        let team = r.vaults.iter().find(|v| v.vault_id == t.id).unwrap();
        assert_eq!(team.waiting, 0, "{team:?}");
        assert_eq!(
            round(&ben, emitter(), tid, Op::SyncNow).await.unwrap(),
            SyncStateDto::UpToDate
        );
        assert_eq!(
            round(&a, emitter(), tid, Op::SyncNow).await.unwrap(),
            SyncStateDto::UpToDate
        );
        let ben_row = a
            .list_members(&t.id)
            .unwrap()
            .members
            .into_iter()
            .find(|m| m.id == keys(&ben).person().to_string())
            .unwrap();
        assert_eq!(ben_row.devices, 1);
    }

    /// Whether `who` can open every secret in team vault `tid` as `holder` has it.
    fn opens_all(holder: &AppState, tid: EntityId, who: &age::x25519::Identity) -> bool {
        let dir = holder
            .with(|u| Ok(u.vaults.get(tid).unwrap().path.join("secrets")))
            .unwrap();
        let mut any = false;
        for e in std::fs::read_dir(dir).unwrap().flatten() {
            any = true;
            let blob = std::fs::read(e.path()).unwrap();
            if hopkeel_core::crypto::secrets::open(&blob, who).is_err() {
                return false;
            }
        }
        any
    }

    /// Ana (admin) and Cara (a second admin) on "Platform"; Ben, a member who views prod/ (a
    /// prod host with a sealed variable only an admin or a prod editor may rewrite), pairs a
    /// phone, which can't open that secret yet.
    struct MemberWorld {
        _dirs: Vec<tempfile::TempDir>,
        a: Arc<AppState>,
        cara: Arc<AppState>,
        ben: Arc<AppState>,
        phone: Arc<AppState>,
        tid: EntityId,
    }

    async fn member_world() -> MemberWorld {
        let (_rt, turl) = bare();
        let (_rp, purl) = bare();
        let (_da, a) = app().await;
        let t = a
            .create_team_vault(emitter(), "Platform".into(), form(&turl))
            .await
            .unwrap();
        let tid = crate::state::parse_id(&t.id).unwrap();
        let (_dc, cara) = app().await;
        let cb = cara
            .with(|u| crate::commands::members::my_bundle(u))
            .unwrap();
        a.add_person_bundle(emitter(), tid, &cb, Role::Admin)
            .unwrap();
        let (_db, ben) = app().await;
        let bundle = ben
            .with(|u| crate::commands::members::my_bundle(u))
            .unwrap();
        a.add_person_bundle(emitter(), tid, &bundle, Role::Member)
            .unwrap();
        let db: crate::commands::hosts::HostForm = serde_json::from_value(serde_json::json!({
            "vault_id": t.id, "label": "db", "hostname": "db.example.com", "folder": ["prod"],
            "no_identity": false, "tags": [], "no_proxy": false,
            "env": {"DB_PW": {"value": "s3cret", "sealed": true, "keep": null, "unseal": false}},
        }))
        .unwrap();
        a.save_host(db).unwrap();
        send(&a, tid).await.unwrap();
        ben.add_team_vault(emitter(), form(&turl)).await.unwrap();
        ben.trust_first_use(t.id.clone()).unwrap();
        cara.add_team_vault(emitter(), form(&turl)).await.unwrap();
        cara.trust_first_use(t.id.clone()).unwrap();
        ben.set_personal_remote(emitter(), form(&purl))
            .await
            .unwrap();
        let (_dp, phone) = fresh();
        let started = start(&phone, &purl).await;
        let req = ben
            .find_pairing(emitter(), started.long_code.clone().unwrap())
            .await
            .unwrap()
            .remove(0);
        let done = ben
            .approve_pairing(emitter(), req.request_id, req.digest, true)
            .await
            .unwrap();
        assert!(done.approved);
        let PairingStatusDto::Approved { fingerprint, .. } =
            phone.pairing_status(emitter()).await.unwrap()
        else {
            panic!("approved");
        };
        phone
            .confirm_pairing(emitter(), fingerprint, true)
            .await
            .unwrap();
        MemberWorld {
            _dirs: vec![_rt, _rp, _da, _dc, _db, _dp],
            a,
            cara,
            ben,
            phone,
            tid,
        }
    }

    /// 15a C1 obligation: a member pairs a new device into a team vault (their viewer-only
    /// secret can't be re-sealed by them); after the admin's next round the new device opens it.
    /// The same for the member's new recovery key, and a revoked device stops opening it.
    #[tokio::test(flavor = "multi_thread")]
    async fn ask_before_sending_never_holds_the_automatic_reseal() {
        // Owner R2: "Ask before sending changes" holds Ana's own changes, but the re-seal for Ben's
        // new phone changes no value: it goes out in her background round, so the phone reads.
        let m = member_world().await;
        let (a, ben, phone, tid) = (m.a.clone(), m.ben.clone(), m.phone.clone(), m.tid);
        let phone_keys = keys(&phone);
        a.set_send_review(&tid.to_string(), true).unwrap();
        assert_eq!(
            round(&a, emitter(), tid, Op::Background).await.unwrap(),
            SyncStateDto::UpToDate
        );
        assert!(a.ready_to_send(&tid.to_string()).unwrap().is_empty());
        assert_eq!(
            round(&ben, emitter(), tid, Op::Background).await.unwrap(),
            SyncStateDto::UpToDate
        );
        assert!(opens_all(&ben, tid, phone_keys.device_identity()));
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn auto_reseal_after_incoming_device_add() {
        let m = member_world().await;
        let (a, ben, phone, tid) = (m.a.clone(), m.ben.clone(), m.phone.clone(), m.tid);
        let phone_keys = keys(&phone);
        assert!(
            !opens_all(&a, tid, phone_keys.device_identity()),
            "Ben could not re-seal the prod secret for his phone"
        );
        // Ana's next round (a background one) re-seals it in a follow-up change and pushes it.
        assert_eq!(
            round(&a, emitter(), tid, Op::Background).await.unwrap(),
            SyncStateDto::UpToDate
        );
        assert!(opens_all(&a, tid, phone_keys.device_identity()));
        assert_eq!(
            round(&ben, emitter(), tid, Op::SyncNow).await.unwrap(),
            SyncStateDto::UpToDate
        );
        assert!(opens_all(&ben, tid, phone_keys.device_identity()));
        // A second round finds nothing more to do.
        let before = git(
            &a.with(|u| Ok(u.vaults.get(tid).unwrap().path.clone()))
                .unwrap(),
            &["rev-parse", "HEAD"],
        );
        round(&a, emitter(), tid, Op::SyncNow).await.unwrap();
        let after = git(
            &a.with(|u| Ok(u.vaults.get(tid).unwrap().path.clone()))
                .unwrap(),
            &["rev-parse", "HEAD"],
        );
        assert_eq!(before, after, "nothing more to re-seal");
        // Ben makes a new recovery key: Ana's round re-seals the prod secret to it too.
        let regen = ben.regenerate_recovery(emitter(), false).await.unwrap();
        let text: String =
            serde_json::from_value(serde_json::to_value(&regen.recovery_key).unwrap()).unwrap();
        let new_rk =
            hopkeel_core::crypto::RecoveryKey::from_secret(&SecretString::from(text)).unwrap();
        round(&ben, emitter(), tid, Op::SyncNow).await.unwrap();
        assert!(!opens_all(&a, tid, new_rk.identity()));
        round(&a, emitter(), tid, Op::SyncNow).await.unwrap();
        assert!(opens_all(&a, tid, new_rk.identity()));
        // Ben's Revoke… confirm: every member re-encrypts everything.
        let p = ben
            .preview_revoke_device(&phone_keys.device().to_string())
            .unwrap();
        let row = |id: EntityId| {
            p.vaults
                .iter()
                .find(|v| v.vault_id == id.to_string())
                .unwrap()
        };
        assert!(!row(tid).limited, "{p:?}");
        assert!(!row(personal_id(&ben)).limited, "{p:?}");
        // Ben revokes the phone: after Ana's round the phone can't open the new version.
        ben.revoke_device(emitter(), phone_keys.device().to_string())
            .await
            .unwrap();
        round(&ben, emitter(), tid, Op::SyncNow).await.unwrap();
        round(&a, emitter(), tid, Op::SyncNow).await.unwrap();
        assert!(!opens_all(&a, tid, phone_keys.device_identity()));
        assert!(opens_all(&a, tid, keys(&ben).device_identity()));
    }

    /// Ana's laptop is lost: B (paired earlier) pushed a host meanwhile. A recovers on this
    /// computer with her recovery key, confirming B no longer works.
    async fn recovered(w: &World) {
        paired(w).await;
        let bp = personal_id(&w.b);
        w.b.save_host(host(&bp.to_string(), "from-b")).unwrap();
        assert_eq!(
            round(&w.b, emitter(), bp, Op::SyncNow).await.unwrap(),
            SyncStateDto::UpToDate
        );
        w.a.lock().await.unwrap();
        let e =
            w.a.recover_flow(
                emitter(),
                w.rk.clone(),
                "new passphrase!".into(),
                "a2".into(),
                false,
            )
            .await
            .unwrap_err();
        assert_eq!(e.kind, "OtherDevices", "B is listed");
        let r =
            w.a.recover_flow(
                emitter(),
                w.rk.clone(),
                "new passphrase!".into(),
                "a2".into(),
                true,
            )
            .await
            .unwrap();
        assert!(!r.remote_not_reached, "{r:?}");
    }

    /// Recovery fetches the trusted remote head first: B's pushed host is in the new history.
    /// Old devices see unrelated history once the user confirms the replace, and stop.
    #[tokio::test(flavor = "multi_thread")]
    async fn old_device_sees_unrelated_history_and_stops() {
        let w = world().await;
        recovered(&w).await;
        let pid = personal_id(&w.a);
        assert!(w
            .a
            .with(|u| Ok(u
                .vaults
                .personal()
                .hosts()
                .any(|(_, h)| h.label == "from-b")))
            .unwrap());
        // Only the new device is listed.
        assert_eq!(w.a.list_devices().unwrap().len(), 1);
        w.a.push_my_version(emitter(), &pid.to_string(), false)
            .await
            .unwrap_err();
        round(&w.a, emitter(), pid, Op::Background).await.unwrap();
        assert_eq!(
            w.a.push_my_version(emitter(), &pid.to_string(), true)
                .await
                .unwrap(),
            SyncStateDto::UpToDate
        );
        // B: the remote no longer descends from what it trusts.
        let before = git(&w.b.paths.vault, &["rev-parse", "HEAD"]);
        assert_eq!(
            round(&w.b, emitter(), pid, Op::SyncNow).await.unwrap(),
            SyncStateDto::HistoryRewritten
        );
        assert_eq!(
            git(&w.b.paths.vault, &["rev-parse", "HEAD"]),
            before,
            "nothing applied"
        );
        // It stops there: background rounds never touch the remote.
        let remote = git(std::path::Path::new(&w.purl), &["rev-parse", "main"]);
        assert_eq!(
            round(&w.b, emitter(), pid, Op::Background).await.unwrap(),
            SyncStateDto::HistoryRewritten
        );
        assert_eq!(
            git(std::path::Path::new(&w.purl), &["rev-parse", "main"]),
            remote
        );
    }

    /// recover → confirm replace → a fresh device pairs against the new genesis: it pins the new
    /// genesis signer through the reverse check, unchanged.
    #[tokio::test(flavor = "multi_thread")]
    async fn device_paired_after_recovery_trusts_the_new_genesis() {
        let w = world().await;
        recovered(&w).await;
        let pid = personal_id(&w.a);
        round(&w.a, emitter(), pid, Op::SyncNow).await.unwrap();
        w.a.push_my_version(emitter(), &pid.to_string(), true)
            .await
            .unwrap();
        let genesis = git(&w.a.paths.vault, &["rev-list", "--max-parents=0", "HEAD"]);
        let (_dc, c) = fresh();
        let started = start(&c, &w.purl).await;
        let req =
            w.a.find_pairing(emitter(), started.long_code.clone().unwrap())
                .await
                .unwrap()
                .remove(0);
        let done =
            w.a.approve_pairing(emitter(), req.request_id, req.digest, true)
                .await
                .unwrap();
        assert!(done.approved, "{done:?}");
        c.pairing_status(emitter()).await.unwrap();
        c.confirm_pairing(emitter(), fp_of(&w.a), true)
            .await
            .unwrap();
        assert_eq!(keys(&c).person(), keys(&w.a).person());
        assert_eq!(
            git(&c.paths.vault, &["rev-list", "--max-parents=0", "HEAD"]),
            genesis
        );
        let t = hopkeel_core::verify::TrustState::load(&c.paths.trust, pid).unwrap();
        assert_eq!(
            t.admins,
            vec![fp_of(&w.a)],
            "pinned on the new genesis signer"
        );
        let pw = c
            .with(|u| Ok(u.vaults.personal().get_secret(w.secret, &u.keys)?))
            .unwrap();
        assert_eq!(pw.expose_secret(), "pw-1");
    }

    /// The whole thing over local bare remotes: recover, confirm the replace, the team vault is
    /// read-only with the named reason, an admin-less person gets back in by pairing a new device.
    #[tokio::test(flavor = "multi_thread")]
    async fn recovery_round_trip_over_bare_remote() {
        let w = world().await;
        recovered(&w).await;
        let pid = personal_id(&w.a);
        let tid = crate::state::parse_id(&w.tid).unwrap();
        // Platform: Ana was its only admin, from the lost laptop and B. Read-only here, named.
        let row =
            w.a.list_vaults()
                .unwrap()
                .into_iter()
                .find(|v| v.id == w.tid)
                .unwrap();
        assert!(row.read_only);
        assert!(matches!(
            row.read_only_reason,
            Some(super::super::vaults::ReadOnlyReason::Recovered { .. })
        ));
        round(&w.a, emitter(), pid, Op::Background).await.unwrap();
        w.a.push_my_version(emitter(), &pid.to_string(), true)
            .await
            .unwrap();
        // The secret still opens; a fresh pair against the new genesis works end to end.
        let (_dc, c) = fresh();
        let started = start(&c, &w.purl).await;
        let req =
            w.a.find_pairing(emitter(), started.long_code.clone().unwrap())
                .await
                .unwrap()
                .remove(0);
        let done =
            w.a.approve_pairing(emitter(), req.request_id, req.digest, true)
                .await
                .unwrap();
        assert!(done.approved);
        // Platform is read-only here: its row says so (named), never a generic failure.
        let team = done.vaults.iter().find(|v| v.vault_id == w.tid).unwrap();
        assert_eq!(team.error.as_deref(), Some(super::super::vaults::RECOVERED));
        c.pairing_status(emitter()).await.unwrap();
        c.confirm_pairing(emitter(), fp_of(&w.a), true)
            .await
            .unwrap();
        // C's own change syncs and verifies on A.
        c.save_host(host(&pid.to_string(), "from-c")).unwrap();
        assert_eq!(
            round(&c, emitter(), pid, Op::SyncNow).await.unwrap(),
            SyncStateDto::UpToDate
        );
        assert_eq!(
            round(&w.a, emitter(), pid, Op::SyncNow).await.unwrap(),
            SyncStateDto::UpToDate
        );
        assert!(w
            .a
            .with(|u| Ok(u
                .vaults
                .personal()
                .hosts()
                .any(|(_, h)| h.label == "from-c")))
            .unwrap());
        let _ = tid;
    }

    /// regenerate_recovery: every vault gets the new key in one commit each; the key is returned
    /// once; the old one no longer recovers; another device adopts it with the change.
    #[tokio::test(flavor = "multi_thread")]
    async fn regenerate_recovery_updates_every_vault_and_returns_key_once() {
        let w = world().await;
        paired(&w).await;
        let pid = personal_id(&w.a);
        let tid = crate::state::parse_id(&w.tid).unwrap();
        let dir =
            w.a.with(|u| Ok(u.vaults.get(tid).unwrap().path.clone()))
                .unwrap();
        let (p0, t0) = (commits(&w.a.paths.vault), commits(&dir));
        let r = w.a.regenerate_recovery(emitter(), false).await.unwrap();
        let text: String =
            serde_json::from_value(serde_json::to_value(&r.recovery_key).unwrap()).unwrap();
        let new =
            hopkeel_core::crypto::RecoveryKey::from_secret(&SecretString::from(text)).unwrap();
        assert_eq!(r.vaults.len(), 2, "{:?}", r.vaults);
        assert!(r.vaults.iter().all(|v| v.error.is_none()), "{:?}", r.vaults);
        assert_eq!(commits(&w.a.paths.vault), p0 + 1, "one commit");
        assert_eq!(commits(&dir), t0 + 1, "one commit");
        let ka = keys(&w.a);
        assert_eq!(
            ka.recovery_recipient().to_string(),
            new.recipient().to_string()
        );
        assert_eq!(
            std::fs::read_to_string(w.a.paths.keys.join("recovery.pub")).unwrap(),
            new.recipient().to_string()
        );
        assert!(
            !w.a.paths.keys.join("recovery.pub.bak").exists(),
            "every vault updated"
        );
        // Every vault lists it, and the secrets open with it (and not with the old key).
        let old = hopkeel_core::crypto::RecoveryKey::from_secret(&SecretString::from(w.rk.clone()))
            .unwrap();
        w.a.with(|u| {
            for o in u.vaults.iter() {
                let m = o.vault.policy().member(ka.person()).unwrap();
                assert_eq!(m.recovery, new.recipient().to_string());
            }
            Ok(())
        })
        .unwrap();
        let blob =
            std::fs::read(w.a.paths.vault.join(format!("secrets/{}.age", w.secret))).unwrap();
        assert!(hopkeel_core::crypto::secrets::open(&blob, new.identity()).is_ok());
        assert!(hopkeel_core::crypto::secrets::open(&blob, old.identity()).is_err());
        // The person stays; a second key store (B) adopts the new key from the synced change.
        round(&w.a, emitter(), pid, Op::SyncNow).await.unwrap();
        round(&w.b, emitter(), pid, Op::SyncNow).await.unwrap();
        assert_eq!(keys(&w.b).person(), ka.person());
        assert_eq!(
            keys(&w.b).recovery_recipient().to_string(),
            new.recipient().to_string()
        );
        // The old key no longer recovers.
        w.a.lock().await.unwrap();
        let e =
            w.a.recover_flow(
                emitter(),
                w.rk.clone(),
                "new passphrase!".into(),
                "x".into(),
                true,
            )
            .await
            .unwrap_err();
        assert_eq!(e.kind, "WrongRecoveryKey");
    }

    /// The vaults took the new key; writing the key file then fails: the key is still returned
    /// (it is the only copy), and the next unlock adopts it from the personal vault.
    #[tokio::test(flavor = "multi_thread")]
    async fn regenerate_recovery_returns_the_key_when_the_key_file_fails() {
        let (_d, a) = app().await;
        a.hooks
            .fail_recovery_file
            .store(true, std::sync::atomic::Ordering::SeqCst);
        let r = a.regenerate_recovery(emitter(), false).await.unwrap();
        assert!(!r.key_file_saved);
        let text: String =
            serde_json::from_value(serde_json::to_value(&r.recovery_key).unwrap()).unwrap();
        let new =
            hopkeel_core::crypto::RecoveryKey::from_secret(&SecretString::from(text)).unwrap();
        assert_ne!(
            keys(&a).recovery_recipient().to_string(),
            new.recipient().to_string()
        );
        a.hooks
            .fail_recovery_file
            .store(false, std::sync::atomic::Ordering::SeqCst);
        a.lock().await.unwrap();
        a.unlock(PASS.into()).unwrap();
        assert_eq!(
            keys(&a).recovery_recipient().to_string(),
            new.recipient().to_string(),
            "adopted at unlock"
        );
        assert_eq!(
            std::fs::read_to_string(a.paths.keys.join("recovery.pub")).unwrap(),
            new.recipient().to_string()
        );
    }

    /// The lost device pushed after this computer last fetched, and recovery couldn't fetch: the
    /// replace is still pending (the remote's history shares the kept one), never automatic.
    #[tokio::test(flavor = "multi_thread")]
    async fn replace_pending_when_the_lost_device_pushed_after_the_last_fetch() {
        let w = world().await;
        paired(&w).await;
        let pid = personal_id(&w.a);
        w.a.lock().await.unwrap();
        w.b.save_host(host(&pid.to_string(), "late")).unwrap();
        round(&w.b, emitter(), pid, Op::SyncNow).await.unwrap();
        let remote = git(std::path::Path::new(&w.purl), &["rev-parse", "main"]);
        // No fetch (as offline).
        w.a.recover(w.rk.clone(), "new passphrase!".into(), "a2".into())
            .unwrap();
        assert_eq!(
            round(&w.a, emitter(), pid, Op::Background).await.unwrap(),
            SyncStateDto::HistoryRewritten
        );
        assert!(w.a.list_vaults().unwrap()[0].replace_remote);
        assert_eq!(
            git(std::path::Path::new(&w.purl), &["rev-parse", "main"]),
            remote
        );
    }

    /// B made a new recovery key while A was locked and unsynced. A's recovery with the old key
    /// can't open what B re-sealed: refused before anything is replaced; the new key isn't
    /// accepted here (A's recovery.pub is stale; owner ruling needed).
    #[tokio::test(flavor = "multi_thread")]
    async fn recovery_with_a_key_retired_elsewhere_changes_nothing() {
        let w = world().await;
        paired(&w).await;
        let pid = personal_id(&w.a);
        w.a.lock().await.unwrap();
        let r = w.b.regenerate_recovery(emitter(), false).await.unwrap();
        let text: String =
            serde_json::from_value(serde_json::to_value(&r.recovery_key).unwrap()).unwrap();
        round(&w.b, emitter(), pid, Op::SyncNow).await.unwrap();
        let before = std::fs::read(w.a.paths.keys.join("device.age")).unwrap();
        let e =
            w.a.recover_flow(
                emitter(),
                w.rk.clone(),
                "new passphrase!".into(),
                "a2".into(),
                true,
            )
            .await
            .unwrap_err();
        assert_eq!(e.kind, "RecoveryKeyReplaced", "{e:?}");
        assert_eq!(w.a.app_status(), AppStatus::Locked);
        assert_eq!(
            std::fs::read(w.a.paths.keys.join("device.age")).unwrap(),
            before
        );
        // The old passphrase still unlocks: nothing was replaced.
        w.a.unlock(PASS.into()).unwrap();
        w.a.lock().await.unwrap();
        // The new key (B's) is taken: the verified personal head lists it (Task 15r ruling 1).
        w.a.recover_flow(
            emitter(),
            text.clone(),
            "new passphrase!".into(),
            "a2".into(),
            true,
        )
        .await
        .unwrap();
        let new =
            hopkeel_core::crypto::RecoveryKey::from_secret(&SecretString::from(text)).unwrap();
        assert_eq!(
            keys(&w.a).recovery_recipient().to_string(),
            new.recipient().to_string()
        );
        assert_eq!(keys(&w.a).person(), keys(&w.b).person(), "the person stays");
        let pw =
            w.a.with(|u| Ok(u.vaults.personal().get_secret(w.secret, &u.keys)?))
                .unwrap();
        assert_eq!(pw.expose_secret(), "pw-1");
    }

    /// A change to this person's recovery key made on another device is announced once, naming
    /// the device; one made here is not. Revoking the device that set the current key says so.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_recovery_key_changed_elsewhere_is_announced_and_flagged_at_revoke() {
        let w = world().await;
        paired(&w).await;
        let pid = personal_id(&w.a);
        w.b.regenerate_recovery(emitter(), false).await.unwrap();
        round(&w.b, emitter(), pid, Op::SyncNow).await.unwrap();
        let cap = Arc::new(crate::state::test_support::RecordingEmitter::default());
        round(&w.a, cap.clone(), pid, Op::Background).await.unwrap();
        let got = guard(&cap.recovery_changed).clone();
        assert_eq!(got.len(), 1, "{got:?}");
        assert_eq!(got[0].device_name, "b-laptop");
        assert_eq!(got[0].fingerprint, fp_of(&w.b));
        assert_eq!(
            got[0].message,
            format!(
                "Your recovery key was changed by b-laptop \u{b7} {}. If that wasn't you, revoke that device and make a new recovery key.",
                fp_of(&w.b)
            )
        );
        // Shown once: the next round applies nothing new.
        let cap2 = Arc::new(crate::state::test_support::RecordingEmitter::default());
        round(&w.a, cap2.clone(), pid, Op::SyncNow).await.unwrap();
        assert!(guard(&cap2.recovery_changed).is_empty());
        // Revoking B: flagged where B set the current key (the personal vault; Platform isn't on
        // B's computer, so B never changed it there).
        let r =
            w.a.revoke_device(emitter(), keys(&w.b).device().to_string())
                .await
                .unwrap();
        assert!(!r.vaults.is_empty());
        let flag = |name: &str| {
            r.vaults
                .iter()
                .find(|v| v.name == name)
                .is_some_and(|v| v.recovery_set_by_revoked)
        };
        assert!(flag("personal"), "{:?}", r.vaults);
        assert!(!flag("Platform"), "{:?}", r.vaults);
        // A adopted B's key; Platform (not on B's computer) still has the old one: pending.
        let pending = w.a.pending_recovery_updates(emitter()).await.unwrap();
        assert_eq!(pending.len(), 1);
        assert_eq!(pending[0].name, "Platform");
        // A key A sets itself: A's own round announces nothing.
        w.a.regenerate_recovery(emitter(), true).await.unwrap();
        let cap3 = Arc::new(crate::state::test_support::RecordingEmitter::default());
        round(&w.a, cap3.clone(), pid, Op::SyncNow).await.unwrap();
        assert!(guard(&cap3.recovery_changed).is_empty());
    }

    /// After the recovered device replaced the remote, an old device can push the old history
    /// back only behind its own confirm; the recovered device then refuses it, naming why.
    #[tokio::test(flavor = "multi_thread")]
    async fn the_recovered_device_refuses_an_old_history_naming_why() {
        let w = world().await;
        recovered(&w).await;
        let pid = personal_id(&w.a);
        round(&w.a, emitter(), pid, Op::Background).await.unwrap();
        w.a.push_my_version(emitter(), &pid.to_string(), true)
            .await
            .unwrap();
        round(&w.b, emitter(), pid, Op::SyncNow).await.unwrap();
        w.b.push_my_version(emitter(), &pid.to_string(), true)
            .await
            .unwrap();
        let cap = Arc::new(crate::state::test_support::RecordingEmitter::default());
        assert_eq!(
            round(&w.a, cap.clone(), pid, Op::Background).await.unwrap(),
            SyncStateDto::HistoryRewritten
        );
        let ev = guard(&cap.sync).last().cloned().unwrap();
        assert!(
            ev.detail.contains(super::super::vaults::UNRELATED),
            "{}",
            ev.detail
        );
    }

    /// regenerate_recovery missed vaults (simulated: the key store moved on): they are listed,
    /// another regenerate warns first, and retry writes the current key with no new one.
    #[tokio::test(flavor = "multi_thread")]
    async fn retry_recovery_update_writes_the_current_key_and_regenerate_warns_first() {
        let w = world().await;
        let tid = crate::state::parse_id(&w.tid).unwrap();
        assert!(w
            .a
            .pending_recovery_updates(emitter())
            .await
            .unwrap()
            .is_empty());
        let old = keys(&w.a).recovery_recipient();
        let r = w.a.regenerate_recovery(emitter(), false).await.unwrap();
        let text: String =
            serde_json::from_value(serde_json::to_value(&r.recovery_key).unwrap()).unwrap();
        let current =
            hopkeel_core::crypto::RecoveryKey::from_secret(&SecretString::from(text)).unwrap();
        // As if Platform had missed it: it still names the old key (set by this device).
        w.a.with(|u| {
            u.vaults
                .vault_mut(tid)?
                .change_own_recovery(&old, &|_, _| {})?;
            Ok(())
        })
        .unwrap();
        let pending = w.a.pending_recovery_updates(emitter()).await.unwrap();
        assert_eq!(pending.len(), 1, "{pending:?}");
        assert_eq!(pending[0].name, "Platform");
        let e =
            w.a.regenerate_recovery(emitter(), false)
                .await
                .err()
                .unwrap();
        assert_eq!(e.kind, "PendingRecoveryUpdate");
        assert!(e.message.contains("Platform"), "{}", e.message);
        for v in &pending {
            let row =
                w.a.retry_recovery_update(emitter(), v.id.clone())
                    .await
                    .unwrap();
            assert!(row.error.is_none());
        }
        assert!(w
            .a
            .pending_recovery_updates(emitter())
            .await
            .unwrap()
            .is_empty());
        assert!(!w.a.paths.keys.join("recovery.pub.bak").exists());
        w.a.with(|u| {
            let o = u.vaults.get(tid).unwrap();
            assert_eq!(
                o.vault.policy().member(u.keys.person()).unwrap().recovery,
                current.recipient().to_string()
            );
            Ok(())
        })
        .unwrap();
        assert_eq!(
            w.a.retry_recovery_update(emitter(), w.tid.clone())
                .await
                .unwrap_err()
                .kind,
            "Conflict"
        );
        // With nothing pending, regenerate goes ahead.
        w.a.regenerate_recovery(emitter(), false).await.unwrap();
    }

    fn team_dir(s: &AppState, tid: EntityId) -> std::path::PathBuf {
        s.with(|u| Ok(u.vaults.get(tid).unwrap().path.clone()))
            .unwrap()
    }

    /// Nothing in the automatic re-seal fails a round: a damaged pending ref (pointing at a
    /// commit the clone lacks) is still an up-to-date round, and the re-seal still happens.
    #[tokio::test(flavor = "multi_thread")]
    async fn auto_reseal_errors_never_fail_the_round() {
        let m = member_world().await;
        let pk = keys(&m.phone);
        let dir = team_dir(&m.a, m.tid);
        std::fs::create_dir_all(dir.join(".git/refs/hopkeel")).unwrap();
        std::fs::write(
            dir.join(".git/refs/hopkeel/reseal-pending"),
            "1234567890123456789012345678901234567890\n",
        )
        .unwrap();
        assert_eq!(
            round(&m.a, emitter(), m.tid, Op::Background).await.unwrap(),
            SyncStateDto::UpToDate
        );
        round(&m.a, emitter(), m.tid, Op::Background).await.unwrap();
        assert!(opens_all(&m.a, m.tid, pk.device_identity()));
    }

    /// Two admins apply the same incoming device change: the first re-seals and pushes; the
    /// second finds nothing more to do (no commit of its own, no conflict).
    #[tokio::test(flavor = "multi_thread")]
    async fn two_admins_reseal_once() {
        let m = member_world().await;
        let pk = keys(&m.phone);
        round(&m.a, emitter(), m.tid, Op::Background).await.unwrap();
        assert_eq!(
            round(&m.cara, emitter(), m.tid, Op::Background)
                .await
                .unwrap(),
            SyncStateDto::UpToDate
        );
        assert!(opens_all(&m.cara, m.tid, pk.device_identity()));
        let (ca, an) = (team_dir(&m.cara, m.tid), team_dir(&m.a, m.tid));
        assert_eq!(
            git(&ca, &["rev-parse", "HEAD"]),
            git(&an, &["rev-parse", "HEAD"]),
            "Cara made no change of her own"
        );
        assert_eq!(
            round(&m.a, emitter(), m.tid, Op::SyncNow).await.unwrap(),
            SyncStateDto::UpToDate
        );
    }

    /// A regenerates K1→K2; B syncs Platform before its personal vault, still holding K1. B
    /// never lists Platform as pending and never writes K1 back: it adopts A's key.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_stale_device_never_writes_its_old_recovery_key_back() {
        let w = world().await;
        paired(&w).await;
        let (pid, tid) = (personal_id(&w.a), crate::state::parse_id(&w.tid).unwrap());
        w.b.add_team_vault(emitter(), form(&w.turl)).await.unwrap();
        w.b.trust_first_use(w.tid.clone()).unwrap();
        let k1 = keys(&w.b).recovery_recipient().to_string();
        let r = w.a.regenerate_recovery(emitter(), false).await.unwrap();
        let text: String =
            serde_json::from_value(serde_json::to_value(&r.recovery_key).unwrap()).unwrap();
        let k2 = hopkeel_core::crypto::RecoveryKey::from_secret(&SecretString::from(text))
            .unwrap()
            .recipient()
            .to_string();
        round(&w.a, emitter(), pid, Op::SyncNow).await.unwrap();
        round(&w.a, emitter(), tid, Op::SyncNow).await.unwrap();
        // B: Platform first; its key store still says K1.
        round(&w.b, emitter(), tid, Op::SyncNow).await.unwrap();
        assert_eq!(keys(&w.b).recovery_recipient().to_string(), k1);
        let pending = w.b.pending_recovery_updates(emitter()).await.unwrap();
        assert!(pending.is_empty(), "{pending:?}");
        assert_eq!(keys(&w.b).recovery_recipient().to_string(), k2, "adopted");
        let _ = w.b.retry_recovery_update(emitter(), w.tid.clone()).await;
        let listed =
            w.b.with(|u| {
                Ok(u.vaults
                    .get(tid)
                    .unwrap()
                    .vault
                    .policy()
                    .member(u.keys.person())
                    .unwrap()
                    .recovery
                    .clone())
            })
            .unwrap();
        assert_eq!(listed, k2, "K1 never written back");
    }

    /// The key set by another of this person's devices is theirs to adopt: while this device
    /// can't learn it (its personal vault not synced), retry refuses rather than push its own.
    #[tokio::test(flavor = "multi_thread")]
    async fn retry_refuses_a_key_another_own_device_set() {
        let w = world().await;
        paired(&w).await;
        let tid = crate::state::parse_id(&w.tid).unwrap();
        w.b.add_team_vault(emitter(), form(&w.turl)).await.unwrap();
        w.b.trust_first_use(w.tid.clone()).unwrap();
        w.a.regenerate_recovery(emitter(), false).await.unwrap();
        round(&w.a, emitter(), tid, Op::SyncNow).await.unwrap();
        round(&w.b, emitter(), tid, Op::SyncNow).await.unwrap();
        // A's personal change never reaches B (A didn't push its personal vault).
        let pending = w.b.pending_recovery_updates(emitter()).await.unwrap();
        assert!(pending.is_empty(), "{pending:?}");
        let e =
            w.b.retry_recovery_update(emitter(), w.tid.clone())
                .await
                .unwrap_err();
        assert_eq!(e.kind, "Conflict", "{e:?}");
    }

    /// A recovery key nothing lists may make recovery fetch (to look at the remote's verified
    /// head), but the tip it fetched never becomes `refs/hopkeel/incoming`.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_wrong_recovery_key_leaves_incoming_untouched() {
        let w = world().await;
        paired(&w).await;
        let pid = personal_id(&w.a);
        w.a.lock().await.unwrap();
        w.b.save_host(host(&pid.to_string(), "late")).unwrap();
        round(&w.b, emitter(), pid, Op::SyncNow).await.unwrap();
        let incoming = || git(&w.a.paths.vault, &["rev-parse", "refs/hopkeel/incoming"]);
        let before = incoming();
        let wrong = hopkeel_core::crypto::RecoveryKey::generate();
        let e =
            w.a.recover_flow(
                emitter(),
                wrong.display().expose_secret().to_owned(),
                "new passphrase!".into(),
                "a2".into(),
                true,
            )
            .await
            .unwrap_err();
        assert_eq!(e.kind, "WrongRecoveryKey");
        assert_eq!(incoming(), before);
        // The right key moves it, once proven.
        w.a.recover_flow(
            emitter(),
            w.rk.clone(),
            "new passphrase!".into(),
            "a2".into(),
            true,
        )
        .await
        .unwrap();
        assert_ne!(incoming(), before);
    }

    /// Without a personal remote to learn the current key from, a recovery key any other signer
    /// set (here an admin's Replace devices) is not this device's to replace: not pending, and
    /// retry refuses.
    #[tokio::test(flavor = "multi_thread")]
    async fn without_a_personal_sync_any_other_signer_counts_as_set_elsewhere() {
        let m = member_world().await;
        round(&m.a, emitter(), m.tid, Op::SyncNow).await.unwrap();
        // Ana replaces Ben's devices from a key file naming another recovery key (his devices
        // stay): Ben's key store still has his own.
        let mut b = m
            .ben
            .with(|u| crate::commands::members::my_bundle(u))
            .unwrap();
        b.recovery = hopkeel_core::crypto::RecoveryKey::generate()
            .recipient()
            .to_string();
        let d = tempfile::tempdir().unwrap();
        let file = d.path().join("ben.hopkeel-keys");
        std::fs::write(&file, b.to_toml().unwrap()).unwrap();
        let file = file.to_str().unwrap();
        let p =
            m.a.preview_replace_devices(&m.tid.to_string(), file)
                .unwrap();
        m.a.replace_devices(emitter(), &m.tid.to_string(), file, &p.digest)
            .unwrap();
        round(&m.a, emitter(), m.tid, Op::SyncNow).await.unwrap();
        round(&m.ben, emitter(), m.tid, Op::SyncNow).await.unwrap();
        // Ben's personal vault has a remote that can't be reached now.
        let pid = personal_id(&m.ben);
        let mut reg = crate::registry::Registry::load(&m.ben.paths.registry).unwrap();
        reg.get_mut(pid).unwrap().url = "/nonexistent/personal.git".into();
        reg.save(&m.ben.paths.registry).unwrap();
        let listed = m
            .ben
            .with(|u| {
                let v = &u.vaults.get(m.tid).unwrap().vault;
                Ok((
                    v.read_only(),
                    v.policy().member(u.keys.person()).unwrap().recovery.clone(),
                ))
            })
            .unwrap();
        assert_eq!(listed, (false, b.recovery.clone()), "the admin's key is in");
        assert_ne!(listed.1, keys(&m.ben).recovery_recipient().to_string());
        let pending = m.ben.pending_recovery_updates(emitter()).await.unwrap();
        assert!(pending.is_empty(), "{pending:?}");
        assert_eq!(
            m.ben
                .retry_recovery_update(emitter(), m.tid.to_string())
                .await
                .unwrap_err()
                .kind,
            "Conflict"
        );
    }

    /// A key file spelling Ben's keys in uppercase lands them canonical: no false "pending
    /// recovery update" on Ben's device.
    #[tokio::test(flavor = "multi_thread")]
    async fn an_uppercase_key_file_lands_canonical_keys() {
        let (_rt, turl) = bare();
        let (_rp, purl) = bare();
        let (_da, a) = app().await;
        let t = a
            .create_team_vault(emitter(), "Platform".into(), form(&turl))
            .await
            .unwrap();
        let (_db, ben) = app().await;
        ben.set_personal_remote(emitter(), form(&purl))
            .await
            .unwrap();
        let mut b = ben
            .with(|u| crate::commands::members::my_bundle(u))
            .unwrap();
        b.recovery = b.recovery.to_uppercase();
        b.devices[0].age = b.devices[0].age.to_uppercase();
        let d = tempfile::tempdir().unwrap();
        let file = d.path().join("ben.hopkeel-keys");
        std::fs::write(&file, b.to_toml().unwrap()).unwrap();
        a.add_person(
            emitter(),
            &t.id,
            file.to_str().unwrap(),
            crate::commands::members::MemberRole::Member,
        )
        .unwrap();
        let tid = crate::state::parse_id(&t.id).unwrap();
        round(&a, emitter(), tid, Op::SyncNow).await.unwrap();
        ben.add_team_vault(emitter(), form(&turl)).await.unwrap();
        ben.trust_first_use(t.id.clone()).unwrap();
        let listed = ben
            .with(|u| {
                let m = u
                    .vaults
                    .get(tid)
                    .unwrap()
                    .vault
                    .policy()
                    .member(u.keys.person())
                    .unwrap()
                    .clone();
                Ok((m.recovery, m.devices[0].age.clone()))
            })
            .unwrap();
        let k = keys(&ben);
        assert_eq!(
            listed,
            (
                k.recovery_recipient().to_string(),
                k.age_recipient().to_string()
            )
        );
        assert!(ben
            .pending_recovery_updates(emitter())
            .await
            .unwrap()
            .is_empty());
    }

    /// Any current device of the person may approve: Ben's laptop (itself paired from Ana's
    /// first device) approves a third device, which trusts it.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_second_device_approves() {
        let w = world().await;
        paired(&w).await;
        let (_dc, c) = fresh();
        let started = start(&c, &w.purl).await;
        let req =
            w.b.find_pairing(emitter(), started.long_code.clone().unwrap())
                .await
                .unwrap()
                .remove(0);
        let done =
            w.b.approve_pairing(emitter(), req.request_id, req.digest, true)
                .await
                .unwrap();
        assert!(done.approved, "{done:?}");
        assert_eq!(
            c.pairing_status(emitter()).await.unwrap(),
            PairingStatusDto::Approved {
                name: "b-laptop".into(),
                fingerprint: fp_of(&w.b),
                until: started.expires,
            }
        );
        c.confirm_pairing(emitter(), fp_of(&w.b), true)
            .await
            .unwrap();
        assert_eq!(keys(&c).person(), keys(&w.a).person());
        assert_eq!(personal_id(&c), personal_id(&w.a));
    }

    /// A paired device never makes a recovery key: nothing is written while it pairs, and it ends
    /// with the person's recovery recipient. Cancel returns it to the start screen.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_paired_device_never_makes_a_recovery_key() {
        let w = world().await;
        let rec = w.b.paths.keys.join("recovery.pub");
        let started = start(&w.b, &w.purl).await;
        assert_eq!(w.b.app_status(), AppStatus::Setup);
        assert!(!rec.exists() && !w.b.paths.keys.join("device.age").exists());
        w.b.cancel_pairing(emitter()).await.unwrap();
        assert_eq!(
            w.b.app_status(),
            AppStatus::Setup,
            "back to the start screen"
        );
        assert!(guard(&w.b.pairings.mine).is_none());
        assert!(w
            .a
            .find_pairing(emitter(), started.long_code.clone().unwrap())
            .await
            .unwrap()
            .is_empty());
        paired(&w).await;
        assert_eq!(w.b.app_status(), AppStatus::Unlocked);
        assert_eq!(
            std::fs::read_to_string(&rec).unwrap().trim(),
            keys(&w.a).recovery_recipient().to_string()
        );
        assert_eq!(
            keys(&w.b).recovery_recipient().to_string(),
            keys(&w.a).recovery_recipient().to_string()
        );
        // Pairing is refused once set up.
        let e =
            w.b.start_pairing(emitter(), PASS.into(), "x".into(), Some(form(&w.purl)))
                .await
                .err()
                .unwrap();
        assert_eq!(e.kind, "Conflict");
    }

    /// An expired request, and its approval, are deleted from the remote by the next find.
    #[tokio::test(flavor = "multi_thread")]
    async fn expired_request_is_deleted_by_find() {
        let w = world().await;
        let code = LongCode::generate();
        let key = code.key().unwrap();
        let dev = PendingDevice::new_with_work_factor(&SecretString::from("p"), "old", 1).unwrap();
        let (name, bytes) = pairing::request(
            &this_device(&dev).unwrap(),
            &key,
            i64::from(crate::sync_service::now_secs()) - 601,
        )
        .unwrap();
        let approved = pairing::approval(&key, &bytes, "x", &fp_of(&w.a)).unwrap();
        let ctx = hopkeel_core::sync::transport::TransportCtx {
            url: hopkeel_core::sync::transport::RemoteUrl::parse(&w.purl).unwrap(),
            ssh: None,
            https: None,
            rt: tokio::runtime::Handle::current(),
        };
        let dir = w.a.paths.vault.clone();
        tokio::task::spawn_blocking(move || {
            let r = engine::remote(ctx, None);
            let st = history::open(&dir).unwrap();
            r.push_ref(&*st, &name, &bytes).unwrap();
            r.push_ref(&*st, &pairing::approved_ref(&name), &approved)
                .unwrap();
        })
        .await
        .unwrap();
        let refs = || {
            git(
                std::path::Path::new(&w.purl),
                &["for-each-ref", "refs/hopkeel/pairing/"],
            )
        };
        assert_eq!(refs().lines().count(), 2);
        let shown = code.shown().expose_secret().to_owned();
        assert!(w.a.find_pairing(emitter(), shown).await.unwrap().is_empty());
        assert_eq!(refs(), "", "deleted");
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn cannot_revoke_this_device() {
        let (_d, a) = app().await;
        let me = keys(&a).device().to_string();
        let e = a.revoke_device(emitter(), me).await.unwrap_err();
        assert_eq!(
            (e.kind.as_str(), e.message.as_str()),
            ("Conflict", THIS_DEVICE)
        );
        let e = a
            .revoke_device(emitter(), EntityId::new().to_string())
            .await
            .unwrap_err();
        assert_eq!(e.kind, "NotFound");
    }

    /// Rename and revoke reach every vault, one commit each; revoke lists what to rotate, and the
    /// revoked device can't open anything sealed afterwards.
    #[tokio::test(flavor = "multi_thread")]
    async fn rename_and_revoke_reach_every_vault_and_lock_the_device_out() {
        let w = world().await;
        paired(&w).await;
        let b_dev = keys(&w.b).device();
        let team_dir = w.a.paths.teams.join(&w.tid);
        let before = (commits(&w.a.paths.vault), commits(&team_dir));
        let rows =
            w.a.rename_device(b_dev.to_string(), "Old phone".into())
                .await
                .unwrap();
        assert!(rows.iter().all(|r| r.error.is_none()), "{rows:?}");
        assert_eq!(
            (commits(&w.a.paths.vault), commits(&team_dir)),
            (before.0 + 1, before.1 + 1)
        );
        assert!(w
            .a
            .list_devices()
            .unwrap()
            .iter()
            .any(|d| d.name == "Old phone" && !d.this));
        // The confirm's preview: every vault, the counts and the rotation list; nothing changes.
        let heads = (commits(&w.a.paths.vault), commits(&team_dir));
        let p = w.a.preview_revoke_device(&b_dev.to_string()).unwrap();
        assert_eq!(p.vaults.len(), 2, "{p:?}");
        assert!(p.vaults.iter().all(|v| v.error.is_none()), "{p:?}");
        assert_eq!(
            p.vaults[0].secrets, 1,
            "the personal vault's one secret: {p:?}"
        );
        assert!(
            p.rotate.iter().any(|x| x.secret == w.secret.to_string()),
            "{p:?}"
        );
        assert_eq!(
            (commits(&w.a.paths.vault), commits(&team_dir)),
            heads,
            "a preview commits nothing"
        );
        let this = w.a.with(|u| Ok(u.keys.device().to_string())).unwrap();
        assert_eq!(
            w.a.preview_revoke_device(&this).unwrap_err().kind,
            "Conflict"
        );
        let r =
            w.a.revoke_device(emitter(), b_dev.to_string())
                .await
                .unwrap();
        assert_eq!(r.vaults.len(), 2, "{r:?}");
        let ids = |x: &RevokedDto| {
            x.rotate
                .iter()
                .map(|r| r.secret.clone())
                .collect::<Vec<_>>()
        };
        assert_eq!(
            ids(&p),
            ids(&r),
            "the preview lists what the revoke returns"
        );
        assert!(
            r.rotate.iter().any(|x| x.secret == w.secret.to_string()),
            "{r:?}"
        );
        assert_eq!(w.a.list_devices().unwrap().len(), 1);
        let kb = keys(&w.b);
        let open = |id: EntityId| {
            let blob = std::fs::read(w.a.paths.vault.join(format!("secrets/{id}.age"))).unwrap();
            hopkeel_core::crypto::secrets::open(&blob, kb.device_identity()).is_ok()
        };
        assert!(!open(w.secret), "re-sealed without it");
        let newer =
            w.a.with(|u| {
                Ok(u.vaults
                    .personal_mut()
                    .put_secret(SecretString::from("pw-2"), &[])?
                    .0)
            })
            .unwrap();
        assert!(!open(newer));
        let e =
            w.a.rename_device(b_dev.to_string(), "x".into())
                .await
                .unwrap_err();
        assert_eq!(e.kind, "NotFound");
    }

    /// Pushes `bytes` to ref `name` on the remote at `url` (what a git host can do).
    async fn push_raw(url: &str, store_dir: PathBuf, name: String, bytes: Vec<u8>) {
        let ctx = hopkeel_core::sync::transport::TransportCtx {
            url: hopkeel_core::sync::transport::RemoteUrl::parse(url).unwrap(),
            ssh: None,
            https: None,
            rt: tokio::runtime::Handle::current(),
        };
        tokio::task::spawn_blocking(move || {
            engine::remote(ctx, None)
                .push_ref(&*history::open(&store_dir).unwrap(), &name, &bytes)
                .unwrap()
        })
        .await
        .unwrap();
    }

    /// Lists a team vault in Ana's personal vault that is not on this computer.
    fn list_elsewhere(a: &AppState) -> String {
        let id = EntityId::new();
        a.with(|u| {
            let mut l = u.vaults.personal().team_list()?;
            l.push(hopkeel_core::vault::TeamListing {
                id,
                name: "Ops".into(),
                url: "ssh://git@git.example.com/ops.git".into(),
                auth_kind: "agent".into(),
                ca_pem: None,
            });
            u.vaults.personal_mut().put_team_list(&l)?;
            Ok(())
        })
        .unwrap();
        id.to_string()
    }

    /// The approval names a device that never added this one: the reverse check stops the new
    /// device, and nothing is written.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_failed_reverse_check_writes_nothing() {
        let w = world().await;
        let (_, req) = found(&w).await;
        w.a.approve_pairing(emitter(), req.request_id, req.digest, true)
            .await
            .unwrap();
        // The host holds the request; suppose it also learned the code: it rewrites the approval
        // to name its own key.
        let (key, bytes, request) = {
            let m = guard(&w.b.pairings.mine);
            let m = m.as_ref().unwrap();
            (m.key.clone(), m.bytes.clone(), m.request.clone())
        };
        let evil = PendingDevice::new_with_work_factor(&SecretString::from("p"), "evil", 1)
            .unwrap()
            .public_key()
            .fingerprint(HashAlg::Sha256)
            .to_string();
        let forged = pairing::approval(&key, &bytes, "work", &evil).unwrap();
        push_raw(
            &w.purl,
            w.a.paths.vault.clone(),
            pairing::approved_ref(&request),
            forged,
        )
        .await;
        assert!(matches!(
            w.b.pairing_status(emitter()).await.unwrap(),
            PairingStatusDto::Approved { fingerprint, .. } if fingerprint == evil
        ));
        let e =
            w.b.confirm_pairing(emitter(), evil, true)
                .await
                .unwrap_err();
        assert_eq!(e.kind, "PinMismatch", "{e:?}");
        assert_eq!(w.b.app_status(), AppStatus::Setup);
        assert!(!w.b.paths.vault.exists());
        assert!(!w.b.paths.registry.exists());
        assert_eq!(
            std::fs::read_dir(&w.b.paths.trust).map_or(0, |d| d.count()),
            0
        );
    }

    /// Approve waits for a vault that is out for a round, and reports a vault it can't reach
    /// (listed by the personal vault, not on this computer) as a row. `add_my_device` adds an own
    /// device to a vault that doesn't list it.
    #[tokio::test(flavor = "multi_thread")]
    async fn approve_reports_unreachable_vaults_and_add_my_device_retries() {
        let w = world().await;
        let ops = list_elsewhere(&w.a);
        let (_, req) = found(&w).await;
        let tid = crate::state::parse_id(&w.tid).unwrap();
        let busy = w.a.sync.begin(tid).unwrap();
        let release = tokio::spawn(async move {
            tokio::time::sleep(std::time::Duration::from_millis(300)).await;
            drop(busy);
        });
        let done =
            w.a.approve_pairing(emitter(), req.request_id, req.digest, true)
                .await
                .unwrap();
        release.await.unwrap();
        let row = |id: &str| done.vaults.iter().find(|v| v.vault_id == id).unwrap();
        assert_eq!(row(&w.tid).error, None, "waited for its round: {done:?}");
        assert!(row(&ops).error.is_some(), "{done:?}");
        // Revoke…'s preview covers the same vaults: the one not on this computer is a row too.
        let new_dev =
            w.a.list_devices()
                .unwrap()
                .into_iter()
                .find(|d| !d.this)
                .unwrap();
        let p = w.a.preview_revoke_device(&new_dev.id).unwrap();
        let prow = |id: &str| p.vaults.iter().find(|v| v.vault_id == id).unwrap();
        assert_eq!(prow(&ops).error, row(&ops).error, "{p:?}");
        assert_eq!(prow(&w.tid).error, None, "{p:?}");
        assert_eq!(row(&ops).name, "Ops");
        assert!(done.approved);
        let b_dev = pending(&w.b).0.to_string();
        // A new team vault of Ana's doesn't list the device; Settings › Devices adds it.
        let (_r2, url2) = bare();
        let v2 =
            w.a.create_team_vault(emitter(), "Ops2".into(), form(&url2))
                .await
                .unwrap();
        // Settings › Devices names the vault the device is missing from, and this device misses none.
        let missing = |s: &AppState, id: &str| {
            s.list_devices()
                .unwrap()
                .into_iter()
                .find(|d| d.id == id)
                .unwrap()
                .missing
                .into_iter()
                .map(|m| (m.vault_id, m.name))
                .collect::<Vec<_>>()
        };
        assert_eq!(
            missing(&w.a, &b_dev),
            vec![(v2.id.clone(), "Ops2".to_owned())]
        );
        let me =
            w.a.list_devices()
                .unwrap()
                .into_iter()
                .find(|d| d.this)
                .unwrap();
        assert!(me.missing.is_empty(), "{me:?}");
        let r =
            w.a.add_my_device(emitter(), v2.id.clone(), b_dev.clone())
                .await
                .unwrap();
        assert_eq!(r.error, None, "{r:?}");
        assert!(missing(&w.a, &b_dev).is_empty());
        let n =
            w.a.list_members(&v2.id)
                .unwrap()
                .members
                .into_iter()
                .find(|m| m.you)
                .unwrap()
                .devices;
        assert_eq!(n, 2);
        let e =
            w.a.add_my_device(emitter(), v2.id.clone(), b_dev)
                .await
                .unwrap_err();
        assert_eq!(e.kind, "Conflict");
        let e =
            w.a.add_my_device(emitter(), v2.id, EntityId::new().to_string())
                .await
                .unwrap_err();
        assert_eq!(e.kind, "NotFound");
    }

    /// Rename and revoke report every vault as a row; a vault they can't reach is a row with an
    /// error, and revoke still returns the merged rotation list.
    #[tokio::test(flavor = "multi_thread")]
    async fn rename_and_revoke_report_rows_and_keep_the_rotation_list_on_partial_failure() {
        let w = world().await;
        paired(&w).await;
        let ops = list_elsewhere(&w.a);
        let b_dev = keys(&w.b).device().to_string();
        let rows =
            w.a.rename_device(b_dev.clone(), "Old".into())
                .await
                .unwrap();
        let ops_row = rows.iter().find(|r| r.vault_id == ops).unwrap();
        assert!(ops_row.error.is_some());
        assert_eq!(
            rows.iter().filter(|r| r.error.is_none()).count(),
            2,
            "{rows:?}"
        );
        let r = w.a.revoke_device(emitter(), b_dev).await.unwrap();
        assert!(r
            .vaults
            .iter()
            .any(|v| v.vault_id == ops && v.error.is_some()));
        assert_eq!(r.vaults.iter().filter(|v| v.error.is_none()).count(), 2);
        assert!(r.rotate.iter().any(|x| x.secret == w.secret.to_string()));
    }

    /// A host key the user accepted before setup is held in memory, and saved into the personal
    /// vault when pairing completes (no second prompt after setup).
    #[tokio::test(flavor = "multi_thread")]
    async fn a_host_key_accepted_while_pairing_is_saved_into_the_personal_vault() {
        let w = world().await;
        let k = PendingDevice::new_with_work_factor(&SecretString::from("p"), "h", 1).unwrap();
        let entry = hopkeel_core::model::KnownHostEntry {
            id: EntityId::new(),
            slug: String::new(),
            host: "git.example.com".into(),
            port: 22,
            key_type: "ssh-ed25519".into(),
            public_key: k.public_key().to_openssh().unwrap(),
        };
        w.b.persist_host_keys(vec![entry]).unwrap();
        assert_eq!(
            guard(&w.b.pairings.host_keys).len(),
            1,
            "held, nothing written"
        );
        paired(&w).await;
        let saved =
            w.b.list_known_hosts()
                .unwrap()
                .iter()
                .any(|h| h.host == "git.example.com");
        assert!(saved);
        assert!(guard(&w.b.pairings.host_keys).is_empty());
    }

    /// The key store can't be written: the clone goes, a vault left by a failed setup is put
    /// back, and no trust or registry entry stays. The device is at the start screen.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_failed_key_store_write_rolls_the_pairing_back() {
        let w = world().await;
        std::fs::create_dir_all(&w.b.paths.vault).unwrap();
        std::fs::write(w.b.paths.vault.join("leftover"), b"x").unwrap();
        std::fs::create_dir_all(w.b.paths.keys.parent().unwrap()).unwrap();
        std::fs::write(&w.b.paths.keys, b"not a directory").unwrap();
        let (_, req) = found(&w).await;
        w.a.approve_pairing(emitter(), req.request_id, req.digest, true)
            .await
            .unwrap();
        let PairingStatusDto::Approved { fingerprint, .. } =
            w.b.pairing_status(emitter()).await.unwrap()
        else {
            panic!("approved");
        };
        assert!(w
            .b
            .confirm_pairing(emitter(), fingerprint, true)
            .await
            .is_err());
        assert_eq!(w.b.app_status(), AppStatus::Setup);
        assert!(w.b.paths.vault.join("leftover").exists(), "put back");
        assert!(
            !w.b.paths.vault.join(".hopkeel").exists(),
            "the clone is gone"
        );
        assert!(Registry::load(&w.b.paths.registry)
            .unwrap()
            .vaults
            .is_empty());
        assert_eq!(
            std::fs::read_dir(&w.b.paths.trust).map_or(0, |d| d.count()),
            0
        );
        let left = std::fs::read_dir(&w.b.paths.teams)
            .unwrap()
            .flatten()
            .filter(|e| e.file_name() != "personal")
            .count();
        assert_eq!(left, 0, "nothing else under vaults/");
    }

    /// Expiry is checked again right before the commits.
    #[tokio::test(flavor = "multi_thread")]
    async fn approve_refuses_a_request_that_expired_since_it_was_found() {
        let w = world().await;
        let (_, req) = found(&w).await;
        let before = commits(&w.a.paths.vault);
        w.a.pairings.skew.store(
            pairing::EXPIRY_SECS + 1,
            std::sync::atomic::Ordering::SeqCst,
        );
        let rec = Arc::new(crate::state::test_support::RecordingEmitter::default());
        let e =
            w.a.approve_pairing(rec.clone(), req.request_id.clone(), req.digest, true)
                .await
                .unwrap_err();
        assert_eq!(e.kind, "Conflict");
        assert!(e.message.contains("expired"), "{e:?}");
        assert_eq!(commits(&w.a.paths.vault), before);
        assert_eq!(
            guard(&rec.pairing).clone(),
            vec![PairingEvent::Withdrawn {
                request_id: req.request_id
            }]
        );
    }

    /// The approval names the approving device as its vaults call it now.
    #[tokio::test(flavor = "multi_thread")]
    async fn the_approval_uses_the_devices_current_name() {
        let w = world().await;
        let me = keys(&w.a).device().to_string();
        w.a.rename_device(me, "Work laptop".into()).await.unwrap();
        let (_, req) = found(&w).await;
        w.a.approve_pairing(emitter(), req.request_id, req.digest, true)
            .await
            .unwrap();
        assert!(matches!(
            w.b.pairing_status(emitter()).await.unwrap(),
            PairingStatusDto::Approved { name, .. } if name == "Work laptop"
        ));
    }

    /// A request shown before and gone at the next find is withdrawn.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_request_gone_from_the_remote_is_withdrawn() {
        let w = world().await;
        let (started, req) = found(&w).await;
        let name = format!("{}{}/request", pairing::PAIRING_PREFIX, req.request_id);
        git(std::path::Path::new(&w.purl), &["update-ref", "-d", &name]);
        let rec = Arc::new(crate::state::test_support::RecordingEmitter::default());
        assert!(w
            .a
            .find_pairing(rec.clone(), started.long_code.clone().unwrap())
            .await
            .unwrap()
            .is_empty());
        assert_eq!(
            guard(&rec.pairing).clone(),
            vec![PairingEvent::Withdrawn {
                request_id: req.request_id.clone()
            }]
        );
        let e =
            w.a.approve_pairing(emitter(), req.request_id, req.digest, true)
                .await
                .unwrap_err();
        assert_eq!(e.kind, "NotFound");
    }

    /// Before setup an ssh remote asks to confirm its host key once (`HOPKEEL_IT=1`): the key is
    /// held in memory, and the next dial doesn't ask again.
    #[tokio::test(flavor = "multi_thread")]
    async fn pre_setup_ssh_host_key_is_confirmed_once_and_held() {
        use crate::commands::session::tests::{live, AutoAnswer};
        if !live() {
            return;
        }
        let (_d, b) = fresh();
        let auto = Arc::new(AutoAnswer {
            pending: b.prompts.clone(),
            host_key_prompts: Default::default(),
        });
        let url = "ssh://git@127.0.0.1:2201/home/git/none.git";
        for _ in 0..2 {
            // No agent key the server takes: each start fails after the host key step.
            let _ = b
                .start_pairing(auto.clone(), PASS.into(), "b".into(), Some(form(url)))
                .await;
        }
        assert_eq!(
            auto.host_key_prompts
                .load(std::sync::atomic::Ordering::SeqCst),
            1
        );
        let held = guard(&b.pairings.host_keys).clone();
        assert!(
            held.iter().any(|h| h.host == "127.0.0.1" && h.port == 2201),
            "{held:?}"
        );
        assert_eq!(b.app_status(), AppStatus::Setup);
    }

    /// A vault this device can only read (written by a newer Hopkeel) is a row with an error,
    /// never skipped silently.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_read_only_vault_is_a_row_with_an_error() {
        let w = world().await;
        paired(&w).await;
        let meta = w.a.paths.teams.join(&w.tid).join(".hopkeel/vault.toml");
        let text = std::fs::read_to_string(&meta).unwrap();
        let line = text
            .lines()
            .find(|l| l.starts_with("format_version"))
            .unwrap()
            .to_owned();
        std::fs::write(&meta, text.replace(&line, "format_version = \"99.0\"")).unwrap();
        w.a.lock().await.unwrap();
        w.a.unlock(PASS.into()).unwrap();
        let rows =
            w.a.rename_device(keys(&w.b).device().to_string(), "Old".into())
                .await
                .unwrap();
        let team = rows.iter().find(|r| r.vault_id == w.tid).unwrap();
        assert!(team.error.is_some(), "{rows:?}");
        assert!(rows.iter().any(|r| r.error.is_none()), "{rows:?}");
        // Revoke…'s preview marks it the same way as the revoke would.
        let p =
            w.a.preview_revoke_device(&keys(&w.b).device().to_string())
                .unwrap();
        let team = p.vaults.iter().find(|r| r.vault_id == w.tid).unwrap();
        assert_eq!(
            team.error,
            rows.iter().find(|r| r.vault_id == w.tid).unwrap().error,
            "{p:?}"
        );
    }

    // ── Pairing with no repository (SS-R5, SS-R9) ──────────────────────────────────────────

    /// Ana set up with a personal vault holding one secret and no repository; `b` and `c` are
    /// fresh installs beside her.
    struct Apart {
        a: Arc<AppState>,
        _da: tempfile::TempDir,
        b: Arc<AppState>,
        _db: tempfile::TempDir,
        secret: EntityId,
    }

    async fn apart() -> Apart {
        let (da, a) = crate::state::test_support::state();
        a.setup(PASS.into(), "work-laptop".into()).unwrap();
        let a = Arc::new(a);
        let secret = a
            .with(|u| {
                Ok(u.vaults
                    .personal_mut()
                    .put_secret(SecretString::from("pw-1"), &[])?
                    .0)
            })
            .unwrap();
        let (db, b) = fresh();
        Apart {
            a,
            _da: da,
            b,
            _db: db,
            secret,
        }
    }

    /// `s` starts pairing with no repository.
    async fn start_apart(s: &Arc<AppState>) -> PairingStartedDto {
        s.start_pairing(emitter(), PASS.into(), "home-pc".into(), None)
            .await
            .unwrap()
    }

    /// Ana's Add device receives `s`'s request (as it does nearby) and approves it: the
    /// approval waits for `s`. Returns the request's digest.
    async fn approve_apart(a: &Arc<AppState>, s: &Arc<AppState>) -> PairingApprovedDto {
        use hopkeel_core::nearby::Answer;
        let (_, payload, _) = s.outgoing_pairing().unwrap();
        let rec = Arc::new(crate::state::test_support::RecordingEmitter::default());
        let mut listen = a.pairing_handler(rec.clone(), 1);
        assert_eq!(listen(&payload), Answer::More(b"held".to_vec()));
        let req = guard(&rec.nearby)
            .iter()
            .find_map(|e| match &e.change {
                crate::commands::nearby::NearbyChange::Pairing { request } => Some(request.clone()),
                _ => None,
            })
            .unwrap();
        a.approve_pairing(emitter(), req.request_id, req.digest, true)
            .await
            .unwrap()
    }

    fn digest_of(s: &AppState) -> String {
        pairing::digest(&guard(&s.pairings.mine).as_ref().unwrap().bytes)
    }

    /// Paired, `b` is Ana's: her person, her personal vault, her secret, and no repository.
    fn is_anas(w: &Apart) {
        let (ka, kb) = (keys(&w.a), keys(&w.b));
        assert_eq!(kb.person(), ka.person());
        assert_eq!(personal_id(&w.b), personal_id(&w.a));
        let pw =
            w.b.with(|u| Ok(u.vaults.personal().get_secret(w.secret, &u.keys)?))
                .unwrap();
        assert_eq!(pw.expose_secret(), "pw-1");
        assert!(
            w.b.personal_remote().is_err(),
            "no repository: Not backed up"
        );
        assert!(Registry::load(&w.b.paths.registry)
            .unwrap()
            .vaults
            .is_empty());
        assert_eq!(w.b.list_devices().unwrap().len(), 2);
    }

    /// Two app states on loopback, no repository anywhere (T5): Ana's Add device listens with
    /// the short code; the new device's look sends its request, then asks until Approve, and
    /// takes the approval with the first copy of Personal over the channel. It confirms who
    /// approved and is paired; Personal says "Not backed up" on both.
    #[tokio::test(flavor = "multi_thread")]
    async fn two_devices_pair_on_loopback_with_no_repository() {
        let w = apart().await;
        let started = start_apart(&w.b).await;
        assert_eq!(
            started.long_code, None,
            "no repository: no long code to paste"
        );
        let reca = Arc::new(crate::state::test_support::RecordingEmitter::default());
        let (tx, ended) = std::sync::mpsc::channel();
        // Ana types the short code on Add device.
        let short = PairingCode::parse(&started.code.to_lowercase())
            .unwrap()
            .key()
            .unwrap();
        let g = nearby::listen_on_loopback(nearby::Session {
            password: nearby::Password::pairing(&short).unwrap(),
            handle: w.a.pairing_handler(reca.clone(), 1),
            ended: Box::new(move |e| {
                let _ = tx.send(e);
            }),
        })
        .unwrap();
        let peer = nearby::Peer::new("work-laptop".into(), g.addr());
        let recb = Arc::new(crate::state::test_support::RecordingEmitter::default());
        let (pw, payload, ask) = w.b.outgoing_pairing().unwrap();
        let _look =
            w.b.look_with(
                recb.clone(),
                2,
                pw,
                payload,
                Some(w.b.pairing_poll(ask)),
                move |_| {
                    std::thread::sleep(std::time::Duration::from_millis(50));
                    Ok(vec![peer.clone()])
                },
            )
            .unwrap();
        let wait = |what: &dyn Fn() -> bool| {
            let t = std::time::Instant::now();
            while !what() {
                assert!(
                    t.elapsed() < std::time::Duration::from_secs(20),
                    "timed out"
                );
                std::thread::sleep(std::time::Duration::from_millis(20));
            }
        };
        let req = || {
            guard(&reca.nearby).iter().find_map(|e| match &e.change {
                crate::commands::nearby::NearbyChange::Pairing { request } => Some(request.clone()),
                _ => None,
            })
        };
        wait(&|| req().is_some());
        let req = req().unwrap();
        assert_eq!(req.words, started.words, "both devices show the same words");
        assert_eq!(req.name, "home-pc");
        // Still waiting: nothing to confirm yet.
        assert_eq!(
            w.b.pairing_status(emitter()).await.unwrap(),
            PairingStatusDto::Waiting
        );
        let done =
            w.a.approve_pairing(emitter(), req.request_id, req.digest, true)
                .await
                .unwrap();
        assert!(!done.approved, "no repository to write it to");
        assert!(done.file_until.is_some(), "{done:?}");
        let delivered = || {
            guard(&recb.nearby).iter().any(|e| {
                matches!(
                    e.change,
                    crate::commands::nearby::NearbyChange::Ended {
                        why: crate::commands::nearby::NearbyEnd::Delivered,
                        ..
                    }
                )
            })
        };
        wait(&delivered);
        assert_eq!(
            ended.recv_timeout(std::time::Duration::from_secs(5)),
            Ok(nearby::Ended::Delivered)
        );
        let PairingStatusDto::Approved {
            name, fingerprint, ..
        } = w.b.pairing_status(emitter()).await.unwrap()
        else {
            panic!("approved");
        };
        assert_eq!(
            (name.as_str(), fingerprint.clone()),
            ("work-laptop", fp_of(&w.a))
        );
        // Another fingerprint is not what was shown.
        let e =
            w.b.confirm_pairing(emitter(), "SHA256:x".into(), true)
                .await
                .unwrap_err();
        assert_eq!(e.kind, "Conflict");
        let listed =
            w.b.confirm_pairing(emitter(), fingerprint, true)
                .await
                .unwrap();
        assert!(listed.is_empty());
        is_anas(&w);
        // Nothing of the pairing is left beside the personal vault.
        let left: Vec<_> = std::fs::read_dir(&w.b.paths.teams)
            .map(|d| {
                d.flatten()
                    .map(|e| e.file_name())
                    .filter(|n| n != "personal")
                    .collect()
            })
            .unwrap_or_default();
        assert!(left.is_empty(), "{left:?}");
    }

    /// The pairing file (SS-R9), saved on Ana's device for `b`'s request: opened by `b`, it
    /// shows who signed it and `b`'s words, and pairs `b`. Opened on another new device, it is
    /// for another computer; changed, it is refused; past its 30 minutes, it has expired.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_pairing_file_opens_only_on_its_device_in_its_window_unchanged() {
        use super::super::pairing_file::{PairingFileDto, PairingFileRefusal};
        let w = apart().await;
        let started = start_apart(&w.b).await;
        let done = approve_apart(&w.a, &w.b).await;
        let until = done.file_until.unwrap();
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("home-pc-pairing.hopkeel");
        let p = path.to_str().unwrap().to_owned();
        assert_eq!(w.a.save_pairing_file(&digest_of(&w.b), &p).unwrap(), until);
        // An unknown request has no file to save.
        assert_eq!(
            w.a.save_pairing_file(&"0".repeat(64), &p).unwrap_err().kind,
            "NotFound"
        );
        // Another new device, pairing too: not its file.
        let (_dc, c) = fresh();
        start_apart(&c).await;
        assert_eq!(
            c.open_pairing_file(&p).unwrap(),
            PairingFileDto::Refused {
                why: PairingFileRefusal::OtherComputer,
                until: None
            }
        );
        assert!(guard(&c.pairings.mine).as_ref().unwrap().verified.is_none());
        // Changed: one byte in the middle.
        let mut bytes = std::fs::read(&path).unwrap();
        let altered = dir.path().join("changed.hopkeel");
        let mid = bytes.len() / 2;
        bytes[mid] ^= 1;
        std::fs::write(&altered, &bytes).unwrap();
        assert_eq!(
            w.b.open_pairing_file(altered.to_str().unwrap()).unwrap(),
            PairingFileDto::Refused {
                why: PairingFileRefusal::Changed,
                until: None
            }
        );
        // Past its window: expired, saying until when it worked.
        let past = i64::from(until) - i64::from(crate::sync_service::now_secs()) + 1;
        w.b.pairings
            .skew
            .store(past, std::sync::atomic::Ordering::SeqCst);
        assert_eq!(
            w.b.open_pairing_file(&p).unwrap(),
            PairingFileDto::Refused {
                why: PairingFileRefusal::Expired,
                until: Some(until)
            }
        );
        // In its window, on its device: opened, nothing trusted yet.
        w.b.pairings
            .skew
            .store(0, std::sync::atomic::Ordering::SeqCst);
        let PairingFileDto::Opened {
            name,
            fingerprint,
            words,
            until: u,
        } = w.b.open_pairing_file(&p).unwrap()
        else {
            panic!("opened");
        };
        assert_eq!((name.as_str(), u), ("work-laptop", until));
        assert_eq!(fingerprint, fp_of(&w.a));
        assert_eq!(words, started.words);
        assert_eq!(w.b.app_status(), AppStatus::Setup, "nothing trusted yet");
        w.b.confirm_pairing(emitter(), fingerprint, true)
            .await
            .unwrap();
        is_anas(&w);
    }

    /// Someone else who saw the long code can approve this device into their own vault: the file
    /// opens, but shows their device, which the person checks against their own and refuses.
    /// A real approval with its copy changed never checks.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_pairing_file_from_another_persons_device_is_refused() {
        use super::super::pairing_file::{PairingFileDto, PairingFileRefusal};
        let w = apart().await;
        start_apart(&w.b).await;
        let (_dm, mallory) = app().await;
        let done = approve_apart(&mallory, &w.b).await;
        assert!(done.file_until.is_some());
        let file = guard(&mallory.pairings.ready)
            .get(&digest_of(&w.b))
            .unwrap()
            .file
            .clone();
        // It opens and verifies as Mallory's own vault, not Ana's: the person checks the
        // fingerprint against Ana's device, which isn't this one.
        let PairingFileDto::Opened { fingerprint, .. } = w.b.receive_approval(&file).unwrap()
        else {
            panic!("a well-formed file of Mallory's own vault");
        };
        assert_ne!(fingerprint, fp_of(&w.a));
        // Ana's approval, its pack swapped for Mallory's history, never checks.
        let ana = approve_apart(&w.a, &w.b).await;
        assert!(ana.file_until.is_some());
        let mut f = guard(&w.a.pairings.ready)
            .get(&digest_of(&w.b))
            .unwrap()
            .file
            .clone();
        let n = f.len();
        f[n - 40] ^= 1;
        assert_eq!(
            w.b.receive_approval(&f).unwrap(),
            PairingFileDto::Refused {
                why: PairingFileRefusal::Changed,
                until: None
            }
        );
    }

    /// Cancel with no repository ends the pairing and leaves nothing behind; the code's 10
    /// minutes passing says expired but keeps the keys for a file saved in time, until its 30
    /// more minutes pass too.
    #[tokio::test(flavor = "multi_thread")]
    async fn cancel_and_timeouts_with_no_repository() {
        let w = apart().await;
        start_apart(&w.b).await;
        approve_apart(&w.a, &w.b).await;
        let file = guard(&w.a.pairings.ready)
            .get(&digest_of(&w.b))
            .unwrap()
            .file
            .clone();
        w.b.receive_approval(&file).unwrap();
        let verified = guard(&w.b.pairings.mine)
            .as_ref()
            .unwrap()
            .verified
            .as_ref()
            .unwrap()
            .dir
            .clone();
        assert!(verified.exists());
        w.b.cancel_pairing(emitter()).await.unwrap();
        assert!(guard(&w.b.pairings.mine).is_none());
        assert!(!verified.exists(), "the copy goes with the pairing");
        assert_eq!(
            w.b.pairing_status(emitter()).await.unwrap_err().kind,
            "NotFound"
        );

        // The code expires: said, but the keys stay for a file.
        start_apart(&w.b).await;
        let ten = pairing::EXPIRY_SECS;
        w.b.pairings
            .skew
            .store(ten, std::sync::atomic::Ordering::SeqCst);
        assert_eq!(
            w.b.pairing_status(emitter()).await.unwrap(),
            PairingStatusDto::Expired
        );
        assert!(
            guard(&w.b.pairings.mine).is_some(),
            "kept for a pairing file"
        );
        w.b.pairings.skew.store(
            ten + hopkeel_core::pairing_file::WINDOW_SECS,
            std::sync::atomic::Ordering::SeqCst,
        );
        assert_eq!(
            w.b.pairing_status(emitter()).await.unwrap(),
            PairingStatusDto::Expired
        );
        assert!(
            guard(&w.b.pairings.mine).is_none(),
            "gone after the file's window"
        );

        w.b.pairings
            .skew
            .store(0, std::sync::atomic::Ordering::SeqCst);
        // Ana's approval waits 30 minutes, then is gone: a late ask is told to wait, never
        // handed a stale copy.
        start_apart(&w.b).await;
        approve_apart(&w.a, &w.b).await;
        let (_, _, ask) = w.b.outgoing_pairing().unwrap();
        let rec = Arc::new(crate::state::test_support::RecordingEmitter::default());
        let mut listen = w.a.pairing_handler(rec, 1);
        w.a.pairings.skew.store(
            hopkeel_core::pairing_file::WINDOW_SECS,
            std::sync::atomic::Ordering::SeqCst,
        );
        assert_eq!(
            listen(&ask),
            hopkeel_core::nearby::Answer::More(b"wait".to_vec())
        );
    }
}
