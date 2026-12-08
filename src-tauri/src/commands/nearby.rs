//! The same-network fast path (M3-R21) for the four screens: Invite… and Add device advertise and
//! listen; Join and Pair this device look for them and send their request. The request is the one
//! already pushed to the repo (that path is unchanged and stays the fallback): its ref name and
//! exact bytes. A request received nearby lands where a fetched one does (the held join requests,
//! the found pairing requests), so Approve and its digest are unchanged.
//!
//! Off by default (Settings › Devices › "Find nearby devices while pairing or inviting"). Off,
//! nothing here opens a socket. One nearby session runs at a time; opening a screen's session
//! stops the last, and lock stops it.
use std::collections::{HashSet, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, Weak};
use std::time::{Duration, Instant};

use hopkeel_core::invite::InviteKey;
use hopkeel_core::model::EntityId;
use hopkeel_core::nearby::{
    self, AdvertiseGuard, Answer, Cancel, Ended, Handler, Password, Peer, Session,
};
use hopkeel_core::pairing::{self, PairingCode};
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
/// Stopped sessions remembered, so a start that arrives after its stop is refused.
const STOPPED_KEPT: usize = 32;
/// What a listener answers a request it holds with.
const HELD: &[u8] = b"held";
/// What Add device answers a new device asking for its approval before Approve was pressed.
const WAIT: &[u8] = b"wait";

/// Takes an approval: `None` when kept, else why it was refused.
pub(crate) type Take = Box<dyn FnMut(&[u8]) -> Option<String> + Send>;

/// Pair this device, once its request is held: what it asks with, and what it does with the
/// approval that comes (`None`: taken and verified; `Some(why)`: refused, nothing kept).
pub(crate) struct Poll {
    pub(crate) payload: Vec<u8>,
    pub(crate) take: Take,
}

/// Which screen is open, with what its session needs. No `Debug`: `AddDevice` carries the code.
#[derive(Clone, Deserialize, Type)]
#[serde(tag = "screen")]
pub enum NearbyScreen {
    /// Admin: an invite's dialog (advertises with the invite's `K(code)`).
    Invite { vault_id: String, invite_id: String },
    /// Existing device: Add device, once the code is typed.
    AddDevice { code: String },
    /// Invitee: waiting for approval after Join (sends the join request).
    Join { vault_id: String },
    /// New device: Pair this device, while the code is shown (sends the pairing request). Before
    /// setup there is no setting to turn on: `opted_in` is the pairing form's per-session "Also
    /// look on this network" box, and nothing is saved from it. Unticked, the setting decides.
    PairThisDevice { opted_in: bool },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Type)]
#[serde(rename_all = "snake_case")]
pub enum NearbyEnd {
    /// The request reached the other device (or, listening, one arrived).
    Delivered,
    /// Requester: no device nearby accepted the code, `MAX_WRONG` times. A wrong code and a
    /// listener that stalls after our confirmation can't be told apart, so this is not "your code
    /// is wrong": the request still goes through the git server. Listener: `MAX_WRONG`
    /// connections had another code (there the code truly didn't match).
    WrongCode,
    /// 10 minutes passed.
    Expired,
    /// No network that carries discovery, or it could not start.
    Failed,
}

/// What a nearby session says, tagged with the session the screen started it as (`start_nearby`'s
/// `session`): a screen drops events from any other, so a stop and a quick start never show a
/// stale `Found` or `Ended`.
#[derive(Debug, Clone, Serialize, Type)]
pub struct NearbyEvent {
    pub session: u32,
    pub change: NearbyChange,
}

#[derive(Debug, Clone, Serialize, Type)]
#[serde(tag = "type")]
pub enum NearbyChange {
    /// Requester: how many Hopkeel devices are advertising nearby.
    Found { peers: u32 },
    /// Add device: a request the typed code checks arrived nearby (as `find_pairing` returns
    /// them).
    Pairing { request: PairingRequestDto },
    /// Invite: this join request arrived nearby (its card comes as a `JoinEvent::Request`, as
    /// from a sync round, right after).
    Request { request_id: String },
    /// The session ended. `reason`: why it failed, for the screen to say (`Failed` only).
    Ended {
        why: NearbyEnd,
        reason: Option<String>,
    },
}

