//! Tunnels: forwards saved on hosts and folders, and the runs that carry them. A run dials its
//! host headless through `route` (no tab needed) and keeps the connection up while it runs.
use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use hopkeel_core::model::{EntityId, FolderPath, Tunnel, TunnelKind};
use hopkeel_core::tunnel::{self, TunnelEvent, TunnelSpec};
use serde::{Deserialize, Serialize};
use specta::Type;
use tauri::ipc::Channel;
use tauri::{AppHandle, State};
use tokio::sync::{mpsc, oneshot};
use tokio::task::JoinHandle;

use super::session::{AppEmitter, Sink};
use crate::commands::hosts::create_vault;
use crate::error::{AppError, Result};
use crate::state::{blocking, guard, parse_id, AppState, Emitter, RouteTarget};

/// The app-wide event every run's status changes go out on (auto-started runs have no channel).
pub const TUNNEL_EVENT: &str = "tunnel";
const LABEL_MAX: usize = 80;
const LOOPBACK: [&str; 3] = ["127.0.0.1", "::1", "localhost"];

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "lowercase")]
pub enum TunnelKindDto {
    Local,
    Remote,
    Dynamic,
}

impl From<TunnelKind> for TunnelKindDto {
    fn from(k: TunnelKind) -> Self {
        match k {
            TunnelKind::Local => Self::Local,
            TunnelKind::Remote => Self::Remote,
            TunnelKind::Dynamic => Self::Dynamic,
        }
    }
}

impl From<TunnelKindDto> for TunnelKind {
    fn from(k: TunnelKindDto) -> Self {
        match k {
            TunnelKindDto::Local => Self::Local,
            TunnelKindDto::Remote => Self::Remote,
            TunnelKindDto::Dynamic => Self::Dynamic,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Type)]
#[serde(rename_all = "lowercase")]
pub enum TunnelState {
    Starting,
    Up,
    Error,
    Stopped,
}

/// A run's state; the `start_tunnel` channel and the `tunnel` event carry it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Type)]
pub struct TunnelStatus {
    pub run_id: String,
    pub tunnel_id: String,
    pub host_id: String,
    pub state: TunnelState,
    pub bound_port: Option<u16>,
    /// Why it failed (state `error`); while up, the last warning (a forward that could not
    /// reach its target, or an accepted host key that was not saved).
    pub error: Option<String>,
    /// Bytes since the run started: local side towards SSH.
    // TS `number` (u32 is only how specta is told so): the JSON number stays exact up to 8 PiB.
    #[specta(type = u32)]
    pub up: u64,
    /// When it came up, in seconds since the Unix epoch (TS `number`); the UI shows "up 2h 14m".
    #[specta(type = Option<u32>)]
    pub up_since: Option<u64>,
    /// Bytes since the run started: SSH towards the local side.
    // TS `number` (u32 is only how specta is told so): the JSON number stays exact up to 8 PiB.
    #[specta(type = u32)]
    pub down: u64,
}

/// One row per (tunnel, host it applies to); a folder tunnel with no host below has `host_id` None.
#[derive(Debug, Clone, Serialize, Type)]
pub struct TunnelDto {
    pub id: String,
    pub vault_id: String,
    pub label: String,
    pub kind: TunnelKindDto,
    pub bind_addr: String,
    pub bind_port: u16,
    pub target_host: Option<String>,
    pub target_port: Option<u16>,
    pub auto_start: bool,
    pub host_id: Option<String>,
    /// Set for a folder's tunnel (inherited by `host_id`).
    pub folder: Option<Vec<String>>,
    /// The host's label.
    pub through_host: Option<String>,
    /// The current run, if any (`stop_tunnel` takes it).
    pub run_id: Option<String>,
    pub state: TunnelState,
    pub bound_port: Option<u16>,
    pub error: Option<String>,
    #[specta(type = Option<u32>)]
    pub up_since: Option<u64>,
    #[specta(type = u32)]
    pub up: u64,
    #[specta(type = u32)]
    pub down: u64,
}

/// Exactly one of `host_id` and `folder`.
#[derive(Debug, Clone, Deserialize, Type)]
pub struct TunnelForm {
    pub id: Option<String>,
    /// The vault a new tunnel goes in; required without `id`, ignored with it.
    pub vault_id: Option<String>,
    pub label: String,
    pub kind: TunnelKindDto,
    pub bind_addr: String,
    pub bind_port: u16,
    pub target_host: Option<String>,
    pub target_port: Option<u16>,
    pub auto_start: bool,
    pub host_id: Option<String>,
    pub folder: Option<Vec<String>>,
}

type Key = (EntityId, EntityId);

struct Run {
    status: TunnelStatus,
    /// Started because its host connected in a tab; stops when the host's last tab closes.
    auto: bool,
    /// Dropping it (or sending) makes the run stop and report `stopped`.
    stop: Option<oneshot::Sender<()>>,
    task: Option<JoinHandle<()>>,
    /// Where a run that has already ended (error) says it is now stopped.
    emitter: Arc<dyn Emitter>,
}

/// Runs keyed by (tunnel, host). Only `starting` and `up` runs are live; an `error` run stays
/// listed (for Retry) until it is started again or stopped.
#[derive(Default)]
pub struct TunnelManager {
    runs: Mutex<HashMap<Key, Run>>,
}

/// Runs taken out of the manager; `finish` stops them and waits.
#[must_use = "the runs stop only when finished"]
pub struct Taken(Vec<Run>);

impl Taken {
    pub async fn finish(self) {
        // Every stop first: one slow remote cancel must not keep the other listeners open.
        let tasks: Vec<_> = self
            .0
            .into_iter()
            .filter_map(|r| {
                drop(r.stop);
                match r.task {
                    Some(t) if !t.is_finished() => Some(t),
                    // Ended (error) or never ran: nothing else will report, so say stopped here.
                    _ => {
                        r.emitter.tunnel(&TunnelStatus {
                            state: TunnelState::Stopped,
                            ..r.status
                        });
                        None
                    }
                }
            })
            .collect();
        for t in tasks {
            let _ = t.await;
        }
    }

