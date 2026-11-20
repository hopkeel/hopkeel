//! Interactive shell on a pty.
use std::collections::{BTreeMap, VecDeque};
use std::sync::Arc;
use std::time::Duration;

use bytes::Bytes;
use russh::client::Msg;
use russh::{ChannelMsg, ChannelReadHalf, ChannelWriteHalf};
use secrecy::{ExposeSecret, SecretString};
use tokio::sync::mpsc;

use super::connection::Connection;
use crate::error::{CoreError, Result};

#[derive(Debug, Clone)]
pub struct PtyRequest {
    pub cols: u16,
    pub rows: u16,
    pub term: String,
    /// Plain and unsealed variables alike: a sealed value is a secret here (P94), and `Debug` redacts them all.
    pub env: BTreeMap<String, SecretString>,
    /// Ask the server to open agent channels back to us (the resolved host's `agent_forward`).
    pub agent_forward: bool,
}

/// In channel order; `Exit` (if any) always precedes the final `Closed`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ShellEvent {
    Data(Bytes),
    /// `None` when the remote process died from a signal.
    Exit(Option<u32>),
    /// `Some(reason)` when the connection was lost rather than the channel closed.
    Closed(Option<CloseReason>),
    /// Local terminal only: the foreground program's name, or `None` back at the shell. Sent only
    /// on change, already sanitised and capped. An SSH shell never sends it.
    Foreground(Option<String>),
}

/// Why a shell ended other than its channel closing. Never secret.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CloseReason {
    pub reason: String,
    /// The hop whose loss ended it (first hop 0); `None` when no hop is to blame.
    pub hop: Option<usize>,
}

pub struct ShellChannel {
    pub events: mpsc::Receiver<ShellEvent>,
    writer: Arc<ChannelWriteHalf<Msg>>,
}

impl ShellChannel {
    pub async fn write(&self, data: &[u8]) -> Result<()> {
        Ok(self.writer.data(data).await?)
    }

    pub async fn resize(&self, cols: u16, rows: u16) -> Result<()> {
        Ok(self
            .writer
            .window_change(cols.into(), rows.into(), 0, 0)
            .await?)
    }

    pub async fn close(&self) -> Result<()> {
        Ok(self.writer.close().await?)
    }
}

impl Connection {
    pub async fn open_shell(&self, pty: PtyRequest) -> Result<ShellChannel> {
        let mut ch = self.handle.channel_open_session().await?;
        ch.request_pty(true, &pty.term, pty.cols.into(), pty.rows.into(), 0, 0, &[])
            .await?;
        // Asked for only on a connection that was dialled for forwarding (see `Hop::agent_forward`).
        if pty.agent_forward && self.agent.is_allowed() {
            ch.agent_forward(false).await?;
        }
        // No reply wanted: servers commonly refuse env vars, which is fine.
        for (k, v) in &pty.env {
            ch.set_env(false, k, v.expose_secret()).await?;
        }
        ch.request_shell(true).await?;
        // Wait for the pty and shell replies, keeping anything else that arrives first.
        let mut early = vec![];
        let mut replies = 0;
        while replies < 2 {
            match ch.wait().await {
                Some(ChannelMsg::Success) => replies += 1,
                Some(ChannelMsg::Failure) => {
                    return Err(CoreError::Ssh("server refused the pty or shell".into()))
                }
                Some(m) => early.push(m),
                None => return Err(CoreError::Ssh("channel closed during shell setup".into())),
            }
        }
        let (read, writer) = ch.split();
        let writer = Arc::new(writer);
        let (tx, events) = mpsc::channel(64);
        let lost = Lost {
            label: self.label.clone(),
            parent: self.parent.clone(),
        };
        tokio::spawn(pump(early, read, writer.clone(), tx, lost));
        Ok(ShellChannel { events, writer })
    }
}

impl Connection {
    /// Runs `cmd` on its own exec channel (never the user's shell) and returns its stdout.
    /// Errors on a refused channel or exec, a missing or non-zero exit status, more than
    /// `max_bytes` of stdout, or `limit` passing; the channel is closed on every path.
    pub async fn exec_capture(
        &self,
        cmd: &str,
        max_bytes: usize,
        limit: Duration,
    ) -> Result<Vec<u8>> {
        let r = self.exec(cmd, max_bytes, limit, Mode::Capture).await?;
        match r.exit {
            Some(0) => Ok(r.output),
            Some(n) => Err(CoreError::Ssh(format!("exit status {n}"))),
            None => Err(CoreError::Ssh("no exit status".into())),
        }
    }

    /// Runs a user's command on its own exec channel for a multi-host run: stdin closed at once,
    /// stdout and stderr together, any exit status or signal kept, and output past `max_bytes` cut
    /// there (`truncated`, the channel closed) rather than an error. Errors on a refused channel or
    /// exec, `limit` passing, or the channel ending with neither status nor signal ("connection lost").
    pub async fn exec_run(
        &self,
        cmd: &str,
        max_bytes: usize,
        limit: Duration,
    ) -> Result<ExecOutput> {
        self.exec(cmd, max_bytes, limit, Mode::Run).await
    }

