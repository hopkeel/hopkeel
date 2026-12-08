//! Restore from a repository (0.2 T4, SS-R4, owner ruling D 2026-12-07): on a new install with no
//! device of this person left to approve it, the personal vault comes back from its repository
//! with the recovery key.
//!
//! The recovery key can't sign, so, as Recover does, the vault starts a new history on this
//! computer: one genesis anchor listing only this device, every secret re-sealed to it and the
//! recovery key. That history then replaces the repository's, which cuts the old devices off. So
//! the repository is checked first: when the personal vault lists devices that changed it
//! recently, the restore stops and names them (pair from one of them instead), and goes on only
//! once the person confirms none of them works (`replace`). A secret the recovery key can't open
//! is left as it was and named (owner ruling 2). Team vaults are added afterwards, the way they
//! are after pairing, and stay read-only until an admin re-adds this device (ruling 1).
//!
//! Trust: the repository's genesis anchor is pinned on first use, as any vault's is, and the
//! history must verify from it to a head whose only member is the person the pasted recovery key
//! belongs to. A different key changes nothing.
use std::collections::{BTreeSet, HashMap};
use std::sync::Arc;

use hopkeel_core::crypto::{KeyStore, PendingDevice, RecoveryKey};
use hopkeel_core::invite;
use hopkeel_core::model::EntityId;
use hopkeel_core::sync::transport::{ApprovedSlot, RemoteUrl};
use hopkeel_core::sync::{self as engine, SyncState};
use hopkeel_core::CoreError;
use secrecy::SecretString;
use serde::Serialize;
use specta::Type;
use tauri::{AppHandle, State};

use super::session::AppEmitter;
use super::vault::AppStatus;
use super::vaults::{
    check_form, progress, remove_under, AddTeamVaultDto, AddVaultForm, AuthDto, Signin,
};
use crate::error::{AppError, Result};
use crate::state::{blocking, guard, AppState, Emitter};
use crate::sync_service::{round, Op};

/// A device that signed a change this long ago or less counts as still in use.
const RECENT_SECS: i64 = 30 * 24 * 3600;

/// One of this person's devices that changed the personal vault recently.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Type)]
pub struct RecentDeviceDto {
    pub name: String,
    /// Unix seconds of its last change.
    pub last_change: u32,
}

/// A secret the recovery key didn't open: what references it, never its value.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Type)]
pub struct UnopenedDto {
    /// The host, key, identity or folder that uses it.
    pub label: String,
    pub kind: String,
}

/// A team vault the personal vault lists, as the restore left it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Type)]
pub struct RestoredTeamDto {
    pub name: String,
    /// The repository's server.
    pub server: String,
    /// Added (read-only until an admin re-adds this device). False: `note` says why not.
    pub added: bool,
    /// Who can approve this device: the vault's admins other than this person, else this
    /// person's admin devices by name.
    pub approvers: Vec<String>,
    pub note: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Type)]
pub struct RestoredDto {
    /// This device's name.
    pub device: String,
    pub unopened: Vec<UnopenedDto>,
    pub teams: Vec<RestoredTeamDto>,
    /// The repository now holds this computer's history. False: it couldn't be sent yet, and the
    /// personal vault offers "Replace the repository's history" as after a recovery.
    pub replaced: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Type)]
#[serde(tag = "type", content = "data")]
pub enum RestoreDto {
    /// Nothing was changed: these devices still use the vault. Pair from one of them, or
    /// confirm none works and restore again with `replace`.
    OtherDevices(Vec<RecentDeviceDto>),
    Restored(RestoredDto),
}

/// What the verified clone gives the restore.
struct Checked {
    trust: hopkeel_core::verify::TrustState,
    person: EntityId,
    recovery: String,
    recent: Vec<RecentDeviceDto>,
    /// `SHA256:` fingerprints of the person's devices the verified head lists.
    devices: BTreeSet<String>,
}

