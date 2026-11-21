//! Change-set verification (M3-R4, M3-R5, M3-R8, M3-R9). A change is judged only from its
//! manifest, its real commit and the policy at trusted points; never from its own after-tree's
//! members, and never from git's gpgsig.

mod trust;

use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::rc::Rc;

use sha2::Digest;

use crate::change::{extract, Kind, Signed};
use crate::merge::{merge3, Merged};
use crate::model::EntityId;
use crate::policy::{creator_of, may_write, Device, Member, Policy, Role, Tree};
use crate::store::{ChangeId, VaultStore};
use crate::vault::paths::{
    HOSTS_DIR, IDENTITIES_DIR, KEYS_DIR, KNOWN_HOSTS_DIR, SECRETS_DIR, TUNNELS_DIR,
};
use crate::Result;

pub use trust::{accept, advance, endorse_refusal, first_use, Advance, FirstUse, TrustState};

/// Why a change is not verified. Carries names and paths, never file contents.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Reason {
    NoManifest,
    BadSignature,
    UnknownDevice,
    ParentsMismatch,
    ManifestMismatch,
    OutsideGrants {
        person: String,
        path: String,
    },
    PolicyByNonAdmin,
    UntrustedParent,
    BadAnchor,
    AccessChangedSince {
        person: String,
    },
    /// Holds a file over the vault's size cap: never read, so never judged or applied.
    TooLarge {
        path: String,
    },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Verdict {
    Verified { person: EntityId, device: EntityId },
    Unverified(Reason),
}

/// A check that either passes or yields the reason it failed.
type Check<T> = std::result::Result<T, Reason>;

/// Unwraps a `Check` inside a fn returning `Result<Verdict>`.
macro_rules! check {
    ($e:expr) => {
        match $e {
            Ok(v) => v,
            Err(r) => return Ok(Verdict::Unverified(r)),
        }
    };
}

/// Judges one change. `policy_at(x)` must give the policy at x's nearest trusted
/// ancestor-or-self; it is called with the change's parent (a plain change), each parent (a
/// merge) or the endorsed change (an endorse). `trusted(x)` says whether x is trusted.
///
/// A plain change or merge needs every parent trusted. An anchor verifies only as genesis, signed
/// by an admin its own tree lists, listing every file; binding it to the admins trusted on first
/// use is up to the caller ([`advance`] does). The manifest's vault id is not checked here (no
/// vault is known); [`advance`] checks it.
pub fn verify_change(
    store: &dyn VaultStore,
    id: &ChangeId,
    policy_at: &dyn Fn(&ChangeId) -> Result<Policy>,
    trusted: &dyn Fn(&ChangeId) -> bool,
) -> Result<Verdict> {
    let judge = Judge::new(store, None);
    judge.verdict(id, &|c| policy_at(c).map(Rc::new), trusted, true)
}

/// Who signed a change the verifier vouches for in its own right: names from the policy it was
/// judged under.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SignedBy {
    pub person: String,
    pub device: String,
}

/// Change `id` judged in its own right (signature, device, parents, files and grants) under the
/// policy at each point it builds on; `head` is the trusted head, for which parents are trusted.
/// The signer when it verifies, else why not. A change trusted only because this device accepted
/// it, or because someone endorsed it, may carry a forged manifest naming anyone: never name its
/// manifest's person without this.
pub fn verified_signer(
    store: &dyn VaultStore,
    id: &ChangeId,
    head: Option<&ChangeId>,
) -> Result<std::result::Result<SignedBy, Reason>> {
    let policy_at = |c: &ChangeId| crate::sync::policy_at(store, c);
    let trusted = |x: &ChangeId| head.is_some_and(|h| store.is_ancestor(x, h).unwrap_or(false));
    Ok(match verify_change(store, id, &policy_at, &trusted)? {
        Verdict::Verified { person, device } => {
            let at = match store.parents(id)?.first() {
                Some(p) => policy_at(p)?,
                None => policy_at(id)?,
            };
            match at.member(person) {
                Some(m) => Ok(SignedBy {
                    person: m.name.clone(),
                    device: m
                        .devices
                        .iter()
                        .find(|d| d.id == device)
                        .map(|d| d.name.clone())
                        .unwrap_or_default(),
                }),
                None => Err(Reason::UnknownDevice),
            }
        }
        Verdict::Unverified(r) => Err(r),
    })
}

