//! One-time invites (M3-R20). The admin's device keeps its pending invites in
//! `<data>/invites.toml`, codes hashed (`K(code)`), never committed. Each admin sync round looks
//! for join requests on the remote and matches them; a match becomes a "<name> wants to join"
//! action item (`JOIN_EVENT`) carrying the joiner's name, device and fingerprint. Approve is one
//! signed change (member, grants and re-encryption), then the invite is marked used, then the
//! request ref is deleted once the change is pushed. The joiner's side is `join_vault`.
use std::collections::HashMap;
use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::{SystemTime, UNIX_EPOCH};

use hopkeel_core::invite::{self, Invite, InviteCode, InviteGrant, InviteText, Match};
use hopkeel_core::keybundle::KeyBundle;
use hopkeel_core::model::EntityId;
use hopkeel_core::policy::Role;
use hopkeel_core::store::GitStore;
use hopkeel_core::sync::{GitRemote, SyncProvider};
use hopkeel_core::vault::access_area;
use secrecy::ExposeSecret;
use serde::{Deserialize, Serialize};
use specta::Type;
use ssh_key::HashAlg;
use tauri::{AppHandle, State};

use super::members::{my_bundle, rules_of, AccessRuleDto, ReencryptPlanDto};
use super::session::AppEmitter;
use super::vaults::{AddVaultForm, AuthDto, VaultSummaryDto};
use crate::error::{AppError, Result};
use crate::registry::Registry;
use crate::state::{blocking, guard, parse_id, AppState, Emitter, OpenVault};

/// One per join request newly matched to this device's invite (`JoinRequestEvent`).
pub const JOIN_EVENT: &str = "join-request";

#[derive(Default, Serialize, Deserialize)]
struct InviteFile {
    #[serde(rename = "invite", default)]
    invites: Vec<Invite>,
}

/// A missing file holds no invites; one that does not parse is an error (never reset).
fn load(path: &Path) -> Result<Vec<Invite>> {
    match std::fs::read_to_string(path) {
        Ok(t) => toml::from_str::<InviteFile>(&t)
            .map(|f| f.invites)
            .map_err(|e| AppError::new("Parse", format!("invites.toml: {}", e.message()))),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(vec![]),
        Err(e) => Err(e.into()),
    }
}

/// Written to a temp file and renamed over, owner-only on Unix.
fn save(path: &Path, invites: &[Invite]) -> Result<()> {
    let body = toml::to_string(&InviteFile {
        invites: invites.to_vec(),
    })
    .map_err(|e| AppError::new("Internal", e.to_string()))?;
    if let Some(d) = path.parent() {
        std::fs::create_dir_all(d)?;
    }
    let tmp = path.with_extension("toml.tmp");
    let mut o = std::fs::OpenOptions::new();
    o.write(true).create(true).truncate(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut o, 0o600);
    std::io::Write::write_all(&mut o.open(&tmp)?, body.as_bytes())?;
    std::fs::rename(&tmp, path)?;
    Ok(())
}

fn now() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| i64::try_from(d.as_secs()).unwrap_or(i64::MAX))
}

fn secs(t: i64) -> u32 {
    u32::try_from(t.max(0)).unwrap_or(u32::MAX)
}

/// A request matched to one of this device's invites: its bytes stay in Rust, so Approve
/// re-checks them and never takes a bundle from the webview.
struct Held {
    vault: EntityId,
    invite: EntityId,
    bytes: Vec<u8>,
    bundle: KeyBundle,
}

/// `refs/hopkeel/join/<id>/request` → `<id>` (what the webview names a request by).
fn request_id(name: &str) -> String {
    name.trim_start_matches(invite::JOIN_PREFIX)
        .trim_end_matches("/request")
        .to_owned()
}

#[derive(Default)]
pub struct Joins {
    /// Serialises the read-modify-write of `invites.toml`.
    file: Mutex<()>,
    /// By request ref: one invite can have several (its text reached more than one person).
    matched: Mutex<HashMap<String, Held>>,
    /// Matched since the last round's events went out.
    fresh: Mutex<Vec<JoinRequestEvent>>,
}

impl Joins {
    pub fn clear(&self) {
        guard(&self.matched).clear();
        guard(&self.fresh).clear();
    }

