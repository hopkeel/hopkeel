//! Credentials to rotate (owner 2026-11-22, see `policy::rotation`): an admin's removal records
//! its list in the same change; this device judges each item done (its value changed since the
//! removal, or someone marked it); marks are signed changes like any other.
use std::path::{Path, PathBuf};

use secrecy::ExposeSecret;

use super::reseal::is_admin;
use super::{now, Vault};
use crate::change::extract;
use crate::crypto::KeyStore;
use crate::model::EntityId;
use crate::policy::{
    current_secret, items_for, list_of, read_list, read_mark, rotation_list_path,
    rotation_mark_path, CredKind, Policy, RotationItem, RotationList, RotationMark, Tree,
};
use crate::store::ChangeId;
use crate::vault::paths::{FOLDER_SETTINGS_FILE, HOSTS_DIR, IDENTITIES_DIR, SECRETS_DIR};
use crate::{CoreError, Result};

/// How far back "who set it" looks (display only).
const BLAME_STEPS: usize = 200;

/// One item as this device judges it.
#[derive(Debug, Clone)]
pub struct RotationItemView {
    pub item: RotationItem,
    /// Its value changed since the removal (as this device can open both), or a mark says done.
    pub done: bool,
    /// Who changed or marked it, when known (display only).
    pub changed_by: Option<EntityId>,
    /// When, unix seconds.
    pub changed_at: Option<i64>,
    /// A key replaced by this key whose old key still has to come off its hosts.
    pub replaced_by: Option<EntityId>,
}

/// One removal's list with at least one item left.
#[derive(Debug, Clone)]
pub struct RotationView {
    pub removal: EntityId,
    /// Unix seconds.
    pub at: i64,
    pub person: EntityId,
    pub name: String,
    pub device: Option<String>,
    pub items: Vec<RotationItemView>,
}

/// What a removal records: the policy before it, who or what went, and the name it shows.
pub(super) struct Removal<'a> {
    pub(super) before: &'a Policy,
    pub(super) gone: &'a [EntityId],
    pub(super) person: EntityId,
    pub(super) name: String,
    pub(super) device: Option<String>,
}

impl Vault {
    /// The list `r` would record, judged on the working tree before the removal; None when this
    /// device isn't an admin of this team vault (peers refuse anyone else's list) or there is
    /// nothing to rotate.
    pub(super) fn plan_rotation(&self, r: &Removal<'_>) -> Result<Option<RotationList>> {
        let admin = self.team
            && self
                .signer
                .as_ref()
                .is_some_and(|s| is_admin(self.trusted.as_ref().unwrap_or(&self.policy), &**s));
        if !admin {
            return Ok(None);
        }
        let items = items_for(r.before, r.gone, self)?;
        if items.is_empty() {
            return Ok(None);
        }
        Ok(Some(RotationList {
            at: now(),
            person: r.person,
            name: r.name.clone(),
            device: r.device.clone(),
            items,
        }))
    }

    /// Writes `list` under a new removal id and commits it (joins the removal's batch).
    pub(super) fn put_rotation_list(&mut self, list: &RotationList) -> Result<Vec<PathBuf>> {
        self.guard.writable()?;
        let rel = PathBuf::from(rotation_list_path(EntityId::new()));
        let body = toml::to_string(list).map_err(|e| CoreError::Parse(e.to_string()))?;
        self.guard.write(&rel, body)?;
        self.commit("rotate", "list", vec![rel], Some(list.name.clone()))
    }

    /// Every removal's list that still has an item left, oldest first, each item judged on this
    /// device (`ks` opens values to compare). A list whose items are all done is left out: it
    /// closes itself.
    pub fn rotation_lists(&self, ks: &KeyStore) -> Result<Vec<RotationView>> {
        let mut out = vec![];
        for path in Tree::list(self)? {
            let Some(removal) = list_of(&path) else {
                continue;
            };
            let Some(list) = read_list(self, removal)? else {
                continue;
            };
            let at = self.added_at(&path)?;
            let mut items = vec![];
            for item in list.items {
                items.push(self.judge(removal, item, at.as_ref(), ks)?);
            }
            if items.iter().all(|i| i.done) {
                continue;
            }
            out.push(RotationView {
                removal,
                at: list.at,
                person: list.person,
                name: list.name,
                device: list.device,
                items,
            });
        }
        out.sort_by_key(|l| (l.at, l.removal));
        Ok(out)
    }

