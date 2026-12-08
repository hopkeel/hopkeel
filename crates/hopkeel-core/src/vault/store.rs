use std::collections::{BTreeMap, HashMap};
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use secrecy::{ExposeSecret, SecretSlice, SecretString};
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};

use super::paths::*;
use crate::change::{embed, extract, FileHash, Kind, Manifest, Signed, Signer};
use crate::model::*;
use crate::policy::{
    Device, Member, Policy, Role, Tree, ACCESS_FILE, MEMBERS_DIR, META_FILE, RULES_FILE,
};
use crate::store::{self as history, ChangeId, VaultStore};
use crate::{CoreError, Result};

mod convert;
mod copy;
mod edit;
pub use copy::{
    copy_between, remove_moved, CopyOutcome, CopyPlan, CopySummary, Held, Moved, NotCopied,
    Selection,
};
pub use edit::EditRef;
mod members;
pub use members::{DeviceChange, DeviceReplacement};
mod recovery;
mod reseal;
mod rotation;
pub use recovery::{recovery_changes, recovery_set_by, RecoveryChange, PRE_RECOVERY};
pub use rotation::{RotationItemView, RotationPlan, RotationView};

const GITIGNORE: &str = ".gitignore";
/// What a new vault (personal or team) is written as: older builds keep opening it writable.
const FORMAT_VERSION: &str = "1.0";
/// What [`Vault::make_standard`] bumps to, alone in its own change, before deleting the old
/// folder access files: the only change major 2's verifier newly accepts (SEC-09), so only a
/// converted vault ever needs it, and older builds stop at the bump, read-only.
const STANDARD_FORMAT: &str = "2.0";
/// The newest major this build reads and writes.
const SUPPORTED_MAJOR: u64 = 2;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LoadError {
    /// Vault-relative.
    pub path: PathBuf,
    pub reason: String,
}

// Strictness for majors this build knows is enforced in `open`; a newer major may add keys.
#[derive(Clone, Serialize, Deserialize)]
struct Meta {
    id: EntityId,
    name: String,
    format_version: String,
}

/// Where the personal vault lists this person's team vaults (M3-R13).
pub const TEAM_LIST_FILE: &str = ".hopkeel/vaults.toml";

/// Why a team vault with folder access ([`Vault::folder_access`]) is read-only (owner board
/// `M3SimpleTeam`, 2026-11-23).
pub const FOLDER_ACCESS_VAULT: &str =
    "This vault was made with a test build of Hopkeel that had folder access, so it opens read-only.";

/// One team vault as the personal vault lists it, so this person's other devices can find it
/// (M3-R13). Never a token, a secret or a local path; a CA certificate is public.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TeamListing {
    pub id: EntityId,
    pub name: String,
    pub url: String,
    /// `agent`, `identity`, `credential_helper` or `token`: which sign-in to ask for, not the
    /// credential itself.
    pub auth_kind: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ca_pem: Option<String>,
}

/// Where the personal vault says which of its sealed secrets is each team vault's access token, so
/// every device of the person (and the recovery key) signs in with the same one (owner ruling S(c),
/// 2026-12-07): an empty file `<vault>/<secret>.toml` per token, ids only, never a value. Apart from
/// [`TEAM_LIST_FILE`], whose unknown-field check would break older builds; one file per token so two
/// devices naming theirs at once add two files, never a merge conflict, and two names is the
/// "which account?" choice.
pub const TOKEN_DIR: &str = ".hopkeel/tokens";

/// Where the personal vault says a team vault's access token was readable by a device since revoked
/// (board UsabilityTokenFollows 3): `<vault>/<secret>/<device>.toml` holding the device's name, never
/// a value. Synced, so every device of the person shows it. One file per token and revoked device, so
/// two revokes before a sync, or a revoke racing a replace, add or remove different files and never
/// conflict; apart from [`TEAM_LIST_FILE`] for the same reason as [`TOKEN_DIR`].
pub const TOKEN_NOTE_DIR: &str = ".hopkeel/token-notes";

#[derive(Serialize, Deserialize)]
struct TokenNote {
    device: String,
}

/// The ids named by the entries of `dir` (`<id>` or `<id>.toml`); none when it is missing.
fn ids_in(dir: &Path, suffix: &str) -> Result<Vec<EntityId>> {
    let rd = match std::fs::read_dir(dir) {
        Ok(rd) => rd,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(vec![]),
        Err(e) => return Err(e.into()),
    };
    let mut out = vec![];
    for e in rd {
        let name = e?.file_name().to_string_lossy().into_owned();
        if let Some(id) = name
            .strip_suffix(suffix)
            .and_then(|n| n.parse::<EntityId>().ok())
        {
            out.push(id);
        }
    }
    out.sort();
    Ok(out)
}

/// Where the personal vault records each team vault's admins: `<vault id>/admins.toml` holds the
/// genesis anchor and the sorted admin fingerprints at a verified head (the same for every device
/// that verified the same history, so identical records write the same bytes and never
/// conflict), and `<vault id>/added-on/<device id>.toml` names each device that recorded it and
/// the trusted head it recorded at (one path per device, one writer each). A sibling of
/// [`TEAM_LIST_FILE`] because [`TeamListing`] rejects unknown fields (older builds).
pub const TEAM_ADMINS_DIR: &str = ".hopkeel/team-admins";

/// A team vault's genesis anchor (change id; None in a record that predates it) and its admin
/// device fingerprints at a verified head (`SHA256:`, sorted, no repeats). Unknown keys are
/// ignored, so a later build may add some.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TeamAdmins {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub anchor: Option<String>,
    pub admins: Vec<String>,
}

/// `<vault id>/added-on/<device id>.toml`: the device's name, and the trusted head it recorded
/// the admins at.
#[derive(Serialize, Deserialize)]
struct AddedOn {
    name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    head: Option<String>,
}

fn team_admins_dir(vault: EntityId) -> PathBuf {
    PathBuf::from(TEAM_ADMINS_DIR).join(vault.to_string())
}

#[derive(Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct TeamList {
    #[serde(default, rename = "vault")]
    vaults: Vec<TeamListing>,
}

/// Common surface the generic store needs from every entity type.
pub(super) trait Entity: Serialize + DeserializeOwned + Clone {
    fn id(&self) -> EntityId;
    fn slug(&self) -> &str;
    fn set_slug(&mut self, slug: String);
    fn label(&self) -> &str;
}

macro_rules! entity {
    ($t:ty, $label:ident) => {
        impl Entity for $t {
            fn id(&self) -> EntityId {
                self.id
            }
            fn slug(&self) -> &str {
                &self.slug
            }
            fn set_slug(&mut self, slug: String) {
                self.slug = slug;
            }
            fn label(&self) -> &str {
                &self.$label
            }
        }
    };
}
entity!(Host, label);
entity!(Identity, label);
entity!(SshKey, label);
entity!(Snippet, label);
entity!(Tunnel, label);
entity!(KnownHostEntry, host);
entity!(View, label);

pub(super) struct Guard {
    root: PathBuf,
    read_only: bool,
}

impl Guard {
    fn writable(&self) -> Result<()> {
        if self.read_only {
            Err(CoreError::ReadOnlyVault)
        } else {
            Ok(())
        }
    }

    /// Refuse if any existing component between the root and `rel`'s parent is a symlink.
    fn no_symlinks(&self, rel: &Path) -> Result<()> {
        let mut cur = self.root.clone();
        for c in rel.parent().into_iter().flat_map(|p| p.components()) {
            cur.push(c);
            match cur.symlink_metadata() {
                Ok(m) if m.file_type().is_symlink() => {
                    return Err(CoreError::Conflict(format!(
                        "{} is a symlink",
                        cur.display()
                    )))
                }
                Ok(_) => {}
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => break,
                Err(e) => return Err(e.into()),
            }
        }
        Ok(())
    }

    /// Exclusive-create temp file with a unique name in the same directory, then rename.
    fn write(&self, rel: &Path, body: impl AsRef<[u8]>) -> Result<()> {
        self.no_symlinks(rel)?;
        let path = self.root.join(rel);
        let not_a_file = || {
            std::io::Error::new(
                std::io::ErrorKind::InvalidInput,
                format!("not a vault file path: {}", rel.display()),
            )
        };
        fs::create_dir_all(path.parent().ok_or_else(not_a_file)?)?;
        let name = path.file_name().ok_or_else(not_a_file)?.to_string_lossy();
        let tmp = path.with_file_name(format!(".{name}.{}.tmp", ulid::Ulid::generate()));
        let res = (|| -> std::io::Result<()> {
            let mut f = fs::OpenOptions::new()
                .write(true)
                .create_new(true)
                .open(&tmp)?;
            f.write_all(body.as_ref())?;
            f.sync_all()?;
            fs::rename(&tmp, &path)
        })();
        if res.is_err() {
            let _ = fs::remove_file(&tmp);
        }
        Ok(res?)
    }

    /// Read a vault file, refusing symlinked components and a symlinked leaf.
    fn read(&self, rel: &Path) -> Result<Vec<u8>> {
        self.no_symlinks(rel)?;
        let path = self.root.join(rel);
        match path.symlink_metadata() {
            Ok(m) if m.file_type().is_symlink() => Err(CoreError::Conflict(format!(
                "{} is a symlink",
                path.display()
            ))),
            Ok(_) => Ok(fs::read(path)?),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                Err(CoreError::NotFound(rel.display().to_string()))
            }
            Err(e) => Err(e.into()),
        }
    }

    /// A file that is already gone counts as removed.
    fn remove(&self, rel: &Path) -> Result<()> {
        self.no_symlinks(rel)?;
        match fs::remove_file(self.root.join(rel)) {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(e.into()),
            _ => Ok(()),
        }
    }

    fn occupied(&self, rel: &Path) -> bool {
        self.root.join(rel).symlink_metadata().is_ok()
    }
}

/// All entities of one kind. Flat kinds keep every item in the root folder.
pub(super) struct Store<T> {
    dir: &'static str,
    pub(super) items: Vec<(FolderPath, T)>,
}

impl<T: Entity> Store<T> {
    pub(super) fn rel(&self, folder: &FolderPath, slug: &str) -> PathBuf {
        let mut p = PathBuf::from(self.dir);
        p.extend(folder.segments());
        p.join(format!("{slug}.toml"))
    }

    pub(super) fn path_of(&self, id: EntityId) -> Option<PathBuf> {
        let (f, t) = self.items.iter().find(|(_, t)| t.id() == id)?;
        Some(self.rel(f, t.slug()))
    }

    pub(super) fn get(&self, id: EntityId) -> Option<&T> {
        self.items.iter().map(|(_, t)| t).find(|t| t.id() == id)
    }

    pub(super) fn put(&mut self, g: &Guard, folder: &FolderPath, mut e: T) -> Result<Vec<PathBuf>> {
        g.writable()?;
        let old = self.items.iter().position(|(_, t)| t.id() == e.id());
        let old_rel = old.map(|i| self.rel(&self.items[i].0, self.items[i].1.slug()));
        let keep = old.is_some_and(|i| self.items[i].1.label() == e.label());
        // Free = no file there, or it is this entity's own file.
        let free = |s: &Self, slug: &str| {
            let r = s.rel(folder, slug);
            !g.occupied(&r) || old_rel.as_ref() == Some(&r)
        };
        if let Some(i) = old.filter(|_| keep && e.slug().is_empty()) {
            e.set_slug(self.items[i].1.slug().to_owned());
        }
        if validate_slug(e.slug()).is_err() || !free(self, e.slug()) {
            let base = slugify(e.label());
            let mut slug = base.clone();
            for n in 2.. {
                if free(self, &slug) {
                    break;
                }
                let head = base[..base.len().min(60)].trim_end_matches('-');
                slug = format!("{head}-{n}");
            }
            validate_slug(&slug)?;
            e.set_slug(slug);
        }
        let new_rel = self.rel(folder, e.slug());
        g.write(
            &new_rel,
            &toml::to_string(&e).map_err(|x| CoreError::Parse(x.to_string()))?,
        )?;
        let mut changed = vec![];
        if let Some(r) = old_rel.filter(|r| *r != new_rel) {
            g.remove(&r)?;
            changed.push(r);
        }
        changed.push(new_rel);
        match old {
            Some(i) => self.items[i] = (folder.clone(), e),
            None => self.items.push((folder.clone(), e)),
        }
        Ok(changed)
    }

    /// The slug `put` gives a new entity labelled `label` in `folder`, also avoiding `taken` (paths
    /// other new files of the same change will use); its path is added to `taken`. Set it on the
    /// entity and `put` keeps it, so a change's paths are known before anything is written.
    pub(super) fn plan_slug(
        &self,
        g: &Guard,
        folder: &FolderPath,
        label: &str,
        taken: &mut std::collections::HashSet<PathBuf>,
    ) -> Result<String> {
        let base = slugify(label);
        let mut slug = base.clone();
        for n in 2.. {
            let r = self.rel(folder, &slug);
            if !g.occupied(&r) && !taken.contains(&r) {
                break;
            }
            let head = base[..base.len().min(60)].trim_end_matches('-');
            slug = format!("{head}-{n}");
        }
        validate_slug(&slug)?;
        taken.insert(self.rel(folder, &slug));
        Ok(slug)
    }

    pub(super) fn delete(&mut self, g: &Guard, id: EntityId) -> Result<Vec<PathBuf>> {
        g.writable()?;
        let i = self
            .items
            .iter()
            .position(|(_, t)| t.id() == id)
            .ok_or_else(|| CoreError::NotFound(format!("{id:?}")))?;
        let rel = self.rel(&self.items[i].0, self.items[i].1.slug());
        g.remove(&rel)?;
        self.items.remove(i);
        Ok(vec![rel])
    }
}