    /// The events of requests matched since the last call.
    pub fn take_fresh(&self) -> Vec<JoinRequestEvent> {
        std::mem::take(&mut *guard(&self.fresh))
    }

    /// Reads `invites.toml`, lets `f` change it, and saves it when `f` says so.
    fn edit<T>(
        &self,
        path: &Path,
        f: impl FnOnce(&mut Vec<Invite>) -> Result<(T, bool)>,
    ) -> Result<T> {
        let _l = guard(&self.file);
        let mut all = load(path)?;
        let (out, changed) = f(&mut all)?;
        if changed {
            save(path, &all)?;
        }
        Ok(out)
    }
}

/// Shown once, at creation: the code and the invite text carrying it (both secret).
#[derive(Serialize, Type)]
pub struct InviteCreatedDto {
    pub id: String,
    /// `XXXXX-XXXXX`.
    pub code: String,
    /// `hopkeel://join?v=1&url=…&admin=…&code=…`.
    pub text: String,
    /// Unix seconds.
    pub expires: u32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Type)]
#[serde(rename_all = "lowercase")]
pub enum InviteState {
    Pending,
    Used,
    Expired,
}

/// Who asks to join, for the admin to confirm (M3-R20): name, device and fingerprint.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Type)]
pub struct JoinRequestDto {
    /// Which request Approve adds.
    pub request_id: String,
    pub name: String,
    pub device: String,
    pub devices: u32,
    /// The first device's `SHA256:` fingerprint.
    pub fingerprint: String,
}

/// A pending invite: never its code.
#[derive(Debug, Clone, Serialize, Type)]
pub struct InviteDto {
    pub id: String,
    pub vault_id: String,
    pub rules: Vec<AccessRuleDto>,
    pub created: u32,
    pub expires: u32,
    pub state: InviteState,
    /// Matched join requests waiting for Approve (more than one: the text reached several people).
    pub requests: Vec<JoinRequestDto>,
}

/// "<name> wants to join <vault> · Approve".
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Type)]
pub struct JoinRequestEvent {
    pub vault_id: String,
    pub vault_name: String,
    pub invite_id: String,
    pub request: JoinRequestDto,
}

fn request_dto(name: &str, b: &KeyBundle) -> JoinRequestDto {
    let first = b.devices.first();
    JoinRequestDto {
        request_id: request_id(name),
        name: b.name.clone(),
        device: first.map(|d| d.name.clone()).unwrap_or_default(),
        devices: u32::try_from(b.devices.len()).unwrap_or(u32::MAX),
        fingerprint: first
            .and_then(|d| ssh_key::PublicKey::from_openssh(&d.ssh).ok())
            .map(|k| k.fingerprint(HashAlg::Sha256).to_string())
            .unwrap_or_default(),
    }
}

fn rules_dto(g: &[InviteGrant]) -> Vec<AccessRuleDto> {
    g.iter()
        .map(|g| AccessRuleDto {
            area: g.area.clone(),
            level: g.level.into(),
        })
        .collect()
}

