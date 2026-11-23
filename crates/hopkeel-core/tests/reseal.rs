//! Re-encryption when who can read a secret changes (spec §6.4, §6.5).
#![cfg(test)]

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::Arc;

use hopkeel_core::change::Signer;
use hopkeel_core::crypto::KeyStore;
use hopkeel_core::model::*;
use hopkeel_core::policy::{rotation_list, Device, Grant, Level, Member, Policy, Role};
use hopkeel_core::store::{ChangeId, VaultStore};
use hopkeel_core::sync::creator_trust;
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

/// The paths the change `c` lists in its manifest.
fn files_of(v: &Vault, c: &ChangeId) -> Vec<String> {
    let msg = v.store().unwrap().message(c).unwrap();
    let s = hopkeel_core::change::extract(&msg).unwrap().unwrap();
    s.manifest.files.iter().map(|f| f.path.clone()).collect()
}

/// Every change on top of the vault's genesis verifies for a device that pinned `admin`.
fn assert_verifies(v: &Vault, admin: &KeyStore) {
    let mut t = creator_trust(v.id(), admin);
    let h = head(v);
    let a = advance(v.store().unwrap(), &mut t, &h).unwrap();
    assert!(a.unverified.is_empty(), "{:?}", a.unverified);
    assert_eq!(a.new_head, Some(h));
}

/// Priya (admin) makes a team vault with Marco (member, no grants yet) and Ana (member, editor on
/// staging/), and a prod host using identity "db-admin" whose password is `secret`.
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
    v.put_access(&[grant(&ana.ks, "staging/", Level::Editor)])
        .unwrap();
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

#[test]
fn grant_change_reseals_in_same_commit() {
    let mut t = team();
    let root = t.d.path().to_owned();
    let marco = t.marco.ks.device_identity();
    assert_eq!(open_as(&root, t.secret, marco), None, "no grant yet");
    assert_eq!(
        open_as(&root, t.secret, t.priya.ks.device_identity()).as_deref(),
        Some("hunter2")
    );

    // Marco gets viewer on prod/: the grant and the re-sealed secret are one change.
    t.v.put_access(&[
        grant(&t.ana.ks, "staging/", Level::Editor),
        grant(&t.marco.ks, "prod/", Level::Viewer),
    ])
    .unwrap();
    let h = head(&t.v);
    assert_eq!(
        files_of(&t.v, &h),
        vec![".hopkeel/access.toml".to_string(), secret_path(t.secret)]
    );
    assert_eq!(open_as(&root, t.secret, marco).as_deref(), Some("hunter2"));
    assert_eq!(
        open_as(&root, t.secret, t.marco.rk.identity()).as_deref(),
        Some("hunter2"),
        "the reader's recovery key too"
    );
    assert_eq!(open_as(&root, t.secret, t.ana.ks.device_identity()), None);

    // Moving the host into staging/ re-seals in the same change too: Ana in, Marco out.
    t.v.move_host(t.web.id, &folder(&["staging"])).unwrap();
    let h = head(&t.v);
    assert!(files_of(&t.v, &h).contains(&secret_path(t.secret)));
    assert_eq!(
        open_as(&root, t.secret, t.ana.ks.device_identity()).as_deref(),
        Some("hunter2")
    );
    assert_eq!(open_as(&root, t.secret, marco), None);
    // Admins and their recovery always stay.
    assert_eq!(
        open_as(&root, t.secret, t.priya.rk.identity()).as_deref(),
        Some("hunter2")
    );

    // Pointing Web at another identity re-seals both secrets in that change: the new one gains
    // staging's readers, the old one (now unreferenced) drops to its creator and the admins.
    let to = [t.priya.ks.device_recipient()];
    let s2 =
        t.v.batch(
            |_| "ops identity".into(),
            |v| {
                let (s, _) = v.put_secret(SecretString::from("pw2"), &to)?;
                v.put_identity(password_identity("ops", s))?;
                Ok(s)
            },
        )
        .unwrap();
    let ana = t.ana.ks.device_identity();
    assert_eq!(open_as(&root, s2, ana), None);
    let ops = t.v.identities().find(|i| i.label == "ops").unwrap().id;
    let mut web = t.v.host(t.web.id).unwrap().clone();
    web.identity = Some(ops);
    t.v.put_host(&folder(&["staging"]), web).unwrap();
    let files = files_of(&t.v, &head(&t.v));
    assert!(files.contains(&secret_path(s2)), "{files:?}");
    assert!(files.contains(&secret_path(t.secret)), "{files:?}");
    assert_eq!(open_as(&root, s2, ana).as_deref(), Some("pw2"));
    assert_eq!(open_as(&root, t.secret, ana), None);
    // Deleting the host shrinks the readers in that change too.
    t.v.delete_host(t.web.id).unwrap();
    assert!(files_of(&t.v, &head(&t.v)).contains(&secret_path(s2)));
    assert_eq!(open_as(&root, s2, ana), None);
    assert_verifies(&t.v, &t.priya.ks);

    // A change that moves nobody's access re-seals nothing.
    let before = std::fs::read(root.join(secret_path(t.secret))).unwrap();
    t.v.put_host(&folder(&["staging"]), host("Other", None))
        .unwrap();
    assert_eq!(
        std::fs::read(root.join(secret_path(t.secret))).unwrap(),
        before
    );
    assert_verifies(&t.v, &t.priya.ks);
}

#[test]
fn removed_member_cannot_open_new_versions() {
    let mut t = team();
    let root = t.d.path().to_owned();
    t.v.put_access(&[grant(&t.marco.ks, "prod/", Level::Viewer)])
        .unwrap();
    let marco = t.marco.ks.device_identity();
    assert_eq!(open_as(&root, t.secret, marco).as_deref(), Some("hunter2"));
    let old = head(&t.v);

    t.v.remove_member(t.marco.ks.person()).unwrap();
    let h = head(&t.v);
    assert!(t.v.policy().member(t.marco.ks.person()).is_none());
    assert!(t.v.policy().grants.is_empty(), "his grants go with him");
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
    // A key in prod/ (through an identity) and a staging password Marco never sees.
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
    t.v.put_access(&[
        grant(&t.marco.ks, "prod/", Level::Viewer),
        grant(&t.ana.ks, "staging/", Level::Editor),
    ])
    .unwrap();
    let before: Policy = t.v.policy().clone();
    t.v.remove_member(t.marco.ks.person()).unwrap();
    let after = t.v.policy().clone();

    let h = head(&t.v);
    let tree = (t.v.store().unwrap(), &h);
    let got = rotation_list(&before, &after, &[t.marco.ks.person()], &tree).unwrap();
    let mut names: Vec<(String, String)> = got
        .iter()
        .map(|r| (r.label.clone(), r.kind.clone()))
        .collect();
    names.sort();
    assert_eq!(
        names,
        vec![
            ("db-admin".to_string(), "password".to_string()),
            ("prod-deploy".to_string(), "SSH key".to_string()),
        ]
    );
    assert!(got.iter().any(|r| r.secret == key_secret));
    assert!(got.iter().all(|r| r.secret != stg_secret));
    // A removed device lists what its person could read.
    let by_device = rotation_list(&before, &before, &[t.marco.ks.device()], &tree).unwrap();
    assert_eq!(by_device.len(), 2);
    // Someone who could read nothing has nothing to rotate.
    assert!(rotation_list(&before, &after, &[EntityId::new()], &tree)
        .unwrap()
        .is_empty());
}

