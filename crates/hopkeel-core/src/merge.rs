//! Deterministic per-field three-way merge of TOML vault files (M3-R10).
//!
//! Consensus-critical: the verifier recomputes `merge3(base, p1, p2)` on every device and compares
//! bytes, so the output must not depend on the device, the run, or map iteration order. `toml::Table`
//! is a `BTreeMap` here (the workspace does not enable `preserve_order`), so keys come out sorted.
//! Conflict markers are never written.

use crate::{CoreError, Result};
use std::collections::BTreeSet;
use toml::{Table, Value};

#[derive(Debug, Clone, PartialEq)]
pub struct FieldConflict {
    pub key_path: Vec<String>,
    pub base: Option<Value>,
    pub mine: Option<Value>,
    pub theirs: Option<Value>,
}

#[derive(Debug, Clone, PartialEq)]
pub enum Merged {
    /// The merged file; `None` means deleted.
    Clean(Option<Vec<u8>>),
    Conflict {
        whole_file: bool,
        fields: Vec<FieldConflict>,
        /// Key paths that differed between the sides but merged on their own.
        auto: Vec<Vec<String>>,
    },
}

#[derive(Debug, Clone, PartialEq)]
pub enum Choice {
    Mine,
    Theirs,
    Edit(Value),
    /// Remove the field (an optional one the person emptied).
    Clear,
}

enum Inner {
    Whole,
    /// Deleted (`None`) or a merged table with no conflicts.
    Clean(Option<Table>),
    Fields {
        merged: Table,
        fields: Vec<FieldConflict>,
        auto: Vec<Vec<String>>,
    },
}

fn whole_file_kind(path: &str) -> bool {
    path.ends_with(".age") || path.starts_with(".hopkeel/")
}

/// Fields that hold a sealed secret id; `Choice::Edit` never writes these.
/// Derived from model.rs: `proxy.password`, `auth.secret` / `auth.key`, `totp.secret`,
/// `env.<NAME>.sealed`, and a key file's top-level `secret` / `passphrase`.
#[must_use]
pub fn is_secret_ref(key_path: &[String]) -> bool {
    let p: Vec<&str> = key_path.iter().map(String::as_str).collect();
    matches!(
        p.as_slice(),
        ["proxy", "password"]
            | ["auth", "secret"]
            | ["auth", "key"]
            | ["totp", "secret"]
            | ["env", _, "sealed"]
            | ["secret"]
            | ["passphrase"]
    )
}

/// True when `Edit(v)` at `key_path` could write a secret reference: the path is one, a parent of
/// one (`totp`, `proxy`, `auth`, `env`, `env.<NAME>`, the root), or `v` holds one below it.
pub(crate) fn edit_refused(key_path: &[String], v: &Value) -> bool {
    let p: Vec<&str> = key_path.iter().map(String::as_str).collect();
    if is_secret_ref(key_path)
        || matches!(
            p.as_slice(),
            [] | ["proxy" | "auth" | "totp" | "env"] | ["env", _]
        )
    {
        return true;
    }
    let Value::Table(t) = v else { return false };
    t.iter().any(|(k, sub)| {
        let mut path = key_path.to_vec();
        path.push(k.clone());
        edit_refused(&path, sub)
    })
}

fn parse(bytes: &[u8]) -> Option<Table> {
    std::str::from_utf8(bytes).ok()?.parse().ok()
}

fn merge_tables(
    base: &Table,
    mine: &Table,
    theirs: &Table,
    prefix: &[String],
    fields: &mut Vec<FieldConflict>,
    auto: &mut Vec<Vec<String>>,
) -> Table {
    let keys: BTreeSet<&String> = base
        .keys()
        .chain(mine.keys())
        .chain(theirs.keys())
        .collect();
    let mut out = Table::new();
    for k in keys {
        let (b, m, t) = (base.get(k), mine.get(k), theirs.get(k));
        let mut path = prefix.to_vec();
        path.push(k.clone());
        let take = if m == t {
            if m != b {
                auto.push(path);
            }
            m.cloned()
        } else if m == b {
            auto.push(path);
            t.cloned()
        } else if t == b {
            auto.push(path);
            m.cloned()
        } else if let (Some(Value::Table(mt)), Some(Value::Table(tt))) = (m, t) {
            let empty = Table::new();
            let bt = match b {
                Some(Value::Table(bt)) => bt,
                _ => &empty,
            };
            Some(Value::Table(merge_tables(bt, mt, tt, &path, fields, auto)))
        } else {
            fields.push(FieldConflict {
                key_path: path,
                base: b.cloned(),
                mine: m.cloned(),
                theirs: t.cloned(),
            });
            continue;
        };
        if let Some(v) = take {
            out.insert(k.clone(), v);
        }
    }
    out
}

