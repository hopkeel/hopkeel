//! Re-encryption when who can read a secret changes (spec §6.4, §6.5).
#![cfg(test)]

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::Arc;

use hopkeel_core::change::Signer;
use hopkeel_core::crypto::KeyStore;
use hopkeel_core::model::*;
use hopkeel_core::policy::{rotation_list, Device, Policy, Role};
use hopkeel_core::store::{ChangeId, VaultStore};
use hopkeel_core::sync::creator_trust;
use hopkeel_core::testing::{
    assert_verifies, files_of, folder, head, member_of, password_identity,
};
use hopkeel_core::vault::Vault;
use hopkeel_core::verify::advance;
use secrecy::{ExposeSecret, SecretString};
use tempfile::TempDir;

struct Dev {
    _d: TempDir,
    ks: Arc<KeyStore>,
    rk: hopkeel_core::crypto::RecoveryKey,
}

fn dev(name: &str) -> Dev {
    let d = TempDir::new().unwrap();
    let (ks, rk) =
        KeyStore::create_with_work_factor(d.path(), &SecretString::from("p"), name, 1).unwrap();
    Dev {
        _d: d,
        ks: Arc::new(ks),
        rk,
    }
}

fn host(label: &str, identity: Option<EntityId>) -> Host {
    Host {
        identity,
        ..Host::new(label, format!("{}.example.com", label.to_lowercase()))
    }
}

fn secret_path(id: EntityId) -> String {
    format!("secrets/{id}.age")
}

/// The secret's plaintext as `who` opens it from the working tree, or None when it can't.
fn open_as(root: &std::path::Path, id: EntityId, who: &age::x25519::Identity) -> Option<String> {
    let blob = std::fs::read(root.join(secret_path(id))).unwrap();
    open_blob(&blob, who)
}

fn open_blob(blob: &[u8], who: &age::x25519::Identity) -> Option<String> {
    let plain = hopkeel_core::crypto::secrets::open(blob, who).ok()?;
    Some(String::from_utf8(plain.expose_secret().to_vec()).unwrap())
}

/// Priya (admin) makes a team vault with Marco and Ana (members), and a prod host using identity
/// "db-admin" whose password is `secret`. Every member reads every secret.
struct Team {
    d: TempDir,
    priya: Dev,
    marco: Dev,
    ana: Dev,
    v: Vault,
    secret: EntityId,
    web: Host,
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
    let to = [priya.ks.device_recipient(), priya.ks.recovery_recipient()];
    let (secret, web) = v
        .batch(
            |_| "add web".into(),
            |v| {
                let (s, _) = v.put_secret(SecretString::from("hunter2"), &to)?;
                let i = password_identity("db-admin", s);
                let web = host("Web", Some(i.id));
                v.put_identity(i)?;
                v.put_host(&folder(&["prod"]), web.clone())?;
                Ok((s, web))
            },
        )
        .unwrap();
    Team {
        d,
        priya,
        marco,
        ana,
        v,
        secret,
        web,
    }
}

/// Minimal team vaults (owner 2026-11-23): every member reads every secret, and any member may
/// give one a new value; peers verify it and every member can open it.
#[test]
fn every_member_can_change_any_secret() {
    let t = team();
    let root = t.d.path().to_owned();
    for d in [&t.marco, &t.ana] {
        assert_eq!(
            open_as(&root, t.secret, d.ks.device_identity()).as_deref(),
            Some("hunter2")
        );
        assert_eq!(
            open_as(&root, t.secret, d.rk.identity()).as_deref(),
            Some("hunter2")
        );
    }
    // Marco, a member with no folder rule anywhere, sets db-admin's password from his device.
    let trusted = head(&t.v);
    let (mut m, err) = Vault::open_clone(&root, Some(t.marco.ks.clone()), Some(&trusted)).unwrap();
    assert!(err.is_none(), "{err:?}");
    let db = m
        .identities()
        .find(|i| i.label == "db-admin")
        .unwrap()
        .clone();
    let to = [t.marco.ks.device_recipient()];
    let s = m
        .batch(
            |_| "new password".into(),
            |v| {
                let (s, _) = v.put_secret(SecretString::from("n3w"), &to)?;
                v.put_identity(Identity {
                    auth: AuthMethod::Password { secret: s },
                    ..db.clone()
                })?;
                v.delete_secret(t.secret)?;
                Ok(s)
            },
        )
        .unwrap();
    for who in [
        t.priya.ks.device_identity(),
        t.priya.rk.identity(),
        t.ana.ks.device_identity(),
        t.ana.rk.identity(),
    ] {
        assert_eq!(open_as(&root, s, who).as_deref(), Some("n3w"));
    }
    assert_verifies(&m, &t.priya.ks);
}

/// Removing someone re-seals every secret to the members who stay (all their devices and
/// recovery keys), in the removal's own change; the removed person opens none of the new versions.
#[test]
fn removal_reseals_to_remaining_members() {
    let mut t = team();
    let root = t.d.path().to_owned();
    t.v.remove_person(t.marco.ks.person(), &|_, _| {}).unwrap();
    let h = head(&t.v);
    assert!(files_of(&t.v, &h).contains(&secret_path(t.secret)));
    assert_eq!(open_as(&root, t.secret, t.marco.ks.device_identity()), None);
    assert_eq!(open_as(&root, t.secret, t.marco.rk.identity()), None);
    for who in [
        t.priya.ks.device_identity(),
        t.priya.rk.identity(),
        t.ana.ks.device_identity(),
        t.ana.rk.identity(),
    ] {
        assert_eq!(open_as(&root, t.secret, who).as_deref(), Some("hunter2"));
    }
    assert_verifies(&t.v, &t.priya.ks);
}

#[test]
fn removed_member_cannot_open_new_versions() {
    let mut t = team();
    let root = t.d.path().to_owned();
    let marco = t.marco.ks.device_identity();
    assert_eq!(open_as(&root, t.secret, marco).as_deref(), Some("hunter2"));
    let old = head(&t.v);

    t.v.remove_member(t.marco.ks.person()).unwrap();
    let h = head(&t.v);
    assert!(t.v.policy().member(t.marco.ks.person()).is_none());
    assert!(files_of(&t.v, &h).contains(&secret_path(t.secret)));
    assert_eq!(open_as(&root, t.secret, marco), None);
    assert_eq!(open_as(&root, t.secret, t.marco.rk.identity()), None);
    assert_eq!(
        open_as(&root, t.secret, t.priya.ks.device_identity()).as_deref(),
        Some("hunter2")
    );
    // No pretense of revocation: the version he could read stays in history.
    let was =
        t.v.store()
            .unwrap()
            .read_at(&old, &secret_path(t.secret))
            .unwrap()
            .unwrap();
    assert_eq!(open_blob(&was, marco).as_deref(), Some("hunter2"));
    assert_verifies(&t.v, &t.priya.ks);
}

#[test]
fn rotation_list_names_what_they_could_read() {
    let mut t = team();
    // A key in prod/ (through an identity) and a staging password: Marco read every one.
    let to = [t.priya.ks.device_recipient()];
    let (key_secret, stg_secret) =
        t.v.batch(
            |_| "more".into(),
            |v| {
                let (ks, _) = v.put_secret(SecretString::from("k"), &to)?;
                let (ps, _) = v.put_secret(SecretString::from("p"), &to)?;
                let key = SshKey {
                    id: EntityId::new(),
                    slug: String::new(),
                    label: "prod-deploy".into(),
                    key_type: "ssh-ed25519".into(),
                    public_key: "ssh-ed25519 AAAA".into(),
                    comment: String::new(),
                    created: "2026-11-20".into(),
                    secret: ks,
                    passphrase: None,
                    encrypted: false,
                };
                let i = Identity {
                    auth: AuthMethod::Key { key: key.id },
                    ..password_identity("deploy", ks)
                };
                v.put_key(key)?;
                let api = host("Api", Some(i.id));
                v.put_identity(i)?;
                v.put_host(&folder(&["prod"]), api)?;
                let si = password_identity("bastion-eu", ps);
                let stg = host("Stg", Some(si.id));
                v.put_identity(si)?;
                v.put_host(&folder(&["staging"]), stg)?;
                Ok((ks, ps))
            },
        )
        .unwrap();
    let before: Policy = t.v.policy().clone();
    t.v.remove_member(t.marco.ks.person()).unwrap();

    let h = head(&t.v);
    let tree = (t.v.store().unwrap(), &h);
    let got = rotation_list(&before, &[t.marco.ks.person()], &tree).unwrap();
    let mut names: Vec<(String, String)> = got
        .iter()
        .map(|r| (r.label.clone(), r.kind.clone()))
        .collect();
    names.sort();
    assert_eq!(
        names,
        vec![
            ("bastion-eu".to_string(), "password".to_string()),
            ("db-admin".to_string(), "password".to_string()),
            ("prod-deploy".to_string(), "SSH key".to_string()),
        ]
    );
    assert!(got.iter().any(|r| r.secret == key_secret));
    assert!(got.iter().any(|r| r.secret == stg_secret));
    // A removed device lists what its person could read.
    let by_device = rotation_list(&before, &[t.marco.ks.device()], &tree).unwrap();
    assert_eq!(by_device.len(), 3);
    // Someone who isn't a member has nothing to rotate.
    assert!(rotation_list(&before, &[EntityId::new()], &tree)
        .unwrap()
        .is_empty());
}

#[test]
fn reseal_targets_only_trusted_policy() {
    let t = team();
    let trusted = head(&t.v);
    drop(t.v);
    let mallory = dev("mallory");
    let (mut v, err) =
        Vault::open_clone(t.d.path(), Some(t.marco.ks.clone()), Some(&trusted)).unwrap();
    assert!(err.is_none(), "{err:?}");
    // Marco (not an admin) writes Mallory in as an admin locally. Peers will refuse that change,
    // and nothing may be sealed to her meanwhile.
    v.put_members(&member_of(&mallory.ks, Role::Admin)).unwrap();
    let to = [t.marco.ks.device_recipient()];
    let s = v
        .batch(
            |_| "add api".into(),
            |v| {
                let (s, _) = v.put_secret(SecretString::from("new"), &to)?;
                let i = password_identity("api", s);
                let h = host("Api", Some(i.id));
                v.put_identity(i)?;
                v.put_host(&folder(&["prod"]), h)?;
                Ok(s)
            },
        )
        .unwrap();
    let root = t.d.path();
    assert_eq!(open_as(root, s, mallory.ks.device_identity()), None);
    assert_eq!(open_as(root, s, mallory.rk.identity()), None);
    assert_eq!(
        open_as(root, s, t.marco.ks.device_identity()).as_deref(),
        Some("new")
    );
    for who in [t.priya.ks.device_identity(), t.ana.ks.device_identity()] {
        assert_eq!(open_as(root, s, who).as_deref(), Some("new"));
    }
}

/// Review I2 (rewrites `change_requiring_unreadable_reseal_is_refused_up_front` and
/// `reseal_this_device_cannot_open_is_refused`): a removal whose re-seal needs a value this
/// device can't open (a stale version only Marco opens, written by hand) is refused up front,
/// alone or inside a batch: no change, no file left behind, the person still listed.
#[test]
fn a_reseal_this_device_cannot_open_is_refused_up_front() {
    let t = team();
    let rel = secret_path(t.secret);
    let blob = hopkeel_core::crypto::secrets::seal(
        &secrecy::SecretSlice::from(b"hunter2".to_vec()),
        &[t.marco.ks.device_recipient()],
    )
    .unwrap();
    std::fs::write(t.d.path().join(&rel), blob).unwrap();
    let mut st = hopkeel_core::store::GitStore::open(t.d.path()).unwrap();
    let trusted = st.commit(&[PathBuf::from(&rel)], "stale", None).unwrap();
    drop(st);
    drop(t.v);
    let (mut v, _) =
        Vault::open_clone(t.d.path(), Some(t.priya.ks.clone()), Some(&trusted)).unwrap();
    let listing = |v: &Vault| {
        let mut l: Vec<String> = hopkeel_core::policy::Tree::list(v).unwrap();
        l.sort();
        l
    };
    let files = listing(&v);
    let e = v.remove_person(t.ana.ks.person(), &|_, _| {}).unwrap_err();
    assert!(
        e.to_string().contains(
            "Only an admin or someone who can read db-admin (password) can make this change"
        ),
        "{e}"
    );
    assert_eq!(head(&v), trusted);
    assert_eq!(listing(&v), files);
    assert!(v.policy().member(t.ana.ks.person()).is_some());
    let e = v
        .batch(
            |_| "two".into(),
            |v| {
                v.put_host(&folder(&["staging"]), host("Fine", None))?;
                v.remove_member(t.ana.ks.person())?;
                v.reseal_for_policy(&|_, _| {})
            },
        )
        .unwrap_err();
    assert!(e.to_string().contains("db-admin"), "{e}");
    assert_eq!(head(&v), trusted);
    assert!(v.hosts().all(|(_, h)| h.label != "Fine"));
}