/// Emits `change` as `session`'s.
fn tell(emitter: &dyn Emitter, session: u32, change: NearbyChange) {
    emitter.nearby(&NearbyEvent { session, change });
}

/// Ends a requester's loop when dropped, and shuts down its dial in progress (so nothing is
/// delivered after a stop, a lock or the setting turned off).
pub(crate) struct StopFlag(Cancel);

impl Drop for StopFlag {
    fn drop(&mut self) {
        self.0.cancel();
    }
}

pub(crate) enum Running {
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
    running: Mutex<Option<(u32, Running)>>,
    /// The session a screen last asked for; its stop clears it, so a start that finishes after
    /// its own stop is not kept.
    want: Mutex<Option<u32>>,
    /// Sessions their screens stopped, newest last: a start that arrives after its own stop is
    /// refused. A few are enough (a window runs one session at a time).
    stopped: Mutex<VecDeque<u32>>,
    /// Bumped by lock and by turning the setting off: a session started before is not kept.
    era: AtomicU64,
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

    /// The screen that started `session` closed: stops it if it is the one running (or being
    /// started). Another screen's newer session is left alone.
    pub fn stop_session(&self, session: u32) {
        {
            let mut gone = guard(&self.stopped);
            if gone.len() >= STOPPED_KEPT {
                gone.pop_front();
            }
            gone.push_back(session);
        }
        {
            let mut w = guard(&self.want);
            if *w == Some(session) {
                *w = None;
            }
        }
        let mut slot = guard(&self.running);
        let r = if slot.as_ref().is_some_and(|(id, _)| *id == session) {
            slot.take()
        } else {
            None
        };
        drop(slot);
        drop(r);
    }

    /// Keeps `running` as `session` unless a lock or setting-off came since `era`, or the
    /// screen already stopped it; dropped otherwise. Replaces (and so stops) the last session.
    fn keep(&self, session: u32, era: u64, running: Running) -> Result<()> {
        let mut slot = guard(&self.running);
        let wanted =
            *guard(&self.want) == Some(session) && !guard(&self.stopped).contains(&session);
        if self.era.load(Ordering::SeqCst) != era || !wanted {
            drop(slot);
            drop(running);
            return Err(AppError::new(
                "Conflict",
                "nearby was stopped, turned off, or the app locked",
            ));
        }
        let old = slot.replace((session, running));
        drop(slot);
        drop(old);
        Ok(())
    }

    /// Ends the running session and any being started.
    fn end_all(&self) {
        self.era.fetch_add(1, Ordering::SeqCst);
        self.stop();
    }

