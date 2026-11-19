//! Remote OS detection: one read-only probe on its own exec channel, parsed here.
//! The probe output is untrusted: every field is filtered and length-capped.
use std::time::Duration;

use super::connection::Connection;

/// Never typed into the user's shell; runs on a separate exec channel.
pub const OS_PROBE: &str = "cat /etc/os-release 2>/dev/null; echo ---; uname -srm 2>/dev/null";
pub const OS_PROBE_MAX: usize = 16 * 1024;
pub const OS_PROBE_TIMEOUT: Duration = Duration::from_secs(5);

const ID_MAX: usize = 32;
const ID_LIKE_MAX: usize = 8;
const PRETTY_MAX: usize = 80;
const KERNEL_MAX: usize = 64;
const ARCH_MAX: usize = 32;

/// What the probe found. `id`/`id_like` are os-release ids (`[a-z0-9._-]`, ≤ 32 chars, may be
/// empty); `kernel` is `uname -sr` and `arch` is `uname -m`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OsInfo {
    pub id: String,
    pub id_like: Vec<String>,
    pub pretty: String,
    pub kernel: Option<String>,
    pub arch: Option<String>,
}

impl Connection {
    /// Best effort: `None` when the server refuses exec, times out, fails or sends nothing usable.
    pub async fn detect_os(&self) -> Option<OsInfo> {
        let out = self
            .exec_capture(OS_PROBE, OS_PROBE_MAX, OS_PROBE_TIMEOUT)
            .await
            .ok()?;
        parse_probe(&out)
    }
}

/// Parses `OS_PROBE` output: os-release, a `---` line, then `uname -srm`. `None` when nothing
/// usable came back (no id, no family, no name and no kernel).
pub fn parse_probe(out: &[u8]) -> Option<OsInfo> {
    let text = String::from_utf8_lossy(out);
    let lines: Vec<&str> = text.lines().map(|l| l.trim_end_matches('\r')).collect();
    // The last separator: os-release content is untrusted and may itself hold a `---` line.
    let (release, uname) = match lines.iter().rposition(|l| *l == "---") {
        Some(i) => (&lines[..i], &lines[i + 1..]),
        None => (&lines[..], &[][..]),
    };
    let mut kv = std::collections::HashMap::new();
    for line in release {
        if let Some((k, v)) = line.trim().split_once('=') {
            if !k.is_empty()
                && k.bytes()
                    .all(|b| b.is_ascii_uppercase() || b.is_ascii_digit() || b == b'_')
            {
                kv.insert(k, unquote(v));
            }
        }
    }
    let get = |k: &str| {
        kv.get(k)
            .map(|v| clean(v, PRETTY_MAX))
            .filter(|v| !v.is_empty())
    };
    let id = kv.get("ID").map(|v| ident(v)).unwrap_or_default();
    let id_like: Vec<String> = kv
        .get("ID_LIKE")
        .map(|v| {
            v.split_whitespace()
                .map(ident)
                .filter(|s| !s.is_empty())
                .take(ID_LIKE_MAX)
                .collect()
        })
        .unwrap_or_default();
    let words: Vec<&str> = uname
        .iter()
        .find(|l| !l.trim().is_empty())
        .map(|l| l.split_whitespace().collect())
        .unwrap_or_default();
    // `uname -srm`: sysname and release, then the machine; fewer words means no machine.
    let (kernel, arch) = match words.as_slice() {
        [] => (None, None),
        [k @ .., m] if words.len() >= 3 => (Some(k.join(" ")), Some(*m)),
        all => (Some(all.join(" ")), None),
    };
    let kernel = kernel
        .map(|k| clean(&k, KERNEL_MAX))
        .filter(|k| !k.is_empty());
    let arch = arch.map(|a| clean(a, ARCH_MAX)).filter(|a| !a.is_empty());
    let named = match (get("NAME"), get("VERSION_ID")) {
        (Some(n), Some(v)) => Some(clean(&format!("{n} {v}"), PRETTY_MAX)),
        (n, _) => n,
    };
    let pretty = get("PRETTY_NAME")
        .or(named)
        .or_else(|| kernel.clone())
        .unwrap_or_default();
    if id.is_empty() && id_like.is_empty() && pretty.is_empty() && kernel.is_none() {
        return None;
    }
    Some(OsInfo {
        id,
        id_like,
        pretty,
        kernel,
        arch,
    })
}

/// An os-release value: single- or double-quoted or bare; backslash escapes outside single
/// quotes. An unterminated quote runs to the end of the line.
fn unquote(v: &str) -> String {
    let v = v.trim();
    let (quote, body) = match v.chars().next() {
        Some(q @ ('"' | '\'')) => (Some(q), &v[1..]),
        _ => (None, v),
    };
    let mut out = String::new();
    let mut chars = body.chars();
    while let Some(c) = chars.next() {
        match c {
            c if Some(c) == quote => break,
            '\\' if quote != Some('\'') => out.extend(chars.next()),
            c => out.push(c),
        }
    }
    out
}

