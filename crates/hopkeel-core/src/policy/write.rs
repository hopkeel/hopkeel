//! The write rule (M3-R7, minimal git team vaults, owner 2026-11-23): may this person's device
//! change this path?

use super::access::{same_key, Device, Member, Policy, Role};
use super::refs::parse;
use super::rotation::{
    list_of, mark_of, read_list, read_mark, switches_to, RotationList, RotationMark, ROTATE_DIR,
};
use super::{Tree, ACCESS_FILE, MEMBERS_DIR, META_FILE, RULES_FILE};
use crate::vault::paths::*;
use crate::Result;

/// Whether `signer` (signing with `signer_device`) may change `path` from its `before` content
/// to its `after` content; a deletion is a write of the path. Admins (by `p`, not by the
/// `signer` argument) may write anything. Every other member may write every host, folder
/// settings, tunnel, snippet, view, identity, key, `known_hosts` entry and sealed value, and:
/// - `.hopkeel/members/<x>.toml`: the person in it changing only their devices and recovery key,
///   signed by one of their existing devices (`own_devices_only`).
/// - `.hopkeel/rotate/<removal>.toml`: a new list naming the signer as the person (their own
///   device revoke, `own_list_ok`); a list is never changed or deleted by a member.
/// - `.hopkeel/rotate/<removal>/<secret>.toml`: a mark (see `mark_ok`).
///
/// Everything else under `.hopkeel/` (vault settings, other people, roles) and any other path
/// needs an admin.
/// - A device a members file adds may not reuse an age key any member's device or recovery
///   holds, nor one any members file listed earlier in history (`retired`).
/// - A path that equals another existing path but for case is refused, and so is a new path
///   (absent before) with a segment that is not ASCII or not a valid new folder name
///   (`validate_new_segment`): a filesystem could alias it to another (Unicode normalisation, a
///   trailing dot or space). Existing paths stay editable and deletable.
pub fn may_write(
    p: &Policy,
    signer: &Member,
    signer_device: &Device,
    path: &str,
    before: &dyn Tree,
    after: &dyn Tree,
    retired: &dyn Fn(&str) -> Result<bool>,
) -> Result<bool> {
    // A test build's folder access files. Before the format names major 2 an admin may create
    // or edit them, as those builds did: a fresh clone verifies that history from the anchor, and
    // refusing it refused everything after it (owner, 2026-12-06; this reopens review M7 for
    // admins, who can already remove every other member). From major 2 nobody writes them, and
    // an admin may only delete them, which makes the vault standard (SEC-09: a build that refuses
    // the deletion stops at the bump and opens the vault read-only). An unreadable vault.toml
    // allows neither.
    if path == ACCESS_FILE || path == RULES_FILE {
        let admin = p.member(signer.id).is_some_and(|m| m.role == Role::Admin);
        let Some(major) = format_major_at(before)? else {
            return Ok(false);
        };
        return Ok(admin
            && if after.read(path)?.is_some() {
                major < STANDARD_FROM_MAJOR
            } else {
                major >= STANDARD_FROM_MAJOR && before.read(path)?.is_some()
            });
    }
    match p.member(signer.id).map(|m| m.role) {
        Some(Role::Admin) => return Ok(true),
        Some(Role::Member) => {}
        // Someone the policy doesn't list writes nothing.
        None => return Ok(false),
    }
    // Only a new path can create an alias; what already exists stays editable.
    let plain = |s: &str| s.is_ascii() && validate_new_segment(s).is_ok();
    if !path.split('/').all(plain) && before.read(path)?.is_none() {
        return Ok(false);
    }
    let Some((top, _)) = path.split_once('/') else {
        return Ok(false);
    };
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
    Ok(match top {
        HOSTS_DIR | TUNNELS_DIR | SNIPPETS_DIR | VIEWS_DIR | IDENTITIES_DIR | KEYS_DIR
        | KNOWN_HOSTS_DIR | SECRETS_DIR => true,
        ".hopkeel" if path.starts_with(&format!("{MEMBERS_DIR}/")) => {
            own_devices_only(p, signer, signer_device, path, before, after, retired)?
        }
        ".hopkeel" if path.starts_with(&format!("{ROTATE_DIR}/")) => {
            own_list_ok(p, signer, path, before, after)? || mark_ok(signer, path, before, after)?
        }
        _ => false,
    })
}

/// The first vault format whose verifier accepts an admin deleting the folder access files.
const STANDARD_FROM_MAJOR: u64 = 2;

