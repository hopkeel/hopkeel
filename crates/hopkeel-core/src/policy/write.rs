//! The write rule (M3-R7): may this person's device change this path?

use std::collections::HashSet;

use serde::Deserialize;

use super::access::{same_key, Device, Level, Member, Policy, Role};
use super::refs::{
    folder_areas, host_area, host_refs, identity_refs, key_refs, parse, settings, Index, Node,
};
use super::rotation::{
    mark_of, mark_target, read_list, read_mark, switches_to, taken_over, RotationMark, ROTATE_DIR,
};
use super::{Tree, MEMBERS_DIR};
use crate::model::*;
use crate::vault::paths::*;
use crate::Result;

/// Whether `signer` (signing with `signer_device`) may change `path` from its `before` content
/// to its `after` content; a deletion is a write of the path. Admins (by `p`, not by the
/// `signer` argument) may write anything. For everyone else, the full M3-R7 rule:
/// - `hosts/<folder>/…` needs editor on the folder; its `_folder.toml` also needs editor on
///   every area below with a rule of its own (they inherit the settings). The root folder, and a
///   top-level folder named `snippets` or `views`, are admins only.
/// - `tunnels/…` needs editor on its owner's area (the host's folder, or its folder as for
///   `_folder.toml`), both before and after.
/// - `snippets/…` and `views/…` need editor on that area.
/// - `identities/`, `keys/`, `known_hosts/`, `secrets/` need editor on the area of every host
///   or folder settings that reach the file, before and after; a file nothing reaches needs any
///   editor grant.
/// - `.hopkeel/members/<x>.toml`: the person in it changing only their devices, signed by one
///   of their existing devices.
/// - `.hopkeel/rotate/<removal>/<secret>.toml` (a mark on a credential to rotate): see
///   `mark_ok`. Everything else under `.hopkeel/` needs admin, rotation lists included.
///
/// - With the vault's admin-only rule on ([`Policy::admin_only_secrets`]) in its strict form
///   ([`Policy::admin_only_strict`], owner ruling 2026-11-22: admins re-encrypt), for a member:
///   any change to a `secrets/<id>.age` (add, new value, removal, re-seal); dropping, re-pointing
///   or moving to another role a sealed value a host, folder settings, identity or key names
///   (compared by kind and id across every file carrying the id; folder settings naming one may
///   only move unchanged); a new file carrying an id another host, identity or key carries; and
///   any change of who reads a sealed value the file reaches, before or after. In its v1 form
///   (as R2 wrote it) only a new `secrets/<id>.age` is admins only, so history keeps verifying.
/// - A device a members file adds may not reuse an age key any member's device or recovery
///   holds, nor one any members file listed earlier in history (`retired`).
///
/// On top of that, for a non-admin:
/// - What a host, folder settings, identity or key file newly reaches (through every reference,
///   jumps included) must pass the test a direct edit of each newly reached file would face,
///   ignoring this file's own old references; a newly reached jump host needs editor on its
///   folder. Something not in the tree before is free to reference. An existing secret nothing
///   else references may be newly reached only by its creator (`creator`, see
///   [`super::creator_of`]), so attaching it cannot widen who it is sealed to.
/// - An entity id the file carries that another file of its kind already carries: that file
///   must also be writable by the signer (the loader drops every file of a duplicated id).
/// - A path that equals another existing path but for case is refused, and so is a new path
///   (absent before) with a segment that is not ASCII or not a valid new folder name
///   (`validate_new_segment`): a filesystem could alias it to another (Unicode normalisation, a
///   trailing dot or space). Existing paths stay editable and deletable.
#[expect(
    clippy::too_many_arguments,
    reason = "the verifier's inputs: who, which path, both trees and two history lookups"
)]
pub fn may_write(
    p: &Policy,
    signer: &Member,
    signer_device: &Device,
    path: &str,
    before: &dyn Tree,
    after: &dyn Tree,
    creator: &dyn Fn(EntityId) -> Result<Option<EntityId>>,
    retired: &dyn Fn(&str) -> Result<bool>,
) -> Result<bool> {
    let c = Ctx {
        p,
        signer,
        device: signer_device,
        before,
        after,
        creator,
        retired,
    };
    check(&c, path, true)
}

/// Everything one `may_write` call is about.
#[derive(Clone, Copy)]
struct Ctx<'a> {
    p: &'a Policy,
    signer: &'a Member,
    device: &'a Device,
    before: &'a dyn Tree,
    after: &'a dyn Tree,
    /// A secret's creator.
    creator: &'a dyn Fn(EntityId) -> Result<Option<EntityId>>,
    /// Whether an age key was listed by a members file earlier in history.
    retired: &'a dyn Fn(&str) -> Result<bool>,
}

