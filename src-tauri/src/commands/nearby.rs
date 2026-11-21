//! The same-network fast path (M3-R21) for the four screens: Invite… and Add device advertise and
//! listen; Join and Pair this device look for them and send their request. The request is the one
//! already pushed to the repo (that path is unchanged and stays the fallback): its ref name and
//! exact bytes. A request received nearby lands where a fetched one does (the held join requests,
//! the found pairing requests), so Approve and its digest are unchanged.
//!
//! Off by default (Settings › Devices › "Find nearby devices while pairing or inviting"). Off,
//! nothing here opens a socket. One nearby session runs at a time; opening a screen's session
//! stops the last, and lock stops it.
use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, Weak};
use std::time::{Duration, Instant};

use hopkeel_core::invite::InviteKey;
use hopkeel_core::model::EntityId;
use hopkeel_core::nearby::{self, AdvertiseGuard, Ended, Handler, Password, Session};
use hopkeel_core::pairing::PairingCode;
use serde::{Deserialize, Serialize};
use specta::Type;
use tauri::{AppHandle, State};

use crate::commands::devices::PairingRequestDto;
use crate::commands::session::AppEmitter;
use crate::error::{AppError, Result};
use crate::state::{blocking, guard, parse_id, AppState, Emitter};

/// Found peers, nearby pairing requests, delivery and the end of a session (`NearbyEvent`).
pub const NEARBY_EVENT: &str = "nearby";
/// How long a requester looks each time before trying what it saw.
const LOOK: Duration = Duration::from_secs(3);
/// What a listener answers a request it holds with.
const HELD: &[u8] = b"held";

/// Which screen is open, with what its session needs.
#[derive(Debug, Clone, Deserialize, Type)]
#[serde(tag = "screen")]
pub enum NearbyScreen {
    /// Admin: an invite's dialog (advertises with the invite's `K(code)`).
    Invite { vault_id: String, invite_id: String },
    /// Existing device: Add device, once the code is typed.
    AddDevice { code: String },
    /// Invitee: waiting for approval after Join (sends the join request).
    Join { vault_id: String },
    /// New device: Pair this device, while the code is shown (sends the pairing request).
    PairThisDevice,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Type)]
#[serde(rename_all = "snake_case")]
pub enum NearbyEnd {
    /// The request reached the other device (or, listening, one arrived).
    Delivered,
    /// Devices nearby had another code.
    WrongCode,
    /// 10 minutes passed.
    Expired,
    /// The screen closed (or another opened, or the app locked).
    Stopped,
    /// No network that carries discovery, or it could not start.
    Failed,
}

#[derive(Debug, Clone, Serialize, Type)]
#[serde(tag = "type")]
pub enum NearbyEvent {
    /// Requester: how many Hopkeel devices are advertising nearby.
    Found { peers: u32 },
    /// Add device: a request the typed code checks arrived nearby (as `find_pairing` returns
    /// them). An invite's arrives as a `JoinEvent::Request`, as from a sync round.
    Pairing { request: PairingRequestDto },
    /// The session ended.
    Ended { why: NearbyEnd },
}

/// Ends a requester's loop when dropped.
struct StopFlag(Arc<AtomicBool>);

impl Drop for StopFlag {
    fn drop(&mut self) {
        self.0.store(true, Ordering::SeqCst);
    }
}

