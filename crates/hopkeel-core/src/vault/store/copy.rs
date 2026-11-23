//! Copying hosts and folders, inside one vault or into another (owner fix 2), and moving them
//! between vaults. Everything is planned first (every secret decrypted, every path chosen, both
//! vaults' write rules and re-seals judged in memory), then written as one change per vault.
use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::PathBuf;

use secrecy::SecretString;
use serde::Serialize;

use super::{
    check_copy_items, folder_label, prune_empty_dirs, under_any_case, Entity, Store, Vault,
};
use crate::crypto::KeyStore;
use crate::model::*;
use crate::policy::{Level, Role};
use crate::vault::paths::{folder_settings_file, SECRETS_DIR};
use crate::{CoreError, Result};

/// What to copy: `hosts` and `folders` (moved too, in a move) and `also`, hosts copied with them
/// but never removed (a jump host the selection uses: "Also copy bastion-eu"). `held`: what uses
/// this vault's entities from outside it, so a move keeps them (see [`Held`]).
#[derive(Debug, Clone, Copy)]
pub struct Selection<'a> {
    pub hosts: &'a [EntityId],
    pub folders: &'a [FolderPath],
    pub also: &'a [EntityId],
    pub held: &'a [Held],
    /// Some: only these hosts' and folders' Run on connect pointers come along (approved on this
    /// device); any other is left out and noted. None: all of them (Task 20 review round 2).
    pub keep_run: Option<(&'a [EntityId], &'a [FolderPath])>,
}

/// A use of a vault's entity from outside the vault, which a move must not break: the identity
/// is copied and kept, never removed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Held {
    /// A device-local setting names this identity; `why` says which ("it signs in to ARIA's
    /// sync").
    Identity { id: EntityId, why: String },
    /// A session is running on this host: the identity it signs in with stays.
    Session { host: EntityId },
}

/// Something a cross-vault copy leaves out or changes, for the confirm and the outcome.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum NotCopied {
    /// A jump host outside the selection: the copies' reference to it is left out.
    JumpHost { id: EntityId, label: String },
    /// A known host left out: the target knows another key of that type for it
    /// (`different_key`), or the copy goes from a team vault into the personal one, whose host
    /// keys are trusted only from this device.
    KnownHost {
        host: String,
        port: u16,
        different_key: bool,
    },
    /// Settings the copies inherited from this folder, which is outside the selection.
    InheritedSettings { folder: FolderPath },
    /// A tunnel that started with its host: the copy does not (the original holds the port).
    AutoStart { tunnel: String },
    /// A Run on connect not approved on this device, left out of a copy into the personal vault
    /// (which never asks): `on` is the host or folder that set it.
    RunOnConnect { on: String },
}

impl NotCopied {
    /// One line for a person: "jump host bastion-eu".
    #[must_use]
    pub fn text(&self) -> String {
        match self {
            Self::JumpHost { label, .. } => format!("jump host {label}"),
            Self::KnownHost {
                host,
                port,
                different_key: true,
            } => format!("known host {host}:{port} (the target has a different key for it)"),
            Self::KnownHost { host, port, .. } => {
                format!("known host {host}:{port} (connect once to trust its key here)")
            }
            Self::InheritedSettings { folder } => format!(
                "settings inherited from folder {} (set them on the copy)",
                folder_label(folder)
            ),
            Self::AutoStart { tunnel } => {
                format!("tunnel {tunnel} won't start on its own (the original does)")
            }
            Self::RunOnConnect { on } => {
                format!("Run on connect on {on}: set by others is not copied")
            }
        }
    }
}

/// What a copy writes, for a confirm or an outcome: counts and labels, never a value.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct CopySummary {
    /// Hosts written (the selected ones, every one inside a selected folder, and `also`).
    pub hosts: usize,
    /// Identities copied anew.
    pub identities: usize,
    /// SSH keys copied anew.
    pub keys: usize,
    /// Saved secrets sealed anew for the target's readers.
    pub secrets: usize,
    /// What was left out or changed.
    pub not_copied: Vec<NotCopied>,
    /// What the target already had and the copies use instead: "identity ops-agent",
    /// "snippet deploy", "known host gpu-1.example.com:22". Never anything carrying a secret.
    pub reused: Vec<String>,
    /// For each folder written, the people who will be able to read what lands there.
    pub readers: Vec<(FolderPath, Vec<String>)>,
    /// Each host written, as (original id, its copy's id): a move removes an original only while
    /// its copy is still there.
    pub copies: Vec<(EntityId, EntityId)>,
}

/// The result of [`copy_between`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CopyOutcome {
    pub summary: CopySummary,
    /// A move: identities and keys copied but kept in the source because something there still
    /// uses them ("identity db-admin: copied, still used by 2 hosts here").
    pub still_used: Vec<String>,
    /// A move whose copy landed but whose originals could not be removed: why, in a sentence that
    /// says both. None for a copy, or a move that removed them.
    pub kept: Option<String>,
}

/// A copy worked out by [`Vault::plan_copy`] and written by [`Vault::write_copy`]. It holds the
/// decrypted secrets, so it has no `Debug`; drop it once written.
pub struct CopyPlan {
    to: EntityId,
    msg: String,
    recipients: Vec<age::x25519::Recipient>,
    hosts: Vec<(FolderPath, Host)>,
    settings: Vec<(FolderPath, FolderSettings)>,
    tunnels: Vec<Tunnel>,
    identities: Vec<Identity>,
    keys: Vec<SshKey>,
    snippets: Vec<Snippet>,
    known: Vec<KnownHostEntry>,
    /// Under their new ids.
    secrets: Vec<(EntityId, SecretString)>,
    /// Every file the copy writes (all new).
    paths: Vec<PathBuf>,
    summary: CopySummary,
}

impl CopyPlan {
    /// What this copy would write.
    #[must_use]
    pub fn summary(&self) -> &CopySummary {
        &self.summary
    }
}

/// Copies `sel` from `src` into folder `target` of `dst` (see [`Vault::plan_copy`]); with
/// `remove` it is a move: the selected hosts and folders, and the identities and keys nothing
/// else in `src` uses, are removed from `src` as one change, only after `dst`'s change is made.
/// Everything is judged before either vault is written: both write rules (M3-R7), both
/// re-seals, and a host left behind jumping through a moved one. If removing the originals still
/// fails after the copy landed, the outcome says so in `kept`, having checked what is on disk.
pub fn copy_between(
    src: &mut Vault,
    dst: &mut Vault,
    sel: &Selection<'_>,
    target: &FolderPath,
    ks: &KeyStore,
    remove: bool,
) -> Result<CopyOutcome> {
    if src.id() == dst.id() {
        return Err(CoreError::InvalidInput(
            "both are the same vault: copy or move inside it".into(),
        ));
    }
    let removal = if remove {
        Some(src.check_move_out(sel)?)
    } else {
        None
    };
    let plan = src.plan_copy(dst, sel, target, ks)?;
    let (_, summary) = dst.write_copy(plan)?;
    let Some(r) = removal else {
        return Ok(CopyOutcome {
            summary,
            still_used: vec![],
            kept: None,
        });
    };
    let still_used = r.still_used.clone();
    let n = sel.hosts.len() + sel.folders.len();
    let msg = format!(
        "move: {n} {} to {} → {}",
        if n == 1 { "item" } else { "items" },
        dst.name(),
        folder_label(target)
    );
    let kept = src.finish_move(r, msg, dst.name());
    Ok(CopyOutcome {
        summary,
        still_used,
        kept,
    })
}

