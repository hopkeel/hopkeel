//! The device-local trust state and how the trusted head moves (M3-R5, M3-R8, M3-R11).

use std::cell::RefCell;
use std::collections::{BTreeSet, HashMap, HashSet};
use std::path::Path;
use std::rc::Rc;

use serde::{Deserialize, Serialize};
use ssh_key::HashAlg;

use super::{is_change_id, name_of, At, Judge, Reason, Verdict};
use crate::change::{extract, Kind};
use crate::model::EntityId;
use crate::policy::{Policy, Role};
use crate::store::{ChangeId, VaultStore};
use crate::{CoreError, Result};

/// What this device trusts in one vault. Never committed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TrustState {
    pub vault: EntityId,
    pub trusted_head: Option<ChangeId>,
    /// Changes this user accepted although they did not verify.
    pub accepted: BTreeSet<ChangeId>,
    /// `SHA256:` fingerprints of the admin device keys trusted on first use.
    pub admins: Vec<String>,
    /// Trusted changes to `.hopkeel/` seen but not yet contained by the head (they were on
    /// sibling branches not yet joined by a trusted change). A tip that does not descend from all
    /// of them is a rewritten history.
    pub pending_policy: Vec<ChangeId>,
    /// A team vault: trust only what verifies. `accepted` and endorse changes vouch for nothing
    /// (owner, 2026-11-23: a team vault reviews nothing). Device-local, never saved: the caller
    /// sets it for every team vault.
    pub no_review: bool,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct TrustFile {
    vault: EntityId,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    trusted_head: Option<String>,
    #[serde(default)]
    accepted: Vec<String>,
    #[serde(default)]
    admins: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pending_policy: Vec<String>,
}

fn change_id(s: String) -> Result<ChangeId> {
    if is_change_id(&s) {
        Ok(ChangeId(s))
    } else {
        Err(CoreError::Parse(
            "trust state holds an invalid change id".into(),
        ))
    }
}

impl TrustState {
    /// Nothing trusted yet.
    pub fn new(vault: EntityId) -> Self {
        TrustState {
            vault,
            trusted_head: None,
            accepted: BTreeSet::new(),
            admins: vec![],
            pending_policy: vec![],
            no_review: false,
        }
    }

    fn file_name(vault: EntityId) -> String {
        format!("{vault}.toml")
    }

