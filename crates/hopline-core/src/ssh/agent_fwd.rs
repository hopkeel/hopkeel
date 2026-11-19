//! Agent forwarding: pipes the server's agent channels to the system SSH agent.
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};

use russh::client::Msg;
use russh::Channel;
use tokio::io::{AsyncRead, AsyncWrite};

use super::log::ConnLog;

/// Shared between a connection and its handler. Only the connection a shell was opened on (the
/// route's final hop) is ever `allowed`; jump hops keep refusing agent channels.
pub(crate) struct AgentFwd {
    pub(crate) allowed: AtomicBool,
    /// Overrides the agent location (tests); `None` means `SSH_AUTH_SOCK` / the OpenSSH pipe.
    pub(crate) sock: Option<PathBuf>,
    // shortcut: the connect attempt's log; a pooled connection reused later warns into that
    // stale log, upgrade when the pool hands connections a fresh log.
    pub(crate) log: ConnLog,
}

impl AgentFwd {
    pub(crate) fn allow(&self) {
        self.allowed.store(true, Ordering::Relaxed);
    }

    /// Whether to open the channel; `None` (and a warning) when forwarding was not asked for
    /// or no agent is reachable.
    pub(crate) async fn open(&self) -> Option<impl AsyncRead + AsyncWrite + Unpin + Send> {
        if !self.allowed.load(Ordering::Relaxed) {
            self.log
                .warn("agent channel refused: forwarding is not enabled for this hop");
            return None;
        }
        match connect(self.sock.clone()).await {
            Ok(s) => Some(s),
            Err(e) => {
                self.log
                    .warn(format!("agent channel refused: no local agent ({e})"));
                None
            }
        }
    }
}

#[cfg(unix)]
async fn connect(sock: Option<PathBuf>) -> std::io::Result<tokio::net::UnixStream> {
    let path = sock
        .or_else(|| std::env::var_os("SSH_AUTH_SOCK").map(PathBuf::from))
        .ok_or_else(|| std::io::Error::other("SSH_AUTH_SOCK is not set"))?;
    tokio::net::UnixStream::connect(path).await
}

/// shortcut: compile-checked only (CI); never run against a live Windows agent.
#[cfg(windows)]
async fn connect(
    pipe: Option<PathBuf>,
) -> std::io::Result<tokio::net::windows::named_pipe::NamedPipeClient> {
    let pipe = pipe.map_or_else(
        || r"\\.\pipe\openssh-ssh-agent".into(),
        |p| p.into_os_string(),
    );
    tokio::net::windows::named_pipe::ClientOptions::new().open(pipe)
}

/// Copies both ways until either side closes.
pub(crate) fn pipe(
    channel: Channel<Msg>,
    mut agent: impl AsyncRead + AsyncWrite + Unpin + Send + 'static,
) {
    tokio::spawn(async move {
        let mut ch = channel.into_stream();
        let _ = tokio::io::copy_bidirectional(&mut ch, &mut agent).await;
    });
}