/// What [`remove_moved`] did.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct Moved {
    /// Identities and keys copied but kept here, because something here still uses them.
    pub still_used: Vec<String>,
    /// The removal failed: why (the originals are still here, or the sentence says what is left).
    pub kept: Option<String>,
    /// What changed or was added in the moved items since the copy ("host gpu-3"): it was never
    /// copied, so it stays here.
    pub changed: Vec<String>,
}

/// Removes the originals of a move whose copy already landed in vault `to` (owner R3: into a team
/// vault only once that copy has gone out), as one change, judged now as [`copy_between`]'s move
/// judges it. A refusal judged before writing is an `Err`; nothing is removed.
///
/// `at` is this vault's head when the copy was made. Anything the move would remove that differs
/// from `at` (a host added to a moved folder, a changed address or sealed value, a replaced key)
/// was never copied: then nothing is removed and `changed` names it, unless `rest` (Finish), which
/// removes only the unchanged items and leaves the changed ones, with what they use. Hosts in
/// `keep` (their copy is no longer in `to`) count as changed: they stay.
pub fn remove_moved(
    src: &mut Vault,
    sel: &Selection<'_>,
    to: &str,
    at: Option<&crate::store::ChangeId>,
    rest: bool,
    keep: &[EntityId],
) -> Result<Moved> {
    let r = src.check_move_out(sel)?;
    let n = sel.hosts.len() + sel.folders.len();
    let msg = format!(
        "move: {n} {} to {to}",
        if n == 1 { "item" } else { "items" }
    );
    let mut changed: HashSet<PathBuf> = match at {
        Some(at) => r
            .files
            .iter()
            .filter(|p| src.differs_from(at, p))
            .cloned()
            .collect(),
        None => HashSet::new(),
    };
    changed.extend(keep.iter().filter_map(|h| src.hosts.path_of(*h)));
    if changed.is_empty() {
        let still_used = r.still_used.clone();
        let kept = src.finish_move(r, msg, to);
        return Ok(Moved {
            still_used,
            kept,
            changed: vec![],
        });
    }
    let mut names: Vec<String> = r
        .files
        .iter()
        .filter(|p| changed.contains(*p))
        .filter_map(|p| r.names.get(&rel_text(p)).cloned())
        .collect();
    names.dedup();
    if !rest {
        return Ok(Moved {
            changed: names,
            ..Moved::default()
        });
    }
    // Finish: the unchanged rest, whole folders where nothing under them changed.
    let dirty = |ps: &[PathBuf]| ps.iter().any(|p| changed.contains(p));
    let secret = |id: &EntityId| PathBuf::from(SECRETS_DIR).join(format!("{id}.age"));
    let host_dirty = |h: &Host| {
        let mut ps: Vec<PathBuf> = src.hosts.path_of(h.id).into_iter().collect();
        ps.extend(h.secret_ids().iter().map(secret));
        ps.extend(
            src.tunnels()
                .filter(|t| t.host == Some(h.id))
                .filter_map(|t| src.tunnels.path_of(t.id)),
        );
        dirty(&ps)
    };
    let under = |g: &FolderPath, f: &FolderPath| g.segments().starts_with(f.segments());
    let folder_dirty = |f: &FolderPath| {
        src.hosts()
            .any(|(g, h)| under(g, f) && r.hosts.contains(&h.id) && host_dirty(h))
            || src.folders.iter().any(|(g, st)| {
                under(g, f) && {
                    let mut ps = vec![folder_settings_file(g)];
                    ps.extend(st.secret_ids().iter().map(secret));
                    dirty(&ps)
                }
            })
            || src
                .tunnels()
                .filter(|t| t.folder.as_ref().is_some_and(|g| under(g, f)))
                .any(|t| dirty(&src.tunnels.path_of(t.id).into_iter().collect::<Vec<_>>()))
    };
    let folders: Vec<FolderPath> = sel
        .folders
        .iter()
        .filter(|f| !folder_dirty(f))
        .cloned()
        .collect();
    let hosts: Vec<EntityId> = src
        .hosts()
        .filter(|(g, h)| {
            r.hosts.contains(&h.id) && !host_dirty(h) && !folders.iter().any(|f| under(g, f))
        })
        .map(|(_, h)| h.id)
        .collect();
    // An identity that changed, or whose key did, stays here (kept, like one still in use).
    let mut held: Vec<Held> = sel.held.to_vec();
    for i in r.identities.iter().filter_map(|id| src.identity(*id)) {
        let mut ps: Vec<PathBuf> = src.identities.path_of(i.id).into_iter().collect();
        match &i.auth {
            AuthMethod::Password { secret: s } => ps.push(secret(s)),
            AuthMethod::Key { key } => {
                ps.extend(src.keys.path_of(*key));
                if let Some(k) = src.key(*key) {
                    ps.push(secret(&k.secret));
                    ps.extend(k.passphrase.iter().map(secret));
                }
            }
            _ => {}
        }
        ps.extend(i.totp.as_ref().map(|t| secret(&t.secret)));
        if dirty(&ps) {
            held.push(Held::Identity {
                id: i.id,
                why: format!("it changed in {} since the move", src.name()),
            });
        }
    }
    if hosts.is_empty() && folders.is_empty() {
        return Ok(Moved {
            changed: names,
            ..Moved::default()
        });
    }
    let less = Selection {
        keep_run: None,
        hosts: &hosts,
        folders: &folders,
        also: &[],
        held: &held,
    };
    let r2 = src.check_move_out(&less)?;
    // Checked against the snapshot itself, not only against what the first pass saw (review R2-3).
    let at = at.ok_or_else(|| CoreError::Conflict("no snapshot of the move".into()))?;
    // Also re-checks what the first pass held back (an original whose copy is gone; review R3-2).
    if let Some(p) = r2
        .files
        .iter()
        .find(|p| src.differs_from(at, p) || changed.contains(*p))
    {
        let what = r2.names.get(&rel_text(p)).map_or("an item", String::as_str);
        return Err(CoreError::Conflict(format!(
            "{what} changed since the move and would be removed: keep both instead"
        )));
    }
    let still_used = r2.still_used.clone();
    let kept = src.finish_move(r2, msg, to);
    Ok(Moved {
        still_used,
        kept,
        changed: names,
    })
}

