//! Multi-host run (ruling 13): one command, filled once in the UI, runs as an exec command (never in
//! a shell) on each chosen host, at most `PARALLEL` hosts at once, each capped at `OUTPUT_MAX` bytes
//! and `TIMEOUT` for its command. Each host reports its own state; one host failing never stops the others.
use std::collections::HashMap;
use std::future::Future;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use hopkeel_core::model::EntityId;
use serde::Serialize;
use specta::Type;
use tauri::ipc::Channel;
use tauri::{AppHandle, State};
use tokio::sync::{watch, Semaphore};
use tokio::task::JoinSet;

use super::session::{AppEmitter, Sink};
use crate::error::{AppError, Result};
use crate::state::{guard, parse_id, AppState, Emitter, RouteTarget};

/// Hosts running at once in one run: polite to shared bastions (ruling 13).
pub const PARALLEL: usize = 4;
/// Output kept per host (stdout and stderr together).
pub const OUTPUT_MAX: usize = 1024 * 1024;
/// How long a host's command may run.
pub const TIMEOUT: Duration = Duration::from_secs(60);
const HOSTS_MAX: usize = 200;
const COMMAND_MAX: usize = 64 * 1024;

/// One host's place in a run. Ends in `Done` or `Failed`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Type)]
#[serde(tag = "type", content = "data")]
pub enum RunState {
    Queued,
    Connecting,
    /// Connected; the command is running. `warning`: an accepted host key that was not saved.
    Running {
        warning: Option<String>,
    },
    /// The command ended: with `exit`, or killed by `signal` ("TERM"), or with neither when its
    /// output was cut. `output` is lossy UTF-8 of at most 1 MiB of bytes, untrusted remote text.
    Done {
        exit: Option<u32>,
        signal: Option<String>,
        output: String,
        truncated: bool,
    },
    /// Could not connect or run (unreachable, auth refused, host key mismatch, timed out, cancelled).
    Failed(String),
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Type)]
pub struct RunEvent {
    pub host_id: String,
    pub state: RunState,
}

/// Live runs by id. Dropping a run's sender cancels every host still going (`cancel_run`, lock).
pub type Runs = Mutex<HashMap<String, watch::Sender<()>>>;

/// Ends a run when its spawned body ends, by return or by panic (T18): removes it from `runs`,
/// then sends `last` if given, so a UI waiting for the end is never left waiting.
pub(crate) struct RunEnd<E> {
    pub state: Arc<AppState>,
    pub id: String,
    pub last: Option<(Sink<E>, E)>,
}

impl<E> Drop for RunEnd<E> {
    fn drop(&mut self) {
        guard(&self.state.runs).remove(&self.id);
        if let Some((sink, e)) = self.last.take() {
            sink(e);
        }
    }
}

impl AppState {
    /// Starts `command` on `host_ids` (1–200 distinct ids; the command 1 byte–64 KiB, no NUL) and
    /// returns the run id at once; every host's states go to `sink`.
    pub fn run_on_hosts(
        self: &Arc<Self>,
        emitter: Arc<dyn Emitter>,
        host_ids: Vec<String>,
        command: String,
        sink: Sink<RunEvent>,
    ) -> Result<String> {
        let hosts = check_hosts(host_ids)?;
        check_command(&command)?;
        let (run_id, stop) = self.start_run()?;
        let (state, id) = (self.clone(), run_id.clone());
        let command: Arc<str> = command.into();
        let one = move |h: String, sink: Sink<RunEvent>| {
            let (state, emitter, command) = (state.clone(), emitter.clone(), command.clone());
            async move { run_one(&state, emitter, h, &command, &sink).await }
        };
        let end = RunEnd::<()> {
            state: self.clone(),
            id,
            last: None,
        };
        tokio::spawn(async move {
            let _end = end;
            run_all(hosts, stop, sink, one).await;
        });
        Ok(run_id)
    }