/// Every mutation writes its files, then makes exactly one commit. If the write succeeds
/// but the commit fails the error is returned and the file is NOT rolled back.
pub struct Vault {
    guard: Guard,
    /// None only for a read-only vault that has no repo.
    repo: Option<Box<dyn VaultStore>>,
    meta: Meta,
    errors: Vec<LoadError>,
    /// Some while inside `batch`: paths changed so far, committed once at the end.
    batch: Option<Vec<PathBuf>>,
    /// Signs every commit (manifest + gpgsig); None commits plain (read-only opens, tests).
    signer: Option<Arc<dyn Signer + Send + Sync>>,
    hosts: Store<Host>,
    identities: Store<Identity>,
    keys: Store<SshKey>,
    snippets: Store<Snippet>,
    tunnels: Store<Tunnel>,
    known_hosts: Store<KnownHostEntry>,
    views: Store<View>,
    pub(super) folders: BTreeMap<FolderPath, FolderSettings>,
    /// Members and grants as of the working tree.
    policy: Policy,
    /// A team vault: writability follows membership (see `follow_membership`).
    team: bool,
    /// Ids an earlier-opened vault holds, with "<its name> (<its id>)" (M3-R12). Kept so a reload
    /// re-applies the refusal.
    taken: BTreeMap<EntityId, String>,
    /// Commits made through this handle (local writes; a sync's merge is not one).
    writes: u64,
    /// Members and grants at the trusted head (team vaults, once known): secrets are sealed under
    /// it unless this device is an admin there (§6.5). None: the working tree's.
    trusted: Option<Policy>,
    /// What each secret blob written in the pending change is sealed to (recipient texts).
    sealed: BTreeMap<EntityId, std::collections::BTreeSet<String>>,
    /// Queued changes an interrupted re-encryption left aside were put back (see
    /// `reseal::SQUASHING`); the next sync round reports it once.
    recovered: bool,
    /// An interrupted re-encryption's changes are kept aside because the branch moved on since;
    /// reported each round while they are.
    kept_aside: bool,
    /// "Ask before sending changes" (see `set_hold_all`).
    hold_all: bool,
    /// Each rotation list's removal change, once found (`rotation::removal_change`).
    removals: std::sync::Mutex<HashMap<EntityId, ChangeId>>,
    /// This device's trusted head as last known (open, then each sync round): bounds what the
    /// security actions count as waiting, exactly as Ready to send does.
    trusted_head: Option<ChangeId>,
    /// Tests: stop a squash right after the branch moved, as a crash would.
    #[cfg(test)]
    crash_after_reset: bool,
    /// Tests (feature `test-kdf`): the next automatic re-seal fails as an I/O error would.
    #[cfg(feature = "test-kdf")]
    pub(crate) fail_auto_reseal: bool,
}

fn refuse_in<T: Entity>(
    s: &mut Store<T>,
    taken: &BTreeMap<EntityId, String>,
    errs: &mut Vec<LoadError>,
) {
    for (f, t) in std::mem::take(&mut s.items) {
        match taken.get(&t.id()) {
            Some(by) => errs.push(LoadError {
                path: s.rel(&f, t.slug()),
                reason: format!("{}: id already used by {by}", t.label()),
            }),
            None => s.items.push((f, t)),
        }
    }
}

/// The references a host and a folder's settings have in common.
struct SharedRefs<'a> {
    identity: Option<EntityId>,
    jump: &'a Option<Vec<EntityId>>,
    snippet: Option<EntityId>,
    env: Option<&'a BTreeMap<String, EnvValue>>,
    proxy: &'a Option<Proxy>,
    totp: &'a Option<TotpConfig>,
}

fn dangling(path: PathBuf, label: &str, kind: &str, id: EntityId) -> LoadError {
    LoadError {
        path,
        reason: format!("{label}: refers to {kind} {id} not in this vault"),
    }
}

fn is_ref_error(e: &LoadError) -> bool {
    e.reason.contains(": refers to ")
}

/// The one vault among `vaults` for which `f` finds an entity: `Ok(None)` if none, and
/// `CoreError::Conflict` if more than one does (M3-R12); it never picks.
pub fn find_unique<'a, T>(
    vaults: impl IntoIterator<Item = &'a Vault>,
    f: impl Fn(&'a Vault) -> Option<&'a T>,
) -> Result<Option<(EntityId, &'a T)>> {
    let mut hits = vaults.into_iter().filter_map(|v| f(v).map(|t| (v.id(), t)));
    let first = hits.next();
    if hits.next().is_some() {
        return Err(CoreError::Conflict(
            "an id is used by more than one vault".into(),
        ));
    }
    Ok(first)
}

fn flat<T: Entity>(s: &Store<T>) -> impl Iterator<Item = &T> {
    s.items.iter().map(|(_, t)| t)
}

impl Vault {
    pub fn create(
        root: &Path,
        name: &str,
        signer: Option<Arc<dyn Signer + Send + Sync>>,
    ) -> Result<Vault> {
        if root.exists() && fs::read_dir(root)?.next().is_some() {
            return Err(CoreError::Conflict(format!(
                "{} is not empty",
                root.display()
            )));
        }
        let meta = Meta {
            id: EntityId::new(),
            name: name.into(),
            format_version: FORMAT_VERSION.into(),
        };
        let guard = Guard {
            root: root.into(),
            read_only: false,
        };
        let body = toml::to_string(&meta).map_err(|e| CoreError::Parse(e.to_string()))?;
        guard.write(Path::new(META_FILE), &body)?;
        // `open` finds no repo and makes the initial commit.
        Vault::open(root, signer)
    }

    /// With `signer`, every later commit carries a signed manifest and a gpgsig. The initial
    /// commit of a new repo stays plain, so the anchor that follows is genesis (M3-R5).
    pub fn open(root: &Path, signer: Option<Arc<dyn Signer + Send + Sync>>) -> Result<Vault> {
        let probe = Guard {
            root: root.into(),
            read_only: true,
        };
        let meta_text = String::from_utf8(probe.read(Path::new(META_FILE))?)
            .map_err(|_| CoreError::Parse("vault.toml is not UTF-8".into()))?;
        let table: toml::Table = meta_text.parse()?;
        let meta: Meta = table.clone().try_into()?;
        let major = format_major(&meta.format_version).ok_or_else(|| {
            CoreError::Parse(format!("bad format_version: {:?}", meta.format_version))
        })?;
        if major <= SUPPORTED_MAJOR
            && table
                .keys()
                .any(|k| !["id", "name", "format_version"].contains(&k.as_str()))
        {
            return Err(CoreError::Parse("unknown key in vault.toml".into()));
        }
        let mut errors = vec![];
        let mut folders = BTreeMap::new();
        let hosts = load(root, HOSTS_DIR, true, &mut errors, &mut folders);
        let mut none = BTreeMap::new();
        let read_only = major > SUPPORTED_MAJOR;
        let repo = match history::open(root) {
            Ok(r) => Some(r),
            Err(CoreError::NotFound(_)) => {
                if read_only {
                    None
                } else {
                    Some(init_repo(root, &meta.name)?)
                }
            }
            Err(e) => return Err(e),
        };
        let team = repo
            .as_ref()
            .map(|r| r.is_team())
            .transpose()?
            .unwrap_or(false);
        let mut v = Vault {
            repo,
            guard: Guard {
                root: root.into(),
                read_only,
            },
            identities: load(root, IDENTITIES_DIR, false, &mut errors, &mut none),
            keys: load(root, KEYS_DIR, false, &mut errors, &mut none),
            snippets: load(root, SNIPPETS_DIR, false, &mut errors, &mut none),
            tunnels: load(root, TUNNELS_DIR, false, &mut errors, &mut none),
            known_hosts: load(root, KNOWN_HOSTS_DIR, false, &mut errors, &mut none),
            views: load(root, VIEWS_DIR, false, &mut errors, &mut none),
            hosts,
            folders,
            errors,
            batch: None,
            signer,
            team,
            meta,
            taken: BTreeMap::new(),
            policy: Policy::default(),
            writes: 0,
            trusted: None,
            sealed: BTreeMap::new(),
            recovered: false,
            kept_aside: false,
            hold_all: false,
            removals: std::sync::Mutex::default(),
            trusted_head: None,
            #[cfg(test)]
            crash_after_reset: false,
            #[cfg(feature = "test-kdf")]
            fail_auto_reseal: false,
        };
        v.refresh_policy();
        v.check_refs();
        // An interrupted re-encryption's queued changes come back before anything else runs.
        if v.signer.is_some() && !v.guard.read_only && v.repo.is_some() {
            if let Err(e) = v.recover_squash() {
                v.errors.push(LoadError {
                    path: PathBuf::from(".git"),
                    reason: format!("could not put back unsynced changes after an interrupted re-encryption: {e}"),
                });
            }
        }
        Ok(v)
    }

    /// A new team vault at `root`: the plain "vault: create" commit, then the signed anchor (so the
    /// anchor is genesis, M3-R5) making this person its admin with this device and `recovery`.
    /// No grants yet.
    pub fn create_team(
        root: &Path,
        name: &str,
        signer: Arc<dyn Signer + Send + Sync>,
        recovery: &age::x25519::Recipient,
    ) -> Result<Vault> {
        let mut v = Vault::create(root, name, Some(signer))?;
        v.repo_mut()?.mark_team()?;
        v.team = true;
        v.anchor_if_needed(recovery)?
            .ok_or_else(|| CoreError::Internal("the new team vault was not anchored".into()))?;
        Ok(v)
    }

    /// Open a cloned team vault (its trusted head already checked out). Never anchors and never
    /// makes a repo. Membership is read at `trusted_head` (the trust state's), not the working
    /// tree, which can still list a device the trusted history has since removed; None (a creator
    /// whose first push has not happened yet) reads the working tree. When those members do not
    /// list `signer`'s device (or there is no signer) the vault opens read-only and
    /// `CoreError::NotAMember` comes back beside it.
    pub fn open_clone(
        root: &Path,
        signer: Option<Arc<dyn Signer + Send + Sync>>,
        trusted_head: Option<&ChangeId>,
    ) -> Result<(Vault, Option<CoreError>)> {
        history::open(root)?.mark_team()?;
        let mut v = Vault::open(root, signer)?;
        let at_head = match (trusted_head, v.store()) {
            (Some(h), Some(store)) => {
                Some(Policy::load(&crate::verify::At { store, at: Some(h) })?)
            }
            _ => None,
        };
        let member = {
            let policy = at_head.as_ref().unwrap_or(&v.policy);
            v.signer.as_ref().is_some_and(|s| is_member(policy, &**s))
        };
        v.trusted = at_head;
        v.trusted_head = trusted_head.cloned();
        if v.folder_access() {
            v.guard.read_only = true;
        }
        if member {
            return Ok((v, None));
        }
        v.guard.read_only = true;
        Ok((v, Some(CoreError::NotAMember)))
    }

    /// The history store, read-only; `ReadOnlyVault` when there is none.
    pub(crate) fn repo(&self) -> Result<&dyn VaultStore> {
        self.repo.as_deref().ok_or(CoreError::ReadOnlyVault)
    }

    /// The history store, for the sync engine; `ReadOnlyVault` when there is none.
    pub(crate) fn repo_mut(&mut self) -> Result<&mut dyn VaultStore> {
        match self.repo.as_deref_mut() {
            Some(r) => Ok(r),
            None => Err(CoreError::ReadOnlyVault),
        }
    }

    /// Merge `theirs` into HEAD as a signed `merge` change (parents HEAD, `theirs`). `files` holds
    /// every path where the result differs from HEAD (`None`: deleted), written verbatim.
    pub(crate) fn commit_merge(
        &mut self,
        theirs: &ChangeId,
        files: &BTreeMap<String, Option<Vec<u8>>>,
        signer: &dyn Signer,
        summary: &str,
    ) -> Result<ChangeId> {
        self.guard.writable()?;
        let repo = self.repo.as_deref_mut().ok_or(CoreError::ReadOnlyVault)?;
        let head = repo
            .head()?
            .ok_or_else(|| CoreError::Conflict("nothing to merge into".into()))?;
        let manifest = Manifest {
            format: 1,
            kind: Kind::Merge,
            vault: self.meta.id,
            person: signer.person(),
            device: signer.device(),
            time: now(),
            summary: summary.to_owned(),
            parents: vec![head.0, theirs.0.clone()],
            files: files
                .iter()
                .map(|(path, b)| FileHash {
                    path: path.clone(),
                    sha256: b.as_deref().map(sha256_hex),
                })
                .collect(),
            endorses: None,
        };
        let signed = Signed::sign(manifest, signer)?;
        let gpgsig = |buf: &[u8]| -> Result<String> {
            signer
                .sign("git", buf)?
                .to_pem(ssh_key::LineEnding::LF)
                .map_err(|e| CoreError::Crypto(e.to_string()))
        };
        repo.commit_merge(theirs, files, &embed(summary, &signed), Some(&gpgsig))
    }

    /// The signed manifest of an endorse of `u` on top of HEAD (M3-R8): U's changed paths with
    /// their sha256 against U's first parent (None: deleted). Signed, not committed.
    pub(crate) fn endorse_manifest(
        &self,
        u: &ChangeId,
        signer: &dyn Signer,
        summary: &str,
    ) -> Result<Signed> {
        let repo = self.repo.as_deref().ok_or(CoreError::ReadOnlyVault)?;
        let head = repo
            .head()?
            .ok_or_else(|| CoreError::Conflict("nothing to endorse on".into()))?;
        let up = repo.parents(u)?.into_iter().next();
        let mut files = vec![];
        for path in repo.changed_paths(up.as_ref(), u)? {
            let sha256 = repo.read_at(u, &path)?.map(|b| sha256_hex(&b));
            files.push(FileHash { path, sha256 });
        }
        let manifest = Manifest {
            format: 1,
            kind: Kind::Endorse,
            vault: self.meta.id,
            person: signer.person(),
            device: signer.device(),
            time: now(),
            summary: summary.replace(['\n', '\r'], " "),
            parents: vec![head.0],
            files,
            endorses: Some(u.0.clone()),
        };
        Signed::sign(manifest, signer)
    }

    /// Commit `signed` (from [`Self::endorse_manifest`]) as the empty endorse change on HEAD.
    pub(crate) fn commit_endorse(
        &mut self,
        signed: &Signed,
        signer: &dyn Signer,
    ) -> Result<ChangeId> {
        self.guard.writable()?;
        let repo = self.repo.as_deref_mut().ok_or(CoreError::ReadOnlyVault)?;
        if repo.head()?.map(|h| h.0).as_ref() != signed.manifest.parents.first() {
            return Err(CoreError::Conflict("the vault changed meanwhile".into()));
        }
        let gpgsig = |buf: &[u8]| -> Result<String> {
            signer
                .sign("git", buf)?
                .to_pem(ssh_key::LineEnding::LF)
                .map_err(|e| CoreError::Crypto(e.to_string()))
        };
        repo.commit_empty(&embed(&signed.manifest.summary, signed), Some(&gpgsig))
    }

