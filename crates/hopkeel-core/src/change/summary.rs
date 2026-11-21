//! Human summaries of trusted changes (§6.5): one group per change ("Priya changed 3 hosts in
//! prod/") with one line per file ("port 22 → 2222", "jump through + edge-1"). Built on the review
//! diff ([`review::change_diff`]), so a secret never shows: a secret reference reads "password
//! changed", a sealed blob only "secret changed". Entity ids are shown by name, never raw.
//! Unverified changes are never summarised: they belong to Vault › Changes.

use std::collections::{BTreeMap, BTreeSet};

use crate::model::EntityId;
use crate::store::{ChangeId, VaultStore};
use crate::sync::policy_at;
use crate::sync::review::{self, FileChange, FileDiff};
use crate::verify::{verify_change, TrustState, Verdict};
use crate::{CoreError, Result};

/// One file of a change, in words.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Item {
    /// The file's path in the vault (`hosts/prod/api-2.toml`).
    pub path: String,
    /// "port 22 → 2222", "tags + #replica", "password changed", "added".
    pub text: String,
    /// A trusted value someone connects with changed (the review diff's per-row flags).
    pub security: bool,
}

/// One change, in words.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Group {
    pub change: ChangeId,
    /// The signer's name from the policy at that change, when the verifier vouches for it;
    /// "Someone" otherwise (an accepted or endorsed outside change).
    pub who: String,
    /// "Priya changed 3 hosts in prod/".
    pub text: String,
    /// One per file; empty when the text already says it all (one file added or removed).
    pub items: Vec<Item>,
}

/// Who wrote a change the verifier did not vouch for: an outside change accepted here or endorsed
/// by a member, or one whose manifest doesn't check out (it may name anyone).
const SOMEONE: &str = "Someone";

/// The trusted changes in `from..to`, oldest first. See [`summarise_ids`].
pub fn summarise(
    store: &dyn VaultStore,
    trust: &TrustState,
    from: Option<&ChangeId>,
    to: &ChangeId,
) -> Result<Vec<Group>> {
    summarise_ids(store, trust, &store.range(from, to)?)
}

/// `ids` in words, leaving out every change not on the line this device trusts (an unverified
/// one, or one no longer in the history) and those with nothing to tell (merges, endorses).
pub fn summarise_ids(
    store: &dyn VaultStore,
    trust: &TrustState,
    ids: &[ChangeId],
) -> Result<Vec<Group>> {
    let Some(head) = &trust.trusted_head else {
        return Ok(vec![]);
    };
    let mut out = vec![];
    for c in ids {
        // An id this history no longer holds is not on the trusted line either.
        if store.is_ancestor(c, head).unwrap_or(false) {
            out.extend(describe(store, c, Some(head))?);
        }
    }
    Ok(out)
}

/// The signer's name, only when the verifier vouches for the change itself under the policy at
/// its parent (signature, device, parents and files): an accepted change's manifest may be forged
/// and name anyone. `head`: the trusted head, for the parent's trust.
fn signer(store: &dyn VaultStore, id: &ChangeId, head: Option<&ChangeId>) -> Option<String> {
    let parent = store.parents(id).ok()?.into_iter().next()?;
    let policy = policy_at(store, &parent).ok()?;
    let trusted = |x: &ChangeId| head.is_some_and(|h| store.is_ancestor(x, h).unwrap_or(false));
    match verify_change(store, id, &|_| Ok(policy.clone()), &trusted).ok()? {
        Verdict::Verified { person, .. } => policy
            .member(person)
            .map(|m| m.name.clone())
            .filter(|n| !n.is_empty()),
        Verdict::Unverified(_) => None,
    }
}