    /// Registers a run (`cancel_run` and a lock stop it): its id and the stop signal, which changes
    /// or closes on either.
    pub(crate) fn start_run(&self) -> Result<(String, watch::Receiver<()>)> {
        let run_id = EntityId::new().to_string();
        let (stop_tx, stop) = watch::channel(());
        let mut runs = guard(&self.runs);
        // Under the runs lock: a lock either sees this run or this start sees the lock.
        if guard(&self.inner).is_none() {
            return Err(AppError::locked());
        }
        runs.insert(run_id.clone(), stop_tx);
        Ok((run_id, stop))
    }

    /// Cancels every host of `run_id` not yet finished; each reports `Failed("Cancelled")`.
    pub fn cancel_run(&self, run_id: &str) -> Result<()> {
        guard(&self.runs)
            .remove(run_id)
            .map(drop)
            .ok_or_else(|| AppError::not_found("run"))
    }
}

pub(crate) fn check_hosts(ids: Vec<String>) -> Result<Vec<String>> {
    if ids.is_empty() || ids.len() > HOSTS_MAX {
        return Err(AppError::invalid(format!("choose 1 to {HOSTS_MAX} hosts")));
    }
    let mut out: Vec<String> = Vec::with_capacity(ids.len());
    for id in ids {
        parse_id(&id)?;
        if out.contains(&id) {
            return Err(AppError::invalid("a host is listed twice"));
        }
        out.push(id);
    }
    Ok(out)
}

fn check_command(c: &str) -> Result<()> {
    if c.is_empty() || c.len() > COMMAND_MAX {
        return Err(AppError::invalid("the command must be 1 byte to 64 KiB"));
    }
    if c.contains('\0') {
        return Err(AppError::invalid("the command contains a NUL byte"));
    }
    Ok(())
}

/// One host: dial it headless (strict host-key checking, prompts through the UI), then run.
async fn run_one(
    state: &Arc<AppState>,
    emitter: Arc<dyn Emitter>,
    host: String,
    command: &str,
    sink: &Sink<RunEvent>,
) -> RunState {
    let routed = match state.route(emitter, RouteTarget::Host(host.clone())).await {
        Ok(r) => r,
        Err(e) => return RunState::Failed(e.message),
    };
    sink(event(
        &host,
        RunState::Running {
            warning: routed.warning,
        },
    ));
    match routed.conn.exec_run(command, OUTPUT_MAX, TIMEOUT).await {
        Ok(o) => RunState::Done {
            exit: o.exit,
            signal: o.signal,
            output: String::from_utf8_lossy(&o.output).into_owned(),
            truncated: o.truncated,
        },
        Err(hopkeel_core::CoreError::Timeout) => {
            RunState::Failed(format!("No result within {} s", TIMEOUT.as_secs()))
        }
        // "connection lost", "server refused exec": the reason alone reads best on the row.
        Err(hopkeel_core::CoreError::Ssh(m)) => RunState::Failed(m),
        Err(e) => RunState::Failed(AppError::from(e).message),
    }
}

fn event(host: &str, state: RunState) -> RunEvent {
    RunEvent {
        host_id: host.to_owned(),
        state,
    }
}