#[test]
fn personal_vault_reseal_keeps_device_and_recovery() {
    let me = dev("laptop");
    let d = TempDir::new().unwrap();
    let signer: Arc<dyn Signer + Send + Sync> = me.ks.clone();
    let mut v = Vault::create(d.path(), "personal", Some(signer)).unwrap();
    v.anchor_if_needed(&me.ks.recovery_recipient())
        .unwrap()
        .unwrap();
    let to = [me.ks.device_recipient(), me.ks.recovery_recipient()];
    let s = v
        .batch(
            |_| "add".into(),
            |v| {
                let (s, _) = v.put_secret(SecretString::from("pw"), &to)?;
                let i = password_identity("me", s);
                v.put_host(&folder(&["prod"]), host("Web", Some(i.id)))?;
                v.put_identity(i)?;
                Ok(s)
            },
        )
        .unwrap();
    let web = v.hosts().next().unwrap().1.id;
    // A provisional device entry (no age key) must not drop this device from its secrets.
    let mut m = v.policy().members[0].clone();
    m.devices[0].age.clear();
    v.put_members(&m).unwrap();
    v.move_host(web, &folder(&["staging"])).unwrap();
    for who in [me.ks.device_identity(), me.rk.identity()] {
        assert_eq!(open_as(d.path(), s, who).as_deref(), Some("pw"));
    }
    // An M1 vault (no signer, no members) seals to what the caller passes, as before.
    let d1 = TempDir::new().unwrap();
    let mut m1 = Vault::create(d1.path(), "m1", None).unwrap();
    let (s1, _) = m1.put_secret(SecretString::from("x"), &to).unwrap();
    m1.put_identity(password_identity("x", s1)).unwrap();
    for who in [me.ks.device_identity(), me.rk.identity()] {
        assert_eq!(open_as(d1.path(), s1, who).as_deref(), Some("x"));
    }
}

// ---- Members & access (Task 14): admin-only in core, one signed change each ----

fn parent(v: &Vault, c: &ChangeId) -> ChangeId {
    v.store().unwrap().parents(c).unwrap().remove(0)
}

fn bundle_of(d: &Dev) -> hopkeel_core::keybundle::KeyBundle {
    hopkeel_core::keybundle::KeyBundle::from_member(&member_of(&d.ks, Role::Member)).unwrap()
}

#[test]
fn non_admin_member_changes_are_refused_in_core() {
    let t = team();
    let trusted = head(&t.v);
    drop(t.v);
    let (mut v, err) =
        Vault::open_clone(t.d.path(), Some(t.marco.ks.clone()), Some(&trusted)).unwrap();
    assert!(err.is_none(), "{err:?}");
    // Marco writes himself in as an admin locally: the trusted policy still says member.
    let mut me = member_of(&t.marco.ks, Role::Admin);
    me.slug = "marco".into();
    v.put_members(&me).unwrap();
    let before = head(&v);
    let e = v.set_role(t.ana.ks.person(), Role::Admin).unwrap_err();
    assert_eq!(e.kind(), "Forbidden", "{e}");
    let e = v
        .add_person(&bundle_of(&dev("lee")), Role::Member, &|_, _| {})
        .unwrap_err();
    assert_eq!(e.kind(), "Forbidden", "{e}");
    let e = v.remove_person(t.ana.ks.person(), &|_, _| {}).unwrap_err();
    assert_eq!(e.kind(), "Forbidden", "{e}");
    let e = v.rename_member(t.ana.ks.person(), "Ana B").unwrap_err();
    assert_eq!(e.kind(), "Forbidden", "{e}");
    assert_eq!(head(&v), before, "nothing was committed");
}

#[test]
fn add_person_from_bundle_writes_member_and_reseals_in_one_commit() {
    let mut t = team();
    let lee = dev("lee");
    let before = head(&t.v);
    let steps = std::cell::Cell::new(0);
    let paths =
        t.v.add_person(&bundle_of(&lee), Role::Member, &|_, total| steps.set(total))
            .unwrap();
    let h = head(&t.v);
    assert_eq!(parent(&t.v, &h), before, "one commit");
    let files = files_of(&t.v, &h);
    let member = format!(".hopkeel/members/{}.toml", lee.ks.person());
    assert!(files.contains(&member), "{files:?}");
    assert!(
        !files.iter().any(|x| x == ".hopkeel/access.toml"),
        "{files:?}"
    );
    assert!(files.contains(&secret_path(t.secret)), "re-sealed in it");
    assert_eq!(steps.get(), 1);
    assert!(paths.iter().any(|p| p.starts_with("secrets")));
    let p = t.v.policy();
    assert_eq!(p.member(lee.ks.person()).unwrap().role, Role::Member);
    assert_eq!(
        open_as(t.d.path(), t.secret, lee.ks.device_identity()).as_deref(),
        Some("hunter2")
    );
    assert_eq!(
        open_as(t.d.path(), t.secret, lee.rk.identity()).as_deref(),
        Some("hunter2")
    );
    assert_verifies(&t.v, &t.priya.ks);
    // The same person again, or a device another member already has, is refused.
    let again =
        t.v.add_person(&bundle_of(&lee), Role::Member, &|_, _| {})
            .unwrap_err();
    assert_eq!(again.kind(), "Conflict", "{again}");
    let mut stolen = bundle_of(&dev("eve"));
    stolen.devices[0].ssh = t.marco.ks.public_key().to_openssh().unwrap();
    let e =
        t.v.add_person(&stolen, Role::Member, &|_, _| {})
            .unwrap_err();
    assert_eq!(e.kind(), "Conflict", "{e}");
    assert_eq!(head(&t.v), h);
}

/// Make admin changes only the role (who reads what doesn't move); removing someone re-seals
/// every secret without them and lists everything they could read.
#[test]
fn set_role_and_remove_person_reseal_and_list_rotations() {
    let mut t = team();
    let before = head(&t.v);
    let paths = t.v.set_role(t.marco.ks.person(), Role::Admin).unwrap();
    let h = head(&t.v);
    assert_eq!(parent(&t.v, &h), before, "one commit");
    assert!(!paths.iter().any(|p| p.starts_with("secrets")), "{paths:?}");
    assert_eq!(
        t.v.policy().member(t.marco.ks.person()).unwrap().role,
        Role::Admin
    );
    assert!(t
        .v
        .set_role(t.marco.ks.person(), Role::Admin)
        .unwrap()
        .is_empty());
    let (n, shown) = t.v.preview_remove(t.ana.ks.person()).unwrap();
    assert_eq!(head(&t.v), h, "a preview commits nothing");
    let (paths, rotate) = t.v.remove_person(t.ana.ks.person(), &|_, _| {}).unwrap();
    assert_eq!(rotate, shown);
    assert_eq!(secrets_in(&paths), n);
    assert_eq!(
        rotate
            .iter()
            .map(|r| (r.label.as_str(), r.kind.as_str()))
            .collect::<Vec<_>>(),
        [("db-admin", "password")]
    );
    assert!(t.v.policy().member(t.ana.ks.person()).is_none());
    assert_eq!(
        open_as(t.d.path(), t.secret, t.ana.ks.device_identity()),
        None
    );
    assert_verifies(&t.v, &t.priya.ks);
}

fn secrets_in(paths: &[PathBuf]) -> u32 {
    u32::try_from(paths.iter().filter(|p| p.starts_with("secrets")).count()).unwrap()
}

#[test]
fn last_admin_cannot_be_removed_or_demoted() {
    let mut t = team();
    let before = head(&t.v);
    let me = t.priya.ks.person();
    let e = t.v.remove_person(me, &|_, _| {}).unwrap_err();
    assert_eq!(e.kind(), "Conflict", "{e}");
    let e = t.v.set_role(me, Role::Member).unwrap_err();
    assert_eq!(e.kind(), "Conflict", "{e}");
    assert_eq!(head(&t.v), before);
    // With a second admin, the first may step down.
    t.v.set_role(t.marco.ks.person(), Role::Admin).unwrap();
    t.v.set_role(me, Role::Member).unwrap();
    assert_eq!(t.v.policy().member(me).unwrap().role, Role::Member);
}

// ---- Own devices (Task 15, M3-R7 self-service exception): pair, rename, revoke ----

fn pair_dev(d: &Dev) -> hopkeel_core::pairing::PairDevice {
    hopkeel_core::pairing::PairDevice {
        id: d.ks.device(),
        name: d.ks.device_name().to_owned(),
        os: "linux".into(),
        age: d.ks.age_recipient().to_string(),
        ssh: d.ks.public_key().to_openssh().unwrap(),
    }
}

/// Priya also puts a staging host whose password is "stage-pw"; returns (that secret, the
/// trusted head).
fn with_stage_secret(t: &mut Team) -> (EntityId, ChangeId) {
    let to = [t.priya.ks.device_recipient()];
    let s =
        t.v.batch(
            |_| "add stage".into(),
            |v| {
                let (s, _) = v.put_secret(SecretString::from("stage-pw"), &to)?;
                let i = password_identity("stage-admin", s);
                let h = host("Stage", Some(i.id));
                v.put_identity(i)?;
                v.put_host(&folder(&["staging"]), h)?;
                Ok(s)
            },
        )
        .unwrap();
    (s, head(&t.v))
}

#[test]
fn a_member_pairs_a_device_under_the_self_service_rule() {
    let mut t = team();
    let (stage, trusted) = with_stage_secret(&mut t);
    drop(t.v);
    let (mut v, err) =
        Vault::open_clone(t.d.path(), Some(t.ana.ks.clone()), Some(&trusted)).unwrap();
    assert!(err.is_none(), "{err:?}");
    let phone = dev("ana-phone");
    let ch = v.add_own_device(&pair_dev(&phone), &|_, _| {}).unwrap();
    let h = head(&v);
    assert_eq!(parent(&v, &h), trusted, "one commit");
    let files = files_of(&v, &h);
    let mine = format!(".hopkeel/members/{}.toml", t.ana.ks.device_name());
    assert!(files.contains(&mine), "{files:?}");
    // Every secret is re-sealed to the phone in the same commit: a member may rewrite them all.
    assert!(files.contains(&secret_path(stage)));
    assert!(files.contains(&secret_path(t.secret)));
    assert_eq!(ch.waiting, 0);
    let root = t.d.path();
    assert_eq!(
        open_as(root, stage, phone.ks.device_identity()).as_deref(),
        Some("stage-pw")
    );
    assert_eq!(
        open_as(root, t.secret, phone.ks.device_identity()).as_deref(),
        Some("hunter2")
    );
    let m = v.policy().member(t.ana.ks.person()).unwrap();
    assert_eq!(m.devices.len(), 2);
    assert_eq!(m.devices[1].added_by, Some(t.ana.ks.device()));
    // Peers (the admin's pin) take it as verified: the members-file exception and the re-seals.
    assert_verifies(&v, &t.priya.ks);
}

#[test]
fn own_device_changes_refuse_other_people_and_this_device() {
    let mut t = team();
    let before = head(&t.v);
    // A device key another member already has.
    let mut stolen = pair_dev(&dev("eve"));
    stolen.ssh = t.marco.ks.public_key().to_openssh().unwrap();
    let e = t.v.add_own_device(&stolen, &|_, _| {}).unwrap_err();
    assert_eq!(e.kind(), "Conflict", "{e}");
    // Marco's device is not Priya's to rename or revoke.
    let e = t.v.rename_own_device(t.marco.ks.device(), "x").unwrap_err();
    assert_eq!(e.kind(), "NotFound", "{e}");
    let e =
        t.v.remove_own_device(t.marco.ks.device(), &|_, _| {})
            .unwrap_err();
    assert_eq!(e.kind(), "NotFound", "{e}");
    // This device is never removed from itself.
    let e =
        t.v.remove_own_device(t.priya.ks.device(), &|_, _| {})
            .unwrap_err();
    assert_eq!(e.kind(), "Conflict", "{e}");
    // A bad name is refused.
    let e =
        t.v.rename_own_device(t.priya.ks.device(), "\u{7}")
            .unwrap_err();
    assert_eq!(e.kind(), "InvalidKey", "{e}");
    assert_eq!(head(&t.v), before, "nothing committed");
    // Adding the same device twice is refused.
    let phone = dev("priya-phone");
    t.v.add_own_device(&pair_dev(&phone), &|_, _| {}).unwrap();
    let e =
        t.v.add_own_device(&pair_dev(&phone), &|_, _| {})
            .unwrap_err();
    assert_eq!(e.kind(), "Conflict", "{e}");
}

/// Revoke… shows what it will do before anything changes: the person's secrets and the
/// rotation list the revoke itself returns, with no commit.
#[test]
fn preview_remove_own_device_matches_the_revoke_and_changes_nothing() {
    let mut t = team();
    let phone = dev("priya-phone");
    t.v.add_own_device(&pair_dev(&phone), &|_, _| {}).unwrap();
    let before = head(&t.v);
    let (n, rotate, all) = t.v.preview_remove_own_device(phone.ks.device()).unwrap();
    assert!(all, "an admin re-encrypts everything");
    assert_eq!(head(&t.v), before, "a preview commits nothing");
    assert!(n >= 1, "{n}");
    assert!(
        t.v.preview_remove_own_device(t.priya.ks.device()).is_err(),
        "never this device"
    );
    let ch =
        t.v.remove_own_device(phone.ks.device(), &|_, _| {})
            .unwrap();
    assert_eq!(
        rotate.iter().map(|r| &r.label).collect::<Vec<_>>(),
        ch.rotate.iter().map(|r| &r.label).collect::<Vec<_>>()
    );
}

