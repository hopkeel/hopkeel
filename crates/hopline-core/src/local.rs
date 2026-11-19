//! The local terminal: the user's own shell on a local pseudo-terminal, a second transport beside
//! SSH. It yields the same `ShellEvent` stream as an SSH shell, so the app pumps both alike.
//!
//! Flow control: the reader thread blocks on a bounded queue, so a consumer that stops reading
//! stops the reader, the pty's kernel buffer fills and the child blocks on write. Unread output
//! is therefore never more than `QUEUE` chunks of `READ_CHUNK` bytes (4 MiB), far under the
//! 64 MiB the SSH queue allows, and nothing is ever dropped or closed for overflow.
use std::collections::HashMap;
use std::io::{Read, Write};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering::SeqCst};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Duration;

use bytes::Bytes;
#[cfg(unix)]
use nix::{sys::signal::Signal, unistd::Pid};
use portable_pty::{native_pty_system, Child, CommandBuilder, MasterPty, PtySize};
use tokio::sync::mpsc;

use crate::error::{CoreError, Result};
#[cfg(target_os = "linux")]
use crate::ssh::os_detect::clean;
use crate::ssh::os_detect::{parse_probe, OsInfo};
use crate::ssh::ShellEvent;

/// What to start. The app validates every field before it gets here.
#[derive(Debug, Clone)]
pub struct LocalSpec {
    pub program: PathBuf,
    pub args: Vec<String>,
    pub cwd: PathBuf,
    pub cols: u16,
    pub rows: u16,
}

const READ_CHUNK: usize = 64 * 1024;
const QUEUE: usize = 64;
/// How long a hung-up shell gets before its session is killed.
#[cfg(unix)]
const GRACE: Duration = Duration::from_secs(1);
/// How long output still in flight may delay `Exit` after the shell exits.
const DRAIN: Duration = Duration::from_millis(500);

type Master = Arc<Mutex<Option<Box<dyn MasterPty + Send>>>>;

/// Wakes the foreground poller: output arrived or input was written. `None` where there is no
/// poller (every OS but Linux).
type Poke = Option<std::sync::mpsc::SyncSender<()>>;

/// Never blocks: one pending wake is as good as many.
fn poke(p: &Poke) {
    if let Some(p) = p {
        let _ = p.try_send(());
    }
}

/// The foreground poller looks at most this often.
#[cfg(target_os = "linux")]
const FG_EVERY: Duration = Duration::from_millis(500);
/// A foreground program's name is at most this many chars.
#[cfg(target_os = "linux")]
const FG_MAX: usize = 32;

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

fn pty_err(e: impl std::fmt::Display) -> CoreError {
    CoreError::Internal(format!("local terminal: {e}"))
}

/// Shells `terminate` has hung up and not yet killed. They are in no session list any more, so
/// app quit finds them here instead of leaving them to a thread that dies with the app.
#[cfg(unix)]
static ENDING: Mutex<Vec<u32>> = Mutex::new(Vec::new());

/// App quit: kills every shell still in its grace period, now.
pub fn kill_ending() {
    #[cfg(unix)]
    {
        let pids = std::mem::take(&mut *lock(&ENDING));
        for pid in pids {
            signal_session(pid, Signal::SIGKILL);
        }
    }
}

/// Hopline's own variables never reach the user's shell.
pub fn is_internal_var(key: &str) -> bool {
    key.starts_with("HOPLINE_")
}

/// Set for Hopline itself by the AppImage runtime, its GTK hook and `AppRun`; never the user's.
const APPIMAGE_VARS: &[&str] = &[
    "APPDIR",
    "APPIMAGE",
    "ARGV0",
    "OWD",
    "GTK_DATA_PREFIX",
    "GTK_THEME",
    "GTK_EXE_PREFIX",
    "GTK_PATH",
    "GTK_IM_MODULE_FILE",
    "GSETTINGS_SCHEMA_DIR",
    "GI_TYPELIB_PATH",
    "GIO_MODULE_DIR",
    "GDK_PIXBUF_MODULE_FILE",
    "PYTHONDONTWRITEBYTECODE",
];

/// Path lists `AppRun` prefixes with `$APPDIR` entries in front of the user's own.
const APPIMAGE_PATH_LISTS: &[&str] = &[
    "XDG_DATA_DIRS",
    "PATH",
    "LD_LIBRARY_PATH",
    "PYTHONPATH",
    "PYTHONHOME",
    "PERL5LIB",
    "PERLLIB",
    "QT_PLUGIN_PATH",
    "GST_PLUGIN_SYSTEM_PATH",
    "GST_PLUGIN_SYSTEM_PATH_1_0",
];

