//! Installing and removing a public key in a remote `~/.ssh/authorized_keys`.
//!
//! The line is parsed with `ssh_key` and written back in canonical form (`<type> <base64>
//! [comment]`, the comment kept only when it matches `[A-Za-z0-9@._-]{1,64}`), so what reaches
//! the remote shell is fixed text plus a quoted word that cannot hold a quote, newline or option.
//! Each operation runs a fixed POSIX `sh` script (`sh -c <script> hopline <line>`) on an exec
//! channel; the line is the script's `$1` and nothing else is interpolated.
//!
//! Matching: install appends only when the exact canonical line is absent. Remove drops every line
//! that authorises the same key (`<type> <base64>`, with or without options or a comment), since a
//! line installed by another tool usually carries a different comment.
use std::time::Duration;

use crate::shell::quote;
use crate::ssh::Connection;
use crate::{CoreError, Result};

/// Output kept from a script run; the scripts print one word.
const OUTPUT_MAX: usize = 64 * 1024;
/// How long one script may run.
const TIMEOUT: Duration = Duration::from_secs(30);
const COMMENT_MAX: usize = 64;

/// Creates `~/.ssh` (0700) and `authorized_keys` (0600) when missing, and appends `$1` unless that
/// exact line is there. A file without a final newline gets one first, so the last key stays whole.
const INSTALL: &str = r#"set -eu
umask 077
cd
[ -d .ssh ] || mkdir -m 700 .ssh
f=.ssh/authorized_keys
[ -e "$f" ] || { : > "$f"; chmod 600 "$f"; }
if grep -qxF -e "$1" "$f"; then echo present; exit 0; fi
if [ -s "$f" ] && [ -n "$(tail -c 1 "$f")" ]; then echo >> "$f"; fi
printf '%s\n' "$1" >> "$f"
echo added
"#;

/// Writes every line except those authorising `$1`'s key to a temp file beside the original
/// (same filesystem), then moves it over the original. Prints `removed` or `absent`.
const REMOVE: &str = r#"set -eu
umask 077
cd
f=.ssh/authorized_keys
[ -f "$f" ] || { echo absent; exit 0; }
k=$(printf '%s\n' "$1" | cut -d ' ' -f 1,2)
t=$(mktemp .ssh/authorized_keys.XXXXXX)
trap 'rm -f "$t"' EXIT
n=0
while IFS= read -r l || [ -n "$l" ]; do
  case "$l" in
    "$k"|"$k "*|*" $k"|*" $k "*) n=$((n + 1)) ;;
    *) printf '%s\n' "$l" ;;
  esac
done < "$f" > "$t"
if [ "$n" -eq 0 ]; then echo absent; exit 0; fi
mv -f "$t" "$f"
echo removed
"#;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InstallOutcome {
    Added,
    AlreadyPresent,
}

/// `pub_line` parsed and re-serialised; a comment outside `[A-Za-z0-9@._-]{1,64}` is dropped.
pub fn canonical(pub_line: &str) -> Result<String> {
    let pub_line = pub_line.trim();
    if pub_line.chars().any(char::is_control) {
        return Err(CoreError::InvalidKey("one public key line expected".into()));
    }
    let mut key = ssh_key::PublicKey::from_openssh(pub_line)
        .map_err(|e| CoreError::InvalidKey(format!("not an OpenSSH public key: {e}")))?;
    let ok = |c: &str| {
        c.len() <= COMMENT_MAX
            && c.bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"@._-".contains(&b))
    };
    if !ok(key.comment()) {
        key.set_comment("");
    }
    let line = key
        .to_openssh()
        .map_err(|e| CoreError::InvalidKey(e.to_string()))?;
    Ok(line.trim_end().to_owned())
}

/// The exec command line: the fixed script and the canonical line as `$1`.
fn command(script: &'static str, line: &str) -> String {
    format!("sh -c {} hopline {}", quote(script), quote(line))
}

/// Runs `script` and returns its one-word answer; a non-zero exit or cut output is an error
/// carrying what the script printed.
async fn run(conn: &Connection, script: &'static str, line: &str) -> Result<String> {
    let o = conn
        .exec_run(&command(script, line), OUTPUT_MAX, TIMEOUT)
        .await?;
    let text = String::from_utf8_lossy(&o.output).trim().to_owned();
    if o.exit != Some(0) || o.truncated {
        let why = match (o.exit, o.signal) {
            (Some(c), _) => format!("exit {c}"),
            (None, Some(s)) => format!("signal {s}"),
            (None, None) => "no exit status".into(),
        };
        return Err(CoreError::Ssh(format!(
            "authorized_keys update failed ({why}): {text}"
        )));
    }
    Ok(text)
}

/// Appends `pub_line` to the remote `~/.ssh/authorized_keys` unless that exact line is there.
pub async fn install(conn: &Connection, pub_line: &str) -> Result<InstallOutcome> {
    let line = canonical(pub_line)?;
    match run(conn, INSTALL, &line).await?.as_str() {
        "added" => Ok(InstallOutcome::Added),
        "present" => Ok(InstallOutcome::AlreadyPresent),
        other => Err(CoreError::Ssh(format!("unexpected answer: {other}"))),
    }
}

