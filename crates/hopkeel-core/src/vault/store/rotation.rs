//! Credentials to rotate (owner 2026-11-22, see `policy::rotation`): a removal (an admin's, or a
//! member's revoke of their own device) records its list in the same change; this device judges
//! each item done (its value changed since the removal, or someone marked it); marks are signed
//! changes like any other, and any member may make one (owner, 2026-11-23).
use std::path::{Path, PathBuf};

use secrecy::ExposeSecret;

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

/// Two sealed values of one item, and who set the newer (display only).
struct Compare {
    old: Vec<u8>,
    new: Vec<u8>,
    set_by: (Option<EntityId>, Option<i64>),
}

/// One item as read, before judging.
struct Planned {
    item: RotationItem,
    mark: Option<RotationMark>,
    compare: Option<Compare>,
}

/// The lists as read by [`Vault::rotation_plan`], to judge with [`RotationPlan::judge`]. Holds
/// sealed values only (never a plaintext); no `Debug`.
pub struct RotationPlan {
    lists: Vec<(EntityId, RotationList, Vec<Planned>)>,
}

impl RotationPlan {
    /// Each item judged on this device (`ks` opens values to compare): done by a mark, or by a
    /// value that changed since the removal (keys only by a mark: a key with a new passphrase is
    /// the same key). Lists whose items are all done are left out; oldest first.
    #[must_use]
    pub fn judge(self, ks: &KeyStore) -> Vec<RotationView> {
        let id = ks.device_identity();
        let mut out = vec![];
        for (removal, list, planned) in self.lists {
            let items: Vec<RotationItemView> = planned
                .into_iter()
                .map(|p| {
                    let mut view = RotationItemView {
                        done: false,
                        changed_by: None,
                        changed_at: None,
                        replaced_by: p.mark.as_ref().and_then(|m| m.new_key),
                        item: p.item,
                    };
                    if let Some(m) = p.mark.filter(|m| m.done) {
                        view.done = true;
                        view.changed_by = Some(m.by);
                        view.changed_at = Some(m.at);
                    } else if let Some(c) = p.compare {
                        let opened = (
                            crate::crypto::secrets::open(&c.old, id),
                            crate::crypto::secrets::open(&c.new, id),
                        );
                        if let (Ok(a), Ok(b)) = opened {
                            if a.expose_secret() != b.expose_secret() {
                                view.done = true;
                                (view.changed_by, view.changed_at) = c.set_by;
                            }
                        }
                    }
                    view
                })
                .collect();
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
        out
    }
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
    /// The list `r` would record, judged on the working tree before the removal; None outside a
    /// team vault, without a signer, or when there is nothing to rotate. The caller has checked
    /// who may make the removal (an admin, or the person revoking their own device: peers take
    /// a member's new list naming them).
    pub(super) fn plan_rotation(&self, r: &Removal<'_>) -> Result<Option<RotationList>> {
        if !self.team || self.signer.is_none() {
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
        self.put_rotation_list_as(EntityId::new(), list)
    }

    fn put_rotation_list_as(
        &mut self,
        removal: EntityId,
        list: &RotationList,
    ) -> Result<Vec<PathBuf>> {
        self.guard.writable()?;
        let rel = PathBuf::from(rotation_list_path(removal));
        let body = toml::to_string(list).map_err(|e| CoreError::Parse(e.to_string()))?;
        self.guard.write(&rel, body)?;
        self.commit("rotate", "list", vec![rel], Some(list.name.clone()))
    }

    /// Every removal's list that still has an item left, oldest first, each item judged on this
    /// device (`ks` opens values to compare). A list whose items are all done is left out: it
    /// closes itself. [`Vault::rotation_plan`] then [`RotationPlan::judge`], in one go.
    pub fn rotation_lists(&self, ks: &KeyStore) -> Result<Vec<RotationView>> {
        Ok(self.rotation_plan()?.judge(ks))
    }

    /// What judging the lists needs, read without opening anything (review round 1, M4): the
    /// lists, their marks and, for each item whose place now holds another sealed id, both sealed
    /// values and who set the new one. The caller may let go of the vault (and any lock around it)
    /// before [`RotationPlan::judge`] opens them. The removal's change is remembered per removal,
    /// so history is walked once per list, not on every call.
    pub fn rotation_plan(&self) -> Result<RotationPlan> {
        let mut lists = vec![];
        for path in Tree::list(self)? {
            let Some(removal) = list_of(&path) else {
                continue;
            };
            let Some(list) = read_list(self, removal)? else {
                continue;
            };
            let at = self.removal_change(removal, &path)?;
            let mut items = vec![];
            for item in list.items.iter().cloned() {
                let mark = read_mark(self, removal, item.secret)?;
                let compare = if mark.as_ref().is_some_and(|m| m.done)
                    || matches!(item.kind, CredKind::SshKey | CredKind::Passphrase)
                {
                    None
                } else {
                    self.to_compare(&item, at.as_ref())?
                };
                items.push(Planned {
                    item,
                    mark,
                    compare,
                });
            }
            lists.push((removal, list, items));
        }
        Ok(RotationPlan { lists })
    }

    /// The removal's change (the one that added its list), remembered once found.
    fn removal_change(&self, removal: EntityId, path: &str) -> Result<Option<ChangeId>> {
        let known = super::guard_lock(&self.removals).get(&removal).cloned();
        if let Some(c) = known {
            // Still in this history (a rewritten history forgets it).
            if self
                .repo
                .as_deref()
                .is_some_and(|r| r.read_at(&c, path).ok().flatten().is_some())
            {
                return Ok(Some(c));
            }
        }
        let c = self.added_at(path)?;
        if let Some(c) = &c {
            super::guard_lock(&self.removals).insert(removal, c.clone());
        }
        Ok(c)
    }

    /// Both sealed values to compare for `item`, and who set the new one; None when its place
    /// still holds the same id (at most a re-seal), is gone, or either value can't be read.
    fn to_compare(&self, item: &RotationItem, at: Option<&ChangeId>) -> Result<Option<Compare>> {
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
        Ok(Some(Compare {
            old,
            new,
            set_by: self.set_by(owner, role).unwrap_or((None, None)),
        }))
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

    /// Why this device's person may not mark `secret` on removal `removal`'s list changed (core's
    /// words), or None: any member may mark any item (owner, 2026-11-23). Nothing is written.
    pub fn may_mark_rotated(&self, removal: EntityId, secret: EntityId) -> Result<Option<String>> {
        read_list(self, removal)?
            .and_then(|l| l.items.into_iter().find(|i| i.secret == secret))
            .ok_or_else(|| CoreError::NotFound("that credential isn't on this list".into()))?;
        Ok(None)
    }

    /// Item `secret` of removal `removal`'s list and its mark, read as they are (nothing opened,
    /// nothing judged); None when the list doesn't name it.
    pub fn rotation_item(
        &self,
        removal: EntityId,
        secret: EntityId,
    ) -> Result<Option<(RotationItem, Option<RotationMark>)>> {
        let Some(item) = read_list(self, removal)?
            .and_then(|l| l.items.into_iter().find(|i| i.secret == secret))
        else {
            return Ok(None);
        };
        Ok(Some((item, read_mark(self, removal, secret)?)))
    }

    /// The item of removal `removal`'s list for key `key` (its private text), found by where it
    /// sits rather than by the sealed id a passphrase change replaces.
    pub fn rotation_item_for_key(
        &self,
        removal: EntityId,
        key: EntityId,
    ) -> Result<Option<RotationItem>> {
        let owner = format!("key:{key}");
        Ok(read_list(self, removal)?.and_then(|l| {
            l.items.into_iter().find(|i| {
                i.owner.as_deref() == Some(owner.as_str()) && i.role.as_deref() == Some("secret")
            })
        }))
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
        if let Some(why) = self.may_mark_rotated(removal, secret)? {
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