/// Launched from an AppImage: the edits that keep the bundle's environment out of the user's
/// shell (its libraries, GTK theme and data dirs would otherwise leak into every program run
/// there). `None` removes the variable. Empty outside an AppImage.
pub fn appimage_env_fixes(env: &HashMap<String, String>) -> Vec<(String, Option<String>)> {
    let set = |k: &str| env.get(k).is_some_and(|v| !v.is_empty());
    if !set("APPIMAGE") && !set("APPDIR") {
        return vec![];
    }
    let appdir = env
        .get("APPDIR")
        .map(|d| d.trim_end_matches('/'))
        .filter(|d| !d.is_empty());
    let bundled = |p: &str| appdir.is_some_and(|d| p == d || p.starts_with(&format!("{d}/")));
    let mut out: Vec<_> = APPIMAGE_VARS
        .iter()
        .filter(|k| env.contains_key(**k))
        .map(|k| ((*k).to_owned(), None))
        .collect();
    for k in APPIMAGE_PATH_LISTS {
        let Some(v) = env.get(*k) else { continue };
        // Empty entries go too: `AppRun` leaves a trailing `:` when the variable was unset.
        let kept: Vec<&str> = v
            .split(':')
            .filter(|p| !p.is_empty() && !bundled(p))
            .collect();
        let kept = kept.join(":");
        if kept.is_empty() {
            out.push(((*k).to_owned(), None));
        } else if kept != *v {
            out.push(((*k).to_owned(), Some(kept)));
        }
    }
    out
}

/// A running local shell. Dropping it ends the shell like `terminate`.
pub struct LocalShell {
    pub events: mpsc::Receiver<ShellEvent>,
    master: Master,
    writer: Arc<Mutex<Box<dyn Write + Send>>>,
    poke: Poke,
    pid: Option<u32>,
    /// Set by the wait thread once the shell has exited and been reaped.
    exited: Arc<AtomicBool>,
    ending: AtomicBool,
    #[cfg(windows)]
    killer: Mutex<Box<dyn portable_pty::ChildKiller + Send + Sync>>,
}

impl LocalShell {
    /// Opens the pty and starts the shell. Blocking (fork and exec): run it off the async runtime.
    pub fn spawn(spec: LocalSpec) -> Result<Self> {
        let pair = native_pty_system()
            .openpty(PtySize {
                rows: spec.rows.max(1),
                cols: spec.cols.max(1),
                pixel_width: 0,
                pixel_height: 0,
            })
            .map_err(pty_err)?;
        // Both ends before the child exists, so no failure below can leave it running unowned.
        let reader = pair.master.try_clone_reader().map_err(pty_err)?;
        let writer = pair.master.take_writer().map_err(pty_err)?;
        let mut cmd = CommandBuilder::new(&spec.program);
        cmd.args(&spec.args);
        cmd.cwd(&spec.cwd);
        for (k, _) in std::env::vars_os() {
            if k.to_str().is_some_and(is_internal_var) {
                cmd.env_remove(k);
            }
        }
        // `vars()` would panic on a non-UTF-8 entry; none of the ones scrubbed is.
        let utf8 = std::env::vars_os()
            .filter_map(|(k, v)| Some((k.into_string().ok()?, v.into_string().ok()?)))
            .collect();
        for (k, v) in appimage_env_fixes(&utf8) {
            match v {
                Some(v) => cmd.env(k, v),
                None => cmd.env_remove(k),
            }
        }
        cmd.env("TERM", "xterm-256color");
        cmd.env("COLORTERM", "truecolor");
        let child = pair.slave.spawn_command(cmd).map_err(pty_err)?;
        // The child has its own slave; ours would keep the pty open after the child is gone.
        drop(pair.slave);
        let (tx, events) = mpsc::channel(QUEUE);
        #[cfg(target_os = "linux")]
        let (poke_tx, wake) = std::sync::mpsc::sync_channel(1);
        #[cfg(target_os = "linux")]
        let poke_tx: Poke = Some(poke_tx);
        #[cfg(not(target_os = "linux"))]
        let poke_tx: Poke = None;
        let shell = Self {
            events,
            poke: poke_tx.clone(),
            pid: child.process_id(),
            #[cfg(windows)]
            killer: Mutex::new(child.clone_killer()),
            master: Arc::new(Mutex::new(Some(pair.master))),
            writer: Arc::new(Mutex::new(writer)),
            exited: Arc::default(),
            ending: AtomicBool::new(false),
        };
        // From here an early return drops `shell`, which ends the child.
        let (done_tx, done_rx) = std::sync::mpsc::channel::<()>();
        let reader_state = Reader {
            sending: Arc::default(),
            _done: done_tx,
        };
        let sending = reader_state.sending.clone();
        let read_tx = tx.clone();
        std::thread::Builder::new()
            .name("hopline-pty-read".into())
            .spawn(move || read_loop(reader, read_tx, reader_state, poke_tx))?;
        #[cfg(target_os = "linux")]
        if let Some(pid) = shell.pid {
            let (master, fg_tx) = (shell.master.clone(), tx.clone());
            std::thread::Builder::new()
                .name("hopline-pty-fg".into())
                .spawn(move || fg_loop(wake, || foreground(&master, pid), fg_tx, FG_EVERY))?;
        }
        let end = End {
            master: shell.master.clone(),
            exited: shell.exited.clone(),
            done: done_rx,
            sending,
        };
        std::thread::Builder::new()
            .name("hopline-pty-wait".into())
            .spawn(move || wait_loop(child, end, tx))?;
        Ok(shell)
    }