/// Removes every line authorising `pub_line`'s key. `false`: no such line (nothing written).
pub async fn remove(conn: &Connection, pub_line: &str) -> Result<bool> {
    let line = canonical(pub_line)?;
    match run(conn, REMOVE, &line).await?.as_str() {
        "removed" => Ok(true),
        "absent" => Ok(false),
        other => Err(CoreError::Ssh(format!("unexpected answer: {other}"))),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const ED: &str = "AAAAC3NzaC1lZDI1NTE5AAAAIGq2Wm0xP7cRnV4kT1sY9bLh3eD8uJ6oZaF5wQ2yK0vE";

    fn key(comment: &str) -> String {
        let k = ssh_key::PrivateKey::random(
            &mut ssh_key::rand_core::OsRng,
            ssh_key::Algorithm::Ed25519,
        )
        .unwrap();
        let mut p = k.public_key().clone();
        p.set_comment(comment);
        p.to_openssh().unwrap()
    }

    #[test]
    fn rejects_malformed_pub_line() {
        for bad in [
            "",
            "garbage",
            "ssh-ed25519",
            "ssh-ed25519 notbase64!!",
            "ssh-ed25519 AAAA",
            &format!("command=\"sh\" ssh-ed25519 {ED} x"),
            &format!("ssh-ed25519 {ED} a\nssh-ed25519 {ED} b"),
            &format!("ssh-ed25519 {ED}'; rm -rf ~; '"),
        ] {
            assert!(
                matches!(canonical(bad), Err(CoreError::InvalidKey(_))),
                "{bad:?} -> {:?}",
                canonical(bad)
            );
        }
    }

    #[test]
    fn canonical_keeps_a_plain_comment_and_drops_others() {
        let k = key("ops@laptop-2.home_x");
        assert_eq!(canonical(&format!("  {k}\n")).unwrap(), k);
        let bare = canonical(&key("")).unwrap();
        assert_eq!(bare.split(' ').count(), 2);
        for c in ["has space", "quote'", "$(x)", &"a".repeat(65)] {
            let line = canonical(&key(c)).unwrap();
            assert_eq!(line.split(' ').count(), 2, "{c:?} kept in {line:?}");
        }
    }

    /// Runs the exec command line with a local `sh` against a temp HOME: the same text a remote
    /// login shell gets, quoting included.
    fn local(script: &'static str, home: &std::path::Path, line: &str) -> (bool, String) {
        let o = std::process::Command::new("sh")
            .args(["-c", &command(script, line)])
            .env("HOME", home)
            .current_dir(home)
            .output()
            .unwrap();
        (
            o.status.success(),
            String::from_utf8_lossy(&o.stdout).trim().to_owned(),
        )
    }

    #[cfg(unix)]
    #[test]
    fn scripts_install_once_and_remove_only_that_key() {
        use std::os::unix::fs::PermissionsExt;
        let d = tempfile::tempdir().unwrap();
        let (a, b) = (canonical(&key("a")).unwrap(), canonical(&key("b")).unwrap());
        assert_eq!(local(INSTALL, d.path(), &a), (true, "added".into()));
        let mode = |p: &str| {
            std::fs::metadata(d.path().join(p))
                .unwrap()
                .permissions()
                .mode()
                & 0o777
        };
        assert_eq!((mode(".ssh"), mode(".ssh/authorized_keys")), (0o700, 0o600));
        assert_eq!(local(INSTALL, d.path(), &a), (true, "present".into()));
        // A file without a final newline keeps its last line whole.
        let f = d.path().join(".ssh/authorized_keys");
        let other = key("other");
        std::fs::write(&f, format!("{a}\n# note\nfrom=\"10.0.0.1\" {other}")).unwrap();
        assert_eq!(local(INSTALL, d.path(), &b), (true, "added".into()));
        assert_eq!(
            std::fs::read_to_string(&f).unwrap(),
            format!("{a}\n# note\nfrom=\"10.0.0.1\" {other}\n{b}\n")
        );
        // Remove matches the key, whatever its options or comment.
        let other_bare = other.rsplit_once(' ').unwrap().0;
        assert_eq!(
            local(REMOVE, d.path(), other_bare),
            (true, "removed".into())
        );
        assert_eq!(
            std::fs::read_to_string(&f).unwrap(),
            format!("{a}\n# note\n{b}\n")
        );
        assert_eq!(mode(".ssh/authorized_keys"), 0o600);
        assert_eq!(local(REMOVE, d.path(), &a), (true, "removed".into()));
        assert_eq!(local(REMOVE, d.path(), &a), (true, "absent".into()));
        assert_eq!(local(REMOVE, d.path(), &b), (true, "removed".into()));
        assert_eq!(std::fs::read_to_string(&f).unwrap(), "# note\n");
        // No temp files left behind.
        assert_eq!(std::fs::read_dir(d.path().join(".ssh")).unwrap().count(), 1);
    }
}