#[test]
fn rename_and_revoke_own_device_reseal_and_list_rotations() {
    let mut t = team();
    let phone = dev("priya-phone");
    t.v.add_own_device(&pair_dev(&phone), &|_, _| {}).unwrap();
    let root = t.d.path().to_owned();
    assert_eq!(
        open_as(&root, t.secret, phone.ks.device_identity()).as_deref(),
        Some("hunter2"),
        "an admin re-seals everything to the new device"
    );
    let before = head(&t.v);
    t.v.rename_own_device(phone.ks.device(), "Old phone")
        .unwrap();
    assert_eq!(parent(&t.v, &head(&t.v)), before, "one commit");
    let m = t.v.policy().member(t.priya.ks.person()).unwrap().clone();
    assert_eq!(m.devices[1].name, "Old phone");
    let ch =
        t.v.remove_own_device(phone.ks.device(), &|_, _| {})
            .unwrap();
    assert_eq!(
        ch.rotate
            .iter()
            .map(|r| (r.label.as_str(), r.kind.as_str()))
            .collect::<Vec<_>>(),
        [("db-admin", "password")]
    );
    assert_eq!(ch.waiting, 0);
    assert!(files_of(&t.v, &head(&t.v)).contains(&secret_path(t.secret)));
    assert_eq!(open_as(&root, t.secret, phone.ks.device_identity()), None);
    assert_eq!(
        t.v.policy()
            .member(t.priya.ks.person())
            .unwrap()
            .devices
            .len(),
        1
    );
    assert_verifies(&t.v, &t.priya.ks);
}

/// The new device's reverse check: the change adding it is signed by the confirmed device of the
/// same person; anything else stops.
#[test]
fn pairing_reverse_check_names_the_approving_device() {
    use hopkeel_core::pairing::approved_in;
    use ssh_key::HashAlg;
    let mut t = team();
    let phone = dev("priya-phone");
    t.v.add_own_device(&pair_dev(&phone), &|_, _| {}).unwrap();
    let h = head(&t.v);
    let fp = |d: &Dev| d.ks.public_key().fingerprint(HashAlg::Sha256).to_string();
    let vid = t.v.id();
    let store = t.v.store().unwrap();
    let pk = phone.ks.public_key();
    assert_eq!(
        approved_in(store, vid, &h, phone.ks.device(), &pk, &fp(&t.priya)).unwrap(),
        (
            t.priya.ks.person(),
            t.priya.ks.recovery_recipient().to_string()
        )
    );
    for wrong in [fp(&t.marco), fp(&phone)] {
        let e = approved_in(store, vid, &h, phone.ks.device(), &pk, &wrong).unwrap_err();
        assert_eq!(e.kind(), "Forbidden");
    }
    // Not listed at all.
    let other = dev("x");
    assert!(approved_in(
        store,
        vid,
        &h,
        other.ks.device(),
        &other.ks.public_key(),
        &fp(&t.priya)
    )
    .is_err());
    // A change by another key (Marco) writing a device into Priya's file: stopped whoever the
    // user confirmed.
    drop(t.v);
    let (mut v, _) = Vault::open_clone(t.d.path(), Some(t.marco.ks.clone()), Some(&h)).unwrap();
    let evil = dev("evil");
    let mut m = v.policy().member(t.priya.ks.person()).unwrap().clone();
    m.devices.push(Device {
        id: evil.ks.device(),
        name: "evil".into(),
        age: evil.ks.age_recipient().to_string(),
        ssh: evil.ks.public_key().to_openssh().unwrap(),
        added: 1,
        added_by: None,
    });
    v.put_members(&m).unwrap();
    let h2 = head(&v);
    let store = v.store().unwrap();
    let ek = evil.ks.public_key();
    for who in [fp(&t.marco), fp(&t.priya)] {
        let e = approved_in(store, vid, &h2, evil.ks.device(), &ek, &who).unwrap_err();
        assert_eq!(e.kind(), "Forbidden");
    }
}

/// The recipient a paired device adopts is the one the verified add-device change wrote: a later
/// change to the person's recovery (before the device confirms) stops pairing.
#[test]
fn pairing_reverse_check_stops_when_the_recovery_changed_after_the_add() {
    use hopkeel_core::pairing::approved_in;
    use ssh_key::HashAlg;
    let mut t = team();
    let phone = dev("priya-phone");
    t.v.add_own_device(&pair_dev(&phone), &|_, _| {}).unwrap();
    let mut m = t.v.policy().member(t.priya.ks.person()).unwrap().clone();
    m.recovery = dev("other").ks.recovery_recipient().to_string();
    t.v.put_members(&m).unwrap();
    let h = head(&t.v);
    let fp = t
        .priya
        .ks
        .public_key()
        .fingerprint(HashAlg::Sha256)
        .to_string();
    let e = approved_in(
        t.v.store().unwrap(),
        t.v.id(),
        &h,
        phone.ks.device(),
        &phone.ks.public_key(),
        &fp,
    )
    .unwrap_err();
    assert_eq!(e.kind(), "Forbidden");
}

// ---- Task 15r: replace devices from a key file; change one's own recovery ----

/// Marco's key file after a recovery: the same person, a new device and a new recovery key.
fn recovered_bundle(marco: &Dev) -> (Dev, hopkeel_core::keybundle::KeyBundle) {
    let fresh = dev("marco-new");
    let mut b = bundle_of(&fresh);
    b.person = marco.ks.person();
    b.name = "Marco".into();
    (fresh, b)
}

#[test]
fn replace_devices_is_admin_only_and_one_commit() {
    let mut t = team();
    let (fresh, b) = recovered_bundle(&t.marco);
    let trusted = head(&t.v);
    // A member can't (core check under the trusted policy).
    let (mut as_ana, _) =
        Vault::open_clone(t.d.path(), Some(t.ana.ks.clone()), Some(&trusted)).unwrap();
    assert_eq!(
        as_ana.replace_devices(&b, &|_, _| {}).unwrap_err().kind(),
        "Forbidden"
    );
    assert_eq!(
        as_ana.preview_replace_devices(&b).unwrap_err().kind(),
        "Forbidden"
    );
    drop(as_ana);
    // Not a member: refused; the admin's own person: refused.
    let mut stranger = b.clone();
    stranger.person = EntityId::new();
    assert_eq!(
        t.v.preview_replace_devices(&stranger).unwrap_err().kind(),
        "NotFound"
    );
    let mut mine = b.clone();
    mine.person = t.priya.ks.person();
    assert_eq!(
        t.v.preview_replace_devices(&mine).unwrap_err().kind(),
        "Conflict"
    );
    // A device key another member has: refused.
    let mut stolen = b.clone();
    stolen.devices[0].ssh = t.ana.ks.public_key().to_openssh().unwrap();
    assert_eq!(
        t.v.preview_replace_devices(&stolen).unwrap_err().kind(),
        "Conflict"
    );
    // So is another member's device age key, as a device's or as the recovery key.
    let mut age_dev = b.clone();
    age_dev.devices[0].age = t.ana.ks.age_recipient().to_string();
    let mut age_rec = b.clone();
    age_rec.recovery = t.ana.ks.age_recipient().to_string();
    let mut rec_dev = b.clone();
    rec_dev.devices[0].age = t.ana.ks.recovery_recipient().to_string();
    // Written another way (uppercase bech32 is the same key): still refused.
    let mut upper = b.clone();
    upper.recovery = t.ana.ks.recovery_recipient().to_string().to_uppercase();
    for x in [age_dev, age_rec, rec_dev, upper] {
        assert_eq!(
            t.v.preview_replace_devices(&x).unwrap_err().kind(),
            "Conflict"
        );
    }
    assert_eq!(head(&t.v), trusted, "nothing committed");
    let p = t.v.preview_replace_devices(&b).unwrap();
    assert_eq!(p.added.len(), 1);
    assert_eq!(p.removed.len(), 1);
    assert_eq!(p.removed[0].id, t.marco.ks.device());
    assert!(p.recovery_changed);
    let (paths, r) = t.v.replace_devices(&b, &|_, _| {}).unwrap();
    assert_eq!(parent(&t.v, &head(&t.v)), trusted, "one commit");
    let files = files_of(&t.v, &head(&t.v));
    assert!(files.contains(&secret_path(t.secret)), "{files:?}");
    assert!(secrets_in(&paths) >= 1);
    let m = t.v.policy().member(t.marco.ks.person()).unwrap();
    assert_eq!(m.devices.len(), 1);
    assert_eq!(m.devices[0].id, fresh.ks.device());
    assert_eq!(m.recovery, fresh.ks.recovery_recipient().to_string());
    assert_eq!((m.role, m.name.as_str()), (Role::Member, "marco"));
    let root = t.d.path();
    assert_eq!(
        open_as(root, t.secret, fresh.ks.device_identity()).as_deref(),
        Some("hunter2")
    );
    assert_eq!(
        open_as(root, t.secret, fresh.rk.identity()).as_deref(),
        Some("hunter2")
    );
    assert_eq!(open_as(root, t.secret, t.marco.ks.device_identity()), None);
    assert_eq!(open_as(root, t.secret, t.marco.rk.identity()), None);
    assert!(!r.rotate.is_empty());
    assert_verifies(&t.v, &t.priya.ks);
}

#[test]
fn replace_devices_returns_rotation_list() {
    let mut t = team();
    let (_fresh, b) = recovered_bundle(&t.marco);
    let (_, r) = t.v.replace_devices(&b, &|_, _| {}).unwrap();
    assert_eq!(
        r.rotate
            .iter()
            .map(|x| (x.label.as_str(), x.kind.as_str()))
            .collect::<Vec<_>>(),
        [("db-admin", "password")]
    );
}

#[test]
fn a_member_changes_their_own_recovery_under_the_self_service_rule() {
    let mut t = team();
    let (stage, trusted) = with_stage_secret(&mut t);
    drop(t.v);
    let (mut v, _) = Vault::open_clone(t.d.path(), Some(t.ana.ks.clone()), Some(&trusted)).unwrap();
    let new = hopkeel_core::crypto::RecoveryKey::generate();
    let ch = v
        .change_own_recovery(&new.recipient(), &|_, _| {})
        .unwrap()
        .unwrap();
    assert_eq!(parent(&v, &head(&v)), trusted, "one commit");
    // Every secret re-sealed to the new key.
    assert_eq!(ch.waiting, 0);
    assert_eq!(
        open_as(t.d.path(), t.secret, new.identity()).as_deref(),
        Some("hunter2")
    );
    let root = t.d.path();
    assert_eq!(
        open_as(root, stage, new.identity()).as_deref(),
        Some("stage-pw")
    );
    assert_eq!(open_as(root, stage, t.ana.rk.identity()), None);
    assert_eq!(
        v.policy().member(t.ana.ks.person()).unwrap().recovery,
        new.recipient().to_string()
    );
    assert_verifies(&v, &t.priya.ks);
    // Again with the same key: nothing to do.
    assert!(v
        .change_own_recovery(&new.recipient(), &|_, _| {})
        .unwrap()
        .is_none());
    // Someone else's recovery key is refused.
    let e = v
        .change_own_recovery(&t.marco.ks.recovery_recipient(), &|_, _| {})
        .unwrap_err();
    assert_eq!(e.kind(), "Conflict");
}

#[test]
fn personal_recovery_change_retires_the_old_key() {
    let me = dev("me");
    let d = TempDir::new().unwrap();
    let mut v = Vault::create(d.path(), "personal", Some(me.ks.clone())).unwrap();
    v.anchor_if_needed(&me.ks.recovery_recipient()).unwrap();
    let (s, _) = v
        .put_secret(
            SecretString::from("tok"),
            &[me.ks.device_recipient(), me.ks.recovery_recipient()],
        )
        .unwrap();
    let new = hopkeel_core::crypto::RecoveryKey::generate();
    v.change_own_recovery(&new.recipient(), &|_, _| {})
        .unwrap()
        .unwrap();
    assert_eq!(open_as(d.path(), s, new.identity()).as_deref(), Some("tok"));
    assert_eq!(
        open_as(d.path(), s, me.rk.identity()),
        None,
        "old key retired"
    );
    assert_eq!(
        open_as(d.path(), s, me.ks.device_identity()).as_deref(),
        Some("tok")
    );
    // A secret added later (the key store still names the old key) is not sealed to it either.
    let (s2, _) = v
        .put_secret(SecretString::from("later"), &[me.ks.device_recipient()])
        .unwrap();
    assert_eq!(
        open_as(d.path(), s2, new.identity()).as_deref(),
        Some("later")
    );
    assert_eq!(open_as(d.path(), s2, me.rk.identity()), None);
}

// ---- Task 15r: recovery re-genesis of a personal vault ----

