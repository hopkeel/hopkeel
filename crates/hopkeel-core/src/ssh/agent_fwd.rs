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
    pub(crate) fn is_allowed(&self) -> bool {
        self.allowed.load(Ordering::Relaxed)
    }

    /// Whether to open the channel; `None` (and a warning) when forwarding was not asked for
    /// or no agent is reachable.
    pub(crate) async fn open(&self) -> Option<impl AsyncRead + AsyncWrite + Unpin + Send> {
        if !self.is_allowed() {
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
        // Either side closing ends the pipe, often with a reset; nothing to report.
        let _ = tokio::io::copy_bidirectional(&mut ch, &mut agent).await;
    });
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;

    /// The handler's decision: a reachable agent is still refused unless the connection was dialled
    /// for forwarding.
    #[tokio::test]
    async fn an_unallowed_connection_refuses_even_with_a_reachable_agent() {
        let dir = tempfile::tempdir().unwrap();
        let sock = dir.path().join("a.sock");
        let _listener = tokio::net::UnixListener::bind(&sock).unwrap();
        let fwd = |allowed: bool| AgentFwd {
            allowed: allowed.into(),
            sock: Some(sock.clone()),
            log: ConnLog::off(),
        };
        assert!(fwd(false).open().await.is_none());
        assert!(fwd(true).open().await.is_some());
    }
}