enum Running {
    Advertise(#[expect(dead_code, reason = "held for its Drop")] AdvertiseGuard),
    Look(#[expect(dead_code, reason = "held for its Drop")] StopFlag),
}

/// The join request this device pushed last, kept to send nearby (lock drops it).
pub(crate) struct OutgoingJoin {
    pub vault: EntityId,
    pub name: String,
    pub bytes: Vec<u8>,
    pub key: Arc<InviteKey>,
}

#[derive(Default)]
pub struct Nearby {
    running: Mutex<Option<Running>>,
    pub(crate) join: Mutex<Option<OutgoingJoin>>,
    /// Sessions that reached the network layer (a test checks none does when off).
    #[cfg(test)]
    pub(crate) opened: std::sync::atomic::AtomicU32,
}

impl Nearby {
    /// Stops the running session (its listener is closed when this returns).
    pub fn stop(&self) {
        let r = guard(&self.running).take();
        drop(r);
    }

    /// Lock: the session stops and the kept request goes.
    pub fn clear(&self) {
        self.stop();
        guard(&self.join).take();
    }
}

#[derive(Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct SettingFile {
    enabled: bool,
}

fn setting_path(root: &Path) -> PathBuf {
    root.join("nearby.toml")
}

fn ended(why: Ended) -> NearbyEnd {
    match why {
        Ended::Delivered => NearbyEnd::Delivered,
        Ended::WrongCode => NearbyEnd::WrongCode,
        Ended::Expired => NearbyEnd::Expired,
        Ended::Stopped => NearbyEnd::Stopped,
    }
}

impl AppState {
    /// The setting; a missing or unreadable file is off.
    pub fn nearby_enabled(&self) -> bool {
        std::fs::read_to_string(setting_path(&self.paths.root))
            .ok()
            .and_then(|t| toml::from_str::<SettingFile>(&t).ok())
            .is_some_and(|f| f.enabled)
    }

    /// Turning it off stops a running session at once.
    pub fn set_nearby_enabled(&self, enabled: bool) -> Result<()> {
        let t = toml::to_string(&SettingFile { enabled })
            .map_err(|e| AppError::new("Internal", e.to_string()))?;
        std::fs::write(setting_path(&self.paths.root), t)
            .map_err(|e| AppError::new("Io", format!("couldn't save the setting: {e}")))?;
        if !enabled {
            self.nearby.stop();
        }
        Ok(())
    }

    /// Starts `screen`'s nearby session, replacing any running one. Refused while the setting
    /// is off: nothing is opened.
    pub async fn start_nearby(
        self: &Arc<Self>,
        emitter: Arc<dyn Emitter>,
        screen: NearbyScreen,
    ) -> Result<()> {
        if !self.nearby_enabled() {
            return Err(AppError::new(
                "Disabled",
                "finding nearby devices is off (Settings › Devices)",
            ));
        }
        self.nearby.stop();
        let running = match screen {
            NearbyScreen::Invite {
                vault_id,
                invite_id,
            } => {
                let (vault, invite) = (parse_id(&vault_id)?, parse_id(&invite_id)?);
                let key = self.live_invite_key(vault, invite)?;
                let handle = self.join_handler(emitter.clone(), vault, invite);
                self.advertise(emitter, Password::invite(&key), handle)
                    .await?
            }
            NearbyScreen::AddDevice { code } => {
                let code = PairingCode::parse(&code)?;
                self.with(|_| Ok(()))?;
                // scrypt: on the blocking pool (RS-11).
                let c = code.clone();
                let key = Arc::new(blocking(self, move |_| Ok(c.key()?)).await?);
                let handle = self.pairing_handler(emitter.clone(), code, key.clone());
                self.advertise(emitter, Password::pairing(&key), handle)
                    .await?
            }
            NearbyScreen::Join { vault_id } => {
                let (pw, payload) = self.outgoing_join(parse_id(&vault_id)?)?;
                self.look(emitter, pw, payload)?
            }
            NearbyScreen::PairThisDevice => {
                let (pw, payload) = self.outgoing_pairing()?;
                self.look(emitter, pw, payload)?
            }
        };
        *guard(&self.nearby.running) = Some(running);
        Ok(())
    }