fn check(c: &Ctx<'_>, path: &str, dups: bool) -> Result<bool> {
    let Ctx {
        p,
        signer,
        device: signer_device,
        before,
        after,
        ..
    } = *c;
    if p.member(signer.id).is_some_and(|m| m.role == Role::Admin) {
        return Ok(true);
    }
    let rule = Rule { p, who: signer.id };
    // The admin-only rule. Strict: a member's change touches no sealed file at all, re-seals
    // included. v1 (R2's meaning, for history): only a new sealed file is admins only.
    if p.admin_only_secrets && path.starts_with(&format!("{SECRETS_DIR}/")) {
        let (b, a) = (before.read(path)?, after.read(path)?);
        let refused = if p.admin_only_strict {
            b != a
        } else {
            b.is_none() && a.is_some()
        };
        if refused {
            return Ok(false);
        }
    }
    // Only a new path can create an alias; what already exists stays editable.
    let plain = |s: &str| s.is_ascii() && validate_new_segment(s).is_ok();
    if !path.split('/').all(plain) && before.read(path)?.is_none() {
        return Ok(false);
    }
    let Some((top, rest)) = path.split_once('/') else {
        return Ok(false);
    };
    let mut segs: Vec<String> = rest.split('/').map(str::to_owned).collect();
    let file = segs.pop().unwrap_or_default();
    if after.read(path)?.is_some() {
        let folded = path.to_lowercase();
        if after
            .list()?
            .iter()
            .any(|q| q != path && q.to_lowercase() == folded)
        {
            return Ok(false);
        }
    }
    let base = match top {
        HOSTS_DIR if file == FOLDER_SETTINGS_FILE => rule.all_editor(folder_areas(p, &segs)),
        HOSTS_DIR => host_area(&segs).is_some_and(|a| rule.editor(&a)),
        SNIPPETS_DIR | VIEWS_DIR => {
            let dir = path.rsplit_once('/').map_or("", |(d, _)| d);
            rule.editor(&format!("{dir}/"))
        }
        TUNNELS_DIR => {
            let mut ok = true;
            for t in [before, after] {
                let Some(bytes) = t.read(path)? else { continue };
                let Some(tunnel) = parse::<Tunnel>(&bytes) else {
                    return Ok(false);
                };
                let areas = match (tunnel.host, tunnel.folder) {
                    (Some(h), _) => Index::of(t)?.host_areas(h),
                    (None, Some(f)) => folder_areas(p, f.segments()),
                    (None, None) => None,
                };
                ok &= rule.all_editor(areas);
            }
            ok
        }
        IDENTITIES_DIR | KEYS_DIR | KNOWN_HOSTS_DIR | SECRETS_DIR => {
            let mut targets = HashSet::new();
            for t in [before, after] {
                targets.extend(node_of(top, &file, t.read(path)?.as_deref()));
            }
            let mut reached = false;
            for t in [before, after] {
                for areas in Index::of(t)?.referrers(p, &targets) {
                    reached = true;
                    if !rule.all_editor(areas) {
                        return Ok(false);
                    }
                }
            }
            reached || rule.any_editor()
        }
        ".hopkeel" if path.starts_with(&format!("{MEMBERS_DIR}/")) => {
            own_devices_only(p, signer, signer_device, path, before, after, c.retired)?
        }
        ".hopkeel" if path.starts_with(&format!("{ROTATE_DIR}/")) => mark_ok(c, path)?,
        _ => false,
    };
    Ok(base
        && new_reach_ok(c, &rule, top, &file, path)?
        && (!dups || ids_ok(c, top, &file, path)?)
        && (!p.admin_only_strict || strict_ok(c, top, &file, path)?))
}

/// A member's mark on a credential to rotate (review round 1): spelt canonically; never under the
/// admin-only rule (any version: a member can't give a credential a new value there); naming the
/// signer; for an item of a list already in `before`; never touching someone else's mark nor
/// undoing a done one; linking a new key only in the change that switches to it; and only when
/// the signer could change the credential where it sits now (`mark_target`; gone or unused: an
/// admin's call).
fn mark_ok(c: &Ctx<'_>, path: &str) -> Result<bool> {
    let Some((removal, secret)) = mark_of(path) else {
        return Ok(false);
    };
    if c.p.admin_only_secrets {
        return Ok(false);
    }
    let Some(item) = read_list(c.before, removal)?
        .and_then(|l| l.items.into_iter().find(|i| i.secret == secret))
    else {
        return Ok(false);
    };
    let Some(mark) = c.after.read(path)?.and_then(|b| parse::<RotationMark>(&b)) else {
        return Ok(false);
    };
    if mark.by != c.signer.id {
        return Ok(false);
    }
    let old = read_mark(c.before, removal, secret)?;
    if old
        .as_ref()
        .is_some_and(|o| (o.done && !mark.done) || (o.by != c.signer.id && !taken_over(o, &mark)))
    {
        return Ok(false);
    }
    // A member's pending mark links a new key (a rotation); one that doesn't only blocks others.
    if !mark.done && mark.new_key.is_none() {
        return Ok(false);
    }
    let linked = old.as_ref().and_then(|o| o.new_key);
    if mark.new_key != linked {
        let switched = match mark.new_key {
            Some(new) => switches_to(c.before, c.after, item.owner.as_deref(), new)?,
            None => false,
        };
        if !switched {
            return Ok(false);
        }
    }
    let Some(target) = mark_target(c.before, &item, linked)? else {
        return Ok(false);
    };
    let file = format!("{SECRETS_DIR}/{target}.age");
    let mut value = c.before.read(&file)?.unwrap_or_default();
    value.push(0);
    let changed = OneFile {
        base: c.before,
        path: &file,
        bytes: value,
    };
    check(
        &Ctx {
            after: &changed,
            ..*c
        },
        &file,
        false,
    )
}

/// `base` with `path` holding `bytes`.
struct OneFile<'a> {
    base: &'a dyn Tree,
    path: &'a str,
    bytes: Vec<u8>,
}

impl Tree for OneFile<'_> {
    fn read(&self, path: &str) -> Result<Option<Vec<u8>>> {
        if path == self.path {
            return Ok(Some(self.bytes.clone()));
        }
        self.base.read(path)
    }
    fn list(&self) -> Result<Vec<String>> {
        let mut all = self.base.list()?;
        if !all.iter().any(|p| p == self.path) {
            all.push(self.path.to_owned());
        }
        Ok(all)
    }
}

/// The roles of the sealed values a file names itself (see [`SecretRoles`]).
fn roles_in(top: &str, file: &str, bytes: Option<&[u8]>) -> SecretRoles {
    let Some(b) = bytes else {
        return vec![];
    };
    let roles = match top {
        HOSTS_DIR if file == FOLDER_SETTINGS_FILE => {
            parse::<FolderSettings>(b).map(|x| x.secret_roles())
        }
        HOSTS_DIR => parse::<Host>(b).map(|x| x.secret_roles()),
        IDENTITIES_DIR => parse::<Identity>(b).map(|x| x.secret_roles()),
        KEYS_DIR => parse::<SshKey>(b).map(|x| x.secret_roles()),
        _ => None,
    };
    roles.unwrap_or_default()
}

/// The entity files of `t` (hosts, identities, keys; not folder settings).
fn entity_files(t: &dyn Tree) -> Result<Vec<String>> {
    Ok(t.list()?
        .into_iter()
        .filter(|q| {
            [HOSTS_DIR, IDENTITIES_DIR, KEYS_DIR]
                .iter()
                .any(|d| q.starts_with(&format!("{d}/")))
                && !q.ends_with(FOLDER_SETTINGS_FILE)
        })
        .collect())
}

/// Every file of `t` carrying entity id `id` (of any kind), with its kind (top dir) and roles.
fn carriers(t: &dyn Tree, id: EntityId) -> Result<Vec<(String, SecretRoles)>> {
    let mut out = vec![];
    for q in entity_files(t)? {
        let Some(b) = t.read(&q)? else { continue };
        if parse::<HasId>(&b).is_some_and(|x| x.id == id) {
            let (top, rest) = q.split_once('/').unwrap_or_default();
            let file = rest.rsplit('/').next().unwrap_or_default();
            out.push((top.to_owned(), roles_in(top, file, Some(&b))));
        }
    }
    out.sort();
    Ok(out)
}

