//! `hopkeel-ssh`: a stateful smart subtransport running `git-upload-pack` / `git-receive-pack`
//! on an exec channel of the app's own russh connection. libgit2 calls in on a blocking thread;
//! each read and write bridges to the connection's runtime with `Handle::block_on`.
use std::io::{Read, Write};
use std::sync::Arc;
use std::time::Duration;

use async_trait::async_trait;
use git2::transport::{Service, SmartSubtransport, SmartSubtransportStream};
use secrecy::SecretString;
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};
use tokio::runtime::Handle;

use super::{lookup, Entry, RemoteUrl, IDLE_TIMEOUT};
use crate::ssh::known_hosts::KnownHosts;
use crate::ssh::{Connection, Hop, HostKeyDecision, KiQuestion, Prompter, Transport};
use crate::{CoreError, Result};

pub(super) struct Sub;

struct Stream<S> {
    /// Always `Some` until dropped.
    s: Option<S>,
    rt: Handle,
    /// A read or write making no progress this long fails (`IDLE_TIMEOUT`).
    idle: Duration,
    entry: Arc<Entry>,
}

fn gone() -> std::io::Error {
    std::io::Error::other("hopkeel-ssh: stream closed")
}

impl<S> Drop for Stream<S> {
    fn drop(&mut self) {
        // russh closes the channel from its drop with `tokio::spawn`, which needs a runtime
        // context; libgit2 may free the stream on a thread without one.
        let _rt = self.rt.enter();
        drop(self.s.take());
    }
}

/// Run one I/O step on the connection's runtime, bounded by the idle timeout.
fn bounded<T>(
    rt: &Handle,
    idle: Duration,
    entry: &Entry,
    step: impl std::future::Future<Output = std::io::Result<T>>,
) -> std::io::Result<T> {
    // The timer is made inside block_on: the calling thread may have no runtime context.
    match rt.block_on(async { tokio::time::timeout(idle, step).await }) {
        Ok(r) => r,
        Err(_) => {
            entry.fail(CoreError::Timeout);
            Err(std::io::Error::new(
                std::io::ErrorKind::TimedOut,
                "hopkeel-ssh: the server stopped responding",
            ))
        }
    }
}

impl<S: AsyncRead + AsyncWrite + Unpin> Read for Stream<S> {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        let s = self.s.as_mut().ok_or_else(gone)?;
        bounded(&self.rt, self.idle, &self.entry, s.read(buf))
    }
}

impl<S: AsyncRead + AsyncWrite + Unpin> Write for Stream<S> {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        let s = self.s.as_mut().ok_or_else(gone)?;
        bounded(&self.rt, self.idle, &self.entry, s.write(buf))
    }
    fn flush(&mut self) -> std::io::Result<()> {
        let s = self.s.as_mut().ok_or_else(gone)?;
        bounded(&self.rt, self.idle, &self.entry, s.flush())
    }
}

/// `path` as one POSIX shell word.
fn quote(path: &str) -> String {
    format!("'{}'", path.replace('\'', r"'\''"))
}

/// Does `endpoint` (`user@host:port`, as the connection spells it) name `host:port`? Hosts compare
/// without case and IPv6 brackets.
fn same_server(endpoint: &str, host: &str, port: u16) -> bool {
    let at = endpoint.rsplit_once('@').map_or(endpoint, |(_, a)| a);
    let Some((h, p)) = at.rsplit_once(':') else {
        return false;
    };
    let bare = |s: &str| {
        s.trim_start_matches('[')
            .trim_end_matches(']')
            .to_ascii_lowercase()
    };
    p.parse::<u16>() == Ok(port) && bare(h) == bare(host)
}

fn err(e: impl std::fmt::Display) -> git2::Error {
    git2::Error::from_str(&e.to_string())
}