/// The same public key: key type and base64 equal, the comment aside.
fn same_public(a: &str, b: &str) -> bool {
    let x: Vec<&str> = a.split_whitespace().take(2).collect();
    x.len() == 2 && b.split_whitespace().take(2).eq(x.iter().copied())
}

/// `label`, else "label (copy)", "label (copy 2)"… whichever `taken` doesn't hold.
fn free_label(label: &str, taken: impl Fn(&str) -> bool) -> String {
    let mut l = label.to_owned();
    for n in 2.. {
        if !taken(&l) {
            break;
        }
        l = match n {
            2 => format!("{label} (copy)"),
            _ => format!("{label} (copy {})", n - 1),
        };
    }
    l
}

fn plural(n: usize, one: &str) -> String {
    format!("{n} {one}{}", if n == 1 { "" } else { "s" })
}

fn rel_text(p: &std::path::Path) -> String {
    p.to_string_lossy().replace('\\', "/")
}

/// What a cross-vault copy brings along: every reference resolved to an entity of the target.
/// Anything carrying a secret is copied with a new id; a key-less identity with the same
/// fields, or a snippet with the same label and body, is reused.
struct Deps<'a> {
    src: &'a Vault,
    dst: &'a Vault,
    /// Copied hosts, old id → new.
    ids: &'a HashMap<EntityId, EntityId>,
    identities: HashMap<EntityId, EntityId>,
    keys: HashMap<EntityId, EntityId>,
    snippets: HashMap<EntityId, EntityId>,
    new_identities: Vec<Identity>,
    new_keys: Vec<SshKey>,
    new_snippets: Vec<Snippet>,
    not_copied: Vec<NotCopied>,
    reused: Vec<String>,
}

impl Deps<'_> {
    fn note(&mut self, n: NotCopied) {
        if !self.not_copied.contains(&n) {
            self.not_copied.push(n);
        }
    }

    fn reuse(&mut self, s: String) {
        if !self.reused.contains(&s) {
            self.reused.push(s);
        }
    }

    /// Jumps through a copied host follow the copy; any other is left out and noted.
    fn jumps(&mut self, jump: &mut Option<Vec<EntityId>>) {
        let Some(list) = jump.take() else { return };
        let mut kept = vec![];
        for id in list {
            match self.ids.get(&id) {
                Some(n) => kept.push(*n),
                None => {
                    let label = self
                        .src
                        .host(id)
                        .map_or_else(|| id.to_string(), |h| h.label.clone());
                    self.note(NotCopied::JumpHost { id, label });
                }
            }
        }
        *jump = (!kept.is_empty()).then_some(kept);
    }

    fn key(&mut self, id: EntityId) -> Result<EntityId> {
        if let Some(k) = self.keys.get(&id) {
            return Ok(*k);
        }
        let k = self
            .src
            .key(id)
            .ok_or_else(|| CoreError::NotFound(format!("key {id}")))?;
        let label = free_label(&k.label, |l| {
            self.dst.keys().any(|d| d.label == l) || self.new_keys.iter().any(|d| d.label == l)
        });
        let n = SshKey {
            id: EntityId::new(),
            slug: String::new(),
            label,
            ..k.clone()
        };
        let out = n.id;
        self.new_keys.push(n);
        self.keys.insert(id, out);
        Ok(out)
    }

    /// A key-less identity (agent, keyboard-interactive, none) with the same label and
    /// username and no one-time codes is reused; any other is copied.
    fn identity(&mut self, id: EntityId) -> Result<EntityId> {
        if let Some(n) = self.identities.get(&id) {
            return Ok(*n);
        }
        let i = self
            .src
            .identity(id)
            .ok_or_else(|| CoreError::NotFound(format!("identity {id}")))?
            .clone();
        let keyless = matches!(
            i.auth,
            AuthMethod::Agent | AuthMethod::KeyboardInteractive | AuthMethod::None
        ) && i.totp.is_none();
        let same = keyless
            .then(|| {
                self.dst.identities().find(|d| {
                    d.totp.is_none()
                        && d.label == i.label
                        && d.username == i.username
                        && d.auth == i.auth
                })
            })
            .flatten()
            .map(|d| d.id);
        let n = match same {
            Some(d) => {
                self.reuse(format!("identity {}", i.label));
                d
            }
            None => {
                let auth = match i.auth {
                    AuthMethod::Key { key } => AuthMethod::Key {
                        key: self.key(key)?,
                    },
                    ref a => a.clone(),
                };
                let label = free_label(&i.label, |l| {
                    self.dst.identities().any(|d| d.label == l)
                        || self.new_identities.iter().any(|d| d.label == l)
                });
                let c = Identity {
                    id: EntityId::new(),
                    slug: String::new(),
                    label,
                    auth,
                    ..i
                };
                let n = c.id;
                self.new_identities.push(c);
                n
            }
        };
        self.identities.insert(id, n);
        Ok(n)
    }

    /// A snippet with the same label and body is reused.
    fn snippet(&mut self, id: EntityId) -> Result<EntityId> {
        if let Some(n) = self.snippets.get(&id) {
            return Ok(*n);
        }
        let s = self
            .src
            .snippet(id)
            .ok_or_else(|| CoreError::NotFound(format!("snippet {id}")))?
            .clone();
        let n = match self
            .dst
            .snippets()
            .find(|d| d.label == s.label && d.body == s.body)
        {
            Some(d) => {
                let d = d.id;
                self.reuse(format!("snippet {}", s.label));
                d
            }
            None => {
                let label = free_label(&s.label, |l| {
                    self.dst.snippets().any(|d| d.label == l)
                        || self.new_snippets.iter().any(|d| d.label == l)
                });
                let c = Snippet {
                    id: EntityId::new(),
                    slug: String::new(),
                    label,
                    ..s
                };
                let n = c.id;
                self.new_snippets.push(c);
                n
            }
        };
        self.snippets.insert(id, n);
        Ok(n)
    }

    fn refs(
        &mut self,
        identity: &mut Option<EntityId>,
        jump: &mut Option<Vec<EntityId>>,
        snippet: &mut Option<EntityId>,
    ) -> Result<()> {
        if let Some(i) = *identity {
            *identity = Some(self.identity(i)?);
        }
        self.jumps(jump);
        if let Some(s) = *snippet {
            *snippet = Some(self.snippet(s)?);
        }
        Ok(())
    }
}

/// Every file of a planned change with its bytes (a new secret: a placeholder, only its path
/// matters to the write rule), and what each is called for a person.
#[derive(Default)]
struct Planned {
    files: BTreeMap<String, Option<Vec<u8>>>,
    names: BTreeMap<String, String>,
    paths: Vec<PathBuf>,
    taken: HashSet<PathBuf>,
}