#[test]
fn regenesis_lists_only_the_new_device_reseals_and_verifies_from_scratch() {
    let d0 = TempDir::new().unwrap();
    let (ks, rk) =
        KeyStore::create_with_work_factor(d0.path(), &SecretString::from("p"), "laptop", 1)
            .unwrap();
    let ks = Arc::new(ks);
    let d = TempDir::new().unwrap();
    let mut v = Vault::create(d.path(), "personal", Some(ks.clone())).unwrap();
    v.anchor_if_needed(&ks.recovery_recipient()).unwrap();
    let phone = dev("phone");
    v.add_own_device(&pair_dev(&phone), &|_, _| {}).unwrap();
    let (s, _) = v
        .put_secret(
            SecretString::from("tok"),
            &[ks.device_recipient(), ks.recovery_recipient()],
        )
        .unwrap();
    let old_head = head(&v);
    drop(v);
    // This computer recovers: a new device key, the same person and recovery key.
    let new = Arc::new(
        KeyStore::recover_with_work_factor(
            d0.path(),
            rk.display(),
            &SecretString::from("q"),
            None,
            1,
        )
        .unwrap(),
    );
    assert_eq!(new.person(), ks.person());
    let mut v = Vault::open(d.path(), Some(new.clone())).unwrap();
    let g = v.regenesis(rk.identity()).unwrap();
    let st = v.store().unwrap();
    assert!(st.parents(&g).unwrap().is_empty(), "a new history");
    assert_eq!(st.range(None, &g).unwrap(), vec![g.clone()]);
    let kept = st.refs_under(hopkeel_core::vault::PRE_RECOVERY).unwrap();
    assert_eq!(kept.len(), 1);
    assert_eq!(kept[0].1, old_head);
    let m = v.policy().member(new.person()).unwrap();
    assert_eq!(m.devices.len(), 1);
    assert_eq!(m.devices[0].id, new.device());
    assert_eq!(m.role, Role::Admin);
    assert_eq!(
        m.slug,
        ks.person().to_string(),
        "the person keeps their file"
    );
    assert_eq!(
        open_as(d.path(), s, new.device_identity()).as_deref(),
        Some("tok")
    );
    assert_eq!(open_as(d.path(), s, rk.identity()).as_deref(), Some("tok"));
    assert_eq!(open_as(d.path(), s, phone.ks.device_identity()), None);
    assert_eq!(open_as(d.path(), s, ks.device_identity()), None);
    // A fresh trust pinned on the new device takes the genesis as trusted, as a paired device will.
    let mut t = creator_trust(v.id(), &*new);
    let a = advance(st, &mut t, &g).unwrap();
    assert_eq!(a.new_head, Some(g.clone()), "{a:?}");
    // Old history: an old device's trust (pinned on the old genesis) sees a rewrite.
    let mut old_t = creator_trust(v.id(), &*ks);
    advance(st, &mut old_t, &old_head).unwrap();
    assert!(advance(st, &mut old_t, &g).unwrap().rewritten);
    // Later changes go on top of it as usual.
    v.put_host(&folder(&["x"]), host("After", None)).unwrap();
    assert_eq!(parent(&v, &head(&v)), g);
}

/// Restore (owner ruling 2, 2026-12-07): a secret the recovery key can't open is named by what
/// uses it and left exactly as it was, while every other secret is restored. Recover's own
/// `regenesis` still refuses the whole re-genesis for it.
#[test]
fn regenesis_carry_on_names_what_the_recovery_key_cannot_open_and_restores_the_rest() {
    let d0 = TempDir::new().unwrap();
    let (ks, rk) =
        KeyStore::create_with_work_factor(d0.path(), &SecretString::from("p"), "laptop", 1)
            .unwrap();
    let ks = Arc::new(ks);
    let d = TempDir::new().unwrap();
    let mut v = Vault::create(d.path(), "personal", Some(ks.clone())).unwrap();
    v.anchor_if_needed(&ks.recovery_recipient()).unwrap();
    let (ok, _) = v
        .put_secret(SecretString::from("opens"), &[ks.device_recipient()])
        .unwrap();
    let (stale, _) = v
        .put_secret(SecretString::from("stale"), &[ks.device_recipient()])
        .unwrap();
    v.put_identity(password_identity("db-backup", stale))
        .unwrap();
    // Sealed by a device that never knew this recovery key: only that device opens it.
    let only_device = hopkeel_core::crypto::secrets::seal(
        &secrecy::SecretSlice::from(b"stale".to_vec()),
        &[ks.device_recipient()],
    )
    .unwrap();
    std::fs::write(d.path().join(secret_path(stale)), &only_device).unwrap();
    drop(v);
    let new = Arc::new(
        KeyStore::recover_with_work_factor(
            d0.path(),
            rk.display(),
            &SecretString::from("q"),
            None,
            1,
        )
        .unwrap(),
    );
    let mut v = Vault::open(d.path(), Some(new.clone())).unwrap();
    let before = head(&v);
    assert_eq!(
        v.regenesis(rk.identity()).unwrap_err().kind(),
        "Conflict",
        "Recover keeps refusing"
    );
    assert_eq!(head(&v), before, "nothing was changed");
    let (g, unopened) = v.regenesis_carry_on(rk.identity()).unwrap();
    assert_eq!(
        unopened
            .iter()
            .map(|u| (u.secret, u.label.as_str(), u.kind.as_str()))
            .collect::<Vec<_>>(),
        [(stale, "db-backup", "password")]
    );
    assert!(v.store().unwrap().parents(&g).unwrap().is_empty());
    assert_eq!(
        open_as(d.path(), ok, new.device_identity()).as_deref(),
        Some("opens")
    );
    assert_eq!(
        std::fs::read(d.path().join(secret_path(stale))).unwrap(),
        only_device,
        "left exactly as it was"
    );
}

#[test]
fn team_vault_is_never_regenesised_in_core() {
    let mut t = team();
    let before = head(&t.v);
    let e = t.v.regenesis(t.priya.rk.identity()).unwrap_err();
    assert_eq!(e.kind(), "Conflict");
    assert_eq!(head(&t.v), before);
}

// ---- Copy and move between vaults (owner fix 2) ----

use hopkeel_core::vault::{copy_between, remove_moved, Held, NotCopied, Selection};

/// Every file in the working tree but the repository's own, with its bytes: "nothing written"
/// compares these.
fn tree(root: &std::path::Path) -> BTreeMap<String, Vec<u8>> {
    let mut out = BTreeMap::new();
    let mut todo = vec![root.to_path_buf()];
    while let Some(d) = todo.pop() {
        for e in std::fs::read_dir(&d).unwrap() {
            let p = e.unwrap().path();
            if p.file_name().is_some_and(|n| n == ".git") {
                continue;
            }
            if p.is_dir() {
                todo.push(p);
            } else {
                let rel = p.strip_prefix(root).unwrap().to_string_lossy().into_owned();
                out.insert(rel, std::fs::read(&p).unwrap());
            }
        }
    }
    out
}

/// `who`'s anchored personal vault.
fn personal(who: &Dev) -> (TempDir, Vault) {
    let d = TempDir::new().unwrap();
    let mut v = Vault::create(d.path(), "Personal", Some(who.ks.clone())).unwrap();
    v.anchor_if_needed(&who.ks.recovery_recipient()).unwrap();
    (d, v)
}

fn sel<'a>(hosts: &'a [EntityId], folders: &'a [FolderPath]) -> Selection<'a> {
    Selection {
        hosts,
        folders,
        also: &[],
        held: &[],
        keep_run: None,
    }
}

/// Makes the vault's next change fail to be recorded, as a full disk or a crash would.
fn block_changes(root: &std::path::Path) -> std::path::PathBuf {
    let lock = root.join(".git").join("index.lock");
    std::fs::write(&lock, b"").unwrap();
    lock
}

const DO_PUB: &str =
    "ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAIDOkeyDOkeyDOkeyDOkeyDOkeyDOkeyDOkeyDOkey";

/// The owner's shape: folder do/gpus whose settings name the `digitalocean-generic` identity (a
/// key), two hosts, one with a sealed variable and an auto-starting tunnel, and a known host for
/// gpu-1. Returns (secret id of the key, secret id of the variable, the two hosts).
fn owner_folder(v: &mut Vault, ks: &KeyStore) -> (EntityId, EntityId, Host, Host) {
    let to = [ks.device_recipient(), ks.recovery_recipient()];
    v.batch(
        |_| "owner shape".into(),
        |v| {
            let (ksec, _) = v.put_secret(SecretString::from("PRIVATE-KEY"), &to)?;
            let (tok, _) = v.put_secret(SecretString::from("tok-123"), &to)?;
            let key = SshKey {
                id: EntityId::new(),
                slug: String::new(),
                label: "digitalocean-generic".into(),
                key_type: "ssh-ed25519".into(),
                public_key: format!("{DO_PUB} me@laptop"),
                comment: "me@laptop".into(),
                created: "2026-11-21".into(),
                secret: ksec,
                passphrase: None,
                encrypted: false,
            };
            let i = Identity {
                totp: None,
                id: EntityId::new(),
                slug: String::new(),
                label: "digitalocean-generic".into(),
                username: "root".into(),
                auth: AuthMethod::Key { key: key.id },
            };
            v.put_folder_settings(
                &folder(&["do", "gpus"]),
                FolderSettings {
                    identity: Some(i.id),
                    ..Default::default()
                },
            )?;
            v.put_key(key)?;
            v.put_identity(i)?;
            let g1 = host("gpu-1", None);
            let mut g2 = host("gpu-2", None);
            g2.env
                .insert("API_TOKEN".into(), EnvValue::Sealed { sealed: tok });
            v.put_host(&folder(&["do", "gpus"]), g1.clone())?;
            v.put_host(&folder(&["do", "gpus"]), g2.clone())?;
            v.put_known_host(KnownHostEntry {
                id: EntityId::new(),
                slug: String::new(),
                host: "gpu-1.example.com".into(),
                port: 22,
                key_type: "ssh-ed25519".into(),
                public_key: "ssh-ed25519 AAAAgpu1".into(),
            })?;
            v.put_tunnel(Tunnel {
                id: EntityId::new(),
                slug: String::new(),
                label: "jupyter".into(),
                host: Some(g1.id),
                folder: None,
                kind: TunnelKind::Local,
                bind_addr: "127.0.0.1".into(),
                bind_port: 8888,
                target_host: Some("localhost".into()),
                target_port: Some(8888),
                auto_start: true,
            })?;
            Ok((ksec, tok, g1, g2))
        },
    )
    .unwrap()
}

#[test]
fn copy_personal_to_team_reseals_for_team_readers() {
    let mut t = team();
    let (dp, mut p) = personal(&t.priya);
    let (_, _, g1, _) = owner_folder(&mut p, &t.priya.ks);
    let (p_head, p_tree) = (head(&p), tree(dp.path()));
    let before = head(&t.v);

    let gpus = [folder(&["do", "gpus"])];
    let out = copy_between(
        &mut p,
        &mut t.v,
        &sel(&[], &gpus),
        &folder(&["aria"]),
        &t.priya.ks,
        false,
    )
    .unwrap();
    assert_eq!(out.summary.hosts, 2);
    assert_eq!((out.summary.identities, out.summary.keys), (1, 1));
    assert_eq!(out.summary.secrets, 2);
    assert_eq!(
        out.summary.not_copied,
        vec![NotCopied::AutoStart {
            tunnel: "jupyter".into()
        }]
    );
    assert!(out.kept.is_none());

    // One signed change in the team vault, new ids, nothing left pointing outside it.
    assert_eq!(parent(&t.v, &head(&t.v)), before);
    let msg = t.v.store().unwrap().message(&head(&t.v)).unwrap();
    assert!(
        msg.starts_with("copy: 1 item from Personal → aria"),
        "{msg}"
    );
    assert!(t.v.load_errors().is_empty(), "{:?}", t.v.load_errors());
    let copied: Vec<Host> =
        t.v.hosts()
            .map(|(_, h)| h.clone())
            .filter(|h| h.label.starts_with("gpu"))
            .collect();
    assert_eq!(copied.len(), 2);
    assert!(copied.iter().all(|h| h.id != g1.id));
    let s = t.v.folder_settings(&folder(&["aria", "gpus"])).unwrap();
    let ident = t.v.identity(s.identity.unwrap()).unwrap();
    let AuthMethod::Key { key } = ident.auth else {
        panic!("{:?}", ident.auth)
    };
    let key = t.v.key(key).unwrap().clone();
    let tok = copied
        .iter()
        .find_map(|h| h.env.get("API_TOKEN"))
        .unwrap()
        .sealed_id()
        .unwrap();
    assert_eq!(
        t.v.known_hosts()
            .filter(|k| k.host == "gpu-1.example.com")
            .count(),
        1
    );
    assert!(t.v.tunnels().all(|tn| !tn.auto_start));

    // Everyone who can read aria/ opens both values, device and recovery; others can't.
    let root = t.d.path().to_owned();
    for (s, want) in [(key.secret, "PRIVATE-KEY"), (tok, "tok-123")] {
        assert_eq!(
            open_as(&root, s, t.marco.ks.device_identity()).as_deref(),
            Some(want)
        );
        assert_eq!(
            open_as(&root, s, t.marco.rk.identity()).as_deref(),
            Some(want)
        );
        assert_eq!(
            open_as(&root, s, t.priya.ks.device_identity()).as_deref(),
            Some(want)
        );
        assert_eq!(
            open_as(&root, s, t.ana.ks.device_identity()).as_deref(),
            Some(want)
        );
    }
    assert_verifies(&t.v, &t.priya.ks);
    // A copy leaves the source as it was.
    assert_eq!(head(&p), p_head);
    assert_eq!(tree(dp.path()), p_tree);

    // Who will be able to read what lands, per folder written, once the team's head is trusted
    // (as after the vault's first sync).
    let trusted = head(&t.v);
    drop(t.v);
    let (tv, _) = Vault::open_clone(t.d.path(), Some(t.priya.ks.clone()), Some(&trusted)).unwrap();
    let plan = p
        .plan_copy(&tv, &sel(&[], &gpus), &folder(&["aria"]), &t.priya.ks)
        .unwrap();
    let (f, readers) = &plan.summary().readers[0];
    assert_eq!(f, &folder(&["aria", "gpus (copy)"]));
    assert!(readers.contains(&"marco".to_string()), "{readers:?}");
    assert!(readers.contains(&"priya".to_string()), "{readers:?}");
    assert!(
        readers.contains(&"ana".to_string()),
        "every member: {readers:?}"
    );
}

