//! One kept conflict as the Resolve conflict flyover shows it (§6.6, M3Conflicts): every field
//! of the file, the ones to choose and the ones that merged on their own, against the file as it
//! is now (the same "theirs" [`super::resolve`] uses), with the changes that wrote each side and
//! the earlier local versions kept. No secret reference and no sealed byte is ever rendered: a
//! secret reads only "sealed", a whole-file conflict only "changed" or "deleted".

use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

use toml::Value;

use super::engine::{check_rel, digest, load_conflict, resolved, Saved};
use super::review::{flatten, hidden, show};
use crate::merge::{merge3, Choice, Merged};
use crate::store::{ChangeId, VaultStore, MAX_FILE_BYTES};
use crate::{CoreError, Result};

/// The most changes walked when looking for the ones that wrote a side.
const WALK: usize = 500;

/// How a field came out of the merge.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Took {
    /// Neither side changed it.
    Same,
    /// Only this device changed it.
    Mine,
    /// Only the other side changed it.
    Theirs,
    /// Both sides made the same change.
    Both,
    /// Both changed it differently: the person chooses.
    Choose,
}

/// One field (a dotted key path; empty for a whole-file conflict). Values are as shown, with
/// entity ids as stored (the caller names them); a secret reads "sealed", never its id.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Row {
    pub key: Vec<String>,
    pub base: Option<String>,
    pub mine: Option<String>,
    pub theirs: Option<String>,
    pub took: Took,
    /// Holds a secret reference (or is a whole file): no value is shown.
    pub secret: bool,
}

/// An earlier local version: what it held that the newest one doesn't (secrets as "sealed").
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EarlierVersion {
    /// The change that wrote it, when found.
    pub change: Option<ChangeId>,
    /// That version had deleted the file.
    pub deleted: bool,
    pub fields: Vec<(Vec<String>, String)>,
}

/// One kept conflict, as `resolve` would see it now.
pub struct ConflictDetail {
    pub path: String,
    /// The file conflicts as a whole: one row at the empty key, mine or theirs.
    pub whole_file: bool,
    pub rows: Vec<Row>,
    /// The newest change on this device's side that wrote its version.
    pub mine_change: Option<ChangeId>,
    /// The other side's changes to the file since, newest first.
    pub theirs_changes: Vec<ChangeId>,
    /// `theirs_changes` is every one of them (the walk wasn't cut short, and the saved head is on
    /// this branch): only then may the other side be named.
    pub theirs_complete: bool,
    /// Newest first, at most five.
    pub earlier: Vec<EarlierVersion>,
    /// Older local versions dropped beyond those.
    pub earlier_dropped: usize,
    /// A digest of both sides as shown: a resolve made for another `seen` is stale.
    pub seen: String,
    saved: Saved,
    theirs: Option<Vec<u8>>,
}

impl ConflictDetail {
    /// The file `resolve` would write for `choices` now (None: deleted); refused as `resolve`
    /// refuses (a missing choice, an edit of a secret reference).
    pub fn preview(&self, choices: &[(Vec<String>, Choice)]) -> Result<Option<Vec<u8>>> {
        resolved(&self.path, &self.saved, self.theirs.clone(), choices)
    }
}

fn parse(b: Option<&[u8]>) -> BTreeMap<Vec<String>, Value> {
    let mut out = BTreeMap::new();
    if let Some(t) = b
        .and_then(|b| std::str::from_utf8(b).ok())
        .and_then(|s| s.parse::<toml::Table>().ok())
    {
        flatten(&mut vec![], &t, &mut out);
    }
    out
}

/// True when `v` at `k` is or holds a secret reference shown only as sealed.
fn holds_secret(k: &[String], v: Option<&Value>) -> bool {
    hidden(k)
        || matches!(v, Some(Value::Table(t)) if t.iter().any(|(sub, x)| {
            let mut p = k.to_vec();
            p.push(sub.clone());
            holds_secret(&p, Some(x))
        }))
}

fn shown(k: &[String], v: Option<&Value>, secret: bool) -> Option<String> {
    v.map(|v| if secret { "sealed".into() } else { show(k, v) })
}

