//! The local terminal: the built-in "This device" host. Not in the vault; its shell, arguments
//! and start folder come from the UI's device-local settings and are re-validated here.
//!
//! A separate command rather than a third target on `connect`: its arguments (shell, arguments,
//! start folder) share nothing with a vault host or a quick target, and none of `connect`'s
//! dialing, prompts or host keys apply. Both end in the same `register`, so the event stream,
//! input, resize, close and output flow control are the same code.
use std::path::{Path, PathBuf};
use std::sync::{Arc, OnceLock};
use std::time::Duration;

use hopline_core::local::{detect_local_os, LocalShell, LocalSpec};
use serde::Serialize;
use specta::Type;
use tauri::ipc::Channel;
use tauri::State;
use tokio::sync::mpsc;

use super::session::{OsInfoDto, RawBytes, SessionEvent, Sink};
use crate::error::{AppError, Result};
use crate::state::{blocking, guard, AppState, Shell};

pub const MAX_ARGS: usize = 16;
pub const MAX_ARG_CHARS: usize = 256;
const MAX_PATH_CHARS: usize = 4096;
/// At app quit: how long hung-up local shells get before their groups are killed.
const QUIT_GRACE: Duration = Duration::from_millis(250);

/// The last resort when no default shell validates.
#[cfg(unix)]
fn last_shell() -> String {
    "/bin/sh".into()
}

/// `%SystemRoot%\System32\cmd.exe`; empty (so invalid) when SystemRoot is unset.
#[cfg(windows)]
fn last_shell() -> String {
    std::env::var("SystemRoot")
        .map(|r| format!(r"{r}\System32\cmd.exe"))
        .unwrap_or_default()
}

/// What the "This device" row and the Settings placeholders show.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Type)]
pub struct LocalInfo {
    /// This device's OS, detected once; null when nothing usable was found.
    pub os: Option<OsInfoDto>,
    /// The shell started when Settings names none.
    pub shell: String,
    /// The folder a shell starts in when Settings names none.
    pub home: String,
}

fn home() -> PathBuf {
    dirs::home_dir().unwrap_or_else(std::env::temp_dir)
}

/// An absolute path to an existing regular file, executable on Unix.
pub fn validate_shell(path: &str) -> Result<PathBuf> {
    let shown: String = path.chars().take(120).collect();
    let bad = |why: &str| AppError::invalid(format!("shell {shown:?} {why}"));
    if path.chars().count() > MAX_PATH_CHARS || path.contains('\0') {
        return Err(bad("is not a usable path"));
    }
    let p = Path::new(path);
    if !p.is_absolute() {
        return Err(bad("must be an absolute path"));
    }
    let meta = std::fs::metadata(p).map_err(|_| bad("does not exist"))?;
    if !meta.is_file() {
        return Err(bad("is not a file"));
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        if meta.permissions().mode() & 0o111 == 0 {
            return Err(bad("is not executable"));
        }
    }
    Ok(p.to_path_buf())
}

/// At most 16 arguments of at most 256 characters each; passed to the shell as argv, never parsed.
pub fn validate_args(args: Vec<String>) -> Result<Vec<String>> {
    if args.len() > MAX_ARGS {
        return Err(AppError::invalid(format!(
            "at most {MAX_ARGS} shell arguments"
        )));
    }
    if args
        .iter()
        .any(|a| a.chars().count() > MAX_ARG_CHARS || a.contains('\0'))
    {
        return Err(AppError::invalid(format!(
            "each shell argument is at most {MAX_ARG_CHARS} characters, with no NUL"
        )));
    }
    Ok(args)
}

/// The Settings value, which must be valid; else the first valid default; else `last`, which
/// must be valid too.
fn pick_shell(
    setting: Option<&str>,
    defaults: impl IntoIterator<Item = Option<String>>,
    last: &str,
) -> Result<PathBuf> {
    if let Some(s) = setting.filter(|s| !s.is_empty()) {
        return validate_shell(s);
    }
    match defaults
        .into_iter()
        .flatten()
        .find_map(|d| validate_shell(&d).ok())
    {
        Some(p) => Ok(p),
        None => validate_shell(last),
    }
}

/// The login shell of `user` in passwd-format text.
#[cfg(unix)]
pub fn passwd_shell(passwd: &str, user: &str) -> Option<String> {
    passwd
        .lines()
        .find_map(|l| match l.split(':').collect::<Vec<_>>().as_slice() {
            [name, _, _, _, _, _, shell] if *name == user && !shell.is_empty() => {
                Some((*shell).to_owned())
            }
            _ => None,
        })
}