    /// `finish` in the background, from sync code (a vault command on the blocking pool).
    pub fn finish_later(self) {
        if self.0.is_empty() {
            return;
        }
        match tokio::runtime::Handle::try_current() {
            Ok(rt) => drop(rt.spawn(self.finish())),
            // No runtime: dropping the stops still ends the live runs.
            Err(_) => drop(self),
        }
    }
}

impl TunnelManager {
    fn take(&self, f: impl Fn(&Key, &Run) -> bool) -> Taken {
        let mut runs = guard(&self.runs);
        let keys: Vec<Key> = runs.keys().filter(|k| f(k, &runs[k])).copied().collect();
        Taken(keys.iter().filter_map(|k| runs.remove(k)).collect())
    }

    /// Every run, for lock.
    pub fn take_all(&self) -> Taken {
        self.take(|_, _| true)
    }

    /// The auto-started runs of `host`, once its last terminal session has gone.
    pub fn take_auto(&self, host: EntityId) -> Taken {
        self.take(|k, r| k.1 == host && r.auto)
    }

    fn status(&self, key: &Key) -> Option<TunnelStatus> {
        guard(&self.runs).get(key).map(|r| r.status.clone())
    }

    /// Records a run's new status if it is still the current run for its key; a final
    /// `stopped` removes it.
    fn update(&self, key: Key, s: &TunnelStatus) {
        let mut runs = guard(&self.runs);
        if runs.get(&key).is_some_and(|r| r.status.run_id == s.run_id) {
            if s.state == TunnelState::Stopped {
                runs.remove(&key);
            } else if let Some(r) = runs.get_mut(&key) {
                r.status = s.clone();
            }
        }
    }
}

/// Whether tunnel `t` still applies to host `h` (its own, or its folder's with `h` below).
fn applies(u: &crate::state::Unlocked, t: EntityId, h: EntityId) -> bool {
    u.vaults
        .of_host(h)
        .is_ok_and(|v| v.tunnels_for_host(h).iter().any(|(x, _)| x.id == t))
}

fn check_addr(what: &str, s: &str) -> Result<()> {
    let ok = !s.is_empty()
        && s.len() <= 253
        && s.chars()
            .all(|c| c.is_ascii_alphanumeric() || ".-_:[]%".contains(c));
    if ok {
        Ok(())
    } else {
        Err(AppError::invalid(format!(
            "{what} is not a host name or address: {s:?}"
        )))
    }
}

/// A listener on anything but loopback is reachable by others: only with the UI's confirmation.
fn check_bind(addr: &str, allow_public_bind: bool) -> Result<()> {
    if allow_public_bind || LOOPBACK.contains(&addr) {
        Ok(())
    } else {
        Err(AppError::invalid(format!(
            "{addr} is not loopback: listening there needs confirmation"
        )))
    }
}

fn validate(form: &TunnelForm) -> Result<()> {
    let label = form.label.trim();
    if label.is_empty() || label.chars().count() > LABEL_MAX {
        return Err(AppError::invalid("label must be 1 to 80 characters"));
    }
    check_addr("the listen address", &form.bind_addr)?;
    match form.kind {
        TunnelKindDto::Dynamic => {
            if form.target_host.is_some() || form.target_port.is_some() {
                return Err(AppError::invalid("a SOCKS proxy has no target"));
            }
        }
        TunnelKindDto::Local | TunnelKindDto::Remote => {
            check_addr(
                "the target host",
                form.target_host.as_deref().unwrap_or_default(),
            )?;
            if form.target_port.is_none_or(|p| p == 0) {
                return Err(AppError::invalid("target port must be 1 to 65535"));
            }
        }
    }
    Ok(())
}

impl AppState {
    pub fn list_tunnels(&self) -> Result<Vec<TunnelDto>> {
        let rows = self.with(|u| {
            let mut rows = vec![];
            let mut seen = std::collections::HashSet::new();
            for o in u.vaults.iter() {
                let v = &o.vault;
                for (_, h) in v.hosts() {
                    for (t, inherited) in v.tunnels_for_host(h.id) {
                        seen.insert(t.id);
                        rows.push((v.id(), t, inherited, Some((h.id, h.label.clone()))));
                    }
                }
                // A folder's tunnel with no host below still shows in its folder's settings.
                for t in v.tunnels() {
                    if !seen.contains(&t.id) {
                        if let Some(f) = &t.folder {
                            rows.push((v.id(), t.clone(), Some(f.clone()), None));
                        }
                    }
                }
            }
            Ok(rows)
        })?;
        Ok(rows
            .into_iter()
            .map(|(vault, t, folder, host)| {
                let run = host
                    .as_ref()
                    .and_then(|(h, _)| self.tunnels.status(&(t.id, *h)));
                let run = run.as_ref();
                TunnelDto {
                    id: t.id.to_string(),
                    vault_id: vault.to_string(),
                    label: t.label,
                    kind: t.kind.into(),
                    bind_addr: t.bind_addr,
                    bind_port: t.bind_port,
                    target_host: t.target_host,
                    target_port: t.target_port,
                    auto_start: t.auto_start,
                    host_id: host.as_ref().map(|(h, _)| h.to_string()),
                    folder: folder.map(|f| f.segments().to_vec()),
                    through_host: host.map(|(_, l)| l),
                    run_id: run.map(|r| r.run_id.clone()),
                    state: run.map_or(TunnelState::Stopped, |r| r.state),
                    bound_port: run.and_then(|r| r.bound_port),
                    error: run.and_then(|r| r.error.clone()),
                    up_since: run.and_then(|r| r.up_since),
                    up: run.map_or(0, |r| r.up),
                    down: run.map_or(0, |r| r.down),
                }
            })
            .collect())
    }

