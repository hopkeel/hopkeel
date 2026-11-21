//! Re-sealing secrets when who may read them changes (spec §6.4), in the same change as the
//! cause. An age blob does not name its recipients, so "changed" is computed: the readers before
//! the change (at HEAD, or what this pending change already sealed a blob to) against the readers
//! after it, under the trusted policy (§6.5).

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use secrecy::SecretSlice;

use super::{prune_empty_dirs, Vault};
use crate::change::Signer;
use crate::model::EntityId;
use crate::policy::{creator_of, may_write, Policy, Role, RotateItem};
use crate::policy::{secret_of, Readers};
use crate::store::{ChangeId, VaultStore};
use crate::vault::paths::{HOSTS_DIR, IDENTITIES_DIR, KEYS_DIR, SECRETS_DIR};
use crate::verify::At;
use crate::{CoreError, Result};

type Keys = BTreeMap<String, age::x25519::Recipient>;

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
}

/// Is `s` an admin device of `p`?
pub(super) fn is_admin(p: &Policy, s: &dyn Signer) -> bool {
    p.device_by_key(&s.public_key())
        .is_some_and(|(m, d)| m.role == Role::Admin && m.id == s.person() && d.id == s.device())
}

fn names(k: &Keys) -> BTreeSet<String> {
    k.keys().cloned().collect()
}

impl Vault {
    /// The policy secrets are sealed under. In a team vault that is the trusted head's, plus this
    /// device's own policy edits only when it is an admin there (only then will its edits
    /// verify); a policy read from anything else never chooses a recipient (§6.5).
    pub(super) fn sealing_policy(&self) -> &Policy {
        match (&self.trusted, &self.signer) {
            (Some(t), Some(s)) if self.team && !is_admin(t, &**s) => t,
            _ => &self.policy,
        }
    }