    /// Lock: the session stops and the kept request goes.
    pub fn clear(&self) {
        self.end_all();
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

/// `None`: stopped by its screen, which needs no telling.
fn ended(why: Ended) -> Option<NearbyEnd> {
    match why {
        Ended::Delivered => Some(NearbyEnd::Delivered),
        Ended::WrongCode => Some(NearbyEnd::WrongCode),
        Ended::Expired => Some(NearbyEnd::Expired),
        Ended::Stopped => None,
    }
}

impl AppState {
    /// The setting; a missing or unreadable file is off. Reads a file (RS-11: off the runtime).
    pub fn nearby_enabled(&self) -> bool {
        std::fs::read_to_string(setting_path(&self.paths.root))
            .ok()
            .and_then(|t| toml::from_str::<SettingFile>(&t).ok())
            .is_some_and(|f| f.enabled)
    }

    /// Turning it off ends a running session at once (and one being started).
    pub fn set_nearby_enabled(&self, enabled: bool) -> Result<()> {
        let t = toml::to_string(&SettingFile { enabled })
            .map_err(|e| AppError::new("Internal", e.to_string()))?;
        std::fs::write(setting_path(&self.paths.root), t)
            .map_err(|e| AppError::new("Io", format!("couldn't save the setting: {e}")))?;
        if !enabled {
            self.nearby.end_all();
        }
        Ok(())
    }

    /// Starts `screen`'s nearby session, replacing any running one. Refused while the setting
    /// is off (unless Pair this device's box was ticked): nothing is opened. A lock or the setting
    /// turned off while it starts ends it.
    pub async fn start_nearby(
        self: &Arc<Self>,
        emitter: Arc<dyn Emitter>,
        screen: NearbyScreen,
        session: u32,
    ) -> Result<()> {
        // A stop for this session already came (the calls crossed): nothing starts.
        if guard(&self.nearby.stopped).contains(&session) {
            return Err(AppError::new(
                "Conflict",
                "this nearby session was already stopped",
            ));
        }
        // Before any await: a stop for this session sent after it clears it.
        *guard(&self.nearby.want) = Some(session);
        let opted_in = matches!(screen, NearbyScreen::PairThisDevice { opted_in: true });
        let era = blocking(self, move |s| {
            // Before the check: a setting-off after it bumps past this.
            let era = s.nearby.era.load(Ordering::SeqCst);
            if !opted_in && !s.nearby_enabled() {
                return Err(AppError::new(
                    "Disabled",
                    "finding nearby devices is off (Settings › Devices)",
                ));
            }
            s.nearby.stop();
            Ok(era)
        })
        .await?;
        let running = match screen {
            NearbyScreen::Invite {
                vault_id,
                invite_id,
            } => {
                let (vault, invite) = (parse_id(&vault_id)?, parse_id(&invite_id)?);
                let key = blocking(self, move |s| s.live_invite_key(vault, invite)).await?;
                let handle = self.join_handler(emitter.clone(), session, vault, invite);
                self.advertise(emitter, session, Password::invite(&key)?, handle)
                    .await?
            }
            NearbyScreen::AddDevice { code } => {
                let code = PairingCode::parse(&code)?;
                self.with(|_| Ok(()))?;
                // scrypt: on the blocking pool (RS-11).
                let key = blocking(self, move |_| Ok(code.key()?)).await?;
                let handle = self.pairing_handler(emitter.clone(), session);
                self.advertise(emitter, session, Password::pairing(&key)?, handle)
                    .await?
            }
            NearbyScreen::Join { vault_id } => {
                let (pw, payload) = self.outgoing_join(parse_id(&vault_id)?)?;
                self.look(emitter, session, pw, payload, None)?
            }
            NearbyScreen::PairThisDevice { .. } => {
                let (pw, payload, ask) = self.outgoing_pairing()?;
                let poll = self.pairing_poll(ask);
                self.look(emitter, session, pw, payload, Some(poll))?
            }
        };
        // Dropping a session joins its thread: on the blocking pool (RS-11).
        blocking(self, move |s| s.nearby.keep(session, era, running)).await
    }

    async fn advertise(
        self: &Arc<Self>,
        emitter: Arc<dyn Emitter>,
        session: u32,
        password: Password,
        handle: Handler,
    ) -> Result<Running> {
        #[cfg(test)]
        self.nearby.opened.fetch_add(1, Ordering::SeqCst);
        let session = Session {
            password,
            handle,
            ended: Box::new(move |why| {
                if let Some(why) = ended(why) {
                    tell(
                        &*emitter,
                        session,
                        NearbyChange::Ended { why, reason: None },
                    );
                }
            }),
        };
        // Sockets and the mDNS daemon: blocking setup.
        let g = blocking(self, move |_| Ok(nearby::advertise(session)?)).await?;
        Ok(Running::Advertise(g))
    }

    /// The requester's loop, on its own thread: look, try each device seen (each once if it has
    /// another code), until one takes the request, `MAX_WRONG` had another code, the screen
    /// closes, or `LIFETIME` passes.
    fn look(
        &self,
        emitter: Arc<dyn Emitter>,
        session: u32,
        password: Password,
        payload: Vec<u8>,
        poll: Option<Poll>,
    ) -> Result<Running> {
        self.look_with(emitter, session, password, payload, poll, nearby::browse)
    }

    /// `look`, with how it browses given (tests pass a fixed peer list).
    pub(crate) fn look_with(
        &self,
        emitter: Arc<dyn Emitter>,
        session: u32,
        password: Password,
        payload: Vec<u8>,
        mut poll: Option<Poll>,
        mut browse: impl FnMut(Duration) -> hopkeel_core::Result<Vec<Peer>> + Send + 'static,
    ) -> Result<Running> {
        #[cfg(test)]
        self.nearby.opened.fetch_add(1, Ordering::SeqCst);
        let cancel = Cancel::default();
        let c = cancel.clone();
        std::thread::Builder::new()
            .name("hopkeel-nearby-look".into())
            .spawn(move || {
                let why = look_loop(
                    &*emitter,
                    session,
                    &c,
                    &password,
                    &payload,
                    poll.as_mut(),
                    &mut browse,
                );
                // Stopped by its screen: says nothing (the next session's events are its own).
                if let Some((why, reason)) = why.filter(|_| !c.cancelled()) {
                    tell(&*emitter, session, NearbyChange::Ended { why, reason });
                }
            })
            .map_err(|e| AppError::new("Internal", e.to_string()))?;
        Ok(Running::Look(StopFlag(cancel)))
    }

    /// Reads `invites.toml`: blocking.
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
        session: u32,
        vault: EntityId,
        invite: EntityId,
    ) -> Handler {
        let me: Weak<AppState> = Arc::downgrade(self);
        let held = move |p: &[u8]| -> Option<Vec<u8>> {
            let s = me.upgrade()?;
            let (name, bytes) = nearby::read_request(p)?;
            if let Some(e) = s.receive_join(vault, invite, &name, bytes)? {
                // First, so the card that follows knows it came nearby.
                if let super::invites::JoinEvent::Request { request, .. } = &e {
                    let request_id = request.request_id.clone();
                    tell(&*emitter, session, NearbyChange::Request { request_id });
                }
                emitter.join(&e);
            }
            Some(HELD.to_vec())
        };
        Box::new(move |p| held(p).map_or(Answer::Refuse, Answer::Done))
    }

    /// Pair this device: once its request is held, it asks with `ask`; the approval that comes is
    /// checked and kept as one in a pairing file is (`receive_approval`).
    pub(crate) fn pairing_poll(self: &Arc<Self>, ask: Vec<u8>) -> Poll {
        let me: Weak<AppState> = Arc::downgrade(self);
        Poll {
            payload: ask,
            take: Box::new(move |b| match me.upgrade() {
                Some(s) => took(s.receive_approval(b)),
                None => Some("Hopkeel is closing".into()),
            }),
        }
    }

    /// Add device's listener (SS-R5). A request its long code checks joins the found ones and
    /// is answered "held", and the listener keeps going: the new device then asks for its
    /// approval, and is answered "wait" until Approve made it (`make_ready`), then the approval
    /// with the personal vault's first copy, which ends the session as delivered.
    pub(crate) fn pairing_handler(
        self: &Arc<Self>,
        emitter: Arc<dyn Emitter>,
        session: u32,
    ) -> Handler {
        let me: Weak<AppState> = Arc::downgrade(self);
        Box::new(move |p| {
            let Some(s) = me.upgrade() else {
                return Answer::Refuse;
            };
            match pairing::read_nearby(p) {
                Some(pairing::Nearby::Request { long, name, bytes }) => {
                    match s.receive_pairing(&long, &name, bytes) {
                        None => Answer::Refuse,
                        Some(found) => {
                            if let Some(request) = found {
                                tell(&*emitter, session, NearbyChange::Pairing { request });
                            }
                            Answer::More(HELD.to_vec())
                        }
                    }
                }
                Some(pairing::Nearby::Poll { digest }) => {
                    let now = s.pairings.now();
                    let ready = guard(&s.pairings.ready);
                    match ready.get(&digest).filter(|r| r.expires > now) {
                        Some(r) => Answer::Done(r.file.clone()),
                        None => Answer::More(WAIT.to_vec()),
                    }
                }
                None => Answer::Refuse,
            }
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
            Password::invite(&j.key)?,
            nearby::request_payload(&j.name, &j.bytes),
        ))
    }
}

/// How the look ended, with why it failed (for `Failed`).
type LookEnd = (NearbyEnd, Option<String>);

/// What a refused approval says on the new device's screen.
fn took(r: Result<super::pairing_file::PairingFileDto>) -> Option<String> {
    use super::pairing_file::{PairingFileDto, PairingFileRefusal};
    match r {
        Ok(PairingFileDto::Opened { .. }) => None,
        Ok(PairingFileDto::Refused {
            why: PairingFileRefusal::Expired,
            ..
        }) => Some("The approval that came over your network has expired".into()),
        Ok(PairingFileDto::Refused { .. }) => Some(
            "The approval that came over your network didn't check. Nothing was trusted on this computer"
                .into(),
        ),
        Err(e) => Some(e.message),
    }
}

/// `None`: stopped by its screen. Every emit and every dial checks `stop` first. With `poll`,
/// a request held is not the end: it asks with `poll.payload` from then on, a "wait" is tried
/// again on the next look, and the approval that comes goes to `poll.take`.
fn look_loop(
    emitter: &dyn Emitter,
    session: u32,
    stop: &Cancel,
    pw: &Password,
    payload: &[u8],
    mut poll: Option<&mut Poll>,
    browse: &mut dyn FnMut(Duration) -> hopkeel_core::Result<Vec<Peer>>,
) -> Option<LookEnd> {
    let end = Instant::now() + nearby::LIFETIME;
    let mut other_code: HashSet<String> = HashSet::new();
    let mut seen = None;
    let mut payload = payload.to_vec();
    let mut asking = false;
    while !stop.cancelled() {
        if Instant::now() >= end {
            return Some((NearbyEnd::Expired, None));
        }
        let peers = browse(LOOK);
        if stop.cancelled() {
            return None;
        }
        let peers = match peers {
            Ok(p) => p,
            // An unreadable netmask is said as such (not "0 devices"); any other failure is the
            // screen's own "couldn't reach devices" line.
            Err(hopkeel_core::CoreError::Unavailable(why))
                if why == nearby::NO_NETWORK_SETTINGS =>
            {
                return Some((NearbyEnd::Failed, Some(why)))
            }
            Err(_) => return Some((NearbyEnd::Failed, None)),
        };
        let n = u32::try_from(peers.len()).unwrap_or(u32::MAX);
        if seen != Some(n) {
            seen = Some(n);
            tell(emitter, session, NearbyChange::Found { peers: n });
        }
        for p in &peers {
            if stop.cancelled() {
                return None;
            }
            if other_code.contains(&p.id) {
                continue;
            }
            match nearby::exchange_with(p, pw, &payload, stop) {
                Ok(r) if r == HELD => match poll.as_deref_mut() {
                    None => return Some((NearbyEnd::Delivered, None)),
                    Some(q) => {
                        payload.clone_from(&q.payload);
                        asking = true;
                    }
                },
                Ok(r) if r == WAIT => {}
                Ok(r) if asking => {
                    if let Some(q) = poll.as_deref_mut() {
                        return Some(match (q.take)(&r) {
                            None => (NearbyEnd::Delivered, None),
                            Some(why) => (NearbyEnd::Failed, Some(why)),
                        });
                    }
                }
                // Each try is a guess at someone's code (a listener that stalls after our
                // confirmation counts too): a few, however many names they use.
                Err(hopkeel_core::CoreError::Forbidden(_)) => {
                    other_code.insert(p.id.clone());
                    if other_code.len() >= usize::try_from(nearby::MAX_WRONG).unwrap_or(3) {
                        return Some((NearbyEnd::WrongCode, None));
                    }
                }
                // Busy, refused or gone: tried again next look.
                _ => {}
            }
        }
    }
    None
}

/// Settings › Devices › "Find nearby devices while pairing or inviting" (off by default).
#[tauri::command]
#[specta::specta]
pub async fn get_nearby_setting(state: State<'_, Arc<AppState>>) -> Result<bool> {
    blocking(state.inner(), |s| Ok(s.nearby_enabled())).await
}

/// Saves the setting on this device; off stops a running session.
#[tauri::command]
#[specta::specta]
pub async fn put_nearby_setting(state: State<'_, Arc<AppState>>, enabled: bool) -> Result<()> {
    blocking(state.inner(), move |s| s.set_nearby_enabled(enabled)).await
}

/// A screen opened (Invite…, Add device once the code is typed, Join while waiting, Pair this
/// device): starts its nearby session as `session` (the screen's own number; its events carry
/// it). Events: `NEARBY_EVENT` (and `JOIN_EVENT` for an invite).
#[tauri::command]
#[specta::specta]
pub async fn start_nearby(
    app: AppHandle,
    state: State<'_, Arc<AppState>>,
    screen: NearbyScreen,
    session: u32,
) -> Result<()> {
    let emitter: Arc<dyn Emitter> = Arc::new(AppEmitter(app));
    state.start_nearby(emitter, screen, session).await
}

/// The screen that started `session` closed, succeeded or pressed Stop: that session stops (a
/// newer one, from another screen, is left alone).
#[tauri::command]
#[specta::specta]
pub async fn stop_nearby(state: State<'_, Arc<AppState>>, session: u32) -> Result<()> {
    blocking(state.inner(), move |s| {
        s.nearby.stop_session(session);
        Ok(())
    })
    .await
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::commands::vaults::tests::{app, emitter};
    use std::io::Read;
    use std::net::TcpListener;

    fn pw() -> Password {
        let code = hopkeel_core::pairing::PairingCode::parse("K7F4QX").unwrap();
        Password::pairing(&code.key().unwrap()).unwrap()
    }

    /// A stop during a dial in progress cuts its connection before any payload is sent, and the
    /// loop says nothing more.
    #[tokio::test(flavor = "multi_thread")]
    async fn stop_during_dial_delivers_nothing_and_emits_nothing() {
        let (_d, a) = app().await;
        // A listener that accepts, takes what comes, and never answers.
        let l = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = l.local_addr().unwrap();
        let (tx, rx) = std::sync::mpsc::channel();
        let srv = std::thread::spawn(move || {
            let (mut s, _) = l.accept().unwrap();
            tx.send(()).unwrap();
            let mut got = vec![];
            let _ = s.read_to_end(&mut got);
            got
        });
        let rec = Arc::new(crate::state::test_support::RecordingEmitter::default());
        let peers = vec![Peer::new("x".into(), addr)];
        let run = a
            .look_with(rec.clone(), 1, pw(), b"payload".to_vec(), None, move |_| {
                Ok(peers.clone())
            })
            .unwrap();
        rx.recv_timeout(Duration::from_secs(5)).unwrap();
        let before = guard(&rec.nearby).len();
        let t = Instant::now();
        drop(run);
        // The connection is shut down at once: at most the SPAKE2 message ever crossed it.
        let got = srv.join().unwrap();
        assert!(
            got.len() <= 4 + 33,
            "nothing past the key exchange: {}",
            got.len()
        );
        assert!(
            t.elapsed() < Duration::from_secs(1),
            "cut at once: {:?}",
            t.elapsed()
        );
        std::thread::sleep(Duration::from_millis(300));
        assert_eq!(guard(&rec.nearby).len(), before, "no event after the stop");
    }

    /// Join closes while its look is in progress, Pair this device opens: the closed one's end
    /// (here, a browse that fails after the stop) is never told.
    #[tokio::test(flavor = "multi_thread")]
    async fn closed_screen_sends_no_stale_ended() {
        let (_d, a) = app().await;
        let rec = Arc::new(crate::state::test_support::RecordingEmitter::default());
        let join = a
            .look_with(rec.clone(), 1, pw(), vec![], None, |_| {
                std::thread::sleep(Duration::from_millis(300));
                Err(hopkeel_core::CoreError::Unavailable("gone".into()))
            })
            .unwrap();
        drop(join);
        let _pair = a
            .look_with(rec.clone(), 1, pw(), vec![], None, |_| {
                std::thread::sleep(Duration::from_millis(50));
                Ok(vec![])
            })
            .unwrap();
        std::thread::sleep(Duration::from_millis(600));
        let ended = guard(&rec.nearby)
            .iter()
            .filter(|e| matches!(e.change, NearbyChange::Ended { .. }))
            .count();
        assert_eq!(ended, 0, "{:?}", guard(&rec.nearby));
    }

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
            NearbyScreen::PairThisDevice { opted_in: false },
        ];
        for s in screens {
            let e = a.start_nearby(emitter(), s, 1).await.unwrap_err();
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
        let flag = Cancel::default();
        *guard(&a.nearby.running) = Some((1, Running::Look(StopFlag(flag.clone()))));
        a.set_nearby_enabled(false).unwrap();
        assert!(!a.nearby_enabled());
        assert!(flag.cancelled(), "turning it off stops the session");
        assert!(guard(&a.nearby.running).is_none());
    }

