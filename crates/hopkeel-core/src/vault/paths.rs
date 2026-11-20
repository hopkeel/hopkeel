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
/// could act as a separator, drive prefix or traversal on any of them. This is what every folder
/// name must pass, also one already on disk (loading must not fail on an old vault's folders);
/// a name the user gives now must also pass `validate_new_segment`.
pub(crate) fn validate_segment(seg: &str) -> Result<()> {
    if seg.is_empty() || seg == "." || seg == ".." || seg.contains(['/', '\\', ':', '\0']) {
        return Err(CoreError::Parse(format!("invalid folder name: {seg:?}")));
    }
    Ok(())
}

/// A folder name given now (new folder, rename, paste target, import): besides `validate_segment`,
/// no control characters, no leading or trailing whitespace, no trailing dot, at most 128
/// characters, none of `< > " | ? *`, and none of the names Windows reserves (CON, PRN, AUX, NUL, COM1–9, LPT1–9, with or
/// without an extension, any case), so the vault syncs to every platform.
pub fn validate_new_segment(seg: &str) -> Result<()> {
    validate_segment(seg)?;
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
    let why = if seg.chars().any(char::is_control) {
        "has a control character"
    } else if seg.trim() != seg {
        "starts or ends with a space"
    } else if seg.ends_with('.') {
        "ends with a dot"
    } else if seg.contains(['<', '>', '"', '|', '?', '*']) {
        "has a character Windows does not allow (< > \" | ? *)"
    } else if seg.chars().count() > 128 {
        "is longer than 128 characters"
    } else if reserved {
        "is a name Windows reserves"
    } else {
        return Ok(());
    };
    Err(CoreError::InvalidInput(format!(
        "The folder name {seg:?} {why}; choose another name."
    )))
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
        for bad in ["", ".", "..", "a/b", "a\\b", "c:", "a\0b"] {
            assert!(FolderPath::new(vec![bad.into()]).is_err(), "{bad:?}");
        }
        // Names an old vault may hold on disk still load.
        for old in ["aux", "old.", " a", &"a".repeat(129)] {
            assert!(FolderPath::new(vec![old.into()]).is_ok(), "{old:?}");
        }
        let long = "a".repeat(129);
        for bad in [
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
            "what?",
            "a|b",
            "a<b",
            "a>b",
            "a\"b",
            "a*",
            "",
            "a/b",
        ] {
            assert!(validate_new_segment(bad).is_err(), "{bad:?}");
        }
        let max = "a".repeat(128);
        for good in [
            "prod",
            "a b",
            "db (copy)",
            ".hidden",
            "COM0",
            "COM10",
            "console",
            "CONx",
            max.as_str(),
        ] {
            assert!(validate_new_segment(good).is_ok(), "{good:?}");
        }
        assert!(
            matches!(validate_new_segment("aux"), Err(CoreError::InvalidInput(m)) if m.contains("Windows reserves"))
        );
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