/// The major `format_version` the tree's `vault.toml` names; None when it is missing or unreadable.
fn format_major_at(t: &dyn Tree) -> Result<Option<u64>> {
    #[derive(serde::Deserialize)]
    struct Meta {
        format_version: String,
    }
    Ok(t.read(META_FILE)?
        .and_then(|b| parse::<Meta>(&b))
        .and_then(|m| m.format_version.split('.').next()?.parse().ok()))
}

/// A member's own Credentials to rotate list (the revoke of one of their devices writes it in the
/// same change): a new list, spelt canonically, naming the signer as `person`, with their name as
/// the policy lists it and a device, in a change that takes at least one of their devices off
/// their members file (review I1: a list can't say someone else left, nor stand on its own).
/// Lists only ever add work (they name credentials to change and grant nothing), so this is safe;
/// changing or deleting a list could hide work, so that stays an admin's.
fn own_list_ok(
    p: &Policy,
    signer: &Member,
    path: &str,
    before: &dyn Tree,
    after: &dyn Tree,
) -> Result<bool> {
    if list_of(path).is_none() || before.read(path)?.is_some() {
        return Ok(false);
    }
    let Some(me) = p.member(signer.id) else {
        return Ok(false);
    };
    let Some(list) = after.read(path)?.and_then(|b| parse::<RotationList>(&b)) else {
        return Ok(false);
    };
    if list.person != me.id || list.name != me.name {
        return Ok(false);
    }
    let file = format!("{MEMBERS_DIR}/{}.toml", me.slug);
    let devices = |t: &dyn Tree| -> Result<Option<Vec<crate::policy::Device>>> {
        Ok(t.read(&file)?
            .and_then(|b| Member::parse(&b).ok())
            .filter(|m| m.id == me.id)
            .map(|m| m.devices))
    };
    let (Some(was), Some(now)) = (devices(before)?, devices(after)?) else {
        return Ok(false);
    };
    // The list names exactly the devices this change takes off (N4), in the text a revoke or a
    // replace writes: their names in members-file order, joined by ", " (never split: a name may
    // hold ", " itself, N10).
    let gone: Vec<&str> = was
        .iter()
        .filter(|d| !now.iter().any(|n| n.id == d.id))
        .map(|d| d.name.as_str())
        .collect();
    Ok(!gone.is_empty() && list.device.as_deref() == Some(gone.join(", ").as_str()))
}