    /// This device and its recovery key: in a personal vault every secret is sealed to them,
    /// whatever its members file says (a provisional entry has no age key).
    fn own_keys(&self, s: &dyn Signer) -> Keys {
        if self.team {
            return Keys::new();
        }
        let r = s.age_recipient();
        let mut out = Keys::from([(r.to_string(), r)]);
        if let Some(r) = s.recovery() {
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
            let r = Readers::new(self.sealing_policy(), self)?;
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
            .reseal_pass(None, &[], progress)?
            .into_iter()
            .map(|(p, _)| p)
            .collect();
        if paths.is_empty() {
            return Ok(paths);
        }
        let n = paths.len();
        self.commit("secrets", "reseal", paths, Some(format!("({n})")))
    }

    /// The automatic pass for a pending change writing `paths`: skipped when none of them can move
    /// who reads a secret (tunnels, snippets, views, `known_hosts`).
    pub(super) fn reseal_for(&mut self, paths: &[PathBuf]) -> Result<Vec<PathBuf>> {
        let dirs = [HOSTS_DIR, IDENTITIES_DIR, KEYS_DIR, SECRETS_DIR, ".hopkeel"];
        if !paths.iter().any(|p| dirs.iter().any(|d| p.starts_with(d))) {
            return Ok(vec![]);
        }
        Ok(self
            .reseal_pass(None, paths, &|_, _| {})?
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
    pub(super) fn reseal_pass(
        &mut self,
        befores: Option<&BTreeMap<String, ChangeId>>,
        written: &[PathBuf],
        progress: &dyn Fn(usize, usize),
    ) -> Result<Vec<(PathBuf, RotateItem)>> {
        let Some(signer) = self.signer.clone() else {
            return Ok(vec![]);
        };
        if self.guard.read_only {
            return Ok(vec![]);
        }
        let todo = self.plan(&*signer, befores, written)?;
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
            },
        ) in todo.into_iter().enumerate()
        {
            // Checked before anything is opened: no plaintext for a change peers would refuse.
            if !writable {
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
                crate::crypto::secrets::open(&self.guard.read(&rel)?, identity)
                    .map_err(|_| refused())?;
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
        Ok(done)
    }

    /// Which secrets need re-sealing, to what, with each one's label; refuses up front when the
    /// result would lock everyone out or peers would refuse this device writing it.
    fn plan(
        &self,
        signer: &dyn Signer,
        befores: Option<&BTreeMap<String, ChangeId>>,
        written: &[PathBuf],
    ) -> Result<Vec<Planned>> {
        let repo = self.repo.as_ref().ok_or(CoreError::ReadOnlyVault)?;
        let store: &dyn VaultStore = repo;
        let head = store.head()?;
        let all: Vec<String> = match befores {
            Some(b) => b.keys().cloned().collect(),
            None => self.list_secrets()?,
        };
        if all.is_empty() {
            return Ok(vec![]);
        }
        let policy = self.sealing_policy();
        let after = Readers::new(policy, self)?;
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
        let mut out = vec![];
        for path in all {
            let Some(id) = secret_of(&path) else { continue };
            let rel = PathBuf::from(&path);
            if !self.guard.occupied(&rel) {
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
                (None, _) if written.contains(&rel) => BTreeSet::new(),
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
            let writable =
                !self.team || admin || self.may_reseal(policy, signer, &path, &mut creator)?;
            out.push(Planned {
                rel,
                id,
                to,
                label,
                item,
                writable,
            });
        }
        Ok(out)
    }

    /// Would peers accept this (non-admin) device writing `path` from HEAD to the working tree?
    fn may_reseal(
        &self,
        policy: &Policy,
        signer: &dyn Signer,
        path: &str,
        creator: &mut dyn FnMut() -> Result<Option<EntityId>>,
    ) -> Result<bool> {
        let Some((member, device)) = policy.device_by_key(&signer.public_key()) else {
            return Ok(false);
        };
        let repo = self.repo.as_ref().ok_or(CoreError::ReadOnlyVault)?;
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
            self,
            &creator_of_secret,
        )
    }

    /// Every `secrets/*.age` in the working tree, vault-relative.
    fn list_secrets(&self) -> Result<Vec<String>> {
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
            self.undo(&only);
        }
    }

    /// Put `paths` back as HEAD has them (absent there: removed), forget what this pending change
    /// sealed, and reload: a refused change leaves nothing behind. Best effort per file.
    pub(super) fn undo(&mut self, paths: &[PathBuf]) {
        self.sealed.clear();
        let head = self.repo.as_ref().and_then(|r| r.head().ok().flatten());
        for p in paths {
            let rel = p.to_string_lossy().replace('\\', "/");
            let was = match (&self.repo, &head) {
                (Some(r), Some(h)) => r.read_at(h, &rel).ok().flatten(),
                _ => None,
            };
            let _ = match was {
                Some(b) => self.guard.write(p, b),
                None => self.guard.remove(p),
            };
            if let Some(dir) = p.parent().filter(|d| *d != Path::new("")) {
                prune_empty_dirs(&self.guard.root.join(dir));
            }
        }
        self.refresh_policy();
        let _ = self.reload();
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
        let repo = self.repo.as_ref().ok_or(CoreError::ReadOnlyVault)?;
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
        let resealed = self.reseal_pass(Some(&befores), &[], &|_, _| {})?;
        if resealed.is_empty() && !stale {
            return Ok(vec![]);
        }
        let paths: Vec<PathBuf> = resealed.iter().map(|(p, _)| p.clone()).collect();
        if let Err(e) = self.squash_onto(trusted, &paths, own) {
            self.undo(&paths);
            return Err(e);
        }
        Ok(resealed.into_iter().map(|(_, i)| i).collect())
    }

    /// Does any `(path, change)` hold a secret version sealed to readers other than its readers
    /// now (under the sealing policy, in the working tree)?
    fn stale_history(&self, signer: &dyn Signer, history: &[(String, ChangeId)]) -> Result<bool> {
        if history.is_empty() {
            return Ok(false);
        }
        let repo = self.repo.as_ref().ok_or(CoreError::ReadOnlyVault)?;
        let store: &dyn VaultStore = repo;
        let policy = self.sealing_policy();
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

    /// Replace the queued changes on top of `trusted` with one signed change holding the working
    /// tree (with `resealed` written but not committed). The old head is kept under a ref until
    /// that change is made; on failure the branch goes back to it.
    fn squash_onto(
        &mut self,
        trusted: &ChangeId,
        resealed: &[PathBuf],
        count: usize,
    ) -> Result<()> {
        const KEEP: &str = "refs/hopkeel/squashing";
        let repo = self.git_mut()?;
        let head = repo
            .head()?
            .ok_or_else(|| CoreError::Internal("no local head to squash".into()))?;
        let mut paths: BTreeSet<String> = repo
            .changed_paths(Some(trusted), &head)?
            .into_iter()
            .collect();
        paths.extend(
            resealed
                .iter()
                .map(|p| p.to_string_lossy().replace('\\', "/")),
        );
        let mut files = vec![];
        for p in paths {
            let rel = PathBuf::from(&p);
            match self.guard.read(&rel) {
                Ok(b) => files.push((rel, Some(b))),
                Err(CoreError::NotFound(_)) => files.push((rel, None)),
                Err(e) => return Err(e),
            }
        }
        let repo = self.git_mut()?;
        repo.set_ref(KEEP, Some(&head))?;
        repo.reset_to(trusted)?;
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
        let repo = self.git_mut()?;
        if res.is_err() {
            let _ = repo.reset_to(&head);
        }
        let _ = repo.set_ref(KEEP, None);
        let reloaded = self.reload();
        res?;
        reloaded
    }
}
