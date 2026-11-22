//! Host badges (§6.5, board M3Signing): which hosts an unverified change waiting for review
//! touches, and what it does to each, in words. Judged against the trusted version, never only
//! against a change's first parent: a merge, a rollback onto an old trusted commit or a
//! parentless tree can each hide a change from a first-parent diff. A host also badges when
//! anything it uses changes (its folder settings, identity, key, jump host or a sealed value it
//! points at). Any host whose file, or anything it uses, differs between the trusted head and the
//! last fetch badges, with a generic text when no change can be read to say why.
//!
//! The text is a vault file's content, so whoever wrote the change wrote it: values are quoted,
//! keys, values and labels are cleaned (no control or invisible formatting characters) and cut,
//! and a host shows at most [`MAX_PARTS`] parts. No secret value, ciphertext or secret id ever
//! shows. A member is named only when the team's verifier ([`TeamView`]) finds the signature
//! valid and refuses the write.

use std::collections::{BTreeMap, BTreeSet, VecDeque};

use super::summary::{bounded, field, quoted_word, word, Names};
use crate::model::EntityId;
use crate::store::{ChangeId, GitStore, VaultStore};
use crate::sync::review;
use crate::sync::INCOMING;
use crate::verify::{security_relevant_from, Reason, TeamView, TrustState};
use crate::{CoreError, Result};

/// A host a waiting change touches: the badge on its row.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Waiting {
    /// The host's entity id, as the trusted version has it at that path.
    pub host: String,
    /// The waiting change; None when the host differs from the trusted version but no waiting
    /// change could be read to say why.
    pub change: Option<ChangeId>,
    /// Why it waits, as Vault › Changes lists it (None with `change`).
    pub reason: Option<Reason>,
    /// The member whose signature the team's verifier finds valid but whose write it refuses
    /// (outside their grants): the only name a badge may show. Never read from the manifest.
    pub refused: Option<String>,
    /// "address set to “10.20.1.50”, its identity deploy changed": at most [`MAX_PARTS`] parts,
    /// then "and K more".
    pub text: String,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct WaitingSet {
    pub hosts: Vec<Waiting>,
    /// A waiting change couldn't be read; its hosts carry the generic text. Not to be kept: the
    /// next read may succeed.
    pub partial: bool,
}

/// The most parts one host's text shows.
pub const MAX_PARTS: usize = 3;
const LONGEST_LABEL: usize = 40;

/// The hosts the changes waiting for review touch: the same set as Vault › Changes
/// ([`review::pending_in`]), less what this device accepted. Reads the repo only.
pub fn waiting_hosts(store: &GitStore, trust: &TrustState) -> Result<WaitingSet> {
    let pending = review::pending_in(store, trust)?;
    let Some(tip) = store.get_ref(INCOMING)? else {
        return Ok(WaitingSet::default());
    };
    collect(store, trust, &pending, &tip)
}

pub(crate) fn collect(
    store: &dyn VaultStore,
    trust: &TrustState,
    pending: &[(ChangeId, Reason)],
    tip: &ChangeId,
) -> Result<WaitingSet> {
    if pending.is_empty() {
        return Ok(WaitingSet::default());
    }
    let th = trust.trusted_head.as_ref();
    let idx = Index::build(store, th)?;
    let view = TeamView::new(store, trust);
    let mut out = WaitingSet::default();
    let mut accepted = BTreeSet::new();
    let mut explained = BTreeSet::new();
    for (c, reason) in pending {
        // One change that can't be read never hides the others; the sweep below still badges
        // what it touched.
        let Ok(hosts) = touched(store, &idx, th, c) else {
            out.partial = true;
            continue;
        };
        if trust.accepted.contains(c) {
            accepted.extend(hosts.into_keys());
            continue;
        }
        let refused = match view.signer(store, c) {
            Ok(Err(Reason::OutsideGrants { person, .. })) => Some(bounded(&person, LONGEST_LABEL)),
            _ => None,
        };
        for (host, parts) in hosts {
            explained.insert(host.clone());
            out.hosts.push(Waiting {
                host,
                change: Some(c.clone()),
                reason: Some(reason.clone()),
                refused: refused.clone(),
                text: capped(&parts),
            });
        }
    }
    // Backstop: whatever differs between the trusted version and the last fetch badges. A host
    // only this device's acceptances explain is left alone, unless a change couldn't be read.
    if let Some(th) = th {
        let mut generic: BTreeMap<String, Vec<String>> = BTreeMap::new();
        for path in store.changed_paths(Some(th), tip)? {
            for (host, parts) in idx.affected_by(store, None, &path, &[]) {
                if explained.contains(&host) || (!out.partial && accepted.contains(&host)) {
                    continue;
                }
                generic.entry(host).or_default().extend(parts);
            }
        }
        for (host, parts) in generic {
            out.hosts.push(Waiting {
                host,
                change: None,
                reason: None,
                refused: None,
                text: capped(&parts),
            });
        }
    }
    Ok(out)
}

