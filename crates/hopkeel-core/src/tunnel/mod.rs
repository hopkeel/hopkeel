//! Port forwards over one SSH connection: local, remote and dynamic (SOCKS5).
//!
//! Each tunnel is one task owning the listener (or the remote-forward feed) and a `JoinSet` of
//! its in-flight pairs. Aborting that task drops the listener and aborts every pair, which closes
//! their channels: that is all `stop` (and `Drop`) has to do locally.
use std::io;
use std::pin::Pin;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;
use std::task::{Context, Poll};
use std::time::Duration;

use russh::client::Msg;
use russh::Channel;
use tokio::io::{copy_bidirectional, AsyncRead, AsyncWrite, ReadBuf};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::mpsc;
use tokio::task::{JoinHandle, JoinSet};
use tokio::time::{interval, timeout, MissedTickBehavior};

use crate::error::{CoreError, Result};
use crate::model::TunnelKind;
use crate::net::socks;
use crate::ssh::Connection;

/// How long a new pair may take to reach its target (SSH channel open, SOCKS handshake, dial).
const SETUP: Duration = Duration::from_secs(15);
/// Queue of forwarded channels waiting for the tunnel task; more are refused.
const BACKLOG: usize = 64;

/// What to forward.
#[derive(Debug, Clone)]
pub struct TunnelSpec {
    /// Local, remote or dynamic (SOCKS5).
    pub kind: TunnelKind,
    /// Where to listen: on this machine (local, dynamic) or on the server (remote).
    pub bind_addr: String,
    /// Port to listen on; 0 lets the OS (or server) pick, reported in `Up`.
    pub bind_port: u16,
    /// Local: reached from the server's side. Remote: reached from this machine. Unused for dynamic.
    pub target_host: Option<String>,
    /// Port on `target_host`.
    pub target_port: Option<u16>,
}

/// What a running tunnel reports.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TunnelEvent {
    /// Listening (or the server accepted the forward).
    Up {
        /// The port actually listening, also when 0 was asked for.
        bound_port: u16,
    },
    /// Bytes since the last event: `up` local to SSH, `down` SSH to local. At most one a second.
    Traffic {
        /// Bytes from the local side towards SSH.
        up: u64,
        /// Bytes from SSH towards the local side.
        down: u64,
    },
    /// A pair failed to reach its target, or accepting failed; at most one a second.
    Error(String),
    /// `None` after `stop`; the reason otherwise.
    Closed(Option<String>),
}

/// A started tunnel. `stop` ends it; dropping it without `stop` also aborts the listener and
/// every open pair (and cancels a remote forward in the background), but sends no `Closed`.
pub struct RunningTunnel {
    task: Option<JoinHandle<()>>,
    /// Remote only: what to cancel on the server.
    remote: Option<(Arc<Connection>, String, u32)>,
    events: mpsc::Sender<TunnelEvent>,
}

impl RunningTunnel {
    /// Closes the listener (or cancels the remote forward) and every open pair, then reports
    /// `Closed(None)` unless the tunnel had already ended on its own.
    pub async fn stop(mut self) {
        let mut ended = true;
        if let Some(t) = self.task.take() {
            ended = t.is_finished();
            t.abort();
            let _ = t.await;
        }
        if let Some((c, addr, port)) = self.remote.take() {
            if !c.is_closed() {
                let _ = timeout(SETUP, c.handle.cancel_tcpip_forward(addr, port)).await;
            }
        }
        if !ended {
            let _ = self.events.send(TunnelEvent::Closed(None)).await;
        }
    }
}

impl Drop for RunningTunnel {
    fn drop(&mut self) {
        if let Some(t) = self.task.take() {
            t.abort();
        }
        if let Some((c, addr, port)) = self.remote.take() {
            if let Ok(rt) = tokio::runtime::Handle::try_current() {
                rt.spawn(async move {
                    let _ = c.handle.cancel_tcpip_forward(addr, port).await;
                });
            }
        }
    }
}

#[derive(Default)]
struct Counters {
    up: AtomicU64,
    down: AtomicU64,
}

/// Counts the bytes crossing a local socket: reads are `up`, writes are `down`.
struct Counted {
    inner: TcpStream,
    c: Arc<Counters>,
}

