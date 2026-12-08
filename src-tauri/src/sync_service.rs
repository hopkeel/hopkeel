//! Background sync (M3 Task 11, P108): one round at a time per team vault, started by the
//! interval, window focus (skipped within 60 s of the last round), Sync now, or a local change
//! (debounced 5 s). A background round never prompts: a host key, key passphrase or locked agent
//! it would need becomes a "Sign in to sync <vault>" action item. Each round emits `SYNC_EVENT`,
//! which the UI turns into notices; an unreachable remote is Offline, never an error notice.
use std::collections::HashMap;
use std::sync::{Arc, Mutex, TryLockError};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use hopkeel_core::model::EntityId;
use serde::{Deserialize, Serialize};
use specta::Type;

use crate::commands::vaults::SyncStateDto;
use crate::error::{AppError, Result};
use crate::state::{blocking, guard, AppState, Emitter};

/// One per finished round (`SyncEvent`).
pub const SYNC_EVENT: &str = "sync-round";
/// Window focus starts no round within this long of the last one (M3-R13).
pub const FOCUS_SKIP: Duration = Duration::from_secs(60);
/// A local change syncs once no other change followed it for this long.
pub const DEBOUNCE: Duration = Duration::from_secs(5);
/// The interval choices, in minutes (M3-R13).
pub const INTERVALS: [u32; 4] = [1, 5, 15, 60];
const TICK: Duration = Duration::from_secs(1);

/// Global, device-local sync settings. The UI keeps them (with its other settings) and hands them
/// over at startup and on change; until then the defaults apply.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct SyncSettings {
    /// Minutes between background rounds: one of `INTERVALS`.
    pub interval_min: u32,
    /// Sync when the window gains focus (not within 60 s of the last round).
    pub on_focus: bool,
}

impl Default for SyncSettings {
    fn default() -> Self {
        Self {
            interval_min: 5,
            on_focus: true,
        }
    }
}

/// What a notice asks of the user.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Type)]
pub enum SyncAction {
    /// The round needed a host-key answer, a key passphrase or a signed-in agent: Sync now asks.
    SignIn,
    /// Unverified incoming changes (M3-R16 "Review").
    Review,
    /// Conflicts to resolve (M3-R16 "Resolve…").
    Resolve,
    /// A team vault refused a change from outside it: the Sync center says what (Show details).
    Refused,
}

/// What a failed round leaves for the user, kept per vault until a round reaches the engine
/// (`VaultSummaryDto::attention`) and sent with its event.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Type)]
#[serde(tag = "type")]
pub enum SyncAttention {
    /// "Sign in to sync": the round needed a host-key answer, a passphrase, a signed-in agent or
    /// the credential helper, which only Sync now may use.
    SignIn,
    /// The round failed for another reason than being offline (a changed host key, a bad URL…).
    Error { kind: String, message: String },
}

#[derive(Debug, Clone, Serialize, Type)]
pub struct SyncEvent {
    pub vault_id: String,
    /// After the round; a failed round (sign-in, error) repeats the state before it.
    pub state: SyncStateDto,
    /// The notice text; empty when the round needs none (up to date, offline).
    pub detail: String,
    pub action: Option<SyncAction>,
    /// As `list_vaults` now shows it for this vault.
    pub attention: Option<SyncAttention>,
    /// Changes the round applied: a change-group notice when above 0.
    pub applied: u32,
    /// Those changes in words: one notice per group (§6.5).
    pub groups: Vec<crate::commands::activity::SyncGroupDto>,
    /// Unix seconds (u32: TypeScript `number`, good to 2106).
    pub at: u32,
    /// Moves when what waits for review may have changed (the last fetch, the trusted head or this
    /// device's acceptances): the host list reloads its badges only then.
    pub review: String,
}

/// What started a round, and what it may do.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Op {
    /// Interval, focus or local change: never prompts.
    Background,
    /// The user's Sync now: may prompt.
    SyncNow,
    /// The admin's "Push my version" (M3-R11), then a round; may prompt.
    PushMine,
    /// The admin's "Remove refused changes…" (review I5): a round that takes every refused change
    /// off the remote, leased on the tip `AppState::remove_refused` holds; may prompt.
    RemoveRefused,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Trigger {
    /// The scheduler's second: the interval or a debounced local change.
    Tick,
    Focus,
}

#[derive(Debug, Default, Clone, Copy)]
struct Slot {
    running: bool,
    /// When the last round ended; None: not since unlock.
    last: Option<Instant>,
    /// The latest local change not yet synced.
    change: Option<Instant>,
}