    /// Returns the tunnel id.
    pub fn save_tunnel(&self, form: TunnelForm) -> Result<String> {
        validate(&form)?;
        let id = form.id.as_deref().map(parse_id).transpose()?;
        let host = form.host_id.as_deref().map(parse_id).transpose()?;
        let folder = form
            .folder
            .map(|f| FolderPath::new(f).map_err(|e| AppError::invalid(e.to_string())))
            .transpose()?;
        if host.is_some() == folder.is_some() {
            return Err(AppError::invalid("give either host_id or folder"));
        }
        let (id, moved) = self.with(|u| {
            let vid = match id {
                Some(id) => u
                    .vaults
                    .find_tunnel(id)?
                    .map(|(v, _)| v)
                    .ok_or_else(|| AppError::not_found("tunnel"))?,
                None => create_vault(form.vault_id.as_deref())?,
            };
            // A tunnel's host is in the tunnel's own vault.
            if let Some(h) = host {
                u.vaults
                    .vault(vid)?
                    .host(h)
                    .ok_or_else(|| AppError::not_found("host"))?;
            }
            let id = id.unwrap_or_else(EntityId::new);
            // A running forward keeps its old listener: a changed forward stops it (I4).
            let moved = u.vaults.vault(vid)?.tunnel(id).is_some_and(|t| {
                (
                    t.kind,
                    &t.bind_addr,
                    t.bind_port,
                    &t.target_host,
                    t.target_port,
                ) != (
                    form.kind.into(),
                    &form.bind_addr,
                    form.bind_port,
                    &form.target_host,
                    form.target_port,
                )
            });
            u.vaults.vault_mut(vid)?.put_tunnel(Tunnel {
                id,
                slug: String::new(),
                label: form.label.trim().to_owned(),
                host,
                folder,
                kind: form.kind.into(),
                bind_addr: form.bind_addr,
                bind_port: form.bind_port,
                target_host: form.target_host,
                target_port: form.target_port,
                auto_start: form.auto_start,
            })?;
            Ok((id, moved))
        })?;
        if moved {
            self.tunnels.take(|k, _| k.0 == id).finish_later();
        }
        // A tunnel moved to another host or folder: runs that no longer apply stop.
        self.prune_tunnel_runs();
        Ok(id.to_string())
    }

    /// Stops the tunnel's runs, then deletes it.
    pub async fn delete_tunnel(self: &Arc<Self>, id: String) -> Result<()> {
        let id = parse_id(&id)?;
        blocking(self, move |s| {
            s.with(|u| {
                u.vaults.of_mut(id)?.delete_tunnel(id)?;
                Ok(())
            })
        })
        .await?;
        // After the vault: `launch` checks the vault under the runs lock, so a start racing
        // this delete either failed or is taken here.
        self.tunnels.take(|k, _| k.0 == id).finish().await;
        Ok(())
    }

    /// Starts tunnel `id` through `host_id` (required for a folder's tunnel) and returns the
    /// run id at once; progress follows on `sink` and the emitter's `tunnel` event.
    pub fn start_tunnel(
        self: &Arc<Self>,
        emitter: Arc<dyn Emitter>,
        id: String,
        host_id: Option<String>,
        allow_public_bind: bool,
        sink: Sink<TunnelStatus>,
    ) -> Result<String> {
        let id = parse_id(&id)?;
        let host = host_id.as_deref().map(parse_id).transpose()?;
        let (t, host) = self.with(|u| {
            let (vid, t) = u
                .vaults
                .find_tunnel(id)?
                .map(|(v, t)| (v, t.clone()))
                .ok_or_else(|| AppError::not_found("tunnel"))?;
            let host = match (t.host, host) {
                (Some(h), None) => h,
                (Some(h), Some(g)) if h == g => h,
                (Some(_), Some(_)) => {
                    return Err(AppError::invalid("this tunnel belongs to another host"))
                }
                (None, None) => return Err(AppError::invalid("a folder's tunnel needs a host")),
                (None, Some(g)) => {
                    if !u
                        .vaults
                        .vault(vid)?
                        .tunnels_for_host(g)
                        .iter()
                        .any(|(x, _)| x.id == id)
                    {
                        return Err(AppError::invalid("the host is not in the tunnel's folder"));
                    }
                    g
                }
            };
            Ok((t, host))
        })?;
        check_bind(&t.bind_addr, allow_public_bind)?;
        self.launch(emitter, t, host, false, sink)
    }