/// Unix: `$SHELL`, then the passwd entry. Blocking (reads /etc/passwd).
#[cfg(unix)]
fn default_shells() -> Vec<Option<String>> {
    let passwd = std::fs::read_to_string("/etc/passwd").unwrap_or_default();
    let user = hopline_core::import::ssh_config::os_user();
    vec![std::env::var("SHELL").ok(), passwd_shell(&passwd, &user)]
}

/// Windows: `pwsh.exe` on PATH, then `%ComSpec%`.
#[cfg(windows)]
fn default_shells() -> Vec<Option<String>> {
    let pwsh = std::env::var_os("PATH").and_then(|p| {
        std::env::split_paths(&p)
            .map(|d| d.join("pwsh.exe"))
            .find(|f| f.is_file())
            .map(|f| f.to_string_lossy().into_owned())
    });
    vec![pwsh, std::env::var("ComSpec").ok()]
}

fn resolve_shell(setting: Option<&str>) -> Result<PathBuf> {
    pick_shell(setting, default_shells(), &last_shell())
}

/// No arguments set: a login shell on Unix. Set arguments replace that.
fn default_args() -> Vec<String> {
    if cfg!(unix) {
        vec!["-l".into()]
    } else {
        vec![]
    }
}

/// The Settings folder when it is an existing directory; else `home`, with a warning to show.
fn start_folder(setting: Option<&str>, home: PathBuf) -> (PathBuf, Option<String>) {
    match setting.filter(|s| !s.is_empty()) {
        None => (home, None),
        Some(s)
            if s.chars().count() <= MAX_PATH_CHARS
                && Path::new(s).is_absolute()
                && Path::new(s).is_dir() =>
        {
            (s.into(), None)
        }
        Some(s) => {
            let shown: String = s.chars().take(120).collect();
            (
                home,
                Some(format!(
                    "start folder {shown:?} is not a folder; started in the home folder instead"
                )),
            )
        }
    }
}

/// Detected on first use and kept for the app's life. Blocking.
fn info() -> &'static LocalInfo {
    static INFO: OnceLock<LocalInfo> = OnceLock::new();
    INFO.get_or_init(|| LocalInfo {
        os: detect_local_os().map(Into::into),
        shell: resolve_shell(None)
            .map(|p| p.display().to_string())
            .unwrap_or_default(),
        home: home().display().to_string(),
    })
}

impl AppState {
    /// Starts the local shell (`shell`, `args`, `cwd` from Settings; empty or none for the
    /// defaults) and pumps it like an SSH shell. Returns the session id.
    #[expect(
        clippy::too_many_arguments,
        reason = "mirrors the open_local_session command's IPC arguments one to one"
    )]
    pub async fn open_local(
        self: &Arc<Self>,
        cols: u16,
        rows: u16,
        shell: Option<String>,
        args: Vec<String>,
        cwd: Option<String>,
        on_data: Sink<Vec<u8>>,
        on_event: Sink<SessionEvent>,
    ) -> Result<String> {
        // Nothing starts before unlock; `register` checks again under the sessions lock.
        if guard(&self.inner).is_none() {
            return Err(AppError::locked());
        }
        let args = validate_args(args)?;
        let (mut sh, warning) = blocking(self, move |_| {
            let program = resolve_shell(shell.as_deref())?;
            let (cwd, warning) = start_folder(cwd.as_deref(), home());
            let args = if args.is_empty() {
                default_args()
            } else {
                args
            };
            let spec = LocalSpec {
                program,
                args,
                cwd,
                cols,
                rows,
            };
            Ok((LocalShell::spawn(spec)?, warning))
        })
        .await?;
        if let Some(w) = warning {
            on_event(SessionEvent::Warning(w));
        }
        let events = std::mem::replace(&mut sh.events, mpsc::channel(1).1);
        // The local OS reaches the UI through `local_info`, not a probe.
        self.register(
            Shell::Local(Arc::new(sh)),
            events,
            on_data,
            on_event,
            async { None },
            None,
        )
    }

    /// App quit: hang up every local shell, give them a moment, then kill their sessions; and kill
    /// at once the shells closed or locked moments ago that are still in their grace period.
    pub fn end_local_shells(&self) {
        self.end_open_local_shells();
        hopline_core::local::kill_ending();
    }

    fn end_open_local_shells(&self) {
        let locals: Vec<Arc<LocalShell>> = guard(&self.sessions)
            .values()
            .filter_map(|s| match &s.shell {
                Shell::Local(l) => Some(l.clone()),
                Shell::Ssh { .. } => None,
            })
            .collect();
        if locals.is_empty() {
            return;
        }
        locals.iter().for_each(|l| l.hangup());
        std::thread::sleep(QUIT_GRACE);
        locals.iter().for_each(|l| l.kill());
    }
}

