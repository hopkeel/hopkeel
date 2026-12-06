// Marks the whole file as test code, so clippy.toml's allow-unwrap/expect-in-tests covers the helpers too.
#![cfg(test)]

use std::collections::BTreeMap;
use std::fs;
use std::path::PathBuf;

use hopkeel_core::model::*;
use hopkeel_core::store::{GitStore, VaultStore};
use hopkeel_core::vault::Vault;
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

fn folder(segs: &[&str]) -> FolderPath {
    FolderPath::new(segs.iter().map(|s| s.to_string()).collect()).unwrap()
}

fn new_vault() -> (TempDir, Vault) {
    let d = TempDir::new().unwrap();
    let v = Vault::create(d.path(), "test", None).unwrap();
    (d, v)
}

/// Messages, newest first.
fn log(d: &TempDir) -> Vec<String> {
    let s = GitStore::open(d.path()).unwrap();
    let head = s.head().unwrap().unwrap();
    let mut ids = s.range(None, &head).unwrap();
    ids.reverse();
    ids.iter().map(|i| s.message(i).unwrap()).collect()
}

fn files_in_head(d: &TempDir) -> Vec<String> {
    let s = GitStore::open(d.path()).unwrap();
    s.list_at(&s.head().unwrap().unwrap()).unwrap()
}

#[test]
fn create_makes_initial_commit() {
    let (d, _v) = new_vault();
    assert_eq!(log(&d), vec!["vault: create test"]);
    let f = files_in_head(&d);
    assert!(f.contains(&".hopkeel/vault.toml".to_string()));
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
    let meta = d.path().join(".hopkeel/vault.toml");
    let text = fs::read_to_string(&meta)
        .unwrap()
        .replace("\"2.0\"", "\"3.0\"");
    fs::write(&meta, text).unwrap();
    let mut ro = Vault::open(d.path(), None).unwrap();
    assert!(ro.put_host(&folder(&["prod"]), host("x")).is_err());
    assert_eq!(log(&d), before);
}

#[test]
fn commit_stages_only_given_paths_and_skips_empty_commits() {
    let d = TempDir::new().unwrap();
    let mut r = GitStore::init(d.path()).unwrap();
    assert_eq!(r.head().unwrap(), None);
    fs::write(d.path().join("a.txt"), "a").unwrap();
    fs::write(d.path().join("stray.txt"), "s").unwrap();
    let first = r.commit(&[PathBuf::from("a.txt")], "add a", None).unwrap();
    assert_eq!(files_in_head(&d), vec!["a.txt"]);
    // Nothing changed: no new commit.
    let again = r.commit(&[PathBuf::from("a.txt")], "noop", None).unwrap();
    assert_eq!(first, again);
    assert_eq!(log(&d), vec!["add a"]);
    // Deletion of a tracked file.
    fs::remove_file(d.path().join("a.txt")).unwrap();
    r.commit(&[PathBuf::from("a.txt")], "rm a", None).unwrap();
    assert!(files_in_head(&d).is_empty());
}

#[test]
fn open_without_repo_inits_with_initial_commit() {
    let (d, _v) = new_vault();
    fs::remove_dir_all(d.path().join(".git")).unwrap();
    let mut v = Vault::open(d.path(), None).unwrap();
    assert!(files_in_head(&d).contains(&".hopkeel/vault.toml".to_string()));
    v.put_host(&folder(&["prod"]), host("db-1")).unwrap();
    assert_eq!(log(&d).len(), 2);
}

#[test]
fn read_only_open_creates_no_repo() {
    let (d, _v) = new_vault();
    fs::remove_dir_all(d.path().join(".git")).unwrap();
    let meta = d.path().join(".hopkeel/vault.toml");
    let text = fs::read_to_string(&meta)
        .unwrap()
        .replace("\"2.0\"", "\"3.0\"");
    fs::write(&meta, text).unwrap();
    assert!(Vault::open(d.path(), None).unwrap().read_only());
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
    let pr = GitStore::init(parent.path()).unwrap();
    let sub = parent.path().join("sub");
    let mut v = Vault::create(&sub, "n", None).unwrap();
    v.put_host(&folder(&["a"]), host("h")).unwrap();
    assert_eq!(pr.head().unwrap(), None);
    let s = GitStore::open(&sub).unwrap();
    assert_eq!(s.range(None, &s.head().unwrap().unwrap()).unwrap().len(), 2);
}

fn write(d: &TempDir, name: &str, text: &str) -> PathBuf {
    fs::write(d.path().join(name), text).unwrap();
    PathBuf::from(name)
}

#[test]
fn range_is_oldest_first_and_topological() {
    let d = TempDir::new().unwrap();
    let mut s = GitStore::init(d.path()).unwrap();
    let a = write(&d, "a", "1");
    let c1 = s.commit(std::slice::from_ref(&a), "c1", None).unwrap();
    let b = write(&d, "b", "1");
    let c2 = s.commit(&[b], "c2", None).unwrap();
    write(&d, "a", "2");
    let c3 = s.commit(&[a], "c3", None).unwrap();
    assert_eq!(
        s.range(None, &c3).unwrap(),
        vec![c1.clone(), c2.clone(), c3.clone()]
    );
    assert_eq!(
        s.range(Some(&c1), &c3).unwrap(),
        vec![c2.clone(), c3.clone()]
    );
    assert!(s.range(Some(&c3), &c3).unwrap().is_empty());
    assert_eq!(s.parents(&c3).unwrap(), vec![c2]);
    assert_eq!(s.message(&c1).unwrap(), "c1");
    assert!(s.time(&c1).unwrap() > 0);
    assert_eq!(s.changed_paths(Some(&c1), &c3).unwrap(), vec!["a", "b"]);
    assert_eq!(s.changed_paths(None, &c3).unwrap(), vec!["a", "b"]);
}

#[test]
fn read_at_returns_old_bytes_after_change() {
    let d = TempDir::new().unwrap();
    let mut s = GitStore::init(d.path()).unwrap();
    fs::create_dir_all(d.path().join("dir")).unwrap();
    let a = write(&d, "dir/a", "old");
    let c1 = s.commit(std::slice::from_ref(&a), "c1", None).unwrap();
    write(&d, "dir/a", "new");
    let c2 = s.commit(&[a], "c2", None).unwrap();
    assert_eq!(s.read_at(&c1, "dir/a").unwrap(), Some(b"old".to_vec()));
    assert_eq!(s.read_at(&c2, "dir/a").unwrap(), Some(b"new".to_vec()));
    assert_eq!(s.read_at(&c1, "missing").unwrap(), None);
}
