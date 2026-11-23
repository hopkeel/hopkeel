//! Routes through jump hosts, and a pool that shares hop connections between routes.
use std::collections::HashMap;
use std::sync::{Arc, Mutex, Weak};

use tokio::sync::mpsc;

use secrecy::ExposeSecret;

use super::auth::{Hop, Prompter, ResolvedAuth, TotpFill};
use super::connection::{Connection, Transport};
use super::known_hosts::KnownHosts;
use super::log::ConnLog;
use crate::crypto::KeyStore;
use crate::error::{CoreError, Result};
use crate::model::{AuthMethod, EntityId, KnownHostEntry};
use crate::net::proxy::{self, ResolvedProxy};
use crate::totp::TotpSecret;
use crate::vault::{ResolvedHost, Vault};

/// The hops to `host_id`, first jump first and the host itself last. Each jump host
/// brings its own identity and its own jumps (placed before it); a host reached twice
/// keeps its first place. A hop whose one-time-code key cannot be read goes without auto-fill,
/// with a warning in `log`.
pub fn build_hops(
    vault: &Vault,
    keys: &KeyStore,
    host_id: EntityId,
    log: &ConnLog,
) -> Result<Vec<Hop>> {
    let mut route = vec![];
    flatten(vault, host_id, &mut vec![], &mut route)?;
    let forward = vault.resolve_host(host_id)?.agent_forward;
    // The host being opened decides the proxy, whatever its jump hosts say; it dials hop 0.
    let mut proxy = vault
        .resolve_host(host_id)?
        .proxy
        .map(|p| -> Result<ResolvedProxy> {
            Ok(ResolvedProxy {
                kind: p.kind,
                host: p.host,
                port: p.port,
                username: p.username,
                password: p.password.map(|s| vault.get_secret(s, keys)).transpose()?,
            })
        })
        .transpose()?;
    let mut hops = route
        .into_iter()
        .enumerate()
        .map(|(i, r)| {
            let mut hop = to_hop(vault, keys, r, &log.for_hop(i))?;
            hop.proxy = proxy.take();
            Ok(hop)
        })
        .collect::<Result<Vec<_>>>()?;
    // Only the host being opened may ask; its jump hosts never forward.
    if let Some(last) = hops.last_mut() {
        last.agent_forward = forward;
    }
    Ok(hops)
}

/// The hosts of `host_id`'s route in hop order (jumps first, `host_id` last), as `build_hops`
/// lays them out.
pub fn route_hosts(vault: &Vault, host_id: EntityId) -> Result<Vec<EntityId>> {
    let mut route = vec![];
    flatten(vault, host_id, &mut vec![], &mut route)?;
    Ok(route.into_iter().map(|r| r.host.id).collect())
}

fn flatten(
    vault: &Vault,
    id: EntityId,
    stack: &mut Vec<EntityId>,
    route: &mut Vec<ResolvedHost>,
) -> Result<()> {
    // `resolve_host` already rejects cycles; this only guards the recursion itself.
    if stack.contains(&id) {
        let mut cycle = stack.clone();
        cycle.push(id);
        return Err(CoreError::JumpCycle(cycle));
    }
    let r = vault.resolve_host(id)?;
    stack.push(id);
    for j in &r.jump {
        flatten(vault, *j, stack, route)?;
    }
    stack.pop();
    if !route.iter().any(|h| h.host.id == id) {
        route.push(r);
    }
    Ok(())
}

/// The resolved one-time-code config, decrypted, when it fills prompts. An unreadable key
/// (missing, undecryptable or not base32) must not block the connection: warn, fill nothing.
fn totp_fill(
    vault: &Vault,
    keys: &KeyStore,
    r: &ResolvedHost,
    log: &ConnLog,
) -> Option<Arc<TotpFill>> {
    let (_, t) = r.totp.as_ref().filter(|(_, t)| t.autofill)?;
    let secret = vault
        .get_secret(t.secret, keys)
        .ok()
        .and_then(|k| TotpSecret::from_base32(k.expose_secret()).ok());
    if secret.is_none() {
        log.warn("one-time code key could not be read; continuing without auto-fill");
    }
    Some(Arc::new(TotpFill {
        secret: secret?,
        params: t.params,
        auto_send: t.auto_send,
    }))
}