/// Whether `slot` is due a round now.
fn due(slot: &Slot, set: SyncSettings, now: Instant, t: Trigger) -> bool {
    let since = |i: Instant| now.saturating_duration_since(i);
    if slot.running {
        return false;
    }
    match t {
        Trigger::Focus => set.on_focus && slot.last.is_none_or(|l| since(l) >= FOCUS_SKIP),
        Trigger::Tick => {
            let every = Duration::from_secs(u64::from(set.interval_min) * 60);
            slot.last.is_none_or(|l| since(l) >= every)
                || slot.change.is_some_and(|c| since(c) >= DEBOUNCE)
        }
    }
}

type Slots = Arc<Mutex<HashMap<EntityId, Slot>>>;

#[derive(Default)]
pub struct SyncService {
    settings: Mutex<SyncSettings>,
    slots: Slots,
    /// No round may begin while set ([`SyncService::hold`]). Read and written only with `slots` locked, so a round
    /// can't slip in between the idle check and the hold.
    held: Arc<std::sync::atomic::AtomicBool>,
}

/// Rounds held off (Back up now copying the data folder): they may begin again when this drops.
#[must_use]
pub struct Hold {
    held: Arc<std::sync::atomic::AtomicBool>,
}

impl Drop for Hold {
    fn drop(&mut self) {
        self.held.store(false, std::sync::atomic::Ordering::SeqCst);
    }
}

/// A round in progress: the vault's slot is free again when this drops.
#[must_use]
pub struct Running {
    slots: Slots,
    id: EntityId,
}

impl Drop for Running {
    fn drop(&mut self) {
        let mut slots = guard(&self.slots);
        let s = slots.entry(self.id).or_default();
        s.running = false;
        s.last = Some(Instant::now());
    }
}

impl SyncService {
    pub fn settings(&self) -> SyncSettings {
        *guard(&self.settings)
    }

    pub fn set_settings(&self, s: SyncSettings) -> Result<()> {
        if !INTERVALS.contains(&s.interval_min) {
            return Err(AppError::invalid("sync every 1, 5, 15 or 60 minutes"));
        }
        *guard(&self.settings) = s;
        Ok(())
    }

    /// Starts vault `id`'s round; None while one runs. Changes before now are covered by it.
    pub fn begin(&self, id: EntityId) -> Option<Running> {
        let mut slots = guard(&self.slots);
        if self.held.load(std::sync::atomic::Ordering::SeqCst) {
            return None;
        }
        let s = slots.entry(id).or_default();
        if s.running {
            return None;
        }
        s.running = true;
        s.change = None;
        Some(Running {
            slots: self.slots.clone(),
            id,
        })
    }

    /// A round (or a review action) holds vault `id` now: a team vault is out of `Vaults` meanwhile.
    pub fn running(&self, id: EntityId) -> bool {
        guard(&self.slots).get(&id).is_some_and(|s| s.running)
    }

    /// No round is running for any vault.
    pub fn idle(&self) -> bool {
        !guard(&self.slots).values().any(|s| s.running)
    }

    /// When no round is running: holds off new ones until the `Hold` drops. `None` while one runs (or another hold
    /// is in place).
    pub fn hold(&self) -> Option<Hold> {
        let slots = guard(&self.slots);
        if slots.values().any(|s| s.running)
            || self.held.swap(true, std::sync::atomic::Ordering::SeqCst)
        {
            return None;
        }
        Some(Hold {
            held: self.held.clone(),
        })
    }

    /// Makes `id` due at the next tick (sync resumed).
    pub fn forget(&self, id: EntityId) {
        if let Some(s) = guard(&self.slots).get_mut(&id) {
            s.last = None;
        }
    }

    /// Notes the changed vaults, then returns those of `ids` due a round.
    fn due(
        &self,
        ids: &[EntityId],
        changed: &[EntityId],
        now: Instant,
        t: Trigger,
    ) -> Vec<EntityId> {
        let set = self.settings();
        let mut slots = guard(&self.slots);
        for id in changed {
            slots.entry(*id).or_default().change = Some(now);
        }
        ids.iter()
            .copied()
            .filter(|id| due(&slots.get(id).copied().unwrap_or_default(), set, now, t))
            .collect()
    }

    /// Locked: what was synced when is forgotten (rounds still running keep their slot), so the
    /// next unlock syncs every vault at once.
    fn reset(&self) {
        guard(&self.slots).retain(|_, s| s.running);
    }
}

