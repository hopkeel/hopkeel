//! Credentials to rotate (owner 2026-11-22): the lists admins' removals record in a team vault,
//! each item judged on this device, and Mark changed. Labels, kinds and names only: never a value.
//! The key rotation's steps live in `keys` (`rotate_key` with a removal, `remove_old_key`).
use std::sync::Arc;

use hopkeel_core::change::Signer as _;
use hopkeel_core::keys;
use hopkeel_core::model::{AuthMethod, EntityId};
use hopkeel_core::policy::CredKind;
use hopkeel_core::vault::{RotationItemView, Vault};
use serde::Serialize;
use specta::Type;
use tauri::State;

use crate::error::{AppError, Result};
use crate::state::{blocking, parse_id, AppState};

/// What a credential to rotate is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Type)]
pub enum RotateKind {
    SshKey,
    Password,
    ProxyPassword,
    OneTimeCode,
    /// A sealed variable (`variable` names it).
    Variable,
    /// A key's passphrase listed without its key.
    Passphrase,
    /// A sealed value nothing uses.
    Secret,
}

impl From<CredKind> for RotateKind {
    fn from(k: CredKind) -> Self {
        match k {
            CredKind::SshKey => Self::SshKey,
            CredKind::Password => Self::Password,
            CredKind::ProxyPassword => Self::ProxyPassword,
            CredKind::Totp => Self::OneTimeCode,
            CredKind::Env => Self::Variable,
            CredKind::Passphrase => Self::Passphrase,
            CredKind::Secret => Self::Secret,
        }
    }
}

/// One credential to rotate, as this device judges it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Type)]
pub struct RotationItemDto {
    pub secret: String,
    pub label: String,
    pub kind: RotateKind,
    /// The variable's name, for a sealed variable.
    pub variable: Option<String>,
    /// The key to rotate, for an SSH key still in the vault.
    pub key_id: Option<String>,
    /// Hosts using it when it was listed.
    pub hosts: u32,
    pub done: bool,
    /// Who changed or marked it, by name, when known (display only).
    pub changed_by: Option<String>,
    pub changed_by_you: bool,
    /// Unix seconds, when known.
    pub changed_at: Option<u32>,
    /// A key whose new key is on its hosts and shared: the old key still has to come off them.
    pub replaced: bool,
    /// Why this person can't change it here (core's words); none when they can.
    pub blocked: Option<String>,
    /// Where it lives (a host, identity, key or folder that still exists): its row's "Edit…".
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[specta(optional)]
    pub place: Option<super::targets::EditRefDto>,
}

/// One removal's list with something left to do.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Type)]
pub struct RotationListDto {
    pub removal: String,
    /// The person who left, or whose device was removed.
    pub name: String,
    /// The removed device's name, for a device removal.
    pub device: Option<String>,
    /// Unix seconds.
    pub at: u32,
    /// Items not done yet: what the "N left" count says.
    pub left: u32,
    pub items: Vec<RotationItemDto>,
}

fn secs(t: i64) -> u32 {
    u32::try_from(t.max(0)).unwrap_or(u32::MAX)
}

fn item_dto(
    v: &Vault,
    me: EntityId,
    removal: EntityId,
    i: RotationItemView,
) -> Result<RotationItemDto> {
    let it = &i.item;
    let variable = it
        .role
        .as_deref()
        .and_then(|r| r.strip_prefix("env:"))
        .map(str::to_owned);
    let key_id = it
        .owner
        .as_deref()
        .and_then(|o| o.strip_prefix("key:"))
        .filter(|_| it.kind == CredKind::SshKey)
        .and_then(|k| k.parse::<EntityId>().ok())
        .filter(|k| v.key(*k).is_some())
        // Rotate now while something signs in with the old key, or, once a new key is out, while
        // hosts sign in with that one (its old line comes off them). Otherwise (rotated from the
        // Keychain, or no host ever used it) Mark changed is what's left (review round 1, M6).
        .filter(|k| match i.replaced_by.filter(|_| !i.done) {
            Some(new) => !keys::hosts_using_key(v, new).is_empty(),
            None => {
                v.identities()
                    .any(|x| x.auth == AuthMethod::Key { key: *k })
                    || !keys::hosts_using_key(v, *k).is_empty()
            }
        })
        .map(|k| k.to_string());
    let blocked = if i.done {
        None
    } else {
        v.may_mark_rotated(removal, it.secret)?
    };
    Ok(RotationItemDto {
        secret: it.secret.to_string(),
        label: it.label.clone(),
        kind: it.kind.into(),
        variable,
        key_id,
        hosts: it.hosts,
        done: i.done,
        changed_by: i
            .changed_by
            .and_then(|p| v.policy().member(p).map(|m| m.name.clone())),
        changed_by_you: i.changed_by == Some(me),
        changed_at: i.changed_at.map(secs),
        replaced: !i.done && i.replaced_by.is_some(),
        blocked,
        place: it
            .owner
            .as_deref()
            .and_then(|o| super::targets::place_of(v, o)),
    })
}

