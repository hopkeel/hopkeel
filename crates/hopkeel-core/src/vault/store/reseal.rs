//! Re-sealing secrets when who may read them changes (spec §6.4), in the same change as the
//! cause. An age blob does not name its recipients, so "changed" is computed: the readers before
//! the change (at HEAD, or what this pending change already sealed a blob to) against the readers
//! after it, under the trusted policy (§6.5).

use std::borrow::Cow;
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use secrecy::SecretSlice;

use super::{prune_empty_dirs, Vault};
use crate::change::Signer;
use crate::model::EntityId;
use crate::policy::{creator_of, may_write, Policy, Role, RotateItem};
use crate::policy::{secret_of, Readers, Tree};
use crate::store::{ChangeId, VaultStore};
use crate::vault::paths::{HOSTS_DIR, IDENTITIES_DIR, KEYS_DIR, SECRETS_DIR};
use crate::verify::At;
use crate::{CoreError, Result};

type Keys = BTreeMap<String, age::x25519::Recipient>;

/// Where a squash keeps the queued changes it is replacing, one stamped ref each, until done.
pub(crate) const SQUASHING: &str = "refs/hopkeel/squashing/";
/// The trusted head each squash resets onto, under the same stamp as its `SQUASHING` ref.
pub(crate) const SQUASH_BASE: &str = "refs/hopkeel/squash-base/";

/// One blob to rewrite: where, the new ciphertext, and what it is sealed to.
struct Resealed {
    rel: PathBuf,
    id: EntityId,
    blob: Vec<u8>,
    to: BTreeSet<String>,
    item: RotateItem,
}

/// One secret whose readers this change moves.
struct Planned {
    rel: PathBuf,
    id: EntityId,
    to: Keys,
    /// "db-admin (password)".
    label: String,
    item: RotateItem,
    /// Peers would accept this device writing it (always, for an admin or a personal vault).
    writable: bool,
    /// Its readers change only by this person's own devices (added or revoked).
    own_delta: bool,
    /// The keys its readers gain or lose.
    moved: BTreeSet<String>,
    /// Who it is sealed to now (as judged).
    before: BTreeSet<String>,
}

/// The summary of an admin device's automatic keys-only re-seal under the admin-only rule: the
/// next pass walks back past it to the change that really wrote the value (round 2 I-2).
const AUTO_SHARE: &str = "secrets: share with new devices";

/// Whether change `c` is an automatic keys-only re-seal: its signed summary says so and its signer
/// is an admin, judged as the verifier judges a signer (the manifest's person and device under the
/// policy at its parent, that device's key the only one holding it, the signature checked). A
/// member's change carrying the summary is never skipped.
fn auto_share(repo: &dyn crate::store::VaultStore, c: &ChangeId) -> Result<bool> {
    let Some(Ok(s)) = crate::change::extract(&repo.message(c)?) else {
        return Ok(false);
    };
    if !s.manifest.summary.starts_with(AUTO_SHARE) {
        return Ok(false);
    }
    let parents = repo.parents(c)?;
    let [parent] = parents.as_slice() else {
        return Ok(false);
    };
    let policy = crate::sync::policy_at(repo, parent)?;
    let Some(member) = policy
        .member(s.manifest.person)
        .filter(|m| m.role == Role::Admin)
    else {
        return Ok(false);
    };
    let Some(device) = member.devices.iter().find(|d| d.id == s.manifest.device) else {
        return Ok(false);
    };
    let Ok(key) = ssh_key::PublicKey::from_openssh(&device.ssh) else {
        return Ok(false);
    };
    let sole = policy
        .device_by_key(&key)
        .is_some_and(|(m, d)| (m.id, d.id) == (member.id, device.id));
    Ok(sole && s.verify_signature(&key).is_ok())
}

/// Every device and recovery key (canonical) that a members file gained or lost in `applied`.
fn member_key_changes(
    repo: &dyn crate::store::VaultStore,
    applied: &[ChangeId],
) -> Result<BTreeSet<String>> {
    let keys = |b: Option<Vec<u8>>| -> BTreeSet<String> {
        b.and_then(|b| crate::policy::Member::parse(&b).ok())
            .map(|m| {
                m.devices
                    .iter()
                    .map(|d| crate::policy::canon_age(&d.age))
                    .chain([crate::policy::canon_age(&m.recovery)])
                    .collect()
            })
            .unwrap_or_default()
    };
    let mut out = BTreeSet::new();
    for c in applied {
        let parent = repo.parents(c)?.into_iter().next();
        for path in repo.changed_paths(parent.as_ref(), c)? {
            if !path.starts_with(crate::policy::MEMBERS_DIR) {
                continue;
            }
            let before = match &parent {
                Some(p) => keys(repo.read_at(p, &path)?),
                None => BTreeSet::new(),
            };
            let after = keys(repo.read_at(c, &path)?);
            out.extend(before.symmetric_difference(&after).cloned());
        }
    }
    Ok(out)
}

/// Is `s` an admin device of `p`?
pub(super) fn is_admin(p: &Policy, s: &dyn Signer) -> bool {
    p.device_by_key(&s.public_key())
        .is_some_and(|(m, d)| m.role == Role::Admin && m.id == s.person() && d.id == s.device())
}

/// `t` with `me`'s devices and recovery as `working` lists them, when only those differ (the
/// self-service change M3-R7 allows).
fn with_own_devices<'a>(t: &'a Policy, working: &Policy, me: EntityId) -> Cow<'a, Policy> {
    match (t.member(me), working.member(me)) {
        (Some(a), Some(b))
            if (a.role, &a.name) == (b.role, &b.name)
                && (&a.devices, &a.recovery) != (&b.devices, &b.recovery) =>
        {
            let mut p = t.clone();
            for m in p.members.iter_mut().filter(|m| m.id == me) {
                m.devices.clone_from(&b.devices);
                m.recovery.clone_from(&b.recovery);
            }
            Cow::Owned(p)
        }
        _ => Cow::Borrowed(t),
    }
}

fn names(k: &Keys) -> BTreeSet<String> {
    k.keys().cloned().collect()
}

