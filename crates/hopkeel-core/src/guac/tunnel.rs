//! The remote desktop tunnel (M3b-R4): a WebSocket to the server's `websocket-tunnel`, opened and
//! held in this process, relaying Guacamole instructions to and from the app.
//!
//! - The tunnel URL carries the auth token, so it is built here, held in a wiped buffer, and
//!   never logged or put in an error. TLS is the same strict rustls setup as the REST client.
//! - The tunnel's own instructions (opcode `""`: its id, and the stability pings) are handled
//!   here and never reach the app. A ping goes out every 500 ms, and a tunnel that hears
//!   nothing for 15 s is ended, as the server's own client does.
//! - Instructions reach the app in batches, one per frame (a batch ends at `sync`), capped in
//!   size and held at most half a display frame, so nothing reaches the app a frame late. The
//!   queue to the app is bounded: when the app falls behind, the relay stops reading, and the
//!   server is held back by TCP. Memory never grows with a slow consumer.
use std::sync::Arc;
use std::time::Duration;

use futures_util::{SinkExt, StreamExt};
use secrecy::ExposeSecret;
use tokio::io::{AsyncRead, AsyncWrite};
use tokio::sync::mpsc;
use tokio::time::Instant;
use tokio_tungstenite::tungstenite::{self, protocol::WebSocketConfig, Message};
use tokio_tungstenite::WebSocketStream;
use zeroize::Zeroizing;

use super::protocol::{self, Instruction, Parser};
use super::servers::Clipboard;
use super::{Server, Session};
use crate::{CoreError, Result};

/// How often the stability ping goes out (the server's own client uses 500 ms).
pub const PING_EVERY: Duration = Duration::from_millis(500);
/// A tunnel that hears nothing for this long has failed (the server's client's default).
pub const IDLE_TIMEOUT: Duration = Duration::from_secs(15);
/// How long a part-built batch may wait for the rest of its frame: half a 60 Hz display frame,
/// so even a batch the timer sends reaches the app inside one (G6: guacd starts each frame
/// straight after the last one's `sync`, so the next frame's head waits here every time).
pub const FRAME_TIME: Duration = Duration::from_millis(8);
/// The largest batch handed to the app; a bigger frame goes in several.
pub const BATCH_MAX: usize = 512 * 1024;
/// Batches waiting for the app before the relay stops reading.
pub const QUEUE: usize = 8;
/// The largest text the app may send in one call.
pub const SEND_MAX: usize = 256 * 1024;
const CONNECT_TIMEOUT: Duration = Duration::from_secs(15);
/// The largest WebSocket message or frame accepted from the server.
const MESSAGE_MAX: usize = protocol::MAX_INSTRUCTION;

/// What the app may send to the server: the client side of the protocol within the beta's scope
/// (M3b-R7: display, keyboard, mouse and touch, resize, clipboard text, audio out). Never the
/// tunnel's internal opcode or the handshake (`select`, `connect`), which the server did itself;
/// no file transfer (`file`, `pipe`, `put`, `get`), audio in (`audio`) or arguments (`argv`).
/// `blob` and `end` only for clipboard streams (the relay drops the rest), `ack` for the
/// server's image, audio and clipboard streams.
const CLIENT_OPCODES: &[&str] = &[
    "ack",
    "blob",
    "clipboard",
    "disconnect",
    "end",
    "key",
    "mouse",
    "nop",
    "size",
    "sync",
    "touch",
];
/// Clipboard streams one side may have open at once before the tunnel is ended.
const CLIPBOARD_STREAMS: usize = 64;

/// Controls a running tunnel from outside: closes it (even while it waits for a slow app) and
/// says which way clipboard text may pass (M3b-R7: neither, unless the server's setting says so).
#[derive(Clone)]
pub struct Control(Arc<ControlInner>);

struct ControlInner {
    closed: tokio::sync::watch::Sender<bool>,
    clipboard: std::sync::atomic::AtomicU8,
    #[cfg(feature = "test-perf")]
    stamps: Option<mpsc::UnboundedSender<perf::Stamp>>,
}

impl std::fmt::Debug for Control {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Control")
            .field("closed", &self.is_closed())
            .field("clipboard", &self.clipboard())
            .finish()
    }
}

impl Control {
    /// Open, passing clipboard text the ways `clipboard` allows.
    #[must_use]
    pub fn new(clipboard: Clipboard) -> Self {
        Control(Arc::new(ControlInner {
            closed: tokio::sync::watch::channel(false).0,
            clipboard: clip_code(clipboard).into(),
            #[cfg(feature = "test-perf")]
            stamps: None,
        }))
    }

    /// Open, not sharing the clipboard, and sending a [`perf::Stamp`] to `stamps` for each
    /// batch, before the batch itself (test-only: feature `test-perf`).
    #[cfg(feature = "test-perf")]
    #[must_use]
    pub fn timed(stamps: mpsc::UnboundedSender<perf::Stamp>) -> Self {
        Control(Arc::new(ControlInner {
            closed: tokio::sync::watch::channel(false).0,
            clipboard: clip_code(Clipboard::Off).into(),
            stamps: Some(stamps),
        }))
    }

    /// Ends the tunnel: it tells the server and returns [`TunnelEnd::Closed`].
    pub fn close(&self) {
        self.0.closed.send_replace(true);
    }

    /// Whether [`Control::close`] was called.
    #[must_use]
    pub fn is_closed(&self) -> bool {
        *self.0.closed.borrow()
    }

    /// Resolves once [`Control::close`] is called.
    pub async fn closed(&self) {
        let mut rx = self.0.closed.subscribe();
        // The sender lives as long as `self`.
        let _ = rx.wait_for(|c| *c).await;
    }

    /// Changes which way clipboard text may pass, for streams opened after this.
    pub fn set_clipboard(&self, clipboard: Clipboard) {
        self.0
            .clipboard
            .store(clip_code(clipboard), std::sync::atomic::Ordering::SeqCst);
    }

    /// Which way clipboard text may pass now.
    #[must_use]
    pub fn clipboard(&self) -> Clipboard {
        match self.0.clipboard.load(std::sync::atomic::Ordering::SeqCst) {
            1 => Clipboard::ToThisComputer,
            2 => Clipboard::ToRemote,
            3 => Clipboard::Both,
            _ => Clipboard::Off,
        }
    }
}

/// [`Clipboard`] as stored in [`Control`]'s atomic.
fn clip_code(c: Clipboard) -> u8 {
    match c {
        Clipboard::Off => 0,
        Clipboard::ToThisComputer => 1,
        Clipboard::ToRemote => 2,
        Clipboard::Both => 3,
    }
}

/// Which connection to open, and the display it starts with.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TunnelParams {
    /// The data source holding the connection.
    pub data_source: String,
    /// The connection's identifier.
    pub connection: String,
    /// Display width in pixels.
    pub width: u32,
    /// Display height in pixels.
    pub height: u32,
    /// Display density.
    pub dpi: u32,
}

impl TunnelParams {
    /// Errors: `InvalidInput` for an empty id or a display size no screen has.
    fn check(&self) -> Result<()> {
        let bad = |what: &str| CoreError::InvalidInput(format!("a remote desktop {what}"));
        if self.data_source.is_empty() || self.connection.is_empty() {
            return Err(bad("connection needs its data source and id"));
        }
        if self.data_source.len() > 256 || self.connection.len() > 256 {
            return Err(bad("connection id is at most 256 characters"));
        }
        if !(1..=16384).contains(&self.width) || !(1..=16384).contains(&self.height) {
            return Err(bad("display is 1 to 16384 pixels each way"));
        }
        if !(24..=1200).contains(&self.dpi) {
            return Err(bad("display density is 24 to 1200"));
        }
        Ok(())
    }
}

/// How a tunnel ended.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TunnelEnd {
    /// The app closed it.
    Closed,
    /// The desktop or the server chose to end it (a disconnect, a status it sent, a normal
    /// close); a sentence for the user. Never retried.
    Ended(String),
    /// Nobody chose to end it: the network failed, the server went quiet or failed, or the
    /// desktop stopped being reachable; a sentence for the user. The tab may try once more.
    Dropped(String),
    /// The server no longer accepts the sign-in: sign in again.
    SignInNeeded,
}