pub(crate) type PolicyAt<'a> = dyn Fn(&ChangeId) -> Result<Rc<Policy>> + 'a;

/// Verifies changes over one store, caching what is costly for the length of one pass.
pub(crate) struct Judge<'a> {
    store: &'a dyn VaultStore,
    vault: Option<EntityId>,
    /// Every policy handed in stays alive here, so its address is a stable cache key.
    held: RefCell<Vec<Rc<Policy>>>,
    /// (policy address, before change, secret) → its creator.
    creators: RefCell<HashMap<(usize, ChangeId, EntityId), Option<EntityId>>>,
    /// (a, b) → the policy if a were merged with b.
    merged: RefCell<HashMap<(ChangeId, ChangeId), Rc<Policy>>>,
}

pub(crate) fn sha256_hex(b: &[u8]) -> String {
    data_encoding::HEXLOWER.encode(&sha2::Sha256::digest(b))
}

/// Under the vault's own metadata directory (members, access, vault settings).
pub(crate) fn is_policy_path(p: &str) -> bool {
    p.starts_with(".hopkeel/")
}

fn is_change_id(s: &str) -> bool {
    s.len() == 40
        && s.bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

/// A person's display name for a reason: the name, or the id when it has none.
pub(crate) fn name_of(p: &Policy, person: EntityId) -> String {
    p.member(person)
        .map(|m| m.name.clone())
        .filter(|n| !n.is_empty())
        .unwrap_or_else(|| person.to_string())
}

/// The tree as of a change, or the empty tree.
pub(crate) struct At<'a> {
    pub(crate) store: &'a dyn VaultStore,
    pub(crate) at: Option<&'a ChangeId>,
}

impl Tree for At<'_> {
    fn read(&self, path: &str) -> Result<Option<Vec<u8>>> {
        self.at.map_or(Ok(None), |c| self.store.read_at(c, path))
    }
    fn list(&self) -> Result<Vec<String>> {
        self.at.map_or(Ok(vec![]), |c| self.store.list_at(c))
    }
}

/// A tree with some files replaced (`None`: removed).
struct Overlay<'a> {
    base: At<'a>,
    files: BTreeMap<String, Option<Vec<u8>>>,
}

impl Tree for Overlay<'_> {
    fn read(&self, path: &str) -> Result<Option<Vec<u8>>> {
        match self.files.get(path) {
            Some(f) => Ok(f.clone()),
            None => self.base.read(path),
        }
    }
    fn list(&self) -> Result<Vec<String>> {
        let mut all: BTreeSet<String> = self.base.list()?.into_iter().collect();
        for (p, f) in &self.files {
            match f {
                Some(_) => all.insert(p.clone()),
                None => all.remove(p),
            };
        }
        Ok(all.into_iter().collect())
    }
}

impl<'a> Judge<'a> {
    pub(crate) fn new(store: &'a dyn VaultStore, vault: Option<EntityId>) -> Self {
        Judge {
            store,
            vault,
            held: RefCell::default(),
            creators: RefCell::default(),
            merged: RefCell::default(),
        }
    }

    fn hold(&self, p: Rc<Policy>) -> Rc<Policy> {
        self.held.borrow_mut().push(p.clone());
        p
    }

    /// path → sha256 (None: deleted) of every path that differs from `from` to `to`.
    fn diff(
        &self,
        from: Option<&ChangeId>,
        to: &ChangeId,
    ) -> Result<BTreeMap<String, Option<String>>> {
        let mut out = BTreeMap::new();
        for p in self.store.changed_paths(from, to)? {
            let h = self.store.read_at(to, &p)?.map(|b| sha256_hex(&b));
            out.insert(p, h);
        }
        Ok(out)
    }