impl AsyncRead for Counted {
    fn poll_read(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &mut ReadBuf<'_>,
    ) -> Poll<io::Result<()>> {
        let before = buf.filled().len();
        let r = Pin::new(&mut self.inner).poll_read(cx, buf);
        let n = buf.filled().len() - before;
        self.c.up.fetch_add(n as u64, Ordering::Relaxed);
        r
    }
}

impl AsyncWrite for Counted {
    fn poll_write(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        data: &[u8],
    ) -> Poll<io::Result<usize>> {
        let r = Pin::new(&mut self.inner).poll_write(cx, data);
        if let Poll::Ready(Ok(n)) = r {
            self.c.down.fetch_add(n as u64, Ordering::Relaxed);
        }
        r
    }
    fn poll_flush(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        Pin::new(&mut self.inner).poll_flush(cx)
    }
    fn poll_shutdown(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        Pin::new(&mut self.inner).poll_shutdown(cx)
    }
}

/// Copies both ways until either side closes; the end of a pair is usually a reset.
async fn pump(tcp: TcpStream, ch: Channel<Msg>, c: Arc<Counters>) {
    let mut local = Counted { inner: tcp, c };
    let mut remote = ch.into_stream();
    let _ = copy_bidirectional(&mut local, &mut remote).await;
}

/// Sends at most one `Traffic` per tick, and only when something moved.
struct Meter {
    c: Arc<Counters>,
    sent: (u64, u64),
    events: mpsc::Sender<TunnelEvent>,
}

impl Meter {
    fn flush(&mut self) {
        let now = (
            self.c.up.load(Ordering::Relaxed),
            self.c.down.load(Ordering::Relaxed),
        );
        if now == self.sent {
            return;
        }
        let ev = TunnelEvent::Traffic {
            up: now.0 - self.sent.0,
            down: now.1 - self.sent.1,
        };
        // A full queue keeps the delta for the next tick.
        if self.events.try_send(ev).is_ok() {
            self.sent = now;
        }
    }
}

/// Coalesces per-pair failures into at most one `Error` event a second.
struct Reporter {
    events: mpsc::Sender<TunnelEvent>,
    last: std::sync::Mutex<Option<tokio::time::Instant>>,
}

impl Reporter {
    fn report(&self, msg: String) {
        let mut last = self.last.lock().unwrap_or_else(|e| e.into_inner());
        let now = tokio::time::Instant::now();
        if last.is_some_and(|t| now.duration_since(t) < Duration::from_secs(1)) {
            return;
        }
        if self.events.try_send(TunnelEvent::Error(msg)).is_ok() {
            *last = Some(now);
        }
    }
}

fn ticker() -> tokio::time::Interval {
    let mut t = interval(Duration::from_secs(1));
    t.set_missed_tick_behavior(MissedTickBehavior::Delay);
    t
}

/// `localhost` may resolve to `::1` first and bind only that; the user means IPv4 loopback.
fn bind_host(addr: &str) -> &str {
    if addr.eq_ignore_ascii_case("localhost") {
        "127.0.0.1"
    } else {
        addr
    }
}

fn io_err(what: String, e: io::Error) -> CoreError {
    CoreError::Io(io::Error::new(e.kind(), format!("{what}: {e}")))
}