    /// Registers a `starting` run, then dials and starts it in the background.
    fn launch(
        self: &Arc<Self>,
        emitter: Arc<dyn Emitter>,
        t: Tunnel,
        host: EntityId,
        auto: bool,
        sink: Sink<TunnelStatus>,
    ) -> Result<String> {
        let key = (t.id, host);
        let run_id = EntityId::new().to_string();
        let status = TunnelStatus {
            run_id: run_id.clone(),
            tunnel_id: t.id.to_string(),
            host_id: host.to_string(),
            state: TunnelState::Starting,
            bound_port: None,
            error: None,
            up_since: None,
            up: 0,
            down: 0,
        };
        let (stop_tx, stop_rx) = oneshot::channel();
        {
            let mut runs = guard(&self.tunnels.runs);
            // Under the runs lock, so a lock either sees this run or this start sees the lock.
            // Also under the vault lock: a tunnel or host deleted (or moved out of the folder)
            // since the caller looked cannot start, and one deleted after this is pruned.
            match guard(&self.inner).as_ref() {
                None => return Err(AppError::locked()),
                Some(u) if !applies(u, t.id, host) => {
                    return Err(AppError::not_found("tunnel for this host"))
                }
                Some(_) => {}
            }
            if runs
                .get(&key)
                .is_some_and(|r| matches!(r.status.state, TunnelState::Starting | TunnelState::Up))
            {
                return Err(AppError::new("Conflict", "the tunnel is already running"));
            }
            runs.insert(
                key,
                Run {
                    status: status.clone(),
                    auto,
                    stop: Some(stop_tx),
                    task: None,
                    emitter: emitter.clone(),
                },
            );
        }
        let report: Sink<TunnelStatus> = {
            let mgr = self.tunnels.clone();
            let emitter = emitter.clone();
            Arc::new(move |s: TunnelStatus| {
                mgr.update(key, &s);
                emitter.tunnel(&s);
                sink(s);
            })
        };
        report(status.clone());
        let spec = TunnelSpec {
            kind: t.kind,
            bind_addr: t.bind_addr,
            bind_port: t.bind_port,
            target_host: t.target_host,
            target_port: t.target_port,
        };
        let task = tokio::spawn(drive(self.clone(), emitter, spec, status, stop_rx, report));
        if let Some(r) = guard(&self.tunnels.runs)
            .get_mut(&key)
            .filter(|r| r.status.run_id == run_id)
        {
            r.task = Some(task);
        }
        Ok(run_id)
    }

    /// Ends run `run_id`; an `error` run is cleared. Reports `stopped`.
    pub async fn stop_tunnel(&self, emitter: Arc<dyn Emitter>, run_id: String) -> Result<()> {
        let taken = self.tunnels.take(|_, r| r.status.run_id == run_id);
        if taken.0.is_empty() {
            return Err(AppError::not_found("tunnel run"));
        }
        // The run's own emitter reports; this one is the caller's, kept for the command's shape.
        drop(emitter);
        taken.finish().await;
        Ok(())
    }

    /// A host came up in a tab: start its `auto_start` tunnels (own and inherited) that are not
    /// running. Never a public bind: that needs the UI's confirmation, so it shows as an error.
    pub fn auto_start(self: &Arc<Self>, emitter: Arc<dyn Emitter>, host: EntityId) {
        let Ok(list) = self.with(|u| Ok(u.vaults.of_host(host)?.tunnels_for_host(host))) else {
            return;
        };
        for (t, _) in list.into_iter().filter(|(t, _)| t.auto_start) {
            let quiet: Sink<TunnelStatus> = Arc::new(|_| {});
            if let Err(e) = check_bind(&t.bind_addr, false) {
                let s = TunnelStatus {
                    run_id: EntityId::new().to_string(),
                    tunnel_id: t.id.to_string(),
                    host_id: host.to_string(),
                    state: TunnelState::Error,
                    bound_port: None,
                    error: Some(e.message),
                    up_since: None,
                    up: 0,
                    down: 0,
                };
                let mut runs = guard(&self.tunnels.runs);
                // As in `launch`: never a run after a lock.
                if guard(&self.inner).is_none() {
                    return;
                }
                let fresh = match runs.entry((t.id, host)) {
                    std::collections::hash_map::Entry::Occupied(_) => false,
                    std::collections::hash_map::Entry::Vacant(v) => {
                        v.insert(Run {
                            status: s.clone(),
                            auto: true,
                            stop: None,
                            task: None,
                            emitter: emitter.clone(),
                        });
                        true
                    }
                };
                drop(runs);
                if fresh {
                    emitter.tunnel(&s);
                }
                continue;
            }
            // Already running (manually or from another tab) is fine.
            let _ = self.launch(emitter.clone(), t, host, true, quiet);
        }
        // The tab may have closed while these started (its release found nothing to stop yet).
        if !guard(&self.sessions).values().any(|s| s.host == Some(host)) {
            self.tunnels.take_auto(host).finish_later();
        }
    }

