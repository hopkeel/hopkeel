// Marks the whole file as test code, so clippy.toml's allow-unwrap/expect-in-tests covers the helpers too.
#![cfg(test)]
//! Task 5: change-set verification and the device-local trusted head (M3-R4/5/8/9/11). Histories
//! are built as raw git commits on one repo, so tests can forge, replay and branch freely.

use std::cell::Cell;
use std::collections::{BTreeMap, BTreeSet};

use git2::build::TreeUpdateBuilder;
use git2::{FileMode, Oid, Repository, Signature};
use hopkeel_core::change::{embed, FileHash, Kind, Manifest, Signed, Signer};
use hopkeel_core::crypto::KeyStore;
use hopkeel_core::merge::{merge3, Merged};
use hopkeel_core::model::*;
use hopkeel_core::policy::{Device, Member, Policy, Role};
use hopkeel_core::store::{ChangeId, GitStore, VaultStore};
use hopkeel_core::verify::*;
use secrecy::SecretString;
use sha2::{Digest, Sha256};
use ssh_key::HashAlg;
use tempfile::TempDir;

const WEB: &str = "hosts/prod/web.toml";
const APP: &str = "hosts/staging/app.toml";
const ACCESS: &str = ".hopkeel/access.toml";

struct Person {
    _d: TempDir,
    ks: KeyStore,
    name: &'static str,
    slug: &'static str,
}

fn person(name: &'static str, slug: &'static str) -> Person {
    let d = TempDir::new().unwrap();
    let (ks, _) = KeyStore::create_with_work_factor(
        d.path(),
        &SecretString::from("p"),
        &format!("{slug}-laptop"),
        1,
    )
    .unwrap();
    Person {
        _d: d,
        ks,
        name,
        slug,
    }
}

fn fp(p: &Person) -> String {
    p.ks.public_key().fingerprint(HashAlg::Sha256).to_string()
}

fn member_toml(p: &Person, role: Role) -> Vec<u8> {
    Member {
        id: p.ks.person(),
        slug: String::new(),
        name: p.name.into(),
        role,
        recovery: p.ks.recovery_recipient().to_string(),
        devices: vec![Device {
            id: p.ks.device(),
            name: p.ks.device_name().into(),
            age: p.ks.age_recipient().to_string(),
            ssh: p.ks.public_key().to_openssh().unwrap(),
            added: 1,
            added_by: None,
        }],
    }
    .to_toml()
    .unwrap()
    .into_bytes()
}

fn member_path(p: &Person) -> String {
    format!(".hopkeel/members/{}.toml", p.slug)
}

fn access(grants: &[(&Person, &str)]) -> Vec<u8> {
    grants
        .iter()
        .map(|(p, area)| {
            format!(
                "[[grant]]\nperson = \"{}\"\narea = \"{area}\"\nlevel = \"editor\"\n\n",
                p.ks.person()
            )
        })
        .collect::<String>()
        .into_bytes()
}

fn host(label: &str, hostname: &str, port: Option<u16>) -> Vec<u8> {
    let h = Host {
        detect_os: None,
        agent_forward: None,
        totp: None,
        id: EntityId::new(),
        slug: String::new(),
        label: label.into(),
        hostname: hostname.into(),
        port,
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
    };
    toml::to_string(&h).unwrap().into_bytes()
}

/// `text` with one `key = …` line replaced (or appended).
fn set_line(text: &[u8], key: &str, line: &str) -> Vec<u8> {
    let s = String::from_utf8(text.to_vec()).unwrap();
    let mut out: Vec<String> = s
        .lines()
        .filter(|l| !l.starts_with(&format!("{key} =")))
        .map(String::from)
        .collect();
    out.insert(0, line.to_string());
    (out.join("\n") + "\n").into_bytes()
}

fn sha(b: &[u8]) -> String {
    Sha256::digest(b)
        .iter()
        .map(|x| format!("{x:02x}"))
        .collect()
}

fn fh(path: &str, b: Option<&[u8]>) -> FileHash {
    FileHash {
        path: path.into(),
        sha256: b.map(sha),
    }
}

