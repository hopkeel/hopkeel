//! Members & access (spec §6.4, Task 14): list, edit access, add and remove people, and the
//! key bundle (M3-R14). Every change is checked in the core (admin under the trusted policy) and is
//! one signed commit with its re-encryption, whose progress and outcome go out as
//! `REENCRYPT_EVENT` for the card and the notification panel. Labels and ids only: never a
//! secret's value.
use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use std::path::{Path, PathBuf};

use hopkeel_core::change::Signer;
use hopkeel_core::keybundle::{self, KeyBundle};
use hopkeel_core::model::EntityId;
use hopkeel_core::policy::{Device, Level, Member, Role, RotateItem, ACCESS_FILE};
use hopkeel_core::vault::paths::SECRETS_DIR;
use hopkeel_core::vault::Vault;
use serde::{Deserialize, Serialize};
use specta::Type;
use ssh_key::HashAlg;
use tauri::{AppHandle, State};

use super::session::AppEmitter;
use super::vaults::{SyncStateDto, VaultRole};
use crate::error::{AppError, Result};
use crate::state::{blocking, guard, parse_id, AppState, Emitter, Unlocked};

/// One per progress step and per outcome (`ReencryptEvent`).
pub const REENCRYPT_EVENT: &str = "reencrypt";

/// A credential the removed party could read before, to rotate (it stays in git history).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Type)]
pub struct RotateItemDto {
    pub secret: String,
    pub label: String,
    /// "SSH key", "password", "one-time code", "proxy password", "variable NAME"…
    pub kind: String,
}

impl From<&RotateItem> for RotateItemDto {
    fn from(r: &RotateItem) -> Self {
        Self {
            secret: r.secret.to_string(),
            label: r.label.clone(),
            kind: r.kind.clone(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Type)]
#[serde(tag = "phase", rename_all = "snake_case")]
pub enum ReencryptPhase {
    Running {
        done: u32,
        total: u32,
    },
    /// Committed and pushed (`at`: Unix seconds).
    Done {
        at: u32,
    },
    /// Committed but not pushed; the reason is for the user. Retry is a sync.
    Failed {
        reason: String,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Type)]
pub struct ReencryptEvent {
    pub vault_id: String,
    /// Who the access change was about ("old-laptop"); empty for a re-seal of this device's own
    /// queued changes after someone else's removal.
    pub subject: String,
    pub secrets: u32,
    /// People the secrets are now sealed to.
    pub people: u32,
    /// What the removed party could read before; empty when nobody was removed.
    pub rotate: Vec<RotateItemDto>,
    /// This device's queued local changes were re-sealed before their push.
    pub queued: bool,
    /// Unsynced changes an interrupted re-encryption had set aside were put back first.
    pub recovered: bool,
    /// Unsynced changes an interrupted re-encryption set aside are kept aside (the branch moved
    /// on since); they stay recoverable under their ref.
    pub kept_aside: bool,
    pub phase: ReencryptPhase,
}

/// What a sync round did about re-encryption itself.
pub struct RoundReseal<'a> {
    /// Re-sealed before its push (the rotation list).
    pub resealed: &'a [RotateItemDto],
    /// A needed re-seal this device can't make: nothing pushed.
    pub refused: bool,
    /// Unsynced changes an interrupted re-encryption had set aside were put back.
    pub recovered: bool,
    /// ... or are kept aside, the branch having moved on.
    pub kept_aside: bool,
}

/// Re-encryptions committed but not yet pushed, by vault: the next round of that vault reports
/// Done or Failed for them. Lock drops them.
#[derive(Default, Clone)]
pub struct Reencrypts(Arc<Mutex<HashMap<EntityId, ReencryptEvent>>>);

impl Reencrypts {
    /// Keep `e` until its vault's next round says whether it was pushed.
    pub fn record(&self, vault: EntityId, e: ReencryptEvent) {
        guard(&self.0).insert(vault, e);
    }

    /// The event a finished round raises: for a pending re-encryption of `vault`, or for the round
    /// itself having re-sealed `resealed` before its push (they are the rotation list: the removed
    /// party could read them) or refused to (`refused`). Pushed (`UpToDate`, or `Conflicts`, which
    /// pushes too) is Done; any other end is Failed and stays pending, so the next round reports
    /// again.
    pub fn after_round(
        &self,
        vault: EntityId,
        state: &SyncStateDto,
        r: &RoundReseal<'_>,
        at: u32,
    ) -> Option<ReencryptEvent> {
        let (resealed, refused) = (r.resealed, r.refused);
        let mut pending = guard(&self.0);
        let mut e = match pending.remove(&vault) {
            Some(e) => e,
            None if !resealed.is_empty() || refused || r.recovered || r.kept_aside => {
                ReencryptEvent {
                    vault_id: vault.to_string(),
                    subject: String::new(),
                    secrets: u32::try_from(resealed.len()).unwrap_or(u32::MAX),
                    people: 0,
                    rotate: resealed.to_vec(),
                    queued: true,
                    recovered: false,
                    kept_aside: false,
                    phase: ReencryptPhase::Done { at },
                }
            }
            None => return None,
        };
        e.recovered = r.recovered;
        e.kept_aside = r.kept_aside;
        e.phase = match state {
            // A round left with conflicts still pushed (theirs kept, mine saved aside).
            SyncStateDto::UpToDate | SyncStateDto::Conflicts { .. } if !refused => {
                ReencryptPhase::Done { at }
            }
            other => ReencryptPhase::Failed {
                reason: not_pushed(other),
            },
        };
        // A refused re-seal is reported each round until resolved; it is not pending work.
        if matches!(e.phase, ReencryptPhase::Failed { .. }) && !e.queued {
            pending.insert(vault, e.clone());
        }
        Some(e)
    }