impl Planned {
    fn add(&mut self, rel: PathBuf, bytes: Option<Vec<u8>>, name: String) {
        let k = rel_text(&rel);
        self.files.insert(k.clone(), bytes);
        self.names.insert(k, name);
        self.paths.push(rel);
    }

    /// Picks `e`'s slug in `store` at `folder`, as `put` would, and adds its file.
    fn entity<T: Entity + Serialize>(
        &mut self,
        dst: &Vault,
        store: &Store<T>,
        folder: &FolderPath,
        e: &mut T,
        name: String,
    ) -> Result<()> {
        let slug = store.plan_slug(&dst.guard, folder, e.label(), &mut self.taken)?;
        e.set_slug(slug);
        let body = toml::to_string(e).map_err(|x| CoreError::Parse(x.to_string()))?;
        self.add(store.rel(folder, e.slug()), Some(body.into_bytes()), name);
        Ok(())
    }
}

/// What a move removes from its source, worked out before anything is written.
struct Removal {
    hosts: Vec<EntityId>,
    settings: Vec<FolderPath>,
    identities: Vec<EntityId>,
    keys: Vec<EntityId>,
    secrets: Vec<EntityId>,
    tunnels: Vec<EntityId>,
    /// Folder directories to prune once empty.
    dirs: Vec<PathBuf>,
    files: Vec<PathBuf>,
    names: BTreeMap<String, String>,
    still_used: Vec<String>,
}