    /// Every event names the session it belongs to (N2).
    #[tokio::test(flavor = "multi_thread")]
    async fn events_carry_their_session() {
        let (_d, a) = app().await;
        let rec = Arc::new(crate::state::test_support::RecordingEmitter::default());
        let _run = a
            .look_with(rec.clone(), 7, pw(), vec![], None, |_| {
                std::thread::sleep(Duration::from_millis(20));
                Ok(vec![])
            })
            .unwrap();
        std::thread::sleep(Duration::from_millis(300));
        let got = guard(&rec.nearby).clone();
        assert!(
            matches!(
                got.first(),
                Some(NearbyEvent {
                    session: 7,
                    change: NearbyChange::Found { peers: 0 }
                })
            ),
            "{got:?}"
        );
        assert!(got.iter().all(|e| e.session == 7));
    }

    /// Screen A's late stop leaves screen B's newer session running (N2).
    #[tokio::test(flavor = "multi_thread")]
    async fn an_old_sessions_stop_leaves_the_new_one() {
        let (_d, a) = app().await;
        let flag = Cancel::default();
        *guard(&a.nearby.want) = Some(2);
        *guard(&a.nearby.running) = Some((2, Running::Look(StopFlag(flag.clone()))));
        a.nearby.stop_session(1);
        assert!(!flag.cancelled());
        assert!(guard(&a.nearby.running).is_some());
        a.nearby.stop_session(2);
        assert!(flag.cancelled());
        assert!(guard(&a.nearby.running).is_none());
    }

