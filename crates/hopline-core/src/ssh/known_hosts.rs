//! Host-key verification against the vault's known hosts plus an OpenSSH `known_hosts` file.
use std::path::PathBuf;

use base64ct::{Base64, Encoding};
use hmac::{Hmac, Mac};
use sha1::Sha1;
use ssh_key::{Algorithm, HashAlg, PublicKey};

use crate::model::KnownHostEntry;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum HostKeyStatus {
    Trusted,
    Unknown,
    /// Entries exist for this host:port but none match (or the key is revoked).
    /// `expected` holds the SHA256 fingerprints of the non-revoked entries.
    Mismatch {
        expected: Vec<String>,
    },
}

pub struct KnownHosts {
    vault_entries: Vec<KnownHostEntry>,
    user_file: Option<PathBuf>,
}

/// `SHA256:<base64, no padding>`, as printed by `ssh-keygen -lf`.
pub fn fingerprint(key: &PublicKey) -> String {
    key.fingerprint(HashAlg::Sha256).to_string()
}

/// OpenSSH-style randomart (17x9 "drunken bishop") for the SHA256 fingerprint.
pub fn randomart(key: &PublicKey) -> String {
    const W: usize = 17;
    const H: usize = 9;
    const SYMS: &[u8] = b" .o+=*BOX@%&#/^SE";
    let mut field = [[0u8; W]; H];
    let (mut x, mut y) = (W / 2, H / 2);
    for byte in key.fingerprint(HashAlg::Sha256).as_bytes() {
        let mut b = *byte;
        for _ in 0..4 {
            x = if b & 1 == 1 {
                (x + 1).min(W - 1)
            } else {
                x.saturating_sub(1)
            };
            y = if b & 2 == 2 {
                (y + 1).min(H - 1)
            } else {
                y.saturating_sub(1)
            };
            if field[y][x] < (SYMS.len() - 3) as u8 {
                field[y][x] += 1;
            }
            b >>= 2;
        }
    }
    field[H / 2][W / 2] = (SYMS.len() - 2) as u8;
    field[y][x] = (SYMS.len() - 1) as u8;
    // shortcut: only ed25519 is compiled in, so other algorithms show no bit size.
    let label = match key.algorithm() {
        Algorithm::Ed25519 => "ED25519 256".to_string(),
        a => a.as_str().to_uppercase(),
    };
    let border = |label: &str| {
        let fill = W - label.len() - 2;
        format!(
            "+{}[{}]{}+",
            "-".repeat(fill / 2),
            label,
            "-".repeat(fill - fill / 2)
        )
    };
    let mut out = vec![border(&label)];
    for row in field {
        let line: String = row.iter().map(|&c| SYMS[c as usize] as char).collect();
        out.push(format!("|{line}|"));
    }
    out.push(border("SHA256"));
    out.join("\n")
}

/// The name OpenSSH looks up: bare host on port 22, otherwise `[host]:port`.
fn lookup_name(host: &str, port: u16) -> String {
    let host = host.to_ascii_lowercase();
    if port == 22 {
        host
    } else {
        format!("[{host}]:{port}")
    }
}

fn hashed_match(pattern: &str, name: &str) -> bool {
    let mut parts = pattern.strip_prefix("|1|").unwrap_or("").split('|');
    let (Some(salt), Some(hash)) = (parts.next(), parts.next()) else {
        return false;
    };
    let (Ok(salt), Ok(hash)) = (Base64::decode_vec(salt), Base64::decode_vec(hash)) else {
        return false;
    };
    let Ok(mut mac) = Hmac::<Sha1>::new_from_slice(&salt) else {
        return false;
    };
    mac.update(name.as_bytes());
    mac.verify_slice(&hash).is_ok()
}