/// Changes in `range(from, to)`, newest first, that wrote `path`: its file there differs from
/// every parent's (a merge that took one side as it was wrote nothing). True with them when the
/// walk saw the whole range.
fn writers(
    st: &dyn VaultStore,
    from: Option<&ChangeId>,
    to: &ChangeId,
    path: &str,
) -> Result<(Vec<ChangeId>, bool)> {
    let read = |c: &ChangeId| match st.read_at(c, path) {
        Err(CoreError::InvalidInput(_)) => Ok(None),
        r => r,
    };
    let mut out = vec![];
    let all = st.range(from, to)?;
    // shortcut: only the newest WALK changes are looked at; a side written longer ago is unnamed.
    for c in all.iter().rev().take(WALK) {
        let f = read(c)?;
        let mut fresh = true;
        for p in st.parents(c)? {
            if read(&p)? == f {
                fresh = false;
                break;
            }
        }
        if fresh {
            out.push(c.clone());
        }
    }
    Ok((out, all.len() <= WALK))
}

/// The file as it is now in the working tree at `root` (as `resolve` reads it): None when absent.
fn read_now(root: &Path, path: &str) -> Result<Option<Vec<u8>>> {
    check_rel(path)?;
    let p = root.join(path);
    match std::fs::symlink_metadata(&p) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(e.into()),
        Ok(m) if !m.is_file() => {
            return Err(CoreError::InvalidInput(format!("{path} is not a file")))
        }
        Ok(m) if m.len() > MAX_FILE_BYTES as u64 => {
            return Err(CoreError::InvalidInput(format!("{path} is too large")))
        }
        Ok(_) => {}
    }
    Ok(Some(std::fs::read(p)?))
}

fn rows(path: &str, s: &Saved, theirs: Option<&[u8]>) -> (bool, Vec<Row>) {
    let (b, m, t) = (s.base.as_deref(), s.mine.as_deref(), theirs);
    let fields = match merge3(path, b, m, t) {
        Merged::Conflict {
            whole_file: true, ..
        } => {
            let word =
                |x: Option<&[u8]>| Some(if x.is_some() { "changed" } else { "deleted" }.into());
            let row = Row {
                key: vec![],
                base: None,
                mine: word(m),
                theirs: word(t),
                took: Took::Choose,
                secret: true,
            };
            return (true, vec![row]);
        }
        Merged::Conflict { fields, .. } => fields,
        Merged::Clean(_) => vec![],
    };
    let (fb, fm, ft) = (parse(b), parse(m), parse(t));
    let mut out: Vec<Row> = fields
        .iter()
        .map(|f| {
            let secret = [&f.base, &f.mine, &f.theirs]
                .iter()
                .any(|v| holds_secret(&f.key_path, v.as_ref()));
            Row {
                key: f.key_path.clone(),
                base: shown(&f.key_path, f.base.as_ref(), secret),
                mine: shown(&f.key_path, f.mine.as_ref(), secret),
                theirs: shown(&f.key_path, f.theirs.as_ref(), secret),
                took: Took::Choose,
                secret,
            }
        })
        .collect();
    let keys: BTreeSet<&Vec<String>> = fb.keys().chain(fm.keys()).chain(ft.keys()).collect();
    for k in keys {
        if fields.iter().any(|f| k.starts_with(&f.key_path)) {
            continue;
        }
        let (bv, mv, tv) = (fb.get(k), fm.get(k), ft.get(k));
        let took = if mv == tv {
            if mv == bv {
                Took::Same
            } else {
                Took::Both
            }
        } else if mv == bv {
            Took::Theirs
        } else {
            Took::Mine
        };
        let secret = [bv, mv, tv].iter().any(|v| holds_secret(k, *v));
        out.push(Row {
            key: k.clone(),
            base: shown(k, bv, secret),
            mine: shown(k, mv, secret),
            theirs: shown(k, tv, secret),
            took,
            secret,
        });
    }
    (false, out)
}