/// An open tunnel, not yet relaying.
pub struct Tunnel<S> {
    ws: WebSocketStream<S>,
    host: String,
}

impl<S> std::fmt::Debug for Tunnel<S> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Tunnel").field("host", &self.host).finish()
    }
}

/// The TLS stream a real tunnel runs over.
pub type TlsStream = tokio_rustls::client::TlsStream<tokio::net::TcpStream>;

fn ws_config() -> WebSocketConfig {
    WebSocketConfig::default()
        .max_message_size(Some(MESSAGE_MAX))
        .max_frame_size(Some(MESSAGE_MAX))
}

impl Server {
    /// Opens a tunnel to connection `p` for session `s`.
    ///
    /// Errors: `SignInNeeded` when the server refuses the session; `InvalidInput` for bad
    /// parameters; `Guac` or `Timeout` when the server can't be reached or doesn't open a
    /// tunnel. No error carries the token or the tunnel URL.
    pub async fn open_tunnel(&self, s: &Session, p: &TunnelParams) -> Result<Tunnel<TlsStream>> {
        p.check()?;
        let base = url::Url::parse(&self.base)
            .map_err(|_| CoreError::Guac("has an address Hopkeel can't use".into()))?;
        let (target, port, name) = endpoint(&base)?;
        let host = target.to_string();
        let url = tunnel_url(&base, s, p)?;

        let unreachable = || CoreError::Guac(format!("couldn't be reached at {host}"));
        let tcp = tokio::time::timeout(CONNECT_TIMEOUT, connect(&target, port))
            .await
            .map_err(|_| CoreError::Timeout)?
            .map_err(|_| unreachable())?;
        let _ = tcp.set_nodelay(true);
        let tls = tokio::time::timeout(
            CONNECT_TIMEOUT,
            tokio_rustls::TlsConnector::from(self.tls.clone()).connect(name, tcp),
        )
        .await
        .map_err(|_| CoreError::Timeout)?
        .map_err(|e| CoreError::Guac(format!("couldn't be reached securely ({})", tls_why(&e))))?;

        let mut req = tungstenite::client::IntoClientRequest::into_client_request(url.as_str())
            .map_err(|_| CoreError::Guac("has an address Hopkeel can't use".into()))?;
        drop(url);
        req.headers_mut().insert(
            "Sec-WebSocket-Protocol",
            tungstenite::http::HeaderValue::from_static("guacamole"),
        );
        req.headers_mut().insert(
            "User-Agent",
            tungstenite::http::HeaderValue::from_static(super::USER_AGENT),
        );
        let (ws, _) = tokio::time::timeout(
            CONNECT_TIMEOUT,
            tokio_tungstenite::client_async_with_config(req, tls, Some(ws_config())),
        )
        .await
        .map_err(|_| CoreError::Timeout)?
        .map_err(handshake_error)?;
        Ok(Tunnel { ws, host })
    }
}

/// Where to connect for `base`: its host (an IPv6 literal without brackets), port and TLS name.
fn endpoint(
    base: &url::Url,
) -> Result<(
    url::Host<String>,
    u16,
    rustls::pki_types::ServerName<'static>,
)> {
    use rustls::pki_types::ServerName;
    let no_host = || CoreError::Guac("has an address with no host".into());
    let host = base.host().ok_or_else(no_host)?.to_owned();
    let name = match &host {
        url::Host::Domain(d) => ServerName::try_from(d.clone()).map_err(|_| no_host())?,
        url::Host::Ipv4(a) => ServerName::IpAddress(std::net::IpAddr::V4(*a).into()),
        url::Host::Ipv6(a) => ServerName::IpAddress(std::net::IpAddr::V6(*a).into()),
    };
    Ok((host, base.port_or_known_default().unwrap_or(443), name))
}

/// A TCP connection to `host`.
async fn connect(host: &url::Host<String>, port: u16) -> std::io::Result<tokio::net::TcpStream> {
    match host {
        url::Host::Domain(d) => tokio::net::TcpStream::connect((d.as_str(), port)).await,
        url::Host::Ipv4(a) => tokio::net::TcpStream::connect((*a, port)).await,
        url::Host::Ipv6(a) => tokio::net::TcpStream::connect((*a, port)).await,
    }
}

/// `wss://…/websocket-tunnel?token=…&…`, every value percent-encoded, in a wiped buffer.
///
/// The token has to be in the query: Guacamole 1.6's tunnel doesn't read the `Guacamole-Token`
/// header (probed against the fixture, final review M6: header only closes with 769, signed
/// out). So a reverse proxy's access log on the server can record it; nothing on this device does.
fn tunnel_url(base: &url::Url, s: &Session, p: &TunnelParams) -> Result<Zeroizing<String>> {
    let bad = || CoreError::Guac("has an address Hopkeel can't use".into());
    let mut u = base.join("websocket-tunnel").map_err(|_| bad())?;
    u.set_scheme("wss").map_err(|_| bad())?;
    let (w, h, dpi) = (p.width.to_string(), p.height.to_string(), p.dpi.to_string());
    u.query_pairs_mut()
        .append_pair("token", s.token.expose_secret())
        .append_pair("GUAC_DATA_SOURCE", &p.data_source)
        .append_pair("GUAC_ID", &p.connection)
        .append_pair("GUAC_TYPE", "c")
        .append_pair("GUAC_WIDTH", &w)
        .append_pair("GUAC_HEIGHT", &h)
        .append_pair("GUAC_DPI", &dpi)
        .append_pair("GUAC_AUDIO", "audio/L16")
        .append_pair("GUAC_IMAGE", "image/png")
        .append_pair("GUAC_IMAGE", "image/jpeg")
        .append_pair("GUAC_IMAGE", "image/webp");
    Ok(Zeroizing::new(String::from(u)))
}

/// A TLS failure in a few words; the error's own text names no URL.
fn tls_why(e: &std::io::Error) -> String {
    e.get_ref()
        .map_or_else(|| e.kind().to_string(), ToString::to_string)
}

/// Matched by variant so nothing from the request (which holds the token) reaches the text.
fn handshake_error(e: tungstenite::Error) -> CoreError {
    use tungstenite::Error as E;
    match e {
        E::Http(r) => match r.status().as_u16() {
            401 | 403 => CoreError::SignInNeeded,
            404 => CoreError::Guac("has no remote desktop tunnel (HTTP status 404)".into()),
            n => super::unexpected(n),
        },
        E::Io(_) | E::ConnectionClosed | E::AlreadyClosed => {
            CoreError::Guac("closed the connection while opening the tunnel".into())
        }
        _ => CoreError::Guac("didn't open a remote desktop tunnel".into()),
    }
}

/// Checks text from the app before it goes to the server: complete, well-formed client
/// instructions only, within [`SEND_MAX`].
///
/// Errors: `InvalidInput`, saying which rule failed (never echoing the text, which may be
/// typed keys or clipboard contents).
pub fn check_from_app(text: &str) -> Result<()> {
    if text.is_empty() || text.len() > SEND_MAX {
        return Err(CoreError::InvalidInput(format!(
            "remote desktop input is 1 byte to {} KiB",
            SEND_MAX / 1024
        )));
    }
    let all = protocol::parse_all(text)
        .map_err(|_| CoreError::InvalidInput("remote desktop input isn't well formed".into()))?;
    if let Some(i) = all.iter().find(|i| !CLIENT_OPCODES.contains(&i.opcode())) {
        let op: String = i.opcode().chars().take(16).collect();
        return Err(CoreError::InvalidInput(format!(
            "remote desktop input can't send {op:?}"
        )));
    }
    Ok(())
}