    pub fn clear(&self) {
        guard(&self.0).clear();
    }
}

/// Why a round did not push, in words for the failed card.
fn not_pushed(s: &SyncStateDto) -> String {
    match s {
        SyncStateDto::Offline { .. } => "Couldn't reach the server. Nothing was lost.".into(),
        SyncStateDto::PushFailed { reason } => format!("The push failed: {reason}"),
        SyncStateDto::LocalChangesRefused { reason, .. } => reason.clone(),
        SyncStateDto::WaitingForReview { .. } => {
            "Incoming changes wait for review; the push waits with them.".into()
        }
        SyncStateDto::HistoryRewritten => "The remote's history was rewritten.".into(),
        SyncStateDto::Paused => "Sync is paused for this vault.".into(),
        _ => "It wasn't pushed yet; nothing was lost.".into(),
    }
}

/// A `progress(done, total)` for `Vault::reseal_for_policy` that sends Running steps of `base`.
pub fn progress(emitter: Arc<dyn Emitter>, base: ReencryptEvent) -> impl Fn(usize, usize) {
    move |done, total| {
        let n = |x: usize| u32::try_from(x).unwrap_or(u32::MAX);
        emitter.reencrypt(&ReencryptEvent {
            secrets: n(total),
            phase: ReencryptPhase::Running {
                done: n(done),
                total: n(total),
            },
            ..base.clone()
        });
    }
}

/// A folder rule's level (M3-R6).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "lowercase")]
pub enum LevelDto {
    Viewer,
    Editor,
    None,
}

impl From<Level> for LevelDto {
    fn from(l: Level) -> Self {
        match l {
            Level::Viewer => Self::Viewer,
            Level::Editor => Self::Editor,
            Level::None => Self::None,
        }
    }
}

impl From<LevelDto> for Level {
    fn from(l: LevelDto) -> Self {
        match l {
            LevelDto::Viewer => Self::Viewer,
            LevelDto::Editor => Self::Editor,
            LevelDto::None => Self::None,
        }
    }
}

/// One rule: a host folder (`"prod/"`), `"snippets/"` or `"views/"`, and a level.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct AccessRuleDto {
    pub area: String,
    pub level: LevelDto,
}

/// A member's role as the UI sets it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "lowercase")]
pub enum MemberRole {
    Admin,
    Member,
}

impl From<MemberRole> for Role {
    fn from(r: MemberRole) -> Self {
        match r {
            MemberRole::Admin => Role::Admin,
            MemberRole::Member => Role::Member,
        }
    }
}

#[derive(Debug, Clone, Serialize, Type)]
pub struct MemberRowDto {
    pub id: String,
    pub name: String,
    pub role: VaultRole,
    /// This device's person.
    pub you: bool,
    pub devices: u32,
    /// The first device's `SHA256:` fingerprint (M3-R17); empty if it has none.
    pub fingerprint: String,
    pub rules: Vec<AccessRuleDto>,
}

#[derive(Debug, Clone, Serialize, Type)]
pub struct MembersDto {
    pub members: Vec<MemberRowDto>,
    /// This device may change members and access (an admin under the trusted policy).
    pub can_edit: bool,
    /// `.hopkeel/access.toml` as it is now ("Show as access.toml").
    pub access_toml: String,
}

/// What an access change would re-encrypt, and `access.toml` as it would leave it (empty for
/// someone not yet a member).
#[derive(Debug, Clone, Serialize, Type)]
pub struct AccessPreviewDto {
    pub secrets: u32,
    pub access_toml: String,
}

/// What an access change re-encrypted.
#[derive(Debug, Clone, Serialize, Type)]
pub struct ReencryptPlanDto {
    pub secrets: u32,
}

/// What removing someone re-encrypted, and what they could read before (to rotate).
#[derive(Debug, Clone, Serialize, Type)]
pub struct RemovedDto {
    pub secrets: u32,
    pub rotate: Vec<RotateItemDto>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Type)]
pub struct BundleDeviceDto {
    pub name: String,
    pub fingerprint: String,
}

/// A key bundle as Add person shows it: public keys only.
#[derive(Debug, Clone, Serialize, Type)]
pub struct KeyBundleDto {
    pub name: String,
    pub devices: Vec<BundleDeviceDto>,
    pub fingerprint: String,
    /// The recovery key's fingerprint.
    pub recovery: String,
}

/// What "Replace devices from key file…" would do to a member (M3Recovery 4b): the file's digest
/// (passed back to replace exactly what was shown), the devices it adds and removes with their
/// fingerprints, and what the removed devices could read (to rotate).
#[derive(Debug, Clone, Serialize, Type)]
pub struct ReplaceDevicesPreviewDto {
    pub digest: String,
    pub person: String,
    pub name: String,
    pub added: Vec<BundleDeviceDto>,
    pub removed: Vec<BundleDeviceDto>,
    /// The file names another recovery key than the vault lists.
    pub recovery_changed: bool,
    /// The file's recovery key fingerprint.
    pub recovery: String,
    pub rotate: Vec<RotateItemDto>,
}

/// Every device of `b` with its fingerprint.
pub(crate) fn bundle_devices(b: &KeyBundle) -> Vec<BundleDeviceDto> {
    b.devices
        .iter()
        .map(|d| BundleDeviceDto {
            name: d.name.clone(),
            fingerprint: fp(&d.ssh),
        })
        .collect()
}

fn fp(ssh: &str) -> String {
    ssh_key::PublicKey::from_openssh(ssh)
        .map(|k| k.fingerprint(HashAlg::Sha256).to_string())
        .unwrap_or_default()
}

pub(crate) fn rules_of(rules: &[AccessRuleDto]) -> Vec<(String, Level)> {
    rules
        .iter()
        .map(|r| (r.area.clone(), r.level.into()))
        .collect()
}

fn n32(x: usize) -> u32 {
    u32::try_from(x).unwrap_or(u32::MAX)
}

fn secrets_in(paths: &[PathBuf]) -> u32 {
    n32(paths.iter().filter(|p| p.starts_with(SECRETS_DIR)).count())
}