/// The kept conflict on `path`, against the file as it is now in the working tree at `root`;
/// `st` is that vault's history, read only to time and name the sides (best effort: a head it
/// can't follow leaves a side untimed and unnamed); None reads no history at all (the fields
/// only, as a resolve checks them). `NotFound` when none is kept.
pub fn conflict_detail(
    root: &Path,
    st: Option<&dyn VaultStore>,
    conflicts_dir: &Path,
    path: &str,
) -> Result<ConflictDetail> {
    let s = load_conflict(conflicts_dir, path)?;
    let theirs = read_now(root, path)?;
    let (whole_file, rows) = rows(path, &s, theirs.as_deref());
    let mine_change = match (st, &s.mine_head, &s.theirs_head) {
        (Some(st), Some(mh), Some(th)) => st
            .merge_base(mh, th)
            .ok()
            .and_then(|base| writers(st, base.as_ref(), mh, path).ok())
            .and_then(|(w, _)| w.into_iter().next()),
        _ => None,
    };
    let head = st.and_then(|st| st.head().ok().flatten());
    let (theirs_changes, theirs_complete) = match (st, &s.mine_head, &head) {
        // The saved head must be on this branch, or the range would hold this device's own history.
        (Some(st), Some(mh), Some(h)) if st.is_ancestor(mh, h).unwrap_or(false) => {
            writers(st, Some(mh), h, path).unwrap_or_default()
        }
        _ => (vec![], false),
    };
    let now = parse(s.mine.as_deref());
    let mut earlier = vec![];
    for e in &s.earlier {
        let change = st.zip(e.head.as_ref()).and_then(|(st, h)| {
            writers(st, None, h, path)
                .ok()?
                .0
                .into_iter()
                .find(|c| matches!(st.read_at(c, path), Ok(at) if at == e.bytes))
        });
        let fields = parse(e.bytes.as_deref())
            .into_iter()
            .filter(|(k, x)| now.get(k) != Some(x))
            .map(|(k, x)| {
                let secret = holds_secret(&k, Some(&x));
                let text = shown(&k, Some(&x), secret).unwrap_or_default();
                (k, text)
            })
            .collect();
        earlier.push(EarlierVersion {
            change,
            deleted: e.bytes.is_none(),
            fields,
        });
    }
    Ok(ConflictDetail {
        path: path.to_owned(),
        whole_file,
        rows,
        mine_change,
        theirs_changes,
        theirs_complete,
        earlier,
        earlier_dropped: s.dropped,
        seen: digest(&s, theirs.as_deref()),
        saved: s,
        theirs,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn saved(b: &str, m: &str) -> Saved {
        Saved {
            base: Some(b.as_bytes().to_vec()),
            mine: Some(m.as_bytes().to_vec()),
            ..Saved::default()
        }
    }

    /// Every field is listed: the conflicts to choose, the rest by who changed it; a secret
    /// reference is only "sealed", on both sides of a conflict and in an auto-merged row.
    #[test]
    fn rows_say_who_changed_each_field_and_never_show_a_secret() {
        let b = "label = \"db\"\nhostname = \"a\"\nport = 22\ntags = [\"x\"]\n[proxy]\nhost = \"p\"\npassword = \"S-BASE\"\n";
        let m = "label = \"db\"\nhostname = \"m\"\nport = 22\ntags = [\"y\"]\n[proxy]\nhost = \"p\"\npassword = \"S-MINE\"\n";
        let t = "label = \"db\"\nhostname = \"t\"\nport = 2222\ntags = [\"y\"]\n[proxy]\nhost = \"q\"\npassword = \"S-THEIRS\"\n";
        let (whole, rows) = rows("hosts/db.toml", &saved(b, m), Some(t.as_bytes()));
        assert!(!whole);
        let by = |k: &str| {
            rows.iter()
                .find(|r| r.key.join(".") == k)
                .unwrap_or_else(|| panic!("{k} in {rows:?}"))
        };
        assert_eq!(by("hostname").took, Took::Choose);
        assert_eq!(
            (
                by("hostname").mine.as_deref(),
                by("hostname").theirs.as_deref()
            ),
            (Some("m"), Some("t"))
        );
        assert_eq!(by("label").took, Took::Same);
        assert_eq!(by("port").took, Took::Theirs);
        assert_eq!(by("tags").took, Took::Both);
        assert_eq!(by("proxy.host").took, Took::Theirs);
        let pw = by("proxy.password");
        assert_eq!((pw.took, pw.secret), (Took::Choose, true));
        assert_eq!(
            (pw.mine.as_deref(), pw.theirs.as_deref()),
            (Some("sealed"), Some("sealed"))
        );
        assert!(!format!("{rows:?}").contains("S-"), "{rows:?}");
        // A whole-file conflict (delete against edit) shows no bytes.
        let (whole, w) = super::rows("hosts/db.toml", &saved(b, m), None);
        assert!(whole);
        assert_eq!(w.len(), 1);
        assert_eq!(
            (w[0].mine.as_deref(), w[0].theirs.as_deref()),
            (Some("changed"), Some("deleted"))
        );
    }
}