/// The strict admin-only rule for a member's host, folder settings, identity or key file (see
/// [`may_write`]).
// shortcut: lists and parses the whole tree several times per file; build one index per change if verifying gets slow.
fn strict_ok(c: &Ctx<'_>, top: &str, file: &str, path: &str) -> Result<bool> {
    if !matches!(top, HOSTS_DIR | IDENTITIES_DIR | KEYS_DIR) {
        return Ok(true);
    }
    let (b, a) = (c.before.read(path)?, c.after.read(path)?);
    if b == a {
        return Ok(true);
    }
    let (rb, ra) = (
        roles_in(top, file, b.as_deref()),
        roles_in(top, file, a.as_deref()),
    );
    // One sealed value named twice by one file is a role it didn't have.
    let mut ids: Vec<EntityId> = ra.iter().map(|(_, s)| *s).collect();
    ids.sort();
    ids.dedup();
    if ids.len() != ra.len() {
        return Ok(false);
    }
    if top == HOSTS_DIR && file == FOLDER_SETTINGS_FILE {
        if rb != ra {
            // `x` sits in `to` at another settings path where `from` doesn't have it.
            let moved = |x: &[u8], from: &dyn Tree, to: &dyn Tree| -> Result<bool> {
                for q in to.list()? {
                    if q != path
                        && q.ends_with(FOLDER_SETTINGS_FILE)
                        && to.read(&q)?.as_deref() == Some(x)
                        && from.read(&q)?.as_deref() != Some(x)
                    {
                        return Ok(true);
                    }
                }
                Ok(false)
            };
            let gone_ok = match &b {
                Some(x) if !rb.is_empty() => moved(x, c.before, c.after)?,
                _ => true,
            };
            let came_ok = match &a {
                Some(x) if !ra.is_empty() => moved(x, c.after, c.before)?,
                _ => true,
            };
            if !(gone_ok && came_ok) {
                return Ok(false);
            }
        }
    } else {
        for bytes in [&b, &a].into_iter().flatten() {
            let Some(id) = parse::<HasId>(bytes).map(|x| x.id) else {
                return Ok(false);
            };
            let (cb, ca) = (carriers(c.before, id)?, carriers(c.after, id)?);
            // A new file carrying an id another entity file carries could hide a change.
            if ca.len() > 1 && ca.len() > cb.len() {
                return Ok(false);
            }
            if cb != ca {
                // Same files, same kinds, same roles; anything else changed what is named.
                let named = |v: &[(String, SecretRoles)]| -> Vec<(String, SecretRoles)> {
                    v.iter().filter(|(_, r)| !r.is_empty()).cloned().collect()
                };
                if named(&cb) != named(&ca) {
                    return Ok(false);
                }
            }
        }
    }
    readers_kept(c, top, file, b.as_deref(), a.as_deref())
}

/// Every sealed value `top/file` reaches (through identities, keys and jump hosts), before or
/// after, keeps exactly its readers (review I1): a member never decides who reads a credential.
fn readers_kept(
    c: &Ctx<'_>,
    top: &str,
    file: &str,
    b: Option<&[u8]>,
    a: Option<&[u8]>,
) -> Result<bool> {
    let refs = |x: Option<&[u8]>| x.map(|x| direct_refs(top, file, x)).unwrap_or_default();
    let (ib, ia) = (Index::of(c.before)?, Index::of(c.after)?);
    let mut reached: HashSet<EntityId> = HashSet::new();
    for n in ib.reach(refs(b)).into_iter().chain(ia.reach(refs(a))) {
        if let Node::Secret(s) = n {
            reached.insert(s);
        }
    }
    if reached.is_empty() {
        return Ok(true);
    }
    let (rb, ra) = (
        super::Readers::new(c.p, c.before)?,
        super::Readers::new(c.p, c.after)?,
    );
    for s in reached {
        if rb.people(s, || (c.creator)(s))? != ra.people(s, || (c.creator)(s))? {
            return Ok(false);
        }
    }
    Ok(true)
}

/// An entity file's id, whatever else it holds.
#[derive(Deserialize)]
struct HasId {
    id: EntityId,
}

/// The signer's levels.
struct Rule<'a> {
    p: &'a Policy,
    who: EntityId,
}

impl Rule<'_> {
    fn editor(&self, area: &str) -> bool {
        self.p.level(self.who, area) == Level::Editor
    }
    /// Editor on every area; None (admins only) is never.
    fn all_editor(&self, areas: Option<Vec<String>>) -> bool {
        areas.is_some_and(|a| a.iter().all(|a| self.editor(a)))
    }
    fn any_editor(&self) -> bool {
        self.p
            .grants
            .iter()
            .any(|g| g.person == self.who && g.level == Level::Editor)
    }
}

/// What a file references itself, from its content.
fn direct_refs(top: &str, file: &str, bytes: &[u8]) -> Vec<Node> {
    let refs = match top {
        HOSTS_DIR if file == FOLDER_SETTINGS_FILE => parse::<FolderSettings>(bytes)
            .map(|s| settings(s.identity, s.jump.as_deref(), s.secret_ids())),
        HOSTS_DIR => parse::<Host>(bytes).as_ref().map(host_refs),
        IDENTITIES_DIR => parse::<Identity>(bytes).as_ref().map(identity_refs),
        KEYS_DIR => parse::<SshKey>(bytes).as_ref().map(key_refs),
        _ => None,
    };
    refs.unwrap_or_default()
}

/// The before tree without one file: who else references a node.
struct Without<'a> {
    tree: &'a dyn Tree,
    path: &'a str,
}

impl Tree for Without<'_> {
    fn read(&self, path: &str) -> Result<Option<Vec<u8>>> {
        if path == self.path {
            return Ok(None);
        }
        self.tree.read(path)
    }
    fn list(&self) -> Result<Vec<String>> {
        let mut all = self.tree.list()?;
        all.retain(|p| p != self.path);
        Ok(all)
    }
}