/// Starts `spec` on `conn`. Returns once the listener is bound (local, dynamic) or the server
/// has accepted the forward (remote). The tunnel keeps `conn` alive; if the session ends first
/// it reports `Closed(Some("connection lost"))`.
///
/// Cancel-safe: the `RunningTunnel` guard exists before the first await that follows a
/// listener or server forward, so dropping this future tears them down. A remote forward on a
/// fixed port is cancelled even when dropped mid `tcpip_forward`; with port 0 the port is only
/// known from the reply, so a drop in that window leaks the server's forward.
pub async fn start(
    conn: Arc<Connection>,
    spec: TunnelSpec,
    events: mpsc::Sender<TunnelEvent>,
) -> Result<RunningTunnel> {
    let target = || match (&spec.target_host, spec.target_port) {
        (Some(h), Some(p)) => Ok((h.clone(), p)),
        _ => Err(CoreError::Parse(
            "this tunnel needs a target host and port".into(),
        )),
    };
    let counters = Arc::new(Counters::default());
    let meter = Meter {
        c: counters.clone(),
        sent: (0, 0),
        events: events.clone(),
    };
    let report = Arc::new(Reporter {
        events: events.clone(),
        last: Default::default(),
    });
    let addr = format!("{}:{}", spec.bind_addr, spec.bind_port);
    let mut rt = RunningTunnel {
        task: None,
        remote: None,
        events: events.clone(),
    };
    let bound = match spec.kind {
        TunnelKind::Local | TunnelKind::Dynamic => {
            let dynamic = spec.kind == TunnelKind::Dynamic;
            let target = if dynamic { None } else { Some(target()?) };
            let listener = TcpListener::bind((bind_host(&spec.bind_addr), spec.bind_port))
                .await
                .map_err(|e| io_err(format!("cannot listen on {addr}"), e))?;
            let bound = listener.local_addr()?.port();
            let listen_addr = format!("{}:{bound}", spec.bind_addr);
            rt.task = Some(tokio::spawn(listen(
                conn,
                listener,
                listen_addr,
                target,
                counters,
                meter,
                events.clone(),
                report,
            )));
            bound
        }
        TunnelKind::Remote => {
            let target = target()?;
            let asked = u32::from(spec.bind_port);
            let taken =
                || CoreError::Conflict(format!("{addr} already forwarded on this connection"));
            // Before asking the server: a duplicate must not reach it, or a later cancel
            // could take down the live forward.
            if asked != 0
                && conn
                    .forwards
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .contains_key(&asked)
            {
                return Err(taken());
            }
            // Port known up front: arm the cancel before the await, so a dropped future still
            // cancels (the cancel queues behind the request on the same session sender).
            if asked != 0 {
                rt.remote = Some((conn.clone(), spec.bind_addr.clone(), asked));
            }
            let got = match conn
                .handle
                .tcpip_forward(spec.bind_addr.clone(), asked)
                .await
            {
                Ok(p) => p,
                Err(e) => {
                    // Refused: nothing of ours to cancel.
                    rt.remote = None;
                    return Err(CoreError::Ssh(format!(
                        "server refused to listen on {addr}: {e}"
                    )));
                }
            };
            let port = if asked == 0 { got } else { asked };
            // Port 0 only learns its port here; a future dropped mid-request leaks that forward
            // (unknowable until the reply).
            rt.remote = Some((conn.clone(), spec.bind_addr.clone(), port));
            let bound = u16::try_from(port)
                .map_err(|_| CoreError::Ssh(format!("server reported port {port} for {addr}")))?;
            let (tx, rx) = mpsc::channel(BACKLOG);
            {
                let mut reg = conn.forwards.lock().unwrap_or_else(|e| e.into_inner());
                if reg.contains_key(&port) {
                    return Err(taken());
                }
                reg.insert(port, tx.clone());
            }
            // Built before the spawn so it is dropped (and unregisters) even if the task
            // is aborted before its first poll.
            let guard = Unregister(conn.clone(), port, tx);
            rt.task = Some(tokio::spawn(accept_remote(
                conn, guard, rx, target, counters, meter, report,
            )));
            bound
        }
    };
    let _ = events.send(TunnelEvent::Up { bound_port: bound }).await;
    Ok(rt)
}

/// Removes this tunnel's registry entry (and only that one) however its task ends, abort included.
struct Unregister(Arc<Connection>, u32, mpsc::Sender<Channel<Msg>>);

impl Drop for Unregister {
    fn drop(&mut self) {
        let mut reg = self.0.forwards.lock().unwrap_or_else(|e| e.into_inner());
        if reg.get(&self.1).is_some_and(|t| t.same_channel(&self.2)) {
            reg.remove(&self.1);
        }
    }
}

async fn lost(events: &mpsc::Sender<TunnelEvent>) {
    let _ = events
        .send(TunnelEvent::Closed(Some("connection lost".into())))
        .await;
}

