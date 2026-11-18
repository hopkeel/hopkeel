//! Interactive shell on a pty.
use std::collections::BTreeMap;

use bytes::Bytes;
use russh::client::Msg;
use russh::{ChannelMsg, ChannelReadHalf, ChannelWriteHalf};
use tokio::sync::mpsc;

use super::connection::Connection;
use crate::error::{CoreError, Result};

#[derive(Debug, Clone)]
pub struct PtyRequest {
    pub cols: u16,
    pub rows: u16,
    pub term: String,
    pub env: BTreeMap<String, String>,
}

/// In channel order; `Exit` (if any) always precedes the final `Closed`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ShellEvent {
    Data(Bytes),
    /// `None` when the remote process died from a signal.
    Exit(Option<u32>),
    /// `Some(reason)` when the connection was lost rather than the channel closed.
    Closed(Option<String>),
}

pub struct ShellChannel {
    pub events: mpsc::Receiver<ShellEvent>,
    writer: ChannelWriteHalf<Msg>,
}

impl ShellChannel {
    pub async fn write(&self, data: &[u8]) -> Result<()> {
        Ok(self.writer.data(data).await?)
    }

    pub async fn resize(&self, cols: u16, rows: u16) -> Result<()> {
        Ok(self
            .writer
            .window_change(cols.into(), rows.into(), 0, 0)
            .await?)
    }

    pub async fn close(&self) -> Result<()> {
        Ok(self.writer.close().await?)
    }
}

impl Connection {
    pub async fn open_shell(&self, pty: PtyRequest) -> Result<ShellChannel> {
        let mut ch = self.handle.channel_open_session().await?;
        ch.request_pty(true, &pty.term, pty.cols.into(), pty.rows.into(), 0, 0, &[])
            .await?;
        // No reply wanted: servers commonly refuse env vars, which is fine.
        for (k, v) in &pty.env {
            ch.set_env(false, k, v).await?;
        }
        ch.request_shell(true).await?;
        // Wait for the pty and shell replies, keeping anything else that arrives first.
        let mut early = vec![];
        let mut replies = 0;
        while replies < 2 {
            match ch.wait().await {
                Some(ChannelMsg::Success) => replies += 1,
                Some(ChannelMsg::Failure) => {
                    return Err(CoreError::Ssh("server refused the pty or shell".into()))
                }
                Some(m) => early.push(m),
                None => return Err(CoreError::Ssh("channel closed during shell setup".into())),
            }
        }
        let (read, writer) = ch.split();
        let (tx, events) = mpsc::channel(64);
        tokio::spawn(pump(early, read, tx));
        Ok(ShellChannel { events, writer })
    }
}

/// Forwards channel messages as events. `send().await` applies backpressure instead of
/// dropping output; EOF is not the end, since exit-status may follow it.
async fn pump(early: Vec<ChannelMsg>, mut read: ChannelReadHalf, tx: mpsc::Sender<ShellEvent>) {
    let mut early = early.into_iter();
    loop {
        let msg = match early.next() {
            Some(m) => Some(m),
            None => read.wait().await,
        };
        let ev = match msg {
            Some(ChannelMsg::Data { data }) | Some(ChannelMsg::ExtendedData { data, .. }) => {
                ShellEvent::Data(data)
            }
            Some(ChannelMsg::ExitStatus { exit_status }) => ShellEvent::Exit(Some(exit_status)),
            Some(ChannelMsg::ExitSignal { .. }) => ShellEvent::Exit(None),
            Some(ChannelMsg::Close) => {
                let _ = tx.send(ShellEvent::Closed(None)).await;
                return;
            }
            None => {
                let _ = tx
                    .send(ShellEvent::Closed(Some("connection lost".into())))
                    .await;
                return;
            }
            Some(_) => continue,
        };
        if tx.send(ev).await.is_err() {
            return;
        }
    }
}