    fn judge(
        &self,
        removal: EntityId,
        item: RotationItem,
        at: Option<&ChangeId>,
        ks: &KeyStore,
    ) -> Result<RotationItemView> {
        let mark = read_mark(self, removal, item.secret)?;
        let mut view = RotationItemView {
            done: false,
            changed_by: None,
            changed_at: None,
            replaced_by: mark.as_ref().and_then(|m| m.new_key),
            item,
        };
        if let Some(m) = mark.filter(|m| m.done) {
            view.done = true;
            view.changed_by = Some(m.by);
            view.changed_at = Some(m.at);
            return Ok(view);
        }
        // A key is done only when its old key is off the hosts (rotation marks it): a key with a
        // new passphrase is the same key.
        if matches!(view.item.kind, CredKind::SshKey | CredKind::Passphrase) {
            return Ok(view);
        }
        if let Some((by, when)) = self.value_changed(&view.item, at, ks)? {
            view.done = true;
            view.changed_by = by;
            view.changed_at = when;
        }
        Ok(view)
    }

    /// Whether the value in `item`'s place now differs from the one it held at the removal
    /// change `at`, judged by opening both here; then who set it and when, if that can be told.
    /// None when it is the same value, the place is gone, or this device can't open both.
    fn value_changed(
        &self,
        item: &RotationItem,
        at: Option<&ChangeId>,
        ks: &KeyStore,
    ) -> Result<Option<(Option<EntityId>, Option<i64>)>> {
        let (Some(owner), Some(role), Some(at), Some(repo)) =
            (&item.owner, &item.role, at, self.repo.as_deref())
        else {
            return Ok(None);
        };
        let Some(now_id) = current_secret(self, owner, role)? else {
            return Ok(None);
        };
        // Ids are never reused for a new value: the same id is at most a re-seal.
        if now_id == item.secret {
            return Ok(None);
        }
        let Some(old) = repo.read_at(at, &format!("{SECRETS_DIR}/{}.age", item.secret))? else {
            return Ok(None);
        };
        let Some(new) = Tree::read(self, &format!("{SECRETS_DIR}/{now_id}.age"))? else {
            return Ok(None);
        };
        let id = ks.device_identity();
        let (Ok(a), Ok(b)) = (
            crate::crypto::secrets::open(&old, id),
            crate::crypto::secrets::open(&new, id),
        ) else {
            return Ok(None);
        };
        if a.expose_secret() == b.expose_secret() {
            return Ok(None);
        }
        Ok(Some(self.set_by(owner, role).unwrap_or((None, None))))
    }

    /// Who last set `owner`'s `role` and when: the signer named in that change's manifest, for
    /// display only (never trust). None when it can't be told.
    fn set_by(&self, owner: &str, role: &str) -> Option<(Option<EntityId>, Option<i64>)> {
        let repo = self.repo.as_deref()?;
        let head = repo.head().ok()??;
        let field = match role {
            "password" => "auth",
            r if r.starts_with("env:") => "env",
            r => r,
        };
        let file = self.owner_file(owner)?;
        let c = repo
            .last_change_setting(&head, &file, field, BLAME_STEPS)
            .ok()??;
        let by = extract(&repo.message(&c).ok()?)
            .and_then(|s| s.ok())
            .map(|s| s.manifest.person);
        Some((by, repo.time(&c).ok()))
    }

    /// The file of `owner` (`host:<id>`, `identity:<id>`, `folder:<a/b>`) in the working tree.
    fn owner_file(&self, owner: &str) -> Option<String> {
        let (kind, rest) = owner.split_once(':')?;
        let text = |p: PathBuf| p.to_string_lossy().replace('\\', "/");
        match kind {
            "host" => self.hosts.path_of(rest.parse().ok()?).map(text),
            "identity" => self.identities.path_of(rest.parse().ok()?).map(text),
            "folder" => {
                let mut p = PathBuf::from(HOSTS_DIR);
                p.extend(rest.split('/').filter(|s| !s.is_empty()));
                Some(text(p.join(FOLDER_SETTINGS_FILE)))
            }
            _ => None,
        }
        .filter(|f| f.starts_with(HOSTS_DIR) || f.starts_with(IDENTITIES_DIR))
    }