/// Dial errors that mean "not reachable now". The engine turns its own (fetch and push) into
/// `Offline` itself; `NotFound` and `Store` stay out here, as before the dial they mean a missing
/// identity or a broken clone, not an unreachable remote.
pub fn offline(e: &AppError) -> bool {
    matches!(e.kind.as_str(), "Io" | "Timeout" | "Ssh" | "Proxy")
}

/// Errors only the user can clear by signing in: an unknown host key, a declined passphrase or
/// code prompt, a locked agent, rejected credentials, or no `git` for the credential helper.
fn needs_sign_in(e: &AppError) -> bool {
    matches!(
        e.kind.as_str(),
        "HostKeyRejected" | "Cancelled" | "AuthFailed" | "Unavailable"
    )
}

/// What `res` leaves for the user; None: nothing changes (the round never ran).
fn attention(res: &Result<crate::commands::vaults::Round>) -> Option<Option<SyncAttention>> {
    match res {
        Ok(_) => Some(None),
        Err(e) if matches!(e.kind.as_str(), "Locked" | "Busy" | "Removed") => None,
        Err(e) if needs_sign_in(e) => Some(Some(SyncAttention::SignIn)),
        Err(e) => Some(Some(SyncAttention::Error {
            kind: e.kind.clone(),
            message: e.message.clone(),
        })),
    }
}

fn plural(n: usize, one: &str) -> String {
    format!("{n} {one}{}", if n == 1 { "" } else { "s" })
}

pub(crate) fn now_secs() -> u32 {
    let s = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs());
    u32::try_from(s).unwrap_or(u32::MAX)
}

/// The event for a round of vault `name` that ended in `res`; `before` is its state before.
/// None: nothing to tell (the app locked, the vault was removed, or another round ran).
fn event(
    id: EntityId,
    name: &str,
    before: SyncStateDto,
    res: &Result<crate::commands::vaults::Round>,
    review: String,
) -> Option<SyncEvent> {
    let mut e = SyncEvent {
        review,
        vault_id: id.to_string(),
        state: before,
        detail: String::new(),
        action: None,
        attention: attention(res)?,
        applied: 0,
        groups: vec![],
        at: now_secs(),
    };
    match res {
        Ok(r) => {
            e.applied = r.applied;
            e.groups = r.groups.clone();
            e.state = r.state.clone();
            e.detail = match &r.state {
                SyncStateDto::WaitingForReview { unverified } => {
                    e.action = Some(SyncAction::Review);
                    format!(
                        "{} in {name}",
                        plural(*unverified as usize, "unverified change")
                    )
                }
                SyncStateDto::Conflicts { paths } => {
                    e.action = Some(SyncAction::Resolve);
                    format!("{} in {name}", plural(paths.len(), "conflict"))
                }
                SyncStateDto::HistoryRewritten if r.unrelated => {
                    format!("{name}: {}", crate::commands::vaults::UNRELATED)
                }
                SyncStateDto::HistoryRewritten => {
                    format!("{name}: the repository's history was rewritten")
                }
                SyncStateDto::LocalChangesRefused { reason, .. } => format!("{name}: {reason}"),
                SyncStateDto::PushFailed { reason, .. } => {
                    format!("Couldn't send to {name}: {reason}")
                }
                _ => String::new(),
            };
            // A team vault's refusal is said as a notice too (board M3SimpleTeam), once.
            if e.detail.is_empty() && r.refused_new > 0 {
                e.action = Some(SyncAction::Refused);
                e.detail = if r.refused_new == 1 {
                    format!("A change from someone outside {name} was refused")
                } else {
                    format!("{} changes from outside {name} were refused", r.refused_new)
                };
            }
        }
        Err(err) if needs_sign_in(err) => {
            e.action = Some(SyncAction::SignIn);
            e.detail = format!("Sign in to sync {name}");
        }
        Err(err) => {
            e.detail = format!("Couldn't sync {name}: {}", err.message);
        }
    }
    Some(e)
}

