// Marks the whole file as test code, so clippy.toml's allow-unwrap/expect-in-tests covers the helpers too.
#![cfg(test)]

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

use hopkeel_core::model::*;
use hopkeel_core::vault::Vault;
use hopkeel_core::CoreError;
use tempfile::TempDir;

fn host(label: &str) -> Host {
    Host {
        detect_os: None,
        agent_forward: None,
        totp: None,
        id: EntityId::new(),
        slug: String::new(),
        label: label.into(),
        hostname: format!("{label}.example.com"),
        port: None,
        username: None,
        identity: None,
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

fn identity(label: &str) -> Identity {
    Identity {
        totp: None,
        id: EntityId::new(),
        slug: String::new(),
        label: label.into(),
        username: "root".into(),
        auth: AuthMethod::Agent,
    }
}

fn folder(segs: &[&str]) -> FolderPath {
    FolderPath::new(segs.iter().map(|s| s.to_string()).collect()).unwrap()
}

fn new_vault() -> (TempDir, Vault) {
    let d = TempDir::new().unwrap();
    let v = Vault::create(d.path(), "test", None).unwrap();
    (d, v)
}

fn set_folder(v: &mut Vault, segs: &[&str], f: FolderSettings) {
    v.put_folder_settings(&folder(segs), f).unwrap();
}

#[test]
fn create_then_open_roundtrip() {
    let (d, mut v) = new_vault();
    assert!(Vault::create(d.path(), "again", None).is_err());
    let i = identity("Me");
    v.put_identity(i.clone()).unwrap();
    let mut h = host("Web");
    h.identity = Some(i.id);
    let paths = v.put_host(&folder(&["prod"]), h.clone()).unwrap();
    assert_eq!(paths, vec![PathBuf::from("hosts/prod/web.toml")]);
    let v2 = Vault::open(d.path(), None).unwrap();
    assert!(v2.load_errors().is_empty(), "{:?}", v2.load_errors());
    assert!(!v2.read_only());
    let (f, got) = v2.hosts().next().unwrap();
    assert_eq!(f, &folder(&["prod"]));
    assert_eq!(got.slug, "web");
    assert_eq!(got.id, h.id);
    assert_eq!(v2.identity(i.id).unwrap().slug, "me");
    assert!(fs::read_to_string(d.path().join(".hopkeel/vault.toml"))
        .unwrap()
        .contains("format_version = \"1.0\""));
}

#[test]
fn inherits_identity_from_grandparent_folder() {
    let (_d, mut v) = new_vault();
    let i = identity("Deploy");
    v.put_identity(i.clone()).unwrap();
    set_folder(
        &mut v,
        &["a"],
        FolderSettings {
            identity: Some(i.id),
            ..Default::default()
        },
    );
    let h = host("Deep");
    v.put_host(&folder(&["a", "b", "c"]), h.clone()).unwrap();
    let r = v.resolve_host(h.id).unwrap();
    assert_eq!(r.identity.unwrap().id, i.id);
    assert_eq!(r.folder, folder(&["a", "b", "c"]));
}

#[test]
fn host_overrides_folder_jump() {
    let (_d, mut v) = new_vault();
    let (j1, j2, j3) = (host("J1"), host("J2"), host("J3"));
    for j in [&j1, &j2, &j3] {
        v.put_host(&FolderPath::root(), j.clone()).unwrap();
    }
    set_folder(
        &mut v,
        &["p"],
        FolderSettings {
            jump: Some(vec![j1.id, j2.id]),
            ..Default::default()
        },
    );
    let inherits = host("Inherits");
    let mut overrides = host("Overrides");
    overrides.jump = Some(vec![j3.id]);
    v.put_host(&folder(&["p"]), inherits.clone()).unwrap();
    v.put_host(&folder(&["p"]), overrides.clone()).unwrap();
    assert_eq!(
        v.resolve_host(inherits.id).unwrap().jump,
        vec![j1.id, j2.id]
    );
    assert_eq!(v.resolve_host(overrides.id).unwrap().jump, vec![j3.id]);
}

#[test]
fn env_merges_child_wins() {
    let (_d, mut v) = new_vault();
    let env = |kv: &[(&str, &str)]| -> BTreeMap<String, EnvValue> {
        kv.iter()
            .map(|(k, v)| (k.to_string(), (*v).into()))
            .collect()
    };
    set_folder(
        &mut v,
        &[],
        FolderSettings {
            env: Some(env(&[("A", "root"), ("B", "root")])),
            ..Default::default()
        },
    );
    set_folder(
        &mut v,
        &["x"],
        FolderSettings {
            env: Some(env(&[("B", "x"), ("C", "x")])),
            ..Default::default()
        },
    );
    let mut h = host("H");
    h.env = env(&[("C", "host")]);
    v.put_host(&folder(&["x"]), h.clone()).unwrap();
    assert_eq!(
        v.resolve_host(h.id).unwrap().env,
        env(&[("A", "root"), ("B", "x"), ("C", "host")])
    );
}

#[test]
fn dangling_identity_ref_errors() {
    let (_d, mut v) = new_vault();
    let mut h = host("H");
    let ghost = EntityId::new();
    h.identity = Some(ghost);
    v.put_host(&FolderPath::root(), h.clone()).unwrap();
    match v.resolve_host(h.id) {
        Err(CoreError::DanglingRef { from, to }) => assert_eq!((from, to), (h.id, ghost)),
        other => panic!("{other:?}"),
    }
}

#[test]
fn jump_cycle_detected() {
    let (_d, mut v) = new_vault();
    let (mut a, mut b) = (host("A"), host("B"));
    a.jump = Some(vec![b.id]);
    b.jump = Some(vec![a.id]);
    v.put_host(&FolderPath::root(), a.clone()).unwrap();
    v.put_host(&FolderPath::root(), b.clone()).unwrap();
    assert!(
        matches!(v.resolve_host(a.id), Err(CoreError::JumpCycle(c)) if c.contains(&a.id) && c.contains(&b.id))
    );
}

#[test]
fn invalid_toml_listed_not_fatal() {
    let (d, mut v) = new_vault();
    v.put_host(&folder(&["prod"]), host("Ok")).unwrap();
    let bad = d.path().join("hosts/prod/bad.toml");
    fs::write(&bad, "this is = = not toml").unwrap();
    let mut v = Vault::open(d.path(), None).unwrap();
    assert_eq!(v.hosts().count(), 1);
    assert_eq!(v.load_errors().len(), 1);
    assert_eq!(v.load_errors()[0].path, Path::new("hosts/prod/bad.toml"));
    let p = v.put_host(&folder(&["prod"]), host("Bad")).unwrap();
    assert_eq!(p, vec![PathBuf::from("hosts/prod/bad-2.toml")]);
    assert_eq!(fs::read(&bad).unwrap(), b"this is = = not toml");
}

#[test]
fn newer_major_version_is_read_only() {
    let (d, mut v) = new_vault();
    v.put_host(&FolderPath::root(), host("H")).unwrap();
    let p = d.path().join(".hopkeel/vault.toml");
    let s = fs::read_to_string(&p)
        .unwrap()
        .replace("\"1.0\"", "\"2.0\"");
    fs::write(&p, s).unwrap();
    let mut v = Vault::open(d.path(), None).unwrap();
    assert!(v.read_only());
    assert_eq!(v.hosts().count(), 1);
    let id = v.hosts().next().unwrap().1.id;
    assert!(matches!(
        v.put_host(&FolderPath::root(), host("New")),
        Err(CoreError::ReadOnlyVault)
    ));
    assert!(matches!(v.delete_host(id), Err(CoreError::ReadOnlyVault)));
    assert!(matches!(
        v.put_folder_settings(&FolderPath::root(), FolderSettings::default()),
        Err(CoreError::ReadOnlyVault)
    ));
    assert!(!d.path().join("hosts/new.toml").exists());
}

#[test]
fn slug_collisions_and_stable_updates() {
    let (_d, mut v) = new_vault();
    let (a, b) = (host("Web"), host("Web"));
    v.put_host(&FolderPath::root(), a.clone()).unwrap();
    let p = v.put_host(&FolderPath::root(), b.clone()).unwrap();
    assert_eq!(p, vec![PathBuf::from("hosts/web-2.toml")]);
    // Updating b (slug now empty in caller's copy, label unchanged) keeps web-2.
    let p = v.put_host(&FolderPath::root(), b.clone()).unwrap();
    assert_eq!(p, vec![PathBuf::from("hosts/web-2.toml")]);
    assert_eq!(v.hosts().count(), 2);
}

#[test]
fn move_host_returns_both_paths() {
    let (d, mut v) = new_vault();
    let h = host("Web");
    v.put_host(&folder(&["a"]), h.clone()).unwrap();
    let p = v.move_host(h.id, &folder(&["b"])).unwrap();
    assert_eq!(
        p,
        vec![
            PathBuf::from("hosts/a/web.toml"),
            PathBuf::from("hosts/b/web.toml")
        ]
    );
    assert!(!d.path().join("hosts/a/web.toml").exists());
    assert!(d.path().join("hosts/b/web.toml").exists());
    assert_eq!(
        v.delete_host(h.id).unwrap(),
        vec![PathBuf::from("hosts/b/web.toml")]
    );
    assert!(!d.path().join("hosts/b/web.toml").exists());
}

#[test]
fn bad_slug_and_duplicate_ids_are_load_errors() {
    let (d, mut v) = new_vault();
    let h = host("Web");
    v.put_host(&FolderPath::root(), h.clone()).unwrap();
    let body = fs::read_to_string(d.path().join("hosts/web.toml")).unwrap();
    fs::write(
        d.path().join("hosts/copy.toml"),
        body.replace("web", "copy"),
    )
    .unwrap();
    fs::write(
        d.path().join("hosts/dup.toml"),
        body.replace("\"web\"", "\"dup\""),
    )
    .unwrap();
    fs::write(d.path().join("hosts/Weird.toml"), &body).unwrap();
    let v = Vault::open(d.path(), None).unwrap();
    // web.toml, copy.toml and dup.toml share an id: none load. Weird.toml has a bad stem.
    assert_eq!(v.hosts().count(), 0);
    assert_eq!(v.load_errors().len(), 4, "{:?}", v.load_errors());
}

#[cfg(unix)]
#[test]
fn symlinks_are_skipped() {
    let (d, mut v) = new_vault();
    v.put_host(&FolderPath::root(), host("Web")).unwrap();
    std::os::unix::fs::symlink(
        d.path().join("hosts/web.toml"),
        d.path().join("hosts/link.toml"),
    )
    .unwrap();
    let v = Vault::open(d.path(), None).unwrap();
    assert_eq!(v.hosts().count(), 1);
}

#[test]
fn keys_views_and_other_entities_roundtrip() {
    let (d, mut v) = new_vault();
    let k = SshKey {
        id: EntityId::new(),
        slug: String::new(),
        label: "Laptop Key".into(),
        key_type: "ssh-ed25519".into(),
        public_key: "ssh-ed25519 AAAA".into(),
        comment: "c".into(),
        created: "2026-11-18".into(),
        secret: EntityId::new(),
        passphrase: None,
        encrypted: false,
    };
    let w = View {
        id: EntityId::new(),
        slug: String::new(),
        label: "Prod".into(),
        query: "tag:prod".into(),
    };
    assert_eq!(
        v.put_key(k.clone()).unwrap(),
        vec![PathBuf::from("keys/laptop-key.toml")]
    );
    v.put_view(w.clone()).unwrap();
    let v = Vault::open(d.path(), None).unwrap();
    assert_eq!(v.key(k.id).unwrap().public_key, k.public_key);
    assert_eq!(v.views().count(), 1);
    assert_eq!(v.keys().count(), 1);
}

#[test]
fn unloadable_folder_settings_never_overwritten() {
    let (d, mut v) = new_vault();
    v.put_host(&folder(&["prod"]), host("Ok")).unwrap();
    let bad = d.path().join("hosts/prod/_folder.toml");
    fs::write(&bad, "garbage = = =").unwrap();
    let mut v = Vault::open(d.path(), None).unwrap();
    assert_eq!(v.load_errors().len(), 1);
    let r = v.put_folder_settings(&folder(&["prod"]), FolderSettings::default());
    assert!(matches!(r, Err(CoreError::Conflict(_))), "{r:?}");
    assert_eq!(fs::read(&bad).unwrap(), b"garbage = = =");
}

#[test]
fn unknown_key_in_newer_major_vault_toml_opens_read_only() {
    let (d, _v) = new_vault();
    let p = d.path().join(".hopkeel/vault.toml");
    let s = fs::read_to_string(&p)
        .unwrap()
        .replace("\"1.0\"", "\"2.0\"");
    fs::write(&p, format!("{s}future_key = true\n")).unwrap();
    assert!(Vault::open(d.path(), None).unwrap().read_only());
    // Major 1 stays strict.
    let s = fs::read_to_string(&p)
        .unwrap()
        .replace("\"2.0\"", "\"1.1\"");
    fs::write(&p, s).unwrap();
    assert!(Vault::open(d.path(), None).is_err());
}

#[test]
fn truncated_suffixed_slug_stays_valid() {
    let (d, mut v) = new_vault();
    let label = format!("{} b", "a".repeat(59));
    let first = v.put_host(&FolderPath::root(), host(&label)).unwrap();
    let second = v.put_host(&FolderPath::root(), host(&label)).unwrap();
    assert_ne!(first, second);
    let v = Vault::open(d.path(), None).unwrap();
    assert!(v.load_errors().is_empty(), "{:?}", v.load_errors());
    assert_eq!(v.hosts().count(), 2);
}

#[test]
fn delete_tolerates_missing_file() {
    let (d, mut v) = new_vault();
    let h = host("Gone");
    v.put_host(&FolderPath::root(), h.clone()).unwrap();
    fs::remove_file(d.path().join("hosts/gone.toml")).unwrap();
    assert!(v.delete_host(h.id).is_ok());
    assert_eq!(v.hosts().count(), 0);
}

#[test]
fn bastion_inside_its_own_jump_folder() {
    let (_d, mut v) = new_vault();
    let (b1, b2) = (host("B1"), host("B2"));
    set_folder(
        &mut v,
        &["prod"],
        FolderSettings {
            jump: Some(vec![b1.id, b2.id]),
            ..Default::default()
        },
    );
    v.put_host(&folder(&["prod"]), b1.clone()).unwrap();
    v.put_host(&folder(&["prod"]), b2.clone()).unwrap();
    assert_eq!(v.resolve_host(b2.id).unwrap().jump, vec![b1.id]);
    assert!(v.resolve_host(b1.id).unwrap().jump.is_empty());
    // Explicit self-jump is still a cycle.
    let mut s = host("Selfish");
    s.jump = Some(vec![s.id]);
    v.put_host(&folder(&["prod"]), s.clone()).unwrap();
    assert!(matches!(v.resolve_host(s.id), Err(CoreError::JumpCycle(_))));
}

#[test]
fn dangling_jump_errors() {
    let (_d, mut v) = new_vault();
    let mut h = host("H");
    let ghost = EntityId::new();
    h.jump = Some(vec![ghost]);
    v.put_host(&FolderPath::root(), h.clone()).unwrap();
    match v.resolve_host(h.id) {
        Err(CoreError::DanglingRef { from, to }) => assert_eq!((from, to), (h.id, ghost)),
        other => panic!("{other:?}"),
    }
}

#[test]
fn parent_folder_overrides_grandparent_identity() {
    let (_d, mut v) = new_vault();
    let (g, p) = (identity("Grand"), identity("Parent"));
    v.put_identity(g.clone()).unwrap();
    v.put_identity(p.clone()).unwrap();
    let fs_ = |i: &Identity| FolderSettings {
        identity: Some(i.id),
        ..Default::default()
    };
    set_folder(&mut v, &["a"], fs_(&g));
    set_folder(&mut v, &["a", "b"], fs_(&p));
    let h = host("H");
    v.put_host(&folder(&["a", "b", "c"]), h.clone()).unwrap();
    assert_eq!(v.resolve_host(h.id).unwrap().identity.unwrap().id, p.id);
}

#[test]
fn no_identity_stops_inheritance_and_nearest_level_wins() {
    let (_d, mut v) = new_vault();
    let (a, b) = (identity("Root"), identity("Own"));
    v.put_identity(a.clone()).unwrap();
    v.put_identity(b.clone()).unwrap();
    set_folder(
        &mut v,
        &["a"],
        FolderSettings {
            identity: Some(a.id),
            ..Default::default()
        },
    );
    set_folder(
        &mut v,
        &["a", "off"],
        FolderSettings {
            no_identity: true,
            ..Default::default()
        },
    );
    let id_of = |v: &Vault, h: &Host| v.resolve_host(h.id).unwrap().identity.map(|i| i.id);

    let mut h = host("H");
    h.no_identity = true;
    v.put_host(&folder(&["a"]), h.clone()).unwrap();
    assert_eq!(id_of(&v, &h), None);

    let plain = host("Plain");
    v.put_host(&folder(&["a", "off", "deep"]), plain.clone())
        .unwrap();
    assert_eq!(id_of(&v, &plain), None);

    let mut own = host("Own");
    own.identity = Some(b.id);
    v.put_host(&folder(&["a", "off"]), own.clone()).unwrap();
    assert_eq!(id_of(&v, &own), Some(b.id));

    own.no_identity = true;
    assert!(matches!(
        v.put_host(&folder(&["a"]), own),
        Err(CoreError::Parse(_))
    ));
    let both = FolderSettings {
        identity: Some(a.id),
        no_identity: true,
        ..Default::default()
    };
    assert!(matches!(
        v.put_folder_settings(&folder(&["z"]), both),
        Err(CoreError::Parse(_))
    ));
}

#[test]
fn folder_proxy_inherited_and_no_proxy_stops_it() {
    let (_d, mut v) = new_vault();
    let px = |h: &str| Proxy {
        kind: ProxyKind::Socks5,
        host: h.into(),
        port: 1080,
        username: None,
        password: None,
    };
    set_folder(
        &mut v,
        &["a"],
        FolderSettings {
            proxy: Some(px("outer")),
            ..Default::default()
        },
    );
    set_folder(
        &mut v,
        &["a", "b"],
        FolderSettings {
            proxy: Some(px("inner")),
            ..Default::default()
        },
    );
    set_folder(
        &mut v,
        &["a", "off"],
        FolderSettings {
            no_proxy: true,
            no_startup_snippet: false,
            ..Default::default()
        },
    );
    let of = |v: &Vault, h: &Host| v.resolve_host(h.id).unwrap().proxy.map(|p| p.host);
    let put = |v: &mut Vault, segs: &[&str], h: &Host| {
        v.put_host(&folder(segs), h.clone()).unwrap();
    };

    let (h1, h2, h3) = (host("H1"), host("H2"), host("H3"));
    put(&mut v, &["a"], &h1);
    put(&mut v, &["a", "b", "c"], &h2);
    put(&mut v, &["a", "off", "deep"], &h3);
    assert_eq!(of(&v, &h1).as_deref(), Some("outer"));
    assert_eq!(of(&v, &h2).as_deref(), Some("inner"));
    assert_eq!(of(&v, &h3), None);

    let mut own = host("Own");
    own.proxy = Some(px("mine"));
    put(&mut v, &["a", "off"], &own);
    assert_eq!(of(&v, &own).as_deref(), Some("mine"));

    let mut direct = host("Direct");
    direct.no_proxy = true;
    put(&mut v, &["a"], &direct);
    assert_eq!(of(&v, &direct), None);

    direct.proxy = Some(px("x"));
    assert!(matches!(
        v.put_host(&folder(&["a"]), direct),
        Err(CoreError::Parse(_))
    ));
}

#[test]
fn root_folder_settings_load_via_open() {
    let (d, mut v) = new_vault();
    let i = identity("Root");
    v.put_identity(i.clone()).unwrap();
    set_folder(
        &mut v,
        &[],
        FolderSettings {
            identity: Some(i.id),
            ..Default::default()
        },
    );
    let h = host("H");
    v.put_host(&folder(&["x"]), h.clone()).unwrap();
    let v = Vault::open(d.path(), None).unwrap();
    assert!(v.load_errors().is_empty(), "{:?}", v.load_errors());
    assert_eq!(v.resolve_host(h.id).unwrap().identity.unwrap().id, i.id);
}

#[cfg(unix)]
mod symlinks {
    use super::*;
    use std::os::unix::fs::symlink;

    #[test]
    fn committed_symlink_tmp_is_not_followed() {
        let (d, mut v) = new_vault();
        let outside = TempDir::new().unwrap();
        let target = outside.path().join("bashrc");
        fs::write(&target, "precious").unwrap();
        fs::create_dir_all(d.path().join("hosts")).unwrap();
        symlink(&target, d.path().join("hosts/web.toml.tmp")).unwrap();
        v.put_host(&FolderPath::root(), host("Web")).unwrap();
        assert_eq!(fs::read_to_string(&target).unwrap(), "precious");
    }

    #[test]
    fn symlinked_vault_toml_is_refused() {
        let (d, _v) = new_vault();
        let outside = TempDir::new().unwrap();
        let meta = d.path().join(".hopkeel/vault.toml");
        fs::rename(&meta, outside.path().join("vault.toml")).unwrap();
        symlink(outside.path().join("vault.toml"), &meta).unwrap();
        assert!(matches!(
            Vault::open(d.path(), None).err().unwrap(),
            hopkeel_core::CoreError::Conflict(_)
        ));
    }

    #[test]
    fn put_into_symlinked_folder_is_refused() {
        let (d, mut v) = new_vault();
        let outside = TempDir::new().unwrap();
        fs::create_dir_all(d.path().join("hosts")).unwrap();
        symlink(outside.path(), d.path().join("hosts/evil")).unwrap();
        let r = v.put_host(&folder(&["evil"]), host("Web"));
        assert!(r.is_err());
        assert_eq!(fs::read_dir(outside.path()).unwrap().count(), 0);
    }

    #[test]
    fn symlinked_kind_dir_is_not_loaded() {
        let (d, mut v) = new_vault();
        let i = identity("Me");
        v.put_identity(i.clone()).unwrap();
        let outside = TempDir::new().unwrap();
        fs::rename(
            d.path().join("identities"),
            outside.path().join("identities"),
        )
        .unwrap();
        symlink(
            outside.path().join("identities"),
            d.path().join("identities"),
        )
        .unwrap();
        let v = Vault::open(d.path(), None).unwrap();
        assert_eq!(v.identities().count(), 0);
        assert!(v
            .load_errors()
            .iter()
            .any(|e| e.path == Path::new("identities")));
    }
}

fn totp(autofill: bool) -> TotpConfig {
    TotpConfig {
        secret: EntityId::new(),
        params: hopkeel_core::totp::TotpParams::default(),
        autofill,
        auto_send: false,
    }
}

/// M5: a code key belongs to an account, so the resolved identity's own code outranks the folders'.
#[test]
fn totp_resolves_host_then_identity_then_nearest_folder() {
    use hopkeel_core::vault::TotpSource;
    let (d, mut v) = new_vault();
    let mut i = identity("Me");
    let (on_id, on_root, on_a, on_host) = (totp(true), totp(true), totp(false), totp(true));
    i.totp = Some(on_id.clone());
    v.put_identity(i.clone()).unwrap();
    let mut h = host("H");
    h.identity = Some(i.id);
    v.put_host(&folder(&["a", "b"]), h.clone()).unwrap();
    let got = |v: &Vault| v.resolve_host(h.id).unwrap().totp;
    assert_eq!(got(&v), Some((TotpSource::Identity(i.id), on_id.clone())));

    set_folder(
        &mut v,
        &[],
        FolderSettings {
            totp: Some(on_root),
            ..Default::default()
        },
    );
    set_folder(
        &mut v,
        &["a"],
        FolderSettings {
            totp: Some(on_a.clone()),
            ..Default::default()
        },
    );
    assert_eq!(
        got(&v),
        Some((TotpSource::Identity(i.id), on_id.clone())),
        "the identity's code outranks the folders'"
    );
    // An identity inherited from a folder counts the same.
    h.identity = None;
    v.put_host(&folder(&["a", "b"]), h.clone()).unwrap();
    set_folder(
        &mut v,
        &["a"],
        FolderSettings {
            identity: Some(i.id),
            totp: Some(on_a.clone()),
            ..Default::default()
        },
    );
    assert_eq!(got(&v), Some((TotpSource::Identity(i.id), on_id.clone())));
    // Username only: no identity, so the nearest folder's code.
    h.no_identity = true;
    v.put_host(&folder(&["a", "b"]), h.clone()).unwrap();
    assert_eq!(
        got(&v),
        Some((TotpSource::Folder(folder(&["a"])), on_a.clone()))
    );
    h.no_identity = false;
    h.identity = Some(i.id);
    i.totp = None;
    v.put_identity(i.clone()).unwrap();
    v.put_host(&folder(&["a", "b"]), h.clone()).unwrap();
    assert_eq!(
        got(&v),
        Some((TotpSource::Folder(folder(&["a"])), on_a.clone())),
        "an identity without a code falls through to the folders"
    );
    assert_eq!(
        v.folder_totp(&folder(&["a", "b"])),
        Some((folder(&["a"]), on_a))
    );

    h.totp = Some(on_host.clone());
    v.put_host(&folder(&["a", "b"]), h.clone()).unwrap();
    assert_eq!(got(&v), Some((TotpSource::Host, on_host.clone())));
    // Persisted and reloaded as written.
    let v2 = Vault::open(d.path(), None).unwrap();
    // The codes' secrets are made-up ids here, so only those references may be reported.
    assert!(
        v2.load_errors()
            .iter()
            .all(|e| e.reason.contains(" refers to secret ")),
        "{:?}",
        v2.load_errors()
    );
    assert_eq!(got(&v2), Some((TotpSource::Host, on_host)));
}

/// I3: the OS-probe override resolves on its own, nearest first, apart from the terminal prefs (which resolve as a
/// whole): a host with its own font under an "Off" folder still does not probe.
#[test]
fn detect_os_resolves_host_then_nearest_folder() {
    let (_d, mut v) = new_vault();
    let mut h = host("H");
    v.put_host(&folder(&["a", "b"]), h.clone()).unwrap();
    let got = |v: &Vault| v.resolve_host(h.id).unwrap().detect_os;
    assert_eq!(got(&v), None, "unset: the Settings default applies");
    set_folder(
        &mut v,
        &[],
        FolderSettings {
            detect_os: Some(true),
            ..Default::default()
        },
    );
    set_folder(
        &mut v,
        &["a"],
        FolderSettings {
            detect_os: Some(false),
            ..Default::default()
        },
    );
    h.terminal = Some(TerminalPrefs {
        font_size: Some(14.0),
        ..Default::default()
    });
    v.put_host(&folder(&["a", "b"]), h.clone()).unwrap();
    assert_eq!(got(&v), Some(false));
    h.detect_os = Some(true);
    v.put_host(&folder(&["a", "b"]), h.clone()).unwrap();
    assert_eq!(got(&v), Some(true));
}

#[test]
fn agent_forward_resolves_host_then_nearest_folder_default_off() {
    let (_d, mut v) = new_vault();
    let mut h = host("H");
    v.put_host(&folder(&["a", "b"]), h.clone()).unwrap();
    let got = |v: &Vault| v.resolve_host(h.id).unwrap().agent_forward;
    assert!(!got(&v), "off by default");
    set_folder(
        &mut v,
        &["a"],
        FolderSettings {
            agent_forward: Some(true),
            ..Default::default()
        },
    );
    assert!(got(&v));
    h.agent_forward = Some(false);
    v.put_host(&folder(&["a", "b"]), h.clone()).unwrap();
    assert!(!got(&v), "the host's own setting wins");
}

fn tunnel(label: &str, host: Option<EntityId>, folder: Option<FolderPath>) -> Tunnel {
    Tunnel {
        id: EntityId::new(),
        slug: String::new(),
        label: label.into(),
        host,
        folder,
        kind: TunnelKind::Local,
        bind_addr: "127.0.0.1".into(),
        bind_port: 15432,
        target_host: Some("127.0.0.1".into()),
        target_port: Some(5432),
        auto_start: false,
    }
}

#[test]
fn folder_tunnel_listed_for_each_host_below() {
    let (d, mut v) = new_vault();
    let (a, b, c) = (host("A"), host("B"), host("C"));
    v.put_host(&folder(&["prod"]), a.clone()).unwrap();
    v.put_host(&folder(&["prod", "db"]), b.clone()).unwrap();
    v.put_host(&folder(&["staging"]), c.clone()).unwrap();
    v.put_tunnel(tunnel("metrics", None, Some(folder(&["prod"]))))
        .unwrap();
    v.put_tunnel(tunnel("pg", Some(b.id), None)).unwrap();
    let v = Vault::open(d.path(), None).unwrap();
    let ids = |h: EntityId| {
        let mut got: Vec<_> = v
            .tunnels_for_host(h)
            .into_iter()
            .map(|(t, f)| (t.label, f))
            .collect();
        got.sort();
        got
    };
    let inherited = ("metrics".to_string(), Some(folder(&["prod"])));
    assert_eq!(ids(a.id), vec![inherited.clone()]);
    assert_eq!(ids(b.id), vec![inherited, ("pg".to_string(), None)]);
    assert!(v.tunnels_for_host(c.id).is_empty());
}

#[test]
fn exactly_one_of_host_or_folder() {
    let (_d, mut v) = new_vault();
    let h = host("A");
    v.put_host(&FolderPath::root(), h.clone()).unwrap();
    for t in [
        tunnel("none", None, None),
        tunnel("both", Some(h.id), Some(folder(&["prod"]))),
    ] {
        assert!(matches!(v.put_tunnel(t), Err(CoreError::Parse(_))));
    }
    let base = format!(
        "id = \"{}\"\nslug = \"t\"\nlabel = \"T\"\nkind = \"local\"\nbind_addr = \"127.0.0.1\"\nbind_port = 1\n",
        EntityId::new()
    );
    let both = format!("{base}host = \"{}\"\nfolder = [\"prod\"]\n", h.id);
    for s in [base.clone(), both] {
        let e = toml::from_str::<Tunnel>(&s)
            .map_err(CoreError::from)
            .unwrap_err();
        assert!(
            matches!(&e, CoreError::Parse(m) if m.contains("exactly one of host or folder")),
            "{e}"
        );
    }
    let bad = format!("{base}folder = [\"..\"]\n");
    assert!(toml::from_str::<Tunnel>(&bad).is_err());
    let ok = toml::from_str::<Tunnel>(&format!("{base}folder = [\"prod\", \"db\"]\n")).unwrap();
    assert_eq!(ok.folder, Some(folder(&["prod", "db"])));
    assert!(toml::to_string(&ok)
        .unwrap()
        .contains("folder = [\"prod\", \"db\"]"));
}

#[test]
fn delete_tunnel_removes_it() {
    let (d, mut v) = new_vault();
    let h = host("A");
    v.put_host(&FolderPath::root(), h.clone()).unwrap();
    let t = tunnel("pg", Some(h.id), None);
    v.put_tunnel(t.clone()).unwrap();
    v.delete_tunnel(t.id).unwrap();
    assert_eq!(Vault::open(d.path(), None).unwrap().tunnels().count(), 0);
}

fn commits(d: &Path) -> (usize, String) {
    let git = |args: &[&str]| {
        let o = std::process::Command::new("git")
            .arg("-C")
            .arg(d)
            .args(args)
            .output()
            .unwrap();
        String::from_utf8(o.stdout).unwrap().trim().to_string()
    };
    (
        git(&["rev-list", "--count", "HEAD"]).parse().unwrap(),
        git(&["log", "-1", "--format=%s"]),
    )
}

fn env_settings(k: &str, val: &str) -> FolderSettings {
    FolderSettings {
        env: Some(BTreeMap::from([(k.to_string(), val.into())])),
        ..Default::default()
    }
}

#[test]
fn move_folder_moves_hosts_and_settings_in_one_commit() {
    let (d, mut v) = new_vault();
    let (a, b) = (host("A"), host("B"));
    v.put_host(&folder(&["prod"]), a.clone()).unwrap();
    v.put_host(&folder(&["prod", "db"]), b.clone()).unwrap();
    set_folder(&mut v, &["prod"], env_settings("K", "1"));
    set_folder(&mut v, &["prod", "db"], env_settings("D", "2"));
    let t = tunnel("metrics", None, Some(folder(&["prod", "db"])));
    v.put_tunnel(t.clone()).unwrap();
    v.put_host(&folder(&["infra"]), host("Z")).unwrap();
    let (n, _) = commits(d.path());
    let paths = v
        .move_folder(&folder(&["prod"]), &folder(&["infra"]))
        .unwrap();
    assert!(paths.contains(&PathBuf::from("hosts/infra/prod/_folder.toml")));
    let (n2, msg) = commits(d.path());
    assert_eq!((n2, msg.as_str()), (n + 1, "move: prod → infra/prod"));
    let v = Vault::open(d.path(), None).unwrap();
    assert!(!d.path().join("hosts/prod").exists());
    let at = |id| v.hosts().find(|(_, h)| h.id == id).unwrap().0.clone();
    assert_eq!(at(a.id), folder(&["infra", "prod"]));
    assert_eq!(at(b.id), folder(&["infra", "prod", "db"]));
    assert!(v
        .folder_settings(&folder(&["infra", "prod", "db"]))
        .is_some());
    assert!(v.folder_settings(&folder(&["prod"])).is_none());
    assert_eq!(
        v.tunnel(t.id).unwrap().folder,
        Some(folder(&["infra", "prod", "db"]))
    );
}

#[test]
fn move_into_self_is_conflict() {
    let (_d, mut v) = new_vault();
    v.put_host(&folder(&["prod", "db"]), host("A")).unwrap();
    for to in [folder(&["prod"]), folder(&["prod", "db"])] {
        assert!(matches!(
            v.move_folder(&folder(&["prod"]), &to),
            Err(CoreError::Conflict(_))
        ));
    }
}

#[test]
fn move_onto_existing_is_conflict() {
    let (d, mut v) = new_vault();
    v.put_host(&folder(&["a", "x"]), host("A")).unwrap();
    v.put_host(&folder(&["b", "x"]), host("B")).unwrap();
    let before = commits(d.path());
    assert!(matches!(
        v.move_folder(&folder(&["a", "x"]), &folder(&["b"])),
        Err(CoreError::Conflict(_))
    ));
    assert_eq!(commits(d.path()), before);
    assert!(matches!(
        v.move_folder(&folder(&["nope"]), &folder(&["b"])),
        Err(CoreError::NotFound(_))
    ));
}

#[test]
fn move_onto_a_folder_differing_only_in_case_is_conflict() {
    let (d, mut v) = new_vault();
    v.put_host(&folder(&["a", "db"]), host("A")).unwrap();
    v.put_host(&folder(&["b", "DB"]), host("B")).unwrap();
    let before = commits(d.path());
    assert!(matches!(
        v.move_folder(&folder(&["a", "db"]), &folder(&["b"])),
        Err(CoreError::Conflict(_))
    ));
    assert_eq!(commits(d.path()), before);
}

#[test]
fn a_new_folder_differing_only_in_case_from_a_sibling_is_conflict() {
    let (d, mut v) = new_vault();
    let a = host("A");
    v.put_host(&folder(&["prod"]), a.clone()).unwrap();
    v.put_host(&folder(&["été"]), host("E")).unwrap();
    v.put_host(&folder(&["dev"]), host("D")).unwrap();
    let before = commits(d.path());
    let clash = |r: Result<Vec<PathBuf>, CoreError>| match r {
        Err(CoreError::Conflict(m)) => assert!(m.contains("already exists"), "{m}"),
        r => panic!("{r:?}"),
    };
    clash(v.put_host(&folder(&["Prod"]), host("B")));
    clash(v.put_host(&folder(&["PROD", "web"]), host("B")));
    clash(v.move_host(a.id, &folder(&["Dev"])));
    clash(v.put_folder_settings(&folder(&["Prod"]), env_settings("K", "1")));
    // Case folding is Unicode, not ASCII only.
    clash(v.put_host(&folder(&["Été"]), host("B")));
    clash(v.rename_folder(&folder(&["dev"]), "ÉTÉ"));
    assert_eq!(commits(d.path()), before);
    // A folder that exists in exact case is not new.
    v.put_host(&folder(&["prod"]), host("C")).unwrap();
}

#[test]
fn inheritance_follows_folder() {
    let (_d, mut v) = new_vault();
    let h = host("A");
    set_folder(&mut v, &["p1"], env_settings("P", "one"));
    set_folder(&mut v, &["p2"], env_settings("P", "two"));
    set_folder(&mut v, &["p1", "s"], env_settings("S", "x"));
    v.put_host(&folder(&["p1", "s"]), h.clone()).unwrap();
    let env = |v: &Vault| v.resolve_host(h.id).unwrap().env;
    let before = env(&v);
    // Different parent chain: the moved folder keeps its own settings, takes the new parent's.
    v.move_folder(&folder(&["p1", "s"]), &folder(&["p2"]))
        .unwrap();
    let after = env(&v);
    assert_eq!(after.get("S"), Some(&"x".into()));
    assert_eq!(before.get("P"), Some(&"one".into()));
    assert_eq!(after.get("P"), Some(&"two".into()));
    // Equal parent chains: resolves the same.
    set_folder(&mut v, &["p3"], env_settings("P", "two"));
    let before = env(&v);
    v.move_folder(&folder(&["p2", "s"]), &folder(&["p3"]))
        .unwrap();
    assert_eq!(env(&v), before);
}

#[cfg(unix)]
mod failing_moves {
    use super::*;
    use std::os::unix::fs::PermissionsExt;

    fn chmod(p: &Path, mode: u32) {
        fs::set_permissions(p, fs::Permissions::from_mode(mode)).unwrap();
    }

    /// Whether a 0o555 directory really stops writes here (it does not for root).
    fn enforced(d: &Path) -> bool {
        let p = d.join("probe");
        fs::create_dir(&p).unwrap();
        chmod(&p, 0o555);
        let blocked = fs::write(p.join("x"), b"").is_err();
        chmod(&p, 0o755);
        blocked
    }

    /// Two hosts: `a` in prod, `b` in prod/db. Returns them.
    fn two(v: &mut Vault) -> (Host, Host) {
        let (a, b) = (host("A"), host("B"));
        v.put_host(&folder(&["prod"]), a.clone()).unwrap();
        v.put_host(&folder(&["prod", "db"]), b.clone()).unwrap();
        (a, b)
    }

    fn intact(d: &Path, a: &Host, b: &Host) {
        let v = Vault::open(d, None).unwrap();
        assert!(v.load_errors().is_empty(), "{:?}", v.load_errors());
        let at: Vec<_> = v.hosts().map(|(f, h)| (h.id, f.clone())).collect();
        assert_eq!(at.len(), 2, "{at:?}");
        assert!(at.contains(&(a.id, folder(&["prod"]))));
        assert!(at.contains(&(b.id, folder(&["prod", "db"]))));
    }

    #[test]
    fn failure_while_writing_new_files_leaves_the_vault_as_it_was() {
        let (d, mut v) = new_vault();
        if !enforced(d.path()) {
            return;
        }
        let (a, b) = two(&mut v);
        let blocked = d.path().join("hosts/infra/prod/db");
        fs::create_dir_all(&blocked).unwrap();
        chmod(&blocked, 0o555);
        let before = commits(d.path());
        let r = v.move_folder(&folder(&["prod"]), &folder(&["infra"]));
        chmod(&blocked, 0o755);
        assert!(matches!(r, Err(CoreError::Io(_))), "{r:?}");
        assert!(!d.path().join("hosts/infra/prod/a.toml").exists());
        assert_eq!(commits(d.path()), before);
        intact(d.path(), &a, &b);
        // The open vault still sees both hosts where they were.
        assert_eq!(v.hosts().count(), 2);
    }

    #[test]
    fn failure_while_removing_old_files_restores_them() {
        let (d, mut v) = new_vault();
        if !enforced(d.path()) {
            return;
        }
        let (a, b) = two(&mut v);
        let locked = d.path().join("hosts/prod/db");
        chmod(&locked, 0o555);
        let before = commits(d.path());
        let r = v.move_folder(&folder(&["prod"]), &folder(&["infra"]));
        chmod(&locked, 0o755);
        assert!(matches!(r, Err(CoreError::Io(_))), "{r:?}");
        assert!(
            d.path().join("hosts/prod/a.toml").exists(),
            "a was restored"
        );
        assert!(!d.path().join("hosts/infra/prod/a.toml").exists());
        assert!(!d.path().join("hosts/infra/prod/db/b.toml").exists());
        assert_eq!(commits(d.path()), before);
        intact(d.path(), &a, &b);
    }

    #[test]
    fn failure_part_way_through_a_folder_delete_restores_every_file() {
        let (d, mut v) = new_vault();
        if !enforced(d.path()) {
            return;
        }
        let (a, b) = two(&mut v);
        set_folder(&mut v, &["prod"], env_settings("K", "1"));
        // a.toml (hosts/prod) goes first, then b.toml in the locked hosts/prod/db fails.
        let locked = d.path().join("hosts/prod/db");
        chmod(&locked, 0o555);
        let before = commits(d.path());
        let r = v.delete_folder(&folder(&["prod"]));
        chmod(&locked, 0o755);
        assert!(r.is_err(), "{r:?}");
        assert_eq!(commits(d.path()), before);
        assert!(
            d.path().join("hosts/prod/a.toml").exists(),
            "a was restored"
        );
        assert!(d.path().join("hosts/prod/_folder.toml").exists());
        intact(d.path(), &a, &b);
        assert_eq!(v.hosts().count(), 2);
    }

    #[test]
    fn failure_part_way_through_a_hosts_delete_restores_every_file() {
        let (d, mut v) = new_vault();
        if !enforced(d.path()) {
            return;
        }
        let (a, b) = two(&mut v);
        // a.toml (hosts/prod) goes first, then b.toml in the locked hosts/prod/db fails.
        let locked = d.path().join("hosts/prod/db");
        chmod(&locked, 0o555);
        let before = commits(d.path());
        let r = v.delete_hosts(&[b.id, a.id]);
        chmod(&locked, 0o755);
        assert!(r.is_err(), "{r:?}");
        assert_eq!(commits(d.path()), before);
        assert!(
            d.path().join("hosts/prod/a.toml").exists(),
            "a was restored"
        );
        intact(d.path(), &a, &b);
        assert_eq!(v.hosts().count(), 2);
    }
}

#[test]
fn move_refuses_when_a_file_under_the_folder_did_not_load() {
    let (d, mut v) = new_vault();
    v.put_host(&folder(&["prod"]), host("A")).unwrap();
    fs::write(d.path().join("hosts/prod/bad.toml"), "not = [valid").unwrap();
    let mut v2 = Vault::open(d.path(), None).unwrap();
    let before = commits(d.path());
    match v2.move_folder(&folder(&["prod"]), &folder(&["infra"])) {
        Err(CoreError::Conflict(m)) => assert!(m.contains("bad.toml"), "{m}"),
        r => panic!("{r:?}"),
    }
    assert_eq!(commits(d.path()), before);
    assert!(d.path().join("hosts/prod/bad.toml").exists());
    let _ = &mut v;
}

#[test]
fn move_folder_to_the_top_level_and_prunes_empty_dirs() {
    let (d, mut v) = new_vault();
    v.put_host(&folder(&["a", "b", "c"]), host("X")).unwrap();
    v.move_folder(&folder(&["a", "b"]), &FolderPath::root())
        .unwrap();
    assert!(d.path().join("hosts/b/c/x.toml").exists());
    assert!(!d.path().join("hosts/a/b").exists());
}

mod copy {
    use super::*;
    use hopkeel_core::crypto::KeyStore;
    use secrecy::{ExposeSecret, SecretString};

    fn keys(d: &TempDir) -> KeyStore {
        let dir = d.path().join("keys");
        KeyStore::create_with_work_factor(&dir, &SecretString::from("pw".to_string()), "t", 10)
            .unwrap()
            .0
    }

    fn seal(v: &mut Vault, ks: &KeyStore, s: &str) -> EntityId {
        let to = [ks.device_recipient(), ks.recovery_recipient()];
        v.put_secret(SecretString::from(s.to_string()), &to)
            .unwrap()
            .0
    }

    fn proxy(password: EntityId) -> Proxy {
        Proxy {
            kind: ProxyKind::Socks5,
            host: "p".into(),
            port: 1080,
            username: Some("u".into()),
            password: Some(password),
        }
    }

    fn at(v: &Vault, f: &FolderPath) -> Vec<Host> {
        let mut hs: Vec<_> = v
            .hosts()
            .filter(|(g, _)| *g == f)
            .map(|(_, h)| h.clone())
            .collect();
        hs.sort_by(|a, b| a.label.cmp(&b.label));
        hs
    }

    #[test]
    fn copies_a_host_with_new_ids_and_resealed_secrets_in_one_commit() {
        let (d, mut v) = new_vault();
        let ks = keys(&TempDir::new().unwrap());
        let mut h = host("Web");
        let mut t = totp(true);
        t.secret = seal(&mut v, &ks, "JBSWY3DP");
        h.totp = Some(t);
        h.proxy = Some(proxy(seal(&mut v, &ks, "proxy-pw")));
        v.put_host(&folder(&["prod"]), h.clone()).unwrap();
        v.put_tunnel(tunnel("pg", Some(h.id), None)).unwrap();
        let (n, _) = commits(d.path());
        v.copy_entries(&[h.id], &[], &folder(&["staging"]), &ks)
            .unwrap();
        let (n2, msg) = commits(d.path());
        assert_eq!((n2, msg.as_str()), (n + 1, "copy: 1 item → staging"));
        let v = Vault::open(d.path(), None).unwrap();
        assert!(v.load_errors().is_empty(), "{:?}", v.load_errors());
        let c = at(&v, &folder(&["staging"])).pop().unwrap();
        assert_ne!(c.id, h.id);
        assert_eq!(
            (c.label.as_str(), c.hostname.as_str()),
            ("Web", "Web.example.com")
        );
        let (old_t, new_t) = (h.totp.unwrap().secret, c.totp.unwrap().secret);
        assert_ne!(old_t, new_t);
        assert_eq!(
            v.get_secret(new_t, &ks).unwrap().expose_secret(),
            "JBSWY3DP"
        );
        let new_p = c.proxy.unwrap().password.unwrap();
        assert_ne!(Some(new_p), h.proxy.unwrap().password);
        assert_eq!(
            v.get_secret(new_p, &ks).unwrap().expose_secret(),
            "proxy-pw"
        );
        let copied: Vec<_> = v.tunnels().filter(|t| t.host == Some(c.id)).collect();
        assert_eq!(copied.len(), 1);
        assert!(!copied[0].auto_start);
        assert_eq!(v.tunnels().count(), 2);
    }

    /// Run on connect's None travels with a host: a copy and a move keep it.
    #[test]
    fn copy_and_move_keep_run_on_connect_none() {
        let (_d, mut v) = new_vault();
        let ks = keys(&TempDir::new().unwrap());
        let mut h = host("Quiet");
        h.no_startup_snippet = true;
        v.put_host(&folder(&["prod"]), h.clone()).unwrap();
        v.copy_entries(&[h.id], &[], &folder(&["staging"]), &ks)
            .unwrap();
        let c = at(&v, &folder(&["staging"])).pop().unwrap();
        assert!(c.no_startup_snippet && c.startup_snippet.is_none());
        v.move_host(h.id, &folder(&["lab"])).unwrap();
        assert!(v.host(h.id).unwrap().no_startup_snippet);
    }

    #[test]
    fn name_clashes_get_copy_suffixes() {
        let (d, mut v) = new_vault();
        let ks = keys(&TempDir::new().unwrap());
        let h = host("Web");
        v.put_host(&folder(&["prod"]), h.clone()).unwrap();
        v.put_host(&folder(&["prod", "db"]), host("Pg")).unwrap();
        for _ in 0..2 {
            v.copy_entries(&[h.id], &[folder(&["prod", "db"])], &folder(&["prod"]), &ks)
                .unwrap();
        }
        let v = Vault::open(d.path(), None).unwrap();
        let labels: Vec<_> = at(&v, &folder(&["prod"]))
            .into_iter()
            .map(|h| h.label)
            .collect();
        assert_eq!(labels, ["Web", "Web (copy 2)", "Web (copy)"]);
        for f in ["db (copy)", "db (copy 2)"] {
            assert_eq!(at(&v, &folder(&["prod", f])).len(), 1, "{f}");
        }
    }

    #[test]
    fn copies_a_folder_with_nested_folders_settings_tunnels_and_secrets() {
        let (d, mut v) = new_vault();
        let ks = keys(&TempDir::new().unwrap());
        let (a, b) = (host("A"), host("B"));
        v.put_host(&folder(&["prod"]), a.clone()).unwrap();
        v.put_host(&folder(&["prod", "db"]), b.clone()).unwrap();
        let mut s = env_settings("K", "1");
        s.proxy = Some(proxy(seal(&mut v, &ks, "folder-pw")));
        set_folder(&mut v, &["prod", "db"], s.clone());
        v.put_tunnel(tunnel("metrics", None, Some(folder(&["prod", "db"]))))
            .unwrap();
        v.put_tunnel(tunnel("pg", Some(b.id), None)).unwrap();
        v.copy_entries(&[], &[folder(&["prod"])], &folder(&["infra"]), &ks)
            .unwrap();
        let v = Vault::open(d.path(), None).unwrap();
        assert_eq!(at(&v, &folder(&["infra", "prod"]))[0].label, "A");
        let nb = at(&v, &folder(&["infra", "prod", "db"])).pop().unwrap();
        assert_ne!(nb.id, b.id);
        let ns = v
            .folder_settings(&folder(&["infra", "prod", "db"]))
            .unwrap();
        assert_eq!(ns.env, s.env);
        let np = ns.proxy.as_ref().unwrap().password.unwrap();
        assert_ne!(Some(np), s.proxy.unwrap().password);
        assert_eq!(v.get_secret(np, &ks).unwrap().expose_secret(), "folder-pw");
        assert!(v
            .tunnels()
            .any(|t| t.folder == Some(folder(&["infra", "prod", "db"]))));
        assert!(v.tunnels().any(|t| t.host == Some(nb.id)));
        // The originals are untouched.
        assert_eq!(at(&v, &folder(&["prod", "db"]))[0].id, b.id);
        assert_eq!(v.tunnels().count(), 4);
    }

    #[test]
    fn refuses_into_itself_or_a_descendant() {
        let (d, mut v) = new_vault();
        let ks = keys(&TempDir::new().unwrap());
        v.put_host(&folder(&["prod", "db"]), host("A")).unwrap();
        let before = commits(d.path());
        for to in [folder(&["prod"]), folder(&["prod", "db"])] {
            assert!(matches!(
                v.copy_entries(&[], &[folder(&["prod"])], &to, &ks),
                Err(CoreError::Conflict(_))
            ));
        }
        assert!(matches!(
            v.copy_entries(&[], &[folder(&["nope"])], &FolderPath::root(), &ks),
            Err(CoreError::NotFound(_))
        ));
        assert_eq!(commits(d.path()), before);
    }

    #[test]
    fn a_failure_part_way_writes_and_commits_nothing() {
        let (d, mut v) = new_vault();
        let ks = keys(&TempDir::new().unwrap());
        let a = host("A");
        let mut b = host("B");
        // A secret id with no file: decrypting it fails after A is planned.
        b.totp = Some(totp(true));
        v.put_host(&FolderPath::root(), a.clone()).unwrap();
        v.put_host(&FolderPath::root(), b.clone()).unwrap();
        let before = commits(d.path());
        assert!(v
            .copy_entries(&[a.id, b.id], &[], &folder(&["x"]), &ks)
            .is_err());
        assert_eq!(commits(d.path()), before);
        assert!(!d.path().join("hosts/x").exists());
        assert_eq!(v.hosts().count(), 2);
    }

    #[test]
    fn refuses_repeated_or_overlapping_items() {
        let (d, mut v) = new_vault();
        let ks = keys(&TempDir::new().unwrap());
        let (a, b) = (host("A"), host("B"));
        v.put_host(&folder(&["prod"]), a.clone()).unwrap();
        v.put_host(&folder(&["prod", "db"]), b.clone()).unwrap();
        let before = commits(d.path());
        let x = folder(&["x"]);
        for (hs, fs) in [
            (vec![a.id, a.id], vec![]),
            (vec![], vec![folder(&["prod"]), folder(&["prod"])]),
            (vec![], vec![folder(&["prod"]), folder(&["prod", "db"])]),
            (vec![b.id], vec![folder(&["prod"])]),
        ] {
            let r = v.copy_entries(&hs, &fs, &x, &ks);
            assert!(matches!(r, Err(CoreError::InvalidInput(_))), "{r:?}");
        }
        assert_eq!(commits(d.path()), before);
    }

    #[test]
    fn folder_clashes_ignore_case() {
        let (d, mut v) = new_vault();
        let ks = keys(&TempDir::new().unwrap());
        v.put_host(&folder(&["a", "db"]), host("A")).unwrap();
        v.put_host(&folder(&["b", "DB"]), host("B")).unwrap();
        v.copy_entries(&[], &[folder(&["a", "db"])], &folder(&["b"]), &ks)
            .unwrap();
        let v = Vault::open(d.path(), None).unwrap();
        assert_eq!(at(&v, &folder(&["b", "db (copy)"])).len(), 1);
        assert_eq!(at(&v, &folder(&["b", "DB"])).len(), 1);
    }

    #[cfg(unix)]
    #[test]
    fn a_write_failure_removes_what_was_written() {
        use std::os::unix::fs::PermissionsExt;
        let (d, mut v) = new_vault();
        let ks = keys(&TempDir::new().unwrap());
        let a = host("A");
        v.put_host(&folder(&["p"]), a.clone()).unwrap();
        v.put_host(&folder(&["p", "q"]), host("B")).unwrap();
        let blocked = d.path().join("hosts/x/p/q");
        fs::create_dir_all(&blocked).unwrap();
        fs::set_permissions(&blocked, fs::Permissions::from_mode(0o555)).unwrap();
        if fs::write(blocked.join("probe"), b"").is_ok() {
            return; // root: permissions are not enforced
        }
        let before = commits(d.path());
        let r = v.copy_entries(&[], &[folder(&["p"])], &folder(&["x"]), &ks);
        // The undo prunes empty directories, this one included.
        let _ = fs::set_permissions(&blocked, fs::Permissions::from_mode(0o755));
        assert!(r.is_err());
        assert_eq!(commits(d.path()), before);
        assert!(!d.path().join("hosts/x/p/a.toml").exists());
        assert_eq!(v.hosts().count(), 2);
        assert_eq!(Vault::open(d.path(), None).unwrap().hosts().count(), 2);
    }
    #[test]
    fn delete_folder_removes_hosts_settings_secrets_and_tunnels_in_one_commit() {
        let (d, mut v) = new_vault();
        let ks = keys(&TempDir::new().unwrap());
        let (a, mut b) = (host("A"), host("B"));
        b.proxy = Some(proxy(seal(&mut v, &ks, "host-pw")));
        v.put_host(&folder(&["prod"]), a.clone()).unwrap();
        v.put_host(&folder(&["prod", "db"]), b.clone()).unwrap();
        let mut s = env_settings("K", "1");
        s.proxy = Some(proxy(seal(&mut v, &ks, "folder-pw")));
        set_folder(&mut v, &["prod", "db"], s.clone());
        let ft = tunnel("metrics", None, Some(folder(&["prod", "db"])));
        let ht = tunnel("pg", Some(b.id), None);
        v.put_tunnel(ft.clone()).unwrap();
        v.put_tunnel(ht.clone()).unwrap();
        // A sibling whose name starts the same is not inside.
        let keep = host("Keep");
        v.put_host(&folder(&["prod-eu"]), keep.clone()).unwrap();
        let (n, _) = commits(d.path());
        v.delete_folder(&folder(&["prod"])).unwrap();
        let (n2, msg) = commits(d.path());
        assert_eq!((n2, msg.as_str()), (n + 1, "folder: delete prod"));
        assert!(!d.path().join("hosts/prod").exists());
        let v = Vault::open(d.path(), None).unwrap();
        let ids: Vec<_> = v.hosts().map(|(_, h)| h.id).collect();
        assert_eq!(ids, vec![keep.id]);
        assert!(v.folder_settings(&folder(&["prod", "db"])).is_none());
        assert!(v.tunnel(ft.id).is_none() && v.tunnel(ht.id).is_none());
        for pw in [b.proxy.unwrap().password, s.proxy.unwrap().password] {
            assert!(v.get_secret(pw.unwrap(), &ks).is_err());
        }
    }

    fn sealed(id: EntityId) -> EnvValue {
        EnvValue::Sealed { sealed: id }
    }

    #[test]
    fn sealed_env_value_round_trips_and_stays_out_of_the_host_file() {
        let (d, mut v) = new_vault();
        let ks = keys(&TempDir::new().unwrap());
        let mut h = host("Db");
        let id = seal(&mut v, &ks, "hunter2-sealed");
        h.env.insert("DB_PASSWORD".into(), sealed(id));
        h.env.insert("LANG".into(), "C".into());
        v.put_host(&folder(&["prod"]), h.clone()).unwrap();
        let v = Vault::open(d.path(), None).unwrap();
        assert_eq!(v.host(h.id).unwrap().env, h.env);
        assert_eq!(
            v.get_secret(id, &ks).unwrap().expose_secret(),
            "hunter2-sealed"
        );
        let file = fs::read_to_string(d.path().join("hosts/prod/db.toml")).unwrap();
        assert!(!file.contains("hunter2"), "{file}");
        assert!(file.contains(&id.to_string()), "{file}");
    }

    #[test]
    fn env_resolves_per_name_sealed_or_plain_nearest_wins() {
        let (_d, mut v) = new_vault();
        let ks = keys(&TempDir::new().unwrap());
        let (x, y) = (seal(&mut v, &ks, "x"), seal(&mut v, &ks, "y"));
        set_folder(
            &mut v,
            &["prod"],
            FolderSettings {
                env: Some(BTreeMap::from([
                    ("X".to_string(), "folder".into()),
                    ("Y".to_string(), sealed(y)),
                ])),
                ..Default::default()
            },
        );
        let mut h = host("H");
        h.env = BTreeMap::from([
            ("X".to_string(), sealed(x)),
            ("Y".to_string(), "host".into()),
        ]);
        v.put_host(&folder(&["prod"]), h.clone()).unwrap();
        let env = v.resolve_host(h.id).unwrap().env;
        assert_eq!(env["X"], sealed(x));
        assert_eq!(env["Y"], EnvValue::from("host"));
    }

    #[test]
    fn copy_reseals_env_values_and_deletes_remove_them() {
        let (d, mut v) = new_vault();
        let ks = keys(&TempDir::new().unwrap());
        let mut h = host("Web");
        let hid = seal(&mut v, &ks, "host-token");
        h.env.insert("TOKEN".into(), sealed(hid));
        v.put_host(&folder(&["prod"]), h.clone()).unwrap();
        let fid = seal(&mut v, &ks, "folder-token");
        set_folder(
            &mut v,
            &["prod"],
            FolderSettings {
                env: Some(BTreeMap::from([("API_KEY".to_string(), sealed(fid))])),
                ..Default::default()
            },
        );
        v.copy_entries(&[], &[folder(&["prod"])], &folder(&["infra"]), &ks)
            .unwrap();
        let mut v = Vault::open(d.path(), None).unwrap();
        let c = at(&v, &folder(&["infra", "prod"])).pop().unwrap();
        let nh = c.env["TOKEN"].sealed_id().unwrap();
        assert_ne!(nh, hid);
        assert_eq!(v.get_secret(nh, &ks).unwrap().expose_secret(), "host-token");
        let nf = v
            .folder_settings(&folder(&["infra", "prod"]))
            .unwrap()
            .env
            .as_ref()
            .unwrap()["API_KEY"]
            .sealed_id()
            .unwrap();
        assert_ne!(nf, fid);
        assert_eq!(
            v.get_secret(nf, &ks).unwrap().expose_secret(),
            "folder-token"
        );

        v.delete_hosts(&[c.id]).unwrap();
        assert!(v.get_secret(nh, &ks).is_err());
        assert!(v.get_secret(hid, &ks).is_ok());
        v.delete_folder(&folder(&["prod"])).unwrap();
        assert!(v.get_secret(hid, &ks).is_err() && v.get_secret(fid, &ks).is_err());
        assert!(v.get_secret(nf, &ks).is_ok());
    }

    /// Duplicate (the UI's copy of one host into its own folder): a sealed variable is re-sealed, and
    /// the copy is named "<label> (copy)".
    #[test]
    fn duplicating_a_host_with_a_sealed_variable_reseals_it_beside_the_original() {
        let (d, mut v) = new_vault();
        let ks = keys(&TempDir::new().unwrap());
        let mut h = host("db");
        let sid = seal(&mut v, &ks, "pg-pass");
        h.env.insert("PGPASSWORD".into(), sealed(sid));
        v.put_host(&folder(&["prod"]), h.clone()).unwrap();
        v.copy_entries(&[h.id], &[], &folder(&["prod"]), &ks)
            .unwrap();
        let v = Vault::open(d.path(), None).unwrap();
        let c = at(&v, &folder(&["prod"]))
            .into_iter()
            .find(|x| x.id != h.id)
            .unwrap();
        assert_eq!(c.label, "db (copy)");
        let nid = c.env["PGPASSWORD"].sealed_id().unwrap();
        assert_ne!(nid, sid);
        assert_eq!(v.get_secret(nid, &ks).unwrap().expose_secret(), "pg-pass");
    }

    #[test]
    fn delete_folder_refuses_the_top_level_and_a_missing_folder() {
        let (d, mut v) = new_vault();
        v.put_host(&folder(&["prod"]), host("A")).unwrap();
        let before = commits(d.path());
        assert!(matches!(
            v.delete_folder(&FolderPath::root()),
            Err(CoreError::Conflict(_))
        ));
        assert!(matches!(
            v.delete_folder(&folder(&["nope"])),
            Err(CoreError::NotFound(_))
        ));
        assert_eq!(commits(d.path()), before);
    }
}

#[test]
fn rename_folder_renames_hosts_settings_and_tunnels_in_one_commit() {
    let (d, mut v) = new_vault();
    let a = host("A");
    v.put_host(&folder(&["infra", "prod", "db"]), a.clone())
        .unwrap();
    set_folder(&mut v, &["infra", "prod"], env_settings("K", "1"));
    let t = tunnel("metrics", None, Some(folder(&["infra", "prod", "db"])));
    v.put_tunnel(t.clone()).unwrap();
    let (n, _) = commits(d.path());
    v.rename_folder(&folder(&["infra", "prod"]), "live")
        .unwrap();
    let (n2, msg) = commits(d.path());
    assert_eq!(
        (n2, msg.as_str()),
        (n + 1, "rename: infra/prod → infra/live")
    );
    let v = Vault::open(d.path(), None).unwrap();
    assert_eq!(
        v.hosts().next().unwrap().0,
        &folder(&["infra", "live", "db"])
    );
    assert!(v.folder_settings(&folder(&["infra", "live"])).is_some());
    assert_eq!(
        v.tunnel(t.id).unwrap().folder,
        Some(folder(&["infra", "live", "db"]))
    );
}

#[test]
fn rename_folder_same_name_is_a_no_op_and_clashes_are_conflicts() {
    let (d, mut v) = new_vault();
    v.put_host(&folder(&["a"]), host("A")).unwrap();
    v.put_host(&folder(&["b"]), host("B")).unwrap();
    let before = commits(d.path());
    assert!(v.rename_folder(&folder(&["a"]), "a").unwrap().is_empty());
    for to in ["b", "B"] {
        assert!(
            matches!(
                v.rename_folder(&folder(&["a"]), to),
                Err(CoreError::Conflict(_))
            ),
            "{to}"
        );
    }
    assert!(matches!(
        v.rename_folder(&folder(&["a"]), "x/y"),
        Err(CoreError::Parse(_))
    ));
    assert!(matches!(
        v.rename_folder(&FolderPath::root(), "x"),
        Err(CoreError::Conflict(_))
    ));
    assert_eq!(commits(d.path()), before);
}

#[test]
fn rename_folder_refuses_when_a_file_under_it_did_not_load() {
    let (d, mut v) = new_vault();
    v.put_host(&folder(&["prod"]), host("A")).unwrap();
    fs::write(d.path().join("hosts/prod/bad.toml"), "not = [valid").unwrap();
    let mut v2 = Vault::open(d.path(), None).unwrap();
    let before = commits(d.path());
    match v2.rename_folder(&folder(&["prod"]), "live") {
        Err(CoreError::Conflict(m)) => assert!(m.contains("bad.toml"), "{m}"),
        r => panic!("{r:?}"),
    }
    assert_eq!(commits(d.path()), before);
    assert!(d.path().join("hosts/prod/bad.toml").exists());
    let _ = &mut v;
}

#[test]
fn rename_folder_changing_only_case_goes_through_a_temporary_name_in_one_commit() {
    let (d, mut v) = new_vault();
    let a = host("A");
    v.put_host(&folder(&["db", "x"]), a.clone()).unwrap();
    set_folder(&mut v, &["db"], env_settings("K", "1"));
    let (n, _) = commits(d.path());
    v.rename_folder(&folder(&["db"]), "DB").unwrap();
    let (n2, msg) = commits(d.path());
    assert_eq!((n2, msg.as_str()), (n + 1, "rename: db → DB"));
    let v = Vault::open(d.path(), None).unwrap();
    assert_eq!(v.hosts().next().unwrap().0, &folder(&["DB", "x"]));
    assert!(v.folder_settings(&folder(&["DB"])).is_some());
    let names: Vec<_> = fs::read_dir(d.path().join("hosts"))
        .unwrap()
        .flatten()
        .map(|e| e.file_name())
        .collect();
    assert_eq!(
        names,
        vec![std::ffi::OsString::from("DB")],
        "no temporary folder left"
    );
}

/// An old vault's folders named `aux` or `old.` (written before the new-name rules): they load, and their parent
/// can still be moved and deleted.
#[test]
fn folders_with_names_now_refused_still_load_move_and_delete() {
    let (d, mut v) = new_vault();
    v.put_host(&folder(&["p", "x"]), host("A")).unwrap();
    v.put_host(&folder(&["p", "y"]), host("B")).unwrap();
    fs::rename(d.path().join("hosts/p/x"), d.path().join("hosts/p/aux")).unwrap();
    fs::rename(d.path().join("hosts/p/y"), d.path().join("hosts/p/old.")).unwrap();
    let mut v = Vault::open(d.path(), None).unwrap();
    assert!(v.load_errors().is_empty(), "{:?}", v.load_errors());
    let mut at: Vec<_> = v.hosts().map(|(f, _)| f.clone()).collect();
    at.sort();
    assert_eq!(at, vec![folder(&["p", "aux"]), folder(&["p", "old."])]);
    // Adding a host to the existing aux folder is fine: the name is not new.
    v.put_host(&folder(&["p", "aux"]), host("C")).unwrap();
    v.move_folder(&folder(&["p"]), &folder(&["q"])).unwrap();
    assert!(d.path().join("hosts/q/p/aux").exists() && d.path().join("hosts/q/p/old.").exists());
    v.delete_folder(&folder(&["q"])).unwrap();
    assert_eq!(Vault::open(d.path(), None).unwrap().hosts().count(), 0);
}

#[test]
fn a_new_folder_or_a_rename_to_a_reserved_name_is_refused_with_why() {
    let (d, mut v) = new_vault();
    v.put_host(&folder(&["prod"]), host("A")).unwrap();
    let before = commits(d.path());
    let says = |r: Result<Vec<PathBuf>, CoreError>| match r {
        Err(CoreError::InvalidInput(m)) => {
            assert!(m.contains("\"aux\" is a name Windows reserves"), "{m}")
        }
        r => panic!("{r:?}"),
    };
    says(v.put_host(&folder(&["aux"]), host("B")));
    says(v.put_host(&folder(&["prod", "aux"]), host("B")));
    says(v.rename_folder(&folder(&["prod"]), "aux"));
    says(v.put_folder_settings(&folder(&["aux"]), env_settings("K", "1")));
    match v.rename_folder(&folder(&["prod"]), "live ") {
        Err(CoreError::InvalidInput(m)) => assert!(m.contains("space"), "{m}"),
        r => panic!("{r:?}"),
    }
    assert_eq!(commits(d.path()), before);
}

#[test]
fn delete_hosts_ignores_duplicates_and_makes_one_commit() {
    let (d, mut v) = new_vault();
    let (a, b, c) = (host("A"), host("B"), host("C"));
    for h in [&a, &b, &c] {
        v.put_host(&folder(&["prod"]), h.clone()).unwrap();
    }
    v.put_tunnel(tunnel("pg", Some(a.id), None)).unwrap();
    let (n, _) = commits(d.path());
    v.delete_hosts(&[a.id, b.id, a.id]).unwrap();
    let (n2, msg) = commits(d.path());
    assert_eq!((n2, msg.as_str()), (n + 1, "host: delete 2 hosts"));
    let v = Vault::open(d.path(), None).unwrap();
    assert_eq!(v.hosts().map(|(_, h)| h.id).collect::<Vec<_>>(), vec![c.id]);
    assert_eq!(v.tunnels().count(), 0);
}

// --- M3 Task 2: signed change-set manifests and anchors (M3-R4, M3-R5) ---

mod signed {
    use super::*;
    use hopkeel_core::change::{embed, FileHash, Manifest};
    use hopkeel_core::change::{extract, Kind, Signed, Signer};
    use hopkeel_core::crypto::KeyStore;
    use hopkeel_core::policy::{creator_of, readers_of, Device, Grant, Level, Member, Role};
    use hopkeel_core::store::ChangeId;
    use hopkeel_core::store::{GitStore, VaultStore};
    use secrecy::SecretString;
    use sha2::{Digest, Sha256};
    use std::collections::BTreeSet;
    use std::sync::Arc;

    #[test]
    fn a_recovered_personal_vault_stays_writable_across_reload() {
        let d = TempDir::new().unwrap();
        let kd = TempDir::new().unwrap();
        let (ks, rk) =
            KeyStore::create_with_work_factor(kd.path(), &SecretString::from("p"), "laptop", 1)
                .unwrap();
        let ks = Arc::new(ks);
        let mut v = Vault::create(d.path(), "personal", signer(&ks)).unwrap();
        v.anchor_if_needed(&ks.recovery_recipient())
            .unwrap()
            .unwrap();
        v.put_host(&folder(&["prod"]), host("Web")).unwrap();
        drop(v);
        // M1 recovery: new device key, same person; the members file still names the old key.
        let rec = Arc::new(
            KeyStore::recover_with_work_factor(
                kd.path(),
                rk.display(),
                &SecretString::from("n"),
                None,
                1,
            )
            .unwrap(),
        );
        let mut v = Vault::open(d.path(), signer(&rec)).unwrap();
        assert!(v
            .anchor_if_needed(&rec.recovery_recipient())
            .unwrap()
            .is_none());
        assert!(!v.read_only(), "writable right after recovery");
        v.put_host(&folder(&["prod"]), host("Db")).unwrap();
        v.rename_folder(&folder(&["prod"]), "live").unwrap();
        v.put_host(&folder(&["live"]), host("Cache")).unwrap();
        assert!(
            !v.read_only(),
            "a recovered personal vault must stay writable"
        );
    }

    fn keys() -> (TempDir, Arc<KeyStore>) {
        let d = TempDir::new().unwrap();
        let (ks, _rk) =
            KeyStore::create_with_work_factor(d.path(), &SecretString::from("p"), "laptop", 1)
                .unwrap();
        (d, Arc::new(ks))
    }

    fn signer(ks: &Arc<KeyStore>) -> Option<Arc<dyn Signer + Send + Sync>> {
        Some(ks.clone())
    }

    fn hex(b: &[u8]) -> String {
        Sha256::digest(b)
            .iter()
            .map(|x| format!("{x:02x}"))
            .collect()
    }

    fn manifest_of(v: &Vault, id: &ChangeId) -> Signed {
        extract(&v.store().unwrap().message(id).unwrap())
            .expect("commit carries a manifest")
            .unwrap()
    }

    /// An M2-style vault (no signer) with a host, then reopened with the device's signer.
    fn m2_vault_reopened() -> (TempDir, TempDir, Arc<KeyStore>, Vault, Host) {
        let d = TempDir::new().unwrap();
        let h = host("Web");
        let mut v = Vault::create(d.path(), "personal", None).unwrap();
        v.put_host(&folder(&["prod"]), h.clone()).unwrap();
        v.put_identity(identity("Me")).unwrap();
        let (kd, ks) = keys();
        let v = Vault::open(d.path(), signer(&ks)).unwrap();
        (d, kd, ks, v, h)
    }

    #[test]
    fn every_vault_commit_has_a_manifest_listing_exactly_its_paths_with_sha256() {
        let (_d, _kd, ks, mut v, h) = m2_vault_reopened();
        let anchor = v
            .anchor_if_needed(&ks.recovery_recipient())
            .unwrap()
            .unwrap();
        v.put_host(&folder(&["staging"]), host("Db")).unwrap();
        v.move_host(h.id, &folder(&["live"])).unwrap();
        v.delete_host(h.id).unwrap();
        v.batch(
            |_| "two at once".to_string(),
            |v| {
                v.put_identity(identity("A"))?;
                v.put_identity(identity("B"))
            },
        )
        .unwrap();
        let s = v.store().unwrap();
        let head = s.head().unwrap().unwrap();
        let after = s.range(Some(&anchor), &head).unwrap();
        assert_eq!(after.len(), 4);
        for id in &after {
            let signed = manifest_of(&v, id);
            signed.verify_signature(&ks.signing_public_key()).unwrap();
            let m = &signed.manifest;
            assert_eq!(m.kind, Kind::Change);
            assert_eq!(m.format, 1);
            assert_eq!(
                (m.vault, m.person, m.device),
                (v.id(), ks.person(), ks.device_id())
            );
            let parents: Vec<String> = s.parents(id).unwrap().into_iter().map(|p| p.0).collect();
            assert_eq!(m.parents, parents);
            assert!(s
                .message(id)
                .unwrap()
                .starts_with(&format!("{}\n\n", m.summary)));
            let listed: BTreeSet<&str> = m.files.iter().map(|f| f.path.as_str()).collect();
            let parent = s.parents(id).unwrap().pop();
            let changed: BTreeSet<String> = s
                .changed_paths(parent.as_ref(), id)
                .unwrap()
                .into_iter()
                .collect();
            assert_eq!(
                listed,
                changed.iter().map(String::as_str).collect(),
                "{}",
                m.summary
            );
            for f in &m.files {
                let want = s.read_at(id, &f.path).unwrap().map(|b| hex(&b));
                assert_eq!(f.sha256, want, "{}", f.path);
            }
        }
        // The delete commit lists the removed file with no sha256.
        let del = manifest_of(&v, &after[2]);
        assert!(del.manifest.files.iter().any(|f| f.sha256.is_none()));
        assert_eq!(
            manifest_of(&v, &after[3]).manifest.files.len(),
            2,
            "batch: one manifest"
        );
    }

    #[test]
    fn anchor_lists_every_file_and_writes_self_admin_member() {
        let (d, _kd, ks, mut v, _h) = m2_vault_reopened();
        let before = v.store().unwrap().head().unwrap().unwrap();
        let a = v
            .anchor_if_needed(&ks.recovery_recipient())
            .unwrap()
            .unwrap();
        let s = v.store().unwrap();
        assert_eq!(s.parents(&a).unwrap(), vec![before.clone()]);
        let signed = manifest_of(&v, &a);
        signed.verify_signature(&ks.signing_public_key()).unwrap();
        let m = &signed.manifest;
        assert_eq!(m.kind, Kind::Anchor);
        assert_eq!(m.parents, vec![before.0.clone()]);
        let mut all = s.list_at(&a).unwrap();
        all.sort();
        let listed: Vec<&str> = m.files.iter().map(|f| f.path.as_str()).collect();
        assert_eq!(listed, all.iter().map(String::as_str).collect::<Vec<_>>());
        for f in &m.files {
            assert_eq!(
                f.sha256,
                Some(hex(&s.read_at(&a, &f.path).unwrap().unwrap()))
            );
        }
        let rel = format!(".hopkeel/members/{}.toml", ks.person());
        assert!(all.contains(&rel), "{all:?}");
        let member: toml::Table = fs::read_to_string(d.path().join(&rel))
            .unwrap()
            .parse()
            .unwrap();
        assert_eq!(
            member["id"].as_str(),
            Some(ks.person().to_string().as_str())
        );
        assert_eq!(member["role"].as_str(), Some("admin"));
        assert_eq!(
            member["recovery"].as_str(),
            Some(ks.recovery_recipient().to_string().as_str())
        );
        let dev = &member["device"].as_array().unwrap()[0];
        assert_eq!(
            dev["id"].as_str(),
            Some(ks.device_id().to_string().as_str())
        );
        assert_eq!(
            dev["ssh"].as_str(),
            Some(ks.signing_public_key().to_openssh().unwrap().as_str())
        );
        // The typed member: named after the device, with the device's age recipient.
        assert_eq!(member["name"].as_str(), Some("laptop"));
        assert_eq!(dev["name"].as_str(), Some("laptop"));
        assert_eq!(
            dev["age"].as_str(),
            Some(ks.device_recipient().to_string().as_str())
        );
        let (who, device) = v
            .policy()
            .device_by_key(&ks.signing_public_key())
            .expect("the anchoring device is in the policy");
        assert_eq!(
            (who.id, who.role, device.id),
            (ks.person(), Role::Admin, ks.device_id())
        );
        // No commit before the anchor carries a manifest: it is genesis.
        for c in s.range(None, &before).unwrap() {
            assert!(extract(&s.message(&c).unwrap()).is_none());
        }
    }

    #[test]
    fn anchor_runs_once() {
        let (d, _kd, ks, mut v, _h) = m2_vault_reopened();
        assert!(v
            .anchor_if_needed(&ks.recovery_recipient())
            .unwrap()
            .is_some());
        assert_eq!(v.anchor_if_needed(&ks.recovery_recipient()).unwrap(), None);
        v.put_host(&folder(&[]), host("X")).unwrap();
        let mut v = Vault::open(d.path(), signer(&ks)).unwrap();
        assert_eq!(v.anchor_if_needed(&ks.recovery_recipient()).unwrap(), None);
        // Even after an unsigned commit on top (a vault opened without a signer).
        let mut plain = Vault::open(d.path(), None).unwrap();
        plain.put_host(&folder(&[]), host("Y")).unwrap();
        assert_eq!(v.anchor_if_needed(&ks.recovery_recipient()).unwrap(), None);
        // No signer: nothing to anchor with.
        assert_eq!(
            plain.anchor_if_needed(&ks.recovery_recipient()).unwrap(),
            None
        );
        let anchors = {
            let s = v.store().unwrap();
            let head = s.head().unwrap().unwrap();
            s.range(None, &head)
                .unwrap()
                .iter()
                .filter_map(|c| extract(&s.message(c).unwrap()))
                .filter(|m| m.as_ref().unwrap().manifest.kind == Kind::Anchor)
                .count()
        };
        assert_eq!(anchors, 1);
    }

    #[test]
    fn manifest_lists_only_paths_the_commit_really_changes() {
        let (_d, _kd, ks, mut v, h) = m2_vault_reopened();
        v.anchor_if_needed(&ks.recovery_recipient())
            .unwrap()
            .unwrap();
        let same = v.host(h.id).unwrap().clone();
        let to = [ks.device_recipient()];
        v.batch(
            |_| "mixed".to_string(),
            |v| {
                v.put_identity(identity("New"))?;
                // Rewritten with identical bytes: requested, but not changed.
                v.put_host(&folder(&["prod"]), same.clone())?;
                // Created then removed inside the batch: in neither tree.
                let (sid, _) = v.put_secret(SecretString::from("x"), &to)?;
                v.delete_secret(sid)
            },
        )
        .unwrap();
        let s = v.store().unwrap();
        let head = s.head().unwrap().unwrap();
        let parent = s.parents(&head).unwrap().remove(0);
        let mut changed = s.changed_paths(Some(&parent), &head).unwrap();
        changed.sort();
        let listed: Vec<String> = manifest_of(&v, &head)
            .manifest
            .files
            .iter()
            .map(|f| f.path.clone())
            .collect();
        assert_eq!(listed, changed);
        assert_eq!(listed, vec!["identities/new.toml".to_string()]);
    }

    #[test]
    fn anchor_failure_is_reported_and_leaves_no_stray_member_file() {
        let (d, _kd, ks, _v, _h) = m2_vault_reopened();
        // A held index lock makes the anchor commit fail after the members file is written.
        let lock = d.path().join(".git/index.lock");
        fs::write(&lock, "").unwrap();
        let mut v = Vault::open(d.path(), signer(&ks)).unwrap();
        let before = v.store().unwrap().head().unwrap();
        let err = v.anchor_or_report(&ks.recovery_recipient());
        assert!(err.is_some());
        let errs = v.load_errors();
        assert_eq!(errs.len(), 1, "{errs:?}");
        assert!(errs[0].reason.contains("anchor"), "{errs:?}");
        assert_eq!(v.store().unwrap().head().unwrap(), before, "no commit");
        assert!(!d
            .path()
            .join(".hopkeel/members")
            .join(format!("{}.toml", ks.person()))
            .exists());
        // Retried at the next open, once the cause is gone.
        fs::remove_file(&lock).unwrap();
        let mut v = Vault::open(d.path(), signer(&ks)).unwrap();
        assert!(v.anchor_or_report(&ks.recovery_recipient()).is_none());
        assert!(v.load_errors().is_empty());
        assert_ne!(v.store().unwrap().head().unwrap(), before);
    }

    #[test]
    fn new_vault_with_signer_has_a_plain_genesis_then_an_anchor() {
        let d = TempDir::new().unwrap();
        let (_kd, ks) = keys();
        let mut v = Vault::create(d.path(), "team", signer(&ks)).unwrap();
        let first = v.store().unwrap().head().unwrap().unwrap();
        assert!(extract(&v.store().unwrap().message(&first).unwrap()).is_none());
        let a = v
            .anchor_if_needed(&ks.recovery_recipient())
            .unwrap()
            .unwrap();
        assert_eq!(manifest_of(&v, &a).manifest.kind, Kind::Anchor);
    }

    #[test]
    fn m2_loader_ignores_members_and_access() {
        let (d, _kd, ks, mut v, _h) = m2_vault_reopened();
        let before: Vec<_> = v.hosts().map(|(f, x)| (f.clone(), x.clone())).collect();
        v.anchor_if_needed(&ks.recovery_recipient())
            .unwrap()
            .unwrap();
        fs::write(
            d.path().join(".hopkeel/access.toml"),
            format!(
                "[[grant]]\nperson = \"{}\"\narea = \"prod/\"\nlevel = \"viewer\"\n",
                EntityId::new()
            ),
        )
        .unwrap();
        let v2 = Vault::open(d.path(), None).unwrap();
        assert!(v2.load_errors().is_empty(), "{:?}", v2.load_errors());
        let hosts: Vec<_> = v2.hosts().map(|(f, x)| (f.clone(), x.clone())).collect();
        assert_eq!(hosts, before);
        assert_eq!(hosts.len(), 1);
        assert_eq!(v2.identities().count(), 1);
    }

    #[test]
    fn git_commit_carries_ssh_gpgsig_verifiable_with_device_key() {
        let (d, _kd, ks, mut v, _h) = m2_vault_reopened();
        let a = v
            .anchor_if_needed(&ks.recovery_recipient())
            .unwrap()
            .unwrap();
        v.put_host(&folder(&[]), host("Z")).unwrap();
        let head = v.store().unwrap().head().unwrap().unwrap();
        let repo = git2::Repository::open(d.path()).unwrap();
        let work = TempDir::new().unwrap();
        let allowed = work.path().join("allowed");
        fs::write(
            &allowed,
            format!(
                "dev@hopkeel {}\n",
                ks.signing_public_key().to_openssh().unwrap()
            ),
        )
        .unwrap();
        for id in [&a, &head] {
            let (sig, data) = repo
                .extract_signature(&git2::Oid::from_str(&id.0).unwrap(), None)
                .unwrap();
            let sig_path = work.path().join("sig");
            fs::write(&sig_path, &*sig).unwrap();
            let verify = |ns: &str| {
                let mut c = std::process::Command::new("ssh-keygen")
                    .args(["-Y", "verify", "-f"])
                    .arg(&allowed)
                    .args(["-I", "dev@hopkeel", "-n", ns, "-s"])
                    .arg(&sig_path)
                    .stdin(std::process::Stdio::piped())
                    .stdout(std::process::Stdio::piped())
                    .stderr(std::process::Stdio::piped())
                    .spawn()
                    .expect("ssh-keygen is required for this test (S8)");
                use std::io::Write as _;
                c.stdin.take().unwrap().write_all(&data).unwrap();
                c.wait_with_output().unwrap()
            };
            let ok = verify("git");
            assert!(
                ok.status.success(),
                "{}",
                String::from_utf8_lossy(&ok.stderr)
            );
            assert!(
                !verify("hopkeel-change").status.success(),
                "namespace is git"
            );
        }
        // The unsigned history before the anchor stays unsigned.
        let first = v.store().unwrap().range(None, &a).unwrap()[0].clone();
        assert!(repo
            .extract_signature(&git2::Oid::from_str(&first.0).unwrap(), None)
            .is_err());
    }

    #[test]
    fn provisional_member_file_still_loads() {
        // The shape Task 2's first anchor wrote: no names, no age key.
        let (d, _kd, ks, _v, _h) = m2_vault_reopened();
        let rel = format!(".hopkeel/members/{}.toml", ks.person());
        fs::create_dir_all(d.path().join(".hopkeel/members")).unwrap();
        fs::write(
            d.path().join(&rel),
            format!(
                "id = \"{}\"\nrole = \"admin\"\nrecovery = \"{}\"\n\n[[device]]\nid = \"{}\"\nssh = \"{}\"\nadded = 1\nadded_by = \"{}\"\n",
                ks.person(),
                ks.recovery_recipient(),
                ks.device_id(),
                ks.signing_public_key().to_openssh().unwrap(),
                ks.device_id()
            ),
        )
        .unwrap();
        let v = Vault::open(d.path(), signer(&ks)).unwrap();
        assert!(v.load_errors().is_empty(), "{:?}", v.load_errors());
        let m = v.policy().member(ks.person()).unwrap();
        assert_eq!((m.role, m.name.as_str()), (Role::Admin, ""));
        assert_eq!(m.devices[0].age, "");
    }

    #[test]
    fn bad_member_file_is_a_load_error_not_a_failure() {
        let (d, _kd, ks, mut v, _h) = m2_vault_reopened();
        v.anchor_if_needed(&ks.recovery_recipient())
            .unwrap()
            .unwrap();
        fs::write(d.path().join(".hopkeel/members/broken.toml"), "id = [").unwrap();
        fs::write(d.path().join(".hopkeel/access.toml"), "nonsense = 1\n").unwrap();
        let v = Vault::open(d.path(), signer(&ks)).unwrap();
        let bad: BTreeSet<_> = v.load_errors().iter().map(|e| e.path.clone()).collect();
        assert_eq!(
            bad,
            BTreeSet::from([
                PathBuf::from(".hopkeel/members/broken.toml"),
                PathBuf::from(".hopkeel/access.toml")
            ])
        );
        assert!(v.policy().member(ks.person()).is_some());
        assert!(v.policy().grants.is_empty());
        assert_eq!(v.hosts().count(), 1);
    }

    #[test]
    fn put_members_and_access_are_typed_commits() {
        let (d, _kd, ks, mut v, _h) = m2_vault_reopened();
        v.anchor_if_needed(&ks.recovery_recipient())
            .unwrap()
            .unwrap();
        let mut bob = v.policy().member(ks.person()).unwrap().clone();
        bob.id = EntityId::new();
        bob.slug = "bob".into();
        bob.name = "Bob".into();
        bob.role = Role::Member;
        bob.devices.clear();
        v.put_members(&bob).unwrap();
        let grants = vec![Grant {
            person: bob.id,
            area: "prod/".into(),
            level: Level::Editor,
        }];
        v.put_access(&grants).unwrap();
        assert_eq!(v.policy().level(bob.id, "prod/databases/"), Level::Editor);
        let s = v.store().unwrap();
        let head = s.head().unwrap().unwrap();
        assert!(s
            .message(&head)
            .unwrap()
            .starts_with("access: update grants"));
        let back = Vault::open(d.path(), None).unwrap();
        assert_eq!(back.policy(), v.policy());
        assert_eq!(back.policy().member(bob.id), Some(&bob));
        assert_eq!(back.policy().grants, grants);
        let bad = Member {
            slug: "../x".into(),
            ..bob
        };
        assert!(v.put_members(&bad).is_err());
    }

    #[test]
    fn creator_of_names_who_added_a_secret() {
        let (_d, _kd, ks, mut v, _h) = m2_vault_reopened();
        v.anchor_if_needed(&ks.recovery_recipient())
            .unwrap()
            .unwrap();
        let (id, _) = v
            .put_secret(SecretString::from("x"), &[ks.device_recipient()])
            .unwrap();
        let path = format!("secrets/{id}.age");
        let s = v.store().unwrap();
        let head = s.head().unwrap().unwrap();
        let creator = creator_of(v.policy(), s, &head, &path).unwrap();
        assert_eq!(creator, Some(ks.person()));
        // Nothing references it: the creator (also the only admin) gets it, device and recovery.
        let got: BTreeSet<String> = readers_of(v.policy(), id, &v, creator)
            .unwrap()
            .iter()
            .map(ToString::to_string)
            .collect();
        let want = BTreeSet::from([
            ks.device_recipient().to_string(),
            ks.recovery_recipient().to_string(),
        ]);
        assert_eq!(got, want);
        // At the same change through the store's tree, too.
        assert_eq!(
            readers_of(v.policy(), id, &(s, &head), None).unwrap().len(),
            2
        );
        // A path no change added has no creator.
        assert_eq!(
            creator_of(v.policy(), s, &head, "secrets/none.age").unwrap(),
            None
        );

        // An unsigned merge whose first parent lacks the secret (a pull) is not its creator.
        let repo = git2::Repository::open(_d.path()).unwrap();
        let added = repo
            .find_commit(git2::Oid::from_str(&head.0).unwrap())
            .unwrap();
        let before = added.parent(0).unwrap();
        let sig = git2::Signature::now("t", "t@t").unwrap();
        let merge = repo
            .commit(
                None,
                &sig,
                &sig,
                "merge",
                &added.tree().unwrap(),
                &[&before, &added],
            )
            .unwrap();
        let merge = ChangeId(merge.to_string());
        assert_eq!(
            creator_of(v.policy(), s, &merge, &path).unwrap(),
            Some(ks.person())
        );
    }

    /// Commit `path` as it is on disk, with a manifest signed by `who`; `tamper` edits the
    /// manifest before it is signed.
    fn signed_commit(
        store: &mut GitStore,
        root: &Path,
        vault: EntityId,
        who: &KeyStore,
        path: &str,
        tamper: fn(&mut Manifest),
    ) -> ChangeId {
        let parents = store.head().unwrap().into_iter().map(|c| c.0).collect();
        let sha = fs::read(root.join(path)).ok().map(|b| hex(&b));
        let msg = signed_message(vault, who, parents, path, sha, tamper);
        store.commit(&[PathBuf::from(path)], &msg, None).unwrap()
    }

    /// A commit message whose manifest, signed by `who`, lists `path` with `sha256`.
    fn signed_message(
        vault: EntityId,
        who: &KeyStore,
        parents: Vec<String>,
        path: &str,
        sha256: Option<String>,
        tamper: fn(&mut Manifest),
    ) -> String {
        let mut m = Manifest {
            format: 1,
            kind: Kind::Change,
            vault,
            person: who.person(),
            device: who.device_id(),
            time: 1,
            summary: "s".into(),
            parents,
            files: vec![FileHash {
                path: path.into(),
                sha256,
            }],
            endorses: None,
        };
        tamper(&mut m);
        embed("s", &Signed::sign(m, who).unwrap())
    }

    #[test]
    fn creator_is_the_one_earliest_adder_signed_and_bound() {
        let d = TempDir::new().unwrap();
        let (_k1, alice) = keys();
        let (_k2, mallory) = keys();
        let mut v = Vault::create(d.path(), "team", signer(&alice)).unwrap();
        v.anchor_if_needed(&alice.recovery_recipient())
            .unwrap()
            .unwrap();
        v.put_members(&Member {
            id: mallory.person(),
            slug: "mallory".into(),
            name: "Mallory".into(),
            role: Role::Member,
            recovery: mallory.recovery_recipient().to_string(),
            devices: vec![Device {
                id: mallory.device_id(),
                name: "m".into(),
                age: mallory.device_recipient().to_string(),
                ssh: mallory.signing_public_key().to_openssh().unwrap(),
                added: 1,
                added_by: None,
            }],
        })
        .unwrap();
        let (id, _) = v
            .put_secret(SecretString::from("x"), &[alice.device_recipient()])
            .unwrap();
        let (policy, vid) = (v.policy().clone(), v.id());
        let alices = v.store().unwrap().head().unwrap().unwrap();
        let alices_message = v.store().unwrap().message(&alices).unwrap();
        drop(v);
        let mut store = GitStore::open(d.path()).unwrap();

        // Mallory deletes Alice's unreferenced secret and re-adds the same ciphertext.
        let path = format!("secrets/{id}.age");
        let bytes = fs::read(d.path().join(&path)).unwrap();
        fs::remove_file(d.path().join(&path)).unwrap();
        signed_commit(&mut store, d.path(), vid, &mallory, &path, |_| {});
        fs::write(d.path().join(&path), &bytes).unwrap();
        let head = signed_commit(&mut store, d.path(), vid, &mallory, &path, |_| {});
        assert_eq!(
            creator_of(&policy, &store, &head, &path).unwrap(),
            Some(alice.person())
        );

        // Manifests not bound to their commit are not attributed: wrong parents, wrong hash,
        // or Alice's manifest copied onto another commit.
        let tampers: [fn(&mut Manifest); 2] = [
            |m| m.parents.clear(),
            |m| m.files[0].sha256 = Some("00".repeat(32)),
        ];
        for tamper in tampers {
            let p = format!("secrets/{}.age", EntityId::new());
            fs::write(d.path().join(&p), b"y").unwrap();
            let head = signed_commit(&mut store, d.path(), vid, &alice, &p, tamper);
            assert_eq!(creator_of(&policy, &store, &head, &p).unwrap(), None);
        }
        let p = format!("secrets/{}.age", EntityId::new());
        fs::write(d.path().join(&p), b"z").unwrap();
        let head = store
            .commit(&[PathBuf::from(&p)], &alices_message, None)
            .unwrap();
        assert_eq!(creator_of(&policy, &store, &head, &p).unwrap(), None);

        // A manifest that does not parse is an error, not silence.
        let p = format!("secrets/{}.age", EntityId::new());
        fs::write(d.path().join(&p), b"w").unwrap();
        let head = store
            .commit(
                &[PathBuf::from(&p)],
                "x\n\n-----BEGIN HOPKEEL CHANGE-----\nnot toml [\n-----END HOPKEEL CHANGE-----\n",
                None,
            )
            .unwrap();
        assert!(creator_of(&policy, &store, &head, &p).is_err());

        // A fork: Alice and Mallory each add the same file on a branch of their own, both
        // signed and bound. Neither is earlier than the other: unknown, whatever the order.
        let repo = git2::Repository::open(d.path()).unwrap();
        let base = store.head().unwrap().unwrap();
        let f = format!("secrets/{}.age", EntityId::new());
        fs::write(d.path().join(&f), b"f").unwrap();
        let x = signed_commit(&mut store, d.path(), vid, &alice, &f, |_| {});
        let xc = repo
            .find_commit(git2::Oid::from_str(&x.0).unwrap())
            .unwrap();
        let basec = repo
            .find_commit(git2::Oid::from_str(&base.0).unwrap())
            .unwrap();
        let sig = git2::Signature::now("t", "t@t").unwrap();
        let msg = signed_message(
            vid,
            &mallory,
            vec![base.0.clone()],
            &f,
            Some(hex(b"f")),
            |_| {},
        );
        let y = repo
            .commit(None, &sig, &sig, &msg, &xc.tree().unwrap(), &[&basec])
            .unwrap();
        let yc = repo.find_commit(y).unwrap();
        for parents in [[&xc, &yc], [&yc, &xc]] {
            let m = repo
                .commit(None, &sig, &sig, "merge", &xc.tree().unwrap(), &parents)
                .unwrap();
            let m = ChangeId(m.to_string());
            assert_eq!(creator_of(&policy, &store, &m, &f).unwrap(), None);
        }

        // An unsigned first add, then a signed re-add: the earliest adder is unsigned, so
        // unknown (admins only), not the re-adder.
        let g = format!("secrets/{}.age", EntityId::new());
        fs::write(d.path().join(&g), b"g").unwrap();
        store
            .commit(&[PathBuf::from(&g)], "plain add", None)
            .unwrap();
        fs::remove_file(d.path().join(&g)).unwrap();
        store
            .commit(&[PathBuf::from(&g)], "plain delete", None)
            .unwrap();
        fs::write(d.path().join(&g), b"g").unwrap();
        let head = signed_commit(&mut store, d.path(), vid, &alice, &g, |_| {});
        assert_eq!(creator_of(&policy, &store, &head, &g).unwrap(), None);
    }
}

// M3-R12: ids are unique across open vaults.
#[test]
fn refuse_taken_ids_drops_a_duplicate_and_never_shadows() {
    let (_da, mut a) = new_vault();
    let (db, mut b) = new_vault();
    let h = host("mine");
    a.put_host(&FolderPath::root(), h.clone()).unwrap();
    b.put_host(&FolderPath::root(), h.clone()).unwrap();
    let other = host("other");
    b.put_host(&FolderPath::root(), other.clone()).unwrap();
    drop(b);
    let mut b = Vault::open(db.path(), None).unwrap();
    assert!(b.host(h.id).is_some());
    b.refuse_taken_ids(&[&a]);
    assert!(
        b.host(h.id).is_none(),
        "the later vault's copy is not loaded"
    );
    assert!(b.host(other.id).is_some(), "other entities stay");
    assert!(a.host(h.id).is_some());
    let reason = &b.load_errors().last().unwrap().reason;
    assert_eq!(
        reason,
        &format!("mine: id already used by {} ({})", a.name(), a.id())
    );
}

#[test]
fn find_unique_reports_conflict_on_two_vaults() {
    use hopkeel_core::vault::find_unique;
    let (_da, mut a) = new_vault();
    let (_db, mut b) = new_vault();
    let h = host("mine");
    a.put_host(&FolderPath::root(), h.clone()).unwrap();
    let one = find_unique([&a, &b], |v| v.host(h.id)).unwrap();
    assert_eq!(one.unwrap().0, a.id());
    b.put_host(&FolderPath::root(), h.clone()).unwrap();
    assert!(matches!(
        find_unique([&a, &b], |v| v.host(h.id)),
        Err(CoreError::Conflict(_))
    ));
}

fn reopen(d: &TempDir) -> Vault {
    Vault::open(d.path(), None).unwrap()
}

#[test]
fn refusal_survives_a_reload() {
    let (_da, mut a) = new_vault();
    let (db, mut b) = new_vault();
    let h = host("mine");
    a.put_host(&FolderPath::root(), h.clone()).unwrap();
    b.put_host(&FolderPath::root(), h.clone()).unwrap();
    b.put_host(&folder(&["other"]), host("o")).unwrap();
    drop(b);
    let mut b = reopen(&db);
    b.refuse_taken_ids(&[&a]);
    // A rename reloads every store from disk, as a sync does.
    b.rename_folder(&folder(&["other"]), "renamed").unwrap();
    assert!(b.host(h.id).is_none(), "the duplicate is not re-admitted");
    let n = b
        .load_errors()
        .iter()
        .filter(|e| e.reason.starts_with("mine: id already used by"))
        .count();
    assert_eq!(n, 1, "its load error is still listed, once");
}

#[test]
fn a_reference_into_another_vault_is_a_load_error() {
    let (_da, mut a) = new_vault();
    let (db, mut b) = new_vault();
    let i = identity("ops");
    a.put_identity(i.clone()).unwrap();
    let mut h = host("web");
    h.identity = Some(i.id);
    b.put_host(&FolderPath::root(), h.clone()).unwrap();
    drop(b);
    let b = reopen(&db);
    let want = format!("web: refers to identity {} not in this vault", i.id);
    assert!(
        b.load_errors().iter().any(|e| e.reason == want),
        "{:?}",
        b.load_errors()
    );
}

#[test]
fn a_reference_to_a_refused_duplicate_is_a_load_error() {
    let (_da, mut a) = new_vault();
    let (db, mut b) = new_vault();
    let i = identity("ops");
    a.put_identity(i.clone()).unwrap();
    b.put_identity(i.clone()).unwrap();
    let mut h = host("web");
    h.identity = Some(i.id);
    b.put_host(&FolderPath::root(), h).unwrap();
    drop(b);
    let mut b = reopen(&db);
    assert!(!b
        .load_errors()
        .iter()
        .any(|e| e.reason.contains(" refers to ")));
    b.refuse_taken_ids(&[&a]);
    assert!(b.identity(i.id).is_none());
    let want = format!("web: refers to identity {} not in this vault", i.id);
    assert!(b.load_errors().iter().any(|e| e.reason == want));
    // Idempotent: asking again does not list it twice.
    b.refuse_taken_ids(&[&a]);
    assert_eq!(
        b.load_errors().iter().filter(|e| e.reason == want).count(),
        1
    );
}

#[test]
fn an_id_reused_across_kinds_is_refused() {
    let (_da, mut a) = new_vault();
    let (db, mut b) = new_vault();
    let h = host("mine");
    a.put_host(&FolderPath::root(), h.clone()).unwrap();
    b.put_snippet(Snippet {
        id: h.id,
        slug: String::new(),
        label: "sneaky".into(),
        body: "x".into(),
    })
    .unwrap();
    drop(b);
    let mut b = reopen(&db);
    b.refuse_taken_ids(&[&a]);
    assert!(b.snippet(h.id).is_none());
    assert!(b
        .load_errors()
        .iter()
        .any(|e| e.reason.starts_with("sneaky: id already used by")));
}

/// Run on connect (Task 20 review F3): a snippet and None at one level contradict each other; a
/// put keeps None. A clean field merge can still produce both (two members, two keys), and then
/// None wins too, so nothing is typed while the editor says None.
#[test]
fn run_on_connect_snippet_and_none_together_mean_none() {
    let (d, mut v) = new_vault();
    let snip = Snippet {
        id: EntityId::new(),
        slug: String::new(),
        label: "Load env".into(),
        body: "source env\n".into(),
    };
    v.put_snippet(snip.clone()).unwrap();
    let mut both = host("both");
    both.startup_snippet = Some(snip.id);
    both.no_startup_snippet = true;
    v.put_host(&folder(&["gpu"]), both.clone()).unwrap();
    assert_eq!(v.host(both.id).unwrap().startup_snippet, None);
    let both_folder = FolderSettings {
        startup_snippet: Some(snip.id),
        no_startup_snippet: true,
        ..Default::default()
    };
    v.put_folder_settings(&folder(&["gpu"]), both_folder)
        .unwrap();
    let f = v.folder_settings(&folder(&["gpu"])).unwrap();
    assert!(f.startup_snippet.is_none() && f.no_startup_snippet);

    let h = host("web");
    v.put_host(&folder(&["gpu"]), h.clone()).unwrap();
    let file = d.path().join("hosts/gpu/_folder.toml");
    let base = b"".to_vec();
    let mine = toml::to_string(&FolderSettings {
        startup_snippet: Some(snip.id),
        ..Default::default()
    })
    .unwrap();
    let theirs = toml::to_string(&FolderSettings {
        no_startup_snippet: true,
        ..Default::default()
    })
    .unwrap();
    let hopkeel_core::merge::Merged::Clean(Some(merged)) = hopkeel_core::merge::merge3(
        "hosts/gpu/_folder.toml",
        Some(&base),
        Some(mine.as_bytes()),
        Some(theirs.as_bytes()),
    ) else {
        panic!("the two keys merge cleanly");
    };
    fs::write(&file, &merged).unwrap();
    let v = Vault::open(d.path(), None).unwrap();
    let f = v.folder_settings(&folder(&["gpu"])).unwrap();
    assert!(f.startup_snippet.is_some() && f.no_startup_snippet, "{f:?}");
    assert_eq!(v.resolve_host(h.id).unwrap().startup_snippet, None);
}

/// Blame for "Set by" is capped: past the step limit it names no change at all.
#[test]
fn blame_past_its_step_limit_names_no_one() {
    let (_d, mut v) = new_vault();
    let s = Snippet {
        id: EntityId::new(),
        slug: String::new(),
        label: "Env".into(),
        body: "source env\n".into(),
    };
    v.put_snippet(s.clone()).unwrap();
    let set = v.store().unwrap().head().unwrap().unwrap();
    // Three later changes elsewhere keep the body.
    for n in 0..3 {
        v.put_host(&FolderPath::root(), host(&format!("h{n}")))
            .unwrap();
    }
    let path = v
        .snippet_path(s.id)
        .unwrap()
        .to_string_lossy()
        .replace('\\', "/");
    let store = v.store().unwrap();
    let head = store.head().unwrap().unwrap();
    assert_eq!(
        store
            .last_change_setting(&head, &path, "body", 100)
            .unwrap(),
        Some(set)
    );
    assert_eq!(
        store.last_change_setting(&head, &path, "body", 2).unwrap(),
        None
    );
}

// --- M3 Task 10a: opening clones, team folder names, the team-vault list ---

mod team_open {
    use super::*;
    use hopkeel_core::change::Signer;
    use hopkeel_core::crypto::KeyStore;
    use hopkeel_core::policy::{Device, Member, Role};
    use hopkeel_core::vault::TeamListing;
    use hopkeel_core::CoreError;
    use secrecy::SecretString;
    use std::sync::Arc;

    fn keys(name: &str) -> (TempDir, Arc<KeyStore>) {
        let d = TempDir::new().unwrap();
        let (ks, _rk) =
            KeyStore::create_with_work_factor(d.path(), &SecretString::from("p"), name, 1).unwrap();
        (d, Arc::new(ks))
    }

    fn member_of(ks: &KeyStore, by: &KeyStore) -> Member {
        Member {
            id: ks.person(),
            slug: ks.person().to_string(),
            name: ks.device_name().to_owned(),
            role: Role::Member,
            recovery: ks.recovery_recipient().to_string(),
            devices: vec![Device {
                id: ks.device(),
                name: ks.device_name().to_owned(),
                age: ks.age_recipient().to_string(),
                ssh: ks.public_key().to_openssh().unwrap(),
                added: 1,
                added_by: Some(by.device()),
            }],
        }
    }

    /// A team vault by `admin` that adds `marco` as a member: (dir, head before, head after).
    fn with_marco(
        admin: &Arc<KeyStore>,
        marco: &KeyStore,
    ) -> (
        TempDir,
        hopkeel_core::store::ChangeId,
        hopkeel_core::store::ChangeId,
    ) {
        let d = TempDir::new().unwrap();
        let mut v =
            Vault::create_team(d.path(), "team", admin.clone(), &admin.recovery_recipient())
                .unwrap();
        let before = v.store().unwrap().head().unwrap().unwrap();
        v.put_members(&member_of(marco, admin)).unwrap();
        let after = v.store().unwrap().head().unwrap().unwrap();
        (d, before, after)
    }

    #[test]
    fn open_clone_checks_membership_at_the_trusted_head() {
        let (_ka, admin) = keys("admin");
        let (_km, marco) = keys("marco");
        let (d, before, after) = with_marco(&admin, &marco);
        // The working tree lists marco, but the trusted head does not (he was removed, or the
        // change adding him is not trusted): read-only, after a restart too.
        let (v, err) = Vault::open_clone(d.path(), Some(marco.clone()), Some(&before)).unwrap();
        assert!(matches!(err, Some(CoreError::NotAMember)), "{err:?}");
        assert!(v.read_only());
        let (v, err) = Vault::open_clone(d.path(), Some(marco.clone()), Some(&after)).unwrap();
        assert!(err.is_none(), "{err:?}");
        assert!(!v.read_only());
    }

    #[test]
    fn a_non_admin_cannot_start_a_non_ascii_folder_in_a_team_vault() {
        let (_ka, admin) = keys("admin");
        let (_km, marco) = keys("marco");
        let (d, _, after) = with_marco(&admin, &marco);
        let (v, _) = Vault::open_clone(d.path(), Some(marco.clone()), Some(&after)).unwrap();
        let e = v.check_new_folder(&folder(&["prod", "café"])).unwrap_err();
        assert!(matches!(e, CoreError::InvalidInput(_)), "{e:?}");
        assert!(e.to_string().contains("ASCII"), "{e}");
        assert!(v.check_new_folder(&folder(&["prod", "cafe"])).is_ok());
        // An admin may (the write rule lets admins through); personal vaults are not affected.
        let (v, _) = Vault::open_clone(d.path(), Some(admin.clone()), Some(&after)).unwrap();
        assert!(v.check_new_folder(&folder(&["prod", "café"])).is_ok());
        let (_dp, p) = new_vault();
        assert!(p.check_new_folder(&folder(&["café"])).is_ok());
    }

    #[test]
    fn a_non_admin_cannot_move_rename_or_copy_a_non_ascii_folder_anew() {
        let (_ka, admin) = keys("admin");
        let (_km, marco) = keys("marco");
        let (d, _, _) = with_marco(&admin, &marco);
        // The admin may make prod/café; it already exists, so it stays editable for marco.
        let (mut v, _) = Vault::open_clone(d.path(), Some(admin.clone()), None).unwrap();
        v.put_host(&folder(&["prod", "café"]), host("Db")).unwrap();
        let after = v.store().unwrap().head().unwrap().unwrap();
        drop(v);
        let (mut v, err) = Vault::open_clone(d.path(), Some(marco.clone()), Some(&after)).unwrap();
        assert!(err.is_none(), "{err:?}");
        let ascii = |e: CoreError| assert!(e.to_string().contains("ASCII"), "{e}");
        // Each would write prod/café's host at a new path with a non-ASCII segment.
        ascii(
            v.move_folder(&folder(&["prod"]), &folder(&["live"]))
                .unwrap_err(),
        );
        ascii(v.rename_folder(&folder(&["prod"]), "live").unwrap_err());
        ascii(
            v.copy_entries(&[], &[folder(&["prod"])], &folder(&["live"]), &marco)
                .unwrap_err(),
        );
        ascii(
            v.move_folder(&folder(&["prod", "café"]), &FolderPath::root())
                .unwrap_err(),
        );
    }

    #[test]
    fn a_non_admin_cannot_move_or_copy_a_folder_whose_name_policy_refuses_anew() {
        let (_ka, admin) = keys("admin");
        let (_km, marco) = keys("marco");
        let (d, _, _) = with_marco(&admin, &marco);
        // Legacy names only an old version could write: `aux` and a trailing dot.
        let (mut v, _) = Vault::open_clone(d.path(), Some(admin.clone()), None).unwrap();
        for bad in ["aux", "logs."] {
            let rel = std::path::Path::new("hosts").join("prod").join(bad);
            std::fs::create_dir_all(d.path().join(&rel)).unwrap();
            std::fs::write(
                d.path().join(rel.join("db.toml")),
                format!(
                    "id = \"{}\"\nslug = \"db\"\nlabel = \"db {bad}\"\nhostname = \"db\"\n",
                    EntityId::new()
                ),
            )
            .unwrap();
        }
        drop(v);
        v = Vault::open_clone(d.path(), Some(admin.clone()), None)
            .unwrap()
            .0;
        assert_eq!(v.hosts().count(), 2, "{:?}", v.load_errors());
        let at = v.store().unwrap().head().unwrap().unwrap();
        drop(v);
        let (mut v, _) = Vault::open_clone(d.path(), Some(marco.clone()), Some(&at)).unwrap();
        let refused = |bad: &str, e: CoreError| {
            assert!(matches!(e, CoreError::InvalidInput(_)), "{bad}: {e:?}");
            assert!(
                e.to_string()
                    .contains("only an admin can write this folder name"),
                "{bad}: {e}"
            );
        };
        for bad in ["aux", "logs."] {
            refused(
                bad,
                v.move_folder(&folder(&["prod", bad]), &FolderPath::root())
                    .unwrap_err(),
            );
            refused(
                bad,
                v.copy_entries(&[], &[folder(&["prod", bad])], &FolderPath::root(), &marco)
                    .unwrap_err(),
            );
        }
        // Renaming the parent writes prod/aux anew as live/aux.
        refused(
            "aux",
            v.rename_folder(&folder(&["prod"]), "live").unwrap_err(),
        );
    }

    #[test]
    fn the_team_vault_list_round_trips_in_the_personal_vault() {
        let (dp, mut p) = new_vault();
        assert!(p.team_list().unwrap().is_empty());
        let l = TeamListing {
            id: EntityId::new(),
            name: "Platform team".into(),
            url: "git@git.example.com:platform/vault.git".into(),
            auth_kind: "agent".into(),
            ca_pem: None,
        };
        p.put_team_list(std::slice::from_ref(&l)).unwrap();
        assert!(p.load_errors().is_empty(), "{:?}", p.load_errors());
        let p = reopen(&dp);
        assert_eq!(p.team_list().unwrap(), vec![l]);
        assert!(p.load_errors().is_empty());
    }
}