/// Everything the file reaches after the change that it did not reach before must pass the
/// test a direct edit of it would face (other referrers in the before tree, this file aside); a
/// newly reached jump host needs editor on its folder. Nodes new to the tree are free.
// shortcut: builds a whole-tree Index up to three times per call; build one per change and share it if verifying gets slow.
fn new_reach_ok(c: &Ctx<'_>, rule: &Rule<'_>, top: &str, file: &str, path: &str) -> Result<bool> {
    let (before, after) = (c.before, c.after);
    let refs = |t: &dyn Tree| -> Result<Vec<Node>> {
        Ok(t.read(path)?
            .map(|b| direct_refs(top, file, &b))
            .unwrap_or_default())
    };
    let now = refs(after)?;
    if now.is_empty() {
        return Ok(true);
    }
    let old = Index::of(before)?;
    let had = old.reach(refs(before)?);
    let new: Vec<Node> = Index::of(after)?
        .reach(now)
        .into_iter()
        .filter(|n| !had.contains(n))
        .collect();
    if new.is_empty() {
        return Ok(true);
    }
    let others = Index::of(&Without { tree: before, path })?;
    for n in new {
        let ok = match &n {
            Node::Host(h) => !old.has(&n) || rule.all_editor(old.host_areas(*h)),
            _ => {
                let referrers = others.referrers(rule.p, &HashSet::from([n.clone()]));
                if referrers.is_empty() {
                    match &n {
                        // A creator-only secret: attaching it would widen its readers.
                        Node::Secret(id) => {
                            before.read(&format!("{SECRETS_DIR}/{id}.age"))?.is_none()
                                || (c.creator)(*id)? == Some(c.signer.id)
                        }
                        // Its secrets are nodes of their own in `new`, checked as above.
                        _ => !old.has(&n) || rule.any_editor(),
                    }
                } else {
                    referrers.into_iter().all(|a| rule.all_editor(a))
                }
            }
        };
        if !ok {
            return Ok(false);
        }
    }
    Ok(true)
}

#[derive(Deserialize)]
struct IdOnly {
    id: EntityId,
}

/// Every other file of this kind carrying the same id must be one the signer may write too.
fn ids_ok(c: &Ctx<'_>, top: &str, file: &str, path: &str) -> Result<bool> {
    let after = c.after;
    let kinds = [
        HOSTS_DIR,
        TUNNELS_DIR,
        SNIPPETS_DIR,
        VIEWS_DIR,
        IDENTITIES_DIR,
        KEYS_DIR,
        KNOWN_HOSTS_DIR,
    ];
    if !kinds.contains(&top) || file == FOLDER_SETTINGS_FILE {
        return Ok(true);
    }
    let id_of = |q: &str| -> Result<Option<EntityId>> {
        Ok(after
            .read(q)?
            .and_then(|b| parse::<IdOnly>(&b))
            .map(|x| x.id))
    };
    let Some(id) = id_of(path)? else {
        return Ok(true);
    };
    let prefix = format!("{top}/");
    for q in after.list()? {
        let same_kind = q.starts_with(&prefix)
            && q.ends_with(".toml")
            && !q.ends_with(&format!("/{FOLDER_SETTINGS_FILE}"));
        if q != path && same_kind && id_of(&q)? == Some(id) && !check(c, &q, false)? {
            return Ok(false);
        }
    }
    Ok(true)
}

/// The node a derived file stands for, from its content (a secret: from its file name).
fn node_of(dir: &str, file: &str, bytes: Option<&[u8]>) -> Option<Node> {
    if dir == SECRETS_DIR {
        let id = ulid::Ulid::from_string(file.strip_suffix(".age")?).ok()?;
        return Some(Node::Secret(EntityId::from_bytes(id.to_bytes())));
    }
    let bytes = bytes?;
    Some(match dir {
        IDENTITIES_DIR => Node::Identity(parse::<Identity>(bytes)?.id),
        KEYS_DIR => Node::Key(parse::<SshKey>(bytes)?.id),
        _ => {
            let k = parse::<KnownHostEntry>(bytes)?;
            Node::Known(k.host.to_ascii_lowercase(), k.port)
        }
    })
}

