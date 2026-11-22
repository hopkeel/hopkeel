//! One-time invites (M3-R20). The admin's device keeps its pending invites in
//! `<data>/invites.toml`, codes hashed (`K(code)`), never committed. Each admin sync round looks
//! for join requests on the remote and matches them; a match becomes a "<name> wants to join"
//! action item (`JOIN_EVENT`) carrying the joiner's name, every device with its fingerprint, the
//! recovery key's fingerprint and a digest of exactly that bundle. Approve reserves the invite
//! (marks it used) before one signed change (member, grants and re-encryption), and the request
//! ref is deleted once the change is pushed. The joiner's side is `join_vault`; its registry entry
//! keeps an "awaiting approval" marker until the vault lets it in or the request disappears.
use std::collections::HashMap;
use std::path::Path;
use std::sync::{Arc, Mutex};

use hopkeel_core::invite::{self, Invite, InviteCode, InviteGrant, InviteText, Match};
use hopkeel_core::keybundle::KeyBundle;
use hopkeel_core::model::EntityId;
use hopkeel_core::policy::Role;
use hopkeel_core::store as history;
use hopkeel_core::sync::{self as engine, SyncProvider};
use hopkeel_core::vault::access_area;
use secrecy::ExposeSecret;
use serde::{Deserialize, Serialize};
use specta::Type;
use tauri::{AppHandle, State};

use super::members::{
    bundle_devices, my_bundle, rules_of, AccessRuleDto, BundleDeviceDto, ReencryptPlanDto,
};
use super::session::AppEmitter;
use super::vaults::{AddVaultForm, AuthDto, VaultSummaryDto};
use crate::error::{AppError, Result};
use crate::registry::{Joining, Registry};
use crate::state::{blocking, guard, parse_id, AppState, Emitter, OpenVault};

/// Join requests and their outcomes (`JoinEvent`).
pub const JOIN_EVENT: &str = "join-request";

#[derive(Default, Serialize, Deserialize)]
struct InviteFile {
    #[serde(rename = "invite", default)]
    invites: Vec<Invite>,
}

/// A missing file holds no invites; one that does not parse is an error (never reset).
pub(crate) fn load(path: &Path) -> Result<Vec<Invite>> {
    match std::fs::read_to_string(path) {
        Ok(t) => toml::from_str::<InviteFile>(&t)
            .map(|f| f.invites)
            .map_err(|e| AppError::new("Parse", format!("invites.toml: {}", e.message()))),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(vec![]),
        Err(e) => Err(e.into()),
    }
}

/// Written to a fresh owner-only temp file, synced, renamed over, and the directory synced: a
/// crash leaves the old file or the new one, never half of one.
fn save(path: &Path, invites: &[Invite]) -> Result<()> {
    let body = toml::to_string(&InviteFile {
        invites: invites.to_vec(),
    })
    .map_err(|e| AppError::new("Internal", e.to_string()))?;
    let dir = path
        .parent()
        .ok_or_else(|| AppError::new("Internal", "invites.toml has no directory"))?;
    std::fs::create_dir_all(dir)?;
    let tmp = path.with_extension("toml.tmp");
    // A leftover temp file may have other permissions: `mode` applies only on create.
    match std::fs::remove_file(&tmp) {
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => return Err(e.into()),
        _ => {}
    }
    let mut o = std::fs::OpenOptions::new();
    o.write(true).create_new(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut o, 0o600);
    let mut f = o.open(&tmp)?;
    std::io::Write::write_all(&mut f, body.as_bytes())?;
    f.sync_all()?;
    drop(f);
    std::fs::rename(&tmp, path)?;
    #[cfg(unix)]
    std::fs::File::open(dir)?.sync_all()?;
    Ok(())
}

pub(crate) fn now() -> i64 {
    i64::from(crate::sync_service::now_secs())
}

/// A revoked invite's `expires`.
const REVOKED: i64 = 0;

fn revoked(i: &Invite) -> bool {
    i.expires == REVOKED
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
    /// Serialises the read-modify-write of `invites.toml`. Never held across `AppState::with`.
    file: Mutex<()>,
    /// By request ref: one invite can have several (its text reached more than one person).
    matched: Mutex<HashMap<String, Held>>,
    /// Events since the last round's went out.
    fresh: Mutex<Vec<JoinEvent>>,
    /// The last join-request read failure told per vault (told again only when it changes).
    failed: Mutex<HashMap<EntityId, String>>,
}

impl Joins {
    pub fn clear(&self) {
        guard(&self.matched).clear();
        guard(&self.fresh).clear();
        guard(&self.failed).clear();
    }

    /// The events since the last call.
    pub fn take_fresh(&self) -> Vec<JoinEvent> {
        std::mem::take(&mut *guard(&self.fresh))
    }

