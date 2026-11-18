//! Connecting and interactive shell sessions.
use std::collections::BTreeMap;
use std::sync::Arc;

use hopline_core::model::KnownHostEntry;
use hopline_core::ssh::chain::build_hops;
use hopline_core::ssh::known_hosts::KnownHosts;
use hopline_core::ssh::{
    ChainProgress, Connection, Hop, HopState, Prompter, PtyRequest, ResolvedAuth, ShellEvent,
};
use hopline_core::CoreError;
use serde::Serialize;
use specta::Type;
use tauri::ipc::Channel;
use tauri::{AppHandle, Emitter as _, State};
use tokio::sync::mpsc;

use super::prompt::{PromptRequest, PROMPT_EVENT};
use crate::error::{AppError, Result};
use crate::state::{guard, parse_id, AppState, Emitter, Session};

const DEFAULT_TERM: &str = "xterm-256color";

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Type)]
#[serde(tag = "type", content = "data")]
pub enum HopStateDto {
    Connecting,
    Authenticating,
    Up,
    Failed(String),
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Type)]
pub struct ChainProgressDto {
    pub hop_index: u32,
    pub label: String,
    pub state: HopStateDto,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Type)]
#[serde(tag = "type", content = "data")]
pub enum SessionEvent {
    Progress(ChainProgressDto),
    /// Exit status; None when the remote process died from a signal.
    Exit(Option<u32>),
    /// Some(reason) when the connection was lost rather than the shell closed.
    Closed(Option<String>),
}

impl From<ChainProgress> for ChainProgressDto {
    fn from(p: ChainProgress) -> Self {
        Self {
            hop_index: u32::try_from(p.hop_index).unwrap_or(u32::MAX),
            label: p.label,
            state: match p.state {
                HopState::Connecting => HopStateDto::Connecting,
                HopState::Authenticating => HopStateDto::Authenticating,
                HopState::Up => HopStateDto::Up,
                HopState::Failed(m) => HopStateDto::Failed(m),
            },
        }
    }
}

pub type Sink<T> = Arc<dyn Fn(T) + Send + Sync>;

/// `[user@]host[:port]`, with `[v6addr]` brackets for IPv6. The user defaults to the OS
/// user and the port to 22.
pub fn parse_quick(s: &str) -> Result<(String, String, u16)> {
    let bad = || AppError::invalid(format!("expected user@host:port, got {s:?}"));
    if s.is_empty() || s.chars().any(char::is_whitespace) {
        return Err(bad());
    }
    let (user, rest) = match s.split_once('@') {
        Some((u, r)) => (u.to_owned(), r),
        None => (hopline_core::import::ssh_config::os_user(), s),
    };
    let (host, port) = match rest.strip_prefix('[') {
        Some(r) => {
            let (h, after) = r.split_once(']').ok_or_else(bad)?;
            match after {
                "" => (h, None),
                a => (h, Some(a.strip_prefix(':').ok_or_else(bad)?)),
            }
        }
        None => match rest.split_once(':') {
            Some((h, p)) => (h, Some(p)),
            None => (rest, None),
        },
    };
    if user.is_empty() || host.is_empty() || rest.contains('@') {
        return Err(bad());
    }
    let port = match port {
        None => 22,
        Some(p) => p.parse::<u16>().ok().filter(|p| *p != 0).ok_or_else(bad)?,
    };
    Ok((user, host.to_owned(), port))
}

/// Quick connect has no vault identity: agent first, then keyboard-interactive.
fn quick_hop(user: &str, host: &str, port: u16, auth: ResolvedAuth) -> Hop {
    Hop {
        label: format!("{user}@{host}"),
        host: host.into(),
        port,
        username: user.into(),
        identity: None,
        auth,
    }
}

enum Target {
    Host(hopline_core::model::EntityId),
    Quick(String, String, u16),
}

impl AppState {
    /// Saves host keys accepted with "accept and save", one per (host, port) and none
    /// already in the vault, in one commit; then reloads the known-hosts view.
    pub fn persist_host_keys(&self, entries: Vec<KnownHostEntry>) -> Result<()> {
        if entries.is_empty() {
            return Ok(());
        }
        self.with(|u| {
            let mut seen: Vec<(String, u16)> = u
                .vault
                .known_hosts()
                .map(|e| (e.host.to_ascii_lowercase(), e.port))
                .collect();
            let fresh: Vec<KnownHostEntry> = entries
                .into_iter()
                .filter(|e| {
                    let k = (e.host.to_ascii_lowercase(), e.port);
                    !seen.contains(&k) && {
                        seen.push(k);
                        true
                    }
                })
                .collect();
            if fresh.is_empty() {
                return Ok(());
            }
            let names: Vec<String> = fresh
                .iter()
                .map(|e| format!("{}:{}", e.host, e.port))
                .collect();
            u.vault.batch(
                |_: &()| format!("known_host: add {}", names.join(", ")),
                |v| {
                    fresh
                        .into_iter()
                        .try_for_each(|e| v.put_known_host(e).map(drop))
                },
            )?;
            u.known = self.known_hosts(&u.vault)?;
            Ok(())
        })
    }