#[test]
fn copy_reuses_equivalent_identity_and_known_host() {
    let mut t = team();
    let (_dp, mut p) = personal(&t.priya);
    owner_folder(&mut p, &t.priya.ks);
    // A key-less identity on a third host.
    let agent = Identity {
        totp: None,
        id: EntityId::new(),
        slug: String::new(),
        label: "ops-agent".into(),
        username: "ops".into(),
        auth: AuthMethod::Agent,
    };
    p.put_identity(agent.clone()).unwrap();
    p.put_host(&folder(&["do", "gpus"]), host("gpu-3", Some(agent.id)))
        .unwrap();
    // The team already has: the same key under the same label (a planted public key, as far as
    // this copy can tell), an identity on it with the same label, the same agent identity, the
    // same host key for gpu-1, and a different one for gpu-2.
    let to = [t.priya.ks.device_recipient()];
    let (team_key, team_agent) =
        t.v.batch(
            |_| "team keys".into(),
            |v| {
                let (s, _) = v.put_secret(SecretString::from("TEAM-KEY"), &to)?;
                let key = SshKey {
                    id: EntityId::new(),
                    slug: String::new(),
                    label: "digitalocean-generic".into(),
                    key_type: "ssh-ed25519".into(),
                    public_key: format!("{DO_PUB} ops@team"),
                    comment: "ops@team".into(),
                    created: "2026-11-01".into(),
                    secret: s,
                    passphrase: None,
                    encrypted: false,
                };
                v.put_key(key.clone())?;
                v.put_identity(Identity {
                    totp: None,
                    id: EntityId::new(),
                    slug: String::new(),
                    label: "digitalocean-generic".into(),
                    username: "root".into(),
                    auth: AuthMethod::Key { key: key.id },
                })?;
                let a = Identity {
                    id: EntityId::new(),
                    ..agent.clone()
                };
                v.put_identity(a.clone())?;
                for (h, k) in [
                    ("gpu-1.example.com", "ssh-ed25519 AAAAgpu1"),
                    ("gpu-2.example.com", "ssh-ed25519 AAAAother"),
                ] {
                    v.put_known_host(KnownHostEntry {
                        id: EntityId::new(),
                        slug: String::new(),
                        host: h.into(),
                        port: 22,
                        key_type: "ssh-ed25519".into(),
                        public_key: k.into(),
                    })?;
                }
                Ok((key, a.id))
            },
        )
        .unwrap();
    let mut known_gpu2 = p.known_hosts().next().unwrap().clone();
    known_gpu2.id = EntityId::new();
    known_gpu2.slug = String::new();
    known_gpu2.host = "gpu-2.example.com".into();
    known_gpu2.public_key = "ssh-ed25519 AAAAgpu2".into();
    p.put_known_host(known_gpu2).unwrap();
    let (keys, known) = (t.v.keys().count(), t.v.known_hosts().count());

    let gpus = [folder(&["do", "gpus"])];
    let out = copy_between(
        &mut p,
        &mut t.v,
        &sel(&[], &gpus),
        &folder(&["aria"]),
        &t.priya.ks,
        false,
    )
    .unwrap();
    // Anything carrying a secret is copied, never reused (a reused key would widen who reads
    // the team's own value); the key-less identity and the known host are reused, and said so.
    assert_eq!((out.summary.identities, out.summary.keys), (1, 1));
    assert_eq!(out.summary.secrets, 2);
    assert_eq!(t.v.keys().count(), keys + 1);
    let s = t.v.folder_settings(&folder(&["aria", "gpus"])).unwrap();
    let ident = t.v.identity(s.identity.unwrap()).unwrap();
    assert_eq!(ident.label, "digitalocean-generic (copy)");
    let AuthMethod::Key { key } = ident.auth else {
        panic!("{:?}", ident.auth)
    };
    assert_ne!(key, team_key.id);
    assert_eq!(t.v.key(key).unwrap().label, "digitalocean-generic (copy)");
    let gpu3 =
        t.v.hosts()
            .map(|(_, h)| h)
            .find(|h| h.label == "gpu-3")
            .unwrap();
    assert_eq!(gpu3.identity, Some(team_agent));
    assert!(
        out.summary
            .reused
            .contains(&"identity ops-agent".to_string()),
        "{:?}",
        out.summary.reused
    );
    assert!(
        out.summary
            .reused
            .contains(&"known host gpu-1.example.com:22".to_string()),
        "{:?}",
        out.summary.reused
    );
    assert_eq!(
        t.v.known_hosts().count(),
        known,
        "gpu-1 reused, gpu-2 not copied"
    );
    assert!(out.summary.not_copied.contains(&NotCopied::KnownHost {
        host: "gpu-2.example.com".into(),
        port: 22,
        different_key: true
    }));
    // The team's own key value and the copy's are both sealed for every member.
    let root = t.d.path().to_owned();
    assert_eq!(
        open_as(&root, team_key.secret, t.marco.ks.device_identity()).as_deref(),
        Some("TEAM-KEY")
    );
    assert_eq!(
        open_as(
            &root,
            t.v.key(key).unwrap().secret,
            t.marco.ks.device_identity()
        )
        .as_deref(),
        Some("PRIVATE-KEY")
    );
    assert!(t.v.load_errors().is_empty(), "{:?}", t.v.load_errors());
    assert_verifies(&t.v, &t.priya.ks);
}

#[test]
fn move_deletes_source_only_after_target_commit() {
    let mut t = team();
    let (dp, mut p) = personal(&t.priya);
    let (ksec, tok, g1, _) = owner_folder(&mut p, &t.priya.ks);
    let (p_before, before) = (head(&p), head(&t.v));
    let gpus = [folder(&["do", "gpus"])];
    let out = copy_between(
        &mut p,
        &mut t.v,
        &sel(&[], &gpus),
        &folder(&["aria"]),
        &t.priya.ks,
        true,
    )
    .unwrap();
    assert!(out.kept.is_none(), "{:?}", out.kept);
    assert!(out.still_used.is_empty(), "{:?}", out.still_used);
    assert_eq!(parent(&t.v, &head(&t.v)), before);
    assert_eq!(parent(&p, &head(&p)), p_before, "one change in the source");
    assert_eq!(
        t.v.hosts()
            .filter(|(_, h)| h.label.starts_with("gpu"))
            .count(),
        2
    );
    assert_eq!(p.hosts().count(), 0);
    assert!(p.folder_settings(&folder(&["do", "gpus"])).is_none());
    assert!(!dp.path().join(secret_path(tok)).exists());
    // The originals' sealed files never moved by path: the team holds new ones.
    assert!(!t.d.path().join(secret_path(tok)).exists());
    assert!(t.v.host(g1.id).is_none());
    // Nothing else here used the identity and its key: they went with the move.
    assert_eq!(p.identities().count(), 0);
    assert_eq!(p.keys().count(), 0);
    assert!(!dp.path().join(secret_path(ksec)).exists());
    assert!(p.load_errors().is_empty(), "{:?}", p.load_errors());
    assert!(t.v.load_errors().is_empty(), "{:?}", t.v.load_errors());
    assert_verifies(&t.v, &t.priya.ks);
}

#[test]
fn a_move_copies_but_keeps_an_identity_still_used_here() {
    let mut t = team();
    let (dp, mut p) = personal(&t.priya);
    let (ksec, ..) = owner_folder(&mut p, &t.priya.ks);
    let ident = p.identities().next().unwrap().id;
    p.put_host(&folder(&["other"]), host("web", Some(ident)))
        .unwrap();
    let gpus = [folder(&["do", "gpus"])];
    let said = p.may_move_out(&sel(&[], &gpus)).unwrap();
    let out = copy_between(
        &mut p,
        &mut t.v,
        &sel(&[], &gpus),
        &folder(&["aria"]),
        &t.priya.ks,
        true,
    )
    .unwrap();
    let want = vec!["identity digitalocean-generic: copied, still used by 1 host here".to_string()];
    assert_eq!(said, want);
    assert_eq!(out.still_used, want);
    assert_eq!(p.identities().count(), 1);
    assert_eq!(p.keys().count(), 1);
    assert_eq!(
        open_as(dp.path(), ksec, t.priya.ks.device_identity()).as_deref(),
        Some("PRIVATE-KEY")
    );
    assert_eq!(out.summary.identities, 1);
    assert!(p.load_errors().is_empty(), "{:?}", p.load_errors());
}

#[cfg(unix)]
#[test]
fn move_whose_source_delete_fails_keeps_the_originals() {
    use std::os::unix::fs::PermissionsExt;
    let mut t = team();
    let (dp, mut p) = personal(&t.priya);
    let (_, tok, _, _) = owner_folder(&mut p, &t.priya.ks);
    let locked = dp.path().join("hosts/do/gpus");
    std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o555)).unwrap();
    if std::fs::write(locked.join("probe"), b"").is_ok() {
        return; // root: permissions are not enforced
    }
    let (p_head, p_tree, before) = (head(&p), tree(dp.path()), head(&t.v));
    let gpus = [folder(&["do", "gpus"])];
    let out = copy_between(
        &mut p,
        &mut t.v,
        &sel(&[], &gpus),
        &folder(&["aria"]),
        &t.priya.ks,
        true,
    );
    std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o755)).unwrap();
    let out = out.unwrap();
    // The copy landed; the originals are all still there, committed and on disk.
    let kept = out.kept.unwrap();
    assert!(
        kept.contains("the originals are still in Personal"),
        "{kept}"
    );
    assert_eq!(parent(&t.v, &head(&t.v)), before);
    assert_eq!(
        t.v.hosts()
            .filter(|(_, h)| h.label.starts_with("gpu"))
            .count(),
        2
    );
    assert_eq!(head(&p), p_head);
    assert_eq!(tree(dp.path()), p_tree);
    assert_eq!(p.hosts().count(), 2);
    assert_eq!(
        open_as(dp.path(), tok, t.priya.ks.device_identity()).as_deref(),
        Some("tok-123")
    );
}

#[test]
fn a_failed_target_change_leaves_nothing_behind() {
    let mut t = team();
    let (dp, mut p) = personal(&t.priya);
    owner_folder(&mut p, &t.priya.ks);
    let (p_head, p_tree, before, team_tree) =
        (head(&p), tree(dp.path()), head(&t.v), tree(t.d.path()));
    let lock = block_changes(t.d.path());
    let gpus = [folder(&["do", "gpus"])];
    let r = copy_between(
        &mut p,
        &mut t.v,
        &sel(&[], &gpus),
        &folder(&["aria"]),
        &t.priya.ks,
        true,
    );
    std::fs::remove_file(lock).unwrap();
    assert!(r.is_err());
    assert_eq!(head(&t.v), before);
    assert_eq!(
        tree(t.d.path()),
        team_tree,
        "no orphans in the team's files"
    );
    assert_eq!((head(&p), tree(dp.path())), (p_head, p_tree));
    // The next unrelated change commits only itself.
    t.v.put_host(&folder(&["x"]), host("later", None)).unwrap();
    let files = files_of(&t.v, &head(&t.v));
    assert_eq!(files, vec!["hosts/x/later.toml".to_string()], "{files:?}");
}

#[test]
fn a_failed_source_change_keeps_the_originals_and_says_so() {
    let mut t = team();
    let (dp, mut p) = personal(&t.priya);
    owner_folder(&mut p, &t.priya.ks);
    let (p_head, p_tree, before) = (head(&p), tree(dp.path()), head(&t.v));
    let lock = block_changes(dp.path());
    let gpus = [folder(&["do", "gpus"])];
    let out = copy_between(
        &mut p,
        &mut t.v,
        &sel(&[], &gpus),
        &folder(&["aria"]),
        &t.priya.ks,
        true,
    );
    std::fs::remove_file(lock).unwrap();
    let kept = out.unwrap().kept.unwrap();
    assert!(
        kept.starts_with("Copied to team; the originals are still in Personal"),
        "{kept}"
    );
    assert_eq!(parent(&t.v, &head(&t.v)), before);
    assert_eq!(head(&p), p_head);
    assert_eq!(tree(dp.path()), p_tree);
    assert_eq!(p.hosts().count(), 2);
}