/// The bundle `Settings › Share my keys…` saves: this person's devices as the personal vault
/// lists them, with this device always in it (a provisional entry has no age key).
pub(crate) fn my_bundle(u: &Unlocked) -> Result<KeyBundle> {
    let k = &u.keys;
    let mut m = u
        .vaults
        .personal()
        .policy()
        .member(k.person())
        .cloned()
        .unwrap_or_else(|| Member {
            id: k.person(),
            slug: String::new(),
            name: String::new(),
            role: Role::Admin,
            recovery: k.recovery_recipient().to_string(),
            devices: vec![],
        });
    if m.name.trim().is_empty() {
        m.name = k.device_name().to_owned();
    }
    let ssh = k
        .public_key()
        .to_openssh()
        .map_err(|e| AppError::new("Crypto", e.to_string()))?;
    // Renamed in Settings › Devices: the vault's name for this device, not the key store's.
    let name = m
        .devices
        .iter()
        .find(|d| d.id == k.device() && !d.name.is_empty())
        .map_or_else(|| k.device_name().to_owned(), |d| d.name.clone());
    m.devices.retain(|d| d.id != k.device());
    m.devices.insert(
        0,
        Device {
            id: k.device(),
            name,
            age: k.age_recipient().to_string(),
            ssh,
            added: 0,
            added_by: None,
        },
    );
    Ok(KeyBundle::from_member(&m)?)
}

/// Reads and checks a `.hopkeel-keys` file (at most 32 KiB).
pub(crate) fn load_bundle(path: &Path) -> Result<KeyBundle> {
    let len = std::fs::metadata(path)?.len();
    if len > keybundle::MAX_BYTES as u64 {
        return Err(AppError::new(
            "InvalidKey",
            "a key bundle is at most 32 KiB",
        ));
    }
    let text = std::fs::read_to_string(path)
        .map_err(|_| AppError::new("InvalidKey", "not a Hopkeel key bundle (.hopkeel-keys)"))?;
    Ok(KeyBundle::parse(&text)?)
}

fn team_vault(u: &mut Unlocked, id: EntityId) -> Result<&mut Vault> {
    let v = u.vaults.vault_mut(id)?;
    if !v.is_team() {
        return Err(AppError::invalid("only a team vault has members"));
    }
    Ok(v)
}

impl AppState {
    pub fn list_members(&self, vault_id: &str) -> Result<MembersDto> {
        let id = parse_id(vault_id)?;
        self.with(|u| {
            let me = u.keys.person();
            let v = team_vault(u, id)?;
            let p = v.policy();
            let mut members: Vec<MemberRowDto> = p
                .members
                .iter()
                .map(|m| MemberRowDto {
                    id: m.id.to_string(),
                    name: m.name.clone(),
                    role: if m.role == Role::Admin {
                        VaultRole::Admin
                    } else {
                        VaultRole::Member
                    },
                    you: m.id == me,
                    devices: n32(m.devices.len()),
                    fingerprint: m.devices.first().map(|d| fp(&d.ssh)).unwrap_or_default(),
                    rules: p
                        .grants
                        .iter()
                        .filter(|g| g.person == m.id)
                        .map(|g| AccessRuleDto {
                            area: g.area.clone(),
                            level: g.level.into(),
                        })
                        .collect(),
                })
                .collect();
            members.sort_by_key(|m| m.name.to_lowercase());
            let access_toml = hopkeel_core::policy::Tree::read(&*v, ACCESS_FILE)?
                .and_then(|b| String::from_utf8(b).ok())
                .unwrap_or_default();
            Ok(MembersDto {
                members,
                can_edit: !v.read_only() && v.check_admin().is_ok(),
                access_toml,
            })
        })
    }

    /// Runs `change` on team vault `id` (the core checks the admin), with re-encryption progress
    /// sent as `subject`'s Running events; a re-encryption is then kept until a round pushes it.
    fn member_change<T>(
        &self,
        emitter: Arc<dyn Emitter>,
        id: EntityId,
        subject: impl FnOnce(&Vault) -> Result<String>,
        change: impl FnOnce(
            &mut Vault,
            &dyn Fn(usize, usize),
        ) -> Result<(Vec<PathBuf>, Vec<RotateItem>, T)>,
    ) -> Result<(u32, Vec<RotateItemDto>, T)> {
        self.with(|u| {
            let v = team_vault(u, id)?;
            let base = ReencryptEvent {
                vault_id: id.to_string(),
                subject: subject(v)?,
                secrets: 0,
                people: 0,
                rotate: vec![],
                queued: false,
                recovered: false,
                kept_aside: false,
                phase: ReencryptPhase::Running { done: 0, total: 0 },
            };
            let report = progress(emitter, base.clone());
            let (paths, rotate, out) = change(v, &report)?;
            let secrets = secrets_in(&paths);
            let rotate: Vec<RotateItemDto> = rotate.iter().map(Into::into).collect();
            if secrets > 0 || !rotate.is_empty() {
                self.reencrypts.record(
                    id,
                    ReencryptEvent {
                        secrets,
                        people: n32(v.policy().members.len()),
                        rotate: rotate.clone(),
                        phase: ReencryptPhase::Running {
                            done: secrets,
                            total: secrets,
                        },
                        ..base
                    },
                );
            }
            Ok((secrets, rotate, out))
        })
    }

    pub fn edit_access(
        &self,
        emitter: Arc<dyn Emitter>,
        vault_id: &str,
        person: &str,
        role: MemberRole,
        rules: &[AccessRuleDto],
    ) -> Result<ReencryptPlanDto> {
        let (id, person) = (parse_id(vault_id)?, parse_id(person)?);
        let rules = rules_of(rules);
        let (secrets, _, ()) = self.member_change(
            emitter,
            id,
            |v| name_of(v, person),
            |v, p| Ok((v.edit_access(person, role.into(), &rules, p)?, vec![], ())),
        )?;
        Ok(ReencryptPlanDto { secrets })
    }

    pub fn add_person(
        &self,
        emitter: Arc<dyn Emitter>,
        vault_id: &str,
        path: &str,
        role: MemberRole,
        rules: &[AccessRuleDto],
    ) -> Result<ReencryptPlanDto> {
        let id = parse_id(vault_id)?;
        let bundle = load_bundle(Path::new(path))?;
        self.add_person_bundle(emitter, id, &bundle, role.into(), rules)
    }

