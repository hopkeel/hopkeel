//! Would the admin-only rule refuse an edit on this device? Judged read-only, as the edit's own
//! re-seal would judge it (re-review N2/N3), so the UI greys exactly what core would refuse.

use std::collections::BTreeMap;
use std::path::Path;

use super::Vault;
use crate::model::{EntityId, FolderPath, Host};
use crate::vault::paths::folder_settings_file;
use crate::{CoreError, Result};

/// An edit to judge with [`Vault::admin_only_probe`].
#[derive(Debug, Clone)]
pub enum Probe {
    /// `host` saved in `folder` (new when its id isn't in the vault).
    SaveHost { folder: FolderPath, host: Box<Host> },
    /// These hosts deleted, with the secrets they name.
    DeleteHosts(Vec<EntityId>),
    /// Folder `from`, with everything in it, moved or renamed to `to`.
    MoveFolder { from: FolderPath, to: FolderPath },
    /// Folder `path` deleted with everything in it.
    DeleteFolder(FolderPath),
}

fn text(p: &Path) -> String {
    p.to_string_lossy().replace('\\', "/")
}

fn under(f: &FolderPath, base: &FolderPath) -> bool {
    f.segments().starts_with(base.segments())
}

impl Vault {
    /// Under the admin-only rule, why this device's person couldn't make `probe` (the rule's or
    /// the re-seal's words), or None when they could: nothing is written.
    pub fn admin_only_probe(&self, probe: &Probe) -> Result<Option<String>> {
        if self.may_change_secrets().is_ok() {
            return Ok(None);
        }
        let mut files: BTreeMap<String, Option<Vec<u8>>> = BTreeMap::new();
        let mut drops = false;
        match probe {
            Probe::SaveHost { folder, host } => {
                let old = self.host(host.id);
                if self
                    .may_drop_secrets(old.map(Host::secret_roles), host.secret_roles())
                    .is_err()
                {
                    drops = true;
                }
                let slug = old
                    .map(|h| h.slug.clone())
                    .filter(|s| !s.is_empty())
                    .unwrap_or_else(|| crate::vault::paths::slugify(&host.label));
                let new = self.hosts.rel(folder, &slug);
                if let Some(o) = self.hosts.path_of(host.id).filter(|o| *o != new) {
                    files.insert(text(&o), None);
                }
                let mut h = (**host).clone();
                h.slug = slug;
                let body = toml::to_string(&h).map_err(|e| CoreError::Parse(e.to_string()))?;
                files.insert(text(&new), Some(body.into_bytes()));
            }
            Probe::DeleteHosts(ids) => {
                for id in ids {
                    drops |= self.host(*id).is_some_and(|h| !h.secret_ids().is_empty());
                    if let Some(p) = self.hosts.path_of(*id) {
                        files.insert(text(&p), None);
                    }
                }
            }
            Probe::MoveFolder { from, to } => {
                let rebase = |f: &FolderPath| {
                    FolderPath::new(
                        [to.segments(), &f.segments()[from.segments().len()..]].concat(),
                    )
                };
                for (f, h) in self.hosts.items.iter().filter(|(f, _)| under(f, from)) {
                    let old = self.hosts.rel(f, &h.slug);
                    let new = self.hosts.rel(&rebase(f)?, &h.slug);
                    let bytes = self.guard.read(&old)?;
                    files.insert(text(&old), None);
                    files.insert(text(&new), Some(bytes));
                }
                for f in self.folders.keys().filter(|f| under(f, from)) {
                    let old = folder_settings_file(f);
                    let bytes = self.guard.read(&old)?;
                    files.insert(text(&old), None);
                    files.insert(text(&folder_settings_file(&rebase(f)?)), Some(bytes));
                }
            }
            Probe::DeleteFolder(path) => {
                for (f, h) in self.hosts.items.iter().filter(|(f, _)| under(f, path)) {
                    drops |= !h.secret_ids().is_empty();
                    files.insert(text(&self.hosts.rel(f, &h.slug)), None);
                }
                for (f, s) in self.folders.iter().filter(|(f, _)| under(f, path)) {
                    drops |= !s.secret_ids().is_empty();
                    files.insert(text(&folder_settings_file(f)), None);
                }
            }
        }
        if drops {
            return Ok(Some(crate::policy::ADMIN_ONLY_SECRETS.to_owned()));
        }
        match self.reseal_dry_run(&files) {
            Ok(()) => Ok(None),
            Err(CoreError::Forbidden(m) | CoreError::Conflict(m)) => Ok(Some(m)),
            Err(e) => Err(e),
        }
    }
}
