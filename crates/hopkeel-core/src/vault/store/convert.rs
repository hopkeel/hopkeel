//! Making a team vault a test build gave folder access standard (owner, 2026-12-05: admins may
//! convert): its old files go, and every value is re-sealed so every member can open it.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

use super::{format_major, Meta, Vault, FORMAT_VERSION, SUPPORTED_MAJOR};
use crate::policy::{secret_of, Readers, ACCESS_FILE, META_FILE, RULES_FILE};
use crate::{CoreError, Result};

impl Vault {
    /// Make this folder-access team vault ([`Vault::folder_access`]) a standard one, as this
    /// admin's signed changes: first the format bump to major 2 in its own change (SEC-09: older
    /// builds then open the vault read-only rather than refuse what follows), then one change
    /// that deletes `.hopkeel/access.toml` and `.hopkeel/rules.toml` and re-seals every value to
    /// every member. The vault is writable afterwards. `progress(done, total)` reports each value
    /// re-sealed.
    ///
    /// Refused, writing nothing, when the vault has no folder access, a newer build wrote it, this
    /// device isn't an admin at the trusted head, one of this device's changes waits to be sent,
    /// or this device can't open some value (named by label and kind, never its value). Every
    /// value is opened before anything is written; a write failing after the bump leaves the bump
    /// alone as a local change, and running this again finishes the job.
    pub fn make_standard(&mut self, progress: &dyn Fn(usize, usize)) -> Result<Vec<PathBuf>> {
        if !self.folder_access() {
            return Err(CoreError::InvalidInput(
                "this vault has no folder access to remove".into(),
            ));
        }
        if self.newer_format() {
            return Err(CoreError::ReadOnlyVault);
        }
        self.check_admin()?;
        self.refuse_if_waiting()?;
        let secrets = self.list_secrets()?;
        self.check_opens(&secrets)?;
        // Folder access was the only reason this vault was read-only (the checks above).
        let was = self.guard.read_only;
        self.guard.read_only = false;
        let res = self.convert(&secrets, progress);
        if res.is_err() {
            self.guard.read_only = was;
        }
        res
    }

    /// Refused, naming the first value this device can't open.
    fn check_opens(&self, secrets: &[String]) -> Result<()> {
        let identity = self
            .signer
            .as_ref()
            .and_then(|s| s.age_identity())
            .ok_or(CoreError::ReadOnlyVault)?;
        let readers = Readers::new(&self.policy, self)?;
        for path in secrets {
            let Some(id) = secret_of(path) else { continue };
            let blob = self.guard.read(Path::new(path))?;
            if crate::crypto::secrets::open(&blob, identity).is_err() {
                let (label, kind) = readers.label(id);
                return Err(CoreError::Conflict(format!(
                    "This device can't open {label} ({kind}), so it can't make this vault \
                     standard. An admin whose device opens it can."
                )));
            }
        }
        Ok(())
    }

    fn convert(
        &mut self,
        secrets: &[String],
        progress: &dyn Fn(usize, usize),
    ) -> Result<Vec<PathBuf>> {
        if format_major(&self.meta.format_version).is_none_or(|m| m < SUPPORTED_MAJOR) {
            let meta = Meta {
                format_version: FORMAT_VERSION.into(),
                ..self.meta.clone()
            };
            let rel = PathBuf::from(META_FILE);
            let body = toml::to_string(&meta).map_err(|e| CoreError::Parse(e.to_string()))?;
            self.guard.write(&rel, body)?;
            self.meta = meta;
            self.commit("vault", "format", vec![rel], Some(FORMAT_VERSION.into()))?;
        }
        self.batch(
            |_| "vault: make standard".into(),
            |v| {
                // Who each value was sealed to is unknown (an old build sealed some to admins
                // only): an empty "before" makes the pass re-seal every one to every member.
                for id in secrets.iter().filter_map(|p| secret_of(p)) {
                    v.sealed.insert(id, BTreeSet::new());
                }
                let resealed: Vec<PathBuf> = v
                    .reseal_pass(None, &[], progress, false)?
                    .0
                    .into_iter()
                    .map(|(p, _)| p)
                    .collect();
                let mut paths = if resealed.is_empty() {
                    vec![]
                } else {
                    v.commit("secrets", "reseal", resealed, None)?
                };
                let gone: Vec<PathBuf> = [ACCESS_FILE, RULES_FILE]
                    .iter()
                    .map(PathBuf::from)
                    .filter(|p| v.guard.occupied(p))
                    .collect();
                for p in &gone {
                    v.guard.remove(p)?;
                }
                v.refresh_policy();
                paths.extend(v.commit("vault", "make standard", gone, None)?);
                Ok(paths)
            },
        )
    }
}
