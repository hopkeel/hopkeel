//! Starting the `sftp` subsystem, and naming why it failed when it does: the server has no
//! subsystem, a shell printed text into the stream, the server closed it at once, refused the
//! channel, or the connection went away.
use std::future::Future;
use std::pin::Pin;
use std::sync::{Arc, Mutex};
use std::task::{ready, Context, Poll};

use bytes::{Buf, Bytes};
use russh::client::Msg;
use russh::{ChannelMsg, ChannelReadHalf, ChannelWriteHalf};
use russh_sftp::client::error::Error as SftpError;
use tokio::io::{AsyncRead, AsyncWrite, ReadBuf};

use crate::error::CoreError;
use crate::ssh::log::MAX_QUOTE;
use crate::ssh::os_detect::clean;

/// Bytes of the stream's start kept for the classifier: enough for a first line.
const SEEN_MAX: usize = 1024;
/// russh-sftp's packet limit: a first "length" above it is text, not an SFTP packet.
const PACKET_MAX: u32 = 256 * 1024;
/// The server software named in a message, from its SSH banner.
const SOFTWARE_MAX: usize = 48;
/// How long an end before the subsystem reply waits for the exit status and close that follow it.
pub(crate) const EOF_GRACE: std::time::Duration = std::time::Duration::from_millis(250);

/// Why SFTP could not start, or stopped. Display is the message the UI shows.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SftpFailure {
    /// The server refused the `sftp` subsystem request. `server` names non-OpenSSH software.
    NoSubsystem { server: Option<String> },
    /// The first line a shell (or ForceCommand) printed: sanitised, capped server text.
    ShellPrinted { line: String },
    /// The server ended the channel before any SFTP reply.
    ClosedAtStart {
        server: Option<String>,
        exit: Option<u32>,
    },
    /// The server refused to open another session channel (MaxSessions).
    ChannelRefused,
    /// The SFTP session ended while the SSH connection is still up.
    SessionClosed,
    /// The SSH connection ended.
    Lost,
}

impl std::fmt::Display for SftpFailure {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::NoSubsystem { server: None } => f.write_str(
                "This server doesn't offer SFTP (no sftp subsystem). Ask its admin to add `Subsystem sftp internal-sftp` to sshd_config.",
            ),
            Self::NoSubsystem { server: Some(s) } => write!(
                f,
                "This server ({s}) doesn't offer SFTP (no sftp subsystem). Ask its admin to enable SFTP."
            ),
            Self::ShellPrinted { line } => write!(
                f,
                "Your shell prints text when it starts (\"{line}\"), which breaks SFTP. Remove output from ~/.bashrc (or ~/.zshenv) for non-interactive shells, or move it below the `[[ $- != *i* ]] && return` guard. If the server sets a ForceCommand, it must be internal-sftp."
            ),
            Self::ClosedAtStart { server, exit } => {
                let status = exit.map(|n| format!(" (exit status {n})")).unwrap_or_default();
                match server {
                    None => write!(
                        f,
                        "The server closed SFTP as soon as it started{status}. Its sftp-server program may be missing (check the `Subsystem sftp` path), or a ForceCommand may block SFTP."
                    ),
                    Some(s) => write!(
                        f,
                        "The server ({s}) closed SFTP as soon as it started{status}. It likely has no SFTP server program installed; on Debian/Ubuntu install `openssh-sftp-server`."
                    ),
                }
            }
            Self::ChannelRefused => f.write_str(
                "The server refused another channel (MaxSessions). Close a tab on this host or raise MaxSessions.",
            ),
            Self::SessionClosed => f.write_str("The server closed the SFTP session."),
            Self::Lost => f.write_str("The connection to the server was lost."),
        }
    }
}

impl From<SftpFailure> for CoreError {
    fn from(reason: SftpFailure) -> Self {
        CoreError::SftpUnavailable { reason }
    }
}

/// The server software from its SSH banner, unless it is OpenSSH (or unknown): what a message
/// names, since the OpenSSH advice does not fit other servers. Sanitised and capped.
pub(crate) fn software(banner: Option<&str>) -> Option<String> {
    let b = banner?;
    let rest = b
        .strip_prefix("SSH-2.0-")
        .or_else(|| b.strip_prefix("SSH-1.99-"))
        .unwrap_or(b);
    let name = clean(rest, SOFTWARE_MAX);
    (!name.is_empty() && !name.starts_with("OpenSSH")).then_some(name)
}