impl Vault {
    /// Works out copying `sel` (hosts, folders with their nested folders, folder settings and
    /// folder tunnels, each host's own tunnels, and the `also` hosts) from this vault into
    /// `target` of `dst`, which may be this vault, without writing anything. Copies get new ids;
    /// every secret they name is decrypted here, so a missing or unreadable one fails now, and
    /// [`Vault::write_copy`] seals them anew. A folder, host, identity, key or snippet whose name
    /// is taken becomes "name (copy)", then "name (copy 2)". Copied tunnels do not auto-start.
    ///
    /// Inside one vault, jump hosts, identities and snippets stay shared references. Into another
    /// vault nothing can stay shared:
    /// - keys, and identities carrying a secret (a password, a key, one-time codes), are always
    ///   copied: reusing one would widen who reads a value already there;
    /// - a key-less identity with the same fields, a snippet with the same label and body, and a
    ///   known host with the same key are reused (`summary.reused`);
    /// - a known host for which `dst` has another key of that type is left out, and so is every
    ///   known host going from a team vault into the personal one;
    /// - a jump host outside the selection is left out, and so are settings inherited from
    ///   folders outside it (`summary.not_copied`).
    ///
    /// Into another vault the whole change is then judged as `dst`'s peers will judge it: may
    /// this device add hosts at `target` ([`Vault::may_write_into`]), may it write every file
    /// (M3-R7), are the new folder names allowed, and would the re-seal go through. Forbidden,
    /// InvalidInput or Conflict otherwise, naming the item.
    ///
    /// Conflict if `target` is a copied folder or inside one (same vault); not found if a host or
    /// folder is missing; read-only if `dst` is.
    pub fn plan_copy(
        &self,
        dst: &Vault,
        sel: &Selection<'_>,
        target: &FolderPath,
        ks: &KeyStore,
    ) -> Result<CopyPlan> {
        dst.guard.writable()?;
        let Selection {
            hosts,
            folders,
            also,
            ..
        } = *sel;
        check_copy_items(hosts, folders)?;
        let cross = self.id() != dst.id();
        if cross {
            dst.may_write_into(target)?;
        } else {
            for f in folders {
                self.check_team_subtree(f, false)?;
            }
        }
        let under = |f: &FolderPath, base: &FolderPath| f.segments().starts_with(base.segments());
        if let Some((f, h)) = self.hosts().find(|(f, h)| {
            (hosts.contains(&h.id) || also.contains(&h.id)) && folders.iter().any(|g| under(f, g))
        }) {
            return Err(CoreError::InvalidInput(format!(
                "{} is inside {}, which is also listed",
                h.label,
                folder_label(f)
            )));
        }
        let mut seen = HashSet::new();
        if let Some(id) = hosts.iter().chain(also).find(|id| !seen.insert(**id)) {
            return Err(CoreError::InvalidInput(format!("{id} is listed twice")));
        }
        let exists = |f: &FolderPath| {
            self.hosts().any(|(g, _)| under(g, f)) || self.folders.keys().any(|g| under(g, f))
        };
        let taken_folder = |f: &FolderPath| {
            dst.hosts().any(|(g, _)| under_any_case(g, f))
                || dst.folders.keys().any(|g| under_any_case(g, f))
        };
        let mut new_hosts: Vec<(FolderPath, Host)> = vec![];
        let mut new_settings: Vec<(FolderPath, FolderSettings)> = vec![];
        let mut run_dropped: Vec<String> = vec![];
        let mut new_tunnels: Vec<Tunnel> = vec![];
        let mut used: Vec<FolderPath> = vec![];
        for from in folders {
            let name = from
                .segments()
                .last()
                .ok_or_else(|| CoreError::Conflict("the top level cannot be copied".into()))?;
            if !cross && under(target, from) {
                return Err(CoreError::Conflict(format!(
                    "{} is inside {}",
                    folder_label(target),
                    folder_label(from)
                )));
            }
            if !exists(from) {
                return Err(CoreError::NotFound(folder_label(from)));
            }
            let mut to = FolderPath::root();
            for n in 1.. {
                let seg = match n {
                    1 => name.clone(),
                    2 => format!("{name} (copy)"),
                    _ => format!("{name} (copy {})", n - 1),
                };
                to = FolderPath::new([target.segments(), &[seg]].concat())?;
                if !taken_folder(&to) && !used.iter().any(|u| under_any_case(u, &to)) {
                    break;
                }
            }
            used.push(to.clone());
            let rebase = |f: &FolderPath| {
                FolderPath::new([to.segments(), &f.segments()[from.segments().len()..]].concat())
            };
            for (f, h) in self.hosts().filter(|(f, _)| under(f, from)) {
                new_hosts.push((rebase(f)?, h.clone()));
            }
            for (f, s) in self.folders.iter().filter(|(f, _)| under(f, from)) {
                let mut s = s.clone();
                if s.startup_snippet.is_some()
                    && sel.keep_run.is_some_and(|(_, keep)| !keep.contains(f))
                {
                    s.startup_snippet = None;
                    run_dropped.push(folder_label(f));
                }
                new_settings.push((rebase(f)?, s));
            }
            for t in self
                .tunnels()
                .filter(|t| t.folder.as_ref().is_some_and(|f| under(f, from)))
            {
                let mut n = t.clone();
                n.folder = n.folder.as_ref().map(&rebase).transpose()?;
                new_tunnels.push(n);
            }
        }
        let mut labels: Vec<String> = vec![];
        for &id in hosts.iter().chain(also) {
            let h = self
                .host(id)
                .cloned()
                .ok_or_else(|| CoreError::NotFound(format!("{id:?}")))?;
            let label = free_label(&h.label, |l| {
                labels.iter().any(|x| x.eq_ignore_ascii_case(l))
                    || dst
                        .hosts()
                        .any(|(f, o)| f == target && o.label.eq_ignore_ascii_case(l))
            });
            labels.push(label.clone());
            new_hosts.push((target.clone(), Host { label, ..h }));
        }
        if let Some((keep, _)) = sel.keep_run {
            for (_, h) in &mut new_hosts {
                if h.startup_snippet.is_some() && !keep.contains(&h.id) {
                    h.startup_snippet = None;
                    run_dropped.push(h.label.clone());
                }
            }
        }
        // Each copied host takes its own tunnels along.
        for (_, h) in &new_hosts {
            new_tunnels.extend(self.tunnels().filter(|t| t.host == Some(h.id)).cloned());
        }
        let ids: HashMap<EntityId, EntityId> = new_hosts
            .iter()
            .map(|(_, h)| (h.id, EntityId::new()))
            .collect();
        let mut deps = Deps {
            src: self,
            dst,
            ids: &ids,
            identities: HashMap::new(),
            keys: HashMap::new(),
            snippets: HashMap::new(),
            new_identities: vec![],
            new_keys: vec![],
            new_snippets: vec![],
            not_copied: run_dropped
                .into_iter()
                .map(|on| NotCopied::RunOnConnect { on })
                .collect(),
            reused: vec![],
        };
        if cross {
            // Settings the copies inherited from folders outside the selection don't come along.
            let chains = folders
                .iter()
                .map(|f| &f.segments()[..f.segments().len().saturating_sub(1)])
                .chain(
                    hosts
                        .iter()
                        .chain(also)
                        .filter_map(|id| self.hosts().find(|(_, h)| h.id == *id))
                        .map(|(f, _)| f.segments()),
                );
            for segs in chains {
                for n in 0..=segs.len() {
                    let f = FolderPath::new(segs[..n].to_vec())?;
                    if self
                        .folders
                        .get(&f)
                        .is_some_and(|s| *s != FolderSettings::default())
                    {
                        deps.note(NotCopied::InheritedSettings { folder: f });
                    }
                }
            }
        }
        let mut known: Vec<KnownHostEntry> = vec![];
        for (_, h) in &mut new_hosts {
            if cross {
                deps.refs(&mut h.identity, &mut h.jump, &mut h.startup_snippet)?;
                let port = h.port.unwrap_or(22);
                let at = |k: &&KnownHostEntry| {
                    k.host.eq_ignore_ascii_case(&h.hostname) && k.port == port
                };
                for k in self.known_hosts().filter(at) {
                    // Host keys are trusted only from the personal vault: a team's never become
                    // this device's pins by a copy out of it (M3).
                    if self.team && !dst.team {
                        deps.note(NotCopied::KnownHost {
                            host: k.host.clone(),
                            port: k.port,
                            different_key: false,
                        });
                        continue;
                    }
                    let there: Vec<&KnownHostEntry> = dst.known_hosts().filter(at).collect();
                    if there
                        .iter()
                        .any(|d| same_public(&d.public_key, &k.public_key))
                    {
                        deps.reuse(format!("known host {}:{}", k.host, k.port));
                        continue;
                    }
                    if known
                        .iter()
                        .filter(at)
                        .any(|d| same_public(&d.public_key, &k.public_key))
                    {
                        continue;
                    }
                    if there.iter().any(|d| d.key_type == k.key_type) {
                        deps.note(NotCopied::KnownHost {
                            host: k.host.clone(),
                            port: k.port,
                            different_key: true,
                        });
                        continue;
                    }
                    known.push(KnownHostEntry {
                        id: EntityId::new(),
                        slug: String::new(),
                        ..k.clone()
                    });
                }
            }
            h.id = ids.get(&h.id).copied().unwrap_or_else(EntityId::new);
            h.slug = String::new();
        }
        if cross {
            for (_, s) in &mut new_settings {
                deps.refs(&mut s.identity, &mut s.jump, &mut s.startup_snippet)?;
            }
        }
        for t in &mut new_tunnels {
            if t.auto_start {
                deps.note(NotCopied::AutoStart {
                    tunnel: t.label.clone(),
                });
            }
            t.id = EntityId::new();
            t.slug = String::new();
            t.auto_start = false;
            t.host = t.host.and_then(|h| ids.get(&h).copied());
        }
        let Deps {
            new_identities: mut identities,
            new_keys: mut keys,
            new_snippets: mut snippets,
            not_copied,
            reused,
            ..
        } = deps;
        // Decrypt every secret first, each under its new id: a missing or unreadable one fails
        // before anything is written.
        let mut want: Vec<EntityId> = vec![];
        want.extend(new_hosts.iter().flat_map(|(_, h)| h.secret_ids()));
        want.extend(new_settings.iter().flat_map(|(_, s)| s.secret_ids()));
        for i in &identities {
            if let AuthMethod::Password { secret } = i.auth {
                want.push(secret);
            }
            want.extend(i.totp.as_ref().map(|t| t.secret));
        }
        for k in &keys {
            want.push(k.secret);
            want.extend(k.passphrase);
        }
        let mut renamed: HashMap<EntityId, EntityId> = HashMap::new();
        let mut secrets: Vec<(EntityId, SecretString)> = vec![];
        for id in want {
            if let std::collections::hash_map::Entry::Vacant(e) = renamed.entry(id) {
                let n = EntityId::new();
                e.insert(n);
                secrets.push((n, self.get_secret(id, ks)?));
            }
        }
        let remap = |id: &mut EntityId| {
            if let Some(n) = renamed.get(id) {
                *id = *n;
            }
        };
        for (_, h) in &mut new_hosts {
            h.remap_secrets(remap);
        }
        for (_, s) in &mut new_settings {
            s.remap_secrets(remap);
        }
        for i in &mut identities {
            if let AuthMethod::Password { secret } = &mut i.auth {
                remap(secret);
            }
            i.totp.iter_mut().for_each(|t| remap(&mut t.secret));
        }
        for k in &mut keys {
            remap(&mut k.secret);
            k.passphrase.iter_mut().for_each(remap);
        }
        // Every path, as `put` will choose it, and every file's bytes.
        let root = FolderPath::root();
        let mut p = Planned::default();
        for (id, _) in &secrets {
            p.add(
                PathBuf::from(SECRETS_DIR).join(format!("{id}.age")),
                Some(b"sealed".to_vec()),
                "a saved secret".into(),
            );
        }
        for k in &mut keys {
            let name = format!("key {}", k.label);
            p.entity(dst, &dst.keys, &root, k, name)?;
        }
        for i in &mut identities {
            let name = format!("identity {}", i.label);
            p.entity(dst, &dst.identities, &root, i, name)?;
        }
        for s in &mut snippets {
            let name = format!("snippet {}", s.label);
            p.entity(dst, &dst.snippets, &root, s, name)?;
        }
        for k in &mut known {
            let name = format!("known host {}", k.host);
            p.entity(dst, &dst.known_hosts, &root, k, name)?;
        }
        for (f, h) in &mut new_hosts {
            let name = format!("host {}", h.label);
            p.entity(dst, &dst.hosts, f, h, name)?;
        }
        for (f, s) in &new_settings {
            let body = toml::to_string(s).map_err(|e| CoreError::Parse(e.to_string()))?;
            p.add(
                folder_settings_file(f),
                Some(body.into_bytes()),
                format!("the settings of folder {}", folder_label(f)),
            );
        }
        for t in &mut new_tunnels {
            let name = format!("tunnel {}", t.label);
            p.entity(dst, &dst.tunnels, &root, t, name)?;
        }
        let mut written: Vec<FolderPath> = new_hosts
            .iter()
            .map(|(f, _)| f.clone())
            .chain(new_settings.iter().map(|(f, _)| f.clone()))
            .collect();
        written.sort();
        written.dedup();
        if cross {
            for f in &written {
                dst.check_new_folder(f)?;
            }
            // The admin-only rule (owner R2), in its own words, before the per-file write check.
            if !secrets.is_empty() {
                dst.may_change_secrets()?;
            }
            dst.check_incoming(&p.files, &p.names)?;
        }
        let n = folders.len() + hosts.len();
        let items = if n == 1 { "item" } else { "items" };
        let msg = if cross {
            format!(
                "copy: {n} {items} from {} → {}",
                self.name(),
                folder_label(target)
            )
        } else {
            format!("copy: {n} {items} → {}", folder_label(target))
        };
        let summary = CopySummary {
            hosts: new_hosts.len(),
            identities: identities.len(),
            keys: keys.len(),
            secrets: secrets.len(),
            not_copied,
            reused,
            readers: written
                .iter()
                .map(|f| (f.clone(), dst.folder_readers(f)))
                .collect(),
            copies: {
                let mut c: Vec<(EntityId, EntityId)> = ids.iter().map(|(a, b)| (*a, *b)).collect();
                c.sort();
                c
            },
        };
        Ok(CopyPlan {
            to: dst.id(),
            msg,
            recipients: vec![ks.device_recipient(), ks.recovery_recipient()],
            hosts: new_hosts,
            settings: new_settings,
            tunnels: new_tunnels,
            identities,
            keys,
            snippets,
            known,
            secrets,
            paths: p.paths,
            summary,
        })
    }

