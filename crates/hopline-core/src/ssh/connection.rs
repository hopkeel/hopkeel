//! One authenticated SSH session to one hop.
use std::collections::HashMap;
use std::future::Future;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use async_trait::async_trait;
use russh::client::{self, Handle};
use russh::keys::{Algorithm, PublicKeyOrCertificate};
use secrecy::SecretString;
use tokio::io::{AsyncRead, AsyncWrite};
use tokio::net::TcpStream;
use tokio::sync::{mpsc, oneshot, watch};
use tokio::time::Instant;

use super::agent_fwd::{pipe, AgentFwd};
use super::auth::{authenticate, Hop, HostKeyDecision, Prompter};
use super::known_hosts::{fingerprint, randomart, HostKeyStatus, KnownHosts};
use super::log::{ConnLog, MAX_CHARS};
use super::os_detect::clean;
use crate::error::{CoreError, Result};
use crate::model::{EntityId, KnownHostEntry};
use crate::vault::paths::slugify;

/// Covers TCP connect, key exchange and authentication; time spent in prompts is not counted.
pub(crate) const CONNECT_TIMEOUT: Duration = Duration::from_secs(15);
const KEEPALIVE: Duration = Duration::from_secs(15);
/// russh fails on the tick after more than this many unanswered keepalives: with 15 s and 2,
/// a silent drop is detected after ~45 s.
const KEEPALIVE_MISSES: usize = 2;

/// Any byte stream the SSH handshake can run over.
pub trait SshStream: AsyncRead + AsyncWrite + Unpin + Send + 'static {}
impl<T: AsyncRead + AsyncWrite + Unpin + Send + 'static> SshStream for T {}

/// How a hop's SSH session reaches its server.
pub enum Transport {
    /// Dial `host:port` directly.
    Tcp,
    /// An already-open stream, e.g. a `direct-tcpip` channel on the previous hop
    /// (`russh::ChannelStream`). `host`/`port` are then only used for host-key lookup.
    Stream(Box<dyn SshStream>),
}

/// An authenticated SSH session to one hop, holding the hop it is tunnelled through alive.
pub struct Connection {
    pub(crate) handle: Handle<Client>,
    pub(crate) label: String,
    /// `user@host:port` of the server this session reached (the hop's own spelling).
    endpoint: String,
    /// The hop this one is tunnelled through; kept alive as long as this connection is.
    pub(crate) parent: Option<Arc<Connection>>,
    /// Its sender lives in the session's handler, so it is dropped when the session ends.
    alive: watch::Receiver<()>,
    pub(crate) agent: Arc<AgentFwd>,
    pub(crate) forwards: Forwards,
    /// The server's SSH version banner, set at the first key exchange.
    server_id: ServerId,
}

/// Sanitised, capped server banner (`SSH-2.0-OpenSSH_9.6p1 …`): untrusted text.
type ServerId = Arc<std::sync::OnceLock<String>>;

/// Remote forwards of one session, by the port the server listens on; each entry feeds the
/// `forwarded-tcpip` channels of its tunnel. A channel for a port not in here is refused.
// shortcut: keyed by port alone (not bind address): the server reports the address in its own
// spelling ("localhost" vs "127.0.0.1"); upgrade if one session needs two binds on one port.
pub(crate) type Forwards = Arc<Mutex<HashMap<u32, mpsc::Sender<russh::Channel<client::Msg>>>>>;

/// Where a host key accepted with `AcceptAndSave` lands, owned by the caller.
pub(crate) type Saved = Arc<Mutex<Option<KnownHostEntry>>>;

pub(crate) struct Client {
    hop: String,
    host: String,
    port: u16,
    known: KnownHosts,
    prompter: Arc<dyn Prompter>,
    save: Saved,
    /// Resolves when `connect` returns or is dropped, so a pending prompt is dropped too
    /// instead of outliving the attempt inside russh's session task.
    cancel: oneshot::Receiver<()>,
    /// This attempt's log, taken when the first key exchange is done: a pooled connection
    /// outlives the attempt and must not write into its log on a later rekey.
    log: Option<ConnLog>,
    _alive: watch::Sender<()>,
    agent: Arc<AgentFwd>,
    forwards: Forwards,
    server_id: ServerId,
}

