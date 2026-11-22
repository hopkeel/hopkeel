//! Copying hosts and folders, inside one vault or into another (owner fix 2), and moving them
//! between vaults. Everything is planned first, every secret decrypted, then written as one change.
use std::collections::{BTreeMap, HashMap};
use std::path::PathBuf;

use secrecy::SecretString;

use super::{check_copy_items, folder_label, prune_empty_dirs, under_any_case, Vault};
use crate::crypto::KeyStore;
use crate::model::*;
use crate::vault::paths::{folder_settings_file, SECRETS_DIR};
use crate::{CoreError, Result};

/// What a copy writes, for a confirm or an outcome: counts and labels, never a value.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct CopySummary {
    /// Hosts written (the selected ones and every one inside a selected folder).
    pub hosts: usize,
    /// Identities copied anew (an equivalent one already in the target is reused, not counted).
    pub identities: usize,
    /// SSH keys copied anew (a key with the same public key in the target is reused).
    pub keys: usize,
    /// Saved secrets sealed anew for the target's readers.
    pub secrets: usize,
    /// What was left out, e.g. "jump host bastion-eu".
    pub not_copied: Vec<String>,
}

/// The result of [`copy_between`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CopyOutcome {
    pub summary: CopySummary,
    /// A move whose copy landed but whose originals could not be removed: why, in a sentence that
    /// says both. None for a copy, or a move that removed them.
    pub kept: Option<String>,
}

/// A copy worked out by [`Vault::plan_copy`] and written by [`Vault::write_copy`]. It holds the
/// decrypted secrets, so it has no `Debug`; drop it once written.
pub struct CopyPlan {
    to: EntityId,
    cross: bool,
    msg: String,
    recipients: Vec<age::x25519::Recipient>,
    hosts: Vec<(FolderPath, Host)>,
    settings: Vec<(FolderPath, FolderSettings)>,
    tunnels: Vec<Tunnel>,
    identities: Vec<Identity>,
    keys: Vec<SshKey>,
    snippets: Vec<Snippet>,
    known: Vec<KnownHostEntry>,
    secrets: Vec<(EntityId, SecretString)>,
    summary: CopySummary,
}

impl CopyPlan {
    /// What this copy would write.
    #[must_use]
    pub fn summary(&self) -> &CopySummary {
        &self.summary
    }
}

/// Copies `hosts` and `folders` from `src` into folder `target` of `dst` (see
/// [`Vault::plan_copy`]); with `remove` it is a move: the originals are removed from `src`, as
/// one change, only after `dst`'s change is made. Both vaults' write rules are checked before
/// either is written: a move that `src`'s team would refuse, or that would leave a host in `src`
/// jumping through a moved one, fails with nothing written. If removing the originals fails after
/// the copy landed, the outcome says so in `kept` and they stay where they were.
pub fn copy_between(
    src: &mut Vault,
    dst: &mut Vault,
    hosts: &[EntityId],
    folders: &[FolderPath],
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
        Some(src.check_move_out(hosts, folders)?)
    } else {
        None
    };
    let plan = src.plan_copy(dst, hosts, folders, target, ks)?;
    let (_, summary) = dst.write_copy(plan)?;
    let kept = removal.and_then(|r| {
        let n = hosts.len() + folders.len();
        let msg = format!(
            "move: {n} {} to {} → {}",
            if n == 1 { "item" } else { "items" },
            dst.name(),
            folder_label(target)
        );
        src.remove_entries(r, msg).err().map(|e| {
            format!(
                "Copied to {}; the originals are still in {}: {e}",
                dst.name(),
                src.name()
            )
        })
    });
    Ok(CopyOutcome { summary, kept })
}

/// The same public key: key type and base64 equal, the comment aside.
fn same_public(a: &str, b: &str) -> bool {
    let x: Vec<&str> = a.split_whitespace().take(2).collect();
    x.len() == 2 && b.split_whitespace().take(2).eq(x.iter().copied())
}