/// Unparseable input becomes `Inner::Whole`, a whole-file conflict.
fn merge_inner(base: Option<&[u8]>, mine: Option<&[u8]>, theirs: Option<&[u8]>) -> Inner {
    let side = |s: Option<&[u8]>| match s {
        None => Some(None),
        Some(b) => parse(b).map(Some),
    };
    let (Some(b), Some(m), Some(t)) = (side(base), side(mine), side(theirs)) else {
        return Inner::Whole;
    };
    match (m, t) {
        (None, None) => Inner::Clean(None),
        // One side deleted: fine only if the other left the file as it was (or it never existed).
        (None, Some(t)) | (Some(t), None) => {
            if b.is_none() {
                Inner::Clean(Some(t))
            } else if b.as_ref() == Some(&t) {
                Inner::Clean(None)
            } else {
                Inner::Whole
            }
        }
        (Some(m), Some(t)) => {
            let b = b.unwrap_or_default();
            let (mut fields, mut auto) = (Vec::new(), Vec::new());
            let merged = merge_tables(&b, &m, &t, &[], &mut fields, &mut auto);
            if fields.is_empty() {
                Inner::Clean(Some(merged))
            } else {
                Inner::Fields {
                    merged,
                    fields,
                    auto,
                }
            }
        }
    }
}

fn whole_conflict() -> Merged {
    Merged::Conflict {
        whole_file: true,
        fields: Vec::new(),
        auto: Vec::new(),
    }
}

fn serialize(t: &Table) -> Option<Vec<u8>> {
    toml::to_string(t).ok().map(String::into_bytes)
}

#[must_use]
pub fn merge3(
    path: &str,
    base: Option<&[u8]>,
    mine: Option<&[u8]>,
    theirs: Option<&[u8]>,
) -> Merged {
    // Trivial cases keep the input bytes (git takes one side's blob as is); only a real
    // two-sided change is parsed and re-serialized.
    if mine == theirs || theirs == base {
        return Merged::Clean(mine.map(<[u8]>::to_vec));
    }
    if mine == base {
        return Merged::Clean(theirs.map(<[u8]>::to_vec));
    }
    if whole_file_kind(path) {
        return whole_conflict();
    }
    match merge_inner(base, mine, theirs) {
        Inner::Whole => whole_conflict(),
        Inner::Clean(None) => Merged::Clean(None),
        Inner::Clean(Some(t)) => {
            serialize(&t).map_or_else(whole_conflict, |b| Merged::Clean(Some(b)))
        }
        Inner::Fields { fields, auto, .. } => Merged::Conflict {
            whole_file: false,
            fields,
            auto,
        },
    }
}

fn dotted(p: &[String]) -> String {
    p.join(".")
}

fn set_path(t: &mut Table, path: &[String], v: Option<Value>) {
    let Some((last, parents)) = path.split_last() else {
        return;
    };
    let mut cur = t;
    for k in parents {
        // Conflict parents were tables on both sides, so they exist as tables in `merged`.
        let Some(Value::Table(next)) = cur.get_mut(k) else {
            return;
        };
        cur = next;
    }
    match v {
        Some(v) => cur.insert(last.clone(), v),
        None => cur.remove(last),
    };
}

