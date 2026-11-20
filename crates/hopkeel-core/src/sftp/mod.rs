//! SFTP over the `sftp` subsystem of a session channel. Remote paths are UTF-8 strings handed to
//! the SFTP protocol as they are; nothing here goes through a shell.
pub mod start;
pub mod transfer;

use std::sync::Arc;

use russh::ChannelMsg;
use russh_sftp::client::error::Error as SftpError;
use russh_sftp::client::SftpSession;
use russh_sftp::protocol::{FileAttributes, StatusCode};

use crate::error::{CoreError, Result};
use crate::ssh::Connection;

const S_IFMT: u32 = 0o170_000;
const S_IFDIR: u32 = 0o040_000;
const S_IFREG: u32 = 0o100_000;
const S_IFLNK: u32 = 0o120_000;

/// What a directory entry is. A symlink names its target (None if unreadable) and whether it
/// leads to a directory (false when dangling).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum EntryKind {
    File,
    Dir,
    Symlink {
        target: Option<String>,
        to_dir: bool,
    },
    Other,
}

/// One remote file system entry, as a listing or `stat` returns it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RemoteEntry {
    /// The last path segment; untrusted server text.
    pub name: String,
    /// The full remote path (the listed directory joined with `name`).
    pub path: String,
    pub kind: EntryKind,
    pub size: u64,
    /// Seconds since the Unix epoch.
    pub mtime: Option<i64>,
    /// Permission bits only (`& 0o7777`); the type is in `kind`.
    pub mode: u32,
}

impl RemoteEntry {
    /// A directory, or a symlink to one: what the listing sorts first.
    pub fn is_dir(&self) -> bool {
        matches!(
            self.kind,
            EntryKind::Dir | EntryKind::Symlink { to_dir: true, .. }
        )
    }
}

/// One SFTP session; keeps its connection up while it lives.
pub struct Sftp {
    pub(crate) s: SftpSession,
    conn: Arc<Connection>,
}

impl From<SftpError> for CoreError {
    fn from(e: SftpError) -> Self {
        match e {
            SftpError::Status(s) if s.status_code == StatusCode::NoSuchFile => {
                CoreError::NotFound(s.error_message)
            }
            SftpError::Timeout => CoreError::Timeout,
            // russh-sftp's read loop ended: the channel is gone (`Sftp::err` says when the connection went too).
            SftpError::UnexpectedBehavior(m) if m == "sender dropped" || m == "session closed" => {
                start::SftpFailure::SessionClosed.into()
            }
            e => CoreError::Ssh(format!("sftp: {e}")),
        }
    }
}

/// `dir/name`, with exactly one `/` between.
#[must_use]
pub fn join(dir: &str, name: &str) -> String {
    if dir.ends_with('/') {
        format!("{dir}{name}")
    } else {
        format!("{dir}/{name}")
    }
}

/// The last path segment (the whole path when it has no `/`).
#[must_use]
pub fn base_name(path: &str) -> &str {
    let p = path.trim_end_matches('/');
    p.rsplit('/').next().unwrap_or(p)
}

fn kind_of(a: &FileAttributes) -> EntryKind {
    match a.permissions.unwrap_or(0) & S_IFMT {
        S_IFDIR => EntryKind::Dir,
        S_IFREG => EntryKind::File,
        S_IFLNK => EntryKind::Symlink {
            target: None,
            to_dir: false,
        },
        _ => EntryKind::Other,
    }
}

fn entry(name: String, path: String, a: &FileAttributes) -> RemoteEntry {
    RemoteEntry {
        name,
        path,
        kind: kind_of(a),
        size: a.size.unwrap_or(0),
        mtime: a.mtime.map(i64::from),
        mode: a.permissions.unwrap_or(0) & 0o7777,
    }
}

impl Connection {
    /// Opens the `sftp` subsystem on a new session channel.
    pub async fn open_sftp(self: &Arc<Self>) -> Result<Sftp> {
        let open = async {
            let mut ch = match self.handle.channel_open_session().await {
                Err(russh::Error::ChannelOpenFailure(_)) => {
                    return Err(start::SftpFailure::ChannelRefused.into())
                }
                r => r?,
            };
            ch.request_subsystem(true, "sftp").await?;
            // russh only sends the request: the reply is ours to wait for. What arrives before it (text, an
            // exit status) is kept for the classifier.
            let mut pre = start::Seen::default();
            loop {
                match ch.wait().await {
                    Some(ChannelMsg::Success) => break,
                    Some(ChannelMsg::Failure) => {
                        let server = start::software(self.server_id());
                        return Err(start::SftpFailure::NoSubsystem { server }.into());
                    }
                    Some(ChannelMsg::Eof) => {
                        // The exit status and close follow an early end at once; wait briefly for them.
                        let _ = tokio::time::timeout(start::EOF_GRACE, async {
                            while let Some(m) = ch.wait().await {
                                pre.record(&m);
                                if matches!(m, ChannelMsg::Close) {
                                    break;
                                }
                            }
                        })
                        .await;
                        return Err(start::before_reply(&pre, self.server_id()).into());
                    }
                    None | Some(ChannelMsg::Close) => {
                        return Err(start::before_reply(&pre, self.server_id()).into())
                    }
                    Some(m) => pre.record(&m),
                }
            }
            let (stream, seen) = start::stream(ch, pre);
            SftpSession::new(stream).await.map_err(|e| {
                let seen = seen.lock().map(|s| s.clone()).unwrap_or_default();
                start::classify(e, &seen, self.is_closed(), self.server_id())
            })
        };
        let s = tokio::time::timeout(crate::ssh::CONNECT_TIMEOUT, open)
            .await
            .unwrap_or(Err(CoreError::Timeout))
            // Whatever the channel showed, a connection that has ended is the cause.
            .map_err(|e| match self.is_closed() {
                true => start::SftpFailure::Lost.into(),
                false => e,
            })?;
        Ok(Sftp {
            s,
            conn: self.clone(),
        })
    }
}

