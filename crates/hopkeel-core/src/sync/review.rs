//! Reviewing outside changes (§6.5, P114): what waits, what a change did field by field, and
//! acting on it. Accepting is device-local (`TrustState.accepted`, never committed); endorsing is
//! a signed empty `endorse` change, made only when the endorse rule (M3-R8) would verify it for
//! everyone else. Nothing here reaches the network: the caller runs a round afterwards.

use std::collections::BTreeMap;
use std::path::Path;

use super::{sync, PushOutcome, RefPayload, SyncOutcome, SyncProvider, INCOMING};
use crate::change::Signer;
use crate::merge::is_secret_ref;
use crate::store::{ChangeId, VaultStore};
use crate::vault::Vault;
use crate::verify::{accept, advance, endorse_refusal, security_relevant_from, Reason, TrustState};
use crate::{CoreError, Result};

/// The incoming changes not trusted on this device, oldest first, each with why. Judged afresh
/// from the last fetch (`trust` is not changed); empty when nothing was fetched or the remote's
/// history was rewritten (the round reports that). A change holding a file too large for a vault
/// is listed unread (`TooLarge`), as the round reports it, and nothing after it is judged.
pub fn pending(v: &Vault, trust: &TrustState) -> Result<Vec<(ChangeId, Reason)>> {
    pending_in(v.repo()?, trust)
}

/// [`pending`] over a vault's repo, for readers outside the vault (a read-only open).
pub fn pending_in(store: &dyn VaultStore, trust: &TrustState) -> Result<Vec<(ChangeId, Reason)>> {
    let Some(tip) = store.get_ref(INCOMING)? else {
        return Ok(vec![]);
    };
    if let Some(h) = &trust.trusted_head {
        if !store.is_ancestor(h, &tip)? {
            return Ok(vec![]);
        }
    }
    if let Some((c, path)) = too_large_in(store, trust)? {
        return Ok(vec![(c, Reason::TooLarge { path })]);
    }
    let a = advance(store, &mut trust.clone(), &tip)?;
    Ok(if a.rewritten { vec![] } else { a.unverified })
}

/// The first change since the trusted head in the last fetch that holds a file too large for a
/// vault, with that file. While there is one, no round gets past it: nothing fetched is applied.
pub fn too_large(v: &Vault, trust: &TrustState) -> Result<Option<(ChangeId, String)>> {
    too_large_in(v.repo()?, trust)
}

fn too_large_in(store: &dyn VaultStore, trust: &TrustState) -> Result<Option<(ChangeId, String)>> {
    let Some(tip) = store.get_ref(INCOMING)? else {
        return Ok(None);
    };
    for c in store.range(trust.trusted_head.as_ref(), &tip)? {
        if let Some(path) = store.oversized(&c)? {
            return Ok(Some((c, path)));
        }
    }
    Ok(None)
}

/// `u` is on the local branch (accepted and applied, or trusted).
pub fn applied(v: &Vault, u: &ChangeId) -> Result<bool> {
    let store = v.repo()?;
    Ok(match store.head()? {
        Some(h) => store.is_ancestor(u, &h)?,
        None => false,
    })
}

/// The engine's view of the remote with no network: `fetch` answers the last fetched tip and a
/// push is "offline", so a round only applies what this device now trusts (offline first: an
/// accept takes effect from the last fetch while the server can't be reached).
pub struct Local;

fn no_network() -> CoreError {
    CoreError::Io(std::io::Error::other(
        "not sent: applied on this computer only",
    ))
}

impl SyncProvider for Local {
    fn tip(&self) -> Result<Option<ChangeId>> {
        Err(no_network())
    }
    fn fetch(&self, s: &mut dyn VaultStore) -> Result<Option<ChangeId>> {
        s.get_ref(INCOMING)
    }
    fn push(&self, _: &dyn VaultStore, _: &ChangeId, _: Option<&ChangeId>) -> Result<PushOutcome> {
        Err(no_network())
    }
    fn clone_into(&self, _: &Path) -> Result<Box<dyn VaultStore>> {
        Err(no_network())
    }
    fn is_empty(&self) -> Result<bool> {
        Err(no_network())
    }
    fn push_ref(&self, _: &dyn VaultStore, _: &str, _: &[u8]) -> Result<()> {
        Err(no_network())
    }
    fn fetch_refs(&self, _: &mut dyn VaultStore, _: &str) -> Result<Vec<RefPayload>> {
        Err(no_network())
    }
    fn delete_ref(&self, _: &str) -> Result<()> {
        Err(no_network())
    }
}