    async fn exec(&self, cmd: &str, max: usize, limit: Duration, mode: Mode) -> Result<ExecOutput> {
        let deadline = tokio::time::Instant::now() + limit;
        let ch = tokio::time::timeout_at(deadline, self.handle.channel_open_session())
            .await
            .map_err(|_| CoreError::Timeout)??;
        let (read, writer) = ch.split();
        let mut ch = CloseOnDrop {
            read: Some(read),
            writer: Some(writer),
        };
        let r = match (&mut ch.read, &ch.writer) {
            (Some(read), Some(writer)) => {
                tokio::time::timeout_at(deadline, capture(read, writer, cmd, max, mode))
                    .await
                    .unwrap_or(Err(CoreError::Timeout))
            }
            _ => Err(CoreError::Internal("exec channel halves missing".into())),
        };
        if r.as_ref().is_ok_and(|o| !o.truncated) {
            // The server already closed the channel.
            ch.writer = None;
        }
        r
    }
}

/// What `exec_run` brings back: the command's output and how it ended.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExecOutput {
    /// Stdout and stderr in arrival order, at most `max_bytes`.
    pub output: Vec<u8>,
    /// The exit status; `None` when it died from a signal or the output was cut.
    pub exit: Option<u32>,
    /// The signal that ended it ("TERM"), if one did.
    pub signal: Option<String>,
    /// More output came than `max_bytes`; the channel was closed there.
    pub truncated: bool,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Mode {
    /// Stdout only; more than the cap is an error.
    Capture,
    /// Stdout and stderr; more than the cap cuts the output.
    Run,
}

/// Closes an exec channel however `exec_capture` ends: an error, or its future dropped mid-flight
/// (a cancelled probe). The close is spawned, so dropping never blocks.
struct CloseOnDrop {
    read: Option<ChannelReadHalf>,
    writer: Option<ChannelWriteHalf<Msg>>,
}

impl Drop for CloseOnDrop {
    fn drop(&mut self) {
        // Read half first: russh must never wait on an undrained channel while `close` waits on russh.
        drop(self.read.take());
        if let (Some(w), Ok(rt)) = (self.writer.take(), tokio::runtime::Handle::try_current()) {
            rt.spawn(async move {
                let _ = tokio::time::timeout(PROBE, w.close()).await;
            });
        }
    }
}

async fn capture(
    read: &mut ChannelReadHalf,
    writer: &ChannelWriteHalf<Msg>,
    cmd: &str,
    max: usize,
    mode: Mode,
) -> Result<ExecOutput> {
    writer.exec(true, cmd).await?;
    if mode == Mode::Run {
        // Nothing is typed into a run: a command reading stdin ends at once instead of holding its slot.
        writer.eof().await?;
    }
    let mut output = vec![];
    let (mut exit, mut signal) = (None, None);
    // Exit status may follow EOF: read until the channel closes.
    while let Some(msg) = read.wait().await {
        let data = match msg {
            ChannelMsg::Failure => return Err(CoreError::Ssh("server refused exec".into())),
            ChannelMsg::Data { data } => data,
            ChannelMsg::ExtendedData { data, ext: 1 } if mode == Mode::Run => data,
            ChannelMsg::ExitStatus { exit_status } => {
                exit = Some(exit_status);
                continue;
            }
            ChannelMsg::ExitSignal { signal_name, .. } => {
                signal = Some(match signal_name {
                    russh::Sig::Custom(c) => c,
                    // The variant's name is the signal's ("TERM").
                    other => format!("{other:?}"),
                });
                continue;
            }
            ChannelMsg::Close => break,
            _ => continue,
        };
        if output.len() + data.len() > max {
            if mode == Mode::Capture {
                return Err(CoreError::Ssh(format!("output over {max} bytes")));
            }
            let room = max - output.len();
            output.extend_from_slice(&data[..room]);
            return Ok(ExecOutput {
                output,
                exit: None,
                signal: None,
                truncated: true,
            });
        }
        output.extend_from_slice(&data);
    }
    // The channel ended (closed, or the connection went) before the command reported how it ended.
    if mode == Mode::Run && exit.is_none() && signal.is_none() {
        return Err(CoreError::Ssh("connection lost".into()));
    }
    Ok(ExecOutput {
        output,
        exit,
        signal,
        truncated: false,
    })
}

/// Output a consumer may leave unread before its shell is closed.
const OUTPUT_CAP: usize = 64 * 1024 * 1024;
/// How long a lost session waits for its parent hop to report closed too.
const CAUSE_GRACE: Duration = Duration::from_secs(1);
/// How long each live-looking ancestor gets to answer a probe.
const PROBE: Duration = Duration::from_secs(5);

