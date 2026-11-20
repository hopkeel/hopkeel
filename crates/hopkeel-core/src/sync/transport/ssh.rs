//! `hopkeel-ssh`: a stateful smart subtransport running `git-upload-pack` / `git-receive-pack`
//! on an exec channel of the app's own russh connection. libgit2 calls in on a blocking thread;
//! each read and write bridges to the connection's runtime with `Handle::block_on`.
use std::io::{Read, Write};
use std::sync::Arc;

use async_trait::async_trait;
use git2::transport::{Service, SmartSubtransport, SmartSubtransportStream};
use russh::client::Msg;
use russh::ChannelStream;
use secrecy::SecretString;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::runtime::Handle;

use super::{lookup, RemoteUrl};
use crate::ssh::known_hosts::KnownHosts;
use crate::ssh::{Connection, Hop, HostKeyDecision, KiQuestion, Prompter, Transport};
use crate::{CoreError, Result};

pub(super) struct Sub;

struct Stream {
    /// Always `Some` until dropped.
    s: Option<ChannelStream<Msg>>,
    rt: Handle,
}

fn gone() -> std::io::Error {
    std::io::Error::other("hopkeel-ssh: stream closed")
}

impl Drop for Stream {
    fn drop(&mut self) {
        // russh closes the channel from its drop with `tokio::spawn`, which needs a runtime
        // context; libgit2 may free the stream on a thread without one.
        let _rt = self.rt.enter();
        drop(self.s.take());
    }
}

impl Read for Stream {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        let s = self.s.as_mut().ok_or_else(gone)?;
        self.rt.block_on(s.read(buf))
    }
}

impl Write for Stream {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        let s = self.s.as_mut().ok_or_else(gone)?;
        self.rt.block_on(s.write(buf))
    }
    fn flush(&mut self) -> std::io::Result<()> {
        let s = self.s.as_mut().ok_or_else(gone)?;
        self.rt.block_on(s.flush())
    }
}

/// `path` as one POSIX shell word.
fn quote(path: &str) -> String {
    format!("'{}'", path.replace('\'', r"'\''"))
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
        let ctx = &entry.ctx;
        let RemoteUrl::Ssh { path, .. } = &ctx.url else {
            return Err(err("hopkeel-ssh: not an ssh remote"));
        };
        // Core never dials on its own: the app's route code owns host keys and identities.
        let Some(conn) = &ctx.ssh else {
            return Err(err("hopkeel-ssh: no ssh connection for this remote"));
        };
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
    fn quote_makes_one_shell_word() {
        assert_eq!(quote("/srv/v.git"), "'/srv/v.git'");
        assert_eq!(quote("a'b; rm -rf ~"), r"'a'\''b; rm -rf ~'");
    }
}