/// Why nothing in a team vault is accepted or endorsed (owner, 2026-11-23).
pub const NO_REVIEW: &str =
    "A team vault has nothing to review: a change from outside the vault is refused.";

/// Refused (`Forbidden`, [`NO_REVIEW`]) for a team vault: members' changes apply on their own and
/// anything else is refused, never accepted or endorsed. Personal vaults keep their review.
pub fn review_allowed(v: &Vault) -> Result<()> {
    if v.is_team() {
        return Err(CoreError::Forbidden(NO_REVIEW.into()));
    }
    Ok(())
}

/// Accept `u` on this device only and apply what that makes trusted (the trusted head moves; the
/// local branch follows, merging this device's own changes). Nothing is committed for the accept
/// itself and nothing is pushed. The caller saves `trust`.
pub fn accept_change(
    v: &mut Vault,
    trust: &mut TrustState,
    u: &ChangeId,
    signer: &dyn Signer,
    conflicts_dir: &Path,
) -> Result<SyncOutcome> {
    review_allowed(v)?;
    known(v.repo_mut()?, u)?;
    if let Some((_, path)) = too_large(v, trust)? {
        return Err(CoreError::Forbidden(format!(
            "a newer change holds a file too large for a vault ({path}); nothing fetched can be applied until it is removed"
        )));
    }
    accept(trust, u);
    apply_local(v, trust, signer, conflicts_dir)
}

/// One round against the last fetch, without the network (see [`Local`]).
fn apply_local(
    v: &mut Vault,
    trust: &mut TrustState,
    signer: &dyn Signer,
    conflicts_dir: &Path,
) -> Result<SyncOutcome> {
    if v.repo_mut()?.get_ref(INCOMING)?.is_none() {
        return Err(CoreError::NotFound("nothing has been fetched".into()));
    }
    sync(v, &Local, trust, signer, conflicts_dir)
}

/// `u` is a change the last fetch brought in (or one already applied).
fn known(store: &dyn VaultStore, u: &ChangeId) -> Result<()> {
    let tip = store.get_ref(INCOMING)?;
    let head = store.head()?;
    for t in [tip, head].into_iter().flatten() {
        if store.is_ancestor(u, &t).unwrap_or(false) {
            return Ok(());
        }
    }
    Err(CoreError::NotFound(
        "that change is not in this vault".into(),
    ))
}

#[derive(Debug, Clone, PartialEq, Eq)]
#[must_use]
pub enum Endorsed {
    /// The endorse change, on the local branch, to be pushed by the next round that reaches the
    /// server; `applied` is the local round that first brought U onto the branch, if one ran.
    Made {
        id: ChangeId,
        applied: Option<SyncOutcome>,
    },
    /// Not made: the team would not verify it (or `u` builds on a change still untrusted here).
    Refused(Reason),
}

/// Why this device may not endorse `u` now, or None: the same endorse rule peers run
/// ([`endorse_refusal`]), plus `u` must become trusted here once accepted (every change it builds
/// on is trusted or accepted). Nothing is written.
pub fn endorse_check(
    v: &Vault,
    trust: &TrustState,
    u: &ChangeId,
    signer: &dyn Signer,
) -> Result<Option<Reason>> {
    review_allowed(v)?;
    if v.read_only() {
        return Ok(Some(Reason::UnknownDevice));
    }
    let store = v.repo()?;
    known(store, u)?;
    let tip = store.get_ref(INCOMING)?;
    let head = store.head()?;
    // Nothing reads a file too large for a vault, and no round gets past one: leave it alone.
    if let Some((_, path)) = too_large(v, trust)? {
        return Ok(Some(Reason::TooLarge { path }));
    }
    let e = v.endorse_manifest(u, signer, &endorse_summary(u))?;
    let tips: Vec<ChangeId> = [head.clone(), tip.clone()].into_iter().flatten().collect();
    if let Some(r) = endorse_refusal(store, trust, u, &e, &tips)? {
        return Ok(Some(r));
    }
    let mut t = trust.clone();
    accept(&mut t, u);
    let reached = match tip {
        Some(tip) => {
            let a = advance(store, &mut t, &tip)?;
            match a.new_head {
                Some(h) if !a.rewritten => store.is_ancestor(u, &h)?,
                _ => false,
            }
        }
        None => false,
    } || store
        .head()?
        .is_some_and(|h| store.is_ancestor(u, &h).unwrap_or(false));
    Ok((!reached).then_some(Reason::UntrustedParent))
}