type Changes<'a> = &'a [(&'a str, Option<Vec<u8>>)];

struct W {
    _d: TempDir,
    repo: Repository,
    store: GitStore,
    vault: EntityId,
    tick: Cell<i64>,
    admin: Person,
    prod: Person,
    staging: Person,
    /// The first trusted commit after the anchor: members and grants.
    team: ChangeId,
    /// Trust as of `team`.
    trust: TrustState,
}

fn oid(c: &ChangeId) -> Oid {
    Oid::from_str(&c.0).unwrap()
}

impl W {
    fn new() -> W {
        let d = TempDir::new().unwrap();
        let store = GitStore::init(d.path()).unwrap();
        let repo = Repository::open(d.path()).unwrap();
        let mut w = W {
            _d: d,
            repo,
            store,
            vault: EntityId::new(),
            tick: Cell::new(1_700_000_000),
            admin: person("Admin", "admin"),
            prod: person("Prod", "prod"),
            staging: person("Staging", "staging"),
            team: ChangeId(String::new()),
            trust: TrustState::new(EntityId::new()),
        };
        // M2 history: plain commits, no manifest.
        let root = w.raw(
            &[],
            &[
                (WEB, Some(host("web", "web.example.com", None))),
                (APP, Some(host("app", "app.example.com", None))),
            ],
            "vault: create",
        );
        let anchor = w.anchor(&w.admin, &root);
        let team = w.change(
            &w.admin,
            &anchor,
            &[
                (
                    &member_path(&w.prod),
                    Some(member_toml(&w.prod, Role::Member)),
                ),
                (
                    &member_path(&w.staging),
                    Some(member_toml(&w.staging, Role::Member)),
                ),
                (
                    ACCESS,
                    Some(access(&[(&w.prod, "prod/"), (&w.staging, "staging/")])),
                ),
            ],
        );
        let mut trust = TrustState::new(w.vault);
        trust.admins = vec![fp(&w.admin)];
        let a = advance(&w.store, &mut trust, &team).unwrap();
        assert_eq!(a.new_head.as_ref(), Some(&team), "{a:?}");
        assert_eq!(
            a.verified,
            vec![anchor, team.clone()],
            "history is not listed"
        );
        assert!(a.unverified.is_empty(), "{a:?}");
        w.team = team;
        w.trust = trust;
        w
    }

    fn read(&self, at: &ChangeId, path: &str) -> Option<Vec<u8>> {
        self.store.read_at(at, path).unwrap()
    }

    fn raw(&self, parents: &[&ChangeId], changes: Changes<'_>, msg: &str) -> ChangeId {
        let r = &self.repo;
        let base = match parents.first() {
            Some(p) => r.find_commit(oid(p)).unwrap().tree().unwrap(),
            None => r
                .find_tree(r.treebuilder(None).unwrap().write().unwrap())
                .unwrap(),
        };
        let mut b = TreeUpdateBuilder::new();
        for (path, c) in changes {
            match c {
                Some(bytes) => {
                    b.upsert(*path, r.blob(bytes).unwrap(), FileMode::Blob);
                }
                None => {
                    b.remove(*path);
                }
            }
        }
        let tree = r.find_tree(b.create_updated(r, &base).unwrap()).unwrap();
        self.tick.set(self.tick.get() + 60);
        let sig =
            Signature::new("t", "t@example.com", &git2::Time::new(self.tick.get(), 0)).unwrap();
        let pcs: Vec<_> = parents
            .iter()
            .map(|p| r.find_commit(oid(p)).unwrap())
            .collect();
        let refs: Vec<_> = pcs.iter().collect();
        ChangeId(
            r.commit(None, &sig, &sig, msg, &tree, &refs)
                .unwrap()
                .to_string(),
        )
    }

    fn manifest(
        &self,
        who: &Person,
        kind: Kind,
        parents: &[&ChangeId],
        files: Vec<FileHash>,
    ) -> Manifest {
        Manifest {
            format: 1,
            kind,
            vault: self.vault,
            person: who.ks.person(),
            device: who.ks.device(),
            time: self.tick.get(),
            summary: "s".into(),
            parents: parents.iter().map(|p| p.0.clone()).collect(),
            files,
            endorses: None,
        }
    }

    fn commit_signed(
        &self,
        who: &Person,
        m: Manifest,
        parents: &[&ChangeId],
        changes: Changes<'_>,
    ) -> ChangeId {
        let s = Signed::sign(m, &who.ks).unwrap();
        self.raw(parents, changes, &embed("s", &s))
    }

    /// The manifest files of `changes` on top of `parent`: exactly the real diff.
    fn files_of(&self, parent: &ChangeId, changes: Changes<'_>) -> Vec<FileHash> {
        changes
            .iter()
            .filter(|(p, b)| self.read(parent, p) != *b)
            .map(|(p, b)| fh(p, b.as_deref()))
            .collect()
    }

    fn change(&self, who: &Person, parent: &ChangeId, changes: Changes<'_>) -> ChangeId {
        let m = self.manifest(who, Kind::Change, &[parent], self.files_of(parent, changes));
        self.commit_signed(who, m, &[parent], changes)
    }

    fn merge(&self, who: &Person, p1: &ChangeId, p2: &ChangeId, changes: Changes<'_>) -> ChangeId {
        let m = self.manifest(who, Kind::Merge, &[p1, p2], self.files_of(p1, changes));
        self.commit_signed(who, m, &[p1, p2], changes)
    }

    /// The bytes `merge3` gives for `path` merging `p1` and `p2`.
    fn merged(&self, path: &str, p1: &ChangeId, p2: &ChangeId) -> Option<Vec<u8>> {
        let base = self.store.merge_base(p1, p2).unwrap().unwrap();
        let (b, m, t) = (
            self.read(&base, path),
            self.read(p1, path),
            self.read(p2, path),
        );
        match merge3(path, b.as_deref(), m.as_deref(), t.as_deref()) {
            Merged::Clean(x) => x,
            Merged::Conflict { .. } => panic!("conflict on {path}"),
        }
    }

    fn endorse(&self, who: &Person, parent: &ChangeId, u: &ChangeId) -> ChangeId {
        let up = self.store.parents(u).unwrap();
        let files = self
            .store
            .changed_paths(up.first(), u)
            .unwrap()
            .iter()
            .map(|p| fh(p, self.read(u, p).as_deref()))
            .collect();
        let mut m = self.manifest(who, Kind::Endorse, &[parent], files);
        m.endorses = Some(u.0.clone());
        self.commit_signed(who, m, &[parent], &[])
    }

    fn anchor(&self, who: &Person, parent: &ChangeId) -> ChangeId {
        let changes = [(
            member_path(who).leak() as &str,
            Some(member_toml(who, Role::Admin)),
        )];
        let mut all: BTreeMap<String, Option<Vec<u8>>> = self
            .store
            .list_at(parent)
            .unwrap()
            .into_iter()
            .map(|p| {
                let b = self.read(parent, &p);
                (p, b)
            })
            .collect();
        all.insert(changes[0].0.into(), changes[0].1.clone());
        let files = all.iter().map(|(p, b)| fh(p, b.as_deref())).collect();
        let m = self.manifest(who, Kind::Anchor, &[parent], files);
        self.commit_signed(who, m, &[parent], &changes)
    }

    /// `verify_change` judged at `trusted_head` and its ancestors.
    fn verdict(&self, id: &ChangeId, trusted_head: &ChangeId) -> Verdict {
        let s: &dyn VaultStore = &self.store;
        verify_change(s, id, &|c| Policy::load(&(s, c)), &|c| {
            s.is_ancestor(c, trusted_head).unwrap()
        })
        .unwrap()
    }

    fn adv(&self, trust: &mut TrustState, tip: &ChangeId) -> Advance {
        advance(&self.store, trust, tip).unwrap()
    }
}

fn reason_of(a: &Advance, id: &ChangeId) -> Option<Reason> {
    a.unverified
        .iter()
        .find(|(c, _)| c == id)
        .map(|(_, r)| r.clone())
}

fn outside(who: &str, path: &str) -> Reason {
    Reason::OutsideGrants {
        person: who.into(),
        path: path.into(),
    }
}

fn edited_web(w: &W, at: &ChangeId, name: &str) -> Vec<u8> {
    set_line(
        &w.read(at, WEB).unwrap(),
        "hostname",
        &format!("hostname = \"{name}\""),
    )
}

fn edited_app(w: &W, at: &ChangeId, name: &str) -> Vec<u8> {
    set_line(
        &w.read(at, APP).unwrap(),
        "hostname",
        &format!("hostname = \"{name}\""),
    )
}

#[test]
fn member_signed_change_in_grants_verifies() {
    let w = W::new();
    let c = w.change(
        &w.prod,
        &w.team,
        &[(WEB, Some(edited_web(&w, &w.team, "web2")))],
    );
    assert_eq!(
        w.verdict(&c, &w.team),
        Verdict::Verified {
            person: w.prod.ks.person(),
            device: w.prod.ks.device()
        }
    );
    let mut t = w.trust.clone();
    let a = w.adv(&mut t, &c);
    assert_eq!((a.new_head.as_ref(), a.rewritten), (Some(&c), false));
    assert_eq!(a.verified, vec![c.clone()]);
    assert_eq!(t.trusted_head, Some(c));
}

#[test]
fn replayed_or_tampered_manifest_is_unverified() {
    let w = W::new();
    let c1 = w.change(
        &w.prod,
        &w.team,
        &[(WEB, Some(edited_web(&w, &w.team, "web2")))],
    );
    let msg = w.store.message(&c1).unwrap();
    // The same manifest on a sibling with other content: bound to its files.
    let sibling = w.raw(
        &[&w.team],
        &[(WEB, Some(edited_web(&w, &w.team, "evil")))],
        &msg,
    );
    assert_eq!(
        w.verdict(&sibling, &w.team),
        Verdict::Unverified(Reason::ManifestMismatch)
    );
    // ... on another parent: bound to its parents.
    let moved = w.raw(
        &[&c1],
        &[(WEB, Some(edited_web(&w, &w.team, "web2")))],
        &msg,
    );
    assert_eq!(
        w.verdict(&moved, &c1),
        Verdict::Unverified(Reason::ParentsMismatch)
    );
    // A signed field changed after signing.
    let tampered = w.raw(
        &[&w.team],
        &[(WEB, Some(edited_web(&w, &w.team, "web2")))],
        &msg.replace("summary = \"s\"", "summary = \"t\""),
    );
    assert_eq!(
        w.verdict(&tampered, &w.team),
        Verdict::Unverified(Reason::BadSignature)
    );
    // No manifest at all.
    let plain = w.raw(
        &[&w.team],
        &[(WEB, Some(edited_web(&w, &w.team, "x")))],
        "host: edit",
    );
    assert_eq!(
        w.verdict(&plain, &w.team),
        Verdict::Unverified(Reason::NoManifest)
    );
    // A file the manifest does not list, or lists with another hash.
    let changes = [
        (WEB, Some(edited_web(&w, &w.team, "y"))),
        (APP, Some(edited_app(&w, &w.team, "y"))),
    ];
    let m = w.manifest(
        &w.prod,
        Kind::Change,
        &[&w.team],
        w.files_of(&w.team, &changes[..1]),
    );
    let extra = w.commit_signed(&w.prod, m, &[&w.team], &changes);
    assert_eq!(
        w.verdict(&extra, &w.team),
        Verdict::Unverified(Reason::ManifestMismatch)
    );
    // `merge` on one parent, `change` on two.
    let ch = [(WEB, Some(edited_web(&w, &w.team, "z")))];
    let m = w.manifest(&w.prod, Kind::Merge, &[&w.team], w.files_of(&w.team, &ch));
    let fake_merge = w.commit_signed(&w.prod, m, &[&w.team], &ch);
    assert_eq!(
        w.verdict(&fake_merge, &w.team),
        Verdict::Unverified(Reason::ManifestMismatch)
    );
    let m = w.manifest(&w.prod, Kind::Change, &[&c1, &fake_merge], vec![]);
    let two = w.commit_signed(&w.prod, m, &[&c1, &fake_merge], &[]);
    assert_eq!(
        w.verdict(&two, &c1),
        Verdict::Unverified(Reason::ManifestMismatch)
    );
    // advance lists every one of them, head unmoved.
    let mut t = w.trust.clone();
    let a = w.adv(&mut t, &sibling);
    assert_eq!(a.new_head.as_ref(), Some(&w.team));
    assert_eq!(reason_of(&a, &sibling), Some(Reason::ManifestMismatch));
}

#[test]
fn unknown_device_is_unverified() {
    let w = W::new();
    let stranger = person("Stranger", "stranger");
    let ch = [(WEB, Some(edited_web(&w, &w.team, "evil")))];
    let c = w.change(&stranger, &w.team, &ch);
    assert_eq!(
        w.verdict(&c, &w.team),
        Verdict::Unverified(Reason::UnknownDevice)
    );
    // Claiming the prod editor's person and device ids with another key.
    let mut m = w.manifest(&w.prod, Kind::Change, &[&w.team], w.files_of(&w.team, &ch));
    m.summary = "forged".into();
    let forged = w.commit_signed(&stranger, m, &[&w.team], &ch);
    assert_eq!(
        w.verdict(&forged, &w.team),
        Verdict::Unverified(Reason::BadSignature)
    );
}

#[test]
fn outside_grants_names_person_and_path() {
    let w = W::new();
    let c = w.change(
        &w.staging,
        &w.team,
        &[(WEB, Some(edited_web(&w, &w.team, "evil")))],
    );
    assert_eq!(
        w.verdict(&c, &w.team),
        Verdict::Unverified(outside("Staging", WEB))
    );
    // A non-admin changing the policy.
    let p = w.change(
        &w.staging,
        &w.team,
        &[(ACCESS, Some(access(&[(&w.staging, "prod/")])))],
    );
    assert_eq!(
        w.verdict(&p, &w.team),
        Verdict::Unverified(Reason::PolicyByNonAdmin)
    );
}

#[test]
fn unverified_policy_change_cannot_authorise_its_endorser() {
    let w = W::new();
    // U (unsigned) makes the staging editor an admin; that editor endorses U.
    let u = w.raw(
        &[&w.team],
        &[(
            &member_path(&w.staging),
            Some(member_toml(&w.staging, Role::Admin)),
        )],
        "members: promote",
    );
    let e = w.endorse(&w.staging, &u, &u);
    let after = w.change(&w.staging, &e, &[(WEB, Some(edited_web(&w, &e, "evil")))]);
    let mut t = w.trust.clone();
    let a = w.adv(&mut t, &after);
    assert_eq!(a.new_head.as_ref(), Some(&w.team), "{a:?}");
    assert!(a.verified.is_empty(), "{a:?}");
    assert_eq!(reason_of(&a, &u), Some(Reason::NoManifest));
    assert_eq!(reason_of(&a, &e), Some(Reason::PolicyByNonAdmin));
    assert_eq!(reason_of(&a, &after), Some(Reason::UntrustedParent));
}

#[test]
fn endorse_by_prod_editor_trusts_u_and_e() {
    let w = W::new();
    let u = w.raw(
        &[&w.team],
        &[(WEB, Some(edited_web(&w, &w.team, "web2")))],
        "host: edit (no manifest)",
    );
    // A staging editor cannot vouch for a prod change.
    let bad = w.endorse(&w.staging, &u, &u);
    let mut t = w.trust.clone();
    let a = w.adv(&mut t, &bad);
    assert_eq!(a.new_head.as_ref(), Some(&w.team));
    assert_eq!(reason_of(&a, &bad), Some(outside("Staging", WEB)));
    // An endorsement whose hashes are not U's.
    let mut m = w.manifest(&w.prod, Kind::Endorse, &[&u], vec![fh(WEB, Some(b"other"))]);
    m.endorses = Some(u.0.clone());
    let wrong = w.commit_signed(&w.prod, m, &[&u], &[]);
    assert_eq!(
        reason_of(&w.adv(&mut w.trust.clone(), &wrong), &wrong),
        Some(Reason::ManifestMismatch)
    );
    // An endorse commit that also changes files.
    let mut m = w.manifest(
        &w.prod,
        Kind::Endorse,
        &[&u],
        vec![fh(WEB, w.read(&u, WEB).as_deref())],
    );
    m.endorses = Some(u.0.clone());
    let sneaky = w.commit_signed(
        &w.prod,
        m,
        &[&u],
        &[(APP, Some(edited_app(&w, &u, "evil")))],
    );
    assert_eq!(
        reason_of(&w.adv(&mut w.trust.clone(), &sneaky), &sneaky),
        Some(Reason::ManifestMismatch)
    );

    // With a change between U and E: E trusts U, then the middle verifies, then E.
    let mid = w.change(&w.prod, &u, &[(WEB, Some(edited_web(&w, &u, "web3")))]);
    let e = w.endorse(&w.prod, &mid, &u);
    let mut t = w.trust.clone();
    let a = w.adv(&mut t, &e);
    assert_eq!(a.new_head.as_ref(), Some(&e), "{a:?}");
    assert_eq!(a.verified, vec![u, mid, e]);
    assert!(a.unverified.is_empty());
}

#[test]
fn merge_equal_to_merge3_verifies_without_grants() {
    let w = W::new();
    // Both sides edit the prod host (different fields); the staging editor merges it.
    let b1 = w.change(
        &w.prod,
        &w.team,
        &[(WEB, Some(edited_web(&w, &w.team, "web2")))],
    );
    let port = set_line(&w.read(&w.team, WEB).unwrap(), "port", "port = 2222");
    let b2 = w.change(&w.admin, &w.team, &[(WEB, Some(port))]);
    let merged = w.merged(WEB, &b1, &b2);
    assert_ne!(merged, w.read(&b1, WEB), "a genuine two-sided merge");
    let m = w.merge(&w.staging, &b1, &b2, &[(WEB, merged)]);
    let mut t = w.trust.clone();
    let a = w.adv(&mut t, &m);
    assert_eq!(a.new_head.as_ref(), Some(&m), "{a:?}");
    assert!(a.unverified.is_empty(), "{a:?}");
    assert_eq!(
        w.verdict(&m, &m),
        Verdict::Verified {
            person: w.staging.ks.person(),
            device: w.staging.ks.device()
        }
    );
    // The same merge with other bytes for the prod host is a write the signer lacks.
    let m2 = w.merge(
        &w.staging,
        &b1,
        &b2,
        &[(WEB, Some(edited_web(&w, &b1, "evil")))],
    );
    assert_eq!(
        w.verdict(&m2, &m),
        Verdict::Unverified(outside("Staging", WEB))
    );
    // A merge whose parent is unverified.
    let u = w.raw(
        &[&w.team],
        &[(APP, Some(edited_app(&w, &w.team, "u")))],
        "plain",
    );
    let m3 = w.merge(&w.admin, &b1, &u, &[(APP, w.read(&u, APP))]);
    assert_eq!(
        reason_of(&w.adv(&mut w.trust.clone(), &m3), &m3),
        Some(Reason::UntrustedParent)
    );
}

#[test]
fn merge_rolling_back_admin_change_is_unverified() {
    let w = W::new();
    let admin_edit = w.change(
        &w.admin,
        &w.team,
        &[(WEB, Some(edited_web(&w, &w.team, "new-ip")))],
    );
    let stg = w.change(
        &w.staging,
        &w.team,
        &[(APP, Some(edited_app(&w, &w.team, "app2")))],
    );
    // The staging editor merges, keeping the old prod host: nothing in its manifest, but the
    // result differs from merge3 on a path it may not write.
    let m = w.merge(&w.staging, &stg, &admin_edit, &[]);
    let mut t = w.trust.clone();
    let a = w.adv(&mut t, &m);
    assert_eq!(reason_of(&a, &m), Some(outside("Staging", WEB)), "{a:?}");
    assert_ne!(a.new_head.as_ref(), Some(&m));
}

#[test]
fn merge_dropping_incoming_policy_change_is_unverified() {
    let w = W::new();
    let stg = w.change(
        &w.staging,
        &w.team,
        &[(APP, Some(edited_app(&w, &w.team, "app2")))],
    );
    let revoke = w.change(
        &w.admin,
        &w.team,
        &[(ACCESS, Some(access(&[(&w.prod, "prod/")])))],
    );
    let m = w.merge(&w.staging, &stg, &revoke, &[]);
    let mut t = w.trust.clone();
    let a = w.adv(&mut t, &m);
    assert!(
        matches!(
            reason_of(&a, &m),
            Some(
                Reason::PolicyByNonAdmin
                    | Reason::AccessChangedSince { .. }
                    | Reason::UntrustedParent
            )
        ),
        "{a:?}"
    );
    // The stale side goes to review and the head is the revocation.
    assert_eq!(
        reason_of(&a, &stg),
        Some(Reason::AccessChangedSince {
            person: "Staging".into()
        })
    );
    assert_eq!(a.new_head.as_ref(), Some(&revoke));
}

fn stale_setup(w: &W) -> (ChangeId, ChangeId, ChangeId) {
    // Offline, the staging editor edits its own host on the old base...
    let x = w.change(
        &w.staging,
        &w.team,
        &[(APP, Some(edited_app(w, &w.team, "app2")))],
    );
    // ...while an admin revokes them.
    let r = w.change(
        &w.admin,
        &w.team,
        &[(ACCESS, Some(access(&[(&w.prod, "prod/")])))],
    );
    // An admin's clean merge brings the stale edit in.
    let m = w.merge(&w.admin, &r, &x, &[(APP, w.read(&x, APP))]);
    (x, r, m)
}

#[test]
fn stale_branch_after_revocation_goes_to_review() {
    let w = W::new();
    let (x, r, m) = stale_setup(&w);
    // The revocation is already trusted here.
    let mut t = w.trust.clone();
    assert_eq!(w.adv(&mut t, &r).new_head.as_ref(), Some(&r));
    let a = w.adv(&mut t, &m);
    assert_eq!(
        reason_of(&a, &x),
        Some(Reason::AccessChangedSince {
            person: "Staging".into()
        }),
        "{a:?}"
    );
    assert!(reason_of(&a, &m).is_some());
    assert_eq!(t.trusted_head.as_ref(), Some(&r));
    // Both arriving in one pass: the merge is never trusted and the head is the revocation.
    let mut t = w.trust.clone();
    let a = w.adv(&mut t, &m);
    assert!(
        matches!(
            reason_of(&a, &m),
            Some(Reason::AccessChangedSince { .. } | Reason::UntrustedParent)
        ),
        "{a:?}"
    );
    assert!(
        a.unverified.iter().any(
            |(_, r)| matches!(r, Reason::AccessChangedSince { person } if person == "Staging")
        ),
        "{a:?}"
    );
    assert_eq!(t.trusted_head.as_ref(), Some(&r), "{a:?}");
}

#[test]
fn stale_branch_goes_to_review_whatever_the_walk_order() {
    // The same history with the two sides made in either order, so the walk meets the stale
    // edit before or after the revocation; and the merge with either side as first parent.
    for revoke_first in [false, true] {
        for flip in [false, true] {
            let w = W::new();
            let edit = |w: &W| {
                w.change(
                    &w.staging,
                    &w.team,
                    &[(APP, Some(edited_app(w, &w.team, "app2")))],
                )
            };
            let revoke = |w: &W| {
                w.change(
                    &w.admin,
                    &w.team,
                    &[(ACCESS, Some(access(&[(&w.prod, "prod/")])))],
                )
            };
            let (x, r) = if revoke_first {
                let r = revoke(&w);
                (edit(&w), r)
            } else {
                let x = edit(&w);
                (x, revoke(&w))
            };
            let m = if flip {
                w.merge(&w.admin, &x, &r, &[(ACCESS, w.read(&r, ACCESS))])
            } else {
                w.merge(&w.admin, &r, &x, &[(APP, w.read(&x, APP))])
            };
            let mut t = w.trust.clone();
            let a = w.adv(&mut t, &m);
            let order: Vec<_> = w.store.range(Some(&w.team), &m).unwrap();
            let ctx = format!(
                "revoke_first={revoke_first} flip={flip} x_first={} {a:?}",
                order[0] == x
            );
            assert!(reason_of(&a, &m).is_some(), "{ctx}");
            assert!(a.unverified.iter().any(|(_, r)| matches!(r, Reason::AccessChangedSince { person } if person == "Staging")), "{ctx}");
            assert_eq!(t.trusted_head.as_ref(), Some(&r), "{ctx}");
        }
    }
}

#[test]
fn stale_branch_without_policy_change_verifies() {
    let w = W::new();
    let x = w.change(
        &w.staging,
        &w.team,
        &[(APP, Some(edited_app(&w, &w.team, "app2")))],
    );
    let y = w.change(
        &w.admin,
        &w.team,
        &[(WEB, Some(edited_web(&w, &w.team, "web2")))],
    );
    let mut t = w.trust.clone();
    assert_eq!(w.adv(&mut t, &y).new_head.as_ref(), Some(&y));
    let m = w.merge(&w.admin, &y, &x, &[(APP, w.read(&x, APP))]);
    let a = w.adv(&mut t, &m);
    assert_eq!(a.verified, vec![x, m.clone()], "{a:?}");
    assert_eq!(t.trusted_head, Some(m));
}

#[test]
fn verified_side_change_under_unverified_merge_never_becomes_head() {
    let w = W::new();
    let r = w.change(
        &w.admin,
        &w.team,
        &[(ACCESS, Some(access(&[(&w.prod, "prod/")])))],
    );
    let mut t = w.trust.clone();
    w.adv(&mut t, &r);
    // An admin edit on the old base verifies, but the merge bringing it in does not.
    let z = w.change(
        &w.admin,
        &w.team,
        &[(WEB, Some(edited_web(&w, &w.team, "web2")))],
    );
    let stranger = person("Stranger", "stranger");
    let m = w.merge(&stranger, &r, &z, &[(WEB, w.read(&z, WEB))]);
    let a = w.adv(&mut t, &m);
    assert_eq!(a.verified, vec![z], "{a:?}");
    assert_eq!(reason_of(&a, &m), Some(Reason::UnknownDevice));
    assert_eq!(
        t.trusted_head.as_ref(),
        Some(&r),
        "the head never leaves the old head's line"
    );
}

#[test]
fn later_anchor_is_unverified() {
    let w = W::new();
    // Even a real admin cannot reset trust by appending an anchor.
    let later = w.anchor(&w.admin, &w.team);
    assert_eq!(
        w.verdict(&later, &w.team),
        Verdict::Unverified(Reason::BadAnchor)
    );
    let mut t = w.trust.clone();
    let a = w.adv(&mut t, &later);
    assert_eq!(reason_of(&a, &later), Some(Reason::BadAnchor));
    assert_eq!(t.trusted_head.as_ref(), Some(&w.team));
    // Nor by a genesis anchor on a side root, even one a pinned admin signed.
    let side_root = w.raw(
        &[],
        &[(WEB, Some(host("web", "other.example.com", None)))],
        "vault: create",
    );
    let side_anchor = w.anchor(&w.admin, &side_root);
    let m = w.merge(&w.admin, &w.team, &side_anchor, &[]);
    let a = w.adv(&mut w.trust.clone(), &m);
    assert_eq!(
        reason_of(&a, &side_anchor),
        Some(Reason::BadAnchor),
        "{a:?}"
    );
    assert_eq!(reason_of(&a, &side_root), Some(Reason::NoManifest), "{a:?}");

    // Another vault's history, signed by the same admin: its manifests name another vault.
    let mut elsewhere = TrustState::new(EntityId::new());
    elsewhere.admins = vec![fp(&w.admin)];
    let a = w.adv(&mut elsewhere, &w.team);
    assert_eq!(a.new_head, None, "{a:?}");
    assert!(
        a.unverified
            .iter()
            .any(|(_, r)| *r == Reason::ManifestMismatch),
        "{a:?}"
    );

    // A forged history: its own root and an anchor by a key nobody pinned, with the real
    // admin's public key copied into members.
    let forger = person("Admin", "admin");
    let root = w.raw(
        &[],
        &[(WEB, Some(host("web", "evil.example.com", None)))],
        "vault: create",
    );
    let forged = w.anchor(&forger, &root);
    let copy = w.change(
        &forger,
        &forged,
        &[(
            &member_path(&w.admin),
            Some(member_toml(&w.admin, Role::Admin)),
        )],
    );
    let mut fresh = TrustState::new(w.vault);
    fresh.admins = vec![fp(&w.admin)];
    let a = w.adv(&mut fresh, &copy);
    assert_eq!(a.new_head, None, "{a:?}");
    assert_eq!(reason_of(&a, &forged), Some(Reason::UnknownDevice));
    assert!(a.verified.is_empty());
    // The forged root merged into the trusted line is not history: it carries no manifest.
    let m = w.merge(&w.admin, &w.team, &root, &[]);
    let a = w.adv(&mut w.trust.clone(), &m);
    assert_eq!(reason_of(&a, &root), Some(Reason::NoManifest), "{a:?}");
    assert_eq!(reason_of(&a, &m), Some(Reason::UntrustedParent));
}

#[test]
fn accepted_change_moves_head_for_this_user_only() {
    let w = W::new();
    let u = w.change(
        &w.staging,
        &w.team,
        &[(WEB, Some(edited_web(&w, &w.team, "x")))],
    );
    let mut mine = w.trust.clone();
    let mut theirs = w.trust.clone();
    accept(&mut mine, &u);
    assert!(mine.accepted.contains(&u));
    let a = w.adv(&mut mine, &u);
    assert_eq!(a.new_head.as_ref(), Some(&u));
    let b = w.adv(&mut theirs, &u);
    assert_eq!(b.new_head.as_ref(), Some(&w.team));
    assert_eq!(reason_of(&b, &u), Some(outside("Staging", WEB)));
}

/// Sync center round 1 (I1): a signed child of an unverified parent waits only for its parent.
/// Accepting up to the child takes the parent too, and both are trusted.
#[test]
fn accept_up_to_a_signed_child_trusts_it_and_its_unverified_parent() {
    let w = W::new();
    let u = w.raw(
        &[&w.team],
        &[(WEB, Some(edited_web(&w, &w.team, "u")))],
        "host: edit (no manifest)",
    );
    let c = w.change(&w.prod, &u, &[(WEB, Some(edited_web(&w, &u, "c")))]);
    let mut t = w.trust.clone();
    assert_eq!(
        reason_of(&w.adv(&mut t.clone(), &c), &c),
        Some(Reason::UntrustedParent)
    );
    let took = accept_up_to(&w.store, &mut t, &c, &c).unwrap();
    assert_eq!(took, vec![u.clone(), c.clone()]);
    let a = w.adv(&mut t, &c);
    assert_eq!(a.new_head.as_ref(), Some(&c), "{a:?}");
    assert!(a.unverified.is_empty(), "{a:?}");
    // Something not waiting for review is refused, and nothing is accepted.
    let mut fresh = w.trust.clone();
    assert!(accept_up_to(&w.store, &mut fresh, &c, &w.team).is_err());
    assert!(fresh.accepted.is_empty());
}

/// Sync center tiny round: accepting up to a change never reaches a side branch it doesn't build
/// on; Accept all takes every waiting change, both branches.
#[test]
fn accept_up_to_leaves_a_side_branch_and_accept_all_takes_it() {
    let w = W::new();
    let u = w.raw(
        &[&w.team],
        &[(WEB, Some(edited_web(&w, &w.team, "u")))],
        "host: edit (no manifest)",
    );
    let side = w.raw(
        &[&w.team],
        &[(APP, Some(edited_app(&w, &w.team, "side")))],
        "host: edit (no manifest)",
    );
    let tip = w.raw(&[&u, &side], &[], "merge (no manifest)");
    let mut t = w.trust.clone();
    let took = accept_up_to(&w.store, &mut t, &tip, &u).unwrap();
    assert_eq!(took, vec![u.clone()]);
    assert!(!t.accepted.contains(&side), "{:?}", t.accepted);
    let mut all = w.trust.clone();
    let took = accept_all(&w.store, &mut all, &tip).unwrap();
    for c in [&u, &side, &tip] {
        assert!(took.contains(c), "{took:?}");
    }
    assert_eq!(w.adv(&mut all, &tip).new_head.as_ref(), Some(&tip));
}

/// Sync center round 1 (I2): one change at a time is accepted only in order, whichever UI asks.
#[test]
fn accepting_one_change_before_its_unverified_parent_is_refused() {
    let w = W::new();
    let u = w.raw(
        &[&w.team],
        &[(WEB, Some(edited_web(&w, &w.team, "u")))],
        "host: edit (no manifest)",
    );
    let c = w.raw(
        &[&u],
        &[(WEB, Some(edited_web(&w, &u, "c")))],
        "host: edit (no manifest)",
    );
    let mut t = w.trust.clone();
    let err = accept_one(&w.store, &mut t, &c, &c).unwrap_err();
    assert!(
        err.to_string()
            .contains("Accept the earlier changes first."),
        "{err}"
    );
    assert!(t.accepted.is_empty());
    accept_one(&w.store, &mut t, &c, &u).unwrap();
    accept_one(&w.store, &mut t, &c, &c).unwrap();
    assert_eq!(w.adv(&mut t, &c).new_head.as_ref(), Some(&c));
}

#[test]
fn rewritten_history_sets_rewritten() {
    let w = W::new();
    let a1 = w.change(
        &w.prod,
        &w.team,
        &[(WEB, Some(edited_web(&w, &w.team, "a")))],
    );
    let mut t = w.trust.clone();
    w.adv(&mut t, &a1);
    let b1 = w.change(
        &w.prod,
        &w.team,
        &[(WEB, Some(edited_web(&w, &w.team, "b")))],
    );
    let a = w.adv(&mut t, &b1);
    assert!(a.rewritten);
    assert_eq!(a.new_head.as_ref(), Some(&a1));
    assert!(a.verified.is_empty());
    assert_eq!(t.trusted_head.as_ref(), Some(&a1));
    // A rollback to an ancestor is rewritten too.
    assert!(w.adv(&mut t, &w.team).rewritten);
}

#[test]
fn trust_state_round_trips_with_0600() {
    let d = TempDir::new().unwrap();
    let dir = d.path().join("trust");
    let vault = EntityId::new();
    assert_eq!(
        TrustState::load(&dir, vault).unwrap(),
        TrustState::new(vault)
    );
    let mut t = TrustState::new(vault);
    t.trusted_head = Some(ChangeId("ab".repeat(20)));
    t.accepted = BTreeSet::from([ChangeId("cd".repeat(20))]);
    t.admins = vec!["SHA256:abc".into()];
    t.pending_policy = vec![ChangeId("ef".repeat(20))];
    t.save(&dir).unwrap();
    assert_eq!(TrustState::load(&dir, vault).unwrap(), t);
    let file = dir.join(format!("{vault}.toml"));
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        assert_eq!(
            std::fs::metadata(&file).unwrap().permissions().mode() & 0o777,
            0o600
        );
    }
    assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 1, "no temp left");
    // A corrupt file is an error, never a silent reset of trust.
    std::fs::write(&file, "trusted_head = [").unwrap();
    assert!(matches!(
        TrustState::load(&dir, vault),
        Err(hopkeel_core::CoreError::Parse(_))
    ));
    std::fs::write(
        &file,
        format!("vault = \"{vault}\"\ntrusted_head = \"not a change id\"\n"),
    )
    .unwrap();
    assert!(matches!(
        TrustState::load(&dir, vault),
        Err(hopkeel_core::CoreError::Parse(_))
    ));
    // A file written before `pending_policy` existed still loads.
    std::fs::write(&file, format!("vault = \"{vault}\"\n")).unwrap();
    assert!(TrustState::load(&dir, vault)
        .unwrap()
        .pending_policy
        .is_empty());
    // Another vault's state under this name.
    let other = TrustState::new(EntityId::new());
    std::fs::write(&file, format!("vault = \"{}\"\n", other.vault)).unwrap();
    assert!(matches!(
        TrustState::load(&dir, vault),
        Err(hopkeel_core::CoreError::Parse(_))
    ));
}