    async fn advertise(
        self: &Arc<Self>,
        emitter: Arc<dyn Emitter>,
        password: Password,
        handle: Handler,
    ) -> Result<Running> {
        #[cfg(test)]
        self.nearby.opened.fetch_add(1, Ordering::SeqCst);
        let session = Session {
            password,
            handle,
            ended: Box::new(move |why| {
                emitter.nearby(&NearbyEvent::Ended { why: ended(why) });
            }),
        };
        // Sockets and the mDNS daemon: blocking setup.
        let g = blocking(self, move |_| Ok(nearby::advertise(session)?)).await?;
        Ok(Running::Advertise(g))
    }

    /// The requester's loop, on its own thread: look, try each device seen (each once if it has
    /// another code), until one takes the request, the screen closes, or `LIFETIME` passes.
    fn look(
        &self,
        emitter: Arc<dyn Emitter>,
        password: Password,
        payload: Vec<u8>,
    ) -> Result<Running> {
        #[cfg(test)]
        self.nearby.opened.fetch_add(1, Ordering::SeqCst);
        let stop = Arc::new(AtomicBool::new(false));
        let st = stop.clone();
        std::thread::Builder::new()
            .name("hopkeel-nearby-look".into())
            .spawn(move || {
                let why = look_loop(&*emitter, &st, &password, &payload);
                emitter.nearby(&NearbyEvent::Ended { why });
            })
            .map_err(|e| AppError::new("Internal", e.to_string()))?;
        Ok(Running::Look(StopFlag(stop)))
    }

    fn live_invite_key(&self, vault: EntityId, invite: EntityId) -> Result<InviteKey> {
        self.with(|_| Ok(()))?;
        let all = super::invites::load(&self.paths.invites)?;
        let inv = all
            .iter()
            .find(|i| i.id == invite && i.vault == vault && i.live(super::invites::now()))
            .ok_or_else(|| AppError::not_found("invite"))?;
        Ok(InviteKey::from_hex(&inv.key)?)
    }

    /// An invite's listener: a request its code checks is held as a fetched one would be.
    pub(crate) fn join_handler(
        self: &Arc<Self>,
        emitter: Arc<dyn Emitter>,
        vault: EntityId,
        invite: EntityId,
    ) -> Handler {
        let me: Weak<AppState> = Arc::downgrade(self);
        Box::new(move |p| {
            let s = me.upgrade()?;
            let (name, bytes) = nearby::read_request(p)?;
            let ev = s.receive_join(vault, invite, &name, bytes)?;
            emitter.join(&ev);
            Some(HELD.to_vec())
        })
    }

    /// Add device's listener: a request the typed code checks joins the found ones.
    pub(crate) fn pairing_handler(
        self: &Arc<Self>,
        emitter: Arc<dyn Emitter>,
        code: PairingCode,
        key: Arc<hopkeel_core::pairing::PairingKey>,
    ) -> Handler {
        let me: Weak<AppState> = Arc::downgrade(self);
        Box::new(move |p| {
            let s = me.upgrade()?;
            let (name, bytes) = nearby::read_request(p)?;
            let request = s.receive_pairing(&code, &key, &name, bytes)?;
            emitter.nearby(&NearbyEvent::Pairing { request });
            Some(HELD.to_vec())
        })
    }

