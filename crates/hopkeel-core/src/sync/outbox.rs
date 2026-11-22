//! Ready to send (owner R2): in a team vault, this device's changes that add or change a secret,
//! or every change while "Ask before sending changes" is on, wait on this device until the person
//! sends them. History is a line: a round pushes the longest run of local changes with nothing
//! waiting in it, so a change never goes out ahead of an unsent one beneath it, and anything made
//! on top of a waiting change waits with it.
//!
//! What was sent is recorded, not what waits: [`RELEASED`] points at the newest change the person
//! sent. A change that waits is pushed only when it is that change or beneath it, so a change id
//! a re-encryption or a merge mints anew waits again (it fails safe).
//!
//! Security changes never wait: a change of `.hopkeel/` files (members, access, rules) and sealed
//! files whose values all stay goes out with the next round. Behind a waiting change it would wait
//! too, so [`Vault`]'s security actions refuse while one waits ([`refuse_if_waiting`]).

use std::collections::BTreeSet;

use super::engine::same_secret;
use super::{DISCARDED, INCOMING};
use crate::change::{extract, Kind, Signer};
use crate::model::EntityId;
use crate::policy::{secret_of, Level, Policy, Role};
use crate::store::{ChangeId, VaultStore};
use crate::vault::Vault;
use crate::verify::{TeamView, TrustState};
use crate::{CoreError, Result};

pub use crate::policy::ADMIN_ONLY_SECRETS;

/// The newest change the person sent (device-local; never pushed).
pub const RELEASED: &str = "refs/hopkeel/released";

/// What decides which of a vault's changes wait: a team vault, its "Ask before sending" flag and
/// this device's trusted head (the line never reaches below it).
#[derive(Debug, Clone, Copy)]
pub struct Scope<'a> {
    pub team: bool,
    pub hold_all: bool,
    pub trusted: Option<&'a ChangeId>,
}

/// The first-parent line from HEAD back to the first change any of `bounds` holds (to the root
/// without one), oldest first. Merges of incoming changes sit on it; the changes they bring in do
/// not.
fn line(store: &dyn VaultStore, bounds: &[&ChangeId]) -> Result<Vec<ChangeId>> {
    let mut out = vec![];
    let mut c = store.head()?;
    'walk: while let Some(id) = c {
        for b in bounds {
            if store.is_ancestor(&id, b)? {
                break 'walk;
            }
        }
        c = store.parents(&id)?.into_iter().next();
        out.push(id);
    }
    out.reverse();
    Ok(out)
}

/// One of this device's own changes: one parent, a signed `Change` manifest by `signer`'s device.
/// Merges, endorses, anchors, unsigned commits and anyone else's change are never "yours".
fn own(store: &dyn VaultStore, c: &ChangeId, signer: &dyn Signer) -> Result<bool> {
    if store.parents(c)?.len() != 1 {
        return Ok(false);
    }
    Ok(match extract(&store.message(c)?) {
        Some(Ok(s)) => {
            s.manifest.kind == Kind::Change
                && s.manifest.device == signer.device()
                && s.manifest.person == signer.person()
        }
        _ => false,
    })
}

/// Whether change `c` waits for the person: one of their own changes that adds a sealed secret or
/// changes one's value, or with `all` changes anything outside `.hopkeel/`. A change of `.hopkeel/`
/// files and sealed files alone, every value kept (a revoke, removal, grant, rule or device change
/// and its re-seal), never waits; a sealed value this device can't open to compare does.
fn holds(store: &dyn VaultStore, c: &ChangeId, signer: &dyn Signer, all: bool) -> Result<bool> {
    if !own(store, c, signer)? {
        return Ok(false);
    }
    let Some(parent) = store.parents(c)?.into_iter().next() else {
        return Ok(false);
    };
    let mut other = false;
    for path in store.changed_paths(Some(&parent), c)? {
        if secret_of(&path).is_none() {
            other |= !path.starts_with(".hopkeel/");
            continue;
        }
        let Some(after) = store.read_at(c, &path)? else {
            other = true;
            continue;
        };
        let before = store.read_at(&parent, &path)?;
        if !same_secret(signer, before.as_deref(), Some(&after)) {
            return Ok(true);
        }
    }
    Ok(all && other)
}

/// Whether `c` is the sent change or beneath it.
fn released(store: &dyn VaultStore, c: &ChangeId, sent: Option<&ChangeId>) -> Result<bool> {
    match sent {
        Some(s) => store.is_ancestor(c, s),
        None => Ok(false),
    }
}