    /// Write (`Some`) or delete several vault files as one normal change, then reload. A sealed
    /// file among them has unknown recipients, so the reseal pass seals it for today's readers.
    pub(crate) fn put_files(
        &mut self,
        files: &BTreeMap<String, Option<Vec<u8>>>,
        summary: &str,
    ) -> Result<ChangeId> {
        self.guard.writable()?;
        let mut paths = vec![];
        for (rel, bytes) in files {
            let path = PathBuf::from(rel);
            let r = match bytes {
                Some(b) => self.guard.write(&path, b),
                None => self.guard.remove(&path),
            };
            if let Err(e) = r {
                return Err(self.undone(&paths, e));
            }
            paths.push(path);
        }
        let n = paths.len();
        let more = match self.reseal_for(&paths) {
            Ok(m) => m,
            Err(e) => {
                return Err(self.undone(&paths, e));
            }
        };
        paths.extend(more.iter().cloned());
        let id = self.record(Kind::Change, &paths, None, summary);
        if id.is_err() {
            self.undo_resealed(&more, &paths[..n]);
        }
        self.sealed.clear();
        let id = id?;
        self.reload()?;
        Ok(id)
    }

    /// The first of `files` peers would refuse this device writing (M3-R7), judged as the verifier
    /// judges a change: under the policy at HEAD (not the working tree), from HEAD to HEAD with
    /// `files` in place, skipping a file whose bytes are HEAD's. A device the policy doesn't know
    /// may write nothing. None when every file may be written, or nothing is signed here.
    pub(crate) fn refused_write(
        &self,
        files: &BTreeMap<String, Option<Vec<u8>>>,
    ) -> Result<Option<String>> {
        let (Some(signer), Some(repo)) = (&self.signer, self.repo.as_deref()) else {
            return Ok(None);
        };
        let Some(head) = repo.head()? else {
            return Ok(None);
        };
        let policy = crate::sync::policy_at(repo, &head)?;
        let changed = files
            .iter()
            .filter(|(p, b)| repo.read_at(&head, p).ok().as_ref() != Some(*b))
            .map(|(p, _)| p);
        let Some((member, device)) = policy.device_by_key(&signer.public_key()) else {
            return Ok(changed.into_iter().next().cloned());
        };
        let before = (repo as &dyn VaultStore, &head);
        let after = WithFiles {
            base: (repo as &dyn VaultStore, &head),
            files,
        };
        let history = std::cell::OnceCell::new();
        let retired = |age: &str| -> Result<bool> {
            if history.get().is_none() {
                let _ = history.set(crate::policy::ages_in_history(repo, &head)?);
            }
            Ok(history.get().is_some_and(|h| h.contains(age)))
        };
        for path in changed {
            if !crate::policy::may_write(&policy, member, device, path, &before, &after, &retired)?
            {
                return Ok(Some(path.clone()));
            }
        }
        Ok(None)
    }

    /// A team vault (made by `create_team` or opened by `open_clone`, marked device-locally):
    /// its writability follows this device's membership. Personal vaults never do.
    pub fn is_team(&self) -> bool {
        self.team
    }

    /// Follow the new trusted head before it is applied: `newer` (its `vault.toml` has a newer
    /// major format) makes any vault read-only; a team vault is also writable only while `policy`
    /// (the head's) lists `signer`'s device and has no folder access
    /// ([`Vault::folder_access`]). A personal vault's membership is never consulted.
    pub(crate) fn follow_head(&mut self, policy: &Policy, signer: &dyn Signer, newer: bool) {
        let newer = newer || self.newer_format();
        self.trusted = Some(policy.clone());
        if self.team {
            let folder_access = policy.folder_access && self.head_folder_access();
            self.guard.read_only = newer || folder_access || !is_member(policy, signer);
        } else if newer {
            self.guard.read_only = true;
        }
    }

    /// A team vault made by a test build with folder access (per-folder roles, readers or the
    /// admin-only rule), in the working tree or at this device's committed HEAD while the trusted
    /// head (when there is one) has it too: it opens read-only, with [`FOLDER_ACCESS_VAULT`] as
    /// the reason, until an admin makes it standard ([`Vault::make_standard`]). The trusted head's
    /// word stops counting only once a committed change here dropped the old files: the admin's
    /// own conversion on its way out, which peers judge before taking it. A file merely missing
    /// from the working tree (a crash, a hand deletion) changes nothing. Personal vaults: false.
    pub fn folder_access(&self) -> bool {
        self.team
            && (self.policy.folder_access
                || (self.head_folder_access()
                    && self.trusted.as_ref().is_none_or(|t| t.folder_access)))
    }

    /// Folder access as this device's committed HEAD has it; true when it can't be read (fail
    /// closed), the working tree's when there is no history.
    fn head_folder_access(&self) -> bool {
        let Some(repo) = self.repo.as_deref() else {
            return self.policy.folder_access;
        };
        let at = |h: &ChangeId| Policy::folder_access_in(&(repo as &dyn VaultStore, h));
        match repo.head() {
            Ok(Some(h)) => at(&h).unwrap_or(true),
            Ok(None) => self.policy.folder_access,
            Err(_) => true,
        }
    }

    /// Written by a newer major format than this build supports (always read-only).
    pub fn newer_format(&self) -> bool {
        newer_major(&self.meta.format_version)
    }

    /// Members as of the working tree; files that did not load are in `load_errors`.
    pub fn policy(&self) -> &Policy {
        &self.policy
    }

    /// The policy member changes are judged by: the trusted head's, else the working tree's ([`Vault::check_admin`]).
    pub fn admin_policy(&self) -> &Policy {
        self.trusted.as_ref().unwrap_or(&self.policy)
    }

    /// Re-read members and access from the working tree. Never fails: a problem becomes a load
    /// error, replacing the previous policy load's errors.
    fn refresh_policy(&mut self) {
        let mine = |e: &LoadError| {
            e.path == Path::new(ACCESS_FILE)
                || e.path == Path::new(RULES_FILE)
                || e.path.parent() == Some(Path::new(MEMBERS_DIR))
        };
        self.errors.retain(|e| !mine(e));
        match Policy::load(self) {
            Ok(mut p) => {
                self.errors.append(&mut p.errors);
                self.policy = p;
            }
            Err(e) => {
                self.policy = Policy::default();
                self.errors.push(LoadError {
                    path: PathBuf::from(ACCESS_FILE),
                    reason: format!("could not read members and access: {e}"),
                });
            }
        }
    }

    /// The team vaults listed in [`TEAM_LIST_FILE`]; empty when there is none.
    pub fn team_list(&self) -> Result<Vec<TeamListing>> {
        let rel = Path::new(TEAM_LIST_FILE);
        if !self.guard.occupied(rel) {
            return Ok(vec![]);
        }
        let text = String::from_utf8(self.guard.read(rel)?)
            .map_err(|_| CoreError::Parse(format!("{TEAM_LIST_FILE} is not UTF-8")))?;
        Ok(toml::from_str::<TeamList>(&text)?.vaults)
    }

    /// Replace [`TEAM_LIST_FILE`] with `list` and commit it (joins an open batch).
    pub fn put_team_list(&mut self, list: &[TeamListing]) -> Result<Vec<PathBuf>> {
        self.guard.writable()?;
        let rel = PathBuf::from(TEAM_LIST_FILE);
        let body = toml::to_string(&TeamList {
            vaults: list.to_vec(),
        })
        .map_err(|e| CoreError::Parse(e.to_string()))?;
        self.guard.write(&rel, body)?;
        self.commit(
            "vaults",
            "update",
            vec![rel],
            Some("team vault list".into()),
        )
    }

    /// The sealed secrets named as team vault `vault`'s access token, oldest id first: one once
    /// settled, two or more while the person hasn't chosen.
    pub fn tokens_of(&self, vault: &EntityId) -> Result<Vec<EntityId>> {
        let dir = self.guard.root.join(TOKEN_DIR).join(vault.to_string());
        let rd = match std::fs::read_dir(&dir) {
            Ok(rd) => rd,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(vec![]),
            Err(e) => return Err(e.into()),
        };
        let mut out = vec![];
        // A name pointing at a secret a host, key or identity uses is never a token: it would be sent to a server
        // as a password (defence in depth; secrets carry no kind, but a token is named by nothing in the tree).
        let readers = crate::policy::Readers::new(&self.policy, self)?;
        for e in rd {
            let name = e?.file_name().to_string_lossy().into_owned();
            if let Some(id) = name
                .strip_suffix(".toml")
                .and_then(|n| n.parse::<EntityId>().ok())
            {
                if !readers.in_use(id) {
                    out.push(id);
                }
            }
        }
        out.sort();
        Ok(out)
    }

    /// The one token named for `vault`; None when there is none or the person hasn't chosen.
    pub fn token_of(&self, vault: &EntityId) -> Result<Option<EntityId>> {
        let all = self.tokens_of(vault)?;
        Ok(match all.as_slice() {
            [one] => Some(*one),
            _ => None,
        })
    }

    /// Name `secret` as `vault`'s token beside any already named (a device moving its own over),
    /// and commit it (joins an open batch). Nothing is written when it is already named.
    pub fn add_token_of(&mut self, vault: &EntityId, secret: &EntityId) -> Result<Vec<PathBuf>> {
        if self.tokens_of(vault)?.contains(secret) {
            return Ok(vec![]);
        }
        self.guard.writable()?;
        let rel = Path::new(TOKEN_DIR)
            .join(vault.to_string())
            .join(format!("{secret}.toml"));
        self.guard.write(&rel, String::new())?;
        self.commit(
            "vaults",
            "update",
            vec![rel],
            Some("team vault token".into()),
        )
    }

    /// Make `secret` the only token named for `vault` (None: no token), and commit it (joins an
    /// open batch). The secrets themselves are the caller's to keep or delete.
    pub fn set_token_of(
        &mut self,
        vault: &EntityId,
        secret: Option<&EntityId>,
    ) -> Result<Vec<PathBuf>> {
        self.set_tokens_of(vault, secret.map(std::slice::from_ref).unwrap_or_default())
    }

    /// Make exactly `secrets` the tokens named for `vault` (an undo puts back the set it found),
    /// and commit it (joins an open batch).
    pub fn set_tokens_of(
        &mut self,
        vault: &EntityId,
        secrets: &[EntityId],
    ) -> Result<Vec<PathBuf>> {
        let dir = Path::new(TOKEN_DIR).join(vault.to_string());
        let on_disk: Vec<EntityId> = match std::fs::read_dir(self.guard.root.join(&dir)) {
            Ok(rd) => rd
                .filter_map(|e| e.ok())
                .filter_map(|e| {
                    e.file_name()
                        .to_string_lossy()
                        .strip_suffix(".toml")
                        .and_then(|n| n.parse().ok())
                })
                .collect(),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => vec![],
            Err(e) => return Err(e.into()),
        };
        let mut paths = vec![];
        for t in on_disk.iter().filter(|t| !secrets.contains(t)) {
            self.guard.writable()?;
            let rel = dir.join(format!("{t}.toml"));
            self.guard.remove(&rel)?;
            paths.extend(self.commit(
                "vaults",
                "update",
                vec![rel],
                Some("team vault token".into()),
            )?);
        }
        for s in secrets.iter().filter(|s| !on_disk.contains(s)) {
            self.guard.writable()?;
            let rel = dir.join(format!("{s}.toml"));
            self.guard.write(&rel, String::new())?;
            paths.extend(self.commit(
                "vaults",
                "update",
                vec![rel],
                Some("team vault token".into()),
            )?);
        }
        Ok(paths)
    }

    /// Every token note of `vault`: (token, revoked device, the device's name).
    fn token_note_files(&self, vault: &EntityId) -> Result<Vec<(EntityId, EntityId, String)>> {
        let dir = Path::new(TOKEN_NOTE_DIR).join(vault.to_string());
        let mut out = vec![];
        for secret in ids_in(&self.guard.root.join(&dir), "")? {
            let sdir = dir.join(secret.to_string());
            for device in ids_in(&self.guard.root.join(&sdir), ".toml")? {
                let rel = sdir.join(format!("{device}.toml"));
                let name = String::from_utf8(self.guard.read(&rel)?)
                    .ok()
                    .and_then(|t| toml::from_str::<TokenNote>(&t).ok())
                    .map(|n| n.device)
                    .unwrap_or_default();
                out.push((secret, device, name));
            }
        }
        Ok(out)
    }

    /// The revoked devices that could open a token still named as `vault`'s, by name, sorted and
    /// once each. A note lapses when its own token is no longer named (replaced on any device).
    pub fn token_notes(&self, vault: &EntityId) -> Result<Vec<String>> {
        let notes = self.token_note_files(vault)?;
        // No notes (the usual case): the token names, which index the whole vault, are not read.
        if notes.is_empty() {
            return Ok(vec![]);
        }
        let named = self.tokens_of(vault)?;
        let mut out: Vec<String> = notes
            .into_iter()
            .filter(|(s, _, n)| named.contains(s) && !n.is_empty())
            .map(|(_, _, n)| n)
            .collect();
        out.sort();
        out.dedup();
        Ok(out)
    }

    /// Note that `device` (`name`), now revoked, could open `secret`, a token of `vault`, and commit
    /// it (joins an open batch). Nothing is written when the note is already there.
    pub fn put_token_note(
        &mut self,
        vault: &EntityId,
        secret: &EntityId,
        device: &EntityId,
        name: &str,
    ) -> Result<Vec<PathBuf>> {
        let rel = Path::new(TOKEN_NOTE_DIR)
            .join(vault.to_string())
            .join(secret.to_string())
            .join(format!("{device}.toml"));
        let body = toml::to_string(&TokenNote {
            device: name.to_owned(),
        })
        .map_err(|e| CoreError::Parse(e.to_string()))?;
        if self.guard.occupied(&rel) && self.guard.read(&rel)? == body.as_bytes() {
            return Ok(vec![]);
        }
        self.guard.writable()?;
        self.guard.write(&rel, body)?;
        self.commit(
            "vaults",
            "update",
            vec![rel],
            Some("team vault token".into()),
        )
    }