    /// Adds the person `bundle` (checked) describes: Add person, or an approved join request.
    pub(crate) fn add_person_bundle(
        &self,
        emitter: Arc<dyn Emitter>,
        id: EntityId,
        bundle: &KeyBundle,
        role: Role,
        rules: &[AccessRuleDto],
    ) -> Result<ReencryptPlanDto> {
        let rules = rules_of(rules);
        let (secrets, _, ()) = self.member_change(
            emitter,
            id,
            |_| Ok(bundle.name.clone()),
            |v, p| Ok((v.add_person(bundle, role, &rules, p)?, vec![], ())),
        )?;
        Ok(ReencryptPlanDto { secrets })
    }

    pub fn remove_person(
        &self,
        emitter: Arc<dyn Emitter>,
        vault_id: &str,
        person: &str,
    ) -> Result<RemovedDto> {
        let (id, person) = (parse_id(vault_id)?, parse_id(person)?);
        let (secrets, rotate, ()) = self.member_change(
            emitter,
            id,
            |v| name_of(v, person),
            |v, p| {
                let (paths, rotate) = v.remove_person(person, p)?;
                Ok((paths, rotate, ()))
            },
        )?;
        Ok(RemovedDto { secrets, rotate })
    }

    /// Saves this person's public keys at `path` (which must end in `.hopkeel-keys`), named
    /// `name` when one is given (the name the admin sees; checked as the bundle checks it).
    pub fn export_my_keys(&self, path: &str, name: Option<&str>) -> Result<()> {
        let path = Path::new(path);
        if path.extension().and_then(|e| e.to_str()) != Some(keybundle::EXTENSION) {
            return Err(AppError::invalid("save the keys as a .hopkeel-keys file"));
        }
        let text = self.with(|u| {
            let mut b = my_bundle(u)?;
            if let Some(n) = name.map(str::trim).filter(|n| !n.is_empty()) {
                n.clone_into(&mut b.name);
            }
            let text = b.to_toml()?;
            // The same checks a reader runs: a bad name never reaches the file.
            KeyBundle::parse(&text)?;
            Ok(text)
        })?;
        std::fs::write(path, text)?;
        Ok(())
    }

    /// What Share my keys… would save: this person's name and devices (public keys only).
    pub fn my_keys(&self) -> Result<KeyBundleDto> {
        self.with(|u| bundle_dto(&my_bundle(u)?))
    }

    /// What Save (`person`) or Add/Approve (None: a new person) would re-encrypt with `role`
    /// and `rules`, which are checked as the change checks them. Admins only; commits nothing.
    pub fn preview_access(
        &self,
        vault_id: &str,
        person: Option<&str>,
        role: MemberRole,
        rules: &[AccessRuleDto],
    ) -> Result<AccessPreviewDto> {
        let id = parse_id(vault_id)?;
        let person = person.map(parse_id).transpose()?;
        let rules = rules_of(rules);
        self.with(|u| {
            let v = team_vault(u, id)?;
            let secrets = v.preview_access(person, role.into(), &rules)?;
            let access_toml = match person {
                Some(p) => v.preview_access_toml(p, role.into(), &rules)?,
                None => String::new(),
            };
            Ok(AccessPreviewDto {
                secrets,
                access_toml,
            })
        })
    }

    /// What removing `person` would re-encrypt, and what they could read before (to rotate):
    /// the Remove confirm's figures. Admins only; commits nothing.
    pub fn preview_remove(&self, vault_id: &str, person: &str) -> Result<RemovedDto> {
        let (id, person) = (parse_id(vault_id)?, parse_id(person)?);
        self.with(|u| {
            let (secrets, rotate) = team_vault(u, id)?.preview_remove(person)?;
            Ok(RemovedDto {
                secrets,
                rotate: rotate.iter().map(Into::into).collect(),
            })
        })
    }

    /// What replacing the devices of the member the key file at `path` names would do. Admins
    /// only (checked in the core); commits nothing.
    pub fn preview_replace_devices(
        &self,
        vault_id: &str,
        path: &str,
    ) -> Result<ReplaceDevicesPreviewDto> {
        let id = parse_id(vault_id)?;
        let bundle = load_bundle(Path::new(path))?;
        self.with(|u| {
            let r = team_vault(u, id)?.preview_replace_devices(&bundle)?;
            let dev = |d: &Device| BundleDeviceDto {
                name: d.name.clone(),
                fingerprint: fp(&d.ssh),
            };
            Ok(ReplaceDevicesPreviewDto {
                digest: replace_digest(&bundle, team_vault(u, id)?)?,
                person: bundle.person.to_string(),
                name: r.member.name.clone(),
                added: r.added.iter().map(dev).collect(),
                removed: r.removed.iter().map(dev).collect(),
                recovery_changed: r.recovery_changed,
                recovery: bundle.recovery_fingerprint(),
                rotate: r.rotate.iter().map(Into::into).collect(),
            })
        })
    }

    /// Replaces the devices (and recovery key) of the member the key file at `path` names, as
    /// one signed commit with its re-encryption; refused unless the file is still the one
    /// previewed (`digest`). Returns what the removed devices could read, to rotate.
    pub fn replace_devices(
        &self,
        emitter: Arc<dyn Emitter>,
        vault_id: &str,
        path: &str,
        digest: &str,
    ) -> Result<RemovedDto> {
        let id = parse_id(vault_id)?;
        let bundle = load_bundle(Path::new(path))?;
        let (secrets, rotate, ()) = self.member_change(
            emitter,
            id,
            |v| name_of(v, bundle.person),
            |v, p| {
                // Bound to what was shown: the same file and the same vault state.
                if replace_digest(&bundle, v)? != digest {
                    return Err(AppError::new(
                        "Conflict",
                        "the key file or the vault changed since it was shown: open it again",
                    ));
                }
                let (paths, r) = v.replace_devices(&bundle, p)?;
                Ok((paths, r.rotate, ()))
            },
        )?;
        Ok(RemovedDto { secrets, rotate })
    }