#[tauri::command]
#[specta::specta]
pub async fn local_info(state: State<'_, Arc<AppState>>) -> Result<LocalInfo> {
    blocking(state.inner(), |_| Ok(info().clone())).await
}

#[tauri::command]
#[specta::specta]
#[expect(
    clippy::too_many_arguments,
    reason = "each IPC argument is a parameter; a struct would change the command's wire shape"
)]
pub async fn open_local_session(
    state: State<'_, Arc<AppState>>,
    cols: u16,
    rows: u16,
    shell: Option<String>,
    args: Vec<String>,
    cwd: Option<String>,
    on_data: Channel<RawBytes>,
    on_event: Channel<SessionEvent>,
) -> Result<String> {
    state
        .inner()
        .open_local(
            cols,
            rows,
            shell,
            args,
            cwd,
            Arc::new(move |b| {
                let _ = on_data.send(RawBytes(b));
            }),
            Arc::new(move |e| {
                let _ = on_event.send(e);
            }),
        )
        .await
}

#[cfg(test)]
#[cfg(unix)]
pub(crate) mod tests {
    use std::os::unix::fs::PermissionsExt as _;

    use super::*;
    use crate::commands::session::HIGH_WATER;
    use crate::state::test_support::*;

    fn exe(dir: &Path, name: &str, mode: u32) -> String {
        let p = dir.join(name);
        std::fs::write(&p, "#!/bin/sh\n").unwrap();
        std::fs::set_permissions(&p, std::fs::Permissions::from_mode(mode)).unwrap();
        p.display().to_string()
    }

    #[test]
    fn shell_resolution_order() {
        let d = tempfile::tempdir().unwrap();
        let (a, b) = (exe(d.path(), "a", 0o755), exe(d.path(), "b", 0o755));
        let noexec = exe(d.path(), "c", 0o644);
        let some = |s: &str| Some(s.to_owned());
        // The Settings value wins, and a bad one is an error rather than a silent fallback.
        let got = pick_shell(Some(&b), [some(&a)], "/bin/sh").unwrap();
        assert_eq!(got, PathBuf::from(&b));
        assert_eq!(
            pick_shell(Some("sh"), [some(&a)], "/bin/sh")
                .unwrap_err()
                .kind,
            "InvalidInput"
        );
        // Then $SHELL, then passwd, skipping any that do not validate; then the last resort.
        let got = pick_shell(Some(""), [some(&a), some(&b)], "/bin/sh").unwrap();
        assert_eq!(got, PathBuf::from(&a));
        let got = pick_shell(None, [None, some(&b)], "/bin/sh").unwrap();
        assert_eq!(got, PathBuf::from(&b));
        let got = pick_shell(None, [some(&noexec), some("zsh"), some(&b)], "/bin/sh").unwrap();
        assert_eq!(got, PathBuf::from(&b));
        let got = pick_shell(None, [None, Some(noexec.clone())], "/bin/sh").unwrap();
        assert_eq!(got, PathBuf::from("/bin/sh"));
        // Even the last resort is checked.
        let e = pick_shell(None, [None], &noexec).unwrap_err();
        assert_eq!(e.kind, "InvalidInput");
        // The default the UI shows is a real executable on this machine.
        assert!(validate_shell(&info().shell).is_ok(), "{:?}", info());
    }

    #[test]
    fn passwd_entry_of_the_user() {
        let passwd = "# comment\nroot:x:0:0:root:/root:/bin/bash\nana:x:1000:1000:Ana,,,:/home/ana:/usr/bin/zsh\nbob:x:1001:1001::/home/bob:\n";
        assert_eq!(passwd_shell(passwd, "ana").as_deref(), Some("/usr/bin/zsh"));
        assert_eq!(passwd_shell(passwd, "bob"), None);
        assert_eq!(passwd_shell(passwd, "carol"), None);
        assert_eq!(passwd_shell(passwd, "x"), None);
    }

