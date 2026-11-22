//! Host badges (§6.5, board M3Signing): which hosts an unverified change waiting for review
//! touches, and what it does to each, in words. Judged against the trusted version, never only
//! against a change's first parent: a merge or a parentless tree can hide a change from a
//! first-parent diff. A host also badges when anything it uses changes (its folder settings,
//! identity, key, jump host, startup snippet, tunnels, pinned host key or a sealed value it points
//! at). Any host whose file, or anything it uses, differs between the trusted head and the last
//! fetch badges, with a generic text when no change can be read to say why.
//!
//! The text is a vault file's content, so whoever wrote the change wrote it: values are quoted,
//! keys, values and labels are cleaned (no control or invisible formatting characters) and cut,
//! and a host shows at most [`MAX_PARTS`] parts, security-relevant ones first. No secret value,
//! ciphertext or secret id ever shows. A member is named only when the team's verifier
//! ([`TeamView`]) finds the signature valid and refuses the write.

use std::collections::{BTreeMap, BTreeSet, VecDeque};

use super::summary::{bounded, field, quoted_word, table, word, Names};
use crate::model::EntityId;
use crate::store::{ChangeId, VaultStore};
use crate::sync::review;
use crate::sync::INCOMING;
use crate::verify::{security_relevant_from, Reason, TeamView, TrustState};
use crate::{CoreError, Result};

/// How much a part matters, most first: where a connection goes (address, jump hosts, proxy
/// host), another security-relevant value, a sealed value, the rest.
pub const ROUTE: u8 = 0;
pub const SECURITY: u8 = 1;
pub const SEALED: u8 = 2;
pub const OTHER: u8 = 3;

/// One thing a change does to a host, and how much it matters.
pub type Part = (u8, String);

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
    /// Everything it does to the host, most important first.
    pub parts: Vec<Part>,
    /// [`words`] of `parts`: "address set to “10.20.1.50”, its identity deploy changed".
    pub text: String,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct WaitingSet {
    pub hosts: Vec<Waiting>,
    /// A waiting change couldn't be read; its hosts carry the generic text.
    pub partial: bool,
}

/// The most parts one host's text shows.
pub const MAX_PARTS: usize = 3;
const LONGEST_LABEL: usize = 40;

/// The hosts the changes waiting for review touch: the same set as Vault › Changes
/// ([`review::pending_in`]), less what this device accepted. Reads the repo only.
/// `opener`: this device's age identity (see [`crate::verify::verify_change`]).
pub fn waiting_hosts(
    store: &dyn VaultStore,
    trust: &TrustState,
    opener: Option<&age::x25519::Identity>,
) -> Result<WaitingSet> {
    let pending = review::pending_in(store, trust, opener)?;
    let Some(tip) = store.get_ref(INCOMING)? else {
        return Ok(WaitingSet::default());
    };
    collect(store, trust, &pending, &tip, opener)
}

pub(crate) fn collect(
    store: &dyn VaultStore,
    trust: &TrustState,
    pending: &[(ChangeId, Reason)],
    tip: &ChangeId,
    opener: Option<&age::x25519::Identity>,
) -> Result<WaitingSet> {
    if pending.is_empty() {
        return Ok(WaitingSet::default());
    }
    let th = trust.trusted_head.as_ref();
    let idx = Index::build(store, th)?;
    let view = TeamView::new(store, trust, opener);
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
            out.hosts.push(waiting(
                host,
                Some(c.clone()),
                Some(reason.clone()),
                refused.clone(),
                parts,
            ));
        }
    }
    // Backstop: whatever differs between the trusted version and the last fetch badges. A host
    // only this device's acceptances explain is left alone, unless a change couldn't be read.
    if let Some(th) = th {
        let mut generic: BTreeMap<String, Vec<Part>> = BTreeMap::new();
        for path in store.changed_paths(Some(th), tip)? {
            for (host, parts) in idx.affected_by(store, None, &path, &[]) {
                if explained.contains(&host) || (!out.partial && accepted.contains(&host)) {
                    continue;
                }
                generic.entry(host).or_default().extend(parts);
            }
        }
        for (host, parts) in generic {
            out.hosts.push(waiting(host, None, None, None, parts));
        }
    }
    Ok(out)
}