fn endorse_summary(u: &ChangeId) -> String {
    format!("endorse {}", u.0.get(..7).unwrap_or(&u.0))
}

/// Endorse `u` for the team (§6.5): refused when [`endorse_check`] says so, with nothing changed.
/// Otherwise `u` is accepted on this device, applied, and a signed empty `endorse` change naming
/// it is committed on the local branch. The caller saves `trust` and runs a round to push it.
pub fn endorse(
    v: &mut Vault,
    trust: &mut TrustState,
    u: &ChangeId,
    signer: &dyn Signer,
    conflicts_dir: &Path,
) -> Result<Endorsed> {
    if let Some(r) = endorse_check(v, trust, u, signer)? {
        return Ok(Endorsed::Refused(r));
    }
    accept(trust, u);
    let applied_now = if applied(v, u)? {
        None
    } else {
        Some(apply_local(v, trust, signer, conflicts_dir)?)
    };
    let store = v.repo()?;
    let head = store
        .head()?
        .ok_or_else(|| CoreError::Conflict("nothing to endorse on".into()))?;
    if !store.is_ancestor(u, &head)? {
        return Err(CoreError::Conflict(
            "the change could not be applied here; sync, then try again".into(),
        ));
    }
    let e = v.endorse_manifest(u, signer, &endorse_summary(u))?;
    Ok(Endorsed::Made {
        id: v.commit_endorse(&e, signer)?,
        applied: applied_now,
    })
}

/// How one file changed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FileChange {
    Added,
    Removed,
    Changed,
}

/// One field of a TOML file before and after: dotted key path and display text. A secret
/// reference never shows its value: "sealed" before, "changed" after (or "sealed" if unchanged).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FieldRow {
    pub field: String,
    pub before: String,
    pub after: String,
    pub changed: bool,
    pub security: bool,
    /// A secret reference: `before` / `after` read only "sealed" / "changed".
    pub sealed: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FileDiff {
    pub path: String,
    pub change: FileChange,
    /// Field view (TOML files); empty for a sealed blob or a file that does not parse.
    pub rows: Vec<FieldRow>,
    /// Changed lines only, `-` then `+`; a sealed blob reads "sealed blob changed".
    pub file_diff: String,
}

/// Every age file starts with this; such bytes are a sealed blob wherever they sit.
const AGE_HEADER: &[u8] = b"age-encryption.org/";

/// A sealed blob, by name or by content: never read into a diff.
fn sealed_blob(path: &str, before: Option<&[u8]>, after: Option<&[u8]>) -> bool {
    path.ends_with(".age")
        || [before, after]
            .into_iter()
            .flatten()
            .any(|b| b.starts_with(AGE_HEADER))
}

/// A secret reference shown only as "sealed" / "changed". An identity's `auth.key` names a key
/// entity (shown by name), not a sealed value.
pub(crate) fn hidden(k: &[String]) -> bool {
    is_secret_ref(k) && k != ["auth", "key"]
}

/// What change `id` did against its first parent, per file, with no secret value and no
/// ciphertext anywhere in it.
pub fn change_diff(store: &dyn VaultStore, id: &ChangeId) -> Result<Vec<FileDiff>> {
    change_diff_or(store, id, None)
}