#[test]
fn reseal_targets_only_trusted_policy() {
    let mut t = team();
    t.v.put_access(&[
        grant(&t.marco.ks, "prod/", Level::Editor),
        grant(&t.marco.ks, "staging/", Level::Editor),
        grant(&t.ana.ks, "staging/", Level::Viewer),
    ])
    .unwrap();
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
    assert_eq!(
        open_as(root, s, t.priya.ks.device_identity()).as_deref(),
        Some("new")
    );
    // A host move into another area re-seals the existing secret: to Ana, never to Mallory.
    v.move_host(t.web.id, &folder(&["staging"])).unwrap();
    assert!(files_of(&v, &head(&v)).contains(&secret_path(t.secret)));
    assert_eq!(
        open_as(root, t.secret, t.ana.ks.device_identity()).as_deref(),
        Some("hunter2")
    );
    assert_eq!(open_as(root, t.secret, mallory.ks.device_identity()), None);
}

#[test]
fn change_requiring_unreadable_reseal_is_refused_up_front() {
    let t = team();
    let trusted = head(&t.v);
    drop(t.v);
    let (mut v, err) =
        Vault::open_clone(t.d.path(), Some(t.ana.ks.clone()), Some(&trusted)).unwrap();
    assert!(err.is_none(), "{err:?}");
    // Ana edits staging/ but not prod/: a staging host jumping through Web would widen who reads
    // db-admin's password, and peers would refuse her re-sealing it (checked before any opening).
    let mut h = host("Hop", None);
    h.jump = Some(vec![t.web.id]);
    let files_before = std::fs::read_dir(t.d.path().join("hosts")).unwrap().count();
    let e = v.put_host(&folder(&["staging"]), h.clone()).unwrap_err();
    assert!(
        e.to_string()
            .contains("Only an admin or an editor of every folder using db-admin"),
        "{e}"
    );
    // Nothing changed: no change, no file left behind, nothing in memory.
    assert_eq!(head(&v), trusted);
    assert!(!t.d.path().join("hosts/staging").exists());
    assert_eq!(
        std::fs::read_dir(t.d.path().join("hosts")).unwrap().count(),
        files_before
    );
    assert!(v.hosts().all(|(_, x)| x.id != h.id));
    // The same inside a batch: the whole batch is refused and undone.
    let e = v
        .batch(
            |_| "two".into(),
            |v| {
                v.put_host(&folder(&["staging"]), host("Fine", None))?;
                v.put_host(&folder(&["staging"]), h.clone())
            },
        )
        .unwrap_err();
    assert!(e.to_string().contains("db-admin"), "{e}");
    assert_eq!(head(&v), trusted);
    assert!(v.hosts().all(|(_, x)| x.label != "Fine"));
    // A change that needs no re-seal still goes through.
    v.put_host(&folder(&["staging"]), host("Fine", None))
        .unwrap();
}

#[test]
fn reseal_this_device_cannot_open_is_refused() {
    let mut t = team();
    t.v.put_access(&[
        grant(&t.marco.ks, "prod/", Level::Editor),
        grant(&t.marco.ks, "staging/", Level::Editor),
        grant(&t.ana.ks, "staging/", Level::Viewer),
    ])
    .unwrap();
    drop(t.v);
    // A stale version only Priya can open (written by hand, outside Hopkeel).
    let rel = secret_path(t.secret);
    let blob = hopkeel_core::crypto::secrets::seal(
        &secrecy::SecretSlice::from(b"hunter2".to_vec()),
        &[t.priya.ks.device_recipient()],
    )
    .unwrap();
    std::fs::write(t.d.path().join(&rel), blob).unwrap();
    let mut st = hopkeel_core::store::GitStore::open(t.d.path()).unwrap();
    let trusted = st.commit(&[PathBuf::from(&rel)], "stale", None).unwrap();
    drop(st);
    let (mut v, _) =
        Vault::open_clone(t.d.path(), Some(t.marco.ks.clone()), Some(&trusted)).unwrap();
    // Marco edits both folders, but can't open the password the move must re-seal.
    let e = v.move_host(t.web.id, &folder(&["staging"])).unwrap_err();
    assert!(
        e.to_string().contains(
            "Only an admin or someone who can read db-admin (password) can make this change"
        ),
        "{e}"
    );
    assert_eq!(head(&v), trusted);
    assert!(v
        .hosts()
        .any(|(f, h)| h.id == t.web.id && *f == folder(&["prod"])));
}