fn waiting(
    host: String,
    change: Option<ChangeId>,
    reason: Option<Reason>,
    refused: Option<String>,
    parts: Vec<Part>,
) -> Waiting {
    let parts = ordered(&parts);
    Waiting {
        host,
        change,
        reason,
        refused,
        text: words(&parts),
        parts,
    }
}

/// `parts` deduplicated, most important first (stable within a rank).
fn ordered(parts: &[Part]) -> Vec<Part> {
    let mut seen: Vec<Part> = vec![];
    for p in parts {
        if !seen.iter().any(|s| s.1 == p.1) {
            seen.push(p.clone());
        }
    }
    seen.sort_by_key(|p| p.0);
    seen
}

/// "a, b, c, and 2 more": the most important [`MAX_PARTS`] of `parts` (from one change or
/// several), so padding never pushes a security-relevant part out.
pub fn words(parts: &[Part]) -> String {
    let mut seen = ordered(parts);
    let cut = seen.split_off(MAX_PARTS.min(seen.len()));
    let text = seen.into_iter().map(|p| p.1).collect::<Vec<_>>().join(", ");
    let security = cut.iter().filter(|p| p.0 <= SECURITY).count();
    match (cut.len(), security) {
        (0, _) => text,
        (k, 0) => format!("{text}, and {k} more"),
        (k, j) => format!("{text}, and {k} more ({j} security-relevant)"),
    }
}

