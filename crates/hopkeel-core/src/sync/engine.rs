//! The sync engine (M3-R3, M3-R10, M3-R11): fetch, verify, move the local branch only to trusted
//! changes plus this device's local changes, and push only local changes that verify under the
//! trusted policy, on top of nothing untrusted.
//!
//! The local branch is the trusted state. It moves to [`Advance::new_head`] and never to anything
//! else that was fetched: trusted changes on a sibling line the head does not contain stay in
//! `range(trusted_head, tip)` and are applied once a trusted change joins them (the remote tip
//! itself becoming trusted). A push happens only when the remote tip is the trusted head, so a
//! pushed branch always contains every change the remote holds and never drops one.

use std::collections::BTreeMap;
use std::path::{Component, Path, PathBuf};

use serde::{Deserialize, Serialize};
use ssh_key::HashAlg;

use super::{PushOutcome, SyncProvider, INCOMING, REFUSED_PREFIX};
use crate::change::Signer;
use crate::merge::{apply_resolution, merge3, Choice, FieldConflict, Merged};
use crate::model::EntityId;
use crate::policy::{Policy, Tree};
use crate::store::{ChangeId, VaultStore};
use crate::vault::Vault;
use crate::verify::{advance, first_use, At, FirstUse, Reason, TrustState};
use crate::{CoreError, Result};

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SyncState {
    UpToDate,
    /// The remote could not be reached; `queued` local changes wait.
    Offline {
        queued: usize,
    },
    Behind {
        incoming: usize,
    },
    PushFailed(String),
    /// Incoming changes are not verified: nothing past them is applied, own changes wait.
    WaitingForReview {
        unverified: usize,
    },
    /// A team vault refused incoming changes (owner, 2026-11-23: nothing is reviewed) and could
    /// not take them off the remote this round (a trusted change sits beside them): nothing past
    /// them is applied, own changes wait.
    ChangesRefused {
        refused: usize,
    },
    Conflicts {
        paths: Vec<String>,
    },
    /// This device's own local changes do not verify under the trusted policy (access revoked or
    /// narrowed): they stay local and are never pushed. `reason` is for the user.
    LocalChangesRefused {
        count: usize,
        reason: String,
    },
    /// The remote no longer descends from the trusted head: nothing applied or pushed (M3-R11).
    HistoryRewritten,
    LocalOnly,
}

#[derive(Debug, Clone, PartialEq, Eq)]
#[must_use]
pub struct SyncOutcome {
    pub state: SyncState,
    /// Changes the local branch gained, oldest first.
    pub applied: Vec<ChangeId>,
    pub unverified: Vec<(ChangeId, Reason)>,
    /// A team vault's incoming changes that do not verify (a key that isn't a member's, a
    /// non-admin's membership change): refused outright, never applied and never waiting for
    /// review (owner, 2026-11-23). When every change past the trusted head is refused, this
    /// round's push replaces them on the remote (leased on the fetched tip).
    pub refused: Vec<(ChangeId, Reason)>,
    /// Paths that conflicted in this round (theirs kept; mine saved under `conflicts_dir`).
    /// `SyncState::Conflicts` lists every conflict still pending, from any round.
    pub conflicts: Vec<String>,
    pub pushed: usize,
    /// Secrets re-sealed before the push because who reads them moved between the trusted head
    /// and this device's queued changes (a removal on either side, §6.4); labels and kinds only.
    pub resealed: Vec<crate::policy::RotateItem>,
    /// The queued changes needed a re-seal this device can't make: nothing was pushed.
    pub reseal_refused: bool,
    /// Unsynced changes an interrupted re-encryption had set aside were put back.
    pub recovered: bool,
    /// Unsynced changes an interrupted re-encryption set aside are kept aside: the branch had
    /// moved on, so they were not put back (they stay under their ref).
    pub kept_aside: bool,
    /// The fetch reached the remote (an `Offline` state then means only the push could not).
    pub fetched: bool,
    /// This round took the refused changes off the remote (kept under `REFUSED_PREFIX`).
    pub refused_removed: bool,
}

impl SyncOutcome {
    /// A round that never reached the server, with `queued` local changes waiting.
    pub fn offline(queued: usize) -> Self {
        Self::new(SyncState::Offline { queued })
    }