    /// `<dir>/<vault>.toml`; a missing file is a fresh state. A file that does not parse, or
    /// belongs to another vault, is `CoreError::Parse`: trust is never silently reset.
    pub fn load(dir: &Path, vault: EntityId) -> Result<Self> {
        let text = match std::fs::read_to_string(dir.join(Self::file_name(vault))) {
            Ok(t) => t,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Self::new(vault)),
            Err(e) => return Err(e.into()),
        };
        let f: TrustFile = toml::from_str(&text)?;
        if f.vault != vault {
            return Err(CoreError::Parse("trust state is for another vault".into()));
        }
        Ok(TrustState {
            vault,
            trusted_head: f.trusted_head.map(change_id).transpose()?,
            accepted: f
                .accepted
                .into_iter()
                .map(change_id)
                .collect::<Result<_>>()?,
            admins: f.admins,
            pending_policy: f
                .pending_policy
                .into_iter()
                .map(change_id)
                .collect::<Result<_>>()?,
            no_review: false,
        })
    }

    /// Atomically replaces `<dir>/<vault>.toml` (mode 0600 on unix), creating `dir`.
    pub fn save(&self, dir: &Path) -> Result<()> {
        let f = TrustFile {
            vault: self.vault,
            trusted_head: self.trusted_head.as_ref().map(|c| c.0.clone()),
            accepted: self.accepted.iter().map(|c| c.0.clone()).collect(),
            admins: self.admins.clone(),
            pending_policy: self.pending_policy.iter().map(|c| c.0.clone()).collect(),
        };
        let text = toml::to_string(&f).map_err(|e| CoreError::Parse(e.to_string()))?;
        std::fs::create_dir_all(dir)?;
        crate::crypto::replace(
            dir,
            &Self::file_name(self.vault),
            text.as_bytes(),
            |a, b| std::fs::rename(a, b),
        )?;
        Ok(())
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Advance {
    pub new_head: Option<ChangeId>,
    /// Newly trusted by verification (an endorsed change counts), oldest first. Includes trusted
    /// changes the head does not contain (on a sibling branch it could not move onto).
    pub verified: Vec<ChangeId>,
    /// Not trusted, oldest first. Accepted changes that became trusted are in neither list.
    pub unverified: Vec<(ChangeId, Reason)>,
    /// The tip does not descend from the trusted head, or drops a change in `pending_policy`:
    /// nothing was applied (M3-R11).
    pub rewritten: bool,
}

/// Accept `id` on this device only: it becomes trusted once its parents are.
pub fn accept(trust: &mut TrustState, id: &ChangeId) {
    trust.accepted.insert(id.clone());
}

/// `target` and the changes not trusted here that it builds on, oldest first, as judged against
/// `tip` (the last fetch). `NotFound` when `target` isn't waiting for review there.
fn waiting_up_to(
    store: &dyn VaultStore,
    trust: &TrustState,
    tip: &ChangeId,
    target: &ChangeId,
) -> Result<Vec<ChangeId>> {
    let a = advance(store, &mut trust.clone(), tip)?;
    if a.rewritten || !a.unverified.iter().any(|(c, _)| c == target) {
        return Err(CoreError::NotFound(
            "that change isn't waiting for review".into(),
        ));
    }
    let mut out = Vec::new();
    for (c, _) in a.unverified {
        if &c == target || store.is_ancestor(&c, target)? {
            out.push(c);
        }
    }
    Ok(out)
}

/// Accept up to `target` (Sync center): `target` and every change it builds on that is still not
/// trusted, in one step, so nothing is ever accepted out of order. Returns them, oldest first.
/// Those that become trusted through an accepted parent are accepted all the same (harmless).
pub fn accept_up_to(
    store: &dyn VaultStore,
    trust: &mut TrustState,
    tip: &ChangeId,
    target: &ChangeId,
) -> Result<Vec<ChangeId>> {
    let ids = waiting_up_to(store, trust, tip, target)?;
    for c in &ids {
        accept(trust, c);
    }
    Ok(ids)
}

/// Accept all (Sync center): every change waiting for review against `tip`, every branch, in one
/// step. Returns them, oldest first; `NotFound` when nothing waits.
pub fn accept_all(
    store: &dyn VaultStore,
    trust: &mut TrustState,
    tip: &ChangeId,
) -> Result<Vec<ChangeId>> {
    let a = advance(store, &mut trust.clone(), tip)?;
    if a.rewritten || a.unverified.is_empty() {
        return Err(CoreError::NotFound("nothing is waiting for review".into()));
    }
    let ids: Vec<ChangeId> = a.unverified.into_iter().map(|(c, _)| c).collect();
    for c in &ids {
        accept(trust, c);
    }
    Ok(ids)
}

/// Accept `target` alone, refused while a change it builds on still waits for review.
pub fn accept_one(
    store: &dyn VaultStore,
    trust: &mut TrustState,
    tip: &ChangeId,
    target: &ChangeId,
) -> Result<()> {
    if waiting_up_to(store, trust, tip, target)?.len() > 1 {
        return Err(CoreError::Forbidden(
            "Accept the earlier changes first.".into(),
        ));
    }
    accept(trust, target);
    Ok(())
}

/// One `advance` pass: the trusted set over `range(trusted_head, tip)`.
struct Walk<'a> {
    store: &'a dyn VaultStore,
    h0: Option<ChangeId>,
    in_range: HashSet<ChangeId>,
    trusted: RefCell<HashSet<ChangeId>>,
    policies: RefCell<HashMap<ChangeId, Rc<Policy>>>,
}

impl Walk<'_> {
    /// With a head, everything outside the range is its ancestor; without one, nothing is
    /// trusted until a pinned genesis anchor makes its own history trusted.
    fn is_trusted(&self, c: &ChangeId) -> bool {
        self.trusted.borrow().contains(c) || (self.h0.is_some() && !self.in_range.contains(c))
    }

    fn policy(&self, c: &ChangeId) -> Result<Rc<Policy>> {
        if let Some(p) = self.policies.borrow().get(c) {
            return Ok(p.clone());
        }
        let p = Rc::new(Policy::load(&At {
            store: self.store,
            at: Some(c),
        })?);
        self.policies.borrow_mut().insert(c.clone(), p.clone());
        Ok(p)
    }

    /// The policy at `c`'s nearest trusted ancestor-or-self, along first parents; the empty
    /// policy when there is none.
    fn policy_at(&self, c: &ChangeId) -> Result<Rc<Policy>> {
        let mut cur = c.clone();
        loop {
            if self.is_trusted(&cur) {
                return self.policy(&cur);
            }
            match self.store.parents(&cur)?.into_iter().next() {
                Some(p) => cur = p,
                None => return Ok(Rc::new(Policy::default())),
            }
        }
    }
}