/// Host id → what change `c` does to it, against the trusted version. A path counts when `c`
/// changed it against any of its parents (against the trusted head, for a parentless change) and
/// its version differs from the trusted one: a side the team already trusts, merged in, is not
/// this change's.
fn touched(
    store: &dyn VaultStore,
    idx: &Index,
    th: Option<&ChangeId>,
    c: &ChangeId,
) -> Result<BTreeMap<String, Vec<Part>>> {
    let mut bases: Vec<Option<ChangeId>> = store.parents(c)?.into_iter().map(Some).collect();
    if bases.is_empty() {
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
    let mut out: BTreeMap<String, Vec<Part>> = BTreeMap::new();
    if paths.is_empty() {
        return Ok(out);
    }
    let sec: BTreeMap<String, Vec<String>> = match security_relevant_from(store, th, c) {
        Err(CoreError::InvalidInput(_)) => BTreeMap::new(),
        r => r?.into_iter().collect(),
    };
    // Where this change keeps each host id, read once and only if a move must be looked up.
    let ids = HostIds::new(store, c, &paths);
    // Labels as the trusted version has them, for ids it knows (M-2).
    let names = Names::at(
        store,
        [Some(c), th].into_iter().flatten().cloned().collect(),
    );
    for path in &paths {
        let detail = file_parts(&ids, idx, th, path, &sec, &names)?;
        for (host, parts) in idx.affected_by(store, Some(c), path, &detail) {
            out.entry(host).or_default().extend(parts);
        }
    }
    Ok(out)
}

fn is_host_file(path: &str) -> bool {
    path.starts_with("hosts/") && path.ends_with(".toml") && !path.ends_with("_folder.toml")
}

/// Reads `path` at `at`; `Err(())` when it is too large to read.
fn read(
    store: &dyn VaultStore,
    at: &ChangeId,
    path: &str,
) -> Result<std::result::Result<Option<Vec<u8>>, ()>> {
    match store.read_at(at, path) {
        Err(CoreError::InvalidInput(_)) => Ok(Err(())),
        r => r.map(Ok),
    }
}

/// What the change's version of `path` (`ids.c`) does against the trusted one (`th`). Empty: changed, with
/// nothing more to say (formatting only, or a file that doesn't parse).
fn file_parts(
    ids: &HostIds,
    idx: &Index,
    th: Option<&ChangeId>,
    path: &str,
    sec: &BTreeMap<String, Vec<String>>,
    names: &Names,
) -> Result<Vec<Part>> {
    let (store, c) = (ids.store, ids.c);
    if path.starts_with("secrets/") {
        return Ok(vec![]);
    }
    let before = th.map(|t| read(store, t, path)).transpose()?;
    let after = read(store, c, path)?;
    let (before, after) = match (before, after) {
        (Some(Err(())), _) | (_, Err(())) => {
            return Ok(vec![(SECURITY, "too large to show".to_owned())])
        }
        (b, Ok(a)) => (b.and_then(|x| x.ok()).flatten(), a),
    };
    // A trusted host gone from here is moved, if this change holds its id elsewhere; a host file
    // new here holding a trusted id whose own file this change dropped is that host, moved. Either
    // way it is compared with the trusted file at the old path (I-B, M-3).
    let moved = match (&before, &after) {
        (Some(_), None) if is_host_file(path) => idx
            .get(path)
            .and_then(|e| e.id.clone())
            .map(|id| ids.path_of(&id))
            .transpose()?
            .flatten()
            .map(|to| (path.to_owned(), to)),
        (None, Some(_)) if is_host_file(path) => {
            moved_from(store, idx, c, path)?.map(|(old, _)| (old, path.to_owned()))
        }
        _ => None,
    };
    if let Some((old, new)) = moved {
        let dir = new
            .strip_prefix("hosts/")
            .and_then(|p| p.rsplit_once('/'))
            .map_or_else(|| "the top folder".to_owned(), |(d, _)| format!("{d}/"));
        // A move changes what it inherits (jump hosts, proxy): a route change, said first.
        let mut parts = vec![(
            ROUTE,
            format!("host moved to {}", bounded(&dir, LONGEST_LABEL)),
        )];
        let b = th
            .map(|t| store.read_at(t, &old))
            .transpose()
            .ok()
            .flatten()
            .flatten();
        // The new file unreadable or not TOML still says so (M-2).
        match read(store, c, &new)? {
            Err(()) => parts.push((SECURITY, "too large to show".to_owned())),
            Ok(Some(a)) if !parses(&a) => parts.push((SECURITY, "host changed".to_owned())),
            Ok(Some(a)) => match b {
                Some(b) => parts.extend(compare(
                    &b,
                    &a,
                    sec.get(&new).or_else(|| sec.get(&old)),
                    names,
                )),
                // The trusted file can't be read to compare with: say it changed.
                None => parts.push((SECURITY, "host changed".to_owned())),
            },
            Ok(None) => {}
        }
        return Ok(parts);
    }
    match (before, after) {
        (Some(_), None) => Ok(match idx.get(path) {
            Some(_) if is_host_file(path) => vec![(SECURITY, "host removed".to_owned())],
            Some(_) => vec![(SECURITY, "removed".to_owned())],
            None => vec![],
        }),
        (None, None) => Ok(vec![]),
        // New here: every field is new (an empty file before).
        (b, Some(a)) => Ok(compare(&b.unwrap_or_default(), &a, sec.get(path), names)),
    }
}

fn parses(b: &[u8]) -> bool {
    std::str::from_utf8(b).is_ok_and(|t| t.parse::<toml::Table>().is_ok())
}

/// Where a connection goes: the address, jump hosts and proxy host (M-1).
fn route(k: &[String]) -> bool {
    match k {
        [one] => one == "hostname" || one == "jump",
        [p, f] => p == "proxy" && (f == "host" || f == "port" || f == "kind"),
        _ => false,
    }
}

/// Field by field, `b` → `a`: a value only for a security-relevant field that isn't a secret.
fn compare(b: &[u8], a: &[u8], sec: Option<&Vec<String>>, names: &Names) -> Vec<Part> {
    let parse = |b: &[u8]| {
        std::str::from_utf8(b)
            .ok()
            .and_then(|t| t.parse::<toml::Table>().ok())
    };
    let (Some(b), Some(a)) = (parse(b), parse(a)) else {
        return vec![];
    };
    let (mut bf, mut af) = (BTreeMap::new(), BTreeMap::new());
    review::flatten(&mut vec![], &b, &mut bf);
    review::flatten(&mut vec![], &a, &mut af);
    let keys: BTreeSet<&Vec<String>> = bf.keys().chain(af.keys()).collect();
    let security = |k: &[String]| {
        sec.is_some_and(|f| f.is_empty() || k.first().is_some_and(|top| f.contains(top)))
    };
    keys.into_iter()
        .filter(|k| !matches!(k.as_slice(), [x] if x == "id" || x == "slug"))
        .filter(|k| bf.get(*k) != af.get(*k))
        .map(|k| match af.get(k) {
            _ if review::hidden(k) => (SEALED, field(k, bf.get(k), af.get(k), names, true)),
            Some(v) if security(k) => (
                if route(k) { ROUTE } else { SECURITY },
                field(k, None, Some(v), names, true),
            ),
            None if security(k) => (SECURITY, format!("{} removed", quoted_word(k))),
            _ => (OTHER, format!("{} changed", quoted_word(k))),
        })
        .collect()
}

fn id_in(t: &toml::Table) -> Option<String> {
    t.get("id")
        .and_then(toml::Value::as_str)
        .filter(|s| s.parse::<EntityId>().is_ok())
        .map(str::to_owned)
}

/// Change `c`'s host files by the id each holds, among the paths it changed against the trusted
/// version (a moved host's new file is one of them): read once per change, and only when a move
/// must be looked up, so removing many hosts stays linear (I-1).
struct HostIds<'a> {
    store: &'a dyn VaultStore,
    c: &'a ChangeId,
    paths: &'a BTreeSet<String>,
    map: std::cell::RefCell<Option<BTreeMap<String, String>>>,
}