impl Client {
    fn log(&self, f: impl FnOnce(&ConnLog)) {
        if let Some(l) = &self.log {
            f(l);
        }
    }
}

/// Connect deadline that stands still while a prompt waits for the user.
#[derive(Clone, Copy)]
struct Clock {
    deadline: Instant,
    paused_at: Option<Instant>,
}

/// Wraps the caller's prompter so every prompt pauses the connect deadline.
struct Timed {
    inner: Arc<dyn Prompter>,
    clock: Arc<watch::Sender<Clock>>,
}

impl Timed {
    async fn paused<T>(&self, f: impl Future<Output = T>) -> T {
        self.clock
            .send_modify(|c| c.paused_at = Some(Instant::now()));
        let r = f.await;
        self.clock.send_modify(|c| {
            if let Some(t) = c.paused_at.take() {
                c.deadline += t.elapsed();
            }
        });
        r
    }
}

#[async_trait]
impl Prompter for Timed {
    async fn host_key(
        &self,
        hop: &str,
        host: &str,
        port: u16,
        fingerprint: &str,
        randomart: &str,
    ) -> HostKeyDecision {
        self.paused(self.inner.host_key(hop, host, port, fingerprint, randomart))
            .await
    }
    async fn keyboard_interactive(
        &self,
        hop: &str,
        name: &str,
        instructions: &str,
        prompts: Vec<super::auth::KiQuestion>,
    ) -> Option<Vec<SecretString>> {
        self.paused(
            self.inner
                .keyboard_interactive(hop, name, instructions, prompts),
        )
        .await
    }
    async fn key_passphrase(&self, hop: &str) -> Option<SecretString> {
        self.paused(self.inner.key_passphrase(hop)).await
    }
}

impl client::Handler for Client {
    type Error = CoreError;

    async fn check_server_key(
        &mut self,
        key: &PublicKeyOrCertificate,
    ) -> std::result::Result<bool, CoreError> {
        let PublicKeyOrCertificate::PublicKey { key, .. } = key else {
            return Err(CoreError::Ssh("host certificates are not supported".into()));
        };
        // russh uses a newer ssh-key than `KnownHosts`; cross over via the OpenSSH line.
        let bad = |e: ssh_key::Error| CoreError::Ssh(format!("bad host key: {e}"));
        let line =
            russh::keys::PublicKey::to_openssh(key).map_err(|e| CoreError::Ssh(e.to_string()))?;
        let key = ssh_key::PublicKey::from_openssh(&line).map_err(bad)?;
        let fp = fingerprint(&key);
        let seen = format!("host key {} {fp}", key.algorithm().as_str());
        match self.known.check(&self.host, self.port, &key) {
            HostKeyStatus::Trusted => {
                self.log(|l| l.info(format!("{seen} · known, matches")));
                Ok(true)
            }
            HostKeyStatus::Mismatch { expected, sources } => {
                self.log(|l| l.error(format!("{seen} · CHANGED: does not match the pinned key")));
                Err(CoreError::HostKeyMismatch(Box::new(
                    crate::error::Mismatch {
                        hop: self.hop.clone(),
                        host: self.host.clone(),
                        port: self.port,
                        presented: fp,
                        expected,
                        sources,
                    },
                )))
            }
            HostKeyStatus::Unknown => {
                self.log(|l| l.info(format!("{seen} · new, asking")));
                let art = randomart(&key);
                let decision = tokio::select! {
                    d = self.prompter.host_key(&self.hop, &self.host, self.port, &fp, &art) => d,
                    _ = &mut self.cancel => return Err(CoreError::Ssh("connect cancelled".into())),
                };
                self.log(|l| match decision {
                    HostKeyDecision::AcceptOnce => l.info("host key accepted once"),
                    HostKeyDecision::AcceptAndSave => l.info("host key accepted and saved"),
                    HostKeyDecision::Reject => l.warn("host key rejected"),
                });
                match decision {
                    HostKeyDecision::AcceptOnce => Ok(true),
                    HostKeyDecision::AcceptAndSave => {
                        *self.save.lock().unwrap_or_else(|e| e.into_inner()) =
                            Some(KnownHostEntry {
                                id: EntityId::new(),
                                slug: slugify(&format!("{}-{}", self.host, self.port)),
                                host: self.host.clone(),
                                port: self.port,
                                key_type: key.algorithm().as_str().into(),
                                public_key: key.to_openssh().map_err(bad)?,
                            });
                        Ok(true)
                    }
                    HostKeyDecision::Reject => Err(CoreError::HostKeyRejected),
                }
            }
        }
    }