#[test]
fn copying_a_reserved_team_name_is_refused_before_any_write() {
    let t = team();
    let trusted = head(&t.v);
    drop(t.v);
    let (mut team_v, _) =
        Vault::open_clone(t.d.path(), Some(t.ana.ks.clone()), Some(&trusted)).unwrap();
    let (dp, mut p) = personal(&t.ana);
    p.put_host(&folder(&["lab", "café"]), host("box", None))
        .unwrap();
    let (p_tree, team_tree) = (tree(dp.path()), tree(t.d.path()));
    let lab = [folder(&["lab"])];
    let e = copy_between(
        &mut p,
        &mut team_v,
        &sel(&[], &lab),
        &folder(&["staging"]),
        &t.ana.ks,
        false,
    )
    .unwrap_err();
    assert!(e.to_string().contains("ASCII"), "{e}");
    assert_eq!(head(&team_v), trusted);
    assert_eq!(tree(t.d.path()), team_tree);
    assert_eq!(tree(dp.path()), p_tree);
}

#[test]
fn jump_host_outside_selection_reported_not_copied() {
    let mut t = team();
    let (_dp, mut p) = personal(&t.priya);
    let bastion = host("bastion-eu", None);
    p.put_host(&folder(&["edge"]), bastion.clone()).unwrap();
    let mut inner = host("inner", None);
    inner.jump = Some(vec![bastion.id]);
    p.put_host(&folder(&["do"]), inner.clone()).unwrap();
    let mut gpu = host("gpu", None);
    gpu.jump = Some(vec![inner.id]);
    p.put_host(&folder(&["do"]), gpu.clone()).unwrap();

    let dof = [folder(&["do"])];
    let out = copy_between(
        &mut p,
        &mut t.v,
        &sel(&[], &dof),
        &folder(&["aria"]),
        &t.priya.ks,
        false,
    )
    .unwrap();
    assert_eq!(
        out.summary.not_copied,
        vec![NotCopied::JumpHost {
            id: bastion.id,
            label: "bastion-eu".into()
        }]
    );
    let by = |v: &Vault, l: &str| {
        v.hosts()
            .map(|(_, h)| h)
            .filter(|h| h.label == l)
            .last()
            .unwrap()
            .clone()
    };
    let (inner2, gpu2) = (by(&t.v, "inner"), by(&t.v, "gpu"));
    assert_eq!(inner2.jump, None, "the reference is left out");
    assert_eq!(
        gpu2.jump,
        Some(vec![inner2.id]),
        "a jump inside the selection follows the copy"
    );
    assert!(t.v.load_errors().is_empty(), "{:?}", t.v.load_errors());

    // "Also copy bastion-eu": it comes along and inner keeps its route; a move leaves it here.
    let also = [bastion.id];
    let out = copy_between(
        &mut p,
        &mut t.v,
        &Selection {
            hosts: &[],
            folders: &dof,
            also: &also,
            held: &[],
            keep_run: None,
        },
        &folder(&["eu"]),
        &t.priya.ks,
        true,
    )
    .unwrap();
    assert!(
        out.summary.not_copied.is_empty(),
        "{:?}",
        out.summary.not_copied
    );
    assert_eq!(out.summary.hosts, 3);
    let (b3, i3) = (by(&t.v, "bastion-eu"), by(&t.v, "inner"));
    assert_eq!(i3.jump, Some(vec![b3.id]));
    assert!(p.host(bastion.id).is_some(), "also-copied hosts stay");
    assert!(p.host(inner.id).is_none());
    assert!(t.v.load_errors().is_empty(), "{:?}", t.v.load_errors());

    // Moving `edge` would leave nothing jumping through it now, but put inner back first.
    let mut again = host("inner2", None);
    again.jump = Some(vec![bastion.id]);
    p.put_host(&folder(&["ops"]), again).unwrap();
    let before = head(&t.v);
    let edge = [folder(&["edge"])];
    let e = copy_between(
        &mut p,
        &mut t.v,
        &sel(&[], &edge),
        &folder(&["aria"]),
        &t.priya.ks,
        true,
    )
    .unwrap_err();
    assert!(e.to_string().contains("inner2"), "{e}");
    assert_eq!(head(&t.v), before);
}

#[test]
fn copy_out_of_a_team_never_plants_host_keys() {
    let mut t = team();
    t.v.put_known_host(KnownHostEntry {
        id: EntityId::new(),
        slug: String::new(),
        host: "web.example.com".into(),
        port: 22,
        key_type: "ssh-ed25519".into(),
        public_key: "ssh-ed25519 AAAAweb".into(),
    })
    .unwrap();
    let (dp, mut p) = personal(&t.priya);
    let web = [t.web.id];
    let out = copy_between(
        &mut t.v,
        &mut p,
        &sel(&web, &[]),
        &FolderPath::root(),
        &t.priya.ks,
        false,
    )
    .unwrap();
    assert_eq!(
        p.known_hosts().count(),
        0,
        "pins come only from this device"
    );
    assert_eq!(
        out.summary.not_copied,
        vec![NotCopied::KnownHost {
            host: "web.example.com".into(),
            port: 22,
            different_key: false
        }]
    );
    // The identity and its password came along, sealed for this person.
    let web = p
        .hosts()
        .map(|(_, h)| h)
        .find(|h| h.label == "Web")
        .unwrap();
    let i = p.identity(web.identity.unwrap()).unwrap();
    let AuthMethod::Password { secret } = i.auth else {
        panic!("{:?}", i.auth)
    };
    assert_eq!(
        open_as(dp.path(), secret, t.priya.rk.identity()).as_deref(),
        Some("hunter2")
    );
    assert!(p.load_errors().is_empty(), "{:?}", p.load_errors());
}

#[test]
fn copy_notes_settings_inherited_from_outside_the_selection() {
    let mut t = team();
    let (_dp, mut p) = personal(&t.priya);
    owner_folder(&mut p, &t.priya.ks);
    p.put_folder_settings(
        &folder(&["do"]),
        FolderSettings {
            agent_forward: Some(true),
            ..Default::default()
        },
    )
    .unwrap();
    let gpu1 = p.hosts().map(|(_, h)| h.id).next().unwrap();
    let note = NotCopied::InheritedSettings {
        folder: folder(&["do"]),
    };
    let gpus = [folder(&["do", "gpus"])];
    let one = [gpu1];
    for s in [sel(&[], &gpus), sel(&one, &[])] {
        let out =
            copy_between(&mut p, &mut t.v, &s, &folder(&["aria"]), &t.priya.ks, false).unwrap();
        assert!(
            out.summary.not_copied.contains(&note),
            "{:?}",
            out.summary.not_copied
        );
    }
    // Copying `do` itself takes its settings along: nothing to say about it.
    let dof = [folder(&["do"])];
    let out = copy_between(
        &mut p,
        &mut t.v,
        &sel(&[], &dof),
        &folder(&["aria"]),
        &t.priya.ks,
        false,
    )
    .unwrap();
    assert!(
        !out.summary.not_copied.contains(&note),
        "{:?}",
        out.summary.not_copied
    );
}

#[test]
fn a_member_copies_into_the_team_and_peers_accept_it() {
    let t = team();
    let trusted = head(&t.v);
    drop(t.v);
    let (mut team_v, err) =
        Vault::open_clone(t.d.path(), Some(t.ana.ks.clone()), Some(&trusted)).unwrap();
    assert!(err.is_none(), "{err:?}");
    let (_dp, mut p) = personal(&t.ana);
    owner_folder(&mut p, &t.ana.ks);
    let gpus = [folder(&["do", "gpus"])];
    let out = copy_between(
        &mut p,
        &mut team_v,
        &sel(&[], &gpus),
        &folder(&["staging"]),
        &t.ana.ks,
        false,
    )
    .unwrap();
    assert_eq!((out.summary.hosts, out.summary.secrets), (2, 2));
    assert_eq!(parent(&team_v, &head(&team_v)), trusted);
    assert!(
        team_v.load_errors().is_empty(),
        "{:?}",
        team_v.load_errors()
    );
    assert_verifies(&team_v, &t.priya.ks);
    let s = team_v
        .folder_settings(&folder(&["staging", "gpus"]))
        .unwrap();
    let AuthMethod::Key { key } = team_v.identity(s.identity.unwrap()).unwrap().auth else {
        panic!("not a key identity")
    };
    let ksec = team_v.key(key).unwrap().secret;
    let root = t.d.path().to_owned();
    for who in [
        t.priya.ks.device_identity(),
        t.ana.ks.device_identity(),
        t.marco.ks.device_identity(),
    ] {
        assert_eq!(open_as(&root, ksec, who).as_deref(), Some("PRIVATE-KEY"));
    }
}

#[test]
fn readers_are_unknown_until_the_team_vault_has_a_trusted_head() {
    let t = team();
    drop(t.v);
    let (team_v, err) = Vault::open_clone(t.d.path(), Some(t.priya.ks.clone()), None).unwrap();
    assert!(err.is_none(), "{err:?}");
    let (_dp, mut p) = personal(&t.priya);
    owner_folder(&mut p, &t.priya.ks);
    let gpus = [folder(&["do", "gpus"])];
    let plan = p
        .plan_copy(&team_v, &sel(&[], &gpus), &folder(&["aria"]), &t.priya.ks)
        .unwrap();
    // Names come only from what the team verifier accepted: nothing yet.
    assert_eq!(
        plan.summary().readers,
        vec![(folder(&["aria", "gpus"]), vec![])]
    );
}

#[test]
fn a_move_keeps_an_identity_used_from_outside_the_vault() {
    let gpus = [folder(&["do", "gpus"])];
    // A running session on gpu-1, which signs in with the folder's identity.
    let mut t = team();
    let (_dp, mut p) = personal(&t.priya);
    let (_, _, g1, _) = owner_folder(&mut p, &t.priya.ks);
    let held = [Held::Session { host: g1.id }];
    let s = Selection {
        hosts: &[],
        folders: &gpus,
        also: &[],
        held: &held,
        keep_run: None,
    };
    let want = vec![
        "identity digitalocean-generic: copied, kept here (a running session on gpu-1 uses it)"
            .to_string(),
    ];
    assert_eq!(p.may_move_out(&s).unwrap(), want);
    let out = copy_between(&mut p, &mut t.v, &s, &folder(&["aria"]), &t.priya.ks, true).unwrap();
    assert_eq!(out.still_used, want);
    assert_eq!((p.identities().count(), p.keys().count()), (1, 1));
    assert_eq!(p.hosts().count(), 0);
    assert!(p.load_errors().is_empty(), "{:?}", p.load_errors());

    // A device-local setting naming the identity (a team vault's sync sign-in).
    let mut t = team();
    let (_dp, mut p) = personal(&t.priya);
    owner_folder(&mut p, &t.priya.ks);
    let ident = p.identities().next().unwrap().id;
    let held = [Held::Identity {
        id: ident,
        why: "it signs in to ARIA's sync".into(),
    }];
    let s = Selection { held: &held, ..s };
    let out = copy_between(&mut p, &mut t.v, &s, &folder(&["aria"]), &t.priya.ks, true).unwrap();
    assert_eq!(
        out.still_used,
        vec![
            "identity digitalocean-generic: copied, kept here (it signs in to ARIA's sync)"
                .to_string()
        ]
    );
    assert!(p.identity(ident).is_some());
}

// Owner redesign R3: copy and move between vaults go through R2's rules.

#[test]
fn moved_secret_waits_in_ready_to_send() {
    let mut t = team();
    let trusted = head(&t.v);
    // As after a first sync: the remote's main is the trusted head.
    hopkeel_core::store::GitStore::open(t.d.path())
        .unwrap()
        .set_ref(hopkeel_core::sync::INCOMING, Some(&trusted))
        .unwrap();
    let (_dp, mut p) = personal(&t.priya);
    owner_folder(&mut p, &t.priya.ks);
    let gpus = [folder(&["do", "gpus"])];
    copy_between(
        &mut p,
        &mut t.v,
        &sel(&[], &gpus),
        &folder(&["aria"]),
        &t.priya.ks,
        true,
    )
    .unwrap();
    // The move's change in the team vault adds secrets: it waits, as any new secret does.
    let rows = hopkeel_core::sync::outbox::waiting(&t.v, &*t.priya.ks, Some(&trusted)).unwrap();
    assert_eq!(rows, vec![head(&t.v)]);
    // The personal side never waits.
    let personal_rows = hopkeel_core::sync::outbox::waiting(&p, &*t.priya.ks, None).unwrap();
    assert!(personal_rows.is_empty());
}