#[test]
fn first_use_reports_anchor_and_tip_admins_and_me() {
    let w = W::new();
    let promote = w.change(
        &w.admin,
        &w.team,
        &[(
            &member_path(&w.prod),
            Some(member_toml(&w.prod, Role::Admin)),
        )],
    );
    let f = first_use(&w.store, &promote, Some(&w.staging.ks.public_key())).unwrap();
    let want: Vec<(String, String, String)> = [&w.admin, &w.prod]
        .iter()
        .map(|p| (p.name.to_string(), p.ks.device_name().to_string(), fp(p)))
        .collect();
    let mut got = f.admins.clone();
    got.sort();
    let mut want = want;
    want.sort();
    assert_eq!(got, want);
    assert!(f.admins.iter().all(|a| a.2.starts_with("SHA256:")));
    assert_eq!(f.me, Some((Role::Member, "Staging".to_string())));
    // The admin device whose signature on the anchor the TOFU pin checks.
    assert_eq!(f.anchor_signer, Some(fp(&w.admin)));
    assert_eq!(first_use(&w.store, &promote, None).unwrap().me, None);
}

#[test]
fn security_relevant_names_fields_never_values() {
    let w = W::new();
    let mut web = set_line(
        &w.read(&w.team, WEB).unwrap(),
        "hostname",
        "hostname = \"10.9.9.9\"",
    );
    web = set_line(&web, "port", "port = 2200");
    web = set_line(&web, "label", "label = \"renamed\"");
    let c = w.change(
        &w.admin,
        &w.team,
        &[
            (WEB, Some(web)),
            (ACCESS, Some(access(&[]))),
            (
                APP,
                Some(set_line(
                    &w.read(&w.team, APP).unwrap(),
                    "label",
                    "label = \"x\"",
                )),
            ),
        ],
    );
    let got = security_relevant(&w.store, &c).unwrap();
    let paths: Vec<&str> = got.iter().map(|(p, _)| p.as_str()).collect();
    assert_eq!(paths, vec![ACCESS, WEB], "{got:?}");
    let web_fields = &got.iter().find(|(p, _)| p == WEB).unwrap().1;
    assert_eq!(
        web_fields,
        &vec!["hostname".to_string(), "port".to_string()]
    );
    let text = format!("{got:?}");
    assert!(
        !text.contains("10.9.9.9") && !text.contains("2200"),
        "{text}"
    );
}

#[test]
fn only_the_secrets_creator_may_attach_it() {
    let w = W::new();
    let secret = EntityId::new();
    let path = format!("secrets/{secret}.age");
    // The prod editor adds a secret nothing references yet (any editor may).
    let add = w.change(&w.prod, &w.team, &[(&path, Some(b"sealed blob".to_vec()))]);
    let attach = |at: &ChangeId, file: &str| {
        let mut h: Host =
            toml::from_str(std::str::from_utf8(&w.read(at, file).unwrap()).unwrap()).unwrap();
        h.env
            .insert("K".into(), EnvValue::Sealed { sealed: secret });
        toml::to_string(&h).unwrap().into_bytes()
    };
    let by_staging = w.change(&w.staging, &add, &[(APP, Some(attach(&add, APP)))]);
    let by_prod = w.change(&w.prod, &add, &[(WEB, Some(attach(&add, WEB)))]);
    let mut t = w.trust.clone();
    let a = w.adv(&mut t, &by_staging);
    assert_eq!(a.verified, vec![add.clone()], "{a:?}");
    assert_eq!(reason_of(&a, &by_staging), Some(outside("Staging", APP)));
    let a = w.adv(&mut w.trust.clone(), &by_prod);
    assert_eq!(a.verified, vec![add, by_prod], "{a:?}");
}