    async fn kex_done(
        &mut self,
        _shared_secret: Option<&[u8]>,
        names: &russh::Names,
        session: &mut client::Session,
    ) -> std::result::Result<(), CoreError> {
        let id = String::from_utf8_lossy(session.remote_sshid());
        let _ = self.server_id.set(clean(&id, MAX_CHARS));
        if let Some(l) = self.log.take() {
            l.info(format!(
                "kex {} · cipher {}",
                names.kex.as_ref(),
                names.cipher.as_ref()
            ));
        }
        Ok(())
    }

    async fn server_channel_open_agent_forward(
        &mut self,
        channel: russh::Channel<client::Msg>,
        reply: russh::client::ChannelOpenHandle,
        _session: &mut client::Session,
    ) -> std::result::Result<(), CoreError> {
        match self.agent.open().await {
            Some(agent) => {
                reply.accept().await;
                pipe(channel, agent);
            }
            // Dropping the handle rejects the channel.
            None => drop(reply),
        }
        Ok(())
    }

    async fn server_channel_open_forwarded_tcpip(
        &mut self,
        channel: russh::Channel<client::Msg>,
        _connected_address: &str,
        connected_port: u32,
        _originator_address: &str,
        _originator_port: u32,
        reply: russh::client::ChannelOpenHandle,
        _session: &mut client::Session,
    ) -> std::result::Result<(), CoreError> {
        let tx = self
            .forwards
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .get(&connected_port)
            .cloned();
        // Dropping the handle rejects the channel: no tunnel owns this port, or it is swamped.
        match tx.as_ref().and_then(|t| t.try_reserve().ok()) {
            Some(slot) => {
                reply.accept().await;
                slot.send(channel);
            }
            None => drop(reply),
        }
        Ok(())
    }
}

/// A pinned `ssh-rsa` key is negotiated as rsa-sha2-512/256.
fn key_type(a: &Algorithm) -> &str {
    match a {
        Algorithm::Rsa { .. } => "ssh-rsa",
        a => a.as_str(),
    }
}

/// `pinned` holds key types already pinned for this hop (`KnownHosts::algorithms_for`); they
/// are offered first, keeping russh's order otherwise.
fn config(pinned: &[String]) -> client::Config {
    let mut preferred = russh::Preferred::default();
    // No ssh-rsa (SHA-1) host-key signatures; rsa-sha2-256/512 stay.
    let (mut first, rest): (Vec<_>, Vec<_>) = preferred
        .key
        .iter()
        .filter(|a| **a != Algorithm::Rsa { hash: None })
        .cloned()
        .partition(|a| pinned.iter().any(|p| p == key_type(a)));
    first.extend(rest);
    preferred.key = first.into();
    client::Config {
        keepalive_interval: Some(KEEPALIVE),
        keepalive_max: KEEPALIVE_MISSES,
        preferred,
        ..Default::default()
    }
}

impl Connection {
    /// The hop's label, as shown to the user.
    pub fn label(&self) -> &str {
        &self.label
    }

    /// `user@host:port` of the server: identifies it across connections.
    pub fn endpoint(&self) -> &str {
        &self.endpoint
    }

    /// The server's SSH version banner, sanitised and capped; None before the key exchange.
    pub fn server_id(&self) -> Option<&str> {
        self.server_id.get().map(String::as_str)
    }