/// What a cross-vault copy brings along: every reference resolved to an entity of the target,
/// reused when the target has an equivalent one, else copied with a new id.
struct Deps<'a> {
    src: &'a Vault,
    dst: &'a Vault,
    /// Copied hosts, old id → new.
    ids: &'a HashMap<EntityId, EntityId>,
    identities: HashMap<EntityId, EntityId>,
    /// old id → (id in the target, reused).
    keys: HashMap<EntityId, (EntityId, bool)>,
    snippets: HashMap<EntityId, EntityId>,
    new_identities: Vec<Identity>,
    new_keys: Vec<SshKey>,
    new_snippets: Vec<Snippet>,
    not_copied: Vec<String>,
}

impl Deps<'_> {
    fn note(&mut self, s: String) {
        if !self.not_copied.contains(&s) {
            self.not_copied.push(s);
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
                    self.note(format!("jump host {label}"));
                }
            }
        }
        *jump = (!kept.is_empty()).then_some(kept);
    }

    fn key(&mut self, id: EntityId) -> Result<(EntityId, bool)> {
        if let Some(k) = self.keys.get(&id) {
            return Ok(*k);
        }
        let k = self
            .src
            .key(id)
            .ok_or_else(|| CoreError::NotFound(format!("key {id}")))?;
        let out = match self
            .dst
            .keys()
            .find(|d| same_public(&d.public_key, &k.public_key))
        {
            Some(d) => (d.id, true),
            None => {
                let n = SshKey {
                    id: EntityId::new(),
                    slug: String::new(),
                    ..k.clone()
                };
                let out = (n.id, false);
                self.new_keys.push(n);
                out
            }
        };
        self.keys.insert(id, out);
        Ok(out)
    }

    /// An equivalent identity: same username and sign-in, no one-time codes on either, and for a
    /// key the target's own key with that public key. A password identity is never equivalent.
    fn identity(&mut self, id: EntityId) -> Result<EntityId> {
        if let Some(n) = self.identities.get(&id) {
            return Ok(*n);
        }
        let i = self
            .src
            .identity(id)
            .ok_or_else(|| CoreError::NotFound(format!("identity {id}")))?
            .clone();
        let key = match i.auth {
            AuthMethod::Key { key } => Some(self.key(key)?),
            _ => None,
        };
        let same = self.dst.identities().find(|d| {
            i.totp.is_none()
                && d.totp.is_none()
                && d.username == i.username
                && match (&i.auth, &d.auth) {
                    (AuthMethod::Key { .. }, AuthMethod::Key { key: k }) => key == Some((*k, true)),
                    (AuthMethod::Agent, AuthMethod::Agent)
                    | (AuthMethod::KeyboardInteractive, AuthMethod::KeyboardInteractive)
                    | (AuthMethod::None, AuthMethod::None) => true,
                    _ => false,
                }
        });
        let n = match same {
            Some(d) => d.id,
            None => {
                let mut c = Identity {
                    id: EntityId::new(),
                    slug: String::new(),
                    ..i
                };
                if let (AuthMethod::Key { key: k }, Some((n, _))) = (&mut c.auth, key) {
                    *k = n;
                }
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
            .ok_or_else(|| CoreError::NotFound(format!("snippet {id}")))?;
        let n = match self
            .dst
            .snippets()
            .find(|d| d.label == s.label && d.body == s.body)
        {
            Some(d) => d.id,
            None => {
                let c = Snippet {
                    id: EntityId::new(),
                    slug: String::new(),
                    ..s.clone()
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

/// What a move removes from its source, worked out before anything is written.
struct Removal {
    hosts: Vec<EntityId>,
    settings: Vec<FolderPath>,
    secrets: Vec<EntityId>,
    tunnels: Vec<EntityId>,
    /// Folder directories to prune once empty.
    dirs: Vec<PathBuf>,
    files: Vec<PathBuf>,
}

impl Vault {
    /// Works out copying `hosts` and `folders` (nested folders, folder settings, folder tunnels,
    /// and each host's own tunnels) from this vault into `target` of `dst`, which may be this
    /// vault. Copies get new ids, and every secret they name is decrypted here, so a missing or
    /// unreadable one fails before anything is written; [`Vault::write_copy`] seals them anew. A
    /// folder or host whose name is taken in `target` becomes "name (copy)", then "name (copy
    /// 2)". Copied tunnels do not auto-start.
    ///
    /// Inside one vault, jump hosts, identities and snippets stay shared references. Into another
    /// vault nothing can stay shared: identities, keys and snippets come along, reusing an
    /// equivalent one `dst` already has (the same public key; for an identity the same username
    /// and sign-in), known hosts for the copied hosts come along unless `dst` already knows that
    /// key (or knows another key of that type for the host: left out and noted), and a jump host
    /// outside the selection is left out and noted ("jump host bastion-eu").
    ///
    /// Conflict if `target` is a copied folder or inside one (same vault); not found if a host or
    /// folder is missing; read-only if `dst` is.
    pub fn plan_copy(
        &self,
        dst: &Vault,
        hosts: &[EntityId],
        folders: &[FolderPath],
        target: &FolderPath,
        ks: &KeyStore,
    ) -> Result<CopyPlan> {
        dst.guard.writable()?;
        check_copy_items(hosts, folders)?;
        let cross = self.id() != dst.id();
        if !cross {
            for f in folders {
                self.check_team_subtree(f, false)?;
            }
        }
        let under = |f: &FolderPath, base: &FolderPath| f.segments().starts_with(base.segments());
        if let Some((f, h)) = self
            .hosts()
            .find(|(f, h)| hosts.contains(&h.id) && folders.iter().any(|g| under(f, g)))
        {
            return Err(CoreError::InvalidInput(format!(
                "{} is inside {}, which is also listed",
                h.label,
                folder_label(f)
            )));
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
                new_settings.push((rebase(f)?, s.clone()));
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
        for &id in hosts {
            let h = self
                .host(id)
                .cloned()
                .ok_or_else(|| CoreError::NotFound(format!("{id:?}")))?;
            let taken = |l: &str| {
                labels.iter().any(|x| x.eq_ignore_ascii_case(l))
                    || dst
                        .hosts()
                        .any(|(f, o)| f == target && o.label.eq_ignore_ascii_case(l))
            };
            let mut label = h.label.clone();
            for n in 2.. {
                if !taken(&label) {
                    break;
                }
                label = match n {
                    2 => format!("{} (copy)", h.label),
                    _ => format!("{} (copy {})", h.label, n - 1),
                };
            }
            labels.push(label.clone());
            new_hosts.push((target.clone(), Host { label, ..h }));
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
            not_copied: vec![],
        };
        if cross {
            // Settings the copies inherited from folders outside the selection don't come along.
            let chains = folders
                .iter()
                .map(|f| &f.segments()[..f.segments().len().saturating_sub(1)])
                .chain(
                    hosts
                        .iter()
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
                        deps.note(format!(
                            "settings inherited from folder {} (set them on the copy)",
                            folder_label(&f)
                        ));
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
                        deps.note(format!(
                            "known host {}:{} (connect once to trust its key here)",
                            k.host, k.port
                        ));
                        continue;
                    }
                    let there: Vec<&KnownHostEntry> = dst.known_hosts().filter(at).collect();
                    if there
                        .iter()
                        .copied()
                        .chain(known.iter().filter(at))
                        .any(|d| same_public(&d.public_key, &k.public_key))
                    {
                        continue;
                    }
                    if there.iter().any(|d| d.key_type == k.key_type) {
                        deps.note(format!(
                            "known host {}:{} ({} has a different key for it)",
                            k.host,
                            k.port,
                            dst.name()
                        ));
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
            t.id = EntityId::new();
            t.slug = String::new();
            t.auto_start = false;
            t.host = t.host.and_then(|h| ids.get(&h).copied());
        }
        let Deps {
            new_identities,
            new_keys,
            new_snippets,
            not_copied,
            ..
        } = deps;
        // Decrypt every secret first: a missing or unreadable one fails before anything is written.
        let mut want: Vec<EntityId> = vec![];
        want.extend(new_hosts.iter().flat_map(|(_, h)| h.secret_ids()));
        want.extend(new_settings.iter().flat_map(|(_, s)| s.secret_ids()));
        for i in &new_identities {
            if let AuthMethod::Password { secret } = i.auth {
                want.push(secret);
            }
            want.extend(i.totp.as_ref().map(|t| t.secret));
        }
        for k in &new_keys {
            want.push(k.secret);
            want.extend(k.passphrase);
        }
        let mut secrets: Vec<(EntityId, SecretString)> = vec![];
        for id in want {
            if !secrets.iter().any(|(o, _)| *o == id) {
                secrets.push((id, self.get_secret(id, ks)?));
            }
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
            identities: new_identities.len(),
            keys: new_keys.len(),
            secrets: secrets.len(),
            not_copied,
        };
        Ok(CopyPlan {
            to: dst.id(),
            cross,
            msg,
            recipients: vec![ks.device_recipient(), ks.recovery_recipient()],
            hosts: new_hosts,
            settings: new_settings,
            tunnels: new_tunnels,
            identities: new_identities,
            keys: new_keys,
            snippets: new_snippets,
            known,
            secrets,
            summary,
        })
    }

    /// Writes a [`Vault::plan_copy`] made for this vault as one change, every secret sealed anew
    /// (and re-sealed for its readers here when the change is made, §6.4). Into a team vault from
    /// another, the change must pass this device's write rule (M3-R7) as peers will judge it:
    /// otherwise Forbidden, naming the file. A failure removes every file written, so the vault
    /// is left as it was. Returns the paths written and the plan's summary.
    pub fn write_copy(&mut self, plan: CopyPlan) -> Result<(Vec<PathBuf>, CopySummary)> {
        if plan.to != self.id() {
            return Err(CoreError::InvalidInput(
                "that copy was worked out for another vault".into(),
            ));
        }
        let CopyPlan {
            cross,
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
            summary,
            ..
        } = plan;
        let paths = self.batch(
            |_| msg,
            |v| {
                let start = v.batch.as_ref().map_or(0, Vec::len);
                let res = (|| -> Result<()> {
                    let mut sealed = HashMap::new();
                    for (old, value) in secrets {
                        sealed.insert(old, v.put_secret(value, &recipients)?.0);
                    }
                    let remap = |id: &mut EntityId| {
                        if let Some(n) = sealed.get(id) {
                            *id = *n;
                        }
                    };
                    for mut k in keys {
                        remap(&mut k.secret);
                        k.passphrase.iter_mut().for_each(remap);
                        v.put_key(k)?;
                    }
                    for mut i in identities {
                        if let AuthMethod::Password { secret } = &mut i.auth {
                            remap(secret);
                        }
                        i.totp.iter_mut().for_each(|t| remap(&mut t.secret));
                        v.put_identity(i)?;
                    }
                    for s in snippets {
                        v.put_snippet(s)?;
                    }
                    for k in known {
                        v.put_known_host(k)?;
                    }
                    for (f, mut h) in hosts {
                        h.remap_secrets(remap);
                        v.put_host(&f, h)?;
                    }
                    for (f, mut s) in settings {
                        s.remap_secrets(remap);
                        v.put_folder_settings(&f, s)?;
                    }
                    for t in tunnels {
                        v.put_tunnel(t)?;
                    }
                    if cross && v.team {
                        let written = v.batch.as_ref().map(|b| b[start..].to_vec()).unwrap_or_default();
                        if let Some(p) = v.refused_paths(&written)? {
                            return Err(CoreError::Forbidden(format!(
                                "{} wouldn't accept this from you: you can't write {p} there",
                                v.name()
                            )));
                        }
                    }
                    Ok(())
                })();
                if let Err(e) = res {
                    // Every path written here is a new file: removing them restores the vault.
                    let written = v.batch.as_ref().map(|b| b[start..].to_vec()).unwrap_or_default();
                    let stuck: Vec<_> = written
                        .iter()
                        .filter(|p| v.guard.remove(p).is_err())
                        .map(|p| p.display().to_string())
                        .collect();
                    if let Some(b) = &mut v.batch {
                        b.truncate(start);
                    }
                    for p in &written {
                        if let Some(dir) = p.parent() {
                            prune_empty_dirs(&v.guard.root.join(dir));
                        }
                    }
                    let _ = v.reload();
                    if stuck.is_empty() {
                        return Err(e);
                    }
                    return Err(CoreError::Conflict(format!(
                        "The copy failed and could not be fully undone: {}. Close and reopen the vault.",
                        stuck.join(", ")
                    )));
                }
                Ok(v.batch.as_ref().map(|b| b[start..].to_vec()).unwrap_or_default())
            },
        )?;
        Ok((paths, summary))
    }

    /// `refused_write` over `paths` as they are in the working tree (gone: a deletion).
    fn refused_paths(&self, paths: &[PathBuf]) -> Result<Option<String>> {
        let mut files = BTreeMap::new();
        for p in paths {
            let bytes = match self.guard.read(p) {
                Ok(b) => Some(b),
                Err(CoreError::NotFound(_)) => None,
                Err(e) => return Err(e),
            };
            files.insert(p.to_string_lossy().replace('\\', "/"), bytes);
        }
        self.refused_write(&files)
    }

    /// What moving `hosts` and `folders` out removes: their hosts, folder settings, the secrets
    /// those name and their tunnels. Conflict when a folder holds a file that did not load, or
    /// when a host or folder that stays jumps through a host that would go.
    fn removal(&self, hosts: &[EntityId], folders: &[FolderPath]) -> Result<Removal> {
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
        let stays = self
            .hosts()
            .filter(|(_, h)| !gone(&h.id))
            .map(|(_, h)| (h.label.clone(), &h.jump))
            .chain(
                self.folders
                    .iter()
                    .filter(|(g, _)| !under(g))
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
        secrets.sort();
        secrets.dedup();
        let tunnels: Vec<EntityId> = self
            .tunnels()
            .filter(|t| t.host.is_some_and(|h| gone(&h)) || t.folder.as_ref().is_some_and(under))
            .map(|t| t.id)
            .collect();
        // In path order, so a failure part way is deterministic.
        ids.sort_by_key(|id| self.hosts.path_of(*id));
        let mut files: Vec<PathBuf> = ids
            .iter()
            .filter_map(|id| self.hosts.path_of(*id))
            .collect();
        files.extend(settings.iter().map(folder_settings_file));
        files.extend(
            secrets
                .iter()
                .map(|s| PathBuf::from(SECRETS_DIR).join(format!("{s}.age"))),
        );
        files.extend(tunnels.iter().filter_map(|t| self.tunnels.path_of(*t)));
        Ok(Removal {
            hosts: ids,
            settings,
            secrets,
            tunnels,
            dirs,
            files,
        })
    }

    /// Whether `hosts` and `folders` may be moved out of this vault, judged before anything is
    /// written: read-only, a folder holding a file that did not load, a host left behind jumping
    /// through one that goes (Conflict), or a removal this vault's team would refuse from this
    /// device (Forbidden, M3-R7). Returns what the move would remove.
    fn check_move_out(&self, hosts: &[EntityId], folders: &[FolderPath]) -> Result<Removal> {
        self.guard.writable()?;
        let r = self.removal(hosts, folders)?;
        self.check_removal(&r)?;
        Ok(r)
    }

    /// `check_move_out` for a preview: Ok when the move may go ahead.
    pub fn may_move_out(&self, hosts: &[EntityId], folders: &[FolderPath]) -> Result<()> {
        self.check_move_out(hosts, folders).map(|_| ())
    }

    /// A removal this vault's team would refuse from this device (M3-R7): Forbidden.
    fn check_removal(&self, r: &Removal) -> Result<()> {
        if !self.team {
            return Ok(());
        }
        let files = r
            .files
            .iter()
            .map(|p| (p.to_string_lossy().replace('\\', "/"), None))
            .collect();
        match self.refused_write(&files)? {
            Some(p) => Err(CoreError::Forbidden(format!(
                "{} wouldn't let you remove the originals: you can't change {p} there",
                self.name()
            ))),
            None => Ok(()),
        }
    }

    /// Removes what [`Vault::removal`] listed as one change (`msg`), all or nothing.
    fn remove_entries(&mut self, r: Removal, msg: String) -> Result<Vec<PathBuf>> {
        let Removal {
            hosts,
            settings,
            secrets,
            tunnels,
            dirs,
            files,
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