/// After an admin's sync round of `o`: deletes the request refs of approvals now pushed
/// (`pushed`), then fetches join requests and matches them against this device's live invites
/// for the vault. Out-of-date, junk, and used- or expired-invite requests are deleted; requests no
/// invite of this device's matches are left alone (another admin's). Fetches nothing without a
/// live invite here. Never fails the round: a problem is left for the next one.
pub(crate) fn after_sync<P: SyncProvider<Store = GitStore>>(
    s: &AppState,
    o: &OpenVault,
    remote: &P,
    pushed: bool,
) {
    let v = &o.vault;
    if v.read_only() || v.check_admin().is_err() {
        return;
    }
    let vault = v.id();
    let t = now();
    let Ok(mine) = load(&s.paths.invites) else {
        return;
    };
    let mine: Vec<Invite> = mine.into_iter().filter(|i| i.vault == vault).collect();
    // The approval is on the remote: its request goes.
    if pushed {
        for inv in mine.iter().filter(|i| i.used) {
            if let Some(name) = &inv.request {
                if remote.delete_ref(name).is_ok() {
                    let _ = s.joins.edit(&s.paths.invites, |all| {
                        all.iter_mut()
                            .filter(|i| i.id == inv.id)
                            .for_each(|i| i.request = None);
                        Ok(((), true))
                    });
                }
            }
        }
    }
    if !mine.iter().any(|i| i.live(t)) {
        return;
    }
    let Ok(mut store) = GitStore::open(&o.path) else {
        return;
    };
    let Ok(refs) = remote.fetch_refs(&mut store, invite::JOIN_PREFIX) else {
        return;
    };
    // Requests gone from the remote are no longer offered.
    guard(&s.joins.matched).retain(|n, h| h.vault != vault || refs.iter().any(|(r, _)| r == n));
    for (name, bytes) in refs {
        match invite::match_request(&name, &bytes, &mine, t) {
            Match::Invite(i, req) => {
                let inv = &mine[i];
                let mut matched = guard(&s.joins.matched);
                if matched.contains_key(&name) {
                    continue;
                }
                guard(&s.joins.fresh).push(JoinRequestEvent {
                    vault_id: vault.to_string(),
                    vault_name: v.name().to_owned(),
                    invite_id: inv.id.to_string(),
                    request: request_dto(&name, &req.bundle),
                });
                matched.insert(
                    name,
                    Held {
                        vault,
                        invite: inv.id,
                        bytes,
                        bundle: req.bundle,
                    },
                );
            }
            // An approved request goes only once its approval is pushed (above).
            Match::Delete if mine.iter().any(|i| i.request.as_deref() == Some(&name)) => {}
            Match::Delete => {
                let _ = remote.delete_ref(&name);
            }
            Match::Ignore => {}
        }
    }
}

impl AppState {
    /// A new invite to team vault `vault_id` with folder access `rules` (as a member). Only an
    /// admin (checked in the core). The code and text come back once and are never stored.
    pub fn create_invite(
        &self,
        vault_id: &str,
        rules: &[AccessRuleDto],
    ) -> Result<InviteCreatedDto> {
        let id = parse_id(vault_id)?;
        let mut grants = vec![];
        for (area, level) in rules_of(rules) {
            let area = access_area(&area)?;
            if grants.iter().any(|g: &InviteGrant| g.area == area) {
                return Err(AppError::invalid(format!("{area} has two rules")));
            }
            grants.push(InviteGrant { area, level });
        }
        let entry = Registry::load(&self.paths.registry)?
            .get(id)
            .cloned()
            .ok_or_else(|| AppError::invalid("only a team vault with a remote has invites"))?;
        let admin_fp = self.with(|u| {
            let o = u
                .vaults
                .get(id)
                .ok_or_else(|| AppError::invalid("unknown vault"))?;
            if o.vault.read_only() {
                return Err(AppError::new(
                    "ReadOnlyVault",
                    "this vault is read-only here",
                ));
            }
            o.vault.check_admin()?;
            let head = o
                .trust
                .as_ref()
                .and_then(|t| t.trusted_head.clone())
                .ok_or_else(|| AppError::new("Conflict", "sync this vault first"))?;
            let store = o
                .vault
                .store()
                .ok_or_else(|| AppError::invalid("this vault has no history"))?;
            // The pin the joiner checks: the key that signed the vault's anchor.
            hopkeel_core::verify::first_use(store, &head, None)?
                .anchor_signer
                .ok_or_else(|| {
                    AppError::new("Conflict", "the vault's anchor names no admin device")
                })
        })?;
        let code = InviteCode::generate();
        let inv = Invite::new(id, &code, grants, now());
        let out = InviteCreatedDto {
            id: inv.id.to_string(),
            code: code.shown().expose_secret().to_owned(),
            text: invite::invite_text(&entry.url, entry.ca_pem.as_deref(), &admin_fp, &code)
                .expose_secret()
                .to_owned(),
            expires: secs(inv.expires),
        };
        self.joins.edit(&self.paths.invites, |all| {
            // Expired or used invites older than a week are no longer worth keeping.
            let t = now();
            all.retain(|i| {
                i.expires.saturating_add(invite::LIFETIME_SECS) > t || i.request.is_some()
            });
            all.push(inv);
            Ok(((), true))
        })?;
        Ok(out)
    }