    /// True once the session has ended (set before its channels are torn down).
    pub fn is_closed(&self) -> bool {
        self.handle.is_closed()
    }

    /// Whether the peer still answers: a reply-requiring keepalive within `limit`.
    pub(crate) async fn answers(&self, limit: Duration) -> bool {
        // `send_ping` also returns Ok when the session dies before the reply; recheck.
        matches!(
            tokio::time::timeout(limit, self.handle.send_ping()).await,
            Ok(Ok(()))
        ) && !self.is_closed()
    }

    /// Resolves when the session has ended, for any reason.
    pub async fn closed(&self) {
        let mut rx = self.alive.clone();
        while rx.changed().await.is_ok() {}
    }

    /// Handshake, host-key check and authentication within 15 s. Returns the entry to
    /// persist when the user chose `AcceptAndSave` for an unknown host key.
    pub async fn connect(
        hop: Hop,
        known: &KnownHosts,
        prompter: Arc<dyn Prompter>,
        transport: Transport,
    ) -> Result<(Connection, Option<KnownHostEntry>)> {
        Self::connect_with(hop, known, prompter, transport, None, CONNECT_TIMEOUT).await
    }

    /// `connect` with an explicit agent socket (pipe on Windows) and timeout, so tests
    /// need not touch the process environment or wait 15 s.
    #[doc(hidden)]
    pub async fn connect_with(
        hop: Hop,
        known: &KnownHosts,
        prompter: Arc<dyn Prompter>,
        transport: Transport,
        agent_sock: Option<PathBuf>,
        limit: Duration,
    ) -> Result<(Connection, Option<KnownHostEntry>)> {
        let save = Saved::default();
        let conn = Self::connect_reporting(
            hop,
            known,
            prompter,
            transport,
            agent_sock,
            limit,
            save.clone(),
            &ConnLog::off(),
            || {},
        )
        .await?;
        let entry = save.lock().unwrap_or_else(|e| e.into_inner()).take();
        Ok((conn, entry))
    }