/// Resolves every field conflict from `choices` (keyed by key path) and returns the merged file.
/// Errors name key paths only, never values.
pub fn apply_resolution(
    path: &str,
    base: Option<&[u8]>,
    mine: Option<&[u8]>,
    theirs: Option<&[u8]>,
    choices: &[(Vec<String>, Choice)],
) -> Result<Vec<u8>> {
    for (k, c) in choices {
        let refused = match c {
            Choice::Edit(v) => edit_refused(k, v),
            Choice::Clear => edit_refused(k, &Value::Boolean(false)),
            Choice::Mine | Choice::Theirs => false,
        };
        if refused {
            return Err(CoreError::InvalidInput(format!(
                "{} is a secret reference and cannot be edited",
                dotted(k)
            )));
        }
    }
    if whole_file_kind(path) {
        return Err(CoreError::InvalidInput(format!(
            "{path} conflicts as a whole file; it has no fields to resolve"
        )));
    }
    let (mut merged, fields) = match merge_inner(base, mine, theirs) {
        Inner::Whole => {
            return Err(CoreError::InvalidInput(format!(
                "{path} conflicts as a whole file; it has no fields to resolve"
            )))
        }
        Inner::Clean(None) => {
            return Err(CoreError::InvalidInput(format!(
                "{path} merges to a deletion"
            )))
        }
        Inner::Clean(Some(t)) => (t, Vec::new()),
        Inner::Fields { merged, fields, .. } => (merged, fields),
    };
    for f in fields {
        let Some((_, c)) = choices.iter().find(|(k, _)| *k == f.key_path) else {
            return Err(CoreError::InvalidInput(format!(
                "no resolution chosen for {}",
                dotted(&f.key_path)
            )));
        };
        let v = match c {
            Choice::Mine => f.mine,
            Choice::Theirs => f.theirs,
            Choice::Edit(v) => Some(v.clone()),
            Choice::Clear => None,
        };
        set_path(&mut merged, &f.key_path, v);
    }
    serialize(&merged)
        .ok_or_else(|| CoreError::Parse("merged file cannot be written as TOML".into()))
}

#[cfg(test)]
mod tests {
    use super::*;

    const P: &str = "hosts/h.toml";

    fn m(base: &str, mine: &str, theirs: &str) -> Merged {
        merge3(
            P,
            Some(base.as_bytes()),
            Some(mine.as_bytes()),
            Some(theirs.as_bytes()),
        )
    }
    fn clean(r: Merged) -> String {
        match r {
            Merged::Clean(Some(b)) => String::from_utf8(b).unwrap(),
            other => panic!("expected clean, got {other:?}"),
        }
    }
    fn conflict(r: Merged) -> (bool, Vec<FieldConflict>, Vec<Vec<String>>) {
        match r {
            Merged::Conflict {
                whole_file,
                fields,
                auto,
            } => (whole_file, fields, auto),
            other => panic!("expected conflict, got {other:?}"),
        }
    }
    fn kp(s: &[&str]) -> Vec<String> {
        s.iter().map(|x| (*x).to_string()).collect()
    }

    #[test]
    fn disjoint_field_edits_merge_clean() {
        let out = clean(m("a = 1\nb = 1\n", "a = 2\nb = 1\n", "a = 1\nb = 3\n"));
        assert_eq!(out, "a = 2\nb = 3\n");
    }

    #[test]
    fn same_field_same_value_is_clean() {
        let r = m("a = 1\n", "a = 2\n", "a = 2\n");
        assert_eq!(clean(r), "a = 2\n");
        let (_, _, auto) = conflict(m("a = 1\nb = 1\n", "a = 2\nb = 5\n", "a = 3\nb = 5\n"));
        assert_eq!(auto, vec![kp(&["b"])]);
    }

    #[test]
    fn same_field_different_values_conflict() {
        let (whole, f, auto) = conflict(m("a = 1\nb = 1\n", "a = 2\nb = 2\n", "a = 3\nb = 1\n"));
        assert!(!whole);
        assert_eq!(f.len(), 1);
        assert_eq!(f[0].key_path, kp(&["a"]));
        assert_eq!(f[0].base, Some(Value::Integer(1)));
        assert_eq!(f[0].mine, Some(Value::Integer(2)));
        assert_eq!(f[0].theirs, Some(Value::Integer(3)));
        assert_eq!(auto, vec![kp(&["b"])]);
    }