    /// Dials `hops`, forwarding progress, then persists any host keys saved meanwhile (also
    /// on failure: an earlier hop may have been accepted). Outer error: locked meanwhile.
    async fn dial(
        &self,
        hops: Vec<Hop>,
        known: &KnownHosts,
        prompter: Arc<dyn Prompter>,
        on_event: &Sink<SessionEvent>,
    ) -> Result<std::result::Result<Arc<Connection>, CoreError>> {
        let pool = guard(&self.pool).clone();
        // The core reports Connecting only once it holds the hop's pool slot; a tab queued
        // behind another tab's prompt on a shared hop would otherwise show nothing.
        if let Some(h) = hops.first() {
            on_event(SessionEvent::Progress(ChainProgressDto {
                hop_index: 0,
                label: h.label.clone(),
                state: HopStateDto::Connecting,
            }));
        }
        let (tx, mut rx) = mpsc::channel::<ChainProgress>(3 * hops.len().max(1));
        let fwd = {
            let on_event = on_event.clone();
            tokio::spawn(async move {
                while let Some(p) = rx.recv().await {
                    on_event(SessionEvent::Progress(p.into()));
                }
            })
        };
        let res = pool.connect_chain(hops, known, prompter, tx).await;
        let _ = fwd.await;
        self.persist_host_keys(pool.take_new_host_keys())?;
        Ok(res)
    }

    /// Connects (`host_id` from the vault, or `quick` = `user@host:port`), opens a shell and
    /// starts pumping it. Returns the session id.
    #[allow(clippy::too_many_arguments)]
    pub async fn connect(
        &self,
        emitter: Arc<dyn Emitter>,
        host_id: Option<String>,
        quick: Option<String>,
        cols: u16,
        rows: u16,
        on_data: Sink<Vec<u8>>,
        on_event: Sink<SessionEvent>,
    ) -> Result<String> {
        let target = match (host_id, quick) {
            (Some(h), None) => Target::Host(parse_id(&h)?),
            (None, Some(q)) => {
                let (u, h, p) = parse_quick(&q)?;
                Target::Quick(u, h, p)
            }
            _ => return Err(AppError::invalid("give either host_id or quick")),
        };
        let (hops, known, term, env) = self.with(|u| match &target {
            Target::Host(id) => {
                let r = u.vault.resolve_host(*id)?;
                let hops = build_hops(&u.vault, &u.keys, *id)?;
                let term = r.terminal.and_then(|t| t.term);
                Ok((hops, u.known.clone(), term, r.env))
            }
            Target::Quick(user, host, port) => Ok((
                vec![quick_hop(user, host, *port, ResolvedAuth::Agent)],
                u.known.clone(),
                None,
                BTreeMap::new(),
            )),
        })?;
        let prompter: Arc<dyn Prompter> = Arc::new(self.prompter(emitter));
        let mut res = self.dial(hops, &known, prompter.clone(), &on_event).await?;
        if let (Target::Quick(user, host, port), Err(CoreError::AuthFailed { .. })) =
            (&target, &res)
        {
            // Re-read known hosts so a key saved on the first try is not asked again.
            let known = self.with(|u| Ok(u.known.clone()))?;
            let hop = quick_hop(user, host, *port, ResolvedAuth::KeyboardInteractive);
            res = self.dial(vec![hop], &known, prompter, &on_event).await?;
        }
        let conn = res?;
        let mut shell = conn
            .open_shell(PtyRequest {
                cols,
                rows,
                term: term.unwrap_or_else(|| DEFAULT_TERM.into()),
                env,
            })
            .await?;
        let mut events = std::mem::replace(&mut shell.events, mpsc::channel(1).1);
        let id = hopline_core::model::EntityId::new().to_string();
        {
            let mut sessions = guard(&self.sessions);
            if guard(&self.inner).is_none() {
                return Err(AppError::locked());
            }
            sessions.insert(
                id.clone(),
                Session {
                    _conn: conn,
                    shell: Arc::new(shell),
                },
            );
            let (all, sid) = (self.sessions.clone(), id.clone());
            tokio::spawn(async move {
                while let Some(ev) = events.recv().await {
                    match ev {
                        ShellEvent::Data(b) => on_data(b.to_vec()),
                        ShellEvent::Exit(c) => on_event(SessionEvent::Exit(c)),
                        ShellEvent::Closed(r) => {
                            on_event(SessionEvent::Closed(r));
                            break;
                        }
                    }
                }
                // Drops the session's Arc<Connection>, letting the pool evict it.
                guard(&all).remove(&sid);
            });
        }
        if let Target::Host(h) = target {
            // Best effort: a failed write must not fail a live session.
            let _ = self.record_recent(&h.to_string());
        }
        Ok(id)
    }

    fn session_shell(&self, id: &str) -> Result<Arc<hopline_core::ssh::ShellChannel>> {
        guard(&self.sessions)
            .get(id)
            .map(|s| s.shell.clone())
            .ok_or_else(|| AppError::not_found("session"))
    }