/// Names the hop whose loss ended a session.
struct Lost {
    label: String,
    parent: Option<Arc<Connection>>,
}

impl Lost {
    /// The hop nearest the client that is down; this hop if none of its ancestors is.
    /// Ancestors that still look open are probed: on a silent drop every hop's keepalive
    /// counts inner traffic as liveness, so a descendant can time out before the dead hop.
    /// A hop's index is its depth: the first hop has no parent.
    async fn reason(self) -> CloseReason {
        if let Some(p) = &self.parent {
            // A parent's teardown can lag its child's EOF slightly.
            let _ = tokio::time::timeout(CAUSE_GRACE, p.closed()).await;
        }
        let mut ancestors = vec![];
        let mut hop = self.parent;
        while let Some(c) = hop {
            hop = c.parent.clone();
            ancestors.push(c);
        }
        let lost = |hop: usize, label: &str| CloseReason {
            reason: format!("hop {label} disconnected"),
            hop: Some(hop),
        };
        for (i, c) in ancestors.iter().rev().enumerate() {
            if c.is_closed() || !c.answers(PROBE).await {
                return lost(i, &c.label);
            }
        }
        lost(ancestors.len(), &self.label)
    }
}

fn to_event(msg: ChannelMsg) -> Option<ShellEvent> {
    match msg {
        ChannelMsg::Data { data } | ChannelMsg::ExtendedData { data, .. } => {
            Some(ShellEvent::Data(data))
        }
        ChannelMsg::ExitStatus { exit_status } => Some(ShellEvent::Exit(Some(exit_status))),
        ChannelMsg::ExitSignal { .. } => Some(ShellEvent::Exit(None)),
        ChannelMsg::Close => Some(ShellEvent::Closed(None)),
        _ => None,
    }
}

fn size(ev: &ShellEvent) -> usize {
    match ev {
        ShellEvent::Data(b) => b.len(),
        _ => 0,
    }
}

/// Forwards channel messages as events. The channel is always drained, even when the
/// consumer stops reading, because russh's session loop waits on this channel and a stall
/// would freeze every other channel on the (possibly shared) connection, keepalive included.
/// Unread output is queued instead; past `OUTPUT_CAP` bytes the shell is closed with
/// `Closed(Some("output buffer overflow"))` rather than dropping data silently.
/// EOF is not the end, since exit-status may follow it.
async fn pump(
    early: Vec<ChannelMsg>,
    read: ChannelReadHalf,
    writer: Arc<ChannelWriteHalf<Msg>>,
    tx: mpsc::Sender<ShellEvent>,
    lost: Lost,
) {
    let mut queue: VecDeque<ShellEvent> = early.into_iter().filter_map(to_event).collect();
    let mut queued: usize = queue.iter().map(size).sum();
    let mut lost = Some(lost);
    // `None` once the final `Closed` is queued.
    let mut read = Some(read);
    if queue.iter().any(|e| matches!(e, ShellEvent::Closed(_))) {
        read = None;
    }
    loop {
        tokio::select! {
            permit = tx.reserve(), if !queue.is_empty() => {
                let Ok(permit) = permit else { return };
                #[expect(clippy::expect_used, reason = "select guard: queue non-empty")]
                let ev = queue.pop_front().expect("queue is not empty");
                queued -= size(&ev);
                let last = matches!(ev, ShellEvent::Closed(_));
                permit.send(ev);
                if last {
                    return;
                }
            }
            msg = async {
                #[expect(clippy::expect_used, reason = "the branch is only polled while `read` is Some")]
                let read = read.as_mut().expect("guarded");
                read.wait().await
            }, if read.is_some() => {
                let ev = match msg {
                    Some(m) => match to_event(m) {
                        Some(ev) => ev,
                        None => continue,
                    },
                    None => {
                        #[expect(
                            clippy::expect_used,
                            reason = "the channel ends once: this arm queues Closed and sets `read` to None"
                        )]
                        let lost = lost.take().expect("lost once");
                        ShellEvent::Closed(Some(lost.reason().await))
                    }
                };
                if matches!(ev, ShellEvent::Closed(_)) {
                    read = None;
                }
                queued += size(&ev);
                queue.push_back(ev);
                if queued > OUTPUT_CAP && read.is_some() {
                    read = None;
                    let _ = writer.close().await;
                    queue.push_back(ShellEvent::Closed(Some(CloseReason {
                        reason: "output buffer overflow".into(),
                        hop: None,
                    })));
                }
            }
            // Consumer gone: close the channel so it stops holding the session open.
            _ = tx.closed() => {
                // Drop the read half first: the session must never wait on it while
                // `close` waits on the session.
                drop(read.take());
                let _ = writer.close().await;
                return;
            }
            else => return,
        }
    }
}
