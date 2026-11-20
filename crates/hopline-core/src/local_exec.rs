//! Runs one fixed program on this computer for an extension's local runner (Unix only). The caller
//! passes argv words from its own table: there is no shell, so no word is ever parsed. Stdin is
//! closed, `LC_ALL=C` keeps tool output in the format the parsers read, the loader variables are
//! removed, stdout and stderr are read together up to a cap, and a time limit applies. The result
//! is `exec_run`'s `ExecOutput`, with the same contract: a cut output has `exit: None` and
//! `truncated`; passing the limit is `Timeout`. The program runs in its own process group, which
//! is killed whenever the run ends or its future is dropped, so nothing it started outlives it.
//! Other variables (`DOCKER_HOST`, `DOCKER_CONTEXT`, …) are inherited on purpose: the cards then
//! see what the user's own `docker` sees.
use std::os::unix::process::ExitStatusExt;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::Duration;

use nix::sys::signal::{killpg, Signal};
use nix::unistd::Pid;
use tokio::io::AsyncReadExt;
use tokio::process::Command;

use crate::error::{CoreError, Result};
use crate::ssh::ExecOutput;

/// Searched before `PATH`, so a writable `PATH` entry cannot shadow a system program. The last
/// three also cover a desktop launch whose short `PATH` misses them (Homebrew, snap).
const TRUSTED_DIRS: &[&str] = &[
    "/usr/bin",
    "/bin",
    "/usr/sbin",
    "/sbin",
    "/usr/local/bin",
    "/opt/homebrew/bin",
    "/snap/bin",
];

/// Where a bare program name is looked for: `TRUSTED_DIRS`, then absolute `PATH` entries.
fn search_dirs() -> Vec<PathBuf> {
    let path = std::env::var_os("PATH").unwrap_or_default();
    TRUSTED_DIRS
        .iter()
        .map(PathBuf::from)
        .chain(std::env::split_paths(&path).filter(|d| d.is_absolute()))
        .collect()
}

async fn find(prog: &str) -> Option<PathBuf> {
    for d in search_dirs() {
        let p = d.join(prog);
        if tokio::fs::metadata(&p).await.is_ok_and(|m| m.is_file()) {
            return Some(p);
        }
    }
    None
}

/// What a shell gives for a program it cannot start: `code` and, where stderr is kept, its line.
fn refused(prog: &str, keep_stderr: bool, code: u32, why: &str) -> ExecOutput {
    ExecOutput {
        output: if keep_stderr {
            format!("{prog}: {why}\n").into_bytes()
        } else {
            Vec::new()
        },
        exit: Some(code),
        signal: None,
        truncated: false,
    }
}

/// Kills the program's process group when dropped: at the end of a run, on cap or timeout, or when
/// the caller drops the future mid-run.
struct Group(Option<i32>);

impl Drop for Group {
    // After wait() on the normal path: killing before it would SIGKILL a program that closed its pipes but has not
    // exited (losing its exit status); a reaped leader's pgid is free only once no group member is left.
    fn drop(&mut self) {
        if let Some(p) = self.0 {
            let _ = killpg(Pid::from_raw(p), Signal::SIGKILL);
        }
    }
}

/// The command for `path`, shown as `prog` (arg0 is the bare name, so the program shows as
/// `top -b …`: the Host Stats parser drops its own probe by that).
fn command(path: &Path, prog: &str, args: &[String]) -> Command {
    let mut cmd = Command::new(path);
    cmd.arg0(prog)
        .args(args)
        .env("LC_ALL", "C")
        .env_remove("LD_PRELOAD")
        .env_remove("LD_LIBRARY_PATH")
        .env_remove("DYLD_INSERT_LIBRARIES")
        .env_remove("DYLD_LIBRARY_PATH")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true)
        .process_group(0);
    cmd
}

/// Runs `argv` (`argv[0]` a bare program name, never a path) and returns its output: stdout and,
/// with `keep_stderr`, stderr, in arrival order, at most `max` bytes.
pub async fn run(
    argv: &[String],
    keep_stderr: bool,
    max: usize,
    limit: Duration,
) -> Result<ExecOutput> {
    let (prog, args) = argv
        .split_first()
        .ok_or_else(|| CoreError::InvalidInput("empty command".into()))?;
    if prog.is_empty() || prog.contains('/') {
        return Err(CoreError::InvalidInput(
            "a local command is a bare program name".into(),
        ));
    }
    let Some(path) = find(prog).await else {
        return Ok(refused(prog, keep_stderr, 127, "command not found"));
    };
    run_at(&path, prog, args, keep_stderr, max, limit).await
}