/// Returns `(key, revoked)` if the line applies to `name`.
fn parse_line(line: &str, name: &str) -> Option<(PublicKey, bool)> {
    let line = line.trim();
    if line.is_empty() || line.starts_with('#') {
        return None;
    }
    let mut fields = line.split_whitespace();
    let mut patterns = fields.next()?;
    let mut revoked = false;
    if patterns.starts_with('@') {
        // Only @revoked is understood; @cert-authority and unknown markers are skipped.
        if patterns != "@revoked" {
            return None;
        }
        revoked = true;
        patterns = fields.next()?;
    }
    let (kt, kb) = (fields.next()?, fields.next()?);
    let hit = if patterns.starts_with("|1|") {
        hashed_match(patterns, name)
    } else {
        // shortcut: wildcard/negated patterns (`*`, `?`, `!`) never match in M1; upgrade if users rely on them.
        patterns
            .split(',')
            .any(|p| !p.contains(['*', '?', '!']) && p.to_ascii_lowercase() == name)
    };
    if !hit {
        return None;
    }
    PublicKey::from_openssh(&format!("{kt} {kb}"))
        .ok()
        .map(|k| (k, revoked))
}

impl KnownHosts {
    /// `user_file: None` means the default `~/.ssh/known_hosts`.
    pub fn new(vault_entries: Vec<KnownHostEntry>, user_file: Option<PathBuf>) -> Self {
        let user_file =
            user_file.or_else(|| dirs::home_dir().map(|h| h.join(".ssh").join("known_hosts")));
        Self {
            vault_entries,
            user_file,
        }
    }

    /// Any matching key is Trusted. Entries for host:port with no match are a Mismatch,
    /// including entries of a different key type: strict is the safer default.
    /// A missing or unreadable user file contributes no entries.
    pub fn check(&self, host: &str, port: u16, key: &PublicKey) -> HostKeyStatus {
        let name = lookup_name(host, port);
        let mut found: Vec<(PublicKey, bool)> = self
            .vault_entries
            .iter()
            .filter(|e| e.port == port && e.host.eq_ignore_ascii_case(host))
            .filter_map(|e| {
                PublicKey::from_openssh(&e.public_key)
                    .ok()
                    .map(|k| (k, false))
            })
            .collect();
        if let Some(text) = self
            .user_file
            .as_ref()
            .and_then(|p| std::fs::read_to_string(p).ok())
        {
            found.extend(text.lines().filter_map(|l| parse_line(l, &name)));
        }
        let same = |k: &PublicKey| k.key_data() == key.key_data();
        if found.iter().any(|(k, rev)| *rev && same(k)) {
            return HostKeyStatus::Mismatch {
                expected: Self::expected(&found),
            };
        }
        if found.iter().any(|(k, rev)| !*rev && same(k)) {
            return HostKeyStatus::Trusted;
        }
        if found.is_empty() {
            return HostKeyStatus::Unknown;
        }
        HostKeyStatus::Mismatch {
            expected: Self::expected(&found),
        }
    }

