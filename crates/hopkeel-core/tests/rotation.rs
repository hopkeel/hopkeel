//! Credentials to rotate after a removal (owner 2026-11-22): the list the removal writes, the
//! marks that close it, and how peers judge both.
#![cfg(test)]

use std::collections::BTreeMap;
use std::sync::Arc;

use hopkeel_core::change::Signer;
use hopkeel_core::crypto::KeyStore;
use hopkeel_core::keys;
use hopkeel_core::model::*;
use hopkeel_core::policy::{
    may_write, rotation_list_path, rotation_mark_path, CredKind, Device, Grant, Level, Member,
    Policy, Role, Tree, ADMIN_ONLY_SECRETS,
};
use hopkeel_core::store::{ChangeId, VaultStore};
use hopkeel_core::sync::creator_trust;
use hopkeel_core::vault::Vault;
use hopkeel_core::verify::advance;
use hopkeel_core::CoreError;
use secrecy::SecretString;
use tempfile::TempDir;

struct Dev {
    _d: TempDir,
    ks: Arc<KeyStore>,
}

fn dev(name: &str) -> Dev {
    let d = TempDir::new().unwrap();
    let (ks, _) =
        KeyStore::create_with_work_factor(d.path(), &SecretString::from("p"), name, 1).unwrap();
    Dev {
        _d: d,
        ks: Arc::new(ks),
    }
}

fn member_of(ks: &KeyStore, role: Role) -> Member {
    Member {
        id: ks.person(),
        slug: ks.device_name().to_owned(),
        name: ks.device_name().to_owned(),
        role,
        recovery: ks.recovery_recipient().to_string(),
        devices: vec![Device {
            id: ks.device(),
            name: ks.device_name().to_owned(),
            age: ks.age_recipient().to_string(),
            ssh: ks.public_key().to_openssh().unwrap(),
            added: 1,
            added_by: None,
        }],
    }
}

fn grant(ks: &KeyStore, area: &str, level: Level) -> Grant {
    Grant {
        person: ks.person(),
        area: area.into(),
        level,
    }
}

fn folder(segs: &[&str]) -> FolderPath {
    FolderPath::new(segs.iter().map(|s| s.to_string()).collect()).unwrap()
}

fn host(label: &str, identity: Option<EntityId>) -> Host {
    Host {
        detect_os: None,
        agent_forward: None,
        totp: None,
        id: EntityId::new(),
        slug: String::new(),
        label: label.into(),
        hostname: format!("{}.example.com", label.to_lowercase()),
        port: None,
        username: None,
        identity,
        no_identity: false,
        proxy: None,
        no_proxy: false,
        no_startup_snippet: false,
        jump: None,
        env: BTreeMap::new(),
        startup_snippet: None,
        tags: vec![],
        terminal: None,
    }
}

fn password_identity(label: &str, secret: EntityId) -> Identity {
    Identity {
        totp: None,
        id: EntityId::new(),
        slug: String::new(),
        label: label.into(),
        username: "root".into(),
        auth: AuthMethod::Password { secret },
    }
}

fn head(v: &Vault) -> ChangeId {
    v.store().unwrap().head().unwrap().unwrap()
}

fn files_of(v: &Vault, c: &ChangeId) -> Vec<String> {
    let msg = v.store().unwrap().message(c).unwrap();
    let s = hopkeel_core::change::extract(&msg).unwrap().unwrap();
    s.manifest.files.iter().map(|f| f.path.clone()).collect()
}

fn assert_verifies(v: &Vault, admin: &KeyStore) {
    let mut t = creator_trust(v.id(), admin);
    let h = head(v);
    let a = advance(v.store().unwrap(), &mut t, &h).unwrap();
    assert!(a.unverified.is_empty(), "{:?}", a.unverified);
    assert_eq!(a.new_head, Some(h));
}

/// Priya (admin), Marco (viewer on prod/), Ana (editor on prod/). Prod hosts: Web (identity
/// db-admin, password "hunter2") and Api (identity deploy, an SSH key). Marco reads both.
struct Team {
    d: TempDir,
    priya: Dev,
    marco: Dev,
    ana: Dev,
    v: Vault,
    password: EntityId,
    db: Identity,
    key: SshKey,
}