    pub fn read_key_bundle(&self, path: &str) -> Result<KeyBundleDto> {
        self.with(|_| Ok(()))?;
        bundle_dto(&load_bundle(Path::new(path))?)
    }
}

/// What "Replace devices" binds to: the key file's digest and the vault's head, so a file or a
/// vault change after the preview is refused (the preview's figures are those of that head).
fn replace_digest(b: &KeyBundle, v: &Vault) -> Result<String> {
    use sha2::Digest;
    let head = match v.store() {
        Some(st) => st.head()?.map(|h| h.0).unwrap_or_default(),
        None => String::new(),
    };
    let d = sha2::Sha256::new()
        .chain_update(b.digest()?.as_bytes())
        .chain_update(b"\0")
        .chain_update(head.as_bytes())
        .finalize();
    Ok(format!("{d:x}"))
}

fn bundle_dto(b: &KeyBundle) -> Result<KeyBundleDto> {
    Ok(KeyBundleDto {
        name: b.name.clone(),
        devices: bundle_devices(b),
        fingerprint: b.fingerprint()?,
        recovery: b.recovery_fingerprint(),
    })
}

fn name_of(v: &Vault, person: EntityId) -> Result<String> {
    v.policy()
        .member(person)
        .map(|m| m.name.clone())
        .ok_or_else(|| AppError::not_found("member"))
}

#[tauri::command]
#[specta::specta]
pub async fn list_members(state: State<'_, Arc<AppState>>, vault_id: String) -> Result<MembersDto> {
    blocking(state.inner(), move |s| s.list_members(&vault_id)).await
}

/// Sets a member's role and folder rules (admins only, checked in the core).
#[tauri::command]
#[specta::specta]
pub async fn edit_access(
    app: AppHandle,
    state: State<'_, Arc<AppState>>,
    vault_id: String,
    person: String,
    role: MemberRole,
    rules: Vec<AccessRuleDto>,
) -> Result<ReencryptPlanDto> {
    let emitter: Arc<dyn Emitter> = Arc::new(AppEmitter(app));
    blocking(state.inner(), move |s| {
        s.edit_access(emitter, &vault_id, &person, role, &rules)
    })
    .await
}

/// Adds the person a `.hopkeel-keys` file at `path` describes (read and checked again here).
#[tauri::command]
#[specta::specta]
pub async fn add_person(
    app: AppHandle,
    state: State<'_, Arc<AppState>>,
    vault_id: String,
    path: String,
    role: MemberRole,
    rules: Vec<AccessRuleDto>,
) -> Result<ReencryptPlanDto> {
    let emitter: Arc<dyn Emitter> = Arc::new(AppEmitter(app));
    blocking(state.inner(), move |s| {
        s.add_person(emitter, &vault_id, &path, role, &rules)
    })
    .await
}

/// Removes a person; returns what they could read before, to rotate.
#[tauri::command]
#[specta::specta]
pub async fn remove_person(
    app: AppHandle,
    state: State<'_, Arc<AppState>>,
    vault_id: String,
    person: String,
) -> Result<RemovedDto> {
    let emitter: Arc<dyn Emitter> = Arc::new(AppEmitter(app));
    blocking(state.inner(), move |s| {
        s.remove_person(emitter, &vault_id, &person)
    })
    .await
}

/// Saves this person's public keys at `path`; `name` is what the admin sees (None: as listed).
#[tauri::command]
#[specta::specta]
pub async fn export_my_keys(
    state: State<'_, Arc<AppState>>,
    path: String,
    name: Option<String>,
) -> Result<()> {
    blocking(state.inner(), move |s| {
        s.export_my_keys(&path, name.as_deref())
    })
    .await
}

/// What Share my keys… saves: this person's name and devices, public keys only.
#[tauri::command]
#[specta::specta]
pub async fn my_keys(state: State<'_, Arc<AppState>>) -> Result<KeyBundleDto> {
    blocking(state.inner(), |s| s.my_keys()).await
}

/// How many secrets Save (`person`), Add or Approve (None) would re-encrypt; refuses the rules
/// the change would refuse, with the reason. Commits nothing.
#[tauri::command]
#[specta::specta]
pub async fn preview_access(
    state: State<'_, Arc<AppState>>,
    vault_id: String,
    person: Option<String>,
    role: MemberRole,
    rules: Vec<AccessRuleDto>,
) -> Result<AccessPreviewDto> {
    blocking(state.inner(), move |s| {
        s.preview_access(&vault_id, person.as_deref(), role, &rules)
    })
    .await
}

/// What removing `person` would re-encrypt and what they could read before. Commits nothing.
#[tauri::command]
#[specta::specta]
pub async fn preview_remove(
    state: State<'_, Arc<AppState>>,
    vault_id: String,
    person: String,
) -> Result<RemovedDto> {
    blocking(state.inner(), move |s| s.preview_remove(&vault_id, &person)).await
}

/// What "Replace devices from key file…" would change for the member the file names. Commits
/// nothing.
#[tauri::command]
#[specta::specta]
pub async fn preview_replace_devices(
    state: State<'_, Arc<AppState>>,
    vault_id: String,
    path: String,
) -> Result<ReplaceDevicesPreviewDto> {
    blocking(state.inner(), move |s| {
        s.preview_replace_devices(&vault_id, &path)
    })
    .await
}

/// Replaces a member's devices from their key file (the one previewed: `digest`); returns what the
/// removed devices could read, to rotate.
#[tauri::command]
#[specta::specta]
pub async fn replace_devices(
    app: AppHandle,
    state: State<'_, Arc<AppState>>,
    vault_id: String,
    path: String,
    digest: String,
) -> Result<RemovedDto> {
    let emitter: Arc<dyn Emitter> = Arc::new(AppEmitter(app));
    blocking(state.inner(), move |s| {
        s.replace_devices(emitter, &vault_id, &path, &digest)
    })
    .await
}