    #[test]
    fn nested_table_merges_recursively() {
        let base = "[proxy]\nhost = \"h\"\npassword = \"A\"\n";
        let ok = clean(m(
            base,
            "[proxy]\nhost = \"x\"\npassword = \"A\"\n",
            "[proxy]\nhost = \"h\"\npassword = \"B\"\n",
        ));
        assert_eq!(ok, "[proxy]\nhost = \"x\"\npassword = \"B\"\n");
        let (_, f, _) = conflict(m(
            base,
            "[proxy]\nhost = \"h\"\npassword = \"C\"\n",
            "[proxy]\nhost = \"h\"\npassword = \"B\"\n",
        ));
        assert_eq!(f[0].key_path, kp(&["proxy", "password"]));
    }

    #[test]
    fn arrays_are_whole_values() {
        let (_, f, _) = conflict(m(
            "t = [\"a\"]\n",
            "t = [\"a\", \"b\"]\n",
            "t = [\"a\", \"c\"]\n",
        ));
        assert_eq!(f[0].key_path, kp(&["t"]));
        assert_eq!(
            clean(m("t = [\"a\"]\n", "t = [\"a\", \"b\"]\n", "t = [\"a\"]\n")),
            "t = [\"a\", \"b\"]\n"
        );
    }

    #[test]
    fn delete_vs_edit_conflicts_whole_file() {
        let r = merge3(P, Some(b"a = 1\n"), None, Some(b"a = 2\n"));
        assert!(conflict(r).0);
        assert_eq!(
            merge3(P, Some(b"a = 1\n"), None, Some(b"a = 1\n")),
            Merged::Clean(None)
        );
        assert_eq!(merge3(P, Some(b"a = 1\n"), None, None), Merged::Clean(None));
    }

    #[test]
    fn age_and_policy_files_conflict_whole_file() {
        for p in ["secrets/x.age", ".hopkeel/policy.toml"] {
            let r = merge3(p, Some(b"0"), Some(b"1"), Some(b"2"));
            assert!(conflict(r).0, "{p}");
            // One side unchanged still resolves without a conflict.
            assert_eq!(
                merge3(p, Some(b"0"), Some(b"1"), Some(b"0")),
                Merged::Clean(Some(b"1".to_vec()))
            );
        }
        assert!(conflict(merge3("secrets/x.age", Some(b"0"), None, Some(b"2"))).0);
    }

    #[test]
    fn output_never_contains_conflict_markers() {
        let out = clean(m("a = 1\n", "a = 1\nb = 2\n", "a = 5\n"));
        for marker in ["<<<<<<<", "=======", ">>>>>>>"] {
            assert!(!out.contains(marker));
        }
    }

    #[test]
    fn unparseable_toml_conflicts_whole_file() {
        for bad in ["a = = 1", "\u{0}"] {
            assert!(conflict(m("a = 1\n", bad, "a = 2\n")).0);
            assert!(conflict(m("a = 1\n", "a = 2\n", bad)).0);
            assert!(conflict(m(bad, "a = 2\n", "a = 3\n")).0);
        }
        assert!(conflict(merge3(P, None, Some(&[0xff, 0xfe]), Some(b"a = 1\n"))).0);
    }

    #[test]
    fn both_added_merge_with_empty_base() {
        let r = merge3(P, None, Some(b"x = 1\ns = 1\n"), Some(b"y = 2\ns = 1\n"));
        assert_eq!(clean(r), "s = 1\nx = 1\ny = 2\n");
        let r = merge3(P, None, Some(b"s = 1\n"), Some(b"s = 2\n"));
        assert_eq!(conflict(r).1[0].key_path, kp(&["s"]));
        assert_eq!(merge3(P, None, None, None), Merged::Clean(None));
    }