fn team() -> Team {
    let (priya, marco, ana) = (dev("priya"), dev("marco"), dev("ana"));
    let d = TempDir::new().unwrap();
    let mut v = Vault::create_team(
        d.path(),
        "team",
        priya.ks.clone(),
        &priya.ks.recovery_recipient(),
    )
    .unwrap();
    v.put_members(&member_of(&marco.ks, Role::Member)).unwrap();
    v.put_members(&member_of(&ana.ks, Role::Member)).unwrap();
    v.put_access(&[
        grant(&marco.ks, "prod/", Level::Viewer),
        grant(&ana.ks, "prod/", Level::Editor),
    ])
    .unwrap();
    let to = [priya.ks.device_recipient(), priya.ks.recovery_recipient()];
    let (password, db, key) = v
        .batch(
            |_| "add prod".into(),
            |v| {
                let (s, _) = v.put_secret(SecretString::from("hunter2"), &to)?;
                let db = password_identity("db-admin", s);
                v.put_identity(db.clone())?;
                v.put_host(&folder(&["prod"]), host("Web", Some(db.id)))?;
                let new = keys::generate(keys::KeyKind::Ed25519, "deploy", None)?;
                let key = keys::add_key(v, &priya.ks, "deploy", new)?;
                let deploy = Identity {
                    auth: AuthMethod::Key { key: key.id },
                    ..password_identity("deploy", s)
                };
                v.put_identity(deploy.clone())?;
                v.put_host(&folder(&["prod"]), host("Api", Some(deploy.id)))?;
                v.put_host(&folder(&["prod"]), host("Api-2", Some(deploy.id)))?;
                Ok((s, db, key))
            },
        )
        .unwrap();
    Team {
        d,
        priya,
        marco,
        ana,
        v,
        password,
        db,
        key,
    }
}

/// Marco removed by Priya; returns the removal's id.
fn remove_marco(t: &mut Team) -> EntityId {
    t.v.remove_person(t.marco.ks.person(), &|_, _| {}).unwrap();
    let lists = t.v.rotation_lists(&t.priya.ks).unwrap();
    assert_eq!(lists.len(), 1, "{lists:?}");
    lists[0].removal
}

/// Ana's device on the same clone, trusting Priya's head.
fn ana(t: &Team) -> Vault {
    let trusted = head(&t.v);
    let (v, err) = Vault::open_clone(t.d.path(), Some(t.ana.ks.clone()), Some(&trusted)).unwrap();
    assert!(err.is_none(), "{err:?}");
    v
}

/// Priya sets db-admin's password to `value`, as the editors do: seal it, point at it, drop the old.
fn new_password(t: &mut Team, value: &str) {
    let to = [
        t.priya.ks.device_recipient(),
        t.priya.ks.recovery_recipient(),
    ];
    let db = t.v.identity(t.db.id).unwrap().clone();
    let AuthMethod::Password { secret: old } = db.auth else {
        panic!("db-admin signs in with a password");
    };
    t.v.batch(
        |_| "new password".into(),
        |v| {
            let (s, _) = v.put_secret(SecretString::from(value.to_owned()), &to)?;
            v.put_identity(Identity {
                auth: AuthMethod::Password { secret: s },
                ..db.clone()
            })?;
            v.delete_secret(old)
        },
    )
    .unwrap();
}

#[test]
fn removal_records_rotation_list_in_the_vault() {
    let mut t = team();
    t.v.remove_person(t.marco.ks.person(), &|_, _| {}).unwrap();
    let h = head(&t.v);
    let lists = t.v.rotation_lists(&t.priya.ks).unwrap();
    assert_eq!(lists.len(), 1);
    let l = &lists[0];
    assert_eq!((l.person, l.name.as_str()), (t.marco.ks.person(), "marco"));
    assert_eq!(l.device, None);
    // The list is part of the removal's own signed change.
    assert!(
        files_of(&t.v, &h).contains(&rotation_list_path(l.removal)),
        "{:?}",
        files_of(&t.v, &h)
    );
    let mut items: Vec<(String, CredKind, u32, bool)> = l
        .items
        .iter()
        .map(|i| (i.item.label.clone(), i.item.kind, i.item.hosts, i.done))
        .collect();
    items.sort_by(|a, b| a.0.cmp(&b.0));
    assert_eq!(
        items,
        vec![
            ("db-admin".to_string(), CredKind::Password, 1, false),
            ("deploy".to_string(), CredKind::SshKey, 2, false),
        ]
    );
    assert!(l.items.iter().any(|i| i.item.secret == t.password));
    assert_verifies(&t.v, &t.priya.ks);
    // Everyone in the vault sees it: Ana's device reads the same list.
    let a = ana(&t);
    assert_eq!(a.rotation_lists(&t.ana.ks).unwrap().len(), 1);
    // A member can't write a list: core refuses before anything is written.
    let mut a = a;
    let e = a
        .remove_person(t.priya.ks.person(), &|_, _| {})
        .unwrap_err();
    assert!(matches!(e, CoreError::Forbidden(_)), "{e:?}");
}