/// Walks `range(trusted_head, tip)` oldest first, to a fixpoint: a change becomes trusted when
/// it verifies, is accepted, or a verified endorse names it, and all its parents are trusted. Each
/// non-anchor change must also pass under the policy at the current head (else
/// `AccessChangedSince`). Without a head, only a genesis anchor signed by a device in
/// `trust.admins` starts trust, and only its ancestors count as unchecked history. The new head is
/// the newest trusted change that descends from the old one. Updates `trust.trusted_head`.
pub fn advance(store: &dyn VaultStore, trust: &mut TrustState, tip: &ChangeId) -> Result<Advance> {
    advance_marked(store, trust, tip, HashMap::new())
}

/// `advance`, with `marked` held untrusted for their reasons before anything is judged: they are
/// never judged, so their files are never read (an admin's removal past an oversized change,
/// review I6). A change beside them still verifies.
pub(crate) fn advance_marked(
    store: &dyn VaultStore,
    trust: &mut TrustState,
    tip: &ChangeId,
    marked: HashMap<ChangeId, Reason>,
) -> Result<Advance> {
    let h0 = trust.trusted_head.clone();
    let mut kept = true;
    for p in &trust.pending_policy {
        kept &= match store.is_ancestor(p, tip) {
            Err(CoreError::NotFound(_)) => false,
            r => r?,
        };
    }
    if let Some(h) = &h0 {
        if !kept || !store.is_ancestor(h, tip)? {
            return Ok(Advance {
                new_head: h0,
                rewritten: true,
                ..Advance::default()
            });
        }
    }
    let range = store.range(h0.as_ref(), tip)?;
    let mut descends = vec![];
    for c in &range {
        descends.push(match &h0 {
            Some(h) => store.is_ancestor(h, c)?,
            None => true,
        });
    }
    let walk = Walk {
        store,
        h0: h0.clone(),
        in_range: range.iter().cloned().collect(),
        trusted: RefCell::default(),
        policies: RefCell::default(),
    };
    let judge = Judge::new(store, Some(trust.vault));
    // Changes held back for this pass, rerunning from scratch each time one is added: side
    // changes a merge in range shows to be stale against the other side (revocation wins, in any
    // walk order), and endorses whose verdict lapsed once more history became trusted.
    let mut demoted: HashMap<ChangeId, Reason> = marked;
    // Endorses judged Verified at some point of this advance: only these ever vouched.
    let mut vouched: HashSet<ChangeId> = HashSet::new();
    let (endorsed, verdicts) = loop {
        walk.trusted.borrow_mut().clear();
        let (endorsed, verdicts) = fixpoint(
            &walk,
            &judge,
            trust,
            &range,
            &descends,
            &demoted,
            &mut vouched,
        )?;
        let mut more = false;
        let is_trusted = |x: &ChangeId| walk.is_trusted(x);
        let policy_at = |x: &ChangeId| walk.policy_at(x);
        for c in &range {
            if let [p1, p2] = store.parents(c)?.as_slice() {
                if !(walk.is_trusted(p1) && walk.is_trusted(p2)) {
                    continue;
                }
                for (x, r) in judge.side_failures(p1, p2, &policy_at, &is_trusted, false)? {
                    if walk.in_range.contains(&x) && !demoted.contains_key(&x) {
                        demoted.insert(x, r);
                        more = true;
                    }
                }
            }
        }
        // Endorse trust only from endorses whose verdict is Verified now: one judged Verified
        // earlier in the fixpoint (so it vouched for U) and Unverified once more history became
        // trusted is held back, and the pass reruns without what it vouched for.
        for e in &range {
            let Some(u) = endorsed_by(store, e)? else {
                continue;
            };
            if let Some(Verdict::Unverified(r)) = verdicts.get(e) {
                if endorsed.contains(&u) && vouched.contains(e) && !demoted.contains_key(e) {
                    demoted.insert(e.clone(), r.clone());
                    more = true;
                }
            }
        }
        if !more {
            break (endorsed, verdicts);
        }
    };
    // Invariants of the head: (1) it descends from every trusted change since the old head that
    // changes a `.hopkeel/` path, so a revocation is never left behind on a side branch; when no
    // trusted change does, it stays on their newest trusted common ancestor, and they are kept in
    // `pending_policy` until a head contains them (a tip dropping one is rewritten). (2) Endorse trust comes
    // only from endorses whose verdict is Verified in the final pass (lapsed ones are demoted).
    let mut trusted_desc = vec![];
    let mut policy = vec![];
    for (i, c) in range.iter().enumerate() {
        if descends[i] && walk.is_trusted(c) {
            trusted_desc.push(i);
            // Against every parent on the head's line (the old head or its descendants): a merge
            // carrying one such side's policy change is not one, but one bringing in a policy
            // change forked before the old head is.
            let all = store.parents(c)?;
            let mut ps = vec![];
            for q in &all {
                if h0.as_ref().map_or(Ok(true), |h| store.is_ancestor(h, q))? {
                    ps.push(q.clone());
                }
            }
            if ps.is_empty() {
                ps = all;
            }
            let mut every = true;
            for q in ps.iter().map(Some).chain(ps.is_empty().then_some(None)) {
                every &= store
                    .changed_paths(q, c)?
                    .iter()
                    .any(|p| super::is_policy_path(p));
            }
            if every {
                policy.push(i);
            }
        }
    }
    let mut head = None;
    for &i in trusted_desc.iter().rev() {
        let mut ok = true;
        for &p in &policy {
            ok &= store.is_ancestor(&range[p], &range[i])?;
        }
        if ok {
            head = Some(i);
            break;
        }
    }
    // None contains them all: stay on the newest trusted common ancestor of them all (at worst
    // the old head), so every one stays in range for later passes.
    if head.is_none() {
        'next: for &i in trusted_desc.iter().rev() {
            for &p in &policy {
                if !store.is_ancestor(&range[i], &range[p])? {
                    continue 'next;
                }
            }
            head = Some(i);
            break;
        }
    }
    let mut out = Advance {
        new_head: head.map(|i| range[i].clone()).or(h0),
        ..Advance::default()
    };
    // Pending: policy changes the new head does not hold, plus the endorse each one trusted only
    // by endorsement relies on (a tip dropping it is rewritten). One demoted in this pass, or
    // untrusted because its endorse was, binds nothing; an endorse binds only while its change does.
    let mut pending: Vec<ChangeId> = trust.pending_policy.clone();
    pending.extend(policy.iter().map(|&i| range[i].clone()));
    let mut endorses: HashMap<ChangeId, Vec<ChangeId>> = HashMap::new();
    for e in &range {
        if let Some(u) = endorsed_by(store, e)? {
            endorses.entry(u).or_default().push(e.clone());
        }
    }
    let of = |p: &ChangeId| endorses.get(p).map_or(&[][..], Vec::as_slice);
    // A pending policy change still in range that lost its trust without being demoted here (its
    // support, such as an endorse of an ancestor on a sibling line, was left out of this tip) is
    // a rewritten history: it must keep binding, so the head holds and nothing is applied
    // (M3-R8, M3-R11). One whose binding endorse (already pending, so it vouched for it before)
    // is demoted in this pass lapsed honestly: it counts as demoted and is pruned below.
    for p in &trust.pending_policy {
        let mut lapsed = demoted.contains_key(p);
        for b in &trust.pending_policy {
            if demoted.contains_key(b) && binding_endorse(store, b)?.as_ref() == Some(p) {
                lapsed = true;
            }
        }
        if walk.in_range.contains(p) && !walk.is_trusted(p) && !lapsed {
            return Ok(Advance {
                new_head: trust.trusted_head.clone(),
                rewritten: true,
                ..Advance::default()
            });
        }
    }
    let mut still: Vec<ChangeId> = vec![];
    for p in &pending {
        // An endorse entry is a binding (below).
        if binding_endorse(store, p)?.is_some() {
            continue;
        }
        let held = match &out.new_head {
            Some(h) => store.is_ancestor(p, h)?,
            None => false,
        };
        let dropped = demoted.contains_key(p)
            || !walk.is_trusted(p) && of(p).iter().any(|e| demoted.contains_key(e));
        if !held && !dropped && !still.contains(p) {
            still.push(p.clone());
        }
    }
    let mut binds = vec![];
    for p in &pending {
        if let Some(u) = binding_endorse(store, p)? {
            if still.contains(&u) && !demoted.contains_key(p) && !binds.contains(p) {
                binds.push(p.clone());
            }
        }
    }
    for u in &still {
        let by_endorse = walk.is_trusted(u)
            && endorsed.contains(u)
            && !trust.accepted.contains(u)
            && !matches!(verdicts.get(u), Some(Verdict::Verified { .. }))
            && !of(u).iter().any(|e| binds.contains(e));
        if by_endorse {
            let e = of(u).iter().find(|e| {
                !demoted.contains_key(*e)
                    && matches!(verdicts.get(*e), Some(Verdict::Verified { .. }))
            });
            if let Some(e) = e {
                binds.push(e.clone());
            }
        }
    }
    still.extend(binds);
    trust.pending_policy = still;
    for c in &range {
        let v = verdicts.get(c);
        if walk.is_trusted(c) {
            // History made trusted by its anchor, and changes trusted only by acceptance, are not listed.
            if matches!(v, Some(Verdict::Verified { .. })) || endorsed.contains(c) {
                out.verified.push(c.clone());
            }
        } else {
            let r = match v {
                Some(Verdict::Unverified(r)) => r.clone(),
                _ => Reason::UntrustedParent,
            };
            out.unverified.push((c.clone(), r));
        }
    }
    trust.trusted_head = out.new_head.clone();
    Ok(out)
}

