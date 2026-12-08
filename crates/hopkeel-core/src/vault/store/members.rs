//! Members changes (spec §6.4, M3-R6): admin-only, checked here in the core against the trusted
//! policy, each one signed change with its re-encryption (Task 13) in the same commit. Git team
//! vaults have two roles (owner, 2026-11-23): admins add and remove people and make admins;
//! every member reads and changes everything.
use std::path::{Path, PathBuf};

use super::reseal::is_admin;
use super::rotation::Removal;
use super::{now, Vault};
use crate::keybundle::{check_name, KeyBundle};
use crate::model::EntityId;
use crate::pairing::PairDevice;
use crate::policy::{
    canon_age, rotation_list, same_key_text, secret_of, Device, Member, Role, RotateItem, Tree,
    MEMBERS_DIR,
};

use crate::{CoreError, Result};

/// What "Replace devices from key file" would do to one member (the confirm's figures).
#[derive(Debug)]
pub struct DeviceReplacement {
    /// The member as it would be written.
    pub member: Member,
    /// Devices the file adds (not listed before, by id and key).
    pub added: Vec<Device>,
    /// Devices it removes.
    pub removed: Vec<Device>,
    /// The file names another recovery key than the vault lists.
    pub recovery_changed: bool,
    /// What the removed devices could read (to rotate: git history keeps it).
    pub rotate: Vec<RotateItem>,
}

/// What adding or removing one of this person's own devices did.
#[derive(Debug, Default)]
pub struct DeviceChange {
    pub paths: Vec<PathBuf>,
    /// What the removed device could read before (to rotate); empty for an add.
    pub rotate: Vec<RotateItem>,
    /// Secrets this device could not re-seal (it can't open them), left for another member: an
    /// added device can't open them yet; a removed one still can.
    pub waiting: u32,
}

impl Vault {
    /// This device's person's entry, which must list this device (id and key): the only one
    /// whose devices it may change. The working tree's, which own-device changes are made on.
    fn own_member(&self) -> Result<(EntityId, Member)> {
        let s = self.signer.as_ref().ok_or(CoreError::ReadOnlyVault)?;
        let key = s
            .public_key()
            .to_openssh()
            .map_err(|e| CoreError::Crypto(e.to_string()))?;
        let m = self
            .policy
            .member(s.person())
            .filter(|m| {
                m.devices
                    .iter()
                    .any(|d| d.id == s.device() && same_key_text(&d.ssh, &key))
            })
            .cloned()
            .ok_or_else(|| {
                CoreError::Forbidden("this device is not one of your devices in this vault".into())
            })?;
        Ok((s.device(), m))
    }

    /// Adds `d` to this person's own devices (M3-R7: allowed for a non-admin, signed by one of
    /// their devices) and re-seals for it, as one change. Refused for a device id or key anyone
    /// here already has. A non-admin re-seals only what they may write (`waiting` counts the rest).
    pub fn add_own_device(
        &mut self,
        d: &PairDevice,
        progress: &dyn Fn(usize, usize),
    ) -> Result<DeviceChange> {
        self.guard.writable()?;
        d.check()?;
        let (me, mut m) = self.own_member()?;
        let taken = self
            .policy
            .members
            .iter()
            .flat_map(|o| &o.devices)
            .any(|o| o.id == d.id || same_key_text(&o.ssh, &d.ssh));
        if taken {
            return Err(CoreError::Conflict(
                "that device is already in this vault".into(),
            ));
        }
        // Its age key: no one's now (device or recovery), never listed in history (review M4).
        let age = crate::policy::canon_age(&d.age);
        let held = self.policy.members.iter().any(|o| {
            crate::policy::canon_age(&o.recovery) == age
                || o.devices
                    .iter()
                    .any(|x| crate::policy::canon_age(&x.age) == age)
        });
        let listed = match self.repo.as_deref().map(|r| (r, r.head())) {
            Some((r, Ok(Some(h)))) => crate::policy::ages_in_history(r, &h)?.contains(&age),
            Some((_, Err(e))) => return Err(e),
            _ => false,
        };
        if held || listed {
            return Err(CoreError::Conflict(
                "that device's key is already used in this vault".into(),
            ));
        }
        m.devices.push(Device {
            id: d.id,
            name: d.name.clone(),
            age: d.age.clone(),
            ssh: d.ssh.clone(),
            added: now(),
            added_by: Some(me),
        });
        let name = d.name.clone();
        let mut waiting = 0;
        let paths = self.batch(
            |_| format!("device: add {name}"),
            |v| {
                let mut paths = v.put_members(&m)?;
                let (more, w) = v.reseal_what_i_may(progress)?;
                waiting = w;
                paths.extend(more);
                Ok(paths)
            },
        )?;
        Ok(DeviceChange {
            paths,
            rotate: vec![],
            waiting,
        })
    }