#[tauri::command]
#[specta::specta]
pub async fn read_key_bundle(
    state: State<'_, Arc<AppState>>,
    path: String,
) -> Result<KeyBundleDto> {
    blocking(state.inner(), move |s| s.read_key_bundle(&path)).await
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::commands::vaults::tests::{app, bare, emitter, form};
    use crate::sync_service::{round, Op};

    fn rule(area: &str, level: LevelDto) -> AccessRuleDto {
        AccessRuleDto {
            area: area.into(),
            level,
        }
    }

    /// Ben's laptop was recovered: his team vault is read-only with the named reason until Ana
    /// runs "Replace devices from key file" with the key file he sends; the replace is bound to
    /// the file she previewed, admin-only, and then Ben's vault is writable again.
    #[tokio::test(flavor = "multi_thread")]
    async fn replace_devices_from_a_recovered_key_file() {
        let (_r, url) = bare();
        let (_da, a) = app().await;
        let v = a
            .create_team_vault(emitter(), "Platform".into(), form(&url))
            .await
            .unwrap();
        let id = parse_id(&v.id).unwrap();
        let (db, b) = crate::state::test_support::state();
        let rec = b
            .setup("correct horse battery".into(), "ben".into())
            .unwrap();
        let rk: String = serde_json::from_value(serde_json::to_value(&rec).unwrap()).unwrap();
        let b = Arc::new(b);
        let file = db.path().join("ben.hopkeel-keys");
        let file = file.to_str().unwrap().to_owned();
        b.export_my_keys(&file, None).unwrap();
        a.add_person(
            emitter(),
            &v.id,
            &file,
            MemberRole::Member,
            &[rule("prod/", LevelDto::Viewer)],
        )
        .unwrap();
        round(&a, emitter(), id, Op::SyncNow).await.unwrap();
        b.add_team_vault(emitter(), form(&url)).await.unwrap();
        b.trust_first_use(v.id.clone()).unwrap();
        // Ben recovers (his only device): the team vault is read-only, named.
        b.lock().await.unwrap();
        b.recover(rk, "new passphrase!".into(), "ben2".into())
            .unwrap();
        let row = b
            .list_vaults()
            .unwrap()
            .into_iter()
            .find(|r| r.id == v.id)
            .unwrap();
        assert!(matches!(
            row.read_only_reason,
            Some(super::super::vaults::ReadOnlyReason::Recovered { .. })
        ));
        b.export_my_keys(&file, None).unwrap();
        // Ben himself can't run it (not an admin).
        assert_eq!(
            b.preview_replace_devices(&v.id, &file).unwrap_err().kind,
            "Forbidden"
        );
        let p = a.preview_replace_devices(&v.id, &file).unwrap();
        let new_fp = b
            .with(|u| Ok(u.keys.public_key().fingerprint(HashAlg::Sha256).to_string()))
            .unwrap();
        assert_eq!(
            p.added
                .iter()
                .map(|d| d.fingerprint.clone())
                .collect::<Vec<_>>(),
            [new_fp]
        );
        assert_eq!(p.removed.len(), 1);
        assert!(!p.recovery_changed, "a recovery keeps the recovery key");
        assert_eq!(
            a.replace_devices(emitter(), &v.id, &file, "0000")
                .unwrap_err()
                .kind,
            "Conflict",
            "bound to the file shown"
        );
        // A vault change between the preview and the replace: refused, shown again.
        a.save_host(crate::commands::vaults::tests::host(&v.id, "meanwhile"))
            .unwrap();
        assert_eq!(
            a.replace_devices(emitter(), &v.id, &file, &p.digest)
                .unwrap_err()
                .kind,
            "Conflict",
            "the vault changed since the preview"
        );
        let p = a.preview_replace_devices(&v.id, &file).unwrap();
        let out = a
            .replace_devices(emitter(), &v.id, &file, &p.digest)
            .unwrap();
        assert_eq!(out.rotate, p.rotate);
        round(&a, emitter(), id, Op::SyncNow).await.unwrap();
        round(&b, emitter(), id, Op::SyncNow).await.unwrap();
        let row = b
            .list_vaults()
            .unwrap()
            .into_iter()
            .find(|r| r.id == v.id)
            .unwrap();
        assert!(!row.read_only && row.read_only_reason.is_none(), "{row:?}");
        // The recovered marker is cleared for this vault: a later removal of this device here
        // is no longer called a recovery.
        assert!(!hopkeel_core::crypto::KeyStore::recovered_pending(
            &b.paths.keys,
            id
        ));
        let (dc, other) = app().await;
        let mut third = other.with(|u| my_bundle(u)).unwrap();
        third.person = b.with(|u| Ok(u.keys.person())).unwrap();
        let file3 = dc.path().join("third.hopkeel-keys");
        std::fs::write(&file3, third.to_toml().unwrap()).unwrap();
        let file3 = file3.to_str().unwrap();
        let p = a.preview_replace_devices(&v.id, file3).unwrap();
        a.replace_devices(emitter(), &v.id, file3, &p.digest)
            .unwrap();
        round(&a, emitter(), id, Op::SyncNow).await.unwrap();
        round(&b, emitter(), id, Op::SyncNow).await.unwrap();
        let row = b
            .list_vaults()
            .unwrap()
            .into_iter()
            .find(|r| r.id == v.id)
            .unwrap();
        assert_eq!(
            row.read_only_reason,
            Some(super::super::vaults::ReadOnlyReason::NotAMember),
            "{row:?}"
        );
    }

    /// Ana (admin) adds Ben from the key file Ben saved; Ben clones and is a real member who is
    /// not an admin: "Push my version" and every access change are refused for him.
    #[tokio::test(flavor = "multi_thread")]
    async fn push_my_version_refused_for_a_real_non_admin_member() {
        let (_r, url) = bare();
        let (_da, a) = app().await;
        let v = a
            .create_team_vault(emitter(), "Platform".into(), form(&url))
            .await
            .unwrap();
        let id = parse_id(&v.id).unwrap();
        let (db, b) = app().await;
        let file = db.path().join("ben.hopkeel-keys");
        let file = file.to_str().unwrap();
        assert_eq!(
            b.export_my_keys(&file.replace(".hopkeel-keys", ".txt"), None)
                .unwrap_err()
                .kind,
            "InvalidInput"
        );
        b.export_my_keys(file, None).unwrap();
        let shown = a.read_key_bundle(file).unwrap();
        let ben = b.with(|u| Ok(u.keys.person())).unwrap();
        let ben_fp = b
            .with(|u| Ok(u.keys.public_key().fingerprint(HashAlg::Sha256).to_string()))
            .unwrap();
        assert_eq!(shown.fingerprint, ben_fp);
        let plan = a
            .add_person(
                emitter(),
                &v.id,
                file,
                MemberRole::Member,
                &[rule("prod/", LevelDto::Editor)],
            )
            .unwrap();
        assert_eq!(plan.secrets, 0);
        assert_eq!(
            round(&a, emitter(), id, Op::SyncNow).await.unwrap(),
            SyncStateDto::UpToDate
        );
        let listed = a.list_members(&v.id).unwrap();
        assert!(listed.can_edit);
        assert_eq!(listed.members.len(), 2);
        let m = listed
            .members
            .iter()
            .find(|m| m.id == ben.to_string())
            .unwrap();
        assert_eq!(
            (m.role, m.fingerprint.as_str()),
            (VaultRole::Member, ben_fp.as_str())
        );
        assert_eq!(m.rules, vec![rule("prod/", LevelDto::Editor)]);
        assert!(listed.access_toml.contains("prod/"));
        // "Show as access.toml" shows the file as Save would leave it, not as it is.
        let next = a
            .preview_access(
                &v.id,
                Some(&ben.to_string()),
                MemberRole::Member,
                &[rule("staging", LevelDto::Viewer)],
            )
            .unwrap();
        assert!(
            next.access_toml.contains("staging/"),
            "{}",
            next.access_toml
        );
        assert!(!next.access_toml.contains("prod/"), "{}", next.access_toml);

        let f = b.add_team_vault(emitter(), form(&url)).await.unwrap();
        let joined = b.trust_first_use(f.vault_id).unwrap();
        assert!(!joined.read_only, "a member");
        assert_eq!(joined.role, VaultRole::Member);
        // Ben writes himself in as an admin locally: every check reads the trusted policy, which
        // still says member, so nothing below is let through.
        b.with(|u| {
            let v = u.vaults.vault_mut(id)?;
            let mut me = v.policy().member(ben).cloned().unwrap();
            me.role = Role::Admin;
            v.put_members(&me)?;
            Ok(())
        })
        .unwrap();
        let e = b.push_my_version(emitter(), &v.id, true).await.unwrap_err();
        assert_eq!(e.kind, "Forbidden", "{e:?}");
        assert!(!b.list_members(&v.id).unwrap().can_edit);
        let admin = a.with(|u| Ok(u.keys.person())).unwrap().to_string();
        let e = b
            .edit_access(emitter(), &v.id, &admin, MemberRole::Member, &[])
            .unwrap_err();
        assert_eq!(e.kind, "Forbidden", "{e:?}");
        let e = b.remove_person(emitter(), &v.id, &admin).unwrap_err();
        assert_eq!(e.kind, "Forbidden", "{e:?}");
        // The previews tell a member nothing either (what admins read, what to rotate).
        let e = b
            .preview_access(&v.id, Some(&admin), MemberRole::Member, &[])
            .unwrap_err();
        assert_eq!(e.kind, "Forbidden", "{e:?}");
        let e = b
            .preview_access(&v.id, None, MemberRole::Member, &[])
            .unwrap_err();
        assert_eq!(e.kind, "Forbidden", "{e:?}");
        let e = b.preview_remove(&v.id, &admin).unwrap_err();
        assert_eq!(e.kind, "Forbidden", "{e:?}");

        // The admin edits and removes Ben; the last admin can't go.
        a.edit_access(
            emitter(),
            &v.id,
            &ben.to_string(),
            MemberRole::Member,
            &[rule("prod/", LevelDto::Viewer)],
        )
        .unwrap();
        let e = a.remove_person(emitter(), &v.id, &admin).unwrap_err();
        assert_eq!(e.kind, "Conflict", "{e:?}");
        let gone = a.remove_person(emitter(), &v.id, &ben.to_string()).unwrap();
        assert!(gone.rotate.is_empty(), "no secrets: {gone:?}");
        assert_eq!(a.list_members(&v.id).unwrap().members.len(), 1);
    }

    fn rr(resealed: &[RotateItemDto], refused: bool) -> RoundReseal<'_> {
        RoundReseal {
            resealed,
            refused,
            recovered: false,
            kept_aside: false,
        }
    }

    #[test]
    fn a_recovery_is_reported_once() {
        let r = Reencrypts::default();
        let v = EntityId::new();
        let rec = RoundReseal {
            resealed: &[],
            refused: false,
            recovered: true,
            kept_aside: false,
        };
        let e = r.after_round(v, &SyncStateDto::UpToDate, &rec, 5).unwrap();
        assert!(e.recovered && e.secrets == 0);
        assert_eq!(
            r.after_round(v, &SyncStateDto::UpToDate, &rr(&[], false), 6),
            None
        );
    }

    fn removal(v: EntityId) -> ReencryptEvent {
        ReencryptEvent {
            vault_id: v.to_string(),
            subject: "old-laptop".into(),
            secrets: 42,
            people: 3,
            rotate: vec![RotateItemDto {
                secret: EntityId::new().to_string(),
                label: "prod-deploy".into(),
                kind: "SSH key".into(),
            }],
            queued: false,
            recovered: false,
            kept_aside: false,
            phase: ReencryptPhase::Running {
                done: 42,
                total: 42,
            },
        }
    }

    #[test]
    fn a_pending_reencryption_reports_failed_until_pushed() {
        let r = Reencrypts::default();
        let v = EntityId::new();
        assert_eq!(
            r.after_round(v, &SyncStateDto::UpToDate, &rr(&[], false), 1),
            None
        );
        r.record(v, removal(v));
        let e = r
            .after_round(
                v,
                &SyncStateDto::PushFailed {
                    reason: "remote ahead".into(),
                },
                &rr(&[], false),
                2,
            )
            .unwrap();
        assert!(
            matches!(&e.phase, ReencryptPhase::Failed { reason } if reason.contains("remote ahead"))
        );
        assert_eq!(e.rotate.len(), 1, "the rotation list stays with it");
        let e = r
            .after_round(v, &SyncStateDto::UpToDate, &rr(&[], false), 3)
            .unwrap();
        assert_eq!(e.phase, ReencryptPhase::Done { at: 3 });
        assert_eq!(
            r.after_round(v, &SyncStateDto::UpToDate, &rr(&[], false), 4),
            None
        );
    }

    #[test]
    fn a_round_that_resealed_queued_secrets_reports_them() {
        let r = Reencrypts::default();
        let v = EntityId::new();
        let items = removal(v).rotate;
        let e = r
            .after_round(v, &SyncStateDto::UpToDate, &rr(&items, false), 9)
            .unwrap();
        assert!(e.queued && e.subject.is_empty());
        assert_eq!(e.rotate, items, "what was re-sealed is what to rotate");
        assert_eq!((e.secrets, e.phase), (1, ReencryptPhase::Done { at: 9 }));
        // A refused re-seal is a failed event with the reason, every round until resolved.
        let refused = SyncStateDto::LocalChangesRefused {
            count: 2,
            reason: "Only an admin or someone who can read x can make this change".into(),
        };
        for _ in 0..2 {
            let e = r.after_round(v, &refused, &rr(&[], true), 10).unwrap();
            assert!(
                matches!(&e.phase, ReencryptPhase::Failed { reason } if reason.contains("Only an admin")),
                "{e:?}"
            );
        }
        assert_eq!(
            r.after_round(v, &SyncStateDto::UpToDate, &rr(&[], false), 11),
            None
        );
    }

    #[test]
    fn progress_sends_running_steps_with_labels_only() {
        #[derive(Default)]
        struct Rec(Mutex<Vec<ReencryptEvent>>);
        impl Emitter for Rec {
            fn prompt(&self, _: &crate::commands::prompt::PromptRequest) {}
            fn reencrypt(&self, e: &ReencryptEvent) {
                guard(&self.0).push(e.clone());
            }
        }
        let rec = Arc::new(Rec::default());
        let v = EntityId::new();
        let p = progress(rec.clone(), removal(v));
        p(1, 2);
        p(2, 2);
        let got = guard(&rec.0).clone();
        assert_eq!(got.len(), 2);
        assert_eq!(got[0].phase, ReencryptPhase::Running { done: 1, total: 2 });
        assert_eq!(got[1].secrets, 2);
    }

    /// The figures the confirms show before anything is committed, the rule check behind them,
    /// Share my keys…'s preview and name, and the invite summary Join shows.
    #[tokio::test(flavor = "multi_thread")]
    async fn previews_share_my_keys_and_invite_summary() {
        let (_r, url) = bare();
        let (_da, a) = app().await;
        let v = a
            .create_team_vault(emitter(), "Platform".into(), form(&url))
            .await
            .unwrap();
        let me = a.with(|u| Ok(u.keys.person().to_string())).unwrap();
        let ok = a
            .preview_access(
                &v.id,
                None,
                MemberRole::Member,
                &[rule("prod", LevelDto::Viewer)],
            )
            .unwrap();
        assert_eq!(ok.secrets, 0);
        // "Show as access.toml" is the file as Save would leave it (nothing for someone new).
        assert!(ok.access_toml.is_empty());
        for bad in ["café", "a/../b", "con"] {
            let e = a
                .preview_access(
                    &v.id,
                    Some(&me),
                    MemberRole::Member,
                    &[rule(bad, LevelDto::Viewer)],
                )
                .unwrap_err();
            assert!(
                matches!(e.kind.as_str(), "InvalidInput" | "Parse"),
                "{bad}: {e:?}"
            );
        }
        let gone = a.preview_remove(&v.id, &me).unwrap();
        assert_eq!((gone.secrets, gone.rotate.len()), (0, 0));
        assert_eq!(
            a.list_members(&v.id).unwrap().members.len(),
            1,
            "nothing committed"
        );
        // Share my keys…: the preview, then the file under the name typed.
        let (db, b) = app().await;
        let mine = b.my_keys().unwrap();
        assert_eq!(mine.devices.len(), 1);
        let file = db.path().join("m.hopkeel-keys");
        let file = file.to_str().unwrap();
        b.export_my_keys(file, Some("  Marco ")).unwrap();
        let read = a.read_key_bundle(file).unwrap();
        assert_eq!(read.name, "Marco");
        assert_eq!(read.fingerprint, mine.fingerprint);
        b.export_my_keys(file, Some("")).unwrap();
        assert_eq!(a.read_key_bundle(file).unwrap().name, mine.name);
        // Join's summary: the url and admin, never the code; junk says why.
        let made = a.create_invite(&v.id, &[]).unwrap();
        let code = hopkeel_core::invite::InviteCode::parse(&made.code).unwrap();
        let remote = "git@git.example.com:platform/vault.git";
        let text = hopkeel_core::invite::invite_text(remote, None, &mine.fingerprint, &code);
        let text = secrecy::ExposeSecret::expose_secret(&text).to_owned();
        let sum = crate::commands::invites::read_invite(text).unwrap();
        assert_eq!(
            (sum.url.as_str(), sum.admin.as_str()),
            (remote, mine.fingerprint.as_str())
        );
        assert!(!sum.ca);
        assert!(!format!("{sum:?}").contains(&made.code.replace('-', "")));
        assert!(crate::commands::invites::read_invite("hello".into()).is_err());
    }
}