    #[test]
    fn clean_output_round_trips() {
        let out = clean(m(
            "[a]\nx = 1\n[[l]]\nn = 1\n",
            "[a]\nx = 2\n[[l]]\nn = 1\n",
            "[a]\nx = 1\ny = \"s\"\n[[l]]\nn = 1\n",
        ));
        let t: Table = out.parse().unwrap();
        assert_eq!(toml::to_string(&t).unwrap(), out);
        assert_eq!(t["a"]["x"], Value::Integer(2));
    }

    #[test]
    fn table_keys_come_out_sorted() {
        // Guards the BTreeMap (no `preserve_order`): insertion order must never reach field-merged output.
        let out = clean(m(
            "a = 0\n",
            "zeta = 1\nalpha = 2\na = 0\n",
            "zeta = 1\nalpha = 2\na = 9\n",
        ));
        assert_eq!(out, "a = 9\nalpha = 2\nzeta = 1\n");
    }

    #[test]
    fn trivial_cases_keep_input_bytes() {
        // Struct-order, non-sorted bytes: a re-serialize would reorder them.
        let (b, x, y) = ("z = 1\na = 1\n", "z = 2\na = 1\n", "z = 1\na = 1\nm = 5\n");
        let bytes = |s: &str| Some(s.as_bytes().to_vec());
        let r = |b: Option<&str>, mi: Option<&str>, th: Option<&str>| {
            merge3(
                P,
                b.map(str::as_bytes),
                mi.map(str::as_bytes),
                th.map(str::as_bytes),
            )
        };
        assert_eq!(r(Some(b), Some(x), Some(x)), Merged::Clean(bytes(x)));
        assert_eq!(r(Some(b), Some(x), Some(b)), Merged::Clean(bytes(x)));
        assert_eq!(r(Some(b), Some(b), Some(y)), Merged::Clean(bytes(y)));
        assert_eq!(r(None, Some(x), None), Merged::Clean(bytes(x)));
        assert_eq!(r(None, None, Some(y)), Merged::Clean(bytes(y)));
        assert_eq!(r(Some(b), None, None), Merged::Clean(None));
        // Unparseable only conflicts when both sides changed.
        assert_eq!(
            r(Some(b), Some("= ="), Some(b)),
            Merged::Clean(bytes("= ="))
        );
    }

    #[test]
    fn secret_ref_keys() {
        for p in [
            &["proxy", "password"][..],
            &["auth", "secret"],
            &["auth", "key"],
            &["totp", "secret"],
            &["env", "TOKEN", "sealed"],
            &["secret"],
            &["passphrase"],
        ] {
            assert!(is_secret_ref(&kp(p)), "{p:?}");
        }
        for p in [
            &["proxy", "host"][..],
            &["env", "TOKEN"],
            &["label"],
            &["env", "a", "b", "sealed"],
        ] {
            assert!(!is_secret_ref(&kp(p)), "{p:?}");
        }
    }

    fn resolve(choices: &[(Vec<String>, Choice)]) -> Result<Vec<u8>> {
        apply_resolution(
            P,
            Some(b"a = 1\nb = 1\n[proxy]\npassword = \"A\"\n"),
            Some(b"a = 2\nb = 2\n[proxy]\npassword = \"B\"\n"),
            Some(b"a = 3\nb = 1\n[proxy]\npassword = \"C\"\n"),
            choices,
        )
    }

    #[test]
    fn apply_resolution_mine_theirs_edit() {
        let out = resolve(&[
            (kp(&["a"]), Choice::Edit(Value::Integer(9))),
            (kp(&["proxy", "password"]), Choice::Theirs),
        ])
        .unwrap();
        assert_eq!(
            String::from_utf8(out).unwrap(),
            "a = 9\nb = 2\n\n[proxy]\npassword = \"C\"\n"
        );
        let out = resolve(&[
            (kp(&["a"]), Choice::Mine),
            (kp(&["proxy", "password"]), Choice::Mine),
        ])
        .unwrap();
        assert!(String::from_utf8(out).unwrap().starts_with("a = 2\n"));
    }