/// Why an endorse `e` (signed, naming `u`) would not verify for the rest of the team, or None
/// when it would: the endorse rule (M3-R8, [`Judge::endorse_check`]) judged as `advance` judges
/// it, at U's nearest trusted ancestor and again under the head's policy (revocation wins).
///
/// It is judged as the team sees this history, not as this device does: changes this device only
/// accepted are untrusted, the head is the newest trusted head that holds none of them, and what
/// is trusted beyond it is what `advance` verifies over `tips` (this device's local branch, with
/// its own endorses still to push, and the last fetch). So endorsing a forge merge's branch commit
/// first lets the merge itself be endorsed next. Nothing is written.
pub fn endorse_refusal(
    store: &dyn VaultStore,
    trust: &TrustState,
    u: &ChangeId,
    e: &crate::change::Signed,
    tips: &[ChangeId],
) -> Result<Option<Reason>> {
    let m = &e.manifest;
    if m.kind != Kind::Endorse
        || m.endorses.as_deref() != Some(u.0.as_str())
        || m.vault != trust.vault
    {
        return Ok(Some(Reason::ManifestMismatch));
    }
    let Some(mut h0) = trust.trusted_head.clone() else {
        return Ok(Some(Reason::UntrustedParent));
    };
    // The team's head: step back past anything only this device accepted.
    'back: loop {
        for a in &trust.accepted {
            if store.is_ancestor(a, &h0).unwrap_or(false) {
                match store.parents(&h0)?.into_iter().next() {
                    Some(p) => {
                        h0 = p;
                        continue 'back;
                    }
                    None => return Ok(Some(Reason::UntrustedParent)),
                }
            }
        }
        break;
    }
    let mut team = trust.clone();
    team.accepted.clear();
    team.trusted_head = Some(h0.clone());
    let mut verified: HashSet<ChangeId> = HashSet::new();
    for t in tips {
        if !store.is_ancestor(&h0, t)? {
            continue;
        }
        let a = advance(store, &mut team.clone(), t)?;
        if !a.rewritten {
            verified.extend(a.verified);
        }
    }
    let mut in_range: HashSet<ChangeId> = store.range(Some(&h0), u)?.into_iter().collect();
    in_range.extend(trust.accepted.iter().cloned());
    let walk = Walk {
        store,
        h0: Some(h0.clone()),
        in_range,
        trusted: RefCell::new(verified),
        policies: RefCell::default(),
    };
    let judge = Judge::new(store, Some(trust.vault));
    let is_trusted = |x: &ChangeId| walk.is_trusted(x);
    if let Err(r) = judge.endorse_check(e, u, &|x| walk.policy_at(x), &is_trusted, true)? {
        return Ok(Some(r));
    }
    let hp = walk.policy(&h0)?;
    if judge
        .endorse_check(e, u, &|_| Ok(hp.clone()), &is_trusted, false)?
        .is_err()
    {
        return Ok(Some(Reason::AccessChangedSince {
            person: name_of(&hp, m.person),
        }));
    }
    // U becomes trusted for the team only with every parent trusted: one only this device
    // accepted (and nobody endorsed) would leave the endorse vouching for nothing.
    for p in store.parents(u)? {
        if !is_trusted(&p) {
            return Ok(Some(Reason::UntrustedParent));
        }
    }
    Ok(None)
}

