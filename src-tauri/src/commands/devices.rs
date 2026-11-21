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
use hopkeel_core::model::EntityId;
use hopkeel_core::pairing::{self, Approval, Found, PairDevice, PairingCode, PairingKey};
use hopkeel_core::store::{GitStore, VaultStore};
use hopkeel_core::sync::transport::ApprovedSlot;
use hopkeel_core::sync::{self as engine, GitRemote, SyncProvider, SyncState};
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

/// Revoke… is refused on this device with the board's reason (M3Devices A).
pub const THIS_DEVICE: &str =
    "This is the device you're using. Revoke it from another of your devices.";

fn now() -> i64 {
    i64::from(crate::sync_service::now_secs())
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

/// A request the typed code checks, held in Rust: Approve re-checks these bytes and never takes a
/// device from the webview. The code's key is kept only to sign the approval.
struct Held {
    name: String,
    bytes: Vec<u8>,
    device: PairDevice,
    key: Arc<PairingKey>,
}

/// The new device's pairing in progress. Nothing of it is on disk but the clone: its keys become
/// a key store only once paired.
struct Mine {
    pending: PendingDevice,
    /// The clone of the personal vault's remote (`teams/pending-…`, swept at unlock).
    dir: PathBuf,
    vault: EntityId,
    url: String,
    signin: Signin,
    ca: Option<String>,
    helper: ApprovedSlot,
    request: String,
    bytes: Vec<u8>,
    key: Arc<PairingKey>,
    expires: i64,
    /// What `pairing_status` showed; `confirm_pairing` trusts nothing else.
    approval: Option<Approval>,
}

#[derive(Default)]
pub struct Pairings {
    found: Mutex<HashMap<String, Held>>,
    mine: Mutex<Option<Mine>>,
}

impl Pairings {
    /// Lock: found requests and keys go; a pairing in progress is dropped with its clone.
    pub fn clear(&self, teams: &std::path::Path) {
        guard(&self.found).clear();
        if let Some(m) = guard(&self.mine).take() {
            remove_under(teams, &m.dir);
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
}

#[derive(Debug, Clone, Serialize, Type)]
pub struct RevokedDto {
    pub vaults: Vec<DeviceVaultDto>,
    /// What the device could read before, to rotate (git history keeps it).
    pub rotate: Vec<RotateItemDto>,
}

/// The new device's side, shown once: the code to type on the other device, and the words.
#[derive(Serialize, Type)]
pub struct PairingStartedDto {
    /// `K7F 4QX`.
    pub code: String,
    pub words: Vec<String>,
    /// Unix seconds.
    pub expires: u32,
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
    },
    /// The request is gone without an approval, or expired.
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
}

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

/// Vaults where this person is listed and this device may write, personal first.
fn my_vaults(u: &Unlocked) -> Vec<EntityId> {
    let me = u.keys.person();
    u.vaults
        .iter()
        .filter(|o| !o.vault.read_only() && o.vault.policy().member(me).is_some())
        .map(|o| o.vault.id())
        .collect()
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
            let mut out: Vec<DeviceDto> = listed
                .iter()
                .map(|d| DeviceDto {
                    id: d.id.to_string(),
                    name: d.name.clone(),
                    fingerprint: fp(&d.ssh),
                    this: d.id == k.device(),
                    added: secs(d.added),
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
                    },
                );
            }
            Ok(out)
        })
    }

    /// Renames one of this person's devices in every vault that lists it, one commit each.
    pub fn rename_device(&self, id: &str, name: &str) -> Result<()> {
        let id = crate::state::parse_id(id)?;
        self.with(|u| {
            let mut any = false;
            for vid in my_vaults(u) {
                let v = u.vaults.vault_mut(vid)?;
                let me = v.policy().member(u.keys.person());
                if me.is_some_and(|m| m.devices.iter().any(|d| d.id == id)) {
                    v.rename_own_device(id, name)?;
                    any = true;
                }
            }
            if any {
                Ok(())
            } else {
                Err(AppError::not_found("device"))
            }
        })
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
    /// vault that lists it and re-sealed there, one commit each (pushed by the next rounds).
    /// Returns what it could read before, to rotate.
    pub fn revoke_device(&self, emitter: Arc<dyn Emitter>, id: &str) -> Result<RevokedDto> {
        let id = crate::state::parse_id(id)?;
        self.with(|u| {
            if id == u.keys.device() {
                return Err(AppError::new("Conflict", THIS_DEVICE));
            }
            let mut vaults = vec![];
            let mut rotate: Vec<RotateItemDto> = vec![];
            for vid in my_vaults(u) {
                let v = u.vaults.vault_mut(vid)?;
                let Some(gone) = v
                    .policy()
                    .member(u.keys.person())
                    .and_then(|m| m.devices.iter().find(|d| d.id == id))
                    .map(|d| d.name.clone())
                else {
                    continue;
                };
                let base = ReencryptEvent {
                    vault_id: vid.to_string(),
                    subject: gone.clone(),
                    secrets: 0,
                    people: 0,
                    rotate: vec![],
                    queued: false,
                    recovered: false,
                    kept_aside: false,
                    phase: ReencryptPhase::Running { done: 0, total: 0 },
                };
                let ch = v.remove_own_device(id, &progress(emitter.clone(), base))?;
                let secrets = n32(ch
                    .paths
                    .iter()
                    .filter(|p| p.starts_with(hopkeel_core::vault::paths::SECRETS_DIR))
                    .count());
                let mine: Vec<RotateItemDto> = ch.rotate.iter().map(Into::into).collect();
                let people = v.policy().members.len();
                let name = v.name().to_owned();
                self.record_reseal(vid, &gone, secrets, people, &mine);
                for r in mine {
                    if !rotate.iter().any(|x| x.secret == r.secret) {
                        rotate.push(r);
                    }
                }
                vaults.push(DeviceVaultDto {
                    vault_id: vid.to_string(),
                    name,
                    secrets,
                    waiting: ch.waiting,
                    error: None,
                    state: None,
                });
            }
            if vaults.is_empty() {
                return Err(AppError::not_found("device"));
            }
            Ok(RevokedDto { vaults, rotate })
        })
    }

    /// Existing device: the pairing requests on the personal vault's remote that `code` checks,
    /// with their compare words. Expired requests, junk, and approvals whose request is gone are
    /// deleted. Nothing is approved here.
    pub async fn find_pairing(
        self: &Arc<Self>,
        emitter: Arc<dyn Emitter>,
        code: String,
    ) -> Result<Vec<PairingRequestDto>> {
        let code = PairingCode::parse(&code)?;
        let (pid, e) = blocking(self, |s| s.personal_remote()).await?;
        let signin = self.signin_of(&e.auth).await?;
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
            // scrypt: on the blocking pool (RS-11).
            let key = Arc::new(code.key()?);
            let remote = GitRemote::new(ctx);
            let mut store = GitStore::open(&s.paths.vault)?;
            let refs = remote.fetch_refs(&mut store, pairing::PAIRING_PREFIX)?;
            let t = now();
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
                        let id = pairing::request_id(name).unwrap_or_default().to_owned();
                        out.push(PairingRequestDto {
                            request_id: id.clone(),
                            digest: pairing::digest(&bytes),
                            words: pairing::words(&code, &bytes)
                                .iter()
                                .map(|w| (*w).to_owned())
                                .collect(),
                            name: r.device.name.clone(),
                            os: r.device.os.clone(),
                            fingerprint: r.device.fingerprint()?,
                        });
                        found.insert(
                            id,
                            Held {
                                name: name.clone(),
                                bytes,
                                device: r.device,
                                key: key.clone(),
                            },
                        );
                    }
                    Found::Delete => {
                        let _ = remote.delete_ref(name);
                        let _ = remote.delete_ref(&pairing::approved_ref(name));
                    }
                    Found::Ignore => {}
                }
            }
            *guard(&s.pairings.found) = found;
            Ok(out)
        })
        .await
    }

    /// Adds `device` to this person's devices in every vault they belong to, one commit each with
    /// its re-encryption; a vault that already lists it is left as it is. The personal vault must
    /// take it; a team vault that refuses is reported. Returns the personal vault's id.
    fn add_device_everywhere(
        &self,
        emitter: Arc<dyn Emitter>,
        device: &PairDevice,
    ) -> Result<(EntityId, Vec<DeviceVaultDto>)> {
        self.with(|u| {
            let pid = u.vaults.personal().id();
            let me = u.keys.person();
            let mut out = vec![];
            for vid in my_vaults(u) {
                let v = u.vaults.vault_mut(vid)?;
                let name = v.name().to_owned();
                let has = v
                    .policy()
                    .member(me)
                    .is_some_and(|m| m.devices.iter().any(|d| d.id == device.id));
                let mut row = DeviceVaultDto {
                    vault_id: vid.to_string(),
                    name,
                    secrets: 0,
                    waiting: 0,
                    error: None,
                    state: None,
                };
                if !has {
                    let base = ReencryptEvent {
                        vault_id: vid.to_string(),
                        subject: device.name.clone(),
                        secrets: 0,
                        people: 0,
                        rotate: vec![],
                        queued: false,
                        recovered: false,
                        kept_aside: false,
                        phase: ReencryptPhase::Running { done: 0, total: 0 },
                    };
                    match v.add_own_device(device, &progress(emitter.clone(), base)) {
                        Ok(ch) => {
                            row.secrets = n32(ch
                                .paths
                                .iter()
                                .filter(|p| p.starts_with(hopkeel_core::vault::paths::SECRETS_DIR))
                                .count());
                            row.waiting = ch.waiting;
                            let people = v.policy().members.len();
                            self.record_reseal(vid, &device.name, row.secrets, people, &[]);
                        }
                        Err(e) if vid == pid => return Err(e.into()),
                        Err(e) => row.error = Some(AppError::from(e).message),
                    }
                }
                out.push(row);
            }
            Ok((pid, out))
        })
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
        let fresh = matches!(
            pairing::match_request(&held.name, &held.bytes, &held.key, now()),
            Found::Match(r) if r.device == held.device
        );
        if !fresh {
            return Err(AppError::new(
                "Conflict",
                "this pairing request has expired: start again on the new device",
            ));
        }
        let device = held.device.clone();
        let em = emitter.clone();
        let added = blocking(self, move |s| s.add_device_everywhere(em, &device)).await;
        let (pid, mut vaults) = match added {
            Ok(x) => x,
            Err(e) => {
                put_back(self, held);
                return Err(e);
            }
        };
        let mut approved = false;
        for row in &mut vaults {
            let Ok(id) = crate::state::parse_id(&row.vault_id) else {
                continue;
            };
            let state = round(self, emitter.clone(), id, Op::SyncNow).await;
            if id == pid {
                approved = matches!(
                    state,
                    Ok(SyncStateDto::UpToDate | SyncStateDto::Conflicts { .. })
                ) && self.write_approval(emitter.clone(), &held).await.is_ok();
            }
            row.state = state.ok();
        }
        if !approved {
            put_back(self, held);
        }
        Ok(PairingApprovedDto { vaults, approved })
    }

    /// `…/<id>/approved` on the personal vault's remote: this device's name and fingerprint.
    async fn write_approval(self: &Arc<Self>, emitter: Arc<dyn Emitter>, h: &Held) -> Result<()> {
        let (pid, e) = blocking(self, |s| s.personal_remote()).await?;
        let signin = self.signin_of(&e.auth).await?;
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
                    u.keys.device_name().to_owned(),
                    u.keys.public_key().fingerprint(HashAlg::Sha256).to_string(),
                ))
            })?;
            let bytes = pairing::approval(&key, &req, &me, &fingerprint)?;
            let store = GitStore::open(&s.paths.vault)?;
            Ok(GitRemote::new(ctx).push_ref(&store, &pairing::approved_ref(&name), &bytes)?)
        })
        .await
    }

    /// New device, from the start screen ("Pair this device"): makes this device's keys in memory
    /// (sealed under `passphrase`; no recovery key is made, ever), clones the personal vault's
    /// remote and pushes a pairing request (its public keys, name, OS and time, checked by the
    /// code). Nothing is written but the clone (a swept `pending-` directory) until paired.
    pub async fn start_pairing(
        self: &Arc<Self>,
        emitter: Arc<dyn Emitter>,
        passphrase: String,
        device_name: String,
        form: AddVaultForm,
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
        let (url, signin, ca) = check_form(form)?;
        if matches!(signin, Signin::Identity(_)) {
            return Err(AppError::invalid(
                "a new device signs in with the ssh agent, a token or the credential helper",
            ));
        }
        // scrypt (sealing the device key): on the blocking pool (RS-11).
        let pending = blocking(self, move |_| {
            #[cfg(test)]
            let p = PendingDevice::new_with_work_factor(&passphrase, &name, 1);
            #[cfg(not(test))]
            let p = PendingDevice::new(&passphrase, &name);
            Ok(p?)
        })
        .await?;
        let helper = ApprovedSlot::default();
        let ctx = self
            .transport(emitter, &url, &signin, ca.clone(), true, &helper)
            .await?;
        let dir = self
            .paths
            .teams
            .join(format!("pending-{}", EntityId::new()));
        let d = dir.clone();
        let res = blocking(self, move |_| {
            let remote = GitRemote::new(ctx);
            let cloned = engine::clone_remote(&remote, &d, Some(&pending.public_key()))?;
            let code = PairingCode::generate();
            // scrypt: on the blocking pool (RS-11).
            let key = code.key()?;
            let (name, bytes) = pairing::request(&this_device(&pending)?, &key, now())?;
            remote.push_ref(&cloned.store, &name, &bytes)?;
            Ok((pending, cloned.vault, code, key, name, bytes))
        })
        .await;
        let (pending, vault, code, key, request, bytes) = match res {
            Ok(x) => x,
            Err(e) => {
                remove_under(&self.paths.teams, &dir);
                return Err(e);
            }
        };
        let expires = now().saturating_add(pairing::EXPIRY_SECS);
        let out = PairingStartedDto {
            code: code.shown().expose_secret().to_owned(),
            words: pairing::words(&code, &bytes)
                .iter()
                .map(|w| (*w).to_owned())
                .collect(),
            expires: secs(expires),
        };
        let old = guard(&self.pairings.mine).replace(Mine {
            pending,
            dir,
            vault,
            url,
            signin,
            ca,
            helper,
            request,
            bytes,
            key: Arc::new(key),
            expires,
            approval: None,
        });
        if let Some(m) = old {
            remove_under(&self.paths.teams, &m.dir);
        }
        Ok(out)
    }

    /// New device: is the request approved yet? An approval counts only if the code's key checks
    /// it and it names exactly this request.
    pub async fn pairing_status(
        self: &Arc<Self>,
        emitter: Arc<dyn Emitter>,
    ) -> Result<PairingStatusDto> {
        let (url, signin, ca, helper, dir, request, bytes, key, expires) = {
            let m = guard(&self.pairings.mine);
            let m = m.as_ref().ok_or_else(|| AppError::not_found("pairing"))?;
            (
                m.url.clone(),
                m.signin.clone(),
                m.ca.clone(),
                m.helper.clone(),
                m.dir.clone(),
                m.request.clone(),
                m.bytes.clone(),
                m.key.clone(),
                m.expires,
            )
        };
        if now() >= expires {
            self.drop_pairing(&request);
            return Ok(PairingStatusDto::Expired);
        }
        let ctx = self
            .transport(emitter, &url, &signin, ca, true, &helper)
            .await?;
        let req = request.clone();
        let (approval, present) = blocking(self, move |_| {
            let mut store = GitStore::open(&dir)?;
            let prefix = format!("{}/", req.trim_end_matches("/request"));
            let refs = GitRemote::new(ctx).fetch_refs(&mut store, &prefix)?;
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
                remove_under(&self.paths.teams, &m.dir);
            }
        }
    }

    /// New device, after the user confirmed "Approved by <name> · <fingerprint>" matches that
    /// device's Settings › Devices: fetches and verifies the history from its genesis anchor (the
    /// anchor's signer pinned, as for any trust setup), then requires that the change adding this
    /// device is signed by exactly the confirmed key, a device of the same person
    /// (`pairing::approved_in`); otherwise `PinMismatch` and nothing is written. Then this
    /// device's key store is written for that person with their recovery recipient (it never had
    /// one of its own), the clone becomes the personal vault and syncs with the remote, and the app
    /// is unlocked. Returns the team vaults the personal vault lists, to sign in to (M3-R13).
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
        let (dir, vault, url, signin, ca, helper, me, me_key) = {
            let m = guard(&self.pairings.mine);
            let m = m.as_ref().ok_or_else(|| AppError::not_found("pairing"))?;
            match &m.approval {
                Some(a) if a.fingerprint == fingerprint => {}
                Some(_) => {
                    return Err(AppError::new(
                        "Conflict",
                        "that is not the fingerprint the approval shows",
                    ))
                }
                None => return Err(AppError::new("Conflict", "not approved yet")),
            }
            (
                m.dir.clone(),
                m.vault,
                m.url.clone(),
                m.signin.clone(),
                m.ca.clone(),
                m.helper.clone(),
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
            let pin_failed = |e: AppError| AppError::new("PinMismatch", e.message);
            let mut store = GitStore::open(&d)?;
            GitRemote::new(ctx).fetch(&mut store)?;
            let tip = store
                .get_ref(hopkeel_core::sync::INCOMING)?
                .ok_or_else(|| AppError::not_found("the personal vault"))?;
            let fu = hopkeel_core::verify::first_use(&store, &tip, Some(&me_key))?;
            // The genesis anchor's signer is the vault's pin, as for any trust setup.
            let anchor = fu.anchor_signer.clone().ok_or_else(|| {
                pin_failed(AppError::new(
                    "Forbidden",
                    "the vault's anchor names no device",
                ))
            })?;
            let mut trust =
                invite::pin_trust(vault, &fu, &anchor).map_err(|e| pin_failed(e.into()))?;
            let out = engine::checkout_trusted(&mut store, &mut trust)?;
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
            // The reverse check: added by exactly the device the user confirmed.
            let (person, recovery) = pairing::approved_in(&store, &head, me, &me_key, &approver)
                .map_err(|e| pin_failed(e.into()))?;
            Ok((trust, person, recovery))
        })
        .await?;
        let pending = guard(&self.pairings.mine)
            .take()
            .ok_or_else(|| AppError::not_found("pairing"))?
            .pending;
        blocking(self, move |s| {
            s.become_paired(dir, trust, person, &recovery, pending, url, signin, ca)
        })
        .await?;
        guard(&self.helper_creds).insert(vault, helper);
        blocking(self, |s| s.listed_team_vaults()).await
    }

    /// Makes the verified clone at `dir` the personal vault and writes this device's key store for
    /// `person`, then unlocks. Only from the start screen. If the key store can't be written, the
    /// clone is moved back and the device stays at the start screen.
    #[expect(
        clippy::too_many_arguments,
        reason = "one call site; each is a distinct input"
    )]
    fn become_paired(
        &self,
        dir: PathBuf,
        trust: hopkeel_core::verify::TrustState,
        person: EntityId,
        recovery: &str,
        pending: PendingDevice,
        url: String,
        signin: Signin,
        ca: Option<String>,
    ) -> Result<()> {
        let _writer = guard(&self.key_file_lock);
        if self.app_status() != AppStatus::Setup {
            remove_under(&self.paths.teams, &dir);
            return Err(AppError::new("Conflict", "Hopkeel is already set up"));
        }
        // A vault a failed setup left behind is kept aside, never overwritten.
        if self.paths.vault.exists() {
            let aside = self
                .paths
                .teams
                .join(format!("personal-before-pairing-{}", EntityId::new()));
            std::fs::rename(&self.paths.vault, &aside)?;
        }
        std::fs::rename(&dir, &self.paths.vault)?;
        let new_keys = match KeyStore::create_paired(&self.paths.keys, pending, person, recovery) {
            Ok(k) => k,
            Err(e) => {
                remove_under(&self.paths.teams, &self.paths.vault);
                return Err(e.into());
            }
        };
        trust.save(&self.paths.trust)?;
        self.reopen(Arc::new(new_keys))?;
        self.with(|u| {
            let keys = u.keys.clone();
            let o = u.vaults.get_mut(trust.vault).ok_or_else(|| {
                AppError::new("Conflict", "the paired vault is not the personal one")
            })?;
            let auth = match &signin {
                Signin::Agent => Auth::Agent,
                Signin::Identity(id) => Auth::Identity { id: *id },
                Signin::CredentialHelper => Auth::CredentialHelper,
                Signin::Token(t) => {
                    let r = [keys.device_recipient(), keys.recovery_recipient()];
                    Auth::Token {
                        secret: o.vault.put_secret(t.clone(), &r)?.0,
                    }
                }
            };
            let mut reg = Registry::load(&self.paths.registry)?;
            reg.vaults.retain(|e| e.id != trust.vault);
            reg.vaults.push(Entry {
                id: trust.vault,
                path: self.paths.vault.clone(),
                url,
                auth,
                ca_pem: ca,
                paused: false,
                joining: None,
            });
            reg.save(&self.paths.registry)?;
            o.trust = Some(trust);
            Ok(())
        })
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
            return Ok(());
        };
        if let Ok(ctx) = self
            .transport(emitter, &m.url, &m.signin, m.ca.clone(), false, &m.helper)
            .await
        {
            let name = m.request.clone();
            let _ = blocking(self, move |_| Ok(GitRemote::new(ctx).delete_ref(&name)?)).await;
        }
        remove_under(&self.paths.teams, &m.dir);
        Ok(())
    }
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
) -> Result<()> {
    blocking(state.inner(), move |s| s.rename_device(&id, &name)).await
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
    blocking(state.inner(), move |s| s.revoke_device(emitter, &id)).await
}

