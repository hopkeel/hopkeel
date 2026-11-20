//! Runs one fixed program on this computer for an extension's local runner (Unix only). The caller
//! passes argv words from its own table: there is no shell, so no word is ever parsed. Stdin is
//! closed, `LC_ALL=C` keeps tool output in the format the parsers read, stdout and stderr are read
//! together up to a cap, and a time limit applies. The result is `exec_run`'s `ExecOutput`, with
//! the same contract: a cut output has `exit: None` and `truncated`; passing the limit is `Timeout`.
use std::os::unix::process::ExitStatusExt;
use std::path::PathBuf;
use std::process::Stdio;
use std::time::Duration;

use nix::sys::signal::{killpg, Signal};
use nix::unistd::Pid;
use tokio::io::AsyncReadExt;
use tokio::process::Command;

use crate::error::{CoreError, Result};
use crate::ssh::ExecOutput;

/// Tried after `PATH`: an app started from a desktop launcher often has a short `PATH` that misses
/// these (`/usr/local/bin`, Homebrew, snap).
const EXTRA_DIRS: &[&str] = &[
    "/usr/local/bin",
    "/opt/homebrew/bin",
    "/snap/bin",
    "/usr/bin",
    "/bin",
    "/usr/sbin",
    "/sbin",
];

/// `prog` (a bare name) in `PATH`, then in `EXTRA_DIRS`; relative `PATH` entries are skipped.
async fn find(prog: &str) -> Option<PathBuf> {
    let path = std::env::var_os("PATH").unwrap_or_default();
    let dirs = std::env::split_paths(&path).chain(EXTRA_DIRS.iter().map(PathBuf::from));
    for d in dirs.filter(|d| d.is_absolute()) {
        let p = d.join(prog);
        if tokio::fs::metadata(&p).await.is_ok_and(|m| m.is_file()) {
            return Some(p);
        }
    }
    None
}

/// What a shell gives for a program it cannot find: exit 127 and, where stderr is kept, its line.
fn missing(prog: &str, keep_stderr: bool) -> ExecOutput {
    ExecOutput {
        output: if keep_stderr {
            format!("{prog}: command not found\n").into_bytes()
        } else {
            Vec::new()
        },
        exit: Some(127),
        signal: None,
        truncated: false,
    }
}

/// Ends the program's process group: TERM, which `sudo` passes on to the program it runs; the
/// direct child then gets KILL when it is dropped (`kill_on_drop`).
fn stop(pid: Option<u32>) {
    if let Some(p) = pid.and_then(|p| i32::try_from(p).ok()) {
        let _ = killpg(Pid::from_raw(p), Signal::SIGTERM);
    }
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
        return Ok(missing(prog, keep_stderr));
    };
    let mut cmd = Command::new(path);
    // arg0 is the bare name, so the program shows as `top -b …` (the Host Stats parser drops its own probe by that).
    cmd.arg0(prog)
        .args(args)
        .env("LC_ALL", "C")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true)
        .process_group(0);
    let mut child = match cmd.spawn() {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            return Ok(missing(prog, keep_stderr))
        }
        r => r?,
    };
    let pid = child.id();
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
    match tokio::time::timeout(limit, read).await {
        Ok(Ok(o)) if !o.truncated => Ok(o),
        Ok(r) => {
            stop(pid);
            r
        }
        Err(_) => {
            stop(pid);
            Err(CoreError::Timeout)
        }
    }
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