    /// Writes a [`Vault::plan_copy`] made for this vault as one change, every secret sealed anew
    /// (and re-sealed for its readers here when the change is made, §6.4). If anything fails,
    /// recording the change included, every file it wrote is removed: no change is made and
    /// nothing is left for a later change to pick up. Returns the paths written and the summary.
    pub fn write_copy(&mut self, plan: CopyPlan) -> Result<(Vec<PathBuf>, CopySummary)> {
        if plan.to != self.id() {
            return Err(CoreError::InvalidInput(
                "that copy was worked out for another vault".into(),
            ));
        }
        let CopyPlan {
            msg,
            recipients,
            hosts,
            settings,
            tunnels,
            identities,
            keys,
            snippets,
            known,
            secrets,
            paths,
            summary,
            ..
        } = plan;
        let res = self.batch(
            |_| msg,
            |v| {
                let start = v.batch.as_ref().map_or(0, Vec::len);
                for (id, value) in secrets {
                    v.put_secret_as(id, value, &recipients)?;
                }
                for k in keys {
                    v.put_key(k)?;
                }
                for i in identities {
                    v.put_identity(i)?;
                }
                for s in snippets {
                    v.put_snippet(s)?;
                }
                for k in known {
                    v.put_known_host(k)?;
                }
                for (f, h) in hosts {
                    v.put_host(&f, h)?;
                }
                for (f, s) in settings {
                    v.put_folder_settings(&f, s)?;
                }
                for t in tunnels {
                    v.put_tunnel(t)?;
                }
                Ok(v.batch
                    .as_ref()
                    .map(|b| b[start..].to_vec())
                    .unwrap_or_default())
            },
        );
        match res {
            Ok(written) => Ok((written, summary)),
            Err(e) => {
                // Every planned path is new: back to HEAD removes them (the count below looks).
                let _ = self.undo(&paths);
                let stuck = paths.iter().filter(|p| self.guard.occupied(p)).count();
                if stuck == 0 {
                    return Err(e);
                }
                Err(CoreError::Conflict(format!(
                    "The copy failed ({e}) and {} could not be removed. Close and reopen the vault.",
                    plural(stuck, "of its files")
                )))
            }
        }
    }

    /// Whether this device may add hosts at `target`, as this vault's peers will judge it
    /// (M3-R7), without writing anything: read-only, a refused new folder name, or Forbidden with
    /// the reason. The folder picker greys out a folder this refuses.
    /// Whether file `p` differs from its version at change `at` (or exists in only one of them).
    /// A read that fails on either side counts as differing (never "both unreadable, so equal").
    fn differs_from(&self, at: &crate::store::ChangeId, p: &std::path::Path) -> bool {
        let now = match self.guard.read(p) {
            Ok(b) => Some(b),
            Err(CoreError::NotFound(_)) => None,
            Err(_) => return true,
        };
        let Some(st) = self.store() else {
            return true;
        };
        match st.read_at(at, &rel_text(p)) {
            Ok(then) => now != then,
            Err(_) => true,
        }
    }

    /// Every folder this vault holds: those with hosts (and every folder above them) and those
    /// with folder settings, sorted; the top level not included.
    /// Where host `id`'s file is in this vault, relative to its root (None: no such host).
    #[must_use]
    pub fn host_path(&self, id: EntityId) -> Option<PathBuf> {
        self.hosts.path_of(id)
    }

    #[must_use]
    pub fn folder_paths(&self) -> Vec<FolderPath> {
        let mut out: std::collections::BTreeSet<FolderPath> =
            self.folders.keys().cloned().collect();
        for (f, _) in self.hosts() {
            let segs = f.segments();
            for n in 1..=segs.len() {
                if let Ok(p) = FolderPath::new(segs[..n].to_vec()) {
                    out.insert(p);
                }
            }
        }
        out.into_iter()
            .filter(|p| !p.segments().is_empty())
            .collect()
    }