/// [`change_diff`], but a change with no parent is diffed against `base` (the trusted head): a
/// parentless change in the fetch is a whole tree, and "everything added" would hide what it
/// changes against what this device uses.
pub fn change_diff_or(
    store: &dyn VaultStore,
    id: &ChangeId,
    base: Option<&ChangeId>,
) -> Result<Vec<FileDiff>> {
    let parent = store
        .parents(id)?
        .into_iter()
        .next()
        .or_else(|| base.cloned());
    // A change holding a file too large to read is shown as such, never read (it can't be endorsed).
    let security: BTreeMap<String, Vec<String>> =
        match security_relevant_from(store, parent.as_ref(), id) {
            Err(CoreError::InvalidInput(_)) => BTreeMap::new(),
            r => r?.into_iter().collect(),
        };
    let mut out = vec![];
    for path in store.changed_paths(parent.as_ref(), id)? {
        let read = |c: &ChangeId| match store.read_at(c, &path) {
            Err(CoreError::InvalidInput(_)) => Ok(Err(())),
            r => r.map(Ok),
        };
        let (before, after) = match (parent.as_ref().map(read).transpose()?, read(id)?) {
            (Some(Err(())), _) | (_, Err(())) => {
                out.push(FileDiff {
                    path,
                    change: FileChange::Changed,
                    rows: vec![],
                    file_diff: "file too large to show".to_owned(),
                });
                continue;
            }
            (b, Ok(a)) => (b.and_then(|b| b.ok()).flatten(), a),
        };
        let change = match (&before, &after) {
            (None, _) => FileChange::Added,
            (_, None) => FileChange::Removed,
            _ => FileChange::Changed,
        };
        let sec = security.get(&path);
        let text = |b: &Option<Vec<u8>>| {
            b.as_ref()
                .map(|b| String::from_utf8(b.clone()).ok())
                .unwrap_or(Some(String::new()))
        };
        let (rows, file_diff) = if sealed_blob(&path, before.as_deref(), after.as_deref()) {
            let what = match change {
                FileChange::Added => "sealed blob added",
                FileChange::Removed => "sealed blob removed",
                FileChange::Changed => "sealed blob changed",
            };
            (vec![], what.to_owned())
        } else {
            match (text(&before), text(&after)) {
                (Some(b), Some(a)) => (field_rows(&b, &a, sec), line_diff(&b, &a)),
                _ => (vec![], "binary file changed".to_owned()),
            }
        };
        out.push(FileDiff {
            path,
            change,
            rows,
            file_diff,
        });
    }
    Ok(out)
}

pub(crate) fn flatten(
    prefix: &mut Vec<String>,
    t: &toml::Table,
    out: &mut BTreeMap<Vec<String>, toml::Value>,
) {
    for (k, v) in t {
        prefix.push(k.clone());
        match v {
            toml::Value::Table(sub) if !is_secret_ref(prefix) => flatten(prefix, sub, out),
            _ => {
                out.insert(prefix.clone(), v.clone());
            }
        }
        prefix.pop();
    }
}

pub(crate) fn show(path: &[String], v: &toml::Value) -> String {
    match v {
        toml::Value::String(s) => s.clone(),
        toml::Value::Array(a) => {
            let sep = if path == ["jump"] { " › " } else { ", " };
            a.iter().map(|x| show(&[], x)).collect::<Vec<_>>().join(sep)
        }
        other => other.to_string(),
    }
}

/// The field view; `sec` lists the security-relevant top-level keys of this file (an empty
/// list: the whole file is).
fn field_rows(before: &str, after: &str, sec: Option<&Vec<String>>) -> Vec<FieldRow> {
    let parse = |s: &str| s.parse::<toml::Table>().ok();
    let (Some(b), Some(a)) = (
        if before.is_empty() {
            Some(toml::Table::new())
        } else {
            parse(before)
        },
        if after.is_empty() {
            Some(toml::Table::new())
        } else {
            parse(after)
        },
    ) else {
        return vec![];
    };
    let (mut bf, mut af) = (BTreeMap::new(), BTreeMap::new());
    flatten(&mut vec![], &b, &mut bf);
    flatten(&mut vec![], &a, &mut af);
    let keys: std::collections::BTreeSet<&Vec<String>> = bf.keys().chain(af.keys()).collect();
    keys.into_iter()
        .map(|k| {
            let (x, y) = (bf.get(k), af.get(k));
            let changed = x != y;
            let (before, after) = if hidden(k) {
                let sealed = |v: Option<&toml::Value>| v.map_or("", |_| "sealed").to_owned();
                (
                    sealed(x),
                    if changed && y.is_some() {
                        "changed".into()
                    } else {
                        sealed(y)
                    },
                )
            } else {
                (
                    x.map(|v| show(k, v)).unwrap_or_default(),
                    y.map(|v| show(k, v)).unwrap_or_default(),
                )
            };
            let security = changed
                && sec.is_some_and(|f| f.is_empty() || k.first().is_some_and(|t| f.contains(t)));
            FieldRow {
                field: k.join("."),
                before,
                after,
                changed,
                security,
                sealed: hidden(k),
            }
        })
        .collect()
}