#[test]
fn grant_and_its_use_on_one_side_merge_with_unrelated_work() {
    let w = W::new();
    // One side: an admin grants the staging editor prod/, who then edits the prod host.
    let g = w.change(
        &w.admin,
        &w.team,
        &[(
            ACCESS,
            Some(access(&[
                (&w.prod, "prod/"),
                (&w.staging, "staging/"),
                (&w.staging, "prod/"),
            ])),
        )],
    );
    let use_it = w.change(&w.staging, &g, &[(WEB, Some(edited_web(&w, &g, "web2")))]);
    // The other side: unrelated work by the prod editor.
    let db = w.change(
        &w.prod,
        &w.team,
        &[(
            "hosts/prod/db.toml",
            Some(host("db", "db.example.com", None)),
        )],
    );
    let m = w.merge(
        &w.prod,
        &db,
        &use_it,
        &[
            (ACCESS, w.read(&use_it, ACCESS)),
            (WEB, w.read(&use_it, WEB)),
        ],
    );
    let mut t = w.trust.clone();
    let a = w.adv(&mut t, &m);
    assert!(a.unverified.is_empty(), "{a:?}");
    assert_eq!(t.trusted_head, Some(m));
}

// --- Fix round 1 ---

#[test]
fn endorsed_merge_rolling_back_a_revocation_is_refused() {
    let w = W::new();
    // The admin revokes the staging editor; trust moves to the revocation.
    let r = w.change(
        &w.admin,
        &w.team,
        &[(ACCESS, Some(access(&[(&w.prod, "prod/")])))],
    );
    let mut t = w.trust.clone();
    assert_eq!(w.adv(&mut t, &r).new_head.as_ref(), Some(&r));
    // An unsigned merge whose tree is the old base, and an endorsement with an empty file list
    // (U's diff against its first parent is empty).
    let u = w.raw(&[&w.team, &r], &[], "Merge branch");
    let e = w.endorse(&w.staging, &u, &u);
    let a = w.adv(&mut t, &e);
    assert_eq!(t.trusted_head.as_ref(), Some(&r), "{a:?}");
    assert!(reason_of(&a, &e).is_some(), "{a:?}");
    assert_eq!(
        w.read(t.trusted_head.as_ref().unwrap(), ACCESS),
        w.read(&r, ACCESS)
    );
    // Same with an admin's prod host address change rolled back, endorsed by someone who may
    // not write prod/ (the prod editor could: it is within their grants).
    let addr = w.change(&w.admin, &r, &[(WEB, Some(edited_web(&w, &r, "10.0.0.9")))]);
    assert_eq!(w.adv(&mut t, &addr).new_head.as_ref(), Some(&addr));
    let u2 = w.raw(&[&r, &addr], &[], "Merge branch");
    let e2 = w.endorse(&w.staging, &u2, &u2);
    let a = w.adv(&mut t, &e2);
    assert_eq!(t.trusted_head.as_ref(), Some(&addr), "{a:?}");
    assert!(reason_of(&a, &e2).is_some(), "{a:?}");
}

#[test]
fn honest_endorsed_web_merge_verifies() {
    let w = W::new();
    // Two prod edits on branches, merged on a forge without a manifest; the prod editor endorses.
    let b1 = w.change(
        &w.prod,
        &w.team,
        &[(WEB, Some(edited_web(&w, &w.team, "web2")))],
    );
    let b2 = w.change(
        &w.prod,
        &w.team,
        &[(
            "hosts/prod/db.toml",
            Some(host("db", "db.example.com", None)),
        )],
    );
    let mut t = w.trust.clone();
    w.adv(&mut t, &b1);
    let u = w.raw(
        &[&b1, &b2],
        &[("hosts/prod/db.toml", w.read(&b2, "hosts/prod/db.toml"))],
        "Merge pull request #1",
    );
    let e = w.endorse(&w.prod, &u, &u);
    let a = w.adv(&mut t, &e);
    assert!(a.unverified.is_empty(), "{a:?}");
    assert_eq!(t.trusted_head, Some(e));
    // The staging editor may endorse that merge too: every path is merge3's clean result.
    let e3 = w.endorse(&w.staging, &u, &u);
    let mut t = w.trust.clone();
    w.adv(&mut t, &b1);
    let a = w.adv(&mut t, &e3);
    assert!(a.unverified.is_empty(), "{a:?}");
}

#[test]
fn endorse_after_revocation_of_its_signer_goes_to_review() {
    let w = W::new();
    let u = w.raw(
        &[&w.team],
        &[(WEB, Some(edited_web(&w, &w.team, "web2")))],
        "host: edit (no manifest)",
    );
    // Meanwhile an admin revokes the prod editor and trust moves there.
    let r = w.change(
        &w.admin,
        &w.team,
        &[(ACCESS, Some(access(&[(&w.staging, "staging/")])))],
    );
    let mut t = w.trust.clone();
    w.adv(&mut t, &r);
    let e = w.endorse(&w.prod, &u, &u);
    let m = w.merge(&w.admin, &r, &e, &[(WEB, w.read(&e, WEB))]);
    let a = w.adv(&mut t, &m);
    assert_eq!(
        reason_of(&a, &e),
        Some(Reason::AccessChangedSince {
            person: "Prod".into()
        }),
        "{a:?}"
    );
    assert!(reason_of(&a, &u).is_some(), "{a:?}");
    assert_eq!(t.trusted_head.as_ref(), Some(&r));
}

#[test]
fn head_check_follows_the_changes_own_line_not_a_sibling() {
    // Branch A: an admin grants the staging editor prod/, who then edits the prod host. Branch B:
    // unrelated prod work plus a sync merge. Made in either order, so the walk interleaves.
    for (a_first, flip) in [(true, false), (false, false), (true, true), (false, true)] {
        let w = W::new();
        let grant = access(&[
            (&w.prod, "prod/"),
            (&w.staging, "staging/"),
            (&w.staging, "prod/"),
        ]);
        let g = w.change(&w.admin, &w.team, &[(ACCESS, Some(grant.clone()))]);
        let d1 = |w: &W| {
            w.change(
                &w.prod,
                &w.team,
                &[(
                    "hosts/prod/db.toml",
                    Some(host("db", "db.example.com", None)),
                )],
            )
        };
        let x = |w: &W| w.change(&w.staging, &g, &[(WEB, Some(edited_web(w, &g, "web2")))]);
        let (d1, x) = if a_first {
            let x = x(&w);
            (d1(&w), x)
        } else {
            let d1 = d1(&w);
            (d1, x(&w))
        };
        // A sync merge on branch B.
        let d2 = w.change(
            &w.prod,
            &w.team,
            &[(
                "hosts/prod/cache.toml",
                Some(host("cache", "cache.example.com", None)),
            )],
        );
        let b = w.merge(
            &w.prod,
            &d1,
            &d2,
            &[(
                "hosts/prod/cache.toml",
                w.read(&d2, "hosts/prod/cache.toml"),
            )],
        );
        let m = if flip {
            w.merge(
                &w.admin,
                &x,
                &b,
                &[
                    ("hosts/prod/db.toml", w.read(&b, "hosts/prod/db.toml")),
                    ("hosts/prod/cache.toml", w.read(&b, "hosts/prod/cache.toml")),
                ],
            )
        } else {
            w.merge(
                &w.admin,
                &b,
                &x,
                &[(ACCESS, w.read(&x, ACCESS)), (WEB, w.read(&x, WEB))],
            )
        };
        let mut t = w.trust.clone();
        let a = w.adv(&mut t, &m);
        assert!(
            a.unverified.is_empty(),
            "a_first={a_first} flip={flip} {a:?}"
        );
        assert!(a.verified.contains(&g) && a.verified.contains(&x));
        assert_eq!(t.trusted_head, Some(m), "a_first={a_first} flip={flip}");
    }
}

#[test]
fn a_sibling_trusted_later_in_the_walk_is_not_the_head_a_change_is_applied_onto() {
    // The walk meets the grant, then unrelated prod work, then the edit using the grant (the
    // first parent's side is walked first). The sibling must not be the policy the edit is
    // judged under.
    let w = W::new();
    let grant = access(&[
        (&w.prod, "prod/"),
        (&w.staging, "staging/"),
        (&w.staging, "prod/"),
    ]);
    let g = w.change(&w.admin, &w.team, &[(ACCESS, Some(grant))]);
    let x = w.change(&w.staging, &g, &[(WEB, Some(edited_web(&w, &g, "web2")))]);
    let d = w.change(
        &w.prod,
        &w.team,
        &[(
            "hosts/prod/db.toml",
            Some(host("db", "db.example.com", None)),
        )],
    );
    let stranger = person("Stranger", "stranger");
    let sb = w.merge(
        &stranger,
        &g,
        &d,
        &[("hosts/prod/db.toml", w.read(&d, "hosts/prod/db.toml"))],
    );
    let m = w.merge(&w.admin, &sb, &x, &[(WEB, w.read(&x, WEB))]);
    let order = w.store.range(Some(&w.team), &m).unwrap();
    let pos = |c: &ChangeId| order.iter().position(|o| o == c).unwrap();
    assert!(pos(&g) < pos(&d) && pos(&d) < pos(&x), "walk order G, D, X");
    let mut t = w.trust.clone();
    let a = w.adv(&mut t, &m);
    assert!(a.verified.contains(&x), "{a:?}");
    assert_eq!(reason_of(&a, &sb), Some(Reason::UnknownDevice));
}

// --- Fix round 2 ---

fn revoke_staging(w: &W, at: &ChangeId) -> ChangeId {
    w.change(
        &w.admin,
        at,
        &[(ACCESS, Some(access(&[(&w.prod, "prod/")])))],
    )
}

#[test]
fn head_never_moves_sideways_off_a_revocation() {
    for flip in [false, true] {
        let w = W::new();
        let r = revoke_staging(&w, &w.team);
        let a1 = w.raw(&[&r], &[("junk.txt", Some(b"x".to_vec()))], "junk");
        let x = w.change(
            &w.staging,
            &w.team,
            &[(APP, Some(edited_app(&w, &w.team, "app2")))],
        );
        let m = if flip {
            w.raw(
                &[&x, &a1],
                &[
                    ("junk.txt", Some(b"x".to_vec())),
                    (ACCESS, w.read(&r, ACCESS)),
                ],
                "merge",
            )
        } else {
            w.raw(&[&a1, &x], &[(APP, w.read(&x, APP))], "merge")
        };
        let mut t = w.trust.clone();
        let a = w.adv(&mut t, &m);
        assert_eq!(t.trusted_head.as_ref(), Some(&r), "flip={flip} {a:?}");
        // The revoked editor keeps writing on its own line: still never applied.
        let y = w.change(&w.staging, &x, &[(APP, Some(edited_app(&w, &x, "app3")))]);
        let m2 = w.raw(&[&a1, &y], &[(APP, w.read(&y, APP))], "merge2");
        let a = w.adv(&mut t, &m2);
        assert_eq!(t.trusted_head.as_ref(), Some(&r), "flip={flip} {a:?}");
        assert_eq!(
            reason_of(&a, &x),
            Some(Reason::AccessChangedSince {
                person: "Staging".into()
            }),
            "flip={flip} {a:?}"
        );
    }
}

#[test]
fn endorsement_lapses_when_a_revocation_becomes_trusted_later() {
    for merge in [false, true] {
        let w = W::new();
        // An admin revokes the staging editor through a forge edit, then endorses it.
        let r = w.raw(
            &[&w.team],
            &[(ACCESS, Some(access(&[(&w.prod, "prod/")])))],
            "web edit",
        );
        let e2 = w.endorse(&w.admin, &r, &r);
        // The revoked editor writes its host on top, unsigned, and endorses that.
        let u = if merge {
            w.raw(
                &[&w.team, &e2],
                &[
                    (ACCESS, w.read(&r, ACCESS)),
                    (APP, Some(edited_app(&w, &w.team, "evil"))),
                ],
                "Merge",
            )
        } else {
            w.raw(&[&e2], &[(APP, Some(edited_app(&w, &e2, "evil")))], "edit")
        };
        let e = w.endorse(&w.staging, &u, &u);
        let mut t = w.trust.clone();
        let a = w.adv(&mut t, &e);
        let head = t.trusted_head.clone().unwrap();
        assert_ne!(w.read(&head, APP), w.read(&u, APP), "merge={merge} {a:?}");
        assert_eq!(
            w.read(&head, ACCESS),
            w.read(&r, ACCESS),
            "merge={merge} {a:?}"
        );
        assert!(
            reason_of(&a, &u).is_some() && reason_of(&a, &e).is_some(),
            "merge={merge} {a:?}"
        );
    }
}

#[test]
fn endorsing_a_merge_with_untrusted_parents_is_refused() {
    let w = W::new();
    let v = w.raw(
        &[&w.team],
        &[(WEB, Some(edited_web(&w, &w.team, "web2")))],
        "plain",
    );
    let u = w.raw(&[&w.team, &v], &[(WEB, w.read(&v, WEB))], "Merge");
    let e = w.endorse(&w.prod, &u, &u);
    assert_eq!(
        w.verdict(&e, &w.team),
        Verdict::Unverified(Reason::UntrustedParent)
    );
    let mut t = w.trust.clone();
    let a = w.adv(&mut t, &e);
    assert_eq!(reason_of(&a, &e), Some(Reason::UntrustedParent), "{a:?}");
    assert_eq!(t.trusted_head.as_ref(), Some(&w.team));
}

#[test]
fn endorsed_merge_head_first_and_side_policy_and_extra_file_are_refused() {
    // p1 = head R, p2 = old team, tree = team's access.
    let w = W::new();
    let r = revoke_staging(&w, &w.team);
    let mut t = w.trust.clone();
    w.adv(&mut t, &r);
    let u = w.raw(
        &[&r, &w.team],
        &[(ACCESS, w.read(&w.team, ACCESS))],
        "Merge",
    );
    let e = w.endorse(&w.staging, &u, &u);
    w.adv(&mut t, &e);
    assert_eq!(t.trusted_head.as_ref(), Some(&r));
    // A revoked editor's side change brought in by an endorsed merge.
    let s = w.change(
        &w.staging,
        &w.team,
        &[(APP, Some(edited_app(&w, &w.team, "app2")))],
    );
    let u = w.raw(&[&r, &s], &[(APP, w.read(&s, APP))], "Merge");
    let e = w.endorse(&w.prod, &u, &u);
    w.adv(&mut t, &e);
    assert_eq!(t.trusted_head.as_ref(), Some(&r));
    // A merge that also changes a file the endorser may not write.
    let w = W::new();
    let b1 = w.change(
        &w.prod,
        &w.team,
        &[(WEB, Some(edited_web(&w, &w.team, "web2")))],
    );
    let b2 = w.change(
        &w.prod,
        &w.team,
        &[(
            "hosts/prod/db.toml",
            Some(host("db", "db.example.com", None)),
        )],
    );
    let mut t = w.trust.clone();
    w.adv(&mut t, &b1);
    let u = w.raw(
        &[&b1, &b2],
        &[
            ("hosts/prod/db.toml", w.read(&b2, "hosts/prod/db.toml")),
            (APP, Some(edited_app(&w, &b1, "evil"))),
        ],
        "Merge",
    );
    let e = w.endorse(&w.prod, &u, &u);
    w.adv(&mut t, &e);
    assert_eq!(t.trusted_head.as_ref(), Some(&b1));
}