/// What the channel showed before SFTP failed to start.
#[derive(Debug, Default, Clone)]
pub(crate) struct Seen {
    /// The stream's first bytes, at most `SEEN_MAX`.
    pub bytes: Vec<u8>,
    pub exit: Option<u32>,
}

impl Seen {
    /// Keeps a channel message's data (up to `SEEN_MAX` in all) and exit status.
    pub(crate) fn record(&mut self, msg: &ChannelMsg) {
        match msg {
            ChannelMsg::Data { data } => {
                let n = data.len().min(SEEN_MAX.saturating_sub(self.bytes.len()));
                self.bytes.extend_from_slice(&data[..n]);
            }
            ChannelMsg::ExitStatus { exit_status } => self.exit = Some(*exit_status),
            _ => {}
        }
    }
}

/// The channel ended before the subsystem reply: any text it sent is shell output (SFTP had not started).
pub(crate) fn before_reply(seen: &Seen, banner: Option<&str>) -> SftpFailure {
    match first_line(&seen.bytes) {
        Some(line) => SftpFailure::ShellPrinted { line },
        None => SftpFailure::ClosedAtStart {
            server: software(banner),
            exit: seen.exit,
        },
    }
}

/// The first non-blank line of `b`, sanitised and capped; None when there is none.
fn first_line(b: &[u8]) -> Option<String> {
    let text = String::from_utf8_lossy(b);
    let line = clean(text.lines().find(|l| !l.trim().is_empty())?, MAX_QUOTE);
    (!line.is_empty()).then_some(line)
}

/// Why `SftpSession::new` failed, from what the server sent first. `closed`: the SSH
/// connection itself is gone, whatever the channel showed.
pub(crate) fn classify(e: SftpError, seen: &Seen, closed: bool, banner: Option<&str>) -> CoreError {
    if closed {
        return SftpFailure::Lost.into();
    }
    if matches!(e, SftpError::Timeout) {
        return CoreError::Timeout;
    }
    let b = &seen.bytes;
    if b.is_empty() {
        return SftpFailure::ClosedAtStart {
            server: software(banner),
            exit: seen.exit,
        }
        .into();
    }
    // An SFTP reply starts with a small length; text starts with letters, which read as a huge one.
    let len = b
        .get(..4)
        .map(|h| u32::from_be_bytes([h[0], h[1], h[2], h[3]]));
    if len.is_none_or(|n| n > PACKET_MAX) {
        return SftpFailure::ShellPrinted {
            line: first_line(b).unwrap_or_default(),
        }
        .into();
    }
    e.into()
}

type Next = Pin<Box<dyn Future<Output = (Option<ChannelMsg>, ChannelReadHalf)> + Send>>;
type Sending = Pin<Box<dyn Future<Output = Result<(), russh::Error>> + Send>>;

fn next(mut r: ChannelReadHalf) -> Next {
    Box::pin(async move { (r.wait().await, r) })
}

/// The channel as the byte stream russh-sftp reads and writes, keeping what the classifier
/// needs: the first bytes and the exit status (russh's own stream drops the latter). Closes the
/// channel when dropped, as russh's stream does.
pub(crate) struct SftpStream {
    next: Option<Next>,
    data: Bytes,
    tx: Arc<ChannelWriteHalf<Msg>>,
    /// The write in flight: one at a time, so writes keep their order.
    sending: Option<Sending>,
    sending_len: usize,
    eof_sent: bool,
    seen: Arc<Mutex<Seen>>,
}

/// Splits `ch` into the stream and the record of its start, which begins with `pre` (what came before the reply).
pub(crate) fn stream(ch: russh::Channel<Msg>, pre: Seen) -> (SftpStream, Arc<Mutex<Seen>>) {
    let (r, w) = ch.split();
    let seen = Arc::new(Mutex::new(pre));
    let s = SftpStream {
        next: Some(next(r)),
        data: Bytes::new(),
        tx: Arc::new(w),
        sending: None,
        sending_len: 0,
        eof_sent: false,
        seen: seen.clone(),
    };
    (s, seen)
}

impl SftpStream {
    fn record(&self, msg: &ChannelMsg) {
        if let Ok(mut s) = self.seen.lock() {
            s.record(msg);
        }
    }