#[test]
fn move_needing_a_reseal_peers_would_refuse_is_undone() {
    let mut t = team();
    // db-admin is also used at the root (admins only): only an admin may re-seal it.
    t.v.put_host(
        &FolderPath::root(),
        host("Root", Some(t.web.identity.unwrap())),
    )
    .unwrap();
    t.v.put_access(&[
        grant(&t.marco.ks, "prod/", Level::Editor),
        grant(&t.marco.ks, "staging/", Level::Editor),
        grant(&t.ana.ks, "staging/", Level::Viewer),
    ])
    .unwrap();
    let trusted = head(&t.v);
    drop(t.v);
    let (mut v, _) =
        Vault::open_clone(t.d.path(), Some(t.marco.ks.clone()), Some(&trusted)).unwrap();
    let root = t.d.path();
    let listing = |v: &Vault| {
        let mut l: Vec<String> = hopkeel_core::policy::Tree::list(v).unwrap();
        l.sort();
        l
    };
    let files = listing(&v);
    let blob = std::fs::read(root.join(secret_path(t.secret))).unwrap();
    let e = v.move_host(t.web.id, &folder(&["staging"])).unwrap_err();
    assert!(e.to_string().contains("db-admin"), "{e}");
    let e = v
        .move_folder(&folder(&["prod"]), &folder(&["staging"]))
        .unwrap_err();
    assert!(e.to_string().contains("db-admin"), "{e}");
    // HEAD, the files and memory are as before: Web is still in prod/.
    assert_eq!(head(&v), trusted);
    assert_eq!(listing(&v), files);
    assert_eq!(
        std::fs::read(root.join(secret_path(t.secret))).unwrap(),
        blob
    );
    assert!(v
        .hosts()
        .any(|(f, h)| h.id == t.web.id && *f == folder(&["prod"])));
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

#[test]
fn non_admin_reseal_verifies() {
    let t = team();
    let mut v = t.v;
    v.put_access(&[
        grant(&t.marco.ks, "prod/", Level::Editor),
        grant(&t.marco.ks, "staging/", Level::Editor),
        grant(&t.ana.ks, "staging/", Level::Editor),
    ])
    .unwrap();
    let trusted = head(&v);
    drop(v);
    let (mut v, err) =
        Vault::open_clone(t.d.path(), Some(t.marco.ks.clone()), Some(&trusted)).unwrap();
    assert!(err.is_none(), "{err:?}");
    // Marco edits both folders: he may move Web, and re-seals db-admin for staging's readers.
    v.move_host(t.web.id, &folder(&["staging"])).unwrap();
    assert!(files_of(&v, &head(&v)).contains(&secret_path(t.secret)));
    assert_eq!(
        open_as(t.d.path(), t.secret, t.ana.ks.device_identity()).as_deref(),
        Some("hunter2")
    );
    assert_verifies(&v, &t.priya.ks);
}

#[test]
fn non_admin_without_a_trusted_head_cannot_reseal() {
    let mut t = team();
    t.v.put_access(&[
        grant(&t.marco.ks, "prod/", Level::Editor),
        grant(&t.marco.ks, "staging/", Level::Editor),
        grant(&t.ana.ks, "staging/", Level::Viewer),
    ])
    .unwrap();
    let before = head(&t.v);
    drop(t.v);
    // No trusted head known: the working tree's policy is not one to seal under for a non-admin.
    let (mut v, err) = Vault::open_clone(t.d.path(), Some(t.marco.ks.clone()), None).unwrap();
    assert!(err.is_none(), "{err:?}");
    let e = v.move_host(t.web.id, &folder(&["staging"])).unwrap_err();
    assert!(e.to_string().contains("Sync this vault first"), "{e}");
    assert_eq!(head(&v), before);
}

// ---- Members & access (Task 14): admin-only in core, one signed change each ----

fn parent(v: &Vault, c: &ChangeId) -> ChangeId {
    v.store().unwrap().parents(c).unwrap().remove(0)
}

fn bundle_of(d: &Dev) -> hopkeel_core::keybundle::KeyBundle {
    hopkeel_core::keybundle::KeyBundle::from_member(&member_of(&d.ks, Role::Member)).unwrap()
}

#[test]
fn non_admin_edit_access_is_refused_in_core() {
    let mut t = team();
    t.v.put_access(&[grant(&t.marco.ks, "prod/", Level::Editor)])
        .unwrap();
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
    let rules = [("prod/".to_string(), Level::Editor)];
    let e = v
        .edit_access(t.ana.ks.person(), Role::Member, &rules, &|_, _| {})
        .unwrap_err();
    assert_eq!(e.kind(), "Forbidden", "{e}");
    let e = v
        .add_person(&bundle_of(&dev("lee")), Role::Member, &rules, &|_, _| {})
        .unwrap_err();
    assert_eq!(e.kind(), "Forbidden", "{e}");
    let e = v.remove_person(t.ana.ks.person(), &|_, _| {}).unwrap_err();
    assert_eq!(e.kind(), "Forbidden", "{e}");
    assert_eq!(head(&v), before, "nothing was committed");
}

#[test]
fn add_person_from_bundle_writes_member_and_grants_one_commit() {
    let mut t = team();
    let lee = dev("lee");
    let before = head(&t.v);
    let steps = std::cell::Cell::new(0);
    let paths =
        t.v.add_person(
            &bundle_of(&lee),
            Role::Member,
            &[("Prod".to_string(), Level::Viewer)],
            &|_, total| steps.set(total),
        )
        .unwrap();
    let h = head(&t.v);
    assert_eq!(parent(&t.v, &h), before, "one commit");
    let files = files_of(&t.v, &h);
    let member = format!(".hopkeel/members/{}.toml", lee.ks.person());
    for f in [member.as_str(), ".hopkeel/access.toml"] {
        assert!(files.iter().any(|x| x == f), "{f} in {files:?}");
    }
    assert!(files.contains(&secret_path(t.secret)), "re-sealed in it");
    assert_eq!(steps.get(), 1);
    assert!(paths.iter().any(|p| p.starts_with("secrets")));
    let p = t.v.policy();
    assert_eq!(p.level(lee.ks.person(), "prod/"), Level::Viewer);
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
        t.v.add_person(&bundle_of(&lee), Role::Member, &[], &|_, _| {})
            .unwrap_err();
    assert_eq!(again.kind(), "Conflict", "{again}");
    let mut stolen = bundle_of(&dev("eve"));
    stolen.devices[0].ssh = t.marco.ks.public_key().to_openssh().unwrap();
    let e =
        t.v.add_person(&stolen, Role::Member, &[], &|_, _| {})
            .unwrap_err();
    assert_eq!(e.kind(), "Conflict", "{e}");
    // A bad area is refused before anything is written.
    let e =
        t.v.edit_access(
            lee.ks.person(),
            Role::Member,
            &[("../x".to_string(), Level::Editor)],
            &|_, _| {},
        )
        .unwrap_err();
    assert!(matches!(e.kind(), "Parse" | "InvalidInput"), "{e}");
    assert_eq!(head(&t.v), h);
}

#[test]
fn edit_access_and_remove_person_reseal_and_list_rotations() {
    let mut t = team();
    let before = head(&t.v);
    t.v.edit_access(
        t.ana.ks.person(),
        Role::Member,
        &[
            ("prod/".to_string(), Level::Viewer),
            ("staging/".to_string(), Level::Editor),
        ],
        &|_, _| {},
    )
    .unwrap();
    let h = head(&t.v);
    assert_eq!(parent(&t.v, &h), before, "one commit");
    assert!(files_of(&t.v, &h).contains(&secret_path(t.secret)));
    assert_eq!(
        open_as(t.d.path(), t.secret, t.ana.ks.device_identity()).as_deref(),
        Some("hunter2")
    );
    // Promoting drops the person's rules: admins are never listed in grants.
    t.v.edit_access(
        t.marco.ks.person(),
        Role::Admin,
        &[("x/".into(), Level::Viewer)],
        &|_, _| {},
    )
    .unwrap();
    assert!(t
        .v
        .policy()
        .grants
        .iter()
        .all(|g| g.person != t.marco.ks.person()));
    let (_, rotate) = t.v.remove_person(t.ana.ks.person(), &|_, _| {}).unwrap();
    assert_eq!(rotate.len(), 1, "{rotate:?}");
    assert_eq!(
        (rotate[0].label.as_str(), rotate[0].kind.as_str()),
        ("db-admin", "password")
    );
    assert!(t.v.policy().member(t.ana.ks.person()).is_none());
    assert_eq!(
        open_as(t.d.path(), t.secret, t.ana.ks.device_identity()),
        None
    );
    assert_verifies(&t.v, &t.priya.ks);
}

#[test]
fn last_admin_cannot_be_removed_or_demoted() {
    let mut t = team();
    let before = head(&t.v);
    let me = t.priya.ks.person();
    let e = t.v.remove_person(me, &|_, _| {}).unwrap_err();
    assert_eq!(e.kind(), "Conflict", "{e}");
    let e =
        t.v.edit_access(me, Role::Member, &[], &|_, _| {})
            .unwrap_err();
    assert_eq!(e.kind(), "Conflict", "{e}");
    assert_eq!(head(&t.v), before);
    // With a second admin, the first may step down.
    t.v.edit_access(t.marco.ks.person(), Role::Admin, &[], &|_, _| {})
        .unwrap();
    t.v.edit_access(
        me,
        Role::Member,
        &[("prod/".into(), Level::Editor)],
        &|_, _| {},
    )
    .unwrap();
    assert_eq!(t.v.policy().member(me).unwrap().role, Role::Member);
}

#[test]
fn previews_count_and_list_without_committing() {
    let mut t = team();
    let before = head(&t.v);
    let prod = [("prod/".to_string(), Level::Viewer)];
    let staging = [("staging/".to_string(), Level::Editor)];
    let marco = Some(t.marco.ks.person());
    // Marco gains prod/ (db-admin's host): one secret to re-encrypt; staging/ holds none.
    assert_eq!(t.v.preview_access(marco, Role::Member, &prod).unwrap(), 1);
    assert_eq!(
        t.v.preview_access(marco, Role::Member, &staging).unwrap(),
        0
    );
    // A new person (Add person, an invite): the same rules count the same.
    assert_eq!(t.v.preview_access(None, Role::Member, &prod).unwrap(), 1);
    assert_eq!(t.v.preview_access(None, Role::Admin, &[]).unwrap(), 1);
    // Bad folder names are refused as the change itself refuses them.
    let bad = [("café/".to_string(), Level::Viewer)];
    assert!(t.v.preview_access(marco, Role::Member, &bad).is_err());
    // Removing someone who reads nothing: no re-encryption, nothing to rotate.
    let (n, rotate) = t.v.preview_remove(t.ana.ks.person()).unwrap();
    assert_eq!((n, rotate.len()), (0, 0));
    assert_eq!(head(&t.v), before, "previews commit nothing");
    t.v.edit_access(t.ana.ks.person(), Role::Member, &prod, &|_, _| {})
        .unwrap();
    let (n, rotate) = t.v.preview_remove(t.ana.ks.person()).unwrap();
    assert_eq!(n, 1);
    assert_eq!(
        rotate
            .iter()
            .map(|r| (r.label.as_str(), r.kind.as_str()))
            .collect::<Vec<_>>(),
        [("db-admin", "password")]
    );
    // And it matches what the removal itself re-seals and reports.
    let (paths, done) = t.v.remove_person(t.ana.ks.person(), &|_, _| {}).unwrap();
    assert_eq!(done, rotate);
    assert_eq!(secrets_in(&paths), n);
    // The count a Save shows is what the save then re-seals.
    let shown = t.v.preview_access(marco, Role::Member, &prod).unwrap();
    let paths =
        t.v.edit_access(t.marco.ks.person(), Role::Member, &prod, &|_, _| {})
            .unwrap();
    assert_eq!(secrets_in(&paths), shown);
}

fn secrets_in(paths: &[PathBuf]) -> u32 {
    u32::try_from(paths.iter().filter(|p| p.starts_with("secrets")).count()).unwrap()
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

/// Priya also gives Ana viewer on prod/ and puts a staging host whose password is "stage-pw";
/// returns (that secret, the trusted head).
fn ana_reads_prod_edits_staging(t: &mut Team) -> (EntityId, ChangeId) {
    t.v.edit_access(
        t.ana.ks.person(),
        Role::Member,
        &[
            ("prod/".to_string(), Level::Viewer),
            ("staging/".to_string(), Level::Editor),
        ],
        &|_, _| {},
    )
    .unwrap();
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
    let (stage, trusted) = ana_reads_prod_edits_staging(&mut t);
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
    // What Ana may write (staging) is re-sealed to the phone in the same commit; prod's secret,
    // which only an admin or a prod editor may rewrite, waits for one.
    assert!(files.contains(&secret_path(stage)));
    assert!(!files.contains(&secret_path(t.secret)));
    assert_eq!(ch.waiting, 1);
    let root = t.d.path();
    assert_eq!(
        open_as(root, stage, phone.ks.device_identity()).as_deref(),
        Some("stage-pw")
    );
    assert_eq!(open_as(root, t.secret, phone.ks.device_identity()), None);
    let m = v.policy().member(t.ana.ks.person()).unwrap();
    assert_eq!(m.devices.len(), 2);
    assert_eq!(m.devices[1].added_by, Some(t.ana.ks.device()));
    // Peers (the admin's pin) take it as verified: the members-file exception and the editor's
    // own secret.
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
    t.v.edit_access(
        t.marco.ks.person(),
        Role::Member,
        &[("prod/".to_string(), Level::Viewer)],
        &|_, _| {},
    )
    .unwrap();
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
    t.v.edit_access(
        t.marco.ks.person(),
        Role::Member,
        &[("prod/".to_string(), Level::Viewer)],
        &|_, _| {},
    )
    .unwrap();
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
    let (stage, trusted) = ana_reads_prod_edits_staging(&mut t);
    drop(t.v);
    let (mut v, _) = Vault::open_clone(t.d.path(), Some(t.ana.ks.clone()), Some(&trusted)).unwrap();
    let new = hopkeel_core::crypto::RecoveryKey::generate();
    let ch = v
        .change_own_recovery(&new.recipient(), &|_, _| {})
        .unwrap()
        .unwrap();
    assert_eq!(parent(&v, &head(&v)), trusted, "one commit");
    // Staging (Ana edits) re-sealed to the new key; prod (viewer) waits for an admin.
    assert_eq!(ch.waiting, 1);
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
    t.v.put_access(&[
        grant(&t.ana.ks, "staging/", Level::Editor),
        grant(&t.marco.ks, "aria/", Level::Viewer),
    ])
    .unwrap();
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
        assert_eq!(open_as(&root, s, t.ana.ks.device_identity()), None);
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
    assert!(!readers.contains(&"ana".to_string()), "{readers:?}");
}

#[test]
fn copy_reuses_equivalent_identity_and_known_host() {
    let mut t = team();
    t.v.put_access(&[
        grant(&t.ana.ks, "staging/", Level::Editor),
        grant(&t.marco.ks, "aria/", Level::Viewer),
    ])
    .unwrap();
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
    // The team's own key value is still sealed for its old readers only; the copy's is for
    // aria/'s readers.
    let root = t.d.path().to_owned();
    assert_eq!(
        open_as(&root, team_key.secret, t.marco.ks.device_identity()),
        None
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
fn a_move_whose_reseal_peers_would_refuse_is_refused_up_front() {
    let mut t = team();
    // One password identity shared by Web (prod/) and a staging host; Ana edits staging/ only.
    let ident = t.web.identity.unwrap();
    let stg = host("stg", Some(ident));
    t.v.put_host(&folder(&["staging"]), stg.clone()).unwrap();
    t.v.put_access(&[grant(&t.ana.ks, "staging/", Level::Editor)])
        .unwrap();
    let trusted = head(&t.v);
    drop(t.v);
    let (mut team_v, err) =
        Vault::open_clone(t.d.path(), Some(t.ana.ks.clone()), Some(&trusted)).unwrap();
    assert!(err.is_none(), "{err:?}");
    let (dp, mut p) = personal(&t.ana);
    let (p_head, p_tree, team_tree) = (head(&p), tree(dp.path()), tree(t.d.path()));
    // Moving stg out narrows who reads db-admin's password, which Ana may not re-seal (Web is
    // in prod/): refused in the preview and in the move, with nothing written anywhere.
    let ids = [stg.id];
    let e = team_v.may_move_out(&sel(&ids, &[])).unwrap_err();
    assert!(e.to_string().contains("db-admin"), "{e}");
    let e = copy_between(
        &mut team_v,
        &mut p,
        &sel(&ids, &[]),
        &FolderPath::root(),
        &t.ana.ks,
        true,
    )
    .unwrap_err();
    assert!(e.to_string().contains("db-admin"), "{e}");
    assert_eq!(head(&team_v), trusted);
    assert_eq!(tree(t.d.path()), team_tree);
    assert_eq!((head(&p), tree(dp.path())), (p_head, p_tree));
}

#[test]
fn cross_vault_copy_refused_without_write_access_before_any_write() {
    let mut t = team();
    t.v.put_access(&[
        grant(&t.ana.ks, "staging/", Level::Editor),
        grant(&t.marco.ks, "aria/", Level::Viewer),
    ])
    .unwrap();
    let trusted = head(&t.v);
    drop(t.v);
    let (mut team_v, err) =
        Vault::open_clone(t.d.path(), Some(t.marco.ks.clone()), Some(&trusted)).unwrap();
    assert!(err.is_none(), "{err:?}");
    let (dp, mut p) = personal(&t.marco);
    owner_folder(&mut p, &t.marco.ks);
    let (p_head, p_tree) = (head(&p), tree(dp.path()));
    let team_tree = tree(t.d.path());

    // The picker's question, and the preview's: a viewer may not add hosts to aria/.
    let e = team_v.may_write_into(&folder(&["aria"])).unwrap_err();
    assert_eq!(e.kind(), "Forbidden", "{e}");
    assert!(e.to_string().contains("aria"), "{e}");
    let gpus = [folder(&["do", "gpus"])];
    let e = p
        .plan_copy(&team_v, &sel(&[], &gpus), &folder(&["aria"]), &t.marco.ks)
        .err()
        .unwrap();
    assert_eq!(e.kind(), "Forbidden", "{e}");

    // Copy and move alike: refused, nothing written to either side.
    for mv in [false, true] {
        let e = copy_between(
            &mut p,
            &mut team_v,
            &sel(&[], &gpus),
            &folder(&["aria"]),
            &t.marco.ks,
            mv,
        )
        .unwrap_err();
        assert_eq!(e.kind(), "Forbidden", "{e}");
        assert!(
            !e.to_string().contains(".toml"),
            "names the item, not a file: {e}"
        );
        assert_eq!(head(&team_v), trusted);
        assert_eq!(tree(t.d.path()), team_tree);
        assert_eq!(head(&p), p_head);
        assert_eq!(tree(dp.path()), p_tree);
    }

    // Out of the team: moving Web (prod/, where Marco has no grant) is refused before the
    // personal vault is touched.
    let web = [t.web.id];
    let e = copy_between(
        &mut team_v,
        &mut p,
        &sel(&web, &[]),
        &FolderPath::root(),
        &t.marco.ks,
        true,
    )
    .unwrap_err();
    assert_eq!(e.kind(), "Forbidden", "{e}");
    assert!(!e.to_string().contains(".toml"), "{e}");
    assert_eq!(head(&p), p_head);
    assert_eq!(tree(dp.path()), p_tree);
    assert_eq!(head(&team_v), trusted);
}

#[test]
fn copying_a_reserved_team_name_is_refused_before_any_write() {
    let mut t = team();
    t.v.put_access(&[grant(&t.ana.ks, "staging/", Level::Editor)])
        .unwrap();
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
fn an_editor_copies_into_their_own_folder_and_peers_accept_it() {
    let mut t = team();
    t.v.put_access(&[grant(&t.ana.ks, "staging/", Level::Editor)])
        .unwrap();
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
    for who in [t.priya.ks.device_identity(), t.ana.ks.device_identity()] {
        assert_eq!(open_as(&root, ksec, who).as_deref(), Some("PRIVATE-KEY"));
    }
    assert_eq!(open_as(&root, ksec, t.marco.ks.device_identity()), None);
}

#[test]
fn a_copy_peers_would_refuse_for_one_item_names_it_before_any_write() {
    let mut t = team();
    t.v.put_access(&[grant(&t.ana.ks, "staging/", Level::Editor)])
        .unwrap();
    let trusted = head(&t.v);
    drop(t.v);
    let (mut team_v, _) =
        Vault::open_clone(t.d.path(), Some(t.ana.ks.clone()), Some(&trusted)).unwrap();
    let (dp, mut p) = personal(&t.ana);
    // Ana may add hosts to staging/, but not snippets (admins only here): the host's startup
    // snippet would come along, so peers would refuse the change.
    let snip = Snippet {
        id: EntityId::new(),
        slug: String::new(),
        label: "warm-up".into(),
        body: "uptime".into(),
    };
    p.put_snippet(snip.clone()).unwrap();
    let mut h = host("box", None);
    h.startup_snippet = Some(snip.id);
    p.put_host(&folder(&["lab"]), h.clone()).unwrap();
    assert!(team_v.may_write_into(&folder(&["staging"])).is_ok());
    let (p_tree, team_tree) = (tree(dp.path()), tree(t.d.path()));
    let ids = [h.id];
    let e = copy_between(
        &mut p,
        &mut team_v,
        &sel(&ids, &[]),
        &folder(&["staging"]),
        &t.ana.ks,
        false,
    )
    .unwrap_err();
    assert_eq!(e.kind(), "Forbidden", "{e}");
    assert!(e.to_string().contains("snippet warm-up"), "{e}");
    assert_eq!(head(&team_v), trusted);
    assert_eq!(tree(t.d.path()), team_tree);
    assert_eq!(tree(dp.path()), p_tree);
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

#[test]
fn copy_into_admin_only_vault_refused_for_member() {
    let mut t = team();
    t.v.put_access(&[grant(&t.ana.ks, "staging/", Level::Editor)])
        .unwrap();
    t.v.put_admin_only_secrets(true).unwrap();
    let trusted = head(&t.v);
    drop(t.v);
    let (mut team_v, err) =
        Vault::open_clone(t.d.path(), Some(t.ana.ks.clone()), Some(&trusted)).unwrap();
    assert!(err.is_none(), "{err:?}");
    let (dp, mut p) = personal(&t.ana);
    owner_folder(&mut p, &t.ana.ks);
    let (p_head, p_tree, t_tree) = (head(&p), tree(dp.path()), tree(t.d.path()));
    let gpus = [folder(&["do", "gpus"])];
    let staging = folder(&["staging"]);
    let r2_words = |e: &hopkeel_core::CoreError| matches!(e, hopkeel_core::CoreError::Forbidden(m) if m == hopkeel_core::policy::ADMIN_ONLY_SECRETS);
    // The preview, the copy and the move: refused with R2's words, before anything is written.
    let e = p
        .plan_copy(&team_v, &sel(&[], &gpus), &staging, &t.ana.ks)
        .err()
        .unwrap();
    assert!(r2_words(&e), "{e:?}");
    for remove in [false, true] {
        let e = copy_between(
            &mut p,
            &mut team_v,
            &sel(&[], &gpus),
            &staging,
            &t.ana.ks,
            remove,
        )
        .unwrap_err();
        assert!(r2_words(&e), "{e:?}");
    }
    assert_eq!(head(&team_v), trusted);
    assert_eq!(tree(t.d.path()), t_tree);
    assert_eq!((head(&p), tree(dp.path())), (p_head, p_tree));

    // A host carrying no secret still goes in.
    let plain = host("plain", None);
    p.put_host(&folder(&["lab"]), plain.clone()).unwrap();
    let out = copy_between(
        &mut p,
        &mut team_v,
        &sel(&[plain.id], &[]),
        &staging,
        &t.ana.ks,
        false,
    )
    .unwrap();
    assert_eq!((out.summary.hosts, out.summary.secrets), (1, 0));
}

// ---- Admin-only rule covers every credential (owner 2026-11-22) ----

fn admin_only_words(e: &hopkeel_core::CoreError) -> bool {
    matches!(e, hopkeel_core::CoreError::Forbidden(m)
        if m == hopkeel_core::policy::ADMIN_ONLY_SECRETS
            && m == "Only admins can add, change or remove keys and passwords in this vault.")
}

/// The team with the admin-only rule on, Marco editing prod/ (and staging/ with `staging`), and
/// a prod host "Gw" whose proxy password Priya sealed. Returns Marco's open vault and Gw.
fn admin_only_team(t: &mut Team, staging: bool) -> (Vault, Host) {
    let mut grants = vec![
        grant(&t.marco.ks, "prod/", Level::Editor),
        grant(&t.ana.ks, "staging/", Level::Editor),
    ];
    if staging {
        grants.push(grant(&t.marco.ks, "staging/", Level::Editor));
    }
    t.v.put_access(&grants).unwrap();
    let to = [
        t.priya.ks.device_recipient(),
        t.priya.ks.recovery_recipient(),
    ];
    let gw =
        t.v.batch(
            |_| "add gw".into(),
            |v| {
                let (s, _) = v.put_secret(SecretString::from("proxy-pw"), &to)?;
                let mut gw = host("Gw", None);
                gw.proxy = Some(Proxy {
                    kind: ProxyKind::Socks5,
                    host: "proxy.example.com".into(),
                    port: 1080,
                    username: Some("u".into()),
                    password: Some(s),
                });
                v.put_host(&folder(&["prod"]), gw.clone())?;
                Ok(gw)
            },
        )
        .unwrap();
    t.v.put_admin_only_secrets(true).unwrap();
    let trusted = head(&t.v);
    let (v, err) = Vault::open_clone(t.d.path(), Some(t.marco.ks.clone()), Some(&trusted)).unwrap();
    assert!(err.is_none(), "{err:?}");
    (v, gw)
}

#[test]
fn member_cannot_change_existing_password() {
    let mut t = team();
    let (mut v, gw) = admin_only_team(&mut t, false);
    let (before, files) = (head(&v), tree(t.d.path()));
    let to = [
        t.marco.ks.device_recipient(),
        t.marco.ks.recovery_recipient(),
    ];
    let db = v
        .identities()
        .find(|i| i.label == "db-admin")
        .unwrap()
        .clone();
    // A new password for db-admin, as the editors save it: seal the new, point at it, drop the old.
    let e = v
        .batch(
            |_| "new password".into(),
            |v| {
                let (s, _) = v.put_secret(SecretString::from("new-pw"), &to)?;
                v.put_identity(Identity {
                    auth: AuthMethod::Password { secret: s },
                    ..db.clone()
                })?;
                v.delete_secret(t.secret)
            },
        )
        .unwrap_err();
    assert!(admin_only_words(&e), "{e:?}");
    // Taking the password away (sign in with the agent instead) removes it.
    let e = v
        .put_identity(Identity {
            auth: AuthMethod::Agent,
            ..db.clone()
        })
        .unwrap_err();
    assert!(admin_only_words(&e), "{e:?}");
    // So does clearing the proxy password on a host.
    let mut no_pw = gw.clone();
    no_pw.proxy = None;
    let e = v.put_host(&folder(&["prod"]), no_pw).unwrap_err();
    assert!(admin_only_words(&e), "{e:?}");
    assert_eq!((head(&v), tree(t.d.path())), (before, files));
    // A plain edit keeping the password is still theirs to make.
    let mut renamed = gw;
    renamed.label = "Gateway".into();
    v.put_host(&folder(&["prod"]), renamed).unwrap();
}

#[test]
fn member_cannot_remove_sealed_value_or_delete_host_holding_one() {
    let mut t = team();
    let (mut v, gw) = admin_only_team(&mut t, false);
    let (before, files) = (head(&v), tree(t.d.path()));
    let db = v.identities().find(|i| i.label == "db-admin").unwrap().id;
    let errs = [
        v.delete_secret(t.secret).unwrap_err(),
        v.delete_host(gw.id).unwrap_err(),
        v.delete_hosts(&[gw.id]).unwrap_err(),
        v.delete_identity(db).unwrap_err(),
        v.delete_folder(&folder(&["prod"])).unwrap_err(),
    ];
    for e in &errs {
        assert!(admin_only_words(e), "{e:?}");
    }
    assert_eq!((head(&v), tree(t.d.path())), (before, files));
    // A host holding nothing sealed still goes.
    let plain = host("plain", None);
    v.put_host(&folder(&["prod"]), plain.clone()).unwrap();
    v.delete_hosts(&[plain.id]).unwrap();
}

#[test]
fn member_move_out_of_admin_only_vault_refused() {
    let mut t = team();
    let (mut team_v, gw) = admin_only_team(&mut t, false);
    let (dp, mut p) = personal(&t.marco);
    let (before, files) = (head(&team_v), tree(t.d.path()));
    let (p_head, p_tree) = (head(&p), tree(dp.path()));
    let gws = [gw.id];
    let e = team_v.may_move_out(&sel(&gws, &[])).unwrap_err();
    assert!(admin_only_words(&e), "{e:?}");
    let e = copy_between(
        &mut team_v,
        &mut p,
        &sel(&gws, &[]),
        &folder(&["lab"]),
        &t.marco.ks,
        true,
    )
    .unwrap_err();
    assert!(admin_only_words(&e), "{e:?}");
    assert_eq!((head(&team_v), tree(t.d.path())), (before, files));
    assert_eq!((head(&p), tree(dp.path())), (p_head, p_tree));
    // A copy leaves the team vault as it was: still allowed.
    copy_between(
        &mut team_v,
        &mut p,
        &sel(&gws, &[]),
        &folder(&["lab"]),
        &t.marco.ks,
        false,
    )
    .unwrap();
}

/// Owner ruling (strict): under the rule a member re-seals nothing either. A move whose secret
/// would need a re-seal for its new readers is refused with the rule's words, before writing.
#[test]
fn member_move_needing_a_reseal_is_refused() {
    let mut t = team();
    let (mut v, _) = admin_only_team(&mut t, true);
    let (before, files) = (head(&v), tree(t.d.path()));
    let e = v.move_host(t.web.id, &folder(&["staging"])).unwrap_err();
    assert!(admin_only_words(&e), "{e:?}");
    assert_eq!((head(&v), tree(t.d.path())), (before, files));
}

/// Owner ruling (strict): a member's own new device is added without any re-seal (every secret
/// waits for an admin's device); the change still verifies for the team.
#[test]
fn member_pairs_a_device_without_resealing_under_the_rule() {
    let mut t = team();
    let (stage, _) = ana_reads_prod_edits_staging(&mut t);
    t.v.put_admin_only_secrets(true).unwrap();
    let trusted = head(&t.v);
    drop(t.v);
    let (mut v, err) =
        Vault::open_clone(t.d.path(), Some(t.ana.ks.clone()), Some(&trusted)).unwrap();
    assert!(err.is_none(), "{err:?}");
    let phone = dev("ana-phone");
    let ch = v.add_own_device(&pair_dev(&phone), &|_, _| {}).unwrap();
    let h = head(&v);
    assert!(!files_of(&v, &h).iter().any(|f| f.starts_with("secrets/")));
    assert_eq!(ch.waiting, 2, "stage-pw and db-admin wait for an admin");
    // Re-review N4: what the new device can't open yet is counted, never dropped silently.
    assert_eq!(v.not_yet_shared(phone.ks.device_identity()).unwrap(), 2);
    assert_eq!(v.not_yet_shared(t.ana.ks.device_identity()).unwrap(), 0);
    assert_eq!(open_as(t.d.path(), stage, phone.ks.device_identity()), None);
    assert_verifies(&v, &t.priya.ks);
}

// ---- Admin-only review round ----

/// `admin_only_team` plus, by Priya: a key "deploy" with a passphrase, used by identity "ops"
/// (on Gw), and prod/'s settings with a sealed variable. Returns Marco's vault, Gw, the key.
fn admin_only_team_more(t: &mut Team) -> (Vault, Host, SshKey) {
    let to = [
        t.priya.ks.device_recipient(),
        t.priya.ks.recovery_recipient(),
    ];
    let (mut v, gw) = admin_only_team(t, false);
    drop(v);
    let key =
        t.v.batch(
            |_| "more".into(),
            |v| {
                let (ks, _) = v.put_secret(SecretString::from("PRIVATE"), &to)?;
                let (kp, _) = v.put_secret(SecretString::from("pass"), &to)?;
                let (env, _) = v.put_secret(SecretString::from("tok"), &to)?;
                let key = SshKey {
                    id: EntityId::new(),
                    slug: String::new(),
                    label: "deploy".into(),
                    key_type: "ssh-ed25519".into(),
                    public_key: format!("{DO_PUB} me@laptop"),
                    comment: "me@laptop".into(),
                    created: "2026-11-22".into(),
                    secret: ks,
                    passphrase: Some(kp),
                    encrypted: true,
                };
                let i = Identity {
                    totp: None,
                    id: EntityId::new(),
                    slug: String::new(),
                    label: "ops".into(),
                    username: "root".into(),
                    auth: AuthMethod::Key { key: key.id },
                };
                let mut g = gw.clone();
                g.identity = Some(i.id);
                v.put_key(key.clone())?;
                v.put_identity(i)?;
                v.put_host(&folder(&["prod"]), g)?;
                v.put_folder_settings(
                    &folder(&["prod"]),
                    FolderSettings {
                        env: Some(BTreeMap::from([(
                            "TOK".to_string(),
                            EnvValue::Sealed { sealed: env },
                        )])),
                        ..Default::default()
                    },
                )?;
                Ok(key)
            },
        )
        .unwrap();
    let trusted = head(&t.v);
    v = Vault::open_clone(t.d.path(), Some(t.marco.ks.clone()), Some(&trusted))
        .unwrap()
        .0;
    let gw = v.hosts().find(|(_, h)| h.id == gw.id).unwrap().1.clone();
    (v, gw, key)
}

/// Test gaps and M1 in core: a member deletes a key, drops its passphrase, swaps its secret and
/// passphrase, drops prod/'s sealed variable, or moves Gw's proxy password into a variable.
#[test]
fn member_key_folder_settings_and_role_swaps_refused_in_core() {
    let mut t = team();
    let (mut v, gw, key) = admin_only_team_more(&mut t);
    let (before, files) = (head(&v), tree(t.d.path()));
    let mut swapped_host = gw.clone();
    let pw = swapped_host
        .proxy
        .as_mut()
        .unwrap()
        .password
        .take()
        .unwrap();
    swapped_host
        .env
        .insert("K".into(), EnvValue::Sealed { sealed: pw });
    let errs = [
        v.delete_key(key.id).unwrap_err(),
        v.put_key(SshKey {
            passphrase: None,
            encrypted: false,
            ..key.clone()
        })
        .unwrap_err(),
        v.put_key(SshKey {
            secret: key.passphrase.unwrap(),
            passphrase: Some(key.secret),
            ..key.clone()
        })
        .unwrap_err(),
        v.put_folder_settings(&folder(&["prod"]), FolderSettings::default())
            .unwrap_err(),
        v.put_host(&folder(&["prod"]), swapped_host).unwrap_err(),
    ];
    for e in &errs {
        assert!(admin_only_words(e), "{e:?}");
    }
    assert_eq!((head(&v), tree(t.d.path())), (before, files));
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

/// M6: an ssh_config import that would add a key is all or nothing under the rule: refused
/// with nothing left behind (the plain host before it isn't kept either).
#[test]
fn member_import_adding_a_key_leaves_nothing_behind() {
    let mut t = team();
    let (mut v, _) = admin_only_team(&mut t, false);
    let (before, files) = (head(&v), tree(t.d.path()));
    let d = TempDir::new().unwrap();
    let key = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../tests/fixtures/sshd/keys/id_ed25519"
    );
    let cfg = d.path().join("config");
    std::fs::write(
        &cfg,
        format!(
            "Host plain\n  HostName plain.example.com\nHost keyed\n  HostName k.example.com\n  IdentityFile {key}\n"
        ),
    )
    .unwrap();
    let e =
        hopkeel_core::import::ssh_config::import_ssh_config(&cfg, &mut v, &t.marco.ks).unwrap_err();
    assert!(admin_only_words(&e), "{e:?}");
    assert_eq!((head(&v), tree(t.d.path())), (before, files));
    assert!(!v.hosts().any(|(_, h)| h.label == "plain"));
}

/// Re-review N2/N3: the probe greys exactly what core would refuse a member under the rule.
#[test]
fn admin_only_probe_says_exactly_what_core_refuses() {
    use hopkeel_core::vault::Probe;
    let mut t = team();
    let (mut v, _gw) = admin_only_team(&mut t, true);
    let plain = host("plain", None);
    v.put_host(&folder(&["prod"]), plain.clone()).unwrap();
    let db = v.identities().find(|i| i.label == "db-admin").unwrap().id;
    let web = v.host(t.web.id).unwrap().clone();
    let words = Some(hopkeel_core::policy::ADMIN_ONLY_SECRETS.to_owned());
    let probe = |v: &Vault, p: Probe| v.admin_only_probe(&p).unwrap();
    // Web (db-admin's password) into staging: Ana would read it.
    assert_eq!(
        probe(
            &v,
            Probe::SaveHost {
                folder: folder(&["staging"]),
                host: Box::new(web.clone())
            }
        ),
        words
    );
    // A new host using db-admin in prod (its readers already read it): fine; in staging: not.
    let mut new = host("new", Some(db));
    assert_eq!(
        probe(
            &v,
            Probe::SaveHost {
                folder: folder(&["prod"]),
                host: Box::new(new.clone())
            }
        ),
        None
    );
    new.id = EntityId::new();
    assert_eq!(
        probe(
            &v,
            Probe::SaveHost {
                folder: folder(&["staging"]),
                host: Box::new(new)
            }
        ),
        words
    );
    // Web is the only host reaching db-admin: deleting it narrows who reads the password.
    assert_eq!(probe(&v, Probe::DeleteHosts(vec![web.id])), words);
    assert_eq!(probe(&v, Probe::DeleteHosts(vec![plain.id])), None);
    // Renaming prod/ takes its readers away from Gw's proxy password.
    assert_eq!(
        probe(
            &v,
            Probe::MoveFolder {
                from: folder(&["prod"]),
                to: folder(&["prod2"])
            }
        ),
        words
    );
    // What the probe refuses, core refuses.
    let e = v.move_host(t.web.id, &folder(&["staging"])).unwrap_err();
    assert!(admin_only_words(&e), "{e:?}");
    let e = v.delete_hosts(&[t.web.id]).unwrap_err();
    assert!(admin_only_words(&e), "{e:?}");
    // An admin, or a personal vault, is never held back.
    assert_eq!(
        probe(
            &t.v,
            Probe::SaveHost {
                folder: folder(&["staging"]),
                host: Box::new(web)
            }
        ),
        None
    );
}

#[test]
fn move_into_team_never_skips_reseal_for_folder_readers() {
    let mut t = team();
    t.v.put_access(&[
        grant(&t.ana.ks, "staging/", Level::Editor),
        grant(&t.marco.ks, "aria/", Level::Viewer),
    ])
    .unwrap();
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
        ] {
            assert_eq!(open_as(&root, s, who).as_deref(), Some(want));
        }
        assert_eq!(open_as(&root, s, t.ana.ks.device_identity()), None);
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
