use std::path::PathBuf;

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
pub fn host_file(folder: &FolderPath, slug: &str) -> Result<PathBuf> {
    validate_slug(slug)?;
    Ok(folder_dir(folder).join(format!("{slug}.toml")))
}

/// Vault-relative path of `hosts/<folder>/_folder.toml`.
pub fn folder_settings_file(folder: &FolderPath) -> PathBuf {
    folder_dir(folder).join(FOLDER_SETTINGS_FILE)
}

fn folder_dir(folder: &FolderPath) -> PathBuf {
    let mut p = PathBuf::from(HOSTS_DIR);
    p.extend(folder.segments());
    p
}

/// Slugs come from user-controlled files: `^[a-z0-9]+(-[a-z0-9]+)*$`, max 64.
pub fn validate_slug(slug: &str) -> Result<()> {
    let ok = !slug.is_empty()
        && slug.len() <= 64
        && slug.split('-').all(|p| {
            !p.is_empty()
                && p.bytes()
                    .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit())
        });
    if ok {
        Ok(())
    } else {
        Err(CoreError::Parse(format!("invalid slug: {slug:?}")))
    }
}

/// OS-independent: vaults are synced across platforms, so reject anything that
/// could act as a separator, drive prefix or traversal on any of them.
/// Also refused: control characters, leading or trailing whitespace, a trailing dot, names over
/// 128 characters, and the names Windows reserves (CON, PRN, AUX, NUL, COM1–9, LPT1–9, with or
/// without an extension, any case).
pub(crate) fn validate_segment(seg: &str) -> Result<()> {
    let stem = seg
        .split('.')
        .next()
        .unwrap_or_default()
        .to_ascii_uppercase();
    let reserved = matches!(stem.as_str(), "CON" | "PRN" | "AUX" | "NUL")
        || ((stem.starts_with("COM") || stem.starts_with("LPT"))
            && stem.len() == 4
            && stem.as_bytes()[3].is_ascii_digit()
            && stem.as_bytes()[3] != b'0');
    if seg.is_empty()
        || seg == "."
        || seg == ".."
        || seg.contains(['/', '\\', ':'])
        || seg.chars().any(char::is_control)
        || seg.trim() != seg
        || seg.ends_with('.')
        || seg.chars().count() > 128
        || reserved
    {
        return Err(CoreError::Parse(format!("invalid folder name: {seg:?}")));
    }
    Ok(())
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

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::Path;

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
        assert!(FolderPath::from_rel(Path::new("a\\..\\b")).is_err());
        assert!(FolderPath::from_rel(Path::new("c:")).is_err());
        let f = FolderPath::from_rel(Path::new("prod/db")).unwrap();
        assert_eq!(f.segments(), ["prod", "db"]);
        assert_eq!(
            host_file(&f, "x").unwrap(),
            Path::new("hosts/prod/db/x.toml")
        );
        assert_eq!(
            folder_settings_file(&f),
            Path::new("hosts/prod/db/_folder.toml")
        );
    }

    #[test]
    fn folder_new_validates() {
        let long = "a".repeat(129);
        for bad in [
            "",
            ".",
            "..",
            "a/b",
            "a\\b",
            "c:",
            "a\0b",
            "a\nb",
            "a\u{7f}",
            " a",
            "a ",
            "a\t",
            "a.",
            long.as_str(),
            "CON",
            "con",
            "Nul.txt",
            "aux",
            "PRN",
            "com1",
            "LPT9",
            "lpt3.log",
        ] {
            assert!(FolderPath::new(vec![bad.into()]).is_err(), "{bad:?}");
        }
        for good in ["prod", "a b", "db (copy)", ".hidden", "COM0", "COM10", "console", "CONx", "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa"] {
            assert!(FolderPath::new(vec![good.into()]).is_ok(), "{good:?}");
        }
        assert!(FolderPath::root().segments().is_empty());
    }

    #[test]
    fn slug_validation() {
        let root = FolderPath::root();
        assert!(host_file(&root, "../x").is_err());
        for bad in ["", "A", "a--b", "-a", "a-", "a/b", "a.b"] {
            assert!(validate_slug(bad).is_err(), "{bad:?}");
        }
        assert!(validate_slug(&"a".repeat(65)).is_err());
        assert!(validate_slug(&slugify("Prod DB #1")).is_ok());
        assert!(validate_slug("host").is_ok());
    }
}