/// The tree at `base` with some files replaced.
struct With<'a> {
    base: (&'a dyn VaultStore, &'a ChangeId),
    files: BTreeMap<String, Option<Vec<u8>>>,
}

impl Tree for With<'_> {
    fn read(&self, path: &str) -> hopkeel_core::Result<Option<Vec<u8>>> {
        match self.files.get(path) {
            Some(f) => Ok(f.clone()),
            None => self.base.read(path),
        }
    }
    fn list(&self) -> hopkeel_core::Result<Vec<String>> {
        let mut all: std::collections::BTreeSet<String> = self.base.list()?.into_iter().collect();
        for (p, f) in &self.files {
            match f {
                Some(_) => all.insert(p.clone()),
                None => all.remove(p),
            };
        }
        Ok(all.into_iter().collect())
    }
}

/// Would peers accept `who` writing `path` as `bytes` on top of the vault's head?
fn peer_accepts(v: &Vault, who: &KeyStore, path: &str, bytes: Option<Vec<u8>>) -> bool {
    let h = head(v);
    let store = v.store().unwrap();
    let p = Policy::load(&(store, &h)).unwrap();
    let m = p.member(who.person()).unwrap().clone();
    let d = m.devices[0].clone();
    let before = (store, &h);
    let after = With {
        base: (store, &h),
        files: BTreeMap::from([(path.to_owned(), bytes)]),
    };
    may_write(&p, &m, &d, path, &before, &after, &|_| Ok(None), &|_| {
        Ok(false)
    })
    .unwrap()
}

fn mark_text(by: EntityId) -> Vec<u8> {
    format!("by = \"{by}\"\nat = 1\ndone = true\n").into_bytes()
}

#[test]
fn peer_refuses_member_written_rotation_list() {
    let mut t = team();
    let removal = remove_marco(&mut t);
    let ana = t.ana.ks.person();
    // A list (new or edited) is an admin's to write.
    let fake = EntityId::new();
    let list = format!(
        "at = 1\nperson = \"{ana}\"\nname = \"x\"\n\n[[items]]\nsecret = \"{}\"\nlabel = \"x\"\nkind = \"password\"\nhosts = 0\n",
        t.password
    );
    assert!(!peer_accepts(
        &t.v,
        &t.ana.ks,
        &rotation_list_path(fake),
        Some(list.clone().into_bytes())
    ));
    assert!(!peer_accepts(
        &t.v,
        &t.ana.ks,
        &rotation_list_path(removal),
        Some(list.into_bytes())
    ));
    assert!(!peer_accepts(
        &t.v,
        &t.ana.ks,
        &rotation_list_path(removal),
        None
    ));
    // Ana, an editor of prod/, may mark an item they could change, naming themselves.
    let mark = rotation_mark_path(removal, t.password);
    assert!(peer_accepts(&t.v, &t.ana.ks, &mark, Some(mark_text(ana))));
    // Never naming someone else, never an item the list doesn't name, never a mark for a list
    // that isn't there.
    assert!(!peer_accepts(
        &t.v,
        &t.ana.ks,
        &mark,
        Some(mark_text(t.priya.ks.person()))
    ));
    let other = rotation_mark_path(removal, EntityId::new());
    assert!(!peer_accepts(&t.v, &t.ana.ks, &other, Some(mark_text(ana))));
    let orphan = rotation_mark_path(fake, t.password);
    assert!(!peer_accepts(
        &t.v,
        &t.ana.ks,
        &orphan,
        Some(mark_text(ana))
    ));
    // The admin may write either.
    assert!(peer_accepts(
        &t.v,
        &t.priya.ks,
        &rotation_list_path(fake),
        Some(b"x = 1".to_vec())
    ));
}