async fn run_at(
    path: &Path,
    prog: &str,
    args: &[String],
    keep_stderr: bool,
    max: usize,
    limit: Duration,
) -> Result<ExecOutput> {
    let mut child = match command(path, prog, args).spawn() {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            return Ok(refused(prog, keep_stderr, 127, "command not found"))
        }
        // EACCES and the like: there but not runnable by this user, as a shell reports it.
        Err(_) => return Ok(refused(prog, keep_stderr, 126, "permission denied")),
        Ok(c) => c,
    };
    let _group = Group(child.id().and_then(|p| i32::try_from(p).ok()));
    let (Some(mut out), Some(mut err)) = (child.stdout.take(), child.stderr.take()) else {
        return Err(CoreError::Internal("local command pipes missing".into()));
    };
    let read = async {
        let mut buf = Vec::new();
        let (mut a, mut b) = ([0u8; 8192], [0u8; 8192]);
        let (mut out_open, mut err_open) = (true, true);
        while (out_open || err_open) && buf.len() <= max {
            tokio::select! {
                r = out.read(&mut a), if out_open => match r? {
                    0 => out_open = false,
                    n => buf.extend_from_slice(&a[..n]),
                },
                r = err.read(&mut b), if err_open => match r? {
                    0 => err_open = false,
                    n if keep_stderr => buf.extend_from_slice(&b[..n]),
                    _ => {}
                },
            }
        }
        if buf.len() > max {
            buf.truncate(max);
            return Ok::<_, CoreError>(ExecOutput {
                output: buf,
                exit: None,
                signal: None,
                truncated: true,
            });
        }
        let status = child.wait().await?;
        Ok(ExecOutput {
            output: buf,
            exit: status.code().and_then(|c| u32::try_from(c).ok()),
            signal: status
                .signal()
                .and_then(|s| Signal::try_from(s).ok())
                .map(|s| s.as_str().trim_start_matches("SIG").to_owned()),
            truncated: false,
        })
    };
    tokio::time::timeout(limit, read)
        .await
        .unwrap_or(Err(CoreError::Timeout))
}

#[cfg(test)]
mod tests {
    use super::*;

    const T: Duration = Duration::from_secs(10);

    fn argv(w: &[&str]) -> Vec<String> {
        w.iter().map(|s| (*s).to_owned()).collect()
    }

    async fn out(w: &[&str], keep: bool) -> ExecOutput {
        run(&argv(w), keep, 1 << 20, T).await.unwrap()
    }

    #[tokio::test]
    async fn stdout_and_kept_stderr_with_exit() {
        let o = out(&["sh", "-c", "printf out; printf err >&2; exit 3"], true).await;
        let s = String::from_utf8(o.output).unwrap();
        assert!(s.contains("out") && s.contains("err"), "{s}");
        assert_eq!((o.exit, o.truncated), (Some(3), false));
        let o = out(&["sh", "-c", "printf out; printf err >&2"], false).await;
        assert_eq!((o.output.as_slice(), o.exit), (&b"out"[..], Some(0)));
    }

    #[tokio::test]
    async fn words_are_never_shell_parsed() {
        let w = "$(id); `id` | x '{0}'";
        let o = out(&["printf", "%s", w], false).await;
        assert_eq!(o.output, w.as_bytes());
    }

    #[tokio::test]
    async fn missing_program_is_exit_127() {
        let o = out(&["hopline-no-such-program"], true).await;
        assert_eq!(o.exit, Some(127));
        assert_eq!(o.output, b"hopline-no-such-program: command not found\n");
        assert!(out(&["hopline-no-such-program"], false)
            .await
            .output
            .is_empty());
    }

    #[tokio::test]
    async fn paths_and_empty_argv_are_refused() {
        for bad in [argv(&["/bin/sh"]), argv(&["./x"]), argv(&[""]), vec![]] {
            assert!(matches!(
                run(&bad, true, 10, T).await,
                Err(CoreError::InvalidInput(_))
            ));
        }
    }