    pub fn pid(&self) -> Option<u32> {
        self.pid
    }

    /// Writes run on the blocking pool: a shell that stops reading input blocks the write.
    pub async fn write(&self, data: &[u8]) -> Result<()> {
        poke(&self.poke);
        let (w, data) = (self.writer.clone(), data.to_vec());
        tokio::task::spawn_blocking(move || {
            let mut w = lock(&w);
            w.write_all(&data)?;
            w.flush()
        })
        .await
        .map_err(pty_err)??;
        Ok(())
    }

    /// A no-op once the shell has exited.
    pub fn resize(&self, cols: u16, rows: u16) -> Result<()> {
        match lock(&self.master).as_ref() {
            Some(m) => m
                .resize(PtySize {
                    rows: rows.max(1),
                    cols: cols.max(1),
                    pixel_width: 0,
                    pixel_height: 0,
                })
                .map_err(pty_err),
            None => Ok(()),
        }
    }

    /// Ends the shell without waiting (close, lock): hang up its session (the shell and every job),
    /// then after `GRACE` kill whatever is left of it. Once only, and not once the shell has exited
    /// by itself: the jobs it left running are the user's (see `wait_loop`).
    pub fn terminate(&self) {
        if self.ending.swap(true, SeqCst) || self.exited.load(SeqCst) {
            return;
        }
        #[cfg(unix)]
        if let Some(pid) = self.pid {
            lock(&ENDING).push(pid);
            let done = move || lock(&ENDING).retain(|p| *p != pid);
            let spawned = std::thread::Builder::new()
                .name("hopline-pty-end".into())
                .spawn(move || {
                    signal_session(pid, Signal::SIGHUP);
                    std::thread::sleep(GRACE);
                    // The shell, or a job that ignores the hang-up.
                    signal_session(pid, Signal::SIGKILL);
                    done();
                });
            if spawned.is_err() {
                signal_session(pid, Signal::SIGKILL);
                done();
            }
        }
        #[cfg(windows)]
        self.kill();
    }

    /// Hangs up the session now (Unix; nothing on Windows). For app quit, before `kill`.
    pub fn hangup(&self) {
        #[cfg(unix)]
        if let (Some(pid), false) = (self.pid, self.exited.load(SeqCst)) {
            signal_session(pid, Signal::SIGHUP);
        }
    }

    /// Kills the session now (the process on Windows).
    pub fn kill(&self) {
        if self.exited.load(SeqCst) {
            return;
        }
        #[cfg(unix)]
        if let Some(pid) = self.pid {
            signal_session(pid, Signal::SIGKILL);
        }
        #[cfg(windows)]
        {
            // shortcut: TerminateProcess on the shell and ClosePseudoConsole (the wait thread) end its
            // console clients; a job object would also catch detached children, but needs unsafe Win32
            // calls. Add one when unsafe is allowed in a Win32 shim crate, or when a surviving process
            // is reported.
            let _ = lock(&self.killer).kill();
        }
    }
}

impl Drop for LocalShell {
    fn drop(&mut self) {
        self.terminate();
    }
}

/// The reader thread's side: dropping `_done` tells the wait thread the output has ended.
struct Reader {
    /// True while a chunk waits for room in the queue (the consumer is paused).
    sending: Arc<AtomicBool>,
    _done: std::sync::mpsc::Sender<()>,
}

fn read_loop(mut r: Box<dyn Read + Send>, tx: mpsc::Sender<ShellEvent>, st: Reader, wake: Poke) {
    let mut buf = vec![0u8; READ_CHUNK];
    loop {
        match r.read(&mut buf) {
            Ok(0) => return,
            Ok(n) => {
                let chunk = Bytes::copy_from_slice(buf.get(..n).unwrap_or_default());
                poke(&wake);
                // Blocks while the consumer is paused: that is the backpressure.
                st.sending.store(true, SeqCst);
                let sent = tx.blocking_send(ShellEvent::Data(chunk));
                st.sending.store(false, SeqCst);
                if sent.is_err() {
                    return;
                }
            }
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => {}
            // EIO on Linux once the last slave closes.
            Err(_) => return,
        }
    }
}

/// Sends the foreground program's name on change (`None`: the shell itself). Idle until woken by
/// output or input; then looks at once (at most every `every`) and keeps looking while activity
/// continues, plus one look after it stops, since a program may start silently after its echoed
/// command line. Never blocks on a paused consumer: a change that cannot be sent is retried a
/// poll interval later. Ends once every waker is gone or the stream is closed.
#[cfg(target_os = "linux")]
fn fg_loop(
    wake: std::sync::mpsc::Receiver<()>,
    mut probe: impl FnMut() -> Option<String>,
    tx: mpsc::Sender<ShellEvent>,
    every: Duration,
) {
    use std::sync::mpsc::TryRecvError;
    let mut last: Option<String> = None;
    let mut at: Option<std::time::Instant> = None;
    while wake.recv().is_ok() {
        // Looks still owed: this one, and one after the activity stops.
        let mut owed = 2;
        while owed > 0 {
            if let Some(t) = at {
                std::thread::sleep(every.saturating_sub(t.elapsed()));
            }
            match wake.try_recv() {
                Ok(()) => owed = 2,
                Err(TryRecvError::Empty) => {}
                Err(TryRecvError::Disconnected) => return,
            }
            owed -= 1;
            at = Some(std::time::Instant::now());
            let now = probe();
            if now != last {
                match tx.try_send(ShellEvent::Foreground(now.clone())) {
                    Ok(()) => last = now,
                    // Looks again, even if this was the last owed look.
                    // shortcut: while the consumer stays paused this keeps looking at 2 Hz (one tcgetpgrp
                    // and a /proc read each); park on the queue's free space instead if that ever shows up.
                    Err(mpsc::error::TrySendError::Full(_)) => owed = owed.max(1),
                    Err(mpsc::error::TrySendError::Closed(_)) => return,
                }
            }
        }
    }
}