/// Change `id` in words, trusted or not (a Changes card describes waiting ones too). None for a
/// merge (its sides are listed on their own) or a change with no files (an endorse). `head`: the
/// trusted head; the signer is named only for a change the verifier vouches for.
pub fn describe(
    store: &dyn VaultStore,
    id: &ChangeId,
    head: Option<&ChangeId>,
) -> Result<Option<Group>> {
    let parents = store.parents(id)?;
    if parents.len() > 1 {
        return Ok(None);
    }
    let diff = review::change_diff(store, id)?;
    let mut files: Vec<&FileDiff> = diff.iter().collect();
    // A sealed value written with its host is said by the host's line ("password changed").
    if files.iter().any(|f| !f.path.starts_with("secrets/")) {
        files.retain(|f| !f.path.starts_with("secrets/"));
    }
    if files.is_empty() {
        return Ok(None);
    }
    let names = Names::new(store, id, parents.first())?;
    let who = signer(store, id, head).unwrap_or_else(|| SOMEONE.to_owned());
    let items = if files.len() == 1 && files[0].change != FileChange::Changed {
        vec![]
    } else {
        files
            .iter()
            .map(|f| item(store, id, parents.first(), f, &names))
            .collect::<Result<_>>()?
    };
    Ok(Some(Group {
        change: id.clone(),
        text: format!("{who} {}", what(&files, &names)),
        who,
        items,
    }))
}

/// Entity ids as of the change (and its parent, for one it removed), by label.
struct Names(BTreeMap<String, String>);

impl Names {
    fn new(store: &dyn VaultStore, id: &ChangeId, parent: Option<&ChangeId>) -> Result<Self> {
        let mut m = BTreeMap::new();
        for c in parent.into_iter().chain([id]) {
            for path in store.list_at(c)? {
                let top = path.split('/').next().unwrap_or_default();
                if !matches!(top, "hosts" | "identities" | "keys" | "snippets")
                    || !path.ends_with(".toml")
                {
                    continue;
                }
                let bytes = match store.read_at(c, &path) {
                    Ok(Some(b)) => b,
                    Ok(None) | Err(CoreError::InvalidInput(_)) => continue,
                    Err(e) => return Err(e),
                };
                let Some(t) = std::str::from_utf8(&bytes)
                    .ok()
                    .and_then(|t| t.parse::<toml::Table>().ok())
                else {
                    continue;
                };
                if let (Some(toml::Value::String(i)), Some(toml::Value::String(l))) =
                    (t.get("id"), t.get("label"))
                {
                    m.insert(i.clone(), l.clone());
                }
            }
        }
        Ok(Self(m))
    }

    /// A value as the user knows it: an entity id by its label, never raw.
    fn of(&self, s: &str) -> String {
        if s.parse::<EntityId>().is_err() {
            return s.to_owned();
        }
        self.0
            .get(s)
            .cloned()
            .unwrap_or_else(|| "an unknown entry".to_owned())
    }
}

/// What a file holds: (one, many), and whether it is counted ("2 hosts") or not ("access").
type Noun = (&'static str, &'static str, bool);

fn noun(path: &str) -> Noun {
    match path.split('/').next().unwrap_or_default() {
        "hosts" if path.ends_with("_folder.toml") => ("folder settings", "folder settings", false),
        "hosts" => ("host", "hosts", true),
        "tunnels" => ("tunnel", "tunnels", true),
        "snippets" => ("snippet", "snippets", true),
        "identities" => ("identity", "identities", true),
        "keys" => ("key", "keys", true),
        "known_hosts" => ("known host", "known hosts", true),
        "views" => ("view", "views", true),
        "secrets" => ("secret", "secrets", true),
        ".hopkeel" if path.starts_with(".hopkeel/members") => ("member", "members", true),
        ".hopkeel" if path.starts_with(".hopkeel/access") => ("access", "access", false),
        ".hopkeel" => ("vault settings", "vault settings", false),
        _ => ("file", "files", true),
    }
}