/// A person changing only the devices and the recovery key in their own members file: the file
/// exists before and after, is theirs both times, keeps `role` and `name`, the signing device is
/// already in it, no device it lists has a key another person's device has, and a changed
/// recovery is an age key no other person holds as a recovery or device key (Task 15 ruling:
/// regenerate_recovery is the same power class as adding an own device).
fn own_devices_only(
    p: &Policy,
    signer: &Member,
    device: &Device,
    path: &str,
    before: &dyn Tree,
    after: &dyn Tree,
    retired: &dyn Fn(&str) -> Result<bool>,
) -> Result<bool> {
    let read = |t: &dyn Tree| -> Result<Option<Member>> {
        Ok(t.read(path)?.and_then(|b| Member::parse(&b).ok()))
    };
    let (Some(b), Some(a)) = (read(before)?, read(after)?) else {
        return Ok(false);
    };
    let others: Vec<&Device> = p
        .members
        .iter()
        .filter(|m| m.id != signer.id)
        .flat_map(|m| &m.devices)
        .collect();
    let taken = |d: &Device| {
        ssh_key::PublicKey::from_openssh(&d.ssh)
            .is_ok_and(|k| others.iter().any(|o| same_key(&o.ssh, &k)))
    };
    // A changed recovery must be a canonical age key no other person holds (compared parsed).
    let recovery_ok = a.recovery == b.recovery
        || (a
            .recovery
            .parse::<age::x25519::Recipient>()
            .is_ok_and(|r| r.to_string() == a.recovery)
            && !p.members.iter().filter(|m| m.id != signer.id).any(|m| {
                super::canon_age(&m.recovery) == a.recovery
                    || m.devices
                        .iter()
                        .any(|d| super::canon_age(&d.age) == a.recovery)
            })
            // Nor one any members file listed before (round 2 I-1): never a removed key.
            && !retired(&a.recovery)?);
    // An existing device keeps its age key: no change in core ever rewrites it (re-review N1).
    if a.devices.iter().any(|d| {
        b.devices
            .iter()
            .any(|x| x.id == d.id && super::canon_age(&x.age) != super::canon_age(&d.age))
    }) {
        return Ok(false);
    }
    // A device added here holds an age key no one holds now (device or recovery) and no members
    // file listed before (review M4): a peer would otherwise seal to a stranger's or removed key.
    for d in a
        .devices
        .iter()
        .filter(|d| !b.devices.iter().any(|x| x.id == d.id))
    {
        let age = super::canon_age(&d.age);
        let held = p.members.iter().any(|m| {
            super::canon_age(&m.recovery) == age
                || m.devices.iter().any(|o| super::canon_age(&o.age) == age)
        }) || a
            .devices
            .iter()
            .filter(|o| o.id != d.id)
            .any(|o| super::canon_age(&o.age) == age);
        if held || retired(&age)? {
            return Ok(false);
        }
    }
    Ok(b.id == signer.id
        && a.id == signer.id
        && (a.role, &a.name) == (b.role, &b.name)
        && recovery_ok
        && b.devices
            .iter()
            .any(|d| d.id == device.id && d.ssh == device.ssh)
        && !a.devices.iter().any(taken))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::policy::fixture::*;
    use crate::policy::{Grant, Role, ACCESS_FILE, MEMBERS_DIR, META_FILE};

    /// May `who` change `path` from the world's tree to `after` (None: delete it)?
    fn may(w: &World, who: &Member, path: &str, after: Option<Vec<u8>>) -> bool {
        let mut t = w.tree.clone();
        match after {
            Some(b) => t.insert(path.into(), b),
            None => t.remove(path),
        };
        may_write(
            &w.policy,
            who,
            &who.devices[0],
            path,
            &w.tree,
            &t,
            &w.creator(),
            &|_| Ok(false),
        )
        .unwrap()
    }

    fn touched(w: &World, path: &str) -> Vec<u8> {
        let mut b = w.tree[path].clone();
        b.extend_from_slice(b"\n");
        b
    }

    #[test]
    fn editor_cannot_change_entities_used_by_unwritable_hosts() {
        let w = World::new();
        // The staging editor really is an editor (on staging), so each refusal comes from the
        // reference chain, not a missing grant.
        assert!(may(
            &w,
            &w.staging,
            "hosts/staging/app.toml",
            Some(touched(&w, "hosts/staging/app.toml"))
        ));
        for path in [
            w.path_of_identity_prod.as_str(),
            "keys/prod-key.toml",
            &format!("secrets/{}.age", w.prod_key_secret),
            &format!("secrets/{}.age", w.prod_totp_secret),
            "known_hosts/web.toml",
            "tunnels/web-db.toml",
            "hosts/prod/web.toml",
        ] {
            assert!(
                !may(&w, &w.staging, path, Some(touched(&w, path))),
                "edit {path}"
            );
            assert!(!may(&w, &w.staging, path, None), "delete {path}");
            assert!(
                may(&w, &w.prod, path, Some(touched(&w, path))),
                "prod edits {path}"
            );
        }
        // A viewer on prod may not edit either.
        assert!(!may(
            &w,
            &w.viewer,
            "keys/prod-key.toml",
            Some(touched(&w, "keys/prod-key.toml"))
        ));
    }

    #[test]
    fn a_duplicated_host_id_does_not_hand_over_its_tunnels() {
        let mut w = World::new();
        // An editor on `aaa/` (sorts before `prod/`) adds a host reusing prod web's id.
        w.policy.grants.push(Grant {
            person: w.staging.id,
            area: "aaa/".into(),
            level: Level::Editor,
        });
        let dup = w.tree["hosts/prod/web.toml"].clone();
        assert!(!may(
            &w,
            &w.staging,
            "hosts/aaa/web.toml",
            Some(dup.clone())
        ));
        // Even if one is already there (written before the rule, or by an admin):
        w.tree.insert("hosts/aaa/web.toml".into(), dup);
        let path = "tunnels/web-db.toml";
        assert!(!may(&w, &w.staging, path, Some(touched(&w, path))));
        assert!(!may(&w, &w.staging, path, None));
        // A tunnel whose host is nowhere is admins only.
        w.tree.remove("hosts/aaa/web.toml");
        w.tree.remove("hosts/prod/web.toml");
        assert!(!may(&w, &w.prod, path, Some(touched(&w, path))));
    }

    fn host_at(w: &World, path: &str) -> Host {
        parse(&w.tree[path]).unwrap()
    }

    fn ser<T: serde::Serialize>(v: &T) -> Option<Vec<u8>> {
        Some(toml::to_string(v).unwrap().into_bytes())
    }

    #[test]
    fn host_cannot_newly_reference_entities_of_unwritable_areas() {
        let w = World::new();
        let app = "hosts/staging/app.toml";
        let web = host_at(&w, "hosts/prod/web.toml");
        let with = |f: &dyn Fn(&mut Host)| {
            let mut h = host_at(&w, app);
            f(&mut h);
            ser(&h)
        };
        // Prod's identity, a prod secret, a jump through a prod host: each refused.
        assert!(!may(
            &w,
            &w.staging,
            app,
            with(&|h| h.identity = Some(w.identity_prod))
        ));
        let prod_secret = w.prod_key_secret;
        assert!(!may(
            &w,
            &w.staging,
            app,
            with(&|h| {
                h.env.insert(
                    "K".into(),
                    EnvValue::Sealed {
                        sealed: prod_secret,
                    },
                );
            })
        ));
        assert!(!may(
            &w,
            &w.staging,
            app,
            with(&|h| h.jump = Some(vec![web.id]))
        ));
        // A new staging host doing the same.
        let mut new = host_at(&w, app);
        new.id = EntityId::new();
        new.slug = "new".into();
        new.identity = Some(w.identity_prod);
        assert!(!may(&w, &w.staging, "hosts/staging/new.toml", ser(&new)));
        // The same through folder settings.
        let folder = "hosts/staging/_folder.toml";
        let settings = |f: &dyn Fn(&mut FolderSettings)| {
            let mut s = FolderSettings::default();
            f(&mut s);
            ser(&s)
        };
        assert!(!may(
            &w,
            &w.staging,
            folder,
            settings(&|s| s.identity = Some(w.identity_prod))
        ));
        assert!(!may(
            &w,
            &w.staging,
            folder,
            settings(&|s| s.jump = Some(vec![web.id]))
        ));
        // An identity newly pointing at prod's key.
        let mut stg: Identity = parse(&w.tree["identities/stg.toml"]).unwrap();
        stg.auth = AuthMethod::Key {
            key: parse::<SshKey>(&w.tree["keys/prod-key.toml"]).unwrap().id,
        };
        assert!(!may(&w, &w.staging, "identities/stg.toml", ser(&stg)));

        // Honest staging edits stay allowed: staging's own secret, a brand-new secret, a new
        // host on staging's identity, folder settings using staging's identity.
        let stg_secret = w.stg_secret;
        assert!(may(
            &w,
            &w.staging,
            app,
            with(&|h| {
                h.env
                    .insert("A".into(), EnvValue::Sealed { sealed: stg_secret });
                h.env.insert(
                    "B".into(),
                    EnvValue::Sealed {
                        sealed: EntityId::new(),
                    },
                );
            })
        ));
        let mut new = host_at(&w, app);
        new.id = EntityId::new();
        new.slug = "new".into();
        assert!(may(&w, &w.staging, "hosts/staging/new.toml", ser(&new)));
        let stg_id = host_at(&w, app).identity;
        assert!(may(
            &w,
            &w.staging,
            folder,
            settings(&|s| s.identity = stg_id)
        ));
        // The prod editor may point a prod host at prod's things.
        let mut web2 = web.clone();
        web2.env.insert(
            "K".into(),
            EnvValue::Sealed {
                sealed: w.prod_key_secret,
            },
        );
        assert!(may(&w, &w.prod, "hosts/prod/web.toml", ser(&web2)));
    }

    #[test]
    fn only_its_creator_may_attach_an_orphan_secret() {
        let w = World::new();
        let app = "hosts/staging/app.toml";
        let with = |f: &dyn Fn(&mut Host)| {
            let mut h = host_at(&w, app);
            f(&mut h);
            ser(&h)
        };
        let sealed = |s: EntityId| {
            move |h: &mut Host| {
                h.env.insert("K".into(), EnvValue::Sealed { sealed: s });
            }
        };
        // The prod editor's orphan secret, attached by the staging editor: refused.
        assert!(!may(&w, &w.staging, app, with(&sealed(w.orphan_of_prod))));
        // The staging editor's own orphan: allowed.
        assert!(may(&w, &w.staging, app, with(&sealed(w.orphan_of_staging))));
        // An orphan identity carrying the prod editor's secret: refused, directly and from
        // folder settings.
        assert!(!may(
            &w,
            &w.staging,
            app,
            with(&|h| h.identity = Some(w.orphan_identity))
        ));
        let folder = FolderSettings {
            identity: Some(w.orphan_identity),
            ..Default::default()
        };
        assert!(!may(
            &w,
            &w.staging,
            "hosts/staging/_folder.toml",
            ser(&folder)
        ));
        // An identity pointing at the orphan.
        let mut stg: Identity = parse(&w.tree["identities/stg.toml"]).unwrap();
        stg.totp = None;
        stg.auth = AuthMethod::Password {
            secret: w.orphan_of_prod,
        };
        assert!(!may(&w, &w.staging, "identities/stg.toml", ser(&stg)));
        // The prod editor may attach their own orphan.
        let mut web = host_at(&w, "hosts/prod/web.toml");
        sealed(w.orphan_of_prod)(&mut web);
        assert!(may(&w, &w.prod, "hosts/prod/web.toml", ser(&web)));
    }

    #[test]
    fn existing_paths_under_non_ascii_folders_stay_editable() {
        let mut w = World::new();
        w.policy.grants.push(Grant {
            person: w.staging.id,
            area: "Caf\u{e9}/".into(),
            level: Level::Editor,
        });
        let mut h = host_at(&w, "hosts/staging/app.toml");
        h.slug = "old".into();
        let old = "hosts/Caf\u{e9}/old.toml";
        w.tree.insert(old.into(), ser(&h).unwrap());
        // Editing and deleting what is already there is fine.
        assert!(may(&w, &w.staging, old, Some(touched(&w, old))));
        assert!(may(&w, &w.staging, old, None));
        // A new file there, or a trailing-dot alias, still needs an admin.
        let mut n = h.clone();
        n.id = EntityId::new();
        n.slug = "new".into();
        assert!(!may(&w, &w.staging, "hosts/Caf\u{e9}/new.toml", ser(&n)));
        assert!(!may(&w, &w.staging, "hosts/staging./new.toml", ser(&n)));
        assert!(may(&w, &w.admin, "hosts/Caf\u{e9}/new.toml", ser(&n)));
    }

    #[test]
    fn aliasing_folder_names_need_an_admin() {
        let w = World::new();
        for path in [
            "hosts/prod/databases./pg.toml",
            "hosts/prod/databases /pg.toml",
            "hosts/prod/cafe\u{301}/x.toml",
            "hosts/prod/caf\u{e9}/x.toml",
            "hosts/prod/web.toml.",
        ] {
            assert!(!may(&w, &w.prod, path, Some(b"x".to_vec())), "{path:?}");
            assert!(may(&w, &w.admin, path, Some(b"x".to_vec())), "{path:?}");
        }
        assert!(may(
            &w,
            &w.prod,
            "hosts/prod/cafe/x.toml",
            Some(b"x".to_vec())
        ));
    }

    #[test]
    fn duplicate_ids_across_areas_are_refused() {
        let w = World::new();
        let web = host_at(&w, "hosts/prod/web.toml");
        let mut copy = host_at(&w, "hosts/staging/app.toml");
        copy.id = web.id;
        assert!(!may(&w, &w.staging, "hosts/staging/app.toml", ser(&copy)));
        copy.slug = "x".into();
        assert!(!may(&w, &w.staging, "hosts/staging/x.toml", ser(&copy)));
        // A staging tunnel reusing prod's tunnel id.
        let mut t: Tunnel = parse(&w.tree["tunnels/web-db.toml"]).unwrap();
        t.slug = "mine".into();
        t.host = Some(host_at(&w, "hosts/staging/app.toml").id);
        assert!(!may(&w, &w.staging, "tunnels/mine.toml", ser(&t)));
        t.id = EntityId::new();
        assert!(may(&w, &w.staging, "tunnels/mine.toml", ser(&t)));
        // A snippet reusing an id is fine within an area the signer edits.
        let snip = Snippet {
            id: EntityId::new(),
            slug: "a".into(),
            label: "a".into(),
            body: "ls".into(),
        };
        let mut ws = World::new();
        ws.tree
            .insert("snippets/a.toml".into(), ser(&snip).unwrap());
        let b = Snippet {
            slug: "b".into(),
            ..snip.clone()
        };
        assert!(may(&ws, &ws.snippets, "snippets/b.toml", ser(&b)));
        assert!(!may(&ws, &ws.staging, "snippets/b.toml", ser(&b)));
    }

    #[test]
    fn case_variant_paths_cannot_escape_a_restrictive_child_rule() {
        let w = World::new();
        assert_eq!(w.policy.level(w.prod.id, "prod/Databases/"), Level::Viewer);
        assert_eq!(w.policy.level(w.prod.id, "PROD/"), Level::Editor);
        assert!(!may(
            &w,
            &w.prod,
            "hosts/prod/Databases/pg.toml",
            Some(b"x".to_vec())
        ));
        assert!(!may(
            &w,
            &w.prod,
            "hosts/prod/databases/pg.toml",
            Some(b"x".to_vec())
        ));
        // The databases rule also counts as a restricted child of `PROD/`'s settings.
        assert!(!may(
            &w,
            &w.prod,
            "hosts/Prod/_folder.toml",
            Some(b"".to_vec())
        ));
        // A top-level `Snippets` host folder is admins only, as `snippets` is.
        assert!(!may(
            &w,
            &w.snippets,
            "hosts/Snippets/a.toml",
            Some(b"x".to_vec())
        ));
        // A path that differs from an existing one only in case is refused.
        let stg = w.tree["identities/stg.toml"].clone();
        assert!(!may(
            &w,
            &w.staging,
            "identities/STG.toml",
            Some(stg.clone())
        ));
        assert!(!may(
            &w,
            &w.staging,
            "hosts/staging/App.toml",
            Some(w.tree["hosts/staging/app.toml"].clone())
        ));
        assert!(may(&w, &w.staging, "identities/stg.toml", Some(stg)));
    }

    #[test]
    fn editor_may_change_identity_used_only_by_their_hosts() {
        let w = World::new();
        let path = "identities/stg.toml";
        assert!(may(&w, &w.staging, path, Some(touched(&w, path))));
        assert!(may(
            &w,
            &w.staging,
            &format!("secrets/{}.age", w.stg_secret),
            Some(b"x".to_vec())
        ));
        assert!(!may(&w, &w.prod, path, Some(touched(&w, path))));
        // A new identity nothing uses needs any editor grant; a viewer has none.
        let new = toml::to_string(&identity("new", AuthMethod::Agent))
            .unwrap()
            .into_bytes();
        assert!(may(
            &w,
            &w.staging,
            "identities/new.toml",
            Some(new.clone())
        ));
        assert!(!may(&w, &w.viewer, "identities/new.toml", Some(new)));
    }

    #[test]
    fn rewriting_an_id_cannot_hijack_a_referenced_entity() {
        let w = World::new();
        // The staging editor rewrites their own identity to carry the id prod's host uses.
        let mut stolen: Identity =
            toml::from_str(std::str::from_utf8(&w.tree["identities/stg.toml"]).unwrap()).unwrap();
        stolen.id = w.identity_prod;
        let body = toml::to_string(&stolen).unwrap().into_bytes();
        assert!(!may(
            &w,
            &w.staging,
            "identities/stg.toml",
            Some(body.clone())
        ));
        assert!(!may(&w, &w.staging, "identities/other.toml", Some(body)));
        // A known_hosts entry moved to prod's address and port.
        let kh = KnownHostEntry {
            id: EntityId::new(),
            slug: "x".into(),
            host: "WEB.prod.example".into(),
            port: 22,
            key_type: "ssh-ed25519".into(),
            public_key: "k".into(),
        };
        assert!(!may(
            &w,
            &w.staging,
            "known_hosts/x.toml",
            Some(toml::to_string(&kh).unwrap().into_bytes())
        ));
    }

    #[test]
    fn folder_settings_references_count() {
        let w = World::new();
        // prod/_folder.toml uses the folder identity; prod/databases/ inherits it, where the prod
        // editor is only a viewer.
        let path = "identities/folder.toml";
        assert!(!may(&w, &w.staging, path, Some(touched(&w, path))));
        assert!(!may(&w, &w.prod, path, Some(touched(&w, path))));
        assert!(may(&w, &w.admin, path, Some(touched(&w, path))));
    }

    #[test]
    fn editor_on_parent_cannot_edit_folder_settings_inherited_by_a_restricted_child() {
        let w = World::new();
        let path = "hosts/prod/_folder.toml";
        assert!(!may(&w, &w.prod, path, Some(touched(&w, path))));
        assert!(may(&w, &w.admin, path, Some(touched(&w, path))));
        // A folder with no restricted child is fine.
        assert!(may(
            &w,
            &w.prod,
            "hosts/prod/web/_folder.toml",
            Some(b"".to_vec())
        ));
        assert!(may(
            &w,
            &w.staging,
            "hosts/staging/_folder.toml",
            Some(b"".to_vec())
        ));
        // Host files follow the nearest rule.
        assert!(may(&w, &w.prod, "hosts/prod/new.toml", Some(b"x".to_vec())));
        assert!(!may(
            &w,
            &w.prod,
            "hosts/prod/databases/pg.toml",
            Some(b"x".to_vec())
        ));
        // The root and top-level folders named like other areas are admins only.
        assert!(!may(&w, &w.prod, "hosts/top.toml", Some(b"x".to_vec())));
        assert!(!may(&w, &w.prod, "hosts/_folder.toml", Some(b"".to_vec())));
        assert!(!may(
            &w,
            &w.snippets,
            "hosts/snippets/a.toml",
            Some(b"x".to_vec())
        ));
        // Snippets and views need editor on that area.
        assert!(may(&w, &w.snippets, "snippets/a.toml", Some(b"x".to_vec())));
        assert!(!may(&w, &w.prod, "snippets/a.toml", Some(b"x".to_vec())));
        assert!(!may(&w, &w.snippets, "views/a.toml", Some(b"x".to_vec())));
    }

    #[test]
    fn member_may_add_own_device_but_not_change_role() {
        let w = World::new();
        let path = format!("{MEMBERS_DIR}/{}.toml", w.staging.slug);
        let edit = |f: &dyn Fn(&mut Member)| {
            let mut m = w.staging.clone();
            f(&mut m);
            Some(m.to_toml().unwrap().into_bytes())
        };
        let mut new_dev = w.staging.devices[0].clone();
        new_dev.id = EntityId::new();
        new_dev.ssh = ssh_line();
        // Its own age key is taken (review M4): refused; a fresh one goes in.
        assert!(!may(
            &w,
            &w.staging,
            &path,
            edit(&|m| m.devices.push(new_dev.clone()))
        ));
        new_dev.age = age_line();
        assert!(may(
            &w,
            &w.staging,
            &path,
            edit(&|m| m.devices.push(new_dev.clone()))
        ));
        assert!(may(&w, &w.staging, &path, edit(&|m| m.devices.clear())));
        assert!(!may(&w, &w.staging, &path, edit(&|m| m.role = Role::Admin)));
        assert!(!may(
            &w,
            &w.staging,
            &path,
            edit(&|m| m.name = "Boss".into())
        ));
        // Another person's recovery key, or a device's age key, is never taken as one's own.
        assert!(!may(
            &w,
            &w.staging,
            &path,
            edit(&|m| m.recovery = w.admin.recovery.clone())
        ));
        assert!(!may(
            &w,
            &w.staging,
            &path,
            edit(&|m| m.recovery = w.prod.devices[0].age.clone())
        ));
        assert!(!may(&w, &w.staging, &path, None), "delete own file");
        // A device key another person already has.
        let mut copied = new_dev.clone();
        copied.ssh = w.prod.devices[0].ssh.clone();
        assert!(!may(
            &w,
            &w.staging,
            &path,
            edit(&|m| m.devices.push(copied.clone()))
        ));
        // Signed by a device that is not in the file.
        let mut t = w.tree.clone();
        t.insert(
            path.clone(),
            edit(&|m| m.devices.push(new_dev.clone())).unwrap(),
        );
        assert!(!may_write(
            &w.policy,
            &w.staging,
            &new_dev,
            &path,
            &w.tree,
            &t,
            &w.creator(),
            &|_| Ok(false),
        )
        .unwrap());
        // Someone else's file.
        let prods = format!("{MEMBERS_DIR}/{}.toml", w.prod.slug);
        let mut other = w.prod.clone();
        other.devices.push(new_dev.clone());
        assert!(!may(
            &w,
            &w.staging,
            &prods,
            Some(other.to_toml().unwrap().into_bytes())
        ));
        // Creating a members file is joining: admins only.
        assert!(!may(
            &w,
            &w.staging,
            &format!("{MEMBERS_DIR}/new.toml"),
            edit(&|_| {})
        ));
        assert!(may(
            &w,
            &w.admin,
            &prods,
            Some(other.to_toml().unwrap().into_bytes())
        ));
    }

    /// regenerate_recovery (Task 15 ruling): a person may change their own `recovery`, signed by
    /// one of their own devices; role and name stay frozen; never someone else's file.
    #[test]
    fn member_may_change_own_recovery_only() {
        let w = World::new();
        let path = format!("{MEMBERS_DIR}/{}.toml", w.staging.slug);
        let mut m = w.staging.clone();
        m.recovery = age_line();
        let new_rec = m.to_toml().unwrap().into_bytes();
        assert!(may(&w, &w.staging, &path, Some(new_rec.clone())));
        // Together with a device change.
        let mut both = m.clone();
        both.devices.clear();
        assert!(may(
            &w,
            &w.staging,
            &path,
            Some(both.to_toml().unwrap().into_bytes())
        ));
        // Another member's key written another way (uppercase bech32 parses to the same key),
        // and any key not in its canonical form, are refused.
        let mut upper = w.staging.clone();
        upper.recovery = w.admin.recovery.to_uppercase();
        assert!(
            upper.recovery.parse::<age::x25519::Recipient>().is_ok(),
            "uppercase parses"
        );
        assert!(!may(
            &w,
            &w.staging,
            &path,
            Some(upper.to_toml().unwrap().into_bytes())
        ));
        let mut odd = w.staging.clone();
        odd.recovery = age_line().to_uppercase();
        assert!(!may(
            &w,
            &w.staging,
            &path,
            Some(odd.to_toml().unwrap().into_bytes())
        ));
        // Not an age key.
        let mut junk = w.staging.clone();
        junk.recovery = "not-a-key".into();
        assert!(!may(
            &w,
            &w.staging,
            &path,
            Some(junk.to_toml().unwrap().into_bytes())
        ));
        // Role or name with it: still frozen.
        let mut role = m.clone();
        role.role = Role::Admin;
        assert!(!may(
            &w,
            &w.staging,
            &path,
            Some(role.to_toml().unwrap().into_bytes())
        ));
        let mut name = m.clone();
        name.name = "Boss".into();
        assert!(!may(
            &w,
            &w.staging,
            &path,
            Some(name.to_toml().unwrap().into_bytes())
        ));
        // Another person's recovery: refused for a member, allowed for an admin.
        let prods = format!("{MEMBERS_DIR}/{}.toml", w.prod.slug);
        let mut other = w.prod.clone();
        other.recovery = age_line();
        let other = Some(other.to_toml().unwrap().into_bytes());
        assert!(!may(&w, &w.staging, &prods, other.clone()));
        assert!(may(&w, &w.admin, &prods, other));
        // Signed by a device that is not in the file.
        let mut stranger = w.staging.devices[0].clone();
        stranger.id = EntityId::new();
        stranger.ssh = ssh_line();
        let mut t = w.tree.clone();
        t.insert(path.clone(), new_rec);
        assert!(!may_write(
            &w.policy,
            &w.staging,
            &stranger,
            &path,
            &w.tree,
            &t,
            &w.creator(),
            &|_| Ok(false),
        )
        .unwrap());
    }

    #[test]
    fn non_admin_cannot_touch_access_or_vault_toml() {
        let w = World::new();
        for path in [ACCESS_FILE, META_FILE] {
            assert!(!may(&w, &w.prod, path, Some(b"x".to_vec())), "{path}");
            assert!(!may(&w, &w.prod, path, None), "{path}");
            assert!(may(&w, &w.admin, path, Some(b"x".to_vec())), "{path}");
        }
    }

    #[test]
    fn unknown_path_needs_admin() {
        let w = World::new();
        for path in [
            ".gitignore",
            "README.md",
            "other/x.toml",
            ".hopkeel/x.toml",
            "hosts",
        ] {
            assert!(!may(&w, &w.prod, path, Some(b"x".to_vec())), "{path}");
            assert!(may(&w, &w.admin, path, Some(b"x".to_vec())), "{path}");
        }
    }
}
