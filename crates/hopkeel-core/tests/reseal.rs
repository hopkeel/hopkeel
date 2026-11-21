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
