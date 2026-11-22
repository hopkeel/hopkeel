//! Ready to send (owner R2): in a team vault, this device's changes that add or change a secret,
//! or every change while "Ask before sending changes" is on, wait on this device until the person
//! sends them. History is a line: a round pushes the longest run of local changes with nothing
//! waiting in it, so a change never goes out ahead of an unsent one beneath it, and anything made
//! on top of a waiting change waits with it.
//!
//! What was sent is recorded, not what waits: [`RELEASED`] points at the newest change the person
//! sent. A change that waits is pushed only when it is that change or beneath it, so a change id
//! a re-encryption or a merge mints anew waits again (it fails safe).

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

/// This device's changes the remote (`remote`, as last fetched) does not hold: the first-parent
/// line from HEAD back to the first change the remote holds (to the root without one), oldest
/// first. Merges of incoming changes sit on it; the changes they bring in do not.
fn line(store: &dyn VaultStore, remote: Option<&ChangeId>) -> Result<Vec<ChangeId>> {
    let mut out = vec![];
    let mut c = store.head()?;
    while let Some(id) = c {
        if let Some(r) = remote {
            if store.is_ancestor(&id, r)? {
                break;
            }
        }
        c = store.parents(&id)?.into_iter().next();
        out.push(id);
    }
    out.reverse();
    Ok(out)
}

/// Whether change `c` waits for the person: one of their own changes (one parent, not an
/// endorse or anchor) that adds a sealed secret or changes one's value, or with `all` changes
/// anything else. A change of sealed files alone, every value kept (a re-seal: who reads it
/// moved), never waits; a value this device can't open to compare does.
fn holds(store: &dyn VaultStore, c: &ChangeId, signer: &dyn Signer, all: bool) -> Result<bool> {
    let parents = store.parents(c)?;
    let [parent] = parents.as_slice() else {
        return Ok(false);
    };
    if let Some(Ok(s)) = extract(&store.message(c)?) {
        if s.manifest.kind != Kind::Change {
            return Ok(false);
        }
    }
    // Even with `all`, a change of sealed files alone whose values all stay (an automatic re-seal
    // for a new reader) goes out: holding it would keep a new device from reading.
    let mut other = false;
    for path in store.changed_paths(Some(parent), c)? {
        if secret_of(&path).is_none() {
            other = true;
            continue;
        }
        let Some(after) = store.read_at(c, &path)? else {
            other = true;
            continue;
        };
        let before = store.read_at(parent, &path)?;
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

/// What a round may push on top of `remote`: the newest change of the line before the first one
/// that waits and was not sent; `remote` itself when the line starts with one (nothing to push).
/// A personal vault never holds anything back: HEAD.
pub(crate) fn push_point(
    v: &Vault,
    signer: &dyn Signer,
    remote: Option<&ChangeId>,
) -> Result<Option<ChangeId>> {
    let store = v.git()?;
    if !v.is_team() {
        return store.head();
    }
    let sent = store.get_ref(RELEASED)?;
    let mut last = remote.cloned();
    for c in line(store, remote)? {
        if holds(store, &c, signer, v.hold_all())? && !released(store, &c, sent.as_ref())? {
            break;
        }
        last = Some(c);
    }
    Ok(last)
}

/// The changes waiting to be sent, oldest first: this device's own changes on the line from the
/// first one a round can't push (as of the last fetch). Empty for a personal vault.
pub fn waiting(v: &Vault, signer: &dyn Signer) -> Result<Vec<ChangeId>> {
    if !v.is_team() {
        return Ok(vec![]);
    }
    let store = v.git()?;
    let remote = store.get_ref(INCOMING)?;
    let point = push_point(v, signer, remote.as_ref())?;
    let line = line(store, remote.as_ref())?;
    // A point the remote doesn't build on can't be pushed: the whole line waits.
    let pushable = match (&point, &remote) {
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
        let own = store.parents(c)?.len() == 1
            && match extract(&store.message(c)?) {
                Some(Ok(s)) => s.manifest.kind == Kind::Change,
                _ => true,
            };
        if own {
            out.push(c.clone());
        }
    }
    Ok(out)
}

/// Send waiting change `upto`, and every one beneath it (a line can't skip one): the next round
/// pushes them. Refused (`InvalidInput`) for a change that isn't waiting.
pub fn release(v: &mut Vault, signer: &dyn Signer, upto: &ChangeId) -> Result<()> {
    if !waiting(v, signer)?.contains(upto) {
        return Err(CoreError::InvalidInput(
            "that change isn't waiting to be sent".into(),
        ));
    }
    let store = v.git_mut()?;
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
    change: &ChangeId,
    stamp: u64,
) -> Result<String> {
    if !waiting(v, signer)?.contains(change) {
        return Err(CoreError::InvalidInput(
            "that change isn't waiting to be sent".into(),
        ));
    }
    let store = v.git_mut()?;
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
    let store = v.git().ok()?;
    let team = TeamView::new(store, trust).team_policy(store).ok()??;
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