#[test]
fn item_done_when_value_changed_not_when_resealed() {
    let mut t = team();
    let removal = remove_marco(&mut t);
    let done = |t: &Team, ks: &KeyStore| -> bool {
        let lists = t.v.rotation_lists(ks).unwrap();
        lists
            .iter()
            .filter(|l| l.removal == removal)
            .flat_map(|l| &l.items)
            .find(|i| i.item.kind == CredKind::Password)
            .is_none_or(|i| i.done)
    };
    // A re-seal (Ana loses prod/, so the password is sealed again without them) keeps the value.
    t.v.put_access(&[]).unwrap();
    assert!(!done(&t, &t.priya.ks));
    // The same value entered again under a new id is not a change either.
    new_password(&mut t, "hunter2");
    assert!(!done(&t, &t.priya.ks));
    // A new value is.
    new_password(&mut t, "correct horse");
    assert!(done(&t, &t.priya.ks));
    let lists = t.v.rotation_lists(&t.priya.ks).unwrap();
    let item = lists[0]
        .items
        .iter()
        .find(|i| i.item.kind == CredKind::Password)
        .unwrap();
    // Who and when come from the change that set it (display only).
    assert_eq!(item.changed_by, Some(t.priya.ks.person()));
    assert!(item.changed_at.is_some());
    assert_verifies(&t.v, &t.priya.ks);
}

#[test]
fn mark_changed_refused_for_member_under_admin_only() {
    let mut t = team();
    let removal = remove_marco(&mut t);
    // Without the rule, Ana (editor of prod/) may mark the password, and peers accept it.
    let mut a = ana(&t);
    assert_eq!(a.may_mark_rotated(removal, t.password).unwrap(), None);
    a.mark_rotated(removal, t.password).unwrap();
    let lists = a.rotation_lists(&t.ana.ks).unwrap();
    let item = lists[0]
        .items
        .iter()
        .find(|i| i.item.secret == t.password)
        .unwrap();
    assert!(item.done);
    assert_eq!(item.changed_by, Some(t.ana.ks.person()));
    assert_verifies(&a, &t.priya.ks);
    drop(a);
    // With the admin-only rule on, a member may not mark a credential: core says why, and so
    // would peers.
    t.v = Vault::open_clone(t.d.path(), Some(t.priya.ks.clone()), None)
        .unwrap()
        .0;
    t.v.put_admin_only_secrets(true).unwrap();
    let mut a = ana(&t);
    assert_eq!(
        a.may_mark_rotated(removal, t.key.secret)
            .unwrap()
            .as_deref(),
        Some(ADMIN_ONLY_SECRETS)
    );
    let e = a.mark_rotated(removal, t.key.secret).unwrap_err();
    assert!(
        matches!(&e, CoreError::Forbidden(m) if m == ADMIN_ONLY_SECRETS),
        "{e:?}"
    );
    let mark = rotation_mark_path(removal, t.key.secret);
    assert!(!peer_accepts(
        &a,
        &t.ana.ks,
        &mark,
        Some(mark_text(t.ana.ks.person()))
    ));
    // The admin may.
    assert_eq!(t.v.may_mark_rotated(removal, t.key.secret).unwrap(), None);
}

#[test]
fn list_closes_when_last_item_done() {
    let mut t = team();
    let removal = remove_marco(&mut t);
    t.v.mark_rotated(removal, t.password).unwrap();
    let lists = t.v.rotation_lists(&t.priya.ks).unwrap();
    assert_eq!(lists.len(), 1, "one item left");
    assert_eq!(lists[0].items.iter().filter(|i| !i.done).count(), 1);
    t.v.mark_rotated(removal, t.key.secret).unwrap();
    assert!(t.v.rotation_lists(&t.priya.ks).unwrap().is_empty());
    assert_verifies(&t.v, &t.priya.ks);
    // Marking an item twice, or one the list doesn't name, is refused.
    assert!(t.v.mark_rotated(removal, EntityId::new()).is_err());
}