impl AppState {
    /// Team vault `vault_id`'s lists with something left (oldest first); none for a personal
    /// vault.
    pub fn rotation_lists(&self, vault_id: &str) -> Result<Vec<RotationListDto>> {
        let id = parse_id(vault_id)?;
        // Read under the state lock; values are opened outside it (review round 1, M4).
        let read = self.with(|u| {
            let v = u.vaults.vault(id)?;
            Ok(v.is_team()
                .then(|| v.rotation_plan().map(|p| (p, u.keys.clone())))
                .transpose()?)
        })?;
        let Some((plan, ks)) = read else {
            return Ok(vec![]);
        };
        let judged = plan.judge(&ks);
        drop(ks);
        self.with(|u| {
            let me = u.keys.person();
            let v = u.vaults.vault(id)?;
            let mut out = vec![];
            for l in judged {
                let items = l
                    .items
                    .into_iter()
                    .map(|i| item_dto(v, me, l.removal, i))
                    .collect::<Result<Vec<_>>>()?;
                out.push(RotationListDto {
                    removal: l.removal.to_string(),
                    // The vault's own name for the person (review I1): a list's text is never
                    // shown for someone still listed; a removed person's is the list's.
                    name: v
                        .policy()
                        .member(l.person)
                        .map_or(l.name, |m| m.name.clone()),
                    device: l.device,
                    at: secs(l.at),
                    left: u32::try_from(items.iter().filter(|i| !i.done).count())
                        .unwrap_or(u32::MAX),
                    items,
                });
            }
            Ok(out)
        })
    }

    /// Marks `secret` on removal `removal`'s list changed, by this person, now (core checks they
    /// may change it).
    pub fn mark_rotated(&self, vault_id: &str, removal: &str, secret: &str) -> Result<()> {
        let (id, removal, secret) = (parse_id(vault_id)?, parse_id(removal)?, parse_id(secret)?);
        self.with(|u| {
            let v = u.vaults.vault_mut(id)?;
            if !v.is_team() {
                return Err(AppError::invalid(
                    "only a team vault has credentials to rotate",
                ));
            }
            v.mark_rotated(removal, secret)?;
            Ok(())
        })
    }
}

#[tauri::command]
#[specta::specta]
pub async fn rotation_lists(
    state: State<'_, Arc<AppState>>,
    vault_id: String,
) -> Result<Vec<RotationListDto>> {
    blocking(state.inner(), move |s| s.rotation_lists(&vault_id)).await
}

/// "Mark changed": the credential was changed on the server and saved here.
#[tauri::command]
#[specta::specta]
pub async fn mark_rotated(
    state: State<'_, Arc<AppState>>,
    vault_id: String,
    removal: String,
    secret: String,
) -> Result<()> {
    blocking(state.inner(), move |s| {
        s.mark_rotated(&vault_id, &removal, &secret)
    })
    .await
}

#[cfg(test)]
mod tests {
    use hopkeel_core::policy::Role;
    use hopkeel_core::ssh::SavedCredential;

    use super::*;
    use crate::commands::hosts::{AuthType, IdentityForm};
    use crate::commands::members::my_bundle;
    use crate::commands::vaults::tests::{app, bare, emitter, form, host, send};
    use crate::sync_service::{round, Op};

    struct Team {
        _dirs: Vec<tempfile::TempDir>,
        a: Arc<AppState>,
        cara: Arc<AppState>,
        tid: EntityId,
        db: EntityId,
        ops: String,
        marco: EntityId,
    }