/// Who signed a change the verifier vouches for in its own right, as the team sees it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SignedBy {
    /// The member's id: compare people by this, never by name.
    pub id: EntityId,
    pub person: String,
    pub device: String,
}

/// The history as the team sees it, for naming signers: this device's trusted head stepped back
/// past anything only it accepted, and what `advance` (with no acceptances) verifies beyond that.
/// Built once per listing; [`TeamView::signer`] then judges one change at a time.
pub struct TeamView {
    trust: TrustState,
    /// The team's head; None when nothing is trusted for the team (or the view couldn't be
    /// built): then no one is named.
    h0: Option<ChangeId>,
    /// Trusted for the team beyond `h0` (verified, or vouched for by an endorse).
    verified: HashSet<ChangeId>,
    /// `range(h0, trusted_head)` plus this device's accepted changes: not team-trusted unless in
    /// `verified`.
    beyond: HashSet<ChangeId>,
}

impl TeamView {
    /// Never fails: a history it can't read names no one (the summaries still list).
    pub fn new(store: &dyn VaultStore, trust: &TrustState) -> Self {
        Self::build(store, trust).unwrap_or_else(|_| TeamView {
            trust: trust.clone(),
            h0: None,
            verified: HashSet::new(),
            beyond: HashSet::new(),
        })
    }