/// M4 in core: a member's own new device may not reuse another person's age key (device or
/// recovery) or one removed from the vault earlier.
#[test]
fn own_device_age_key_must_be_unique_in_core() {
    let mut t = team();
    // An earlier device of Ana's, later revoked by an admin.
    let old = dev("ana-old");
    let mut ana = member_of(&t.ana.ks, Role::Member);
    ana.devices
        .push(member_of(&old.ks, Role::Member).devices.remove(0));
    t.v.put_members(&ana).unwrap();
    ana.devices.pop();
    t.v.put_members(&ana).unwrap();
    let trusted = head(&t.v);
    drop(t.v);
    let (mut v, _) =
        Vault::open_clone(t.d.path(), Some(t.marco.ks.clone()), Some(&trusted)).unwrap();
    for age in [
        t.ana.ks.age_recipient().to_string(),
        t.priya.ks.recovery_recipient().to_string(),
        old.ks.age_recipient().to_string(),
    ] {
        let phone = dev("marco-phone");
        let mut pd = pair_dev(&phone);
        pd.age = age;
        let e = v.add_own_device(&pd, &|_, _| {}).unwrap_err();
        assert!(matches!(e, hopkeel_core::CoreError::Conflict(_)), "{e:?}");
    }
    assert_eq!(head(&v), trusted);
}

#[test]
fn move_into_team_never_skips_reseal_for_folder_readers() {
    let mut t = team();
    let (dp, mut p) = personal(&t.priya);
    let (ksec, tok, _, _) = owner_folder(&mut p, &t.priya.ks);
    let gpus = [folder(&["do", "gpus"])];
    let out = copy_between(
        &mut p,
        &mut t.v,
        &sel(&[], &gpus),
        &folder(&["aria"]),
        &t.priya.ks,
        true,
    )
    .unwrap();
    assert!(out.kept.is_none(), "{:?}", out.kept);
    assert_eq!(p.hosts().count(), 0);
    // The originals' sealed files are gone with the move; the team holds new ones.
    for s in [ksec, tok] {
        assert!(!dp.path().join(secret_path(s)).exists());
        assert!(!t.d.path().join(secret_path(s)).exists());
    }
    let s = t.v.folder_settings(&folder(&["aria", "gpus"])).unwrap();
    let AuthMethod::Key { key } = t.v.identity(s.identity.unwrap()).unwrap().auth else {
        panic!("not a key identity")
    };
    let key = t.v.key(key).unwrap().secret;
    let tok =
        t.v.hosts()
            .find_map(|(_, h)| h.env.get("API_TOKEN").and_then(EnvValue::sealed_id))
            .unwrap();
    let root = t.d.path().to_owned();
    for (s, want) in [(key, "PRIVATE-KEY"), (tok, "tok-123")] {
        for who in [
            t.marco.ks.device_identity(),
            t.marco.rk.identity(),
            t.priya.ks.device_identity(),
            t.ana.ks.device_identity(),
        ] {
            assert_eq!(open_as(&root, s, who).as_deref(), Some(want));
        }
    }
    assert_verifies(&t.v, &t.priya.ks);
}

/// Owner R3 review R1-1: a move into a team vault removes its originals only once the copy is
/// sent, which can be hours later. Whatever changed or was added in the moved items meanwhile was
/// never copied: settling leaves everything and names it; Finish removes only what is unchanged.
#[test]
fn a_settled_move_leaves_what_changed_since_the_move() {
    let gpus = [folder(&["do", "gpus"])];
    // Copied now; the originals wait.
    let setup = || {
        let mut t = team();
        let (dp, mut p) = personal(&t.priya);
        let shape = owner_folder(&mut p, &t.priya.ks);
        copy_between(
            &mut p,
            &mut t.v,
            &sel(&[], &gpus),
            &folder(&["aria"]),
            &t.priya.ks,
            false,
        )
        .unwrap();
        let at = head(&p);
        (t, dp, p, shape, at)
    };

    // Nothing changed: everything goes.
    let (_t, _dp, mut p, _, at) = setup();
    let out = remove_moved(&mut p, &sel(&[], &gpus), "team", Some(&at), false, &[]).unwrap();
    assert!(out.changed.is_empty() && out.kept.is_none(), "{out:?}");
    assert_eq!(p.hosts().count(), 0);

    // 1. A host added to the moved folder.
    let (_t, _dp, mut p, _, at) = setup();
    p.put_host(&folder(&["do", "gpus"]), host("gpu-3", None))
        .unwrap();
    let out = remove_moved(&mut p, &sel(&[], &gpus), "team", Some(&at), false, &[]).unwrap();
    assert_eq!(out.changed, ["host gpu-3"]);
    assert_eq!(p.hosts().count(), 3, "nothing removed");
    // Finish removes the unchanged ones; what changed stays, with what it needs.
    let out = remove_moved(&mut p, &sel(&[], &gpus), "team", Some(&at), true, &[]).unwrap();
    assert_eq!(out.changed, ["host gpu-3"]);
    assert!(out.kept.is_none(), "{out:?}");
    let left: Vec<String> = p.hosts().map(|(_, h)| h.label.clone()).collect();
    assert_eq!(left, ["gpu-3"]);
    assert!(p.folder_settings(&folder(&["do", "gpus"])).is_some());
    assert_eq!(p.identities().count(), 1);
    assert!(p.load_errors().is_empty(), "{:?}", p.load_errors());

    // 2. A moved host's sealed value changed.
    let (t, _dp, mut p, (_, _, _, g2), at) = setup();
    let to = [
        t.priya.ks.device_recipient(),
        t.priya.ks.recovery_recipient(),
    ];
    let (s, _) = p.put_secret(SecretString::from("tok-NEW"), &to).unwrap();
    let mut g2 = p.host(g2.id).unwrap().clone();
    g2.env
        .insert("API_TOKEN".into(), EnvValue::Sealed { sealed: s });
    p.put_host(&folder(&["do", "gpus"]), g2).unwrap();
    let out = remove_moved(&mut p, &sel(&[], &gpus), "team", Some(&at), false, &[]).unwrap();
    assert!(
        out.changed.contains(&"host gpu-2".to_string()),
        "{:?}",
        out.changed
    );
    assert_eq!(p.hosts().count(), 2, "nothing removed");
    let out = remove_moved(&mut p, &sel(&[], &gpus), "team", Some(&at), true, &[]).unwrap();
    let left: Vec<String> = p.hosts().map(|(_, h)| h.label.clone()).collect();
    assert_eq!(left, ["gpu-2"], "{out:?}");
    assert_eq!(
        p.get_secret(s, &t.priya.ks).unwrap().expose_secret(),
        "tok-NEW"
    );
    assert!(p.load_errors().is_empty(), "{:?}", p.load_errors());

    // 3. The moved identity's key was replaced.
    let (t, _dp, mut p, _, at) = setup();
    let to = [
        t.priya.ks.device_recipient(),
        t.priya.ks.recovery_recipient(),
    ];
    let (ksec, _) = p.put_secret(SecretString::from("NEW-KEY"), &to).unwrap();
    let old = p.keys().next().unwrap().clone();
    let key = SshKey {
        id: EntityId::new(),
        slug: String::new(),
        label: "rotated".into(),
        secret: ksec,
        ..old
    };
    p.put_key(key.clone()).unwrap();
    let mut i = p.identities().next().unwrap().clone();
    i.auth = AuthMethod::Key { key: key.id };
    p.put_identity(i).unwrap();
    let out = remove_moved(&mut p, &sel(&[], &gpus), "team", Some(&at), false, &[]).unwrap();
    assert!(!out.changed.is_empty());
    assert_eq!(
        (p.hosts().count(), p.keys().count()),
        (2, 2),
        "nothing removed"
    );
    let out = remove_moved(&mut p, &sel(&[], &gpus), "team", Some(&at), true, &[]).unwrap();
    assert!(
        out.changed
            .contains(&"identity digitalocean-generic".to_string()),
        "{out:?}"
    );
    // The changed identity and its new key stay; the hosts went.
    assert_eq!(p.hosts().count(), 0);
    assert!(p.key(key.id).is_some());
    assert_eq!(
        p.get_secret(ksec, &t.priya.ks).unwrap().expose_secret(),
        "NEW-KEY"
    );
    assert!(p.load_errors().is_empty(), "{:?}", p.load_errors());
}

// ---- Making a folder-access vault standard (owner, 2026-12-05) ----

const RULES: &str = ".hopkeel/rules.toml";
const ACCESS: &str = ".hopkeel/access.toml";

/// `t` as a test build with folder access left it, committed outside the app (an old build): the
/// admin-only rule on, a grants file, and the db-admin value plus an unused one sealed to `to`
/// alone. Returns that commit and the unused value's id.
fn make_old_rule(t: &Team, to: &[age::x25519::Recipient]) -> (ChangeId, EntityId) {
    let extra = EntityId::new();
    let mut paths = vec![];
    for (id, plain) in [(t.secret, "hunter2"), (extra, "spare")] {
        let rel = secret_path(id);
        let blob = hopkeel_core::crypto::secrets::seal(
            &secrecy::SecretSlice::from(plain.as_bytes().to_vec()),
            to,
        )
        .unwrap();
        std::fs::write(t.d.path().join(&rel), blob).unwrap();
        paths.push(PathBuf::from(rel));
    }
    std::fs::write(t.d.path().join(RULES), "admin_only_secrets = true\n").unwrap();
    let grant = format!(
        "[[grant]]\nperson = \"{}\"\narea = \"prod/\"\nlevel = \"viewer\"\n",
        t.marco.ks.person()
    );
    std::fs::write(t.d.path().join(ACCESS), grant).unwrap();
    paths.extend([PathBuf::from(RULES), PathBuf::from(ACCESS)]);
    let mut st = hopkeel_core::store::GitStore::open(t.d.path()).unwrap();
    (st.commit(&paths, "old build", None).unwrap(), extra)
}

/// Only Priya's devices and recovery key: what the old admin-only rule sealed to.
fn only_priya(t: &Team) -> [age::x25519::Recipient; 2] {
    [
        t.priya.ks.device_recipient(),
        t.priya.ks.recovery_recipient(),
    ]
}

fn reopen_as(t: &Team, who: &Dev, trusted: &ChangeId) -> Vault {
    Vault::open_clone(t.d.path(), Some(who.ks.clone()), Some(trusted))
        .unwrap()
        .0
}

fn format_at(v: &Vault, c: &ChangeId) -> String {
    let b = v
        .store()
        .unwrap()
        .read_at(c, ".hopkeel/vault.toml")
        .unwrap()
        .unwrap();
    let t: toml::Table = String::from_utf8(b).unwrap().parse().unwrap();
    t["format_version"].as_str().unwrap().to_owned()
}

/// HEAD is the conversion, its parent the bump alone (at 2.0, on `old`), and both verify for a
/// device that trusts `old`.
fn assert_converted(v: &Vault, t: &Team, old: &ChangeId) {
    let convert = head(v);
    let bump = parent(v, &convert);
    assert_eq!(&parent(v, &bump), old);
    assert_eq!(files_of(v, &bump), vec![".hopkeel/vault.toml".to_string()]);
    assert_eq!(format_at(v, old), "1.0");
    assert_eq!(
        format_at(v, &bump),
        "2.0",
        "the deletion's parent is at major 2"
    );
    let files = files_of(v, &convert);
    assert!(files.contains(&RULES.to_string()) && files.contains(&ACCESS.to_string()));
    assert!(!files.contains(&".hopkeel/vault.toml".to_string()));
    let mut trust = creator_trust(v.id(), &*t.priya.ks);
    trust.trusted_head = Some(old.clone());
    let a = advance(v.store().unwrap(), &mut trust, &convert).unwrap();
    assert!(a.unverified.is_empty(), "{:?}", a.unverified);
    assert_eq!(a.new_head, Some(convert));
}

/// Making a folder-access vault standard: a format bump in its own admin change (SEC-09), then
/// one change deleting both old files and re-sealing every value so every member's devices and
/// recovery keys open it. Peers verify both, and the vault is writable at once.
#[test]
fn an_admin_makes_a_folder_access_vault_standard() {
    let t = team();
    let (old, extra) = make_old_rule(&t, &only_priya(&t));
    let mut v = reopen_as(&t, &t.priya, &old);
    assert!(v.read_only() && v.folder_access());
    assert_eq!(v.format_version(), "1.0", "new vaults stay at 1.0");
    let marco = t.marco.ks.age_identity().unwrap();
    assert_eq!(open_as(t.d.path(), t.secret, marco), None);

    let seen = std::cell::Cell::new((0, 0));
    let paths = v.make_standard(&|n, of| seen.set((n, of))).unwrap();
    assert_eq!(seen.get(), (2, 2), "every value");
    assert!(
        !v.read_only() && !v.folder_access(),
        "writable without reopening"
    );
    assert_eq!(v.format_version(), "2.0");
    for p in [secret_path(t.secret), secret_path(extra)] {
        assert!(paths.contains(&PathBuf::from(p)));
    }
    assert!(!t.d.path().join(RULES).exists() && !t.d.path().join(ACCESS).exists());
    for id in [
        marco,
        t.ana.ks.age_identity().unwrap(),
        t.marco.rk.identity(),
        t.ana.rk.identity(),
        t.priya.rk.identity(),
    ] {
        assert_eq!(
            open_as(t.d.path(), t.secret, id).as_deref(),
            Some("hunter2")
        );
        assert_eq!(open_as(t.d.path(), extra, id).as_deref(), Some("spare"));
    }
    assert_converted(&v, &t, &old);

    // Nothing is left to convert, and members' ordinary changes go through.
    assert!(v.make_standard(&|_, _| {}).is_err());
    v.put_host(&folder(&["prod"]), host("After", None)).unwrap();
}