/// One round for vault `id` (one at a time per vault: `Busy` while another runs), then its event.
pub async fn round(
    s: &Arc<AppState>,
    emitter: Arc<dyn Emitter>,
    id: EntityId,
    op: Op,
) -> Result<SyncStateDto> {
    let _run = s
        .sync
        .begin(id)
        .ok_or_else(|| AppError::new("Busy", "this vault is already syncing"))?;
    let (name, before) = blocking(s, move |s| {
        s.with(|u| {
            let o = u
                .vaults
                .get(id)
                .ok_or_else(|| AppError::invalid("unknown vault"))?;
            let before = o
                .last
                .as_ref()
                .map_or(SyncStateDto::NotSynced, |l| (&l.state).into());
            Ok((o.vault.name().to_owned(), before))
        })
    })
    .await?;
    let res = s.sync_vault(emitter.clone(), id, op).await;
    // A round the person started may have run git's credential helper: ask its account once
    // (R02), a refused send too, since the helper's sign-in was accepted for it to be refused.
    if op != Op::Background {
        s.learn_helper_account(id).await;
    }
    for j in s.joins.take_fresh() {
        emitter.join(&j);
    }
    if let Some(att) = attention(&res) {
        // Kept for `list_vaults`; a vault removed meanwhile has nowhere to keep it.
        let _ = blocking(s, move |s| {
            s.with(|u| {
                if let Some(o) = u.vaults.get_mut(id) {
                    o.attention = att;
                }
                Ok(())
            })
        })
        .await;
    }
    // A paused vault did nothing in the background: nothing to tell.
    let quiet = op == Op::Background && matches!(&res, Ok(r) if r.state == SyncStateDto::Paused);
    let review = blocking(s, move |s| Ok(s.review_token(id)))
        .await
        .unwrap_or_default();
    if let Some(e) = event(id, &name, before, &res, review).filter(|_| !quiet) {
        emitter.sync(&e);
    }
    if let Ok(r) = &res {
        if let Some(e) = s.reencrypts.after_round(
            id,
            &r.state,
            &crate::commands::members::RoundReseal {
                resealed: &r.resealed,
                refused: r.reseal_refused,
                recovered: r.recovered,
                kept_aside: r.kept_aside,
            },
            now_secs(),
        ) {
            emitter.reencrypt(&e);
        }
    }
    // A move whose copy just went out removes its originals now (owner R3); never fails the round.
    if res.is_ok() {
        let _ = blocking(s, move |s| {
            s.settle_moves();
            Ok(())
        })
        .await;
    }
    res.map(|r| r.state)
}

/// Starts a background round for every vault with a remote due one. Never waits: a busy state lock skips
/// this tick (the next one comes in a second).
pub fn tick(s: &Arc<AppState>, emitter: &Arc<dyn Emitter>, t: Trigger) {
    let mut inner = match s.inner.try_lock() {
        Ok(g) => g,
        Err(TryLockError::Poisoned(p)) => p.into_inner(),
        Err(TryLockError::WouldBlock) => return,
    };
    let Some(u) = inner.as_mut() else {
        drop(inner);
        s.sync.reset();
        return;
    };
    // Every vault with a remote: the team vaults, and the personal one once it has one.
    let ids: Vec<EntityId> = u
        .vaults
        .iter()
        .filter(|o| o.trust.is_some())
        .map(|o| o.vault.id())
        .collect();
    let changed = u.vaults.take_changed();
    drop(inner);
    for id in s.sync.due(&ids, &changed, Instant::now(), t) {
        let (s, e) = (s.clone(), emitter.clone());
        tauri::async_runtime::spawn(async move {
            // Its outcome went out as its event.
            let _ = round(&s, e, id, Op::Background).await;
        });
    }
}