    fn build(store: &dyn VaultStore, trust: &TrustState) -> Result<Self> {
        let mut h0 = trust.trusted_head.clone();
        // The team's head: step back past anything only this device accepted (as `endorse_refusal`).
        'back: while let Some(h) = h0.clone() {
            for a in &trust.accepted {
                if store.is_ancestor(a, &h).unwrap_or(false) {
                    h0 = store.parents(&h)?.into_iter().next();
                    continue 'back;
                }
            }
            break;
        }
        let mut verified = HashSet::new();
        let mut beyond: HashSet<ChangeId> = trust.accepted.iter().cloned().collect();
        if let Some(h) = &h0 {
            if let Some(t) = &trust.trusted_head {
                beyond.extend(store.range(Some(h), t)?);
            }
            let mut team = trust.clone();
            team.accepted.clear();
            team.trusted_head = Some(h.clone());
            let tips = [
                trust.trusted_head.clone(),
                store.get_ref(crate::sync::INCOMING)?,
            ];
            for t in tips.iter().flatten() {
                if store.is_ancestor(h, t)? {
                    let a = advance(store, &mut team.clone(), t)?;
                    if !a.rewritten {
                        verified.extend(a.verified);
                    }
                }
            }
        }
        Ok(TeamView {
            trust: trust.clone(),
            h0,
            verified,
            beyond,
        })
    }

    /// Change `id` judged in its own right as `advance` judges it for the team ([`judge_one`]
    /// over the team's walk, without the current head's AccessChangedSince check; an anchor only
    /// as this vault's genesis on the team's line, [`pinned`] to the admins trusted on first
    /// use). The signer when it verifies, else why not. A change trusted here only because it was
    /// accepted or endorsed may carry a forged manifest naming anyone: never name a manifest's
    /// person without this.
    /// The policy at the team's head, for naming what the whole team trusts (never this device's
    /// accepted-only changes); None when nothing is trusted for the team.
    pub fn team_policy(&self, store: &dyn VaultStore) -> Result<Option<Policy>> {
        self.h0
            .as_ref()
            .map(|h| Policy::load(&At { store, at: Some(h) }))
            .transpose()
    }

    pub fn signer(
        &self,
        store: &dyn VaultStore,
        id: &ChangeId,
    ) -> Result<std::result::Result<SignedBy, Reason>> {
        let Some(h0) = &self.h0 else {
            return Ok(Err(Reason::UntrustedParent));
        };
        let mut in_range = self.beyond.clone();
        in_range.extend(store.range(Some(h0), id)?);
        let walk = Walk {
            store,
            h0: Some(h0.clone()),
            in_range,
            trusted: RefCell::new(self.verified.clone()),
            policies: RefCell::default(),
        };
        let judge = Judge::new(store, Some(self.trust.vault));
        let Some(Ok(signed)) = extract(&store.message(id)?) else {
            return Ok(Err(Reason::NoManifest));
        };
        let anchor = signed.manifest.kind == Kind::Anchor;
        let v = if anchor {
            // `judge_one` refuses any anchor once a head exists; the one that started this
            // vault's trust is on the team's line (its verdict holds it to its history's first
            // signed change) and pinned.
            let is_trusted = |x: &ChangeId| walk.is_trusted(x);
            match judge.verdict(id, &|x| walk.policy_at(x), &is_trusted, true)? {
                Verdict::Verified { person, device }
                    if store.is_ancestor(id, h0)?
                        && pinned(store, id, person, device, &self.trust.admins)? =>
                {
                    Verdict::Verified { person, device }
                }
                Verdict::Verified { .. } => Verdict::Unverified(Reason::BadAnchor),
                v => v,
            }
        } else {
            judge_one(&walk, &judge, &self.trust, id, None)?
        };
        let Verdict::Verified { person, device } = v else {
            return Ok(match v {
                Verdict::Unverified(r) => Err(r),
                Verdict::Verified { .. } => Err(Reason::ManifestMismatch),
            });
        };
        let policy = if anchor {
            Rc::new(Policy::load(&At {
                store,
                at: Some(id),
            })?)
        } else {
            match store.parents(id)?.first() {
                Some(p) => walk.policy_at(p)?,
                None => return Ok(Err(Reason::BadAnchor)),
            }
        };
        Ok(match policy.member(person) {
            Some(m) => Ok(SignedBy {
                id: m.id,
                person: m.name.clone(),
                device: m
                    .devices
                    .iter()
                    .find(|d| d.id == device)
                    .map(|d| d.name.clone())
                    .unwrap_or_default(),
            }),
            None => Err(Reason::UnknownDevice),
        })
    }
}