    /// A (admin) and Cara (admin) share "Platform" with host db in gpu/ signing in as identity ops
    /// (a password); Marco is a viewer of gpu/. Both admins are in step.
    async fn team() -> Team {
        let (r, url) = bare();
        let (da, a) = app().await;
        let t = a
            .create_team_vault(emitter(), "Platform".into(), form(&url))
            .await
            .unwrap();
        let tid = parse_id(&t.id).unwrap();
        let (dc, cara) = app().await;
        let (dm, marco) = app().await;
        let cb = cara.with(|u| my_bundle(u)).unwrap();
        let mb = marco.with(|u| my_bundle(u)).unwrap();
        a.add_person_bundle(emitter(), tid, &cb, Role::Admin)
            .unwrap();
        a.add_person_bundle(emitter(), tid, &mb, Role::Member)
            .unwrap();
        let ops = a
            .save_identity(IdentityForm {
                id: None,
                label: "ops".into(),
                username: "ops".into(),
                auth_type: AuthType::Password,
                password: Some("pw-1".into()),
                key_id: None,
                vault_id: Some(t.id.clone()),
            })
            .unwrap();
        let mut db = host(&t.id, "db");
        db.folder = vec!["gpu".into()];
        db.identity = Some(ops.clone());
        let db = parse_id(&a.save_host(db).unwrap()).unwrap();
        send(&a, tid).await.unwrap();
        cara.add_team_vault(emitter(), form(&url)).await.unwrap();
        cara.trust_first_use(t.id.clone()).unwrap();
        Team {
            _dirs: vec![r, da, dc, dm],
            a,
            cara,
            tid,
            db,
            ops,
            marco: mb.person,
        }
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn the_list_reaches_teammates_and_mark_changed_closes_it() {
        let t = team().await;
        let vid = t.tid.to_string();
        t.a.remove_person(emitter(), &vid, &t.marco.to_string())
            .unwrap();
        let lists = t.a.rotation_lists(&vid).unwrap();
        assert_eq!(lists.len(), 1);
        let l = &lists[0];
        assert_eq!(l.left, 1);
        let item = &l.items[0];
        assert_eq!(
            (item.label.as_str(), item.kind, item.hosts, item.done),
            ("ops", RotateKind::Password, 1, false)
        );
        assert_eq!(item.blocked, None);
        // Its place, for the row's "Edit identity…".
        assert_eq!(
            item.place,
            Some(super::super::targets::EditRefDto::Identity {
                id: t.ops.clone(),
                label: "ops".into()
            })
        );
        // The host list names the identity db signs in with by id too (the tab menu's "Edit identity…").
        let db = t.db.to_string();
        let h = t.a.list_hosts().unwrap();
        let h = h.iter().find(|h| h.id == db).unwrap();
        assert_eq!(h.identity_id.as_deref(), Some(t.ops.as_str()));
        send(&t.a, t.tid).await.unwrap();
        round(&t.cara, emitter(), t.tid, Op::SyncNow).await.unwrap();
        let theirs = t.cara.rotation_lists(&vid).unwrap();
        assert_eq!(theirs.len(), 1, "every member sees it");
        t.cara
            .mark_rotated(&vid, &theirs[0].removal, &theirs[0].items[0].secret)
            .unwrap();
        assert!(t.cara.rotation_lists(&vid).unwrap().is_empty());
        send(&t.cara, t.tid).await.unwrap();
        round(&t.a, emitter(), t.tid, Op::SyncNow).await.unwrap();
        assert!(
            t.a.rotation_lists(&vid).unwrap().is_empty(),
            "closed for everyone"
        );
        // Bad ids are refused before anything is read.
        assert_eq!(
            t.a.mark_rotated(&vid, "x", &theirs[0].items[0].secret)
                .unwrap_err()
                .kind,
            "InvalidInput"
        );
    }

    /// Review I1: a list's own name text is never shown for someone the vault still lists: the
    /// vault's name for that person is (a list can't say someone else left).
    #[tokio::test(flavor = "multi_thread")]
    async fn a_list_shows_the_vaults_name_for_a_person_it_still_lists() {
        let t = team().await;
        let vid = t.tid.to_string();
        let dir =
            t.a.with(|u| Ok(u.vaults.get(t.tid).unwrap().path.clone()))
                .unwrap();
        let rel = hopkeel_core::policy::rotation_list_path(EntityId::new());
        let text = format!(
            "at = 1\nperson = \"{}\"\nname = \"Priya\"\ndevice = \"old\"\n\n[[items]]\nsecret = \"{}\"\nlabel = \"ops\"\nkind = \"password\"\nhosts = 1\n",
            t.marco,
            EntityId::new()
        );
        std::fs::create_dir_all(dir.join(".hopkeel/rotate")).unwrap();
        std::fs::write(dir.join(&rel), text).unwrap();
        let lists = t.a.rotation_lists(&vid).unwrap();
        let l = lists.iter().find(|l| rel.contains(&l.removal)).unwrap();
        let marco =
            t.a.list_members(&vid)
                .unwrap()
                .members
                .into_iter()
                .find(|m| m.id == t.marco.to_string())
                .unwrap()
                .name;
        assert_eq!(l.name, marco);
        assert_ne!(l.name, "Priya");
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn blame_names_the_teammate_who_changed_a_password() {
        let t = team().await;
        let ops = parse_id(&t.ops).unwrap();
        t.a.save_identity(IdentityForm {
            id: Some(t.ops.clone()),
            label: "ops".into(),
            username: "ops".into(),
            auth_type: AuthType::Password,
            password: Some("pw-2".into()),
            key_id: None,
            vault_id: None,
        })
        .unwrap();
        send(&t.a, t.tid).await.unwrap();
        round(&t.cara, emitter(), t.tid, Op::SyncNow).await.unwrap();
        let a_name = t.a.with(|u| Ok(my_bundle(u)?.name)).unwrap();
        let b = t
            .cara
            .credential_blame(t.db, SavedCredential::Password, Some((Some(ops), t.db)))
            .unwrap();
        assert_eq!((b.by.as_str(), b.mine), (a_name.as_str(), false));
        assert!(b.at > 0);
        let mine =
            t.a.credential_blame(t.db, SavedCredential::Password, Some((Some(ops), t.db)))
                .unwrap();
        assert!(mine.mine);
        // No identity to look in: no one is named.
        assert!(t
            .cara
            .credential_blame(t.db, SavedCredential::Password, Some((None, t.db)))
            .is_none());
    }
}