    /// The signer as `p` lists it: the manifest's person and device, holding the one key that
    /// signed it, unshared with any other device.
    fn signer<'p>(p: &'p Policy, s: &Signed) -> Check<(&'p Member, &'p Device)> {
        let m = p.member(s.manifest.person).ok_or(Reason::UnknownDevice)?;
        let d = m
            .devices
            .iter()
            .find(|d| d.id == s.manifest.device)
            .ok_or(Reason::UnknownDevice)?;
        let key = ssh_key::PublicKey::from_openssh(&d.ssh).map_err(|_| Reason::UnknownDevice)?;
        if p.device_by_key(&key).map(|(m, d)| (m.id, d.id)) != Some((m.id, d.id)) {
            return Err(Reason::UnknownDevice);
        }
        s.verify_signature(&key).map_err(|_| Reason::BadSignature)?;
        Ok((m, d))
    }

    /// The secret's creator, judged at `before` (never at the change being verified).
    fn creator(
        &self,
        p: &Rc<Policy>,
        before: Option<&ChangeId>,
        secret: EntityId,
    ) -> Option<EntityId> {
        let at = before?;
        let key = (Rc::as_ptr(p) as usize, at.clone(), secret);
        if let Some(c) = self.creators.borrow().get(&key) {
            return *c;
        }
        // A creator that cannot be established (unreadable manifest, store error) is none:
        // the secret then stays admins-only, which fails closed.
        let path = format!("{SECRETS_DIR}/{secret}.age");
        let c = creator_of(p, self.store, at, &path).ok().flatten();
        self.creators.borrow_mut().insert(key, c);
        c
    }

    /// May the signer, as `p` lists them, write every one of `paths` from `before` to `after`?
    fn writes(
        &self,
        p: &Rc<Policy>,
        s: &Signed,
        paths: &[String],
        before: Option<&ChangeId>,
        after: &ChangeId,
    ) -> Result<Check<()>> {
        let (member, device) = match Self::signer(p, s) {
            Ok(x) => x,
            Err(r) => return Ok(Err(r)),
        };
        let b = At {
            store: self.store,
            at: before,
        };
        let a = At {
            store: self.store,
            at: Some(after),
        };
        let creator = |secret: EntityId| Ok(self.creator(p, before, secret));
        for path in paths {
            if !may_write(p, member, device, path, &b, &a, &creator)? {
                let admin = p.member(member.id).is_some_and(|m| m.role == Role::Admin);
                return Ok(Err(if is_policy_path(path) && !admin {
                    Reason::PolicyByNonAdmin
                } else {
                    Reason::OutsideGrants {
                        person: name_of(p, member.id),
                        path: path.clone(),
                    }
                }));
            }
        }
        Ok(Ok(()))
    }

    /// The manifest's file list as a map; None when it names a path twice.
    fn listed(s: &Signed) -> Option<BTreeMap<String, Option<String>>> {
        let mut out = BTreeMap::new();
        for f in &s.manifest.files {
            if out.insert(f.path.clone(), f.sha256.clone()).is_some() {
                return None;
            }
        }
        Some(out)
    }

    fn files_match(&self, s: &Signed, from: Option<&ChangeId>, to: &ChangeId) -> Result<Check<()>> {
        Ok(if Self::listed(s) == Some(self.diff(from, to)?) {
            Ok(())
        } else {
            Err(Reason::ManifestMismatch)
        })
    }

    /// `side`: also re-judge, for a merge, each side's changes under the policy the other side
    /// brings (revocation wins, whatever order the changes are walked in).
    pub(crate) fn verdict(
        &self,
        id: &ChangeId,
        policy_at: &PolicyAt<'_>,
        trusted: &dyn Fn(&ChangeId) -> bool,
        side: bool,
    ) -> Result<Verdict> {
        let store = self.store;
        let signed = match extract(&store.message(id)?) {
            None => return Ok(Verdict::Unverified(Reason::NoManifest)),
            Some(Err(_)) => return Ok(Verdict::Unverified(Reason::BadSignature)),
            Some(Ok(s)) => s,
        };
        let m = &signed.manifest;
        let parents = store.parents(id)?;
        if !m.parents.iter().eq(parents.iter().map(|p| &p.0)) {
            return Ok(Verdict::Unverified(Reason::ParentsMismatch));
        }
        let shape_ok = m.format == 1
            && self.vault.is_none_or(|v| v == m.vault)
            && m.endorses.is_some() == (m.kind == Kind::Endorse)
            && match m.kind {
                Kind::Merge => parents.len() == 2,
                Kind::Anchor => parents.len() <= 1,
                Kind::Change | Kind::Endorse => parents.len() == 1,
            }
            && Self::listed(&signed).is_some();
        if !shape_ok {
            return Ok(Verdict::Unverified(Reason::ManifestMismatch));
        }
        let ok = Verdict::Verified {
            person: m.person,
            device: m.device,
        };
        match m.kind {
            Kind::Anchor => {
                let ancestors = match parents.first() {
                    Some(p) => store.range(None, p)?,
                    None => vec![],
                };
                for c in &ancestors {
                    if extract(&store.message(c)?).is_some() {
                        return Ok(Verdict::Unverified(Reason::BadAnchor));
                    }
                }
                let own = Policy::load(&At {
                    store,
                    at: Some(id),
                })?;
                let (member, _) = check!(Self::signer(&own, &signed));
                if member.role != Role::Admin {
                    return Ok(Verdict::Unverified(Reason::BadAnchor));
                }
                check!(self.files_match(&signed, None, id)?);
                Ok(ok)
            }
            Kind::Change => {
                let parent = &parents[0];
                if !trusted(parent) {
                    return Ok(Verdict::Unverified(Reason::UntrustedParent));
                }
                let p = self.hold(policy_at(parent)?);
                check!(Self::signer(&p, &signed));
                check!(self.files_match(&signed, Some(parent), id)?);
                let paths: Vec<String> = self.diff(Some(parent), id)?.into_keys().collect();
                check!(self.writes(&p, &signed, &paths, Some(parent), id)?);
                Ok(ok)
            }
            Kind::Endorse => {
                let parent = &parents[0];
                if !store.changed_paths(Some(parent), id)?.is_empty() {
                    return Ok(Verdict::Unverified(Reason::ManifestMismatch));
                }
                let u = match m.endorses.as_deref() {
                    Some(u) if is_change_id(u) => ChangeId(u.to_string()),
                    _ => return Ok(Verdict::Unverified(Reason::ManifestMismatch)),
                };
                // An id this history does not hold is a mismatch, not a store failure.
                if !store.is_ancestor(&u, parent).unwrap_or(false) {
                    return Ok(Verdict::Unverified(Reason::ManifestMismatch));
                }
                check!(self.endorse_check(&signed, &u, policy_at, trusted, side)?);
                Ok(ok)
            }
            Kind::Merge => {
                let (p1, p2) = (&parents[0], &parents[1]);
                if !trusted(p1) || !trusted(p2) {
                    return Ok(Verdict::Unverified(Reason::UntrustedParent));
                }
                check!(self.files_match(&signed, Some(p1), id)?);
                check!(self.merge_writes(&signed, p1, p2, id, policy_at, trusted, side)?);
                Ok(ok)
            }
        }
    }

    /// The endorse rule (M3-R8) for `s` naming `u`, apart from the endorse commit's own shape:
    /// the manifest lists exactly U's changed paths with their sha256 (against U's first parent),
    /// and the signer may write them under the policy at U's nearest trusted ancestor; a merge U
    /// gets the full merge check (M3-R9). Shared with [`endorse_refusal`], so the app refuses an
    /// endorse exactly when peers would not verify it.
    pub(crate) fn endorse_check(
        &self,
        s: &Signed,
        u: &ChangeId,
        policy_at: &PolicyAt<'_>,
        trusted: &dyn Fn(&ChangeId) -> bool,
        side: bool,
    ) -> Result<Check<()>> {
        let up = self.store.parents(u)?;
        if let Err(r) = self.files_match(s, up.first(), u)? {
            return Ok(Err(r));
        }
        match up.as_slice() {
            // A merge (a forge's pull request merge) is judged as a merge (M3-R9), its signer
            // being the endorser.
            [p1, p2] => {
                if !trusted(p1) || !trusted(p2) {
                    return Ok(Err(Reason::UntrustedParent));
                }
                self.merge_writes(s, p1, p2, u, policy_at, trusted, side)
            }
            [_, _, ..] => Ok(Err(Reason::ManifestMismatch)),
            _ => {
                // U's nearest trusted ancestor, through its parent: U itself may already be
                // trusted (by this very endorsement) when it is judged again.
                let p = match up.first() {
                    Some(p0) => self.hold(policy_at(p0)?),
                    None => self.hold(Rc::new(Policy::default())),
                };
                if let Err(r) = Self::signer(&p, s) {
                    return Ok(Err(r));
                }
                let paths: Vec<String> = self.diff(up.first(), u)?.into_keys().collect();
                self.writes(&p, s, &paths, up.first(), u)
            }
        }
    }

    /// M3-R9 for `result` merging `p1` and `p2`, signed by `s`: every path that differs base->p1,
    /// base->p2 or p1->result must equal `merge3`'s clean result or be one the signer may write
    /// under both parents' policies (before = that parent); then the side rule.
    #[expect(
        clippy::too_many_arguments,
        reason = "one merge check shared by merge and endorse"
    )]
    fn merge_writes(
        &self,
        s: &Signed,
        p1: &ChangeId,
        p2: &ChangeId,
        result: &ChangeId,
        policy_at: &PolicyAt<'_>,
        trusted: &dyn Fn(&ChangeId) -> bool,
        side: bool,
    ) -> Result<Check<()>> {
        let store = self.store;
        let pol1 = self.hold(policy_at(p1)?);
        let pol2 = self.hold(policy_at(p2)?);
        for p in [&pol1, &pol2] {
            if let Err(r) = Self::signer(p, s) {
                return Ok(Err(r));
            }
        }
        let Some(base) = store.merge_base(p1, p2)? else {
            return Ok(Err(Reason::ManifestMismatch));
        };
        let mut covered = BTreeSet::new();
        covered.extend(store.changed_paths(Some(&base), p1)?);
        covered.extend(store.changed_paths(Some(&base), p2)?);
        covered.extend(store.changed_paths(Some(p1), result)?);
        let mut written = vec![];
        for path in covered {
            let r = |c: &ChangeId| store.read_at(c, &path);
            let (b, x, y, out) = (r(&base)?, r(p1)?, r(p2)?, r(result)?);
            let clean = merge3(&path, b.as_deref(), x.as_deref(), y.as_deref());
            if clean != Merged::Clean(out) {
                written.push(path);
            }
        }
        for (p, before) in [(&pol1, p1), (&pol2, p2)] {
            if let Err(r) = self.writes(p, s, &written, Some(before), result)? {
                return Ok(Err(r));
            }
        }
        if side {
            return self.sides(p1, p2, policy_at, trusted);
        }
        Ok(Ok(()))
    }

    /// Every change on one side of a merge that verified under its own policy must also pass
    /// under the policy it would have merged with the other side. A change trusted only by
    /// acceptance or endorsement is left as the user decided.
    // shortcut: re-judges every change since the merge base on both sides (twice each); fine for sync-sized branches, cache verdicts per pass if long-lived branches get slow.
    fn sides(
        &self,
        p1: &ChangeId,
        p2: &ChangeId,
        policy_at: &PolicyAt<'_>,
        trusted: &dyn Fn(&ChangeId) -> bool,
    ) -> Result<Check<()>> {
        Ok(
            match self.side_failures(p1, p2, policy_at, trusted, true)?.pop() {
                Some((_, r)) => Err(r),
                None => Ok(()),
            },
        )
    }

    /// The side changes of a merge of `p1` and `p2` that fail the side rule, each with its
    /// `AccessChangedSince`; with `first_only`, stops at the first.
    pub(crate) fn side_failures(
        &self,
        p1: &ChangeId,
        p2: &ChangeId,
        policy_at: &PolicyAt<'_>,
        trusted: &dyn Fn(&ChangeId) -> bool,
        first_only: bool,
    ) -> Result<Vec<(ChangeId, Reason)>> {
        let mut out = vec![];
        for (tip, other) in [(p1, p2), (p2, p1)] {
            for x in self.store.range(Some(other), tip)? {
                let own = self.verdict(&x, policy_at, trusted, false)?;
                let Verdict::Verified { person, .. } = own else {
                    continue;
                };
                if extract(&self.store.message(&x)?)
                    .is_some_and(|s| s.is_ok_and(|s| s.manifest.kind == Kind::Anchor))
                {
                    continue;
                }
                let with_other = |c: &ChangeId| self.merged_policy(c, other);
                if let Verdict::Unverified(_) = self.verdict(&x, &with_other, trusted, false)? {
                    let parent = self.store.parents(&x)?.into_iter().next();
                    let name = match parent {
                        Some(p) => name_of(&*policy_at(&p)?, person),
                        None => person.to_string(),
                    };
                    out.push((x, Reason::AccessChangedSince { person: name }));
                    if first_only {
                        return Ok(out);
                    }
                }
            }
        }
        Ok(out)
    }

    /// The policy `a` would have after merging `b`: `a`'s tree with every `.hopkeel/` file
    /// replaced by its `merge3` result. A conflicted policy file gives the empty policy (no one
    /// passes), so the change goes to review.
    fn merged_policy(&self, a: &ChangeId, b: &ChangeId) -> Result<Rc<Policy>> {
        let key = (a.clone(), b.clone());
        if let Some(p) = self.merged.borrow().get(&key) {
            return Ok(p.clone());
        }
        let store = self.store;
        let base = store.merge_base(a, b)?;
        let mut paths = BTreeSet::new();
        paths.extend(store.changed_paths(base.as_ref(), a)?);
        paths.extend(store.changed_paths(base.as_ref(), b)?);
        let mut files = BTreeMap::new();
        let mut conflict = false;
        for path in paths.into_iter().filter(|p| is_policy_path(p)) {
            let r = |c: Option<&ChangeId>| At { store, at: c }.read(&path);
            let (o, x, y) = (r(base.as_ref())?, r(Some(a))?, r(Some(b))?);
            match merge3(&path, o.as_deref(), x.as_deref(), y.as_deref()) {
                Merged::Clean(f) => {
                    files.insert(path, f);
                }
                Merged::Conflict { .. } => conflict = true,
            }
        }
        let p = if conflict {
            Policy::default()
        } else {
            Policy::load(&Overlay {
                base: At { store, at: Some(a) },
                files,
            })?
        };
        let p = self.hold(Rc::new(p));
        self.merged.borrow_mut().insert(key, p.clone());
        Ok(p)
    }
}

