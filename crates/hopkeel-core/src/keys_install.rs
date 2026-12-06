//! Installing and removing a public key in a remote `~/.ssh/authorized_keys`.
//!
//! The line is parsed with `ssh_key` and written back in canonical form (`<type> <base64>
//! [comment]`, the comment kept only when it matches `[A-Za-z0-9@._-]{1,64}`), so what reaches
//! the remote shell is fixed text plus a quoted word that cannot hold a quote, newline or option.
//! Each operation runs a fixed POSIX `sh` script (`sh -c <script> hopkeel <line>`) on an exec
//! channel; the line is the script's `$1` and nothing else is interpolated.
//!
//! Matching: install appends only when the exact canonical line is absent. Remove drops every line
//! that authorises the same key (`<type> <base64>`, with or without options or a comment, fields
//! split on any whitespace, a trailing CR ignored), since a line installed by another tool usually
//! carries a different comment, and fails if one is still there afterwards.
//!
//! Symlinks: remove refuses a symlinked `~/.ssh` or `authorized_keys` (its temp-file-and-move
//! would replace the link); install appends through the link, like `>>` always does.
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
/// (same filesystem), moves it over the original, then reads it back: a line for the key still
/// there is an error (exit 4), never `removed`. A line is that key's when its whitespace-separated
/// fields (tabs too, a trailing CR dropped) hold `<type> <base64>` side by side; `#` lines are
/// comments. A symlinked `~/.ssh` or `authorized_keys` is refused (exit 3): the move would replace
/// the link. Prints `removed` or `absent`.
const REMOVE: &str = r#"set -eu
umask 077
cd
f=.ssh/authorized_keys
if [ -L .ssh ] || [ -L "$f" ]; then echo "authorized_keys is a symlink; not changed"; exit 3; fi
[ -f "$f" ] || { echo absent; exit 0; }
set -f
set -- $1
t=$1
b=$2
cr=$(printf '\r')
has() {
  set -- ${1%"$cr"}
  case "${1-}" in \#*) return 1 ;; esac
  while [ $# -ge 2 ]; do
    if [ "$1" = "$t" ] && [ "$2" = "$b" ]; then return 0; fi
    shift
  done
  return 1
}
tmp=$(mktemp .ssh/authorized_keys.XXXXXX)
trap 'rm -f "$tmp"' EXIT
n=0
while IFS= read -r l || [ -n "$l" ]; do
  if has "$l"; then n=$((n + 1)); else printf '%s\n' "$l"; fi
done < "$f" > "$tmp"
if [ "$n" -eq 0 ]; then echo absent; exit 0; fi
mv -f "$tmp" "$f"
while IFS= read -r l || [ -n "$l" ]; do
  if has "$l"; then echo "still present"; exit 4; fi
done < "$f"
echo removed
"#;

/// Prints `~/.ssh/authorized_keys` (nothing when there is none).
const READ: &str = r#"set -eu
cd
f=.ssh/authorized_keys
[ -e "$f" ] || exit 0
cat "$f"
"#;

/// The most of `authorized_keys` read when checking for restrictions.
const FILE_MAX: usize = 1024 * 1024;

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
    format!("sh -c {} hopkeel {}", quote(script), quote(line))
}

/// Runs `script` and returns what it printed; a non-zero exit or cut output is an error carrying
/// that output.
async fn run(conn: &Connection, script: &'static str, line: &str, max: usize) -> Result<String> {
    let o = conn.exec_run(&command(script, line), max, TIMEOUT).await?;
    let text = String::from_utf8_lossy(&o.output).into_owned();
    if o.exit != Some(0) || o.truncated {
        let why = match (o.exit, o.signal) {
            (Some(c), _) => format!("exit {c}"),
            (None, Some(s)) => format!("signal {s}"),
            (None, None) if o.truncated => "output too long".into(),
            (None, None) => "no exit status".into(),
        };
        return Err(CoreError::Ssh(format!(
            "authorized_keys update failed ({why}): {}",
            text.trim()
        )));
    }
    Ok(text)
}