    /// Drop `vault`'s token notes whose token is no longer named (it was replaced), and commit it
    /// (joins an open batch). A note on a token still named stays, whoever replaced another.
    pub fn tidy_token_notes(&mut self, vault: &EntityId) -> Result<Vec<PathBuf>> {
        let notes = self.token_note_files(vault)?;
        if notes.is_empty() {
            return Ok(vec![]);
        }
        let named = self.tokens_of(vault)?;
        let dir = Path::new(TOKEN_NOTE_DIR).join(vault.to_string());
        let mut paths = vec![];
        for (secret, device, _) in notes.into_iter().filter(|n| !named.contains(&n.0)) {
            self.guard.writable()?;
            let rel = dir.join(secret.to_string()).join(format!("{device}.toml"));
            self.guard.remove(&rel)?;
            paths.extend(self.commit(
                "vaults",
                "update",
                vec![rel],
                Some("team vault token".into()),
            )?);
        }
        Ok(paths)
    }

    /// Team vault `vault`'s admins as recorded in [`TEAM_ADMINS_DIR`]; None when there is no
    /// record (added on a build that predates it).
    pub fn team_admins(&self, vault: EntityId) -> Result<Option<TeamAdmins>> {
        let rel = team_admins_dir(vault).join("admins.toml");
        if !self.guard.occupied(&rel) {
            return Ok(None);
        }
        let text = String::from_utf8(self.guard.read(&rel)?)
            .map_err(|_| CoreError::Parse(format!("{} is not UTF-8", rel.display())))?;
        Ok(Some(toml::from_str(&text)?))
    }

    /// The device files under `<vault id>/added-on`, by device id (vault-relative paths).
    fn added_on_files(&self, vault: EntityId) -> Vec<PathBuf> {
        let dir = team_admins_dir(vault).join("added-on");
        let mut out: Vec<PathBuf> = fs::read_dir(self.guard.root.join(&dir))
            .map(|rd| {
                rd.flatten()
                    .map(|e| e.file_name().to_string_lossy().into_owned())
                    .filter(|n| n.ends_with(".toml") && !n.starts_with('.'))
                    .map(|n| dir.join(n))
                    .collect()
            })
            .unwrap_or_default();
        out.sort();
        out
    }

    /// The device files of vault `vault`'s record, by device id; unreadable ones as None.
    fn added_on(&self, vault: EntityId) -> Vec<Option<AddedOn>> {
        self.added_on_files(vault)
            .iter()
            .map(|rel| {
                let b = self.guard.read(rel).ok()?;
                toml::from_str(std::str::from_utf8(&b).ok()?).ok()
            })
            .collect()
    }

    /// The name of a device that recorded vault `vault`'s admins: the lowest device id's, so
    /// every device shows the same one. None when none can be read.
    pub fn team_admins_added_on(&self, vault: EntityId) -> Option<String> {
        self.added_on(vault)
            .into_iter()
            .flatten()
            .next()
            .map(|a| a.name)
    }

    /// The trusted heads the devices recorded vault `vault`'s admins at, by device id. A device
    /// file that names no head (an earlier build) says nothing about the history and is left
    /// out. None when a device file can't be read: a caller that relies on them can't.
    pub fn team_admins_heads(&self, vault: EntityId) -> Option<Vec<String>> {
        self.added_on(vault)
            .into_iter()
            .filter_map(|a| match a {
                None => Some(None),
                Some(a) => a.head.map(Some),
            })
            .collect()
    }

    /// The trusted head device `device` recorded vault `vault`'s admins at; None when its file
    /// is missing, unreadable or names none.
    pub fn team_admins_head(&self, vault: EntityId, device: EntityId) -> Option<String> {
        let rel = team_admins_dir(vault)
            .join("added-on")
            .join(format!("{device}.toml"));
        let b = self.guard.read(&rel).ok()?;
        let a: AddedOn = toml::from_str(std::str::from_utf8(&b).ok()?).ok()?;
        a.head
    }

    /// Record vault `vault`'s anchor and admins (sorted here), and, with `device` (id, name,
    /// trusted head), that this device recorded them at that head; commit it (joins an open
    /// batch). Either may be left out.
    pub fn put_team_admins(
        &mut self,
        vault: EntityId,
        record: Option<(&str, &[String])>,
        device: Option<(EntityId, &str, &str)>,
    ) -> Result<Vec<PathBuf>> {
        self.guard.writable()?;
        let dir = team_admins_dir(vault);
        let mut paths = vec![];
        if let Some((anchor, admins)) = record {
            let mut sorted = admins.to_vec();
            sorted.sort();
            sorted.dedup();
            let rel = dir.join("admins.toml");
            let body = toml::to_string(&TeamAdmins {
                anchor: Some(anchor.to_owned()),
                admins: sorted,
            })
            .map_err(|e| CoreError::Parse(e.to_string()))?;
            self.guard.write(&rel, body)?;
            paths.push(rel);
        }
        if let Some((id, name, head)) = device {
            let rel = dir.join("added-on").join(format!("{id}.toml"));
            let body = toml::to_string(&AddedOn {
                name: name.to_owned(),
                head: Some(head.to_owned()),
            })
            .map_err(|e| CoreError::Parse(e.to_string()))?;
            self.guard.write(&rel, body)?;
            paths.push(rel);
        }
        if paths.is_empty() {
            return Ok(vec![]);
        }
        self.commit("vaults", "update", paths, Some("team vault admins".into()))
    }

    /// Restore vault `vault`'s record exactly as `was` held it (an undo), or remove it.
    pub fn restore_team_admins(
        &mut self,
        vault: EntityId,
        was: Option<TeamAdmins>,
    ) -> Result<Vec<PathBuf>> {
        self.guard.writable()?;
        let Some(was) = was else {
            return self.remove_team_admins(vault);
        };
        let rel = team_admins_dir(vault).join("admins.toml");
        let body = toml::to_string(&was).map_err(|e| CoreError::Parse(e.to_string()))?;
        self.guard.write(&rel, body)?;
        self.commit(
            "vaults",
            "update",
            vec![rel],
            Some("team vault admins".into()),
        )
    }

    /// Remove vault `vault`'s admin record and every device file, and commit it (joins an open
    /// batch). Nothing to remove: no commit.
    pub fn remove_team_admins(&mut self, vault: EntityId) -> Result<Vec<PathBuf>> {
        self.guard.writable()?;
        let mut paths = self.added_on_files(vault);
        let rel = team_admins_dir(vault).join("admins.toml");
        if self.guard.occupied(&rel) {
            paths.push(rel);
        }
        if paths.is_empty() {
            return Ok(vec![]);
        }
        for p in &paths {
            self.guard.remove(p)?;
        }
        self.commit("vaults", "update", paths, Some("team vault admins".into()))
    }

    /// Rename the vault (its `vault.toml` name) and commit it. In a team vault only an admin's
    /// change to `.hopkeel/` verifies, so the caller checks the role first.
    pub fn rename(&mut self, name: &str) -> Result<Vec<PathBuf>> {
        self.guard.writable()?;
        let name = name.trim();
        if name.is_empty() || name.chars().count() > 100 || name.chars().any(char::is_control) {
            return Err(CoreError::InvalidInput(
                "a vault name is 1 to 100 characters, with no control characters".into(),
            ));
        }
        let meta = Meta {
            name: name.to_owned(),
            ..self.meta.clone()
        };
        let rel = PathBuf::from(META_FILE);
        let body = toml::to_string(&meta).map_err(|e| CoreError::Parse(e.to_string()))?;
        self.guard.write(&rel, body)?;
        self.meta = meta;
        self.commit("vault", "rename", vec![rel], Some(name.to_owned()))
    }

    /// Write `.hopkeel/members/<slug>.toml` and commit it.
    pub fn put_members(&mut self, m: &Member) -> Result<Vec<PathBuf>> {
        self.guard.writable()?;
        self.refuse_if_waiting()?;
        validate_segment(&m.slug)?;
        let rel = PathBuf::from(MEMBERS_DIR).join(format!("{}.toml", m.slug));
        let verb = if self.guard.occupied(&rel) {
            "update"
        } else {
            "add"
        };
        self.guard.write(&rel, m.to_toml()?)?;
        self.refresh_policy();
        self.commit("member", verb, vec![rel], Some(m.slug.clone()))
    }

    /// Security changes (members, access, rules) never wait to be sent, so one made behind a
    /// waiting change would sit unsent while the UI says it is done: refused (`WaitingToSend`)
    /// while any change of this device waits (owner R2). Personal vaults never wait.
    fn refuse_if_waiting(&self) -> Result<()> {
        let (Some(s), Some(repo), true) = (&self.signer, self.repo.as_deref(), self.team) else {
            return Ok(());
        };
        // The same scope as Ready to send: one count, one list.
        let scope = crate::sync::outbox::Scope {
            team: true,
            hold_all: self.hold_all,
            trusted: self.trusted_head.as_ref(),
        };
        crate::sync::outbox::refuse_if_waiting(repo, &**s, scope)
    }

    /// Send-review (owner R2): with `on`, every change this device makes in this team vault waits
    /// to be sent ("Ask before sending changes", device-local); changes that add or change a
    /// secret always wait. Personal vaults never wait.
    pub fn set_hold_all(&mut self, on: bool) {
        self.hold_all = on;
    }

    /// See [`Vault::set_hold_all`].
    pub fn hold_all(&self) -> bool {
        self.hold_all
    }

    /// The trusted head this device just settled on (see the `trusted_head` field): the engine
    /// sets it each round; whoever else moves or saves the trust state sets it too.
    pub fn note_trusted_head(&mut self, h: Option<&ChangeId>) {
        self.trusted_head = h.cloned();
    }

    /// The policy a new secret is sealed under (see `reseal::sealing_policy`).
    pub(crate) fn policy_for_sealing(&self) -> Policy {
        self.sealing_policy().into_owned()
    }

    /// Remove `person` from the vault: their members file, as one change (re-sealing what they
    /// could read, §6.4). History keeps every version they could read; see
    /// `policy::rotation_list`. The caller checks the role (Task 14).
    pub fn remove_member(&mut self, person: EntityId) -> Result<Vec<PathBuf>> {
        self.guard.writable()?;
        self.refuse_if_waiting()?;
        let slug = self
            .policy
            .member(person)
            .map(|m| m.slug.clone())
            .ok_or_else(|| CoreError::NotFound(format!("member {person}")))?;
        self.batch(
            |_| format!("member: remove {slug}"),
            |v| {
                let rel = PathBuf::from(MEMBERS_DIR).join(format!("{slug}.toml"));
                v.guard.remove(&rel)?;
                v.refresh_policy();
                v.commit("member", "remove", vec![rel], None)
            },
        )
    }

    pub fn id(&self) -> EntityId {
        self.meta.id
    }
    pub fn name(&self) -> &str {
        &self.meta.name
    }
    /// The `format_version` its `vault.toml` names.
    pub fn format_version(&self) -> &str {
        &self.meta.format_version
    }
    pub fn read_only(&self) -> bool {
        self.guard.read_only
    }
    /// The history store; None only for a read-only vault that has no repo.
    /// The working-tree file of host, identity or key `id`: vault-relative, `/`-separated.
    pub fn entity_file(&self, id: EntityId) -> Option<String> {
        self.hosts
            .path_of(id)
            .or_else(|| self.identities.path_of(id))
            .or_else(|| self.keys.path_of(id))
            .map(|p| p.to_string_lossy().replace('\\', "/"))
    }

    pub fn store(&self) -> Option<&dyn VaultStore> {
        self.repo.as_deref().map(|r| r as &dyn VaultStore)
    }
    /// Whether any entity here has `id`.
    pub fn holds(&self, id: EntityId) -> bool {
        self.hosts.get(id).is_some()
            || self.identities.get(id).is_some()
            || self.keys.get(id).is_some()
            || self.snippets.get(id).is_some()
            || self.tunnels.get(id).is_some()
            || self.known_hosts.get(id).is_some()
            || self.views.get(id).is_some()
    }

    /// Every entity id loaded here, of every kind.
    pub fn entity_ids(&self) -> Vec<EntityId> {
        self.all_ids()
    }

    fn all_ids(&self) -> Vec<EntityId> {
        flat(&self.hosts)
            .map(|e| e.id)
            .chain(flat(&self.identities).map(|e| e.id))
            .chain(flat(&self.keys).map(|e| e.id))
            .chain(flat(&self.snippets).map(|e| e.id))
            .chain(flat(&self.tunnels).map(|e| e.id))
            .chain(flat(&self.known_hosts).map(|e| e.id))
            .chain(flat(&self.views).map(|e| e.id))
            .collect()
    }

    /// M3-R12: unloads every entity whose id an `earlier`-opened vault already holds, listing each in
    /// `load_errors`. The file stays on disk; the earlier vault's entity is never shadowed. The taken
    /// ids are kept, so `reload` applies the refusal again.
    pub fn refuse_taken_ids(&mut self, earlier: &[&Vault]) {
        for v in earlier {
            for id in v.all_ids() {
                self.taken
                    .entry(id)
                    .or_insert_with(|| format!("{} ({})", v.name(), v.id()));
            }
        }
        self.apply_taken();
    }

    /// M3-R12 after any change to any vault: the taken ids become exactly those `earlier` holds
    /// now. An id no longer taken (its entity was deleted there) is re-read from disk, so it loads
    /// here again; a newly taken one, or one a write here just added, is unloaded as by
    /// [`Vault::refuse_taken_ids`]. Nothing is read from disk unless a refusal is lifted.
    pub fn retake_ids(&mut self, earlier: &[&Vault]) -> Result<()> {
        self.retake_ids_with(earlier, &BTreeMap::new())
    }

    /// [`Vault::retake_ids`], with `held` (id → "<name> (<vault id>)") also taken: the ids of an
    /// earlier vault that is briefly out of the set (a sync's network round).
    pub fn retake_ids_with(
        &mut self,
        earlier: &[&Vault],
        held: &BTreeMap<EntityId, String>,
    ) -> Result<()> {
        let mut taken = held.clone();
        for v in earlier {
            for id in v.all_ids() {
                taken
                    .entry(id)
                    .or_insert_with(|| format!("{} ({})", v.name(), v.id()));
            }
        }
        if taken == self.taken {
            if self.all_ids().iter().any(|i| taken.contains_key(i)) {
                self.apply_taken();
            }
            return Ok(());
        }
        let lifted = self.taken.keys().any(|k| !taken.contains_key(k));
        self.taken = taken;
        if lifted {
            self.reload()
        } else {
            self.apply_taken();
            Ok(())
        }
    }