    fn tell(&self, e: JoinEvent) {
        guard(&self.fresh).push(e);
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

    /// Puts requests taken out by an Approve back (it did not go through).
    fn put_back(&self, held: Vec<(String, Held)>) {
        guard(&self.matched).extend(held);
    }
}

/// What Join team vault shows of pasted invite text before Join: never the code.
#[derive(Debug, Serialize, Type)]
pub struct InviteSummaryDto {
    /// The repository to clone.
    pub url: String,
    /// The `SHA256:` fingerprint of the admin who signed the vault (the pin).
    pub admin: String,
    /// The invite carries a CA certificate for an https remote.
    pub ca: bool,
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

/// Who asks to join, for the admin to confirm (M3-R20).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Type)]
pub struct JoinRequestDto {
    /// Which request Approve adds.
    pub request_id: String,
    /// SHA-256 of exactly this bundle: Approve passes it back and is refused if it changed.
    pub digest: String,
    pub name: String,
    /// Every device, with its `SHA256:` fingerprint.
    pub devices: Vec<BundleDeviceDto>,
    /// The recovery key's fingerprint.
    pub recovery: String,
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

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Type)]
#[serde(tag = "type")]
pub enum JoinEvent {
    /// Admin: "<name> wants to join <vault> · Approve".
    Request {
        vault_id: String,
        vault_name: String,
        invite_id: String,
        request: JoinRequestDto,
    },
    /// Admin: a request shown before is gone (left the remote, or its invite was used, revoked
    /// or expired): drop its card.
    Withdrawn {
        vault_id: String,
        invite_id: String,
        request_id: String,
    },
    /// Admin: join requests could not be read this round (the reason is for a notice).
    Failed {
        vault_id: String,
        vault_name: String,
        reason: String,
    },
    /// Joiner: the admin approved; this device is a member now.
    Approved {
        vault_id: String,
        vault_name: String,
    },
    /// Joiner: the request is gone without approval (declined, revoked or expired).
    Declined {
        vault_id: String,
        vault_name: String,
    },
}

fn request_dto(name: &str, b: &KeyBundle) -> JoinRequestDto {
    JoinRequestDto {
        request_id: request_id(name),
        digest: b.digest().unwrap_or_default(),
        name: b.name.clone(),
        devices: bundle_devices(b),
        recovery: b.recovery_fingerprint(),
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

/// After a sync round of `o`. For a joiner waiting on approval: a member now is Approved; a
/// request no longer on the remote is Declined. For an admin: deletes the request refs of
/// approvals now pushed (`pushed`), then fetches join requests and matches them against this
/// device's live invites for the vault. Rejected payloads, junk, stale requests and requests for a
/// used or expired invite are deleted; requests no invite of this device's matches are left alone
/// (another admin's). Fetches nothing without a live invite here. Never fails the round; a read
/// failure is told once (`Failed`).
pub(crate) fn after_sync<P: SyncProvider + ?Sized>(
    s: &AppState,
    o: &OpenVault,
    remote: &P,
    pushed: bool,
) {
    let v = &o.vault;
    let vault = v.id();
    let joining = Registry::load(&s.paths.registry)
        .ok()
        .and_then(|r| r.get(vault).and_then(|e| e.joining.clone()));
    if let Some(j) = joining {
        joiner_check(s, o, remote, &j);
    }
    if v.read_only() || v.check_admin().is_err() {
        return;
    }
    let t = now();
    let Ok(mine) = load(&s.paths.invites) else {
        return;
    };
    let mine: Vec<Invite> = mine.into_iter().filter(|i| i.vault == vault).collect();
    // The approval is on the remote: its request goes.
    // Only once the joiner is in the trusted policy: an Approve between its reserve and its commit
    // leaves both for a later round.
    let trusted = o
        .trust
        .as_ref()
        .and_then(|t| t.trusted_head.as_ref())
        .zip(v.store())
        .and_then(|(h, st)| hopkeel_core::sync::policy_at(st, h).ok());
    let committed = |p: Option<EntityId>| {
        p.zip(trusted.as_ref())
            .is_some_and(|(p, t)| t.member(p).is_some())
    };
    if pushed {
        for inv in mine.iter().filter(|i| i.used && committed(i.joiner)) {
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
    let live = |id: EntityId| mine.iter().any(|i| i.id == id && i.live(t));
    withdraw(s, vault, |_, h| !live(h.invite));
    // Kept invites (live, or ended within the last week) are all there is to match against.
    if mine.is_empty() {
        return;
    }
    let refs =
        history::open(&o.path).and_then(|mut st| remote.fetch_refs(&mut *st, invite::JOIN_PREFIX));
    let refs = match refs {
        Ok(r) => {
            guard(&s.joins.failed).remove(&vault);
            r
        }
        Err(e) => {
            let reason = format!("Couldn't read join requests: {e}");
            let told = guard(&s.joins.failed).insert(vault, reason.clone());
            if told.as_deref() != Some(reason.as_str()) {
                s.joins.tell(JoinEvent::Failed {
                    vault_id: vault.to_string(),
                    vault_name: v.name().to_owned(),
                    reason,
                });
            }
            return;
        }
    };
    // Requests gone from the remote, or whose invite is no longer live, are no longer offered.
    withdraw(s, vault, |n, h| {
        !live(h.invite) || !refs.iter().any(|(r, _)| r == n)
    });
    for (name, bytes) in refs {
        let m = match &bytes {
            Some(b) => invite::match_request(&name, b, &mine, t),
            // Not a request payload, or an oversized one: rejected unread.
            None => Match::Delete,
        };
        match m {
            Match::Invite(i, req) => {
                let bytes = bytes.unwrap_or_default();
                if let Hold::New(e) = hold(s, vault, v.name(), mine[i].id, name, bytes, req.bundle)
                {
                    s.joins.tell(e);
                }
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

/// What `hold` did with a request.
enum Hold {
    /// Held now: tell its Request event.
    New(JoinEvent),
    /// Already held with these exact bytes (a round, or an earlier nearby try, got it first).
    Already,
    /// Another request is held under this ref name: refused.
    Clash,
}

/// Holds a matched request for Approve (once per ref): the same for a request fetched from the
/// remote and one received nearby (M3-R21).
fn hold(
    s: &AppState,
    vault: EntityId,
    vault_name: &str,
    invite: EntityId,
    name: String,
    bytes: Vec<u8>,
    bundle: KeyBundle,
) -> Hold {
    let mut matched = guard(&s.joins.matched);
    if let Some(h) = matched.get(&name) {
        return if h.bytes == bytes {
            Hold::Already
        } else {
            Hold::Clash
        };
    }
    let e = JoinEvent::Request {
        vault_id: vault.to_string(),
        vault_name: vault_name.to_owned(),
        invite_id: invite.to_string(),
        request: request_dto(&name, &bundle),
    };
    matched.insert(
        name,
        Held {
            vault,
            invite,
            bytes,
            bundle,
        },
    );
    Hold::New(e)
}

/// Drops the held requests of `vault` that `gone` picks, each with a Withdrawn event.
fn withdraw(s: &AppState, vault: EntityId, gone: impl Fn(&str, &Held) -> bool) {
    guard(&s.joins.matched).retain(|n, h| {
        let drop = h.vault == vault && gone(n, h);
        if drop {
            s.joins.tell(JoinEvent::Withdrawn {
                vault_id: vault.to_string(),
                invite_id: h.invite.to_string(),
                request_id: request_id(n),
            });
        }
        !drop
    });
}

/// The joiner's "awaiting approval" marker for `o`: a member now clears it (Approved); a request
/// no longer on the remote marks it declined (Declined, once).
fn joiner_check<P: SyncProvider + ?Sized>(s: &AppState, o: &OpenVault, remote: &P, j: &Joining) {
    let v = &o.vault;
    let mark = |joining: Option<Joining>| {
        s.with(|_| {
            let mut reg = Registry::load(&s.paths.registry)?;
            if let Some(e) = reg.get_mut(v.id()) {
                e.joining = joining;
                reg.save(&s.paths.registry)?;
            }
            Ok(())
        })
    };
    let names = || (v.id().to_string(), v.name().to_owned());
    if !v.read_only() {
        if mark(None).is_ok() {
            let (vault_id, vault_name) = names();
            s.joins.tell(JoinEvent::Approved {
                vault_id,
                vault_name,
            });
        }
        return;
    }
    if j.declined {
        return;
    }
    let prefix = format!("{}/", j.request.trim_end_matches("/request"));
    let gone = history::open(&o.path)
        .ok()
        .and_then(|mut st| remote.fetch_refs(&mut *st, &prefix).ok())
        .is_some_and(|r| r.is_empty());
    if gone {
        let declined = Joining {
            request: j.request.clone(),
            declined: true,
        };
        if mark(Some(declined)).is_ok() {
            let (vault_id, vault_name) = names();
            s.joins.tell(JoinEvent::Declined {
                vault_id,
                vault_name,
            });
        }
    }
}

impl AppState {
    /// A join request received nearby for invite `invite` of `vault` (M3-R21): judged by the
    /// same `match_request` as a fetched one against that invite alone, and held the same way.
    /// The next round's Withdrawn rules apply to it unchanged. `None`: refused; `Some(None)`:
    /// already held with these bytes (answered as delivered, nothing new to tell);
    /// `Some(Some(event))`: held now.
    pub(crate) fn receive_join(
        &self,
        vault: EntityId,
        invite: EntityId,
        name: &str,
        bytes: Vec<u8>,
    ) -> Option<Option<JoinEvent>> {
        let vault_name = self
            .with(|u| {
                // As a round: only an admin's writable copy matches requests.
                Ok(u.vaults
                    .get(vault)
                    .filter(|o| !o.vault.read_only() && o.vault.check_admin().is_ok())
                    .map(|o| o.vault.name().to_owned()))
            })
            .ok()??;
        let inv = load(&self.paths.invites)
            .ok()?
            .into_iter()
            .find(|i| i.id == invite && i.vault == vault)?;
        match invite::match_request(name, &bytes, std::slice::from_ref(&inv), now()) {
            Match::Invite(_, req) => match hold(
                self,
                vault,
                &vault_name,
                inv.id,
                name.to_owned(),
                bytes,
                req.bundle,
            ) {
                Hold::New(e) => Some(Some(e)),
                Hold::Already => Some(None),
                Hold::Clash => None,
            },
            _ => None,
        }
    }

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
        let inv = Invite::new(id, &code, grants, now())?;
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
                let ended = if revoked(i) { i.created } else { i.expires };
                ended.saturating_add(invite::LIFETIME_SECS) > t || i.request.is_some()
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
            .filter(|i| i.vault == id && !revoked(i))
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

    /// Revokes an invite: its code stops working at once, it leaves the list, and the next
    /// round deletes its requests (the joiner sees Declined). Kept as expired until then.
    pub fn revoke_invite(&self, invite_id: &str) -> Result<()> {
        let id = parse_id(invite_id)?;
        self.with(|_| Ok(()))?;
        guard(&self.joins.matched).retain(|_, h| h.invite != id);
        self.joins.edit(&self.paths.invites, |all| {
            let i = all
                .iter_mut()
                .find(|i| i.id == id && !revoked(i))
                .ok_or_else(|| AppError::not_found("invite"))?;
            i.expires = REVOKED;
            // A used invite's approval may never land (its commit discarded): without the
            // request the next round deletes it, and the joiner is told Declined. One that did
            // land is unaffected: the joiner is a member, and the request still goes.
            i.request = None;
            i.joiner = None;
            Ok(((), true))
        })
    }

    /// Approves join request `request_id` showing bundle `digest` (what the admin confirmed),
    /// matched to invite `invite_id`. Every held request of the invite is taken out at once (a
    /// concurrent Approve finds none), the held bytes are re-checked, and the invite is marked used
    /// with this request **before** the signed change (member, the invite's grants and
    /// re-encryption) is made; if that change fails, both are put back. The request ref is deleted
    /// after the next round pushes the change.
    pub fn approve_join(
        &self,
        emitter: Arc<dyn Emitter>,
        vault_id: &str,
        invite_id: &str,
        request_id: &str,
        digest: &str,
        confirm: bool,
    ) -> Result<ReencryptPlanDto> {
        let (vault, id) = (parse_id(vault_id)?, parse_id(invite_id)?);
        if !confirm {
            return Err(AppError::invalid("confirm who is joining first"));
        }
        let name = format!("{}{request_id}/request", invite::JOIN_PREFIX);
        let held: Vec<(String, Held)> = {
            let mut m = guard(&self.joins.matched);
            let mine: Vec<String> = m
                .iter()
                .filter(|(_, h)| h.vault == vault && h.invite == id)
                .map(|(n, _)| n.clone())
                .collect();
            mine.into_iter()
                .filter_map(|n| m.remove(&n).map(|h| (n, h)))
                .collect()
        };
        let chosen = match held.iter().find(|(n, _)| *n == name) {
            None => {
                self.joins.put_back(held);
                return Err(AppError::not_found("join request"));
            }
            Some((_, h)) if h.bundle.digest().ok().as_deref() != Some(digest) => {
                self.joins.put_back(held);
                return Err(AppError::new(
                    "Conflict",
                    "this request changed since it was shown: look at it again",
                ));
            }
            Some((_, h)) => (h.bytes.clone(), h.bundle.clone()),
        };
        // Reserve: re-checked and marked used under the file lock, before anything is committed.
        let reserved = self.joins.edit(&self.paths.invites, |all| {
            let inv = all
                .iter_mut()
                .find(|i| i.id == id && i.vault == vault)
                .ok_or_else(|| AppError::not_found("invite"))?;
            match invite::match_request(&name, &chosen.0, std::slice::from_ref(inv), now()) {
                Match::Invite(_, r) if r.bundle == chosen.1 => {}
                _ => {
                    return Err(AppError::new(
                        "Conflict",
                        "this invite was used, revoked or has expired",
                    ))
                }
            }
            inv.used = true;
            inv.request = Some(name.clone());
            inv.joiner = Some(chosen.1.person);
            Ok((inv.clone(), true))
        });
        let inv = match reserved {
            Ok(inv) => inv,
            Err(e) => {
                self.joins.put_back(held);
                return Err(e);
            }
        };
        let rules = rules_dto(&inv.grants);
        match self.add_person_bundle(emitter.clone(), vault, &chosen.1, Role::Member, &rules) {
            Ok(plan) => {
                // The invite's other requests are no longer offered.
                for (n, h) in held.iter().filter(|(n, _)| *n != name) {
                    emitter.join(&JoinEvent::Withdrawn {
                        vault_id: vault.to_string(),
                        invite_id: h.invite.to_string(),
                        request_id: self::request_id(n),
                    });
                }
                Ok(plan)
            }
            Err(e) => {
                // Not committed: the invite and its requests are as they were. Should even this
                // write fail, the invite stays used (closed, never reusable).
                let _ = self.joins.edit(&self.paths.invites, |all| {
                    for i in all.iter_mut().filter(|i| i.id == id) {
                        i.used = false;
                        i.request = None;
                        i.joiner = None;
                    }
                    Ok(((), true))
                });
                self.joins.put_back(held);
                Err(e)
            }
        }
    }

    /// Joins the team vault an invite names: clones it with the user's own git sign-in, checks
    /// the fetched history verifies from an anchor signed by the invite's admin (else it stops:
    /// `PinMismatch`), pushes the join request (the code never leaves this device), then trusts
    /// and lists the vault, read-only and marked awaiting approval.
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
        let pin_failed = |e: AppError| AppError::new("PinMismatch", e.message);
        let (pin, member, url, signin, ca, helper, dir) = {
            let setups = guard(&self.setups);
            let s = setups
                .get(&id)
                .ok_or_else(|| AppError::not_found("vault setup"))?;
            let pin = invite::pin_trust(id, &s.first_use, &invite.admin_fp)
                .map_err(|e| pin_failed(e.into()))?;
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
        // The history must verify under the pin before anything is sent.
        let check = pin.clone();
        blocking(self, move |s| s.verify_setup(id, &check))
            .await
            .map_err(pin_failed)?;
        // Already listed in the vault (another device of this person was added): nothing to ask.
        let mut request = None;
        if !member {
            // scrypt (K(code)) is blocking work: off the async thread with the bundle.
            let code = invite.code.clone();
            let (name, bytes, key) = blocking(self, move |s| {
                let bundle = s.with(|u| my_bundle(u))?;
                let (name, bytes) = invite::join_request(&bundle, &code, now())?;
                Ok((name, bytes, code.key()?))
            })
            .await?;
            let ctx = self
                .transport(emitter, &url, &signin, ca, true, &helper)
                .await?;
            let (pushed, sent) = (name.clone(), bytes.clone());
            blocking(self, move |_| {
                let store = history::open(&dir)?;
                Ok(engine::remote(ctx, None).push_ref(&*store, &name, &bytes)?)
            })
            .await?;
            // Kept to send nearby: exactly what was pushed (M3-R21).
            *guard(&self.nearby.join) = Some(super::nearby::OutgoingJoin {
                vault: id,
                name: pushed.clone(),
                bytes: sent,
                key: Arc::new(key),
            });
            request = Some(pushed);
        }
        blocking(self, move |s| {
            let mut summary = s.trust_setup(id, Some(pin))?;
            if let Some(request) = request {
                s.with(|_| {
                    let mut reg = Registry::load(&s.paths.registry)?;
                    if let Some(e) = reg.get_mut(id) {
                        e.joining = Some(Joining {
                            request,
                            declined: false,
                        });
                        reg.save(&s.paths.registry)?;
                    }
                    Ok(())
                })?;
                summary.joining = Some(super::vaults::JoinStatus::Waiting);
            }
            Ok(summary)
        })
        .await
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
    digest: String,
    confirm: bool,
) -> Result<ReencryptPlanDto> {
    let emitter: Arc<dyn Emitter> = Arc::new(AppEmitter(app));
    blocking(state.inner(), move |s| {
        s.approve_join(
            emitter,
            &vault_id,
            &invite_id,
            &request_id,
            &digest,
            confirm,
        )
    })
    .await
}

/// Join team vault's summary of pasted invite text, checked by the parser `join_vault` uses;
/// the error says why the text is not an invite.
#[tauri::command]
#[specta::specta]
pub fn read_invite(invite: String) -> Result<InviteSummaryDto> {
    let t = invite::parse_invite_text(&invite)?;
    Ok(InviteSummaryDto {
        url: t.url,
        admin: t.admin_fp,
        ca: t.ca.is_some(),
    })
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
    use crate::commands::vaults::JoinStatus;
    use crate::sync_service::{round, Op};
    use hopkeel_core::change::Signer;
    use ssh_key::HashAlg;

    #[derive(Default)]
    /// Join events, and the request ids nearby said arrived (`NearbyChange::Request`).
    struct Rec(Mutex<Vec<JoinEvent>>, Mutex<Vec<String>>);

    impl Emitter for Rec {
        fn prompt(&self, _: &PromptRequest) {}
        fn join(&self, e: &JoinEvent) {
            guard(&self.0).push(e.clone());
        }
        fn nearby(&self, e: &crate::commands::nearby::NearbyEvent) {
            if let crate::commands::nearby::NearbyChange::Request { request_id } = &e.change {
                guard(&self.1).push(request_id.clone());
            }
        }
    }

    impl Rec {
        /// The Request events: (invite id, request).
        fn requests(&self) -> Vec<(String, JoinRequestDto)> {
            guard(&self.0)
                .iter()
                .filter_map(|e| match e {
                    JoinEvent::Request {
                        invite_id, request, ..
                    } => Some((invite_id.clone(), request.clone())),
                    _ => None,
                })
                .collect()
        }
        fn count(&self, f: impl Fn(&JoinEvent) -> bool) -> usize {
            guard(&self.0).iter().filter(|e| f(e)).count()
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

    fn fp_of(s: &Arc<AppState>) -> String {
        s.with(|u| Ok(u.keys.public_key().fingerprint(HashAlg::Sha256).to_string()))
            .unwrap()
    }

    fn approve(
        a: &AppState,
        vault: &str,
        invite: &str,
        r: &JoinRequestDto,
    ) -> Result<ReencryptPlanDto> {
        a.approve_join(emitter(), vault, invite, &r.request_id, &r.digest, true)
    }

    fn summary_of(s: &AppState, vault: &str) -> VaultSummaryDto {
        s.list_vaults()
            .unwrap()
            .into_iter()
            .find(|x| x.id == vault)
            .unwrap()
    }

    /// Ana's team vault with one invite, and `n` people who joined with it, matched by Ana's
    /// round: (remote, url, Ana, vault id, invite id, the Request events, the joiners).
    struct World {
        _r: tempfile::TempDir,
        url: String,
        a: Arc<AppState>,
        _da: tempfile::TempDir,
        vid: String,
        id: EntityId,
        inv: String,
        code: String,
        reqs: Vec<JoinRequestDto>,
        joiners: Vec<(tempfile::TempDir, Arc<AppState>)>,
    }

    async fn world(n: usize) -> World {
        let (r, url) = bare();
        let (da, a) = app().await;
        let v = a
            .create_team_vault(emitter(), "Platform".into(), form(&url))
            .await
            .unwrap();
        let id = parse_id(&v.id).unwrap();
        let made = a.create_invite(&v.id, &[]).unwrap();
        let admin_fp = fp_of(&a);
        let mut joiners = vec![];
        for _ in 0..n {
            let (d, j) = app().await;
            j.join_vault(
                emitter(),
                text_for(&url, &admin_fp, &made.code),
                AuthDto::Agent,
                None,
            )
            .await
            .unwrap();
            joiners.push((d, j));
        }
        let rec = Arc::new(Rec::default());
        round(&a, rec.clone(), id, Op::SyncNow).await.unwrap();
        let reqs: Vec<_> = rec.requests().into_iter().map(|(_, r)| r).collect();
        assert_eq!(reqs.len(), n);
        World {
            _r: r,
            url,
            a,
            _da: da,
            vid: v.id,
            id,
            inv: made.id,
            code: made.code,
            reqs,
            joiners,
        }
    }

    fn members(w: &World) -> usize {
        w.a.list_members(&w.vid).unwrap().members.len()
    }

    /// The bytes at a ref of bare remote `url`: the one file `push_ref` stored.
    fn ref_bytes(url: &str, name: &str) -> Vec<u8> {
        let blob = git(url, &["ls-tree", name]);
        let id = blob.split_whitespace().nth(2).unwrap().to_owned();
        std::process::Command::new("git")
            .args(["-C", url, "cat-file", "blob", &id])
            .output()
            .unwrap()
            .stdout
    }

    /// Ben sends nearby exactly the join request he pushed; Ana's invite listener holds it as her
    /// round would (one Request, same digest), the round after adds no second one, and the
    /// unchanged Approve, bound to that digest, adds him. Junk, or another invite's listener,
    /// refuses it.
    #[tokio::test(flavor = "multi_thread")]
    async fn nearby_join_and_pairing_payloads_equal_repo_path_payloads_join() {
        let (_r, url) = bare();
        let (_da, a) = app().await;
        let v = a
            .create_team_vault(emitter(), "Platform".into(), form(&url))
            .await
            .unwrap();
        let id = parse_id(&v.id).unwrap();
        let made = a.create_invite(&v.id, &[]).unwrap();
        let other = a.create_invite(&v.id, &[]).unwrap();
        let (_db, b) = app().await;
        b.join_vault(
            emitter(),
            text_for(&url, &fp_of(&a), &made.code),
            AuthDto::Agent,
            None,
        )
        .await
        .unwrap();
        let (_pw, payload) = b.outgoing_join(id).unwrap();
        let (name, bytes) = hopkeel_core::nearby::read_request(&payload).unwrap();
        assert_eq!(bytes, ref_bytes(&url, &name), "the repo path's exact bytes");

        let rec = Arc::new(Rec::default());
        let inv = parse_id(&made.id).unwrap();
        let mut wrong = a.join_handler(rec.clone(), 1, id, parse_id(&other.id).unwrap());
        assert_eq!(wrong(&payload), None);
        let mut listen = a.join_handler(rec.clone(), 1, id, inv);
        assert_eq!(listen(b"junk"), None);
        assert_eq!(listen(&payload).as_deref(), Some(&b"held"[..]));
        // Sent again (a retry after a lost answer): delivered, no second card.
        assert_eq!(listen(&payload).as_deref(), Some(&b"held"[..]));
        assert_eq!(rec.requests().len(), 1);
        let reqs = rec.requests();
        assert_eq!(reqs.len(), 1);
        assert_eq!(reqs[0].0, made.id);
        let r = reqs[0].1.clone();
        // The card's request is marked as received nearby, once.
        assert_eq!(*guard(&rec.1), vec![r.request_id.clone()]);
        // Ana's round finds the same ref on the remote: held already, no second card.
        round(&a, rec.clone(), id, Op::SyncNow).await.unwrap();
        assert_eq!(rec.requests().len(), 1);
        assert_eq!(a.list_invites(&v.id).unwrap()[0].requests, vec![r.clone()]);
        let bad = a
            .approve_join(emitter(), &v.id, &made.id, &r.request_id, "00", true)
            .unwrap_err();
        assert_eq!(bad.kind, "Conflict");
        approve(&a, &v.id, &made.id, &r).unwrap();
        assert_eq!(a.list_members(&v.id).unwrap().members.len(), 2);
    }

    /// A request Ana's round already holds, then sent nearby (twice): answered as delivered with
    /// no second card, so the requester stops. Other bytes under the same ref name: refused.
    #[tokio::test(flavor = "multi_thread")]
    async fn nearby_request_already_held_from_a_round_is_answered_delivered() {
        let w = world(1).await;
        let j = &w.joiners[0].1;
        let (_pw, payload) = j.outgoing_join(w.id).unwrap();
        let (name, bytes) = hopkeel_core::nearby::read_request(&payload).unwrap();
        let rec = Arc::new(Rec::default());
        let mut listen =
            w.a.join_handler(rec.clone(), 1, w.id, parse_id(&w.inv).unwrap());
        assert_eq!(listen(&payload).as_deref(), Some(&b"held"[..]));
        assert_eq!(listen(&payload).as_deref(), Some(&b"held"[..]));
        assert!(rec.requests().is_empty(), "held by the round: no new card");
        assert!(guard(&rec.1).is_empty(), "nor a nearby mark");
        // A valid request for the same invite, under the held request's name.
        let bundle = j.with(|u| crate::commands::members::my_bundle(u)).unwrap();
        let code = InviteCode::parse(&w.code).unwrap();
        let (_, other) = invite::join_request(&bundle, &code, now() + 1).unwrap();
        assert_ne!(other, bytes);
        let clash = hopkeel_core::nearby::request_payload(&name, &other);
        assert_eq!(listen(&clash), None);
        assert!(rec.requests().is_empty());
        assert_eq!(w.a.list_invites(&w.vid).unwrap()[0].requests, w.reqs);
    }

    /// Ana invites; Ben joins with the invite (a wrong admin pin stops first); Ana's next round
    /// raises the action item with Ben's name, devices and fingerprints; Approve adds him in one
    /// change, the invite is used, and the request ref is gone after the push; Ben, marked
    /// waiting, is a member after his next round (Approved).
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
        // The code is never at rest: only K(code). The file is owner-only.
        let at_rest = std::fs::read_to_string(&a.paths.invites).unwrap();
        assert!(!at_rest.contains(&made.code.replace('-', "")) && !at_rest.contains(&made.code));
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(&a.paths.invites)
                .unwrap()
                .permissions()
                .mode();
            assert_eq!(mode & 0o777, 0o600);
        }
        let listed = a.list_invites(&v.id).unwrap();
        assert_eq!((listed.len(), listed[0].state), (1, InviteState::Pending));
        assert_eq!(listed[0].rules[0].area, "prod/");
        assert!(listed[0].requests.is_empty());
        let admin_fp = fp_of(&a);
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
        assert_eq!(joined.joining, Some(JoinStatus::Waiting));
        assert_eq!(summary_of(&b, &v.id).joining, Some(JoinStatus::Waiting));
        assert_eq!(
            git(&url, &["for-each-ref", "refs/hopkeel/join/"])
                .lines()
                .count(),
            1
        );
        // Ben's own round while waiting: still waiting.
        round(&b, emitter(), id, Op::SyncNow).await.unwrap();
        assert_eq!(summary_of(&b, &v.id).joining, Some(JoinStatus::Waiting));

        // Ana's round: the action item, with what she confirms.
        let rec = Arc::new(Rec::default());
        round(&a, rec.clone(), id, Op::SyncNow).await.unwrap();
        let ev = rec.requests();
        assert_eq!(ev.len(), 1, "{ev:?}");
        let ben_device = b.with(|u| Ok(u.keys.device_name().to_owned())).unwrap();
        let (inv, req) = &ev[0];
        assert_eq!(inv, &made.id);
        assert_eq!(req.devices[0].fingerprint, fp_of(&b));
        assert_eq!(req.devices[0].name, ben_device);
        let ben_recovery = b
            .with(|u| Ok(u.keys.recovery_recipient().to_string()))
            .unwrap();
        assert_eq!(
            req.recovery,
            KeyBundle {
                recovery: ben_recovery,
                ..b.with(|u| my_bundle(u)).unwrap()
            }
            .recovery_fingerprint()
        );
        // Raised once, not every round.
        round(&a, rec.clone(), id, Op::SyncNow).await.unwrap();
        assert_eq!(rec.requests().len(), 1);
        assert_eq!(a.list_invites(&v.id).unwrap()[0].requests.len(), 1);

        let e = a
            .approve_join(
                emitter(),
                &v.id,
                &made.id,
                &req.request_id,
                &req.digest,
                false,
            )
            .unwrap_err();
        assert_eq!(e.kind, "InvalidInput");
        approve(&a, &v.id, &made.id, req).unwrap();
        assert_eq!(a.list_invites(&v.id).unwrap()[0].state, InviteState::Used);
        let e = approve(&a, &v.id, &made.id, req).unwrap_err();
        assert_eq!(e.kind, "NotFound", "single use: {e:?}");
        let ben = b.with(|u| Ok(u.keys.person())).unwrap();
        let members = a.list_members(&v.id).unwrap().members;
        let m = members.iter().find(|m| m.id == ben.to_string()).unwrap();
        assert_eq!(m.rules[0].area, "prod/");
        // The round pushes the approval; the request stays until the approval is the trusted
        // head (the next round), then goes.
        round(&a, rec.clone(), id, Op::SyncNow).await.unwrap();
        assert_ne!(git(&url, &["for-each-ref", "refs/hopkeel/join/"]), "");
        round(&a, rec.clone(), id, Op::SyncNow).await.unwrap();
        assert_eq!(git(&url, &["for-each-ref", "refs/hopkeel/join/"]), "");
        // Ben's round: a member now, told Approved, the marker gone.
        let brec = Arc::new(Rec::default());
        round(&b, brec.clone(), id, Op::SyncNow).await.unwrap();
        let mine = summary_of(&b, &v.id);
        assert!(!mine.read_only);
        assert_eq!(mine.joining, None);
        assert_eq!(brec.count(|e| matches!(e, JoinEvent::Approved { .. })), 1);
        // Revoke removes an invite; a member can't make one.
        let other = a.create_invite(&v.id, &[]).unwrap();
        a.revoke_invite(&other.id).unwrap();
        assert_eq!(a.list_invites(&v.id).unwrap().len(), 1);
        assert_eq!(a.revoke_invite(&other.id).unwrap_err().kind, "NotFound");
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
        let w = world(2).await;
        let (b, c) = (&w.joiners[0].1, &w.joiners[1].1);
        let rec = Arc::new(Rec::default());
        round(&w.a, rec.clone(), w.id, Op::SyncNow).await.unwrap();
        assert!(rec.requests().is_empty(), "already raised");
        assert_eq!(w.a.list_invites(&w.vid).unwrap()[0].requests.len(), 2);
        let by = |s: &Arc<AppState>| {
            w.reqs
                .iter()
                .find(|r| r.devices[0].fingerprint == fp_of(s))
                .unwrap()
        };
        approve(&w.a, &w.vid, &w.inv, by(c)).unwrap();
        let members = w.a.list_members(&w.vid).unwrap().members;
        assert!(members.iter().any(|m| m.fingerprint == fp_of(c)));
        assert!(
            !members.iter().any(|m| m.fingerprint == fp_of(b)),
            "never the other"
        );
        let e = approve(&w.a, &w.vid, &w.inv, by(b)).unwrap_err();
        assert!(matches!(e.kind.as_str(), "NotFound" | "Conflict"), "{e:?}");
        assert!(w.a.list_invites(&w.vid).unwrap()[0].requests.is_empty());
        // Ben's request goes at the next round (the invite is used), Cleo's once her approval is
        // the trusted head; Ben is told Declined.
        round(&w.a, rec.clone(), w.id, Op::SyncNow).await.unwrap();
        round(&w.a, rec.clone(), w.id, Op::SyncNow).await.unwrap();
        assert_eq!(git(&w.url, &["for-each-ref", "refs/hopkeel/join/"]), "");
        let brec = Arc::new(Rec::default());
        round(b, brec.clone(), w.id, Op::SyncNow).await.unwrap();
        assert_eq!(brec.count(|e| matches!(e, JoinEvent::Declined { .. })), 1);
        assert_eq!(summary_of(b, &w.vid).joining, Some(JoinStatus::Declined));
        round(b, brec.clone(), w.id, Op::SyncNow).await.unwrap();
        assert_eq!(
            brec.count(|e| matches!(e, JoinEvent::Declined { .. })),
            1,
            "once"
        );
    }

    /// Two Approves of one invite at once (its two requests): exactly one person is added.
    #[tokio::test(flavor = "multi_thread")]
    async fn concurrent_approvals_add_one_person() {
        let w = world(2).await;
        let mut hs = vec![];
        for r in w.reqs.clone() {
            let (a, vid, inv) = (w.a.clone(), w.vid.clone(), w.inv.clone());
            hs.push(std::thread::spawn(move || {
                approve(&a, &vid, &inv, &r).map(|_| ())
            }));
        }
        let res: Vec<_> = hs.into_iter().map(|h| h.join().unwrap()).collect();
        assert_eq!(res.iter().filter(|r| r.is_ok()).count(), 1, "{res:?}");
        assert_eq!(members(&w), 2, "the admin and one joiner");
    }

    /// The invite can't be reserved (invites.toml unwritable): nothing is committed, and once it
    /// can be, the invite still adds exactly one person.
    #[cfg(unix)]
    #[tokio::test(flavor = "multi_thread")]
    async fn failed_reserve_commits_nothing_and_invite_stays_single_use() {
        use std::os::unix::fs::PermissionsExt;
        let w = world(2).await;
        let dir = w.a.paths.invites.parent().unwrap().to_owned();
        std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o500)).unwrap();
        let r1 = approve(&w.a, &w.vid, &w.inv, &w.reqs[0]);
        std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o700)).unwrap();
        assert!(r1.is_err());
        assert_eq!(members(&w), 1, "nothing committed");
        assert_eq!(
            w.a.list_invites(&w.vid).unwrap()[0].state,
            InviteState::Pending
        );
        let rec = Arc::new(Rec::default());
        round(&w.a, rec.clone(), w.id, Op::SyncNow).await.unwrap();
        approve(&w.a, &w.vid, &w.inv, &w.reqs[1]).unwrap();
        assert!(approve(&w.a, &w.vid, &w.inv, &w.reqs[0]).is_err());
        round(&w.a, rec.clone(), w.id, Op::SyncNow).await.unwrap();
        assert!(approve(&w.a, &w.vid, &w.inv, &w.reqs[0]).is_err());
        assert_eq!(members(&w), 2);
    }

    /// A request shown to the admin is replaced at the same ref by another bundle (after a round
    /// without it): the card is withdrawn, and Approve with the digest the admin saw is refused.
    #[tokio::test(flavor = "multi_thread")]
    async fn approve_refuses_a_bundle_swapped_at_the_same_ref() {
        let w = world(1).await;
        let seen = w.reqs[0].clone();
        let name = format!("{}{}/request", invite::JOIN_PREFIX, seen.request_id);
        git(&w.url, &["update-ref", "-d", &name]);
        let rec = Arc::new(Rec::default());
        round(&w.a, rec.clone(), w.id, Op::SyncNow).await.unwrap();
        assert_eq!(
            rec.count(|e| matches!(e, JoinEvent::Withdrawn { request_id, .. } if *request_id == seen.request_id)),
            1
        );
        assert!(w.a.list_invites(&w.vid).unwrap()[0].requests.is_empty());
        // Eve, holding the leaked text, pushes her bundle under the same code at the same ref.
        let (_de, eve) = app().await;
        let bundle = eve.with(|u| my_bundle(u)).unwrap();
        let c = InviteCode::parse(&w.code).unwrap();
        let eve_bytes = invite::join_request(&bundle, &c, now()).unwrap();
        let r = engine::remote(
            hopkeel_core::sync::transport::TransportCtx {
                url: hopkeel_core::sync::transport::RemoteUrl::parse(&w.url).unwrap(),
                ssh: None,
                https: None,
                rt: tokio::runtime::Handle::current(),
            },
            None,
        );
        let (n2, b2) = (name.clone(), eve_bytes.1);
        let store_dir = w.a.paths.teams.join(&w.vid);
        tokio::task::spawn_blocking(move || {
            r.push_ref(&*history::open(&store_dir).unwrap(), &n2, &b2)
                .unwrap()
        })
        .await
        .unwrap();
        round(&w.a, rec.clone(), w.id, Op::SyncNow).await.unwrap();
        let fresh = rec.requests();
        let (_, now_shown) = fresh.last().unwrap();
        assert_eq!(now_shown.request_id, seen.request_id, "same ref");
        assert_ne!(now_shown.digest, seen.digest);
        let e = approve(&w.a, &w.vid, &w.inv, &seen).unwrap_err();
        assert!(matches!(e.kind.as_str(), "NotFound" | "Conflict"), "{e:?}");
        assert_eq!(members(&w), 1);
    }

    /// A forger signs an anchor whose tree names the real admin's key (its device entry), so the
    /// anchor "signer" looked up in the tree is the real admin. The history doesn't verify under
    /// the pin: the join stops (PinMismatch) before any request is pushed.
    #[tokio::test(flavor = "multi_thread")]
    async fn forged_anchor_naming_the_real_admin_stops_before_any_request() {
        struct Forger {
            me: Arc<hopkeel_core::crypto::KeyStore>,
            shown: ssh_key::PublicKey,
        }
        impl Signer for Forger {
            fn person(&self) -> EntityId {
                self.me.person()
            }
            fn device(&self) -> EntityId {
                self.me.device()
            }
            fn public_key(&self) -> ssh_key::PublicKey {
                self.shown.clone()
            }
            fn device_name(&self) -> &str {
                self.me.device_name()
            }
            fn age_recipient(&self) -> age::x25519::Recipient {
                self.me.age_recipient()
            }
            fn sign(&self, ns: &str, msg: &[u8]) -> hopkeel_core::Result<ssh_key::SshSig> {
                self.me.sign(ns, msg)
            }
        }
        let (_da, a) = app().await;
        let real = a.with(|u| Ok(u.keys.public_key())).unwrap();
        let kd = tempfile::tempdir().unwrap();
        let (mallory, _) = hopkeel_core::crypto::KeyStore::create_with_work_factor(
            kd.path(),
            &secrecy::SecretString::from("p"),
            "mallory",
            1,
        )
        .unwrap();
        let mallory = Arc::new(mallory);
        let recovery = mallory.recovery_recipient();
        let forger = Arc::new(Forger {
            me: mallory,
            shown: real,
        });
        let (_r, url) = bare();
        let vd = tempfile::tempdir().unwrap();
        let root = vd.path().join("v");
        let v =
            hopkeel_core::vault::Vault::create_team(&root, "Platform", forger, &recovery).unwrap();
        drop(v);
        let ctx = hopkeel_core::sync::transport::TransportCtx {
            url: hopkeel_core::sync::transport::RemoteUrl::parse(&url).unwrap(),
            ssh: None,
            https: None,
            rt: tokio::runtime::Handle::current(),
        };
        let root2 = root.clone();
        tokio::task::spawn_blocking(move || {
            let st = history::open(&root2).unwrap();
            let head = hopkeel_core::store::VaultStore::head(&*st)
                .unwrap()
                .unwrap();
            let out = engine::remote(ctx, None).push(&*st, &head, None).unwrap();
            assert_eq!(out, hopkeel_core::sync::PushOutcome::Pushed);
        })
        .await
        .unwrap();
        let (_db, b) = app().await;
        let e = b
            .join_vault(
                emitter(),
                text_for(&url, &fp_of(&a), "ABCDEFGH23"),
                AuthDto::Agent,
                None,
            )
            .await
            .unwrap_err();
        assert_eq!(e.kind, "PinMismatch", "{e:?}");
        assert_eq!(git(&url, &["for-each-ref", "refs/hopkeel/join/"]), "");
        assert_eq!(b.list_vaults().unwrap().len(), 1);
    }

    /// Rejected payloads (not a request) and requests for a revoked invite are deleted at the
    /// admin's next round; a fetch failure is told once as a notice.
    #[tokio::test(flavor = "multi_thread")]
    async fn junk_and_revoked_requests_are_deleted_and_a_read_failure_is_told() {
        let w = world(1).await;
        // A ref that is no request payload.
        let head = git(&w.url, &["rev-parse", "refs/heads/main"]);
        let junk = format!("{}{}/request", invite::JOIN_PREFIX, "ab".repeat(16));
        git(&w.url, &["update-ref", &junk, head.trim()]);
        w.a.revoke_invite(&w.inv).unwrap();
        let rec = Arc::new(Rec::default());
        round(&w.a, rec.clone(), w.id, Op::SyncNow).await.unwrap();
        assert_eq!(git(&w.url, &["for-each-ref", "refs/hopkeel/join/"]), "");
        // (Revoke itself dropped the card: the UI made that change.)
        assert!(w.a.list_invites(&w.vid).unwrap().is_empty());
        // More than 64 refs: the read fails, told once.
        let _ = w.a.create_invite(&w.vid, &[]).unwrap();
        for i in 0..65 {
            git(
                &w.url,
                &[
                    "update-ref",
                    &format!("{}{:032x}/request", invite::JOIN_PREFIX, i),
                    head.trim(),
                ],
            );
        }
        round(&w.a, rec.clone(), w.id, Op::SyncNow).await.unwrap();
        round(&w.a, rec.clone(), w.id, Op::SyncNow).await.unwrap();
        assert_eq!(rec.count(|e| matches!(e, JoinEvent::Failed { .. })), 1);
    }

    /// The reserve passes but the commit fails (Ben was added outside the invite flow): the
    /// invite is Pending again, its requests are back, and the next Approve adds exactly one
    /// person; the dropped request's card is withdrawn.
    #[tokio::test(flavor = "multi_thread")]
    async fn failed_commit_rolls_back_the_reserve() {
        let w = world(2).await;
        let b = &w.joiners[0].1;
        let rb = w
            .reqs
            .iter()
            .find(|r| r.devices[0].fingerprint == fp_of(b))
            .unwrap()
            .clone();
        let rc = w
            .reqs
            .iter()
            .find(|r| r.request_id != rb.request_id)
            .unwrap()
            .clone();
        let bundle = b.with(|u| my_bundle(u)).unwrap();
        w.a.add_person_bundle(emitter(), w.id, &bundle, Role::Member, &[])
            .unwrap();
        let e = approve(&w.a, &w.vid, &w.inv, &rb).unwrap_err();
        assert_eq!(e.kind, "Conflict", "{e:?}");
        let l = w.a.list_invites(&w.vid).unwrap();
        assert_eq!((l[0].state, l[0].requests.len()), (InviteState::Pending, 2));
        let at_rest = load(&w.a.paths.invites).unwrap();
        assert!(!at_rest[0].used && at_rest[0].request.is_none() && at_rest[0].joiner.is_none());
        let rec = Arc::new(Rec::default());
        w.a.approve_join(
            rec.clone(),
            &w.vid,
            &w.inv,
            &rc.request_id,
            &rc.digest,
            true,
        )
        .unwrap();
        assert_eq!(
            members(&w),
            3,
            "Ben (outside the flow) and exactly one by the invite"
        );
        assert_eq!(
            rec.count(|e| matches!(e, JoinEvent::Withdrawn { request_id, .. } if *request_id == rb.request_id)),
            1
        );
        assert!(approve(&w.a, &w.vid, &w.inv, &rb).is_err());
    }

    /// Between an Approve's reserve and its commit, a round must not delete the request or forget
    /// it: only once the joiner is in the trusted policy.
    #[tokio::test(flavor = "multi_thread")]
    async fn reserved_but_uncommitted_request_is_kept() {
        let w = world(1).await;
        let b = &w.joiners[0].1;
        let name = format!("{}{}/request", invite::JOIN_PREFIX, w.reqs[0].request_id);
        let person = b.with(|u| Ok(u.keys.person())).unwrap();
        let inv_id = parse_id(&w.inv).unwrap();
        w.a.joins
            .edit(&w.a.paths.invites, |all| {
                for i in all.iter_mut().filter(|i| i.id == inv_id) {
                    i.used = true;
                    i.request = Some(name.clone());
                    i.joiner = Some(person);
                }
                Ok(((), true))
            })
            .unwrap();
        round(&w.a, emitter(), w.id, Op::SyncNow).await.unwrap();
        assert!(!git(&w.url, &["for-each-ref", &name]).is_empty(), "kept");
        assert_eq!(
            load(&w.a.paths.invites).unwrap()[0].request.as_deref(),
            Some(name.as_str())
        );
        // Committed and pushed: now it goes.
        let bundle = b.with(|u| my_bundle(u)).unwrap();
        w.a.add_person_bundle(emitter(), w.id, &bundle, Role::Member, &[])
            .unwrap();
        round(&w.a, emitter(), w.id, Op::SyncNow).await.unwrap();
        round(&w.a, emitter(), w.id, Op::SyncNow).await.unwrap();
        assert_eq!(git(&w.url, &["for-each-ref", &name]), "");
        assert!(load(&w.a.paths.invites).unwrap()[0].request.is_none());
    }

    /// An approval that never reached the remote (reserved, no commit) and then a Revoke: the
    /// next round deletes the request, and the joiner is told Declined. Not held forever.
    #[tokio::test(flavor = "multi_thread")]
    async fn revoking_a_used_invite_whose_approval_never_landed_declines() {
        let w = world(1).await;
        let b = &w.joiners[0].1;
        let name = format!("{}{}/request", invite::JOIN_PREFIX, w.reqs[0].request_id);
        // Reserved as Approve reserves (used, with the request and joiner), but its commit never
        // landed: the state a crash between the reserve and the commit, or a lost commit, leaves.
        let person = b.with(|u| Ok(u.keys.person())).unwrap();
        let inv_id = parse_id(&w.inv).unwrap();
        w.a.joins
            .edit(&w.a.paths.invites, |all| {
                for i in all.iter_mut().filter(|i| i.id == inv_id) {
                    i.used = true;
                    i.request = Some(name.clone());
                    i.joiner = Some(person);
                }
                Ok(((), true))
            })
            .unwrap();
        round(&w.a, emitter(), w.id, Op::SyncNow).await.unwrap();
        assert!(!git(&w.url, &["for-each-ref", &name]).is_empty(), "held");
        assert_eq!(members(&w), 1);
        w.a.revoke_invite(&w.inv).unwrap();
        let i = &load(&w.a.paths.invites).unwrap()[0];
        assert!(i.request.is_none() && i.joiner.is_none(), "cleared");
        round(&w.a, emitter(), w.id, Op::SyncNow).await.unwrap();
        assert_eq!(git(&w.url, &["for-each-ref", &name]), "", "deleted");
        let brec = Arc::new(Rec::default());
        round(b, brec.clone(), w.id, Op::SyncNow).await.unwrap();
        assert_eq!(brec.count(|e| matches!(e, JoinEvent::Declined { .. })), 1);
        assert_eq!(summary_of(b, &w.vid).joining, Some(JoinStatus::Declined));
    }

    /// Revoking a used invite whose approval did land: the request still goes, and the joiner is
    /// told Approved, never Declined.
    #[tokio::test(flavor = "multi_thread")]
    async fn revoking_a_used_invite_after_its_approval_landed_still_approves() {
        let w = world(1).await;
        let b = &w.joiners[0].1;
        approve(&w.a, &w.vid, &w.inv, &w.reqs[0]).unwrap();
        round(&w.a, emitter(), w.id, Op::SyncNow).await.unwrap();
        w.a.revoke_invite(&w.inv).unwrap();
        round(&w.a, emitter(), w.id, Op::SyncNow).await.unwrap();
        round(&w.a, emitter(), w.id, Op::SyncNow).await.unwrap();
        assert_eq!(git(&w.url, &["for-each-ref", "refs/hopkeel/join/"]), "");
        let brec = Arc::new(Rec::default());
        round(b, brec.clone(), w.id, Op::SyncNow).await.unwrap();
        assert_eq!(brec.count(|e| matches!(e, JoinEvent::Approved { .. })), 1);
        assert_eq!(brec.count(|e| matches!(e, JoinEvent::Declined { .. })), 0);
        assert_eq!(members(&w), 2);
    }
}