/// `run` for the scripts that answer with one word.
async fn answer(conn: &Connection, script: &'static str, line: &str) -> Result<String> {
    Ok(run(conn, script, line, OUTPUT_MAX).await?.trim().to_owned())
}

/// The options (`from=…`, `restrict`, `command=…`, …) on the first `authorized_keys` line that
/// authorises `pub_line`'s key with any, as written; `None` when every line for it is plain.
pub async fn restrictions(conn: &Connection, pub_line: &str) -> Result<Option<String>> {
    let line = canonical(pub_line)?;
    Ok(restrictions_in(
        &run(conn, READ, &line, FILE_MAX).await?,
        &line,
    ))
}

/// `restrictions` on a file's text; `line` is canonical. Matching as in `REMOVE`.
fn restrictions_in(file: &str, line: &str) -> Option<String> {
    let mut key = line.split(' ');
    let (t, b) = (key.next()?, key.next()?);
    file.lines().find_map(|l| {
        let f: Vec<&str> = l.trim_end_matches('\r').split_whitespace().collect();
        if f.first().is_some_and(|x| x.starts_with('#')) {
            return None;
        }
        let i = f.windows(2).position(|w| w[0] == t && w[1] == b)?;
        (i > 0).then(|| f[..i].join(" "))
    })
}

/// Appends `pub_line` to the remote `~/.ssh/authorized_keys` unless that exact line is there.
pub async fn install(conn: &Connection, pub_line: &str) -> Result<InstallOutcome> {
    let line = canonical(pub_line)?;
    match answer(conn, INSTALL, &line).await?.as_str() {
        "added" => Ok(InstallOutcome::Added),
        "present" => Ok(InstallOutcome::AlreadyPresent),
        other => Err(CoreError::Ssh(format!("unexpected answer: {other}"))),
    }
}