    /// Join: the request pushed for `vault`, as it goes nearby.
    pub(crate) fn outgoing_join(&self, vault: EntityId) -> Result<(Password, Vec<u8>)> {
        let j = guard(&self.nearby.join);
        let j = j
            .as_ref()
            .filter(|j| j.vault == vault)
            .ok_or_else(|| AppError::not_found("join request"))?;
        Ok((
            Password::invite(&j.key),
            nearby::request_payload(&j.name, &j.bytes),
        ))
    }
}

fn look_loop(emitter: &dyn Emitter, stop: &AtomicBool, pw: &Password, payload: &[u8]) -> NearbyEnd {
    let end = Instant::now() + nearby::LIFETIME;
    let mut other_code: HashSet<String> = HashSet::new();
    let mut seen = None;
    while !stop.load(Ordering::SeqCst) {
        if Instant::now() >= end {
            return NearbyEnd::Expired;
        }
        let peers = match nearby::browse(LOOK) {
            Ok(p) => p,
            Err(_) => return NearbyEnd::Failed,
        };
        let n = u32::try_from(peers.len()).unwrap_or(u32::MAX);
        if seen != Some(n) {
            seen = Some(n);
            emitter.nearby(&NearbyEvent::Found { peers: n });
        }
        for p in &peers {
            if stop.load(Ordering::SeqCst) {
                break;
            }
            if other_code.contains(&p.id) {
                continue;
            }
            match nearby::exchange(p, pw, payload) {
                Ok(r) if r == HELD => return NearbyEnd::Delivered,
                Err(hopkeel_core::CoreError::Forbidden(_)) => {
                    other_code.insert(p.id.clone());
                }
                // Busy, refused or gone: tried again next look.
                _ => {}
            }
        }
    }
    NearbyEnd::Stopped
}

/// Settings › Devices › "Find nearby devices while pairing or inviting" (off by default).
#[tauri::command]
#[specta::specta]
pub async fn get_nearby_setting(state: State<'_, Arc<AppState>>) -> Result<bool> {
    Ok(state.nearby_enabled())
}

/// Saves the setting on this device; off stops a running session.
#[tauri::command]
#[specta::specta]
pub async fn put_nearby_setting(state: State<'_, Arc<AppState>>, enabled: bool) -> Result<()> {
    state.set_nearby_enabled(enabled)
}

/// A screen opened (Invite…, Add device once the code is typed, Join while waiting, Pair this
/// device): starts its nearby session. Events: `NEARBY_EVENT` (and `JOIN_EVENT` for an invite).
#[tauri::command]
#[specta::specta]
pub async fn start_nearby(
    app: AppHandle,
    state: State<'_, Arc<AppState>>,
    screen: NearbyScreen,
) -> Result<()> {
    let emitter: Arc<dyn Emitter> = Arc::new(AppEmitter(app));
    state.start_nearby(emitter, screen).await
}

/// The screen closed or succeeded: the session stops.
#[tauri::command]
#[specta::specta]
pub async fn stop_nearby(state: State<'_, Arc<AppState>>) -> Result<()> {
    let s = state.inner().clone();
    blocking(&s, |s| {
        s.nearby.stop();
        Ok(())
    })
    .await
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::commands::vaults::tests::{app, emitter};

    #[tokio::test(flavor = "multi_thread")]
    async fn setting_off_means_no_socket_opened() {
        let (_d, a) = app().await;
        assert!(!a.nearby_enabled(), "off by default");
        let screens = [
            NearbyScreen::Invite {
                vault_id: EntityId::new().to_string(),
                invite_id: EntityId::new().to_string(),
            },
            NearbyScreen::AddDevice {
                code: "K7F4QX".into(),
            },
            NearbyScreen::Join {
                vault_id: EntityId::new().to_string(),
            },
            NearbyScreen::PairThisDevice,
        ];
        for s in screens {
            let e = a.start_nearby(emitter(), s).await.unwrap_err();
            assert_eq!(e.kind, "Disabled");
        }
        assert_eq!(a.nearby.opened.load(Ordering::SeqCst), 0);
        assert!(guard(&a.nearby.running).is_none());
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn setting_is_persisted_and_off_stops_the_session() {
        let (_d, a) = app().await;
        a.set_nearby_enabled(true).unwrap();
        assert!(a.nearby_enabled());
        let at_rest = std::fs::read_to_string(setting_path(&a.paths.root)).unwrap();
        assert!(at_rest.contains("enabled = true"));
        let flag = Arc::new(AtomicBool::new(false));
        *guard(&a.nearby.running) = Some(Running::Look(StopFlag(flag.clone())));
        a.set_nearby_enabled(false).unwrap();
        assert!(!a.nearby_enabled());
        assert!(
            flag.load(Ordering::SeqCst),
            "turning it off stops the session"
        );
        assert!(guard(&a.nearby.running).is_none());
    }
}