/// The newest change of `line` before the first one that waits and was not sent; `base` when the
/// line starts with one.
fn point_on(
    store: &dyn VaultStore,
    signer: &dyn Signer,
    hold_all: bool,
    line: &[ChangeId],
    base: Option<&ChangeId>,
) -> Result<Option<ChangeId>> {
    let sent = store.get_ref(RELEASED)?;
    let mut last = base.cloned();
    for c in line {
        if holds(store, c, signer, hold_all)? && !released(store, c, sent.as_ref())? {
            break;
        }
        last = Some(c.clone());
    }
    Ok(last)
}

/// What a round may push on top of `remote` (the trusted head the engine just verified): the
/// newest change of the line before the first one that waits and was not sent; `remote` itself
/// when the line starts with one (nothing to push). A personal vault never holds back: HEAD.
pub(crate) fn push_point(
    v: &Vault,
    signer: &dyn Signer,
    remote: Option<&ChangeId>,
) -> Result<Option<ChangeId>> {
    let store = v.repo()?;
    if !v.is_team() {
        return store.head();
    }
    let line = line(store, &remote.into_iter().collect::<Vec<_>>())?;
    point_on(store, signer, v.hold_all(), &line, remote)
}

/// The remote no longer builds on the trusted head (rewound, or its `main` gone): nothing is
/// listed or discarded then.
fn rewritten(store: &dyn VaultStore, trusted: Option<&ChangeId>) -> Result<bool> {
    let Some(t) = trusted else {
        return Ok(false);
    };
    Ok(match store.get_ref(INCOMING)? {
        Some(i) => !store.is_ancestor(t, &i)?,
        None => true,
    })
}

/// [`waiting`] over any store of the vault (read outside the app's lock).
pub fn waiting_in(
    store: &dyn VaultStore,
    signer: &dyn Signer,
    scope: Scope<'_>,
) -> Result<Vec<ChangeId>> {
    if !scope.team || rewritten(store, scope.trusted)? {
        return Ok(vec![]);
    }
    let remote = store.get_ref(INCOMING)?;
    // Never fetched (a vault not published yet): no one else holds it, nothing waits on anyone.
    if remote.is_none() && scope.trusted.is_none() {
        return Ok(vec![]);
    }
    let bounds: Vec<&ChangeId> = remote.iter().chain(scope.trusted).collect();
    let line = line(store, &bounds)?;
    let point = point_on(store, signer, scope.hold_all, &line, remote.as_ref())?;
    // A point the trusted head (else the last fetch) doesn't build on can't go out: the whole line
    // waits. Unverified changes past the trusted head (Waiting for review) hold every push back, but
    // that wait isn't the person's to send: a change sent meanwhile is no longer listed.
    let pushable = match (&point, scope.trusted.or(remote.as_ref())) {
        (Some(p), Some(r)) => store.is_ancestor(r, p)?,
        (Some(_), None) => true,
        (None, _) => false,
    };
    let from = match point.filter(|_| pushable) {
        Some(p) => line.iter().position(|c| *c == p).map_or(0, |i| i + 1),
        None => 0,
    };
    let mut out = vec![];
    for c in &line[from..] {
        if own(store, c, signer)? {
            out.push(c.clone());
        }
    }
    Ok(out)
}

/// The changes waiting to be sent, oldest first: this device's own signed changes on the line
/// above the last fetch and `trusted` (this device's trusted head), from the first one a round
/// can't push. Empty for a personal vault, and while the remote's history is rewritten.
pub fn waiting(
    v: &Vault,
    signer: &dyn Signer,
    trusted: Option<&ChangeId>,
) -> Result<Vec<ChangeId>> {
    waiting_in(
        v.repo()?,
        signer,
        Scope {
            team: v.is_team(),
            hold_all: v.hold_all(),
            trusted,
        },
    )
}

/// Refused (`WaitingToSend`, naming the count) while any change waits to be sent: a security
/// change made now would sit behind it, unsent, while the UI said it was done. Counts exactly what
/// [`waiting_in`] lists for `scope`: nothing while the history is rewritten.
pub fn refuse_if_waiting(
    store: &dyn VaultStore,
    signer: &dyn Signer,
    scope: Scope<'_>,
) -> Result<()> {
    let n = waiting_in(store, signer, scope)?.len();
    if n == 0 {
        return Ok(());
    }
    Err(CoreError::WaitingToSend(format!(
        "{n} {}",
        if n == 1 { "change" } else { "changes" }
    )))
}