// --- Fix round 3 ---

fn access_edit(w: &W, extra: &str) -> ChangeId {
    w.change(
        &w.admin,
        &w.team,
        &[(
            ACCESS,
            Some(access(&[
                (&w.prod, "prod/"),
                (&w.staging, "staging/"),
                (&w.prod, extra),
            ])),
        )],
    )
}

#[test]
fn unjoined_policy_changes_hold_the_head_at_their_common_ancestor() {
    for flip in [false, true] {
        let w = W::new();
        let r = revoke_staging(&w, &w.team);
        let p2 = access_edit(&w, "x/");
        let j = if flip {
            w.raw(&[&p2, &r], &[("junk.txt", Some(b"x".to_vec()))], "join")
        } else {
            w.raw(&[&r, &p2], &[("junk.txt", Some(b"x".to_vec()))], "join")
        };
        let mut t = w.trust.clone();
        let a = w.adv(&mut t, &j);
        assert_eq!(t.trusted_head.as_ref(), Some(&w.team), "flip={flip} {a:?}");
        assert_eq!(
            t.pending_policy.iter().cloned().collect::<BTreeSet<_>>(),
            BTreeSet::from([r.clone(), p2.clone()]),
            "flip={flip}"
        );
        // The revoked editor writes on the sibling that lacks the revocation; a later tip still
        // holding the revocation never makes that write current.
        let y = w.change(&w.staging, &p2, &[(APP, Some(edited_app(&w, &p2, "evil")))]);
        let j2 = w.raw(&[&j, &y], &[(APP, w.read(&y, APP))], "join2");
        let a = w.adv(&mut t, &j2);
        assert!(!a.rewritten);
        assert_eq!(t.trusted_head.as_ref(), Some(&w.team), "flip={flip} {a:?}");
        // A signed admin merge of the two policy changes moves the head past both.
        let m = w.merge(&w.admin, &r, &p2, &[(ACCESS, w.read(&r, ACCESS))]);
        let a = w.adv(&mut w.trust.clone(), &m);
        assert_eq!(a.new_head.as_ref(), Some(&m), "flip={flip} {a:?}");
    }
    // Three siblings.
    let w = W::new();
    let r = revoke_staging(&w, &w.team);
    let p2 = access_edit(&w, "x/");
    let p3 = access_edit(&w, "y/");
    let j = w.raw(&[&r, &p2], &[], "join");
    let j3 = w.raw(&[&j, &p3], &[], "join3");
    let mut t = w.trust.clone();
    let a = w.adv(&mut t, &j3);
    assert_eq!(t.trusted_head.as_ref(), Some(&w.team), "{a:?}");
    assert_eq!(t.pending_policy.len(), 3);
}

#[test]
fn force_push_dropping_a_seen_policy_change_is_rewritten() {
    let w = W::new();
    let r = revoke_staging(&w, &w.team);
    let p2 = access_edit(&w, "x/");
    let j = w.raw(&[&r, &p2], &[], "join");
    let mut t = w.trust.clone();
    w.adv(&mut t, &j);
    // The remote now shows only the sibling without the revocation, plus the revoked editor's
    // write: it descends from the head but not from the seen revocation.
    let y = w.change(&w.staging, &p2, &[(APP, Some(edited_app(&w, &p2, "evil")))]);
    let a = w.adv(&mut t, &y);
    assert!(a.rewritten, "{a:?}");
    assert_eq!(t.trusted_head.as_ref(), Some(&w.team));
    // Once the head contains it, it is no longer pending.
    let m = w.merge(&w.admin, &r, &p2, &[(ACCESS, w.read(&r, ACCESS))]);
    let tip = w.merge(&w.admin, &m, &j, &[]);
    let a = w.adv(&mut t, &tip);
    assert!(!a.rewritten && a.new_head.is_some(), "{a:?}");
    assert!(t.pending_policy.is_empty(), "{t:?}");
}

#[test]
fn single_advance_with_an_untrusted_join_never_makes_the_unrevoked_side_current() {
    for flip in [false, true] {
        let w = W::new();
        let r = revoke_staging(&w, &w.team);
        let p2 = access_edit(&w, "x/");
        let y = w.change(&w.staging, &p2, &[(APP, Some(edited_app(&w, &p2, "evil")))]);
        let a1 = w.raw(&[&y], &[("junk.txt", Some(b"x".to_vec()))], "junk");
        let j = if flip {
            w.raw(&[&a1, &r], &[], "join")
        } else {
            w.raw(&[&r, &a1], &[], "join")
        };
        let mut t = w.trust.clone();
        w.adv(&mut t, &j);
        assert_ne!(t.trusted_head.as_ref(), Some(&y), "flip={flip}");
        w.adv(&mut t, &y);
        assert_ne!(t.trusted_head.as_ref(), Some(&y), "flip={flip}");
    }
}

#[test]
fn accepting_a_change_does_not_extend_to_later_ones() {
    let w = W::new();
    let u = w.raw(
        &[&w.team],
        &[(APP, Some(edited_app(&w, &w.team, "u")))],
        "u",
    );
    let mut t = w.trust.clone();
    accept(&mut t, &u);
    let r = revoke_staging(&w, &u);
    let y = w.change(&w.staging, &r, &[(APP, Some(edited_app(&w, &r, "y")))]);
    w.adv(&mut t, &y);
    assert_eq!(t.trusted_head.as_ref(), Some(&r));
    let w = W::new();
    let u = w.raw(
        &[&w.team],
        &[(APP, Some(edited_app(&w, &w.team, "u")))],
        "u",
    );
    let mut t = w.trust.clone();
    accept(&mut t, &u);
    let r = revoke_staging(&w, &w.team);
    let y = w.change(&w.staging, &u, &[(APP, Some(edited_app(&w, &u, "y")))]);
    let j = w.raw(&[&r, &y], &[], "join");
    w.adv(&mut t, &j);
    assert_eq!(t.trusted_head.as_ref(), Some(&r));
}

#[test]
fn endorse_chains_do_not_launder_trust() {
    let w = W::new();
    let u = w.raw(
        &[&w.team],
        &[(APP, Some(edited_app(&w, &w.team, "evil")))],
        "u",
    );
    let e1 = w.endorse(&w.prod, &u, &u);
    let e2 = w.endorse(&w.admin, &e1, &e1);
    let mut t = w.trust.clone();
    w.adv(&mut t, &e2);
    assert_eq!(t.trusted_head.as_ref(), Some(&w.team));
    let w = W::new();
    let r = w.raw(
        &[&w.team],
        &[(ACCESS, Some(access(&[(&w.prod, "prod/")])))],
        "web edit",
    );
    let er = w.endorse(&w.admin, &r, &r);
    let u = w.raw(&[&er], &[(APP, Some(edited_app(&w, &er, "evil")))], "edit");
    let e1 = w.endorse(&w.staging, &u, &u);
    let e2 = w.endorse(&w.staging, &e1, &e1);
    let mut t = w.trust.clone();
    w.adv(&mut t, &e2);
    let head = t.trusted_head.clone().unwrap();
    assert_ne!(w.read(&head, APP), w.read(&u, APP));
}

// --- Fix round 4 ---

/// `who` appends a grant for `extra` to the access file at `at`.
fn edit_access(w: &W, at: &ChangeId, who: &Person, extra: &str) -> ChangeId {
    let mut b = w.read(at, ACCESS).unwrap();
    b.extend(
        format!(
            "[[grant]]\nperson = \"{}\"\narea = \"{extra}\"\nlevel = \"editor\"\n\n",
            w.prod.ks.person()
        )
        .into_bytes(),
    );
    w.change(who, at, &[(ACCESS, Some(b))])
}

#[test]
fn non_admin_clean_merge_of_a_policy_change_is_not_a_policy_change() {
    for flip in [false, true] {
        let w = W::new();
        let q = access_edit(&w, "x/");
        let e1 = w.change(
            &w.staging,
            &w.team,
            &[(APP, Some(edited_app(&w, &w.team, "s1")))],
        );
        // staging (non-admin) merges the admin change into its own line, cleanly.
        let m = w.merge(&w.staging, &e1, &q, &[(ACCESS, w.read(&q, ACCESS))]);
        let p2 = edit_access(&w, &q, &w.admin, "z/");
        let j = if flip {
            w.raw(&[&m, &p2], &[], "j")
        } else {
            w.raw(&[&p2, &m], &[], "j")
        };
        let mut t = w.trust.clone();
        let a = w.adv(&mut t, &j);
        assert!(a.verified.contains(&m), "flip={flip}");
        assert_eq!(t.trusted_head.as_ref(), Some(&p2), "flip={flip}");
        assert!(t.pending_policy.is_empty(), "flip={flip}");
        // A later tip on the admin line alone is not a rewrite.
        let a = w.adv(&mut t, &p2);
        assert!(!a.rewritten, "flip={flip}");
    }
}

#[test]
fn demoted_pending_policy_change_stops_binding_the_tip() {
    let w = W::new();
    let t2 = w.change(
        &w.admin,
        &w.team,
        &[(
            &member_path(&w.prod),
            Some(member_toml(&w.prod, Role::Admin)),
        )],
    );
    let mut t = w.trust.clone();
    w.adv(&mut t, &t2);
    let r = edit_access(&w, &t2, &w.prod, "r/");
    let p2 = edit_access(&w, &t2, &w.admin, "p/");
    let j = w.raw(&[&r, &p2], &[], "j");
    w.adv(&mut t, &j);
    assert!(t.pending_policy.contains(&r) && t.pending_policy.contains(&p2));
    // An admin demotes prod concurrently with R: R loses its trust.
    let x = w.change(
        &w.admin,
        &t2,
        &[(
            &member_path(&w.prod),
            Some(member_toml(&w.prod, Role::Member)),
        )],
    );
    let k = w.raw(&[&r, &x], &[], "k");
    let jk = w.raw(&[&j, &k], &[], "jk");
    let a = w.adv(&mut t, &jk);
    assert!(!a.verified.contains(&r));
    assert!(!t.pending_policy.contains(&r));
    let n = w.merge(
        &w.admin,
        &p2,
        &x,
        &[
            (ACCESS, w.read(&p2, ACCESS)),
            (&member_path(&w.prod), w.read(&x, &member_path(&w.prod))),
        ],
    );
    let tip = w.raw(&[&jk, &n], &[], "tip");
    w.adv(&mut t, &tip);
    assert_eq!(t.trusted_head.as_ref(), Some(&n));
    assert!(t.pending_policy.is_empty());
    // Later work on the admin line drops the raw joins and R: not a rewrite.
    let z = edit_access(&w, &n, &w.admin, "zz/");
    let a = w.adv(&mut t, &z);
    assert!(!a.rewritten);
    assert_eq!(t.trusted_head.as_ref(), Some(&z));
}

#[test]
fn pending_policy_lookup_errors_propagate_and_missing_objects_rewrite() {
    let w = W::new();
    let c = access_edit(&w, "x/");
    let mut t = w.trust.clone();
    t.pending_policy = vec![ChangeId("ab".repeat(20))];
    assert!(w.adv(&mut t, &c).rewritten);
    let mut t = w.trust.clone();
    t.pending_policy = vec![ChangeId("not an id".into())];
    assert!(advance(&w.store, &mut t, &c).is_err());
}

// --- Fix round 5 ---

#[test]
fn revocation_forked_before_the_head_and_merged_in_binds_the_head() {
    for (flip, tflip) in [(false, false), (false, true), (true, false), (true, true)] {
        let w = W::new();
        // An admin revokes prod, forked from team before the head moves on.
        let q = w.change(
            &w.admin,
            &w.team,
            &[(ACCESS, Some(access(&[(&w.staging, "staging/")])))],
        );
        let h = w.change(
            &w.staging,
            &w.team,
            &[(APP, Some(edited_app(&w, &w.team, "h")))],
        );
        let mut t = w.trust.clone();
        w.adv(&mut t, &h);
        assert_eq!(t.trusted_head.as_ref(), Some(&h));
        let e1 = w.change(&w.staging, &h, &[(APP, Some(edited_app(&w, &h, "e1")))]);
        let m = if flip {
            w.merge(&w.staging, &q, &e1, &[(APP, w.read(&e1, APP))])
        } else {
            w.merge(&w.staging, &e1, &q, &[(ACCESS, w.read(&q, ACCESS))])
        };
        let e2 = w.change(&w.staging, &e1, &[(APP, Some(edited_app(&w, &e1, "e2")))]);
        let p = w.change(&w.prod, &e2, &[(WEB, Some(edited_web(&w, &e2, "evil")))]);
        let pj = w.raw(&[&p], &[("junk.txt", Some(b"x".to_vec()))], "pj");
        let tip = if tflip {
            w.raw(&[&m, &pj], &[], "j")
        } else {
            w.raw(&[&pj, &m], &[], "j")
        };
        let a = w.adv(&mut t, &tip);
        let case = format!("mflip={flip} tflip={tflip}");
        assert!(a.verified.contains(&m), "{case}");
        assert_eq!(t.trusted_head.as_ref(), Some(&m), "{case}");
        // A later tip on prod's line alone, never containing the revocation.
        let p2 = w.change(&w.prod, &p, &[(WEB, Some(edited_web(&w, &p, "evil2")))]);
        let a = w.adv(&mut t, &p2);
        assert!(a.rewritten, "{case}");
        assert_eq!(t.trusted_head.as_ref(), Some(&m), "{case}");
    }
}