/// "a, b, c, and 2 more": deduplicated, at most [`MAX_PARTS`].
fn capped(parts: &[String]) -> String {
    let mut seen = vec![];
    for p in parts {
        if !seen.contains(p) {
            seen.push(p.clone());
        }
    }
    let more = seen.len().saturating_sub(MAX_PARTS);
    seen.truncate(MAX_PARTS);
    let text = seen.join(", ");
    match more {
        0 => text,
        k => format!("{text}, and {k} more"),
    }
}

/// Host id → what change `c` does to it, against the trusted version. A path counts when `c`
/// changed it against any of its parents (against the trusted head too, for a parentless change
/// or one off the trusted line) and its version differs from the trusted one: a side the team
/// already trusts, merged in, is not this change's.
fn touched(
    store: &dyn VaultStore,
    idx: &Index,
    th: Option<&ChangeId>,
    c: &ChangeId,
) -> Result<BTreeMap<String, Vec<String>>> {
    let mut bases: Vec<Option<ChangeId>> = store.parents(c)?.into_iter().map(Some).collect();
    let off_line = match th {
        Some(t) => !store.is_ancestor(t, c)?,
        None => false,
    };
    if bases.is_empty() || off_line {
        bases.push(th.cloned());
    }
    let mut paths = BTreeSet::new();
    for b in &bases {
        paths.extend(store.changed_paths(b.as_ref(), c)?);
    }
    if let Some(t) = th {
        let differs: BTreeSet<String> = store.changed_paths(Some(t), c)?.into_iter().collect();
        paths.retain(|p| differs.contains(p));
    }
    let mut out: BTreeMap<String, Vec<String>> = BTreeMap::new();
    if paths.is_empty() {
        return Ok(out);
    }
    let sec: BTreeMap<String, Vec<String>> = match security_relevant_from(store, th, c) {
        Err(CoreError::InvalidInput(_)) => BTreeMap::new(),
        r => r?.into_iter().collect(),
    };
    // Labels as the trusted version has them, for ids it knows (M-2).
    let names = Names::at(
        store,
        [Some(c), th].into_iter().flatten().cloned().collect(),
    );
    for path in &paths {
        let detail = file_parts(store, idx, th, c, path, sec.get(path), &names)?;
        for (host, parts) in idx.affected_by(store, Some(c), path, &detail) {
            out.entry(host).or_default().extend(parts);
        }
    }
    Ok(out)
}

fn is_host_file(path: &str) -> bool {
    path.starts_with("hosts/") && path.ends_with(".toml") && !path.ends_with("_folder.toml")
}