/// A member's mark on a credential to rotate: spelt canonically; naming the signer; for an item of
/// a list already in `before`; never undoing a done mark; a pending mark links a new key, and only
/// in the change that switches to it. Any member may mark any item, or replace anyone's mark.
fn mark_ok(signer: &Member, path: &str, before: &dyn Tree, after: &dyn Tree) -> Result<bool> {
    let Some((removal, secret)) = mark_of(path) else {
        return Ok(false);
    };
    let Some(item) =
        read_list(before, removal)?.and_then(|l| l.items.into_iter().find(|i| i.secret == secret))
    else {
        return Ok(false);
    };
    let Some(mark) = after.read(path)?.and_then(|b| parse::<RotationMark>(&b)) else {
        return Ok(false);
    };
    if mark.by != signer.id {
        return Ok(false);
    }
    let old = read_mark(before, removal, secret)?;
    if old.as_ref().is_some_and(|o| o.done && !mark.done) {
        return Ok(false);
    }
    // A pending mark links a new key (a rotation); one that doesn't rotates nothing.
    if !mark.done && mark.new_key.is_none() {
        return Ok(false);
    }
    let linked = old.as_ref().and_then(|o| o.new_key);
    if mark.new_key != linked {
        return match mark.new_key {
            Some(new) => switches_to(before, after, item.owner.as_deref(), new),
            None => Ok(false),
        };
    }
    Ok(true)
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
    use crate::model::*;
    use crate::policy::fixture::*;
    use crate::policy::{Role, ACCESS_FILE, MEMBERS_DIR, META_FILE, RULES_FILE};

    /// May `who` change `path` from the world's tree to `after` (None: delete it)?
    fn may(w: &World, who: &Member, path: &str, after: Option<Vec<u8>>) -> bool {
        let mut t = w.tree.clone();
        match after {
            Some(b) => t.insert(path.into(), b),
            None => t.remove(path),
        };
        may_write(&w.policy, who, &who.devices[0], path, &w.tree, &t, &|_| {
            Ok(false)
        })
        .unwrap()
    }

    fn touched(w: &World, path: &str) -> Vec<u8> {
        let mut b = w.tree[path].clone();
        b.extend_from_slice(b"\n");
        b
    }

    fn host_at(w: &World, path: &str) -> Host {
        parse(&w.tree[path]).unwrap()
    }

    fn ser<T: serde::Serialize>(v: &T) -> Option<Vec<u8>> {
        Some(toml::to_string(v).unwrap().into_bytes())
    }

    #[test]
    fn existing_paths_under_non_ascii_folders_stay_editable() {
        let mut w = World::new();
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
    fn a_path_differing_only_in_case_is_refused() {
        let w = World::new();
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

    /// Minimal git team vaults (owner 2026-11-23): every member may change and delete every
    /// host, folder settings, tunnel, snippet, view, identity, key, known host and sealed value,
    /// wherever it sits, and add new ones; no folder rule decides it.
    #[test]
    fn every_member_may_write_every_entity_and_secret() {
        let w = World::new();
        let paths = [
            "hosts/prod/web.toml",
            "hosts/prod/_folder.toml",
            "hosts/staging/app.toml",
            w.path_of_identity_prod.as_str(),
            "identities/folder.toml",
            "keys/prod-key.toml",
            "tunnels/web-db.toml",
            "known_hosts/web.toml",
            &format!("secrets/{}.age", w.prod_key_secret),
            &format!("secrets/{}.age", w.orphan_of_prod),
        ];
        for who in [&w.staging, &w.viewer, &w.snippets] {
            for path in paths {
                assert!(may(&w, who, path, Some(touched(&w, path))), "edit {path}");
                assert!(may(&w, who, path, None), "delete {path}");
            }
            for path in [
                "hosts/top.toml",
                "hosts/_folder.toml",
                "hosts/snippets/a.toml",
                "hosts/prod/databases/pg.toml",
                "snippets/a.toml",
                "views/a.toml",
                &format!("secrets/{}.age", EntityId::new()),
            ] {
                assert!(may(&w, who, path, Some(b"x".to_vec())), "add {path}");
            }
        }
        // Someone not in the members files may write nothing.
        let mut stranger = w.staging.clone();
        stranger.id = EntityId::new();
        assert!(!may(
            &w,
            &stranger,
            "hosts/prod/web.toml",
            Some(b"x".to_vec())
        ));
    }

    fn list_text(person: EntityId, name: &str, device: Option<&str>) -> Vec<u8> {
        let device = device.map_or(String::new(), |d| format!("device = \"{d}\"\n"));
        format!("at = 1\nperson = \"{person}\"\nname = \"{name}\"\n{device}").into_bytes()
    }

    /// May `who` make the change `files` (None: delete) to the world's tree, for `path`?
    fn may_all(w: &World, who: &Member, files: &[(&str, Option<Vec<u8>>)], path: &str) -> bool {
        let mut t = w.tree.clone();
        for (p, b) in files {
            match b {
                Some(b) => t.insert((*p).into(), b.clone()),
                None => t.remove(*p),
            };
        }
        may_write(&w.policy, who, &who.devices[0], path, &w.tree, &t, &|_| {
            Ok(false)
        })
        .unwrap()
    }

    /// A member's own device revoke writes its Credentials to rotate list in the same change:
    /// a new list naming them, with their name as the vault lists it and the device, in the
    /// change that takes one of their devices off (review I1: a list can't say someone else left).
    /// Anyone else's list, or changing or deleting one, needs an admin.
    #[test]
    fn a_member_list_must_be_their_own_revoke() {
        let mut w = World::new();
        // Staging has a second device, which the revoke takes off.
        let mine = format!("{MEMBERS_DIR}/{}.toml", w.staging.slug);
        let mut two = w.staging.clone();
        let mut old = two.devices[0].clone();
        old.id = EntityId::new();
        old.name = "laptop, work".into();
        old.ssh = ssh_line();
        old.age = age_line();
        two.devices.push(old);
        w.tree
            .insert(mine.clone(), two.to_toml().unwrap().into_bytes());
        w.policy = Policy::load(&w.tree).unwrap();
        let revoked = Some(w.staging.to_toml().unwrap().into_bytes());
        let path = crate::policy::rotation_list_path(EntityId::new());
        let name = w.staging.name.clone();
        // A device name holding ", " (N10).
        let ok = list_text(w.staging.id, &name, Some("laptop, work"));
        let st = w.staging.clone();
        assert!(may_all(
            &w,
            &st,
            &[(&mine, revoked.clone()), (&path, Some(ok.clone()))],
            &path
        ));
        // Saying someone else left, by name or by person.
        let lie = list_text(w.staging.id, "Priya", Some("laptop, work"));
        assert!(!may_all(
            &w,
            &st,
            &[(&mine, revoked.clone()), (&path, Some(lie))],
            &path
        ));
        let other = list_text(w.prod.id, &w.prod.name, Some("laptop, work"));
        assert!(!may_all(
            &w,
            &st,
            &[(&mine, revoked.clone()), (&path, Some(other))],
            &path
        ));
        // Naming a device the change doesn't take off (N4).
        let wrong = list_text(w.staging.id, &name, Some(&w.staging.devices[0].name));
        assert!(!may_all(
            &w,
            &st,
            &[(&mine, revoked.clone()), (&path, Some(wrong))],
            &path
        ));
        // No device named.
        let bare = list_text(w.staging.id, &name, None);
        assert!(!may_all(
            &w,
            &st,
            &[(&mine, revoked.clone()), (&path, Some(bare))],
            &path
        ));
        // Not in a change that takes one of their devices off.
        assert!(!may_all(&w, &st, &[(&path, Some(ok.clone()))], &path));
        assert!(!may(&w, &st, &path, Some(b"junk".to_vec())));
        let lower = path.to_lowercase();
        assert!(!may_all(
            &w,
            &st,
            &[(&mine, revoked), (&lower, Some(ok.clone()))],
            &lower
        ));
        w.tree.insert(path.clone(), ok);
        assert!(!may(&w, &st, &path, Some(touched(&w, &path))));
        assert!(!may(&w, &st, &path, None));
        assert!(may(&w, &w.admin, &path, None));
    }

    /// While the format is major 1, an admin may create and edit a test build's folder access
    /// files, as those builds did (owner, 2026-12-06: a fresh clone must verify that history).
    /// A member may not, nobody deletes them before the bump, and with no readable vault.toml
    /// nobody writes them at all.
    #[test]
    fn before_the_bump_only_an_admin_writes_the_old_folder_access_files() {
        let mut w = World::new();
        for path in [ACCESS_FILE, RULES_FILE] {
            for who in [&w.admin, &w.prod] {
                assert!(
                    !may(&w, who, path, Some(b"x".to_vec())),
                    "no vault.toml {path}"
                );
            }
        }
        w.tree
            .insert(META_FILE.into(), b"format_version = \"1.0\"\n".to_vec());
        for path in [ACCESS_FILE, RULES_FILE] {
            assert!(
                may(&w, &w.admin, path, Some(b"x".to_vec())),
                "admin create {path}"
            );
            assert!(
                !may(&w, &w.prod, path, Some(b"x".to_vec())),
                "member create {path}"
            );
        }
        w.tree.insert(ACCESS_FILE.into(), b"[[grant]]\n".to_vec());
        w.tree
            .insert(RULES_FILE.into(), b"admin_only_secrets = true\n".to_vec());
        for path in [ACCESS_FILE, RULES_FILE] {
            let edited = Some(touched(&w, path));
            assert!(may(&w, &w.admin, path, edited.clone()), "admin edit {path}");
            assert!(!may(&w, &w.prod, path, edited), "member edit {path}");
            assert!(
                !may(&w, &w.admin, path, None),
                "delete before the bump {path}"
            );
        }
    }

    /// Making a vault standard (owner, 2026-12-05): once the format names major 2, an admin may
    /// delete the folder access files; nobody else may, and nobody creates or edits them.
    #[test]
    fn an_admin_deletes_the_old_folder_access_files_after_the_bump() {
        let mut w = World::new();
        w.tree
            .insert(META_FILE.into(), b"format_version = \"2.0\"\n".to_vec());
        for path in [ACCESS_FILE, RULES_FILE] {
            assert!(
                !may(&w, &w.admin, path, Some(b"x".to_vec())),
                "create {path}"
            );
        }
        w.tree.insert(ACCESS_FILE.into(), b"[[grant]]\n".to_vec());
        w.tree
            .insert(RULES_FILE.into(), b"admin_only_secrets = true\n".to_vec());
        for path in [ACCESS_FILE, RULES_FILE] {
            assert!(may(&w, &w.admin, path, None), "admin delete {path}");
            assert!(!may(&w, &w.prod, path, None), "member delete {path}");
            let edited = Some(touched(&w, path));
            assert!(!may(&w, &w.admin, path, edited.clone()), "edit {path}");
            assert!(!may(&w, &w.prod, path, edited), "edit {path}");
        }
        // A vault.toml that doesn't parse is not past the bump.
        w.tree
            .insert(META_FILE.into(), b"format_version = [".to_vec());
        assert!(!may(&w, &w.admin, RULES_FILE, None));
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
            &|_| Ok(false),
        )
        .unwrap());
    }

    #[test]
    fn non_admin_cannot_touch_vault_toml() {
        let w = World::new();
        assert!(!may(&w, &w.prod, META_FILE, Some(b"x".to_vec())));
        assert!(!may(&w, &w.prod, META_FILE, None));
        assert!(may(&w, &w.admin, META_FILE, Some(b"x".to_vec())));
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