    /// The change that added `path` (the removal itself, for a list): the first in history that
    /// has it while no parent does. None without history.
    // shortcut: walks all of history per list; remember it per removal if lists pile up.
    fn added_at(&self, path: &str) -> Result<Option<ChangeId>> {
        let Some(repo) = self.repo.as_deref() else {
            return Ok(None);
        };
        let Some(head) = repo.head()? else {
            return Ok(None);
        };
        for c in repo.range(None, &head)? {
            if repo.read_at(&c, path)?.is_none() {
                continue;
            }
            let mut existed = false;
            for p in repo.parents(&c)? {
                existed |= repo.read_at(&p, path)?.is_some();
            }
            if !existed {
                return Ok(Some(c));
            }
        }
        Ok(None)
    }

    /// Why this device's person may not mark `secret` changed (the rule's words), or None: they
    /// may when they could give it a new value themselves. Nothing is written.
    pub fn may_mark_rotated(&self, secret: EntityId) -> Result<Option<String>> {
        if let Err(CoreError::Forbidden(m)) = self.may_change_secrets() {
            return Ok(Some(m));
        }
        let file = format!("{SECRETS_DIR}/{secret}.age");
        let mut value = Tree::read(self, &file)?.unwrap_or_default();
        value.push(0);
        let files = std::collections::BTreeMap::from([(file, Some(value))]);
        Ok(self
            .refused_write(&files)?
            .map(|_| "Only someone who can change this credential can mark it changed.".to_owned()))
    }

    /// Marks `secret` on removal `removal`'s list changed, by this device's person, now: one
    /// change. Refused when the list doesn't name it, it is already done, or this person may not
    /// change it ([`Vault::may_mark_rotated`]).
    pub fn mark_rotated(&mut self, removal: EntityId, secret: EntityId) -> Result<Vec<PathBuf>> {
        let old = read_mark(self, removal, secret)?;
        if old.as_ref().is_some_and(|m| m.done) {
            return Err(CoreError::Conflict(
                "that credential is already marked changed".into(),
            ));
        }
        self.put_mark(removal, secret, old.and_then(|m| m.new_key), true)
    }

    /// Records that key `new_key` replaced the key item `secret` on removal `removal`'s list,
    /// whose old key is still on its hosts: the item stays open (joins the rotation's batch).
    pub fn mark_key_replaced(
        &mut self,
        removal: EntityId,
        secret: EntityId,
        new_key: EntityId,
    ) -> Result<Vec<PathBuf>> {
        self.put_mark(removal, secret, Some(new_key), false)
    }

    fn put_mark(
        &mut self,
        removal: EntityId,
        secret: EntityId,
        new_key: Option<EntityId>,
        done: bool,
    ) -> Result<Vec<PathBuf>> {
        self.guard.writable()?;
        let by = self
            .signer
            .as_ref()
            .map(|s| s.person())
            .ok_or(CoreError::ReadOnlyVault)?;
        let item = read_list(self, removal)?
            .and_then(|l| l.items.into_iter().find(|i| i.secret == secret))
            .ok_or_else(|| CoreError::NotFound("that credential isn't on this list".into()))?;
        if let Some(why) = self.may_mark_rotated(secret)? {
            return Err(CoreError::Forbidden(why));
        }
        let mark = RotationMark {
            by,
            at: now(),
            new_key,
            done,
        };
        let rel = PathBuf::from(rotation_mark_path(removal, secret));
        let body = toml::to_string(&mark).map_err(|e| CoreError::Parse(e.to_string()))?;
        self.guard.write(Path::new(&rel), body)?;
        let verb = if done { "changed" } else { "replaced" };
        self.commit("rotate", verb, vec![rel], Some(item.label))
    }
}