/// What `c`'s version of `path` does against the trusted one (`th`). Empty: changed, with
/// nothing more to say (formatting only, or a file that doesn't parse).
fn file_parts(
    store: &dyn VaultStore,
    idx: &Index,
    th: Option<&ChangeId>,
    c: &ChangeId,
    path: &str,
    sec: Option<&Vec<String>>,
    names: &Names,
) -> Result<Vec<String>> {
    if path.starts_with("secrets/") {
        return Ok(vec![]);
    }
    let read = |at: &ChangeId| match store.read_at(at, path) {
        Err(CoreError::InvalidInput(_)) => Ok(Err(())),
        r => r.map(Ok),
    };
    let before = th.map(read).transpose()?;
    let after = read(c)?;
    let (before, after) = match (before, after) {
        (Some(Err(())), _) | (_, Err(())) => return Ok(vec!["too large to show".to_owned()]),
        (b, Ok(a)) => (b.and_then(|x| x.ok()).flatten(), a),
    };
    // New here: every field is new (an empty file before).
    let before = before.or_else(|| Some(Vec::new()));
    let (Some(b), Some(a)) = (before, after) else {
        return Ok(match idx.get(path) {
            // Gone from here: moved, if this change holds a host with the same trusted id (M-3).
            Some(e) if is_host_file(path) => vec![match moved_to(store, c, e.id.as_deref())? {
                Some(dir) => format!("host moved to {}", bounded(&dir, LONGEST_LABEL)),
                None => "host removed".to_owned(),
            }],
            Some(_) => vec!["removed".to_owned()],
            None => vec![],
        });
    };
    let parse = |b: &[u8]| {
        std::str::from_utf8(b)
            .ok()
            .and_then(|t| t.parse::<toml::Table>().ok())
    };
    let (Some(b), Some(a)) = (parse(&b), parse(&a)) else {
        return Ok(vec![]);
    };
    let (mut bf, mut af) = (BTreeMap::new(), BTreeMap::new());
    review::flatten(&mut vec![], &b, &mut bf);
    review::flatten(&mut vec![], &a, &mut af);
    let keys: BTreeSet<&Vec<String>> = bf.keys().chain(af.keys()).collect();
    let security = |k: &[String]| {
        sec.is_some_and(|f| f.is_empty() || k.first().is_some_and(|top| f.contains(top)))
    };
    Ok(keys
        .into_iter()
        .filter(|k| !matches!(k.as_slice(), [x] if x == "id" || x == "slug"))
        .filter(|k| bf.get(*k) != af.get(*k))
        .map(|k| match af.get(k) {
            _ if review::hidden(k) => field(k, bf.get(k), af.get(k), names, true),
            Some(v) if security(k) => field(k, None, Some(v), names, true),
            None if security(k) => format!("{} removed", quoted_word(k)),
            _ => format!("{} changed", quoted_word(k)),
        })
        .collect())
}

/// The folder of the host file in `c` that holds trusted id `id`, if any.
fn moved_to(store: &dyn VaultStore, c: &ChangeId, id: Option<&str>) -> Result<Option<String>> {
    let Some(id) = id else { return Ok(None) };
    for path in store.list_at(c)?.iter().filter(|p| is_host_file(p)) {
        if let Ok(Some(t)) = super::summary::table(store, Some(c), path) {
            if t.get("id").and_then(toml::Value::as_str) == Some(id) {
                let dir = path
                    .strip_prefix("hosts/")
                    .and_then(|p| p.rsplit_once('/'))
                    .map_or_else(|| "the top folder".to_owned(), |(d, _)| format!("{d}/"));
                return Ok(Some(dir));
            }
        }
    }
    Ok(None)
}

/// One file of the trusted version that a host can depend on.
struct Entry {
    /// Its entity id (none for folder settings).
    id: Option<String>,
    label: String,
    /// The ids its fields point at (jump hosts, identity, key, startup snippet), and sealed values
    /// by the key that points at them.
    refs: Vec<(Vec<String>, String)>,
}

/// The trusted version's hosts, folder settings, identities and keys, by path.
struct Index {
    by_path: BTreeMap<String, Entry>,
}

fn kind(path: &str) -> &'static str {
    if path.ends_with("_folder.toml") {
        "folder settings"
    } else if path.starts_with("hosts/") {
        "jump host"
    } else if path.starts_with("identities/") {
        "identity"
    } else {
        "key"
    }
}

/// `hosts/prod/db/_folder.toml` → `prod/db`; the top folder → "".
fn folder_of(path: &str) -> String {
    path.strip_prefix("hosts/")
        .and_then(|p| p.strip_suffix("_folder.toml"))
        .map(|d| d.trim_end_matches('/').to_owned())
        .unwrap_or_default()
}