    fn apply_taken(&mut self) {
        let taken = &self.taken;
        let errs = &mut self.errors;
        refuse_in(&mut self.hosts, taken, errs);
        refuse_in(&mut self.identities, taken, errs);
        refuse_in(&mut self.keys, taken, errs);
        refuse_in(&mut self.snippets, taken, errs);
        refuse_in(&mut self.tunnels, taken, errs);
        refuse_in(&mut self.known_hosts, taken, errs);
        refuse_in(&mut self.views, taken, errs);
        self.check_refs();
    }

    /// M3-R12: a reference (identity, key, jump host, snippet, host, secret) that does not resolve in
    /// this vault is a load error, whether it points into another vault or nowhere. Replaces the
    /// previous such errors, so it can run again after every change to what is loaded.
    fn check_refs(&mut self) {
        self.errors.retain(|e| !is_ref_error(e));
        let secret = |id: EntityId| {
            self.guard
                .occupied(&PathBuf::from(SECRETS_DIR).join(format!("{id}.age")))
        };
        let mut out: Vec<LoadError> = vec![];
        // What hosts and folder settings share.
        let shared = |out: &mut Vec<LoadError>, path: &Path, label: &str, r: SharedRefs<'_>| {
            let mut bad = |kind: &str, id: EntityId| {
                out.push(dangling(path.to_path_buf(), label, kind, id));
            };
            if let Some(i) = r.identity.filter(|i| self.identities.get(*i).is_none()) {
                bad("identity", i);
            }
            for j in r
                .jump
                .iter()
                .flatten()
                .filter(|j| self.hosts.get(**j).is_none())
            {
                bad("jump host", *j);
            }
            if let Some(n) = r.snippet.filter(|n| self.snippets.get(*n).is_none()) {
                bad("snippet", n);
            }
            for sid in r
                .env
                .into_iter()
                .flatten()
                .filter_map(|(_, v)| v.sealed_id())
            {
                if !secret(sid) {
                    bad("secret", sid);
                }
            }
            if let Some(p) = r
                .proxy
                .as_ref()
                .and_then(|p| p.password)
                .filter(|p| !secret(*p))
            {
                bad("secret", p);
            }
            if let Some(t) = r.totp.as_ref().filter(|t| !secret(t.secret)) {
                bad("secret", t.secret);
            }
        };
        for (f, h) in &self.hosts.items {
            let r = SharedRefs {
                identity: h.identity,
                jump: &h.jump,
                snippet: h.startup_snippet,
                env: Some(&h.env),
                proxy: &h.proxy,
                totp: &h.totp,
            };
            shared(&mut out, &self.hosts.rel(f, h.slug()), &h.label, r);
        }
        for (f, s) in &self.folders {
            let r = SharedRefs {
                identity: s.identity,
                jump: &s.jump,
                snippet: s.startup_snippet,
                env: s.env.as_ref(),
                proxy: &s.proxy,
                totp: &s.totp,
            };
            shared(&mut out, &folder_settings_file(f), &folder_label(f), r);
        }
        let root = FolderPath::root();
        for (_, i) in &self.identities.items {
            let path = self.identities.rel(&root, i.slug());
            match &i.auth {
                AuthMethod::Key { key } if self.keys.get(*key).is_none() => {
                    out.push(dangling(path.clone(), &i.label, "key", *key));
                }
                AuthMethod::Password { secret: s } if !secret(*s) => {
                    out.push(dangling(path.clone(), &i.label, "secret", *s));
                }
                _ => {}
            }
            if let Some(t) = i.totp.as_ref().filter(|t| !secret(t.secret)) {
                out.push(dangling(path, &i.label, "secret", t.secret));
            }
        }
        for (_, k) in &self.keys.items {
            let path = self.keys.rel(&root, k.slug());
            for s in std::iter::once(k.secret).chain(k.passphrase) {
                if !secret(s) {
                    out.push(dangling(path.clone(), &k.label, "secret", s));
                }
            }
        }
        for (_, t) in &self.tunnels.items {
            if let Some(h) = t.host.filter(|h| self.hosts.get(*h).is_none()) {
                out.push(dangling(
                    self.tunnels.rel(&root, t.slug()),
                    &t.label,
                    "host",
                    h,
                ));
            }
        }
        self.errors.append(&mut out);
    }

    pub fn load_errors(&self) -> &[LoadError] {
        &self.errors
    }

    pub fn hosts(&self) -> impl Iterator<Item = (&FolderPath, &Host)> {
        self.hosts.items.iter().map(|(f, h)| (f, h))
    }
    pub fn host(&self, id: EntityId) -> Option<&Host> {
        self.hosts.get(id)
    }
    pub(super) fn host_folder(&self, id: EntityId) -> Option<&FolderPath> {
        self.hosts().find(|(_, h)| h.id == id).map(|(f, _)| f)
    }
    pub fn identities(&self) -> impl Iterator<Item = &Identity> {
        flat(&self.identities)
    }
    pub fn identity(&self, id: EntityId) -> Option<&Identity> {
        self.identities.get(id)
    }
    pub fn keys(&self) -> impl Iterator<Item = &SshKey> {
        flat(&self.keys)
    }
    pub fn key(&self, id: EntityId) -> Option<&SshKey> {
        self.keys.get(id)
    }
    pub fn snippets(&self) -> impl Iterator<Item = &Snippet> {
        flat(&self.snippets)
    }
    pub fn snippet(&self, id: EntityId) -> Option<&Snippet> {
        self.snippets.get(id)
    }
    /// Where snippet `id`'s file is, relative to the vault root.
    #[must_use]
    pub fn snippet_path(&self, id: EntityId) -> Option<PathBuf> {
        self.snippets.path_of(id)
    }
    pub fn tunnels(&self) -> impl Iterator<Item = &Tunnel> {
        flat(&self.tunnels)
    }
    pub fn tunnel(&self, id: EntityId) -> Option<&Tunnel> {
        self.tunnels.get(id)
    }
    /// Tunnels that apply to host `id`: its own (`None`), then those of the folders it sits in,
    /// at any depth (`Some(folder)`). Empty for an unknown host.
    pub fn tunnels_for_host(&self, id: EntityId) -> Vec<(Tunnel, Option<FolderPath>)> {
        let Some(at) = self.host_folder(id) else {
            return vec![];
        };
        let inside = |f: &FolderPath| at.segments().starts_with(f.segments());
        self.tunnels()
            .filter_map(|t| match (&t.host, &t.folder) {
                (Some(h), _) if *h == id => Some((t.clone(), None)),
                (None, Some(f)) if inside(f) => Some((t.clone(), Some(f.clone()))),
                _ => None,
            })
            .collect()
    }
    pub fn known_hosts(&self) -> impl Iterator<Item = &KnownHostEntry> {
        flat(&self.known_hosts)
    }
    pub fn view(&self, id: EntityId) -> Option<&View> {
        self.views.get(id)
    }
    pub fn views(&self) -> impl Iterator<Item = &View> {
        flat(&self.views)
    }
    pub fn folder_settings(&self, f: &FolderPath) -> Option<&FolderSettings> {
        self.folders.get(f)
    }

    /// Commit `paths` as `"<kind>: <verb> <subject>"`; the subject is the last path
    /// minus its kind directory and `.toml` (e.g. `prod/db-1`), or `detail` if given.
    fn commit(
        &mut self,
        kind: &str,
        verb: &str,
        paths: Vec<PathBuf>,
        detail: Option<String>,
    ) -> Result<Vec<PathBuf>> {
        if let Some(b) = &mut self.batch {
            b.extend(paths.iter().cloned());
            return Ok(paths);
        }
        #[expect(
            clippy::expect_used,
            reason = "callers pass the paths a put or delete just wrote, never none"
        )]
        let subject = detail.unwrap_or_else(|| subject(paths.last().expect("a change has a path")));
        let more = match self.reseal_for(&paths) {
            Ok(more) => more,
            Err(e) => {
                return Err(self.undone(&paths, e));
            }
        };
        let mut all = paths.clone();
        all.extend(more.iter().cloned());
        let res = self.record(
            Kind::Change,
            &all,
            None,
            &format!("{kind}: {verb} {subject}"),
        );
        if res.is_err() {
            self.undo_resealed(&more, &paths);
        }
        self.sealed.clear();
        res?;
        Ok(paths)
    }

    /// Commit after a `put`; `old` is the entity's path before it (None if new).
    fn committed(
        &mut self,
        kind: &str,
        old: Option<PathBuf>,
        paths: Vec<PathBuf>,
    ) -> Result<Vec<PathBuf>> {
        #[expect(
            clippy::expect_used,
            reason = "a put always returns the entity's own path"
        )]
        let new = paths.last().expect("a put has a path");
        let (verb, detail) = match &old {
            None => ("add", None),
            Some(o) if o == new => ("update", None),
            Some(o) => {
                let verb = if o.parent() == new.parent() {
                    "rename"
                } else {
                    "move"
                };
                (verb, Some(format!("{} -> {}", subject(o), subject(new))))
            }
        };
        self.commit(kind, verb, paths, detail)
    }

    /// Run `f` with commits deferred, then make one commit of everything it changed, with
    /// the message `message(&result)` returns. If `f` errors nothing is committed and every file
    /// it recorded is put back as HEAD has it (an import refused part way leaves nothing behind,
    /// review M6). A nested call joins the outer batch.
    pub fn batch<T>(
        &mut self,
        message: impl FnOnce(&T) -> String,
        f: impl FnOnce(&mut Vault) -> Result<T>,
    ) -> Result<T> {
        self.guard.writable()?;
        if self.batch.is_some() {
            return f(self);
        }
        self.batch = Some(vec![]);
        // A panic must not leave the batch open, or later mutations would never commit.
        let res = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| f(self)));
        let res = res.unwrap_or_else(|p| {
            self.batch = None;
            std::panic::resume_unwind(p)
        });
        let mut paths = self.batch.take().unwrap_or_default();
        let out = match res {
            Ok(o) => o,
            Err(e) => {
                return Err(self.undone(&paths, e));
            }
        };
        // Who may read each secret is settled only now, with every file of the batch written.
        let more = match self.reseal_for(&paths) {
            Ok(more) => more,
            Err(e) => {
                return Err(self.undone(&paths, e));
            }
        };
        let mine = paths.clone();
        paths.extend(more.iter().cloned());
        let mut seen = std::collections::HashSet::new();
        paths.retain(|p| seen.insert(p.clone()));
        let res = if paths.is_empty() {
            Ok(())
        } else {
            self.record(Kind::Change, &paths, None, &message(&out))
                .map(|_| ())
        };
        if res.is_err() {
            self.undo_resealed(&more, &mine);
        }
        self.sealed.clear();
        res?;
        Ok(out)
    }

    /// Commit `paths` with `summary` (made one line). With a signer the message embeds a signed
    /// manifest listing `files` (default: `paths` hashed from the working tree) and the commit
    /// carries a gpgsig from the same key; without one the commit is plain.
    fn record(
        &mut self,
        kind: Kind,
        paths: &[PathBuf],
        files: Option<Vec<FileHash>>,
        summary: &str,
    ) -> Result<ChangeId> {
        let id = self.record_inner(kind, paths, files, summary)?;
        self.writes += 1;
        Ok(id)
    }

    /// Local commits made through this handle so far: a change to it shows a write happened
    /// (the app syncs after one). Merges a sync makes do not count.
    pub fn writes(&self) -> u64 {
        self.writes
    }

    fn record_inner(
        &mut self,
        kind: Kind,
        paths: &[PathBuf],
        files: Option<Vec<FileHash>>,
        summary: &str,
    ) -> Result<ChangeId> {
        let summary = summary.replace(['\n', '\r'], " ");
        let Some(signer) = self.signer.clone() else {
            return self
                .repo
                .as_mut()
                .ok_or(CoreError::ReadOnlyVault)?
                .commit(paths, &summary, None);
        };
        let files = match files {
            Some(f) => f,
            None => self.changed_files(paths)?,
        };
        let repo = self.repo.as_deref_mut().ok_or(CoreError::ReadOnlyVault)?;
        let manifest = Manifest {
            format: 1,
            kind,
            vault: self.meta.id,
            person: signer.person(),
            device: signer.device(),
            time: now(),
            summary: summary.clone(),
            parents: repo.head()?.into_iter().map(|c| c.0).collect(),
            files,
            endorses: None,
        };
        let signed = Signed::sign(manifest, &*signer)?;
        let gpgsig = |buf: &[u8]| -> Result<String> {
            signer
                .sign("git", buf)?
                .to_pem(ssh_key::LineEnding::LF)
                .map_err(|e| CoreError::Crypto(e.to_string()))
        };
        repo.commit(paths, &embed(&summary, &signed), Some(&gpgsig))
    }

    /// The manifest entries for committing `paths`: `/`-separated, sorted and deduplicated, with
    /// the sha256 of each file's current bytes (None: gone, so the commit deletes it). Only paths
    /// whose content differs from HEAD's are kept, so the list equals the commit's real diff
    /// against its first parent (a same-bytes rewrite, or a file created and removed again
    /// inside a batch, is dropped).
    fn changed_files(&self, paths: &[PathBuf]) -> Result<Vec<FileHash>> {
        let repo = self.repo.as_deref().ok_or(CoreError::ReadOnlyVault)?;
        let head = repo.head()?;
        let mut out = BTreeMap::new();
        for p in paths {
            let path = p.to_string_lossy().replace('\\', "/");
            let sha256 = match self.guard.read(p) {
                Ok(b) => Some(sha256_hex(&b)),
                Err(CoreError::NotFound(_)) => None,
                Err(e) => return Err(e),
            };
            let was = match &head {
                Some(h) => repo.read_at(h, &path)?.map(|b| sha256_hex(&b)),
                None => None,
            };
            if was != sha256 {
                out.insert(path, sha256);
            }
        }
        Ok(out
            .into_iter()
            .map(|(path, sha256)| FileHash { path, sha256 })
            .collect())
    }

    /// The first time a signer opens a vault whose history has no manifest (every M1/M2 vault,
    /// and a new one), make the signed `anchor` change: it writes this person's members file (self
    /// as admin with this device and `recovery`) and lists every committed file with its sha256.
    /// Never makes a second anchor: any manifest anywhere in history, even an unreadable one,
    /// means the vault is already anchored. None when there is no signer or the vault is read-only.
    pub fn anchor_if_needed(
        &mut self,
        recovery: &age::x25519::Recipient,
    ) -> Result<Option<ChangeId>> {
        let Some(signer) = self.signer.clone() else {
            return Ok(None);
        };
        if self.guard.read_only {
            return Ok(None);
        }
        let Some(repo) = self.repo.as_deref() else {
            return Ok(None);
        };
        let mut files = BTreeMap::new();
        if let Some(head) = repo.head()? {
            // Newest first: in an anchored vault HEAD itself almost always has one.
            for c in repo.range(None, &head)?.iter().rev() {
                if extract(&repo.message(c)?).is_some() {
                    return Ok(None);
                }
            }
            // The committed tree, not the working tree: that is what the anchor commit holds.
            for p in repo.list_at(&head)? {
                let bytes = repo.read_at(&head, &p)?;
                files.insert(p, bytes.map(|b| sha256_hex(&b)));
            }
        }
        let rel = PathBuf::from(MEMBERS_DIR).join(format!("{}.toml", signer.person()));
        let body = self_admin_member(&*signer, recovery)?.to_toml()?;
        let prior = match self.guard.read(&rel) {
            Ok(b) => Some(b),
            Err(CoreError::NotFound(_)) => None,
            Err(e) => return Err(e),
        };
        self.guard.write(&rel, &body)?;
        files.insert(
            rel.to_string_lossy().replace('\\', "/"),
            Some(sha256_hex(body.as_bytes())),
        );
        let files = files
            .into_iter()
            .map(|(path, sha256)| FileHash { path, sha256 })
            .collect();
        let res = self.record(
            Kind::Anchor,
            std::slice::from_ref(&rel),
            Some(files),
            "vault: anchor",
        );
        if res.is_err() {
            // Best-effort cleanup: no stray members file outside a commit; the anchor is retried.
            let _ = match prior {
                Some(b) => self.guard.write(&rel, b),
                None => self.guard.remove(&rel),
            };
        }
        self.refresh_policy();
        res.map(Some)
    }

    /// `anchor_if_needed` for a vault being opened, which must never fail to open over it: a
    /// failure is listed in `load_errors` (the UI shows those) and returned for the caller to
    /// log. It is retried at the next open.
    pub fn anchor_or_report(&mut self, recovery: &age::x25519::Recipient) -> Option<CoreError> {
        let e = self.anchor_if_needed(recovery).err()?;
        self.errors.push(LoadError {
            path: PathBuf::from(MEMBERS_DIR),
            reason: format!("could not anchor this vault (retried at next unlock): {e}"),
        });
        Some(e)
    }

    /// Seal `value` into `secrets/<id>.age` to `recipients` (this device and its recovery key)
    /// plus its readers (`policy::readers_of`, this person as creator). The change that commits it
    /// re-seals it to its final readers once whatever references it is written (§6.4).
    pub fn put_secret(
        &mut self,
        value: SecretString,
        recipients: &[age::x25519::Recipient],
    ) -> Result<(EntityId, Vec<PathBuf>)> {
        let id = EntityId::new();
        Ok((id, self.put_secret_as(id, value, recipients)?))
    }

    /// `put_secret` under an id chosen beforehand (a change whose paths are planned first).
    pub(super) fn put_secret_as(
        &mut self,
        id: EntityId,
        value: SecretString,
        recipients: &[age::x25519::Recipient],
    ) -> Result<Vec<PathBuf>> {
        self.guard.writable()?;
        let to = self.new_secret_keys(recipients)?;
        let keys: Vec<age::x25519::Recipient> = to.values().cloned().collect();
        let blob = crate::crypto::secrets::seal(
            &SecretSlice::from(value.expose_secret().as_bytes().to_vec()),
            &keys,
        )?;
        let rel = PathBuf::from(SECRETS_DIR).join(format!("{id}.age"));
        self.guard.write(&rel, blob)?;
        self.sealed.insert(id, to.into_keys().collect());
        self.commit("secret", "add", vec![rel], Some(id.to_string()))
    }

    /// Remove `secrets/<id>.age` (already gone counts as removed). Git history keeps the
    /// old ciphertext, which stays sealed.
    pub fn delete_secret(&mut self, id: EntityId) -> Result<Vec<PathBuf>> {
        self.guard.writable()?;
        let rel = PathBuf::from(SECRETS_DIR).join(format!("{id}.age"));
        self.guard.remove(&rel)?;
        self.commit("secret", "delete", vec![rel], Some(id.to_string()))
    }

    /// A team vault secret not sealed to this device is `NotInVault`, naming the vault and its
    /// other admins (a paired device the vault hasn't added yet): this person is left out, as
    /// they add it from another of their own computers.
    pub fn get_secret(&self, id: EntityId, ks: &crate::crypto::KeyStore) -> Result<SecretString> {
        if !self.team {
            return self.get_secret_with(id, ks.device_identity());
        }
        match crate::crypto::secrets::opened(&self.secret_blob(id)?, ks.device_identity())? {
            Some(plain) => utf8_secret(&plain),
            None => Err(CoreError::NotInVault {
                vault: self.name().to_owned(),
                admins: self
                    .admin_policy()
                    .members
                    .iter()
                    .filter(|m| {
                        m.role == crate::policy::Role::Admin
                            && !m.name.is_empty()
                            && m.id != crate::change::Signer::person(ks)
                    })
                    .map(|m| m.name.clone())
                    .collect(),
            }),
        }
    }

    fn secret_blob(&self, id: EntityId) -> Result<Vec<u8>> {
        self.guard
            .read(&PathBuf::from(SECRETS_DIR).join(format!("{id}.age")))
    }

    /// `get_secret` opened with `identity` (recovery reads the sync token with the recovery key).
    pub fn get_secret_with(
        &self,
        id: EntityId,
        identity: &age::x25519::Identity,
    ) -> Result<SecretString> {
        let plain = crate::crypto::secrets::open(&self.secret_blob(id)?, identity)?;
        utf8_secret(&plain)
    }

    /// Re-seal every `secrets/*.age` to `recipients` as one mutation and one commit.
    /// All files are decrypted and re-sealed in memory first, so a decrypt/seal failure writes
    /// nothing. A later write or commit failure can leave some files resealed (already
    /// written, not rolled back); re-running with the recovery identity (a recipient of
    /// everything) repairs it.
    pub fn reseal_all(
        &mut self,
        identity: &age::x25519::Identity,
        recipients: &[age::x25519::Recipient],
    ) -> Result<Vec<PathBuf>> {
        self.guard.writable()?;
        let dir = PathBuf::from(SECRETS_DIR);
        self.guard.no_symlinks(&dir.join("x"))?;
        let mut sealed = vec![];
        match fs::read_dir(self.guard.root.join(&dir)) {
            Ok(rd) => {
                for e in rd {
                    let name = e?.file_name();
                    let rel = dir.join(&name);
                    if rel.extension().is_some_and(|x| x == "age")
                        && !name.to_string_lossy().starts_with('.')
                    {
                        let plain =
                            crate::crypto::secrets::open(&self.guard.read(&rel)?, identity)?;
                        sealed.push((rel, crate::crypto::secrets::seal(&plain, recipients)?));
                    }
                }
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => return Err(e.into()),
        }
        if sealed.is_empty() {
            return Ok(vec![]);
        }
        sealed.sort();
        let mut paths = vec![];
        for (rel, blob) in sealed {
            self.guard.write(&rel, blob)?;
            paths.push(rel);
        }
        let n = paths.len();
        self.commit("secrets", "reseal", paths, Some(format!("({n})")))
    }

    /// Each segment of `f` that names no folder yet is a new name, so it must pass
    /// `validate_new_segment` and must not differ only in case from a folder that exists; folders
    /// already in the vault keep whatever names they have.
    /// A folder segment written anew in a team vault where this device is not an admin must pass
    /// the team write rule's test (`policy::may_write`: ASCII and `validate_new_segment`), so it
    /// is refused here up front, not left for every other device to reject.
    fn check_team_name(&self, seg: &str) -> Result<()> {
        let plain = seg.is_ascii() && validate_new_segment(seg).is_ok();
        if !self.team || plain {
            return Ok(());
        }
        let admin = self
            .signer
            .as_ref()
            .is_some_and(|s| reseal::is_admin(&self.policy, &**s));
        if admin {
            return Ok(());
        }
        let why = match validate_new_segment(seg) {
            Err(e) => e.to_string(),
            Ok(()) => "the name is not plain ASCII".into(),
        };
        Err(CoreError::InvalidInput(format!(
            "{seg:?}: in a team vault only an admin can write this folder name ({why})"
        )))
    }

    /// `check_team_name` for every folder segment a move, rename or copy of `from` writes anew:
    /// the folders under it, and `from`'s own name unless `own_kept` (a rename replaces it).
    fn check_team_subtree(&self, from: &FolderPath, own_kept: bool) -> Result<()> {
        if !self.team {
            return Ok(());
        }
        let n = from.segments().len();
        let base = if own_kept { n } else { n.saturating_sub(1) };
        let all = self.hosts().map(|(g, _)| g).chain(self.folders.keys());
        for g in all.filter(|g| g.segments().starts_with(from.segments())) {
            for seg in g.segments().iter().skip(base) {
                self.check_team_name(seg)?;
            }
        }
        Ok(())
    }

    pub fn check_new_folder(&self, f: &FolderPath) -> Result<()> {
        let segs = f.segments();
        for i in 0..segs.len() {
            let pre = &segs[..=i];
            let exists = self.hosts().any(|(g, _)| g.segments().starts_with(pre))
                || self.folders.keys().any(|g| g.segments().starts_with(pre));
            if !exists {
                validate_new_segment(&segs[i])?;
                self.check_team_name(&segs[i])?;
                // On a case-insensitive file system `Prod` and `prod` are one folder.
                let p = FolderPath::new(pre.to_vec())?;
                let mut all = self.hosts().map(|(g, _)| g).chain(self.folders.keys());
                if let Some(g) = all.find(|g| under_any_case(g, &p)) {
                    let have = FolderPath::new(g.segments()[..=i].to_vec())?;
                    return Err(CoreError::NameTaken(format!(
                        "{} already exists as {}",
                        folder_label(&p),
                        folder_label(&have)
                    )));
                }
            }
        }
        Ok(())
    }
    pub fn put_host(&mut self, folder: &FolderPath, mut h: Host) -> Result<Vec<PathBuf>> {
        self.check_new_folder(folder)?;
        check_identity_choice(h.identity, h.no_identity)?;
        check_proxy_choice(&h.proxy, h.no_proxy)?;
        none_wins(&mut h.startup_snippet, h.no_startup_snippet);
        let old = self.hosts.path_of(h.id);
        let p = self.hosts.put(&self.guard, folder, h)?;
        self.committed("host", old, p)
    }
    pub fn move_host(&mut self, id: EntityId, folder: &FolderPath) -> Result<Vec<PathBuf>> {
        self.check_new_folder(folder)?;
        let h = self
            .host(id)
            .cloned()
            .ok_or_else(|| CoreError::NotFound(format!("{id:?}")))?;
        let old = self
            .hosts
            .path_of(id)
            .ok_or_else(|| CoreError::NotFound(format!("{id:?}")))?;
        let p = self.hosts.put(&self.guard, folder, h)?;
        let msg = format!("{} -> {}", subject(&old), folder_label(folder));
        self.commit("host", "move", p, Some(msg))
    }
    /// Moves folder `from` (its hosts, nested `_folder.toml` files and folder tunnels) under
    /// `to_parent` as one batch and one commit. Conflict if the target exists, `to_parent` is
    /// inside `from`, or a file under `from` did not load (it would be left behind); not found
    /// if `from` holds no host or settings.
    ///
    /// Two phases: every new file is written first (nothing deleted), then the old files are
    /// removed. A failure in either phase undoes the steps already taken (new files deleted,
    /// removed files restored from memory, rewritten tunnels restored) and returns the error,
    /// leaving the vault as it was. If an undo step itself fails the error says so and lists the
    /// paths left inconsistent, and the in-memory state is reloaded from disk. If only the final
    /// commit fails, the move is done on disk but uncommitted, as for every other mutation.
    pub fn move_folder(
        &mut self,
        from: &FolderPath,
        to_parent: &FolderPath,
    ) -> Result<Vec<PathBuf>> {
        self.guard.writable()?;
        let name = from
            .segments()
            .last()
            .ok_or_else(|| CoreError::Conflict("the top level cannot be moved".into()))?;
        self.check_new_folder(to_parent)?;
        self.check_team_subtree(from, false)?;
        if to_parent.segments().starts_with(from.segments()) {
            return Err(CoreError::Conflict(format!(
                "{} is inside {}",
                folder_label(to_parent),
                folder_label(from)
            )));
        }
        let to = FolderPath::new([to_parent.segments(), std::slice::from_ref(name)].concat())?;
        self.relocate_folder(from, &to, "move")
    }
    /// Renames folder `from` to `name` in its parent, as `move_folder` moves it (one batch, one
    /// commit, undone on failure). Renaming to the same name changes nothing; a name that differs
    /// only in case, or that a sibling has, is a conflict.
    pub fn rename_folder(&mut self, from: &FolderPath, name: &str) -> Result<Vec<PathBuf>> {
        self.guard.writable()?;
        let (_, parent) = from
            .segments()
            .split_last()
            .ok_or_else(|| CoreError::Conflict("the top level cannot be renamed".into()))?;
        let to = FolderPath::new([parent, &[name.to_owned()]].concat())?;
        if &to == from {
            return Ok(vec![]);
        }
        validate_new_segment(name)?;
        self.check_team_name(name)?;
        self.check_team_subtree(from, true)?;
        let old = from.segments().last().map(|n| n.to_lowercase());
        if old != Some(name.to_lowercase()) {
            return self.relocate_folder(from, &to, "rename");
        }
        // Only the case changes (db → DB): on a case-insensitive file system that is one directory, so go
        // through a temporary sibling name, as one commit.
        let tmp = FolderPath::new([parent, &[format!("_rename-{}", EntityId::new())]].concat())?;
        let msg = format!("rename: {} → {}", folder_label(from), folder_label(&to));
        let (from, to) = (from.clone(), to.clone());
        self.batch(
            |_| msg,
            |v| {
                v.relocate_folder(&from, &tmp, "rename")?;
                // A failure here is put back by the batch (both steps' files), so the folder keeps
                // its old name and the error says the rename failed (re-review N5).
                v.relocate_folder(&tmp, &to, "rename")?;
                Ok(v.batch.clone().unwrap_or_default())
            },
        )
    }
    /// Files under `from` that did not load: a move or delete would leave them behind.
    fn refuse_unloaded(&self, from: &FolderPath, verb: &str) -> Result<PathBuf> {
        let dir = folder_settings_file(from)
            .parent()
            .map(Path::to_path_buf)
            .unwrap_or_default();
        let bad: Vec<_> = self
            .errors
            .iter()
            .filter(|e| !is_ref_error(e) && e.path.starts_with(&dir))
            .map(|e| e.path.display().to_string())
            .collect();
        if !bad.is_empty() {
            return Err(CoreError::Conflict(format!(
                "cannot {verb} {}: these files did not load, fix or remove them first: {}",
                folder_label(from),
                bad.join(", ")
            )));
        }
        Ok(dir)
    }
    fn relocate_folder(
        &mut self,
        from: &FolderPath,
        to: &FolderPath,
        verb: &str,
    ) -> Result<Vec<PathBuf>> {
        enum Undo {
            Remove(PathBuf),
            Write(PathBuf, Vec<u8>),
        }
        let under = |f: &FolderPath, base: &FolderPath| f.segments().starts_with(base.segments());
        let to = to.clone();
        let rebase = |f: &FolderPath| {
            FolderPath::new([to.segments(), &f.segments()[from.segments().len()..]].concat())
        };
        let dir = self.refuse_unloaded(from, verb)?;
        // (old file, new file, bytes), sorted by old path so a failure part way is deterministic.
        let mut moves = vec![];
        for (f, h) in self.hosts.items.iter().filter(|(f, _)| under(f, from)) {
            moves.push((
                self.hosts.rel(f, &h.slug),
                self.hosts.rel(&rebase(f)?, &h.slug),
            ));
        }
        for f in self.folders.keys().filter(|f| under(f, from)) {
            moves.push((folder_settings_file(f), folder_settings_file(&rebase(f)?)));
        }
        if moves.is_empty() {
            return Err(CoreError::NotFound(folder_label(from)));
        }
        // Names compare without case: on a case-insensitive file system `DB` and `db` are one folder.
        if self.hosts().any(|(f, _)| under_any_case(f, &to))
            || self.folders.keys().any(|f| under_any_case(f, &to))
        {
            return Err(CoreError::NameTaken(format!(
                "{} already exists",
                folder_label(&to)
            )));
        }
        moves.sort();
        let mut files = vec![];
        for (old, new) in moves {
            if self.guard.occupied(&new) {
                return Err(CoreError::Conflict(format!(
                    "{} already exists",
                    new.display()
                )));
            }
            let bytes = self.guard.read(&old)?;
            files.push((old, new, bytes));
        }
        // Folder tunnels are rewritten in place: (file, new bytes, old bytes).
        let mut tunnels = vec![];
        for t in self
            .tunnels()
            .filter(|t| t.folder.as_ref().is_some_and(|f| under(f, from)))
        {
            let mut n = t.clone();
            n.folder = n.folder.as_ref().map(&rebase).transpose()?;
            let rel = self
                .tunnels
                .path_of(t.id)
                .ok_or_else(|| CoreError::NotFound(format!("{:?}", t.id)))?;
            let body = toml::to_string(&n).map_err(|e| CoreError::Parse(e.to_string()))?;
            tunnels.push((self.guard.read(&rel)?, rel, body));
        }
        let msg = format!("{verb}: {} → {}", folder_label(from), folder_label(&to));
        let paths: Vec<_> = files
            .iter()
            .flat_map(|(o, n, _)| [o.clone(), n.clone()])
            .chain(tunnels.iter().map(|(_, r, _)| r.clone()))
            .collect();
        self.batch(
            |_| msg,
            |v| {
                let mut undo: Vec<Undo> = vec![];
                let res = (|| -> Result<()> {
                    for (_, new, bytes) in &files {
                        undo.push(Undo::Remove(new.clone()));
                        v.guard.write(new, bytes)?;
                    }
                    for (old, rel, body) in &tunnels {
                        undo.push(Undo::Write(rel.clone(), old.clone()));
                        v.guard.write(rel, body)?;
                    }
                    for (old, _, bytes) in &files {
                        v.guard.remove(old)?;
                        undo.push(Undo::Write(old.clone(), bytes.clone()));
                    }
                    Ok(())
                })();
                if let Err(e) = res {
                    // Newest step first: restore removed files, then delete new ones.
                    let stuck: Vec<_> = undo
                        .iter()
                        .rev()
                        .filter_map(|u| match u {
                            Undo::Remove(p) => v.guard.remove(p).err().map(|_| p),
                            Undo::Write(p, b) => v.guard.write(p, b).err().map(|_| p),
                        })
                        .map(|p| p.display().to_string())
                        .collect();
                    if stuck.is_empty() {
                        return Err(e);
                    }
                    let _ = v.reload();
                    return Err(CoreError::Conflict(format!(
                        "The move failed and could not be fully undone: {}. Close and reopen the vault.",
                        stuck.join(", ")
                    )));
                }
                v.reload()?;
                prune_empty_dirs(&v.guard.root.join(&dir));
                v.commit("folder", verb, paths, None)
            },
        )
    }
    /// Copies hosts and folders inside this vault into `target` as one commit (see
    /// [`Vault::plan_copy`] and [`Vault::write_copy`]): copies get new ids and their own re-sealed
    /// secrets; jump hosts, identities and snippets stay shared references.
    ///
    /// Conflict if `target` is a copied folder or inside one; not found if a host or folder is
    /// missing. Every secret is decrypted before anything is written; a write failure removes the
    /// files already written, so the vault is left as it was.
    pub fn copy_entries(
        &mut self,
        hosts: &[EntityId],
        folders: &[FolderPath],
        target: &FolderPath,
        ks: &crate::crypto::KeyStore,
    ) -> Result<Vec<PathBuf>> {
        self.guard.writable()?;
        let sel = copy::Selection {
            hosts,
            folders,
            also: &[],
            held: &[],
            keep_run: None,
        };
        let plan = self.plan_copy(self, &sel, target, ks)?;
        Ok(self.write_copy(plan)?.0)
    }
    /// Re-reads every entity from disk (after a move that touched files outside the usual puts,
    /// or a sync that moved the working tree).
    pub(crate) fn reload(&mut self) -> Result<()> {
        let f = Vault::open(&self.guard.root, None)?;
        self.hosts = f.hosts;
        self.identities = f.identities;
        self.keys = f.keys;
        self.snippets = f.snippets;
        self.tunnels = f.tunnels;
        self.known_hosts = f.known_hosts;
        self.views = f.views;
        self.folders = f.folders;
        self.errors = f.errors;
        self.policy = f.policy;
        // A newer format that arrived on disk (by sync) makes the vault read-only, whatever kind.
        if f.guard.read_only {
            self.guard.read_only = true;
        }
        self.meta = f.meta;
        self.apply_taken();
        Ok(())
    }
    pub fn delete_host(&mut self, id: EntityId) -> Result<Vec<PathBuf>> {
        let p = self.hosts.delete(&self.guard, id)?;
        self.commit("host", "delete", p, None)
    }
    /// Deletes folder `f` with everything in it as one commit: its hosts, nested folders' settings,
    /// the secrets those name (TOTP keys, proxy passwords), the hosts' own tunnels and the folders'
    /// tunnels. Conflict for the top level or when a file under `f` did not load (it would be left
    /// behind); not found if `f` holds no host or settings. All or nothing: a failure part way writes
    /// every removed file back.
    pub fn delete_folder(&mut self, f: &FolderPath) -> Result<Vec<PathBuf>> {
        self.guard.writable()?;
        if f.segments().is_empty() {
            return Err(CoreError::Conflict(
                "the top level cannot be deleted".into(),
            ));
        }
        let dir = self.refuse_unloaded(f, "delete")?;
        let under = |g: &FolderPath| g.segments().starts_with(f.segments());
        let hosts: Vec<_> = self
            .hosts()
            .filter(|(g, _)| under(g))
            .map(|(_, h)| h)
            .collect();
        let settings: Vec<_> = self.folders.iter().filter(|(g, _)| under(g)).collect();
        if hosts.is_empty() && settings.is_empty() {
            return Err(CoreError::NotFound(folder_label(f)));
        }
        let mut ids: Vec<EntityId> = hosts.iter().map(|h| h.id).collect();
        // In path order, so a failure part way is deterministic.
        ids.sort_by_key(|id| self.hosts.path_of(*id));
        let secrets: Vec<EntityId> = hosts
            .iter()
            .flat_map(|h| h.secret_ids())
            .chain(settings.iter().flat_map(|(_, s)| s.secret_ids()))
            .collect();
        let folders: Vec<FolderPath> = settings.iter().map(|(g, _)| (*g).clone()).collect();
        let tunnels: Vec<EntityId> = self
            .tunnels()
            .filter(|t| {
                t.host.is_some_and(|h| ids.contains(&h)) || t.folder.as_ref().is_some_and(under)
            })
            .map(|t| t.id)
            .collect();
        let mut files: Vec<PathBuf> = ids
            .iter()
            .filter_map(|id| self.hosts.path_of(*id))
            .collect();
        files.extend(folders.iter().map(folder_settings_file));
        files.extend(
            secrets
                .iter()
                .map(|s| PathBuf::from(SECRETS_DIR).join(format!("{s}.age"))),
        );
        files.extend(tunnels.iter().filter_map(|t| self.tunnels.path_of(*t)));
        let label = folder_label(f);
        self.remove_or_restore(files, format!("folder: delete {label}"), |v| {
            for id in ids {
                v.delete_host(id)?;
            }
            for g in &folders {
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
            prune_empty_dirs(&v.guard.root.join(&dir));
            Ok(())
        })
    }
    /// Deletes hosts (duplicates ignored), each with the secrets it names and its own tunnels, as
    /// one commit, all or nothing: a failure part way writes every removed file back.
    pub fn delete_hosts(&mut self, ids: &[EntityId]) -> Result<Vec<PathBuf>> {
        self.guard.writable()?;
        let mut ids = ids.to_vec();
        ids.sort();
        ids.dedup();
        let hosts: Vec<Host> = ids
            .iter()
            .map(|id| {
                self.host(*id)
                    .cloned()
                    .ok_or_else(|| CoreError::NotFound(format!("{id:?}")))
            })
            .collect::<Result<_>>()?;
        // In path order, so a failure part way is deterministic.
        ids.sort_by_key(|id| self.hosts.path_of(*id));
        let secrets: Vec<EntityId> = hosts.iter().flat_map(Host::secret_ids).collect();
        let tunnels: Vec<EntityId> = self
            .tunnels()
            .filter(|t| t.host.is_some_and(|h| ids.contains(&h)))
            .map(|t| t.id)
            .collect();
        let mut files: Vec<PathBuf> = ids
            .iter()
            .filter_map(|id| self.hosts.path_of(*id))
            .collect();
        files.extend(
            secrets
                .iter()
                .map(|s| PathBuf::from(SECRETS_DIR).join(format!("{s}.age"))),
        );
        files.extend(tunnels.iter().filter_map(|t| self.tunnels.path_of(*t)));
        let msg = match hosts.as_slice() {
            [one] => format!("host: delete {}", one.slug),
            _ => format!("host: delete {} hosts", hosts.len()),
        };
        self.remove_or_restore(files, msg, |v| {
            for id in ids {
                v.delete_host(id)?;
            }
            for s in secrets {
                v.delete_secret(s)?;
            }
            for t in tunnels {
                v.delete_tunnel(t)?;
            }
            Ok(())
        })
    }
    /// Runs `remove` as one commit (`msg`), all or nothing: every file in `files` is read first,
    /// and if a step fails they are all written back and the vault is reloaded.
    fn remove_or_restore(
        &mut self,
        files: Vec<PathBuf>,
        msg: String,
        remove: impl FnOnce(&mut Vault) -> Result<()>,
    ) -> Result<Vec<PathBuf>> {
        let mut saved = vec![];
        for rel in files {
            match self.guard.read(&rel) {
                Ok(bytes) => saved.push((rel, bytes)),
                // A secret already gone has nothing to restore.
                Err(CoreError::NotFound(_)) => {}
                Err(e) => return Err(e),
            }
        }
        self.batch(
            |_| msg,
            |v| {
                if let Err(e) = remove(v) {
                    // Only what is gone or changed: a file never removed needs no write (its
                    // directory may be what refused the removal).
                    let stuck: Vec<_> = saved
                        .iter()
                        .filter(|(p, b)| v.guard.read(p).ok().as_ref() != Some(b))
                        .filter_map(|(p, b)| v.guard.write(p, b).err().map(|_| p.display().to_string()))
                        .collect();
                    let reloaded = v.reload();
                    if stuck.is_empty() {
                        reloaded?;
                        return Err(e);
                    }
                    return Err(CoreError::Conflict(format!(
                        "The delete failed and could not be fully undone: {}. Close and reopen the vault.",
                        stuck.join(", ")
                    )));
                }
                Ok(v.batch.clone().unwrap_or_default())
            },
        )
    }
    pub fn put_folder_settings(
        &mut self,
        f: &FolderPath,
        mut s: FolderSettings,
    ) -> Result<Vec<PathBuf>> {
        self.check_new_folder(f)?;
        check_identity_choice(s.identity, s.no_identity)?;
        check_proxy_choice(&s.proxy, s.no_proxy)?;
        none_wins(&mut s.startup_snippet, s.no_startup_snippet);
        self.guard.writable()?;
        let rel = folder_settings_file(f);
        if !self.folders.contains_key(f) && self.guard.occupied(&rel) {
            return Err(CoreError::Conflict(format!(
                "{} exists but did not load",
                rel.display()
            )));
        }
        self.guard.write(
            &rel,
            &toml::to_string(&s).map_err(|e| CoreError::Parse(e.to_string()))?,
        )?;
        self.folders.insert(f.clone(), s);
        self.commit("folder", "update", vec![rel], Some(folder_label(f)))
    }
    pub fn put_identity(&mut self, e: Identity) -> Result<Vec<PathBuf>> {
        let old = self.identities.path_of(e.id);
        let p = self.identities.put(&self.guard, &FolderPath::root(), e)?;
        self.committed("identity", old, p)
    }
    pub fn delete_identity(&mut self, id: EntityId) -> Result<Vec<PathBuf>> {
        let p = self.identities.delete(&self.guard, id)?;
        self.commit("identity", "delete", p, None)
    }
    pub fn put_key(&mut self, e: SshKey) -> Result<Vec<PathBuf>> {
        let old = self.keys.path_of(e.id);
        let p = self.keys.put(&self.guard, &FolderPath::root(), e)?;
        self.committed("key", old, p)
    }
    pub fn delete_key(&mut self, id: EntityId) -> Result<Vec<PathBuf>> {
        let p = self.keys.delete(&self.guard, id)?;
        self.commit("key", "delete", p, None)
    }
    pub fn put_snippet(&mut self, e: Snippet) -> Result<Vec<PathBuf>> {
        let old = self.snippets.path_of(e.id);
        let p = self.snippets.put(&self.guard, &FolderPath::root(), e)?;
        self.committed("snippet", old, p)
    }
    /// Refused while a host or folder names the snippet as its startup snippet.
    pub fn delete_snippet(&mut self, id: EntityId) -> Result<Vec<PathBuf>> {
        let user = self
            .hosts()
            .find(|(_, h)| h.startup_snippet == Some(id))
            .map(|(_, h)| format!("host {}", h.label))
            .or_else(|| {
                self.folders
                    .iter()
                    .find(|(_, s)| s.startup_snippet == Some(id))
                    .map(|(f, _)| format!("folder {}", folder_label(f)))
            });
        if let Some(user) = user {
            return Err(CoreError::Conflict(format!(
                "the snippet is the startup snippet of {user}"
            )));
        }
        let p = self.snippets.delete(&self.guard, id)?;
        self.commit("snippet", "delete", p, None)
    }
    pub fn put_tunnel(&mut self, e: Tunnel) -> Result<Vec<PathBuf>> {
        e.check_owner()?;
        let old = self.tunnels.path_of(e.id);
        let p = self.tunnels.put(&self.guard, &FolderPath::root(), e)?;
        self.committed("tunnel", old, p)
    }
    pub fn delete_tunnel(&mut self, id: EntityId) -> Result<Vec<PathBuf>> {
        let p = self.tunnels.delete(&self.guard, id)?;
        self.commit("tunnel", "delete", p, None)
    }
    pub fn put_known_host(&mut self, e: KnownHostEntry) -> Result<Vec<PathBuf>> {
        let old = self.known_hosts.path_of(e.id);
        let p = self.known_hosts.put(&self.guard, &FolderPath::root(), e)?;
        self.committed("known_host", old, p)
    }
    pub fn delete_known_host(&mut self, id: EntityId) -> Result<Vec<PathBuf>> {
        let p = self.known_hosts.delete(&self.guard, id)?;
        self.commit("known_host", "delete", p, None)
    }
    pub fn put_view(&mut self, e: View) -> Result<Vec<PathBuf>> {
        let old = self.views.path_of(e.id);
        let p = self.views.put(&self.guard, &FolderPath::root(), e)?;
        self.committed("view", old, p)
    }
    pub fn delete_view(&mut self, id: EntityId) -> Result<Vec<PathBuf>> {
        let p = self.views.delete(&self.guard, id)?;
        self.commit("view", "delete", p, None)
    }
}

/// An opened secret as text. from_utf8's error carries the bytes back; drop it into a generic one.
fn utf8_secret(plain: &SecretSlice<u8>) -> Result<SecretString> {
    let s = std::str::from_utf8(plain.expose_secret())
        .map_err(|_| CoreError::Crypto("secret is not valid UTF-8".into()))?;
    Ok(SecretString::from(s.to_owned()))
}

/// Removes `dir` and its subdirectories that hold nothing, deepest first; anything else stays.
fn prune_empty_dirs(dir: &Path) -> bool {
    let Ok(rd) = fs::read_dir(dir) else {
        return false;
    };
    let mut empty = true;
    for e in rd.flatten() {
        let sub = e.file_type().is_ok_and(|t| t.is_dir()) && prune_empty_dirs(&e.path());
        empty &= sub;
    }
    empty && fs::remove_dir(dir).is_ok()
}

/// Whether `f` is `base` or inside it, comparing names without case: on a case-insensitive file system
/// `DB` and `db` are one directory, so a new folder must not take either.
fn under_any_case(f: &FolderPath, base: &FolderPath) -> bool {
    f.segments().len() >= base.segments().len()
        && f.segments()
            .iter()
            .zip(base.segments())
            .all(|(a, b)| a == b || a.to_lowercase() == b.to_lowercase())
}

/// Refuses a copy list that names an item twice, or an item inside a listed folder: each would be
/// copied twice. Called by `Vault::copy_entries` and by the command before it.
pub fn check_copy_items(hosts: &[EntityId], folders: &[FolderPath]) -> Result<()> {
    let bad = |m: String| Err(CoreError::InvalidInput(m));
    for (i, h) in hosts.iter().enumerate() {
        if hosts[..i].contains(h) {
            return bad(format!("host {h} is listed twice"));
        }
    }
    for (i, f) in folders.iter().enumerate() {
        for (j, g) in folders.iter().enumerate() {
            if i != j && f.segments().starts_with(g.segments()) {
                return bad(format!(
                    "{} is listed twice or inside {}",
                    folder_label(f),
                    folder_label(g)
                ));
            }
        }
    }
    Ok(())
}

fn folder_label(f: &FolderPath) -> String {
    if f.segments().is_empty() {
        "/".into()
    } else {
        f.segments().join("/")
    }
}

/// `hosts/prod/db-1.toml` -> `prod/db-1`.
fn subject(rel: &Path) -> String {
    let parts: Vec<_> = rel
        .components()
        .skip(1)
        .map(|c| c.as_os_str().to_string_lossy().into_owned())
        .collect();
    parts.join("/").trim_end_matches(".toml").to_owned()
}

fn sha256_hex(b: &[u8]) -> String {
    use sha2::Digest;
    data_encoding::HEXLOWER.encode(&sha2::Sha256::digest(b))
}

/// A std lock, poisoned or not: what it guards is a cache.
fn guard_lock<T>(m: &std::sync::Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(std::sync::PoisonError::into_inner)
}

fn now() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| i64::try_from(d.as_secs()).unwrap_or(i64::MAX))
}

