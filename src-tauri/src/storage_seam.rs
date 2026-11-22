//! The storage seam (owner's storage-neutral rule): the app talks to vault history and sync only
//! through core's `VaultStore` / `SyncProvider` / `Vault`. These tests hold it there: one runs a
//! representative app flow on core's in-memory engine (no git anywhere), the other fails when app
//! code names the git engine.
use std::sync::Arc;

use hopkeel_core::change::Signer;
use hopkeel_core::policy::Role;
use hopkeel_core::store::{self as history, mem};
use hopkeel_core::sync::transport::{RemoteUrl, TransportCtx};
use hopkeel_core::sync::{self as engine, PushOutcome};
use secrecy::ExposeSecret;

use crate::commands::changes::ChangeKind;
use crate::commands::hosts::{CopyMode, CopyToVaultForm, HostForm};
use crate::commands::members::{my_bundle, AccessRuleDto};
use crate::commands::vaults::tests::{emitter, form, send};
use crate::commands::vaults::SyncStateDto;
use crate::state::{parse_id, test_support, AppState};
use crate::sync_service::{round, Op};

/// A set-up device whose every vault store lives in the in-memory engine.
fn device(name: &str) -> (tempfile::TempDir, Arc<AppState>) {
    let (d, s) = test_support::state();
    mem::use_for(d.path());
    s.setup("correct horse battery".into(), name.into())
        .unwrap();
    (d, Arc::new(s))
}

fn labels_in(s: &AppState, vault: &str) -> Vec<String> {
    s.list_hosts()
        .unwrap()
        .into_iter()
        .filter(|h| h.vault_id == vault)
        .map(|h| h.label)
        .collect()
}

/// The sealed DB_PW of `vault`'s host file `rel`, opened with `s`'s own key.
fn opens(s: &AppState, vault: &str, rel: &str) -> String {
    let root = s
        .with(|u| Ok(u.vaults.get(parse_id(vault)?).unwrap().path.clone()))
        .unwrap();
    let t: toml::Table = std::fs::read_to_string(root.join(rel))
        .unwrap()
        .parse()
        .unwrap();
    let sealed = t["env"]["DB_PW"]["sealed"].as_str().unwrap().to_owned();
    let blob = std::fs::read(root.join(format!("secrets/{sealed}.age"))).unwrap();
    s.with(|u| {
        let v = hopkeel_core::crypto::secrets::open(&blob, u.keys.age_identity().unwrap()).unwrap();
        Ok(String::from_utf8(v.expose_secret().to_vec()).unwrap())
    })
    .unwrap()
}

