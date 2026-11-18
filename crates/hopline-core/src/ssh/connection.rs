//! One authenticated SSH session to one hop.
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use russh::client::{self, Handle};
use russh::keys::PublicKeyOrCertificate;
use tokio::io::{AsyncRead, AsyncWrite};
use tokio::net::TcpStream;

use super::auth::{authenticate, Hop, HostKeyDecision, Prompter};
use super::known_hosts::{fingerprint, randomart, HostKeyStatus, KnownHosts};
use crate::error::{CoreError, Result};
use crate::model::{EntityId, KnownHostEntry};
use crate::vault::paths::slugify;

/// Covers TCP connect, key exchange, host-key prompt and authentication.
const CONNECT_TIMEOUT: Duration = Duration::from_secs(15);
const KEEPALIVE: Duration = Duration::from_secs(15);
const KEEPALIVE_MISSES: usize = 3;

/// Any byte stream the SSH handshake can run over.
pub trait SshStream: AsyncRead + AsyncWrite + Unpin + Send + 'static {}
impl<T: AsyncRead + AsyncWrite + Unpin + Send + 'static> SshStream for T {}

pub enum Transport {
    /// Dial `host:port` directly.
    Tcp,
    /// An already-open stream, e.g. a `direct-tcpip` channel on the previous hop
    /// (`russh::ChannelStream`). `host`/`port` are then only used for host-key lookup.
    Stream(Box<dyn SshStream>),
}

pub struct Connection {
    pub(crate) handle: Handle<Client>,
}

pub(crate) struct Client {
    hop: String,
    host: String,
    port: u16,
    known: KnownHosts,
    prompter: Arc<dyn Prompter>,
    save: Arc<Mutex<Option<KnownHostEntry>>>,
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
        match self.known.check(&self.host, self.port, &key) {
            HostKeyStatus::Trusted => Ok(true),
            HostKeyStatus::Mismatch { expected } => Err(CoreError::HostKeyMismatch {
                hop: self.hop.clone(),
                host: self.host.clone(),
                port: self.port,
                presented: fp,
                expected,
            }),
            HostKeyStatus::Unknown => {
                let art = randomart(&key);
                let decision = self
                    .prompter
                    .host_key(&self.hop, &self.host, self.port, &fp, &art)
                    .await;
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
}

impl Connection {
    /// Handshake, host-key check and authentication within 15 s. Returns the entry to
    /// persist when the user chose `AcceptAndSave` for an unknown host key.
    pub async fn connect(
        hop: Hop,
        known: &KnownHosts,
        prompter: Arc<dyn Prompter>,
        transport: Transport,
    ) -> Result<(Connection, Option<KnownHostEntry>)> {
        Self::connect_with_agent_socket(hop, known, prompter, transport, None).await
    }

    /// `connect` with an explicit agent socket (pipe on Windows), so tests need not
    /// touch the process environment.
    #[doc(hidden)]
    pub async fn connect_with_agent_socket(
        hop: Hop,
        known: &KnownHosts,
        prompter: Arc<dyn Prompter>,
        transport: Transport,
        agent_sock: Option<PathBuf>,
    ) -> Result<(Connection, Option<KnownHostEntry>)> {
        let attempt = Self::establish(hop, known, prompter, transport, agent_sock);
        tokio::time::timeout(CONNECT_TIMEOUT, attempt)
            .await
            .map_err(|_| CoreError::Timeout)?
    }

    async fn establish(
        hop: Hop,
        known: &KnownHosts,
        prompter: Arc<dyn Prompter>,
        transport: Transport,
        agent_sock: Option<PathBuf>,
    ) -> Result<(Connection, Option<KnownHostEntry>)> {
        let config = Arc::new(client::Config {
            keepalive_interval: Some(KEEPALIVE),
            keepalive_max: KEEPALIVE_MISSES,
            ..Default::default()
        });
        let save = Arc::new(Mutex::new(None));
        let handler = Client {
            hop: hop.label.clone(),
            host: hop.host.clone(),
            port: hop.port,
            known: known.clone(),
            prompter: prompter.clone(),
            save: save.clone(),
        };
        let mut handle = match transport {
            Transport::Tcp => {
                let tcp = TcpStream::connect((hop.host.as_str(), hop.port)).await?;
                tcp.set_nodelay(true)?;
                client::connect_stream(config, tcp, handler).await?
            }
            Transport::Stream(s) => client::connect_stream(config, s, handler).await?,
        };
        authenticate(&mut handle, &hop, &*prompter, agent_sock).await?;
        let entry = save.lock().unwrap_or_else(|e| e.into_inner()).take();
        Ok((Connection { handle }, entry))
    }
}