    /// A stop that reaches the app before its own start finished: the start is not kept (N2).
    #[tokio::test(flavor = "multi_thread")]
    async fn a_start_stopped_before_it_finished_is_not_kept() {
        let (_d, a) = app().await;
        let era = a.nearby.era.load(Ordering::SeqCst);
        *guard(&a.nearby.want) = Some(3);
        a.nearby.stop_session(3);
        let flag = Cancel::default();
        let e = a
            .nearby
            .keep(3, era, Running::Look(StopFlag(flag.clone())))
            .unwrap_err();
        assert_eq!(e.kind, "Conflict");
        assert!(flag.cancelled());
        assert!(guard(&a.nearby.running).is_none());
        // Wanted and in its era: kept.
        *guard(&a.nearby.want) = Some(4);
        a.nearby
            .keep(4, era, Running::Look(StopFlag(Cancel::default())))
            .unwrap();
        assert!(guard(&a.nearby.running)
            .as_ref()
            .is_some_and(|(id, _)| *id == 4));
    }

    /// A browse that can't read the network's settings ends Failed with that reason, never as
    /// "0 devices found" (N3).
    #[tokio::test(flavor = "multi_thread")]
    async fn unreadable_network_settings_end_failed_with_a_reason() {
        let (_d, a) = app().await;
        let rec = Arc::new(crate::state::test_support::RecordingEmitter::default());
        let _run = a
            .look_with(rec.clone(), 5, pw(), vec![], None, |_| {
                Err(hopkeel_core::CoreError::Unavailable(
                    hopkeel_core::nearby::NO_NETWORK_SETTINGS.into(),
                ))
            })
            .unwrap();
        std::thread::sleep(Duration::from_millis(300));
        let got = guard(&rec.nearby).clone();
        assert_eq!(got.len(), 1, "{got:?}");
        match &got[0].change {
            NearbyChange::Ended { why, reason } => {
                assert_eq!(*why, NearbyEnd::Failed);
                assert_eq!(
                    reason.as_deref(),
                    Some("Couldn't read this network's settings")
                );
            }
            e => panic!("{e:?}"),
        }
    }