/// The restore's steps, as the board's progress list names them.
const STEPS: [&str; 5] = [
    "Connected to {host}",
    "Downloaded your personal vault",
    "Opened it with your recovery key",
    "Made a new key for {device}",
    "Re-encrypted your secrets for {device}",
];

impl AppState {
    #[expect(
        clippy::too_many_arguments,
        reason = "one call site; each is a distinct input"
    )]
    pub async fn restore_from_repository(
        self: &Arc<Self>,
        emitter: Arc<dyn Emitter>,
        passphrase: String,
        device_name: String,
        recovery_key: String,
        form: AddVaultForm,
        replace: bool,
        now: i64,
    ) -> Result<RestoreDto> {
        let passphrase = SecretString::from(passphrase);
        // The key shown in groups may be typed with spaces; the key itself has none.
        let rk = SecretString::from(recovery_key.split_whitespace().collect::<String>());
        drop(recovery_key);
        super::vault::check_new_passphrase(&passphrase)?;
        let name = device_name.trim().to_owned();
        if name.is_empty() {
            return Err(AppError::invalid("device name is required"));
        }
        if self.app_status() != AppStatus::Setup {
            return Err(AppError::new(
                "Conflict",
                "Restore only on a new install: this one is already set up",
            ));
        }
        let rk = RecoveryKey::from_secret(&rk)
            .map_err(|_| AppError::from(CoreError::WrongRecoveryKey))?;
        let (url, signin, ca) = check_form(form)?;
        if matches!(signin, Signin::Identity(_)) {
            return Err(AppError::invalid(
                "a new device signs in with the ssh agent, a token or the credential helper",
            ));
        }
        // Host key confirms work before setup, as for pairing.
        guard(&self.prompts).open = true;
        let at = url.clone();
        let step = |n: usize| {
            let host = match RemoteUrl::parse(&at) {
                Ok(RemoteUrl::Ssh { host, .. } | RemoteUrl::Https { host, .. }) => host,
                _ => at.clone(),
            };
            let label = STEPS[n - 1]
                .replace("{host}", &host)
                .replace("{device}", &name);
            progress(&*emitter, &at, u32::try_from(n).unwrap_or(0), &label);
        };
        let helper = ApprovedSlot::default();
        let ctx = self
            .transport(emitter.clone(), &url, &signin, ca.clone(), true, &helper)
            .await?;
        step(1);
        let dir = self
            .paths
            .teams
            .join(format!("pending-{}", EntityId::new()));
        let d = dir.clone();
        let recipient = rk.recipient().to_string();
        let checked = blocking(self, move |_| {
            let remote = engine::remote(ctx, None);
            let mut c = engine::clone_remote(&*remote, &d, None)?;
            verify_clone(&mut c, &recipient, now)
        })
        .await;
        let checked = match checked {
            Ok(c) if replace || c.recent.is_empty() => c,
            Ok(c) => {
                remove_under(&self.paths.teams, &dir);
                return Ok(RestoreDto::OtherDevices(c.recent));
            }
            Err(e) => {
                remove_under(&self.paths.teams, &dir);
                return Err(e);
            }
        };
        step(2);
        let n = name.clone();
        // scrypt (sealing the device key): on the blocking pool (RS-11).
        let pending = blocking(self, move |_| {
            #[cfg(test)]
            let p = PendingDevice::new_with_work_factor(&passphrase, &n, 1);
            #[cfg(not(test))]
            let p = PendingDevice::new(&passphrase, &n);
            Ok(p?)
        })
        .await;
        let pending = match pending {
            Ok(p) => p,
            Err(e) => {
                remove_under(&self.paths.teams, &dir);
                return Err(e);
            }
        };
        let Checked {
            trust,
            person,
            recovery,
            devices,
            ..
        } = checked;
        let vid = trust.vault;
        blocking(self, move |s| {
            s.become_paired(dir, trust, person, &recovery, pending, url, signin, ca)
        })
        .await?;
        step(3);
        step(4);
        let unopened = blocking(self, move |s| s.restore_reenrol(&rk)).await?;
        step(5);
        guard(&self.helper_creds).insert(vid, helper);
        // This history replaces the repository's: a round sees it rewritten, then it is sent.
        let replaced = match round(self, emitter.clone(), vid, Op::SyncNow).await {
            Ok(_) => self
                .push_my_version(emitter.clone(), &vid.to_string(), true)
                .await
                .is_ok_and(|st| matches!(st, super::vaults::SyncStateDto::UpToDate)),
            Err(_) => false,
        };
        let teams = self.restore_team_vaults(emitter, &devices).await;
        Ok(RestoreDto::Restored(RestoredDto {
            device: name,
            unopened,
            teams,
            replaced,
        }))
    }

    /// Adds every team vault the personal vault lists, as after pairing (sign-in only, the
    /// token that follows the person), counting the person's devices from before the restore
    /// (`old`) as their own when comparing admins. A vault whose admins changed since it was
    /// added, or that signs in with a Keychain identity, is left for Settings › Vaults.
    async fn restore_team_vaults(
        self: &Arc<Self>,
        emitter: Arc<dyn Emitter>,
        old: &BTreeSet<String>,
    ) -> Vec<RestoredTeamDto> {
        let Ok(listed) = blocking(self, |s| s.listed_team_vaults()).await else {
            return vec![];
        };
        let mut out = vec![];
        for l in listed {
            let server = match RemoteUrl::parse(&l.url) {
                Ok(RemoteUrl::Ssh { host, .. } | RemoteUrl::Https { host, .. }) => host,
                _ => l.url.clone(),
            };
            let mut row = RestoredTeamDto {
                name: l.name.clone(),
                server,
                added: false,
                approvers: vec![],
                note: None,
            };
            let auth = match l.auth_kind.as_str() {
                "agent" => Some(AuthDto::Agent),
                "credential_helper" => Some(AuthDto::CredentialHelper),
                "token" if l.token_named => Some(AuthDto::Token),
                _ => None,
            };
            let Some(auth) = auth else {
                row.note = Some("Add it from Settings › Vaults and sign in there.".into());
                out.push(row);
                continue;
            };
            let form = AddVaultForm {
                url: l.url,
                auth,
                ca_pem: l.ca_pem,
                token: None,
            };
            match self
                .add_team_vault_checked_as(emitter.clone(), form, old.clone())
                .await
            {
                Ok(AddTeamVaultDto::Added { steps, .. }) => {
                    row.added = true;
                    let others: BTreeSet<String> = steps
                        .admins
                        .iter()
                        .filter(|a| !old.contains(&a.fingerprint))
                        .map(|a| a.name.clone())
                        .collect();
                    row.approvers = if others.is_empty() {
                        steps
                            .admins
                            .iter()
                            .map(|a| a.device.clone())
                            .collect::<BTreeSet<_>>()
                    } else {
                        others
                    }
                    .into_iter()
                    .collect();
                }
                Ok(AddTeamVaultDto::Trust(dto)) => {
                    let id = dto.vault_id;
                    let _ = blocking(self, move |s| s.cancel_vault_setup(id)).await;
                    row.note = Some(
                        "Its admins changed since it was added. Add it from Settings › Vaults to check them."
                            .into(),
                    );
                }
                Err(e) => row.note = Some(format!("Not added: {}.", e.message)),
            }
            out.push(row);
        }
        out
    }

    /// The personal vault (placed by `become_paired`, this device not in it yet) starts again
    /// listing only this device, its secrets re-sealed with the recovery key, and this device's
    /// trust is reset to the new anchor. Team vaults say why they are read-only until an admin
    /// re-adds this device. If this fails, the app is unlocked on a vault it can't change; locking
    /// and Recover (which re-enrols the same way) repairs it.
    fn restore_reenrol(&self, rk: &RecoveryKey) -> Result<Vec<UnopenedDto>> {
        let _writer = guard(&self.key_file_lock);
        KeyStore::mark_recovered(&self.paths.keys);
        self.with(|u| {
            let keys = u.keys.clone();
            let pid = u.vaults.personal().id();
            let o = u
                .vaults
                .get_mut(pid)
                .ok_or_else(|| AppError::new("Internal", "the personal vault is not open"))?;
            let (genesis, unopened) = o.vault.regenesis_carry_on(rk.identity())?;
            let mut trust = engine::creator_trust(pid, &*keys);
            let store = o
                .vault
                .store()
                .ok_or_else(|| AppError::new("Internal", "the personal vault has no history"))?;
            let a = hopkeel_core::verify::advance(store, &mut trust, &genesis)?;
            if a.new_head.as_ref() != Some(&genesis) {
                return Err(AppError::new(
                    "Internal",
                    "the restored personal vault does not verify",
                ));
            }
            trust.save(&self.paths.trust)?;
            o.trust = Some(trust);
            Ok(unopened
                .into_iter()
                .map(|x| UnopenedDto {
                    label: x.label,
                    kind: x.kind,
                })
                .collect())
        })
    }
}