    pub fn may_write_into(&self, target: &FolderPath) -> Result<()> {
        self.guard.writable()?;
        self.check_new_folder(target)?;
        if !self.team {
            return Ok(());
        }
        let probe = Host {
            id: EntityId::new(),
            slug: "new-host".into(),
            label: "new host".into(),
            hostname: "new-host".into(),
            port: None,
            username: None,
            identity: None,
            no_identity: false,
            jump: None,
            env: BTreeMap::new(),
            startup_snippet: None,
            tags: vec![],
            terminal: None,
            totp: None,
            detect_os: None,
            agent_forward: None,
            proxy: None,
            no_proxy: false,
            no_startup_snippet: false,
        };
        let body = toml::to_string(&probe).map_err(|e| CoreError::Parse(e.to_string()))?;
        let rel = self.hosts.rel(target, &format!("new-host-{}", probe.id));
        let files = BTreeMap::from([(rel_text(&rel), Some(body.into_bytes()))]);
        if self.refused_write(&files)?.is_some() {
            let place = if target.segments().is_empty() {
                "the top level".to_owned()
            } else {
                folder_label(target)
            };
            return Err(CoreError::Forbidden(format!(
                "You can't add hosts to {place} in {}",
                self.name()
            )));
        }
        Ok(())
    }

    /// The people who can read what is stored in folder `f` (admins, and members with a grant
    /// there), by name. In a team vault only under the trusted policy (what the team verifier
    /// accepted); with no trusted head yet, none: not known until this vault syncs.
    fn folder_readers(&self, f: &FolderPath) -> Vec<String> {
        let p = match (&self.trusted, self.team) {
            (Some(t), _) => t,
            (None, false) => &self.policy,
            (None, true) => return vec![],
        };
        let area = f.segments().join("/");
        p.members
            .iter()
            .filter(|m| m.role == Role::Admin || p.level(m.id, &area) != Level::None)
            .map(|m| m.name.clone())
            .collect()
    }

    /// A change writing `files` (None: removed) that this team's peers would refuse from this
    /// device (Forbidden, naming the item from `names`), or whose re-seal would be refused.
    /// Personal vaults: re-seal only.
    fn check_incoming(
        &self,
        files: &BTreeMap<String, Option<Vec<u8>>>,
        names: &BTreeMap<String, String>,
    ) -> Result<()> {
        if self.team {
            if let Some(p) = self.refused_write(files)? {
                let what = names.get(&p).map_or("this change", String::as_str);
                return Err(CoreError::Forbidden(format!(
                    "{} wouldn't accept {what} from you",
                    self.name()
                )));
            }
        }
        self.reseal_dry_run(files)
    }

    /// What moving `hosts` and `folders` out removes: their hosts, folder settings, tunnels, the
    /// identities and keys nothing else here uses, and the secrets of all those. Conflict when a
    /// folder holds a file that did not load, or a host or folder that stays jumps through a host
    /// that would go.
    fn removal(&self, sel: &Selection<'_>) -> Result<Removal> {
        let (hosts, folders) = (sel.hosts, sel.folders);
        let under = |g: &FolderPath| {
            folders
                .iter()
                .any(|f| g.segments().starts_with(f.segments()))
        };
        let mut dirs = vec![];
        for f in folders {
            dirs.push(self.refuse_unloaded(f, "move")?);
        }
        let mut ids: Vec<EntityId> = hosts.to_vec();
        for &id in hosts {
            self.host(id)
                .ok_or_else(|| CoreError::NotFound(format!("{id:?}")))?;
        }
        ids.extend(self.hosts().filter(|(g, _)| under(g)).map(|(_, h)| h.id));
        ids.sort();
        ids.dedup();
        let settings: Vec<FolderPath> = self.folders.keys().filter(|g| under(g)).cloned().collect();
        let gone = |id: &EntityId| ids.contains(id);
        let staying_hosts: Vec<&Host> = self
            .hosts()
            .filter(|(_, h)| !gone(&h.id))
            .map(|(_, h)| h)
            .collect();
        let staying_settings: Vec<(&FolderPath, &FolderSettings)> =
            self.folders.iter().filter(|(g, _)| !under(g)).collect();
        let stays = staying_hosts
            .iter()
            .map(|h| (h.label.clone(), &h.jump))
            .chain(
                staying_settings
                    .iter()
                    .map(|(g, s)| (format!("folder {}", folder_label(g)), &s.jump)),
            );
        for (label, jump) in stays {
            if let Some(j) = jump.iter().flatten().find(|j| gone(j)) {
                let through = self.host(*j).map_or_else(String::new, |h| h.label.clone());
                return Err(CoreError::Conflict(format!(
                    "{label} jumps through {through}, which would no longer be here: move it too, or copy instead"
                )));
            }
        }
        // Identities and keys go too when nothing that stays uses them; else they stay, and say so.
        let mut still_used = vec![];
        let mut used: Vec<EntityId> = ids
            .iter()
            .filter_map(|id| self.host(*id).and_then(|h| h.identity))
            .chain(
                settings
                    .iter()
                    .filter_map(|g| self.folders.get(g).and_then(|s| s.identity)),
            )
            .collect();
        used.sort();
        used.dedup();
        let mut identities = vec![];
        for id in used {
            let nh = staying_hosts
                .iter()
                .filter(|h| h.identity == Some(id))
                .count();
            let nf = staying_settings
                .iter()
                .filter(|(_, s)| s.identity == Some(id))
                .count();
            let Some(i) = self.identity(id) else { continue };
            // Used from outside the vault: a device-local setting, or a running session.
            let outside = sel.held.iter().find_map(|h| match h {
                Held::Identity { id: x, why } if *x == id => Some(why.clone()),
                Held::Session { host } if ids.contains(host) => self
                    .host(*host)
                    .filter(|h| self.effective_identity(h) == Some(id))
                    .map(|h| format!("a running session on {} uses it", h.label)),
                _ => None,
            });
            if let Some(why) = outside {
                still_used.push(format!("identity {}: copied, kept here ({why})", i.label));
                continue;
            }
            if nh + nf == 0 {
                identities.push(id);
                continue;
            }
            let by = match (nh, nf) {
                (n, 0) => plural(n, "host"),
                (0, n) => plural(n, "folder"),
                (h, f) => format!("{} and {}", plural(h, "host"), plural(f, "folder")),
            };
            still_used.push(format!(
                "identity {}: copied, still used by {by} here",
                i.label
            ));
        }
        let mut wanted_keys: Vec<EntityId> = identities
            .iter()
            .filter_map(|id| match self.identity(*id).map(|i| &i.auth) {
                Some(AuthMethod::Key { key }) => Some(*key),
                _ => None,
            })
            .collect();
        wanted_keys.sort();
        wanted_keys.dedup();
        let mut keys = vec![];
        for k in wanted_keys {
            let users = self
                .identities()
                .filter(|i| !identities.contains(&i.id))
                .filter(|i| matches!(i.auth, AuthMethod::Key { key } if key == k))
                .count();
            let Some(key) = self.key(k) else { continue };
            if users == 0 {
                keys.push(k);
            } else {
                still_used.push(format!(
                    "key {}: copied, still used by {} here",
                    key.label,
                    plural(users, "identity")
                ));
            }
        }
        let mut secrets: Vec<EntityId> = ids
            .iter()
            .filter_map(|id| self.host(*id))
            .flat_map(Host::secret_ids)
            .chain(
                settings
                    .iter()
                    .filter_map(|g| self.folders.get(g))
                    .flat_map(FolderSettings::secret_ids),
            )
            .collect();
        for i in identities.iter().filter_map(|id| self.identity(*id)) {
            if let AuthMethod::Password { secret } = i.auth {
                secrets.push(secret);
            }
            secrets.extend(i.totp.as_ref().map(|t| t.secret));
        }
        for k in keys.iter().filter_map(|id| self.key(*id)) {
            secrets.push(k.secret);
            secrets.extend(k.passphrase);
        }
        secrets.sort();
        secrets.dedup();
        let tunnels: Vec<EntityId> = self
            .tunnels()
            .filter(|t| t.host.is_some_and(|h| gone(&h)) || t.folder.as_ref().is_some_and(under))
            .map(|t| t.id)
            .collect();
        // In path order, so a failure part way is deterministic.
        ids.sort_by_key(|id| self.hosts.path_of(*id));
        let mut named: Vec<(PathBuf, String)> = vec![];
        for id in &ids {
            if let (Some(p), Some(h)) = (self.hosts.path_of(*id), self.host(*id)) {
                named.push((p, format!("host {}", h.label)));
            }
        }
        for g in &settings {
            named.push((
                folder_settings_file(g),
                format!("the settings of folder {}", folder_label(g)),
            ));
        }
        for id in &identities {
            if let (Some(p), Some(i)) = (self.identities.path_of(*id), self.identity(*id)) {
                named.push((p, format!("identity {}", i.label)));
            }
        }
        for id in &keys {
            if let (Some(p), Some(k)) = (self.keys.path_of(*id), self.key(*id)) {
                named.push((p, format!("key {}", k.label)));
            }
        }
        for s in &secrets {
            named.push((
                PathBuf::from(SECRETS_DIR).join(format!("{s}.age")),
                "a saved secret".into(),
            ));
        }
        for id in &tunnels {
            if let (Some(p), Some(t)) = (self.tunnels.path_of(*id), self.tunnel(*id)) {
                named.push((p, format!("tunnel {}", t.label)));
            }
        }
        let names = named
            .iter()
            .map(|(p, n)| (rel_text(p), n.clone()))
            .collect();
        Ok(Removal {
            hosts: ids,
            settings,
            identities,
            keys,
            secrets,
            tunnels,
            dirs,
            files: named.into_iter().map(|(p, _)| p).collect(),
            names,
            still_used,
        })
    }