    pub fn list_invites(&self, vault_id: &str) -> Result<Vec<InviteDto>> {
        let id = parse_id(vault_id)?;
        self.with(|_| Ok(()))?;
        let t = now();
        let all = load(&self.paths.invites)?;
        let matched = guard(&self.joins.matched);
        Ok(all
            .iter()
            .filter(|i| i.vault == id)
            .map(|i| InviteDto {
                id: i.id.to_string(),
                vault_id: i.vault.to_string(),
                rules: rules_dto(&i.grants),
                created: secs(i.created),
                expires: secs(i.expires),
                state: if i.used {
                    InviteState::Used
                } else if i.live(t) {
                    InviteState::Pending
                } else {
                    InviteState::Expired
                },
                requests: matched
                    .iter()
                    .filter(|(_, h)| h.invite == i.id && i.live(t))
                    .map(|(n, h)| request_dto(n, &h.bundle))
                    .collect(),
            })
            .collect())
    }

    /// Deletes an invite: its code stops working at once.
    pub fn revoke_invite(&self, invite_id: &str) -> Result<()> {
        let id = parse_id(invite_id)?;
        self.with(|_| Ok(()))?;
        guard(&self.joins.matched).retain(|_, h| h.invite != id);
        self.joins.edit(&self.paths.invites, |all| {
            let n = all.len();
            all.retain(|i| i.id != id);
            if all.len() == n {
                return Err(AppError::not_found("invite"));
            }
            Ok(((), true))
        })
    }

    /// Approves join request `request_id` (the one whose name, device and fingerprint the admin
    /// confirmed), matched to invite `invite_id`: re-checked here against the held bytes, then one
    /// signed change (member, the invite's grants and re-encryption), then the invite is marked
    /// used and its other requests dropped. The request ref is deleted after the next round
    /// pushes the change.
    pub fn approve_join(
        &self,
        emitter: Arc<dyn Emitter>,
        vault_id: &str,
        invite_id: &str,
        request_id: &str,
        confirm: bool,
    ) -> Result<ReencryptPlanDto> {
        let (vault, id) = (parse_id(vault_id)?, parse_id(invite_id)?);
        if !confirm {
            return Err(AppError::invalid("confirm who is joining first"));
        }
        let inv = load(&self.paths.invites)?
            .into_iter()
            .find(|i| i.id == id && i.vault == vault)
            .ok_or_else(|| AppError::not_found("invite"))?;
        let (name, bundle) = {
            let name = format!("{}{request_id}/request", invite::JOIN_PREFIX);
            let matched = guard(&self.joins.matched);
            let h = matched
                .get(&name)
                .filter(|h| h.vault == vault && h.invite == id)
                .ok_or_else(|| AppError::not_found("join request"))?;
            match invite::match_request(&name, &h.bytes, std::slice::from_ref(&inv), now()) {
                Match::Invite(_, r) if r.bundle == h.bundle => (name.clone(), r.bundle),
                _ => {
                    return Err(AppError::new(
                        "Conflict",
                        "this invite was used, revoked or has expired",
                    ))
                }
            }
        };
        let rules: Vec<AccessRuleDto> = rules_dto(&inv.grants);
        let plan = self.add_person_bundle(emitter, vault, &bundle, Role::Member, &rules)?;
        guard(&self.joins.matched).retain(|_, h| h.invite != id);
        self.joins.edit(&self.paths.invites, |all| {
            for i in all.iter_mut().filter(|i| i.id == id) {
                i.used = true;
                i.request = Some(name.clone());
            }
            Ok(((), true))
        })?;
        Ok(plan)
    }

    /// Joins the team vault an invite names: clones it with the user's own git sign-in, stops
    /// unless the vault's anchor was signed by the invite's admin, pushes the join request (the
    /// code never leaves this device), then trusts and lists the vault, read-only until approved.
    pub async fn join_vault(
        self: &Arc<Self>,
        emitter: Arc<dyn Emitter>,
        invite: InviteText,
        auth: AuthDto,
        token: Option<String>,
    ) -> Result<VaultSummaryDto> {
        let form = AddVaultForm {
            url: invite.url.clone(),
            auth,
            ca_pem: invite.ca.clone(),
            token,
        };
        let fu = self.add_team_vault(emitter.clone(), form).await?;
        let id = parse_id(&fu.vault_id)?;
        let res = self.join_setup(emitter, id, &invite).await;
        if res.is_err() {
            let _ = self.cancel_vault_setup(id.to_string());
        }
        res
    }