    fn new(state: SyncState) -> Self {
        SyncOutcome {
            state,
            applied: vec![],
            unverified: vec![],
            refused: vec![],
            conflicts: vec![],
            pushed: 0,
            resealed: vec![],
            reseal_refused: false,
            recovered: false,
            kept_aside: false,
            fetched: false,
            refused_removed: false,
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct PendingConflict {
    pub path: String,
    /// Empty for a file that conflicts as a whole (`.age`, `.hopkeel/`, delete against edit).
    pub fields: Vec<FieldConflict>,
    pub auto: Vec<Vec<String>>,
}

/// Errors that mean "not reachable now", retried next round. Authentication, host-key, TLS and
/// protocol failures are returned to the caller instead.
fn offline(e: &CoreError) -> bool {
    matches!(
        e,
        CoreError::Io(_)
            | CoreError::Timeout
            | CoreError::Ssh(_)
            | CoreError::Store(_)
            | CoreError::NotFound(_)
    )
}

/// The trust state of the device that created a team vault: its own admin key pinned, nothing
/// trusted yet. Its first sync to an empty remote pushes the vault; its trusted head then comes
/// from the remote like everyone else's.
pub fn creator_trust(vault: EntityId, signer: &dyn Signer) -> TrustState {
    let mut t = TrustState::new(vault);
    t.admins = vec![signer.public_key().fingerprint(HashAlg::Sha256).to_string()];
    t
}

/// A fresh clone: the store with the remote's `main` in `refs/hopkeel/incoming`, nothing checked
/// out, and what to show for trust on first use.
pub struct Cloned {
    pub store: Box<dyn VaultStore>,
    pub tip: ChangeId,
    pub vault: EntityId,
    pub first_use: FirstUse,
}

/// Clone `p` into `dir` and read what trust on first use needs. Nothing reaches the working tree:
/// the caller shows `first_use`, pins the admins it accepts into a [`TrustState`] for `vault`, and
/// calls [`checkout_trusted`].
pub fn clone_remote<P: SyncProvider + ?Sized>(
    p: &P,
    dir: &Path,
    me: Option<&ssh_key::PublicKey>,
) -> Result<Cloned> {
    let store = p.clone_into(dir)?;
    let tip = store
        .get_ref(INCOMING)?
        .ok_or_else(|| CoreError::NotFound("the repository has no vault yet".into()))?;
    if let Some(path) = oversized_in(&*store, None, &tip)? {
        return Err(CoreError::InvalidInput(format!(
            "the repository holds a file too large for a vault: {path:?}"
        )));
    }
    let meta = store
        .read_at(&tip, crate::policy::META_FILE)?
        .ok_or_else(|| CoreError::Parse("the repository has no vault.toml".into()))?;
    let vault = vault_id(&meta)?;
    let first_use = first_use(&*store, &tip, me)?;
    Ok(Cloned {
        store,
        tip,
        vault,
        first_use,
    })
}

/// Whether a `vault.toml` names a format newer than this build (unreadable: yes, fail closed).
pub(crate) fn format_newer(meta: &[u8]) -> bool {
    let v = std::str::from_utf8(meta)
        .ok()
        .and_then(|t| t.parse::<toml::Table>().ok())
        .and_then(|t| t.get("format_version")?.as_str().map(str::to_owned));
    v.is_none_or(|v| crate::vault::newer_major(&v))
}

fn vault_id(meta: &[u8]) -> Result<EntityId> {
    #[derive(Deserialize)]
    struct Meta {
        id: EntityId,
    }
    let text = std::str::from_utf8(meta)
        .map_err(|_| CoreError::Parse("vault.toml is not UTF-8".into()))?;
    let m: Meta = toml::from_str(text)?;
    Ok(m.id)
}

/// The first checkout of a clone: verify the fetched history under `trust` (admins pinned) and
/// check out the trusted head, never the fetched tip. `NotFound` when nothing is trusted. A team
/// vault (`team`) reviews nothing: acceptances and endorses in its history count for nothing (N3).
pub fn checkout_trusted(
    store: &mut dyn VaultStore,
    trust: &mut TrustState,
    team: bool,
) -> Result<SyncOutcome> {
    trust.no_review |= team;
    let tip = store
        .get_ref(INCOMING)?
        .ok_or_else(|| CoreError::NotFound("nothing fetched".into()))?;
    if let Some(path) = oversized_in(store, trust.trusted_head.as_ref(), &tip)? {
        return Err(CoreError::InvalidInput(format!(
            "the repository holds a file too large for a vault: {path:?}"
        )));
    }
    let a = advance(&*store, trust, &tip)?;
    if a.rewritten {
        return Ok(SyncOutcome::new(SyncState::HistoryRewritten));
    }
    let head = a.new_head.ok_or_else(|| {
        CoreError::NotFound("nothing in the repository's history is trusted".into())
    })?;
    let applied = store.range(store.head()?.as_ref(), &head)?;
    store.fast_forward(&head)?;
    let state = if a.unverified.is_empty() {
        SyncState::UpToDate
    } else {
        SyncState::WaitingForReview {
            unverified: a.unverified.len(),
        }
    };
    Ok(SyncOutcome {
        applied,
        unverified: a.unverified,
        ..SyncOutcome::new(state)
    })
}

/// The first change in `range(from, to)` that adds a file over the size cap, with the path.
fn oversized_in(
    store: &dyn VaultStore,
    from: Option<&ChangeId>,
    to: &ChangeId,
) -> Result<Option<String>> {
    for c in store.range(from, to)? {
        if let Some(path) = store.oversized(&c)? {
            return Ok(Some(path));
        }
    }
    Ok(None)
}

/// One sync round: fetch; [`advance`] once; fast-forward to the trusted head or merge it in with
/// `merge3` per path (a conflicted path takes theirs, mine is kept under `conflicts_dir`, M3-R10);
/// reload the vault; push only when the remote tip is the trusted head and every local change on
/// top of it verifies under the trusted policy. `trust` is updated (the caller saves it).
pub fn sync<P: SyncProvider + ?Sized>(
    v: &mut Vault,
    p: &P,
    trust: &mut TrustState,
    signer: &dyn Signer,
    conflicts_dir: &Path,
) -> Result<SyncOutcome> {
    let seen = v.repo_mut()?.get_ref(INCOMING)?;
    let fetched = match p.fetch(v.repo_mut()?) {
        Ok(t) => t,
        Err(e) if offline(&e) => {
            let queued = queued(v.repo_mut()?, seen.as_ref())?;
            return Ok(SyncOutcome::new(SyncState::Offline { queued }));
        }
        Err(e) => return Err(e),
    };
    trust.no_review |= v.is_team();
    let mut out = after_fetch(v, p, trust, signer, conflicts_dir, fetched, None)?;
    out.fetched = true;
    v.note_trusted_head(trust.trusted_head.as_ref());
    Ok(out)
}

/// One change past the trusted head that "Remove refused changes…" would take off.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RefusedItem {
    pub id: ChangeId,
    pub reason: Reason,
    /// The member who signed it, as the policy at its parent names them, when a member's
    /// signature checks out (a revoked key's backdated change, a write members may not make).
    /// None: no member signed it.
    pub by: Option<String>,
    /// Its commit time (as whoever made it wrote it), Unix seconds.
    pub at: i64,
}

/// What "Remove refused changes…" would take off the remote, judged as `remove_refused` judges it
/// against the last fetch (nothing is written): the tip it leases on and every change past the
/// trusted head, newest last. None when nothing is refused.
pub fn refused_preview(
    v: &Vault,
    trust: &TrustState,
) -> Result<Option<(ChangeId, Vec<RefusedItem>)>> {
    let store = v.repo()?;
    let Some(tip) = store.get_ref(INCOMING)? else {
        return Ok(None);
    };
    let mut t = trust.clone();
    t.no_review = true;
    if let Some(h) = &t.trusted_head {
        if !store.is_ancestor(h, &tip)? {
            return Ok(None);
        }
    }
    let a = judge_removal(store, &mut t, &tip)?;
    let Some(head) = a.new_head.clone().or(t.trusted_head.clone()) else {
        return Ok(None);
    };
    if head == tip || a.rewritten {
        return Ok(None);
    }
    let mut out = vec![];
    for c in store.range(Some(&head), &tip)? {
        let reason = a
            .unverified
            .iter()
            .find(|(x, _)| *x == c)
            .map_or(Reason::UntrustedParent, |(_, r)| r.clone());
        // Whoever signed it, checked against a trusted policy: one at a trusted parent (a
        // revoked key's backdated change names who it was), else the head's.
        let mut by = None;
        let mut at: Vec<ChangeId> = vec![];
        for q in store.parents(&c)? {
            if q == head || store.is_ancestor(&q, &head)? {
                at.push(q);
            }
        }
        at.push(head.clone());
        for q in &at {
            by = crate::verify::Judge::member_signer(store, &policy_at(store, q)?, &c)?;
            if by.is_some() {
                break;
            }
        }
        out.push(RefusedItem {
            at: store.time(&c)?,
            id: c,
            reason,
            by,
        });
    }
    Ok(Some((tip, out)))
}

/// How an admin's removal judges `tip` (review I6): every oversized change and everything built on
/// it is held untrusted without being read; the rest is judged as a round judges it, so a
/// member's change beside them still verifies and stays.
fn judge_removal(
    store: &dyn VaultStore,
    trust: &mut TrustState,
    tip: &ChangeId,
) -> Result<crate::verify::Advance> {
    let range = store.range(trust.trusted_head.as_ref(), tip)?;
    let mut big = vec![];
    let mut marked = std::collections::HashMap::new();
    for c in &range {
        if let Some(path) = store.oversized(c)? {
            big.push(c.clone());
            marked.insert(c.clone(), Reason::TooLarge { path });
        }
    }
    for c in &range {
        if marked.contains_key(c) {
            continue;
        }
        for b in &big {
            if store.is_ancestor(b, c)? {
                marked.insert(c.clone(), Reason::UntrustedParent);
                break;
            }
        }
    }
    crate::verify::advance_marked(store, trust, tip, marked)
}

/// "Remove refused changes…" (admins, team vaults; I5): a round that takes every change past the
/// trusted head off the remote, whatever refused them (a revoked key's backdated change, a file
/// too large for a vault), with the exact lease `tip` (what the admin was shown). The tip is kept
/// under `REFUSED_PREFIX` on the remote and here. Refused (`Forbidden`) for a member or a
/// personal vault, `Conflict` when the remote moved since `tip` or a trusted change sits beside
/// the refused ones, and `ReadOnlyVault` here when this device can't write.
pub fn remove_refused<P: SyncProvider + ?Sized>(
    v: &mut Vault,
    p: &P,
    trust: &mut TrustState,
    signer: &dyn Signer,
    conflicts_dir: &Path,
    tip: &ChangeId,
) -> Result<SyncOutcome> {
    if !v.is_team() {
        return Err(CoreError::Forbidden(
            "only a team vault removes refused changes".into(),
        ));
    }
    v.check_admin()?;
    if v.read_only() {
        return Err(CoreError::ReadOnlyVault);
    }
    trust.no_review = true;
    let fetched = p.fetch(v.repo_mut()?)?;
    if fetched.as_ref() != Some(tip) {
        return Err(CoreError::Conflict(
            "the repository changed since you looked: look again".into(),
        ));
    }
    let mut out = after_fetch(v, p, trust, signer, conflicts_dir, fetched, Some(tip))?;
    out.fetched = true;
    v.note_trusted_head(trust.trusted_head.as_ref());
    if !out.refused_removed && !matches!(out.state, SyncState::PushFailed(_)) {
        return Err(CoreError::Conflict(
            "nothing could be removed: a trusted change sits beside the refused ones, or nothing is refused".into(),
        ));
    }
    Ok(out)
}

/// [`sync`] once the fetch reached the remote and gave `fetched`.
fn after_fetch<P: SyncProvider + ?Sized>(
    v: &mut Vault,
    p: &P,
    trust: &mut TrustState,
    signer: &dyn Signer,
    conflicts_dir: &Path,
    fetched: Option<ChangeId>,
    remove: Option<&ChangeId>,
) -> Result<SyncOutcome> {
    let Some(tip) = fetched else {
        // A remote that lost everything we trusted is a rewrite, not a first push.
        if trust.trusted_head.is_some() {
            return Ok(SyncOutcome::new(SyncState::HistoryRewritten));
        }
        return first_push(v, p, trust, signer);
    };
    let store = v.repo_mut()?;
    if let Some(h) = &trust.trusted_head {
        if !store.is_ancestor(h, &tip)? {
            return Ok(SyncOutcome::new(SyncState::HistoryRewritten));
        }
    }
    let team = v.is_team();
    let store = v.repo_mut()?;
    // Checked from object headers before anything inflates an incoming file. An admin removing
    // refused changes judges past it instead (`judge_removal`).
    for c in store.range(trust.trusted_head.as_ref(), &tip)? {
        if remove.is_some() {
            break;
        }
        if let Some(path) = store.oversized(&c)? {
            let first = vec![(c.clone(), Reason::TooLarge { path })];
            return Ok(if team {
                SyncOutcome {
                    refused: first,
                    ..SyncOutcome::new(SyncState::ChangesRefused { refused: 1 })
                }
            } else {
                SyncOutcome {
                    unverified: first,
                    ..SyncOutcome::new(SyncState::WaitingForReview { unverified: 1 })
                }
            });
        }
    }
    let a = match remove {
        Some(_) => judge_removal(&*store, trust, &tip)?,
        None => advance(&*store, trust, &tip)?,
    };
    if a.rewritten {
        return Ok(SyncOutcome::new(SyncState::HistoryRewritten));
    }
    let mut out = SyncOutcome::new(SyncState::UpToDate);
    // What the push builds on: the remote's tip when it is the trusted head; in a team vault,
    // also the trusted head when every change past it is one no member signed (taken off by a
    // leased push), or when an admin removes them.
    let mut base =
        (a.unverified.is_empty() && a.new_head.as_ref() == Some(&tip)).then(|| tip.clone());
    let refused = a.unverified;
    if team {
        let off = match remove {
            Some(_) => nothing_trusted_beside(&*store, a.new_head.as_ref(), &tip, &a.verified)?,
            None => only_unsigned(&*store, a.new_head.as_ref(), &tip, &refused)?,
        };
        if base.is_none() && off {
            base.clone_from(&a.new_head);
        }
        out.refused = refused;
    } else {
        out.unverified = refused;
    }
    let pre = store.head()?;
    // The merge kept the other side's re-seal of a value this side re-sealed too.
    let mut took_theirs = false;
    if let Some(t) = &a.new_head {
        // Writability follows the new trusted head before anything is applied: a newer vault
        // format makes it read-only; a team vault also follows membership there (a removed device
        // stops merging, a re-added one can merge and push again).
        let at = At {
            store: &*store,
            at: Some(t),
        };
        let policy = Policy::load(&at)?;
        let newer = match at.read(crate::policy::META_FILE)? {
            Some(b) => format_newer(&b),
            None => true,
        };
        v.follow_head(&policy, signer, newer);
        let (read_only, newer) = (v.read_only(), newer || v.newer_format());
        let store = v.repo_mut()?;
        let local = store.head()?;
        out.applied = store.range(local.as_ref(), t)?;
        let diverged = match &local {
            Some(l) => !store.is_ancestor(t, l)? && !store.is_ancestor(l, t)?,
            None => false,
        };
        if diverged && read_only {
            // No longer a member: local changes cannot be merged or pushed; nothing is applied.
            let count = store.range(Some(t), &head_of(&local)?)?.len();
            out.applied.clear();
            let reason = read_only_reason(v.folder_access(), newer);
            out.state = SyncState::LocalChangesRefused { count, reason };
        } else if diverged {
            let (conflicts, took) = merge_in(v, t, signer, conflicts_dir)?;
            out.conflicts = conflicts;
            took_theirs = took;
        } else if !out.applied.is_empty() {
            store.fast_forward(t)?;
        }
        if !out.applied.is_empty() {
            v.reload()?;
        }
    }
    let mut push_failed = None;
    let refused = matches!(out.state, SyncState::LocalChangesRefused { .. });
    // Whether this round may push what the team trusts over the remote's tip (refused changes
    // past it are taken off only by a writable device).
    let pushing = !refused && base.as_ref().is_some_and(|b| *b == tip || !v.read_only());
    if let (Some(base), false) = (base, refused) {
        // An incoming device or recovery change this device may re-seal for (15a C1): a
        // follow-up signed change, pushed below. Never fails the round; one that fails stays
        // pending (`RESEAL_PENDING`) and is retried every round.
        out.resealed
            .extend(reseal_incoming(v, pre.as_ref(), &out.applied, took_theirs));
        // Nothing this device queued goes out still sealed to someone the trusted head removed.
        // A re-encryption replaces the queued changes with one new change: it is sent only when
        // all of them could go (Ready to send, owner R2).
        let before_sq = v.repo_mut()?.head()?;
        let all_go = super::outbox::push_point(v, signer, Some(&base))? == before_sq;
        match v.reseal_queued(&base) {
            Ok(items) => {
                let s = v.repo_mut()?;
                let now = s.head()?;
                if all_go && now != before_sq {
                    s.set_ref(super::outbox::RELEASED, now.as_ref())?;
                }
                out.resealed.extend(items)
            }
            Err(CoreError::Conflict(reason)) => {
                let count = queued(v.repo_mut()?, Some(&base))?;
                out.state = SyncState::LocalChangesRefused { count, reason };
                out.reseal_refused = true;
                out.recovered = v.take_recovered();
                out.kept_aside = v.take_kept_aside();
                return Ok(out);
            }
            Err(e) => return Err(e),
        }
        let replace = (base != tip).then_some(&tip);
        // A read-only device (removed, or a vault with folder access) never takes anything off
        // the remote.
        if replace.is_none() || !v.read_only() {
            match push_own(v, p, trust, signer, &base, replace)? {
                Pushed::Count(n) => {
                    out.pushed = n;
                    out.refused_removed = replace.is_some();
                }
                Pushed::Refused(count, reason) => {
                    out.state = SyncState::LocalChangesRefused { count, reason }
                }
                Pushed::Failed(m) => push_failed = Some(m),
                Pushed::Offline(queued) => out.state = SyncState::Offline { queued },
            }
        }
    }
    if out.state == SyncState::UpToDate {
        // Conflicts stay the state until resolved, not only in the round that made them.
        let pending: Vec<String> = pending_conflicts(conflicts_dir)?
            .into_iter()
            .map(|c| c.path)
            .collect();
        out.state = if !out.unverified.is_empty() {
            SyncState::WaitingForReview {
                unverified: out.unverified.len(),
            }
        } else if !out.refused.is_empty() && !pushing {
            SyncState::ChangesRefused {
                refused: out.refused.len(),
            }
        } else if let Some(m) = push_failed {
            SyncState::PushFailed(m)
        } else if !pending.is_empty() {
            SyncState::Conflicts { paths: pending }
        } else {
            SyncState::UpToDate
        };
    }
    // Taken only once the round can report them: an error above keeps them for the next.
    out.recovered = v.take_recovered();
    out.kept_aside = v.take_kept_aside();
    Ok(out)
}

/// Recovery re-enrolment's first step (Task 15 ruling): fetch, verify under `trust` (the
/// vault's own, pinned on its genesis), and bring the trusted remote head into the local branch
/// (a fast-forward, or a merge when this device has local changes the remote lacks) so the
/// lost device's pushed changes are kept. Nothing is pushed. `Offline` when the remote could
/// not be reached: the caller proceeds with a warning.
pub fn catch_up<P: SyncProvider + ?Sized>(
    v: &mut Vault,
    p: &P,
    trust: &mut TrustState,
    signer: &dyn Signer,
    conflicts_dir: &Path,
) -> Result<SyncState> {
    trust.no_review |= v.is_team();
    let fetched = match p.fetch(v.repo_mut()?) {
        Ok(t) => t,
        Err(e) if offline(&e) => return Ok(SyncState::Offline { queued: 0 }),
        Err(e) => return Err(e),
    };
    let Some(tip) = fetched else {
        return Ok(SyncState::UpToDate);
    };
    let store = v.repo_mut()?;
    if let Some(h) = &trust.trusted_head {
        if !store.is_ancestor(h, &tip)? {
            return Ok(SyncState::HistoryRewritten);
        }
    }
    if oversized_in(store, trust.trusted_head.as_ref(), &tip)?.is_some() {
        return Ok(SyncState::WaitingForReview { unverified: 1 });
    }
    let a = advance(&*store, trust, &tip)?;
    if a.rewritten {
        return Ok(SyncState::HistoryRewritten);
    }
    if let Some(t) = &a.new_head {
        let local = store.head()?;
        match &local {
            Some(l) if store.is_ancestor(t, l)? => {}
            Some(l) if !store.is_ancestor(l, t)? => {
                let _ = merge_in(v, t, signer, conflicts_dir)?;
                v.reload()?;
            }
            _ => {
                store.fast_forward(t)?;
                v.reload()?;
            }
        }
    }
    Ok(if a.unverified.is_empty() {
        SyncState::UpToDate
    } else {
        SyncState::WaitingForReview {
            unverified: a.unverified.len(),
        }
    })
}

/// The local head before a round whose incoming device or recovery change still needs this
/// device's re-seal (it failed): every later round retries from there until it succeeds, or
/// can't ever (refused, or the history no longer holds it).
pub const RESEAL_PENDING: &str = "refs/hopkeel/reseal-pending";

/// The automatic re-seal after `applied` (on top of `pre`), plus any still pending from an
/// earlier round. A transient failure keeps (or sets) the pending ref; success or a refusal
/// clears it.
fn reseal_incoming(
    v: &mut Vault,
    pre: Option<&ChangeId>,
    applied: &[ChangeId],
    force: bool,
) -> Vec<crate::policy::RotateItem> {
    match try_reseal_incoming(v, pre, applied, force) {
        Ok(items) => items,
        // Never fails the round: kept pending from before this round when it can be.
        Err(_) => {
            if let (Ok(store), Some(p)) = (v.repo_mut(), pre) {
                if !matches!(store.get_ref(RESEAL_PENDING), Ok(Some(_))) {
                    let _ = store.set_ref(RESEAL_PENDING, Some(p));
                }
            }
            vec![]
        }
    }
}

fn try_reseal_incoming(
    v: &mut Vault,
    pre: Option<&ChangeId>,
    applied: &[ChangeId],
    force: bool,
) -> Result<Vec<crate::policy::RotateItem>> {
    let store = v.repo_mut()?;
    // A pending ref that doesn't resolve is dropped: this round's changes still run.
    let found = match store.get_ref(RESEAL_PENDING) {
        Ok(p) => p,
        Err(_) => {
            store.set_ref(RESEAL_PENDING, None)?;
            None
        }
    };
    let pending = match found {
        Some(p)
            if store
                .head()?
                .is_some_and(|h| store.is_ancestor(&p, &h).unwrap_or(false)) =>
        {
            Some(p)
        }
        Some(_) => {
            store.set_ref(RESEAL_PENDING, None)?;
            None
        }
        None => None,
    };
    let (from, range) = match (&pending, store.head()?) {
        (Some(p), Some(h)) => (Some(p.clone()), store.range(Some(p), &h)?),
        _ => (pre.cloned(), applied.to_vec()),
    };
    if range.is_empty() {
        return Ok(vec![]);
    }
    let res = v.reseal_after_incoming(from.as_ref(), &range, force);
    let store = v.repo_mut()?;
    match res {
        Ok(items) => {
            store.set_ref(RESEAL_PENDING, None)?;
            Ok(items)
        }
        // Refused for good (this device can't make it): nothing to retry.
        Err(CoreError::Conflict(_)) => {
            store.set_ref(RESEAL_PENDING, None)?;
            Ok(vec![])
        }
        Err(_) => {
            if pending.is_none() {
                if let Some(f) = &from {
                    store.set_ref(RESEAL_PENDING, Some(f))?;
                }
            }
            Ok(vec![])
        }
    }
}

/// The member policy as of change `at` (the trusted head), not the working tree, which may
/// hold local changes nobody verified.
pub fn policy_at(store: &dyn VaultStore, at: &ChangeId) -> Result<Policy> {
    Policy::load(&At {
        store,
        at: Some(at),
    })
}

/// Where [`discard_local`] keeps the local changes it drops, one ref per discard.
pub const DISCARDED: &str = "refs/hopkeel/discarded";

/// M3-R11 admin recovery ("Push my version"): force-pushes the trusted head over a remote whose
/// history was rewritten, with a lease on the tip just fetched, so a remote someone changed since
/// is never overwritten (`RemoteAhead`). Refused (`Conflict`) unless that tip is still rewritten
/// for this trust state. `pending_policy` is cleared only after the push succeeded; any other
/// outcome leaves `trust` untouched. The caller checks the admin role and saves `trust`.
pub fn push_my_version<P: SyncProvider + ?Sized>(
    v: &mut Vault,
    p: &P,
    trust: &mut TrustState,
) -> Result<PushOutcome> {
    let head = trust
        .trusted_head
        .clone()
        .ok_or_else(|| CoreError::Conflict("nothing is trusted yet".into()))?;
    let store = v.repo_mut()?;
    let tip = p.fetch(store)?;
    let rewritten = match &tip {
        None => true,
        Some(t) if !store.is_ancestor(&head, t)? => true,
        Some(t) => {
            // As `sync` judges it: an oversized change waits for review, it is not a rewrite.
            let mut oversized = false;
            for c in store.range(Some(&head), t)? {
                oversized |= store.oversized(&c)?.is_some();
            }
            !oversized && advance(&*store, &mut trust.clone(), t)?.rewritten
        }
    };
    if !rewritten {
        return Err(CoreError::Conflict(
            "the repository's history is not rewritten any more: sync instead".into(),
        ));
    }
    let out = p.push(store, &head, tip.as_ref())?;
    if out == PushOutcome::Pushed {
        trust.pending_policy.clear();
    }
    Ok(out)
}

/// Drops this device's local changes on top of the trusted head (ones that will never verify,
/// `LocalChangesRefused`): the old local head is kept under `DISCARDED/<stamp>` first (a suffix
/// keeps an earlier one with the same stamp), then the branch, index and files are reset to the
/// trusted head and the vault reloads. None when there is nothing local to drop.
pub fn discard_local(v: &mut Vault, trust: &TrustState, stamp: u64) -> Result<Option<String>> {
    let head = trust
        .trusted_head
        .clone()
        .ok_or_else(|| CoreError::Conflict("nothing is trusted yet".into()))?;
    let store = v.repo_mut()?;
    let Some(local) = store.head()? else {
        return Ok(None);
    };
    if store.range(Some(&head), &local)?.is_empty() {
        return Ok(None);
    }
    let mut name = format!("{DISCARDED}/{stamp}");
    let mut i = 1;
    while store.get_ref(&name)?.is_some() {
        name = format!("{DISCARDED}/{stamp}-{i}");
        i += 1;
    }
    store.set_ref(&name, Some(&local))?;
    store.reset_to(&head)?;
    v.reload()?;
    Ok(Some(name))
}

fn head_of(local: &Option<ChangeId>) -> Result<ChangeId> {
    local
        .clone()
        .ok_or_else(|| CoreError::Internal("diverged without a local head".into()))
}

/// Local changes the remote (as last fetched) does not have.
fn queued(store: &dyn VaultStore, seen: Option<&ChangeId>) -> Result<usize> {
    Ok(match store.head()? {
        Some(h) => store.range(seen, &h)?.len(),
        None => 0,
    })
}

/// The remote is empty and nothing is trusted yet: the creator's first push. The local history
/// must be trusted under `trust` (its anchor signed by a pinned admin, every change after it
/// verified) before it goes out. `trust` itself is left alone: the trusted head comes from the
/// remote at the next round.
fn first_push<P: SyncProvider + ?Sized>(
    v: &mut Vault,
    p: &P,
    trust: &TrustState,
    signer: &dyn Signer,
) -> Result<SyncOutcome> {
    let read_only = v.read_only();
    // Only up to the first change waiting to be sent (owner R2).
    let point = super::outbox::push_point(v, signer, None)?;
    let store = v.repo_mut()?;
    let Some(head) = point else {
        return Ok(SyncOutcome::new(SyncState::UpToDate));
    };
    let mut t = trust.clone();
    let a = advance(&*store, &mut t, &head)?;
    if a.new_head.as_ref() != Some(&head) || !a.unverified.is_empty() {
        return Ok(SyncOutcome {
            unverified: a.unverified.clone(),
            ..SyncOutcome::new(SyncState::WaitingForReview {
                unverified: a.unverified.len().max(1),
            })
        });
    }
    if read_only {
        return Ok(SyncOutcome::new(SyncState::UpToDate));
    }
    let n = store.range(None, &head)?.len();
    Ok(match p.push(store, &head, None) {
        Ok(PushOutcome::Pushed) => SyncOutcome {
            pushed: n,
            ..SyncOutcome::new(SyncState::UpToDate)
        },
        Ok(PushOutcome::RemoteAhead) => SyncOutcome::new(SyncState::PushFailed(
            "the repository has changes you don't have yet".into(),
        )),
        Ok(PushOutcome::Rejected(m)) => SyncOutcome::new(SyncState::PushFailed(m)),
        Err(e) if offline(&e) => SyncOutcome::new(SyncState::Offline { queued: n }),
        Err(e) => return Err(e),
    })
}

enum Pushed {
    Count(usize),
    /// Local changes on top of the trusted head that do not verify under its policy: kept
    /// local, never pushed.
    Refused(usize, String),
    Failed(String),
    Offline(usize),
}

/// Every change in `range(head, tip)` is one `refused` lists as signed by no member: a bad
/// signature, no manifest, a key the policy at its parent doesn't list, or a child of such a
/// change (`UntrustedParent`). A leased push of `head` then drops only what no member signed
/// (review C1: a change a member signed may be one a newer build accepts; it waits and is said,
/// never deleted). A file too large for a vault never qualifies: it is decided before any
/// signature is read, and a cap may differ between builds.
fn only_unsigned(
    store: &dyn VaultStore,
    head: Option<&ChangeId>,
    tip: &ChangeId,
    refused: &[(ChangeId, Reason)],
) -> Result<bool> {
    let unsigned = |r: &Reason| {
        matches!(
            r,
            Reason::BadSignature
                | Reason::NoManifest
                | Reason::UnknownDevice
                | Reason::UntrustedParent
        )
    };
    let Some(head) = head else {
        return Ok(false);
    };
    if refused.is_empty()
        || !refused.iter().all(|(_, r)| unsigned(r))
        || refused.iter().all(|(_, r)| *r == Reason::UntrustedParent)
        || !store.is_ancestor(head, tip)?
    {
        return Ok(false);
    }
    let range = store.range(Some(head), tip)?;
    Ok(range.iter().all(|c| refused.iter().any(|(r, _)| r == c)))
}

/// No trusted change sits in `range(head, tip)` beside the refused ones: an admin's removal drops
/// nothing anyone trusts.
fn nothing_trusted_beside(
    store: &dyn VaultStore,
    head: Option<&ChangeId>,
    tip: &ChangeId,
    verified: &[ChangeId],
) -> Result<bool> {
    let Some(head) = head else {
        return Ok(false);
    };
    if head == tip || !store.is_ancestor(head, tip)? {
        return Ok(false);
    }
    let range = store.range(Some(head), tip)?;
    Ok(!range.iter().any(|c| verified.contains(c)))
}

/// Why a read-only vault's local changes never go out.
fn read_only_reason(folder_access: bool, newer: bool) -> String {
    if newer {
        "This vault was written by a newer version of Hopkeel".into()
    } else if folder_access {
        crate::vault::FOLDER_ACCESS_VAULT.into()
    } else {
        refused_reason(Some(&Reason::UnknownDevice))
    }
}

/// What the user is told when their own local changes do not verify (names and paths only).
fn refused_reason(r: Option<&Reason>) -> String {
    match r {
        Some(Reason::OutsideGrants { path, .. }) => {
            format!("You no longer have write access to {path}")
        }
        // A side of the merge judged under the other side's policy (review I3: an admin's
        // removal racing the removed member's push, or this device's own access narrowed).
        Some(Reason::AccessChangedSince { person }) => format!(
            "A change {person} made before their access changed came in meanwhile, so yours can't go out as it is. Discard it and make it again."
        ),
        Some(Reason::UnknownDevice) => "This device is no longer a member of the vault".into(),
        Some(Reason::PolicyByNonAdmin) => "Only an admin can change members and access".into(),
        _ => "Your local changes did not verify".into(),
    }
}

/// Push the local branch, up to its first change waiting to be sent (`outbox::push_point`), onto
/// `remote` (the trusted head) when every change on top of it
/// verifies under the trusted policy, exactly as every peer will judge it: `advance` on a copy
/// of `trust` over HEAD must reach HEAD. A read-only vault pushes nothing and refuses them.
/// `replace`: the remote's tip holds refused changes past `remote` (a team vault): the push goes
/// out even with nothing local, leased on that tip, so the refused changes leave the remote.
fn push_own<P: SyncProvider + ?Sized>(
    v: &mut Vault,
    p: &P,
    trust: &TrustState,
    signer: &dyn Signer,
    remote: &ChangeId,
    replace: Option<&ChangeId>,
) -> Result<Pushed> {
    let (read_only, newer, folder_access) = (v.read_only(), v.newer_format(), v.folder_access());
    // Only up to the first change waiting to be sent (owner R2); the rest stays local.
    let point = super::outbox::push_point(v, signer, Some(remote))?;
    let store = v.repo_mut()?;
    let head = match (point, replace) {
        (Some(h), _) => h,
        (None, Some(_)) => remote.clone(),
        (None, None) => return Ok(Pushed::Count(0)),
    };
    if (*remote == head && replace.is_none()) || !store.is_ancestor(remote, &head)? {
        return Ok(Pushed::Count(0));
    }
    let mut t = trust.clone();
    let a = advance(&*store, &mut t, &head)?;
    if a.rewritten || a.new_head.as_ref() != Some(&head) {
        let first = a.unverified.first().map(|(_, r)| r);
        return Ok(Pushed::Refused(
            a.unverified.len().max(1),
            refused_reason(first),
        ));
    }
    if read_only {
        let reason = read_only_reason(folder_access, newer);
        return Ok(Pushed::Refused(
            store.range(Some(remote), &head)?.len(),
            reason,
        ));
    }
    let n = store.range(Some(remote), &head)?.len();
    let pushed = match replace {
        // Kept here first, then on the remote in the same push: nothing taken off is lost.
        Some(tip) => {
            let keep = format!("{REFUSED_PREFIX}{}", tip.0);
            store.set_ref(&keep, Some(tip))?;
            p.push_keeping(store, &head, tip, &keep)
        }
        None => p.push(store, &head, None),
    };
    Ok(match pushed {
        Ok(PushOutcome::Pushed) => Pushed::Count(n),
        Ok(PushOutcome::RemoteAhead) => {
            Pushed::Failed("the repository has changes you don't have yet".into())
        }
        Ok(PushOutcome::Rejected(m)) => Pushed::Failed(m),
        Err(e) if offline(&e) => Pushed::Offline(n),
        Err(e) => return Err(e),
    })
}

/// Merge the trusted head `theirs` into the local branch as a signed merge change, exactly as
/// the verifier recomputes it: `merge3(path, base, HEAD's, theirs)` over every path `theirs`
/// changed since the merge base, written verbatim. A conflicted path takes theirs; base, mine and
/// theirs are saved under `conflicts_dir` first. Returns the conflicted paths.
fn merge_in(
    v: &mut Vault,
    theirs: &ChangeId,
    signer: &dyn Signer,
    conflicts_dir: &Path,
) -> Result<(Vec<String>, bool)> {
    let store = v.repo_mut()?;
    let head = store
        .head()?
        .ok_or_else(|| CoreError::Conflict("nothing to merge into".into()))?;
    let base = store
        .merge_base(&head, theirs)?
        .ok_or_else(|| CoreError::Conflict("the repository's history is unrelated".into()))?;
    let mut files = BTreeMap::new();
    let mut conflicts = vec![];
    let mut took_theirs = false;
    for path in store.changed_paths(Some(&base), theirs)? {
        let b = store.read_at(&base, &path)?;
        let m = store.read_at(&head, &path)?;
        let t = store.read_at(theirs, &path)?;
        let result = match merge3(&path, b.as_deref(), m.as_deref(), t.as_deref()) {
            Merged::Clean(x) => x,
            // Both sides re-sealed the same value (two devices re-sealing for one incoming
            // device change): theirs, not a conflict; who reads it is settled before the push.
            Merged::Conflict { .. } if same_secret(signer, m.as_deref(), t.as_deref()) => {
                took_theirs = true;
                t
            }
            Merged::Conflict { .. } => {
                save_conflict(
                    conflicts_dir,
                    &path,
                    &Saved {
                        base: b,
                        mine: m.clone(),
                        theirs: t.clone(),
                        mine_head: Some(head.clone()),
                        theirs_head: Some(theirs.clone()),
                        ..Saved::default()
                    },
                )?;
                conflicts.push(path.clone());
                t
            }
        };
        if result != m {
            files.insert(path, result);
        }
    }
    v.commit_merge(theirs, &files, signer, "vault: merge")?;
    Ok((conflicts, took_theirs))
}

/// Both are sealed secrets this device opens to the same value.
pub(super) fn same_secret(signer: &dyn Signer, a: Option<&[u8]>, b: Option<&[u8]>) -> bool {
    use secrecy::ExposeSecret;
    let (Some(a), Some(b), Some(id)) = (a, b, signer.age_identity()) else {
        return false;
    };
    match (
        crate::crypto::secrets::open(a, id),
        crate::crypto::secrets::open(b, id),
    ) {
        (Ok(x), Ok(y)) => x.expose_secret() == y.expose_secret(),
        _ => false,
    }
}

/// One conflicted file as kept on this device: each side's bytes (sealed blobs stay sealed),
/// base64, absent when the file did not exist on that side. A saved local version is never
/// replaced: when the file conflicts again after a local re-edit, the previous `mine` moves to
/// `earlier_mine` (newest first, at most [`MAX_EARLIER`]; `earlier_dropped` counts older ones
/// dropped).
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct ConflictFile {
    path: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    base: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    mine: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    theirs: Option<String>,
    /// HEAD and the trusted head merged in when the conflict was saved (absent in older files).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    mine_head: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    theirs_head: Option<String>,
    #[serde(default, skip_serializing_if = "is_zero")]
    earlier_dropped: usize,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    earlier_mine: Vec<Earlier>,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Earlier {
    /// Absent: the local version had deleted the file.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    bytes: Option<String>,
    /// HEAD when this version was the saved one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    head: Option<String>,
}

fn is_zero(n: &usize) -> bool {
    *n == 0
}

/// Earlier local versions kept per conflicted file.
const MAX_EARLIER: usize = 5;

#[derive(Default)]
pub(super) struct Saved {
    pub(super) base: Option<Vec<u8>>,
    pub(super) mine: Option<Vec<u8>>,
    pub(super) theirs: Option<Vec<u8>>,
    pub(super) mine_head: Option<ChangeId>,
    pub(super) theirs_head: Option<ChangeId>,
    pub(super) earlier: Vec<EarlierMine>,
    pub(super) dropped: usize,
}

/// An earlier local version of a conflicted file, kept so a lost local edit can be recovered.
#[derive(Clone, PartialEq, Eq)]
pub(super) struct EarlierMine {
    /// None: that version had deleted the file.
    pub(super) bytes: Option<Vec<u8>>,
    /// HEAD when it was the saved version (None in files kept before heads were).
    pub(super) head: Option<ChangeId>,
}

const B64: data_encoding::Encoding = data_encoding::BASE64;

/// A vault path that can be joined under `conflicts_dir`: plain relative segments only.
pub(super) fn check_rel(path: &str) -> Result<()> {
    let ok = !path.is_empty()
        && !path.contains(['\\', ':'])
        && Path::new(path)
            .components()
            .all(|c| matches!(c, Component::Normal(_)));
    if ok {
        Ok(())
    } else {
        Err(CoreError::InvalidInput(format!("bad vault path {path:?}")))
    }
}

fn conflict_file(dir: &Path, path: &str) -> Result<PathBuf> {
    check_rel(path)?;
    Ok(dir.join(format!("{path}.toml")))
}

pub(super) fn load_conflict(dir: &Path, path: &str) -> Result<Saved> {
    let text = match std::fs::read_to_string(conflict_file(dir, path)?) {
        Ok(t) => t,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            return Err(CoreError::NotFound(format!("no conflict for {path}")))
        }
        Err(e) => return Err(e.into()),
    };
    // Never the parser's text: it quotes the damaged line.
    let f: ConflictFile = toml::from_str(&text)
        .map_err(|_| CoreError::Parse(format!("conflict file for {path} is damaged")))?;
    if f.path != path {
        return Err(CoreError::Parse(format!(
            "conflict file for {path} names another path"
        )));
    }
    let dec = |s: Option<String>| -> Result<Option<Vec<u8>>> {
        s.map(|s| {
            B64.decode(s.as_bytes())
                .map_err(|_| CoreError::Parse(format!("conflict file for {path} is damaged")))
        })
        .transpose()
    };
    // A head only names and times the sides: a malformed one is simply unknown.
    let head = |s: Option<String>| {
        s.filter(|h| h.len() == 40 && h.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f')))
            .map(ChangeId)
    };
    Ok(Saved {
        base: dec(f.base)?,
        mine: dec(f.mine)?,
        theirs: dec(f.theirs)?,
        mine_head: head(f.mine_head),
        theirs_head: head(f.theirs_head),
        earlier: f
            .earlier_mine
            .into_iter()
            .map(|e| {
                Ok(EarlierMine {
                    bytes: dec(e.bytes)?,
                    head: head(e.head),
                })
            })
            .collect::<Result<_>>()?,
        dropped: f.earlier_dropped,
    })
}

/// Save a conflict (mode 0600). An unresolved earlier conflict on the same path keeps every
/// local version it saved: a different `mine` pushes the previous one onto `earlier_mine`.
fn save_conflict(dir: &Path, path: &str, new: &Saved) -> Result<()> {
    let file = conflict_file(dir, path)?;
    let (mut earlier, mut dropped) = match load_conflict(dir, path) {
        Ok(old) => {
            let mut e = old.earlier;
            if old.mine != new.mine {
                e.insert(
                    0,
                    EarlierMine {
                        bytes: old.mine,
                        head: old.mine_head,
                    },
                );
            }
            (e, old.dropped)
        }
        Err(CoreError::NotFound(_)) => (vec![], 0),
        Err(e) => return Err(e),
    };
    while earlier.len() > MAX_EARLIER {
        earlier.pop();
        dropped += 1;
    }
    let enc = |b: &Option<Vec<u8>>| b.as_deref().map(|b| B64.encode(b));
    let f = ConflictFile {
        path: path.to_owned(),
        base: enc(&new.base),
        mine: enc(&new.mine),
        theirs: enc(&new.theirs),
        mine_head: new.mine_head.as_ref().map(|h| h.0.clone()),
        theirs_head: new.theirs_head.as_ref().map(|h| h.0.clone()),
        earlier_dropped: dropped,
        earlier_mine: earlier
            .iter()
            .map(|e| Earlier {
                bytes: enc(&e.bytes),
                head: e.head.as_ref().map(|h| h.0.clone()),
            })
            .collect(),
    };
    let text = toml::to_string(&f).map_err(|e| CoreError::Parse(e.to_string()))?;
    let parent = file
        .parent()
        .ok_or_else(|| CoreError::InvalidInput(format!("bad vault path {path:?}")))?;
    let name = file
        .file_name()
        .ok_or_else(|| CoreError::InvalidInput(format!("bad vault path {path:?}")))?
        .to_string_lossy()
        .into_owned();
    std::fs::create_dir_all(parent)?;
    crate::crypto::replace(parent, &name, text.as_bytes(), |a, b| std::fs::rename(a, b))?;
    Ok(())
}

/// Every conflict kept under `conflicts_dir`, by path, with the fields to choose (none for a
/// whole-file conflict) and the fields that merged on their own.
pub fn pending_conflicts(conflicts_dir: &Path) -> Result<Vec<PendingConflict>> {
    fn walk(root: &Path, rel: &str, out: &mut Vec<String>) -> Result<()> {
        let dir = root.join(rel);
        let entries = match std::fs::read_dir(&dir) {
            Ok(e) => e,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(()),
            Err(e) => return Err(e.into()),
        };
        for e in entries {
            let e = e?;
            let name = e.file_name().to_string_lossy().into_owned();
            let r = if rel.is_empty() {
                name.clone()
            } else {
                format!("{rel}/{name}")
            };
            let t = e.file_type()?;
            if t.is_dir() {
                walk(root, &r, out)?;
            } else if let (true, Some(p)) = (t.is_file(), r.strip_suffix(".toml")) {
                out.push(p.to_owned());
            }
        }
        Ok(())
    }
    let mut paths = vec![];
    walk(conflicts_dir, "", &mut paths)?;
    paths.sort();
    let mut out = vec![];
    for path in paths {
        let s = load_conflict(conflicts_dir, &path)?;
        if let Merged::Conflict { fields, auto, .. } = merge3(
            &path,
            s.base.as_deref(),
            s.mine.as_deref(),
            s.theirs.as_deref(),
        ) {
            out.push(PendingConflict { path, fields, auto });
        }
    }
    Ok(out)
}

/// Why a resolve was refused before anything was written: the field (its key path; empty for the
/// file as a whole) and why, in words.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Refusal {
    pub key: Vec<String>,
    pub message: String,
}

/// What [`resolve_checked`] did.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Resolved {
    /// The resolution, committed as one change.
    Made(ChangeId),
    /// Nothing was written.
    Refused(Refusal),
    /// The conflict changed since it was shown (`seen`): nothing was written; show it again.
    Stale,
}

fn refusal(key: &[String], message: &str) -> Option<Refusal> {
    Some(Refusal {
        key: key.to_vec(),
        message: message.to_owned(),
    })
}

/// The choices' shape against the conflict as it is now: every field chosen once, none chosen
/// that doesn't conflict, no edit (or clearing) of a secret reference, and a whole-file conflict
/// takes exactly mine or theirs.
fn refuse_choices(
    path: &str,
    s: &Saved,
    theirs: Option<&[u8]>,
    choices: &[(Vec<String>, Choice)],
) -> Option<Refusal> {
    let fields = match merge3(path, s.base.as_deref(), s.mine.as_deref(), theirs) {
        Merged::Clean(_) => vec![],
        Merged::Conflict {
            whole_file: true, ..
        } => {
            return match choices {
                [(k, Choice::Mine | Choice::Theirs)] if k.is_empty() => None,
                _ => refusal(&[], "Choose mine or theirs for the whole file"),
            }
        }
        Merged::Conflict { fields, .. } => fields,
    };
    for (i, (k, c)) in choices.iter().enumerate() {
        if !fields.iter().any(|f| f.key_path == *k) || choices[..i].iter().any(|(x, _)| x == k) {
            return refusal(k, "That field has no conflict to resolve");
        }
        let secret = match c {
            Choice::Edit(v) => crate::merge::edit_refused(k, v),
            Choice::Clear => crate::merge::edit_refused(k, &toml::Value::Boolean(false)),
            Choice::Mine | Choice::Theirs => false,
        };
        if secret {
            return refusal(k, "A secret can't be edited here: choose mine or theirs");
        }
    }
    fields
        .iter()
        .find(|f| !choices.iter().any(|(k, _)| *k == f.key_path))
        .and_then(|f| refusal(&f.key_path, "Choose mine, theirs or an edit"))
}

/// The digest of a conflict as shown: this device's version and the file as it is now.
pub(super) fn digest(s: &Saved, theirs: Option<&[u8]>) -> String {
    let mut b = vec![];
    for x in [s.mine.as_deref(), theirs] {
        match x {
            None => b.push(0),
            Some(v) => {
                b.push(1);
                b.extend((v.len() as u64).to_be_bytes());
                b.extend(v);
            }
        }
    }
    crate::verify::sha256_hex(&b)
}

/// The secret references `bytes` holds, as (key path, sealed file).
fn sealed_refs(bytes: &[u8]) -> Vec<(Vec<String>, String)> {
    let Some(t) = std::str::from_utf8(bytes)
        .ok()
        .and_then(|s| s.parse::<toml::Table>().ok())
    else {
        return vec![];
    };
    let mut flat = BTreeMap::new();
    super::review::flatten(&mut vec![], &t, &mut flat);
    flat.into_iter()
        .filter(|(k, _)| super::review::hidden(k))
        .filter_map(|(k, v)| {
            let id: EntityId = v.as_str()?.parse().ok()?;
            Some((k, format!("secrets/{id}.age")))
        })
        .collect()
}

/// The field a write-rule refusal of `p` comes from: the key referencing a restored sealed file,
/// else the edited field, else the first field chosen.
fn refused_key(
    p: &str,
    restored: &BTreeMap<String, Vec<String>>,
    edited: Option<Vec<String>>,
    choices: &[(Vec<String>, Choice)],
) -> Vec<String> {
    restored
        .get(p)
        .cloned()
        .or(edited)
        .or_else(|| choices.first().map(|(k, _)| k.clone()))
        .unwrap_or_default()
}

/// The file `resolve` writes for `choices`, with `theirs` the file as it is now.
pub(super) fn resolved(
    path: &str,
    s: &Saved,
    theirs: Option<Vec<u8>>,
    choices: &[(Vec<String>, Choice)],
) -> Result<Option<Vec<u8>>> {
    let (b, m, t) = (s.base.as_deref(), s.mine.as_deref(), theirs.as_deref());
    Ok(match merge3(path, b, m, t) {
        Merged::Clean(x) => x,
        Merged::Conflict {
            whole_file: true, ..
        } => match choices {
            [(k, Choice::Mine)] if k.is_empty() => s.mine.clone(),
            [(k, Choice::Theirs)] if k.is_empty() => theirs,
            _ => {
                return Err(CoreError::InvalidInput(format!(
                    "{path} conflicts as a whole file: choose mine or theirs"
                )))
            }
        },
        Merged::Conflict { .. } => Some(apply_resolution(path, b, m, t, choices)?),
    })
}

/// Resolve the conflict on `path` and commit the result as a normal change. Theirs is the file as
/// it is now (the team's version, kept in sync since). A field conflict takes `choices` per key
/// path; a whole-file conflict takes one choice, `Mine` or `Theirs`, at the empty key path. The
/// saved conflict is removed once the change is made.
pub fn resolve(
    v: &mut Vault,
    conflicts_dir: &Path,
    path: &str,
    choices: &[(Vec<String>, Choice)],
) -> Result<ChangeId> {
    match resolve_checked(v, conflicts_dir, path, choices, None)? {
        Resolved::Made(id) => Ok(id),
        Resolved::Stale => Err(CoreError::Conflict(
            "this conflict changed since it was shown".into(),
        )),
        Resolved::Refused(r) => Err(CoreError::InvalidInput(format!(
            "{}: {}",
            if r.key.is_empty() {
                path.to_owned()
            } else {
                r.key.join(".")
            },
            r.message
        ))),
    }
}

/// [`resolve`], with every refusal before the commit given as data:
/// - `seen` (the digest the conflict was shown with): a conflict that changed since is
///   `Conflict`, nothing written;
/// - the choices' shape (every field once, no edit of a secret, mine or theirs for a whole file);
/// - every secret reference the result holds must have its sealed file: one the merge left
///   missing (the other side deleted it with its host) is restored from the side that has it and
///   committed with the file, so it is re-sealed for today's readers; one neither side has is
///   refused;
/// - peers must accept this device writing the result (M3-R7).
pub fn resolve_checked(
    v: &mut Vault,
    conflicts_dir: &Path,
    path: &str,
    choices: &[(Vec<String>, Choice)],
    seen: Option<&str>,
) -> Result<Resolved> {
    let s = load_conflict(conflicts_dir, path)?;
    let theirs = Tree::read(&*v, path)?;
    if seen.is_some_and(|seen| digest(&s, theirs.as_deref()) != seen) {
        return Ok(Resolved::Stale);
    }
    if let Some(r) = refuse_choices(path, &s, theirs.as_deref(), choices) {
        return Ok(Resolved::Refused(r));
    }
    let edited: Option<Vec<String>> = choices
        .iter()
        .find(|(_, c)| matches!(c, Choice::Edit(_) | Choice::Clear))
        .map(|(k, _)| k.clone());
    let bytes = resolved(path, &s, theirs, choices)?;
    let mut files = BTreeMap::from([(path.to_owned(), bytes.clone())]);
    // The key that references each sealed file brought back.
    let mut restored: BTreeMap<String, Vec<String>> = BTreeMap::new();
    let st = v
        .store()
        .ok_or_else(|| CoreError::InvalidInput("this vault has no history".into()))?;
    for (key, rel) in bytes.as_deref().map(sealed_refs).unwrap_or_default() {
        if files.contains_key(&rel) || Tree::read(&*v, &rel)?.is_some() {
            continue;
        }
        // Only from a side that itself held this reference, at this key, with its sealed file:
        // a reference that merged in from the other side must never be restored from this
        // device's history (it would be re-sealed for whoever reads this file now).
        let r = (key.clone(), rel.clone());
        let held = |file: Option<Vec<u8>>| file.is_some_and(|b| sealed_refs(&b).contains(&r));
        let at = |h: &ChangeId, p: &str| st.read_at(h, p).ok().flatten();
        let from_mine = s.mine_head.as_ref().filter(|_| held(s.mine.clone()));
        let from_theirs = s.theirs_head.as_ref().filter(|h| held(at(h, path)));
        match [from_mine, from_theirs]
            .into_iter()
            .flatten()
            .find_map(|h| at(h, &rel))
        {
            Some(blob) => {
                files.insert(rel.clone(), Some(blob));
                restored.insert(rel, key);
            }
            None => {
                return Ok(Resolved::Refused(Refusal {
                    key,
                    message:
                        "This password's sealed value is gone; choose the other side or remove it"
                            .into(),
                }))
            }
        }
    }
    if let Some(p) = v.refused_write(&files)? {
        // The field it comes from: a restored sealed file's reference, else the edit, else the
        // first field chosen.
        let key = refused_key(&p, &restored, edited, choices);
        return Ok(Resolved::Refused(Refusal {
            key,
            message: format!("The team wouldn't accept this: you can't change {p} this way"),
        }));
    }
    let id = match v.put_files(&files, &format!("conflict: resolve {path}")) {
        Ok(id) => id,
        // Re-sealing a restored value failed (this device can't open it, or can't seal it for
        // today's readers): nothing was written; say why on that field.
        Err(e @ (CoreError::Conflict(_) | CoreError::Crypto(_))) if !restored.is_empty() => {
            return Ok(Resolved::Refused(Refusal {
                key: restored.into_values().next().unwrap_or_default(),
                message: format!("This password's sealed value can't be brought back: {e}"),
            }))
        }
        Err(e) => return Err(e),
    };
    let file = conflict_file(conflicts_dir, path)?;
    std::fs::remove_file(&file)?;
    // Best effort: empty folders left by the removed file.
    let mut dir = file.parent();
    while let Some(d) = dir.filter(|d| *d != conflicts_dir) {
        if std::fs::remove_dir(d).is_err() {
            break;
        }
        dir = d.parent();
    }
    Ok(Resolved::Made(id))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Two devices re-sealing one secret for the same device change merge without a conflict:
    /// same value (theirs taken); a different value stays a conflict.
    #[test]
    fn same_secret_is_judged_by_value() {
        let d = tempfile::tempdir().unwrap();
        let (ks, _) = crate::crypto::KeyStore::create_with_work_factor(
            d.path(),
            &secrecy::SecretString::from("p"),
            "laptop",
            1,
        )
        .unwrap();
        let other = age::x25519::Identity::generate().to_public();
        let seal = |v: &str, to: &[age::x25519::Recipient]| {
            crate::crypto::secrets::seal(&secrecy::SecretSlice::from(v.as_bytes().to_vec()), to)
                .unwrap()
        };
        let me = ks.device_recipient();
        let a = seal("pw", std::slice::from_ref(&me));
        let b = seal("pw", &[me.clone(), other]);
        let c = seal("other", std::slice::from_ref(&me));
        assert!(same_secret(&ks, Some(&a), Some(&b)));
        assert!(!same_secret(&ks, Some(&a), Some(&c)));
        assert!(!same_secret(&ks, Some(&a), None));
        let stranger = seal("pw", &[age::x25519::Identity::generate().to_public()]);
        assert!(!same_secret(&ks, Some(&a), Some(&stranger)));
    }

    #[test]
    fn conflict_paths_stay_under_the_conflicts_dir() {
        for bad in ["", "../x", "/etc/passwd", "a/../../b", "a\\b", "c:x", "./a"] {
            assert!(check_rel(bad).is_err(), "{bad:?}");
        }
        assert!(check_rel("hosts/prod/db-1.toml").is_ok());
    }

    #[test]
    fn earlier_local_versions_are_bounded_and_the_drop_is_noted() {
        let d = tempfile::tempdir().unwrap();
        let p = "hosts/db.toml";
        for i in 0..8u8 {
            let s = Saved {
                mine: Some(vec![b'0' + i]),
                theirs: Some(b"t".to_vec()),
                ..Saved::default()
            };
            save_conflict(d.path(), p, &s).unwrap();
        }
        let s = load_conflict(d.path(), p).unwrap();
        assert_eq!(s.mine, Some(b"7".to_vec()));
        let want: Vec<_> = (2..7u8).rev().map(|i| Some(vec![b'0' + i])).collect();
        let got: Vec<_> = s.earlier.iter().map(|e| e.bytes.clone()).collect();
        assert_eq!(got, want, "newest first, at most five");
        assert_eq!(s.dropped, 2);
    }

    /// Each earlier local version keeps the head it was saved at (for its time in the flyover),
    /// newest first, at most five, with the drop counted; a file from before heads were kept
    /// still loads.
    /// M-a: a refused restored sealed file is named by the key that references it.
    #[test]
    fn a_refused_restored_sealed_file_names_its_key() {
        let k = |s: &str| vec![s.to_string()];
        let restored = BTreeMap::from([("secrets/x.age".to_string(), k("pw"))]);
        let choices = [(k("hostname"), Choice::Mine)];
        assert_eq!(
            refused_key("secrets/x.age", &restored, Some(k("jump")), &choices),
            k("pw")
        );
        assert_eq!(
            refused_key("hosts/h.toml", &restored, Some(k("jump")), &choices),
            k("jump")
        );
        assert_eq!(
            refused_key("hosts/h.toml", &restored, None, &choices),
            k("hostname")
        );
    }

    #[test]
    fn earlier_mine_exposed_and_bounded() {
        let d = tempfile::tempdir().unwrap();
        let p = "hosts/db.toml";
        let head = |i: u8| ChangeId(format!("{i:040}"));
        for i in 0..8u8 {
            let s = Saved {
                mine: Some(vec![b'0' + i]),
                theirs: Some(b"t".to_vec()),
                mine_head: Some(head(i)),
                theirs_head: Some(head(9)),
                ..Saved::default()
            };
            save_conflict(d.path(), p, &s).unwrap();
        }
        let s = load_conflict(d.path(), p).unwrap();
        assert_eq!(s.mine_head, Some(head(7)));
        assert_eq!(s.theirs_head, Some(head(9)));
        let got: Vec<_> = s
            .earlier
            .iter()
            .map(|e| (e.bytes.clone(), e.head.clone()))
            .collect();
        let want: Vec<_> = (2..7u8)
            .rev()
            .map(|i| (Some(vec![b'0' + i]), Some(head(i))))
            .collect();
        assert_eq!(got, want, "newest first, at most five, each with its head");
        assert_eq!(s.dropped, 2);
        let old = "path = \"hosts/db.toml\"\nmine = \"MQ==\"\n[[earlier_mine]]\nbytes = \"MA==\"\n";
        std::fs::write(d.path().join("hosts/db.toml.toml"), old).unwrap();
        let s = load_conflict(d.path(), p).unwrap();
        assert_eq!((s.mine_head, s.earlier[0].head.clone()), (None, None));
    }
}