impl Index {
    fn build(store: &dyn VaultStore, th: Option<&ChangeId>) -> Result<Index> {
        let mut by_path = BTreeMap::new();
        let Some(th) = th else {
            return Ok(Index { by_path });
        };
        for path in store.list_at(th)? {
            let top = path.split('/').next().unwrap_or_default();
            if !matches!(top, "hosts" | "identities" | "keys") || !path.ends_with(".toml") {
                continue;
            }
            // Unreadable (too large) or not TOML: nothing it points at is known.
            let Ok(Some(t)) = super::summary::table(store, Some(th), &path) else {
                continue;
            };
            let id = t
                .get("id")
                .and_then(toml::Value::as_str)
                .filter(|s| s.parse::<EntityId>().is_ok())
                .map(str::to_owned);
            let label = if path.ends_with("_folder.toml") {
                match folder_of(&path) {
                    d if d.is_empty() => "of the top folder".to_owned(),
                    d => bounded(&d, LONGEST_LABEL),
                }
            } else {
                t.get("label")
                    .and_then(toml::Value::as_str)
                    .map_or_else(String::new, |l| bounded(l, LONGEST_LABEL))
            };
            let mut flat = BTreeMap::new();
            review::flatten(&mut vec![], &t, &mut flat);
            let mut refs = vec![];
            for (k, v) in flat {
                if k == ["id"] {
                    continue;
                }
                let items: Vec<&toml::Value> = match &v {
                    toml::Value::Array(a) => a.iter().collect(),
                    one => vec![one],
                };
                for s in items.into_iter().filter_map(toml::Value::as_str) {
                    if review::hidden(&k) || s.parse::<EntityId>().is_ok() {
                        refs.push((k.clone(), s.to_owned()));
                    }
                }
            }
            by_path.insert(path, Entry { id, label, refs });
        }
        Ok(Index { by_path })
    }

    fn get(&self, path: &str) -> Option<&Entry> {
        self.by_path.get(path)
    }

    /// The trusted host at `path` (I-2: by path in the trusted tree, never by the id a waiting
    /// change writes).
    fn host_at(&self, path: &str) -> Option<String> {
        self.get(path)
            .filter(|_| is_host_file(path))
            .and_then(|e| e.id.clone())
    }