impl Sftp {
    /// An SFTP error, named by which end went: an ended session on a dead connection is `Lost`.
    pub(crate) fn explain(&self, e: CoreError) -> CoreError {
        match e {
            CoreError::SftpUnavailable {
                reason: start::SftpFailure::SessionClosed,
            } if self.conn.is_closed() => start::SftpFailure::Lost.into(),
            e => e,
        }
    }

    fn err(&self, e: SftpError) -> CoreError {
        self.explain(e.into())
    }

    /// The login directory.
    pub async fn home(&self) -> Result<String> {
        self.s.canonicalize(".").await.map_err(|e| self.err(e))
    }

    /// Directories (and links to them) first, then by name, case-insensitively.
    pub async fn list(&self, dir: &str) -> Result<Vec<RemoteEntry>> {
        let mut out = vec![];
        for e in self.s.read_dir(dir).await.map_err(|e| self.err(e))? {
            let path = join(dir, &e.file_name());
            let mut r = entry(e.file_name(), path, &e.metadata());
            self.fill_link(&mut r).await;
            out.push(r);
        }
        out.sort_by(|a, b| {
            b.is_dir()
                .cmp(&a.is_dir())
                .then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase()))
                .then_with(|| a.name.cmp(&b.name))
        });
        Ok(out)
    }

    /// A symlink's target and whether it leads to a directory; left unknown if unreadable.
    async fn fill_link(&self, r: &mut RemoteEntry) {
        if let EntryKind::Symlink { target, to_dir } = &mut r.kind {
            *target = self.s.read_link(r.path.as_str()).await.ok();
            *to_dir = self
                .s
                .metadata(r.path.as_str())
                .await
                .is_ok_and(|m| kind_of(&m) == EntryKind::Dir);
        }
    }

    /// The entry itself (a symlink is not followed); None if it does not exist.
    pub async fn stat(&self, path: &str) -> Result<Option<RemoteEntry>> {
        match self.s.symlink_metadata(path).await {
            Ok(a) => {
                let mut r = entry(base_name(path).to_owned(), path.to_owned(), &a);
                self.fill_link(&mut r).await;
                Ok(Some(r))
            }
            Err(e) => match self.err(e) {
                CoreError::NotFound(_) => Ok(None),
                e => Err(e),
            },
        }
    }

    /// The entry `path` leads to, symlinks followed; None if nothing is there.
    pub async fn stat_followed(&self, path: &str) -> Result<Option<RemoteEntry>> {
        match self.s.metadata(path).await {
            Ok(a) => Ok(Some(entry(base_name(path).to_owned(), path.to_owned(), &a))),
            Err(e) => match self.err(e) {
                CoreError::NotFound(_) => Ok(None),
                e => Err(e),
            },
        }
    }

    /// `path` made absolute with symlinks resolved, as the server spells it.
    pub async fn real_path(&self, path: &str) -> Result<String> {
        self.s.canonicalize(path).await.map_err(|e| self.err(e))
    }

    /// Creates one directory; fails if it exists or its parent does not.
    pub async fn mkdir(&self, path: &str) -> Result<()> {
        self.s.create_dir(path).await.map_err(|e| self.err(e))
    }

    /// Fails if `to` exists: a user rename never replaces anything.
    pub async fn rename(&self, from: &str, to: &str) -> Result<()> {
        self.s.rename(from, to).await.map_err(|e| self.err(e))
    }

    /// Removes a file, a symlink (never what it points to) or a directory; a non-empty
    /// directory only with `recursive`.
    pub async fn remove(&self, path: &str, recursive: bool) -> Result<()> {
        let a = self
            .s
            .symlink_metadata(path)
            .await
            .map_err(|e| self.err(e))?;
        if kind_of(&a) != EntryKind::Dir {
            return self.s.remove_file(path).await.map_err(|e| self.err(e));
        }
        if recursive {
            for e in self.s.read_dir(path).await.map_err(|e| self.err(e))? {
                Box::pin(self.remove(&join(path, &e.file_name()), true)).await?;
            }
        }
        self.s.remove_dir(path).await.map_err(|e| self.err(e))
    }

    /// Sets the permission bits; nothing else in the attributes is sent.
    pub async fn chmod(&self, path: &str, mode: u32) -> Result<()> {
        let a = FileAttributes {
            permissions: Some(mode & 0o7777),
            ..FileAttributes::empty()
        };
        self.s.set_metadata(path, a).await.map_err(|e| self.err(e))
    }

    /// A symlink's target, as stored (possibly relative).
    pub async fn read_link(&self, path: &str) -> Result<String> {
        self.s.read_link(path).await.map_err(|e| self.err(e))
    }
}