#[cfg(test)]
thread_local! {
    /// Host files `HostIds` parsed, for the linearity test.
    static PARSED: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

impl<'a> HostIds<'a> {
    fn new(store: &'a dyn VaultStore, c: &'a ChangeId, paths: &'a BTreeSet<String>) -> Self {
        Self {
            store,
            c,
            paths,
            map: std::cell::RefCell::new(None),
        }
    }

    /// The host file in `c` that holds `id`, if any.
    fn path_of(&self, id: &str) -> Result<Option<String>> {
        let mut map = self.map.borrow_mut();
        if map.is_none() {
            let mut m = BTreeMap::new();
            for path in self.paths.iter().filter(|p| is_host_file(p)) {
                #[cfg(test)]
                PARSED.with(|n| n.set(n.get() + 1));
                if let Ok(Some(t)) = table(self.store, Some(self.c), path) {
                    if let Some(i) = id_in(&t) {
                        m.entry(i).or_insert_with(|| path.clone());
                    }
                }
            }
            *map = Some(m);
        }
        Ok(map.as_ref().and_then(|m| m.get(id).cloned()))
    }
}

/// A host file at `path` (not in the trusted tree) that holds the id of a trusted host whose own
/// trusted path `c` no longer has: that host, moved here. (A file that merely claims a trusted
/// id while the host's own file is still there is not it: I-2.)
fn moved_from(
    store: &dyn VaultStore,
    idx: &Index,
    c: &ChangeId,
    path: &str,
) -> Result<Option<(String, String)>> {
    let Ok(Some(t)) = table(store, Some(c), path) else {
        return Ok(None);
    };
    let Some(id) = id_in(&t) else { return Ok(None) };
    let Some(old) = idx.path_of_host(&id) else {
        return Ok(None);
    };
    Ok(match store.read_at(c, &old) {
        Ok(None) => Some((old, id)),
        _ => None,
    })
}

/// One file of the trusted version that a host can depend on.
struct Entry {
    /// Its entity id (none for folder settings).
    id: Option<String>,
    label: String,
    /// The ids its fields point at (jump hosts, identity, key, startup snippet, a tunnel's host),
    /// and sealed values by the key that points at them.
    refs: Vec<(Vec<String>, String)>,
    /// A host's address and port, for the pinned host key that names them.
    addr: Option<(String, i64)>,
}

/// The trusted version's hosts, folder settings, identities, keys, snippets, tunnels and pinned
/// host keys, by path.
struct Index {
    by_path: BTreeMap<String, Entry>,
    th: Option<ChangeId>,
}

fn kind(path: &str) -> &'static str {
    if path.ends_with("_folder.toml") {
        "folder settings"
    } else if path.starts_with("hosts/") {
        "jump host"
    } else if path.starts_with("identities/") {
        "identity"
    } else if path.starts_with("snippets/") {
        "startup snippet"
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

/// The suffix that says what changed in a used file, and how much it matters (a used file whose
/// change can't be said is taken as security-relevant).
fn suffix(detail: &[Part]) -> (u8, String) {
    let d = ordered(detail);
    match d.as_slice() {
        [] => (SECURITY, String::new()),
        [one] => (one.0, format!(": {}", one.1)),
        [first, rest @ ..] => (first.0, format!(": {}, and {} more", first.1, rest.len())),
    }
}

impl Index {
    fn build(store: &dyn VaultStore, th: Option<&ChangeId>) -> Result<Index> {
        let mut by_path = BTreeMap::new();
        let Some(t0) = th else {
            return Ok(Index { by_path, th: None });
        };
        for path in store.list_at(t0)? {
            let top = path.split('/').next().unwrap_or_default();
            if !matches!(
                top,
                "hosts" | "identities" | "keys" | "snippets" | "tunnels" | "known_hosts"
            ) || !path.ends_with(".toml")
            {
                continue;
            }
            // Unreadable (too large) or not TOML: nothing it points at is known.
            let Ok(Some(t)) = table(store, Some(t0), &path) else {
                continue;
            };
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
            let addr = is_host_file(&path)
                .then(|| t.get("hostname").and_then(toml::Value::as_str))
                .flatten()
                .map(|h| {
                    let port = t
                        .get("port")
                        .and_then(toml::Value::as_integer)
                        .unwrap_or(22);
                    (h.to_owned(), port)
                });
            by_path.insert(
                path,
                Entry {
                    id: id_in(&t),
                    label,
                    refs: refs_of(&t),
                    addr,
                },
            );
        }
        Ok(Index {
            by_path,
            th: th.cloned(),
        })
    }

    fn get(&self, path: &str) -> Option<&Entry> {
        self.by_path.get(path)
    }

    fn path_of_host(&self, id: &str) -> Option<String> {
        self.by_path
            .iter()
            .find(|(p, e)| is_host_file(p) && e.id.as_deref() == Some(id))
            .map(|(p, _)| p.clone())
    }

    /// The trusted host at `path` (I-2: by path in the trusted tree, never by the id a waiting
    /// change writes).
    fn host_at(&self, path: &str) -> Option<String> {
        self.get(path)
            .filter(|_| is_host_file(path))
            .and_then(|e| e.id.clone())
    }

    fn is_host(&self, id: &str) -> bool {
        self.path_of_host(id).is_some()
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
    fn users_of(&self, id: &str, msg: &Part, out: &mut BTreeMap<String, Vec<Part>>) {
        let mut queue = VecDeque::from([id.to_owned()]);
        let mut seen = BTreeSet::from([id.to_owned()]);
        while let Some(x) = queue.pop_front() {
            for (path, e) in &self.by_path {
                if path.starts_with("tunnels/") || !e.refs.iter().any(|(_, r)| *r == x) {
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
                    out.entry(h.clone()).or_default().push(msg.clone());
                    if seen.insert(h.clone()) {
                        queue.push_back(h);
                    }
                }
            }
        }
    }

    /// `h` and every host that jumps through it get `msg`.
    fn host_and_users(&self, h: &str, msg: &Part, out: &mut BTreeMap<String, Vec<Part>>) {
        out.entry(h.to_owned()).or_default().push(msg.clone());
        self.users_of(h, msg, out);
    }

    /// `path`'s table as trusted and as in `c` (either may be missing).
    fn both(&self, store: &dyn VaultStore, c: Option<&ChangeId>, path: &str) -> Vec<toml::Table> {
        [self.th.as_ref(), c]
            .into_iter()
            .flatten()
            .filter_map(|at| table(store, Some(at), path).ok().flatten())
            .collect()
    }

    /// The hosts a change to `path` reaches, and what to say for each: its own file's `detail`
    /// for a host, "its identity deploy changed: …" for a host that uses what changed. `c` is the
    /// change (None for the sweep).
    fn affected_by(
        &self,
        store: &dyn VaultStore,
        c: Option<&ChangeId>,
        path: &str,
        detail: &[Part],
    ) -> BTreeMap<String, Vec<Part>> {
        let mut out: BTreeMap<String, Vec<Part>> = BTreeMap::new();
        let (rank, suffix) = suffix(detail);
        // A sealed value: each file that points at it, by the key that does.
        if let Some(sid) = path
            .strip_prefix("secrets/")
            .and_then(|p| p.strip_suffix(".age"))
        {
            for (p, e) in &self.by_path {
                for (k, _) in e.refs.iter().filter(|(k, r)| r == sid && review::hidden(k)) {
                    let what = format!("{} changed", word(k));
                    let msg = (
                        SEALED,
                        format!("its {} {} changed: {what}", kind(p), e.label),
                    );
                    if p.ends_with("_folder.toml") {
                        for (_, h) in self.hosts_under(&folder_of(p)) {
                            if let Some(id) = &h.id {
                                self.host_and_users(id, &msg, &mut out);
                            }
                        }
                    } else if let Some(id) = &e.id {
                        if is_host_file(p) {
                            out.entry(id.clone())
                                .or_default()
                                .push((SEALED, what.clone()));
                            let msg =
                                (SEALED, format!("its jump host {} changed: {what}", e.label));
                            self.users_of(id, &msg, &mut out);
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
            let msg = (rank, format!("its folder settings {name} changed{suffix}"));
            let hosts: Vec<String> = self
                .hosts_under(&dir)
                .filter_map(|(_, h)| h.id.clone())
                .collect();
            for id in hosts {
                self.host_and_users(&id, &msg, &mut out);
            }
            return out;
        }
        if path.starts_with("tunnels/") {
            // The host it runs on and the folder it applies to, as trusted and as changed.
            let tables = self.both(store, c, path);
            let label = self
                .get(path)
                .map(|e| e.label.clone())
                .or_else(|| {
                    tables
                        .iter()
                        .find_map(|t| t.get("label").and_then(toml::Value::as_str))
                        .map(|l| bounded(l, LONGEST_LABEL))
                })
                .unwrap_or_default();
            let msg = (rank, format!("its tunnel {label} changed{suffix}"));
            for t in &tables {
                if let Some(h) = t.get("host").and_then(toml::Value::as_str) {
                    if self.is_host(h) {
                        self.host_and_users(h, &msg, &mut out);
                    }
                }
                if let Some(toml::Value::Array(f)) = t.get("folder") {
                    let dir: Vec<&str> = f.iter().filter_map(toml::Value::as_str).collect();
                    let hosts: Vec<String> = self
                        .hosts_under(&dir.join("/"))
                        .filter_map(|(_, h)| h.id.clone())
                        .collect();
                    for h in hosts {
                        self.host_and_users(&h, &msg, &mut out);
                    }
                }
            }
            return out;
        }
        if path.starts_with("known_hosts/") {
            // The pinned key of an address: every host at that address and port.
            let msg = (rank, format!("its pinned host key changed{suffix}"));
            for t in self.both(store, c, path) {
                let (Some(h), port) = (
                    t.get("host").and_then(toml::Value::as_str),
                    t.get("port")
                        .and_then(toml::Value::as_integer)
                        .unwrap_or(22),
                ) else {
                    continue;
                };
                let hosts: Vec<String> = self
                    .by_path
                    .values()
                    .filter(|e| e.addr.as_ref().is_some_and(|(a, p)| a == h && *p == port))
                    .filter_map(|e| e.id.clone())
                    .collect();
                for id in hosts {
                    self.host_and_users(&id, &msg, &mut out);
                }
            }
            return out;
        }
        if is_host_file(path) {
            // In the trusted tree by path; else a trusted host moved here; else (a host only this
            // device has) by the change's first parent, when that is this device's head or
            // trusted (M-A).
            let id = self
                .host_at(path)
                .or_else(|| {
                    moved_from(store, self, c?, path)
                        .ok()
                        .flatten()
                        .map(|(_, id)| id)
                })
                .or_else(|| {
                    let p = store.parents(c?).ok()?.into_iter().next()?;
                    let ours = store.head().ok().flatten().as_ref() == Some(&p)
                        || self
                            .th
                            .as_ref()
                            .is_some_and(|t| store.is_ancestor(&p, t).unwrap_or(false));
                    if !ours {
                        return None;
                    }
                    id_in(&table(store, Some(&p), path).ok()??)
                });
            if let Some(id) = id {
                let own = if detail.is_empty() {
                    vec![(SECURITY, "host changed".to_owned())]
                } else {
                    detail.to_vec()
                };
                out.entry(id.clone()).or_default().extend(own);
                let label = self.get(path).map(|e| e.label.clone()).unwrap_or_default();
                let msg = (rank, format!("its jump host {label} changed{suffix}"));
                self.users_of(&id, &msg, &mut out);
            }
            return out;
        }
        if let Some(e) = self.get(path) {
            if let Some(id) = &e.id {
                let msg = (
                    rank,
                    format!("its {} {} changed{suffix}", kind(path), e.label),
                );
                self.users_of(id, &msg, &mut out);
            }
        }
        out
    }
}

/// The ids a file's fields point at, and sealed values by the key that points at them.
fn refs_of(t: &toml::Table) -> Vec<(Vec<String>, String)> {
    let mut flat = BTreeMap::new();
    review::flatten(&mut vec![], t, &mut flat);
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
    refs
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::store::{GitStore, GpgSig};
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
        fn as_any(&self) -> &dyn std::any::Any {
            self
        }
        fn as_any_mut(&mut self) -> &mut dyn std::any::Any {
            self
        }
        fn mark_team(&mut self) -> Result<()> {
            Err(no())
        }
        fn is_team(&self) -> Result<bool> {
            self.0.is_team()
        }
        fn oversized(&self, id: &ChangeId) -> Result<Option<String>> {
            self.check(id)?;
            self.0.oversized(id)
        }
        fn reset_to(&mut self, _: &ChangeId) -> Result<()> {
            Err(no())
        }
        fn commit_root(&mut self, _: &[PathBuf], _: &str, _: GpgSig<'_>) -> Result<ChangeId> {
            Err(no())
        }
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
        let set = collect(&f, &trust, &pending, &c2, None).unwrap();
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
        let set = collect(&f.0, &trust, &pending, &c2, None).unwrap();
        assert!(!set.partial);
        assert!(set.hosts.iter().all(|w| w.change.is_some()), "{set:?}");
    }

    #[test]
    fn parts_are_capped_most_important_first() {
        let mut p: Vec<Part> = (0..2000)
            .map(|i| (OTHER, format!("env K{i} changed")))
            .collect();
        assert_eq!(
            words(&p),
            "env K0 changed, env K1 changed, env K2 changed, and 1997 more"
        );
        // Padding never pushes a security-relevant part out, nor a sealed one.
        p.push((SEALED, "password changed".into()));
        p.push((SECURITY, "address set to “evil”".into()));
        assert_eq!(
            words(&p),
            "address set to “evil”, password changed, env K0 changed, and 1999 more"
        );
    }

    /// I-1: removing many hosts reads the change's host files once, not once per host; moving
    /// them all reads each new file once.
    #[test]
    fn many_moves_and_removals_stay_linear() {
        const N: usize = 300;
        let d = TempDir::new().unwrap();
        let mut s = GitStore::init(d.path()).unwrap();
        let id = |i: usize| format!("01H{:023}", i);
        let mut paths = vec![];
        for i in 0..N {
            paths.push(put(
                &d,
                &format!("hosts/h{i}.toml"),
                &host(&id(i), &format!("h{i}"), "x"),
            ));
        }
        let h = s.commit(&paths, "trusted", None).unwrap();
        let mut trust = TrustState::new(EntityId::new());
        trust.trusted_head = Some(h.clone());
        // All removed.
        for p in &paths {
            std::fs::remove_file(d.path().join(p)).unwrap();
        }
        let gone = s.commit(&paths, "remove all", None).unwrap();
        PARSED.with(|n| n.set(0));
        let set = collect(
            &s,
            &trust,
            &[(gone.clone(), Reason::NoManifest)],
            &gone,
            None,
        )
        .unwrap();
        assert_eq!(set.hosts.len(), N);
        assert!(set.hosts.iter().all(|w| w.text == "host removed"));
        assert!(
            PARSED.with(|n| n.get()) <= N,
            "{}",
            PARSED.with(|n| n.get())
        );
        // All back, moved to lab/, the last one with its address changed.
        let mut moved = vec![];
        for i in 0..N {
            let addr = if i == N - 1 { "y" } else { "x" };
            let text = host(&id(i), &format!("h{i}"), addr);
            moved.push(put(&d, &format!("hosts/lab/h{i}.toml"), &text));
        }
        let m = s.commit(&moved, "move all", None).unwrap();
        let mut trust2 = trust.clone();
        trust2.trusted_head = Some(h);
        PARSED.with(|n| n.set(0));
        let set = collect(&s, &trust2, &[(m.clone(), Reason::NoManifest)], &m, None).unwrap();
        assert!(
            PARSED.with(|n| n.get()) <= 2 * N,
            "{}",
            PARSED.with(|n| n.get())
        );
        let text = |i: usize| {
            set.hosts
                .iter()
                .find(|w| w.host == id(i))
                .map(|w| w.text.clone())
                .unwrap()
        };
        assert_eq!(text(0), "host moved to lab/");
        assert_eq!(text(N - 1), "host moved to lab/, address set to “y”");
    }

    #[test]
    fn route_parts_come_first_and_the_cut_says_how_many_matter() {
        let p: Vec<Part> = vec![
            (OTHER, "tags changed".into()),
            (SECURITY, "username set to “root”".into()),
            (SEALED, "password changed".into()),
            (SECURITY, "identity set to “x”".into()),
            (ROUTE, "address set to “evil”".into()),
        ];
        assert_eq!(
            words(&p),
            "address set to “evil”, username set to “root”, identity set to “x”, and 2 more (0 security-relevant)"
                .replace(" (0 security-relevant)", "")
        );
        let mut q = p.clone();
        q.push((SECURITY, "port set to “2222”".into()));
        assert_eq!(
            words(&q),
            "address set to “evil”, username set to “root”, identity set to “x”, and 3 more (1 security-relevant)"
        );
    }

    /// M-1: a jump host set ranks above an identity set, though "identity" sorts first.
    #[test]
    fn a_route_change_is_said_before_other_security_changes() {
        let d = TempDir::new().unwrap();
        let mut s = GitStore::init(d.path()).unwrap();
        let a = put(&d, "hosts/web.toml", &host(WEB, "web", "web.example.com"));
        let h = s.commit(std::slice::from_ref(&a), "trusted", None).unwrap();
        put(
            &d,
            "hosts/web.toml",
            &format!(
                "identity = \"{DB}\"\njump = [\"{DB}\"]\n{}",
                host(WEB, "web", "web.example.com")
            ),
        );
        let c = s.commit(&[a], "edit", None).unwrap();
        let mut trust = TrustState::new(EntityId::new());
        trust.trusted_head = Some(h);
        let set = collect(&s, &trust, &[(c.clone(), Reason::NoManifest)], &c, None).unwrap();
        assert_eq!(
            set.hosts[0].text,
            "jump through + “an unknown entry”, identity set to “an unknown entry”"
        );
    }
}