/// Security-relevant changes in `id` against its first parent: per path, the field names that
/// matter (never values). Hosts and folder settings: `hostname`, `port`, `username`, `jump`, `proxy`,
/// `identity`; tunnels: where they lead; known hosts, identities and keys: any field; anything
/// under `.hopkeel/`: any top-level key. A file
/// that does not parse on either side is listed with no fields (treat the whole file as changed).
pub fn security_relevant(
    store: &dyn VaultStore,
    id: &ChangeId,
) -> Result<Vec<(String, Vec<String>)>> {
    const HOST: &[&str] = &["hostname", "port", "username", "jump", "proxy", "identity"];
    const TUNNEL: &[&str] = &[
        "host",
        "folder",
        "kind",
        "bind_addr",
        "bind_port",
        "target_host",
        "target_port",
    ];
    let parent = store.parents(id)?.into_iter().next();
    let mut out = vec![];
    for path in store.changed_paths(parent.as_ref(), id)? {
        let top = path.split('/').next().unwrap_or_default();
        let watched: Option<&[&str]> = match top {
            HOSTS_DIR => Some(HOST),
            TUNNELS_DIR => Some(TUNNEL),
            KNOWN_HOSTS_DIR | IDENTITIES_DIR | KEYS_DIR => None,
            _ if is_policy_path(&path) => None,
            _ => continue,
        };
        let read = |c: Option<&ChangeId>| -> Result<Option<Option<toml::Table>>> {
            Ok(At { store, at: c }.read(&path)?.map(|b| {
                std::str::from_utf8(&b)
                    .ok()
                    .and_then(|t| t.parse::<toml::Table>().ok())
            }))
        };
        let (before, after) = (read(parent.as_ref())?, read(Some(id))?);
        let (Some(b), Some(a)) = (
            before.unwrap_or(Some(toml::Table::new())),
            after.unwrap_or(Some(toml::Table::new())),
        ) else {
            out.push((path, vec![]));
            continue;
        };
        let keys: BTreeSet<&String> = b.keys().chain(a.keys()).collect();
        let fields: Vec<String> = keys
            .into_iter()
            .filter(|k| watched.is_none_or(|w| w.contains(&k.as_str())))
            .filter(|k| b.get(*k) != a.get(*k))
            .cloned()
            .collect();
        if !fields.is_empty() {
            out.push((path, fields));
        }
    }
    Ok(out)
}