    /// `connect_with` that calls `on_auth` once the host key is accepted and
    /// authentication starts. A key accepted with `AcceptAndSave` is put in `save` as soon as
    /// it is accepted, so it is there even when authentication then fails.
    #[expect(
        clippy::too_many_arguments,
        reason = "crate-internal; each argument is a distinct dial input, and connect_with is the public front"
    )]
    pub(crate) async fn connect_reporting(
        hop: Hop,
        known: &KnownHosts,
        prompter: Arc<dyn Prompter>,
        transport: Transport,
        agent_sock: Option<PathBuf>,
        limit: Duration,
        save: Saved,
        log: &ConnLog,
        on_auth: impl FnOnce() + Send,
    ) -> Result<Connection> {
        let (clock, mut tick) = watch::channel(Clock {
            deadline: Instant::now() + limit,
            paused_at: None,
        });
        let clock = Arc::new(clock);
        let prompter = Arc::new(Timed {
            inner: prompter,
            clock: clock.clone(),
        });
        let attempt = Self::establish(
            hop, known, prompter, transport, agent_sock, save, log, on_auth,
        );
        tokio::pin!(attempt);
        loop {
            let c = *tick.borrow_and_update();
            tokio::select! {
                r = &mut attempt => return r,
                _ = tokio::time::sleep_until(c.deadline), if c.paused_at.is_none() => {
                    return Err(CoreError::Timeout)
                }
                _ = tick.changed() => {}
            }
        }
    }

    #[expect(
        clippy::too_many_arguments,
        reason = "connect_reporting's inputs passed through one to one"
    )]
    async fn establish(
        hop: Hop,
        known: &KnownHosts,
        prompter: Arc<dyn Prompter>,
        transport: Transport,
        agent_sock: Option<PathBuf>,
        save: Saved,
        log: &ConnLog,
        on_auth: impl FnOnce() + Send,
    ) -> Result<Connection> {
        let config = Arc::new(config(&known.algorithms_for(&hop.host, hop.port)));
        // Dropped when this attempt ends, which cancels a host-key prompt still pending.
        let (_cancel, cancel) = oneshot::channel();
        let (alive_tx, alive) = watch::channel(());
        let agent = Arc::new(AgentFwd {
            allowed: hop.agent_forward.into(),
            sock: agent_sock.clone(),
            log: log.clone(),
        });
        let forwards = Forwards::default();
        let server_id = ServerId::default();
        let handler = Client {
            hop: hop.label.clone(),
            host: hop.host.clone(),
            port: hop.port,
            known: known.clone(),
            prompter: prompter.clone(),
            save: save.clone(),
            cancel,
            log: Some(log.clone()),
            _alive: alive_tx,
            agent: agent.clone(),
            forwards: forwards.clone(),
            server_id: server_id.clone(),
        };
        let mut handle = match transport {
            Transport::Tcp => {
                let tcp = TcpStream::connect((hop.host.as_str(), hop.port)).await?;
                tcp.set_nodelay(true)?;
                if let Ok(a) = tcp.peer_addr() {
                    if hop.host.parse::<std::net::IpAddr>().is_err() {
                        log.info(format!("resolve {} → {}", hop.host, a.ip()));
                    }
                    log.info(format!("tcp {a} connected"));
                }
                client::connect_stream(config, tcp, handler).await?
            }
            Transport::Stream(s) => client::connect_stream(config, s, handler).await?,
        };
        on_auth();
        authenticate(&mut handle, &hop, &*prompter, agent_sock, log).await?;
        Ok(Connection {
            handle,
            endpoint: format!("{}@{}:{}", hop.username, hop.host, hop.port),
            label: hop.label,
            parent: None,
            alive,
            agent,
            forwards,
            server_id,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::super::auth::tests::{hop, Asks};
    use super::*;
    use russh::keys::Algorithm;
    use std::sync::atomic::AtomicU32;

    fn names(c: &client::Config) -> Vec<&str> {
        c.preferred.key.iter().map(|a| a.as_str()).collect()
    }

    #[test]
    fn config_puts_pinned_host_key_types_first() {
        let default = config(&[]);
        assert_eq!(names(&default)[0], "ssh-ed25519");
        let ec = config(&["ecdsa-sha2-nistp256".into()]);
        assert_eq!(names(&ec)[0], "ecdsa-sha2-nistp256");
        assert_eq!(ec.preferred.key.len(), default.preferred.key.len());
        let rsa = config(&["ssh-rsa".into(), "ssh-ed25519".into()]);
        let n = names(&rsa);
        assert_eq!(&n[..3], ["ssh-ed25519", "rsa-sha2-512", "rsa-sha2-256"]);
        assert!(!rsa.preferred.key.contains(&Algorithm::Rsa { hash: None }));
        // Every default algorithm is kept, nothing is added.
        let mut a = n.clone();
        let mut b = names(&default);
        a.sort();
        b.sort();
        assert_eq!(a, b);
    }

    #[test]
    fn config_never_offers_sha1_host_keys() {
        let c = config(&[]);
        assert!(!c.preferred.key.contains(&Algorithm::Rsa { hash: None }));
        assert!(c.preferred.key.contains(&Algorithm::Rsa {
            hash: Some(russh::keys::HashAlg::Sha256)
        }));
        assert_eq!(c.keepalive_interval, Some(KEEPALIVE));
        assert_eq!(c.keepalive_max, KEEPALIVE_MISSES);
    }

    #[tokio::test]
    async fn silent_server_times_out() {
        let (stream, _peer) = tokio::io::duplex(1024);
        let known = KnownHosts::new(vec![], Some("/nonexistent/known_hosts".into())).unwrap();
        let r = Connection::connect_with(
            hop(),
            &known,
            Arc::new(Asks(AtomicU32::new(0))),
            Transport::Stream(Box::new(stream)),
            None,
            Duration::from_millis(300),
        )
        .await;
        assert!(matches!(r, Err(CoreError::Timeout)), "{:?}", r.err());
    }
}