#[test]
fn key_rotation_item_stays_open_until_old_key_removed() {
    let mut t = team();
    let removal = remove_marco(&mut t);
    let hosts = keys::hosts_using_key(&t.v, t.key.id);
    assert_eq!(hosts.len(), 2);
    // A new passphrase re-encrypts the key text (a new value under a new id), yet it is the same
    // key: Marco's copy still signs in.
    let ks = t.priya.ks.clone();
    keys::change_passphrase(
        &mut t.v,
        &ks,
        t.key.id,
        None,
        Some(SecretString::from("pp")),
    )
    .unwrap();
    let key_open = |t: &Team| {
        t.v.rotation_lists(&t.priya.ks).unwrap()[0]
            .items
            .iter()
            .any(|i| i.item.kind == CredKind::SshKey && !i.done)
    };
    assert!(key_open(&t));
    // Steps 1–2: the new key is sealed and every identity switched, with the link old → new
    // recorded in the same change.
    let ks = t.priya.ks.clone();
    let old = t.key.clone();
    let new = keys::generate(keys::KeyKind::Ed25519, "deploy-2", None).unwrap();
    let k =
        t.v.batch(
            |k: &SshKey| format!("rotate to {}", k.slug),
            |v| {
                let k = keys::rotate_commit(v, &ks, old.id, "deploy-2", new, &hosts)?;
                v.mark_key_replaced(removal, old.secret, k.id)?;
                Ok(k)
            },
        )
        .unwrap();
    let files = files_of(&t.v, &head(&t.v));
    assert!(
        files.contains(&rotation_mark_path(removal, old.secret)),
        "{files:?}"
    );
    // One change: the new key, the switched identity and the mark (review round 1).
    assert!(files.iter().any(|f| f.starts_with("keys/")), "{files:?}");
    assert!(
        files.iter().any(|f| f.starts_with("identities/")),
        "{files:?}"
    );
    // The item is found by its place, not by the key text's id the passphrase change replaced.
    assert_eq!(
        t.v.rotation_item_for_key(removal, old.id)
            .unwrap()
            .map(|i| i.secret),
        Some(old.secret)
    );
    let lists = t.v.rotation_lists(&t.priya.ks).unwrap();
    let item = lists[0]
        .items
        .iter()
        .find(|i| i.item.kind == CredKind::SshKey)
        .unwrap();
    assert!(!item.done, "the old key still signs in until it is removed");
    assert_eq!(item.replaced_by, Some(k.id));
    // Step 3: the old key is off every host.
    t.v.mark_rotated(removal, old.secret).unwrap();
    let lists = t.v.rotation_lists(&t.priya.ks).unwrap();
    let item = lists[0]
        .items
        .iter()
        .find(|i| i.item.kind == CredKind::SshKey)
        .unwrap();
    assert!(item.done);
    assert_eq!(item.changed_by, Some(t.priya.ks.person()));
    assert_verifies(&t.v, &t.priya.ks);
}

// ---- Review round 1 ----

/// Would peers accept `who` writing `files` on top of the vault's head (the policy there, adjusted
/// by `tweak`)? Every written path must pass, as the verifier judges a change.
fn peer_accepts_all(
    v: &Vault,
    who: &KeyStore,
    files: &[(String, Option<Vec<u8>>)],
    tweak: impl Fn(&mut Policy),
) -> bool {
    let h = head(v);
    let store = v.store().unwrap();
    let mut p = Policy::load(&(store, &h)).unwrap();
    tweak(&mut p);
    let m = p.member(who.person()).unwrap().clone();
    let d = m.devices[0].clone();
    let before = (store, &h);
    let after = With {
        base: (store, &h),
        files: files.iter().cloned().collect(),
    };
    files.iter().all(|(path, _)| {
        may_write(&p, &m, &d, path, &before, &after, &|_| Ok(None), &|_| {
            Ok(false)
        })
        .unwrap()
    })
}

fn mark_bytes(by: EntityId, done: bool, new_key: Option<EntityId>) -> Vec<u8> {
    let nk = new_key
        .map(|k| format!("new_key = \"{k}\"\n"))
        .unwrap_or_default();
    format!("by = \"{by}\"\nat = 1\n{nk}done = {done}\n").into_bytes()
}

/// Carol: a member who edits dev/ only (no rights on prod/).
fn add_carol(t: &mut Team) -> Dev {
    let carol = dev("carol");
    t.v.put_members(&member_of(&carol.ks, Role::Member))
        .unwrap();
    t.v.put_access(&[
        grant(&t.marco.ks, "prod/", Level::Viewer),
        grant(&t.ana.ks, "prod/", Level::Editor),
        grant(&carol.ks, "dev/", Level::Editor),
    ])
    .unwrap();
    carol
}