    /// Stops runs whose (tunnel, host) no longer applies: the tunnel or host was deleted, or the
    /// host moved out of the tunnel's folder. Call after such a vault change.
    pub fn prune_tunnel_runs(&self) {
        let keys: Vec<Key> = guard(&self.tunnels.runs).keys().copied().collect();
        let Ok(stale) = self.with(|u| {
            Ok(keys
                .into_iter()
                .filter(|(t, h)| !applies(u, *t, *h))
                .collect::<Vec<_>>())
        }) else {
            return;
        };
        self.tunnels.take(|k, _| stale.contains(k)).finish_later();
    }
}

/// One run: dial, start, then report events until stopped or the tunnel ends.
async fn drive(
    state: Arc<AppState>,
    emitter: Arc<dyn Emitter>,
    spec: TunnelSpec,
    mut st: TunnelStatus,
    mut stop: oneshot::Receiver<()>,
    report: Sink<TunnelStatus>,
) {
    let host = st.host_id.clone();
    let started = async {
        let routed = state.route(emitter, RouteTarget::Host(host)).await?;
        let (tx, rx) = mpsc::channel(32);
        let rt = tunnel::start(routed.conn, spec, tx).await?;
        Ok::<_, AppError>((rt, rx, routed.warning))
    };
    let (rt, mut rx) = tokio::select! {
        // A stop asked for wins over the dial failing meanwhile (a deleted host fails it at once).
        biased;
        _ = &mut stop => {
            st.state = TunnelState::Stopped;
            return report(st);
        }
        r = started => match r {
            Ok((rt, rx, warning)) => {
                st.error = warning;
                (rt, rx)
            }
            // A lock while dialling fails the dial ("locked") before it drops our stop: that is a stop.
            Err(_) if guard(&state.inner).is_none() => {
                st.state = TunnelState::Stopped;
                return report(st);
            }
            Err(e) => {
                st.state = TunnelState::Error;
                st.error = Some(e.message);
                return report(st);
            }
        },
    };
    loop {
        tokio::select! {
            biased;
            _ = &mut stop => {
                rt.stop().await;
                st.state = TunnelState::Stopped;
                return report(st);
            }
            ev = rx.recv() => match ev {
                Some(TunnelEvent::Up { bound_port }) => {
                    st.state = TunnelState::Up;
                    st.bound_port = Some(bound_port);
                    st.up_since = std::time::SystemTime::now()
                        .duration_since(std::time::UNIX_EPOCH)
                        .ok()
                        .map(|d| d.as_secs());
                }
                Some(TunnelEvent::Traffic { up, down }) => {
                    st.up += up;
                    st.down += down;
                }
                // One forward failed; the tunnel itself is still up.
                Some(TunnelEvent::Error(m)) => st.error = Some(m),
                Some(TunnelEvent::Closed(Some(reason))) => {
                    st.state = TunnelState::Error;
                    st.error = Some(reason);
                    return report(st);
                }
                Some(TunnelEvent::Closed(None)) | None => {
                    st.state = TunnelState::Stopped;
                    return report(st);
                }
            },
        }
        report(st.clone());
    }
}

#[tauri::command]
#[specta::specta]
pub async fn list_tunnels(state: State<'_, Arc<AppState>>) -> Result<Vec<TunnelDto>> {
    blocking(state.inner(), |s| s.list_tunnels()).await
}

/// Returns the tunnel id. Ports are 1–65535 (a listen port of 0 lets the system pick).
#[tauri::command]
#[specta::specta]
pub async fn save_tunnel(state: State<'_, Arc<AppState>>, form: TunnelForm) -> Result<String> {
    blocking(state.inner(), move |s| s.save_tunnel(form)).await
}

#[tauri::command]
#[specta::specta]
pub async fn delete_tunnel(state: State<'_, Arc<AppState>>, id: String) -> Result<()> {
    state.inner().delete_tunnel(id).await
}

/// Returns the run id. `allow_public_bind` must be true to listen on anything but loopback;
/// the UI sends it only after the user confirmed.
#[tauri::command]
#[specta::specta]
pub async fn start_tunnel(
    app: AppHandle,
    state: State<'_, Arc<AppState>>,
    id: String,
    host_id: Option<String>,
    allow_public_bind: bool,
    on_event: Channel<TunnelStatus>,
) -> Result<String> {
    state.inner().start_tunnel(
        Arc::new(AppEmitter(app)),
        id,
        host_id,
        allow_public_bind,
        Arc::new(move |s| {
            let _ = on_event.send(s);
        }),
    )
}

#[tauri::command]
#[specta::specta]
pub async fn stop_tunnel(
    app: AppHandle,
    state: State<'_, Arc<AppState>>,
    run_id: String,
) -> Result<()> {
    state
        .inner()
        .stop_tunnel(Arc::new(AppEmitter(app)), run_id)
        .await
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::commands::hosts::HostForm;
    use crate::commands::session::tests::{direct_host, live, until, AutoAnswer};
    use crate::state::test_support::*;

    pub(crate) type Seen = Arc<Mutex<Vec<TunnelStatus>>>;

    /// An emitter that records `tunnel` events into `seen` (prompts go nowhere).
    pub(crate) fn rec_seen(seen: &Seen) -> Arc<dyn Emitter> {
        struct E(Seen);
        impl Emitter for E {
            fn prompt(&self, _: &crate::commands::prompt::PromptRequest) {}
            fn tunnel(&self, s: &TunnelStatus) {
                guard(&self.0).push(s.clone());
            }
        }
        Arc::new(E(seen.clone()))
    }

    pub(crate) fn recorder() -> (Seen, Sink<TunnelStatus>) {
        let seen: Seen = Arc::default();
        let s = seen.clone();
        (seen, Arc::new(move |x| guard(&s).push(x)))
    }

    pub(crate) fn host_at(s: &AppState, folder: &[&str], port: u16) -> String {
        s.save_host(HostForm {
            vault_id: pid(s),
            id: None,
            label: format!("h{port}"),
            hostname: "127.0.0.1".into(),
            port: Some(port),
            username: Some("test".into()),
            folder: folder.iter().map(|x| x.to_string()).collect(),
            identity: None,
            no_identity: false,
            proxy: None,
            no_proxy: false,
            no_startup_snippet: false,
            jump: None,
            env: Default::default(),
            startup_snippet: None,
            tags: vec![],
            terminal: None,
            detect_os: None,
            agent_forward: None,
            startup_seen: None,
        })
        .unwrap()
    }

    pub(crate) fn form(host: Option<&str>, folder: Option<&[&str]>) -> TunnelForm {
        TunnelForm {
            vault_id: None,
            id: None,
            label: "pg".into(),
            kind: TunnelKindDto::Local,
            bind_addr: "127.0.0.1".into(),
            bind_port: 0,
            target_host: Some("127.0.0.1".into()),
            target_port: Some(22),
            auto_start: false,
            host_id: host.map(Into::into),
            folder: folder.map(|f| f.iter().map(|x| x.to_string()).collect()),
        }
    }

    fn rec() -> Arc<dyn Emitter> {
        Arc::new(Recorder(Default::default()))
    }

    #[tokio::test]
    async fn save_validates_ports_kinds_and_owner() {
        let (_d, s) = unlocked().await;
        let h = host_at(&s, &[], 22);
        let bad = |f: TunnelForm| s.save_tunnel(f).unwrap_err().kind;
        assert_eq!(bad(form(None, None).in_vault(&s)), "InvalidInput");
        assert_eq!(
            bad(form(Some(&h), Some(&["prod"])).in_vault(&s)),
            "InvalidInput"
        );
        assert_eq!(
            bad(TunnelForm {
                target_port: Some(0),
                ..form(Some(&h), None).in_vault(&s)
            }),
            "InvalidInput"
        );
        assert_eq!(
            bad(TunnelForm {
                target_host: None,
                ..form(Some(&h), None).in_vault(&s)
            }),
            "InvalidInput"
        );
        assert_eq!(
            bad(TunnelForm {
                kind: TunnelKindDto::Dynamic,
                ..form(Some(&h), None).in_vault(&s)
            }),
            "InvalidInput"
        );
        assert_eq!(
            bad(TunnelForm {
                bind_addr: "a b".into(),
                ..form(Some(&h), None).in_vault(&s)
            }),
            "InvalidInput"
        );
        assert_eq!(bad(form(None, Some(&[".."])).in_vault(&s)), "InvalidInput");
        assert_eq!(
            bad(form(Some(&EntityId::new().to_string()), None).in_vault(&s)),
            "NotFound"
        );
        s.save_tunnel(TunnelForm {
            kind: TunnelKindDto::Dynamic,
            target_host: None,
            target_port: None,
            ..form(Some(&h), None).in_vault(&s)
        })
        .unwrap();
    }

    #[tokio::test]
    async fn folder_tunnel_is_one_row_per_host_below() {
        let (_d, s) = unlocked().await;
        let a = host_at(&s, &["prod"], 1);
        let b = host_at(&s, &["prod", "db"], 2);
        host_at(&s, &["staging"], 3);
        let ft = s
            .save_tunnel(form(None, Some(&["prod"])).in_vault(&s))
            .unwrap();
        s.save_tunnel(form(None, Some(&["empty"])).in_vault(&s))
            .unwrap();
        let rows = s.list_tunnels().unwrap();
        let mut hosts: Vec<_> = rows
            .iter()
            .filter(|r| r.id == ft)
            .map(|r| r.host_id.clone().unwrap())
            .collect();
        hosts.sort();
        let mut want = vec![a, b];
        want.sort();
        assert_eq!(hosts, want);
        assert!(
            rows.iter()
                .filter(|r| r.id == ft)
                .all(|r| r.folder == Some(vec!["prod".to_string()])
                    && r.state == TunnelState::Stopped)
        );
        // A folder with no host below still lists its tunnel, through no host.
        assert!(rows
            .iter()
            .any(|r| r.folder == Some(vec!["empty".to_string()]) && r.host_id.is_none()));
    }

    #[tokio::test]
    async fn public_bind_needs_flag() {
        let (_d, s) = unlocked().await;
        let s = Arc::new(s);
        let h = host_at(&s, &[], 1);
        for kind in [
            TunnelKindDto::Local,
            TunnelKindDto::Remote,
            TunnelKindDto::Dynamic,
        ] {
            let dynamic = kind == TunnelKindDto::Dynamic;
            let id = s
                .save_tunnel(TunnelForm {
                    kind,
                    bind_addr: "0.0.0.0".into(),
                    target_host: (!dynamic).then(|| "127.0.0.1".into()),
                    target_port: (!dynamic).then_some(22),
                    ..form(Some(&h), None).in_vault(&s)
                })
                .unwrap();
            let (_seen, sink) = recorder();
            let e = s.start_tunnel(rec(), id, None, false, sink).unwrap_err();
            assert_eq!(e.kind, "InvalidInput");
            assert!(e.message.contains("0.0.0.0"), "{}", e.message);
        }
        assert!(guard(&s.tunnels.runs).is_empty(), "nothing started");
    }

    #[tokio::test]
    async fn folder_tunnel_start_needs_a_host_below() {
        let (_d, s) = unlocked().await;
        let s = Arc::new(s);
        let other = host_at(&s, &["staging"], 1);
        let id = s
            .save_tunnel(form(None, Some(&["prod"])).in_vault(&s))
            .unwrap();
        let (_seen, sink) = recorder();
        let e = s
            .start_tunnel(rec(), id.clone(), None, false, sink.clone())
            .unwrap_err();
        assert_eq!(e.kind, "InvalidInput");
        let e = s
            .start_tunnel(rec(), id, Some(other), false, sink)
            .unwrap_err();
        assert_eq!(e.kind, "InvalidInput");
    }

    /// I4: a run whose tunnel moved to another host, or whose forward changed, stops on save.
    #[tokio::test]
    async fn save_stops_runs_that_no_longer_apply() {
        let mute = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = mute.local_addr().unwrap().port();
        let (_d, s) = unlocked().await;
        let s = Arc::new(s);
        let (a, b) = (host_at(&s, &[], port), host_at(&s, &[], port));
        let start = |id: &str| {
            let (_seen, sink) = recorder();
            s.start_tunnel(rec(), id.to_owned(), None, false, sink)
                .unwrap()
        };
        let id = s.save_tunnel(form(Some(&a), None).in_vault(&s)).unwrap();
        start(&id);
        let same = TunnelForm {
            id: Some(id.clone()),
            label: "renamed".into(),
            ..form(Some(&a), None).in_vault(&s)
        };
        s.save_tunnel(same.clone()).unwrap();
        assert_eq!(guard(&s.tunnels.runs).len(), 1, "a rename keeps it running");
        s.save_tunnel(TunnelForm {
            bind_port: same.bind_port + 1,
            ..same.clone()
        })
        .unwrap();
        assert!(guard(&s.tunnels.runs).is_empty(), "a new port stops it");
        let moved = TunnelForm {
            bind_port: same.bind_port + 1,
            ..same
        };
        start(&id);
        s.save_tunnel(TunnelForm {
            host_id: Some(b.clone()),
            ..moved
        })
        .unwrap();
        assert!(guard(&s.tunnels.runs).is_empty(), "re-parented: stopped");
    }

    #[tokio::test]
    async fn lock_stops_all_runs() {
        // Accepts (in the backlog) and never says a word, so the run stays `starting`.
        let mute = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = mute.local_addr().unwrap().port();
        let (_d, s) = unlocked().await;
        let s = Arc::new(s);
        let h = host_at(&s, &[], port);
        let id = s.save_tunnel(form(Some(&h), None).in_vault(&s)).unwrap();
        let (seen, sink) = recorder();
        let run = s
            .start_tunnel(rec(), id.clone(), None, false, sink.clone())
            .unwrap();
        assert_eq!(
            s.start_tunnel(rec(), id, None, false, sink)
                .unwrap_err()
                .kind,
            "Conflict",
            "one run per (tunnel, host)"
        );
        assert_eq!(s.list_tunnels().unwrap()[0].state, TunnelState::Starting);
        s.lock().await.unwrap();
        assert!(guard(&s.tunnels.runs).is_empty());
        let seen = guard(&seen);
        assert_eq!(
            seen.last().map(|x| (x.run_id.as_str(), x.state)),
            Some((run.as_str(), TunnelState::Stopped)),
            "{seen:?}"
        );
    }

    /// Starts a host tunnel headless against the `direct` fixture, sees it up and forwarding,
    /// then lock stops it.
    #[tokio::test]
    async fn live_host_tunnel_up_then_lock_stops() {
        if !live() {
            return;
        }
        let (_d, s) = unlocked().await;
        let s = Arc::new(s);
        let h = direct_host(&s).await;
        let id = s.save_tunnel(form(Some(&h), None).in_vault(&s)).unwrap();
        let auto = Arc::new(AutoAnswer {
            pending: s.prompts.clone(),
            host_key_prompts: Default::default(),
        });
        let (seen, sink) = recorder();
        s.start_tunnel(auto, id, None, false, sink).unwrap();
        until("up", || {
            guard(&seen).iter().any(|x| x.state == TunnelState::Up)
        })
        .await;
        let port = guard(&seen).iter().find_map(|x| x.bound_port).unwrap();
        // The forward reaches the fixture's sshd: its banner comes back.
        let mut c = tokio::net::TcpStream::connect(("127.0.0.1", port))
            .await
            .unwrap();
        let mut buf = [0u8; 4];
        tokio::io::AsyncReadExt::read_exact(&mut c, &mut buf)
            .await
            .unwrap();
        assert_eq!(&buf, b"SSH-");
        assert_eq!(s.list_tunnels().unwrap()[0].state, TunnelState::Up);
        s.lock().await.unwrap();
        assert_eq!(
            guard(&seen).last().map(|x| x.state),
            Some(TunnelState::Stopped)
        );
        assert!(tokio::net::TcpStream::connect(("127.0.0.1", port))
            .await
            .is_err());
    }

    /// An `auto_start` tunnel comes up with its host's tab and stops when that tab closes.
    #[tokio::test]
    async fn live_auto_start_follows_the_tab() {
        if !live() {
            return;
        }
        let (_d, s) = unlocked().await;
        let s = Arc::new(s);
        let h = direct_host(&s).await;
        s.save_tunnel(TunnelForm {
            auto_start: true,
            ..form(Some(&h), None).in_vault(&s)
        })
        .unwrap();
        let auto = Arc::new(AutoAnswer {
            pending: s.prompts.clone(),
            host_key_prompts: Default::default(),
        });
        let tab = s
            .connect(
                auto,
                Some(h),
                None,
                80,
                24,
                false,
                Arc::new(|_| {}),
                Arc::new(|_| {}),
            )
            .await
            .unwrap();
        until("auto up", || {
            s.list_tunnels().unwrap()[0].state == TunnelState::Up
        })
        .await;
        s.session_close(tab).await.unwrap();
        until("auto stopped", || guard(&s.tunnels.runs).is_empty()).await;
    }

    /// `route` hands back the "not saved" warning when an accepted host key cannot be stored.
    // The unsavable known_hosts is a symlink to a directory: unix only.
    #[cfg(unix)]
    #[tokio::test]
    async fn live_route_warns_when_host_key_not_saved() {
        if !live() {
            return;
        }
        let (d, s) = unlocked().await;
        let s = Arc::new(s);
        let h = direct_host(&s).await;
        let kh = s.paths.vault.join("known_hosts");
        let _ = std::fs::remove_dir_all(&kh);
        std::os::unix::fs::symlink(d.path(), &kh).unwrap();
        let auto = Arc::new(AutoAnswer {
            pending: s.prompts.clone(),
            host_key_prompts: Default::default(),
        });
        let r = s.route(auto, RouteTarget::Host(h)).await.unwrap();
        let w = r.warning.unwrap_or_default();
        assert!(w.contains("host key was not saved"), "{w}");
    }
}

#[cfg(test)]
mod owner_tests {
    use super::tests::*;
    use super::*;
    use crate::commands::session::tests::until;
    use crate::state::test_support::*;