    /// Renames one of this person's own devices, as one change.
    pub fn rename_own_device(&mut self, id: EntityId, name: &str) -> Result<Vec<PathBuf>> {
        self.guard.writable()?;
        let name = name.trim();
        check_name("a device name", name)?;
        let (_, mut m) = self.own_member()?;
        let d = m
            .devices
            .iter_mut()
            .find(|d| d.id == id)
            .ok_or_else(|| CoreError::NotFound(format!("device {id}")))?;
        name.clone_into(&mut d.name);
        self.batch(|_| format!("device: rename {name}"), |v| v.put_members(&m))
    }

    /// Removes one of this person's own devices, never this one, and re-seals so it can't open
    /// what is sealed from now on, as one change. Returns what it could read before (to rotate).
    pub fn remove_own_device(
        &mut self,
        id: EntityId,
        progress: &dyn Fn(usize, usize),
    ) -> Result<DeviceChange> {
        self.guard.writable()?;
        let (m, gone) = self.own_removal(id)?;
        let rotate = rotation_list(&self.policy, &[id], &*self)?;
        // Recorded in the revoke's own change: peers take a member's own new list (lists only
        // ever add work).
        let before = self.policy.clone();
        let list = self.plan_rotation(&Removal {
            before: &before,
            gone: &[id],
            person: m.id,
            name: m.name.clone(),
            device: Some(gone.name.clone()),
        })?;
        let mut waiting = 0;
        let paths = self.batch(
            |_| format!("device: remove {}", gone.name),
            |v| {
                let mut paths = v.put_members(&m)?;
                let (more, w) = v.reseal_what_i_may(progress)?;
                waiting = w;
                paths.extend(more);
                if let Some(l) = &list {
                    paths.extend(v.put_rotation_list(l)?);
                }
                Ok(paths)
            },
        )?;
        Ok(DeviceChange {
            paths,
            rotate,
            waiting,
        })
    }

    /// This person's members entry without device `id` (never this device), and the removed
    /// device: what `remove_own_device` writes and `preview_remove_own_device` checks.
    fn own_removal(&self, id: EntityId) -> Result<(Member, Device)> {
        let (me, mut m) = self.own_member()?;
        if id == me {
            return Err(CoreError::Conflict(
                "This is the device you're using. Revoke it from another of your devices.".into(),
            ));
        }
        let gone = m
            .devices
            .iter()
            .find(|d| d.id == id)
            .cloned()
            .ok_or_else(|| CoreError::NotFound(format!("device {id}")))?;
        m.devices.retain(|d| d.id != id);
        Ok((m, gone))
    }

    /// What revoking own device `id` here would do, without changing anything: the secrets this
    /// person reads (every one: each is re-encrypted without the device), what the device could
    /// read, to rotate, and whether this device may re-encrypt all of them (every member may).
    pub fn preview_remove_own_device(&self, id: EntityId) -> Result<(u32, Vec<RotateItem>, bool)> {
        self.own_removal(id)?;
        let rotate = rotation_list(&self.policy, &[id], self)?;
        let n = Tree::list(self)?
            .iter()
            .filter(|p| secret_of(p).is_some())
            .count();
        Ok((u32::try_from(n).unwrap_or(u32::MAX), rotate, true))
    }