/// A file's name without its kind's folder: `hosts/prod/api-2.toml` → `prod/api-2`. None when
/// it has no name to show (vault settings, or an id with no label).
fn name(path: &str, names: &Names) -> Option<String> {
    let (top, rest) = path.split_once('/')?;
    if top == ".hopkeel" && !path.starts_with(".hopkeel/members") {
        return None;
    }
    let rest = rest
        .strip_suffix(".toml")
        .or_else(|| rest.strip_suffix(".age"))
        .unwrap_or(rest);
    let (dir, stem) = rest.rsplit_once('/').unwrap_or(("", rest));
    if stem.parse::<EntityId>().is_ok() {
        // A file named by id (a sealed value): its label, or nothing.
        return names.0.get(stem).map(|l| match dir {
            "" => l.clone(),
            d => format!("{d}/{l}"),
        });
    }
    Some(rest.to_owned())
}

/// The group's sentence after the name: "changed 3 hosts in prod/", "added host staging/worker".
fn what(files: &[&FileDiff], names: &Names) -> String {
    let verb = if files.iter().all(|f| f.change == FileChange::Added) {
        "added"
    } else if files.iter().all(|f| f.change == FileChange::Removed) {
        "removed"
    } else {
        "changed"
    };
    let mut kinds: Vec<(Noun, Vec<&FileDiff>)> = vec![];
    for f in files {
        let n = noun(&f.path);
        match kinds.iter_mut().find(|(k, _)| *k == n) {
            Some((_, v)) => v.push(f),
            None => kinds.push((n, vec![f])),
        }
    }
    let count = |(one, many, counted): Noun, n: usize| match (counted, n) {
        (false, _) => many.to_owned(),
        (true, 1) => format!("1 {one}"),
        (true, n) => format!("{n} {many}"),
    };
    match kinds.as_slice() {
        [((one, many, counted), fs)] => match (fs.as_slice(), counted) {
            (_, false) => format!("{verb} {many}"),
            ([f], true) => match name(&f.path, names) {
                Some(n) => format!("{verb} {one} {n}"),
                None => format!("{verb} a {one}"),
            },
            (fs, true) => {
                let folder = common_folder(fs.iter().filter_map(|f| name(&f.path, names)));
                match folder {
                    Some(d) => format!("{verb} {} {many} in {d}/", fs.len()),
                    None => format!("{verb} {} {many}", fs.len()),
                }
            }
        },
        // Several kinds span several areas: no folder.
        _ => {
            let parts: Vec<String> = kinds.iter().map(|(k, fs)| count(*k, fs.len())).collect();
            match parts.split_last() {
                Some((last, rest)) if !rest.is_empty() => {
                    format!("{verb} {} and {last}", rest.join(", "))
                }
                _ => format!("{verb} {}", parts.join("")),
            }
        }
    }
}

/// The folder every name sits in (`prod` for `prod/api-2` and `prod/db/x`); None when they share none.
fn common_folder(names: impl Iterator<Item = String>) -> Option<String> {
    let mut common: Option<Vec<String>> = None;
    for n in names {
        let dirs: Vec<String> = n.split('/').map(str::to_owned).collect();
        let dirs = &dirs[..dirs.len().saturating_sub(1)];
        common = Some(match common {
            None => dirs.to_vec(),
            Some(c) => c
                .iter()
                .zip(dirs)
                .take_while(|(a, b)| a == b)
                .map(|(a, _)| a.clone())
                .collect(),
        });
    }
    common.filter(|c| !c.is_empty()).map(|c| c.join("/"))
}