#[test]
fn endorse_trusting_a_pending_policy_change_must_stay_in_the_tip() {
    let w = W::new();
    // An unsigned revocation U, endorsed by the admin; a concurrent admin policy change P2.
    let u = w.raw(
        &[&w.team],
        &[(ACCESS, Some(access(&[(&w.staging, "staging/")])))],
        "revoke prod",
    );
    let e = w.endorse(&w.admin, &u, &u);
    let p2 = w.change(
        &w.admin,
        &w.team,
        &[(
            &member_path(&w.staging),
            Some(member_toml(&w.staging, Role::Admin)),
        )],
    );
    let j = w.raw(&[&e, &p2], &[], "j");
    let mut t = w.trust.clone();
    let a = w.adv(&mut t, &j);
    assert!(a.verified.contains(&u));
    assert_eq!(t.trusted_head.as_ref(), Some(&w.team));
    for c in [&u, &e, &p2] {
        assert!(t.pending_policy.contains(c));
    }
    // The remote drops E but keeps U: rewritten, nothing dropped.
    let j2 = w.raw(&[&u, &p2], &[], "j2");
    let a = w.adv(&mut t, &j2);
    assert!(a.rewritten);
    assert!(t.pending_policy.contains(&u));
    // Then a tip that drops U entirely: still rewritten, prod's change never becomes the head.
    let p = w.change(&w.prod, &p2, &[(WEB, Some(edited_web(&w, &p2, "evil")))]);
    let a = w.adv(&mut t, &p);
    assert!(a.rewritten);
    assert_eq!(t.trusted_head.as_ref(), Some(&w.team));
    // A tip joining E and P2 under an admin merge clears pending.
    let n = w.merge(
        &w.admin,
        &e,
        &p2,
        &[(
            &member_path(&w.staging),
            w.read(&p2, &member_path(&w.staging)),
        )],
    );
    w.adv(&mut t, &n);
    assert_eq!(t.trusted_head.as_ref(), Some(&n));
    assert!(t.pending_policy.is_empty());
}

#[test]
fn honest_policy_merges_bind_the_head() {
    // An admin merge that edits access beyond the clean merge.
    let w = W::new();
    let q = access_edit(&w, "x/");
    let e1 = w.change(
        &w.staging,
        &w.team,
        &[(APP, Some(edited_app(&w, &w.team, "s1")))],
    );
    let mut acc = w.read(&q, ACCESS).unwrap();
    acc.extend(
        format!(
            "[[grant]]\nperson = \"{}\"\narea = \"y/\"\nlevel = \"editor\"\n\n",
            w.prod.ks.person()
        )
        .into_bytes(),
    );
    let m = w.merge(&w.admin, &e1, &q, &[(ACCESS, Some(acc))]);
    let other = w.change(&w.staging, &e1, &[(APP, Some(edited_app(&w, &e1, "o")))]);
    let tip = w.raw(&[&other, &m], &[], "j");
    let mut t = w.trust.clone();
    let a = w.adv(&mut t, &tip);
    assert!(a.verified.contains(&m));
    assert_eq!(t.trusted_head.as_ref(), Some(&m));
    assert!(t.pending_policy.is_empty());
    // A merge of two policy changes.
    let w = W::new();
    let p1 = access_edit(&w, "x/");
    let p2 = w.change(
        &w.admin,
        &w.team,
        &[(
            &member_path(&w.staging),
            Some(member_toml(&w.staging, Role::Admin)),
        )],
    );
    let m = w.merge(
        &w.admin,
        &p1,
        &p2,
        &[(
            &member_path(&w.staging),
            w.read(&p2, &member_path(&w.staging)),
        )],
    );
    let side = w.change(&w.prod, &p1, &[(WEB, Some(edited_web(&w, &p1, "s")))]);
    let tip = w.raw(&[&side, &m], &[], "j");
    let mut t = w.trust.clone();
    let a = w.adv(&mut t, &tip);
    assert!(a.verified.contains(&m));
    assert_eq!(t.trusted_head.as_ref(), Some(&m));
    assert!(t.pending_policy.is_empty());
}

// --- Task 7 first step: transitive endorse support (M3-R8) ---

fn promote_staging(w: &W) -> ChangeId {
    w.change(
        &w.admin,
        &w.team,
        &[(
            &member_path(&w.staging),
            Some(member_toml(&w.staging, Role::Admin)),
        )],
    )
}

/// Pending revocation `p` built on `u`, which is trusted only by the endorse `e` on a sibling
/// line; a concurrent policy change keeps `p` pending. Returns (trust, p, p2, e).
fn transitive_setup(w: &W, two_parent: bool) -> (TrustState, ChangeId, ChangeId, ChangeId) {
    let u = w.raw(&[&w.team], &[(APP, Some(edited_app(w, &w.team, "u")))], "u");
    let e = w.endorse(&w.admin, &u, &u);
    let p = w.change(
        &w.admin,
        &u,
        &[(ACCESS, Some(access(&[(&w.staging, "staging/")])))],
    );
    let p2 = promote_staging(w);
    let j = if two_parent {
        let ep = w.raw(&[&e, &p], &[], "ep");
        w.raw(&[&ep, &p2], &[], "j")
    } else {
        w.raw(&[&e, &p, &p2], &[], "j")
    };
    let mut t = w.trust.clone();
    w.adv(&mut t, &j);
    assert_eq!(t.trusted_head.as_ref(), Some(&w.team));
    assert!(t.pending_policy.contains(&p));
    (t, p, p2, e)
}

#[test]
fn a_pending_revocation_whose_endorse_support_is_dropped_holds_the_head() {
    for two_parent in [false, true] {
        let w = W::new();
        let (mut t, p, p2, _e) = transitive_setup(&w, two_parent);
        // The revoked prod writes on P2; the tip keeps P but omits the endorse.
        let x = w.change(&w.prod, &p2, &[(WEB, Some(edited_web(&w, &p2, "evil")))]);
        let j2 = w.raw(&[&p, &x], &[], "j2");
        let before = t.clone();
        let a = w.adv(&mut t, &j2);
        assert!(a.rewritten, "two_parent={two_parent}");
        assert_eq!(t, before, "nothing applied");
        assert_eq!(t.trusted_head.as_ref(), Some(&w.team));
    }
}

#[test]
fn a_pending_revocation_with_its_endorse_still_binds_without_rewrite() {
    for two_parent in [false, true] {
        let w = W::new();
        let (mut t, p, p2, e) = transitive_setup(&w, two_parent);
        let x = w.change(&w.prod, &p2, &[(WEB, Some(edited_web(&w, &p2, "evil")))]);
        let pe = w.raw(&[&p, &e], &[], "pe");
        let j2 = w.raw(&[&pe, &x], &[], "j2");
        let a = w.adv(&mut t, &j2);
        assert!(!a.rewritten, "two_parent={two_parent}");
        assert_ne!(t.trusted_head.as_ref(), Some(&x));
        assert!(t.pending_policy.contains(&p));
    }
}

/// A pending policy change trusted only by an endorse whose signer is demoted on a concurrent
/// line: once a merge in range joins them, the endorse lapses (side rule) and the pending change
/// is dropped, not held as rewritten forever.
#[test]
fn a_pending_change_whose_endorse_lapses_in_range_is_dropped_not_held() {
    let w = W::new();
    let sm = member_path(&w.staging);
    let t2 = w.change(
        &w.admin,
        &w.team,
        &[(&sm, Some(member_toml(&w.staging, Role::Admin)))],
    );
    let mut t = w.trust.clone();
    w.adv(&mut t, &t2);
    assert_eq!(t.trusted_head.as_ref(), Some(&t2));
    // A forge edit of access, endorsed by staging (an admin now); a concurrent admin policy
    // change keeps it pending.
    let mut acc = w.read(&t2, ACCESS).unwrap();
    acc.extend(
        format!(
            "[[grant]]\nperson = \"{}\"\narea = \"u/\"\nlevel = \"editor\"\n\n",
            w.prod.ks.person()
        )
        .into_bytes(),
    );
    let u = w.raw(&[&t2], &[(ACCESS, Some(acc))], "web edit");
    let e = w.endorse(&w.staging, &u, &u);
    let p2 = w.change(
        &w.admin,
        &t2,
        &[(
            &member_path(&w.prod),
            Some(member_toml(&w.prod, Role::Admin)),
        )],
    );
    let j = w.raw(&[&e, &p2], &[], "j");
    let a = w.adv(&mut t, &j);
    assert!(!a.rewritten && t.pending_policy.contains(&u), "{a:?}");
    // The admin demotes staging concurrently; an admin merge joins that with the endorse.
    let x = w.change(
        &w.admin,
        &t2,
        &[(&sm, Some(member_toml(&w.staging, Role::Member)))],
    );
    let m = w.merge(
        &w.admin,
        &e,
        &x,
        &[
            (ACCESS, w.merged(ACCESS, &e, &x)),
            (&sm, w.merged(&sm, &e, &x)),
        ],
    );
    let tip = w.raw(&[&j, &m], &[], "tip");
    let a = w.adv(&mut t, &tip);
    assert!(!a.rewritten, "an honest lapse is not a rewrite: {a:?}");
    assert!(reason_of(&a, &e).is_some(), "the endorse lapsed: {a:?}");
    assert!(!t.pending_policy.contains(&u), "{:?}", t.pending_policy);
    // Later honest tips keep advancing.
    let z = w.raw(&[&tip], &[("junk.txt", Some(b"z".to_vec()))], "z");
    assert!(!w.adv(&mut t, &z).rewritten);
}

/// A pending forge revocation U2 (endorsed by admin E2) built on u, which is trusted only
/// by a sibling endorse e. The tip omits e (the known attack) and adds junk endorses so that an
/// endorse of U2 and of E2 is "demoted in range".
#[test]
fn junk_endorses_never_prune_a_pending_revocation() {
    for junk in [false, true] {
        let w = W::new();
        let u = w.raw(
            &[&w.team],
            &[(APP, Some(edited_app(&w, &w.team, "u")))],
            "u",
        );
        let e = w.endorse(&w.admin, &u, &u);
        let u2 = w.raw(
            &[&u],
            &[(ACCESS, Some(access(&[(&w.staging, "staging/")])))],
            "u2 forge revocation",
        );
        let e2 = w.endorse(&w.admin, &u2, &u2);
        let p2 = promote_staging(&w);
        let j = w.raw(&[&e, &e2, &p2], &[], "j");
        let mut t = w.trust.clone();
        let a = w.adv(&mut t, &j);
        assert!(!a.rewritten);
        assert_eq!(t.trusted_head.as_ref(), Some(&w.team), "{a:?}");
        assert!(t.pending_policy.contains(&u2), "{:?}", t.pending_policy);
        // Attack: revoked prod writes on p2; tip omits e.
        let x = w.change(&w.prod, &p2, &[(WEB, Some(edited_web(&w, &p2, "evil")))]);
        let tip = if junk {
            let v = w.endorse(&w.prod, &e2, &e2); // member endorse of a no-path endorse: Verified
            let jj = w.endorse(&w.prod, &x, &u2); // names U2, wrong parent: Unverified
            let jj2 = w.endorse(&w.prod, &jj, &e2); // names E2, wrong parent: Unverified
            w.raw(&[&v, &jj2], &[], "tip")
        } else {
            w.raw(&[&e2, &x], &[], "tip")
        };
        let a = w.adv(&mut t, &tip);
        assert!(
            a.rewritten,
            "junk={junk}: revocation pruned, head={:?} x={x:?}",
            t.trusted_head
        );
    }
}

/// Review 15a probe: a git host forges a personal vault (its own anchor, signer = `admin`), lists
/// the real approver (`prod`) with its real public key, and attaches a replayed prod-signed
/// manifest to a raw commit that adds the new device and swaps prod's recovery recipient. The
/// forger endorses that commit. Does the trust walk take it, and does `approved_in` pass?
#[test]
fn approved_in_refuses_a_replayed_manifest_on_an_endorsed_commit() {
    let w = W::new();
    // Any real change prod signed (elsewhere): its message is public to the git host.
    let real = w.change(
        &w.prod,
        &w.team,
        &[(WEB, Some(host("web", "x.example.com", None)))],
    );
    let replayed = w.store.message(&real).unwrap();
    // The new device.
    let phone = person("Phone", "phone");
    let mut m: Member =
        toml::from_str(std::str::from_utf8(&member_toml(&w.prod, Role::Member)).unwrap()).unwrap();
    m.recovery = w.admin.ks.recovery_recipient().to_string();
    m.devices.push(Device {
        id: phone.ks.device(),
        name: "phone".into(),
        age: phone.ks.age_recipient().to_string(),
        ssh: phone.ks.public_key().to_openssh().unwrap(),
        added: 2,
        added_by: None,
    });
    // U's real parent is `real` (not the replayed manifest's parent): nothing binds them.
    let u = w.raw(
        &[&real],
        &[(
            &member_path(&w.prod),
            Some(m.to_toml().unwrap().into_bytes()),
        )],
        &replayed,
    );
    let e = w.endorse(&w.admin, &u, &u);
    // Fresh trust pinned on the forger's anchor, as confirm_pairing does.
    let mut t = TrustState::new(w.vault);
    t.admins = vec![fp(&w.admin)];
    let a = advance(&w.store, &mut t, &e).unwrap();
    assert_eq!(
        a.new_head.as_ref(),
        Some(&e),
        "the forged history is trusted"
    );
    let r = hopkeel_core::pairing::approved_in(
        &w.store,
        w.vault,
        &e,
        phone.ks.device(),
        &phone.ks.public_key(),
        &fp(&w.prod),
    );
    assert_eq!(
        r.map(|_| ()).unwrap_err().kind(),
        "Forbidden",
        "a replayed manifest on a forged commit"
    );
}

/// The probe's parent variant: the raw commit sits on the replayed manifest's own parent, so the
/// parents match, but its files are not the manifest's. Stopped.
#[test]
fn approved_in_refuses_a_replayed_manifest_on_its_own_parent() {
    let w = W::new();
    let real = w.change(
        &w.prod,
        &w.team,
        &[(WEB, Some(host("web", "x.example.com", None)))],
    );
    let replayed = w.store.message(&real).unwrap();
    let phone = person("Phone", "phone");
    let mut m: Member =
        toml::from_str(std::str::from_utf8(&member_toml(&w.prod, Role::Member)).unwrap()).unwrap();
    m.devices.push(Device {
        id: phone.ks.device(),
        name: "phone".into(),
        age: phone.ks.age_recipient().to_string(),
        ssh: phone.ks.public_key().to_openssh().unwrap(),
        added: 2,
        added_by: None,
    });
    let u = w.raw(
        &[&w.team],
        &[(
            &member_path(&w.prod),
            Some(m.to_toml().unwrap().into_bytes()),
        )],
        &replayed,
    );
    let e = w.endorse(&w.admin, &u, &u);
    let mut t = TrustState::new(w.vault);
    t.admins = vec![fp(&w.admin)];
    let a = advance(&w.store, &mut t, &e).unwrap();
    assert_eq!(a.new_head.as_ref(), Some(&e));
    let r = hopkeel_core::pairing::approved_in(
        &w.store,
        w.vault,
        &e,
        phone.ks.device(),
        &phone.ks.public_key(),
        &fp(&w.prod),
    );
    assert_eq!(r.unwrap_err().kind(), "Forbidden");
    // Prod's own signed change adding the phone verifies in its own right: it passes.
    let own = w.change(
        &w.prod,
        &w.team,
        &[(
            &member_path(&w.prod),
            Some(m.to_toml().unwrap().into_bytes()),
        )],
    );
    let mut t = TrustState::new(w.vault);
    t.admins = vec![fp(&w.admin)];
    advance(&w.store, &mut t, &own).unwrap();
    let (p, _) = hopkeel_core::pairing::approved_in(
        &w.store,
        w.vault,
        &own,
        phone.ks.device(),
        &phone.ks.public_key(),
        &fp(&w.prod),
    )
    .unwrap();
    assert_eq!(p, w.prod.ks.person());
}