    /// Drives the write in flight to its end.
    fn poll_sent(&mut self, cx: &mut Context<'_>) -> Poll<std::io::Result<()>> {
        if let Some(f) = self.sending.as_mut() {
            let r = ready!(f.as_mut().poll(cx));
            self.sending = None;
            r.map_err(|e| std::io::Error::new(std::io::ErrorKind::BrokenPipe, e))?;
        }
        Poll::Ready(Ok(()))
    }
}

impl AsyncRead for SftpStream {
    fn poll_read(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &mut ReadBuf<'_>,
    ) -> Poll<std::io::Result<()>> {
        loop {
            if !self.data.is_empty() {
                let n = self.data.len().min(buf.remaining());
                buf.put_slice(&self.data[..n]);
                self.data.advance(n);
                return Poll::Ready(Ok(()));
            }
            let Some(fut) = self.next.as_mut() else {
                return Poll::Ready(Ok(()));
            };
            let (msg, r) = ready!(fut.as_mut().poll(cx));
            match msg {
                // Eof is not the end: the exit status and close follow it.
                None | Some(ChannelMsg::Close) => {
                    self.next = None;
                    return Poll::Ready(Ok(()));
                }
                Some(m) => {
                    self.record(&m);
                    self.next = Some(next(r));
                    if let ChannelMsg::Data { data } = m {
                        self.data = data;
                    }
                }
            }
        }
    }
}