#[tokio::test(flavor = "multi_thread")]
async fn app_runs_on_the_in_memory_engine() {
    let r = tempfile::tempdir().unwrap();
    engine::mem::use_for(r.path());
    let url = r.path().join("team").display().to_string();

    // Create a team vault: its history is the mem engine's (ids are not git-shaped).
    let (da, anna) = device("anna");
    let t = anna
        .create_team_vault(emitter(), "Platform".into(), form(&url))
        .await
        .unwrap();
    let id = parse_id(&t.id).unwrap();
    let store = history::open(&anna.paths.teams.join(&t.id)).unwrap();
    assert!(store.head().unwrap().unwrap().0.starts_with("mem-"));
    let personal = test_support::pv(&anna);
    let (db, cara) = device("cara");
    let cb = cara.with(|u| my_bundle(u)).unwrap();
    anna.add_person_bundle(emitter(), id, &cb, Role::Admin, &[] as &[AccessRuleDto])
        .unwrap();

    // Add a host with a secret: it waits in Ready to send until sent.
    let f: HostForm = serde_json::from_value(serde_json::json!({
        "vault_id": t.id, "label": "db", "hostname": "db.example.com", "folder": [],
        "no_identity": false, "tags": [], "no_proxy": false,
        "env": {"DB_PW": {"value": "s3cret", "sealed": true, "keep": null, "unseal": false}},
    }))
    .unwrap();
    let host = anna.save_host(f).unwrap();
    let ready = anna.ready_to_send(&t.id).unwrap();
    assert_eq!(ready.len(), 1, "{ready:?}");
    assert!(ready[0].id.starts_with("mem-"), "{ready:?}");
    assert_eq!(send(&anna, id).await.unwrap(), SyncStateDto::UpToDate);
    assert!(anna.ready_to_send(&t.id).unwrap().is_empty());

    // A second device adds the vault, trusts its admins, and opens the secret.
    cara.add_team_vault(emitter(), form(&url)).await.unwrap();
    cara.trust_first_use(t.id.clone()).unwrap();
    assert_eq!(
        round(&cara, emitter(), id, Op::SyncNow).await.unwrap(),
        SyncStateDto::UpToDate
    );
    assert_eq!(labels_in(&cara, &t.id), ["db"]);
    assert_eq!(opens(&cara, &t.id, "hosts/db.toml"), "s3cret");

    // An edit made outside Hopkeel (no signed manifest) waits for review; Anna accepts it.
    let u = {
        let dir = cara.paths.teams.join(&t.id);
        let f = dir.join("hosts/db.toml");
        let text = std::fs::read_to_string(&f).unwrap();
        std::fs::write(&f, text.replace("db.example.com", "db2.example.com")).unwrap();
        let mut st = history::open(&dir).unwrap();
        let u = st
            .commit(&["hosts/db.toml".into()], "web edit", None)
            .unwrap();
        let ctx = TransportCtx {
            url: RemoteUrl::parse(&url).unwrap(),
            ssh: None,
            https: None,
            rt: tokio::runtime::Handle::current(),
        };
        let pushed = engine::remote(ctx, None).push(&*st, &u, None).unwrap();
        assert_eq!(pushed, PushOutcome::Pushed);
        u.0
    };
    assert_eq!(
        round(&anna, emitter(), id, Op::SyncNow).await.unwrap(),
        SyncStateDto::WaitingForReview { unverified: 1 }
    );
    let waiting = anna.list_changes(&t.id, false).unwrap();
    assert_eq!(waiting.changes[0].id, u, "the id reaches the webview as is");
    assert_eq!(waiting.changes[0].kind, ChangeKind::Unverified);
    anna.accept_change_flow(emitter(), &t.id, &u).await.unwrap();
    let accepted = anna.list_changes(&t.id, false).unwrap();
    assert_eq!(accepted.changes[0].kind, ChangeKind::Accepted);
    assert!(anna
        .list_hosts()
        .unwrap()
        .iter()
        .any(|h| h.hostname == "db2.example.com"));

    // Copy the host across vaults, into Personal.
    let mut cf = CopyToVaultForm {
        from: t.id.clone(),
        hosts: vec![host],
        folders: vec![],
        also_copy: vec![],
        to: personal.clone(),
        target: vec![],
        readers_digest: None,
    };
    cf.readers_digest = anna
        .copy_to_vault(cf.clone(), CopyMode::PreviewCopy)
        .unwrap()
        .readers_digest;
    anna.copy_to_vault(cf, CopyMode::Copy).unwrap();
    assert_eq!(labels_in(&anna, &personal), ["db"]);
    assert_eq!(labels_in(&anna, &t.id), ["db"], "a copy keeps the original");

    // No git repository was made anywhere: not on either device, not as the remote.
    for d in [da.path(), db.path(), r.path()] {
        assert_eq!(dot_git_under(d), None, "under {}", d.display());
    }
}

fn dot_git_under(dir: &std::path::Path) -> Option<std::path::PathBuf> {
    for e in std::fs::read_dir(dir).ok()?.flatten() {
        let p = e.path();
        if e.file_name() == ".git" || p.extension().is_some_and(|x| x == "git") {
            return Some(p);
        }
        if p.is_dir() {
            if let Some(found) = dot_git_under(&p) {
                return Some(found);
            }
        }
    }
    None
}

/// Fails when app code names the git engine. Only core's engines may: the app reaches history and
/// sync through `hopkeel_core::store::{open, init}`, `hopkeel_core::sync::remote` and the traits.
#[test]
fn app_code_names_no_git_engine() {
    // An allow-list of app files that may name the git engine. Keep it empty.
    const ALLOWED: &[&str] = &[];
    let banned = ["GitStore", "GitRemote", "git2::", "use git2"];
    let src = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    let mut hits = vec![];
    let mut todo = vec![src.clone()];
    while let Some(dir) = todo.pop() {
        for e in std::fs::read_dir(&dir).unwrap().flatten() {
            let p = e.path();
            if p.is_dir() {
                todo.push(p);
                continue;
            }
            let rel = p
                .strip_prefix(&src)
                .unwrap()
                .to_string_lossy()
                .replace('\\', "/");
            if p.extension().is_none_or(|x| x != "rs")
                || ALLOWED.contains(&rel.as_str())
                || rel == "storage_seam.rs"
            {
                continue;
            }
            for (n, line) in std::fs::read_to_string(&p).unwrap().lines().enumerate() {
                if banned.iter().any(|b| line.contains(b)) {
                    hits.push(format!("{rel}:{}: {}", n + 1, line.trim()));
                }
            }
        }
    }
    assert!(
        hits.is_empty(),
        "app code names the git engine:\n{}",
        hits.join("\n")
    );
}