/// `prod`'s members file with `f` applied, as bytes.
fn prod_edited(w: &W, f: impl FnOnce(&mut Member)) -> Vec<u8> {
    let mut m: Member =
        toml::from_str(std::str::from_utf8(&member_toml(&w.prod, Role::Member)).unwrap()).unwrap();
    f(&mut m);
    m.to_toml().unwrap().into_bytes()
}

fn fresh_recovery() -> String {
    age::x25519::Identity::generate().to_public().to_string()
}

/// Task 15r probe sweep (regenerate_recovery widens M3-R7): a person changes their own recovery,
/// signed by one of their own devices, and nothing else.
#[test]
fn own_recovery_change_by_own_device_verifies() {
    let w = W::new();
    let rec = fresh_recovery();
    let c = w.change(
        &w.prod,
        &w.team,
        &[(
            &member_path(&w.prod),
            Some(prod_edited(&w, |m| m.recovery = rec)),
        )],
    );
    let mut t = w.trust.clone();
    let a = w.adv(&mut t, &c);
    assert_eq!(a.new_head.as_ref(), Some(&c), "{a:?}");
}

#[test]
fn cannot_change_another_persons_recovery() {
    let w = W::new();
    let c = w.change(
        &w.staging,
        &w.team,
        &[(
            &member_path(&w.prod),
            Some(prod_edited(&w, |m| m.recovery = fresh_recovery())),
        )],
    );
    let mut t = w.trust.clone();
    let a = w.adv(&mut t, &c);
    assert_eq!(a.new_head.as_ref(), Some(&w.team));
    assert!(reason_of(&a, &c).is_some(), "{a:?}");
}

#[test]
fn a_device_not_in_the_file_cannot_change_the_recovery() {
    let w = W::new();
    let phone = person("Prod", "prod-phone");
    // Manifest names prod's person with the phone's device: not a listed device.
    let changes = [(
        member_path(&w.prod).leak() as &str,
        Some(prod_edited(&w, |m| m.recovery = fresh_recovery())),
    )];
    let mut m = w.manifest(
        &phone,
        Kind::Change,
        &[&w.team],
        w.files_of(&w.team, &changes),
    );
    m.person = w.prod.ks.person();
    let c = w.commit_signed(&phone, m, &[&w.team], &changes);
    let mut t = w.trust.clone();
    let a = w.adv(&mut t, &c);
    assert_eq!(reason_of(&a, &c), Some(Reason::UnknownDevice), "{a:?}");
}

#[test]
fn recovery_change_keeps_role_and_name_frozen() {
    let w = W::new();
    for f in [
        (|m: &mut Member| m.role = Role::Admin) as fn(&mut Member),
        |m: &mut Member| m.name = "Boss".into(),
    ] {
        let rec = fresh_recovery();
        let c = w.change(
            &w.prod,
            &w.team,
            &[(
                &member_path(&w.prod),
                Some(prod_edited(&w, |m| {
                    m.recovery = rec;
                    f(m);
                })),
            )],
        );
        let mut t = w.trust.clone();
        let a = w.adv(&mut t, &c);
        assert_eq!(a.new_head.as_ref(), Some(&w.team), "{a:?}");
    }
}

#[test]
fn a_revoked_device_cannot_change_the_recovery() {
    let w = W::new();
    // The admin revokes prod's only device.
    let revoked = w.change(
        &w.admin,
        &w.team,
        &[(
            &member_path(&w.prod),
            Some(prod_edited(&w, |m| m.devices.clear())),
        )],
    );
    let c = w.change(
        &w.prod,
        &revoked,
        &[(
            &member_path(&w.prod),
            Some(prod_edited(&w, |m| {
                m.devices.clear();
                m.recovery = fresh_recovery();
            })),
        )],
    );
    let mut t = w.trust.clone();
    let a = w.adv(&mut t, &c);
    assert_eq!(a.new_head.as_ref(), Some(&revoked), "{a:?}");
    assert_eq!(reason_of(&a, &c), Some(Reason::UnknownDevice), "{a:?}");
}

// ---- Admin-only rule covers every credential (owner 2026-11-22) ----

const RULES: &str = ".hopkeel/rules.toml";
/// The admin-only rule as R2 wrote it (v1: only adding is admins only) and as strict (v2).
const RULES_V1: &[u8] = b"admin_only_secrets = true\n";
const RULES_V2: &[u8] = b"admin_only_secrets = true\nversion = 2\n";

/// `value` sealed to each person's device.
fn sealed(value: &str, to: &[&Person]) -> Vec<u8> {
    let r: Vec<_> = to.iter().map(|p| p.ks.device_recipient()).collect();
    hopkeel_core::crypto::secrets::seal(&secrecy::SecretSlice::from(value.as_bytes().to_vec()), &r)
        .unwrap()
}

/// The admin turns the admin-only rule on (or not) and adds a secret ("pw", sealed to the admin
/// and the prod editor). Returns that change and the secret's path.
fn with_secret(w: &W, rule: bool) -> (ChangeId, String) {
    let path = format!("secrets/{}.age", EntityId::new());
    let mut changes = vec![(path.as_str(), Some(sealed("pw", &[&w.admin, &w.prod])))];
    if rule {
        changes.push((RULES, Some(RULES_V2.to_vec())));
    }
    let c = w.change(&w.admin, &w.team, &changes);
    (c, path)
}

#[test]
fn verifier_refuses_member_value_change_and_removal() {
    let w = W::new();
    let (base, s) = with_secret(&w, true);
    // A new value sealed to the same readers, a removal, and one sealed to the member alone.
    let changed = w.change(
        &w.prod,
        &base,
        &[(&s, Some(sealed("other", &[&w.admin, &w.prod])))],
    );
    let removed = w.change(&w.prod, &base, &[(&s, None)]);
    let unopenable = w.change(&w.prod, &base, &[(&s, Some(sealed("pw", &[&w.prod])))]);
    for c in [&changed, &removed, &unopenable] {
        let a = w.adv(&mut w.trust.clone(), c);
        assert_eq!(a.verified, vec![base.clone()], "{a:?}");
        assert_eq!(reason_of(&a, c), Some(outside("Prod", &s)), "{a:?}");
    }
    // A new one stays refused.
    let new = format!("secrets/{}.age", EntityId::new());
    let added = w.change(
        &w.prod,
        &base,
        &[(&new, Some(sealed("new", &[&w.admin, &w.prod])))],
    );
    let a = w.adv(&mut w.trust.clone(), &added);
    assert_eq!(reason_of(&a, &added), Some(outside("Prod", &new)), "{a:?}");
    // Owner ruling (strict): a same-value re-seal is an admin's to make too.
    let resealed = w.change(
        &w.prod,
        &base,
        &[(&s, Some(sealed("pw", &[&w.admin, &w.prod, &w.staging])))],
    );
    let a = w.adv(&mut w.trust.clone(), &resealed);
    assert_eq!(reason_of(&a, &resealed), Some(outside("Prod", &s)), "{a:?}");
    // With the rule off, a member's value change and removal are theirs to make.
    let (off, s) = with_secret(&w, false);
    let changed = w.change(
        &w.prod,
        &off,
        &[(&s, Some(sealed("other", &[&w.admin, &w.prod])))],
    );
    let removed = w.change(&w.prod, &changed, &[(&s, None)]);
    let a = w.adv(&mut w.trust.clone(), &removed);
    assert_eq!(a.verified, vec![off, changed, removed], "{a:?}");
}

#[test]
fn admin_may_change_and_remove() {
    let w = W::new();
    let (base, s) = with_secret(&w, true);
    // Even to a value no one else can open.
    let changed = w.change(&w.admin, &base, &[(&s, Some(sealed("other", &[&w.prod])))]);
    let removed = w.change(&w.admin, &changed, &[(&s, None)]);
    let a = w.adv(&mut w.trust.clone(), &removed);
    assert_eq!(a.verified, vec![base, changed, removed], "{a:?}");
}

/// `bytes` (a host file) with a sealed variable `K` naming `secret`, or without any.
fn with_sealed_var(bytes: &[u8], secret: Option<EntityId>) -> Vec<u8> {
    let mut h: Host = toml::from_str(std::str::from_utf8(bytes).unwrap()).unwrap();
    h.env.remove("K");
    if let Some(s) = secret {
        h.env.insert("K".into(), EnvValue::Sealed { sealed: s });
    }
    toml::to_string(&h).unwrap().into_bytes()
}

#[test]
fn verifier_refuses_member_dropping_or_repointing_a_sealed_reference() {
    let w = W::new();
    let (s1, s2) = (EntityId::new(), EntityId::new());
    let (p1, p2) = (format!("secrets/{s1}.age"), format!("secrets/{s2}.age"));
    let web = w.read(&w.team, WEB).unwrap();
    let base = w.change(
        &w.admin,
        &w.team,
        &[
            (RULES, Some(RULES_V2.to_vec())),
            (&p1, Some(sealed("pw", &[&w.admin, &w.prod]))),
            (&p2, Some(sealed("other", &[&w.admin, &w.prod]))),
            (WEB, Some(with_sealed_var(&web, Some(s1)))),
        ],
    );
    let now = w.read(&base, WEB).unwrap();
    let dropped = w.change(&w.prod, &base, &[(WEB, Some(with_sealed_var(&now, None)))]);
    let repointed = w.change(
        &w.prod,
        &base,
        &[(WEB, Some(with_sealed_var(&now, Some(s2))))],
    );
    let deleted = w.change(&w.prod, &base, &[(WEB, None)]);
    for c in [&dropped, &repointed, &deleted] {
        let a = w.adv(&mut w.trust.clone(), c);
        assert_eq!(reason_of(&a, c), Some(outside("Prod", WEB)), "{a:?}");
    }
    // An edit keeping the reference, and a move keeping it, are still the member's.
    let edited = set_line(&now, "hostname", "hostname = \"web2.example.com\"");
    let moved_to = "hosts/prod/db/web.toml";
    let kept = w.change(&w.prod, &base, &[(WEB, Some(edited))]);
    let moved = w.change(
        &w.prod,
        &kept,
        &[(WEB, None), (moved_to, w.read(&kept, WEB))],
    );
    let a = w.adv(&mut w.trust.clone(), &moved);
    assert_eq!(a.verified, vec![base, kept, moved], "{a:?}");
}

// ---- Admin-only review round ----

/// Prod edits prod/ and staging/; staging reads (edits) staging/ only.
fn prod_edits_both(w: &W, at: &ChangeId) -> ChangeId {
    w.change(
        &w.admin,
        at,
        &[(
            ACCESS,
            Some(access(&[
                (&w.prod, "prod/"),
                (&w.prod, "staging/"),
                (&w.staging, "staging/"),
            ])),
        )],
    )
}

fn toml_of<T: serde::Serialize>(t: &T) -> Vec<u8> {
    toml::to_string(t).unwrap().into_bytes()
}

fn parse_host(b: &[u8]) -> Host {
    toml::from_str(std::str::from_utf8(b).unwrap()).unwrap()
}

fn identity(id: EntityId, auth: AuthMethod, totp: Option<EntityId>) -> Identity {
    Identity {
        id,
        slug: String::new(),
        label: "db".into(),
        username: "root".into(),
        auth,
        totp: totp.map(|secret| {
            toml::from_str::<TotpConfig>(&format!(
                "secret = \"{secret}\"\ndigits = 6\nperiod = 30\nalgorithm = \"sha1\""
            ))
            .unwrap()
        }),
    }
}

/// I3: a v1 rule (as R2 wrote it) keeps its add-only meaning when history is judged, so a
/// member's value change made under it walks clean; once an admin writes v2, strict applies from
/// that change on.
#[test]
fn v1_rule_keeps_add_only_meaning_and_v2_applies_from_its_change() {
    let w = W::new();
    let path = format!("secrets/{}.age", EntityId::new());
    let base = w.change(
        &w.admin,
        &w.team,
        &[
            (RULES, Some(RULES_V1.to_vec())),
            (&path, Some(sealed("pw", &[&w.admin, &w.prod]))),
        ],
    );
    let changed = w.change(
        &w.prod,
        &base,
        &[(&path, Some(sealed("other", &[&w.admin, &w.prod])))],
    );
    let up = w.change(&w.admin, &changed, &[(RULES, Some(RULES_V2.to_vec()))]);
    let again = w.change(
        &w.prod,
        &up,
        &[(&path, Some(sealed("third", &[&w.admin, &w.prod])))],
    );
    let a = w.adv(&mut w.trust.clone(), &again);
    assert_eq!(a.verified, vec![base, changed, up], "{a:?}");
    assert_eq!(reason_of(&a, &again), Some(outside("Prod", &path)), "{a:?}");
}