    #[test]
    fn apply_resolution_refuses_secret_edit_and_missing_choice() {
        let e = resolve(&[
            (kp(&["a"]), Choice::Mine),
            (
                kp(&["proxy", "password"]),
                Choice::Edit(Value::String("leak".into())),
            ),
        ])
        .unwrap_err();
        let msg = e.to_string();
        assert!(msg.contains("proxy.password") && !msg.contains("leak"));
        let e = resolve(&[(kp(&["a"]), Choice::Mine)]).unwrap_err();
        assert!(e.to_string().contains("proxy.password"));
        assert!(apply_resolution("x.age", None, Some(b"1"), Some(b"2"), &[]).is_err());
    }

    /// Clearing removes a plain field, never a secret reference (or a parent holding one).
    #[test]
    fn clear_removes_a_field_but_never_a_secret_reference() {
        let e = resolve(&[
            (kp(&["a"]), Choice::Mine),
            (kp(&["proxy", "password"]), Choice::Clear),
        ])
        .unwrap_err();
        assert!(e.to_string().contains("proxy.password"), "{e}");
        let out = resolve(&[
            (kp(&["a"]), Choice::Clear),
            (kp(&["proxy", "password"]), Choice::Mine),
        ])
        .unwrap();
        assert!(!String::from_utf8(out).unwrap().contains("a = "));
        for parent in [&["proxy"][..], &[], &["env", "X"]] {
            let e = apply_resolution(
                P,
                None,
                Some(b"a = 1\n"),
                Some(b"a = 2\n"),
                &[(kp(parent), Choice::Clear)],
            );
            assert!(e.is_err(), "{parent:?}");
        }
    }

    #[test]
    fn apply_resolution_deletion_choice_removes_key() {
        let out = apply_resolution(
            P,
            Some(b"a = 1\n"),
            Some(b""),
            Some(b"a = 2\n"),
            &[(kp(&["a"]), Choice::Mine)],
        )
        .unwrap();
        assert_eq!(out, b"");
    }

    #[test]
    fn edit_cannot_reach_secret_refs_through_a_parent() {
        let sealed = |k: &str| {
            let mut t = Table::new();
            t.insert(k.into(), Value::String("id".into()));
            Value::Table(t)
        };
        let nested = |outer: &[&str], k: &str| {
            outer.iter().rev().fold(sealed(k), |v, o| {
                let mut t = Table::new();
                t.insert((*o).into(), v);
                Value::Table(t)
            })
        };
        for (path, v) in [
            (vec!["totp"], sealed("secret")),
            (vec!["proxy"], sealed("password")),
            (vec!["auth"], sealed("secret")),
            (vec!["env"], nested(&["N"], "sealed")),
            (vec!["env", "N"], sealed("sealed")),
            (vec![], nested(&["totp"], "secret")),
        ] {
            let k = kp(&path);
            let r = apply_resolution(
                P,
                Some(b"a = 1\n"),
                Some(b"a = 2\n"),
                Some(b"a = 3\n"),
                &[(k, Choice::Edit(v))],
            );
            assert!(
                r.unwrap_err().to_string().contains("secret reference"),
                "{path:?}"
            );
        }
        // A non-secret edit still passes the guard.
        assert!(!edit_refused(&kp(&["a"]), &Value::Integer(1)));
    }

    // Guards cross-device consensus: every device must produce these exact bytes. Do NOT "update"
    // an expected file to make this pass; a diff here means the merge output changed for everyone.
    #[test]
    fn golden_outputs_are_byte_identical() {
        let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/merge_golden");
        let read = |n: &str, k: &str| std::fs::read(dir.join(format!("{n}.{k}.toml"))).unwrap();
        let mut names: Vec<String> = std::fs::read_dir(&dir)
            .unwrap()
            .filter_map(|e| {
                let n = e.unwrap().file_name().into_string().unwrap();
                n.strip_suffix(".expected.toml").map(str::to_string)
            })
            .collect();
        names.sort();
        assert_eq!(names.len(), 6);
        for n in names {
            let got = merge3(
                P,
                Some(&read(&n, "base")),
                Some(&read(&n, "mine")),
                Some(&read(&n, "theirs")),
            );
            assert_eq!(got, Merged::Clean(Some(read(&n, "expected"))), "{n}");
        }
    }
}