fn format_major(v: &str) -> Option<u64> {
    v.split('.').next().and_then(|m| m.parse::<u64>().ok())
}

/// The major `format_version` the `vault.toml` in `repo` at `c` names; None if missing or bad.
fn major_at(repo: &dyn VaultStore, c: &ChangeId) -> Result<Option<u64>> {
    Ok(repo
        .read_at(c, META_FILE)?
        .and_then(|b| String::from_utf8(b).ok())
        .and_then(|t| t.parse::<toml::Table>().ok())
        .and_then(|t| t.get("format_version")?.as_str().and_then(format_major)))
}

/// A `format_version` this build must not write (newer major, or unreadable: fails closed).
pub(crate) fn newer_major(v: &str) -> bool {
    format_major(v).is_none_or(|m| m > SUPPORTED_MAJOR)
}

/// Does `p` list exactly this signer's person and device?
fn is_member(p: &Policy, s: &dyn Signer) -> bool {
    p.device_by_key(&s.public_key())
        .is_some_and(|(m, d)| m.id == s.person() && d.id == s.device())
}

/// This person's members file as the anchor writes it: admin, with this device and the
/// recovery recipient. The person is first named after the device; members can be renamed.
pub(crate) fn self_admin_member(
    signer: &dyn Signer,
    recovery: &age::x25519::Recipient,
) -> Result<Member> {
    let ssh = signer
        .public_key()
        .to_openssh()
        .map_err(|e| CoreError::Crypto(e.to_string()))?;
    Ok(Member {
        id: signer.person(),
        slug: signer.person().to_string(),
        name: signer.device_name().to_owned(),
        role: Role::Admin,
        recovery: recovery.to_string(),
        devices: vec![Device {
            id: signer.device(),
            name: signer.device_name().to_owned(),
            age: signer.age_recipient().to_string(),
            ssh,
            added: now(),
            added_by: Some(signer.device()),
        }],
    })
}