/// New device, from the start screen: make device keys (no recovery key), clone the personal
/// vault's remote and push the pairing request.
#[tauri::command]
#[specta::specta]
pub async fn start_pairing(
    app: AppHandle,
    state: State<'_, Arc<AppState>>,
    passphrase: String,
    device_name: String,
    form: AddVaultForm,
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
    state.confirm_pairing(emitter, fingerprint, confirm).await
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::commands::members::{AccessRuleDto, LevelDto};
    use crate::commands::vault::AppStatus;
    use crate::commands::vaults::tests::{app, bare, emitter, form, host};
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
        s.start_pairing(emitter(), PASS.into(), "b-laptop".into(), form(url))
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
        a: Arc<AppState>,
        _da: tempfile::TempDir,
        tid: String,
        secret: EntityId,
        b: Arc<AppState>,
        _db: tempfile::TempDir,
    }

    async fn world() -> World {
        let (rp, purl) = bare();
        let (rt, turl) = bare();
        let (da, a) = app().await;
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
            a,
            _da: da,
            tid: t.id,
            secret,
            b,
            _db: db,
        }
    }

    /// `b` starts pairing; Ana types the code and finds the one request.
    async fn found(w: &World) -> (PairingStartedDto, PairingRequestDto) {
        let started = start(&w.b, &w.purl).await;
        let mut f =
            w.a.find_pairing(emitter(), started.code.to_lowercase())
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
                fingerprint: fp_of(&w.a)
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
            GitRemote::new(ctx)
                .push_ref(
                    &GitStore::open(&dir).unwrap(),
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
        let wrong = if started.code.starts_with('A') {
            "BBBBBB"
        } else {
            "AAAAAA"
        };
        assert!(w
            .a
            .find_pairing(emitter(), wrong.into())
            .await
            .unwrap()
            .is_empty());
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
        let rules = [AccessRuleDto {
            area: "prod".into(),
            level: LevelDto::Viewer,
        }];
        a.add_person_bundle(emitter(), tid, &bundle, Role::Member, &rules)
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
        round(&a, emitter(), tid, Op::SyncNow).await.unwrap();
        ben.add_team_vault(emitter(), form(&turl)).await.unwrap();
        ben.trust_first_use(t.id.clone()).unwrap();
        ben.set_personal_remote(emitter(), form(&purl))
            .await
            .unwrap();
        let (_dp, phone) = fresh();
        let started = start(&phone, &purl).await;
        let phone_dev = pending(&phone).0;
        let req = ben
            .find_pairing(emitter(), started.code)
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
            team.waiting, 1,
            "the prod secret waits for an admin: {team:?}"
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
            .revoke_device(emitter(), &phone_dev.to_string())
            .unwrap();
        let team = r.vaults.iter().find(|v| v.vault_id == t.id).unwrap();
        assert_eq!(team.waiting, 1, "{team:?}");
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

    /// Any current device of the person may approve: Ben's laptop (itself paired from Ana's
    /// first device) approves a third device, which trusts it.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_second_device_approves() {
        let w = world().await;
        paired(&w).await;
        let (_dc, c) = fresh();
        let started = start(&c, &w.purl).await;
        let req =
            w.b.find_pairing(emitter(), started.code)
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
                fingerprint: fp_of(&w.b)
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
            .find_pairing(emitter(), started.code)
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
            w.b.start_pairing(emitter(), PASS.into(), "x".into(), form(&w.purl))
                .await
                .err()
                .unwrap();
        assert_eq!(e.kind, "Conflict");
    }

    /// An expired request, and its approval, are deleted from the remote by the next find.
    #[tokio::test(flavor = "multi_thread")]
    async fn expired_request_is_deleted_by_find() {
        let w = world().await;
        let code = PairingCode::generate();
        let key = code.key().unwrap();
        let dev = PendingDevice::new_with_work_factor(&SecretString::from("p"), "old", 1).unwrap();
        let (name, bytes) =
            pairing::request(&this_device(&dev).unwrap(), &key, now() - 601).unwrap();
        let approved = pairing::approval(&key, &bytes, "x", &fp_of(&w.a)).unwrap();
        let ctx = hopkeel_core::sync::transport::TransportCtx {
            url: hopkeel_core::sync::transport::RemoteUrl::parse(&w.purl).unwrap(),
            ssh: None,
            https: None,
            rt: tokio::runtime::Handle::current(),
        };
        let dir = w.a.paths.vault.clone();
        tokio::task::spawn_blocking(move || {
            let r = GitRemote::new(ctx);
            let st = GitStore::open(&dir).unwrap();
            r.push_ref(&st, &name, &bytes).unwrap();
            r.push_ref(&st, &pairing::approved_ref(&name), &approved)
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
        let e = a.revoke_device(emitter(), &me).unwrap_err();
        assert_eq!(
            (e.kind.as_str(), e.message.as_str()),
            ("Conflict", THIS_DEVICE)
        );
        let e = a
            .revoke_device(emitter(), &EntityId::new().to_string())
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
        w.a.rename_device(&b_dev.to_string(), "Old phone").unwrap();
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
        let r = w.a.revoke_device(emitter(), &b_dev.to_string()).unwrap();
        assert_eq!(r.vaults.len(), 2, "{r:?}");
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
        let e = w.a.rename_device(&b_dev.to_string(), "x").unwrap_err();
        assert_eq!(e.kind, "NotFound");
    }
}