/// A Guacamole status code as a sentence for the user (`None` for success).
#[must_use]
pub fn status_words(code: u32) -> Option<TunnelEnd> {
    let ended = |s: &str| Some(TunnelEnd::Ended(s.to_string()));
    let dropped = |s: &str| Some(TunnelEnd::Dropped(s.to_string()));
    match code {
        0x0000..=0x00FF => None,
        // Only "unauthorized" means the sign-in is gone. "Forbidden" is about the connection.
        0x0301 => Some(TunnelEnd::SignInNeeded),
        0x0303 => ended("You don't have access to that connection."),
        0x0201 => ended("The remote desktop server is too busy. Try again in a moment."),
        // The upstream timed out, failed, wasn't found or is unavailable: the desktop's network.
        0x0202 | 0x0203 | 0x0207 | 0x0208 => dropped("The desktop couldn't be reached."),
        0x0204 => ended("That connection no longer exists on the server."),
        0x0205 => ended("That connection is in use."),
        0x0209 => ended("The desktop closed the session because it was opened somewhere else."),
        0x020A | 0x0308 => ended("The session timed out."),
        0x0206 | 0x020B => ended("The desktop closed the session."),
        0x031D => ended("Too many remote desktop sessions are open."),
        0x0100 => ended("The desktop asked for something Hopkeel doesn't support."),
        other => Some(TunnelEnd::Ended(format!(
            "The remote desktop server ended the session (status {other:#06x})."
        ))),
    }
}

/// A WebSocket close as an ending. The server puts its own Guacamole status in the reason, as a
/// decimal number, and a WebSocket code that several statuses share (1008: not allowed, 1011:
/// failed) in the code; the status decides, as in the server's own client (final review I1).
/// Without a status, the code: 1008 is the sign-in refused, 1001 (going away) and 1012
/// (restarting) are the server leaving, an end nobody chose.
fn close_words(code: Option<u16>, reason: &str) -> TunnelEnd {
    if let Ok(status) = reason.trim().parse::<u32>() {
        return status_words(status)
            .unwrap_or_else(|| TunnelEnd::Ended("The desktop closed the session.".into()));
    }
    match code {
        Some(1008) => TunnelEnd::SignInNeeded,
        Some(1011) => TunnelEnd::Dropped("The remote desktop server failed.".into()),
        Some(1001 | 1012) => TunnelEnd::Dropped("The remote desktop server restarted.".into()),
        _ => TunnelEnd::Ended("The desktop closed the session.".into()),
    }
}

impl<S: AsyncRead + AsyncWrite + Unpin> Tunnel<S> {
    /// A tunnel over an already-open WebSocket (tests).
    #[cfg(test)]
    pub(crate) fn from_ws(ws: WebSocketStream<S>, host: &str) -> Self {
        Tunnel {
            ws,
            host: host.to_string(),
        }
    }

    /// Relays until the tunnel ends: instructions from the server go to `to_app` in batches,
    /// text from `from_app` goes to the server (check it with [`check_from_app`] first).
    /// Closing `from_app`, or `control`, closes the tunnel, even while it waits for a slow app.
    /// A clipboard stream passes only in a direction `control` allows when it opens. Returns
    /// how it ended.
    pub async fn run(
        self,
        from_app: mpsc::Receiver<String>,
        to_app: mpsc::Sender<String>,
        control: Control,
    ) -> TunnelEnd {
        let mut ping = tokio::time::interval(PING_EVERY);
        ping.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        let mut relay = Relay {
            ws: self.ws,
            host: self.host,
            from_app,
            to_app,
            control,
            ping,
            clip: ClipFilter::default(),
            probe: Probe::default(),
        };
        relay.probe.attach(&relay.control);
        match relay.run().await {
            Ok(never) => match never {},
            Err(end) => end,
        }
    }
}

/// A running tunnel's state. Every method that returns `Err` has ended the tunnel with it.
struct Relay<S> {
    ws: WebSocketStream<S>,
    host: String,
    from_app: mpsc::Receiver<String>,
    to_app: mpsc::Sender<String>,
    control: Control,
    ping: tokio::time::Interval,
    clip: ClipFilter,
    probe: Probe,
}

impl<S: AsyncRead + AsyncWrite + Unpin> Relay<S> {
    fn unreachable(&self) -> TunnelEnd {
        TunnelEnd::Dropped(format!("Couldn't reach {}.", self.host))
    }

    async fn run(&mut self) -> std::result::Result<std::convert::Infallible, TunnelEnd> {
        let mut parser = Parser::new();
        let mut batch = String::new();
        let mut flush_at: Option<Instant> = None;
        let mut heard = Instant::now();
        loop {
            let flush_wait = async {
                match flush_at {
                    Some(t) => tokio::time::sleep_until(t).await,
                    None => std::future::pending().await,
                }
            };
            tokio::select! {
                () = self.control.closed() => return Err(self.hang_up().await),
                text = self.from_app.recv() => self.input(text).await?,
                _ = self.ping.tick() => self.ping_now().await?,
                () = tokio::time::sleep_until(heard + IDLE_TIMEOUT) => {
                    return Err(TunnelEnd::Dropped(format!("{} stopped answering.", self.host)));
                }
                () = flush_wait => {
                    flush_at = None;
                    self.deliver(&mut batch, Flush::Timer).await?;
                    // Waiting on a slow app is not the server going quiet.
                    heard = Instant::now();
                }
                msg = self.ws.next() => {
                    heard = Instant::now();
                    self.probe.heard();
                    let text = match msg {
                        Some(Ok(Message::Text(t))) => t,
                        Some(Ok(Message::Close(frame))) => {
                            self.deliver(&mut batch, Flush::End).await?;
                            let (code, reason) = frame.map_or((None, String::new()), |f| {
                                (Some(u16::from(f.code)), f.reason.to_string())
                            });
                            return Err(close_words(code, &reason));
                        }
                        Some(Ok(_)) => continue,
                        Some(Err(_)) | None => {
                            self.deliver(&mut batch, Flush::End).await?;
                            return Err(self.unreachable());
                        }
                    };
                    let Ok(instructions) = parser.push(text.as_str()) else {
                        self.deliver(&mut batch, Flush::End).await?;
                        return Err(TunnelEnd::Ended(
                            "The remote desktop server sent something Hopkeel can't read.".into(),
                        ));
                    };
                    for i in instructions {
                        let share = self.control.clipboard().to_this_computer();
                        let had = batch.len();
                        let step = match self.clip.passes(Side::Server, &i, share) {
                            Ok(true) => relay_one(i, &mut batch),
                            Ok(false) => Step::Keep,
                            Err(end) => Step::End(end),
                        };
                        self.probe.added(had, batch.len());
                        match step {
                            Step::Keep => {}
                            Step::FrameEnd => {
                                flush_at = None;
                                self.deliver(&mut batch, Flush::Sync).await?;
                                heard = Instant::now();
                            }
                            Step::End(end) => {
                                self.deliver(&mut batch, Flush::End).await?;
                                // A server that stopped reading must not hold the end up.
                                let _ = tokio::time::timeout(
                                    Duration::from_secs(2),
                                    self.ws.close(None),
                                )
                                .await;
                                return Err(end);
                            }
                        }
                        if batch.len() >= BATCH_MAX {
                            flush_at = None;
                            self.deliver(&mut batch, Flush::Cap).await?;
                            heard = Instant::now();
                        }
                    }
                    if !batch.is_empty() && flush_at.is_none() {
                        flush_at = Some(Instant::now() + FRAME_TIME);
                    }
                }
            }
        }
    }

    /// Tells the server the app is done and closes; the ending is `Closed`.
    async fn hang_up(&mut self) -> TunnelEnd {
        let bye = async {
            let _ = self
                .ws
                .send(Message::text(protocol::encode("disconnect", &[])))
                .await;
            let _ = self.ws.close(None).await;
        };
        // A server that stopped reading must not hold the close up.
        let _ = tokio::time::timeout(Duration::from_secs(2), bye).await;
        TunnelEnd::Closed
    }

    /// Text from the app (already checked), or `None` when the app closed its side.
    async fn input(&mut self, text: Option<String>) -> std::result::Result<(), TunnelEnd> {
        let Some(text) = text else {
            return Err(self.hang_up().await);
        };
        // Checked by the app, so it parses; anything else goes nowhere.
        let Ok(all) = protocol::parse_all(&text) else {
            return Ok(());
        };
        let share = self.control.clipboard().to_remote();
        let mut kept = String::with_capacity(text.len());
        for i in &all {
            match self.clip.passes(Side::App, i, share) {
                Ok(true) => kept.push_str(i.text()),
                Ok(false) => {}
                Err(end) => {
                    self.hang_up().await;
                    return Err(end);
                }
            }
        }
        if kept.is_empty() {
            return Ok(());
        }
        self.send(kept).await
    }