    #[test]
    fn validation_rejects_bad_shells_and_args() {
        let d = tempfile::tempdir().unwrap();
        let ok = exe(d.path(), "ok", 0o700);
        let noexec = exe(d.path(), "noexec", 0o600);
        assert_eq!(validate_shell(&ok).unwrap(), PathBuf::from(&ok));
        let long = format!("/{}", "a".repeat(MAX_PATH_CHARS));
        let missing = d.path().join("missing").display().to_string();
        let dir = d.path().display().to_string();
        for bad in [
            "bin/sh",
            "sh",
            "",
            &missing,
            &noexec,
            &dir,
            &long,
            "/bin/sh\0x",
        ] {
            assert_eq!(
                validate_shell(bad).unwrap_err().kind,
                "InvalidInput",
                "{bad:?}"
            );
        }
        let arg = |n: usize| "a".repeat(n);
        assert!(validate_args(vec![arg(MAX_ARG_CHARS); MAX_ARGS]).is_ok());
        for bad in [
            vec![String::new(); MAX_ARGS + 1],
            vec![arg(MAX_ARG_CHARS + 1)],
            vec!["a\0b".into()],
        ] {
            assert_eq!(validate_args(bad).unwrap_err().kind, "InvalidInput");
        }
    }

    #[test]
    fn start_folder_falls_back_to_home_with_a_warning() {
        let d = tempfile::tempdir().unwrap();
        let home = PathBuf::from("/home/x");
        let dir = d.path().display().to_string();
        assert_eq!(start_folder(None, home.clone()), (home.clone(), None));
        assert_eq!(start_folder(Some(""), home.clone()), (home.clone(), None));
        assert_eq!(
            start_folder(Some(&dir), home.clone()),
            (dir.clone().into(), None)
        );
        let file = exe(d.path(), "f", 0o644);
        for bad in ["relative", "/no/such/folder", &file] {
            let (p, w) = start_folder(Some(bad), home.clone());
            assert_eq!(p, home);
            assert!(w.is_some_and(|w| w.contains("home folder")), "{bad}");
        }
    }

    pub(crate) type Captured = (
        Arc<std::sync::Mutex<Vec<u8>>>,
        Arc<std::sync::Mutex<Vec<SessionEvent>>>,
        Sink<Vec<u8>>,
        Sink<SessionEvent>,
    );

    fn capture() -> Captured {
        let data = Arc::new(std::sync::Mutex::new(vec![]));
        let events = Arc::new(std::sync::Mutex::new(vec![]));
        let (d, e) = (data.clone(), events.clone());
        let on_data: Sink<Vec<u8>> = Arc::new(move |b| d.lock().unwrap().extend(b));
        let on_event: Sink<SessionEvent> = Arc::new(move |ev| e.lock().unwrap().push(ev));
        (data, events, on_data, on_event)
    }