impl SmartSubtransport for Sub {
    fn action(
        &self,
        url: &str,
        action: Service,
    ) -> std::result::Result<Box<dyn SmartSubtransportStream>, git2::Error> {
        let entry = lookup(url)?;
        let ctx = entry.ctx.clone();
        let RemoteUrl::Ssh {
            host, port, path, ..
        } = &ctx.url
        else {
            return Err(err("hopkeel-ssh: not an ssh repository address"));
        };
        // Core never dials on its own: the app's route code owns host keys and identities.
        let Some(conn) = &ctx.ssh else {
            return Err(err("hopkeel-ssh: no ssh connection for this repository"));
        };
        // A connection to another server than the URL names would send the vault there.
        if !same_server(conn.endpoint(), host, *port) {
            let why = "the ssh connection is not to the repository's host and port";
            // Typed, so the sync engine reports it instead of taking it for "offline".
            entry.fail(CoreError::InvalidInput(why.into()));
            return Err(err(why));
        }
        // git2 reuses the stream for UploadPack/ReceivePack after the matching *Ls action.
        let cmd = match action {
            Service::UploadPackLs | Service::UploadPack => "git-upload-pack",
            Service::ReceivePackLs | Service::ReceivePack => "git-receive-pack",
        };
        let rt = ctx.rt.clone();
        // A channel dropped on an error path closes itself through `tokio::spawn` (see Drop).
        let _rt = rt.enter();
        // shortcut: the server's stderr (e.g. "repository not found") is dropped, so a bad path
        // shows as libgit2's early-EOF error; capture extended data if users need the reason.
        let ch = rt
            .block_on(conn.handle.channel_open_session())
            .map_err(err)?;
        rt.block_on(ch.exec(true, format!("{cmd} {}", quote(path))))
            .map_err(err)?;
        Ok(Box::new(Stream {
            s: Some(ch.into_stream()),
            rt: rt.clone(),
            idle: IDLE_TIMEOUT,
            entry: entry.clone(),
        }))
    }

    fn close(&self) -> std::result::Result<(), git2::Error> {
        Ok(())
    }
}

/// Never asks: an unknown host key is rejected, credentials prompts are declined.
struct NoPrompt;

#[async_trait]
impl Prompter for NoPrompt {
    async fn host_key(&self, _: &str, _: &str, _: u16, _: &str, _: &str) -> HostKeyDecision {
        HostKeyDecision::Reject
    }
    async fn keyboard_interactive(
        &self,
        _: &str,
        _: &str,
        _: &str,
        _: Vec<KiQuestion>,
    ) -> Option<Vec<SecretString>> {
        None
    }
    async fn key_passphrase(&self, _: &str) -> Option<SecretString> {
        None
    }
}

/// Dial `hop` with strict host-key checking and no prompts: a key not in `known` is refused
/// (`HostKeyRejected`), a changed one is `HostKeyMismatch`. Asking the user is the app's job,
/// through its own route code.
pub async fn dial_strict(hop: Hop, known: &KnownHosts) -> Result<Connection> {
    let (conn, saved) = Connection::connect(hop, known, Arc::new(NoPrompt), Transport::Tcp).await?;
    if saved.is_some() {
        return Err(CoreError::Internal("strict dial saved a host key".into()));
    }
    Ok(conn)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_connection_must_reach_the_remotes_host_and_port() {
        assert!(same_server("git@Example.org:22", "example.org", 22));
        assert!(same_server("git@::1:2201", "::1", 2201));
        assert!(same_server("git@[::1]:2201", "::1", 2201));
        assert!(!same_server("git@example.org:2222", "example.org", 22));
        assert!(!same_server("git@evil.org:22", "example.org", 22));
        assert!(!same_server("git@example.org", "example.org", 22));
        assert!(!same_server("git@a@example.org.evil:22", "example.org", 22));
    }

    #[test]
    fn quote_makes_one_shell_word() {
        assert_eq!(quote("/srv/v.git"), "'/srv/v.git'");
        assert_eq!(quote("a'b; rm -rf ~"), r"'a'\''b; rm -rf ~'");
    }
}

#[cfg(test)]
mod stall_tests {
    use std::time::{Duration, Instant};

    use super::super::{with_ctx, TransportCtx};
    use super::*;

    #[test]
    fn a_stalled_server_times_out_and_is_recorded() {
        let rt = tokio::runtime::Builder::new_multi_thread()
            .enable_all()
            .build()
            .unwrap();
        let (ours, mut theirs) = tokio::io::duplex(64);
        // One byte, then silence (the peer stays open).
        rt.block_on(theirs.write_all(b"x")).unwrap();
        let (_url, guard) = with_ctx(TransportCtx {
            url: RemoteUrl::parse("git@h:v.git").unwrap(),
            ssh: None,
            https: None,
            rt: rt.handle().clone(),
        });
        let mut s = Stream {
            s: Some(ours),
            rt: rt.handle().clone(),
            idle: Duration::from_millis(200),
            entry: guard.entry.clone(),
        };
        let mut buf = [0u8; 8];
        assert_eq!(s.read(&mut buf).unwrap(), 1);
        let t = Instant::now();
        let e = s.read(&mut buf).unwrap_err();
        assert_eq!(e.kind(), std::io::ErrorKind::TimedOut);
        assert!(t.elapsed() < Duration::from_secs(5));
        assert!(matches!(guard.take_failure(), Some(CoreError::Timeout)));
        drop(s);
        drop(theirs);
    }
}