    pub async fn session_write(&self, id: String, data: Vec<u8>) -> Result<()> {
        Ok(self.session_shell(&id)?.write(&data).await?)
    }

    pub async fn session_resize(&self, id: String, cols: u16, rows: u16) -> Result<()> {
        Ok(self.session_shell(&id)?.resize(cols, rows).await?)
    }

    /// The pump still delivers the final `Closed` event.
    pub async fn session_close(&self, id: String) -> Result<()> {
        let s = guard(&self.sessions)
            .remove(&id)
            .ok_or_else(|| AppError::not_found("session"))?;
        let _ = s.shell.close().await;
        Ok(())
    }
}

struct AppEmitter(AppHandle);

impl Emitter for AppEmitter {
    fn prompt(&self, req: &PromptRequest) {
        let _ = self.0.emit(PROMPT_EVENT, req);
    }
}

#[tauri::command]
#[specta::specta]
#[allow(clippy::too_many_arguments)]
pub async fn connect(
    app: AppHandle,
    state: State<'_, AppState>,
    host_id: Option<String>,
    quick: Option<String>,
    cols: u16,
    rows: u16,
    on_data: Channel<Vec<u8>>,
    on_event: Channel<SessionEvent>,
) -> Result<String> {
    state
        .connect(
            Arc::new(AppEmitter(app)),
            host_id,
            quick,
            cols,
            rows,
            Arc::new(move |b| {
                let _ = on_data.send(b);
            }),
            Arc::new(move |e| {
                let _ = on_event.send(e);
            }),
        )
        .await
}

#[tauri::command]
#[specta::specta]
pub async fn session_write(state: State<'_, AppState>, id: String, data: Vec<u8>) -> Result<()> {
    state.session_write(id, data).await
}

#[tauri::command]
#[specta::specta]
pub async fn session_resize(
    state: State<'_, AppState>,
    id: String,
    cols: u16,
    rows: u16,
) -> Result<()> {
    state.session_resize(id, cols, rows).await
}

#[tauri::command]
#[specta::specta]
pub async fn session_close(state: State<'_, AppState>, id: String) -> Result<()> {
    state.session_close(id).await
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::state::test_support::*;

    #[test]
    fn quick_connect_parses_user_host_port() {
        assert_eq!(
            parse_quick("alice@example.com:2222").unwrap(),
            ("alice".into(), "example.com".into(), 2222)
        );
        let os_user = hopline_core::import::ssh_config::os_user();
        assert_eq!(
            parse_quick("example.com").unwrap(),
            (os_user, "example.com".into(), 22)
        );
        assert_eq!(
            parse_quick("bob@[::1]:2200").unwrap(),
            ("bob".into(), "::1".into(), 2200)
        );
        for bad in [
            "",
            "@host",
            "alice@",
            "host:",
            "host:abc",
            "host:70000",
            "host:0",
            "a b",
            "::1",
            "[::1",
            "alice@host:22:22",
        ] {
            assert_eq!(
                parse_quick(bad).unwrap_err().kind,
                "InvalidInput",
                "{bad:?}"
            );
        }
    }

    fn entry(host: &str, port: u16, key: &str) -> KnownHostEntry {
        KnownHostEntry {
            id: hopline_core::model::EntityId::new(),
            slug: String::new(),
            host: host.into(),
            port,
            key_type: "ssh-ed25519".into(),
            public_key: format!("ssh-ed25519 {key}"),
        }
    }

    #[tokio::test]
    async fn known_hosts_deduped_on_persist() {
        let (_d, s) = unlocked().await;
        s.persist_host_keys(vec![
            entry("a.example.com", 22, "K1"),
            entry("A.example.com", 22, "K1"),
            entry("a.example.com", 2222, "K2"),
        ])
        .unwrap();
        s.persist_host_keys(vec![entry("a.example.com", 22, "K1")])
            .unwrap();
        let n = s.with(|u| Ok(u.vault.known_hosts().count())).unwrap();
        assert_eq!(n, 2);
    }

    #[tokio::test]
    async fn connect_and_sessions_validate_input() {
        let (_d, s) = unlocked().await;
        let rec = Arc::new(Recorder(std::sync::Mutex::new(vec![])));
        let nop: Sink<Vec<u8>> = Arc::new(|_| {});
        let nop_e: Sink<SessionEvent> = Arc::new(|_| {});
        let e = s
            .connect(rec.clone(), None, None, 80, 24, nop.clone(), nop_e.clone())
            .await
            .unwrap_err();
        assert_eq!(e.kind, "InvalidInput");
        let e = s
            .connect(rec, None, Some("bad host".into()), 80, 24, nop, nop_e)
            .await
            .unwrap_err();
        assert_eq!(e.kind, "InvalidInput");
        assert_eq!(
            s.session_write("nope".into(), vec![1])
                .await
                .unwrap_err()
                .kind,
            "NotFound"
        );
        assert_eq!(
            s.session_close("nope".into()).await.unwrap_err().kind,
            "NotFound"
        );
    }
}