    fn expected(found: &[(PublicKey, bool)]) -> Vec<String> {
        found
            .iter()
            .filter(|(_, rev)| !rev)
            .map(|(k, _)| fingerprint(k))
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::EntityId;

    const KEY: &str =
        "ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAIC8RUSxlzcvuUYzbvjLo/ZYp6kBW4u8nCfE9t4x9LBZD";
    const FP: &str = "SHA256:SGFkfTzv+/KJTTuk9guMNdtdpCTlxwHwdF4ZE9AVGvU";
    // ssh-keygen -lv output for KEY.
    const ART: &str = "\
+--[ED25519 256]--+
|     .=. . ..=*OO|
|     o .. + oo=+=|
|      .  . o.oo.E|
|     . .    .o + |
|      . S  .o . .|
|           +.+...|
|          . ++o .|
|            ==.o |
|           ..=Oo |
+----[SHA256]-----+";
    // ssh-keygen -H output for KEY: example.com, then [example.com]:2222.
    const HASHED: &str = "\
|1|/dXO4jKpegQAFp8iqhsgAdRkjlU=|nRqzC2ksr43QDrDeGlqDJ0bnWXg= ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAIC8RUSxlzcvuUYzbvjLo/ZYp6kBW4u8nCfE9t4x9LBZD
|1|wOuSpUQfSKg0enLlm1dO+s7gGHQ=|fdWlzr5i7R9Edo9Z3mOCwNdavZ8= ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAIC8RUSxlzcvuUYzbvjLo/ZYp6kBW4u8nCfE9t4x9LBZD
";

    fn key() -> PublicKey {
        PublicKey::from_openssh(KEY).unwrap()
    }

    fn other() -> PublicKey {
        ssh_key::PrivateKey::random(&mut ssh_key::rand_core::OsRng, Algorithm::Ed25519)
            .unwrap()
            .public_key()
            .clone()
    }

    fn entry(host: &str, port: u16, k: &PublicKey) -> KnownHostEntry {
        KnownHostEntry {
            id: EntityId::new(),
            slug: "e".into(),
            host: host.into(),
            port,
            key_type: "ssh-ed25519".into(),
            public_key: k.to_openssh().unwrap(),
        }
    }

    fn file(content: &str) -> (tempfile::TempDir, PathBuf) {
        let d = tempfile::tempdir().unwrap();
        let p = d.path().join("known_hosts");
        std::fs::write(&p, content).unwrap();
        (d, p)
    }

    fn none() -> Option<PathBuf> {
        Some(PathBuf::from("/nonexistent/known_hosts"))
    }

    #[test]
    fn trusted_from_vault_entry() {
        let kh = KnownHosts::new(vec![entry("Example.com", 22, &key())], none());
        assert_eq!(kh.check("example.com", 22, &key()), HostKeyStatus::Trusted);
    }

    #[test]
    fn trusted_from_user_file_hashed_entry() {
        let (_d, p) = file(HASHED);
        let kh = KnownHosts::new(vec![], Some(p));
        assert_eq!(kh.check("example.com", 22, &key()), HostKeyStatus::Trusted);
    }

    #[test]
    fn unknown_when_absent() {
        let (_d, p) = file(HASHED);
        let kh = KnownHosts::new(vec![], Some(p));
        assert_eq!(kh.check("other.com", 22, &key()), HostKeyStatus::Unknown);
        assert_eq!(
            KnownHosts::new(vec![], none()).check("a", 22, &key()),
            HostKeyStatus::Unknown
        );
    }

    #[test]
    fn mismatch_when_key_differs() {
        let kh = KnownHosts::new(vec![entry("example.com", 22, &key())], none());
        assert_eq!(
            kh.check("example.com", 22, &other()),
            HostKeyStatus::Mismatch {
                expected: vec![FP.to_string()]
            }
        );
    }

    #[test]
    fn port_bracket_form_matches() {
        let (_d, p) = file(HASHED);
        let kh = KnownHosts::new(vec![], Some(p));
        assert_eq!(
            kh.check("example.com", 2222, &key()),
            HostKeyStatus::Trusted
        );
        assert_eq!(
            kh.check("example.com", 2223, &key()),
            HostKeyStatus::Unknown
        );
        let (_d, p) = file(&format!("[example.com]:2222 {KEY}\n"));
        let kh = KnownHosts::new(vec![], Some(p));
        assert_eq!(
            kh.check("example.com", 2222, &key()),
            HostKeyStatus::Trusted
        );
        assert_eq!(kh.check("example.com", 22, &key()), HostKeyStatus::Unknown);
    }

    #[test]
    fn plain_lists_markers_and_junk() {
        let (_d, p) = file(&format!(
            "# c\ngarbage\n@cert-authority *.x {KEY}\n*.wild {KEY}\na.com,b.com {KEY}\n@revoked bad.com {KEY}\n"
        ));
        let kh = KnownHosts::new(vec![], Some(p));
        assert_eq!(kh.check("b.com", 22, &key()), HostKeyStatus::Trusted);
        assert_eq!(kh.check("x.wild", 22, &key()), HostKeyStatus::Unknown);
        assert_eq!(kh.check("x.x", 22, &key()), HostKeyStatus::Unknown);
        assert_eq!(
            kh.check("bad.com", 22, &key()),
            HostKeyStatus::Mismatch { expected: vec![] }
        );
    }

    #[test]
    fn fingerprint_and_randomart_match_ssh_keygen() {
        assert_eq!(fingerprint(&key()), FP);
        assert_eq!(randomart(&key()), ART);
    }
}
