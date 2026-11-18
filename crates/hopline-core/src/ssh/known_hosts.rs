//! Host-key verification against the vault's known hosts plus an OpenSSH `known_hosts` file.
use std::path::PathBuf;

use base64ct::{Base64, Encoding};
use hmac::{Hmac, Mac};
use sha1::Sha1;
use ssh_key::{HashAlg, PublicKey};

use crate::error::Result;
use crate::model::KnownHostEntry;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum HostKeyStatus {
    Trusted,
    Unknown,
    /// Entries exist for this host:port but none match (or the key is revoked).
    /// `expected` holds the SHA256 fingerprints of the non-revoked entries; `sources` says
    /// where the blocking pins live, so the user knows what to clear.
    Mismatch {
        expected: Vec<String>,
        sources: Vec<PinSource>,
    },
}

/// Where a pin that blocks a connection lives.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum PinSource {
    /// A `known_hosts/<slug>.toml` entry in the vault.
    Vault,
    /// A line in the user's OpenSSH `known_hosts` file.
    UserFile,
    /// An `@revoked` line in the user's file matches the presented key.
    Revoked,
}

#[derive(Clone)]
pub struct KnownHosts {
    vault_entries: Vec<KnownHostEntry>,
    /// Contents of the user file (lossy UTF-8); empty if the file does not exist.
    user_text: String,
}

const UNPARSEABLE: &str = "<unparseable key>";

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
    let label = key_label(key);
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