/// Review I1, a crash after the deletion but before its commit: the old files are gone from the
/// working tree only. The vault stays read-only (HEAD and the trusted head still have them), and
/// running it again finishes the job: the bump, then the deletion of files already gone.
#[test]
fn a_crash_before_the_deletion_commits_stays_read_only_and_a_rerun_finishes() {
    let t = team();
    let (old, _) = make_old_rule(&t, &only_priya(&t));
    std::fs::remove_file(t.d.path().join(RULES)).unwrap();
    std::fs::remove_file(t.d.path().join(ACCESS)).unwrap();
    let mut v = reopen_as(&t, &t.priya, &old);
    assert!(
        v.read_only() && v.folder_access(),
        "a missing file is no change"
    );
    v.make_standard(&|_, _| {}).unwrap();
    assert!(!v.read_only() && !v.folder_access());
    assert_converted(&v, &t, &old);
}

/// Review I1, a crash after the bump committed and the files were deleted, before the deletion
/// committed: HEAD is the bump, the files are gone. Still read-only; a re-run adds exactly one
/// change on the existing bump, never a second bump.
#[test]
fn a_crash_after_the_bump_reruns_onto_the_same_bump() {
    let t = team();
    let (old, _) = make_old_rule(&t, &only_priya(&t));
    let meta = t.d.path().join(".hopkeel/vault.toml");
    let text = std::fs::read_to_string(&meta).unwrap();
    std::fs::write(&meta, text.replace("\"1.0\"", "\"2.0\"")).unwrap();
    let mut st = hopkeel_core::store::GitStore::open(t.d.path()).unwrap();
    let bump = st
        .commit(&[PathBuf::from(".hopkeel/vault.toml")], "bump", None)
        .unwrap();
    drop(st);
    std::fs::remove_file(t.d.path().join(RULES)).unwrap();
    std::fs::remove_file(t.d.path().join(ACCESS)).unwrap();
    let mut v = reopen_as(&t, &t.priya, &old);
    assert!(v.read_only() && v.folder_access());
    v.make_standard(&|_, _| {}).unwrap();
    let convert = head(&v);
    assert_eq!(parent(&v, &convert), bump, "no second bump");
    let files = files_of(&v, &convert);
    assert!(files.contains(&RULES.to_string()) && files.contains(&ACCESS.to_string()));
    assert!(!files.contains(&".hopkeel/vault.toml".to_string()));
    assert!(!v.read_only() && !v.folder_access());
}

/// An older build, simulated by this one a major up (with
/// `the_old_folder_access_files_go_only_after_the_bump` in
/// verify.rs for the walk): at a trusted head that is a bump to 3.0, the vault opens read-only,
/// written by a newer format, as a 1.x build does at the 2.0 bump.
#[test]
fn a_build_one_major_behind_is_read_only_at_the_bump() {
    let t = team();
    let (_, _) = make_old_rule(&t, &only_priya(&t));
    let meta = t.d.path().join(".hopkeel/vault.toml");
    let text = std::fs::read_to_string(&meta).unwrap();
    std::fs::write(&meta, text.replace("\"1.0\"", "\"3.0\"")).unwrap();
    let mut st = hopkeel_core::store::GitStore::open(t.d.path()).unwrap();
    let bump = st
        .commit(&[PathBuf::from(".hopkeel/vault.toml")], "bump", None)
        .unwrap();
    drop(st);
    let mut v = reopen_as(&t, &t.priya, &bump);
    assert!(v.read_only() && v.newer_format());
    assert!(v.put_host(&folder(&["prod"]), host("After", None)).is_err());
}

/// Review I1 on a member's device: the old files deleted by hand change nothing.
#[test]
fn a_members_missing_old_files_keep_the_vault_read_only() {
    let t = team();
    let (old, _) = make_old_rule(&t, &only_priya(&t));
    std::fs::remove_file(t.d.path().join(RULES)).unwrap();
    std::fs::remove_file(t.d.path().join(ACCESS)).unwrap();
    let v = reopen_as(&t, &t.marco, &old);
    assert!(v.read_only() && v.folder_access());
}

/// Review I1, a bump that was written but never committed (its commit failed, or a crash): the
/// working tree says 2.0, HEAD 1.0. Running it again commits the bump first, so the deletion
/// never lands on a parent at major 1.
#[test]
fn an_uncommitted_bump_is_committed_before_the_deletion() {
    let t = team();
    let (old, _) = make_old_rule(&t, &only_priya(&t));
    let meta = t.d.path().join(".hopkeel/vault.toml");
    let text = std::fs::read_to_string(&meta).unwrap();
    std::fs::write(&meta, text.replace("\"1.0\"", "\"2.0\"")).unwrap();
    let mut v = reopen_as(&t, &t.priya, &old);
    assert_eq!(v.format_version(), "2.0", "the working tree says it");
    assert!(v.read_only() && v.folder_access());
    v.make_standard(&|_, _| {}).unwrap();
    assert_converted(&v, &t, &old);
}

/// Refused, writing nothing: a value this device can't open (named, never shown), a device that
/// isn't an admin, a change waiting to be sent, a newer format here or at the trusted head, and a
/// vault with no folder access.
#[test]
fn making_a_vault_standard_fails_closed() {
    let t = team();
    let (old, _) = make_old_rule(&t, &[t.marco.ks.device_recipient()]);
    let mut v = reopen_as(&t, &t.priya, &old);
    let msg = v.make_standard(&|_, _| {}).unwrap_err().to_string();
    assert!(msg.contains("can't open db-admin (password)"), "{msg}");
    assert!(!msg.contains("hunter2"));
    let untouched = |v: &Vault| {
        assert_eq!(head(v), old);
        assert!(v.read_only() && v.folder_access());
        assert!(t.d.path().join(RULES).exists());
        assert_eq!(format_at(v, &old), "1.0");
    };
    untouched(&v);
    assert_eq!(v.format_version(), "1.0");
    drop(v);

    let mut v = reopen_as(&t, &t.marco, &old);
    let e = v.make_standard(&|_, _| {}).unwrap_err();
    assert!(matches!(e, hopkeel_core::CoreError::Forbidden(_)), "{e:?}");
    untouched(&v);
    drop(v);

    // Written by a newer build at the trusted head only (this device's line is behind it).
    let mut st = hopkeel_core::store::GitStore::open(t.d.path()).unwrap();
    let meta = t.d.path().join(".hopkeel/vault.toml");
    let text = std::fs::read_to_string(&meta).unwrap();
    std::fs::write(&meta, text.replace("\"1.0\"", "\"9.0\"")).unwrap();
    let newer = st
        .commit(&[PathBuf::from(".hopkeel/vault.toml")], "newer build", None)
        .unwrap();
    st.reset_to(&old).unwrap();
    drop(st);
    let mut v = reopen_as(&t, &t.priya, &newer);
    assert_eq!(v.format_version(), "1.0");
    let e = v.make_standard(&|_, _| {}).unwrap_err();
    assert!(matches!(e, hopkeel_core::CoreError::ReadOnlyVault), "{e:?}");
    untouched(&v);
    drop(v);

    // Written by a newer build here.
    std::fs::write(&meta, text.replace("\"1.0\"", "\"9.0\"")).unwrap();
    let mut v = reopen_as(&t, &t.priya, &old);
    let e = v.make_standard(&|_, _| {}).unwrap_err();
    assert!(matches!(e, hopkeel_core::CoreError::ReadOnlyVault), "{e:?}");
    assert_eq!(head(&v), old);
    drop(v);
    std::fs::write(&meta, &text).unwrap();

    let mut t = team();
    let e = t.v.make_standard(&|_, _| {}).unwrap_err();
    assert!(
        matches!(e, hopkeel_core::CoreError::InvalidInput(_)),
        "{e:?}"
    );
}

/// One of this device's changes waits to be sent: a security change behind it would wait too,
/// so it is refused (owner R2), with nothing written.
#[test]
fn making_a_vault_standard_waits_for_nothing() {
    let mut t = team();
    let to = only_priya(&t);
    let (old, _) = make_old_rule(&t, &to);
    // The old build's commit is what the remote holds (a fetch saw it).
    let mut st = hopkeel_core::store::GitStore::open(t.d.path()).unwrap();
    st.set_ref(hopkeel_core::sync::INCOMING, Some(&old))
        .unwrap();
    drop(st);
    // A secret change this device made on top (the vault as opened before the old build wrote),
    // not sent yet: secret changes always wait.
    t.v.put_secret(SecretString::from("new"), &to).unwrap();
    let waiting = head(&t.v);
    assert_ne!(waiting, old);
    let mut v = reopen_as(&t, &t.priya, &old);
    assert!(v.folder_access());
    let e = v.make_standard(&|_, _| {}).unwrap_err();
    assert!(
        matches!(e, hopkeel_core::CoreError::WaitingToSend(_)),
        "{e:?}"
    );
    assert_eq!(head(&v), waiting);
    assert!(t.d.path().join(RULES).exists());
}

/// Review M1: what the re-seal would refuse is found before the bump. Here no admin's recovery
/// key parses, so no admin could open the values afterwards: refused with nothing committed.
#[test]
fn a_reseal_that_would_fail_is_refused_before_the_bump() {
    let t = team();
    let (_, _) = make_old_rule(&t, &only_priya(&t));
    let recovery = t.priya.ks.recovery_recipient().to_string();
    let file = std::fs::read_dir(t.d.path().join(".hopkeel/members"))
        .unwrap()
        .map(|e| e.unwrap().path())
        .find(|p| std::fs::read_to_string(p).unwrap().contains(&recovery))
        .unwrap();
    let text = std::fs::read_to_string(&file).unwrap();
    std::fs::write(&file, text.replace(&recovery, "not-a-key")).unwrap();
    let rel = file.strip_prefix(t.d.path()).unwrap().to_path_buf();
    let mut st = hopkeel_core::store::GitStore::open(t.d.path()).unwrap();
    let old = st.commit(&[rel], "old build", None).unwrap();
    drop(st);
    let mut v = reopen_as(&t, &t.priya, &old);
    let e = v.make_standard(&|_, _| {}).unwrap_err();
    assert!(e.to_string().contains("no admin able to open"), "{e}");
    assert_eq!(head(&v), old);
    assert_eq!(format_at(&v, &head(&v)), "1.0");
    assert_eq!(v.format_version(), "1.0");
}

/// An admin renames a member in one signed change; the name must be new to the vault and not empty.
#[test]
fn an_admin_renames_a_member_and_the_name_must_be_free() {
    let mut t = team();
    let before = head(&t.v);
    let marco = t.marco.ks.person();
    let old = t.v.policy().member(marco).unwrap().name.clone();
    let paths = t.v.rename_member(marco, "  Marco Rossi ").unwrap();
    let h = head(&t.v);
    // Activity and the review read it as a rename, from the real commit.
    let st = t.v.store().unwrap();
    let trust = creator_trust(t.v.id(), &*t.priya.ks);
    let view = hopkeel_core::verify::TeamView::new(st, &trust);
    let g = hopkeel_core::change::summary::describe(st, &h, &view)
        .unwrap()
        .expect("said");
    assert!(
        g.text.ends_with(&format!("renamed {old} to Marco Rossi")),
        "{g:?}"
    );
    assert_eq!(parent(&t.v, &h), before, "one commit");
    assert!(
        !paths.iter().any(|p| p.starts_with("secrets")),
        "nothing re-sealed"
    );
    assert_eq!(t.v.policy().member(marco).unwrap().name, "Marco Rossi");
    assert_verifies(&t.v, &t.priya.ks);
    assert!(
        t.v.rename_member(marco, "Marco Rossi").unwrap().is_empty(),
        "same name: no change"
    );
    let ana = t.v.policy().member(t.ana.ks.person()).unwrap().name.clone();
    let e = t.v.rename_member(marco, &ana.to_uppercase()).unwrap_err();
    assert_eq!(e.kind(), "NameTaken", "{e}");
    assert!(e.to_string().contains(&ana), "{e}");
    let e = t.v.rename_member(marco, " \u{202e} ").unwrap_err();
    assert_eq!(e.kind(), "InvalidInput", "{e}");
    let e = t.v.rename_member(marco, &"x".repeat(65)).unwrap_err();
    assert_eq!(e.kind(), "InvalidInput", "{e}");
    assert_eq!(head(&t.v), h);
    // Names are told apart as people see them: accents in either case, and composed or not (NFC/NFD).
    let ana_id = t.ana.ks.person();
    t.v.rename_member(ana_id, "\u{c9}mile").unwrap();
    for same in ["\u{e9}mile", "E\u{301}mile", "e\u{301}MILE"] {
        let e = t.v.rename_member(marco, same).unwrap_err();
        assert_eq!(e.kind(), "NameTaken", "{same:?}: {e}");
    }
    // A name stored as typed in NFD is compared, and kept, in NFC.
    t.v.rename_member(marco, "Zo\u{eb}").unwrap();
    assert_eq!(
        t.v.rename_member(ana_id, "zoe\u{308}").unwrap_err().kind(),
        "NameTaken"
    );
    t.v.rename_member(marco, "Jose\u{301}").unwrap();
    assert_eq!(t.v.policy().member(marco).unwrap().name, "Jos\u{e9}");
}