/// Pins the clone's genesis anchor, checks its history out to the verified head, and finds the
/// person `recovery` belongs to: the head's only member, so a team vault is never taken for a
/// personal one. Their devices that signed a change in the last `RECENT_SECS` before `now`.
fn verify_clone(c: &mut engine::Cloned, recovery: &str, now: i64) -> Result<Checked> {
    let anchor = c
        .first_use
        .anchor_signer
        .clone()
        .ok_or_else(|| AppError::new("Forbidden", "the vault's anchor names no device"))?;
    let mut trust = invite::pin_trust(c.vault, &c.first_use, &anchor)?;
    let out = engine::checkout_trusted(&mut *c.store, &mut trust, false)?;
    let head = trust
        .trusted_head
        .clone()
        .filter(|_| out.state != SyncState::HistoryRewritten)
        .ok_or_else(|| {
            AppError::new(
                "Forbidden",
                "this vault's history doesn't verify from its anchor",
            )
        })?;
    let policy = engine::policy_at(&*c.store, &head)?;
    // A personal vault is always made under this name and never renamed (only team vaults are);
    // its only member is its person.
    let name = c
        .store
        .read_at(&head, hopkeel_core::policy::META_FILE)?
        .and_then(|b| String::from_utf8(b).ok())
        .and_then(|t| t.parse::<toml::Table>().ok())
        .and_then(|t| t.get("name")?.as_str().map(str::to_owned));
    let (Some("personal"), [m]) = (name.as_deref(), policy.members.as_slice()) else {
        return Err(AppError::new(
            "NotPersonal",
            "That repository holds a team vault. Restore needs your personal vault's repository.",
        ));
    };
    if m.recovery.trim() != recovery {
        return Err(CoreError::WrongRecoveryKey.into());
    }
    let mut last: HashMap<EntityId, i64> = HashMap::new();
    for id in c.store.range(None, &head)? {
        if let Some(Ok(s)) = hopkeel_core::change::extract(&c.store.message(&id)?) {
            let t = last.entry(s.manifest.device).or_insert(i64::MIN);
            *t = (*t).max(s.manifest.time);
        }
    }
    let mut recent: Vec<RecentDeviceDto> = m
        .devices
        .iter()
        .filter_map(|d| {
            let t = *last.get(&d.id)?;
            (now.saturating_sub(t) <= RECENT_SECS).then(|| RecentDeviceDto {
                name: d.name.clone(),
                last_change: u32::try_from(t.max(0)).unwrap_or(u32::MAX),
            })
        })
        .collect();
    recent.sort_by_key(|d| std::cmp::Reverse(d.last_change));
    let devices = m
        .devices
        .iter()
        .filter_map(|d| ssh_key::PublicKey::from_openssh(&d.ssh).ok())
        .map(|k| k.fingerprint(ssh_key::HashAlg::Sha256).to_string())
        .collect();
    Ok(Checked {
        trust,
        person: m.id,
        recovery: m.recovery.clone(),
        recent,
        devices,
    })
}