    /// Sets this person's own recovery recipient to `new` (regenerate_recovery: M3-R7's
    /// self-service exception, signed by one of their devices; role, name and devices unchanged)
    /// and re-seals for it, as one change (`waiting` counts what this device couldn't open).
    /// None: already `new`, nothing to do.
    pub fn change_own_recovery(
        &mut self,
        new: &age::x25519::Recipient,
        progress: &dyn Fn(usize, usize),
    ) -> Result<Option<DeviceChange>> {
        self.guard.writable()?;
        let (_, mut m) = self.own_member()?;
        let new = new.to_string();
        if m.recovery == new {
            return Ok(None);
        }
        let taken = self
            .policy
            .members
            .iter()
            .filter(|o| o.id != m.id)
            .any(|o| {
                canon_age(&o.recovery) == new || o.devices.iter().any(|d| canon_age(&d.age) == new)
            });
        if taken {
            return Err(CoreError::Conflict(
                "that recovery key belongs to someone else in this vault".into(),
            ));
        }
        m.recovery = new;
        let mut waiting = 0;
        let paths = self.batch(
            |_| "recovery: replace".to_string(),
            |v| {
                let mut paths = v.put_members(&m)?;
                let (more, w) = v.reseal_what_i_may(progress)?;
                waiting = w;
                paths.extend(more);
                Ok(paths)
            },
        )?;
        Ok(Some(DeviceChange {
            paths,
            rotate: vec![],
            waiting,
        }))
    }

    /// Refused unless this device is an admin of this team vault under the trusted policy (the
    /// working tree's only before a creator's first push, as `open_clone` reads membership).
    pub fn check_admin(&self) -> Result<()> {
        if !self.team {
            return Err(CoreError::InvalidInput(
                "only a team vault has members".into(),
            ));
        }
        let policy = self.admin_policy();
        match &self.signer {
            Some(s) if is_admin(policy, &**s) => Ok(()),
            _ => Err(CoreError::Forbidden(
                "only an admin can change members".into(),
            )),
        }
    }

    /// Admins other than `person` in the working tree.
    fn other_admins(&self, person: EntityId) -> usize {
        self.policy
            .members
            .iter()
            .filter(|m| m.role == Role::Admin && m.id != person)
            .count()
    }

    /// Make `person` an admin or a member (Make admin). Refused unless this device is an admin
    /// under the trusted policy, and when it would leave no admin. Who reads what doesn't change
    /// (every member reads everything), so nothing is re-encrypted.
    pub fn set_role(&mut self, person: EntityId, role: Role) -> Result<Vec<PathBuf>> {
        self.check_admin()?;
        self.guard.writable()?;
        let mut m = self
            .policy
            .member(person)
            .cloned()
            .ok_or_else(|| CoreError::NotFound(format!("member {person}")))?;
        if role != Role::Admin && m.role == Role::Admin && self.other_admins(person) == 0 {
            return Err(CoreError::Conflict(
                "the last admin can't be made a member: make someone else an admin first".into(),
            ));
        }
        if m.role == role {
            return Ok(vec![]);
        }
        m.role = role;
        let name = m.name.clone();
        self.batch(|_| format!("member: role of {name}"), |v| v.put_members(&m))
    }

    /// Rename `person` (admins only, owner T9e): the name every member sees, in the list and the history. Refused
    /// when `name` is empty after trimming, or another member already has it (case aside). The file keeps its name,
    /// and nobody's access changes, so nothing is re-encrypted.
    pub fn rename_member(&mut self, person: EntityId, name: &str) -> Result<Vec<PathBuf>> {
        self.check_admin()?;
        self.guard.writable()?;
        let name: String = {
            use unicode_normalization::UnicodeNormalization;
            crate::change::summary::clean(name).trim().nfc().collect()
        };
        if name.is_empty() {
            return Err(CoreError::InvalidInput("enter a name".into()));
        }
        if name.chars().count() > MEMBER_NAME_MAX {
            return Err(CoreError::InvalidInput(format!(
                "a name can be at most {MEMBER_NAME_MAX} characters"
            )));
        }
        let mut m = self
            .policy
            .member(person)
            .cloned()
            .ok_or_else(|| CoreError::NotFound(format!("member {person}")))?;
        if let Some(o) = self
            .policy
            .members
            .iter()
            .find(|o| o.id != person && name_key(&o.name) == name_key(&name))
        {
            return Err(CoreError::NameTaken(format!(
                "{} is already in this vault: pick another name",
                o.name
            )));
        }
        if m.name == name {
            return Ok(vec![]);
        }
        let old = std::mem::replace(&mut m.name, name.clone());
        self.batch(
            |_| format!("member: rename {old} to {name}"),
            |v| v.put_members(&m),
        )
    }

