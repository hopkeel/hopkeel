//! Recovery re-enrolment of a personal vault (Task 15 ruling): a new single-commit history whose
//! genesis anchor lists only the recovered device, signed by it. An anchor on top of the old
//! history can't reset trust (M3-R5), and the recovery key can't sign, so the vault starts over;
//! the old history stays on this computer under [`PRE_RECOVERY`] and is never pushed.
use std::collections::BTreeMap;
use std::path::PathBuf;

use secrecy::SecretSlice;

use super::{embed, now, self_admin_member, sha256_hex, Vault};
use crate::change::{FileHash, Kind, Manifest, Signed};
use crate::model::EntityId;
use crate::policy::{secret_of, Readers, Role, MEMBERS_DIR};
use crate::store::{ChangeId, VaultStore};
use crate::{CoreError, Result};

/// Where re-genesis keeps the history it replaces, one stamped ref each (never pushed).
pub const PRE_RECOVERY: &str = "refs/hopkeel/pre-recovery/";

impl Vault {
    /// Replace this personal vault's history with one genesis anchor (signed by this device): the
    /// current tree with this person's members file listing only this device (as admin, keeping
    /// the person's slug and name, with the key store's recovery recipient), and every secret
    /// opened with `recovery` and re-sealed to its readers under that policy. The old head is
    /// kept under `PRE_RECOVERY`. Refused for a team vault (never re-genesised). Nothing is
    /// written unless every secret opens; a failed commit puts the files back.
    pub fn regenesis(&mut self, recovery: &age::x25519::Identity) -> Result<ChangeId> {
        Ok(self.regenesis_with(recovery, false)?.0)
    }

    /// `regenesis` for a restore from the repository (owner ruling 2, 2026-12-07): a secret the
    /// recovery key can't open is left exactly as it is, not re-sealed, and named in the result
    /// (by what references it) while the rest is restored.
    pub fn regenesis_carry_on(
        &mut self,
        recovery: &age::x25519::Identity,
    ) -> Result<(ChangeId, Vec<Unopened>)> {
        self.regenesis_with(recovery, true)
    }

    fn regenesis_with(
        &mut self,
        recovery: &age::x25519::Identity,
        carry_on: bool,
    ) -> Result<(ChangeId, Vec<Unopened>)> {
        if self.team {
            return Err(CoreError::Conflict(
                "a team vault is never re-created: ask an admin to re-add this device".into(),
            ));
        }
        self.guard.writable()?;
        let signer = self.signer.clone().ok_or(CoreError::ReadOnlyVault)?;
        let rec = signer
            .recovery()
            .ok_or_else(|| CoreError::Internal("the signer has no recovery key".into()))?;
        let repo = self.repo.as_deref().ok_or(CoreError::ReadOnlyVault)?;
        let old_head = repo.head()?;
        let mut member = self_admin_member(&*signer, &rec)?;
        if let Some(m) = self.policy.member(signer.person()) {
            member.slug.clone_from(&m.slug);
            member.name.clone_from(&m.name);
        }
        member.role = Role::Admin;
        let rel = PathBuf::from(MEMBERS_DIR).join(format!("{}.toml", member.slug));
        // Every secret opened before anything is written.
        let mut plain: Vec<(PathBuf, EntityId, SecretSlice<u8>)> = vec![];
        let mut unopened = vec![];
        for path in self.list_secrets()? {
            let Some(id) = secret_of(&path) else { continue };
            let p = PathBuf::from(&path);
            match crate::crypto::secrets::open(&self.guard.read(&p)?, recovery) {
                Ok(opened) => plain.push((p, id, opened)),
                Err(_) if carry_on => unopened.push(id),
                Err(_) => {
                    return Err(CoreError::Conflict(format!(
                        "{path} can't be opened with the recovery key: nothing was changed"
                    )))
                }
            }
        }
        let unopened: Vec<Unopened> = {
            let r = Readers::new(&self.policy, self)?;
            unopened
                .into_iter()
                .map(|secret| {
                    let (label, kind) = r.label(secret);
                    Unopened {
                        secret,
                        label,
                        kind,
                    }
                })
                .collect()
        };
        if let Some(h) = &old_head {
            let stamp = ulid::Ulid::generate().to_string().to_lowercase();
            self.repo_mut()?
                .set_ref(&format!("{PRE_RECOVERY}{stamp}"), Some(h))?;
        }
        let prior = self.guard.read(&rel).ok();
        self.guard.write(&rel, member.to_toml()?)?;
        self.refresh_policy();
        let mut paths = vec![rel.clone()];
        let sealed = (|| -> Result<Vec<PathBuf>> {
            let mut out = vec![];
            for (p, _, opened) in &plain {
                let keys: Vec<age::x25519::Recipient> =
                    self.new_secret_keys(&[])?.into_values().collect();
                self.guard
                    .write(p, crate::crypto::secrets::seal(opened, &keys)?)?;
                out.push(p.clone());
            }
            Ok(out)
        })();
        drop(plain);
        let res = sealed.and_then(|s| {
            paths.extend(s);
            self.commit_genesis(&paths, &*signer)
        });
        match res {
            Ok(id) => {
                self.sealed.clear();
                self.reload()?;
                Ok((id, unopened))
            }
            Err(e) => {
                let e = self.undone(&paths, e);
                if prior.is_none() {
                    let _ = self.guard.remove(&rel);
                }
                Err(e)
            }
        }
    }