/// Whether anchor `c`'s signer (`person`'s `device`, as its own tree lists it) is one of the
/// admin keys trusted on first use (M3-R5).
fn pinned(
    store: &dyn VaultStore,
    c: &ChangeId,
    person: EntityId,
    device: EntityId,
    admins: &[String],
) -> Result<bool> {
    let own = Policy::load(&At { store, at: Some(c) })?;
    Ok(own
        .member(person)
        .and_then(|m| m.devices.iter().find(|d| d.id == device))
        .and_then(|d| ssh_key::PublicKey::from_openssh(&d.ssh).ok())
        .is_some_and(|k| admins.contains(&k.fingerprint(HashAlg::Sha256).to_string())))
}

type Pass = (HashSet<ChangeId>, HashMap<ChangeId, Verdict>);

/// One fixpoint over `range`: (endorsed changes, verdicts).
fn fixpoint(
    walk: &Walk<'_>,
    judge: &Judge<'_>,
    trust: &TrustState,
    range: &[ChangeId],
    descends: &[bool],
    demoted: &HashMap<ChangeId, Reason>,
    vouched: &mut HashSet<ChangeId>,
) -> Result<Pass> {
    let store = walk.store;
    let mut endorsed: HashSet<ChangeId> = HashSet::new();
    let mut verdicts: HashMap<ChangeId, Verdict> = HashMap::new();
    loop {
        let mut progress = false;
        for (i, c) in range.iter().enumerate() {
            if walk.is_trusted(c) {
                continue;
            }
            let cur_head = line_head(walk, range, descends, i, c)?;
            let v = match demoted.get(c) {
                Some(r) => Verdict::Unverified(r.clone()),
                None => judge_one(walk, judge, trust, c, cur_head.as_ref())?,
            };
            let signed = extract(&store.message(c)?).and_then(|s| s.ok());
            let kind = signed.as_ref().map(|s| s.manifest.kind);
            if matches!(v, Verdict::Verified { .. })
                && kind == Some(Kind::Endorse)
                && !trust.no_review
            {
                vouched.insert(c.clone());
                let u = signed.as_ref().and_then(|s| s.manifest.endorses.clone());
                progress |= u.is_some_and(|u| endorsed.insert(ChangeId(u)));
            }
            let backed = matches!(v, Verdict::Verified { .. })
                || (!trust.no_review && trust.accepted.contains(c))
                || endorsed.contains(c);
            let parents_ok = kind == Some(Kind::Anchor) && matches!(v, Verdict::Verified { .. })
                || store.parents(c)?.iter().all(|p| walk.is_trusted(p));
            verdicts.insert(c.clone(), v);
            if backed && parents_ok {
                walk.trusted.borrow_mut().insert(c.clone());
                if kind == Some(Kind::Anchor) {
                    // Its history: not checked (M3-R5).
                    walk.trusted.borrow_mut().extend(store.range(None, c)?);
                }
                progress = true;
            }
        }
        if !progress {
            break;
        }
    }
    Ok((endorsed, verdicts))
}

/// The head `range[i]` is applied onto: the newest trusted change on its own line since the old
/// head, else the old head (a sibling's revocation is the side rule's, at the merge).
fn line_head(
    walk: &Walk<'_>,
    range: &[ChangeId],
    descends: &[bool],
    i: usize,
    c: &ChangeId,
) -> Result<Option<ChangeId>> {
    for j in (0..i).rev() {
        let r = &range[j];
        if descends[j] && walk.is_trusted(r) && walk.store.is_ancestor(r, c)? {
            return Ok(Some(r.clone()));
        }
    }
    Ok(walk.h0.clone())
}

/// The change `e` endorses, when `e` is an endorse with a well-formed id.
fn endorsed_by(store: &dyn VaultStore, e: &ChangeId) -> Result<Option<ChangeId>> {
    Ok(match extract(&store.message(e)?) {
        Some(Ok(s)) if s.manifest.kind == Kind::Endorse => s
            .manifest
            .endorses
            .filter(|u| super::is_change_id(u))
            .map(ChangeId),
        _ => None,
    })
}

/// The change `e` endorses when `e` is an endorse that changes no paths: only such an entry in
/// `pending_policy` is a binding; an endorse-shaped change with paths (trusted only by acceptance)
/// is a policy change like any other.
fn binding_endorse(store: &dyn VaultStore, e: &ChangeId) -> Result<Option<ChangeId>> {
    let Some(u) = endorsed_by(store, e)? else {
        return Ok(None);
    };
    let paths = store.changed_paths(store.parents(e)?.first(), e)?;
    Ok(paths.is_empty().then_some(u))
}