/// I1: marking is judged against the credential's place now, so a re-save that drops the old
/// sealed file doesn't let a member without rights on it close the item.
#[test]
fn a_member_without_rights_cannot_mark_even_after_a_same_value_resave() {
    let mut t = team();
    let carol = add_carol(&mut t);
    let removal = remove_marco(&mut t);
    let mark = rotation_mark_path(removal, t.password);
    let carols = |t: &Team| {
        peer_accepts_all(
            &t.v,
            &carol.ks,
            &[(mark.clone(), Some(mark_text(carol.ks.person())))],
            |_| {},
        )
    };
    assert!(!carols(&t), "the old file is still there");
    // Priya re-saves prod-db with the same value: a new id, the old file deleted.
    new_password(&mut t, "hunter2");
    assert!(!carols(&t), "peers refuse Carol's mark");
    assert!(
        t.v.may_mark_rotated(removal, t.password).unwrap().is_none(),
        "the admin may"
    );
    let trusted = head(&t.v);
    let (c, _) = Vault::open_clone(t.d.path(), Some(carol.ks.clone()), Some(&trusted)).unwrap();
    assert!(c.may_mark_rotated(removal, t.password).unwrap().is_some());
    // Ana, an editor of prod/, still may: she could change it where it is now.
    let ana_ok = peer_accepts_all(
        &t.v,
        &t.ana.ks,
        &[(mark.clone(), Some(mark_text(t.ana.ks.person())))],
        |_| {},
    );
    assert!(ana_ok);
}

/// I1: under the older (v1) admin-only rule a member can't give a credential a new value (a new
/// sealed file is admins only), so they can't mark one either.
#[test]
fn a_member_cannot_mark_under_the_v1_rule() {
    let mut t = team();
    let removal = remove_marco(&mut t);
    let mark = rotation_mark_path(removal, t.password);
    let ana = t.ana.ks.person();
    let v1 = |p: &mut Policy| {
        p.admin_only_secrets = true;
        p.admin_only_strict = false;
    };
    assert!(peer_accepts_all(
        &t.v,
        &t.ana.ks,
        &[(mark.clone(), Some(mark_text(ana)))],
        |_| {}
    ));
    assert!(!peer_accepts_all(
        &t.v,
        &t.ana.ks,
        &[(mark, Some(mark_text(ana)))],
        v1
    ));
}

/// I2: a member's mark can't carry a new key unless the same change switches to it, and can't
/// change or undo someone else's mark.
#[test]
fn a_member_cannot_forge_a_new_key_or_flip_a_mark() {
    let mut t = team();
    let removal = remove_marco(&mut t);
    let ana = t.ana.ks.person();
    let mark = rotation_mark_path(removal, t.key.secret);
    let accepts = |t: &Team, files: &[(String, Option<Vec<u8>>)]| {
        peer_accepts_all(&t.v, &t.ana.ks, files, |_| {})
    };
    // A pending mark naming the old key itself, or any key the identities don't switch to.
    let forged = mark_bytes(ana, false, Some(t.key.id));
    assert!(!accepts(&t, &[(mark.clone(), Some(forged))]));
    let other = mark_bytes(ana, false, Some(EntityId::new()));
    assert!(!accepts(&t, &[(mark.clone(), Some(other))]));
    // A done mark without a new key is still Ana's to write (she can change the key).
    assert!(accepts(
        &t,
        &[(mark.clone(), Some(mark_bytes(ana, true, None)))]
    ));

    // Priya marks the password done; Ana may neither flip it back nor take it over.
    t.v.mark_rotated(removal, t.password).unwrap();
    let pw = rotation_mark_path(removal, t.password);
    assert!(!accepts(
        &t,
        &[(pw.clone(), Some(mark_bytes(ana, false, None)))]
    ));
    assert!(!accepts(&t, &[(pw, Some(mark_bytes(ana, true, None)))]));
}

