use std::path::{Component, Path, PathBuf};

use crate::model::FolderPath;
use crate::{CoreError, Result};

pub const HOSTS_DIR: &str = "hosts";
pub const IDENTITIES_DIR: &str = "identities";
pub const KEYS_DIR: &str = "keys";
pub const SNIPPETS_DIR: &str = "snippets";
pub const TUNNELS_DIR: &str = "tunnels";
pub const KNOWN_HOSTS_DIR: &str = "known_hosts";
pub const VIEWS_DIR: &str = "views";
pub const SECRETS_DIR: &str = "secrets";
pub const FOLDER_SETTINGS_FILE: &str = "_folder.toml";

/// Vault-relative path of `hosts/<folder>/<slug>.toml`.
pub fn host_file(folder: &FolderPath, slug: &str) -> PathBuf {
    folder_dir(folder).join(format!("{slug}.toml"))
}

/// Vault-relative path of `hosts/<folder>/_folder.toml`.
pub fn folder_settings_file(folder: &FolderPath) -> PathBuf {
    folder_dir(folder).join(FOLDER_SETTINGS_FILE)
}

fn folder_dir(folder: &FolderPath) -> PathBuf {
    let mut p = PathBuf::from(HOSTS_DIR);
    p.extend(&folder.0);
    p
}

/// Lowercase ASCII `[a-z0-9-]`, dashes collapsed and trimmed, max 64, fallback "host".
pub fn slugify(label: &str) -> String {
    let mut out = String::new();
    for c in label.chars() {
        let c = c.to_ascii_lowercase();
        if c.is_ascii_alphanumeric() {
            out.push(c);
        } else if !out.is_empty() && !out.ends_with('-') {
            out.push('-');
        }
    }
    out.truncate(64);
    let out = out.trim_end_matches('-');
    if out.is_empty() {
        "host".into()
    } else {
        out.into()
    }
}

impl FolderPath {
    /// Build from a path relative to `hosts/`. Rejects `..`, absolute and prefix
    /// components: folder names come from user-controlled files.
    pub fn from_rel(rel: &Path) -> Result<Self> {
        let mut parts = Vec::new();
        for c in rel.components() {
            match c {
                Component::Normal(s) => parts.push(
                    s.to_str()
                        .ok_or_else(|| CoreError::Parse(format!("non-UTF-8 folder path: {rel:?}")))?
                        .to_owned(),
                ),
                Component::CurDir => {}
                _ => return Err(CoreError::Parse(format!("invalid folder path: {rel:?}"))),
            }
        }
        Ok(FolderPath(parts))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn slugify_rules() {
        assert_eq!(slugify("Prod DB #1"), "prod-db-1");
        assert_eq!(slugify("  "), "host");
        assert_eq!(slugify(&"a".repeat(100)).len(), 64);
    }

    #[test]
    fn from_rel_rejects_escapes() {
        assert!(FolderPath::from_rel(Path::new("../etc")).is_err());
        assert!(FolderPath::from_rel(Path::new("a/../b")).is_err());
        assert!(FolderPath::from_rel(Path::new("/abs")).is_err());
        let f = FolderPath::from_rel(Path::new("prod/db")).unwrap();
        assert_eq!(host_file(&f, "x"), Path::new("hosts/prod/db/x.toml"));
        assert_eq!(
            folder_settings_file(&f),
            Path::new("hosts/prod/db/_folder.toml")
        );
    }
}