/// The pty's foreground process group, by its leader's name; `None` when it is the shell itself,
/// or a forked copy of it (a subshell leading a job, which keeps the shell's name; a nested shell
/// of the same name is hidden too). A process that has already vanished, or
/// `process_group_leader()` returning `None`, also reads as the shell, so a brief
/// `Foreground(None)` flicker between two programs is possible.
#[cfg(target_os = "linux")]
fn foreground(master: &Master, shell: u32) -> Option<String> {
    let group = lock(master).as_ref()?.process_group_leader()?;
    let group = u32::try_from(group).ok().filter(|g| *g != shell)?;
    let comm = |pid: u32| std::fs::read_to_string(format!("/proc/{pid}/comm")).ok();
    let name = fg_name(&comm(group)?)?;
    (comm(shell).and_then(|c| fg_name(&c)).as_ref() != Some(&name)).then_some(name)
}

/// A process name is untrusted text (any program can rename itself): sanitised and capped.
#[cfg(target_os = "linux")]
fn fg_name(comm: &str) -> Option<String> {
    Some(clean(comm, FG_MAX)).filter(|n| !n.is_empty())
}

/// What the wait thread needs to end the stream.
struct End {
    master: Master,
    exited: Arc<AtomicBool>,
    done: std::sync::mpsc::Receiver<()>,
    sending: Arc<AtomicBool>,
}

/// Ends the stream once the shell exits: `Exit` then `Closed`, after the output still in flight.
fn wait_loop(mut child: Box<dyn Child + Send + Sync>, end: End, tx: mpsc::Sender<ShellEvent>) {
    let status = child.wait();
    // A shell that exits by itself leaves its jobs alone, as a terminal does (`nohup`, `disown`):
    // only close, lock and quit kill.
    end.exited.store(true, SeqCst);
    // ConPTY's output only ends once the pseudoconsole is closed.
    drop(lock(&end.master).take());
    // Output waiting on a paused consumer comes first. A job left running, or a process detached
    // with setsid, can keep the pty open with the reader idle in read: that does not hold back
    // the end (the reader thread then lasts until that process exits or writes).
    loop {
        match end.done.recv_timeout(DRAIN) {
            Err(std::sync::mpsc::RecvTimeoutError::Timeout) if end.sending.load(SeqCst) => {}
            _ => break,
        }
    }
    let code = match status {
        Ok(s) if s.signal().is_none() => Some(s.exit_code()),
        _ => None,
    };
    let _ = tx.blocking_send(ShellEvent::Exit(code));
    let _ = tx.blocking_send(ShellEvent::Closed(None));
}

/// Signals the shell's process group and every other group in its session: an interactive shell
/// gives each job its own group, and not every shell passes a hang-up on to them. The shell is a
/// session leader, so its pid is both its group and session id. The kernel does not reuse an id
/// while it still names a live group or session; once both are empty it may, so a signal sent
/// after the grace period could in principle reach a new owner of the id.
#[cfg(unix)]
fn signal_session(pid: u32, sig: Signal) {
    // 0 and 1 would mean our own group and every process.
    let Some(sid) = i32::try_from(pid).ok().filter(|p| *p > 1) else {
        return;
    };
    let sid = Pid::from_raw(sid);
    let _ = nix::sys::signal::killpg(sid, sig);
    #[cfg(target_os = "linux")]
    for g in session_groups(sid) {
        if g != sid {
            let _ = nix::sys::signal::killpg(g, sig);
        }
    }
    #[cfg(not(target_os = "linux"))]
    pkill_session(sid, sig);
}

/// The process groups with a member in session `sid`, from procfs.
#[cfg(target_os = "linux")]
fn session_groups(sid: Pid) -> Vec<Pid> {
    let Ok(dir) = std::fs::read_dir("/proc") else {
        return vec![];
    };
    let mut out: Vec<Pid> = vec![];
    for e in dir.flatten() {
        let Ok(stat) = std::fs::read_to_string(e.path().join("stat")) else {
            continue;
        };
        // `pid (comm) state ppid pgrp session …`; comm may itself hold spaces and parentheses.
        let Some((_, rest)) = stat.rsplit_once(')') else {
            continue;
        };
        let f: Vec<&str> = rest.split_whitespace().collect();
        if let [_, _, pgrp, session, ..] = f.as_slice() {
            if session.parse::<i32>().ok() == Some(sid.as_raw()) {
                if let Some(g) = pgrp.parse::<i32>().ok().filter(|g| *g > 1) {
                    let g = Pid::from_raw(g);
                    if !out.contains(&g) {
                        out.push(g);
                    }
                }
            }
        }
    }
    out
}