/// How `identity` (of `vault`) signs in, its secrets opened with `keys`.
pub fn identity_auth(
    vault: &Vault,
    keys: &KeyStore,
    identity: &crate::model::Identity,
) -> Result<ResolvedAuth> {
    Ok(match identity.auth {
        AuthMethod::Password { secret } => ResolvedAuth::Password(vault.get_secret(secret, keys)?),
        AuthMethod::Key { key } => {
            let key = vault
                .key(key)
                .ok_or_else(|| CoreError::NotFound(format!("key {key}")))?;
            ResolvedAuth::Key {
                private_key: vault.get_secret(key.secret, keys)?,
                passphrase: key
                    .passphrase
                    .map(|p| vault.get_secret(p, keys))
                    .transpose()?,
            }
        }
        AuthMethod::Agent => ResolvedAuth::Agent,
        AuthMethod::KeyboardInteractive => ResolvedAuth::KeyboardInteractive,
        AuthMethod::None => ResolvedAuth::None,
    })
}

fn to_hop(vault: &Vault, keys: &KeyStore, r: ResolvedHost, log: &ConnLog) -> Result<Hop> {
    let totp = totp_fill(vault, keys, &r, log);
    let label = r.host.label;
    let Some(identity) = r.identity else {
        let Some(username) = r.host.username else {
            return Err(CoreError::AuthFailed {
                reason: format!("no username or identity configured for {label}"),
                hop: label,
            });
        };
        return Ok(Hop {
            totp,
            label,
            host: r.host.hostname,
            port: r.host.port.unwrap_or(22),
            username,
            identity: None,
            auth: ResolvedAuth::Default,
            proxy: None,
            agent_forward: false,
        });
    };
    let auth = identity_auth(vault, keys, &identity)?;
    Ok(Hop {
        totp,
        label,
        host: r.host.hostname,
        port: r.host.port.unwrap_or(22),
        username: r.host.username.unwrap_or(identity.username),
        identity: Some(identity.id),
        auth,
        proxy: None,
        agent_forward: false,
    })
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ChainProgress {
    pub hop_index: usize,
    pub label: String,
    pub state: HopState,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum HopState {
    Connecting,
    Authenticating,
    Up,
    Failed(String),
}

/// `(user, host, port, credentials)` of every hop from the first up to this one, where
/// credentials is the vault identity id or, without one, the auth method; never secret.
type Key = Vec<(String, String, u16, String)>;

fn credentials(hop: &Hop) -> String {
    let via = hop.proxy.as_ref().map_or(String::new(), |p| {
        format!(
            " via {:?}://{}:{}@{}",
            p.kind,
            p.host,
            p.port,
            p.username.as_deref().unwrap_or("")
        )
    });
    format!("{}{via}", auth_key(hop))
}

fn auth_key(hop: &Hop) -> String {
    match (hop.identity, &hop.auth) {
        (Some(id), _) => id.to_string(),
        (None, ResolvedAuth::Password(_)) => "password".into(),
        (None, ResolvedAuth::Key { .. }) => "key".into(),
        (None, ResolvedAuth::Agent) => "agent".into(),
        (None, ResolvedAuth::KeyboardInteractive) => "keyboard-interactive".into(),
        (None, ResolvedAuth::None) => "none".into(),
        (None, ResolvedAuth::Default) => "default".into(),
    }
}
/// Locked while dialling, so concurrent routes through the same prefix dial it once.
type Slot = Arc<tokio::sync::Mutex<Weak<Connection>>>;

/// Shares hop connections between routes with a common prefix. Holds them weakly: a
/// connection lives while a caller (or a connection tunnelled through it) holds it, and is
/// evicted once it closes.
#[derive(Default)]
pub struct ConnectionPool {
    slots: Mutex<HashMap<Key, Slot>>,
    new_host_keys: Mutex<Vec<KnownHostEntry>>,
}

fn live(w: &Weak<Connection>) -> Option<Arc<Connection>> {
    w.upgrade().filter(|c| !c.is_closed())
}

impl ConnectionPool {
    pub fn new() -> Self {
        Self::default()
    }

    /// Connections currently open and pooled.
    pub fn live_count(&self) -> usize {
        let slots = self.slots.lock().unwrap_or_else(|e| e.into_inner());
        slots
            .values()
            .filter(|s| s.try_lock().is_ok_and(|w| live(&w).is_some()))
            .count()
    }

    /// Host keys the user chose to save while connecting, including on attempts that then
    /// failed authentication; the caller persists them.
    pub fn take_new_host_keys(&self) -> Vec<KnownHostEntry> {
        std::mem::take(&mut *self.new_host_keys.lock().unwrap_or_else(|e| e.into_inner()))
    }

    fn slot(&self, key: &Key) -> Slot {
        let mut slots = self.slots.lock().unwrap_or_else(|e| e.into_inner());
        // Evict closed connections whose slot nobody else is using.
        slots.retain(|_, s| {
            Arc::strong_count(s) > 1 || s.try_lock().is_ok_and(|w| live(&w).is_some())
        });
        slots.entry(key.clone()).or_default().clone()
    }

    /// Connects hop by hop, each over a `direct-tcpip` channel on the one before it,
    /// reusing pooled prefixes. Stops at the first failing hop: nothing past it is dialled.
    /// Progress is best effort (dropped if `progress` is full or closed). Each step is also
    /// written to `log`, tagged with its hop.
    pub async fn connect_chain(
        &self,
        hops: Vec<Hop>,
        known: &KnownHosts,
        prompter: Arc<dyn Prompter>,
        progress: mpsc::Sender<ChainProgress>,
        log: &ConnLog,
    ) -> Result<Arc<Connection>> {
        let report = |hop_index: usize, label: &str, state: HopState| {
            let _ = progress.try_send(ChainProgress {
                hop_index,
                label: label.to_string(),
                state,
            });
        };
        let mut key = Key::new();
        let mut parent: Option<Arc<Connection>> = None;
        let last = hops.len().saturating_sub(1);
        for (i, mut hop) in hops.into_iter().enumerate() {
            let log = log.for_hop(i);
            // A forwarding connection is never shared with a non-forwarding route, and a jump hop
            // never forwards, so the permission cannot outlive the route that asked for it.
            hop.agent_forward &= i == last;
            let fwd = if hop.agent_forward { " +agent" } else { "" };
            key.push((
                hop.username.clone(),
                hop.host.clone(),
                hop.port,
                format!("{}{fwd}", credentials(&hop)),
            ));
            let label = hop.label.clone();
            let slot = self.slot(&key);
            let mut pooled = slot.lock().await;
            // Only reuse a hop tunnelled through the parent just resolved (not a dead one).
            let reusable = live(&pooled).filter(|c| match (&c.parent, &parent) {
                (None, None) => true,
                (Some(a), Some(b)) => Arc::ptr_eq(a, b),
                _ => false,
            });
            let conn = match reusable {
                Some(c) => {
                    log.info(format!("{label}: reusing the open connection"));
                    c
                }
                None => {
                    report(i, &label, HopState::Connecting);
                    match self
                        .dial(hop, parent.take(), known, prompter.clone(), &log, || {
                            report(i, &label, HopState::Authenticating)
                        })
                        .await
                    {
                        Ok(c) => {
                            *pooled = Arc::downgrade(&c);
                            c
                        }
                        Err(e) => {
                            log.error(format!("{label}: failed ({}): {e}", e.kind()));
                            report(i, &label, HopState::Failed(e.to_string()));
                            return Err(e);
                        }
                    }
                }
            };
            report(i, &label, HopState::Up);
            parent = Some(conn);
        }
        parent.ok_or_else(|| CoreError::NotFound("empty host chain".into()))
    }

    /// `connect_chain` for every hop but the last, which is always dialled anew and never put in
    /// (or taken from) the pool: a sign-in that proves the last hop's own credentials. Host keys
    /// accepted on it are kept for `take_new_host_keys` like any other.
    pub async fn connect_fresh(
        &self,
        mut hops: Vec<Hop>,
        known: &KnownHosts,
        prompter: Arc<dyn Prompter>,
        log: &ConnLog,
    ) -> Result<Arc<Connection>> {
        let last = hops
            .pop()
            .ok_or_else(|| CoreError::NotFound("empty host chain".into()))?;
        let n = hops.len();
        let parent = if hops.is_empty() {
            None
        } else {
            let (tx, _rx) = mpsc::channel(1);
            Some(
                self.connect_chain(hops, known, prompter.clone(), tx, log)
                    .await?,
            )
        };
        self.dial(last, parent, known, prompter, &log.for_hop(n), || {})
            .await
    }

    async fn dial(
        &self,
        hop: Hop,
        parent: Option<Arc<Connection>>,
        known: &KnownHosts,
        prompter: Arc<dyn Prompter>,
        log: &ConnLog,
        on_auth: impl FnOnce() + Send,
    ) -> Result<Arc<Connection>> {
        let transport = match &parent {
            None => match &hop.proxy {
                None => Transport::Tcp,
                Some(px) => {
                    log.info(format!(
                        "proxy {:?} {}:{} → {}:{}",
                        px.kind, px.host, px.port, hop.host, hop.port
                    ));
                    let s =
                        proxy::connect(px, &hop.host, hop.port, super::connection::CONNECT_TIMEOUT)
                            .await?;
                    Transport::Stream(Box::new(s))
                }
            },
            Some(p) => {
                log.info(format!(
                    "direct-tcpip → {}:{} via {}",
                    hop.host, hop.port, p.label
                ));
                // Bounded: it runs under the slot lock shared by every route through `p`.
                let open = p.handle.channel_open_direct_tcpip(
                    hop.host.clone(),
                    hop.port.into(),
                    "127.0.0.1",
                    0,
                );
                let ch = tokio::time::timeout(super::connection::CONNECT_TIMEOUT, open)
                    .await
                    .map_err(|_| CoreError::Timeout)??;
                Transport::Stream(Box::new(ch.into_stream()))
            }
        };
        let save = super::connection::Saved::default();
        // Kept even when authentication failed, or the dial was cancelled (this future dropped):
        // the user did accept this key.
        let keep = KeepAccepted(&self.new_host_keys, save.clone());
        let res = Connection::connect_reporting(
            hop,
            known,
            prompter,
            transport,
            None,
            super::connection::CONNECT_TIMEOUT,
            save.clone(),
            log,
            on_auth,
        )
        .await;
        drop(keep);
        let mut conn = res?;
        conn.parent = parent;
        Ok(Arc::new(conn))
    }
}

/// Moves a host key accepted on one hop into the pool's list for `take_new_host_keys` when the
/// hop's dial ends, however it ends: done, failed, or dropped by a cancel.
struct KeepAccepted<'a>(&'a Mutex<Vec<KnownHostEntry>>, super::connection::Saved);

impl Drop for KeepAccepted<'_> {
    fn drop(&mut self) {
        if let Some(e) = self.1.lock().unwrap_or_else(|e| e.into_inner()).take() {
            self.0.lock().unwrap_or_else(|e| e.into_inner()).push(e);
        }
    }
}