    /// The parentless anchor commit of HEAD's tree with `paths` from the working tree, its
    /// manifest listing every file of that tree (as a genesis anchor must).
    fn commit_genesis(
        &mut self,
        paths: &[PathBuf],
        signer: &(dyn crate::change::Signer + Send + Sync),
    ) -> Result<ChangeId> {
        let repo = self.repo.as_deref().ok_or(CoreError::ReadOnlyVault)?;
        let mut files: BTreeMap<String, Option<String>> = BTreeMap::new();
        if let Some(h) = repo.head()? {
            for p in repo.list_at(&h)? {
                let b = repo.read_at(&h, &p)?;
                files.insert(p, b.map(|b| sha256_hex(&b)));
            }
        }
        for p in paths {
            let key = p.to_string_lossy().replace('\\', "/");
            let sha = match self.guard.read(p) {
                Ok(b) => Some(sha256_hex(&b)),
                Err(CoreError::NotFound(_)) => None,
                Err(e) => return Err(e),
            };
            match sha {
                Some(s) => files.insert(key, Some(s)),
                None => files.remove(&key),
            };
        }
        let summary = "vault: anchor (recovered)".to_string();
        let manifest = Manifest {
            format: 1,
            kind: Kind::Anchor,
            vault: self.meta.id,
            person: signer.person(),
            device: signer.device(),
            time: now(),
            summary: summary.clone(),
            parents: vec![],
            files: files
                .into_iter()
                .map(|(path, sha256)| FileHash { path, sha256 })
                .collect(),
            endorses: None,
        };
        let signed = Signed::sign(manifest, signer)?;
        let gpgsig = |buf: &[u8]| -> Result<String> {
            signer
                .sign("git", buf)?
                .to_pem(ssh_key::LineEnding::LF)
                .map_err(|e| CoreError::Crypto(e.to_string()))
        };
        let id = self
            .repo_mut()?
            .commit_root(paths, &embed(&summary, &signed), Some(&gpgsig))?;
        self.writes += 1;
        Ok(id)
    }
}

/// A secret a restore left as it was because the recovery key didn't open it: what references
/// it, never its value.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Unopened {
    pub secret: EntityId,
    /// The first referrer's label ("unused secret …" when nothing references it).
    pub label: String,
    /// What the referrer is: "host", "key", "identity", "folder" or "secret".
    pub kind: String,
}

/// A change to a person's recovery key, by whom (for the "your recovery key was changed" notice
/// and the revoke check).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RecoveryChange {
    pub change: ChangeId,
    pub device: EntityId,
    pub device_name: String,
    /// `SHA256:` fingerprint of the signing device's key.
    pub fingerprint: String,
}

/// `person`'s recovery as `c` lists it.
fn recovery_at(store: &dyn VaultStore, c: &ChangeId, person: EntityId) -> Result<Option<String>> {
    let p = crate::policy::Policy::load(&crate::verify::At { store, at: Some(c) })?;
    Ok(p.member(person).map(|m| m.recovery.clone()))
}

/// Who signed change `c`, as the policy at its first parent lists the device.
fn signer_of(store: &dyn VaultStore, c: &ChangeId) -> Result<Option<RecoveryChange>> {
    let Some(Ok(s)) = crate::change::extract(&store.message(c)?) else {
        return Ok(None);
    };
    let at = store.parents(c)?.into_iter().next();
    let p = crate::policy::Policy::load(&crate::verify::At {
        store,
        at: at.as_ref(),
    })?;
    let d = p
        .member(s.manifest.person)
        .and_then(|m| m.devices.iter().find(|d| d.id == s.manifest.device));
    let fingerprint = d
        .and_then(|d| ssh_key::PublicKey::from_openssh(&d.ssh).ok())
        .map(|k| k.fingerprint(ssh_key::HashAlg::Sha256).to_string())
        .unwrap_or_default();
    Ok(Some(RecoveryChange {
        change: c.clone(),
        device: s.manifest.device,
        device_name: d.map(|d| d.name.clone()).unwrap_or_default(),
        fingerprint,
    }))
}

/// The changes among `applied` (oldest first) that changed `person`'s recovery key against every
/// parent (a merge carrying one side's change doesn't count again), with who signed each.
pub fn recovery_changes(
    store: &dyn VaultStore,
    applied: &[ChangeId],
    person: EntityId,
) -> Result<Vec<RecoveryChange>> {
    let mut out = vec![];
    for c in applied {
        let parents = store.parents(c)?;
        if parents.is_empty() {
            continue;
        }
        let touched = parents.iter().any(|p| {
            store
                .changed_paths(Some(p), c)
                .is_ok_and(|ps| ps.iter().any(|x| x.starts_with(MEMBERS_DIR)))
        });
        if !touched {
            continue;
        }
        let now = recovery_at(store, c, person)?;
        if now.is_none() {
            continue;
        }
        let mut changed = true;
        for p in &parents {
            let was = recovery_at(store, p, person)?;
            changed &= was.is_some() && was != now;
        }
        if changed {
            out.extend(signer_of(store, c)?);
        }
    }
    Ok(out)
}

/// The device whose signed change last set `person`'s current recovery key at `head` (walking
/// back while a parent already had it). None: set by a genesis anchor (the person's own key from
/// setup or a recovery), or not found.
pub fn recovery_set_by(
    store: &dyn VaultStore,
    head: &ChangeId,
    person: EntityId,
) -> Result<Option<EntityId>> {
    let Some(now) = recovery_at(store, head, person)? else {
        return Ok(None);
    };
    let mut c = head.clone();
    loop {
        let parents = store.parents(&c)?;
        let mut next = None;
        for p in &parents {
            if recovery_at(store, p, person)?.as_ref() == Some(&now) {
                next = Some(p.clone());
                break;
            }
        }
        match next {
            Some(p) => c = p,
            None if parents.is_empty() => return Ok(None),
            None => return Ok(signer_of(store, &c)?.map(|r| r.device)),
        }
    }
}