impl Vault {
    /// The policy secrets are sealed under. In a team vault that is the trusted head's, plus this
    /// device's own policy edits only when it is an admin there (only then will its edits
    /// verify); a policy read from anything else never chooses a recipient (§6.5).
    /// A non-admin's own device list from the working tree is applied on top (M3-R7's self-service
    /// exception: the person's role, name and recovery unchanged), so adding or removing one of
    /// their own devices re-seals to exactly that delta.
    pub(super) fn sealing_policy(&self) -> Cow<'_, Policy> {
        match (&self.trusted, &self.signer) {
            (Some(t), Some(s)) if self.team && !is_admin(t, &**s) => {
                with_own_devices(t, &self.policy, s.person())
            }
            _ => Cow::Borrowed(&self.policy),
        }
    }

    /// This device and its recovery key: in a personal vault every secret is sealed to them,
    /// whatever its members file says (a provisional entry has no age key). The recovery key is
    /// the one this person's members file names when it parses (regenerate_recovery changes it
    /// there first, so a retired key is never sealed to), else the key store's.
    fn own_keys(&self, s: &dyn Signer) -> Keys {
        if self.team {
            return Keys::new();
        }
        let r = s.age_recipient();
        let mut out = Keys::from([(r.to_string(), r)]);
        let listed = self
            .policy
            .member(s.person())
            .and_then(|m| m.recovery.parse::<age::x25519::Recipient>().ok());
        if let Some(r) = listed.or_else(|| s.recovery()) {
            out.insert(r.to_string(), r);
        }
        out
    }

    /// The recipients a secret new in this change gets: `given` plus its readers with this device's
    /// person as creator. Without a signer (M1 vaults, read-only opens) `given` alone.
    pub(super) fn new_secret_keys(
        &self,
        id: EntityId,
        given: &[age::x25519::Recipient],
    ) -> Result<Keys> {
        let mut out: Keys = given.iter().map(|r| (r.to_string(), r.clone())).collect();
        if let Some(s) = self.signer.clone() {
            let policy = self.sealing_policy();
            let r = Readers::new(&policy, self)?;
            out.extend(r.keys(&r.people(id, || Ok(Some(s.person())))?));
            out.extend(self.own_keys(&*s));
        }
        Ok(out)
    }

    /// Re-seal, in this pending change, every secret whose readers it changes: a grant, member or
    /// device change, a host moved or pointed at another identity, a jump added. Sealed under
    /// [`Self::sealing_policy`] only. `progress(done, total)` reports each one re-sealed. Inside a
    /// `batch` the paths join it; otherwise they are committed as one change. Refused, with
    /// nothing written, when this device cannot open such a secret or peers would not let it
    /// write it: "Only an admin or someone who can read <label> can make this change".
    pub fn reseal_for_policy(&mut self, progress: &dyn Fn(usize, usize)) -> Result<Vec<PathBuf>> {
        self.guard.writable()?;
        let paths: Vec<PathBuf> = self
            .reseal_pass(None, &[], progress, false, None)?
            .0
            .into_iter()
            .map(|(p, _)| p)
            .collect();
        if paths.is_empty() {
            return Ok(paths);
        }
        let n = paths.len();
        self.commit("secrets", "reseal", paths, Some(format!("({n})")))
    }

    /// `reseal_for_policy` inside a `batch`, also returning how many secrets were left out because
    /// they change only by this person's own devices and peers would refuse this device writing
    /// them (see `reseal_pass`).
    pub(super) fn reseal_what_i_may(
        &mut self,
        progress: &dyn Fn(usize, usize),
    ) -> Result<(Vec<PathBuf>, u32)> {
        self.guard.writable()?;
        let (done, skipped) = self.reseal_pass(None, &[], progress, false, None)?;
        let paths: Vec<PathBuf> = done.into_iter().map(|(p, _)| p).collect();
        if paths.is_empty() {
            return Ok((paths, skipped));
        }
        let n = paths.len();
        Ok((
            self.commit("secrets", "reseal", paths, Some(format!("({n})")))?,
            skipped,
        ))
    }

    /// The automatic pass for a pending change writing `paths`: skipped when none of them can move
    /// who reads a secret (tunnels, snippets, views, `known_hosts`).
    pub(super) fn reseal_for(&mut self, paths: &[PathBuf]) -> Result<Vec<PathBuf>> {
        let dirs = [HOSTS_DIR, IDENTITIES_DIR, KEYS_DIR, SECRETS_DIR, ".hopkeel"];
        if !paths.iter().any(|p| dirs.iter().any(|d| p.starts_with(d))) {
            return Ok(vec![]);
        }
        Ok(self
            .reseal_pass(None, paths, &|_, _| {}, false, None)?
            .0
            .into_iter()
            .map(|(p, _)| p)
            .collect())
    }

    /// The blobs to rewrite and writes them; records what each is now sealed to. `befores`: only
    /// these paths, each judged against the readers at its change (the sync case); None: every
    /// secret, judged against HEAD or what this pending change sealed it to. A secret in `written`
    /// (this pending change wrote it) that neither `put_secret` nor a pass sealed, such as a
    /// conflict's saved version, has unknown recipients: it is always re-sealed. Nothing is
    /// written unless every one succeeds. No signer: nothing to do (the caller's recipients stand).
    /// A secret whose readers change only by this person's own devices, which this device may not
    /// write (a member's viewer folders, M3-R7), is left out and counted: an added device can't
    /// open it, and a revoked one still can, until an admin or editor re-seals it. Refusing would
    /// block the member's self-service change and every later push.
    /// `only_writable` (the automatic pass after incoming device changes): a secret this device
    /// may not write, or can't open, is left out instead of refusing.
    /// `keys_only` (by path): under the admin-only rule an admin's automatic pass moves only these
    /// device and recovery keys (review I1, N4), and adds one only when its owner already reads the
    /// value (round 2 I-2); a path not listed moves nothing.
    pub(super) fn reseal_pass(
        &mut self,
        befores: Option<&BTreeMap<String, ChangeId>>,
        written: &[PathBuf],
        progress: &dyn Fn(usize, usize),
        only_writable: bool,
        keys_only: Option<&BTreeMap<String, BTreeSet<String>>>,
    ) -> Result<(Vec<(PathBuf, RotateItem)>, u32)> {
        let Some(signer) = self.signer.clone() else {
            return Ok((vec![], 0));
        };
        if self.guard.read_only {
            return Ok((vec![], 0));
        }
        let mut todo = self.plan(&*signer, befores, written, None)?;
        // Only these keys move (re-review N4): the rest of who reads it stays as sealed, left for an
        // admin's explicit re-seal; a member device it never reaches shows it as not shared yet.
        if let Some(by_path) = keys_only {
            // Whose key each is, as the policy secrets are sealed under lists them.
            let sealing = self.sealing_policy();
            let mut owner: BTreeMap<String, EntityId> = BTreeMap::new();
            for m in &sealing.members {
                for k in m.devices.iter().map(|d| &d.age).chain([&m.recovery]) {
                    owner.insert(crate::policy::canon_age(k), m.id);
                }
            }
            let none = BTreeSet::new();
            for p in &mut todo {
                let k = by_path
                    .get(&p.rel.to_string_lossy().replace('\\', "/"))
                    .unwrap_or(&none);
                let reads: std::collections::BTreeSet<EntityId> = p
                    .before
                    .iter()
                    .filter_map(|n| owner.get(n).copied())
                    .collect();
                let to = names(&p.to);
                let next: BTreeSet<String> = p
                    .before
                    .iter()
                    .filter(|n| !k.contains(*n) || to.contains(*n))
                    .chain(
                        to.iter()
                            .filter(|n| k.contains(*n))
                            .filter(|n| owner.get(*n).is_some_and(|o| reads.contains(o))),
                    )
                    .cloned()
                    .collect();
                p.to = next
                    .iter()
                    .filter_map(|n| {
                        n.parse::<age::x25519::Recipient>()
                            .ok()
                            .map(|r| (n.clone(), r))
                    })
                    .collect();
                p.moved = next.symmetric_difference(&p.before).cloned().collect();
            }
            todo.retain(|p| !p.moved.is_empty());
        }
        let before = todo.len();
        todo.retain(|p| p.writable || !(p.own_delta || only_writable));
        let skipped = u32::try_from(before - todo.len()).unwrap_or(u32::MAX);
        let total = todo.len();
        let mut out = Vec::with_capacity(total);
        for (
            i,
            Planned {
                rel,
                id,
                to,
                label,
                item,
                writable,
                ..
            },
        ) in todo.into_iter().enumerate()
        {
            // Checked before anything is opened: no plaintext for a change peers would refuse.
            if !writable {
                self.may_change_secrets()?;
                return Err(CoreError::Conflict(format!(
                    "Only an admin or an editor of every folder using {label} can make this change"
                )));
            }
            let refused = || {
                CoreError::Conflict(format!(
                    "Only an admin or someone who can read {label} can make this change"
                ))
            };
            let identity = signer.age_identity().ok_or_else(refused)?;
            let plain: SecretSlice<u8> =
                match crate::crypto::secrets::open(&self.guard.read(&rel)?, identity) {
                    Ok(p) => p,
                    Err(_) if only_writable => continue,
                    Err(_) => return Err(refused()),
                };
            let keys: Vec<age::x25519::Recipient> = to.values().cloned().collect();
            let blob = crate::crypto::secrets::seal(&plain, &keys)?;
            drop(plain);
            out.push(Resealed {
                rel,
                id,
                blob,
                to: names(&to),
                item,
            });
            progress(i + 1, total);
        }
        let mut done = vec![];
        for r in out {
            self.guard.write(&r.rel, r.blob)?;
            self.sealed.insert(r.id, r.to);
            done.push((r.rel, r.item));
        }
        Ok((done, skipped))
    }

    /// Which secrets need re-sealing, to what, with each one's label; refuses up front when the
    /// result would lock everyone out or peers would refuse this device writing it.
    /// `overlay`: judge a tree other than the working tree (a dry run of a change not yet
    /// written, see [`Vault::reseal_dry_run`]).
    fn plan(
        &self,
        signer: &dyn Signer,
        befores: Option<&BTreeMap<String, ChangeId>>,
        written: &[PathBuf],
        overlay: Option<&dyn Tree>,
    ) -> Result<Vec<Planned>> {
        let repo = self.repo.as_deref().ok_or(CoreError::ReadOnlyVault)?;
        let store: &dyn VaultStore = repo;
        let head = store.head()?;
        let tree: &dyn Tree = overlay.unwrap_or(self);
        let all: Vec<String> = match (befores, overlay) {
            (Some(b), _) => b.keys().cloned().collect(),
            (None, Some(t)) => t
                .list()?
                .into_iter()
                .filter(|p| secret_of(p).is_some())
                .collect(),
            (None, None) => self.list_secrets()?,
        };
        if all.is_empty() {
            return Ok(vec![]);
        }
        let sealing = self.sealing_policy();
        let policy: &Policy = &sealing;
        let after = Readers::new(policy, tree)?;
        let own = self.own_keys(signer);
        // The policy and tree each "before" is judged at, loaded once per change.
        let mut at: Vec<ChangeId> = match befores {
            Some(b) => b.values().cloned().collect(),
            None => head.iter().cloned().collect(),
        };
        at.sort();
        at.dedup();
        let policies: Vec<(ChangeId, Policy)> = at
            .into_iter()
            .map(|c| {
                let p = Policy::load(&At {
                    store,
                    at: Some(&c),
                })?;
                Ok((c, p))
            })
            .collect::<Result<_>>()?;
        let mut readers: BTreeMap<&ChangeId, Readers<'_>> = BTreeMap::new();
        for (c, p) in &policies {
            readers.insert(c, Readers::new(p, &At { store, at: Some(c) })?);
        }
        let admin = self.team && is_admin(policy, signer);
        // This person's devices' age keys and recovery keys, as listed anywhere the change is
        // judged.
        let mine: BTreeSet<String> = std::iter::once(policy)
            .chain(self.trusted.as_ref())
            .chain(std::iter::once(&self.policy))
            .chain(policies.iter().map(|(_, p)| p))
            .filter_map(|p| p.member(signer.person()))
            .flat_map(|m| {
                m.devices
                    .iter()
                    .map(|d| crate::policy::canon_age(&d.age))
                    .chain([crate::policy::canon_age(&m.recovery)])
            })
            .filter(|a| !a.is_empty())
            .collect();
        let mut out = vec![];
        for path in all {
            let Some(id) = secret_of(&path) else { continue };
            let rel = PathBuf::from(&path);
            let present = match overlay {
                Some(t) => t.read(&path)?.is_some(),
                None => self.guard.occupied(&rel),
            };
            if !present {
                continue;
            }
            let at_head = match &head {
                Some(h) => store.read_at(h, &path)?.is_some(),
                None => false,
            };
            // The creator, judged at the parent of the change being made (Task 3), once.
            let mut memo: Option<Option<EntityId>> = None;
            let mut creator = || -> Result<Option<EntityId>> {
                if let Some(c) = memo {
                    return Ok(c);
                }
                let c = match (&head, at_head) {
                    // As the verifier: a creator that can't be established is none (admins only).
                    (Some(h), true) => creator_of(policy, store, h, &path).ok().flatten(),
                    _ => Some(signer.person()),
                };
                memo = Some(c);
                Ok(c)
            };
            let before: BTreeSet<String> = match (self.sealed.get(&id), befores) {
                (Some(s), _) => s.clone(),
                (None, _) if written.contains(&rel) && self.differs_from_head(tree, &path)? => {
                    BTreeSet::new()
                }
                (None, Some(b)) => match b.get(&path).and_then(|c| readers.get(c)) {
                    Some(r) => names(&r.keys(&r.people(id, &mut creator)?)),
                    None => BTreeSet::new(),
                },
                (None, None) => match head.as_ref().filter(|_| at_head) {
                    Some(h) => match readers.get(h) {
                        Some(r) => names(&r.keys(&r.people(id, &mut creator)?)),
                        None => BTreeSet::new(),
                    },
                    None => BTreeSet::new(),
                },
            };
            let before = if before.is_empty() {
                before
            } else {
                before.into_iter().chain(own.keys().cloned()).collect()
            };
            let mut to = after.keys(&after.people(id, &mut creator)?);
            to.extend(own.clone());
            if names(&to) == before {
                continue;
            }
            let (label, kind) = after.label(id);
            let item = RotateItem {
                secret: id,
                label: label.clone(),
                kind: kind.clone(),
            };
            let label = format!("{label} ({kind})");
            // Without a trusted head yet, only an admin's own policy is safe to seal under.
            if self.team && self.trusted.is_none() && !is_admin(&self.policy, signer) {
                return Err(CoreError::Conflict(format!(
                    "Sync this vault first: {label} needs re-encrypting and its trusted members aren't known yet"
                )));
            }
            let has_admin = !self.team
                || policy
                    .members
                    .iter()
                    .filter(|m| m.role == Role::Admin)
                    .filter_map(|m| m.recovery.parse::<age::x25519::Recipient>().ok())
                    .any(|r| to.contains_key(&r.to_string()));
            if to.is_empty() || !has_admin {
                return Err(CoreError::Conflict(format!(
                    "This change would leave no admin able to open {label}"
                )));
            }
            // Under the admin-only rule a member re-seals nothing: an admin's device does.
            let writable = !self.team
                || admin
                || (self.may_change_secrets().is_ok()
                    && self.may_reseal(tree, policy, signer, &path, &mut creator)?);
            // Only this person's own keys move, and they read it before and after (gaining or
            // losing it entirely is never their own delta).
            let after_names = names(&to);
            let moved: BTreeSet<String> =
                after_names.symmetric_difference(&before).cloned().collect();
            let own_delta = moved.iter().all(|k| mine.contains(k))
                && before.iter().any(|k| mine.contains(k))
                && after_names.iter().any(|k| mine.contains(k));
            out.push(Planned {
                rel,
                id,
                to,
                label,
                item,
                writable,
                own_delta,
                moved,
                before: before.clone(),
            });
        }
        Ok(out)
    }

    /// Would peers accept this (non-admin) device writing `path` from HEAD to `tree` (the working
    /// tree, or a dry run's)?
    fn may_reseal(
        &self,
        tree: &dyn Tree,
        policy: &Policy,
        signer: &dyn Signer,
        path: &str,
        creator: &mut dyn FnMut() -> Result<Option<EntityId>>,
    ) -> Result<bool> {
        let Some((member, device)) = policy.device_by_key(&signer.public_key()) else {
            return Ok(false);
        };
        let repo = self.repo.as_deref().ok_or(CoreError::ReadOnlyVault)?;
        let head = repo.head()?;
        let before = At {
            store: repo,
            at: head.as_ref(),
        };
        let this = secret_of(path);
        let known = creator()?;
        let creator_of_secret = |id: EntityId| -> Result<Option<EntityId>> {
            match head.as_ref() {
                Some(_) if Some(id) == this => Ok(known),
                Some(h) => Ok(creator_of(policy, repo, h, &format!("secrets/{id}.age"))
                    .ok()
                    .flatten()),
                None => Ok(None),
            }
        };
        may_write(
            policy,
            member,
            device,
            path,
            &before,
            tree,
            &creator_of_secret,
            // Only `secrets/` paths are judged here: no members file, no device key.
            &|_| Ok(false),
        )
    }

    /// Whether the automatic re-seal of a change writing `files` (None: removed) on top of HEAD
    /// would go through for this device, judged without writing anything: refused as the change
    /// itself would be when peers would refuse this device re-sealing a secret, or this device
    /// can't open one it would have to re-seal. A secret new in `files` is sealed by this device,
    /// so it opens.
    pub(super) fn reseal_dry_run(&self, files: &BTreeMap<String, Option<Vec<u8>>>) -> Result<()> {
        let Some(signer) = self.signer.clone() else {
            return Ok(());
        };
        if self.guard.read_only {
            return Ok(());
        }
        let repo = self.repo.as_deref().ok_or(CoreError::ReadOnlyVault)?;
        let Some(head) = repo.head()? else {
            return Ok(());
        };
        let tree = super::WithFiles {
            base: (repo as &dyn VaultStore, &head),
            files,
        };
        let written: Vec<PathBuf> = files.keys().map(PathBuf::from).collect();
        for p in self.plan(&*signer, None, &written, Some(&tree))? {
            if !p.writable {
                if p.own_delta {
                    continue;
                }
                self.may_change_secrets()?;
                return Err(CoreError::Conflict(format!(
                    "Only an admin or an editor of every folder using {} can make this change",
                    p.label
                )));
            }
            if files.contains_key(&p.rel.to_string_lossy().replace('\\', "/")) {
                continue;
            }
            let refused = || {
                CoreError::Conflict(format!(
                    "Only an admin or someone who can read {} can make this change",
                    p.label
                ))
            };
            let identity = signer.age_identity().ok_or_else(refused)?;
            crate::crypto::secrets::open(&self.guard.read(&p.rel)?, identity)
                .map_err(|_| refused())?;
        }
        Ok(())
    }

    /// `tree`'s `path` is not what HEAD has.
    fn differs_from_head(&self, tree: &dyn Tree, path: &str) -> Result<bool> {
        let repo = self.repo.as_deref().ok_or(CoreError::ReadOnlyVault)?;
        let at_head = match repo.head()? {
            Some(h) => repo.read_at(&h, path)?,
            None => None,
        };
        Ok(tree.read(path)? != at_head)
    }

    /// How many sealed values this person reads (by the policy secrets are sealed under) that
    /// `identity` can't open yet: under the admin-only rule an admin's device shares them, and
    /// until then they show as not shared with this device (re-review N4). 0 in a personal vault.
    pub fn not_yet_shared(&self, identity: &age::x25519::Identity) -> Result<u32> {
        let Some(signer) = self.signer.clone() else {
            return Ok(0);
        };
        if !self.team {
            return Ok(0);
        }
        let policy = self.sealing_policy();
        let readers = Readers::new(&policy, self)?;
        let mut n = 0u32;
        for path in self.list_secrets()? {
            let Some(id) = secret_of(&path) else { continue };
            // A value nothing references reads as admins only here: never counted for a member.
            if !readers.people(id, || Ok(None))?.contains(&signer.person()) {
                continue;
            }
            let blob = self.guard.read(Path::new(&path))?;
            if crate::crypto::secrets::open(&blob, identity).is_err() {
                n = n.saturating_add(1);
            }
        }
        Ok(n)
    }

    /// Every `secrets/*.age` in the working tree, vault-relative.
    pub(super) fn list_secrets(&self) -> Result<Vec<String>> {
        let dir = self.guard.root.join(SECRETS_DIR);
        let rd = match std::fs::read_dir(&dir) {
            Ok(rd) => rd,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(vec![]),
            Err(e) => return Err(e.into()),
        };
        let mut out = vec![];
        for e in rd {
            let name = e?.file_name().to_string_lossy().into_owned();
            if name.ends_with(".age") && !name.starts_with('.') {
                out.push(format!("{}/{name}", SECRETS_DIR));
            }
        }
        out.sort();
        Ok(out)
    }

    /// A commit failed after the pass re-sealed `resealed`: put back those the change did not
    /// write itself (`mine` stay, as for any failed commit), so no re-sealed blob is left
    /// uncommitted.
    pub(super) fn undo_resealed(&mut self, resealed: &[PathBuf], mine: &[PathBuf]) {
        let only: Vec<PathBuf> = resealed
            .iter()
            .filter(|p| !mine.contains(p))
            .cloned()
            .collect();
        if !only.is_empty() {
            // The commit's own error is the one reported; a file this couldn't put back stays as is.
            let _ = self.undo(&only);
        }
    }

    /// Put `paths` back as HEAD has them (absent there: removed), forget what this pending change
    /// sealed, and reload: a refused change leaves nothing behind. A file whose HEAD version
    /// can't be read is left as it is, never deleted on a guess, and named in the error
    /// (re-review N5).
    pub(super) fn undo(&mut self, paths: &[PathBuf]) -> Result<()> {
        self.sealed.clear();
        let head = self.repo.as_deref().map(|r| r.head()).transpose();
        let mut stuck = vec![];
        for p in paths {
            let rel = p.to_string_lossy().replace('\\', "/");
            let was = match (self.repo.as_deref(), &head) {
                (Some(r), Ok(Some(Some(h)))) => r.read_at(h, &rel),
                (_, Ok(_)) => Ok(None),
                (_, Err(e)) => Err(CoreError::Store(e.to_string())),
            };
            let done = match was {
                Ok(Some(b)) => self.guard.write(p, b),
                Ok(None) => self.guard.remove(p),
                Err(_) => {
                    stuck.push(rel);
                    continue;
                }
            };
            if done.is_err() {
                stuck.push(p.to_string_lossy().into_owned());
            }
            if let Some(dir) = p.parent().filter(|d| *d != Path::new("")) {
                prune_empty_dirs(&self.guard.root.join(dir));
            }
        }
        self.refresh_policy();
        let _ = self.reload();
        if stuck.is_empty() {
            Ok(())
        } else {
            Err(CoreError::Store(format!(
                "{} couldn't be put back as last saved",
                stuck.join(", ")
            )))
        }
    }

    /// `e`, after putting `paths` back: when that fails too, both are said.
    pub(super) fn undone(&mut self, paths: &[PathBuf], e: CoreError) -> CoreError {
        match self.undo(paths) {
            Ok(()) => e,
            Err(u) => CoreError::Store(format!("{e}; and {u}")),
        }
    }

    /// After a sync round applied `applied` (oldest first) on top of `before` (the local head
    /// before it; None: a first checkout, nothing to judge against): when any of them changed a members file (a device or recovery key added or
    /// removed, possibly by a member who could not re-seal the secrets they only view, 15a C1),
    /// re-seal every secret whose readers moved since the change that last wrote it, as one
    /// signed change on top. Only what this device may write and can open: the rest is left for
    /// someone who may. Returns what was re-sealed.
    /// `force`: run even without a members change (a merge kept the other side's re-seal of a
    /// value this side had re-sealed: its recipients are judged again under the merged policy).
    pub(crate) fn reseal_after_incoming(
        &mut self,
        before: Option<&ChangeId>,
        applied: &[ChangeId],
        force: bool,
    ) -> Result<Vec<RotateItem>> {
        if self.signer.is_none() || self.guard.read_only || applied.is_empty() {
            return Ok(vec![]);
        }
        #[cfg(feature = "test-kdf")]
        if std::mem::take(&mut self.fail_auto_reseal) {
            return Err(CoreError::Io(std::io::Error::other("injected")));
        }
        let repo = self.repo.as_deref().ok_or(CoreError::ReadOnlyVault)?;
        let mut members = false;
        for c in applied {
            let parent = repo.parents(c)?.into_iter().next();
            members |= repo
                .changed_paths(parent.as_ref(), c)?
                .iter()
                .any(|p| p.starts_with(crate::policy::MEMBERS_DIR));
        }
        if !members && !force {
            return Ok(vec![]);
        }
        let Some(head) = repo.head()? else {
            return Ok(vec![]);
        };
        let mut fresh: std::collections::HashSet<&ChangeId> = applied.iter().collect();
        // The merge this round made of them, when this device had local changes.
        if before != Some(&head) {
            fresh.insert(&head);
        }
        // Under the admin-only rule: only the device and recovery keys members files changed in
        // `applied`, never who reads what a member moved (review I1). An earlier pass may have
        // left a blob as it was, so it is judged at the change that really wrote it (N4).
        let rule = self.policy.admin_only_secrets
            || self.trusted.as_ref().is_some_and(|t| t.admin_only_secrets);
        // Each blob is judged at the change that made this version of it: walked back from HEAD
        // through the applied changes while a parent holds the same bytes (a merge brings a
        // version from its side). Stopping outside them, at what this device had before; under
        // the rule, at the change that wrote it.
        let mut befores: BTreeMap<String, ChangeId> = BTreeMap::new();
        for path in self.list_secrets()? {
            let bytes = repo.read_at(&head, &path)?;
            if bytes.is_none() {
                continue;
            }
            let mut c = head.clone();
            let mut bytes = bytes;
            while fresh.contains(&c) || rule {
                let parents = repo.parents(&c)?;
                let mut next = None;
                for p in &parents {
                    if repo.read_at(p, &path)? == bytes {
                        next = Some(p.clone());
                        break;
                    }
                }
                match next {
                    Some(p) => c = p,
                    // Under the rule an earlier automatic keys-only re-seal is not where the value
                    // was written: on to the version it re-sealed.
                    None if rule && auto_share(repo, &c)? => {
                        let Some(p) = parents.into_iter().next() else {
                            break;
                        };
                        bytes = repo.read_at(&p, &path)?;
                        if bytes.is_none() {
                            break;
                        }
                        c = p;
                    }
                    None => break,
                }
            }
            if fresh.contains(&c) || before.is_some() || rule {
                befores.insert(path, c);
            }
        }
        // The member keys that changed since each value was written (round 2 I-2), per path.
        let keys = if rule {
            let mut since: BTreeMap<ChangeId, BTreeSet<String>> = BTreeMap::new();
            let mut out: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
            for (path, c) in &befores {
                if !since.contains_key(c) {
                    let range = repo.range(Some(c), &head)?;
                    since.insert(c.clone(), member_key_changes(repo, &range)?);
                }
                out.insert(path.clone(), since[c].clone());
            }
            Some(out)
        } else {
            None
        };
        let (done, _) = self.reseal_pass(Some(&befores), &[], &|_, _| {}, true, keys.as_ref())?;
        if done.is_empty() {
            return Ok(vec![]);
        }
        let paths: Vec<PathBuf> = done.iter().map(|(p, _)| p.clone()).collect();
        let n = paths.len();
        let res = if keys.is_some() {
            // The pass sealed exactly the keys it means to: no follow-up re-seal of what it wrote,
            // which would widen it to every reader again (re-review N4).
            let r = self
                .record(
                    crate::change::Kind::Change,
                    &paths,
                    None,
                    &format!("{AUTO_SHARE} ({n})"),
                )
                .map(|_| ());
            self.sealed.clear();
            r
        } else {
            self.commit("secrets", "reseal", paths.clone(), Some(format!("({n})")))
                .map(|_| ())
        };
        if let Err(e) = res {
            return Err(self.undone(&paths, e));
        }
        Ok(done.into_iter().map(|(_, i)| i).collect())
    }

    /// Tests (feature `test-kdf`): the next automatic re-seal fails as an I/O error would.
    #[cfg(feature = "test-kdf")]
    pub fn fail_next_auto_reseal(&mut self) {
        self.fail_auto_reseal = true;
    }

    /// Before pushing this device's queued local changes on top of the trusted head `trusted`:
    /// re-seal every secret whose readers moved between the two (an incoming removal, grant or
    /// host move under a secret these changes wrote; or a local one over a secret that came in).
    /// A blob the trusted head has as is is judged against the readers there; any other against
    /// the local change that last wrote it, so a second round finds nothing to do. When anything
    /// needed re-sealing, or a queued change holds a secret version sealed to someone who doesn't
    /// read it now, the queued changes (never pushed) are replaced by one signed change on the
    /// trusted head: no version readable by a removed party goes out. Returns what was re-sealed.
    pub(crate) fn reseal_queued(&mut self, trusted: &ChangeId) -> Result<Vec<RotateItem>> {
        let Some(signer) = self.signer.clone() else {
            return Ok(vec![]);
        };
        if self.guard.read_only {
            return Ok(vec![]);
        }
        self.recover_squash()?;
        let repo = self.repo.as_deref().ok_or(CoreError::ReadOnlyVault)?;
        let Some(head) = repo.head()? else {
            return Ok(vec![]);
        };
        let local = repo.range(Some(trusted), &head)?;
        if local.is_empty() {
            return Ok(vec![]);
        }
        let mut befores = BTreeMap::new();
        let mut history = vec![];
        let mut own = 0;
        for c in local.into_iter().rev() {
            let parents = repo.parents(&c)?;
            let [parent] = parents.as_slice() else {
                continue;
            };
            own += 1;
            for path in repo.changed_paths(Some(parent), &c)? {
                if secret_of(&path).is_none() {
                    continue;
                }
                if repo.read_at(&c, &path)?.is_some() {
                    history.push((path.clone(), c.clone()));
                }
                if !befores.contains_key(&path)
                    && repo.read_at(trusted, &path)? != repo.read_at(&head, &path)?
                {
                    befores.insert(path, c.clone());
                }
            }
        }
        for path in self.list_secrets()? {
            befores.entry(path).or_insert_with(|| trusted.clone());
        }
        let stale = self.stale_history(&*signer, &history)?;
        let (resealed, _) = self.reseal_pass(Some(&befores), &[], &|_, _| {}, false, None)?;
        if resealed.is_empty() && !stale {
            return Ok(vec![]);
        }
        let paths: Vec<PathBuf> = resealed.iter().map(|(p, _)| p.clone()).collect();
        if let Err(e) = self.squash_onto(trusted, &paths, own) {
            return Err(self.undone(&paths, e));
        }
        Ok(resealed.into_iter().map(|(_, i)| i).collect())
    }

    /// Does any `(path, change)` hold a secret version sealed to readers other than its readers
    /// now (under the sealing policy, in the working tree)?
    fn stale_history(&self, signer: &dyn Signer, history: &[(String, ChangeId)]) -> Result<bool> {
        if history.is_empty() {
            return Ok(false);
        }
        let repo = self.repo.as_deref().ok_or(CoreError::ReadOnlyVault)?;
        let store: &dyn VaultStore = repo;
        let sealing = self.sealing_policy();
        let policy: &Policy = &sealing;
        let now = Readers::new(policy, self)?;
        let own = self.own_keys(signer);
        for (path, c) in history {
            let Some(id) = secret_of(path) else { continue };
            let creator = creator_of(policy, store, c, path).ok().flatten();
            let then_policy = Policy::load(&At { store, at: Some(c) })?;
            let then = Readers::new(&then_policy, &At { store, at: Some(c) })?;
            let mut was = then.keys(&then.people(id, || Ok(creator))?);
            was.extend(own.clone());
            let mut is = now.keys(&now.people(id, || Ok(creator))?);
            is.extend(own.clone());
            if names(&was) != names(&is) {
                return Ok(true);
            }
        }
        Ok(false)
    }

    /// Replace the queued changes on top of `trusted` with one signed change: their content as
    /// HEAD has it, plus the `resealed` blobs (written, not committed). Nothing else in the
    /// working tree rides along. The old head is kept under a stamped `SQUASHING` ref first and
    /// the ref is deleted only once the change is made or the branch is back on the old head;
    /// anything else (a crash) leaves it for `recover_squash`.
    fn squash_onto(
        &mut self,
        trusted: &ChangeId,
        resealed: &[PathBuf],
        count: usize,
    ) -> Result<()> {
        let repo = self.repo.as_deref().ok_or(CoreError::ReadOnlyVault)?;
        let head = repo
            .head()?
            .ok_or_else(|| CoreError::Internal("no local head to squash".into()))?;
        let fresh: BTreeSet<String> = resealed
            .iter()
            .map(|p| p.to_string_lossy().replace('\\', "/"))
            .collect();
        let mut paths: BTreeSet<String> = repo
            .changed_paths(Some(trusted), &head)?
            .into_iter()
            .collect();
        paths.extend(fresh.iter().cloned());
        let mut files = vec![];
        for p in paths {
            let rel = PathBuf::from(&p);
            let bytes = if fresh.contains(&p) {
                Some(self.guard.read(&rel)?)
            } else {
                repo.read_at(&head, &p)?
            };
            files.push((rel, bytes));
        }
        let stamp = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or_default();
        let mut tag = stamp.to_string();
        let mut i = 1;
        while repo.get_ref(&format!("{SQUASHING}{tag}"))?.is_some() {
            tag = format!("{stamp}-{i}");
            i += 1;
        }
        let (name, base) = (format!("{SQUASHING}{tag}"), format!("{SQUASH_BASE}{tag}"));
        let repo = self.repo_mut()?;
        repo.set_ref(&name, Some(&head))?;
        repo.set_ref(&base, Some(trusted))?;
        repo.reset_to(trusted)?;
        #[cfg(test)]
        if self.crash_after_reset {
            return Err(CoreError::Internal("injected crash".into()));
        }
        let res = (|| -> Result<ChangeId> {
            for (rel, b) in &files {
                match b {
                    Some(b) => self.guard.write(rel, b)?,
                    None => self.guard.remove(rel)?,
                }
            }
            let rels: Vec<PathBuf> = files.iter().map(|(r, _)| r.clone()).collect();
            let what = if count == 1 { "change" } else { "changes" };
            self.record(
                crate::change::Kind::Change,
                &rels,
                None,
                &format!("vault: {count} queued {what}, re-encrypted for the current members"),
            )
        })();
        self.sealed.clear();
        let settled = match &res {
            Ok(_) => true,
            Err(_) => self.repo_mut().and_then(|r| r.reset_to(&head)).is_ok(),
        };
        // A leftover pair is harmless (`recover_squash` only restores onto an untouched base),
        // but a failed delete is still reported.
        let cleanup = if settled {
            self.repo_mut()
                .and_then(|r| r.set_ref(&name, None).and_then(|()| r.set_ref(&base, None)))
        } else {
            Ok(())
        };
        let reloaded = self.reload();
        res?;
        cleanup?;
        reloaded
    }

    /// Deal with each squash a crash or a failed clean-up left behind (`SQUASHING` ref, with its
    /// `SQUASH_BASE` under the same stamp), newest first:
    /// - HEAD is still its base (nothing happened since): put the branch, index and files back on
    ///   the kept head, drop both refs, report `recovered`;
    /// - the kept head is already in HEAD's history: drop both refs;
    /// - otherwise the branch moved on: never reset; keep both refs and report `kept_aside`.
    pub(super) fn recover_squash(&mut self) -> Result<()> {
        let repo = self.repo_mut()?;
        let bases: BTreeMap<String, ChangeId> = repo
            .refs_under(SQUASH_BASE)?
            .into_iter()
            .map(|(n, c)| (n[SQUASH_BASE.len()..].to_owned(), c))
            .collect();
        let mut kept: Vec<(String, ChangeId)> = repo
            .refs_under(SQUASHING)?
            .into_iter()
            .map(|(n, c)| (n[SQUASHING.len()..].to_owned(), c))
            .collect();
        // Newest first, by the stamp's number (then its -N), not by name.
        let order = |t: &str| {
            let (a, b) = t.split_once('-').unwrap_or((t, "0"));
            (
                a.parse::<u128>().unwrap_or(0),
                b.parse::<u64>().unwrap_or(0),
            )
        };
        kept.sort_by_key(|(t, _)| std::cmp::Reverse(order(t)));
        let mut restored = false;
        for (tag, to) in kept {
            let repo = self.repo_mut()?;
            let head = repo.head()?;
            let drop_both = |r: &mut dyn VaultStore| -> Result<()> {
                r.set_ref(&format!("{SQUASHING}{tag}"), None)?;
                r.set_ref(&format!("{SQUASH_BASE}{tag}"), None)
            };
            if head.is_some() && head.as_ref() == bases.get(&tag) {
                repo.reset_to(&to)?;
                drop_both(repo)?;
                restored = true;
            } else if head
                .as_ref()
                .map_or(Ok(false), |h| repo.is_ancestor(&to, h))?
            {
                drop_both(repo)?;
            } else {
                self.kept_aside = true;
            }
        }
        // A base whose squash ref is gone has nothing to guard.
        let repo = self.repo_mut()?;
        let live: BTreeSet<String> = repo
            .refs_under(SQUASHING)?
            .into_iter()
            .map(|(n, _)| n[SQUASHING.len()..].to_owned())
            .collect();
        for tag in bases.keys().filter(|t| !live.contains(*t)) {
            repo.set_ref(&format!("{SQUASH_BASE}{tag}"), None)?;
        }
        if restored {
            self.sealed.clear();
            self.recovered = true;
            self.reload()?;
        }
        Ok(())
    }

    /// Whether queued changes were put back after an interrupted re-encryption since the last
    /// call ("Recovered your unsynced changes after an interrupted re-encryption").
    pub fn take_recovered(&mut self) -> bool {
        std::mem::take(&mut self.recovered)
    }

    /// Whether an interrupted re-encryption's changes are kept aside (the branch moved on since).
    pub fn take_kept_aside(&mut self) -> bool {
        std::mem::take(&mut self.kept_aside)
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use secrecy::SecretString;

    use super::*;
    use crate::crypto::KeyStore;
    use crate::model::{FolderPath, Host, Proxy, ProxyKind};
    use crate::policy::{Device, Grant, Level, Member};
    use crate::store::GitStore;

    fn keys(name: &str) -> (tempfile::TempDir, Arc<KeyStore>) {
        let d = tempfile::TempDir::new().unwrap();
        let (ks, _) =
            KeyStore::create_with_work_factor(d.path(), &SecretString::from("p"), name, 1).unwrap();
        (d, Arc::new(ks))
    }

    fn proxied(v: &mut Vault, label: &str, to: &[age::x25519::Recipient]) {
        v.batch(
            |_| format!("add {label}"),
            |v| {
                let (s, _) = v.put_secret(SecretString::from("pw"), to)?;
                let h = Host {
                    detect_os: None,
                    agent_forward: None,
                    totp: None,
                    id: EntityId::new(),
                    slug: String::new(),
                    label: label.into(),
                    hostname: "h.example.com".into(),
                    port: None,
                    username: None,
                    identity: None,
                    no_identity: false,
                    proxy: Some(Proxy {
                        kind: ProxyKind::Socks5,
                        host: "p.example.com".into(),
                        port: 1080,
                        username: None,
                        password: Some(s),
                    }),
                    no_proxy: false,
                    no_startup_snippet: false,
                    jump: None,
                    env: Default::default(),
                    startup_snippet: None,
                    tags: vec![],
                    terminal: None,
                };
                v.put_host(&FolderPath::new(vec!["prod".into()])?, h)
            },
        )
        .unwrap();
    }

    /// A team vault with a trusted head and two queued changes that need a squash, then a squash
    /// "crashed" right after the branch moved: (dir, keys, vault, trusted, queued head).
    struct Crashed {
        d: tempfile::TempDir,
        _k: [tempfile::TempDir; 2],
        priya: Arc<KeyStore>,
        v: Vault,
        trusted: ChangeId,
        queued: ChangeId,
    }

    fn crashed() -> Crashed {
        let (kp, priya) = keys("priya");
        let (ka, ana) = keys("ana");
        let d = tempfile::TempDir::new().unwrap();
        let mut v =
            Vault::create_team(d.path(), "team", priya.clone(), &priya.recovery_recipient())
                .unwrap();
        v.put_members(&Member {
            id: ana.person(),
            slug: "ana".into(),
            name: "Ana".into(),
            role: Role::Member,
            recovery: ana.recovery_recipient().to_string(),
            devices: vec![Device {
                id: ana.device_id(),
                name: "ana".into(),
                age: ana.device_recipient().to_string(),
                ssh: ana.signing_public_key().to_openssh().unwrap(),
                added: 1,
                added_by: None,
            }],
        })
        .unwrap();
        v.put_access(&[Grant {
            person: ana.person(),
            area: "prod/".into(),
            level: Level::Viewer,
        }])
        .unwrap();
        let to = [priya.device_recipient()];
        proxied(&mut v, "Web", &to);
        let trusted = v.store().unwrap().head().unwrap().unwrap();
        // Queued: a host whose secret is sealed to Ana, then Ana's removal.
        proxied(&mut v, "Cache", &to);
        v.remove_member(ana.person()).unwrap();
        let queued = v.store().unwrap().head().unwrap().unwrap();

        v.crash_after_reset = true;
        assert!(v.reseal_queued(&trusted).is_err());
        v.crash_after_reset = false;
        let st = v.store().unwrap();
        assert_eq!(
            st.head().unwrap(),
            Some(trusted.clone()),
            "the branch had moved"
        );
        assert_eq!(st.refs_under(SQUASHING).unwrap().len(), 1);
        assert_eq!(st.refs_under(SQUASH_BASE).unwrap().len(), 1);
        Crashed {
            d,
            _k: [kp, ka],
            priya,
            v,
            trusted,
            queued,
        }
    }

    fn reopen(c: &Crashed) -> Vault {
        let signer: Arc<dyn Signer + Send + Sync> = c.priya.clone();
        Vault::open(c.d.path(), Some(signer)).unwrap()
    }

    fn refs(v: &Vault) -> usize {
        let st = v.store().unwrap();
        st.refs_under(SQUASHING).unwrap().len() + st.refs_under(SQUASH_BASE).unwrap().len()
    }

    #[test]
    fn an_interrupted_squash_puts_the_queued_changes_back_at_open() {
        let c = crashed();
        let (trusted, queued) = (c.trusted.clone(), c.queued.clone());
        drop(c.v);
        let c = Crashed {
            v: Vault::open(c.d.path(), None).unwrap(),
            ..c
        };
        let mut v = reopen(&c);
        let st = v.store().unwrap();
        assert_eq!(st.head().unwrap(), Some(queued.clone()));
        assert_eq!(refs(&v), 0);
        assert!(
            v.hosts().any(|(_, h)| h.label == "Cache"),
            "files are back too"
        );
        assert!(v.take_recovered());
        assert!(!v.take_recovered(), "reported once");

        // The next try squashes, and leaves no ref behind.
        v.reseal_queued(&trusted).unwrap();
        let st = v.store().unwrap();
        let head = st.head().unwrap().unwrap();
        assert_eq!(st.range(Some(&trusted), &head).unwrap().len(), 1);
        assert_eq!(refs(&v), 0);
    }

    #[test]
    fn a_stale_squash_ref_never_runs_the_branch_backwards() {
        let mut c = crashed();
        // The branch moved on after the failed squash: a new local change on the trusted head.
        proxied(&mut c.v, "Later", &[c.priya.device_recipient()]);
        let later = c.v.store().unwrap().head().unwrap().unwrap();
        drop(c.v);
        let c = Crashed {
            v: Vault::open(c.d.path(), None).unwrap(),
            ..c
        };
        let mut v = reopen(&c);
        assert_eq!(v.store().unwrap().head().unwrap(), Some(later));
        assert!(v.hosts().any(|(_, h)| h.label == "Later"));
        assert_eq!(refs(&v), 2, "kept aside, both refs");
        assert!(!v.take_recovered());
        assert!(v.take_kept_aside());
    }

    #[test]
    fn a_squash_ref_already_contained_is_dropped() {
        let c = crashed();
        let st = c.v.store().unwrap();
        let stamp = st.refs_under(SQUASHING).unwrap()[0].0[SQUASHING.len()..].to_owned();
        drop(c.v);
        let mut g = GitStore::open(c.d.path()).unwrap();
        // As if the branch were put back by hand: the kept head is HEAD.
        g.reset_to(&c.queued).unwrap();
        drop(g);
        let c = Crashed {
            v: Vault::open(c.d.path(), None).unwrap(),
            ..c
        };
        let mut v = reopen(&c);
        assert_eq!(v.store().unwrap().head().unwrap(), Some(c.queued.clone()));
        assert_eq!(refs(&v), 0, "{stamp}");
        assert!(!v.take_recovered() && !v.take_kept_aside());
    }

    #[test]
    fn the_next_squash_recovers_first_in_the_same_process() {
        let mut c = crashed();
        c.v.reseal_queued(&c.trusted).unwrap();
        assert!(c.v.take_recovered());
        let st = c.v.store().unwrap();
        let head = st.head().unwrap().unwrap();
        assert_eq!(st.range(Some(&c.trusted), &head).unwrap().len(), 1);
        assert!(st.is_ancestor(&c.trusted, &head).unwrap());
        assert_eq!(refs(&c.v), 0);
        assert!(c.v.hosts().any(|(_, h)| h.label == "Cache"));
    }
}