/// Without procfs there is no safe way to list a session's groups: best effort with pkill(1).
#[cfg(all(unix, not(target_os = "linux")))]
#[expect(
    clippy::print_stderr,
    reason = "core has no logger; a failed best-effort session kill is reported where it can be seen"
)]
fn pkill_session(sid: Pid, sig: Signal) {
    let name = sig.as_str().trim_start_matches("SIG");
    let status = std::process::Command::new("pkill")
        .args([format!("-{name}"), "-s".into(), sid.to_string()])
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .status();
    match status {
        // 1: nothing else in the session.
        Ok(s) if matches!(s.code(), Some(0 | 1)) => {}
        Ok(s) => eprintln!("hopline: pkill -s {sid} failed: {s}"),
        Err(e) => eprintln!("hopline: pkill -s {sid} failed: {e}"),
    }
}

/// This device's OS, for the built-in "This device" host. Blocking (Linux reads os-release).
pub fn detect_local_os() -> Option<OsInfo> {
    let arch = std::env::consts::ARCH;
    match std::env::consts::OS {
        "linux" => {
            let mut probe = std::fs::read("/etc/os-release")
                .or_else(|_| std::fs::read("/usr/lib/os-release"))
                .unwrap_or_default();
            let release = std::fs::read_to_string("/proc/sys/kernel/osrelease").unwrap_or_default();
            // The same shape as the remote probe: os-release, `---`, then `uname -srm`.
            probe.extend_from_slice(format!("\n---\nLinux {} {arch}\n", release.trim()).as_bytes());
            parse_probe(&probe)
        }
        // The kernel's first word picks the glyph, as `uname -s` does for a remote host.
        "macos" => Some(fixed("macos", "macOS", "Darwin", arch)),
        "windows" => Some(fixed("windows", "Windows", "Windows_NT", arch)),
        other => Some(fixed(other, other, other, arch)),
    }
}

fn fixed(id: &str, pretty: &str, kernel: &str, arch: &str) -> OsInfo {
    OsInfo {
        id: id.into(),
        id_like: vec![],
        pretty: pretty.into(),
        kernel: Some(kernel.into()),
        arch: Some(arch.into()),
    }
}

#[cfg(test)]
#[cfg(unix)]
mod tests {
    use super::*;

    fn sh(args: &[&str], cwd: PathBuf) -> LocalShell {
        LocalShell::spawn(LocalSpec {
            program: "/bin/sh".into(),
            args: args.iter().map(|a| (*a).to_owned()).collect(),
            cwd,
            cols: 80,
            rows: 24,
        })
        .unwrap()
    }

    /// Reads events until `stop` holds for the output so far or the stream ends; returns the
    /// output and the non-data events.
    async fn read_until(
        shell: &mut LocalShell,
        stop: impl Fn(&str) -> bool,
    ) -> (String, Vec<ShellEvent>) {
        let (mut out, mut evs) = (String::new(), vec![]);
        let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
        while !stop(&out) {
            match tokio::time::timeout_at(deadline, shell.events.recv()).await {
                Ok(Some(ShellEvent::Data(b))) => out.push_str(&String::from_utf8_lossy(&b)),
                // The app stops at Closed too: a process outside the shell's group may keep the
                // reader (and so the channel) open.
                Ok(Some(e)) => {
                    let last = matches!(e, ShellEvent::Closed(_));
                    evs.push(e);
                    if last {
                        break;
                    }
                }
                Ok(None) => break,
                Err(_) => panic!("timed out; output so far: {out:?}"),
            }
        }
        (out, evs)
    }

    fn home() -> PathBuf {
        std::env::temp_dir()
    }

    /// Whether `pid` still exists (zombies count until reaped).
    fn alive(pid: u32) -> bool {
        std::process::Command::new("kill")
            .args(["-0", &pid.to_string()])
            .stderr(std::process::Stdio::null())
            .status()
            .map(|s| s.success())
            .unwrap_or(false)
    }