/// Reports every host `Queued`, then runs `one` on each with at most `PARALLEL` going at once
/// (each holds its slot from `Connecting` to its last state). `stop` changing or closing fails
/// every unfinished host as cancelled.
async fn run_all<F, Fut>(
    hosts: Vec<String>,
    stop: watch::Receiver<()>,
    sink: Sink<RunEvent>,
    one: F,
) where
    F: Fn(String, Sink<RunEvent>) -> Fut + Send + Sync + 'static,
    Fut: Future<Output = RunState> + Send + 'static,
{
    for h in &hosts {
        sink(event(h, RunState::Queued));
    }
    let (gate, one) = (Arc::new(Semaphore::new(PARALLEL)), Arc::new(one));
    let mut tasks = JoinSet::new();
    let mut ids = HashMap::new();
    for h in hosts {
        let (gate, one, sink, mut stop) = (gate.clone(), one.clone(), sink.clone(), stop.clone());
        let host = h.clone();
        let task = tasks.spawn(async move {
            let work = async {
                // Never closed, so the permit always comes.
                let _slot = gate.acquire().await;
                sink(event(&h, RunState::Connecting));
                one(h.clone(), sink.clone()).await
            };
            let end = tokio::select! {
                s = work => s,
                // A send or the sender dropped (cancel, lock): either way, stop.
                _ = stop.changed() => RunState::Failed("Cancelled".into()),
            };
            (h, end)
        });
        ids.insert(task.id(), host);
    }
    while let Some(done) = tasks.join_next_with_id().await {
        match done {
            Ok((_, (h, end))) => sink(event(&h, end)),
            // A panic in one host's work ends that host only.
            Err(e) => {
                if let Some(h) = ids.get(&e.id()) {
                    sink(event(h, RunState::Failed("internal error".into())));
                }
            }
        }
    }
}

/// The run's tauri command: returns the run id; states arrive on `on_event`.
#[tauri::command]
#[specta::specta]
pub async fn run_on_hosts(
    app: AppHandle,
    state: State<'_, Arc<AppState>>,
    host_ids: Vec<String>,
    command: String,
    on_event: Channel<RunEvent>,
) -> Result<String> {
    state.inner().run_on_hosts(
        Arc::new(AppEmitter(app)),
        host_ids,
        command,
        Arc::new(move |e| {
            let _ = on_event.send(e);
        }),
    )
}