    /// Whether `hosts` and `folders` may be moved out of this vault, judged before anything is
    /// written: read-only, a folder holding a file that did not load, a host left behind jumping
    /// through one that goes (Conflict), a removal this vault's team would refuse from this
    /// device (Forbidden, M3-R7), or a re-seal of what stays that would be refused. Returns what
    /// the move would remove.
    fn check_move_out(&self, sel: &Selection<'_>) -> Result<Removal> {
        self.guard.writable()?;
        let r = self.removal(sel)?;
        let files = r.files.iter().map(|p| (rel_text(p), None)).collect();
        // Moving sealed values out removes them here: the admin-only rule, in its own words.
        if r.files.iter().any(|p| p.starts_with(SECRETS_DIR)) {
            self.may_change_secrets()?;
        }
        if self.team {
            if let Some(p) = self.refused_write(&files)? {
                let what = r.names.get(&p).map_or("the originals", String::as_str);
                return Err(CoreError::Forbidden(format!(
                    "{} wouldn't let you remove {what}",
                    self.name()
                )));
            }
        }
        self.reseal_dry_run(&files)?;
        Ok(r)
    }

    /// `check_move_out` for a preview: Ok with the identities and keys a move would copy but keep
    /// here because something here still uses them.
    pub fn may_move_out(&self, sel: &Selection<'_>) -> Result<Vec<String>> {
        Ok(self.check_move_out(sel)?.still_used)
    }

    /// The identity host `h` signs in with: its own, else the nearest folder's above it (none
    /// where `no_identity` stops inheritance).
    fn effective_identity(&self, h: &Host) -> Option<EntityId> {
        if h.identity.is_some() || h.no_identity {
            return h.identity;
        }
        let (f, _) = self.hosts().find(|(_, x)| x.id == h.id)?;
        let segs = f.segments();
        for n in (0..=segs.len()).rev() {
            let Ok(p) = FolderPath::new(segs[..n].to_vec()) else {
                continue;
            };
            if let Some(s) = self.folders.get(&p) {
                if s.identity.is_some() || s.no_identity {
                    return s.identity;
                }
            }
        }
        None
    }

    /// Removes what [`Vault::removal`] listed as one change (`msg`). On any failure, recording
    /// the change included, every file is put back as HEAD has it; the sentence returned says
    /// whether the originals are all back on disk, having looked.
    fn finish_move(&mut self, r: Removal, msg: String, to: &str) -> Option<String> {
        let files = r.files.clone();
        let present: Vec<PathBuf> = files
            .iter()
            .filter(|p| self.guard.occupied(p))
            .cloned()
            .collect();
        let e = self.remove_entries(r, msg).err()?;
        // The sentence below looks at the disk to say what is back.
        let _ = self.undo(&files);
        let from = self.name().to_owned();
        Some(if present.iter().all(|p| self.guard.occupied(p)) {
            format!("Copied to {to}; the originals are still in {from}: {e}")
        } else {
            format!(
                "Copied to {to}, but removing the originals from {from} failed part way: {e}. \
                 Close and reopen {from} to see what is left."
            )
        })
    }

    /// Removes what [`Vault::removal`] listed as one change (`msg`), all or nothing.
    fn remove_entries(&mut self, r: Removal, msg: String) -> Result<Vec<PathBuf>> {
        let Removal {
            hosts,
            settings,
            identities,
            keys,
            secrets,
            tunnels,
            dirs,
            files,
            ..
        } = r;
        self.remove_or_restore(files, msg, |v| {
            for id in hosts {
                v.delete_host(id)?;
            }
            for g in &settings {
                let rel = folder_settings_file(g);
                v.guard.remove(&rel)?;
                v.folders.remove(g);
                v.commit("folder", "delete", vec![rel], None)?;
            }
            for id in identities {
                v.delete_identity(id)?;
            }
            for id in keys {
                v.delete_key(id)?;
            }
            for s in secrets {
                v.delete_secret(s)?;
            }
            for t in tunnels {
                v.delete_tunnel(t)?;
            }
            for d in &dirs {
                prune_empty_dirs(&v.guard.root.join(d));
            }
            Ok(())
        })
    }
}