/// A file's line. A host or tunnel added or removed is not counted as security-relevant: no
/// trusted value it connects with changed (board M3Summaries A).
fn item(
    store: &dyn VaultStore,
    id: &ChangeId,
    parent: Option<&ChangeId>,
    f: &FileDiff,
    names: &Names,
) -> Result<Item> {
    let whole = f.path.starts_with("hosts/") || f.path.starts_with("tunnels/");
    let security = f.rows.iter().any(|r| r.security) && (f.change == FileChange::Changed || !whole);
    // The review diff's file text is a fixed marker for a sealed blob or an unreadable file.
    let text = if let Some(how) = f.file_diff.strip_prefix("sealed blob ") {
        format!("secret {how}")
    } else if f.file_diff == "file too large to show" {
        "too large to show".to_owned()
    } else {
        match f.change {
            FileChange::Added => "added".to_owned(),
            FileChange::Removed => "removed".to_owned(),
            FileChange::Changed => fields(store, id, parent, f, names)?,
        }
    };
    Ok(Item {
        path: f.path.clone(),
        text,
        security,
    })
}

fn table(store: &dyn VaultStore, at: Option<&ChangeId>, path: &str) -> Result<Option<toml::Table>> {
    let Some(at) = at else {
        return Ok(Some(toml::Table::new()));
    };
    Ok(match store.read_at(at, path)? {
        None => Some(toml::Table::new()),
        Some(b) => std::str::from_utf8(&b)
            .ok()
            .and_then(|t| t.parse::<toml::Table>().ok()),
    })
}

/// "port 22 → 2222, tags + #replica"; "changed" when the file is not TOML.
fn fields(
    store: &dyn VaultStore,
    id: &ChangeId,
    parent: Option<&ChangeId>,
    f: &FileDiff,
    names: &Names,
) -> Result<String> {
    let (Some(b), Some(a)) = (
        table(store, parent, &f.path)?,
        table(store, Some(id), &f.path)?,
    ) else {
        return Ok("changed".to_owned());
    };
    let (mut bf, mut af) = (BTreeMap::new(), BTreeMap::new());
    review::flatten(&mut vec![], &b, &mut bf);
    review::flatten(&mut vec![], &a, &mut af);
    let keys: BTreeSet<&Vec<String>> = bf.keys().chain(af.keys()).collect();
    let parts: Vec<String> = keys
        .into_iter()
        // The id never changes; a slug follows its label, which is said instead.
        .filter(|k| !matches!(k.as_slice(), [x] if x == "id" || x == "slug"))
        .filter(|k| bf.get(*k) != af.get(*k))
        .map(|k| field(k, bf.get(k), af.get(k), names))
        .collect();
    Ok(if parts.is_empty() {
        "changed".to_owned()
    } else {
        parts.join(", ")
    })
}

/// A field in words: `hostname` → "address", `auth.secret` → "password".
fn word(k: &[String]) -> String {
    let p: Vec<&str> = k.iter().map(String::as_str).collect();
    match p.as_slice() {
        ["hostname"] => "address".into(),
        ["jump"] => "jump through".into(),
        ["auth", "secret"] => "password".into(),
        ["auth", "key"] => "key".into(),
        ["proxy", "password"] => "proxy password".into(),
        ["totp", "secret"] => "one-time code secret".into(),
        ["env", n, "sealed"] => format!("{n} secret"),
        _ => p.join(" ").replace('_', " "),
    }
}

const LONGEST: usize = 60;

fn value(v: &toml::Value, names: &Names) -> String {
    let s = match v {
        toml::Value::String(s) => names.of(s),
        toml::Value::Array(a) => a
            .iter()
            .map(|x| value(x, names))
            .collect::<Vec<_>>()
            .join(", "),
        other => other.to_string(),
    };
    if s.chars().count() > LONGEST {
        format!("{}…", s.chars().take(LONGEST - 1).collect::<String>())
    } else {
        s
    }
}