/// Local and dynamic: accept sockets, one pair task each.
#[expect(
    clippy::too_many_arguments,
    reason = "the task's owned state, passed once"
)]
async fn listen(
    conn: Arc<Connection>,
    listener: TcpListener,
    listen_addr: String,
    target: Option<(String, u16)>,
    counters: Arc<Counters>,
    mut meter: Meter,
    events: mpsc::Sender<TunnelEvent>,
    report: Arc<Reporter>,
) {
    let mut pairs = JoinSet::new();
    let mut tick = ticker();
    loop {
        tokio::select! {
            a = listener.accept() => match a {
                Ok((tcp, peer)) => {
                    let _ = tcp.set_nodelay(true);
                    let (conn, target, c, r) = (conn.clone(), target.clone(), counters.clone(), report.clone());
                    pairs.spawn(open_pair(conn, tcp, peer, target, c, r));
                }
                Err(e) => {
                    report.report(format!("cannot accept on {listen_addr}: {e}"));
                    tokio::time::sleep(Duration::from_millis(200)).await;
                }
            },
            _ = tick.tick() => meter.flush(),
            _ = conn.closed() => return lost(&events).await,
            Some(_) = pairs.join_next(), if !pairs.is_empty() => {}
        }
    }
}

/// One accepted socket: SOCKS-negotiate (dynamic) or take the fixed target (local), open the
/// `direct-tcpip` channel, then pump. Failures are reported, naming the target.
async fn open_pair(
    conn: Arc<Connection>,
    mut tcp: TcpStream,
    peer: std::net::SocketAddr,
    target: Option<(String, u16)>,
    c: Arc<Counters>,
    report: Arc<Reporter>,
) {
    let (ip, port) = (peer.ip().to_string(), u32::from(peer.port()));
    let open = |h: String, p: u16| {
        let (conn, ip, report) = (conn.clone(), ip.clone(), report.clone());
        async move {
            let r = timeout(
                SETUP,
                conn.handle
                    .channel_open_direct_tcpip(h.clone(), u32::from(p), ip, port),
            )
            .await;
            match r {
                Ok(Ok(ch)) => Ok(ch),
                Ok(Err(e)) => {
                    report.report(format!("cannot reach {h}:{p}: {e}"));
                    Err(())
                }
                Err(_) => {
                    report.report(format!("cannot reach {h}:{p}: timed out"));
                    Err(())
                }
            }
        }
    };
    let ch = match target {
        Some((h, p)) => open(h, p).await.ok(),
        // Handshake plus the inner open, each bounded by SETUP: the open's own timeout must
        // fire first so its "timed out" is reported.
        None => match timeout(SETUP * 2, socks::serve(&mut tcp, open)).await {
            Ok(Ok(Some(ch))) => Some(ch),
            _ => None,
        },
    };
    if let Some(ch) = ch {
        pump(tcp, ch, c).await;
    }
}

/// Remote: each forwarded channel is dialled to the local target.
async fn accept_remote(
    conn: Arc<Connection>,
    _guard: Unregister,
    mut rx: mpsc::Receiver<Channel<Msg>>,
    target: (String, u16),
    counters: Arc<Counters>,
    mut meter: Meter,
    report: Arc<Reporter>,
) {
    let events = meter.events.clone();
    let mut pairs = JoinSet::new();
    let mut tick = ticker();
    loop {
        tokio::select! {
            Some(ch) = rx.recv() => {
                let (target, c, report) = (target.clone(), counters.clone(), report.clone());
                pairs.spawn(async move {
                    match timeout(SETUP, TcpStream::connect((target.0.as_str(), target.1))).await {
                        Ok(Ok(tcp)) => {
                            let _ = tcp.set_nodelay(true);
                            pump(tcp, ch, c).await;
                        }
                        Ok(Err(e)) => report.report(format!("cannot reach {}:{}: {e}", target.0, target.1)),
                        Err(_) => report.report(format!("cannot reach {}:{}: timed out", target.0, target.1)),
                    }
                });
            }
            _ = tick.tick() => meter.flush(),
            _ = conn.closed() => return lost(&events).await,
            Some(_) = pairs.join_next(), if !pairs.is_empty() => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::bind_host;

    #[test]
    fn localhost_binds_ipv4_loopback() {
        assert_eq!(bind_host("localhost"), "127.0.0.1");
        assert_eq!(bind_host("LocalHost"), "127.0.0.1");
        assert_eq!(bind_host("::1"), "::1");
        assert_eq!(bind_host("0.0.0.0"), "0.0.0.0");
    }
}