/// Removes every line authorising `pub_line`'s key. `false`: no such line (nothing written).
pub async fn remove(conn: &Connection, pub_line: &str) -> Result<bool> {
    let line = canonical(pub_line)?;
    match answer(conn, REMOVE, &line).await?.as_str() {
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

    #[cfg(unix)]
    /// Runs the exec command line with a local `sh` against a temp HOME: the same text a remote
    /// login shell gets, quoting included. `bin` goes first on PATH (stand-in tools).
    fn run_local(
        script: &'static str,
        home: &std::path::Path,
        line: &str,
        bin: Option<&std::path::Path>,
    ) -> (i32, String) {
        let path = std::env::var("PATH").unwrap_or_default();
        let path = match bin {
            Some(b) => format!("{}:{path}", b.display()),
            None => path,
        };
        let o = std::process::Command::new("sh")
            .args(["-c", &command(script, line)])
            .env("HOME", home)
            .env("PATH", path)
            .current_dir(home)
            .output()
            .unwrap();
        (
            o.status.code().unwrap_or(-1),
            String::from_utf8_lossy(&o.stdout).trim().to_owned(),
        )
    }

    #[cfg(unix)]
    fn local(script: &'static str, home: &std::path::Path, line: &str) -> (bool, String) {
        let (code, out) = run_local(script, home, line, None);
        (code == 0, out)
    }

    #[cfg(unix)]
    /// `home/.ssh/authorized_keys` holding `text`; returns its path.
    fn keys_file(home: &std::path::Path, text: &str) -> std::path::PathBuf {
        std::fs::create_dir_all(home.join(".ssh")).unwrap();
        let f = home.join(".ssh/authorized_keys");
        std::fs::write(&f, text).unwrap();
        f
    }

    fn key_fields(line: &str) -> (&str, &str) {
        let mut f = line.split(' ');
        (f.next().unwrap(), f.next().unwrap())
    }

    #[cfg(unix)]
    #[test]
    fn remove_matches_tab_and_crlf_lines() {
        let d = tempfile::tempdir().unwrap();
        let (a, other) = (canonical(&key("a")).unwrap(), canonical(&key("o")).unwrap());
        let (t, b) = key_fields(&a);
        let text = format!(
            "{t}\t{b}\tc\r\n{other}\r\nrestrict  {t} {b}\r\n# {t} {b} kept: a comment\n{t}\t{b}"
        );
        let f = keys_file(d.path(), &text);
        assert_eq!(local(REMOVE, d.path(), &a), (true, "removed".into()));
        assert_eq!(
            std::fs::read_to_string(&f).unwrap(),
            format!("{other}\r\n# {t} {b} kept: a comment\n")
        );
    }

    #[cfg(unix)]
    #[test]
    fn remove_refuses_symlinks() {
        let d = tempfile::tempdir().unwrap();
        let a = canonical(&key("a")).unwrap();
        let real = d.path().join("real_keys");
        std::fs::write(&real, format!("{a}\n")).unwrap();
        std::fs::create_dir_all(d.path().join(".ssh")).unwrap();
        std::os::unix::fs::symlink(&real, d.path().join(".ssh/authorized_keys")).unwrap();
        let refused = (3, "authorized_keys is a symlink; not changed".to_owned());
        assert_eq!(run_local(REMOVE, d.path(), &a, None), refused);
        assert!(
            std::fs::symlink_metadata(d.path().join(".ssh/authorized_keys"))
                .unwrap()
                .file_type()
                .is_symlink()
        );
        assert_eq!(std::fs::read_to_string(&real).unwrap(), format!("{a}\n"));
        // `~/.ssh` itself a link.
        let e = tempfile::tempdir().unwrap();
        let dir = e.path().join("elsewhere");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("authorized_keys"), format!("{a}\n")).unwrap();
        std::os::unix::fs::symlink(&dir, e.path().join(".ssh")).unwrap();
        assert_eq!(run_local(REMOVE, e.path(), &a, None), refused);
        assert_eq!(
            std::fs::read_to_string(dir.join("authorized_keys")).unwrap(),
            format!("{a}\n")
        );
    }

    /// The rewrite did not take (here a `mv` that does nothing): never reported as removed.
    #[cfg(unix)]
    #[test]
    fn remove_reports_a_line_still_present() {
        use std::os::unix::fs::PermissionsExt;
        let d = tempfile::tempdir().unwrap();
        let a = canonical(&key("a")).unwrap();
        keys_file(d.path(), &format!("{a}\n"));
        let bin = d.path().join("bin");
        std::fs::create_dir_all(&bin).unwrap();
        std::fs::write(bin.join("mv"), "#!/bin/sh\nexit 0\n").unwrap();
        std::fs::set_permissions(bin.join("mv"), std::fs::Permissions::from_mode(0o755)).unwrap();
        assert_eq!(
            run_local(REMOVE, d.path(), &a, Some(&bin)),
            (4, "still present".to_owned())
        );
    }

    #[test]
    fn restrictions_found_on_any_line_for_the_key() {
        let (a, other) = (canonical(&key("a")).unwrap(), canonical(&key("o")).unwrap());
        let (t, b) = key_fields(&a);
        assert_eq!(restrictions_in(&format!("{a}\n{other}\n"), &a), None);
        assert_eq!(restrictions_in("", &a), None);
        assert_eq!(
            restrictions_in(&format!("{a}\nfrom=\"10.0.0.0/8\" {t} {b}\n"), &a).as_deref(),
            Some("from=\"10.0.0.0/8\"")
        );
        assert_eq!(
            restrictions_in(&format!("restrict,command=\"x\"\t{t}\t{b} c\r\n"), &a).as_deref(),
            Some("restrict,command=\"x\"")
        );
        // Another key's options and comment lines do not count.
        assert_eq!(
            restrictions_in(&format!("no-pty {other}\n# no-pty {t} {b}\n{a}\n"), &a),
            None
        );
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