impl AsyncWrite for SftpStream {
    fn poll_write(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        b: &[u8],
    ) -> Poll<std::io::Result<usize>> {
        // russh-sftp never flushes: a write is done only once it has been sent. A write left
        // pending is retried with the same bytes, so the one in flight is that write.
        if self.sending.is_none() {
            let (tx, data) = (self.tx.clone(), Bytes::copy_from_slice(b));
            self.sending = Some(Box::pin(async move { tx.data_bytes(data).await }));
            self.sending_len = b.len();
        }
        ready!(self.poll_sent(cx))?;
        Poll::Ready(Ok(self.sending_len))
    }
    fn poll_flush(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<std::io::Result<()>> {
        self.poll_sent(cx)
    }
    fn poll_shutdown(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<std::io::Result<()>> {
        ready!(self.poll_sent(cx))?;
        if !self.eof_sent {
            self.eof_sent = true;
            let tx = self.tx.clone();
            self.sending = Some(Box::pin(async move { tx.eof().await }));
        }
        self.poll_sent(cx)
    }
}

impl Drop for SftpStream {
    fn drop(&mut self) {
        let tx = self.tx.clone();
        if let Ok(rt) = tokio::runtime::Handle::try_current() {
            rt.spawn(async move {
                let _ = tx.close().await;
            });
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn seen(bytes: &[u8], exit: Option<u32>) -> Seen {
        Seen {
            bytes: bytes.to_vec(),
            exit,
        }
    }

    fn dropped() -> SftpError {
        SftpError::UnexpectedBehavior("sender dropped".into())
    }

    fn reason(e: CoreError) -> SftpFailure {
        match e {
            CoreError::SftpUnavailable { reason } => reason,
            e => panic!("not SftpUnavailable: {e:?}"),
        }
    }

    const OPENSSH: Option<&str> = Some("SSH-2.0-OpenSSH_9.6p1 Ubuntu-3ubuntu13.5");

    #[test]
    fn nothing_read_is_closed_at_start() {
        let e = classify(dropped(), &seen(b"", None), false, OPENSSH);
        assert_eq!(e.kind(), "SftpUnavailable");
        assert_eq!(
            e.to_string(),
            "The server closed SFTP as soon as it started. Its sftp-server program may be missing (check the `Subsystem sftp` path), or a ForceCommand may block SFTP."
        );
    }

    #[test]
    fn closed_at_start_carries_the_exit_status() {
        let e = classify(dropped(), &seen(b"", Some(127)), false, OPENSSH);
        assert_eq!(
            reason(e),
            SftpFailure::ClosedAtStart {
                server: None,
                exit: Some(127)
            }
        );
    }

    #[test]
    fn non_openssh_server_is_named() {
        let e = classify(
            dropped(),
            &seen(b"", Some(1)),
            false,
            Some("SSH-2.0-NetBird-SSH-Server-0.83.1"),
        );
        assert_eq!(
            e.to_string(),
            "The server (NetBird-SSH-Server-0.83.1) closed SFTP as soon as it started (exit status 1). It likely has no SFTP server program installed; on Debian/Ubuntu install `openssh-sftp-server`."
        );
        let d = classify(
            dropped(),
            &seen(b"", None),
            false,
            Some("SSH-2.0-dropbear_2022.83"),
        );
        assert!(d.to_string().starts_with(
            "The server (dropbear_2022.83) closed SFTP as soon as it started. It likely"
        ));
    }

    #[test]
    fn shell_text_quotes_the_whole_first_line() {
        let e = classify(
            dropped(),
            &seen(b"\nWelcome to chatty\nmore\n", None),
            false,
            OPENSSH,
        );
        assert_eq!(
            e.to_string(),
            "Your shell prints text when it starts (\"Welcome to chatty\"), which breaks SFTP. Remove output from ~/.bashrc (or ~/.zshenv) for non-interactive shells, or move it below the `[[ $- != *i* ]] && return` guard. If the server sets a ForceCommand, it must be internal-sftp."
        );
    }

    #[test]
    fn shell_text_is_sanitised_and_capped() {
        let mut text = b"hi\x1b[31m red\xe2\x80\xae ".to_vec();
        text.extend(std::iter::repeat_n(b'x', 500));
        let SftpFailure::ShellPrinted { line } =
            reason(classify(dropped(), &seen(&text, None), false, OPENSSH))
        else {
            panic!("not ShellPrinted")
        };
        assert!(line.starts_with("hi[31m red x"), "{line:?}");
        assert_eq!(line.chars().count(), MAX_QUOTE);
    }

    #[test]
    fn short_text_before_close_is_shell_text() {
        let e = classify(dropped(), &seen(b"ok\n", None), false, OPENSSH);
        assert_eq!(reason(e), SftpFailure::ShellPrinted { line: "ok".into() });
    }

    #[test]
    fn a_real_packet_start_keeps_the_sftp_error() {
        let e = classify(
            dropped(),
            &seen(&[0, 0, 0, 5, 2, 0, 0, 0, 3], None),
            false,
            OPENSSH,
        );
        assert_eq!(reason(e), SftpFailure::SessionClosed);
        let bad = SftpError::UnexpectedPacket;
        let e = classify(bad, &seen(&[0, 0, 0, 5, 2], None), false, OPENSSH);
        assert_eq!(e.kind(), "Ssh");
    }

    #[test]
    fn ended_session_errors_after_open_name_the_session() {
        for m in ["sender dropped", "session closed"] {
            let e: CoreError = SftpError::UnexpectedBehavior(m.into()).into();
            assert_eq!(reason(e), SftpFailure::SessionClosed, "{m}");
        }
        assert_eq!(
            SftpFailure::SessionClosed.to_string(),
            "The server closed the SFTP session."
        );
    }

    #[test]
    fn an_end_before_the_reply_keeps_its_text_and_exit_status() {
        let mut pre = Seen::default();
        pre.record(&ChannelMsg::ExitStatus { exit_status: 1 });
        assert_eq!(
            before_reply(&pre, OPENSSH),
            SftpFailure::ClosedAtStart {
                server: None,
                exit: Some(1)
            }
        );
        pre.record(&ChannelMsg::Data {
            data: Bytes::from_static(b"\nmotd line\n"),
        });
        assert_eq!(
            before_reply(&pre, OPENSSH),
            SftpFailure::ShellPrinted {
                line: "motd line".into()
            }
        );
    }

    #[test]
    fn closed_connection_is_lost_whatever_was_read() {
        let e = classify(dropped(), &seen(b"Welcome", None), true, OPENSSH);
        assert_eq!(e.to_string(), "The connection to the server was lost.");
    }

    #[test]
    fn timeout_stays_a_timeout() {
        let e = classify(SftpError::Timeout, &seen(b"", None), false, OPENSSH);
        assert!(matches!(e, CoreError::Timeout));
    }

    #[test]
    fn other_messages_are_verbatim() {
        assert_eq!(
            SftpFailure::NoSubsystem { server: None }.to_string(),
            "This server doesn't offer SFTP (no sftp subsystem). Ask its admin to add `Subsystem sftp internal-sftp` to sshd_config."
        );
        assert_eq!(
            SftpFailure::ChannelRefused.to_string(),
            "The server refused another channel (MaxSessions). Close a tab on this host or raise MaxSessions."
        );
    }

    #[test]
    fn openssh_and_unknown_banners_name_no_software() {
        assert_eq!(software(OPENSSH), None);
        assert_eq!(software(None), None);
        assert_eq!(
            software(Some("SSH-2.0-dropbear_2022.83\u{202e}")).as_deref(),
            Some("dropbear_2022.83")
        );
    }
}