/// `ssh-keygen -lv` header label, e.g. `RSA 2048`.
fn key_label(key: &PublicKey) -> String {
    let bits = |n: &[u8]| n.len() * 8 - n.first().map_or(0, |b| b.leading_zeros() as usize);
    match key.key_data() {
        ssh_key::public::KeyData::Rsa(r) => {
            format!("RSA {}", bits(r.n.as_positive_bytes().unwrap_or(&[])))
        }
        ssh_key::public::KeyData::Ecdsa(e) => format!(
            "ECDSA {}",
            match e {
                ssh_key::public::EcdsaPublicKey::NistP256(_) => 256,
                ssh_key::public::EcdsaPublicKey::NistP384(_) => 384,
                ssh_key::public::EcdsaPublicKey::NistP521(_) => 521,
            }
        ),
        ssh_key::public::KeyData::SkEcdsaSha2NistP256(_) => "ECDSA-SK 256".into(),
        ssh_key::public::KeyData::SkEd25519(_) => "ED25519-SK 256".into(),
        ssh_key::public::KeyData::Ed25519(_) => "ED25519 256".into(),
        _ => key.algorithm().as_str().to_uppercase(),
    }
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

enum Line {
    /// `@revoked` key: applies to every host.
    Revoked(PublicKey),
    /// Entry whose pattern matches; `None` if its key could not be parsed.
    Entry(Option<PublicKey>),
}

fn parse_line(line: &str, name: &str) -> Option<Line> {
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
    let key = PublicKey::from_openssh(&format!("{kt} {kb}")).ok();
    if revoked {
        // Revocation ignores the host pattern, as in OpenSSH.
        return key.map(Line::Revoked);
    }
    let hit = if patterns.starts_with("|1|") {
        hashed_match(patterns, name)
    } else {
        // shortcut: wildcard/negated patterns (`*`, `?`, `!`) never match in M1; upgrade if users rely on them.
        patterns
            .split(',')
            .any(|p| !p.contains(['*', '?', '!']) && p.to_ascii_lowercase() == name)
    };
    hit.then_some(Line::Entry(key))
}

impl KnownHosts {
    /// `user_file: None` means the default `~/.ssh/known_hosts`. A missing file means no
    /// entries; any other I/O error fails closed.
    pub fn new(vault_entries: Vec<KnownHostEntry>, user_file: Option<PathBuf>) -> Result<Self> {
        let path =
            user_file.or_else(|| dirs::home_dir().map(|h| h.join(".ssh").join("known_hosts")));
        let user_text = match path.as_ref().map(std::fs::read) {
            None => String::new(),
            Some(Ok(bytes)) => String::from_utf8_lossy(&bytes).into_owned(),
            Some(Err(e)) if e.kind() == std::io::ErrorKind::NotFound => String::new(),
            Some(Err(e)) => {
                let p = path
                    .as_deref()
                    .unwrap_or(std::path::Path::new(""))
                    .display();
                return Err(std::io::Error::new(e.kind(), format!("cannot read {p}: {e}")).into());
            }
        };
        Ok(Self {
            vault_entries,
            user_text,
        })
    }

    /// Key types (`ssh-ed25519`, `ecdsa-sha2-nistp256`, `ssh-rsa`, ...) pinned for host:port,
    /// vault first, without duplicates. Connections offer these first, as OpenSSH does, so a
    /// host pinned only by its ECDSA or RSA key is not met with an Ed25519 key it never pinned.
    pub fn algorithms_for(&self, host: &str, port: u16) -> Vec<String> {
        let name = lookup_name(host, port);
        let vault = self
            .vault_entries
            .iter()
            .filter(|e| e.port == port && e.host.eq_ignore_ascii_case(host))
            .filter_map(|e| PublicKey::from_openssh(&e.public_key).ok());
        let user = self
            .user_text
            .lines()
            .filter_map(|l| match parse_line(l, &name) {
                Some(Line::Entry(Some(k))) => Some(k),
                _ => None,
            });
        let mut out: Vec<String> = vec![];
        for k in vault.chain(user) {
            let a = k.algorithm().as_str().to_owned();
            if !out.contains(&a) {
                out.push(a);
            }
        }
        out
    }

    /// Any matching key is Trusted. Entries for host:port with no match are a Mismatch,
    /// including entries of a different key type or with an unparseable key: strict is
    /// the safer default, and safe because connections offer the pinned types first
    /// (`algorithms_for`), so a server shows another type only once it lost the pinned key. A presented key equal to any `@revoked` key is always a Mismatch.
    pub fn check(&self, host: &str, port: u16, key: &PublicKey) -> HostKeyStatus {
        let name = lookup_name(host, port);
        let mut entries: Vec<Option<PublicKey>> = self
            .vault_entries
            .iter()
            .filter(|e| e.port == port && e.host.eq_ignore_ascii_case(host))
            .map(|e| PublicKey::from_openssh(&e.public_key).ok())
            .collect();
        let mut sources = vec![];
        if !entries.is_empty() {
            sources.push(PinSource::Vault);
        }
        let mut revoked = false;
        for line in self.user_text.lines().filter_map(|l| parse_line(l, &name)) {
            match line {
                Line::Revoked(k) => revoked |= k.key_data() == key.key_data(),
                Line::Entry(k) => {
                    if !sources.contains(&PinSource::UserFile) {
                        sources.push(PinSource::UserFile);
                    }
                    entries.push(k)
                }
            }
        }
        let expected = || {
            entries
                .iter()
                .map(|k| {
                    k.as_ref()
                        .map_or_else(|| UNPARSEABLE.to_string(), fingerprint)
                })
                .collect()
        };
        if revoked {
            return HostKeyStatus::Mismatch {
                expected: expected(),
                sources: vec![PinSource::Revoked],
            };
        }
        if entries
            .iter()
            .flatten()
            .any(|k| k.key_data() == key.key_data())
        {
            return HostKeyStatus::Trusted;
        }
        if entries.is_empty() {
            return HostKeyStatus::Unknown;
        }
        HostKeyStatus::Mismatch {
            expected: expected(),
            sources,
        }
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

    const ECKEY: &str = "ecdsa-sha2-nistp256 AAAAE2VjZHNhLXNoYTItbmlzdHAyNTYAAAAIbmlzdHAyNTYAAABBBFFePyT3l8m6aceJTNT4lpMimjj/rVaL+3ZdMOyJQp86uDg0NwxOhvjKy1fivSik9iHSppaSGiP7JPExqaxl8x8=";
    const ECFP: &str = "SHA256:C85ujet6X1D61UZO4m7P/CAqxHAQEMySMwQ28IjUHb8";
    const RSAKEY: &str = "ssh-rsa AAAAB3NzaC1yc2EAAAADAQABAAABAQDu7gWb/ePP2ZBeV6QaTIRm+MZjKfl2q3rJWHXfvjwDcZm5hPMM0QzoWa2EsJj7EWb4vzEGtZ++QvV2mDXm9PtlrPzBO5+YsT5Po6YB18vmxHLeDs0u95W7uGs8leJBzpixy8gFbHVgvoS3UI6nxKIw/51NF0OR9BKSW1bfxCH8dzJTET/kPWU9K4tDUUab88+Re7Ww00kFDrc8DkRQlfvZ55IrrQztwTSd1S28jb48+ovtofwgStvjzsEuBJzKOsCqqLkS1ixiRt+WkGXRLTHNs2TkALvycSEJNo0dn7Pl1FMV6QEyqDi6MJqhlHFzYE1cNYfA+QskMQq70k0U3SIX";
    const RSAART: &str = "\
+---[RSA 2048]----+
|            .    |
|           o     |
|            o    |
|        . +. + . |
|        SB.+.oo +|
|         o=.=o+=o|
|      .   +  OB=+|
|     o.  o  oE==O|
|     .o+=. ..o=*+|
+----[SHA256]-----+";
    const ECART: &str = "\
+---[ECDSA 256]---+
|+*o+++o.         |
|+o*.o.o          |
|o .+   o  . . o  |
|      . oo . *   |
|      .ES   o +  |
|     o .o+ o .   |
|      o+. o + .  |
|     .+ o. o = . |
|    .=+o...   +..|
+----[SHA256]-----+";

    fn pk(s: &str) -> PublicKey {
        PublicKey::from_openssh(s).unwrap()
    }

    fn hostfile(content: &str) -> KnownHosts {
        let (d, p) = file(content);
        let k = mk(vec![], Some(p));
        std::mem::forget(d);
        k
    }

    fn key() -> PublicKey {
        PublicKey::from_openssh(KEY).unwrap()
    }

    fn other() -> PublicKey {
        ssh_key::PrivateKey::random(&mut ssh_key::rand_core::OsRng, ssh_key::Algorithm::Ed25519)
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

    fn mk(v: Vec<KnownHostEntry>, p: Option<PathBuf>) -> KnownHosts {
        KnownHosts::new(v, p).unwrap()
    }

    fn none() -> Option<PathBuf> {
        Some(PathBuf::from("/nonexistent/known_hosts"))
    }

    #[test]
    fn trusted_from_vault_entry() {
        let kh = mk(vec![entry("Example.com", 22, &key())], none());
        assert_eq!(kh.check("example.com", 22, &key()), HostKeyStatus::Trusted);
    }

    #[test]
    fn trusted_from_user_file_hashed_entry() {
        let (_d, p) = file(HASHED);
        let kh = mk(vec![], Some(p));
        assert_eq!(kh.check("example.com", 22, &key()), HostKeyStatus::Trusted);
    }

    #[test]
    fn unknown_when_absent() {
        let (_d, p) = file(HASHED);
        let kh = mk(vec![], Some(p));
        assert_eq!(kh.check("other.com", 22, &key()), HostKeyStatus::Unknown);
        assert_eq!(
            mk(vec![], none()).check("a", 22, &key()),
            HostKeyStatus::Unknown
        );
    }

    #[test]
    fn mismatch_when_key_differs() {
        let kh = mk(vec![entry("example.com", 22, &key())], none());
        assert_eq!(
            kh.check("example.com", 22, &other()),
            HostKeyStatus::Mismatch {
                expected: vec![FP.to_string()],
                sources: vec![PinSource::Vault],
            }
        );
    }

    #[test]
    fn port_bracket_form_matches() {
        let (_d, p) = file(HASHED);
        let kh = mk(vec![], Some(p));
        assert_eq!(
            kh.check("example.com", 2222, &key()),
            HostKeyStatus::Trusted
        );
        assert_eq!(
            kh.check("example.com", 2223, &key()),
            HostKeyStatus::Unknown
        );
        let (_d, p) = file(&format!("[example.com]:2222 {KEY}\n"));
        let kh = mk(vec![], Some(p));
        assert_eq!(
            kh.check("example.com", 2222, &key()),
            HostKeyStatus::Trusted
        );
        assert_eq!(kh.check("example.com", 22, &key()), HostKeyStatus::Unknown);
    }

    #[test]
    fn plain_lists_markers_and_junk() {
        let (_d, p) = file(&format!(
            "# c\ngarbage\n@cert-authority *.x {KEY}\n*.wild {KEY}\na.com,b.com {KEY}\n@revoked bad.com {ECKEY}\n"
        ));
        let kh = mk(vec![], Some(p));
        assert_eq!(kh.check("b.com", 22, &key()), HostKeyStatus::Trusted);
        assert_eq!(kh.check("x.wild", 22, &key()), HostKeyStatus::Unknown);
        assert_eq!(kh.check("x.x", 22, &key()), HostKeyStatus::Unknown);
        assert_eq!(
            kh.check("bad.com", 22, &pk(ECKEY)),
            HostKeyStatus::Mismatch {
                expected: vec![],
                sources: vec![PinSource::Revoked],
            }
        );
    }

    #[test]
    fn mismatch_names_its_sources() {
        use PinSource::*;
        let (_d, p) = file(&format!("h.com {ECKEY}\n"));
        let both = mk(vec![entry("h.com", 22, &key())], Some(p.clone()));
        assert_eq!(
            both.check("h.com", 22, &other()),
            HostKeyStatus::Mismatch {
                expected: vec![FP.to_string(), ECFP.to_string()],
                sources: vec![Vault, UserFile],
            }
        );
        let user = mk(vec![], Some(p));
        assert!(matches!(
            user.check("h.com", 22, &other()),
            HostKeyStatus::Mismatch { sources, .. } if sources == vec![UserFile]
        ));
        let vault = mk(vec![entry("h.com", 22, &key())], none());
        assert!(matches!(
            vault.check("h.com", 22, &other()),
            HostKeyStatus::Mismatch { sources, .. } if sources == vec![Vault]
        ));
        let revoked = hostfile(&format!("@revoked * {KEY}\nh.com {KEY}\n"));
        assert!(matches!(
            revoked.check("h.com", 22, &key()),
            HostKeyStatus::Mismatch { sources, .. } if sources == vec![Revoked]
        ));
    }

    #[test]
    fn algorithms_for_lists_pinned_types_vault_first() {
        let (_d, p) = file(&format!(
            "h.com {ECKEY}\nh.com {KEY}\n[h.com]:2222 {RSAKEY}\n@revoked h.com {RSAKEY}\nh.com ssh-fancy AAAA\n"
        ));
        let kh = mk(vec![entry("h.com", 22, &key())], Some(p));
        assert_eq!(
            kh.algorithms_for("H.com", 22),
            vec!["ssh-ed25519".to_string(), "ecdsa-sha2-nistp256".into()]
        );
        assert_eq!(
            kh.algorithms_for("h.com", 2222),
            vec!["ssh-rsa".to_string()]
        );
        assert!(kh.algorithms_for("other.com", 22).is_empty());
    }

    #[test]
    fn fingerprint_and_randomart_match_ssh_keygen() {
        assert_eq!(fingerprint(&key()), FP);
        assert_eq!(randomart(&key()), ART);
    }

    #[test]
    fn ecdsa_entry_mismatch_and_trusted() {
        let kh = hostfile(&format!("h.com {ECKEY}\n"));
        assert_eq!(
            kh.check("h.com", 22, &key()),
            HostKeyStatus::Mismatch {
                expected: vec![ECFP.to_string()],
                sources: vec![PinSource::UserFile],
            }
        );
        assert_eq!(kh.check("h.com", 22, &pk(ECKEY)), HostKeyStatus::Trusted);
    }

    #[test]
    fn rsa_entry_trusted_and_other_type_mismatch() {
        let kh = hostfile(&format!("h.com {RSAKEY}\n"));
        assert_eq!(kh.check("h.com", 22, &pk(RSAKEY)), HostKeyStatus::Trusted);
        assert!(matches!(
            kh.check("h.com", 22, &pk(ECKEY)),
            HostKeyStatus::Mismatch { .. }
        ));
    }

    #[test]
    fn junk_key_line_is_mismatch() {
        let kh = hostfile("h.com ssh-fancy AAAA\nh.com ssh-ed25519 !!!!\n");
        assert_eq!(
            kh.check("h.com", 22, &key()),
            HostKeyStatus::Mismatch {
                expected: vec!["<unparseable key>".into(); 2],
                sources: vec![PinSource::UserFile],
            }
        );
    }

    #[test]
    fn revoked_wildcard_blocks_any_host() {
        let kh = hostfile(&format!("@revoked * {KEY}\n"));
        assert_eq!(
            kh.check("any.host", 22, &key()),
            HostKeyStatus::Mismatch {
                expected: vec![],
                sources: vec![PinSource::Revoked],
            }
        );
        let kh = hostfile(&format!("@revoked * {KEY}\nh.com {KEY}\n"));
        assert!(matches!(
            kh.check("h.com", 22, &key()),
            HostKeyStatus::Mismatch { .. }
        ));
    }

    #[test]
    fn revoked_other_key_does_not_count_as_entry() {
        let kh = hostfile(&format!("@revoked h.com {ECKEY}\n"));
        assert_eq!(kh.check("h.com", 22, &key()), HostKeyStatus::Unknown);
    }

    #[test]
    fn revoked_key_also_in_vault_is_mismatch() {
        let (_d, p) = file(&format!("@revoked * {KEY}\n"));
        let kh = mk(vec![entry("h.com", 22, &key())], Some(p));
        assert!(matches!(
            kh.check("h.com", 22, &key()),
            HostKeyStatus::Mismatch { .. }
        ));
    }

    #[test]
    fn randomart_rsa_and_ecdsa_match_ssh_keygen() {
        assert_eq!(randomart(&pk(RSAKEY)), RSAART);
        assert_eq!(randomart(&pk(ECKEY)), ECART);
    }

    #[test]
    fn invalid_utf8_comment_keeps_valid_entries() {
        let (_d, p) = file("");
        let mut bytes = b"# bad \xff\xfe comment\n".to_vec();
        bytes.extend(format!("h.com {KEY}\n").bytes());
        std::fs::write(&p, bytes).unwrap();
        assert_eq!(
            mk(vec![], Some(p)).check("h.com", 22, &key()),
            HostKeyStatus::Trusted
        );
    }

    #[cfg(unix)]
    #[test]
    fn unreadable_user_file_is_error() {
        use std::os::unix::fs::PermissionsExt;
        let (_d, p) = file(&format!("h.com {KEY}\n"));
        std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o0)).unwrap();
        if std::fs::read(&p).is_ok() {
            return; // running as root
        }
        assert!(KnownHosts::new(vec![], Some(p)).is_err());
    }
}
