// Marks the whole file as test code, so clippy.toml's allow-unwrap/expect-in-tests covers the helpers too.
#![cfg(test)]

use std::collections::BTreeMap;
use std::fs;
use std::path::PathBuf;

use git2::Repository;
use hopline_core::model::*;
use hopline_core::vault::{Vault, VaultRepo};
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
        jump: None,
        env: BTreeMap::new(),
        startup_snippet: None,
        tags: vec![],
        terminal: None,
    }
}

fn folder(segs: &[&str]) -> FolderPath {
    FolderPath::new(segs.iter().map(|s| s.to_string()).collect()).unwrap()
}

fn new_vault() -> (TempDir, Vault) {
    let d = TempDir::new().unwrap();
    let v = Vault::create(d.path(), "test").unwrap();
    (d, v)
}

/// Messages, newest first.
fn log(d: &TempDir) -> Vec<String> {
    let r = Repository::open(d.path()).unwrap();
    let mut w = r.revwalk().unwrap();
    w.push_head().unwrap();
    w.map(|o| {
        let c = r.find_commit(o.unwrap()).unwrap();
        c.message().unwrap().to_owned()
    })
    .collect()
}

fn files_in_head(d: &TempDir) -> Vec<String> {
    let r = Repository::open(d.path()).unwrap();
    let t = r.head().unwrap().peel_to_tree().unwrap();
    let mut out = vec![];
    t.walk(git2::TreeWalkMode::PreOrder, |dir, e| {
        if e.kind() == Some(git2::ObjectType::Blob) {
            out.push(format!("{dir}{}", e.name().unwrap()));
        }
        0
    })
    .unwrap();
    out
}

#[test]
fn create_makes_initial_commit() {
    let (d, _v) = new_vault();
    assert_eq!(log(&d), vec!["vault: create test"]);
    let f = files_in_head(&d);
    assert!(f.contains(&".hopline/vault.toml".to_string()));
    assert!(f.contains(&".gitignore".to_string()));
    assert_eq!(
        fs::read_to_string(d.path().join(".gitignore")).unwrap(),
        "*.tmp\n"
    );
}

#[test]
fn put_host_creates_one_commit_with_message() {
    let (d, mut v) = new_vault();
    let mut h = host("db-1");
    v.put_host(&folder(&["prod"]), h.clone()).unwrap();
    assert_eq!(log(&d).len(), 2);
    assert_eq!(log(&d)[0], "host: add prod/db-1");
    h.hostname = "other".into();
    v.put_host(&folder(&["prod"]), h.clone()).unwrap();
    assert_eq!(log(&d)[0], "host: update prod/db-1");
    v.move_host(h.id, &folder(&["staging"])).unwrap();
    assert_eq!(log(&d)[0], "host: move prod/db-1 -> staging");
    assert_eq!(log(&d).len(), 4);
    let f = files_in_head(&d);
    assert!(f.contains(&"hosts/staging/db-1.toml".to_string()));
    assert!(!f.contains(&"hosts/prod/db-1.toml".to_string()));
}

#[test]
fn delete_host_commits_removal() {
    let (d, mut v) = new_vault();
    let h = host("db-1");
    v.put_host(&folder(&["prod"]), h.clone()).unwrap();
    v.delete_host(h.id).unwrap();
    assert_eq!(log(&d)[0], "host: delete prod/db-1");
    assert!(!files_in_head(&d).contains(&"hosts/prod/db-1.toml".to_string()));
}

#[test]
fn other_kinds_and_folder_messages() {
    let (d, mut v) = new_vault();
    let i = Identity {
        totp: None,
        id: EntityId::new(),
        slug: String::new(),
        label: "deploy".into(),
        username: "root".into(),
        auth: AuthMethod::Agent,
    };
    v.put_identity(i.clone()).unwrap();
    assert_eq!(log(&d)[0], "identity: add deploy");
    v.delete_identity(i.id).unwrap();
    assert_eq!(log(&d)[0], "identity: delete deploy");
    v.put_folder_settings(&folder(&["prod"]), FolderSettings::default())
        .unwrap();
    assert_eq!(log(&d)[0], "folder: update prod");
    v.put_folder_settings(&FolderPath::root(), FolderSettings::default())
        .unwrap();
    assert_eq!(log(&d)[0], "folder: update /");
}

#[test]
fn failed_write_creates_no_commit() {
    let (d, _v) = new_vault();
    let before = log(&d);
    // A newer major version makes the vault read-only.
    let meta = d.path().join(".hopline/vault.toml");
    let text = fs::read_to_string(&meta)
        .unwrap()
        .replace("\"1.0\"", "\"2.0\"");
    fs::write(&meta, text).unwrap();
    let mut ro = Vault::open(d.path()).unwrap();
    assert!(ro.put_host(&folder(&["prod"]), host("x")).is_err());
    assert_eq!(log(&d), before);
}