/// No control, bidi or zero-width format characters, trimmed, at most `max` chars (counted as chars, never bytes).
pub(crate) fn clean(v: &str, max: usize) -> String {
    // Bidi overrides, isolates, zero-width and BOM could reorder or hide text next to it in the UI.
    // Also the Arabic letter mark, word joiner and invisible operators, the deprecated format
    // controls and the soft hyphen: the Cf characters that can hide or reorder text.
    let hidden = |c: char| matches!(c, '\u{00AD}' | '\u{061C}' | '\u{180E}' | '\u{200B}'..='\u{200F}' | '\u{202A}'..='\u{202E}' | '\u{2060}'..='\u{2064}' | '\u{2066}'..='\u{206F}' | '\u{FEFF}');
    let s: String = v
        .chars()
        .filter(|&c| !c.is_control() && !hidden(c))
        .collect();
    s.trim()
        .chars()
        .take(max)
        .collect::<String>()
        .trim_end()
        .to_string()
}

/// An os-release id: lowercased, only `[a-z0-9._-]`, at most 32 chars.
fn ident(v: &str) -> String {
    v.to_ascii_lowercase()
        .chars()
        .filter(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || matches!(c, '.' | '_' | '-'))
        .take(ID_MAX)
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn probe(os_release: &str, uname: &str) -> Vec<u8> {
        format!("{os_release}---\n{uname}\n").into_bytes()
    }

    fn info(
        id: &str,
        like: &[&str],
        pretty: &str,
        kernel: Option<&str>,
        arch: Option<&str>,
    ) -> OsInfo {
        OsInfo {
            id: id.into(),
            id_like: like.iter().map(|s| s.to_string()).collect(),
            pretty: pretty.into(),
            kernel: kernel.map(Into::into),
            arch: arch.map(Into::into),
        }
    }

    const DEBIAN_12: &str = r#"PRETTY_NAME="Debian GNU/Linux 12 (bookworm)"
NAME="Debian GNU/Linux"
VERSION_ID="12"
VERSION="12 (bookworm)"
VERSION_CODENAME=bookworm
ID=debian
HOME_URL="https://www.debian.org/"
SUPPORT_URL="https://www.debian.org/support"
BUG_REPORT_URL="https://bugs.debian.org/"
"#;

    const UBUNTU_2404: &str = r#"PRETTY_NAME="Ubuntu 24.04 LTS"
NAME="Ubuntu"
VERSION_ID="24.04"
VERSION="24.04 LTS (Noble Numbat)"
VERSION_CODENAME=noble
ID=ubuntu
ID_LIKE=debian
HOME_URL="https://www.ubuntu.com/"
UBUNTU_CODENAME=noble
LOGO=ubuntu-logo
"#;

    const MINT: &str = r#"NAME="Linux Mint"
VERSION="21.3 (Virginia)"
ID=linuxmint
ID_LIKE="ubuntu debian"
PRETTY_NAME="Linux Mint 21.3"
VERSION_ID="21.3"
"#;

    const ROCKY_9: &str = r#"NAME="Rocky Linux"
VERSION="9.4 (Blue Onyx)"
ID="rocky"
ID_LIKE="rhel centos fedora"
VERSION_ID="9.4"
PLATFORM_ID="platform:el9"
PRETTY_NAME="Rocky Linux 9.4 (Blue Onyx)"
ANSI_COLOR="0;32"
CPE_NAME="cpe:/o:rocky:rocky:9::baseos"
"#;

    const FEDORA: &str = r#"NAME="Fedora Linux"
VERSION="40 (Server Edition)"
ID=fedora
VERSION_ID=40
PRETTY_NAME="Fedora Linux 40 (Server Edition)"
VARIANT_ID=server
"#;

    const ALPINE: &str = r#"NAME="Alpine Linux"
ID=alpine
VERSION_ID=3.20.3
PRETTY_NAME="Alpine Linux v3.20"
HOME_URL="https://alpinelinux.org/"
"#;

    const ARCH: &str = r#"NAME="Arch Linux"
PRETTY_NAME="Arch Linux"
ID=arch
BUILD_ID=rolling
ANSI_COLOR="38;2;23;147;209"
"#;

    const OPENSUSE: &str = r#"NAME="openSUSE Leap"
VERSION="15.6"
ID="opensuse-leap"
ID_LIKE="suse opensuse"
VERSION_ID="15.6"
PRETTY_NAME="openSUSE Leap 15.6"
"#;

    const NIXOS: &str = r#"BUG_REPORT_URL="https://github.com/NixOS/nixpkgs/issues"
BUILD_ID="24.05.20240801.abcdef0"
ID=nixos
NAME=NixOS
PRETTY_NAME="NixOS 24.05 (Uakari)"
VERSION_ID="24.05"
"#;

    const FREEBSD: &str = r#"NAME=FreeBSD
VERSION="14.1-RELEASE"
VERSION_ID="14.1"
ID=freebsd
ANSI_COLOR="0;31"
PRETTY_NAME="FreeBSD 14.1-RELEASE"
"#;

    #[test]
    fn real_world_samples() {
        let k = |s: &str| Some(s.to_string());
        let cases = [
            (
                probe(DEBIAN_12, "Linux 6.1.0-23-amd64 x86_64"),
                info(
                    "debian",
                    &[],
                    "Debian GNU/Linux 12 (bookworm)",
                    Some("Linux 6.1.0-23-amd64"),
                    Some("x86_64"),
                ),
            ),
            (
                probe(UBUNTU_2404, "Linux 6.8.0-45-generic x86_64"),
                info(
                    "ubuntu",
                    &["debian"],
                    "Ubuntu 24.04 LTS",
                    Some("Linux 6.8.0-45-generic"),
                    Some("x86_64"),
                ),
            ),
            (
                probe(MINT, "Linux 5.15.0-91-generic x86_64"),
                info(
                    "linuxmint",
                    &["ubuntu", "debian"],
                    "Linux Mint 21.3",
                    Some("Linux 5.15.0-91-generic"),
                    Some("x86_64"),
                ),
            ),
            (
                probe(ROCKY_9, "Linux 5.14.0-427.el9.x86_64 x86_64"),
                info(
                    "rocky",
                    &["rhel", "centos", "fedora"],
                    "Rocky Linux 9.4 (Blue Onyx)",
                    Some("Linux 5.14.0-427.el9.x86_64"),
                    Some("x86_64"),
                ),
            ),
            (
                probe(FEDORA, "Linux 6.8.5-301.fc40.aarch64 aarch64"),
                info(
                    "fedora",
                    &[],
                    "Fedora Linux 40 (Server Edition)",
                    Some("Linux 6.8.5-301.fc40.aarch64"),
                    Some("aarch64"),
                ),
            ),
            (
                probe(ALPINE, "Linux 6.6.32-0-lts x86_64"),
                info(
                    "alpine",
                    &[],
                    "Alpine Linux v3.20",
                    Some("Linux 6.6.32-0-lts"),
                    Some("x86_64"),
                ),
            ),
            (
                probe(ARCH, "Linux 6.10.2-arch1-1 x86_64"),
                info(
                    "arch",
                    &[],
                    "Arch Linux",
                    Some("Linux 6.10.2-arch1-1"),
                    Some("x86_64"),
                ),
            ),
            (
                probe(OPENSUSE, "Linux 6.4.0-150600.21-default x86_64"),
                info(
                    "opensuse-leap",
                    &["suse", "opensuse"],
                    "openSUSE Leap 15.6",
                    Some("Linux 6.4.0-150600.21-default"),
                    Some("x86_64"),
                ),
            ),
            (
                probe(NIXOS, "Linux 6.6.43 x86_64"),
                info(
                    "nixos",
                    &[],
                    "NixOS 24.05 (Uakari)",
                    Some("Linux 6.6.43"),
                    Some("x86_64"),
                ),
            ),
            (
                probe(FREEBSD, "FreeBSD 14.1-RELEASE amd64"),
                info(
                    "freebsd",
                    &[],
                    "FreeBSD 14.1-RELEASE",
                    Some("FreeBSD 14.1-RELEASE"),
                    Some("amd64"),
                ),
            ),
            // macOS: no os-release, so the display name falls back to `uname -sr`.
            (
                probe("", "Darwin 23.5.0 arm64"),
                info(
                    "",
                    &[],
                    "Darwin 23.5.0",
                    k("Darwin 23.5.0").as_deref(),
                    Some("arm64"),
                ),
            ),
            // BusyBox appliance: no os-release.
            (
                probe("", "Linux 4.14.180 armv7l"),
                info(
                    "",
                    &[],
                    "Linux 4.14.180",
                    Some("Linux 4.14.180"),
                    Some("armv7l"),
                ),
            ),
        ];
        for (out, want) in cases {
            assert_eq!(parse_probe(&out), Some(want));
        }
    }

    #[test]
    fn nothing_useful_is_none() {
        assert_eq!(parse_probe(b""), None);
        assert_eq!(parse_probe(b"---\n"), None);
        let junk: Vec<u8> = (0..4096u32)
            .map(|i| (i.wrapping_mul(2654435761) >> 13) as u8)
            .collect();
        assert_eq!(parse_probe(&junk), None);
        assert_eq!(parse_probe(&[0xff, 0xfe, b'=', 0x00, b'\n', 0xc3]), None);
    }

    #[test]
    fn name_and_version_when_no_pretty_name() {
        let out = probe(
            "NAME=\"Foo OS\"\nVERSION_ID=2.1\nID=foo\n",
            "Linux 6.0 x86_64",
        );
        assert_eq!(parse_probe(&out).unwrap().pretty, "Foo OS 2.1");
    }

    #[test]
    fn quotes_escapes_and_garbage_lines() {
        let out = probe(
            concat!(
                "# comment\n",
                "  \n",
                "not a line\n",
                "lower=ignored\n",
                "PRETTY_NAME='Single \"quoted\"'\n",
                "ID=\"de\\\"bian\"\n",
                "ID_LIKE=\"a\\\\b  c\"\n",
                "UNKNOWN_KEY=whatever\n",
            ),
            "Linux 6.0 x86_64",
        );
        let i = parse_probe(&out).unwrap();
        assert_eq!(i.pretty, "Single \"quoted\"");
        // A `"` is outside [a-z0-9._-]: filtered out of the id.
        assert_eq!(i.id, "debian");
        assert_eq!(i.id_like, vec!["ab", "c"]);
    }

    #[test]
    fn unterminated_quote_takes_the_rest() {
        let out = probe("PRETTY_NAME=\"Half open\nID=x\n", "");
        let i = parse_probe(&out).unwrap();
        assert_eq!(i.pretty, "Half open");
        assert_eq!(i.kernel, None);
    }

    #[test]
    fn fields_are_capped_and_control_chars_stripped() {
        let long = "x".repeat(500);
        let out = probe(
            &format!(
                "PRETTY_NAME=\"Evil\x1b[31m red\x07 {long}\"\nID=UPPER-{long}\nID_LIKE=\"{}\"\n",
                "a ".repeat(50)
            ),
            &format!("Linux\x1b]0;t\x07 {long} {long}"),
        );
        let i = parse_probe(&out).unwrap();
        assert!(!i.pretty.chars().any(char::is_control), "{:?}", i.pretty);
        assert!(i.pretty.starts_with("Evil[31m red "), "{:?}", i.pretty);
        assert_eq!(i.pretty.chars().count(), PRETTY_MAX);
        assert_eq!(i.id.len(), ID_MAX);
        assert!(i.id.starts_with("upper-"));
        assert!(i
            .id
            .chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || "._-".contains(c)));
        assert_eq!(i.id_like.len(), ID_LIKE_MAX);
        let kernel = i.kernel.unwrap();
        assert!(kernel.chars().count() <= KERNEL_MAX && !kernel.chars().any(char::is_control));
        assert!(i.arch.unwrap().chars().count() <= ARCH_MAX);
    }

    #[test]
    fn bidi_and_format_chars_are_stripped() {
        let out = probe(
            "PRETTY_NAME=\"Ubuntu\u{202E}SL \u{200B}24.04\u{2066}\u{FEFF}\u{200F}\"\nID=ubuntu\n",
            "Linux\u{202A} 6.8 x86_64",
        );
        let i = parse_probe(out.as_slice()).unwrap();
        assert_eq!(i.pretty, "UbuntuSL 24.04");
        assert_eq!(i.kernel.as_deref(), Some("Linux 6.8"));
    }

    #[test]
    fn invisible_format_chars_are_stripped() {
        let s = "a\u{061C}b\u{2060}c\u{2061}d\u{2064}e\u{00AD}f\u{206A}g\u{180E}h";
        assert_eq!(clean(s, 100), "abcdefgh");
    }

    #[test]
    fn caps_count_chars_not_bytes() {
        // Multi-byte text right at the cap must not split a char (a byte slice would panic).
        let out = probe(&format!("PRETTY_NAME=\"{}\"\nID=x\n", "é".repeat(200)), "");
        assert_eq!(
            parse_probe(&out).unwrap().pretty.chars().count(),
            PRETTY_MAX
        );
    }

    #[test]
    fn last_separator_wins() {
        // A `---` line inside os-release noise does not end the os-release part early.
        let out = b"ID=alpine\n---\nPRETTY_NAME=\"Alpine\"\n---\r\nLinux 6.6 x86_64\r\n";
        let i = parse_probe(out).unwrap();
        assert_eq!(i.id, "alpine");
        assert_eq!(i.pretty, "Alpine");
        assert_eq!(i.kernel.as_deref(), Some("Linux 6.6"));
    }

    #[test]
    fn uname_without_arch() {
        let i = parse_probe(&probe("", "Linux")).unwrap();
        assert_eq!((i.kernel.as_deref(), i.arch), (Some("Linux"), None));
    }
}
