//! Making a team vault a test build gave folder access standard (owner, 2026-12-05: admins may
//! convert): its old files go, and every value is re-sealed so every member can open it.
//! Every decision about what is done already reads this device's committed HEAD, never the
//! working tree: a crash or a hand-deleted file must not count as a verified change.

use std::path::{Path, PathBuf};

use super::{major_at, Meta, Vault, STANDARD_FORMAT, SUPPORTED_MAJOR};
use crate::policy::{secret_of, Readers, ACCESS_FILE, META_FILE, RULES_FILE};
use crate::store::ChangeId;
use crate::{CoreError, Result};

impl Vault {
    /// Make this folder-access team vault ([`Vault::folder_access`]) a standard one, as this
    /// admin's signed changes: first `vault.toml` to major 2 in its own change (SEC-09: older
    /// builds stop there and open the vault read-only rather than refuse what follows), then one
    /// change that deletes `.hopkeel/access.toml` and `.hopkeel/rules.toml` and re-seals every
    /// value to every member. The vault is writable afterwards. `progress(done, total)` reports
    /// each value re-sealed.
    ///
    /// Refused, writing nothing, when the vault has no folder access, a newer build wrote it (here
    /// or at the trusted head), this device isn't an admin at the trusted head, one of this
    /// device's changes waits to be sent, or the re-seal can't be done: a value this device can't
    /// open (named by label and kind, never its value), one no admin would open afterwards. All of
    /// that is checked before the bump. Whether the bump and the deletion are still to do is read
    /// from HEAD, so running this again after any failure (a crash included) finishes the job and
    /// never puts the deletion on a parent still at major 1.
    pub fn make_standard(&mut self, progress: &dyn Fn(usize, usize)) -> Result<Vec<PathBuf>> {
        if !self.folder_access() {
            return Err(CoreError::InvalidInput(
                "this vault has no folder access to remove".into(),
            ));
        }
        if self.newer_format() || self.trusted_newer()? {
            return Err(CoreError::ReadOnlyVault);
        }
        self.check_admin()?;
        self.refuse_if_waiting()?;
        let secrets = self.list_secrets()?;
        self.check_opens(&secrets)?;
        self.plan_reseal_all(&secrets)?;
        // Folder access was the only reason this vault was read-only (the checks above).
        let was = self.guard.read_only;
        self.guard.read_only = false;
        let res = self.convert(&secrets, progress);
        if res.is_err() {
            self.guard.read_only = was;
        }
        res
    }

    /// The trusted head's `vault.toml` names a newer major (or none: fail closed).
    fn trusted_newer(&self) -> Result<bool> {
        let (Some(h), Some(repo)) = (&self.trusted_head, self.repo.as_deref()) else {
            return Ok(false);
        };
        Ok(repo
            .read_at(h, META_FILE)?
            .is_none_or(|b| crate::sync::engine::format_newer(&b)))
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

    fn committed_head(&self) -> Result<ChangeId> {
        self.repo()?
            .head()?
            .ok_or_else(|| CoreError::Conflict("this vault has no history yet".into()))
    }

    fn convert(
        &mut self,
        secrets: &[String],
        progress: &dyn Fn(usize, usize),
    ) -> Result<Vec<PathBuf>> {
        let head = self.committed_head()?;
        if major_at(self.repo()?, &head)?.is_none_or(|m| m < SUPPORTED_MAJOR) {
            let committed = self.repo()?.read_at(&head, META_FILE)?;
            self.commit_bump(committed)?;
        }
        // What HEAD (the bump now) still holds; a file already gone from disk is removed again.
        let head = self.committed_head()?;
        let mut gone = vec![];
        for f in [ACCESS_FILE, RULES_FILE] {
            if self.repo()?.read_at(&head, f)?.is_some() {
                gone.push(PathBuf::from(f));
            }
        }
        self.batch(
            |_| "vault: make standard".into(),
            |v| {
                let resealed = v.reseal_all_unknown(secrets, progress)?;
                let mut paths = if resealed.is_empty() {
                    vec![]
                } else {
                    v.commit("secrets", "reseal", resealed, None)?
                };
                for p in &gone {
                    v.guard.remove(p)?;
                }
                v.refresh_policy();
                if !gone.is_empty() {
                    paths.extend(v.commit("vault", "make standard", gone, None)?);
                }
                Ok(paths)
            },
        )
    }

    /// `vault.toml` at [`STANDARD_FORMAT`], committed alone. On failure the file goes back as
    /// HEAD had it (`committed`), so nothing reads major 2 that no change says.
    pub(super) fn commit_bump(&mut self, committed: Option<Vec<u8>>) -> Result<()> {
        let meta = Meta {
            format_version: STANDARD_FORMAT.into(),
            ..self.meta.clone()
        };
        let rel = PathBuf::from(META_FILE);
        let body = toml::to_string(&meta).map_err(|e| CoreError::Parse(e.to_string()))?;
        self.guard.write(&rel, body)?;
        match self.commit(
            "vault",
            "format",
            vec![rel.clone()],
            Some(STANDARD_FORMAT.into()),
        ) {
            Ok(_) => {
                self.meta = meta;
                Ok(())
            }
            Err(e) => {
                if let Some(b) = committed {
                    let _ = self.guard.write(&rel, b);
                }
                Err(e)
            }
        }
    }
}