    async fn until(what: &str, f: impl Fn() -> bool) {
        let t = std::time::Instant::now();
        while !f() {
            assert!(t.elapsed() < Duration::from_secs(20), "timed out: {what}");
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    }

    fn local_pid(s: &AppState, id: &str) -> u32 {
        match &guard(&s.sessions).get(id).unwrap().shell {
            Shell::Local(l) => l.pid().unwrap(),
            Shell::Ssh { .. } => panic!("not local"),
        }
    }

    async fn gone(pid: u32) -> bool {
        for _ in 0..250 {
            let alive = std::process::Command::new("kill")
                .args(["-0", &pid.to_string()])
                .stderr(std::process::Stdio::null())
                .status()
                .is_ok_and(|s| s.success());
            if !alive {
                return true;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        false
    }

    pub(crate) async fn open(
        s: &Arc<AppState>,
        args: &[&str],
        cwd: Option<String>,
    ) -> (String, Captured) {
        let (data, events, on_data, on_event) = capture();
        let id = s
            .open_local(
                80,
                24,
                Some("/bin/sh".into()),
                args.iter().map(|a| (*a).to_owned()).collect(),
                cwd,
                on_data.clone(),
                on_event.clone(),
            )
            .await
            .unwrap();
        (id, (data, events, on_data, on_event))
    }

    #[tokio::test]
    async fn local_session_round_trip_resize_and_close() {
        let (_d, s) = unlocked().await;
        let s = Arc::new(s);
        let (id, (data, events, ..)) = open(&s, &[], Some("/no/such/folder".into())).await;
        // A bad start folder is a warning, not a failure.
        assert!(
            matches!(&events.lock().unwrap()[..], [SessionEvent::Warning(w)] if w.contains("start folder"))
        );
        s.session_resize(id.clone(), 100, 30).await.unwrap();
        s.session_write(id.clone(), b"echo $((6*7)) $(stty size)\n".to_vec())
            .await
            .unwrap();
        let text = || String::from_utf8_lossy(&data.lock().unwrap()).into_owned();
        until("output", || text().contains("42 30 100")).await;
        let pid = local_pid(&s, &id);
        s.session_close(id).await.unwrap();
        until("Closed", || {
            events
                .lock()
                .unwrap()
                .iter()
                .any(|e| matches!(e, SessionEvent::Closed(_)))
        })
        .await;
        assert!(gone(pid).await, "the shell outlived its tab");
        until("session removed", || guard(&s.sessions).is_empty()).await;
    }

    #[tokio::test]
    async fn local_exit_code_then_closed() {
        let (_d, s) = unlocked().await;
        let s = Arc::new(s);
        let (_id, (_data, events, ..)) = open(&s, &["-c", "exit 7"], None).await;
        until("Closed", || events.lock().unwrap().len() == 2).await;
        assert_eq!(
            *events.lock().unwrap(),
            vec![SessionEvent::Exit(Some(7)), SessionEvent::Closed(None)]
        );
        until("session removed", || guard(&s.sessions).is_empty()).await;
    }

    /// The same credit gate as SSH: output stops above HIGH_WATER unacked bytes and resumes on ack.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn local_output_pauses_on_credit_and_resumes_on_ack() {
        const TOTAL: usize = 24 * 1024 * 1024;
        let (_d, s) = unlocked().await;
        let s = Arc::new(s);
        let cmd = format!("head -c {TOTAL} /dev/zero");
        let (id, (data, events, ..)) = open(&s, &["-c", &cmd], None).await;
        let got = || data.lock().unwrap().len();
        until("first pause", || got() >= HIGH_WATER).await;
        tokio::time::sleep(Duration::from_millis(300)).await;
        let paused = got();
        assert!(paused < TOTAL, "never paused: {paused}");
        tokio::time::sleep(Duration::from_millis(300)).await;
        assert_eq!(got(), paused, "still sending while unacked");
        assert!(events.lock().unwrap().is_empty());
        s.session_ack(&id, u32::MAX).unwrap();
        until("drained", || got() == TOTAL).await;
        until("Closed", || events.lock().unwrap().len() == 2).await;
        assert_eq!(
            *events.lock().unwrap(),
            vec![SessionEvent::Exit(Some(0)), SessionEvent::Closed(None)]
        );
    }

    #[tokio::test]
    async fn app_quit_kills_local_shells() {
        let (_d, s) = unlocked().await;
        let s = Arc::new(s);
        let (id, _) = open(&s, &["-c", "trap '' HUP; sleep 300"], None).await;
        let pid = local_pid(&s, &id);
        s.end_local_shells();
        assert!(gone(pid).await, "the shell outlived the app");
    }

    /// A shell closed just before quit is still in its grace period, outside `sessions`: quit
    /// kills it at once rather than leaving it to a thread that dies with the app.
    #[tokio::test]
    async fn app_quit_kills_shells_still_ending() {
        let (_d, s) = unlocked().await;
        let s = Arc::new(s);
        let (id, _) = open(&s, &["-c", "trap '' HUP; sleep 300"], None).await;
        let pid = local_pid(&s, &id);
        s.session_close(id).await.unwrap();
        let t = std::time::Instant::now();
        s.end_local_shells();
        assert!(gone(pid).await, "the closing shell outlived the app");
        assert!(
            t.elapsed() < Duration::from_millis(700),
            "{:?}",
            t.elapsed()
        );
    }

    #[tokio::test]
    async fn lock_and_validation_happen_before_anything_starts() {
        let (_d, s) = state(); // locked
        let s = Arc::new(s);
        let (_data, _events, on_data, on_event) = capture();
        let e = s
            .open_local(
                80,
                24,
                None,
                vec![],
                None,
                on_data.clone(),
                on_event.clone(),
            )
            .await
            .unwrap_err();
        assert_eq!(e.kind, "Locked");
        let (_d, s) = unlocked().await;
        let s = Arc::new(s);
        for (shell, args) in [
            (Some("sh".to_owned()), vec![]),
            (None, vec![String::new(); MAX_ARGS + 1]),
        ] {
            let e = s
                .open_local(80, 24, shell, args, None, on_data.clone(), on_event.clone())
                .await
                .unwrap_err();
            assert_eq!(e.kind, "InvalidInput");
        }
        assert!(guard(&s.sessions).is_empty());
    }

    #[tokio::test]
    async fn lock_ends_local_sessions() {
        let (_d, s) = unlocked().await;
        let s = Arc::new(s);
        let (id, _) = open(&s, &["-c", "sleep 300"], None).await;
        let pid = local_pid(&s, &id);
        s.lock().await.unwrap();
        assert!(gone(pid).await);
    }
}