fn field(k: &[String], x: Option<&toml::Value>, y: Option<&toml::Value>, names: &Names) -> String {
    let w = word(k);
    if review::hidden(k) {
        // A secret reference: never its value, nor the id it points at.
        return match (x, y) {
            (None, _) => format!("{w} set"),
            (_, None) => format!("{w} removed"),
            _ => format!("{w} changed"),
        };
    }
    fn text(v: Option<&toml::Value>) -> Option<&str> {
        match v {
            Some(toml::Value::String(s)) => Some(s.as_str()),
            _ => None,
        }
    }
    let (tb, ta) = (text(x), text(y));
    if k == ["body"] || tb.is_some_and(|s| s.contains('\n')) || ta.is_some_and(|s| s.contains('\n'))
    {
        let d = review::line_diff(tb.unwrap_or(""), ta.unwrap_or(""));
        let minus = d.lines().filter(|l| l.starts_with('-')).count();
        let plus = d.lines().filter(|l| l.starts_with('+')).count();
        let n = minus.max(plus);
        return format!("{w} changed ({n} line{})", if n == 1 { "" } else { "s" });
    }
    fn list(v: Option<&toml::Value>) -> Option<Vec<&toml::Value>> {
        match v {
            None => Some(vec![]),
            Some(toml::Value::Array(a)) => Some(a.iter().collect()),
            Some(_) => None,
        }
    }
    if let (Some(lb), Some(la)) = (list(x), list(y)) {
        if x.is_some() || y.is_some() {
            let tag = |v: &toml::Value| {
                let s = value(v, names);
                if k == ["tags"] && !s.starts_with('#') {
                    format!("#{s}")
                } else {
                    s
                }
            };
            let mut parts: Vec<String> = la
                .iter()
                .filter(|v| !lb.contains(v))
                .map(|v| format!("+ {}", tag(v)))
                .collect();
            parts.extend(
                lb.iter()
                    .filter(|v| !la.contains(v))
                    .map(|v| format!("− {}", tag(v))),
            );
            if parts.is_empty() {
                return format!("{w} reordered");
            }
            return format!("{w} {}", parts.join(" "));
        }
    }
    match (x, y) {
        (None, Some(b)) => format!("{w} set to {}", value(b, names)),
        (Some(_), None) => format!("{w} removed"),
        (Some(a), Some(b)) => format!("{w} {} → {}", value(a, names), value(b, names)),
        (None, None) => format!("{w} changed"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn k(s: &str) -> Vec<String> {
        s.split('.').map(str::to_owned).collect()
    }

    #[test]
    fn field_words_and_values() {
        let n = Names(BTreeMap::from([(
            "01HZZZZZZZZZZZZZZZZZZZZZZZ".to_owned(),
            "edge-1".to_owned(),
        )]));
        let v = |s: &str| toml::Value::String(s.into());
        assert_eq!(
            field(&k("port"), Some(&22.into()), Some(&2222.into()), &n),
            "port 22 → 2222"
        );
        let jump = toml::Value::Array(vec![v("01HZZZZZZZZZZZZZZZZZZZZZZZ")]);
        assert_eq!(
            field(&k("jump"), None, Some(&jump), &n),
            "jump through + edge-1"
        );
        let tags = toml::Value::Array(vec![v("a"), v("replica")]);
        let was = toml::Value::Array(vec![v("a"), v("old")]);
        assert_eq!(
            field(&k("tags"), Some(&was), Some(&tags), &n),
            "tags + #replica − #old"
        );
        assert_eq!(
            field(&k("auth.secret"), Some(&v("x")), Some(&v("y")), &n),
            "password changed"
        );
        assert_eq!(
            field(
                &k("identity"),
                None,
                Some(&v("01HYYYYYYYYYYYYYYYYYYYYYYY")),
                &n
            ),
            "identity set to an unknown entry"
        );
        assert_eq!(
            field(&k("body"), Some(&v("a\nb\nc\n")), Some(&v("a\nx\nc\n")), &n),
            "body changed (1 line)"
        );
    }

    #[test]
    fn common_folder_is_the_shared_prefix() {
        let f = |v: &[&str]| common_folder(v.iter().map(|s| (*s).to_owned()));
        assert_eq!(f(&["prod/a", "prod/db/b"]), Some("prod".into()));
        assert_eq!(f(&["prod/a", "staging/b"]), None);
        assert_eq!(f(&["a", "b"]), None);
    }
}