/// The scheduler: ticks every second for the life of the app.
pub async fn run(s: Arc<AppState>, emitter: Arc<dyn Emitter>) {
    let mut every = tokio::time::interval(TICK);
    loop {
        every.tick().await;
        tick(&s, &emitter, Trigger::Tick);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn set() -> SyncSettings {
        SyncSettings::default()
    }

    #[test]
    fn focus_skips_within_60s() {
        let now = Instant::now() + Duration::from_secs(3600);
        let at = |secs| Slot {
            last: Some(now - Duration::from_secs(secs)),
            ..Slot::default()
        };
        assert!(!due(&at(30), set(), now, Trigger::Focus));
        assert!(!due(&at(59), set(), now, Trigger::Focus));
        assert!(due(&at(60), set(), now, Trigger::Focus));
        assert!(due(&Slot::default(), set(), now, Trigger::Focus));
        let off = SyncSettings {
            on_focus: false,
            ..set()
        };
        assert!(!due(&at(600), off, now, Trigger::Focus));
        let running = Slot {
            running: true,
            ..at(600)
        };
        assert!(!due(&running, set(), now, Trigger::Focus));
        // The interval and a debounced local change.
        assert!(!due(&at(299), set(), now, Trigger::Tick));
        assert!(due(&at(300), set(), now, Trigger::Tick));
        let changed = |secs| Slot {
            change: Some(now - Duration::from_secs(secs)),
            ..at(10)
        };
        assert!(!due(&changed(4), set(), now, Trigger::Tick));
        assert!(due(&changed(5), set(), now, Trigger::Tick));
    }

    #[test]
    fn settings_take_only_the_offered_intervals() {
        let s = SyncService::default();
        assert_eq!(s.settings(), set());
        for bad in [0, 2, 30, 61] {
            assert!(s
                .set_settings(SyncSettings {
                    interval_min: bad,
                    on_focus: true
                })
                .is_err());
        }
        let ok = SyncSettings {
            interval_min: 15,
            on_focus: false,
        };
        s.set_settings(ok).unwrap();
        assert_eq!(s.settings(), ok);
    }

    #[test]
    fn errors_are_offline_sign_in_or_errors() {
        let e = |k: &str| AppError::new(k, "m");
        for k in ["Io", "Timeout", "Ssh", "Proxy"] {
            assert!(offline(&e(k)) && !needs_sign_in(&e(k)), "{k}");
        }
        for k in ["HostKeyRejected", "Cancelled", "AuthFailed", "Unavailable"] {
            assert!(needs_sign_in(&e(k)) && !offline(&e(k)), "{k}");
        }
        // A changed host key is a warning, never a sign-in.
        for k in ["HostKeyMismatch", "Remote", "Parse", "NotFound"] {
            assert!(!needs_sign_in(&e(k)) && !offline(&e(k)), "{k}");
        }
        let id = EntityId::new();
        let ev = event(
            id,
            "T",
            SyncStateDto::UpToDate,
            &Err(e("HostKeyRejected")),
            String::new(),
        )
        .unwrap();
        assert_eq!(
            (ev.action, ev.detail.as_str(), ev.attention),
            (
                Some(SyncAction::SignIn),
                "Sign in to sync T",
                Some(SyncAttention::SignIn)
            )
        );
        let ev = event(
            id,
            "T",
            SyncStateDto::UpToDate,
            &Err(e("HostKeyMismatch")),
            String::new(),
        )
        .unwrap();
        assert!(matches!(ev.attention, Some(SyncAttention::Error { .. })) && ev.action.is_none());
        assert!(event(
            id,
            "T",
            SyncStateDto::UpToDate,
            &Err(e("Busy")),
            String::new()
        )
        .is_none());
    }

    /// Back up now's hold: only when no round runs, and no round begins until it drops.
    #[test]
    fn a_hold_keeps_rounds_off_until_it_drops() {
        let s = SyncService::default();
        let round = s.begin(EntityId::new()).unwrap();
        assert!(s.hold().is_none(), "a round is running");
        drop(round);
        let hold = s.hold().unwrap();
        assert!(s.hold().is_none(), "one hold at a time");
        assert!(s.begin(EntityId::new()).is_none());
        drop(hold);
        assert!(s.begin(EntityId::new()).is_some());
    }

    /// Minimal team vaults: a change from outside the vault that a round refused is said as a
    /// notice that opens the Sync center, once.
    #[test]
    fn non_member_change_is_refused_and_said() {
        let mut r = crate::commands::vaults::Round::of(SyncStateDto::UpToDate);
        r.refused_new = 1;
        let ev = event(
            EntityId::new(),
            "T",
            SyncStateDto::UpToDate,
            &Ok(r),
            String::new(),
        )
        .unwrap();
        assert_eq!(ev.detail, "A change from someone outside T was refused");
        assert_eq!(ev.action, Some(SyncAction::Refused));
        let quiet = crate::commands::vaults::Round::of(SyncStateDto::UpToDate);
        let ev = event(
            EntityId::new(),
            "T",
            SyncStateDto::UpToDate,
            &Ok(quiet),
            String::new(),
        )
        .unwrap();
        assert!(ev.detail.is_empty() && ev.action.is_none());
    }

    #[test]
    fn a_round_holds_its_slot_until_it_ends() {
        let s = SyncService::default();
        let id = EntityId::new();
        let r = s.begin(id).unwrap();
        assert!(s.begin(id).is_none());
        assert!(s.begin(EntityId::new()).is_some(), "other vaults are free");
        let now = Instant::now();
        assert!(s.due(&[id], &[id], now, Trigger::Tick).is_empty());
        drop(r);
        // Just synced, but changed meanwhile: due once the change settles.
        assert!(s.due(&[id], &[], now, Trigger::Tick).is_empty());
        assert_eq!(s.due(&[id], &[], now + DEBOUNCE, Trigger::Tick), vec![id]);
    }
}