    /// Add the person `bundle` describes (already checked by `KeyBundle::parse`), with `role`, as
    /// one change that re-seals every secret to them too. Refused for a person already listed or
    /// a device key another member has.
    pub fn add_person(
        &mut self,
        bundle: &KeyBundle,
        role: Role,
        progress: &dyn Fn(usize, usize),
    ) -> Result<Vec<PathBuf>> {
        self.check_admin()?;
        self.guard.writable()?;
        let by = self
            .signer
            .as_ref()
            .map(|s| s.device())
            .ok_or(CoreError::ReadOnlyVault)?;
        let m = bundle.member(role, by, now());
        let file = Path::new(MEMBERS_DIR).join(format!("{}.toml", m.slug));
        if self.policy.member(m.id).is_some() || self.guard.occupied(&file) {
            return Err(CoreError::Conflict(format!(
                "{} is already a member",
                m.name
            )));
        }
        let taken = self
            .policy
            .members
            .iter()
            .flat_map(|o| &o.devices)
            .any(|o| {
                m.devices
                    .iter()
                    .any(|d| d.id == o.id || same_key_text(&o.ssh, &d.ssh))
            });
        if taken {
            return Err(CoreError::Conflict(
                "one of these devices already belongs to a member".into(),
            ));
        }
        let name = m.name.clone();
        self.batch(
            |_| format!("member: add {name}"),
            |v| {
                let mut paths = v.put_members(&m)?;
                paths.extend(v.reseal_for_policy(progress)?);
                Ok(paths)
            },
        )
    }

    /// What replacing the devices (and recovery recipient) of the member `bundle` names with the
    /// bundle's would do. Admins only, under the trusted policy; refused when the bundle's person
    /// isn't a member, for this device's own person (it would replace the devices it signs with),
    /// and when a new device id or key belongs to another member. Commits nothing.
    pub fn preview_replace_devices(&self, bundle: &KeyBundle) -> Result<DeviceReplacement> {
        self.check_admin()?;
        let me = self
            .signer
            .as_ref()
            .map(|s| s.person())
            .ok_or(CoreError::ReadOnlyVault)?;
        let old = self.policy.member(bundle.person).cloned().ok_or_else(|| {
            CoreError::NotFound(format!(
                "{} isn't a member of this vault: add them as a person instead",
                bundle.name
            ))
        })?;
        if old.id == me {
            return Err(CoreError::Conflict(
                "Replace your own devices from Settings › Devices on one of them".into(),
            ));
        }
        // Every age key of the file (devices and recovery) against every age key of the others.
        let mine: Vec<String> = bundle
            .devices
            .iter()
            .map(|b| canon_age(&b.age))
            .chain([canon_age(&bundle.recovery)])
            .collect();
        let taken = self
            .policy
            .members
            .iter()
            .filter(|o| o.id != old.id)
            .any(|o| {
                let ages = o.devices.iter().map(|d| &d.age).chain([&o.recovery]);
                ages.filter(|a| !a.is_empty())
                    .any(|a| mine.contains(&canon_age(a)))
                    || o.devices.iter().any(|d| {
                        bundle
                            .devices
                            .iter()
                            .any(|b| b.id == d.id || same_key_text(&d.ssh, &b.ssh))
                    })
            });
        if taken {
            return Err(CoreError::Conflict(
                "a key in this file already belongs to another member".into(),
            ));
        }
        let by = self
            .signer
            .as_ref()
            .map(|s| s.device())
            .ok_or(CoreError::ReadOnlyVault)?;
        let mut member = bundle.member(old.role, by, now());
        // The person keeps their slug and name; devices that stay keep when and by whom.
        member.slug.clone_from(&old.slug);
        member.name.clone_from(&old.name);
        let same = |a: &Device, b: &Device| a.id == b.id && same_key_text(&a.ssh, &b.ssh);
        for d in &mut member.devices {
            if let Some(o) = old.devices.iter().find(|o| same(o, d)) {
                d.added = o.added;
                d.added_by = o.added_by;
            }
        }
        let added: Vec<Device> = member
            .devices
            .iter()
            .filter(|d| !old.devices.iter().any(|o| same(o, d)))
            .cloned()
            .collect();
        let removed: Vec<Device> = old
            .devices
            .iter()
            .filter(|o| !member.devices.iter().any(|d| same(o, d)))
            .cloned()
            .collect();
        let gone: Vec<EntityId> = removed.iter().map(|d| d.id).collect();
        let rotate = rotation_list(&self.policy, &gone, self)?;
        Ok(DeviceReplacement {
            recovery_changed: old.recovery != member.recovery,
            member,
            added,
            removed,
            rotate,
        })
    }