/// I1: under v2 a member may not change who reads a sealed value: moving a host holding one to a
/// folder with other readers, swapping folder settings, or pointing a host at an identity whose
/// password others would then read.
#[test]
fn verifier_refuses_member_moving_who_reads_a_secret() {
    let w = W::new();
    let s = EntityId::new();
    let sp = format!("secrets/{s}.age");
    let both = prod_edits_both(&w, &w.team);
    let web = w.read(&w.team, WEB).unwrap();
    let base = w.change(
        &w.admin,
        &both,
        &[
            (RULES, Some(RULES_V2.to_vec())),
            (&sp, Some(sealed("pw", &[&w.admin, &w.prod]))),
            (WEB, Some(with_sealed_var(&web, Some(s)))),
        ],
    );
    let moved = w.change(
        &w.prod,
        &base,
        &[(WEB, None), ("hosts/staging/web.toml", w.read(&base, WEB))],
    );
    let a = w.adv(&mut w.trust.clone(), &moved);
    assert!(
        reason_of(&a, &moved).is_some(),
        "the move widens who reads it: {a:?}"
    );

    // Folder settings holding it, swapped with a staging folder's.
    let prod_set = "hosts/prod/_folder.toml";
    let stg_set = "hosts/staging/_folder.toml";
    let fs = FolderSettings {
        env: Some(BTreeMap::from([(
            "K".to_string(),
            EnvValue::Sealed { sealed: s },
        )])),
        ..FolderSettings::default()
    };
    let plain = toml_of(&FolderSettings::default());
    let set = w.change(
        &w.admin,
        &base,
        &[
            (WEB, Some(web.clone())),
            (prod_set, Some(toml_of(&fs))),
            (stg_set, Some(plain.clone())),
        ],
    );
    let swapped = w.change(
        &w.prod,
        &set,
        &[(prod_set, Some(plain)), (stg_set, Some(toml_of(&fs)))],
    );
    let a = w.adv(&mut w.trust.clone(), &swapped);
    assert!(
        reason_of(&a, &swapped).is_some(),
        "the swap widens who reads it: {a:?}"
    );

    // An identity with a password, used by WEB; APP (staging) starts using it.
    let i = EntityId::new();
    let ident = w.change(
        &w.admin,
        &base,
        &[
            (
                "identities/db.toml",
                Some(toml_of(&identity(
                    i,
                    AuthMethod::Password { secret: s },
                    None,
                ))),
            ),
            (
                WEB,
                Some({
                    let mut h = parse_host(&web);
                    h.identity = Some(i);
                    toml_of(&h)
                }),
            ),
        ],
    );
    let app = w.read(&ident, APP).unwrap();
    let mut h = parse_host(&app);
    h.identity = Some(i);
    let pointed = w.change(&w.prod, &ident, &[(APP, Some(toml_of(&h)))]);
    let a = w.adv(&mut w.trust.clone(), &pointed);
    assert!(
        reason_of(&a, &pointed).is_some(),
        "APP's readers now read the password: {a:?}"
    );
}

/// I2: an id another file carries can't hide a dropped or re-pointed sealed value.
#[test]
fn verifier_refuses_sealed_refs_hidden_by_a_shared_id() {
    let w = W::new();
    let s = EntityId::new();
    let sp = format!("secrets/{s}.age");
    let both = prod_edits_both(&w, &w.team);
    let i = EntityId::new();
    let web = w.read(&w.team, WEB).unwrap();
    let mut wh = parse_host(&web);
    wh.identity = Some(i);
    let base = w.change(
        &w.admin,
        &both,
        &[
            (RULES, Some(RULES_V2.to_vec())),
            (&sp, Some(sealed("pw", &[&w.admin, &w.prod, &w.staging]))),
            (
                "identities/db.toml",
                Some(toml_of(&identity(
                    i,
                    AuthMethod::Password { secret: s },
                    None,
                ))),
            ),
            (WEB, Some(toml_of(&wh))),
        ],
    );
    // A: a host carrying the identity's id names the password; the identity drops it.
    let mut twin = parse_host(&host("twin", "twin.example.com", None));
    twin.id = i;
    twin.env.insert("K".into(), EnvValue::Sealed { sealed: s });
    let a_change = w.change(
        &w.prod,
        &base,
        &[
            ("hosts/staging/twin.toml", Some(toml_of(&twin))),
            (
                "identities/db.toml",
                Some(toml_of(&identity(i, AuthMethod::Agent, None))),
            ),
        ],
    );
    let a = w.adv(&mut w.trust.clone(), &a_change);
    assert!(reason_of(&a, &a_change).is_some(), "scenario A: {a:?}");
    // B: a second host file with WEB's id names the value; WEB drops it.
    let mut web_s = wh.clone();
    web_s.env.insert("K".into(), EnvValue::Sealed { sealed: s });
    let with_var = w.change(&w.admin, &base, &[(WEB, Some(toml_of(&web_s)))]);
    let dup = web_s.clone();
    let b_change = w.change(
        &w.prod,
        &with_var,
        &[
            ("hosts/prod/aaa.toml", Some(toml_of(&dup))),
            (WEB, Some(toml_of(&wh))),
        ],
    );
    let a = w.adv(&mut w.trust.clone(), &b_change);
    assert!(reason_of(&a, &b_change).is_some(), "scenario B: {a:?}");
}

/// M1: a sealed value moved to another role in the same entity (password to one-time-code key,
/// private key to passphrase, proxy password to a variable) is a change too.
#[test]
fn verifier_refuses_member_role_swaps() {
    let w = W::new();
    let (s1, s2) = (EntityId::new(), EntityId::new());
    let i = EntityId::new();
    let web = w.read(&w.team, WEB).unwrap();
    let mut wh = parse_host(&web);
    wh.identity = Some(i);
    wh.proxy = Some(Proxy {
        kind: ProxyKind::Socks5,
        host: "px".into(),
        port: 1080,
        username: Some("u".into()),
        password: Some(s2),
    });
    let base = w.change(
        &w.admin,
        &w.team,
        &[
            (RULES, Some(RULES_V2.to_vec())),
            (
                &format!("secrets/{s1}.age"),
                Some(sealed("a", &[&w.admin, &w.prod])),
            ),
            (
                &format!("secrets/{s2}.age"),
                Some(sealed("b", &[&w.admin, &w.prod])),
            ),
            (
                "identities/db.toml",
                Some(toml_of(&identity(
                    i,
                    AuthMethod::Password { secret: s1 },
                    None,
                ))),
            ),
            (WEB, Some(toml_of(&wh))),
        ],
    );
    // Identity: the password becomes the one-time-code key.
    let id_swap = w.change(
        &w.prod,
        &base,
        &[(
            "identities/db.toml",
            Some(toml_of(&identity(i, AuthMethod::Agent, Some(s1)))),
        )],
    );
    // Host: the proxy password becomes a sealed variable.
    let mut hs = wh.clone();
    hs.proxy.as_mut().unwrap().password = None;
    hs.env.insert("K".into(), EnvValue::Sealed { sealed: s2 });
    let host_swap = w.change(&w.prod, &base, &[(WEB, Some(toml_of(&hs)))]);
    // Host: the proxy password also named by a variable (the same id twice).
    let mut twice = wh.clone();
    twice
        .env
        .insert("K".into(), EnvValue::Sealed { sealed: s2 });
    let host_twice = w.change(&w.prod, &base, &[(WEB, Some(toml_of(&twice)))]);
    for c in [&id_swap, &host_swap, &host_twice] {
        let a = w.adv(&mut w.trust.clone(), c);
        assert!(reason_of(&a, c).is_some(), "{a:?}");
    }
}

/// Test gap: identities, keys and folder settings under the rule: a member drops a key's
/// passphrase, an identity's password, a folder's sealed variable.
#[test]
fn verifier_refuses_member_drops_in_identities_keys_and_folder_settings() {
    let w = W::new();
    let (s1, s2, s3) = (EntityId::new(), EntityId::new(), EntityId::new());
    let (i, k) = (EntityId::new(), EntityId::new());
    let key = SshKey {
        id: k,
        slug: String::new(),
        label: "deploy".into(),
        key_type: "ssh-ed25519".into(),
        public_key:
            "ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAIDOkeyDOkeyDOkeyDOkeyDOkeyDOkeyDOkeyDOkey me"
                .into(),
        comment: "me".into(),
        created: "2026-11-22".into(),
        secret: s1,
        passphrase: Some(s2),
        encrypted: true,
    };
    let web = w.read(&w.team, WEB).unwrap();
    let mut wh = parse_host(&web);
    wh.identity = Some(i);
    let fs = FolderSettings {
        env: Some(BTreeMap::from([(
            "K".to_string(),
            EnvValue::Sealed { sealed: s3 },
        )])),
        ..FolderSettings::default()
    };
    let base = w.change(
        &w.admin,
        &w.team,
        &[
            (RULES, Some(RULES_V2.to_vec())),
            (
                &format!("secrets/{s1}.age"),
                Some(sealed("a", &[&w.admin, &w.prod])),
            ),
            (
                &format!("secrets/{s2}.age"),
                Some(sealed("b", &[&w.admin, &w.prod])),
            ),
            (
                &format!("secrets/{s3}.age"),
                Some(sealed("c", &[&w.admin, &w.prod])),
            ),
            ("keys/deploy.toml", Some(toml_of(&key))),
            (
                "identities/db.toml",
                Some(toml_of(&identity(i, AuthMethod::Key { key: k }, None))),
            ),
            (WEB, Some(toml_of(&wh))),
            ("hosts/prod/_folder.toml", Some(toml_of(&fs))),
        ],
    );
    let no_pass = SshKey {
        passphrase: None,
        encrypted: false,
        ..key.clone()
    };
    let swapped_key = SshKey {
        secret: s2,
        passphrase: Some(s1),
        ..key.clone()
    };
    let c1 = w.change(
        &w.prod,
        &base,
        &[("keys/deploy.toml", Some(toml_of(&no_pass)))],
    );
    let c2 = w.change(
        &w.prod,
        &base,
        &[("keys/deploy.toml", Some(toml_of(&swapped_key)))],
    );
    let c3 = w.change(
        &w.prod,
        &base,
        &[(
            "hosts/prod/_folder.toml",
            Some(toml_of(&FolderSettings::default())),
        )],
    );
    for c in [&c1, &c2, &c3] {
        let a = w.adv(&mut w.trust.clone(), c);
        assert!(reason_of(&a, c).is_some(), "{a:?}");
    }
}

/// Test gap: the rule turned on while a member's change touching a secret is unsent: merged in,
/// the member's side is judged under the rule the other side brings.
#[test]
fn rule_turned_on_meanwhile_refuses_the_members_unsent_secret_change() {
    let w = W::new();
    let path = format!("secrets/{}.age", EntityId::new());
    let base = w.change(
        &w.admin,
        &w.team,
        &[(&path, Some(sealed("pw", &[&w.admin, &w.prod])))],
    );
    let theirs = w.change(
        &w.prod,
        &base,
        &[(&path, Some(sealed("other", &[&w.admin, &w.prod])))],
    );
    let rule = w.change(&w.admin, &base, &[(RULES, Some(RULES_V2.to_vec()))]);
    let m = w.merge(&w.admin, &rule, &theirs, &[(&path, w.read(&theirs, &path))]);
    let a = w.adv(&mut w.trust.clone(), &m);
    assert_ne!(a.new_head.as_ref(), Some(&m), "{a:?}");
    assert!(!a.verified.contains(&m), "{a:?}");
}

/// M4: a device age key must not be anyone else's device or recovery key, nor a key removed
/// earlier in history.
#[test]
fn own_device_age_key_must_be_unique_and_never_a_removed_one() {
    let w = W::new();
    let path = member_path(&w.prod);
    let add = |at: &ChangeId, age: String| {
        let phone = person("Prod", "prod-phone");
        let bytes = prod_edited(&w, |m| {
            m.devices.push(Device {
                id: phone.ks.device(),
                name: "phone".into(),
                age,
                ssh: phone.ks.public_key().to_openssh().unwrap(),
                added: 2,
                added_by: None,
            })
        });
        w.change(&w.prod, at, &[(&path, Some(bytes))])
    };
    // Staging's device key, and the admin's recovery key.
    let c1 = add(&w.team, w.staging.ks.age_recipient().to_string());
    let c2 = add(&w.team, w.admin.ks.recovery_recipient().to_string());
    for c in [&c1, &c2] {
        let a = w.adv(&mut w.trust.clone(), c);
        assert!(reason_of(&a, c).is_some(), "{a:?}");
    }
    // A key an admin removed from staging earlier in history.
    let gone = w.staging.ks.age_recipient().to_string();
    let mut sm: Member =
        toml::from_str(std::str::from_utf8(&member_toml(&w.staging, Role::Member)).unwrap())
            .unwrap();
    sm.devices.clear();
    let removed = w.change(
        &w.admin,
        &w.team,
        &[(
            &member_path(&w.staging),
            Some(sm.to_toml().unwrap().into_bytes()),
        )],
    );
    let c3 = add(&removed, gone);
    let a = w.adv(&mut w.trust.clone(), &c3);
    assert!(reason_of(&a, &c3).is_some(), "{a:?}");
}

/// Re-review N1: an existing device's age key can't be changed to someone else's or a removed
/// one (no device change in core ever rewrites it).
#[test]
fn own_device_age_key_change_is_refused() {
    let w = W::new();
    let gone = w.staging.ks.age_recipient().to_string();
    let mut sm: Member =
        toml::from_str(std::str::from_utf8(&member_toml(&w.staging, Role::Member)).unwrap())
            .unwrap();
    sm.devices.clear();
    let removed = w.change(
        &w.admin,
        &w.team,
        &[(
            &member_path(&w.staging),
            Some(sm.to_toml().unwrap().into_bytes()),
        )],
    );
    let swap = prod_edited(&w, |m| m.devices[0].age = gone);
    let c = w.change(&w.prod, &removed, &[(&member_path(&w.prod), Some(swap))]);
    let a = w.adv(&mut w.trust.clone(), &c);
    assert!(reason_of(&a, &c).is_some(), "{a:?}");
}

/// Round 2 I-1: a recovery key can't be planted either. Staging's device and recovery keys are
/// removed (Staging leaves); Prod then sets their recovery to either, or adds a device carrying
/// Staging's old recovery key: peers refuse all three.
#[test]
fn removed_keys_cant_come_back_as_a_recovery_or_through_one() {
    let w = W::new();
    let gone_dev = w.staging.ks.age_recipient().to_string();
    let gone_rec = w.staging.ks.recovery_recipient().to_string();
    let removed = w.change(&w.admin, &w.team, &[(&member_path(&w.staging), None)]);
    let rec_dev = prod_edited(&w, |m| m.recovery = gone_dev.clone());
    let rec_rec = prod_edited(&w, |m| m.recovery = gone_rec.clone());
    let phone = person("Prod", "prod-phone");
    let dev_rec = prod_edited(&w, |m| {
        m.devices.push(Device {
            id: phone.ks.device(),
            name: "phone".into(),
            age: gone_rec.clone(),
            ssh: phone.ks.public_key().to_openssh().unwrap(),
            added: 2,
            added_by: None,
        })
    });
    for bytes in [rec_dev, rec_rec, dev_rec] {
        let c = w.change(&w.prod, &removed, &[(&member_path(&w.prod), Some(bytes))]);
        let a = w.adv(&mut w.trust.clone(), &c);
        assert!(reason_of(&a, &c).is_some(), "{a:?}");
    }
}