/// The working tree as a policy [`Tree`]: every file under the root except `.git`, symlinks
/// never followed.
/// HEAD's tree with some files replaced (`None`: removed).
struct WithFiles<'a> {
    base: (&'a dyn VaultStore, &'a ChangeId),
    files: &'a BTreeMap<String, Option<Vec<u8>>>,
}

impl Tree for WithFiles<'_> {
    fn read(&self, path: &str) -> Result<Option<Vec<u8>>> {
        match self.files.get(path) {
            Some(f) => Ok(f.clone()),
            None => self.base.read(path),
        }
    }
    fn list(&self) -> Result<Vec<String>> {
        let mut all: std::collections::BTreeSet<String> = self.base.list()?.into_iter().collect();
        for (p, f) in self.files {
            match f {
                Some(_) => all.insert(p.clone()),
                None => all.remove(p),
            };
        }
        Ok(all.into_iter().collect())
    }
}

impl Tree for Vault {
    fn read(&self, path: &str) -> Result<Option<Vec<u8>>> {
        match self.guard.read(Path::new(path)) {
            Ok(b) => Ok(Some(b)),
            Err(CoreError::NotFound(_)) => Ok(None),
            Err(e) => Err(e),
        }
    }
    fn list(&self) -> Result<Vec<String>> {
        fn walk_all(root: &Path, rel: &str, out: &mut Vec<String>) -> Result<()> {
            for e in fs::read_dir(root.join(rel))? {
                let e = e?;
                let name = e.file_name().to_string_lossy().into_owned();
                let r = if rel.is_empty() {
                    name
                } else {
                    format!("{rel}/{name}")
                };
                let t = e.file_type()?;
                if t.is_dir() && r != ".git" {
                    walk_all(root, &r, out)?;
                } else if t.is_file() {
                    out.push(r);
                }
            }
            Ok(())
        }
        let mut out = vec![];
        walk_all(&self.guard.root, "", &mut out)?;
        Ok(out)
    }
}