    /// Replace a member's devices and recovery recipient with `bundle`'s (see
    /// `preview_replace_devices`) and re-seal, as one change. The admin's gate is comparing the
    /// fingerprints out of band, as for Add person.
    pub fn replace_devices(
        &mut self,
        bundle: &KeyBundle,
        progress: &dyn Fn(usize, usize),
    ) -> Result<(Vec<PathBuf>, DeviceReplacement)> {
        self.guard.writable()?;
        let r = self.preview_replace_devices(bundle)?;
        let m = r.member.clone();
        let gone: Vec<EntityId> = r.removed.iter().map(|d| d.id).collect();
        let names: Vec<&str> = r.removed.iter().map(|d| d.name.as_str()).collect();
        let before = self.policy.clone();
        let list = self.plan_rotation(&Removal {
            before: &before,
            gone: &gone,
            person: m.id,
            name: m.name.clone(),
            device: Some(names.join(", ")),
        })?;
        let paths = self.batch(
            |_| format!("member: replace devices of {}", m.name),
            |v| {
                let mut paths = v.put_members(&m)?;
                paths.extend(v.reseal_for_policy(progress)?);
                if let Some(l) = &list {
                    paths.extend(v.put_rotation_list(l)?);
                }
                Ok(paths)
            },
        )?;
        Ok((paths, r))
    }

    /// Remove `person` and re-seal what they could read, as one change; returns the change's paths
    /// and what they could read before (to rotate: history keeps it). The last admin can't go.
    pub fn remove_person(
        &mut self,
        person: EntityId,
        progress: &dyn Fn(usize, usize),
    ) -> Result<(Vec<PathBuf>, Vec<RotateItem>)> {
        self.check_admin()?;
        self.guard.writable()?;
        let m = self
            .policy
            .member(person)
            .cloned()
            .ok_or_else(|| CoreError::NotFound(format!("member {person}")))?;
        if m.role == Role::Admin && self.other_admins(person) == 0 {
            return Err(CoreError::Conflict(
                "the last admin can't be removed".into(),
            ));
        }
        let before = self.policy.clone();
        let rotate = rotation_list(&before, &[person], &*self)?;
        let list = self.plan_rotation(&Removal {
            before: &before,
            gone: &[person],
            person,
            name: m.name.clone(),
            device: None,
        })?;
        let paths = self.batch(
            |_| format!("member: remove {}", m.name),
            |v| {
                let mut paths = v.remove_member(person)?;
                paths.extend(v.reseal_for_policy(progress)?);
                if let Some(l) = &list {
                    paths.extend(v.put_rotation_list(l)?);
                }
                Ok(paths)
            },
        )?;
        Ok((paths, rotate))
    }

    /// What removing `person` would re-encrypt (every secret: they read them all) and what they
    /// could read before, to rotate: the confirm's figures. Commits nothing.
    pub fn preview_remove(&self, person: EntityId) -> Result<(u32, Vec<RotateItem>)> {
        self.check_admin()?;
        let rotate = rotation_list(&self.policy, &[person], self)?;
        let n = if self.policy.member(person).is_some() {
            Tree::list(self)?
                .iter()
                .filter(|p| secret_of(p).is_some())
                .count()
        } else {
            0
        };
        Ok((u32::try_from(n).unwrap_or(u32::MAX), rotate))
    }
}

/// The longest member name a rename takes.
pub const MEMBER_NAME_MAX: usize = 64;

/// A member name as people tell names apart: the same letters however they were composed, case and the spaces at
/// the ends aside. The UI compares with the same key (`nameKey` in RenameMember.tsx).
pub fn name_key(name: &str) -> String {
    use unicode_normalization::UnicodeNormalization;
    name.trim().nfc().collect::<String>().to_lowercase()
}