    async fn gone(pid: u32) -> bool {
        for _ in 0..250 {
            if !alive(pid) {
                return true;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        false
    }

    #[tokio::test]
    async fn echo_round_trip_then_exit_code_then_closed() {
        let mut s = sh(&[], home());
        // Computed output: the tty's echo of the typed line alone would not contain it.
        s.write(b"echo $((6*7))\n").await.unwrap();
        let (out, _) = read_until(&mut s, |o| o.contains("42\r\n")).await;
        assert!(out.contains("42\r\n"), "{out:?}");
        s.write(b"exit 3\n").await.unwrap();
        let (_, evs) = read_until(&mut s, |_| false).await;
        assert_eq!(
            evs,
            vec![ShellEvent::Exit(Some(3)), ShellEvent::Closed(None)]
        );
        assert!(gone(s.pid().unwrap()).await);
    }

    #[tokio::test]
    async fn sets_term_colorterm_and_the_start_folder() {
        let dir = tempfile::tempdir().unwrap();
        let mut s = sh(
            &["-c", "echo \"[$TERM $COLORTERM]\"; pwd"],
            dir.path().into(),
        );
        let (out, evs) = read_until(&mut s, |_| false).await;
        assert!(out.contains("[xterm-256color truecolor]"), "{out:?}");
        let real = dir.path().canonicalize().unwrap();
        assert!(out.contains(real.to_str().unwrap()), "{out:?}");
        assert_eq!(
            evs,
            vec![ShellEvent::Exit(Some(0)), ShellEvent::Closed(None)]
        );
        assert!(is_internal_var("HOPLINE_IT") && !is_internal_var("HOME"));
    }

    /// Close leaves no orphan: the shell and a child in its group are both gone, even when they
    /// ignore the hang-up (the group kill after the grace period).
    #[tokio::test]
    async fn terminate_kills_the_process_group() {
        for script in [
            "sleep 300 & echo \"child=$!\"; wait",
            "trap '' HUP; sleep 300 & echo \"child=$!\"; wait",
        ] {
            let mut s = sh(&["-c", script], home());
            let (out, _) = read_until(&mut s, |o| o.contains('\n') && o.contains("child=")).await;
            let child: u32 = out
                .split("child=")
                .nth(1)
                .and_then(|r| r.split_whitespace().next())
                .and_then(|p| p.parse().ok())
                .unwrap_or_else(|| panic!("{out:?}"));
            let pid = s.pid().unwrap();
            assert!(alive(pid) && alive(child));
            s.terminate();
            let (_, evs) = read_until(&mut s, |_| false).await;
            assert_eq!(evs.last(), Some(&ShellEvent::Closed(None)), "{script}");
            assert!(gone(pid).await, "shell left running: {script}");
            assert!(gone(child).await, "child orphaned: {script}");
        }
    }

    /// An interactive shell puts each job in its own process group, and dash does not pass a
    /// hang-up on to its jobs: only the session-wide signal reaches this one.
    #[tokio::test]
    async fn terminate_ends_an_interactive_shells_background_job() {
        let mut s = sh(&["-i"], home());
        s.write(b"sleep 300 &\necho child=$!\n").await.unwrap();
        let num = |o: &str| {
            o.split("child=")
                .filter_map(|r| r.split(|c: char| !c.is_ascii_digit()).next())
                .find_map(|d| d.parse::<u32>().ok())
        };
        let (out, _) = read_until(&mut s, |o| num(o).is_some()).await;
        let child = num(&out).unwrap();
        let pid = s.pid().unwrap();
        assert!(alive(child));
        s.terminate();
        let (_, evs) = read_until(&mut s, |_| false).await;
        assert_eq!(evs.last(), Some(&ShellEvent::Closed(None)));
        assert!(gone(pid).await, "shell left running");
        assert!(gone(child).await, "background job orphaned");
    }

    /// A shell that exits by itself leaves its `nohup` jobs running, as a terminal does; only
    /// close, lock and quit kill.
    #[tokio::test]
    async fn natural_exit_leaves_nohup_jobs_running() {
        let mut s = sh(
            // The pause lets nohup set its hang-up handling before the shell exits.
            &[
                "-c",
                "nohup sleep 300 >/dev/null 2>&1 & echo \"child=$!\"; sleep 0.5",
            ],
            home(),
        );
        let (out, evs) = read_until(&mut s, |_| false).await;
        assert_eq!(evs.last(), Some(&ShellEvent::Closed(None)), "{out:?}");
        let child: u32 = out
            .split("child=")
            .nth(1)
            .and_then(|r| r.split_whitespace().next())
            .and_then(|p| p.parse().ok())
            .unwrap_or_else(|| panic!("{out:?}"));
        tokio::time::sleep(Duration::from_millis(300)).await;
        let survived = alive(child);
        drop(s);
        let _ = std::process::Command::new("kill")
            .args(["-KILL", &child.to_string()])
            .status();
        assert!(survived, "a nohup job was killed when its shell exited");
    }

    #[tokio::test]
    async fn dropping_the_shell_ends_it() {
        let s = sh(&["-c", "sleep 300"], home());
        let pid = s.pid().unwrap();
        drop(s);
        assert!(gone(pid).await);
    }

    /// Runs `fg_loop` on a thread with a scripted probe; returns the waker, the event receiver
    /// and the probe's call count.
    #[cfg(target_os = "linux")]
    fn fg_harness(
        script: Vec<Option<&'static str>>,
    ) -> (
        std::sync::mpsc::SyncSender<()>,
        mpsc::Receiver<ShellEvent>,
        Arc<std::sync::atomic::AtomicUsize>,
    ) {
        let (poke, wake) = std::sync::mpsc::sync_channel(1);
        let (tx, rx) = mpsc::channel(16);
        let calls = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let c = calls.clone();
        let probe = move || {
            let i = c.fetch_add(1, SeqCst);
            script
                .get(i)
                .or(script.last())
                .copied()
                .flatten()
                .map(str::to_owned)
        };
        std::thread::spawn(move || fg_loop(wake, probe, tx, Duration::from_millis(20)));
        (poke, rx, calls)
    }

    /// Polls `f` until it holds, failing after five seconds.
    #[cfg(target_os = "linux")]
    fn wait_for(what: &str, mut f: impl FnMut() -> bool) {
        let deadline = std::time::Instant::now() + Duration::from_secs(5);
        while !f() {
            assert!(std::time::Instant::now() < deadline, "timed out: {what}");
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    /// Nothing is looked at until activity, and looking stops soon after it does.
    #[cfg(target_os = "linux")]
    #[test]
    fn foreground_poller_is_idle_without_activity() {
        let (poke, _rx, calls) = fg_harness(vec![None]);
        // Proving an absence takes waiting: ten poll intervals with no look.
        std::thread::sleep(Duration::from_millis(200));
        assert_eq!(calls.load(SeqCst), 0, "polled while idle");
        poke.try_send(()).unwrap();
        wait_for("the looks after one wake", || calls.load(SeqCst) >= 2);
        std::thread::sleep(Duration::from_millis(200));
        let after = calls.load(SeqCst);
        assert_eq!(after, 2, "one look now and one after the activity stops");
        std::thread::sleep(Duration::from_millis(200));
        assert_eq!(calls.load(SeqCst), after, "kept polling once idle");
    }

    /// Each change is sent once; repeats are not, and the first `None` (at the shell) is not.
    #[cfg(target_os = "linux")]
    #[test]
    fn foreground_poller_emits_only_on_change() {
        let script = vec![None, Some("vim"), Some("vim"), Some("vim"), None, None];
        let (poke, mut rx, calls) = fg_harness(script);
        wait_for("six looks", || {
            let _ = poke.try_send(());
            calls.load(SeqCst) >= 6
        });
        let got: Vec<ShellEvent> = std::iter::from_fn(|| rx.try_recv().ok()).collect();
        assert_eq!(
            got,
            vec![
                ShellEvent::Foreground(Some("vim".into())),
                ShellEvent::Foreground(None)
            ]
        );
    }

    /// A change that meets a full queue (a paused consumer) is retried until it is sent, without
    /// blocking and without new activity.
    #[cfg(target_os = "linux")]
    #[test]
    fn foreground_poller_retries_a_change_the_queue_had_no_room_for() {
        let (poke, wake) = std::sync::mpsc::sync_channel(1);
        let (tx, mut rx) = mpsc::channel(1);
        tx.try_send(ShellEvent::Exit(None)).unwrap();
        let calls = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let c = calls.clone();
        let probe = move || {
            c.fetch_add(1, SeqCst);
            Some("vim".to_owned())
        };
        std::thread::spawn(move || fg_loop(wake, probe, tx, Duration::from_millis(10)));
        poke.try_send(()).unwrap();
        wait_for("looks past the two owed", || calls.load(SeqCst) > 3);
        assert_eq!(rx.try_recv().ok(), Some(ShellEvent::Exit(None)));
        wait_for("the retried change", || {
            rx.try_recv().ok() == Some(ShellEvent::Foreground(Some("vim".into())))
        });
    }

    /// The poller ends once every waker is gone (the shell and its reader).
    #[cfg(target_os = "linux")]
    #[test]
    fn foreground_poller_ends_with_its_wakers() {
        let (poke, wake) = std::sync::mpsc::sync_channel(1);
        let (tx, _rx) = mpsc::channel(4);
        let t = std::thread::spawn(move || fg_loop(wake, || None, tx, Duration::from_millis(5)));
        drop(poke);
        t.join().unwrap();
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn foreground_names_are_sanitised_and_capped() {
        assert_eq!(fg_name("sleep\n").as_deref(), Some("sleep"));
        assert_eq!(fg_name("\u{202E}vi\u{1b}m\u{200B}").as_deref(), Some("vim"));
        assert_eq!(fg_name(" \t\n"), None);
        assert_eq!(
            fg_name(&"x".repeat(40)).map(|n| n.chars().count()),
            Some(32)
        );
    }

    /// A real job: `sleep` in an interactive shell shows as the foreground, then the shell again.
    /// A subshell (a forked copy of the shell leading the job) counts as the shell.
    #[cfg(target_os = "linux")]
    #[tokio::test]
    async fn reports_the_foreground_program_then_the_shell() {
        let mut s = sh(&["-i"], home());
        s.write(b"(sleep 1; sleep 1)\nsleep 1\n").await.unwrap();
        let mut seen = vec![];
        let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
        while seen.last() != Some(&None) || seen.is_empty() {
            match tokio::time::timeout_at(deadline, s.events.recv()).await {
                Ok(Some(ShellEvent::Foreground(n))) => seen.push(n),
                Ok(Some(ShellEvent::Data(_))) => {}
                other => panic!("{other:?}; foreground so far: {seen:?}"),
            }
        }
        assert_eq!(seen, vec![Some("sleep".to_owned()), None]);
    }

    #[test]
    fn detects_this_machine() {
        let os = detect_local_os().unwrap();
        let kernel = os.kernel.clone().unwrap_or_default();
        let want = match std::env::consts::OS {
            "linux" => "Linux ",
            "macos" => "Darwin",
            _ => "",
        };
        assert!(kernel.starts_with(want), "{os:?}");
        assert!(!os.pretty.is_empty());
        assert_eq!(os.arch.as_deref(), Some(std::env::consts::ARCH));
    }
}

#[cfg(test)]
mod appimage_env_tests {
    use super::*;
    use std::collections::HashMap;

    fn env(pairs: &[(&str, &str)]) -> HashMap<String, String> {
        pairs
            .iter()
            .map(|(k, v)| ((*k).to_owned(), (*v).to_owned()))
            .collect()
    }

    fn apply(e: &HashMap<String, String>) -> HashMap<String, String> {
        let mut out = e.clone();
        for (k, v) in appimage_env_fixes(e) {
            match v {
                Some(v) => out.insert(k, v),
                None => out.remove(&k),
            };
        }
        out
    }

    #[test]
    fn outside_an_appimage_nothing_changes() {
        let e = env(&[("PATH", "/usr/bin"), ("GTK_THEME", "Adwaita:dark")]);
        assert!(appimage_env_fixes(&e).is_empty());
    }

    /// What the AppImage runtime, the GTK hook and AppRun.wrapped export (taken from a real bundle).
    #[test]
    fn the_appimage_launch_environment_is_scrubbed() {
        let d = "/tmp/.mount_HoplinXYZ";
        let e = env(&[
            ("APPIMAGE", "/home/u/Hopline.AppImage"),
            ("APPDIR", d),
            ("ARGV0", "./Hopline.AppImage"),
            ("OWD", "/home/u"),
            ("GTK_DATA_PREFIX", d),
            ("GTK_THEME", "Adwaita:light"),
            (
                "XDG_DATA_DIRS",
                &format!("{d}/usr/share/:{d}/usr/share:/usr/share:"),
            ),
            (
                "GSETTINGS_SCHEMA_DIR",
                &format!("{d}//usr/share/glib-2.0/schemas"),
            ),
            ("GI_TYPELIB_PATH", &format!("{d}//usr/lib/girepository-1.0")),
            ("GIO_MODULE_DIR", &format!("{d}//usr/lib/gio/modules")),
            ("GTK_EXE_PREFIX", &format!("{d}//usr")),
            ("GTK_PATH", &format!("{d}//usr/lib/gtk-3.0")),
            (
                "GTK_IM_MODULE_FILE",
                &format!("{d}//usr/lib/gtk-3.0/3.0.0/immodules.cache"),
            ),
            (
                "GDK_PIXBUF_MODULE_FILE",
                &format!("{d}//usr/lib/gdk-pixbuf-2.0/2.10.0/loaders.cache"),
            ),
            (
                "PATH",
                &format!("{d}/usr/bin/:{d}/usr/sbin/:/usr/local/bin:/usr/bin"),
            ),
            ("LD_LIBRARY_PATH", &format!("{d}/usr/lib/:{d}/lib/:")),
            ("PYTHONPATH", &format!("{d}/usr/share/pyshared/:/home/u/py")),
            ("PYTHONHOME", &format!("{d}/usr/")),
            ("PYTHONDONTWRITEBYTECODE", "1"),
            (
                "PERLLIB",
                &format!("{d}/usr/share/perl5/:{d}/usr/lib/perl5/:"),
            ),
            ("PERL5LIB", "/home/u/perl"),
            ("QT_PLUGIN_PATH", &format!("{d}/usr/lib/qt5/plugins/:")),
            ("GST_PLUGIN_SYSTEM_PATH", &format!("{d}/usr/lib/gstreamer:")),
            (
                "GST_PLUGIN_SYSTEM_PATH_1_0",
                &format!("{d}/usr/lib/gstreamer-1.0:"),
            ),
            ("HOME", "/home/u"),
        ]);
        let got = apply(&e);
        let want = env(&[
            ("XDG_DATA_DIRS", "/usr/share"),
            ("PATH", "/usr/local/bin:/usr/bin"),
            ("PYTHONPATH", "/home/u/py"),
            ("PERL5LIB", "/home/u/perl"),
            ("HOME", "/home/u"),
        ]);
        assert_eq!(got, want);
    }

    #[test]
    fn an_emptied_xdg_data_dirs_is_unset_and_a_lookalike_dir_is_kept() {
        let e = env(&[
            ("APPIMAGE", "/a.AppImage"),
            ("APPDIR", "/tmp/.mount_x/"),
            ("XDG_DATA_DIRS", "/tmp/.mount_x/usr/share"),
            ("PATH", "/tmp/.mount_xy/bin:/bin"),
        ]);
        let got = apply(&e);
        assert_eq!(got, env(&[("PATH", "/tmp/.mount_xy/bin:/bin")]));
    }
}