    async fn ping_now(&mut self) -> std::result::Result<(), TunnelEnd> {
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.as_millis());
        self.send(protocol::encode("", &["ping", &now.to_string()]))
            .await
    }

    /// Sends `text` to the server. A server that reads nothing (a black-holed connection)
    /// holds the send up, so a close ends it too (final review M1, N2).
    async fn send(&mut self, text: String) -> std::result::Result<(), TunnelEnd> {
        let control = self.control.clone();
        tokio::select! {
            r = self.ws.send(Message::text(text)) => match r {
                Ok(()) => Ok(()),
                Err(_) => Err(self.unreachable()),
            },
            () = control.closed() => Err(self.hang_up().await),
        }
    }

    /// Hands the batch to the app, waiting while its queue is full. While it waits, input
    /// still goes to the server and pings still go out, and a close (of the input or the
    /// control) ends the tunnel (review I1). The server is held back meanwhile: nothing is read.
    async fn deliver(
        &mut self,
        batch: &mut String,
        why: Flush,
    ) -> std::result::Result<(), TunnelEnd> {
        if batch.is_empty() {
            return Ok(());
        }
        self.probe.delivering();
        // A handle of its own: the permit it gives must not hold `self` while input is sent.
        let to_app = self.to_app.clone();
        loop {
            let closed = tokio::select! {
                permit = to_app.reserve() => match permit {
                    Ok(permit) => {
                        self.probe.sending(why, batch.len());
                        permit.send(std::mem::take(batch));
                        return Ok(());
                    }
                    // The app's side is gone.
                    Err(_) => true,
                },
                () = self.control.closed() => true,
                text = self.from_app.recv() => {
                    self.input(text).await?;
                    false
                }
                _ = self.ping.tick() => {
                    self.ping_now().await?;
                    false
                }
            };
            if closed {
                return Err(self.hang_up().await);
            }
        }
    }
}

/// Why a batch went to the app.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Flush {
    /// Its frame ended (`sync`).
    Sync,
    /// It reached [`BATCH_MAX`].
    Cap,
    /// It waited [`FRAME_TIME`] for the rest of its frame.
    Timer,
    /// The tunnel is ending.
    End,
}

/// The timings of batches handed to the app, for the frame-relay latency check (test-only:
/// feature `test-perf`).
#[cfg(feature = "test-perf")]
pub mod perf {
    use tokio::time::Instant;

    /// One batch's way through the relay.
    #[derive(Debug, Clone, Copy)]
    pub struct Stamp {
        /// When the WebSocket message holding its first instruction was read.
        pub first: Instant,
        /// When the WebSocket message holding its last instruction was read.
        pub last: Instant,
        /// When the relay began handing it to the app (it waits there while the queue is full).
        pub deliver: Instant,
        /// When it went into the queue.
        pub queued: Instant,
        /// Why it went.
        pub why: super::Flush,
        /// Its length in bytes.
        pub bytes: usize,
    }
}

/// Times each batch on its way to the app when the control asks for it ([`Control::timed`]);
/// without the `test-perf` feature every hook is empty.
#[derive(Default)]
struct Probe {
    #[cfg(feature = "test-perf")]
    timed: Option<Timed>,
}

#[cfg(feature = "test-perf")]
struct Timed {
    stamps: mpsc::UnboundedSender<perf::Stamp>,
    heard: Instant,
    first: Instant,
    last: Instant,
    deliver: Instant,
}

#[cfg(not(feature = "test-perf"))]
impl Probe {
    fn attach(&mut self, _: &Control) {}
    fn heard(&mut self) {}
    fn added(&mut self, _had: usize, _has: usize) {}
    fn delivering(&mut self) {}
    fn sending(&mut self, _: Flush, _: usize) {}
}

#[cfg(feature = "test-perf")]
impl Probe {
    fn attach(&mut self, control: &Control) {
        let now = Instant::now();
        self.timed = control.0.stamps.clone().map(|stamps| Timed {
            stamps,
            heard: now,
            first: now,
            last: now,
            deliver: now,
        });
    }

    /// A WebSocket message was just read.
    fn heard(&mut self) {
        if let Some(t) = &mut self.timed {
            t.heard = Instant::now();
        }
    }

    /// An instruction from the last message read took the batch from `had` bytes to `has`.
    fn added(&mut self, had: usize, has: usize) {
        if let Some(t) = &mut self.timed {
            if had == 0 && has > 0 {
                t.first = t.heard;
            }
            if has > had {
                t.last = t.heard;
            }
        }
    }

    fn delivering(&mut self) {
        if let Some(t) = &mut self.timed {
            t.deliver = Instant::now();
        }
    }

    fn sending(&mut self, why: Flush, bytes: usize) {
        if let Some(t) = &mut self.timed {
            let _ = t.stamps.send(perf::Stamp {
                first: t.first,
                last: t.last,
                deliver: t.deliver,
                queued: Instant::now(),
                why,
                bytes,
            });
        }
    }
}

/// Which side an instruction came from.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Side {
    Server,
    App,
}

/// Holds clipboard streams back while sharing is off (M3b-R7, review M2): a `clipboard`
/// instruction opens a stream that its `blob`s and `end` follow. Each side numbers its own
/// streams. Only text is ever shared. A stream passes only if its direction was allowed when it
/// opened (final review M1, N1): a toggle mid-stream never leaves a blob without its stream. A
/// change that forbids its direction closes it (G7 review M2): the rest of it, `end` included,
/// is dropped, so the receiver never applies text that was meant to stop.
#[derive(Default)]
struct ClipFilter {
    /// Open clipboard streams by number: whether they pass (text, and sharing on when opened).
    server: std::collections::HashMap<String, bool>,
    app: std::collections::HashMap<String, bool>,
}

impl ClipFilter {
    /// Whether `i` from `side` passes, with `share` saying whether that side's direction is
    /// allowed now: a new stream opens by it, and an open one closes once it is false.
    ///
    /// Errors: an ending, when a side opens more clipboard streams than any client would.
    fn passes(
        &mut self,
        side: Side,
        i: &Instruction,
        share: bool,
    ) -> std::result::Result<bool, TunnelEnd> {
        let streams = match side {
            Side::Server => &mut self.server,
            Side::App => &mut self.app,
        };
        match i.opcode() {
            "clipboard" => {
                let stream = i.arg(0).unwrap_or_default();
                let text = i.arg(1).is_some_and(|m| m.starts_with("text/"));
                if !streams.contains_key(stream) && streams.len() >= CLIPBOARD_STREAMS {
                    return Err(TunnelEnd::Ended(
                        "The remote desktop sent more clipboard data than Hopkeel accepts.".into(),
                    ));
                }
                streams.insert(stream.to_string(), text && share);
                Ok(text && share)
            }
            op @ ("blob" | "end") => {
                let stream = i.arg(0).unwrap_or_default();
                match streams.get(stream).copied() {
                    Some(pass) => {
                        let pass = pass && share;
                        if op == "end" {
                            streams.remove(stream);
                        } else if !pass {
                            // Closed for good: allowed again later, it stays dropped.
                            streams.insert(stream.to_string(), false);
                        }
                        Ok(pass)
                    }
                    // Images and audio from the server; from the app, no other stream is in
                    // scope.
                    None => Ok(side == Side::Server),
                }
            }
            _ => Ok(true),
        }
    }
}

enum Step {
    Keep,
    FrameEnd,
    End(TunnelEnd),
}

/// Adds one server instruction to the batch, unless it is the tunnel's own.
fn relay_one(i: Instruction, batch: &mut String) -> Step {
    match i.opcode() {
        // The tunnel's id and the ping echoes: not for the app.
        "" => Step::Keep,
        "sync" => {
            batch.push_str(i.text());
            Step::FrameEnd
        }
        "error" => {
            let code = i
                .arg(1)
                .and_then(|c| c.parse::<u32>().ok())
                .unwrap_or(0x0200);
            batch.push_str(i.text());
            Step::End(
                status_words(code)
                    .unwrap_or_else(|| TunnelEnd::Ended("The desktop closed the session.".into())),
            )
        }
        "disconnect" => {
            batch.push_str(i.text());
            Step::End(TunnelEnd::Ended("The desktop closed the session.".into()))
        }
        _ => {
            batch.push_str(i.text());
            Step::Keep
        }
    }
}