    async fn join_setup(
        self: &Arc<Self>,
        emitter: Arc<dyn Emitter>,
        id: EntityId,
        invite: &InviteText,
    ) -> Result<VaultSummaryDto> {
        let (pin, member, url, signin, ca, helper, dir) = {
            let setups = guard(&self.setups);
            let s = setups
                .get(&id)
                .ok_or_else(|| AppError::not_found("vault setup"))?;
            let pin = invite::pin_trust(id, &s.first_use, &invite.admin_fp)
                .map_err(|e| AppError::new("PinMismatch", e.to_string()))?;
            (
                pin,
                s.first_use.me.is_some(),
                s.url.clone(),
                s.signin.clone(),
                s.ca_pem.clone(),
                s.helper.clone(),
                s.dir.clone(),
            )
        };
        // Already listed in the vault (another device of this person was added): nothing to ask.
        if !member {
            let bundle = blocking(self, |s| s.with(|u| my_bundle(u))).await?;
            let (name, bytes) = invite::join_request(&bundle, &invite.code, now())?;
            let ctx = self
                .transport(emitter, &url, &signin, ca, true, &helper)
                .await?;
            blocking(self, move |_| {
                let store = GitStore::open(&dir)?;
                Ok(GitRemote::new(ctx).push_ref(&store, &name, &bytes)?)
            })
            .await?;
        }
        let s = self.clone();
        blocking(&s, move |s| s.trust_setup(id, Some(pin))).await
    }
}

#[tauri::command]
#[specta::specta]
pub async fn create_invite(
    state: State<'_, Arc<AppState>>,
    vault_id: String,
    rules: Vec<AccessRuleDto>,
) -> Result<InviteCreatedDto> {
    blocking(state.inner(), move |s| s.create_invite(&vault_id, &rules)).await
}

#[tauri::command]
#[specta::specta]
pub async fn list_invites(
    state: State<'_, Arc<AppState>>,
    vault_id: String,
) -> Result<Vec<InviteDto>> {
    blocking(state.inner(), move |s| s.list_invites(&vault_id)).await
}

#[tauri::command]
#[specta::specta]
pub async fn revoke_invite(state: State<'_, Arc<AppState>>, invite_id: String) -> Result<()> {
    blocking(state.inner(), move |s| s.revoke_invite(&invite_id)).await
}

/// Approves a matched join request, after the admin confirmed the name, device and fingerprint.
#[tauri::command]
#[specta::specta]
pub async fn approve_join(
    app: AppHandle,
    state: State<'_, Arc<AppState>>,
    vault_id: String,
    invite_id: String,
    request_id: String,
    confirm: bool,
) -> Result<ReencryptPlanDto> {
    let emitter: Arc<dyn Emitter> = Arc::new(AppEmitter(app));
    blocking(state.inner(), move |s| {
        s.approve_join(emitter, &vault_id, &invite_id, &request_id, confirm)
    })
    .await
}