/// I2: the rotation's own change, which adds the new key and switches the identities, may carry
/// the link; Ana's rotation from the list then verifies, and so does her later done mark.
#[test]
fn a_members_own_rotation_and_done_mark_verify() {
    let mut t = team();
    let removal = remove_marco(&mut t);
    let mut a = ana(&t);
    let hosts = keys::hosts_using_key(&a, t.key.id);
    let ks = t.ana.ks.clone();
    let new = keys::generate(keys::KeyKind::Ed25519, "deploy-2", None).unwrap();
    let item = a.rotation_item_for_key(removal, t.key.id).unwrap().unwrap();
    a.batch(
        |_: &SshKey| "rotate".into(),
        |v| {
            let k = keys::rotate_commit(v, &ks, t.key.id, "deploy-2", new, &hosts)?;
            v.mark_key_replaced(removal, item.secret, k.id)?;
            Ok(k)
        },
    )
    .unwrap();
    assert_verifies(&a, &t.priya.ks);
    assert_eq!(a.may_mark_rotated(removal, item.secret).unwrap(), None);
    a.mark_rotated(removal, item.secret).unwrap();
    assert_verifies(&a, &t.priya.ks);
}

/// M1: a mark's path is exactly the canonical one; another spelling of the same ids is refused.
#[test]
fn a_mark_path_must_be_canonical() {
    let mut t = team();
    let removal = remove_marco(&mut t);
    let ana = t.ana.ks.person();
    let lower = format!(
        ".hopkeel/rotate/{}/{}.toml",
        removal.to_string().to_lowercase(),
        t.password
    );
    assert!(!peer_accepts_all(
        &t.v,
        &t.ana.ks,
        &[(lower, Some(mark_text(ana)))],
        |_| {}
    ));
}

// ---- Tiny round ----

/// N1: another member's pending mark blocks a member (greyed with why, refused by peers) until
/// it is a week old; then any member who may change the credential may take it over. A
/// member's pending mark with no new key (a squat that rotates nothing) is refused.
#[test]
fn a_pending_mark_blocks_others_for_a_week_then_may_be_taken_over() {
    let mut t = team();
    let bob = dev("bob");
    t.v.put_members(&member_of(&bob.ks, Role::Member)).unwrap();
    t.v.put_access(&[
        grant(&t.marco.ks, "prod/", Level::Viewer),
        grant(&t.ana.ks, "prod/", Level::Editor),
        grant(&bob.ks, "prod/", Level::Editor),
    ])
    .unwrap();
    let removal = remove_marco(&mut t);
    // Ana rotates the key and chooses Later: her pending mark links the new key.
    let mut a = ana(&t);
    let hosts = keys::hosts_using_key(&a, t.key.id);
    let ks = t.ana.ks.clone();
    let new = keys::generate(keys::KeyKind::Ed25519, "deploy-2", None).unwrap();
    let item = a.rotation_item_for_key(removal, t.key.id).unwrap().unwrap();
    let k = a
        .batch(
            |_: &SshKey| "rotate".into(),
            |v| {
                let k = keys::rotate_commit(v, &ks, t.key.id, "deploy-2", new, &hosts)?;
                v.mark_key_replaced(removal, item.secret, k.id)?;
                Ok(k)
            },
        )
        .unwrap();
    let pending = a
        .rotation_item(removal, item.secret)
        .unwrap()
        .unwrap()
        .1
        .unwrap();
    drop(a);
    // Bob's button is greyed with why.
    let trusted = head(&t.v);
    let (b, _) = Vault::open_clone(t.d.path(), Some(bob.ks.clone()), Some(&trusted)).unwrap();
    let why = b.may_mark_rotated(removal, item.secret).unwrap();
    assert!(why.as_deref().is_some_and(|w| w.contains("ana")), "{why:?}");
    // Peers: refused within the week, taken over after it.
    let path = rotation_mark_path(removal, item.secret);
    let bobs = |at: i64| {
        format!(
            "by = \"{}\"\nat = {at}\nnew_key = \"{}\"\ndone = true\n",
            bob.ks.person(),
            k.id
        )
        .into_bytes()
    };
    let accepts =
        |at: i64| peer_accepts_all(&b, &bob.ks, &[(path.clone(), Some(bobs(at)))], |_| {});
    assert!(!accepts(pending.at + 3600));
    assert!(accepts(pending.at + 8 * 24 * 3600));
    // A member's pending mark that links no new key does nothing but block: refused.
    let squat = rotation_mark_path(removal, t.password);
    assert!(!peer_accepts_all(
        &b,
        &bob.ks,
        &[(squat, Some(mark_bytes(bob.ks.person(), false, None)))],
        |_| {}
    ));
}