    fn hosts_under<'a>(&'a self, dir: &str) -> impl Iterator<Item = (&'a String, &'a Entry)> {
        let prefix = if dir.is_empty() {
            "hosts/".to_owned()
        } else {
            format!("hosts/{dir}/")
        };
        self.by_path
            .iter()
            .filter(move |(p, _)| p.starts_with(&prefix) && is_host_file(p))
    }

    /// Every host that uses `id`, directly or through something else that does (a folder, an
    /// identity, a host it jumps through), each with `msg`.
    fn users_of(&self, id: &str, msg: &str, out: &mut BTreeMap<String, Vec<String>>) {
        let mut queue = VecDeque::from([id.to_owned()]);
        let mut seen = BTreeSet::from([id.to_owned()]);
        while let Some(x) = queue.pop_front() {
            for (path, e) in &self.by_path {
                if !e.refs.iter().any(|(_, r)| *r == x) {
                    continue;
                }
                let hosts: Vec<String> = if path.ends_with("_folder.toml") {
                    self.hosts_under(&folder_of(path))
                        .filter_map(|(_, h)| h.id.clone())
                        .collect()
                } else if is_host_file(path) {
                    e.id.clone().into_iter().collect()
                } else {
                    // An identity or key: follow who uses it.
                    if let Some(i) = &e.id {
                        if seen.insert(i.clone()) {
                            queue.push_back(i.clone());
                        }
                    }
                    vec![]
                };
                for h in hosts {
                    out.entry(h.clone()).or_default().push(msg.to_owned());
                    if seen.insert(h.clone()) {
                        queue.push_back(h);
                    }
                }
            }
        }
    }

    /// The hosts a change to `path` reaches, and what to say for each: its own file's `detail`
    /// for a host, "its identity deploy changed: …" for a host that uses what changed. `c` is the
    /// change (None for the sweep).
    fn affected_by(
        &self,
        store: &dyn VaultStore,
        c: Option<&ChangeId>,
        path: &str,
        detail: &[String],
    ) -> BTreeMap<String, Vec<String>> {
        let mut out: BTreeMap<String, Vec<String>> = BTreeMap::new();
        let suffix = match detail {
            [] => String::new(),
            [one] => format!(": {one}"),
            [first, rest @ ..] => format!(": {first}, and {} more", rest.len()),
        };
        // A sealed value: each file that points at it, by the key that does.
        if let Some(sid) = path
            .strip_prefix("secrets/")
            .and_then(|p| p.strip_suffix(".age"))
        {
            for (p, e) in &self.by_path {
                for (k, _) in e.refs.iter().filter(|(k, r)| r == sid && review::hidden(k)) {
                    let what = format!("{} changed", word(k));
                    let msg = format!("its {} {} changed: {what}", kind(p), e.label);
                    if p.ends_with("_folder.toml") {
                        for (_, h) in self.hosts_under(&folder_of(p)) {
                            if let Some(id) = &h.id {
                                out.entry(id.clone()).or_default().push(msg.clone());
                                self.users_of(id, &msg, &mut out);
                            }
                        }
                    } else if let Some(id) = &e.id {
                        if is_host_file(p) {
                            out.entry(id.clone()).or_default().push(what);
                            let msg = format!("its jump host {} changed: {}", e.label, word(k));
                            self.users_of(id, &format!("{msg} changed"), &mut out);
                        } else {
                            self.users_of(id, &msg, &mut out);
                        }
                    }
                }
            }
            return out;
        }
        if path.starts_with("hosts/") && path.ends_with("_folder.toml") {
            let dir = folder_of(path);
            let name = if dir.is_empty() {
                "of the top folder".to_owned()
            } else {
                bounded(&dir, LONGEST_LABEL)
            };
            let msg = format!("its folder settings {name} changed{suffix}");
            let hosts: Vec<String> = self
                .hosts_under(&dir)
                .filter_map(|(_, h)| h.id.clone())
                .collect();
            for id in hosts {
                out.entry(id.clone()).or_default().push(msg.clone());
                self.users_of(&id, &msg, &mut out);
            }
            return out;
        }
        if is_host_file(path) {
            // In the trusted tree by path; else (a host only this device has) by the change's
            // first parent.
            let id = self.host_at(path).or_else(|| {
                let p = store.parents(c?).ok()?.into_iter().next()?;
                let t = super::summary::table(store, Some(&p), path).ok()??;
                t.get("id")
                    .and_then(toml::Value::as_str)
                    .filter(|s| s.parse::<EntityId>().is_ok())
                    .map(str::to_owned)
            });
            if let Some(id) = id {
                let own = if detail.is_empty() {
                    vec!["host changed".to_owned()]
                } else {
                    detail.to_vec()
                };
                out.entry(id.clone()).or_default().extend(own);
                let label = self.get(path).map(|e| e.label.clone()).unwrap_or_default();
                self.users_of(
                    &id,
                    &format!("its jump host {label} changed{suffix}"),
                    &mut out,
                );
            }
            return out;
        }
        if let Some(e) = self.get(path) {
            if let Some(id) = &e.id {
                let msg = format!("its {} {} changed{suffix}", kind(path), e.label);
                self.users_of(id, &msg, &mut out);
            }
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::store::GpgSig;
    use std::path::PathBuf;
    use tempfile::TempDir;

    /// A store whose reads of one change fail: one unreadable change.
    struct Failing(GitStore, ChangeId);

    impl Failing {
        fn check(&self, id: &ChangeId) -> Result<()> {
            if *id == self.1 {
                Err(CoreError::Io(std::io::Error::other("unreadable")))
            } else {
                Ok(())
            }
        }
    }

    fn no() -> CoreError {
        CoreError::Io(std::io::Error::other("read only"))
    }

    impl VaultStore for Failing {
        fn head(&self) -> Result<Option<ChangeId>> {
            self.0.head()
        }
        fn commit(&mut self, _: &[PathBuf], _: &str, _: GpgSig<'_>) -> Result<ChangeId> {
            Err(no())
        }
        fn commit_empty(&mut self, _: &str, _: GpgSig<'_>) -> Result<ChangeId> {
            Err(no())
        }
        fn commit_merge(
            &mut self,
            _: &ChangeId,
            _: &BTreeMap<String, Option<Vec<u8>>>,
            _: &str,
            _: GpgSig<'_>,
        ) -> Result<ChangeId> {
            Err(no())
        }
        fn message(&self, id: &ChangeId) -> Result<String> {
            self.0.message(id)
        }
        fn parents(&self, id: &ChangeId) -> Result<Vec<ChangeId>> {
            self.check(id)?;
            self.0.parents(id)
        }
        fn time(&self, id: &ChangeId) -> Result<i64> {
            self.0.time(id)
        }
        fn read_at(&self, id: &ChangeId, path: &str) -> Result<Option<Vec<u8>>> {
            self.0.read_at(id, path)
        }
        fn changed_paths(&self, from: Option<&ChangeId>, to: &ChangeId) -> Result<Vec<String>> {
            self.0.changed_paths(from, to)
        }
        fn list_at(&self, id: &ChangeId) -> Result<Vec<String>> {
            self.0.list_at(id)
        }
        fn merge_base(&self, a: &ChangeId, b: &ChangeId) -> Result<Option<ChangeId>> {
            self.0.merge_base(a, b)
        }
        fn is_ancestor(&self, a: &ChangeId, b: &ChangeId) -> Result<bool> {
            self.0.is_ancestor(a, b)
        }
        fn range(&self, from: Option<&ChangeId>, to: &ChangeId) -> Result<Vec<ChangeId>> {
            self.0.range(from, to)
        }
        fn fast_forward(&mut self, _: &ChangeId) -> Result<()> {
            Err(no())
        }
        fn get_ref(&self, name: &str) -> Result<Option<ChangeId>> {
            self.0.get_ref(name)
        }
        fn refs_under(&self, prefix: &str) -> Result<Vec<(String, ChangeId)>> {
            self.0.refs_under(prefix)
        }
        fn set_ref(&mut self, _: &str, _: Option<&ChangeId>) -> Result<()> {
            Err(no())
        }
    }

    const WEB: &str = "01HAAAAAAAAAAAAAAAAAAAAAAA";
    const DB: &str = "01HBBBBBBBBBBBBBBBBBBBBBBB";

    fn host(id: &str, label: &str, addr: &str) -> String {
        format!("id = \"{id}\"\nlabel = \"{label}\"\nhostname = \"{addr}\"\n")
    }

    fn put(d: &TempDir, rel: &str, text: &str) -> PathBuf {
        let p = d.path().join(rel);
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(&p, text).unwrap();
        PathBuf::from(rel)
    }

    /// I-4: an unreadable change is skipped, never the vault: the host it touched still badges
    /// (generic text, from the sweep), the other change's host badges as usual, and the set says
    /// it is partial (so it isn't kept).
    #[test]
    fn one_unreadable_change_never_hides_the_others() {
        let d = TempDir::new().unwrap();
        let mut s = GitStore::init(d.path()).unwrap();
        let a = put(&d, "hosts/web.toml", &host(WEB, "web", "web.example.com"));
        let b = put(&d, "hosts/db.toml", &host(DB, "db", "db.example.com"));
        let h = s.commit(&[a.clone(), b.clone()], "trusted", None).unwrap();
        put(&d, "hosts/web.toml", &host(WEB, "web", "evil.example.com"));
        let c1 = s.commit(&[a], "web", None).unwrap();
        put(&d, "hosts/db.toml", &host(DB, "db", "worse.example.com"));
        let c2 = s.commit(&[b], "db", None).unwrap();
        let mut trust = TrustState::new(EntityId::new());
        trust.trusted_head = Some(h);
        let f = Failing(s, c1.clone());
        let pending = [
            (c1.clone(), Reason::NoManifest),
            (c2.clone(), Reason::NoManifest),
        ];
        let set = collect(&f, &trust, &pending, &c2).unwrap();
        assert!(set.partial);
        let web = set.hosts.iter().find(|w| w.host == WEB).unwrap();
        assert_eq!(
            (web.change.as_ref(), web.text.as_str()),
            (None, "host changed")
        );
        let db = set.hosts.iter().find(|w| w.host == DB).unwrap();
        assert_eq!(db.change.as_ref(), Some(&c2));
        assert_eq!(db.text, "address set to “worse.example.com”");
        // Readable, it is whole.
        let set = collect(&f.0, &trust, &pending, &c2).unwrap();
        assert!(!set.partial);
        assert!(set.hosts.iter().all(|w| w.change.is_some()), "{set:?}");
    }

    #[test]
    fn parts_are_capped() {
        let p: Vec<String> = (0..2000).map(|i| format!("env K{i} changed")).collect();
        assert_eq!(
            capped(&p),
            "env K0 changed, env K1 changed, env K2 changed, and 1997 more"
        );
    }
}