/// Create the repo for a vault that has none: `.gitignore` plus an initial commit.
fn init_repo(root: &Path, name: &str) -> Result<Box<dyn VaultStore>> {
    let mut repo = history::init(root)?;
    if !root.join(GITIGNORE).exists() {
        Guard {
            root: root.into(),
            read_only: false,
        }
        .write(Path::new(GITIGNORE), "*.tmp\n")?;
    }
    repo.commit(
        &[META_FILE.into(), GITIGNORE.into()],
        &format!("vault: create {name}"),
        None,
    )?;
    Ok(repo)
}

/// `.toml` files under `root/rel`, sorted; symlinks are never followed.
fn walk(
    root: &Path,
    rel: &Path,
    recursive: bool,
    out: &mut Vec<PathBuf>,
    errs: &mut Vec<LoadError>,
) {
    let rd = match fs::read_dir(root.join(rel)) {
        Ok(rd) => rd,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return,
        Err(e) => {
            return errs.push(LoadError {
                path: rel.into(),
                reason: e.to_string(),
            })
        }
    };
    let mut names: Vec<_> = rd.filter_map(|e| e.ok()).collect();
    names.sort_by_key(|e| e.file_name());
    for e in names {
        let r = rel.join(e.file_name());
        match e.file_type() {
            Ok(t) if t.is_dir() && recursive => walk(root, &r, true, out, errs),
            Ok(t) if t.is_file() && r.extension().is_some_and(|x| x == "toml") => out.push(r),
            _ => {}
        }
    }
}

fn load<T: Entity>(
    root: &Path,
    dir: &'static str,
    recursive: bool,
    errs: &mut Vec<LoadError>,
    folders: &mut BTreeMap<FolderPath, FolderSettings>,
) -> Store<T> {
    let mut files = vec![];
    if root
        .join(dir)
        .symlink_metadata()
        .is_ok_and(|m| m.file_type().is_symlink())
    {
        errs.push(LoadError {
            path: dir.into(),
            reason: "symlinked directory not followed".into(),
        });
        return Store { dir, items: vec![] };
    }
    walk(root, Path::new(dir), recursive, &mut files, errs);
    let mut parsed: Vec<(PathBuf, FolderPath, T)> = vec![];
    for rel in files {
        let mut one = || -> Result<()> {
            let parent = rel
                .parent()
                .and_then(|p| p.strip_prefix(dir).ok())
                .ok_or_else(|| {
                    CoreError::Parse(format!("unexpected vault path {}", rel.display()))
                })?;
            let folder = FolderPath::from_rel(parent)?;
            let text = fs::read_to_string(root.join(&rel))?;
            let stem = rel.file_stem().and_then(|s| s.to_str()).unwrap_or_default();
            if recursive && stem == "_folder" {
                folders.insert(folder, toml::from_str(&text)?);
                return Ok(());
            }
            validate_slug(stem)?;
            let e: T = toml::from_str(&text)?;
            if e.slug() != stem {
                return Err(CoreError::Parse(format!(
                    "slug {:?} does not match file name",
                    e.slug()
                )));
            }
            parsed.push((rel.clone(), folder, e));
            Ok(())
        };
        if let Err(e) = one() {
            errs.push(LoadError {
                path: rel,
                reason: e.to_string(),
            });
        }
    }
    // A duplicated id makes every file carrying it untrustworthy: load none of them.
    let mut count: HashMap<EntityId, usize> = HashMap::new();
    parsed
        .iter()
        .for_each(|(_, _, e)| *count.entry(e.id()).or_default() += 1);
    let mut items = vec![];
    for (rel, folder, e) in parsed {
        if count[&e.id()] > 1 {
            errs.push(LoadError {
                path: rel,
                reason: "duplicate id".into(),
            });
        } else {
            items.push((folder, e));
        }
    }
    Store { dir, items }
}

/// An identity and "no identity" at one level contradict each other.
fn check_identity_choice(identity: Option<EntityId>, no_identity: bool) -> Result<()> {
    if identity.is_some() && no_identity {
        return Err(CoreError::Parse(
            "identity and no_identity are both set".into(),
        ));
    }
    Ok(())
}

/// A Run on connect snippet and None at one level contradict each other: None wins, as resolve
/// reads it, so a file merged with both (two members' edits) heals on its next write (a code
/// change, a copy) instead of refusing it.
fn none_wins(snippet: &mut Option<EntityId>, none: bool) {
    if none {
        *snippet = None;
    }
}

/// A proxy and "no proxy" at one level contradict each other.
fn check_proxy_choice(proxy: &Option<Proxy>, no_proxy: bool) -> Result<()> {
    if proxy.is_some() && no_proxy {
        return Err(CoreError::Parse("proxy and no_proxy are both set".into()));
    }
    Ok(())
}