    /// A host on a port that accepts and never speaks: its runs stay `starting`.
    fn mute() -> (std::net::TcpListener, u16) {
        let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let p = l.local_addr().unwrap().port();
        (l, p)
    }

    fn stopped(seen: &Seen) -> bool {
        guard(seen)
            .last()
            .is_some_and(|x| x.state == TunnelState::Stopped)
    }

    #[tokio::test]
    async fn deleting_a_host_stops_its_run_and_deletes_its_tunnels() {
        let (_m, port) = mute();
        let (_d, s) = unlocked().await;
        let s = Arc::new(s);
        let h = host_at(&s, &[], port);
        let id = s.save_tunnel(form(Some(&h), None).in_vault(&s)).unwrap();
        let (seen, sink) = recorder();
        s.start_tunnel(rec_seen(&seen), id, None, false, sink)
            .unwrap();
        s.delete_host(h).unwrap();
        assert!(guard(&s.tunnels.runs).is_empty());
        until("stopped", || stopped(&seen)).await;
        assert_eq!(
            s.with(|u| Ok(u.vaults.personal().tunnels().count()))
                .unwrap(),
            0
        );
    }

    #[tokio::test]
    async fn moving_a_host_out_of_the_folder_stops_the_folder_tunnel_run() {
        let (_m, port) = mute();
        let (_d, s) = unlocked().await;
        let s = Arc::new(s);
        let h = host_at(&s, &["prod"], port);
        let id = s
            .save_tunnel(form(None, Some(&["prod"])).in_vault(&s))
            .unwrap();
        let (seen, sink) = recorder();
        s.start_tunnel(rec_seen(&seen), id, Some(h.clone()), false, sink)
            .unwrap();
        s.move_host(h, vec!["staging".into()]).unwrap();
        assert!(guard(&s.tunnels.runs).is_empty());
        until("stopped", || stopped(&seen)).await;
    }