/// Join team vault: `invite` is the pasted invite text (parsed and checked in Rust, the same
/// parser a `hopkeel://join` link goes through); the user clicked Join.
#[tauri::command]
#[specta::specta]
pub async fn join_vault(
    app: AppHandle,
    state: State<'_, Arc<AppState>>,
    invite: String,
    auth: AuthDto,
    token: Option<String>,
) -> Result<VaultSummaryDto> {
    let parsed = invite::parse_invite_text(&invite)?;
    drop(invite);
    let emitter: Arc<dyn Emitter> = Arc::new(AppEmitter(app));
    state.join_vault(emitter, parsed, auth, token).await
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::commands::members::LevelDto;
    use crate::commands::prompt::PromptRequest;
    use crate::commands::vaults::tests::{app, bare, emitter, form};
    use crate::sync_service::{round, Op};
    use hopkeel_core::change::Signer;

    #[derive(Default)]
    struct Rec(Mutex<Vec<JoinRequestEvent>>);

    impl Emitter for Rec {
        fn prompt(&self, _: &PromptRequest) {}
        fn join(&self, e: &JoinRequestEvent) {
            guard(&self.0).push(e.clone());
        }
    }

    fn git(dir: &str, args: &[&str]) -> String {
        let out = std::process::Command::new("git")
            .arg("-C")
            .arg(dir)
            .args(args)
            .output()
            .unwrap();
        assert!(out.status.success(), "{out:?}");
        String::from_utf8(out.stdout).unwrap()
    }

    fn text_for(url: &str, admin_fp: &str, code: &str) -> InviteText {
        InviteText {
            url: url.into(),
            ca: None,
            admin_fp: admin_fp.into(),
            code: InviteCode::parse(code).unwrap(),
        }
    }

    /// Ana invites; Ben joins with the invite (a wrong admin pin stops first); Ana's next round
    /// raises the action item with Ben's name, device and fingerprint; Approve adds him in one
    /// change, the invite is used, and the request ref is gone after the push; Ben's next round
    /// makes him a member.
    #[tokio::test(flavor = "multi_thread")]
    async fn invite_join_approve_round_trip() {
        let (_r, url) = bare();
        let (_da, a) = app().await;
        let v = a
            .create_team_vault(emitter(), "Platform".into(), form(&url))
            .await
            .unwrap();
        let id = parse_id(&v.id).unwrap();
        let rules = [AccessRuleDto {
            area: "prod".into(),
            level: LevelDto::Viewer,
        }];
        let made = a.create_invite(&v.id, &rules).unwrap();
        assert_eq!((made.code.len(), &made.code[5..6]), (11, "-"));
        assert!(made.text.starts_with("hopkeel://join?v=1&url="));
        assert!(made.text.ends_with(&made.code.replace('-', "")));
        // The code is never at rest: only K(code).
        let at_rest = std::fs::read_to_string(&a.paths.invites).unwrap();
        assert!(!at_rest.contains(&made.code.replace('-', "")) && !at_rest.contains(&made.code));
        let listed = a.list_invites(&v.id).unwrap();
        assert_eq!((listed.len(), listed[0].state), (1, InviteState::Pending));
        assert_eq!(listed[0].rules[0].area, "prod/");
        assert!(listed[0].requests.is_empty());
        let admin_fp = a
            .with(|u| Ok(u.keys.public_key().fingerprint(HashAlg::Sha256).to_string()))
            .unwrap();
        assert!(made.text.contains(
            &admin_fp
                .replace(':', "%3A")
                .replace('+', "%2B")
                .replace('/', "%2F")
        ));

        let (_db, b) = app().await;
        let wrong = "SHA256:BBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBB";
        let e = b
            .join_vault(
                emitter(),
                text_for(&url, wrong, &made.code),
                AuthDto::Agent,
                None,
            )
            .await
            .unwrap_err();
        assert_eq!(e.kind, "PinMismatch", "{e:?}");
        assert_eq!(b.list_vaults().unwrap().len(), 1, "nothing listed");
        assert!(guard(&b.setups).is_empty());
        assert_eq!(
            git(&url, &["for-each-ref", "refs/hopkeel/join/"]),
            "",
            "no request pushed"
        );
        let joined = b
            .join_vault(
                emitter(),
                text_for(&url, &admin_fp, &made.code),
                AuthDto::Agent,
                None,
            )
            .await
            .unwrap();
        assert!(joined.read_only, "read-only until approved");
        assert_eq!(
            git(&url, &["for-each-ref", "refs/hopkeel/join/"])
                .lines()
                .count(),
            1
        );

        // Ana's round: the action item, with what she confirms.
        let rec = Arc::new(Rec::default());
        round(&a, rec.clone(), id, Op::SyncNow).await.unwrap();
        let ev = guard(&rec.0).clone();
        assert_eq!(ev.len(), 1, "{ev:?}");
        let ben_fp = b
            .with(|u| Ok(u.keys.public_key().fingerprint(HashAlg::Sha256).to_string()))
            .unwrap();
        let ben_device = b.with(|u| Ok(u.keys.device_name().to_owned())).unwrap();
        assert_eq!(ev[0].invite_id, made.id);
        assert_eq!(ev[0].vault_name, "Platform");
        assert_eq!(
            (
                ev[0].request.fingerprint.as_str(),
                ev[0].request.device.as_str()
            ),
            (ben_fp.as_str(), ben_device.as_str())
        );
        // Raised once, not every round.
        round(&a, rec.clone(), id, Op::SyncNow).await.unwrap();
        assert_eq!(guard(&rec.0).len(), 1);
        assert_eq!(a.list_invites(&v.id).unwrap()[0].requests.len(), 1);
        let req = ev[0].request.request_id.clone();

        let e = a
            .approve_join(emitter(), &v.id, &made.id, &req, false)
            .unwrap_err();
        assert_eq!(e.kind, "InvalidInput");
        a.approve_join(emitter(), &v.id, &made.id, &req, true)
            .unwrap();
        assert_eq!(a.list_invites(&v.id).unwrap()[0].state, InviteState::Used);
        let e = a
            .approve_join(emitter(), &v.id, &made.id, &req, true)
            .unwrap_err();
        assert_eq!(e.kind, "NotFound", "single use: {e:?}");
        let ben = b.with(|u| Ok(u.keys.person())).unwrap();
        let members = a.list_members(&v.id).unwrap().members;
        let m = members.iter().find(|m| m.id == ben.to_string()).unwrap();
        assert_eq!(m.rules[0].area, "prod/");
        // The round pushes the approval, then deletes the request.
        round(&a, rec.clone(), id, Op::SyncNow).await.unwrap();
        assert_eq!(git(&url, &["for-each-ref", "refs/hopkeel/join/"]), "");
        // Ben's round: a member now.
        round(&b, emitter(), id, Op::SyncNow).await.unwrap();
        let mine = b.list_vaults().unwrap();
        assert!(!mine.iter().find(|x| x.id == v.id).unwrap().read_only);
        // Revoke removes an invite; a member can't make one.
        let other = a.create_invite(&v.id, &[]).unwrap();
        a.revoke_invite(&other.id).unwrap();
        assert_eq!(a.list_invites(&v.id).unwrap().len(), 1);
        let Err(e) = b.create_invite(&v.id, &[]) else {
            panic!("a member made an invite");
        };
        assert!(
            matches!(e.kind.as_str(), "Forbidden" | "InvalidInput"),
            "{e:?}"
        );
    }
    /// The invite text leaked: two people join with one invite. Each request is its own action
    /// item, raised once; Approve adds exactly the confirmed one, and the other is then refused.
    #[tokio::test(flavor = "multi_thread")]
    async fn two_requests_for_one_invite_approve_only_the_confirmed_one() {
        let (_r, url) = bare();
        let (_da, a) = app().await;
        let v = a
            .create_team_vault(emitter(), "Platform".into(), form(&url))
            .await
            .unwrap();
        let id = parse_id(&v.id).unwrap();
        let made = a.create_invite(&v.id, &[]).unwrap();
        let admin_fp = a
            .with(|u| Ok(u.keys.public_key().fingerprint(HashAlg::Sha256).to_string()))
            .unwrap();
        let (_db, b) = app().await;
        let (_dc, c) = app().await;
        for j in [&b, &c] {
            j.join_vault(
                emitter(),
                text_for(&url, &admin_fp, &made.code),
                AuthDto::Agent,
                None,
            )
            .await
            .unwrap();
        }
        let fp_of = |s: &Arc<AppState>| {
            s.with(|u| Ok(u.keys.public_key().fingerprint(HashAlg::Sha256).to_string()))
                .unwrap()
        };
        let rec = Arc::new(Rec::default());
        round(&a, rec.clone(), id, Op::SyncNow).await.unwrap();
        round(&a, rec.clone(), id, Op::SyncNow).await.unwrap();
        let ev = guard(&rec.0).clone();
        assert_eq!(ev.len(), 2, "one item per request, once: {ev:?}");
        let listed = a.list_invites(&v.id).unwrap();
        assert_eq!(listed[0].requests.len(), 2);
        let ce = ev
            .iter()
            .find(|e| e.request.fingerprint == fp_of(&c))
            .unwrap();
        let be = ev
            .iter()
            .find(|e| e.request.fingerprint == fp_of(&b))
            .unwrap();
        a.approve_join(emitter(), &v.id, &made.id, &ce.request.request_id, true)
            .unwrap();
        let members = a.list_members(&v.id).unwrap().members;
        assert!(members.iter().any(|m| m.fingerprint == fp_of(&c)));
        assert!(
            !members.iter().any(|m| m.fingerprint == fp_of(&b)),
            "never the other"
        );
        let e = a
            .approve_join(emitter(), &v.id, &made.id, &be.request.request_id, true)
            .unwrap_err();
        assert!(matches!(e.kind.as_str(), "NotFound" | "Conflict"), "{e:?}");
        assert!(a.list_invites(&v.id).unwrap()[0].requests.is_empty());
    }
}