fn unix_now() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| i64::try_from(d.as_secs()).unwrap_or(i64::MAX))
}

/// Restore from a repository: the personal vault comes back with the recovery key (see the
/// module doc). Only from the start screen.
#[tauri::command]
#[specta::specta]
pub async fn restore_from_repository(
    app: AppHandle,
    state: State<'_, Arc<AppState>>,
    passphrase: String,
    device_name: String,
    recovery_key: String,
    form: AddVaultForm,
    replace: bool,
) -> Result<RestoreDto> {
    let emitter: Arc<dyn Emitter> = Arc::new(AppEmitter(app));
    state
        .inner()
        .restore_from_repository(
            emitter,
            passphrase,
            device_name,
            recovery_key,
            form,
            replace,
            unix_now(),
        )
        .await
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::commands::devices::tests::{fresh, personal_id, world, World, PASS};
    use crate::commands::vaults::tests::{emitter, form, host, send};
    use crate::commands::vaults::ReadOnlyReason;
    use hopkeel_core::change::Signer;
    use secrecy::ExposeSecret;

    const DAY: i64 = 24 * 3600;

    async fn restore(w: &World, replace: bool, now: i64) -> Result<RestoreDto> {
        w.b.restore_from_repository(
            emitter(),
            PASS.into(),
            "home-pc".into(),
            w.rk.clone(),
            form(&w.purl),
            replace,
            now,
        )
        .await
    }

    /// The remote's personal branch tip.
    fn remote_tip(url: &str) -> String {
        let out = std::process::Command::new("git")
            .args(["--git-dir", url, "rev-parse", "refs/heads/main"])
            .output()
            .unwrap();
        String::from_utf8(out.stdout).unwrap().trim().to_owned()
    }

    fn pending_dirs(s: &AppState) -> usize {
        std::fs::read_dir(&s.paths.teams).map_or(0, |rd| {
            rd.flatten()
                .filter(|e| e.file_name().to_string_lossy().starts_with("pending-"))
                .count()
        })
    }

    fn restored(out: RestoreDto) -> RestoredDto {
        match out {
            RestoreDto::Restored(r) => r,
            RestoreDto::OtherDevices(d) => panic!("asked about {d:?}"),
        }
    }

    /// No device changed the vault in the last 30 days: straight to restore. The vault, its
    /// hosts and its secrets come back on the new device, which the vault now lists alone, and
    /// its history replaces the repository's.
    #[tokio::test(flavor = "multi_thread")]
    async fn with_no_recent_device_the_personal_vault_comes_straight_back() {
        let w = world().await;
        let pid = personal_id(&w.a);
        w.a.save_host(host(&pid.to_string(), "web")).unwrap();
        send(&w.a, pid).await.unwrap();
        let r = restored(restore(&w, false, unix_now() + 40 * DAY).await.unwrap());
        assert_eq!(r.device, "home-pc");
        assert!(r.unopened.is_empty(), "{r:?}");
        assert!(r.replaced, "{r:?}");
        assert_eq!(w.b.app_status(), AppStatus::Unlocked);
        assert_eq!(personal_id(&w.b), pid, "the same vault");
        w.b.with(|u| {
            let v = u.vaults.personal();
            assert!(v.hosts().any(|(_, h)| h.label == "web"));
            assert_eq!(v.get_secret(w.secret, &u.keys)?.expose_secret(), "pw-1");
            let m = v.policy().member(u.keys.person()).unwrap();
            assert_eq!(
                m.devices
                    .iter()
                    .map(|d| d.name.as_str())
                    .collect::<Vec<_>>(),
                ["home-pc"]
            );
            let st = v.store().unwrap();
            let head = st.head()?.unwrap();
            let tip = hopkeel_core::store::ChangeId(remote_tip(&w.purl));
            assert!(
                st.is_ancestor(&tip, &head)?,
                "the repository holds the new history"
            );
            Ok(())
        })
        .unwrap();
        assert_eq!(pending_dirs(&w.b), 0);
    }

    /// A device that changed the vault recently stops the restore before anything is written:
    /// it is named, so the person can pair from it instead.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_recent_device_is_named_and_nothing_changes() {
        let w = world().await;
        let before = remote_tip(&w.purl);
        let out = restore(&w, false, unix_now()).await.unwrap();
        let RestoreDto::OtherDevices(d) = out else {
            panic!("restored without asking: {out:?}");
        };
        assert_eq!(
            d.iter().map(|d| d.name.as_str()).collect::<Vec<_>>(),
            ["test"]
        );
        assert_eq!(w.b.app_status(), AppStatus::Setup);
        assert_eq!(remote_tip(&w.purl), before);
        assert_eq!(pending_dirs(&w.b), 0);
        assert!(!w.b.paths.vault.exists());
    }

    /// Confirmed that none of them works: the restore replaces the repository's history, which
    /// cuts the old device off.
    #[tokio::test(flavor = "multi_thread")]
    async fn confirmed_the_restore_replaces_the_history() {
        let w = world().await;
        let before = remote_tip(&w.purl);
        let r = restored(restore(&w, true, unix_now()).await.unwrap());
        assert!(r.replaced, "{r:?}");
        assert_ne!(remote_tip(&w.purl), before);
        let pid = personal_id(&w.a);
        let st = crate::sync_service::round(&w.a, emitter(), pid, crate::sync_service::Op::SyncNow)
            .await
            .unwrap();
        assert!(
            matches!(st, crate::commands::vaults::SyncStateDto::HistoryRewritten),
            "the old device is cut off: {st:?}"
        );
    }

    /// Someone else's recovery key changes nothing.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_wrong_recovery_key_changes_nothing() {
        let w = world().await;
        let (_d, other) = fresh();
        let rk: String = serde_json::from_value(
            serde_json::to_value(other.setup(PASS.into(), "x".into()).unwrap()).unwrap(),
        )
        .unwrap();
        let e =
            w.b.restore_from_repository(
                emitter(),
                PASS.into(),
                "home-pc".into(),
                rk,
                form(&w.purl),
                true,
                unix_now(),
            )
            .await
            .unwrap_err();
        assert_eq!(e.kind, "WrongRecoveryKey", "{e:?}");
        assert_eq!(w.b.app_status(), AppStatus::Setup);
        assert_eq!(pending_dirs(&w.b), 0);
    }

    /// A team vault's repository is never taken for the personal one.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_team_vaults_repository_is_refused() {
        let w = world().await;
        let e =
            w.b.restore_from_repository(
                emitter(),
                PASS.into(),
                "home-pc".into(),
                w.rk.clone(),
                form(&w.turl),
                true,
                unix_now(),
            )
            .await
            .unwrap_err();
        assert_eq!(e.kind, "NotPersonal", "{e:?}");
        assert_eq!(w.b.app_status(), AppStatus::Setup);
    }

    /// Owner ruling 1: the restored device's team vault is added without the trust prompt, and
    /// read-only (the recovered reason) until an admin re-adds this device; then it opens.
    #[tokio::test(flavor = "multi_thread")]
    async fn team_vaults_are_added_read_only_then_open_after_an_admin_approves() {
        let w = world().await;
        let tid: EntityId = w.tid.parse().unwrap();
        let team_secret =
            w.a.with(|u| {
                Ok(u.vaults
                    .vault_mut(tid)?
                    .put_secret(SecretString::from("team-pw"), &[])?
                    .0)
            })
            .unwrap();
        send(&w.a, tid).await.unwrap();
        // Marco, another admin of the team vault.
        let (dm, marco) = crate::commands::vaults::tests::app().await;
        let file = dm.path().join("marco.hopkeel-keys");
        let file = file.to_str().unwrap().to_owned();
        marco.export_my_keys(&file, Some("Marco")).unwrap();
        w.a.add_person(
            emitter(),
            &w.tid,
            &file,
            crate::commands::members::MemberRole::Admin,
        )
        .unwrap();
        send(&w.a, tid).await.unwrap();
        crate::sync_service::round(&w.a, emitter(), tid, crate::sync_service::Op::SyncNow)
            .await
            .unwrap();
        // Ana's personal vault records the admins as they are now.
        crate::sync_service::round(
            &w.a,
            emitter(),
            personal_id(&w.a),
            crate::sync_service::Op::SyncNow,
        )
        .await
        .unwrap();
        marco
            .add_team_vault(emitter(), form(&w.turl))
            .await
            .unwrap();
        marco.trust_first_use(w.tid.clone()).unwrap();
        let r = restored(restore(&w, true, unix_now()).await.unwrap());
        assert_eq!(
            r.teams,
            [RestoredTeamDto {
                name: "Platform".into(),
                server: w.turl.clone(),
                added: true,
                approvers: vec!["Marco".into()],
                note: None,
            }]
        );
        let vault =
            w.b.list_vaults()
                .unwrap()
                .into_iter()
                .find(|v| v.id == w.tid)
                .unwrap();
        assert!(vault.read_only);
        assert!(
            matches!(
                vault.read_only_reason,
                Some(ReadOnlyReason::Recovered { .. })
            ),
            "{:?}",
            vault.read_only_reason
        );
        // The admin approves: re-adds this device from its key file.
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("home-pc.hopkeel-keys");
        let file = file.to_str().unwrap();
        w.b.export_my_keys(file, None).unwrap();
        crate::sync_service::round(&marco, emitter(), tid, crate::sync_service::Op::SyncNow)
            .await
            .unwrap();
        let p = marco.preview_replace_devices(&w.tid, file).unwrap();
        marco
            .replace_devices(emitter(), &w.tid, file, &p.digest)
            .unwrap();
        send(&marco, tid).await.unwrap();
        crate::sync_service::round(&w.b, emitter(), tid, crate::sync_service::Op::SyncNow)
            .await
            .unwrap();
        let row =
            w.b.list_vaults()
                .unwrap()
                .into_iter()
                .find(|v| v.id == w.tid)
                .unwrap();
        assert!(!row.read_only, "{row:?}");
        let opened =
            w.b.with(|u| Ok(u.vaults.vault_mut(tid)?.get_secret(team_secret, &u.keys)?))
                .unwrap();
        assert_eq!(opened.expose_secret(), "team-pw");
    }

    /// A device of this person's that the team vault lists but the restored personal vault
    /// never did is still a change: that vault isn't added without asking.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_team_device_the_old_personal_vault_never_listed_is_still_a_change() {
        let w = world().await;
        let tid: EntityId = w.tid.parse().unwrap();
        let stranger = ssh_key::PrivateKey::random(
            &mut ssh_key::rand_core::OsRng,
            ssh_key::Algorithm::Ed25519,
        )
        .unwrap();
        w.a.with(|u| {
            let person = u.keys.person();
            let v = u.vaults.vault_mut(tid)?;
            let mut m = v.policy().member(person).unwrap().clone();
            let mut d = m.devices[0].clone();
            d.id = EntityId::new();
            d.name = "not mine".into();
            d.ssh = stranger.public_key().to_openssh().unwrap();
            m.devices.push(d);
            v.put_members(&m)?;
            Ok(())
        })
        .unwrap();
        send(&w.a, tid).await.unwrap();
        let r = restored(restore(&w, true, unix_now()).await.unwrap());
        assert!(!r.teams[0].added, "{r:?}");
        assert!(r.teams[0]
            .note
            .as_deref()
            .unwrap()
            .contains("admins changed"));
        assert!(w.b.list_vaults().unwrap().iter().all(|v| v.id != w.tid));
    }
}