    /// Any other discovery failure ends Failed with no reason: the screen says its own line.
    #[tokio::test(flavor = "multi_thread")]
    async fn other_discovery_failures_end_failed_without_a_reason() {
        let (_d, a) = app().await;
        let rec = Arc::new(crate::state::test_support::RecordingEmitter::default());
        let _run = a
            .look_with(rec.clone(), 6, pw(), vec![], None, |_| {
                Err(hopkeel_core::CoreError::Unavailable(
                    "nearby discovery: this computer has no network that carries mDNS".into(),
                ))
            })
            .unwrap();
        std::thread::sleep(Duration::from_millis(300));
        let got = guard(&rec.nearby).clone();
        assert!(
            matches!(
                got.as_slice(),
                [NearbyEvent {
                    change: NearbyChange::Ended {
                        why: NearbyEnd::Failed,
                        reason: None
                    },
                    ..
                }]
            ),
            "{got:?}"
        );
    }

    /// Pair this device's box ticked: it starts with the setting off (here it then needs the
    /// pairing's request, so NotFound), and nothing is saved.
    #[tokio::test(flavor = "multi_thread")]
    async fn pair_this_device_opt_in_starts_with_the_setting_off_and_saves_nothing() {
        let (_d, a) = app().await;
        assert!(!a.nearby_enabled());
        let e = a
            .start_nearby(
                emitter(),
                NearbyScreen::PairThisDevice { opted_in: true },
                1,
            )
            .await
            .unwrap_err();
        assert_eq!(e.kind, "NotFound", "past the setting: {}", e.message);
        assert!(!setting_path(&a.paths.root).exists(), "nothing saved");
        assert!(!a.nearby_enabled());
    }

    /// A screen's stop that reaches the app before its own start: the start is refused, so no
    /// session runs that nobody will stop.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_stop_before_its_start_refuses_that_start() {
        let (_d, a) = app().await;
        a.nearby.stop_session(9);
        let e = a
            .start_nearby(
                emitter(),
                NearbyScreen::PairThisDevice { opted_in: true },
                9,
            )
            .await
            .unwrap_err();
        assert_eq!(e.kind, "Conflict", "{}", e.message);
        assert!(guard(&a.nearby.running).is_none());
        // Another session is not refused (it reaches the pairing check).
        let e = a
            .start_nearby(
                emitter(),
                NearbyScreen::PairThisDevice { opted_in: true },
                10,
            )
            .await
            .unwrap_err();
        assert_eq!(e.kind, "NotFound");
    }
}