#[test]
fn commit_paths_stages_only_given_paths_and_skips_empty_commits() {
    let d = TempDir::new().unwrap();
    let r = VaultRepo::init(d.path()).unwrap();
    fs::write(d.path().join("a.txt"), "a").unwrap();
    fs::write(d.path().join("stray.txt"), "s").unwrap();
    let first = r.commit_paths(&[PathBuf::from("a.txt")], "add a").unwrap();
    assert_eq!(files_in_head(&d), vec!["a.txt"]);
    // Nothing changed: no new commit.
    let again = r.commit_paths(&[PathBuf::from("a.txt")], "noop").unwrap();
    assert_eq!(first, again);
    assert_eq!(log(&d), vec!["add a"]);
    // Deletion of a tracked file.
    fs::remove_file(d.path().join("a.txt")).unwrap();
    r.commit_paths(&[PathBuf::from("a.txt")], "rm a").unwrap();
    assert!(files_in_head(&d).is_empty());
}

#[test]
fn user_staged_changes_survive_and_are_not_committed() {
    let (d, mut v) = new_vault();
    fs::write(d.path().join("other.txt"), "x").unwrap();
    let r = Repository::open(d.path()).unwrap();
    let mut idx = r.index().unwrap();
    idx.add_path(std::path::Path::new("other.txt")).unwrap();
    idx.write().unwrap();
    let blob = idx
        .get_path(std::path::Path::new("other.txt"), 0)
        .unwrap()
        .id;
    v.put_host(&folder(&["prod"]), host("db-1")).unwrap();
    let idx = Repository::open(d.path()).unwrap().index().unwrap();
    assert_eq!(
        idx.get_path(std::path::Path::new("other.txt"), 0)
            .unwrap()
            .id,
        blob
    );
    assert!(idx
        .get_path(std::path::Path::new("hosts/prod/db-1.toml"), 0)
        .is_some());
    assert!(!files_in_head(&d).contains(&"other.txt".to_string()));
}

#[test]
fn open_without_repo_inits_with_initial_commit() {
    let (d, _v) = new_vault();
    fs::remove_dir_all(d.path().join(".git")).unwrap();
    let mut v = Vault::open(d.path()).unwrap();
    assert!(files_in_head(&d).contains(&".hopline/vault.toml".to_string()));
    v.put_host(&folder(&["prod"]), host("db-1")).unwrap();
    assert_eq!(log(&d).len(), 2);
}

#[test]
fn read_only_open_creates_no_repo() {
    let (d, _v) = new_vault();
    fs::remove_dir_all(d.path().join(".git")).unwrap();
    let meta = d.path().join(".hopline/vault.toml");
    let text = fs::read_to_string(&meta)
        .unwrap()
        .replace("\"1.0\"", "\"2.0\"");
    fs::write(&meta, text).unwrap();
    assert!(Vault::open(d.path()).unwrap().read_only());
    assert!(!d.path().join(".git").exists());
}

#[test]
fn put_across_folders_is_a_move_and_slug_change_a_rename() {
    let (d, mut v) = new_vault();
    let mut h = host("db-1");
    v.put_host(&folder(&["prod"]), h.clone()).unwrap();
    v.put_host(&folder(&["staging"]), h.clone()).unwrap();
    assert_eq!(log(&d)[0], "host: move prod/db-1 -> staging/db-1");
    h.label = "db-2".into();
    h.slug = "db-2".into();
    v.put_host(&folder(&["staging"]), h).unwrap();
    assert_eq!(log(&d)[0], "host: rename staging/db-1 -> staging/db-2");
}

#[test]
fn root_folder_host_message() {
    let (d, mut v) = new_vault();
    v.put_host(&FolderPath::root(), host("web")).unwrap();
    assert_eq!(log(&d)[0], "host: add web");
}

#[test]
fn nested_vault_commits_to_its_own_repo_only() {
    let parent = TempDir::new().unwrap();
    let pr = Repository::init(parent.path()).unwrap();
    let sub = parent.path().join("sub");
    let mut v = Vault::create(&sub, "n").unwrap();
    v.put_host(&folder(&["a"]), host("h")).unwrap();
    assert!(pr.head().is_err());
    let r = Repository::open(&sub).unwrap();
    let mut w = r.revwalk().unwrap();
    w.push_head().unwrap();
    assert_eq!(w.count(), 2);
}