#[tauri::command]
#[specta::specta]
pub async fn cancel_run(state: State<'_, Arc<AppState>>, run_id: String) -> Result<()> {
    state.inner().cancel_run(&run_id)
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::commands::hosts::{AuthType, HostForm, IdentityForm};
    use crate::commands::session::tests::{direct_host, live, until, AutoAnswer};
    use crate::state::test_support::*;
    use std::sync::atomic::{AtomicUsize, Ordering};

    type Seen = Arc<std::sync::Mutex<Vec<RunEvent>>>;

    /// T18: a run body that panics still leaves `runs` and sends its last event.
    #[tokio::test]
    async fn a_panicking_run_still_ends() {
        let (_d, s) = unlocked().await;
        let s = Arc::new(s);
        let (id, _stop) = s.start_run().unwrap();
        let got = Arc::new(std::sync::Mutex::new(vec![]));
        let g = got.clone();
        let sink: Sink<&'static str> = Arc::new(move |e| g.lock().unwrap().push(e));
        let end = RunEnd {
            state: s.clone(),
            id,
            last: Some((sink, "finished")),
        };
        let r = tokio::spawn(async move {
            let _end = end;
            panic!("boom");
        })
        .await;
        assert!(r.is_err());
        assert_eq!(*got.lock().unwrap(), ["finished"]);
        assert!(guard(&s.runs).is_empty());
    }

    fn recorder() -> (Seen, Sink<RunEvent>) {
        let seen: Seen = Arc::default();
        let s = seen.clone();
        (seen, Arc::new(move |e| guard(&s).push(e)))
    }

    /// Each host's last state.
    fn finals(seen: &Seen) -> HashMap<String, RunState> {
        guard(seen)
            .iter()
            .map(|e| (e.host_id.clone(), e.state.clone()))
            .collect()
    }

    fn ended(s: &RunState) -> bool {
        matches!(s, RunState::Done { .. } | RunState::Failed(_))
    }

    /// Waits until every one of `n` hosts has ended (live runs: dials and commands take seconds).
    async fn all_ended(seen: &Seen, n: usize) {
        let t = std::time::Instant::now();
        while !(finals(seen).len() == n && finals(seen).values().all(ended)) {
            assert!(t.elapsed() < Duration::from_secs(90), "{:#?}", guard(seen));
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    }

    fn ids(n: usize) -> Vec<String> {
        (0..n).map(|_| EntityId::new().to_string()).collect()
    }

    #[tokio::test]
    async fn never_more_than_4_connecting() {
        let (now, peak) = (Arc::new(AtomicUsize::new(0)), Arc::new(AtomicUsize::new(0)));
        let (n, p) = (now.clone(), peak.clone());
        // A fake route: counts hosts dialling at once, then "runs" for a moment.
        let one = move |_h: String, _s: Sink<RunEvent>| {
            let (n, p) = (n.clone(), p.clone());
            async move {
                let at = n.fetch_add(1, Ordering::SeqCst) + 1;
                p.fetch_max(at, Ordering::SeqCst);
                tokio::time::sleep(Duration::from_millis(30)).await;
                n.fetch_sub(1, Ordering::SeqCst);
                RunState::Failed("unreachable".into())
            }
        };
        let (seen, sink) = recorder();
        let (_tx, stop) = watch::channel(());
        let hosts = ids(13);
        run_all(hosts.clone(), stop, sink, one).await;
        assert_eq!(peak.load(Ordering::SeqCst), PARALLEL);
        let f = finals(&seen);
        assert!(hosts
            .iter()
            .all(|h| f[h] == RunState::Failed("unreachable".into())));
        // Every host was queued before any connected.
        let ev = guard(&seen);
        assert!(ev[..13].iter().all(|e| e.state == RunState::Queued));
        assert_eq!(
            ev.iter()
                .filter(|e| e.state == RunState::Connecting)
                .count(),
            13
        );
    }

    #[tokio::test]
    async fn cancel_fails_unfinished_hosts() {
        let one = |_h: String, _s: Sink<RunEvent>| async {
            tokio::time::sleep(Duration::from_secs(30)).await;
            RunState::Failed("never".into())
        };
        let (seen, sink) = recorder();
        let (tx, stop) = watch::channel(());
        let task = tokio::spawn(run_all(ids(6), stop, sink, one));
        until("connecting", || {
            guard(&seen)
                .iter()
                .filter(|e| e.state == RunState::Connecting)
                .count()
                == PARALLEL
        })
        .await;
        drop(tx);
        task.await.unwrap();
        let f = finals(&seen);
        assert_eq!(f.len(), 6);
        assert!(f
            .values()
            .all(|s| *s == RunState::Failed("Cancelled".into())));
    }

    #[tokio::test]
    async fn a_panicking_host_fails_alone() {
        let one = |h: String, _s: Sink<RunEvent>| async move {
            assert!(h != "boom", "a bug in one host's work");
            RunState::Failed("fine".into())
        };
        let (seen, sink) = recorder();
        let (_tx, stop) = watch::channel(());
        run_all(vec!["boom".into(), "ok".into()], stop, sink, one).await;
        let f = finals(&seen);
        assert_eq!(f["boom"], RunState::Failed("internal error".into()));
        assert_eq!(f["ok"], RunState::Failed("fine".into()));
    }

    #[tokio::test]
    async fn arguments_are_checked() {
        let (_d, s) = unlocked().await;
        let s = Arc::new(s);
        let rec: Arc<dyn Emitter> = Arc::new(Recorder(Default::default()));
        let bad = |h: Vec<String>, c: &str| {
            let (_, sink) = recorder();
            s.run_on_hosts(rec.clone(), h, c.into(), sink)
                .unwrap_err()
                .kind
        };
        let one = ids(1);
        assert_eq!(bad(vec![], "true"), "InvalidInput");
        assert_eq!(bad(ids(201), "true"), "InvalidInput");
        assert_eq!(bad(vec!["nope".into()], "true"), "InvalidInput");
        assert_eq!(
            bad(vec![one[0].clone(), one[0].clone()], "true"),
            "InvalidInput"
        );
        assert_eq!(bad(one.clone(), ""), "InvalidInput");
        assert_eq!(bad(one.clone(), "a\0b"), "InvalidInput");
        assert_eq!(
            bad(one.clone(), &"x".repeat(COMMAND_MAX + 1)),
            "InvalidInput"
        );
        assert_eq!(s.cancel_run("nope").unwrap_err().kind, "NotFound");
        s.lock().await.unwrap();
        assert_eq!(bad(one, "true"), "Locked");
    }

    /// Answers host keys AcceptAndSave and refuses every other prompt.
    struct KeysOnly(crate::state::Pending);

    impl Emitter for KeysOnly {
        fn prompt(&self, req: &crate::commands::prompt::PromptRequest) {
            use crate::commands::prompt::{Answer, PromptKind};
            let tx = guard(&self.0).waiting.remove(&req.prompt_id);
            if let (PromptKind::HostKey { .. }, Some(tx)) = (&req.kind, tx) {
                let _ = tx.send(Answer::HostKey(
                    hopkeel_core::ssh::HostKeyDecision::AcceptAndSave,
                ));
            }
        }
    }

    pub(crate) fn form(
        label: &str,
        hostname: &str,
        port: u16,
        identity: &str,
        jump: Option<Vec<String>>,
    ) -> HostForm {
        HostForm {
            vault_id: None,
            id: None,
            label: label.into(),
            hostname: hostname.into(),
            port: Some(port),
            username: None,
            folder: vec![],
            identity: Some(identity.into()),
            no_identity: false,
            proxy: None,
            no_proxy: false,
            no_startup_snippet: false,
            jump,
            env: Default::default(),
            startup_snippet: None,
            tags: vec![],
            terminal: None,
            detect_os: None,
            agent_forward: None,
            startup_seen: None,
        }
    }

    /// The identity `direct_host` made (the fixture key, user `test`).
    fn key_identity(s: &AppState, direct: &str) -> String {
        s.get_host(direct.into()).unwrap().identity.unwrap()
    }

    #[tokio::test]
    async fn runs_on_three_hosts() {
        if !live() {
            return;
        }
        let (_d, s) = unlocked().await;
        let s = Arc::new(s);
        let direct = direct_host(&s).await;
        let ident = key_identity(&s, &direct);
        let b1 = s
            .save_host(form("bastion1", "127.0.0.1", 2202, &ident, None).in_vault(&s))
            .unwrap();
        let b2 = s
            .save_host(
                form("bastion2", "bastion2", 22, &ident, Some(vec![b1.clone()])).in_vault(&s),
            )
            .unwrap();
        let target = s
            .save_host(
                form("target", "target", 22, &ident, Some(vec![b1.clone(), b2])).in_vault(&s),
            )
            .unwrap();
        let auto = Arc::new(AutoAnswer {
            pending: s.prompts.clone(),
            host_key_prompts: Default::default(),
        });
        let (seen, sink) = recorder();
        let hosts = vec![direct.clone(), b1.clone(), target.clone()];
        s.run_on_hosts(auto, hosts.clone(), "hostname".into(), sink)
            .unwrap();
        all_ended(&seen, 3).await;
        let f = finals(&seen);
        for (h, name) in [(direct, "direct"), (b1, "bastion1"), (target, "target")] {
            assert_eq!(
                f[&h],
                RunState::Done {
                    exit: Some(0),
                    signal: None,
                    output: format!("{name}\n"),
                    truncated: false
                }
            );
        }
        until("run removed", || guard(&s.runs).is_empty()).await;
    }

    #[tokio::test]
    async fn partial_failure_reports_per_host() {
        if !live() {
            return;
        }
        let (_d, s) = unlocked().await;
        let s = Arc::new(s);
        let direct = direct_host(&s).await;
        let ident = key_identity(&s, &direct);
        let closed = s
            .save_host(form("closed", "127.0.0.1", 1, &ident, None).in_vault(&s))
            .unwrap();
        let wrong = s
            .save_identity(IdentityForm {
                vault_id: pid(&s),
                id: None,
                label: "Wrong".into(),
                username: "test".into(),
                auth_type: AuthType::Password,
                password: Some("not the password".into()),
                key_id: None,
            })
            .unwrap();
        let rejected = s
            .save_host(form("rejected", "127.0.0.1", 2202, &wrong, None).in_vault(&s))
            .unwrap();
        let (seen, sink) = recorder();
        s.run_on_hosts(
            Arc::new(KeysOnly(s.prompts.clone())),
            vec![closed.clone(), direct.clone(), rejected.clone()],
            "echo ok; exit 7".into(),
            sink,
        )
        .unwrap();
        all_ended(&seen, 3).await;
        let f = finals(&seen);
        assert_eq!(
            f[&direct],
            RunState::Done {
                exit: Some(7),
                signal: None,
                output: "ok\n".into(),
                truncated: false
            }
        );
        assert!(
            matches!(&f[&closed], RunState::Failed(_)),
            "{:?}",
            f[&closed]
        );
        assert!(
            matches!(&f[&rejected], RunState::Failed(_)),
            "{:?}",
            f[&rejected]
        );
    }

    #[tokio::test]
    async fn output_truncated_at_1mib() {
        if !live() {
            return;
        }
        let (_d, s) = unlocked().await;
        let s = Arc::new(s);
        let direct = direct_host(&s).await;
        let auto = Arc::new(AutoAnswer {
            pending: s.prompts.clone(),
            host_key_prompts: Default::default(),
        });
        let (seen, sink) = recorder();
        s.run_on_hosts(
            auto,
            vec![direct.clone()],
            "head -c 3000000 /dev/zero | tr '\\0' a".into(),
            sink,
        )
        .unwrap();
        all_ended(&seen, 1).await;
        let RunState::Done {
            exit,
            output,
            truncated,
            ..
        } = finals(&seen).remove(&direct).unwrap()
        else {
            panic!("{:#?}", guard(&seen))
        };
        assert!(truncated);
        assert_eq!(exit, None);
        assert_eq!(output.len(), OUTPUT_MAX);
    }

    /// Review Focus 4: the connection drops mid-command. The host fails; it is never shown as finished.
    #[tokio::test]
    async fn lost_connection_fails_the_host() {
        if !live() {
            return;
        }
        let (_d, s) = unlocked().await;
        let s = Arc::new(s);
        let relay = crate::commands::sftp::tests::Relay::start().await;
        let h = crate::commands::session::tests::direct_host_at(&s, relay.port).await;
        let auto = Arc::new(AutoAnswer {
            pending: s.prompts.clone(),
            host_key_prompts: Default::default(),
        });
        let (seen, sink) = recorder();
        s.run_on_hosts(
            auto,
            vec![h.clone()],
            "sleep 2; echo more; sleep 30".into(),
            sink,
        )
        .unwrap();
        until("running", || {
            matches!(finals(&seen).get(&h), Some(RunState::Running { .. }))
        })
        .await;
        // Past the exec request, inside the first sleep; "more" is then the next traffic, and the
        // relay drops both sockets on it.
        tokio::time::sleep(Duration::from_millis(700)).await;
        relay.arm(0);
        all_ended(&seen, 1).await;
        assert_eq!(
            finals(&seen)[&h],
            RunState::Failed("connection lost".into())
        );
    }

    #[tokio::test]
    async fn lock_cancels_a_run() {
        if !live() {
            return;
        }
        let (_d, s) = unlocked().await;
        let s = Arc::new(s);
        let direct = direct_host(&s).await;
        let auto = Arc::new(AutoAnswer {
            pending: s.prompts.clone(),
            host_key_prompts: Default::default(),
        });
        let (seen, sink) = recorder();
        s.run_on_hosts(auto, vec![direct.clone()], "sleep 30".into(), sink)
            .unwrap();
        until("running", || {
            matches!(finals(&seen).get(&direct), Some(RunState::Running { .. }))
        })
        .await;
        s.lock().await.unwrap();
        all_ended(&seen, 1).await;
        assert_eq!(finals(&seen)[&direct], RunState::Failed("Cancelled".into()));
        assert!(guard(&s.runs).is_empty());
    }
}