/// `c`'s verdict in this pass: the plain verdict, then the anchor pin or the current head's
/// policy.
fn judge_one(
    walk: &Walk<'_>,
    judge: &Judge<'_>,
    trust: &TrustState,
    c: &ChangeId,
    cur_head: Option<&ChangeId>,
) -> Result<Verdict> {
    let store = walk.store;
    let is_trusted = |x: &ChangeId| walk.is_trusted(x);
    let v = judge.verdict(c, &|x| walk.policy_at(x), &is_trusted, true)?;
    let Verdict::Verified { person, device } = v else {
        return Ok(v);
    };
    let Some(Ok(signed)) = extract(&store.message(c)?) else {
        return Ok(Verdict::Unverified(Reason::NoManifest));
    };
    if signed.manifest.kind == Kind::Anchor {
        // Once a head exists, trust is never reset by an anchor (M3-R5).
        if walk.h0.is_some() {
            return Ok(Verdict::Unverified(Reason::BadAnchor));
        }
        return Ok(if pinned(store, c, person, device, &trust.admins)? {
            v
        } else {
            Verdict::Unverified(Reason::UnknownDevice)
        });
    }
    // Revocation wins: it must also pass under the head it is applied onto (M3-R8).
    if let Some(h) = cur_head {
        let hp = walk.policy(h)?;
        let at_head = judge.verdict(c, &|_| Ok(hp.clone()), &is_trusted, false)?;
        if let Verdict::Unverified(_) = at_head {
            let parent = store.parents(c)?.into_iter().next();
            let name = match parent {
                Some(p) => name_of(&*walk.policy_at(&p)?, person),
                None => person.to_string(),
            };
            return Ok(Verdict::Unverified(Reason::AccessChangedSince {
                person: name,
            }));
        }
    }
    Ok(v)
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FirstUse {
    /// (person name, device name, `SHA256:` fingerprint) of every admin device, at the anchor
    /// and at the tip.
    pub admins: Vec<(String, String, String)>,
    /// This device's role and person name, when the tip's policy lists `me`.
    pub me: Option<(Role, String)>,
    /// The `SHA256:` fingerprint of the admin device that signed the anchor: the key the TOFU pin
    /// is checked against. None when the anchor's signer is not a device its own tree lists.
    pub anchor_signer: Option<String>,
    /// The genesis anchor these were read from.
    pub anchor: ChangeId,
}

/// What to show for trust on first use: the admins at the newest genesis anchor in `tip`'s
/// history and at `tip`. `me` is this device's signing key. `NotFound` when there is no anchor.
pub fn first_use(
    store: &dyn VaultStore,
    tip: &ChangeId,
    me: Option<&ssh_key::PublicKey>,
) -> Result<FirstUse> {
    let mut manifests = vec![];
    let mut anchors = vec![];
    for c in store.range(None, tip)? {
        match extract(&store.message(&c)?) {
            Some(Ok(s)) if s.manifest.kind == Kind::Anchor => anchors.push(c.clone()),
            _ => {}
        }
        if extract(&store.message(&c)?).is_some() {
            manifests.push(c);
        }
    }
    let mut anchor = None;
    'next: for a in anchors.iter().rev() {
        for m in &manifests {
            if m != a && store.is_ancestor(m, a)? {
                continue 'next;
            }
        }
        anchor = Some(a.clone());
        break;
    }
    let anchor = anchor.ok_or_else(|| CoreError::NotFound("vault has no anchor".into()))?;
    let at = |c: &ChangeId| Policy::load(&At { store, at: Some(c) });
    let tip_policy = at(tip)?;
    let anchor_policy = at(&anchor)?;
    // The same lookup `advance` pins against: the signer's device in the anchor's own tree.
    let anchor_signer = match extract(&store.message(&anchor)?) {
        Some(Ok(s)) => anchor_policy
            .member(s.manifest.person)
            .and_then(|m| m.devices.iter().find(|d| d.id == s.manifest.device))
            .and_then(|d| ssh_key::PublicKey::from_openssh(&d.ssh).ok())
            .map(|k| k.fingerprint(HashAlg::Sha256).to_string()),
        _ => None,
    };
    let mut admins = BTreeSet::new();
    for p in [&anchor_policy, &tip_policy] {
        for m in p.members.iter().filter(|m| m.role == Role::Admin) {
            for d in &m.devices {
                if let Ok(k) = ssh_key::PublicKey::from_openssh(&d.ssh) {
                    admins.insert((
                        m.name.clone(),
                        d.name.clone(),
                        k.fingerprint(HashAlg::Sha256).to_string(),
                    ));
                }
            }
        }
    }
    let me = me
        .and_then(|k| tip_policy.device_by_key(k))
        .map(|(m, _)| (m.role, m.name.clone()));
    Ok(FirstUse {
        admins: admins.into_iter().collect(),
        me,
        anchor_signer,
        anchor,
    })
}