    #[tokio::test]
    async fn moving_a_folder_keeps_its_tunnel_run_and_rewrites_the_folder() {
        let (_m, port) = mute();
        let (_d, s) = unlocked().await;
        let s = Arc::new(s);
        let h = host_at(&s, &["prod"], port);
        let id = s
            .save_tunnel(form(None, Some(&["prod"])).in_vault(&s))
            .unwrap();
        let (seen, sink) = recorder();
        s.start_tunnel(rec_seen(&seen), id, Some(h), false, sink)
            .unwrap();
        s.move_folder(pv(&s), vec!["prod".into()], vec!["infra".into()])
            .unwrap();
        assert_eq!(guard(&s.tunnels.runs).len(), 1, "the run survives");
        let rows = s.list_tunnels().unwrap();
        assert_eq!(
            rows[0].folder,
            Some(vec!["infra".to_string(), "prod".to_string()])
        );
        assert!(!stopped(&seen));
        assert_eq!(
            s.move_folder(
                pv(&s),
                vec!["infra".into()],
                vec!["infra".into(), "prod".into()]
            )
            .unwrap_err()
            .kind,
            "Conflict"
        );
        assert_eq!(
            s.move_folder(pv(&s), vec!["bad/seg".into()], vec![])
                .unwrap_err()
                .kind,
            "InvalidInput"
        );
    }

    #[tokio::test]
    async fn deleting_a_failed_tunnel_reports_stopped() {
        // Nothing listens on port 1: the run ends in `error` at once.
        let (_d, s) = unlocked().await;
        let s = Arc::new(s);
        let h = host_at(&s, &[], 1);
        let id = s.save_tunnel(form(Some(&h), None).in_vault(&s)).unwrap();
        let (seen, sink) = recorder();
        s.start_tunnel(rec_seen(&seen), id.clone(), None, false, sink)
            .unwrap();
        until("error", || {
            guard(&seen).iter().any(|x| x.state == TunnelState::Error)
        })
        .await;
        s.delete_tunnel(id).await.unwrap();
        assert!(stopped(&seen), "{:?}", guard(&seen));
    }
}