    #[tokio::test]
    async fn output_past_the_cap_is_cut() {
        let o = run(
            &argv(&["head", "-c", "200000", "/dev/zero"]),
            false,
            1000,
            T,
        )
        .await
        .unwrap();
        assert_eq!((o.output.len(), o.exit, o.truncated), (1000, None, true));
    }

    #[tokio::test]
    async fn passing_the_limit_is_a_timeout() {
        let at = std::time::Instant::now();
        let r = run(
            &argv(&["sleep", "20"]),
            false,
            10,
            Duration::from_millis(300),
        )
        .await;
        assert!(matches!(r, Err(CoreError::Timeout)));
        assert!(at.elapsed() < Duration::from_secs(5));
    }

    /// Fixed system directories come before `PATH`, so a writable `PATH` entry cannot shadow them.
    #[test]
    fn trusted_dirs_first() {
        let d = search_dirs();
        assert_eq!(
            &d[..4],
            ["/usr/bin", "/bin", "/usr/sbin", "/sbin"].map(PathBuf::from)
        );
        let path_at = TRUSTED_DIRS.len();
        assert!(d[..path_at]
            .iter()
            .all(|p| TRUSTED_DIRS.contains(&p.to_str().unwrap())));
    }

    #[test]
    fn loader_variables_are_removed() {
        let cmd = command(Path::new("/bin/true"), "true", &[]);
        let envs: Vec<_> = cmd.as_std().get_envs().collect();
        for k in ["LD_PRELOAD", "LD_LIBRARY_PATH"] {
            assert!(envs.contains(&(std::ffi::OsStr::new(k), None)), "{k}");
        }
        assert!(envs.contains(&(
            std::ffi::OsStr::new("LC_ALL"),
            Some(std::ffi::OsStr::new("C"))
        )));
    }

    /// A program that is there but may not be run reads as "permission denied", not an error.
    #[tokio::test]
    async fn not_executable_is_permission_denied() {
        use std::os::unix::fs::PermissionsExt as _;
        let d = tempfile::tempdir().unwrap();
        let p = d.path().join("docker");
        std::fs::write(&p, "#!/bin/sh\n").unwrap();
        std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o644)).unwrap();
        let o = run_at(&p, "docker", &[], true, 100, T).await.unwrap();
        assert_eq!(o.exit, Some(126));
        assert_eq!(o.output, b"docker: permission denied\n");
    }

    /// Dropping the future mid-run (a cancelled poll) ends the whole group, a background grandchild too.
    #[cfg(target_os = "linux")]
    #[tokio::test]
    async fn dropping_the_run_kills_the_group() {
        let d = tempfile::tempdir().unwrap();
        let pidf = d.path().join("pid");
        let script = format!("sleep 30 & echo $! > '{}'; wait", pidf.display());
        let words = argv(&["sh", "-c", &script]);
        let fut = run(&words, false, 100, T);
        let _ = tokio::time::timeout(Duration::from_millis(500), fut).await;
        let pid: i32 = std::fs::read_to_string(&pidf)
            .unwrap()
            .trim()
            .parse()
            .unwrap();
        let mut gone = false;
        for _ in 0..100 {
            // Gone, or a zombie waiting for init to reap it.
            let st = std::fs::read_to_string(format!("/proc/{pid}/stat")).unwrap_or_default();
            if st.is_empty() || st.split(") ").nth(1).is_some_and(|r| r.starts_with('Z')) {
                gone = true;
                break;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        assert!(gone, "the grandchild outlived the dropped run");
    }

    #[tokio::test]
    async fn c_locale() {
        let o = out(&["sh", "-c", "printf %s \"$LC_ALL\""], false).await;
        assert_eq!(o.output, b"C");
    }

    #[cfg(target_os = "linux")]
    #[tokio::test]
    async fn bare_arg0() {
        // The process table shows the bare name, not the resolved path.
        let o = out(&["sh", "-c", "cat /proc/$$/cmdline | tr '\\0' ' '"], false).await;
        assert!(String::from_utf8(o.output).unwrap().starts_with("sh -c "));
    }
}