/// Send waiting change `upto`, and every one beneath it (a line can't skip one): the next round
/// pushes them. Refused (`InvalidInput`) for a change that isn't waiting.
pub fn release(
    v: &mut Vault,
    signer: &dyn Signer,
    trusted: Option<&ChangeId>,
    upto: &ChangeId,
) -> Result<()> {
    if !waiting(v, signer, trusted)?.contains(upto) {
        return Err(CoreError::InvalidInput(
            "that change isn't waiting to be sent".into(),
        ));
    }
    let store = v.repo_mut()?;
    if let Some(s) = store.get_ref(RELEASED)? {
        if store.is_ancestor(upto, &s)? {
            return Ok(());
        }
    }
    store.set_ref(RELEASED, Some(upto))
}

/// Drop waiting change `change` from this device, with everything made on top of it (a line
/// can't lose one link): the branch goes back to the change beneath it and the vault reloads. The
/// old head is kept under `DISCARDED/<stamp>` (a suffix keeps an earlier one) and returned.
/// Refused (`InvalidInput`) for a change that isn't waiting.
pub fn discard(
    v: &mut Vault,
    signer: &dyn Signer,
    trusted: Option<&ChangeId>,
    change: &ChangeId,
    stamp: u64,
) -> Result<String> {
    if !waiting(v, signer, trusted)?.contains(change) {
        return Err(CoreError::InvalidInput(
            "that change isn't waiting to be sent".into(),
        ));
    }
    let store = v.repo_mut()?;
    let head = store
        .head()?
        .ok_or_else(|| CoreError::Internal("a waiting change without a head".into()))?;
    let to = store.parents(change)?.into_iter().next().ok_or_else(|| {
        CoreError::InvalidInput("the vault's first change can't be discarded".into())
    })?;
    let mut name = format!("{DISCARDED}/{stamp}");
    let mut i = 1;
    while store.get_ref(&name)?.is_some() {
        name = format!("{DISCARDED}/{stamp}-{i}");
        i += 1;
    }
    store.set_ref(&name, Some(&head))?;
    store.reset_to(&to)?;
    if let Some(s) = store.get_ref(RELEASED)? {
        if !store.is_ancestor(&s, &to)? {
            store.set_ref(RELEASED, None)?;
        }
    }
    v.reload()?;
    Ok(name)
}

/// Who a new secret in vault `v` is sealed to right now (for a host in `area`, when given): the
/// people this device's sealing policy names, by id. A confirm keeps them to refuse a write when
/// they changed after it was shown (owner R3 review F3).
#[must_use]
pub fn sealing_readers(v: &Vault, signer: &dyn Signer, area: Option<&str>) -> BTreeSet<EntityId> {
    readers(&v.policy_for_sealing(), area, signer.person())
}

/// Who `policy` seals a new secret to: the admins, everyone who reads `area` (a host folder such
/// as `"prod/"`; None for a secret nothing references yet) and `me`.
fn readers(policy: &Policy, area: Option<&str>, me: EntityId) -> BTreeSet<EntityId> {
    policy
        .members
        .iter()
        .filter(|m| {
            m.role == Role::Admin
                || m.id == me
                || area.is_some_and(|a| policy.level(m.id, a) >= Level::Viewer)
        })
        .map(|m| m.id)
        .collect()
}

/// The first-secret confirm's "Encrypted for …": the names of the people a new secret in team
/// vault `v` is sealed to (for a host in `area`, when given), other than this person. Names come
/// only from the team's verified policy ([`TeamView::team_policy`]), never a manifest. None — name
/// no one — when nothing is trusted for the team yet, or when the people this device would seal
/// to differ from the people the team's policy names (a change trusted only here), so the list
/// never leaves someone out nor names someone the team doesn't know.
pub fn secret_readers(
    v: &Vault,
    trust: &TrustState,
    signer: &dyn Signer,
    area: Option<&str>,
) -> Option<Vec<String>> {
    let store = v.repo().ok()?;
    let team = TeamView::new(store, trust, signer.age_identity())
        .team_policy(store)
        .ok()??;
    let me = signer.person();
    let named = readers(&team, area, me);
    if named != readers(&v.policy_for_sealing(), area, me) {
        return None;
    }
    Some(
        team.members
            .iter()
            .filter(|m| m.id != me && named.contains(&m.id))
            .map(|m| m.name.clone())
            .collect(),
    )
}