/// The rustls client setup for tunnels: ring, the OS trust store or (tests) one CA.
pub(super) fn tls_config(
    ca_pem: Option<&str>,
) -> std::result::Result<Arc<rustls::ClientConfig>, String> {
    use rustls::pki_types::pem::PemObject;
    use rustls::pki_types::CertificateDer;
    let provider = Arc::new(rustls::crypto::ring::default_provider());
    let builder = rustls::ClientConfig::builder_with_provider(provider)
        .with_safe_default_protocol_versions()
        .map_err(|e| e.to_string())?;
    let cfg = match ca_pem {
        Some(pem) => {
            let mut roots = rustls::RootCertStore::empty();
            for c in CertificateDer::pem_slice_iter(pem.as_bytes()) {
                let c = c.map_err(|_| "the CA holds no PEM certificate".to_string())?;
                roots.add(c).map_err(|e| e.to_string())?;
            }
            if roots.is_empty() {
                return Err("the CA holds no PEM certificate".into());
            }
            builder.with_root_certificates(roots).with_no_client_auth()
        }
        None => {
            use rustls_platform_verifier::BuilderVerifierExt;
            builder
                .with_platform_verifier()
                .map_err(|e| e.to_string())?
                .with_no_client_auth()
        }
    };
    Ok(Arc::new(cfg))
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio_tungstenite::tungstenite::protocol::Role;

    type Duplex = tokio::io::DuplexStream;

    /// A relay over an in-memory pipe, and the server's end of it.
    async fn pair(buffer: usize) -> (Tunnel<Duplex>, WebSocketStream<Duplex>) {
        let (a, b) = tokio::io::duplex(buffer);
        let client = WebSocketStream::from_raw_socket(a, Role::Client, Some(ws_config())).await;
        let server = WebSocketStream::from_raw_socket(b, Role::Server, None).await;
        (Tunnel::from_ws(client, "desktops.example"), server)
    }

    async fn text(server: &mut WebSocketStream<Duplex>) -> String {
        loop {
            match server.next().await.unwrap().unwrap() {
                Message::Text(t) => return t.to_string(),
                _ => continue,
            }
        }
    }

    fn start(
        t: Tunnel<Duplex>,
    ) -> (
        mpsc::Sender<String>,
        mpsc::Receiver<String>,
        tokio::task::JoinHandle<TunnelEnd>,
    ) {
        let (in_tx, out_rx, task, _) = start_with(t, Control::new(Clipboard::Off));
        (in_tx, out_rx, task)
    }

    fn start_with(
        t: Tunnel<Duplex>,
        control: Control,
    ) -> (
        mpsc::Sender<String>,
        mpsc::Receiver<String>,
        tokio::task::JoinHandle<TunnelEnd>,
        Control,
    ) {
        let (in_tx, in_rx) = mpsc::channel(16);
        let (out_tx, out_rx) = mpsc::channel(QUEUE);
        let task = tokio::spawn(t.run(in_rx, out_tx, control.clone()));
        (in_tx, out_rx, task, control)
    }

    /// The next text from the relay that isn't a ping.
    async fn non_ping(server: &mut WebSocketStream<Duplex>) -> String {
        loop {
            let t = text(server).await;
            if !t.starts_with("0.,4.ping,") {
                return t;
            }
        }
    }

    /// Floods the relay with frames from a task until it stops taking them; returns the task.
    async fn flood(
        mut server: WebSocketStream<Duplex>,
    ) -> tokio::task::JoinHandle<WebSocketStream<Duplex>> {
        let frame = format!(
            "{}4.sync,1.1;",
            protocol::encode("blob", &["1", &"B".repeat(16 * 1024)])
        );
        let task = tokio::spawn(async move {
            for _ in 0..2000 {
                if server.send(Message::text(frame.clone())).await.is_err() {
                    break;
                }
            }
            server
        });
        // Long enough (on the paused clock) for the app's queue and the pipe to fill.
        tokio::time::sleep(Duration::from_millis(300)).await;
        task
    }

    #[tokio::test(start_paused = true)]
    async fn a_held_back_tunnel_closes_when_the_app_drops_its_input() {
        // Review I1: the relay waits on a full queue; dropping the input must still end it.
        let (t, server) = pair(64 * 1024).await;
        let (input, _out, task) = start(t);
        let _writer = flood(server).await;
        assert!(!task.is_finished(), "held back, not ended");
        drop(input);
        let end = tokio::time::timeout(Duration::from_secs(1), task).await;
        assert_eq!(end.expect("the relay ended").unwrap(), TunnelEnd::Closed);
    }

    #[tokio::test(start_paused = true)]
    async fn a_held_back_tunnel_closes_on_its_control() {
        let (t, server) = pair(64 * 1024).await;
        let (_input, _out, task, control) = start_with(t, Control::new(Clipboard::Off));
        let _writer = flood(server).await;
        assert!(!task.is_finished());
        control.close();
        let end = tokio::time::timeout(Duration::from_secs(1), task).await;
        assert_eq!(end.expect("the relay ended").unwrap(), TunnelEnd::Closed);
    }

    #[tokio::test(start_paused = true)]
    async fn a_closed_control_ends_an_idle_tunnel_with_a_disconnect() {
        let (t, mut server) = pair(1 << 20).await;
        let (_input, _out, task, control) = start_with(t, Control::new(Clipboard::Off));
        control.close();
        assert_eq!(non_ping(&mut server).await, "10.disconnect;");
        assert_eq!(task.await.unwrap(), TunnelEnd::Closed);
    }

    #[tokio::test]
    async fn clipboard_text_stays_put_both_ways_until_sharing_is_on() {
        // Review M2: the core enforces the per-server toggle, off by default.
        let (t, mut server) = pair(1 << 20).await;
        let (input, mut out, _task, control) = start_with(t, Control::new(Clipboard::Off));
        let img = "3.img,1.0,2.14,1.0,9.image/png,1.0,1.0;4.blob,1.0,4.QUFB;3.end,1.0;";
        server
            .send(Message::text(format!(
                "9.clipboard,1.0,10.text/plain;4.blob,1.0,8.c2VjcmV0;3.end,1.0;{img}4.sync,1.1;"
            )))
            .await
            .unwrap();
        assert_eq!(out.recv().await.unwrap(), format!("{img}4.sync,1.1;"));
        input
            .send(
                "9.clipboard,1.0,10.text/plain;4.blob,1.0,8.c2VjcmV0;3.end,1.0;\
                 4.blob,1.5,4.QUFB;3.key,2.65,1.1;"
                    .into(),
            )
            .await
            .unwrap();
        assert_eq!(non_ping(&mut server).await, "3.key,2.65,1.1;");

        // On: text passes both ways; other clipboard types never do.
        control.set_clipboard(Clipboard::Both);
        let clip = "9.clipboard,1.2,10.text/plain;4.blob,1.2,4.QUFB;3.end,1.2;";
        let image = "9.clipboard,1.3,9.image/png;4.blob,1.3,4.QUFB;3.end,1.3;";
        server
            .send(Message::text(format!("{clip}{image}4.sync,1.2;")))
            .await
            .unwrap();
        assert_eq!(out.recv().await.unwrap(), format!("{clip}4.sync,1.2;"));
        input.send(format!("{clip}{image}")).await.unwrap();
        assert_eq!(non_ping(&mut server).await, clip);
    }

    /// G7: each mode lets text through only its own way, whatever the app or the server sends.
    #[tokio::test]
    async fn each_clipboard_mode_passes_text_only_its_own_way() {
        let clip = "9.clipboard,1.4,10.text/plain;4.blob,1.4,4.QUFB;3.end,1.4;";
        for mode in [
            Clipboard::Off,
            Clipboard::ToThisComputer,
            Clipboard::ToRemote,
            Clipboard::Both,
        ] {
            let (t, mut server) = pair(1 << 20).await;
            let (input, mut out, _task, _control) = start_with(t, Control::new(mode));
            // Remote to this computer.
            server
                .send(Message::text(format!("{clip}4.sync,1.1;")))
                .await
                .unwrap();
            let here = if mode.to_this_computer() { clip } else { "" };
            assert_eq!(
                out.recv().await.unwrap(),
                format!("{here}4.sync,1.1;"),
                "{mode:?}"
            );
            // This computer to the remote.
            input.send(format!("{clip}3.key,2.65,1.1;")).await.unwrap();
            let there = if mode.to_remote() { clip } else { "" };
            assert_eq!(
                non_ping(&mut server).await,
                format!("{there}3.key,2.65,1.1;"),
                "{mode:?}"
            );
        }
    }

    /// G7: a mode changed on an open tunnel applies to its next streams, each way on its own.
    #[tokio::test]
    async fn a_changed_mode_reaches_an_open_tunnel() {
        let clip = "9.clipboard,1.4,10.text/plain;4.blob,1.4,4.QUFB;3.end,1.4;";
        let (t, mut server) = pair(1 << 20).await;
        let (input, mut out, _task, control) = start_with(t, Control::new(Clipboard::Both));
        control.set_clipboard(Clipboard::ToRemote);
        assert_eq!(control.clipboard(), Clipboard::ToRemote);
        server
            .send(Message::text(format!("{clip}4.sync,1.1;")))
            .await
            .unwrap();
        assert_eq!(out.recv().await.unwrap(), "4.sync,1.1;");
        input.send(format!("{clip}3.key,2.65,1.1;")).await.unwrap();
        assert_eq!(
            non_ping(&mut server).await,
            format!("{clip}3.key,2.65,1.1;")
        );
    }

    /// G7 review M2: text the app started sending under Both never finishes once the mode stops
    /// letting it reach the remote; guacd applies clipboard text on `end`, which never arrives.
    #[tokio::test]
    async fn a_mode_change_closes_a_clipboard_stream_already_open() {
        let (t, mut server) = pair(1 << 20).await;
        let (input, _out, _task, control) = start_with(t, Control::new(Clipboard::Both));
        input
            .send("9.clipboard,1.7,10.text/plain;3.key,2.65,1.1;".into())
            .await
            .unwrap();
        assert_eq!(
            non_ping(&mut server).await,
            "9.clipboard,1.7,10.text/plain;3.key,2.65,1.1;"
        );
        control.set_clipboard(Clipboard::ToThisComputer);
        input
            .send("4.blob,1.7,4.QUFB;3.end,1.7;3.key,2.65,1.0;".into())
            .await
            .unwrap();
        assert_eq!(non_ping(&mut server).await, "3.key,2.65,1.0;");
    }

    /// Final review M1 (N1): a stream opened while its direction is forbidden drops whole, so no
    /// blob is left without its stream. G7 review M2: one opened while allowed closes when its
    /// direction is forbidden: the rest, `end` included, drops, and stays dropped.
    #[test]
    fn a_clipboard_stream_opens_by_the_mode_and_closes_when_its_way_is_forbidden() {
        let p = |s: &str| protocol::parse_all(s).unwrap().remove(0);
        let mut f = ClipFilter::default();
        for side in [Side::Server, Side::App] {
            // Opened while on, then forbidden: the rest never passes, even once allowed again.
            assert_eq!(
                f.passes(side, &p("9.clipboard,1.1,10.text/plain;"), true),
                Ok(true)
            );
            assert_eq!(f.passes(side, &p("4.blob,1.1,4.QUFB;"), true), Ok(true));
            assert_eq!(f.passes(side, &p("4.blob,1.1,4.QUFB;"), false), Ok(false));
            assert_eq!(f.passes(side, &p("4.blob,1.1,4.QUFB;"), true), Ok(false));
            assert_eq!(f.passes(side, &p("3.end,1.1;"), true), Ok(false));
            // Opened while off: the rest stays put after the toggle goes on.
            assert_eq!(
                f.passes(side, &p("9.clipboard,1.2,10.text/plain;"), false),
                Ok(false)
            );
            assert_eq!(f.passes(side, &p("4.blob,1.2,4.QUFB;"), true), Ok(false));
            assert_eq!(f.passes(side, &p("3.end,1.2;"), true), Ok(false));
            // The next stream follows the toggle now.
            assert_eq!(
                f.passes(side, &p("9.clipboard,1.3,10.text/plain;"), true),
                Ok(true)
            );
            assert_eq!(f.passes(side, &p("3.end,1.3;"), true), Ok(true));
        }
    }

    /// Final review M1 (N2): a send the server never reads (a black-holed connection) must not
    /// keep the relay from its close.
    #[tokio::test(start_paused = true)]
    async fn a_close_ends_a_tunnel_stuck_sending_to_a_server_that_reads_nothing() {
        let (t, _server) = pair(1024).await;
        let (input, _out, task, control) = start_with(t, Control::new(Clipboard::Off));
        input
            .send("3.key,5.65307,1.1;".repeat(8 * 1024))
            .await
            .unwrap();
        tokio::time::sleep(Duration::from_millis(100)).await;
        assert!(!task.is_finished(), "stuck in the send");
        control.close();
        let end = tokio::time::timeout(Duration::from_secs(5), task).await;
        assert_eq!(end.expect("the relay ended").unwrap(), TunnelEnd::Closed);
    }

    #[test]
    fn the_endpoint_of_an_ipv6_literal_is_its_bare_address() {
        // Review M4: `[::1]` with brackets is neither a host to connect to nor a TLS name.
        let (host, port, name) =
            endpoint(&url::Url::parse("https://[::1]:8443/guac/").unwrap()).unwrap();
        assert_eq!(
            host,
            url::Host::<String>::Ipv6(std::net::Ipv6Addr::LOCALHOST)
        );
        assert_eq!(port, 8443);
        assert!(matches!(name, rustls::pki_types::ServerName::IpAddress(_)));
        let (host, port, name) =
            endpoint(&url::Url::parse("https://desktops.example/").unwrap()).unwrap();
        assert_eq!(host, url::Host::Domain("desktops.example".to_string()));
        assert_eq!(port, 443);
        assert!(matches!(name, rustls::pki_types::ServerName::DnsName(_)));
    }

    #[tokio::test]
    async fn an_ipv6_literal_connects() {
        let Ok(listener) = tokio::net::TcpListener::bind("[::1]:0").await else {
            return; // No IPv6 loopback here.
        };
        let port = listener.local_addr().unwrap().port();
        let url = url::Url::parse(&format!("https://[::1]:{port}/")).unwrap();
        let (host, port, _) = endpoint(&url).unwrap();
        assert!(connect(&host, port).await.is_ok());
    }

    #[tokio::test]
    async fn a_frame_reaches_the_app_as_one_batch_without_internal_instructions() {
        let (t, mut server) = pair(1 << 20).await;
        let (_in, mut out, _task) = start(t);
        server
            .send(Message::text("0.,36.0f9c3a5e-1111-2222-3333-444455556666;"))
            .await
            .unwrap();
        server
            .send(Message::text("4.size,1.0,3.640,3.480;3.png,"))
            .await
            .unwrap();
        server
            .send(Message::text(
                "2.14,1.0,1.0,1.0,1.0;0.,4.ping,1.1;4.sync,2.10,1.0;",
            ))
            .await
            .unwrap();
        let batch = out.recv().await.unwrap();
        assert_eq!(
            batch,
            "4.size,1.0,3.640,3.480;3.png,2.14,1.0,1.0,1.0,1.0;4.sync,2.10,1.0;"
        );
    }

    #[cfg(feature = "test-perf")]
    #[tokio::test(start_paused = true)]
    async fn each_batch_is_stamped_from_its_first_message_to_the_queue() {
        let (t, mut server) = pair(1 << 20).await;
        let (stamps_tx, mut stamps) = mpsc::unbounded_channel();
        let (_in, mut out, _task, _) = start_with(t, Control::timed(stamps_tx));
        let t0 = Instant::now();
        server
            .send(Message::text("5.mouse,1.1,1.2;"))
            .await
            .unwrap();
        tokio::time::sleep(Duration::from_millis(5)).await;
        // Ends the first frame and starts the next, which the timer then flushes.
        server
            .send(Message::text("4.sync,1.1;5.mouse,1.3,1.4;"))
            .await
            .unwrap();
        assert_eq!(out.recv().await.unwrap(), "5.mouse,1.1,1.2;4.sync,1.1;");
        let s = stamps.try_recv().expect("a stamp before its batch");
        assert_eq!((s.why, s.bytes), (Flush::Sync, 27));
        assert_eq!(s.first - t0, Duration::ZERO);
        assert_eq!(s.last - t0, Duration::from_millis(5));
        assert!(s.queued >= s.deliver && s.deliver >= s.last);

        assert_eq!(out.recv().await.unwrap(), "5.mouse,1.3,1.4;");
        let s = stamps.try_recv().expect("a stamp before its batch");
        assert_eq!(s.why, Flush::Timer);
        assert_eq!(s.first - t0, Duration::from_millis(5));
        assert_eq!(s.queued - s.first, FRAME_TIME);
    }

    /// G6: guacd sends the next frame's first instruction in the same message as the last
    /// frame's `sync`. It must reach the app inside one display frame, and a frame that spans
    /// messages a few milliseconds apart must still come as one batch.
    #[tokio::test(start_paused = true)]
    async fn what_trails_a_sync_reaches_the_app_inside_a_display_frame() {
        const DISPLAY_FRAME: Duration = Duration::from_millis(16);
        let (t, mut server) = pair(1 << 20).await;
        let (_in, mut out, _task) = start(t);
        let copy = "4.copy,1.0,1.0,1.0,1.8,1.8,2.14,2.-1,1.0,1.0;";
        server
            .send(Message::text(format!("4.sync,1.1;{copy}")))
            .await
            .unwrap();
        assert_eq!(out.recv().await.unwrap(), "4.sync,1.1;");
        let t0 = Instant::now();
        assert_eq!(out.recv().await.unwrap(), copy);
        assert!(t0.elapsed() < DISPLAY_FRAME, "held {:?}", t0.elapsed());

        server
            .send(Message::text("5.mouse,1.1,1.2;"))
            .await
            .unwrap();
        tokio::time::sleep(Duration::from_millis(5)).await;
        server.send(Message::text("4.sync,1.2;")).await.unwrap();
        assert_eq!(out.recv().await.unwrap(), "5.mouse,1.1,1.2;4.sync,1.2;");
    }

    #[tokio::test(start_paused = true)]
    async fn a_part_frame_is_held_one_frame_time_at_most() {
        let (t, mut server) = pair(1 << 20).await;
        let (_in, mut out, _task) = start(t);
        server
            .send(Message::text("5.mouse,2.10,2.20;"))
            .await
            .unwrap();
        let got = tokio::time::timeout(FRAME_TIME * 3, out.recv())
            .await
            .expect("a part frame is flushed after one frame time")
            .unwrap();
        assert_eq!(got, "5.mouse,2.10,2.20;");
    }

    #[tokio::test]
    async fn a_big_frame_goes_in_capped_batches() {
        let (t, mut server) = pair(8 << 20).await;
        let (_in, mut out, _task) = start(t);
        let blob = protocol::encode("blob", &["1", &"A".repeat(100 * 1024)]);
        for _ in 0..12 {
            server.send(Message::text(blob.clone())).await.unwrap();
        }
        server.send(Message::text("4.sync,1.1;")).await.unwrap();
        let mut total = String::new();
        while !total.ends_with("4.sync,1.1;") {
            let b = out.recv().await.unwrap();
            assert!(b.len() < BATCH_MAX + blob.len(), "batch of {}", b.len());
            total.push_str(&b);
        }
        assert_eq!(total.len(), blob.len() * 12 + "4.sync,1.1;".len());
    }

    #[tokio::test(start_paused = true)]
    async fn the_relay_pings_and_answers_nothing_internal_to_the_app() {
        let (t, mut server) = pair(1 << 20).await;
        let (_in, mut out, _task) = start(t);
        let first = text(&mut server).await;
        assert!(first.starts_with("0.,4.ping,"), "{first}");
        tokio::time::advance(PING_EVERY).await;
        let second = text(&mut server).await;
        assert!(second.starts_with("0.,4.ping,"), "{second}");
        // The echo is swallowed.
        server.send(Message::text(first)).await.unwrap();
        assert!(tokio::time::timeout(FRAME_TIME * 4, out.recv())
            .await
            .is_err());
    }

    #[tokio::test(start_paused = true)]
    async fn a_silent_server_times_out() {
        let (t, _server) = pair(1 << 20).await;
        let (_in, _out, task) = start(t);
        let end = task.await.unwrap();
        assert_eq!(
            end,
            TunnelEnd::Dropped("desktops.example stopped answering.".into())
        );
    }

    #[tokio::test]
    async fn input_from_the_app_goes_to_the_server_and_closing_disconnects() {
        let (t, mut server) = pair(1 << 20).await;
        let (input, _out, task) = start(t);
        input.send("3.key,5.65307,1.1;".to_string()).await.unwrap();
        let mut seen = vec![];
        while !seen.iter().any(|s: &String| s.starts_with("3.key")) {
            seen.push(text(&mut server).await);
        }
        drop(input);
        let mut last = String::new();
        while !last.starts_with("10.disconnect") {
            last = text(&mut server).await;
        }
        assert_eq!(task.await.unwrap(), TunnelEnd::Closed);
    }

    #[tokio::test]
    async fn errors_and_disconnects_end_in_plain_words() {
        for (sent, want) in [
            ("5.error,13.Access denied,3.769;", TunnelEnd::SignInNeeded),
            (
                "5.error,7.Timeout,3.514;",
                TunnelEnd::Dropped("The desktop couldn't be reached.".into()),
            ),
            (
                "10.disconnect;",
                TunnelEnd::Ended("The desktop closed the session.".into()),
            ),
        ] {
            let (t, mut server) = pair(1 << 20).await;
            let (_in, mut out, task) = start(t);
            server.send(Message::text(sent)).await.unwrap();
            assert_eq!(task.await.unwrap(), want, "{sent}");
            // The app still gets the instruction, for its own display.
            assert_eq!(out.recv().await.unwrap(), sent);
        }
    }

    #[tokio::test]
    async fn a_close_frame_and_a_broken_stream_end_in_plain_words() {
        let (t, mut server) = pair(1 << 20).await;
        let (_in, _out, task) = start(t);
        server
            .close(Some(tungstenite::protocol::CloseFrame {
                code: tungstenite::protocol::frame::coding::CloseCode::Policy,
                reason: "".into(),
            }))
            .await
            .unwrap();
        assert_eq!(task.await.unwrap(), TunnelEnd::SignInNeeded);

        // The server's status in the reason wins over the code (final review I1).
        let (t, mut server) = pair(1 << 20).await;
        let (_in, _out, task) = start(t);
        server
            .close(Some(tungstenite::protocol::CloseFrame {
                code: tungstenite::protocol::frame::coding::CloseCode::Policy,
                reason: "517".into(),
            }))
            .await
            .unwrap();
        assert_eq!(
            task.await.unwrap(),
            TunnelEnd::Ended("That connection is in use.".into())
        );

        let (t, server) = pair(1 << 20).await;
        let (_in, _out, task) = start(t);
        drop(server);
        assert_eq!(
            task.await.unwrap(),
            TunnelEnd::Dropped("Couldn't reach desktops.example.".into())
        );
    }

    #[tokio::test]
    async fn malformed_server_text_ends_the_tunnel() {
        let (t, mut server) = pair(1 << 20).await;
        let (_in, _out, task) = start(t);
        server.send(Message::text("4.sync;nonsense")).await.unwrap();
        let TunnelEnd::Ended(m) = task.await.unwrap() else {
            panic!("expected an ending")
        };
        assert!(m.contains("can't read"), "{m}");
    }

    #[tokio::test(start_paused = true)]
    async fn a_slow_app_holds_the_server_back_and_memory_stays_bounded() {
        // A small pipe: once the relay stops reading, the server's writes stall.
        let (t, mut server) = pair(64 * 1024).await;
        let (_in, mut out, _task) = start(t);
        let frame = format!(
            "{}4.sync,1.1;",
            protocol::encode("blob", &["1", &"B".repeat(16 * 1024)])
        );
        let sent = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let counter = sent.clone();
        let writer = tokio::spawn(async move {
            for _ in 0..2000 {
                if server.send(Message::text(frame.clone())).await.is_err() {
                    return server;
                }
                counter.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            }
            server
        });
        // The app reads nothing for a while.
        tokio::time::sleep(Duration::from_millis(300)).await;
        let stalled = sent.load(std::sync::atomic::Ordering::SeqCst);
        // Queue + one batch in hand + what fits in the pipe and tungstenite's buffers: far
        // below what the server wanted to send.
        assert!(
            stalled < 100,
            "the server sent {stalled} frames to a stalled app"
        );
        tokio::time::sleep(Duration::from_millis(200)).await;
        assert_eq!(
            sent.load(std::sync::atomic::Ordering::SeqCst),
            stalled,
            "still stalled"
        );
        // Then the app catches up and every frame arrives, in order.
        let mut frames = 0;
        while frames < 2000 {
            let b = out.recv().await.unwrap();
            frames += b.matches("4.sync,1.1;").count();
        }
        assert_eq!(frames, 2000);
        drop(writer.await.unwrap());
    }

    #[test]
    fn only_well_formed_client_instructions_are_sent() {
        assert!(check_from_app("3.key,5.65307,1.1;").is_ok());
        assert!(check_from_app("5.mouse,3.100,3.200,1.1;4.sync,3.123;").is_ok());
        for bad in [
            "",
            "3.key,5.65307,1.1", // cut off
            "garbage",
            "0.,4.ping,1.1;",  // the tunnel's own
            "6.select,3.rdp;", // the handshake is the server's
            "7.connect;",
            "3.img,1.1;", // a server instruction
            // Out of the beta's scope (M3b-R7, review M2): file transfer, audio in, arguments.
            "4.file,1.1,10.text/plain,5.a.txt;",
            "4.pipe,1.1,10.text/plain,1.p;",
            "3.put,1.0,1.1,10.text/plain,1.x;",
            "3.get,1.0,1.x;",
            "5.audio,1.1,9.audio/L16;",
            "4.argv,1.1,10.text/plain,4.name;",
        ] {
            assert!(check_from_app(bad).is_err(), "{bad:?}");
        }
        let huge = protocol::encode("clipboard", &[&"x".repeat(SEND_MAX)]);
        assert!(check_from_app(&huge).is_err());
        // The refusal never echoes the text.
        let e = check_from_app("9.clipboard,6.secret;3.img;")
            .unwrap_err()
            .to_string();
        assert!(!e.contains("secret"), "{e}");
    }

    /// A drop (nobody chose to end it) may be retried; an end the desktop or server chose never is.
    #[test]
    fn drops_are_told_apart_from_ends_the_desktop_chose() {
        let dropped = |e: Option<TunnelEnd>| matches!(e, Some(TunnelEnd::Dropped(_)));
        let chosen = |e: Option<TunnelEnd>| matches!(e, Some(TunnelEnd::Ended(_)));
        for code in [0x0202, 0x0203, 0x0207, 0x0208] {
            assert!(dropped(status_words(code)), "{code:#06x}");
        }
        for code in [
            0x0201, 0x0204, 0x0205, 0x0206, 0x0209, 0x020A, 0x020B, 0x0308, 0x031D, 0x0777,
        ] {
            assert!(chosen(status_words(code)), "{code:#06x}");
        }
        assert!(matches!(close_words(Some(1011), ""), TunnelEnd::Dropped(_)));
        // The server going away or restarting (a gateway redeployed): nobody chose that end.
        assert!(matches!(close_words(Some(1001), ""), TunnelEnd::Dropped(_)));
        assert!(matches!(close_words(Some(1012), ""), TunnelEnd::Dropped(_)));
        assert!(matches!(close_words(Some(1000), ""), TunnelEnd::Ended(_)));
        assert!(matches!(close_words(None, ""), TunnelEnd::Ended(_)));
        assert_eq!(close_words(Some(1008), ""), TunnelEnd::SignInNeeded);
    }

    /// Final review I1: the server's own status rides in the close reason, as a decimal number;
    /// several statuses share close code 1008. The code is only the fallback.
    #[test]
    fn a_close_reads_the_status_in_its_reason_first() {
        let ended = |s: &str| TunnelEnd::Ended(s.to_string());
        for (code, reason, want) in [
            (Some(1008), "517", ended("That connection is in use.")),
            (
                Some(1008),
                "797",
                ended("Too many remote desktop sessions are open."),
            ),
            (Some(1008), "769", TunnelEnd::SignInNeeded),
            (
                Some(1008),
                "771",
                ended("You don't have access to that connection."),
            ),
            (
                Some(1008),
                "513",
                ended("The remote desktop server is too busy. Try again in a moment."),
            ),
            (
                Some(1011),
                "514",
                TunnelEnd::Dropped("The desktop couldn't be reached.".into()),
            ),
            // No status, or not a number: the code decides, as before.
            (Some(1008), "", TunnelEnd::SignInNeeded),
            (Some(1008), "nope", TunnelEnd::SignInNeeded),
            (
                Some(1011),
                "",
                TunnelEnd::Dropped("The remote desktop server failed.".into()),
            ),
            // Success in the reason is a plain end.
            (Some(1000), "0", ended("The desktop closed the session.")),
        ] {
            assert_eq!(close_words(code, reason), want, "{code:?} {reason:?}");
        }
    }

    #[test]
    fn statuses_read_as_plain_words() {
        assert_eq!(status_words(0), None);
        assert_eq!(status_words(0x0301), Some(TunnelEnd::SignInNeeded));
        // Forbidden is about the connection, not the sign-in: only 0x0301 asks to sign in again.
        assert_eq!(
            status_words(0x0303),
            Some(TunnelEnd::Ended(
                "You don't have access to that connection.".into()
            ))
        );
        assert_eq!(
            status_words(0x020B),
            Some(TunnelEnd::Ended("The desktop closed the session.".into()))
        );
        assert_eq!(
            status_words(0x0209),
            Some(TunnelEnd::Ended(
                "The desktop closed the session because it was opened somewhere else.".into()
            ))
        );
        let Some(TunnelEnd::Ended(m)) = status_words(0x0777) else {
            panic!()
        };
        assert!(m.contains("0x0777"), "{m}");
    }

    #[test]
    fn the_tunnel_url_carries_every_parameter_encoded() {
        let base = url::Url::parse("https://h.example/guac/").unwrap();
        let s = Session {
            token: secrecy::SecretString::from("t&k=1".to_string()),
            username: "ana".into(),
            data_source: "postgresql".into(),
            data_sources: vec![],
        };
        let p = TunnelParams {
            data_source: "postgresql".into(),
            connection: "1 2&x".into(),
            width: 1280,
            height: 800,
            dpi: 96,
        };
        let u = tunnel_url(&base, &s, &p).unwrap();
        assert_eq!(
            u.as_str(),
            "wss://h.example/guac/websocket-tunnel?token=t%26k%3D1&GUAC_DATA_SOURCE=postgresql\
             &GUAC_ID=1+2%26x&GUAC_TYPE=c&GUAC_WIDTH=1280&GUAC_HEIGHT=800&GUAC_DPI=96\
             &GUAC_AUDIO=audio%2FL16&GUAC_IMAGE=image%2Fpng&GUAC_IMAGE=image%2Fjpeg\
             &GUAC_IMAGE=image%2Fwebp"
        );
    }

    #[test]
    fn parameters_are_checked() {
        let ok = TunnelParams {
            data_source: "postgresql".into(),
            connection: "1".into(),
            width: 1280,
            height: 800,
            dpi: 96,
        };
        assert!(ok.check().is_ok());
        for bad in [
            TunnelParams {
                connection: String::new(),
                ..ok.clone()
            },
            TunnelParams {
                data_source: String::new(),
                ..ok.clone()
            },
            TunnelParams {
                width: 0,
                ..ok.clone()
            },
            TunnelParams {
                height: 20000,
                ..ok.clone()
            },
            TunnelParams {
                dpi: 0,
                ..ok.clone()
            },
            TunnelParams {
                connection: "x".repeat(300),
                ..ok.clone()
            },
        ] {
            assert!(bad.check().is_err(), "{bad:?}");
        }
    }
}