/// Changed lines only: an LCS diff, `-` lines then `+` lines per hunk.
pub(crate) fn line_diff(before: &str, after: &str) -> String {
    let (b, a): (Vec<&str>, Vec<&str>) = (before.lines().collect(), after.lines().collect());
    // shortcut: quadratic LCS; vault files are small TOML. Past ~4M cells, show all as replaced.
    if b.len().saturating_mul(a.len()) > 4_000_000 {
        let mut out: Vec<String> = b.iter().map(|l| format!("-{l}")).collect();
        out.extend(a.iter().map(|l| format!("+{l}")));
        return out.join("\n");
    }
    let (n, m) = (b.len(), a.len());
    let mut lcs = vec![vec![0u32; m + 1]; n + 1];
    for i in (0..n).rev() {
        for j in (0..m).rev() {
            lcs[i][j] = if b[i] == a[j] {
                lcs[i + 1][j + 1] + 1
            } else {
                lcs[i + 1][j].max(lcs[i][j + 1])
            };
        }
    }
    let (mut i, mut j) = (0, 0);
    let (mut out, mut minus, mut plus) = (vec![], vec![], vec![]);
    let flush = |out: &mut Vec<String>, minus: &mut Vec<String>, plus: &mut Vec<String>| {
        out.append(minus);
        out.append(plus);
    };
    while i < n || j < m {
        if i < n && j < m && b[i] == a[j] {
            flush(&mut out, &mut minus, &mut plus);
            i += 1;
            j += 1;
        } else if j < m && (i == n || lcs[i][j + 1] >= lcs[i + 1][j]) {
            plus.push(format!("+{}", a[j]));
            j += 1;
        } else {
            minus.push(format!("-{}", b[i]));
            i += 1;
        }
    }
    flush(&mut out, &mut minus, &mut plus);
    out.join("\n")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn line_diff_shows_only_changed_lines() {
        let d = line_diff("a = 1\nb = 2\nc = 3\n", "a = 1\nb = 5\nc = 3\nd = 4\n");
        assert_eq!(d, "-b = 2\n+b = 5\n+d = 4");
        assert_eq!(line_diff("", "x"), "+x");
    }

    #[test]
    fn age_blobs_are_sealed_by_name_or_header() {
        assert!(sealed_blob("secrets/x.age", None, Some(b"anything")));
        assert!(sealed_blob(
            "notes.toml",
            None,
            Some(b"age-encryption.org/v1\n-> X25519")
        ));
        assert!(sealed_blob(
            "notes.toml",
            Some(b"age-encryption.org/v1"),
            None
        ));
        assert!(!sealed_blob("notes.toml", Some(b"a = 1"), Some(b"a = 2")));
    }

    #[test]
    fn an_identity_key_is_shown_by_id_not_sealed() {
        let b = "[auth]\ntype = \"key\"\nkey = \"01HX0000000000000000000000\"\n";
        let a = "[auth]\ntype = \"key\"\nkey = \"01J30000000000000000000000\"\n";
        let rows = field_rows(b, a, Some(&vec![]));
        let key = rows.iter().find(|r| r.field == "auth.key").unwrap();
        assert!(!key.sealed && key.security);
        assert_eq!(key.after, "01J30000000000000000000000");
    }

    #[test]
    fn secret_refs_read_sealed_and_changed() {
        let b = "hostname = \"a\"\n[auth]\nsecret = \"01HX0000000000000000000000\"\n";
        let a = "hostname = \"b\"\n[auth]\nsecret = \"01J30000000000000000000000\"\n";
        let rows = field_rows(b, a, Some(&vec!["hostname".into()]));
        let secret = rows.iter().find(|r| r.field == "auth.secret").unwrap();
        assert_eq!(
            (secret.before.as_str(), secret.after.as_str()),
            ("sealed", "changed")
        );
        assert!(!secret.security);
        let host = rows.iter().find(|r| r.field == "hostname").unwrap();
        assert!(host.security && host.changed);
    }
}
