//! Team vaults (M3 Task 10): add one by cloning it (trust on first use before anything is listed),
//! create one in an empty repository, remove it from this computer, its overview and settings,
//! and reopening them at unlock from the device-local registry (M3-R13).
//!
//! Nothing a team vault holds is listed before the user trusts its admins: a clone waits in
//! `AppState::setups`, outside `Vaults` and the registry, until `trust_first_use`.
use std::collections::{BTreeSet, HashMap};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use hopkeel_core::change::{summary, Signer};
use hopkeel_core::crypto::KeyStore;
use hopkeel_core::model::EntityId;
use hopkeel_core::policy::Role;
use hopkeel_core::ssh::chain::identity_auth;
use hopkeel_core::ssh::known_hosts::KnownHosts;
use hopkeel_core::ssh::{ConnLog, ResolvedAuth};
use hopkeel_core::store::{self as history, ChangeId, VaultStore};
use hopkeel_core::sync::transport::{
    dial_strict, ApprovedSlot, Credential, HttpsCtx, RemoteUrl, TransportCtx,
};
use hopkeel_core::sync::{
    self as engine, review, FailKind, PushFailure, PushOutcome, SyncProvider, SyncState,
};
use hopkeel_core::vault::paths::SECRETS_DIR;
use hopkeel_core::vault::{TeamListing, Vault};
use hopkeel_core::verify::TeamView;
use hopkeel_core::verify::{FirstUse, TrustState};
use secrecy::SecretString;
use serde::{Deserialize, Serialize};
use specta::Type;
use tauri::{AppHandle, State};

use super::session::{quick_hop, AppEmitter, SessionEvent, Sink};
use crate::error::{AppError, Result};
use crate::registry::{Auth, Entry, Registry, VaultPrefs};
use crate::state::{blocking, guard, parse_id, AppState, Emitter, LastSync, OpenVault, Unlocked};
use crate::sync_service::{offline, Op, SyncAttention};

/// Clone and first-sync progress, one event per step reached (`VaultProgress`).
pub const VAULT_EVENT: &str = "vault-progress";
/// The first-sync stepper's rows (M3-R17: "step N of 7").
pub const STEPS: u32 = 7;
const TOKEN_MAX: usize = 4096;
const CA_MAX: usize = 64 * 1024;

/// How to sign in to a remote. ssh: `Agent` or `Identity` (a personal-vault identity id); https:
/// `CredentialHelper` or `Token` (the token itself travels once, in `AddVaultForm::token`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(tag = "type", content = "value")]
pub enum AuthDto {
    Agent,
    Identity(String),
    CredentialHelper,
    Token,
}

/// The vault an address already holds (FirstRunVaultFound): its name and its admins' names.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Type)]
pub struct FoundVaultDto {
    pub name: String,
    pub admins: Vec<String>,
}

/// Add or create a team vault. `token` is sealed into the personal vault and never sent back.
/// No `Debug`: it can carry a token.
#[derive(Deserialize, Type)]
pub struct AddVaultForm {
    pub url: String,
    pub auth: AuthDto,
    pub ca_pem: Option<String>,
    pub token: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Type)]
#[serde(rename_all = "lowercase")]
pub enum VaultRole {
    /// The personal vault.
    Owner,
    Admin,
    Member,
}

/// Mirrors core's `FailKind`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Type)]
pub enum FailKindDto {
    Ahead,
    Protected,
    NoWrite,
    ForcePush,
    PushRule,
    TooLarge,
    Other,
}

impl From<FailKind> for FailKindDto {
    fn from(k: FailKind) -> Self {
        match k {
            FailKind::Ahead => Self::Ahead,
            FailKind::Protected => Self::Protected,
            FailKind::NoWrite => Self::NoWrite,
            FailKind::ForcePush => Self::ForcePush,
            FailKind::PushRule => Self::PushRule,
            FailKind::TooLarge => Self::TooLarge,
            FailKind::Other => Self::Other,
        }
    }
}

/// Mirrors core's `SyncState`, plus what the app knows on top of it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Type)]
#[serde(tag = "type")]
pub enum SyncStateDto {
    UpToDate,
    Offline {
        queued: u32,
    },
    Behind {
        incoming: u32,
    },
    PushFailed {
        /// libgit2's or the ref's reason, with what the server said after it.
        reason: String,
        /// What the refusal was, for the plain-words card (T9d B2).
        kind: FailKindDto,
        /// The server's own words alone (cleaned, secrets hidden), when it said any.
        said: Option<String>,
    },
    WaitingForReview {
        unverified: u32,
    },
    /// A team vault refused incoming changes and nothing past them applies yet (see core's
    /// `SyncState::ChangesRefused`).
    ChangesRefused {
        refused: u32,
    },
    Conflicts {
        paths: Vec<String>,
    },
    LocalChangesRefused {
        count: u32,
        reason: String,
    },
    HistoryRewritten,
    LocalOnly,
    /// Sync is paused for this vault on this computer.
    Paused,
    /// Not synced since unlock.
    NotSynced,
}

#[expect(
    clippy::trivially_copy_pass_by_ref,
    reason = "serde passes the field by reference"
)]
fn is_zero(x: &u32) -> bool {
    *x == 0
}

fn n(x: usize) -> u32 {
    u32::try_from(x).unwrap_or(u32::MAX)
}

impl From<&SyncState> for SyncStateDto {
    fn from(s: &SyncState) -> Self {
        match s {
            SyncState::UpToDate => Self::UpToDate,
            SyncState::Offline { queued } => Self::Offline { queued: n(*queued) },
            SyncState::Behind { incoming } => Self::Behind {
                incoming: n(*incoming),
            },
            SyncState::PushFailed(f) => Self::PushFailed {
                reason: f.to_string(),
                kind: f.kind.into(),
                said: f.said.clone(),
            },
            SyncState::WaitingForReview { unverified } => Self::WaitingForReview {
                unverified: n(*unverified),
            },
            SyncState::ChangesRefused { refused } => Self::ChangesRefused {
                refused: n(*refused),
            },
            SyncState::Conflicts { paths } => Self::Conflicts {
                paths: paths.clone(),
            },
            SyncState::LocalChangesRefused { count, reason } => Self::LocalChangesRefused {
                count: n(*count),
                reason: reason.clone(),
            },
            SyncState::HistoryRewritten => Self::HistoryRewritten,
            SyncState::LocalOnly => Self::LocalOnly,
        }
    }
}

#[derive(Debug, Clone, Serialize, Type)]
pub struct VaultSummaryDto {
    pub id: String,
    pub name: String,
    pub remote: Option<String>,
    pub role: VaultRole,
    pub state: SyncStateDto,
    pub unverified: u32,
    /// Of those, the ones Keep ignoring hides on this device (they need no one's attention).
    /// Left out when none.
    #[serde(skip_serializing_if = "is_zero")]
    #[specta(optional)]
    pub ignored: u32,
    /// "Ask before sending changes" is on here: every change waits to be sent (owner R2).
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    #[specta(optional)]
    pub ask_before_sending: bool,
    pub conflicts: u32,
    /// Not a member at the trusted head, or a newer format: edits are refused.
    pub read_only: bool,
    /// What the last round left for the user: sign in, or its error (shown beside `state`).
    pub attention: Option<SyncAttention>,
    /// Joined with an invite: waiting for an admin's approval, or the request was declined.
    pub joining: Option<JoinStatus>,
    /// The personal vault was re-created by a recovery and the remote still holds the old
    /// history: "Push my version" replaces it, only after the user confirms (never automatic).
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    #[specta(optional)]
    pub replace_remote: bool,
    /// Why the vault is read-only, when it is.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[specta(optional)]
    pub read_only_reason: Option<ReadOnlyReason>,
    /// This device's changes waiting in Ready to send (owner R2): never pushed until sent.
    pub ready_to_send: u32,
    /// Changes this team vault refused and the Sync center says (until Dismiss).
    #[serde(skip_serializing_if = "Option::is_none")]
    #[specta(optional)]
    pub refused: Option<super::refused::RefusedDto>,
    /// Syncs over https through the system git credential helper, which background rounds can't
    /// use: "Sign in to sync" until a token is added.
    pub helper_sign_in: bool,
    /// Revoked devices of this person that could open a token still named for this team vault, by
    /// name, until that token is replaced on any of their devices (board UsabilityTokenFollows 3).
    /// Left out when none.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    #[specta(optional)]
    pub token_readable_by: Vec<String>,
    /// How this device signs in to the remote; left out without a remote.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[specta(optional)]
    pub sign_in: Option<AuthDto>,
    /// The account the sealed token signs in as, as the server named it when the sign-in was set
    /// (R02); left out when unknown (the server decides).
    #[serde(skip_serializing_if = "Option::is_none")]
    #[specta(optional)]
    pub account: Option<String>,
}

/// Why a vault is read-only here, in words for the user.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Type)]
#[serde(tag = "type")]
pub enum ReadOnlyReason {
    /// Made by a test build with folder access (`FOLDER_ACCESS_VAULT`), until an admin makes it
    /// standard (`Vault::make_standard`, run outside the app for now).
    FolderAccess { message: String },
    /// This device was recovered: its new key isn't in the vault until an admin re-adds it.
    Recovered { message: String },
    /// Written by a newer version of Hopkeel.
    NewerFormat,
    /// This device (or person) isn't a member at the trusted head.
    NotAMember,
}

/// The named reason a recovered device's team vault is read-only (Task 15 ruling).
pub const RECOVERED: &str =
    "This device was recovered. Ask an admin to re-add it \u{2014} send them your key file.";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Type)]
#[serde(rename_all = "lowercase")]
pub enum JoinStatus {
    Waiting,
    Declined,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Type)]
pub enum StepState {
    Done,
    Current,
    Pending,
    Failed,
}

#[derive(Debug, Clone, Serialize, Type)]
pub struct StepDto {
    pub label: String,
    pub detail: Option<String>,
    pub state: StepState,
}

#[derive(Debug, Clone, Serialize, Type)]
pub struct AdminDto {
    pub name: String,
    pub device: String,
    /// `SHA256:…`
    pub fingerprint: String,
    /// This device key signed the vault's anchor: the one the trust pin is checked against.
    pub signed_anchor: bool,
}

#[derive(Debug, Clone, Serialize, Type)]
pub struct MeDto {
    pub role: VaultRole,
    pub name: String,
}

/// What the first-sync stepper shows before anything is trusted.
#[derive(Debug, Clone, Serialize, Type)]
pub struct FirstUseDto {
    pub vault_id: String,
    pub name: String,
    /// Always `STEPS` rows.
    pub steps: Vec<StepDto>,
    pub admins: Vec<AdminDto>,
    pub me: Option<MeDto>,
    pub commits: u32,
    pub hosts: u32,
    pub secrets: u32,
    /// The admins here against those the personal vault recorded when another of this
    /// person's devices added the vault.
    pub recorded: AdminRecord,
}

/// The personal vault's record of a team vault's admins, against the admins at its head.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Type)]
#[serde(tag = "type")]
pub enum AdminRecord {
    /// No record (added on an older build, or never added): ask as for any vault.
    Unrecorded,
    /// The same admins as when it was added on `added_on`: the vault is added without asking.
    Same { added_on: String },
    /// Other admins than when it was added on `added_on`: ask, saying so. `new_admins`: the
    /// fingerprints the record doesn't hold (this person's own listed devices aside).
    Changed {
        added_on: String,
        new_admins: Vec<String>,
    },
}

/// `add_team_vault`: the stepper waiting for trust, or the vault already added because its
/// admins match the personal vault's record (`steps`: the stepper, every step done).
#[derive(Debug, Clone, Serialize, Type)]
#[serde(tag = "type", content = "data")]
pub enum AddTeamVaultDto {
    Trust(FirstUseDto),
    Added {
        vault: Box<VaultSummaryDto>,
        steps: FirstUseDto,
    },
}

/// The sorted admin device fingerprints [`FirstUse`] shows: what the personal vault records for
/// a team vault, and what a new device compares with it.
fn admin_fingerprints(f: &FirstUse) -> Vec<String> {
    let set: BTreeSet<String> = f.admins.iter().map(|a| a.2.clone()).collect();
    set.into_iter().collect()
}

/// The admin device fingerprints of the policy at `head` alone (sorted): what the personal vault
/// records for a team vault and what a new device compares with it. Never the anchor's too: an
/// admin removed since must not stay in the record.
fn admins_at(store: &dyn VaultStore, head: &ChangeId) -> Result<Vec<String>> {
    let p = engine::policy_at(store, head)?;
    let set: BTreeSet<String> = p
        .members
        .iter()
        .filter(|m| m.role == Role::Admin)
        .flat_map(|m| device_fingerprints(Some(m)))
        .collect();
    Ok(set.into_iter().collect())
}

/// Whether any change from `from` (excluded) to `to` changes a policy file, each against its
/// first parent: a member added and removed again in between leaves no difference overall.
fn touches_policy(store: &dyn VaultStore, from: &ChangeId, to: &ChangeId) -> Result<bool> {
    for c in store.range(Some(from), to)? {
        let parent = store.parents(&c)?.into_iter().next();
        if store
            .changed_paths(parent.as_ref(), &c)?
            .iter()
            .any(|p| hopkeel_core::verify::is_policy_path(p))
        {
            return Ok(true);
        }
    }
    Ok(false)
}

/// (genesis anchor change id, admin fingerprints): a record's body.
type AnchorAdmins = (String, Vec<String>);

/// What the personal vault records for a team vault trusted at `head`: its genesis anchor and
/// the admins at `head`.
fn record_at(store: &dyn VaultStore, head: &ChangeId) -> Result<AnchorAdmins> {
    let anchor = hopkeel_core::verify::first_use(store, head, None)?.anchor;
    Ok((anchor.0, admins_at(store, head)?))
}

/// `SHA256:` fingerprints of a member's devices.
fn device_fingerprints(m: Option<&hopkeel_core::policy::Member>) -> BTreeSet<String> {
    m.map(|m| {
        m.devices
            .iter()
            .filter_map(|d| ssh_key::PublicKey::from_openssh(&d.ssh).ok())
            .map(|p| p.fingerprint(ssh_key::HashAlg::Sha256).to_string())
            .collect()
    })
    .unwrap_or_default()
}

/// This person's device fingerprints as the personal vault lists them (signed by their own
/// devices, verified here), this device's included.
fn my_devices(u: &Unlocked) -> BTreeSet<String> {
    let k = &u.keys;
    let mut out = device_fingerprints(u.vaults.personal().policy().member(k.person()));
    out.insert(
        k.public_key()
            .fingerprint(ssh_key::HashAlg::Sha256)
            .to_string(),
    );
    out
}

/// What the personal vault recorded for a team vault.
struct Record {
    /// The genesis anchor's change id.
    anchor: String,
    /// The admins at the recorded heads.
    admins: Vec<String>,
    /// The trusted heads the devices recorded at; None when one can't be read.
    heads: Option<Vec<String>>,
    /// The name of a device that recorded it.
    added_on: String,
}

/// What the personal vault recorded for team vault `vault`. None without a record, or with one
/// that can't be read or predates the anchor.
fn record_for(u: &Unlocked, vault: EntityId) -> Option<Record> {
    let p = u.vaults.personal();
    let r = p.team_admins(vault).ok().flatten()?;
    Some(Record {
        anchor: r.anchor?,
        admins: r.admins,
        heads: p.team_admins_heads(vault),
        added_on: p
            .team_admins_added_on(vault)
            .unwrap_or_else(|| "another device".to_owned()),
    })
}

/// What a new device would trust of `tip` under record `r`, worked out as `trust_setup` will
/// (the same pin, from the anchor forward): the admins at the verified head `v`, and the devices
/// `v` lists for `person`. None, so the device asks, unless the served genesis anchor is the
/// recorded one, its history verifies from it, and `v` contains every recorded head (no rollback
/// to before a change the record followed). A fork from the anchor by an admin removed since
/// fails the last: past the recorded heads it no longer signs anything that verifies.
fn verified_basis(
    store: &dyn VaultStore,
    vault: EntityId,
    tip: &ChangeId,
    f: &FirstUse,
    r: &Record,
    person: EntityId,
) -> Option<(Vec<String>, BTreeSet<String>)> {
    if f.anchor.0 != r.anchor || f.anchor_signer.is_none() {
        return None;
    }
    let heads = r.heads.as_ref().filter(|h| !h.is_empty())?;
    let mut t = setup_pin(vault, f);
    let v = hopkeel_core::verify::advance(store, &mut t, tip)
        .ok()?
        .new_head?;
    for h in heads {
        // A recorded head missing from this history (NotFound) is a rollback or a fork.
        if !store.is_ancestor(&ChangeId(h.clone()), &v).unwrap_or(false) {
            return None;
        }
    }
    let p = engine::policy_at(store, &v).ok()?;
    Some((
        admins_at(store, &v).ok()?,
        device_fingerprints(p.member(person)),
    ))
}

/// The trust a clone's setup starts from when nothing else is pinned: the admins trust on first
/// use shows (anchor and tip), as a team vault.
fn setup_pin(vault: EntityId, f: &FirstUse) -> TrustState {
    let mut t = TrustState::new(vault);
    t.admins = f.admins.iter().map(|a| a.2.clone()).collect();
    t.no_review = true;
    t
}

/// The served vault against `record`, on `basis` ([`verified_basis`]: None asks). Pairing adds
/// a new device to the team vaults its person is in, so this person's own devices are left out
/// on both sides, but only those the personal vault lists (`mine`): every device the team vault
/// lists for this person at the verified head must be one of them, or the admins have changed.
/// A record that can't be read asks, as a missing one does. `f` (what the prompt shows) only
/// says who is new.
fn compare_admins(
    f: &FirstUse,
    record: Option<Record>,
    basis: Option<(Vec<String>, BTreeSet<String>)>,
    mine: &BTreeSet<String>,
) -> AdminRecord {
    let Some(Record {
        admins, added_on, ..
    }) = record
    else {
        return AdminRecord::Unrecorded;
    };
    let others = |v: Vec<String>| -> BTreeSet<String> {
        v.into_iter().filter(|x| !mine.contains(x)).collect()
    };
    let was = others(admins);
    let same =
        basis.is_some_and(|(now, mine_there)| mine_there.is_subset(mine) && others(now) == was);
    if same {
        AdminRecord::Same { added_on }
    } else {
        // A device of this person's that the personal vault doesn't list is new too.
        let new_admins = admin_fingerprints(f)
            .into_iter()
            .filter(|x| !was.contains(x) && !mine.contains(x))
            .collect();
        AdminRecord::Changed {
            added_on,
            new_admins,
        }
    }
}

/// One step of a clone or create reached; `url` says which form it belongs to.
#[derive(Debug, Clone, Serialize, Type)]
pub struct VaultProgress {
    pub url: String,
    /// 1-based, of `STEPS`.
    pub step: u32,
    pub label: String,
}

#[derive(Debug, Clone, Serialize, Type)]
pub struct HeadDto {
    /// Short change id.
    pub id: String,
    pub by: Option<String>,
    /// Unix seconds (u32: TypeScript `number`, good to 2106).
    pub time: u32,
}

#[derive(Debug, Clone, Serialize, Type)]
pub struct MemberDto {
    pub name: String,
    pub role: VaultRole,
    pub devices: u32,
}

#[derive(Debug, Clone, Serialize, Type)]
pub struct VaultOverviewDto {
    pub summary: VaultSummaryDto,
    /// The change in use; None for the personal vault.
    pub trusted_head: Option<HeadDto>,
    /// Local changes not yet on the remote (lost if the vault is removed).
    pub unsynced: u32,
    pub members: Vec<MemberDto>,
    pub hosts: u32,
    pub folders: u32,
    pub secrets: u32,
    pub format: String,
    /// Saved passwords and keys this person reads that this device can't open yet: under the
    /// admin-only rule an admin's Hopkeel shares them (re-review N4).
    pub not_shared: u32,
    /// This device's name, for saying which device they aren't shared with.
    pub device_name: String,
}

#[derive(Debug, Clone, Serialize, Type)]
pub struct VaultSettingsDto {
    pub id: String,
    pub name: String,
    pub url: String,
    pub auth: AuthDto,
    pub ca_pem: Option<String>,
    pub paused: bool,
    /// Only an admin can rename a team vault.
    pub can_rename: bool,
    pub format: String,
    /// "Ask before sending changes" on this device (owner R2).
    pub ask_before_sending: bool,
    /// This device's vault choices can't be read: the text says so (they fail safe meanwhile).
    pub prefs_error: Option<String>,
    /// The account the sealed token signs in as (R02); none when the server decides.
    pub account: Option<String>,
}

/// `token` replaces the sealed token (required when switching to `Token`). No `Debug`.
#[derive(Deserialize, Type)]
pub struct VaultSettingsForm {
    pub name: String,
    pub auth: AuthDto,
    pub token: Option<String>,
    pub ca_pem: Option<String>,
    pub paused: bool,
}

/// Owner ruling S(c): what moving this computer's access tokens over to all the person's devices
/// did, and the vaults where two devices hold different tokens and the person picks one.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Type)]
pub struct TokenMovesDto {
    /// Vaults whose token this computer named for every device just now ("now follow you").
    pub moved: Vec<String>,
    pub choose: Vec<TokenChoiceDto>,
}

/// One vault with more than one token named: its choices, this computer's first.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Type)]
pub struct TokenChoiceDto {
    pub vault_id: String,
    pub name: String,
    /// Secret ids (never a value); the first is this computer's when it holds one.
    pub tokens: Vec<String>,
    pub this_computer: Option<String>,
}

/// Sign-in as the commands hold it: a token is secret from receipt on.
#[derive(Clone)]
pub enum Signin {
    Agent,
    Identity(EntityId),
    CredentialHelper,
    Token(SecretString),
}

/// A clone waiting for trust on first use. Nothing in it is listed or opened.
pub struct Setup {
    pub(crate) dir: PathBuf,
    store: Box<dyn VaultStore>,
    pub(crate) first_use: FirstUse,
    pub(crate) url: String,
    pub(crate) signin: Signin,
    pub(crate) ca_pem: Option<String>,
    dto: FirstUseDto,
    /// Credentials the helper gave for the clone, kept once the vault is trusted.
    pub(crate) helper: ApprovedSlot,
}

pub type Setups = Mutex<HashMap<EntityId, Setup>>;

/// Deletes a setup's clone (cancel, failure, lock).
pub(crate) fn discard(teams: &Path, s: Setup) {
    let Setup { dir, store, .. } = s;
    // Closed first: Windows cannot delete the files of an open repository.
    drop(store);
    remove_under(teams, &dir);
}

fn role_of(r: Role) -> VaultRole {
    match r {
        Role::Admin => VaultRole::Admin,
        _ => VaultRole::Member,
    }
}

/// Checks the form against the URL's scheme; the token is wrapped at once.
pub(crate) fn check_form(f: AddVaultForm) -> Result<(String, Signin, Option<String>)> {
    let url = f.url.trim().to_owned();
    let parsed = RemoteUrl::parse(&url)?;
    if f.ca_pem.as_ref().is_some_and(|c| c.len() > CA_MAX) {
        return Err(AppError::invalid("the certificate file is too large"));
    }
    let token = f.token.map(SecretString::from);
    let signin = to_signin(f.auth, token)?;
    let ok = matches!(
        (&parsed, &signin),
        (RemoteUrl::Ssh { .. }, Signin::Agent | Signin::Identity(_))
            | (
                RemoteUrl::Https { .. },
                Signin::CredentialHelper | Signin::Token(_)
            )
            | (RemoteUrl::Local(_), _)
    );
    if !ok {
        return Err(AppError::invalid(match parsed {
            RemoteUrl::Ssh { .. } => "an ssh repository signs in with the SSH agent or an identity",
            _ => "an https repository signs in with a token or the git credential helper",
        }));
    }
    let ca = match parsed {
        RemoteUrl::Https { .. } => f.ca_pem.filter(|c| !c.trim().is_empty()),
        _ => None,
    };
    Ok((url, signin, ca))
}

/// The token the personal vault names for the team vault it lists at `url`, if it can be opened here.
fn named_token(u: &Unlocked, url: &str) -> Option<SecretString> {
    let p = u.vaults.personal();
    let listing = p.team_list().ok()?.into_iter().find(|l| l.url == url)?;
    let secret = p.token_of(&listing.id).ok()??;
    p.get_secret(secret, &u.keys).ok()
}

fn to_signin(a: AuthDto, token: Option<SecretString>) -> Result<Signin> {
    use secrecy::ExposeSecret;
    Ok(match a {
        AuthDto::Agent => Signin::Agent,
        AuthDto::Identity(id) => Signin::Identity(parse_id(&id)?),
        AuthDto::CredentialHelper => Signin::CredentialHelper,
        AuthDto::Token => {
            let t = token.ok_or_else(|| AppError::invalid("enter the access token"))?;
            let len = t.expose_secret().trim().len();
            if len == 0 || len > TOKEN_MAX || t.expose_secret().chars().any(char::is_control) {
                return Err(AppError::invalid("that access token is not valid"));
            }
            Signin::Token(SecretString::from(t.expose_secret().trim().to_owned()))
        }
    })
}

fn auth_dto(a: &Auth) -> AuthDto {
    match a {
        Auth::Agent => AuthDto::Agent,
        Auth::Identity { id } => AuthDto::Identity(id.to_string()),
        Auth::CredentialHelper => AuthDto::CredentialHelper,
        Auth::Token { .. } => AuthDto::Token,
    }
}

/// The user name an https URL carries, for token sign-in; forges ignore it or want the owner's.
fn https_user(url: &str) -> Option<String> {
    let rest = url.split_once("://")?.1;
    let auth = &rest[..rest.find('/').unwrap_or(rest.len())];
    auth.rsplit_once('@').map(|(u, _)| u.to_owned())
}

pub(crate) fn progress(e: &dyn Emitter, url: &str, step: u32, label: &str) {
    e.vault(&VaultProgress {
        url: url.to_owned(),
        step,
        label: label.to_owned(),
    });
}

/// Counts at `tip`: (commits, hosts, secrets).
fn counts(store: &dyn VaultStore, tip: &ChangeId) -> Result<(u32, u32, u32)> {
    let commits = store.range(None, tip)?.len();
    let files = store.list_at(tip)?;
    let hosts = files
        .iter()
        .filter(|f| {
            f.starts_with("hosts/") && f.ends_with(".toml") && !f.ends_with("/_folder.toml")
        })
        .count();
    let secrets = files
        .iter()
        .filter(|f| f.starts_with(&format!("{SECRETS_DIR}/")))
        .count();
    Ok((n(commits), n(hosts), n(secrets)))
}

fn first_use_dto(
    vault: EntityId,
    name: &str,
    host: &str,
    f: &FirstUse,
    c: (u32, u32, u32),
    recorded: AdminRecord,
) -> FirstUseDto {
    let (commits, hosts, secrets) = c;
    let step = |label: String, detail: Option<String>, state| StepDto {
        label,
        detail,
        state,
    };
    let me = f.me.as_ref().map(|(r, name)| MeDto {
        role: role_of(*r),
        name: name.clone(),
    });
    let steps = vec![
        step(format!("Connected to {host}"), None, StepState::Done),
        step("Signed in".into(), None, StepState::Done),
        step(
            "Downloaded the vault".into(),
            Some(format!("{commits} changes")),
            StepState::Done,
        ),
        match &me {
            Some(m) => step(
                "Found you in the member list".into(),
                Some(format!("{:?} · this device's key is listed", m.role)),
                StepState::Done,
            ),
            None => step(
                "Found you in the member list".into(),
                Some("This device is not a member yet: the vault opens read-only".into()),
                StepState::Failed,
            ),
        },
        step("Trust the vault's admins".into(), None, StepState::Current),
        step(
            "Check the commits against the trusted list".to_owned(),
            Some("Unverified ones wait for review; they never change what you use".into()),
            StepState::Pending,
        ),
        step(
            "Unlock the hosts you can read".into(),
            Some(format!("{hosts} hosts · {secrets} secrets")),
            StepState::Pending,
        ),
    ];
    FirstUseDto {
        vault_id: vault.to_string(),
        name: name.to_owned(),
        steps,
        admins: f
            .admins
            .iter()
            .map(|(name, device, fingerprint)| AdminDto {
                name: name.clone(),
                device: device.clone(),
                fingerprint: fingerprint.clone(),
                signed_anchor: f.anchor_signer.as_deref() == Some(fingerprint.as_str()),
            })
            .collect(),
        me,
        commits,
        hosts,
        secrets,
        recorded,
    }
}

/// `dir` removed, best effort: only under `root`, so a bad path can never delete elsewhere.
pub(crate) fn remove_under(root: &Path, dir: &Path) {
    if dir.starts_with(root) && dir != root {
        let _ = std::fs::remove_dir_all(dir);
    }
}

/// A recovery's new history waits to replace the remote's: the remote tip last fetched shares
/// history with what a re-genesis kept aside (the lost device may have pushed on top of it since)
/// and is not in the local branch. It clears once the push lands (the tip is then the new one).
fn replace_pending(v: &Vault) -> bool {
    let Some(st) = v.store() else { return false };
    let (Ok(Some(tip)), Ok(Some(head))) = (st.get_ref(hopkeel_core::sync::INCOMING), st.head())
    else {
        return false;
    };
    if st.is_ancestor(&tip, &head).unwrap_or(false) {
        return false;
    }
    st.refs_under(hopkeel_core::vault::PRE_RECOVERY)
        .unwrap_or_default()
        .iter()
        .any(|(_, kept)| matches!(st.merge_base(&tip, kept), Ok(Some(_))))
}

/// Why `v` (read-only) can't be changed here.
pub(crate) fn read_only_reason(
    v: &Vault,
    keys: &KeyStore,
    keys_dir: &Path,
    personal: bool,
) -> ReadOnlyReason {
    let me = keys.person();
    if v.newer_format() {
        ReadOnlyReason::NewerFormat
    } else if v.folder_access() {
        ReadOnlyReason::FolderAccess {
            message: hopkeel_core::vault::FOLDER_ACCESS_VAULT.into(),
        }
    } else if !personal
        && v.policy().member(me).is_some()
        && v.policy().device_by_key(&keys.public_key()).is_none()
        && KeyStore::recovered_pending(keys_dir, v.id())
    {
        ReadOnlyReason::Recovered {
            message: RECOVERED.into(),
        }
    } else {
        ReadOnlyReason::NotAMember
    }
}

fn summary(
    u: &Unlocked,
    o: &OpenVault,
    reg: &Registry,
    conflicts: &Path,
    keys_dir: &Path,
) -> VaultSummaryDto {
    let v = &o.vault;
    let entry = reg.get(v.id());
    let personal = v.id() == u.vaults.personal().id();
    let role = if personal {
        VaultRole::Owner
    } else {
        v.policy()
            .device_by_key(&u.keys.public_key())
            .map_or(VaultRole::Member, |(m, _)| role_of(m.role))
    };
    let pending =
        engine::pending_conflicts(&conflicts.join(v.id().to_string())).map_or(0, |c| c.len());
    let state = match (&o.last, entry) {
        _ if personal && entry.is_none() => SyncStateDto::LocalOnly,
        (_, Some(e)) if e.paused => SyncStateDto::Paused,
        (Some(l), _) => (&l.state).into(),
        (None, _) => SyncStateDto::NotSynced,
    };
    let read_only_reason = v
        .read_only()
        .then(|| read_only_reason(v, &u.keys, keys_dir, personal));
    VaultSummaryDto {
        // Filled in by `list_vaults`, outside the state lock (`outbox::Counts`).
        ready_to_send: 0,
        refused: None,
        helper_sign_in: entry.is_some_and(|e| e.auth == Auth::CredentialHelper),
        sign_in: entry.map(|e| auth_dto(&e.auth)),
        // Filled in by `list_vaults` from this device's prefs.
        account: None,
        replace_remote: personal && replace_pending(v),
        token_readable_by: if personal {
            vec![]
        } else {
            u.vaults.personal().token_notes(&v.id()).unwrap_or_default()
        },
        read_only_reason,
        id: v.id().to_string(),
        name: v.name().to_owned(),
        remote: entry.map(|e| e.url.clone()),
        role,
        state,
        unverified: o.last.as_ref().map_or(0, |l| n(l.unverified)),
        ignored: 0,
        ask_before_sending: false,
        conflicts: n(pending),
        read_only: v.read_only(),
        attention: o.attention.clone(),
        joining: entry.and_then(|e| e.joining.as_ref()).map(|j| {
            if j.declined {
                JoinStatus::Declined
            } else {
                JoinStatus::Waiting
            }
        }),
    }
}

impl AppState {
    pub(crate) fn conflicts_dir(&self, vault: EntityId) -> PathBuf {
        self.paths.conflicts.join(vault.to_string())
    }

    /// The personal vault plus every registry vault that opens, in registry order (M3-R12).
    /// A team vault that fails to open is left out (and logged); it never blocks unlock.
    /// Leftover clones of setups never trusted are deleted.
    pub(crate) fn open_all(&self, keys: Arc<KeyStore>, personal: Vault) -> Unlocked {
        if let Ok(rd) = std::fs::read_dir(&self.paths.teams) {
            for e in rd.flatten() {
                if e.file_name().to_string_lossy().starts_with("pending-") {
                    remove_under(&self.paths.teams, &e.path());
                }
            }
        }
        let mut vaults = crate::state::Vaults::new(OpenVault {
            vault: personal,
            trust: None,
            path: self.paths.vault.clone(),
            last: None,
            attention: None,
        });
        let reg = match Registry::load(&self.paths.registry) {
            // A missing registry reads as empty, and an empty one may be a truncated write: then
            // nothing is swept, or every clone would go.
            Ok(reg) if !self.paths.registry.exists() || reg.vaults.is_empty() => {
                let ids = std::fs::read_dir(&self.paths.teams).map_or(0, |rd| {
                    rd.flatten()
                        .filter(|e| parse_id(&e.file_name().to_string_lossy()).is_ok())
                        .count()
                });
                if ids > 0 {
                    log_open_failure(
                        "team vaults (vaults.toml is missing or empty; clones kept)",
                        "NotFound",
                    );
                }
                reg
            }
            Ok(reg) => {
                // A clone a crash left between its rename and its registry entry: named by a
                // vault id, not registered. Only swept when the registry read cleanly.
                if let Ok(rd) = std::fs::read_dir(&self.paths.teams) {
                    for e in rd.flatten() {
                        let orphan = parse_id(&e.file_name().to_string_lossy())
                            .is_ok_and(|id| reg.get(id).is_none());
                        if orphan && e.path() != self.paths.vault {
                            remove_under(&self.paths.teams, &e.path());
                        }
                    }
                }
                reg
            }
            Err(e) => {
                log_open_failure("registry", &e.kind);
                Registry::default()
            }
        };
        for e in reg.vaults {
            // The personal vault's remote: only its trust state; it is never opened as a clone.
            if e.id == vaults.personal().id() {
                // Ids are opaque to the trust file: the engine judges the trusted head here, so a
                // malformed one reads as damage, as a file that doesn't parse does.
                let loaded = TrustState::load(&self.paths.trust, e.id).and_then(|t| {
                    if let (Some(h), Some(st)) = (&t.trusted_head, vaults.personal().store()) {
                        if let Err(e @ hopkeel_core::CoreError::InvalidInput(_)) = st.parents(h) {
                            return Err(e);
                        }
                    }
                    Ok(t)
                });
                match loaded {
                    Ok(t) => {
                        if let Some(o) = vaults.get_mut(e.id) {
                            o.trust = Some(t);
                        }
                    }
                    Err(err) => {
                        log_open_failure("personal repository", &AppError::from(err).kind);
                        if let Some(o) = vaults.get_mut(e.id) {
                            o.attention = Some(SyncAttention::Error {
                                kind: "Damaged".into(),
                                message:
                                    "Sync setup is damaged \u{2014} remove and add the repository again"
                                        .into(),
                            });
                        }
                    }
                }
                continue;
            }
            let opened = TrustState::load(&self.paths.trust, e.id)
                .map_err(AppError::from)
                .and_then(|mut trust| {
                    // A team vault reviews nothing (owner, 2026-11-23): an earlier build's
                    // acceptances never count here.
                    trust.accepted.clear();
                    trust.no_review = true;
                    let signer: Arc<dyn Signer + Send + Sync> = keys.clone();
                    let (mut vault, _) =
                        Vault::open_clone(&e.path, Some(signer), trust.trusted_head.as_ref())?;
                    vault.set_hold_all(
                        VaultPrefs::load(&self.paths.registry)
                            .get(e.id)
                            .ask_before_sending,
                    );
                    if vault.id() != e.id {
                        return Err(AppError::new("Conflict", "the clone is another vault"));
                    }
                    if !vault.read_only() {
                        let _ = KeyStore::clear_recovered(&self.paths.keys, e.id);
                    }
                    vaults.add(OpenVault {
                        vault,
                        trust: Some(trust),
                        path: e.path.clone(),
                        last: None,
                        attention: None,
                    })
                });
            if let Err(err) = opened {
                log_open_failure("team vault", &err.kind);
            }
        }
        Unlocked { keys, vaults }
    }

    pub fn list_vaults(&self) -> Result<Vec<VaultSummaryDto>> {
        let reg = Registry::load(&self.paths.registry)?;
        let prefs = VaultPrefs::load(&self.paths.registry);
        let mut list: Vec<VaultSummaryDto> = self.with(|u| {
            Ok(u.vaults
                .iter()
                .map(|o| {
                    let mut d = summary(u, o, &reg, &self.paths.conflicts, &self.paths.keys);
                    d.ignored =
                        super::changes::ignored_waiting(&self.paths.trust, o).min(d.unverified);
                    if o.vault.is_team() {
                        d.refused = super::refused::shown(&self.paths.trust, o.vault.id());
                    }
                    // Read afresh: unreadable prefs fail safe (ask on), as the engine does.
                    let p = prefs.get(o.vault.id());
                    d.ask_before_sending = o.vault.is_team() && p.ask_before_sending;
                    d.account = p.account;
                    // Credentials a Sync now got from the helper let background rounds in.
                    d.helper_sign_in &= guard(&self.helper_slot(o.vault.id())).is_none();
                    d
                })
                .collect())
        })?;
        let counts = self.outbox_counts();
        for d in &mut list {
            if let Some(n) = parse_id(&d.id).ok().and_then(|id| counts.get(&id)) {
                d.ready_to_send = *n;
            }
        }
        Ok(list)
    }

    /// The remote connection for `url`: ssh dials through the app's route code (the pool, strict
    /// host keys, the UI prompt for an unknown key, new pins saved in the personal vault);
    /// https uses the token or the credential helper.
    /// Without `prompt` (a background round) nothing may ask the user: ssh dials strictly, and
    /// the credential helper never runs; only credentials it gave a user-started round earlier
    /// (`helper`) are used, else the user must sign in.
    pub(crate) async fn transport(
        self: &Arc<Self>,
        emitter: Arc<dyn Emitter>,
        url: &str,
        signin: &Signin,
        ca_pem: Option<String>,
        prompt: bool,
        helper: &ApprovedSlot,
    ) -> Result<TransportCtx> {
        let parsed = RemoteUrl::parse(url)?;
        let rt = tokio::runtime::Handle::current();
        let (ssh, https) = match &parsed {
            RemoteUrl::Ssh {
                user, host, port, ..
            } => {
                let mut hop = quick_hop(user.as_deref().unwrap_or("git"), host, *port);
                match signin {
                    Signin::Agent => hop.auth = ResolvedAuth::Agent,
                    Signin::Identity(id) => {
                        let id = *id;
                        hop.auth = blocking(self, move |s| {
                            s.with(|u| {
                                let v = u.vaults.personal();
                                let i = v
                                    .identity(id)
                                    .ok_or_else(|| AppError::not_found("identity"))?;
                                Ok(identity_auth(v, &u.keys, i)?)
                            })
                        })
                        .await?;
                        hop.identity = Some(id);
                    }
                    _ => return Err(AppError::invalid("an ssh repository needs ssh sign-in")),
                }
                // Before setup (a device pairing) there is no vault: the host keys the user
                // accepted while pairing (held in memory) and the user's known_hosts.
                let unlocked = guard(&self.inner).is_some();
                let known = blocking(self, move |s| {
                    if unlocked {
                        s.known_hosts()
                    } else {
                        let held = guard(&s.pairings.host_keys).clone();
                        Ok(KnownHosts::new(held, s.paths.known_hosts.clone())?)
                    }
                })
                .await?;
                // A background round never asks: strict host keys, no passphrase or code prompts.
                if !prompt {
                    return Ok(TransportCtx {
                        ssh: Some(Arc::new(dial_strict(hop, &known).await?)),
                        url: parsed,
                        https: None,
                        rt,
                    });
                }
                progress(&*emitter, url, 1, &format!("Connecting to {host}"));
                let prompter = Arc::new(self.prompter(emitter.clone()));
                let quiet: Sink<SessionEvent> = Arc::new(|_| {});
                let conn = self
                    .dial(vec![hop], &known, prompter, &quiet, &ConnLog::off())
                    .await?;
                (Some(conn), None)
            }
            RemoteUrl::Https { url: u, .. } => {
                let cred = match signin {
                    Signin::CredentialHelper if prompt => Credential::Helper(helper.clone()),
                    Signin::CredentialHelper => {
                        let held = guard(helper).clone();
                        let (user, token) = held.ok_or_else(|| {
                            AppError::new(
                                "AuthFailed",
                                "sign in with Sync now: the credential helper runs only then",
                            )
                        })?;
                        Credential::Token { user, token }
                    }
                    Signin::Token(t) => Credential::Token {
                        user: https_user(u).unwrap_or_else(|| "hopkeel".into()),
                        token: t.clone(),
                    },
                    _ => return Err(AppError::invalid("an https repository needs https sign-in")),
                };
                (None, Some(HttpsCtx { ca_pem, cred }))
            }
            RemoteUrl::Local(_) => (None, None),
        };
        Ok(TransportCtx {
            url: parsed,
            ssh,
            https,
            rt,
        })
    }

    /// Clones `form.url` and reads what trust on first use needs. Nothing is listed or saved:
    /// the clone waits for `trust_first_use` or `cancel_vault_setup`. A failed clone leaves nothing.
    pub async fn add_team_vault(
        self: &Arc<Self>,
        emitter: Arc<dyn Emitter>,
        form: AddVaultForm,
    ) -> Result<FirstUseDto> {
        self.add_team_vault_as(emitter, form, BTreeSet::new()).await
    }

    /// `add_team_vault`, comparing the admins with `also_mine` counted as this person's own
    /// devices too. Only a restore passes any: the devices its verified personal vault listed
    /// before it started again on this computer (they're still this person's in the team vault).
    pub(crate) async fn add_team_vault_as(
        self: &Arc<Self>,
        emitter: Arc<dyn Emitter>,
        form: AddVaultForm,
        also_mine: BTreeSet<String>,
    ) -> Result<FirstUseDto> {
        // A vault the personal vault lists with a named token signs in with it: nothing to type
        // on another device of the same person (owner ruling S(c)).
        let named = if matches!(form.auth, AuthDto::Token) && form.token.is_none() {
            let url = form.url.trim().to_owned();
            blocking(self, move |s| s.with(|u| Ok(named_token(u, &url)))).await?
        } else {
            None
        };
        let (url, signin, ca) = match named {
            Some(t) => {
                let (url, _, ca) = check_form(AddVaultForm {
                    // Checked as https sign-in, which is what the named token is.
                    auth: AuthDto::CredentialHelper,
                    ..form
                })?;
                (url, Signin::Token(t), ca)
            }
            None => check_form(form)?,
        };
        let keys = blocking(self, |s| s.with(|u| Ok(u.keys.clone()))).await?;
        let helper = ApprovedSlot::default();
        let ctx = self
            .transport(emitter.clone(), &url, &signin, ca.clone(), true, &helper)
            .await?;
        progress(&*emitter, &url, 3, "Downloading the vault");
        let host = match &ctx.url {
            RemoteUrl::Ssh { host, .. } | RemoteUrl::Https { host, .. } => host.clone(),
            RemoteUrl::Local(p) => p.display().to_string(),
        };
        let dir = self
            .paths
            .teams
            .join(format!("pending-{}", EntityId::new()));
        let (cloned, dto) = {
            let dir = dir.clone();
            blocking(self, move |s| {
                let res: Result<_> = (|| {
                    let remote = engine::remote(ctx, None);
                    let c = engine::clone_remote(&*remote, &dir, Some(&keys.public_key()))?;
                    let name = c
                        .store
                        .read_at(&c.tip, hopkeel_core::policy::META_FILE)?
                        .and_then(|b| String::from_utf8(b).ok())
                        .and_then(|t| t.parse::<toml::Table>().ok())
                        .and_then(|t| t.get("name")?.as_str().map(str::to_owned))
                        .unwrap_or_default();
                    let n = counts(&*c.store, &c.tip)?;
                    let (record, mut mine) =
                        s.with(|u| Ok((record_for(u, c.vault), my_devices(u))))?;
                    mine.extend(also_mine);
                    let basis = record.as_ref().and_then(|r| {
                        verified_basis(&*c.store, c.vault, &c.tip, &c.first_use, r, keys.person())
                    });
                    let recorded = compare_admins(&c.first_use, record, basis, &mine);
                    let dto = first_use_dto(c.vault, &name, &host, &c.first_use, n, recorded);
                    if s.with(|u| Ok(u.vaults.get(c.vault).is_some()))?
                        || guard(&s.setups).contains_key(&c.vault)
                    {
                        return Err(AppError::new("Conflict", "that vault is already added"));
                    }
                    Ok((c, dto))
                })();
                if res.is_err() {
                    remove_under(&s.paths.teams, &dir);
                }
                res
            })
            .await?
        };
        progress(&*emitter, &url, 5, "Trust the vault's admins");
        // Deleting a clone is blocking work: off the async thread.
        blocking(self, move |s| {
            let mut setups = guard(&s.setups);
            // Checked under the setups lock: a lock takes `inner` before it drains the setups, so a
            // lock during the clone never leaves this setup (and its token) behind.
            if guard(&s.inner).is_none() {
                drop(setups);
                remove_under(&s.paths.teams, &dir);
                return Err(AppError::locked());
            }
            if let Some(old) = setups.remove(&cloned.vault) {
                // A second add of the same vault raced this one: the newer clone wins.
                discard(&s.paths.teams, old);
            }
            setups.insert(
                cloned.vault,
                Setup {
                    dir,
                    store: cloned.store,
                    first_use: cloned.first_use,
                    url,
                    signin,
                    ca_pem: ca,
                    dto: dto.clone(),
                    helper,
                },
            );
            Ok(dto)
        })
        .await
    }

    /// `add_team_vault`, then trusted at once when the admins at the vault's head are the ones
    /// the personal vault recorded (another of this person's devices trusted them).
    pub async fn add_team_vault_checked(
        self: &Arc<Self>,
        emitter: Arc<dyn Emitter>,
        form: AddVaultForm,
    ) -> Result<AddTeamVaultDto> {
        self.add_team_vault_checked_as(emitter, form, BTreeSet::new())
            .await
    }

    /// `add_team_vault_checked` with `add_team_vault_as`'s `also_mine`.
    pub(crate) async fn add_team_vault_checked_as(
        self: &Arc<Self>,
        emitter: Arc<dyn Emitter>,
        form: AddVaultForm,
        also_mine: BTreeSet<String>,
    ) -> Result<AddTeamVaultDto> {
        let mut dto = self.add_team_vault_as(emitter, form, also_mine).await?;
        let AdminRecord::Same { added_on } = &dto.recorded else {
            return Ok(AddTeamVaultDto::Trust(dto));
        };
        let line =
            format!("Added because its admins are the same as when it was added on {added_on}.");
        let id = parse_id(&dto.vault_id)?;
        let vault = blocking(self, move |s| s.trust_setup(id, None)).await?;
        for st in &mut dto.steps {
            if st.state == StepState::Current {
                st.detail = Some(line.clone());
            }
            st.state = StepState::Done;
        }
        Ok(AddTeamVaultDto::Added {
            vault: Box::new(vault),
            steps: dto,
        })
    }

    /// Records the admins of every team vault this device trusts that the personal vault has no
    /// record of (added before records existed), from its trusted head. Best effort: run after
    /// a personal round, so a record another device wrote has arrived first.
    pub(crate) fn backfill_team_admins(&self, u: &mut Unlocked) {
        let Ok(reg) = Registry::load(&self.paths.registry) else {
            return;
        };
        let personal = u.vaults.personal();
        if personal.read_only() {
            return;
        }
        let pid = personal.id();
        let dev = u.keys.device();
        // (vault, the record when there is none to keep, this device's trusted head).
        let missing: Vec<(EntityId, Option<AnchorAdmins>, ChangeId)> = u
            .vaults
            .iter()
            .filter(|o| o.vault.id() != pid)
            .filter(|o| reg.get(o.vault.id()).is_some_and(|e| e.joining.is_none()))
            .filter_map(|o| {
                let id = o.vault.id();
                let head = o.trust.as_ref()?.trusted_head.clone()?;
                let r = record_at(o.vault.store()?, &head).ok()?;
                match personal.team_admins(id) {
                    // One that names the anchor: only this device's head, when its file (an
                    // earlier build's) names none and the record is what this device trusts.
                    Ok(Some(have)) if have.anchor.is_some() => {
                        (personal.team_admins_head(id, dev).is_none()
                            && have.anchor.as_ref() == Some(&r.0)
                            && have.admins == r.1)
                            .then_some((id, None, head))
                    }
                    // None, or one from before records named the anchor.
                    Ok(_) => Some((id, Some(r), head)),
                    Err(_) => None,
                }
            })
            .collect();
        if missing.is_empty() {
            return;
        }
        let name = u.keys.device_name().to_owned();
        let _ = u.vaults.personal_mut().batch(
            |_| "vaults: record team vault admins".to_string(),
            |v| {
                for (id, r, head) in &missing {
                    let r = r
                        .as_ref()
                        .map(|(a, admins)| (a.as_str(), admins.as_slice()));
                    v.put_team_admins(*id, r, Some((dev, &name, &head.0)))?;
                }
                Ok(())
            },
        );
    }

    /// Team vault `vault`'s trusted head moved to `head` over a change to its policy files, by
    /// changes that verified (never trust on first use), from admins `was` to `now`. A record
    /// that still holds `was` follows to `now`, so a real admin change doesn't make every later
    /// device ask; one another device already moved to `now` only gets this device's head.
    /// Either way this device's head is recorded, so a later device refuses a rollback or a fork
    /// from before any of those changes (an admin added and removed again within one round, a
    /// member revoked). Only on a policy change: not a personal-vault commit every round. Best
    /// effort.
    pub(crate) fn follow_team_admins(
        &self,
        u: &mut Unlocked,
        vault: EntityId,
        was: &[String],
        now: &[String],
        head: &ChangeId,
    ) {
        let personal = u.vaults.personal();
        if personal.read_only() {
            return;
        }
        let Ok(Some(r)) = personal.team_admins(vault) else {
            return;
        };
        let follow = r.admins == was && was != now;
        let Some(anchor) = r.anchor.filter(|_| r.admins == was || r.admins == now) else {
            return;
        };
        let (dev, name) = (u.keys.device(), u.keys.device_name().to_owned());
        let _ = u.vaults.personal_mut().batch(
            |_| "vaults: record team vault admins".to_string(),
            |v| {
                let record = follow.then_some((anchor.as_str(), now));
                v.put_team_admins(vault, record, Some((dev, &name, &head.0)))?;
                Ok(())
            },
        );
    }

    /// What the stepper shows for a clone waiting for trust.
    pub fn first_use(&self, vault_id: String) -> Result<FirstUseDto> {
        let id = parse_id(&vault_id)?;
        self.with(|_| Ok(()))?;
        guard(&self.setups)
            .get(&id)
            .map(|s| s.dto.clone())
            .ok_or_else(|| AppError::not_found("vault setup"))
    }

    /// Verifies the history fetched for setup `id` under `trust` (an invite's pin) without
    /// checking anything out: something must be trusted, and the history must not be rewritten.
    pub(crate) fn verify_setup(&self, id: EntityId, trust: &TrustState) -> Result<()> {
        let setups = guard(&self.setups);
        let s = setups
            .get(&id)
            .ok_or_else(|| AppError::not_found("vault setup"))?;
        let tip = s
            .store
            .get_ref(engine::INCOMING)?
            .ok_or_else(|| AppError::not_found("nothing fetched"))?;
        // An invite is to a team vault: it reviews nothing (N3).
        let mut t = trust.clone();
        t.no_review = true;
        let a = hopkeel_core::verify::advance(&*s.store, &mut t, &tip)?;
        if a.rewritten || a.new_head.is_none() {
            return Err(AppError::new(
                "Forbidden",
                "this vault's history isn't signed by the admin who sent the invite. Don't join it: ask the admin for a new invite",
            ));
        }
        Ok(())
    }

    /// Drops a clone waiting for trust; nothing of it stays.
    pub fn cancel_vault_setup(&self, vault_id: String) -> Result<()> {
        let id = parse_id(&vault_id)?;
        if let Some(s) = guard(&self.setups).remove(&id) {
            discard(&self.paths.teams, s);
        }
        Ok(())
    }

    /// Pins every admin device the stepper showed (held here, never taken from the webview),
    /// checks out the trusted head, saves the trust state and lists the vault.
    pub fn trust_first_use(&self, vault_id: String) -> Result<VaultSummaryDto> {
        self.trust_setup(parse_id(&vault_id)?, None)
    }

    /// `trust_first_use`, or with `pin` (a joiner's trust pinned to the invite's admin, M3-R20)
    /// in place of every admin the stepper showed.
    pub(crate) fn trust_setup(
        &self,
        id: EntityId,
        pin: Option<TrustState>,
    ) -> Result<VaultSummaryDto> {
        self.with(|_| Ok(()))?;
        let Setup {
            mut dir,
            mut store,
            first_use,
            url,
            signin,
            ca_pem,
            helper,
            ..
        } = guard(&self.setups)
            .remove(&id)
            .ok_or_else(|| AppError::not_found("vault setup"))?;
        // Before anything is written: a vault already here keeps its clone and its trust file.
        let here = self.with(|u| {
            Ok(u.vaults.get(id).is_some()
                || Registry::load(&self.paths.registry)?.get(id).is_some())
        });
        if !matches!(here, Ok(false)) {
            drop(store);
            remove_under(&self.paths.teams, &dir);
            here?;
            return Err(AppError::new(
                "Conflict",
                "that vault is already on this computer",
            ));
        }
        let mut saved = false;
        let res: Result<_> = (|| {
            let mut trust = pin.unwrap_or_else(|| setup_pin(id, &first_use));
            let out = engine::checkout_trusted(&mut *store, &mut trust, true)?;
            // Closed before the directory moves (an open repository cannot be renamed on Windows).
            drop(store);
            if out.state == SyncState::HistoryRewritten {
                return Err(AppError::new(
                    "Conflict",
                    "the repository's history does not start from its anchor",
                ));
            }
            let to = self.paths.teams.join(id.to_string());
            if to.exists() {
                return Err(AppError::new(
                    "Conflict",
                    "a copy of that vault is already on this computer",
                ));
            }
            std::fs::rename(&dir, &to).map_err(AppError::from)?;
            dir = to;
            trust.save(&self.paths.trust)?;
            saved = true;
            let last = LastSync {
                unverified: out.unverified.len(),
                state: out.state,
            };
            let v = self.register_team(trust, &dir, &url, &signin, ca_pem.clone(), Some(last))?;
            guard(&self.helper_creds).insert(id, helper);
            Ok(v)
        })();
        if res.is_err() {
            remove_under(&self.paths.teams, &dir);
            if saved {
                let _ = std::fs::remove_file(self.paths.trust.join(format!("{id}.toml")));
            }
        }
        res
    }

    /// Opens the clone at `dir` (its trust saved) and lists it: the token sealed and the
    /// personal vault's team list updated in one commit, then the registry, then `Vaults`.
    fn register_team(
        &self,
        trust: TrustState,
        dir: &Path,
        url: &str,
        signin: &Signin,
        ca_pem: Option<String>,
        last: Option<LastSync>,
    ) -> Result<VaultSummaryDto> {
        // Read, changed and saved under the state lock, so concurrent commands never lose an entry.
        self.with(|u| {
            let mut reg = Registry::load(&self.paths.registry)?;
            let signer: Arc<dyn Signer + Send + Sync> = u.keys.clone();
            let (vault, _) = Vault::open_clone(dir, Some(signer), trust.trusted_head.as_ref())?;
            let id = vault.id();
            // Before any write: the files must name the vault that was trusted, and one already on
            // this computer is never replaced (a hostile remote could name it to take its place).
            if id != trust.vault {
                return Err(AppError::new(
                    "Conflict",
                    "the vault's files name another vault than the one trusted",
                ));
            }
            if u.vaults.get(id).is_some() || reg.get(id).is_some() {
                return Err(AppError::new(
                    "Conflict",
                    "that vault is already on this computer",
                ));
            }
            let old_list = u.vaults.personal().team_list()?;
            // Every token named so far, a pending choice included: kept as found, put back by the undo.
            let old_tokens = u.vaults.personal().tokens_of(&id)?;
            // The admins this device just trusted, unless the record already says so.
            let old_record = u.vaults.personal().team_admins(id).ok().flatten();
            // (anchor, admins at the trusted head) and the head: the head's admins only, whatever
            // was pinned to get there (an invite's admin, or the anchor's and the tip's).
            let record = match (vault.store(), trust.trusted_head.as_ref()) {
                (Some(st), Some(h)) => record_at(st, h).ok().map(|r| (r, h.0.clone())),
                _ => None,
            };
            let unchanged = |(anchor, admins): &(String, Vec<String>)| {
                old_record
                    .as_ref()
                    .is_some_and(|o| o.anchor.as_ref() == Some(anchor) && &o.admins == admins)
            };
            let me = (u.keys.device(), u.keys.device_name().to_owned());
            // A line another device of this person wrote (M3-R13) is replaced by this one.
            let mut list = old_list.clone();
            list.retain(|l| l.id != id);
            list.push(TeamListing {
                id,
                name: vault.name().to_owned(),
                url: url.to_owned(),
                auth_kind: String::new(),
                ca_pem: ca_pem.clone(),
            });
            let recipients = [u.keys.device_recipient(), u.keys.recovery_recipient()];
            let u_keys = u.keys.clone();
            let auth = u.vaults.personal_mut().batch(
                |_| "vaults: add team vault".to_string(),
                |v| {
                    let auth = match signin {
                        Signin::Agent => Auth::Agent,
                        Signin::Identity(id) => Auth::Identity { id: *id },
                        Signin::CredentialHelper => Auth::CredentialHelper,
                        Signin::Token(t) => {
                            // A named token itself when it is the one given: one copy for all.
                            let same = old_tokens.iter().copied().find(|n| {
                                v.get_secret(*n, &u_keys).is_ok_and(|o| {
                                    secrecy::ExposeSecret::expose_secret(&o)
                                        == secrecy::ExposeSecret::expose_secret(t)
                                })
                            });
                            let secret = match same {
                                Some(n) => n,
                                None => v.put_secret(t.clone(), &recipients)?.0,
                            };
                            // Named for every device of this person (owner ruling S(c)), beside any already
                            // named: a different one makes it the person's choice, never a silent swap.
                            v.add_token_of(&id, &secret)?;
                            Auth::Token { secret }
                        }
                    };
                    if let Some(l) = list.last_mut() {
                        l.auth_kind = auth.kind().to_owned();
                    }
                    v.put_team_list(&list)?;
                    if let Some((r, head)) = &record {
                        let put = (!unchanged(r)).then_some((r.0.as_str(), r.1.as_slice()));
                        v.put_team_admins(id, put, Some((me.0, &me.1, head)))?;
                    }
                    Ok(auth)
                },
            )?;
            // All or nothing from here: a later failure restores the team list and drops the
            // sealed token (one commit), and the registry entry.
            let undo = |u: &mut Unlocked, reg: &mut Registry, auth: &Auth| {
                reg.vaults.retain(|e| e.id != id);
                let _ = reg.save(&self.paths.registry);
                let _ = u.vaults.personal_mut().batch(
                    |_| "vaults: undo adding a team vault".to_string(),
                    |v| {
                        if let Auth::Token { secret } = auth {
                            // Never the named token this reused: other devices sign in with it.
                            if !old_tokens.contains(secret) {
                                v.delete_secret(*secret)?;
                            }
                            v.set_tokens_of(&id, &old_tokens)?;
                        }
                        v.put_team_list(&old_list)?;
                        if record.is_some() {
                            v.restore_team_admins(id, old_record.clone())?;
                        }
                        Ok(())
                    },
                );
            };
            reg.vaults.push(Entry {
                id,
                path: dir.to_path_buf(),
                url: url.to_owned(),
                auth: auth.clone(),
                ca_pem,
                paused: false,
                joining: None,
            });
            if let Err(e) = reg.save(&self.paths.registry) {
                undo(u, &mut reg, &auth);
                return Err(e);
            }
            let added = u.vaults.add(OpenVault {
                vault,
                trust: Some(trust),
                path: dir.to_path_buf(),
                last,
                attention: None,
            });
            if let Err(e) = added {
                // In `Vaults` despite the error (a failed reconcile): listed, keep it.
                if u.vaults.get(id).is_none() {
                    undo(u, &mut reg, &auth);
                    return Err(e);
                }
            }
            let o = u
                .vaults
                .get(id)
                .ok_or_else(|| AppError::not_found("vault"))?;
            Ok(summary(u, o, &reg, &self.paths.conflicts, &self.paths.keys))
        })
    }

    /// FirstRunVaultFound: what the vault at `form`'s address calls itself, and its admins' names,
    /// after Create new was refused there (NotEmpty). Read from a clone that is removed at once,
    /// unverified: it only names the vault and who to ask, and nothing of it is kept or trusted.
    pub async fn found_team_vault(
        self: &Arc<Self>,
        emitter: Arc<dyn Emitter>,
        form: AddVaultForm,
    ) -> Result<FoundVaultDto> {
        let (url, signin, ca) = check_form(form)?;
        self.with(|_| Ok(()))?;
        let helper = ApprovedSlot::default();
        let ctx = self
            .transport(emitter, &url, &signin, ca, true, &helper)
            .await?;
        let dir = self
            .paths
            .teams
            .join(format!("pending-{}", EntityId::new()));
        blocking(self, move |s| {
            let res: Result<_> = (|| {
                let remote = engine::remote(ctx, None);
                let c = engine::clone_remote(&*remote, &dir, None)?;
                let name = c
                    .store
                    .read_at(&c.tip, hopkeel_core::policy::META_FILE)?
                    .and_then(|b| String::from_utf8(b).ok())
                    .and_then(|t| t.parse::<toml::Table>().ok())
                    .and_then(|t| t.get("name")?.as_str().map(str::to_owned))
                    .unwrap_or_default();
                let mut admins: Vec<String> = vec![];
                for (person, ..) in c.first_use.admins {
                    if !admins.contains(&person) {
                        admins.push(person);
                    }
                }
                Ok(FoundVaultDto { name, admins })
            })();
            remove_under(&s.paths.teams, &dir);
            res
        })
        .await
    }

    /// Creates a team vault in an empty repository (anything else is refused before a file is
    /// written), pushes its first version, and lists it. A failure leaves nothing on this
    /// computer; one after the push leaves the vault on the remote (add it instead).
    pub async fn create_team_vault(
        self: &Arc<Self>,
        emitter: Arc<dyn Emitter>,
        name: String,
        form: AddVaultForm,
    ) -> Result<VaultSummaryDto> {
        let name = name.trim().to_owned();
        if name.is_empty() || name.chars().count() > 100 || name.chars().any(char::is_control) {
            return Err(AppError::invalid("a vault name is 1 to 100 characters"));
        }
        let (url, signin, ca) = check_form(form)?;
        let keys = blocking(self, |s| s.with(|u| Ok(u.keys.clone()))).await?;
        let helper = ApprovedSlot::default();
        let ctx = self
            .transport(emitter.clone(), &url, &signin, ca.clone(), true, &helper)
            .await?;
        progress(&*emitter, &url, 3, "Setting up the vault");
        let staged = self
            .paths
            .teams
            .join(format!("pending-{}", EntityId::new()));
        let (teams, conflicts) = (self.paths.teams.clone(), self.paths.conflicts.clone());
        let (trust, dir) = blocking(self, move |s| {
            let res: Result<_> = (|| {
                let remote = engine::remote(ctx, None);
                if !remote.is_empty()? {
                    return Err(AppError::new(
                        "NotEmpty",
                        "that address isn't empty: choose an empty one, or clone it instead",
                    ));
                }
                let signer: Arc<dyn Signer + Send + Sync> = keys.clone();
                let mut v = Vault::create_team(&staged, &name, signer, &keys.recovery_recipient())?;
                let id = v.id();
                let mut trust = engine::creator_trust(id, &*keys);
                let out = engine::sync(
                    &mut v,
                    &*remote,
                    &mut trust,
                    &*keys,
                    &conflicts.join(id.to_string()),
                )?;
                if out.state != SyncState::UpToDate || out.pushed == 0 {
                    return Err(AppError::new(
                        "PushFailed",
                        format!("the first version was not sent ({:?})", out.state),
                    ));
                }
                // The trusted head then comes from the remote, as for every other device.
                let out = engine::sync(
                    &mut v,
                    &*remote,
                    &mut trust,
                    &*keys,
                    &conflicts.join(id.to_string()),
                )?;
                if out.state != SyncState::UpToDate || trust.trusted_head.is_none() {
                    return Err(AppError::new(
                        "PushFailed",
                        format!("the sent version did not come back ({:?})", out.state),
                    ));
                }
                drop(v);
                let dir = teams.join(id.to_string());
                std::fs::rename(&staged, &dir).map_err(AppError::from)?;
                trust.save(&s.paths.trust)?;
                Ok((trust, dir))
            })();
            if res.is_err() {
                remove_under(&teams, &staged);
            }
            res
        })
        .await?;
        let last = Some(LastSync {
            state: SyncState::UpToDate,
            unverified: 0,
        });
        blocking(self, move |s| {
            let id = trust.vault;
            let res = s.register_team(trust, &dir, &url, &signin, ca, last);
            if res.is_ok() {
                guard(&s.helper_creds).insert(id, helper);
            }
            if res.is_err() {
                remove_under(&s.paths.teams, &dir);
                let _ = std::fs::remove_file(s.paths.trust.join(format!("{id}.toml")));
            }
            res
        })
        .await
    }

    /// Gives the personal vault a remote (M3 Task 12). That address must be empty, or hold only
    /// this vault's own history (an attempt that failed after its push, or a removed remote),
    /// judged from its advertised tip without downloading anything. The whole history, anchor
    /// included, is pushed, the remote is recorded in the registry like a team vault's, and the
    /// vault then syncs through the sync service. It stays personal: never marked a team vault,
    /// its team list untouched. A token is sealed here, never returned. No network under the
    /// state lock: the engine runs on what was fetched before it and its push is sent after it.
    pub async fn set_personal_remote(
        self: &Arc<Self>,
        emitter: Arc<dyn Emitter>,
        form: AddVaultForm,
    ) -> Result<()> {
        let (url, signin, ca) = check_form(form)?;
        let pid = blocking(self, |s| s.with(|u| Ok(u.vaults.personal().id()))).await?;
        let _run = self
            .sync
            .begin(pid)
            .ok_or_else(|| AppError::new("Busy", "the personal vault is syncing: try again"))?;
        let has = blocking(self, move |s| {
            Ok(Registry::load(&s.paths.registry)?.get(pid).is_some())
        })
        .await?;
        if has {
            return Err(AppError::new(
                "Conflict",
                "the personal vault already has a repository",
            ));
        }
        let helper = ApprovedSlot::default();
        let ctx = match self
            .transport(emitter.clone(), &url, &signin, ca.clone(), true, &helper)
            .await
        {
            Err(e) if offline(&e) => return Err(unreachable()),
            r => r?,
        };
        progress(&*emitter, &url, 3, "Sending the vault");
        let remote = Arc::<dyn SyncProvider>::from(engine::remote(ctx, None));
        let r = remote.clone();
        let tip = blocking(self, move |s| {
            let mut tip = r.tip().map_err(net_error)?;
            if let Some(t) = tip.clone() {
                let mut store = history::open(&s.paths.vault)?;
                let mine = match store.head()? {
                    Some(h) => match store.is_ancestor(&t, &h) {
                        Ok(m) => m,
                        // A tip this copy lacks: this vault's history with newer changes (a copy
                        // restored from before the remote was set) is accepted, and the first sync
                        // below verifies the new changes. The check runs on a throwaway clone, so
                        // foreign history never reaches the vault's repository.
                        Err(hopkeel_core::CoreError::NotFound(_)) => {
                            let dir = s.paths.teams.join(format!("pending-{}", EntityId::new()));
                            let ours = SyncProvider::clone_into(&*r, &dir).and_then(|c| {
                                match c.is_ancestor(&h, &t) {
                                    Err(hopkeel_core::CoreError::NotFound(_)) => Ok(false),
                                    m => m,
                                }
                            });
                            remove_under(&s.paths.teams, &dir);
                            if ours.map_err(net_error)? {
                                tip = r.fetch(&mut *store).map_err(net_error)?;
                                match &tip {
                                    Some(t) => store.is_ancestor(&h, t)?,
                                    None => false,
                                }
                            } else {
                                false
                            }
                        }
                        Err(e) => return Err(e.into()),
                    },
                    None => false,
                };
                if !mine {
                    return Err(AppError::new("NotEmpty", "That address must be empty"));
                }
            }
            Ok(tip)
        })
        .await?;
        // The first push: decided under the lock, sent after it.
        let conflicts = self.conflicts_dir(pid);
        let d = Arc::new(Deferred::new(Ok(tip)));
        let (d2, c) = (d.clone(), conflicts.clone());
        let mut trust = blocking(self, move |s| {
            s.with(|u| {
                let keys = u.keys.clone();
                let mut trust = engine::creator_trust(pid, &*keys);
                let o = u
                    .vaults
                    .get_mut(pid)
                    .ok_or_else(|| AppError::invalid("unknown vault"))?;
                let out = engine::sync(&mut o.vault, &*d2, &mut trust, &*keys, &c)?;
                setup_state(&out, listed(&o.vault, &keys))?;
                Ok(trust)
            })
        })
        .await?;
        if let Some((head, lease)) = d.take_push() {
            let r = remote.clone();
            setup_push_error(
                blocking(self, move |s| {
                    let store = history::open(&s.paths.vault)?;
                    Ok(r.push(&*store, &head, lease.as_ref()))
                })
                .await?,
            )?;
        }
        // The trusted head then comes back from the remote, as for every device.
        let r = remote.clone();
        let fetched = blocking(self, move |s| {
            let mut store = history::open(&s.paths.vault)?;
            Ok(r.fetch(&mut *store))
        })
        .await?;
        let d = Deferred::new(fetched);
        blocking(self, move |s| {
            s.with(|u| {
                let keys = u.keys.clone();
                let o = u
                    .vaults
                    .get_mut(pid)
                    .ok_or_else(|| AppError::invalid("unknown vault"))?;
                // A change made meanwhile stays for the first round to push.
                let out = engine::sync(&mut o.vault, &d, &mut trust, &*keys, &conflicts)?;
                setup_state(&out, listed(&o.vault, &keys))?;
                if trust.trusted_head.is_none() {
                    return Err(AppError::new(
                        "PushFailed",
                        "The sent vault didn't come back from the server. Try again.",
                    ));
                }
                let auth = match &signin {
                    Signin::Agent => Auth::Agent,
                    Signin::Identity(id) => Auth::Identity { id: *id },
                    Signin::CredentialHelper => Auth::CredentialHelper,
                    Signin::Token(t) => {
                        let r = [keys.device_recipient(), keys.recovery_recipient()];
                        Auth::Token {
                            secret: o.vault.put_secret(t.clone(), &r)?.0,
                        }
                    }
                };
                let saved = trust
                    .save(&s.paths.trust)
                    .map_err(AppError::from)
                    .and_then(|()| {
                        let mut reg = Registry::load(&s.paths.registry)?;
                        reg.vaults.push(Entry {
                            id: pid,
                            path: s.paths.vault.clone(),
                            url,
                            auth: auth.clone(),
                            ca_pem: ca,
                            paused: false,
                            joining: None,
                        });
                        reg.save(&s.paths.registry)
                    });
                if let Err(e) = saved {
                    let _ = std::fs::remove_file(s.paths.trust.join(format!("{pid}.toml")));
                    if let Auth::Token { secret } = auth {
                        let _ = o.vault.delete_secret(secret);
                    }
                    return Err(e);
                }
                o.trust = Some(trust);
                o.last = Some(LastSync {
                    state: SyncState::UpToDate,
                    unverified: 0,
                });
                o.attention = None;
                Ok(())
            })
        })
        .await?;
        guard(&self.helper_creds).insert(pid, helper);
        Ok(())
    }

    /// Stops syncing the personal vault (needs `confirm`): its registry remote, sealed token and
    /// trust file go; the vault and the repository stay as they are.
    pub fn remove_personal_remote(&self, confirm: bool) -> Result<()> {
        if !confirm {
            return Err(AppError::invalid("confirm removing the repository"));
        }
        let pid = self.with(|u| Ok(u.vaults.personal().id()))?;
        let _run = self
            .sync
            .begin(pid)
            .ok_or_else(|| AppError::new("Busy", "the personal vault is syncing: try again"))?;
        self.with(|u| {
            let mut reg = Registry::load(&self.paths.registry)?;
            let e = reg
                .get(pid)
                .cloned()
                .ok_or_else(|| AppError::invalid("the personal vault has no repository"))?;
            reg.vaults.retain(|e| e.id != pid);
            reg.save(&self.paths.registry)?;
            if let Some(o) = u.vaults.get_mut(pid) {
                o.trust = None;
                o.last = None;
                o.attention = None;
            }
            if let Auth::Token { secret } = e.auth {
                u.vaults.personal_mut().delete_secret(secret)?;
            }
            Ok(())
        })?;
        let _ = std::fs::remove_file(self.paths.trust.join(format!("{pid}.toml")));
        guard(&self.helper_creds).remove(&pid);
        Ok(())
    }

    /// Deletes this computer's copy of a team vault, its trust and conflict files, its sealed
    /// token and its line in the personal vault's team list. The remote is never touched.
    /// A vault out for a sync round is marked instead: the round drops it and deletes its files.
    pub fn remove_vault(&self, vault_id: String) -> Result<()> {
        let id = parse_id(&vault_id)?;
        let path = self.with(|u| {
            if id == u.vaults.personal().id() {
                return Err(AppError::invalid("the personal vault cannot be removed"));
            }
            let held = u.vaults.is_held(id);
            if !held {
                u.vaults.vault(id)?;
            }
            let mut reg = Registry::load(&self.paths.registry)?;
            let entry = reg.get(id).cloned();
            // "Remove from this computer": the person's other devices keep the vault, so its line in
            // the personal vault's team list stays, and so does every token they may sign in with.
            // This computer's own copy goes only when no device names it.
            if let Some(Auth::Token { secret }) = entry.as_ref().map(|e| &e.auth) {
                let secret = *secret;
                let named = u.vaults.personal().tokens_of(&id)?;
                if !named.contains(&secret) {
                    u.vaults.personal_mut().delete_secret(secret)?;
                }
            }
            reg.vaults.retain(|e| e.id != id);
            reg.save(&self.paths.registry)?;
            VaultPrefs::forget(&self.paths.registry, id);
            guard(&self.helper_creds).remove(&id);
            // Last, after every write that can fail.
            if held {
                u.vaults.mark_removed(id);
                return Ok(None);
            }
            let o = u
                .vaults
                .remove(id)
                .ok_or_else(|| AppError::invalid("unknown vault"))?;
            Ok(Some(o.path))
        })?;
        if let Some(path) = path {
            self.delete_files(id, &path);
        }
        Ok(())
    }

    /// A removed team vault's clone, conflicts and trust file.
    fn delete_files(&self, id: EntityId, path: &Path) {
        remove_under(&self.paths.teams, path);
        remove_under(&self.paths.conflicts, &self.conflicts_dir(id));
        let _ = std::fs::remove_file(self.paths.trust.join(format!("{id}.toml")));
        let _ = std::fs::remove_file(self.paths.trust.join(format!("{id}.ignored.toml")));
        let _ = std::fs::remove_file(super::hosts::pending_move_path(&self.paths.trust, id));
        let _ = std::fs::remove_file(super::run_on_connect::approvals_path(&self.paths.trust, id));
        let log = super::activity::log_path(&self.paths.trust, id);
        let _ = std::fs::remove_file(log.with_extension("toml.tmp"));
        let _ = std::fs::remove_file(log);
    }

    pub fn vault_overview(&self, vault_id: String) -> Result<VaultOverviewDto> {
        let id = parse_id(&vault_id)?;
        let reg = Registry::load(&self.paths.registry)?;
        // Who made the head in use: judged outside the state lock (a read-only open of the repo),
        // named only when it verifies in its own right for the team; anything else names no one.
        // Kept with the head it was judged for: used only if that is still the head below.
        let by: Option<(ChangeId, String)> = match super::activity::snapshot(self, id) {
            Ok(Some((path, t))) => t.trusted_head.as_ref().and_then(|h| {
                let st = history::open(&path).ok()?;
                match TeamView::new(&*st, &t).signer(&*st, h) {
                    Ok(Ok(s)) if !s.person.is_empty() => Some((h.clone(), s.person)),
                    _ => None,
                }
            }),
            _ => None,
        };
        self.with(|u| {
            let o = u
                .vaults
                .get(id)
                .ok_or_else(|| AppError::invalid("unknown vault"))?;
            let v = &o.vault;
            let head = o.trust.as_ref().and_then(|t| t.trusted_head.clone());
            let (trusted_head, unsynced, secrets) = match v.store() {
                Some(st) => {
                    let local = st.head()?;
                    let trusted_head = match &head {
                        Some(h) => Some(HeadDto {
                            id: h.0.chars().take(7).collect(),
                            by: by
                                .as_ref()
                                .filter(|(at, _)| at == h)
                                .map(|(_, n)| n.clone()),
                            time: u32::try_from(st.time(h)?).unwrap_or(0),
                        }),
                        None => None,
                    };
                    let unsynced = unsynced(o)?;
                    let secrets = match &local {
                        Some(l) => counts(st, l)?.2,
                        None => 0,
                    };
                    (trusted_head, n(unsynced), secrets)
                }
                None => (None, 0, 0),
            };
            let folders: BTreeSet<_> = v
                .hosts()
                .map(|(f, _)| f)
                .filter(|f| !f.segments().is_empty())
                .collect();
            Ok(VaultOverviewDto {
                summary: summary(u, o, &reg, &self.paths.conflicts, &self.paths.keys),
                trusted_head,
                unsynced,
                members: v
                    .policy()
                    .members
                    .iter()
                    .map(|m| MemberDto {
                        name: m.name.clone(),
                        role: role_of(m.role),
                        devices: n(m.devices.len()),
                    })
                    .collect(),
                hosts: n(v.hosts().count()),
                folders: n(folders.len()),
                secrets,
                format: v.format_version().to_owned(),
                // Never fails the overview: a count that can't be made shows nothing.
                not_shared: v.not_yet_shared(u.keys.device_identity()).unwrap_or(0),
                device_name: u.keys.device_name().to_owned(),
            })
        })
    }

    pub fn vault_settings(&self, vault_id: String) -> Result<VaultSettingsDto> {
        let id = parse_id(&vault_id)?;
        let reg = Registry::load(&self.paths.registry)?;
        let e = reg
            .get(id)
            .ok_or_else(|| AppError::invalid("only a team vault has settings here"))?;
        let prefs = VaultPrefs::load(&self.paths.registry);
        self.with(|u| {
            let v = u.vaults.vault(id)?;
            let p = prefs.get(id);
            Ok(VaultSettingsDto {
                id: id.to_string(),
                name: v.name().to_owned(),
                url: e.url.clone(),
                auth: auth_dto(&e.auth),
                ca_pem: e.ca_pem.clone(),
                paused: e.paused,
                can_rename: !v.read_only() && is_admin(u, v),
                format: v.format_version().to_owned(),
                ask_before_sending: p.ask_before_sending,
                prefs_error: prefs.error(),
                account: p.account,
            })
        })
    }

    /// Saves a team vault's device-local settings; a rename (admins only) is a signed change in
    /// the vault, pushed by the next sync. A new token is sealed and the old one deleted.
    pub fn put_vault_settings(&self, vault_id: String, form: VaultSettingsForm) -> Result<()> {
        let id = parse_id(&vault_id)?;
        let old = Registry::load(&self.paths.registry)?
            .get(id)
            .cloned()
            .ok_or_else(|| AppError::invalid("only a team vault has settings here"))?;
        // Token sign-in kept without a new token keeps the sealed one; a given token replaces it.
        let keep = form.token.is_none()
            && matches!(
                (&form.auth, &old.auth),
                (AuthDto::Token, Auth::Token { .. })
            );
        let (_, signin, ca) = check_form(AddVaultForm {
            url: old.url.clone(),
            // Kept: checked as https sign-in, which is what the kept token is.
            auth: if keep {
                AuthDto::CredentialHelper
            } else {
                form.auth.clone()
            },
            ca_pem: form.ca_pem,
            token: form.token,
        })?;
        self.with(|u| {
            let v = u.vaults.vault(id)?;
            let rename = form.name.trim() != v.name();
            if rename && !is_admin(u, v) {
                return Err(AppError::new(
                    "Forbidden",
                    "only an admin can rename the vault",
                ));
            }
            if rename {
                u.vaults.vault_mut(id)?.rename(&form.name)?;
            }
            let name = u.vaults.vault(id)?.name().to_owned();
            let recipients = [u.keys.device_recipient(), u.keys.recovery_recipient()];
            let mut list = u.vaults.personal().team_list()?;
            let auth = u.vaults.personal_mut().batch(
                |_| "vaults: update team vault".to_string(),
                |v| {
                    let auth = match &signin {
                        _ if keep => old.auth.clone(),
                        Signin::Agent => Auth::Agent,
                        Signin::Identity(i) => Auth::Identity { id: *i },
                        Signin::CredentialHelper => Auth::CredentialHelper,
                        Signin::Token(t) => Auth::Token {
                            secret: v.put_secret(t.clone(), &recipients)?.0,
                        },
                    };
                    if let Auth::Token { secret } = &old.auth {
                        if auth != old.auth {
                            v.delete_secret(*secret)?;
                        }
                    }
                    // This computer's name follows the change (owner ruling S(c)): its old token (deleted
                    // above) gives way to the new one; a name another device left pending stays, so a
                    // choice still waiting is never settled here.
                    let now = match &auth {
                        Auth::Token { secret } => Some(*secret),
                        _ => None,
                    };
                    let was = match &old.auth {
                        Auth::Token { secret } => Some(*secret),
                        _ => None,
                    };
                    let mut names = v.tokens_of(&id)?;
                    names.retain(|t| Some(*t) != was);
                    names.extend(now.filter(|n| !names.contains(n)));
                    v.set_tokens_of(&id, &names)?;
                    // A note ends only with its own token: one still named (pending elsewhere, or
                    // never this computer's) keeps its note.
                    v.tidy_token_notes(&id)?;
                    for l in list.iter_mut().filter(|l| l.id == id) {
                        l.name = name.clone();
                        l.auth_kind = auth.kind().to_owned();
                        l.ca_pem = ca.clone();
                    }
                    v.put_team_list(&list)?;
                    Ok(auth)
                },
            )?;
            // Re-read under the state lock, so a concurrent change is not lost.
            let mut reg = Registry::load(&self.paths.registry)?;
            if let Some(e) = reg.get_mut(id) {
                e.auth = auth;
                e.ca_pem = ca.clone();
                e.paused = form.paused;
            }
            reg.save(&self.paths.registry)
        })
    }

    /// Owner ruling S(c), on this computer: a token none of the person's devices named yet is named
    /// for all of them. A token another device named takes over only once this computer's own copy is
    /// gone (deleted where the person chose or replaced it) and it opens here; while this computer's
    /// copy is still there, or two or more are named, the person chooses. Nothing is deleted here.
    /// One commit for the whole pass.
    pub fn token_moves(&self) -> Result<TokenMovesDto> {
        self.with(|u| {
            let mut reg = Registry::load(&self.paths.registry)?;
            let personal = u.vaults.personal().id();
            let mut out = TokenMovesDto {
                moved: vec![],
                choose: vec![],
            };
            let mut adopt = vec![];
            let names: Vec<(EntityId, String)> = u
                .vaults
                .personal()
                .team_list()?
                .into_iter()
                .map(|l| (l.id, l.name))
                .collect();
            let name_of = |id: EntityId| {
                names
                    .iter()
                    .find(|n| n.0 == id)
                    .map(|n| n.1.clone())
                    .or_else(|| u.vaults.get(id).map(|v| v.vault.name().to_owned()))
                    .unwrap_or_default()
            };
            let mut plan = vec![];
            for e in reg.vaults.iter().filter(|e| e.id != personal) {
                let Auth::Token { secret: own } = e.auth else {
                    continue;
                };
                let p = u.vaults.personal();
                let named = p.tokens_of(&e.id)?;
                let opens = |t: EntityId| p.get_secret(t, &u.keys).is_ok();
                let own_here = opens(own);
                let named_here: Vec<EntityId> =
                    named.iter().copied().filter(|t| opens(*t)).collect();
                plan.push((e.id, own, own_here, named, named_here, name_of(e.id)));
            }
            let p = u.vaults.personal_mut();
            p.batch(
                |_| "vaults: team vault tokens follow you".to_string(),
                |v| {
                    for (id, own, own_here, named, named_here, name) in &plan {
                        let choose =
                            |tokens: Vec<EntityId>, this: Option<EntityId>| TokenChoiceDto {
                                vault_id: id.to_string(),
                                name: name.clone(),
                                tokens: tokens.iter().map(ToString::to_string).collect(),
                                this_computer: this.map(|t| t.to_string()),
                            };
                        match (named.as_slice(), *own_here) {
                            // Only this computer knew which secret it was: named for every device.
                            ([], true) => {
                                v.add_token_of(id, own)?;
                                out.moved.push(name.clone());
                            }
                            ([one], _) if one == own => {}
                            // This computer's copy is gone: the one named takes over once it opens here.
                            ([one], false) => {
                                if named_here.contains(one) {
                                    adopt.push((*id, *one));
                                }
                            }
                            // This computer's working copy and another named: the person chooses; nothing goes.
                            (_, true) => {
                                let mut tokens = vec![*own];
                                tokens.extend(named_here.iter().filter(|t| *t != own));
                                if tokens.len() > 1 {
                                    out.choose.push(choose(tokens, Some(*own)));
                                }
                            }
                            (_, false) => {
                                if named_here.len() > 1 {
                                    out.choose.push(choose(named_here.clone(), None));
                                } else if let [one] = named_here.as_slice() {
                                    adopt.push((*id, *one));
                                }
                            }
                        }
                    }
                    Ok(())
                },
            )?;
            if !adopt.is_empty() {
                for (id, one) in &adopt {
                    if let Some(e) = reg.get_mut(*id) {
                        e.auth = Auth::Token { secret: *one };
                    }
                }
                reg.save(&self.paths.registry)?;
            }
            Ok(out)
        })
    }

    /// Owner ruling S(c): `secret` is team vault `vault_id`'s token on every device; the other
    /// named tokens are deleted (they stay valid on the server until revoked there).
    pub fn choose_token(&self, vault_id: String, secret: String) -> Result<()> {
        let (id, pick) = (parse_id(&vault_id)?, parse_id(&secret)?);
        self.with(|u| {
            let mut reg = Registry::load(&self.paths.registry)?;
            let own = match reg.get(id).map(|e| &e.auth) {
                Some(Auth::Token { secret }) => Some(*secret),
                _ => None,
            };
            let named = u.vaults.personal().tokens_of(&id)?;
            if !named.contains(&pick) && own != Some(pick) {
                return Err(AppError::invalid("that token isn't one of this vault's"));
            }
            if u.vaults.personal().get_secret(pick, &u.keys).is_err() {
                return Err(AppError::new(
                    "Conflict",
                    "this computer can't open that token yet: sync, then choose again",
                ));
            }
            // The registry first: a failed save leaves it pointing at a token that still exists.
            if let Some(e) = reg.get_mut(id) {
                e.auth = Auth::Token { secret: pick };
                reg.save(&self.paths.registry)?;
            }
            u.vaults.personal_mut().batch(
                |_| "vaults: choose a team vault's token".to_string(),
                |v| {
                    v.set_token_of(&id, Some(&pick))?;
                    v.tidy_token_notes(&id)?;
                    let others: std::collections::BTreeSet<EntityId> = named
                        .iter()
                        .chain(own.as_ref())
                        .copied()
                        .filter(|t| *t != pick)
                        .collect();
                    for t in others {
                        v.delete_secret(t)?;
                    }
                    Ok(())
                },
            )?;
            Ok(())
        })
    }

    /// Team vault `id`'s held helper credentials (empty until a user-started round fills it).
    pub(crate) fn helper_slot(&self, id: EntityId) -> ApprovedSlot {
        guard(&self.helper_creds).entry(id).or_default().clone()
    }

    /// "Push my version" is offered: an admin of team vault `id` (not read-only), sync not
    /// paused, and the last round found the remote's history rewritten (M3-R11).
    pub(crate) fn can_push_mine(&self, id: EntityId) -> Result<()> {
        let paused = Registry::load(&self.paths.registry)?
            .get(id)
            .is_some_and(|e| e.paused);
        if paused {
            return Err(AppError::new("Paused", "resume sync for this vault first"));
        }
        self.with(|u| {
            if u.vaults.is_held(id) {
                return Err(AppError::new("Busy", "this vault is already syncing"));
            }
            let o = u
                .vaults
                .get(id)
                .ok_or_else(|| AppError::invalid("unknown vault"))?;
            // Judged by the policy at the trusted head: the working tree may hold local
            // changes nobody verified.
            let at_head = match (
                o.vault.store(),
                o.trust.as_ref().and_then(|t| t.trusted_head.as_ref()),
            ) {
                (Some(st), Some(h)) => Some(engine::policy_at(st, h)?),
                _ => None,
            };
            if o.vault.read_only() || !at_head.is_some_and(|p| admin_in(u, &p)) {
                return Err(AppError::new(
                    "Forbidden",
                    "only an admin can send their version",
                ));
            }
            if !matches!(
                o.last.as_ref().map(|l| &l.state),
                Some(SyncState::HistoryRewritten)
            ) {
                return Err(AppError::new(
                    "Conflict",
                    "send your version only when the repository's history was rewritten",
                ));
            }
            Ok(())
        })
    }

    /// A round for the personal vault, which cannot leave `Vaults` (every connection reads its pins
    /// and identities): the fetch runs before the state lock on a separate handle, the engine
    /// under it with its push only recorded, and the push after it (a fast-forward). None: a
    /// "Push my version" force-push went through, and the caller syncs again.
    async fn personal_round(
        self: &Arc<Self>,
        id: EntityId,
        ctx: TransportCtx,
        op: Op,
        conflicts: PathBuf,
    ) -> Result<Option<Result<engine::SyncOutcome>>> {
        let remote = Arc::<dyn SyncProvider>::from(engine::remote(ctx, None));
        #[cfg(test)]
        self.park("sync").await;
        let r = remote.clone();
        let fetched = blocking(self, move |s| {
            let mut store = history::open(&s.paths.vault)?;
            Ok(r.fetch(&mut *store))
        })
        .await?;
        let d = Arc::new(Deferred::new(fetched));
        if op == Op::PushMine {
            self.personal_push_mine(id, remote, d).await?;
            return Ok(None);
        }
        let d2 = d.clone();
        let mut res = blocking(self, move |s| {
            s.with(|u| {
                let keys = u.keys.clone();
                let o = u
                    .vaults
                    .get_mut(id)
                    .ok_or_else(|| AppError::invalid("unknown vault"))?;
                Ok(engine_round(s, o, &keys, &*d2, op, &conflicts))
            })
        })
        .await?;
        if let (Ok(out), Some((head, _))) = (&mut res, d.take_push()) {
            #[cfg(test)]
            self.park("personal-push").await;
            let r = remote.clone();
            let pushed = blocking(self, move |s| {
                Ok(history::open(&s.paths.vault).and_then(|st| r.push(&*st, &head, None)))
            })
            .await;
            let failed = |out: &mut engine::SyncOutcome, m: PushFailure| {
                out.pushed = 0;
                if matches!(out.state, SyncState::UpToDate | SyncState::Conflicts { .. }) {
                    out.state = SyncState::PushFailed(m);
                }
            };
            match pushed {
                Ok(Ok(PushOutcome::Pushed)) => {}
                Ok(Ok(PushOutcome::RemoteAhead)) => failed(out, PushFailure::ahead()),
                Ok(Ok(PushOutcome::Rejected(m))) => failed(out, m),
                Ok(Err(e)) if net_down(&e) => {
                    out.state = SyncState::Offline { queued: out.pushed };
                    out.pushed = 0;
                }
                Ok(Err(e)) => res = Err(e.into()),
                Err(e) => res = Err(e),
            }
        }
        blocking(self, move |s| {
            s.with(|u| {
                if let (Some(o), Ok(out)) = (u.vaults.get_mut(id), &res) {
                    o.last = Some(LastSync {
                        state: out.state.clone(),
                        unverified: out.unverified.len(),
                    });
                }
                if res
                    .as_ref()
                    .is_ok_and(|out| out.state == SyncState::UpToDate)
                {
                    s.backfill_team_admins(u);
                }
                Ok(Some(res))
            })
        })
        .await
    }

    /// "Push my version" (M3-R11) on the personal vault, and nothing else in this round: checked
    /// under the lock on what was fetched before it, force-pushed after it with a lease on that
    /// tip. The trust state with its pending policy cleared is only staged, and saved once the
    /// push has landed: until then nothing on disk or in the branch changes.
    async fn personal_push_mine(
        self: &Arc<Self>,
        id: EntityId,
        remote: Arc<dyn SyncProvider>,
        d: Arc<Deferred>,
    ) -> Result<()> {
        let d2 = d.clone();
        let staged = blocking(self, move |s| {
            s.with(|u| {
                let o = u
                    .vaults
                    .get_mut(id)
                    .ok_or_else(|| AppError::invalid("unknown vault"))?;
                let mut t = o
                    .trust
                    .clone()
                    .ok_or_else(|| AppError::new("Removed", "the vault has no repository"))?;
                // `Deferred` records the push and answers Pushed: it is sent below.
                let _ = engine::push_my_version(&mut o.vault, &*d2, &mut t)?;
                Ok(t)
            })
        })
        .await?;
        let (head, lease) = d
            .take_push()
            .ok_or_else(|| AppError::new("Internal", "no send was asked for"))?;
        #[cfg(test)]
        self.park("push").await;
        let r = remote.clone();
        let pushed = blocking(self, move |s| {
            let store = history::open(&s.paths.vault)?;
            Ok(r.push(&*store, &head, lease.as_ref()))
        })
        .await?;
        match pushed? {
            PushOutcome::Pushed => {}
            PushOutcome::RemoteAhead => {
                return Err(AppError::new(
                    "Conflict",
                    "the repository changed meanwhile: sync, then look again",
                ))
            }
            PushOutcome::Rejected(f) => return Err(AppError::new("PushFailed", f.to_string())),
        }
        blocking(self, move |s| {
            s.with(|u| {
                match u.vaults.get_mut(id) {
                    Some(o) => {
                        o.trust = Some(staged);
                        o.keep_trust(&s.paths.trust)?;
                    }
                    None => staged.save(&s.paths.trust)?,
                }
                Ok(())
            })
        })
        .await
    }

    /// One sync round for team vault `id`: the vault leaves `Vaults` while the network runs (no
    /// lock is held across it), returns to its place, and ids are reconciled (M3-R12). A paused
    /// vault never reaches the network; an unreachable remote is `Offline`, not an error.
    /// `Op::Background` never prompts; `Op::PushMine` first force-pushes the admin's trusted head
    /// (M3-R11). One round per vault at a time is the caller's (`sync_service::round`).
    /// How a registry remote signs in; a sealed token is opened from the personal vault.
    /// Entry `e`'s sign-in. A token is this computer's own copy while it is there; once it is gone
    /// (another device chose or replaced the token and deleted it), the one the personal vault names
    /// for every device of this person (owner ruling S(c)). So a shared token the server rejects never
    /// strands a working one: the move-over asks the person instead of swapping it in.
    pub(crate) async fn signin_of(self: &Arc<Self>, e: &Entry) -> Result<Signin> {
        Ok(match &e.auth {
            Auth::Agent => Signin::Agent,
            Auth::Identity { id } => Signin::Identity(*id),
            Auth::CredentialHelper => Signin::CredentialHelper,
            Auth::Token { secret } => {
                let (own, vault) = (*secret, e.id);
                Signin::Token(
                    blocking(self, move |s| {
                        s.with(|u| {
                            let p = u.vaults.personal();
                            match p.get_secret(own, &u.keys) {
                                Ok(t) => Ok(t),
                                Err(e) => match p.token_of(&vault).ok().flatten() {
                                    Some(shared) if shared != own => {
                                        Ok(p.get_secret(shared, &u.keys)?)
                                    }
                                    _ => Err(e.into()),
                                },
                            }
                        })
                    })
                    .await?,
                )
            }
        })
    }

    /// Asks the server which account vault `id`'s sign-in is and keeps it on this device (R02):
    /// a sealed token over https, or what git's credential helper gave this session (held in
    /// memory only, as for background rounds, and dropped with this call's copy). Called when a
    /// vault is added or its sign-in changes; [`Self::backfill_accounts`] and
    /// [`Self::learn_helper_account`] ask once for a sign-in never asked. Any other sign-in keeps
    /// none: the server decides. Best effort, nothing fails. Returns what it keeps.
    pub(crate) async fn learn_account(self: &Arc<Self>, id: EntityId) -> Option<String> {
        use hopkeel_core::sync::transport::{account_of, account_of_login, WhoAmI};
        let Ok(Some(e)) = blocking(self, move |s| {
            Ok(Registry::load(&s.paths.registry)?.get(id).cloned())
        })
        .await
        else {
            return None;
        };
        let https = matches!(RemoteUrl::parse(&e.url), Ok(RemoteUrl::Https { .. }));
        let (url, ca) = (e.url.clone(), e.ca_pem.clone());
        // A try counts only when the server answered: offline or timed out, it is asked again.
        let seen = |who: WhoAmI, key: String| {
            let tried = who.answered().then_some(key);
            (who.account(), tried)
        };
        let (account, tried) = match &e.auth {
            Auth::Token { secret } if https => {
                // Locked, or the token can't be opened: nothing asked, nothing remembered.
                let Ok(Signin::Token(token)) = self.signin_of(&e).await else {
                    return None;
                };
                let who = blocking(self, move |_| Ok(account_of(&url, ca.as_deref(), &token)))
                    .await
                    .unwrap_or(WhoAmI::Unanswered);
                seen(who, secret.to_string())
            }
            Auth::CredentialHelper if https => {
                let held = guard(&self.helper_slot(id)).clone();
                match held {
                    Some((user, pass)) => {
                        let who = blocking(self, move |_| {
                            Ok(account_of_login(&url, ca.as_deref(), &user, &pass))
                        })
                        .await
                        .unwrap_or(WhoAmI::Unanswered);
                        seen(who, HELPER_TRIED.to_owned())
                    }
                    // Nothing from the helper yet: the first sync the person starts asks.
                    None => (None, None),
                }
            }
            _ => (None, None),
        };
        self.keep_account(id, account.clone(), tried).await;
        account
    }

    /// Saves what [`Self::learn_account`] found. If that fails, a name kept from before is
    /// removed rather than left on show; if even that fails, only the error's kind is logged.
    async fn keep_account(
        self: &Arc<Self>,
        id: EntityId,
        account: Option<String>,
        tried: Option<String>,
    ) {
        let saved = blocking(self, move |s| {
            let p = VaultPrefs::load(&s.paths.registry).get(id);
            if p.account == account && p.account_tried == tried {
                return Ok(());
            }
            VaultPrefs::update(&s.paths.registry, id, |p| {
                p.account = account;
                p.account_tried = tried;
            })
        })
        .await;
        if saved.is_err() {
            let cleared = blocking(self, move |s| {
                VaultPrefs::update(&s.paths.registry, id, |p| p.account = None)
            })
            .await;
            if let Err(e) = cleared {
                log_prefs_failure(&e.kind);
            }
        }
    }

    /// After unlock (R02), in the background: each token vault whose current token was never
    /// asked about is asked once. A try is remembered per token, so a server that doesn't say is
    /// not asked again on the next unlock; a new token is asked when it is set.
    pub(crate) async fn backfill_accounts(self: &Arc<Self>) {
        let Ok(ids) = blocking(self, |s| {
            let reg = Registry::load(&s.paths.registry)?;
            let prefs = VaultPrefs::load(&s.paths.registry);
            if prefs.error().is_some() {
                return Ok(vec![]);
            }
            Ok(reg
                .vaults
                .iter()
                .filter(|e| matches!(RemoteUrl::parse(&e.url), Ok(RemoteUrl::Https { .. })))
                .filter_map(|e| match &e.auth {
                    Auth::Token { secret } => {
                        let p = prefs.get(e.id);
                        (p.account.is_none()
                            && p.account_tried.as_deref() != Some(secret.to_string().as_str()))
                        .then_some(e.id)
                    }
                    _ => None,
                })
                .collect::<Vec<_>>())
        })
        .await
        else {
            return;
        };
        for id in ids {
            self.learn_account(id).await;
        }
    }

    /// Saves vault settings, then asks for the account of a new sign-in (R02): a new token or
    /// another sign-in method. The same sign-in keeps the account it had, the credential
    /// helper's too, though what the helper gave is gone after a lock.
    pub(crate) async fn save_vault_settings(
        self: &Arc<Self>,
        vault_id: String,
        form: VaultSettingsForm,
    ) -> Result<()> {
        let id = parse_id(&vault_id)?;
        let was = blocking(self, move |s| {
            Ok(Registry::load(&s.paths.registry)?
                .get(id)
                .map(|e| auth_dto(&e.auth)))
        })
        .await?;
        let changed = form.token.is_some() || was.as_ref() != Some(&form.auth);
        blocking(self, move |s| s.put_vault_settings(vault_id, form)).await?;
        if changed {
            self.learn_account(id).await;
        }
        Ok(())
    }

    /// [`Self::backfill_accounts`] off the command, so unlocking never waits on a server. Still
    /// locked (a two-step code to come), it finds no token to open and asks nothing.
    pub(crate) fn spawn_backfill_accounts(self: &Arc<Self>) {
        let s = self.clone();
        tauri::async_runtime::spawn(async move { s.backfill_accounts().await });
    }

    /// After a sync the person started (R02): a vault that signs in through git's credential
    /// helper, never asked about, is asked once with what the helper gave this session.
    pub(crate) async fn learn_helper_account(self: &Arc<Self>, id: EntityId) {
        let ask = blocking(self, move |s| {
            let helper = Registry::load(&s.paths.registry)?
                .get(id)
                .is_some_and(|e| e.auth == Auth::CredentialHelper);
            let prefs = VaultPrefs::load(&s.paths.registry);
            Ok(helper
                && prefs.error().is_none()
                && prefs.get(id).account_tried.as_deref() != Some(HELPER_TRIED))
        })
        .await
        .unwrap_or(false);
        if ask && guard(&self.helper_slot(id)).is_some() {
            self.learn_account(id).await;
        }
    }

    pub(crate) async fn sync_vault(
        self: &Arc<Self>,
        emitter: Arc<dyn Emitter>,
        id: EntityId,
        op: Op,
    ) -> Result<Round> {
        let e = blocking(self, move |s| {
            Registry::load(&s.paths.registry)?
                .get(id)
                .cloned()
                // Removed meanwhile (or never a team vault): nothing to tell in the background.
                .ok_or_else(|| AppError::new("Removed", "only a team vault syncs here"))
        })
        .await?;
        if op == Op::PushMine {
            blocking(self, move |s| s.can_push_mine(id)).await?;
        }
        if e.paused {
            return Ok(Round::of(SyncStateDto::Paused));
        }
        let signin = self.signin_of(&e).await?;
        let prompt = op != Op::Background;
        let helper = self.helper_slot(id);
        let ctx = match self
            .transport(
                emitter.clone(),
                &e.url,
                &signin,
                e.ca_pem.clone(),
                prompt,
                &helper,
            )
            .await
        {
            // Unreachable before the engine runs: offline first, the last fetch is applied as this
            // device now trusts it (an accept takes effect at once); edits stay queued.
            Err(err) if offline(&err) && !matches!(op, Op::PushMine | Op::RemoveRefused) => None,
            Err(err) if offline(&err) => {
                return blocking(self, move |s| {
                    s.with(|u| {
                        let o = u
                            .vaults
                            .get(id)
                            .ok_or_else(|| AppError::invalid("unknown vault"))?;
                        let last = LastSync {
                            state: SyncState::Offline {
                                queued: unsynced(o)?,
                            },
                            unverified: o.last.as_ref().map_or(0, |l| l.unverified),
                        };
                        let state = (&last.state).into();
                        u.vaults.set_last(id, last);
                        Ok(Round::of(state))
                    })
                })
                .await;
            }
            r => Some(r?),
        };
        let conflicts = self.conflicts_dir(id);
        let Some(ctx) = ctx else {
            let res = self.offline_round(id, conflicts).await?;
            return self.finish_round(emitter, id, op, &helper, res).await;
        };
        let personal = blocking(self, move |s| {
            s.with(|u| Ok(u.vaults.personal().id() == id))
        })
        .await?;
        let res = if personal {
            let res = match self.personal_round(id, ctx, op, conflicts).await? {
                Some(res) => res,
                // "Push my version" went through: now a full round on top of it.
                None => return Box::pin(self.sync_vault(emitter, id, Op::SyncNow)).await,
            };
            if res.as_ref().is_ok_and(|o| !o.applied.is_empty()) {
                // A recovery key made on another device arrives with its change.
                blocking(self, |s| {
                    s.with(|u| {
                        s.adopt_recovery(&u.keys, u.vaults.personal());
                        Ok(())
                    })
                })
                .await?;
            }
            res
        } else {
            let (at, o, keys) = blocking(self, move |s| {
                s.with(|u| {
                    let (at, o) = u
                        .vaults
                        .take(id)
                        .ok_or_else(|| AppError::new("Removed", "the vault was removed"))?;
                    Ok((at, o, u.keys.clone()))
                })
            })
            .await?;
            #[cfg(test)]
            self.park("sync").await;
            let (mut o, res, moved) = blocking(self, move |s| {
                let mut o = o;
                #[cfg(not(test))]
                let remote = engine::remote(ctx, None);
                #[cfg(test)]
                let remote = engine::remote(ctx, guard(&s.hooks.before_push).clone());
                let head = |o: &OpenVault| o.trust.as_ref().and_then(|t| t.trusted_head.clone());
                let before = head(&o);
                let res = engine_round(s, &mut o, &keys, &*remote, op, &conflicts);
                // The admins before and after a trusted head this round moved (by verified changes).
                let moved = match (before, head(&o), o.vault.store()) {
                    (Some(b), Some(a), Some(st))
                        if a != b && touches_policy(st, &b, &a).unwrap_or(true) =>
                    {
                        admins_at(st, &b)
                            .ok()
                            .zip(admins_at(st, &a).ok())
                            .map(|(was, now)| (was, now, a))
                    }
                    _ => None,
                };
                Ok((o, res, moved))
            })
            .await?;
            if let Ok(out) = &res {
                o.last = Some(LastSync {
                    state: out.state.clone(),
                    unverified: out.unverified.len(),
                });
            }
            // A recovered device an admin re-added here: this vault no longer names the reason.
            if !o.vault.read_only() {
                let _ = KeyStore::clear_recovered(&self.paths.keys, id);
            }
            // Back in its place even after a failed round; `with` reconciles ids on the way out.
            // Removed while out: dropped, and its files go (the round may have rewritten its trust).
            let path = o.path.clone();
            let back = blocking(self, move |s| s.with(|u| u.vaults.put_back(at, o))).await?;
            if !back {
                blocking(self, move |s| {
                    s.delete_files(id, &path);
                    Ok(())
                })
                .await?;
                return Err(AppError::new("Removed", "the vault was removed"));
            }
            if let Some((was, now, at)) = moved {
                blocking(self, move |s| {
                    s.with(|u| {
                        s.follow_team_admins(u, id, &was, &now, &at);
                        Ok(())
                    })
                })
                .await?;
            }
            res
        };
        // The fetch couldn't reach the server (the engine stopped there): offline first, as above.
        // When only the push was offline, the round already applied what it fetched: keep it.
        let res = match res {
            Ok(out)
                if matches!(out.state, SyncState::Offline { .. })
                    && !out.fetched
                    && !matches!(op, Op::PushMine | Op::RemoveRefused) =>
            {
                self.offline_round(id, self.conflicts_dir(id)).await?
            }
            r => r,
        };
        self.finish_round(emitter, id, op, &helper, res).await
    }

    /// The round when the server can't be reached: the engine over the last fetch with no network
    /// ([`review::Local`]), so what this device trusts (an accept) is applied now and the state,
    /// re-seals and notices follow as for any round. Nothing is pushed; the state is Offline.
    async fn offline_round(
        self: &Arc<Self>,
        id: EntityId,
        conflicts: PathBuf,
    ) -> Result<Result<engine::SyncOutcome>> {
        blocking(self, move |s| {
            s.with(|u| {
                let keys = u.keys.clone();
                let o = u
                    .vaults
                    .get_mut(id)
                    .ok_or_else(|| AppError::new("Busy", "this vault is syncing: try again"))?;
                let fetched = match o.vault.store() {
                    Some(st) => st.get_ref(engine::INCOMING)?.is_some(),
                    None => false,
                };
                let res = match o.trust.as_mut() {
                    Some(trust) if fetched => {
                        let out =
                            engine::sync(&mut o.vault, &review::Local, trust, &*keys, &conflicts)
                                .map_err(AppError::from);
                        o.keep_trust(&s.paths.trust).and(out)
                    }
                    _ => Ok(engine::SyncOutcome::offline(0)),
                };
                // Never "up to date" while the server can't be reached.
                let res = res.and_then(|mut out| {
                    if matches!(out.state, SyncState::UpToDate | SyncState::PushFailed(_)) {
                        out.state = SyncState::Offline {
                            queued: unsynced(o)?,
                        };
                    }
                    Ok(out)
                });
                if let Ok(out) = &res {
                    o.last = Some(LastSync {
                        state: out.state.clone(),
                        unverified: out.unverified.len(),
                    });
                }
                Ok(res)
            })
        })
        .await
    }

    /// What every round ends with: forget refused credentials, tell about recovery-key changes
    /// it applied, and say whether the remote's history is unrelated.
    pub(crate) async fn finish_round(
        self: &Arc<Self>,
        emitter: Arc<dyn Emitter>,
        id: EntityId,
        op: Op,
        helper: &ApprovedSlot,
        res: Result<engine::SyncOutcome>,
    ) -> Result<Round> {
        // A held credential the server refused is forgotten: the next round asks to sign in.
        if matches!(&res, Err(e) if e.kind == "AuthFailed") && op == Op::Background {
            *guard(helper) = None;
        }
        let out = res?;
        // The applied changes in words, one notice each, and this round in the Activity log.
        // Never fails the round.
        let groups = if out.applied.is_empty() {
            vec![]
        } else {
            // The log keeps this many per round: no need to word more under the state lock.
            let skip = out.applied.len().saturating_sub(super::activity::MAX_IDS);
            let applied = out.applied[skip..].to_vec();
            blocking(self, move |s| {
                // Read and worded outside the state lock (a read-only open of the repo).
                let Some((path, trust)) = super::activity::snapshot(s, id)? else {
                    return Ok(vec![]);
                };
                let groups = match history::open(&path) {
                    Ok(st) => summary::summarise_ids(&*st, &trust, &applied).unwrap_or_default(),
                    Err(_) => vec![],
                };
                let ids: Vec<_> = groups.iter().map(|g| g.change.clone()).collect();
                // Under the lock, so a removal in between can't leave a log behind.
                s.with(|u| {
                    // Held by this very round, or open: only a removal skips the write.
                    if u.vaults.get(id).is_some() || u.vaults.is_held(id) {
                        let now = crate::sync_service::now_secs();
                        let _ = super::activity::record(&s.paths.trust, id, now, &ids);
                    }
                    Ok(())
                })?;
                Ok(groups)
            })
            .await
            .unwrap_or_default()
        };
        if !out.applied.is_empty() {
            let applied = out.applied.clone();
            let changed = blocking(self, move |s| {
                s.with(|u| {
                    let (me, person) = (u.keys.device(), u.keys.person());
                    let Some(st) = u.vaults.get(id).and_then(|o| o.vault.store()) else {
                        return Ok(vec![]);
                    };
                    let mut c = hopkeel_core::vault::recovery_changes(st, &applied, person)?;
                    c.retain(|r| r.device != me);
                    Ok(c)
                })
            })
            .await
            .unwrap_or_default();
            for r in changed {
                emitter.recovery_changed(&RecoveryChangedEvent::new(id, &r));
            }
        }
        // A team vault's refusals are kept to be said (Sync center, a notice), not reviewed.
        // Each round that reached the server replaces the list (one that verifies later leaves).
        let refused_new = if out.fetched {
            super::refused::record(
                &self.paths.trust,
                id,
                crate::sync_service::now_secs(),
                &out.refused,
                out.refused_removed,
            )
        } else {
            0
        };
        // A remote that holds no history in common with this vault (an old device pushed the
        // history a recovery replaced) is named as such, not as a rewrite.
        let unrelated = out.state == SyncState::HistoryRewritten
            && blocking(self, move |s| {
                s.with(|u| {
                    let Some(st) = u.vaults.get(id).and_then(|o| o.vault.store()) else {
                        return Ok(false);
                    };
                    Ok(
                        match (st.get_ref(hopkeel_core::sync::INCOMING)?, st.head()?) {
                            (Some(t), Some(h)) => st.merge_base(&t, &h)?.is_none(),
                            _ => false,
                        },
                    )
                })
            })
            .await
            .unwrap_or(false);
        Ok(Round {
            state: (&out.state).into(),
            applied: n(out.applied.len()),
            groups: groups.iter().map(Into::into).collect(),
            resealed: out.resealed.iter().map(Into::into).collect(),
            reseal_refused: out.reseal_refused,
            recovered: out.recovered,
            kept_aside: out.kept_aside,
            unrelated,
            refused_new,
        })
    }
}

/// The engine's part of a round for `o` (its trust saved after): "Push my version" first when
/// asked (M3-R11), then a sync.
fn engine_round<P: SyncProvider + ?Sized>(
    s: &AppState,
    o: &mut OpenVault,
    keys: &KeyStore,
    remote: &P,
    op: Op,
    conflicts: &Path,
) -> Result<engine::SyncOutcome> {
    let no_remote = || AppError::new("Removed", "the vault has no repository");
    if op == Op::PushMine {
        let trust = o.trust.as_mut().ok_or_else(no_remote)?;
        match engine::push_my_version(&mut o.vault, remote, trust)? {
            PushOutcome::Pushed => o.keep_trust(&s.paths.trust)?,
            PushOutcome::RemoteAhead => {
                return Err(AppError::new(
                    "Conflict",
                    "the repository changed meanwhile: sync, then look again",
                ))
            }
            PushOutcome::Rejected(f) => return Err(AppError::new("PushFailed", f.to_string())),
        }
    }
    // "Ask before sending changes" as this device has it now (owner R2).
    let ask = VaultPrefs::load(&s.paths.registry)
        .get(o.vault.id())
        .ask_before_sending;
    o.vault.set_hold_all(ask);
    let trust = o.trust.as_mut().ok_or_else(no_remote)?;
    let out = if op == Op::RemoveRefused {
        let tip = guard(&s.remove_refused)
            .remove(&o.vault.id())
            .ok_or_else(|| AppError::new("Conflict", "look at the refused changes again"))?;
        engine::remove_refused(&mut o.vault, remote, trust, keys, conflicts, &tip)
    } else {
        engine::sync(&mut o.vault, remote, trust, keys, conflicts)
    };
    // Saved even when the round failed after moving the trusted head.
    o.keep_trust(&s.paths.trust)?;
    let out = out?;
    // An admin's round also looks for join requests (M3-R20); never fails the round.
    super::invites::after_sync(s, o, remote, out.state == SyncState::UpToDate);
    Ok(out)
}

/// Why a recovered device cannot push the personal vault yet (Task 15 approves it from another).
const RE_ENROL: &str = "This device was recovered and isn't listed as one of your devices yet, so your vault can't be sent. Approve it from another of your devices (coming in a later update).";

fn unreachable() -> AppError {
    AppError::new("Offline", "Couldn't reach the server. Nothing was sent.")
}

/// Engine errors that mean "not reachable now" (as the engine's own `offline`).
fn net_down(e: &hopkeel_core::CoreError) -> bool {
    use hopkeel_core::CoreError as E;
    matches!(
        e,
        E::Io(_) | E::Timeout | E::Ssh(_) | E::Store(_) | E::NotFound(_)
    )
}

fn net_error(e: hopkeel_core::CoreError) -> AppError {
    if net_down(&e) {
        unreachable()
    } else {
        e.into()
    }
}

/// A personal remote's setup round that did not end up to date, in plain words. Waiting for
/// review means re-enrolment when this device's key is not among the vault's devices (`listed`:
/// a recovered device, whose history the trust it starts with cannot reach).
fn setup_state(out: &engine::SyncOutcome, listed: bool) -> Result<()> {
    match &out.state {
        SyncState::UpToDate => Ok(()),
        SyncState::WaitingForReview { .. } if !listed => {
            Err(AppError::new("NeedsReEnrolment", RE_ENROL))
        }
        SyncState::WaitingForReview { .. } => Err(AppError::new(
            "NeedsReview",
            "Your vault has changes that need review before it can be sent.",
        )),
        SyncState::Offline { .. } => Err(unreachable()),
        _ => Err(AppError::new(
            "PushFailed",
            "Your vault couldn't be set up for syncing. Try again.",
        )),
    }
}

/// This device's key is among the vault's devices (its members as of the working tree).
fn listed(v: &Vault, keys: &KeyStore) -> bool {
    v.policy().device_by_key(&keys.public_key()).is_some()
}

/// The setup's first push, sent after the state lock, in plain words.
fn setup_push_error(r: hopkeel_core::Result<PushOutcome>) -> Result<()> {
    match r {
        Ok(PushOutcome::Pushed) => Ok(()),
        Ok(PushOutcome::RemoteAhead) => Err(AppError::new(
            "RemoteAhead",
            "The repository changed while setting up. Nothing was sent \u{2014} try again.",
        )),
        Ok(PushOutcome::Rejected(m)) => Err(AppError::new(
            "PushFailed",
            format!("The server refused the change: {m}. Nothing was sent."),
        )),
        Err(e) => Err(net_error(e)),
    }
}

/// The personal vault's remote as the engine sees it under the state lock: `fetch` answers with
/// what was fetched before the lock (then with the incoming ref), and `push` is only recorded, to
/// be sent after the lock. Nothing here reaches the network.
pub(crate) struct Deferred {
    fetched: Mutex<Option<hopkeel_core::Result<Option<ChangeId>>>>,
    push: Mutex<Option<(ChangeId, Option<ChangeId>)>>,
}

impl Deferred {
    pub(crate) fn new(fetched: hopkeel_core::Result<Option<ChangeId>>) -> Self {
        Self {
            fetched: Mutex::new(Some(fetched)),
            push: Mutex::new(None),
        }
    }

    /// The push the engine asked for: (head, lease).
    fn take_push(&self) -> Option<(ChangeId, Option<ChangeId>)> {
        guard(&self.push).take()
    }
}

impl SyncProvider for Deferred {
    fn tip(&self) -> hopkeel_core::Result<Option<ChangeId>> {
        Err(no_network())
    }

    fn fetch(&self, s: &mut dyn VaultStore) -> hopkeel_core::Result<Option<ChangeId>> {
        match guard(&self.fetched).take() {
            Some(r) => r,
            None => s.get_ref(hopkeel_core::sync::INCOMING),
        }
    }

    fn push(
        &self,
        _: &dyn VaultStore,
        head: &ChangeId,
        lease: Option<&ChangeId>,
    ) -> hopkeel_core::Result<PushOutcome> {
        *guard(&self.push) = Some((head.clone(), lease.cloned()));
        Ok(PushOutcome::Pushed)
    }

    fn clone_into(&self, _: &Path) -> hopkeel_core::Result<Box<dyn VaultStore>> {
        Err(no_network())
    }

    fn is_empty(&self) -> hopkeel_core::Result<bool> {
        Err(no_network())
    }

    fn push_ref(&self, _: &dyn VaultStore, _: &str, _: &[u8]) -> hopkeel_core::Result<()> {
        Err(no_network())
    }

    fn fetch_refs(
        &self,
        _: &mut dyn VaultStore,
        _: &str,
    ) -> hopkeel_core::Result<Vec<hopkeel_core::sync::RefPayload>> {
        Err(no_network())
    }

    fn delete_ref(&self, _: &str) -> hopkeel_core::Result<()> {
        Err(no_network())
    }
}

fn no_network() -> hopkeel_core::CoreError {
    hopkeel_core::CoreError::Internal("no network under the state lock".into())
}

/// "Your recovery key was changed" (Task 15r ruling): a round applied a change, signed by
/// another device, that replaced this person's recovery key. Sent once, for that round.
pub const RECOVERY_EVENT: &str = "recovery-changed";

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Type)]
pub struct RecoveryChangedEvent {
    /// The change's id: one notice per change.
    pub key: String,
    pub vault_id: String,
    pub device_name: String,
    pub fingerprint: String,
    pub message: String,
}

impl RecoveryChangedEvent {
    fn new(vault: EntityId, r: &hopkeel_core::vault::RecoveryChange) -> Self {
        Self {
            key: r.change.0.clone(),
            vault_id: vault.to_string(),
            device_name: r.device_name.clone(),
            fingerprint: r.fingerprint.clone(),
            message: format!(
                "Your recovery key was changed by {} \u{b7} {}. If that wasn't you, revoke that device and make a new recovery key.",
                r.device_name, r.fingerprint
            ),
        }
    }
}

/// What a sync round ended with.
#[derive(Debug)]
pub(crate) struct Round {
    pub state: SyncStateDto,
    /// Changes it applied.
    pub applied: u32,
    /// Those changes in words, trusted ones only (merges and endorses left out).
    pub groups: Vec<super::activity::SyncGroupDto>,
    /// Secrets it re-sealed before the push (§6.4), labels and kinds only.
    pub resealed: Vec<super::members::RotateItemDto>,
    /// The queued changes needed a re-seal this device can't make.
    pub reseal_refused: bool,
    /// Unsynced changes an interrupted re-encryption set aside were put back.
    pub recovered: bool,
    /// ... or are kept aside, the branch having moved on.
    pub kept_aside: bool,
    /// The remote's history shares nothing with this vault's (see `UNRELATED`).
    pub unrelated: bool,
    /// Refusals this round kept that weren't kept before (a notice says so).
    pub refused_new: u32,
}

/// Why a vault refuses a remote whose history shares nothing with its own.
pub const UNRELATED: &str = "the repository holds an unrelated history (another device sent a vault history this one replaced): nothing was applied";

impl Round {
    pub(crate) fn of(state: SyncStateDto) -> Self {
        Self {
            state,
            applied: 0,
            groups: vec![],
            resealed: vec![],
            reseal_refused: false,
            recovered: false,
            kept_aside: false,
            unrelated: false,
            refused_new: 0,
        }
    }
}

/// Local changes not on the remote yet: on top of the trusted head (all of them before one).
fn unsynced(o: &OpenVault) -> Result<usize> {
    let (Some(st), Some(t)) = (o.vault.store(), &o.trust) else {
        return Ok(0);
    };
    Ok(match st.head()? {
        Some(l) => st.range(t.trusted_head.as_ref(), &l)?.len(),
        None => 0,
    })
}

pub(crate) fn is_admin(u: &Unlocked, v: &Vault) -> bool {
    admin_in(u, v.policy())
}

/// This device belongs to an admin under `p`.
fn admin_in(u: &Unlocked, p: &hopkeel_core::policy::Policy) -> bool {
    p.device_by_key(&u.keys.public_key())
        .is_some_and(|(m, d)| m.role == Role::Admin && d.id == u.keys.device())
}

/// One stderr line, the error kind only (ruling P93, RS-14).
#[expect(
    clippy::print_stderr,
    reason = "no logging crate (ruling P93); the owner's diagnostics read stderr"
)]
fn log_open_failure(what: &str, kind: &str) {
    eprintln!("hopkeel: could not open {what}: {kind}");
}

/// [`crate::registry::Prefs::account_tried`] for a sign-in through git's credential helper.
const HELPER_TRIED: &str = "helper";

#[expect(
    clippy::print_stderr,
    reason = "no logging crate (ruling P93); the owner's diagnostics read stderr"
)]
fn log_prefs_failure(kind: &str) {
    eprintln!("hopkeel: could not keep a vault's account: {kind}");
}

#[tauri::command]
#[specta::specta]
pub async fn list_vaults(state: State<'_, Arc<AppState>>) -> Result<Vec<VaultSummaryDto>> {
    blocking(state.inner(), move |s| s.list_vaults()).await
}

/// Clones a team vault and stops before trust, unless its admins match the personal vault's
/// record: then it is added. Progress arrives as `VAULT_EVENT`.
#[tauri::command]
#[specta::specta]
pub async fn add_team_vault(
    app: AppHandle,
    state: State<'_, Arc<AppState>>,
    form: AddVaultForm,
) -> Result<AddTeamVaultDto> {
    let emitter: Arc<dyn Emitter> = Arc::new(AppEmitter(app));
    state.inner().add_team_vault_checked(emitter, form).await
}

/// The vault at an address Create new refused: its name and its admins, to say who to ask.
#[tauri::command]
#[specta::specta]
pub async fn found_team_vault(
    app: AppHandle,
    state: State<'_, Arc<AppState>>,
    form: AddVaultForm,
) -> Result<FoundVaultDto> {
    let emitter: Arc<dyn Emitter> = Arc::new(AppEmitter(app));
    state.inner().found_team_vault(emitter, form).await
}

/// Creates a team vault in an empty repository: progress arrives as `VAULT_EVENT`.
#[tauri::command]
#[specta::specta]
pub async fn create_team_vault(
    app: AppHandle,
    state: State<'_, Arc<AppState>>,
    name: String,
    form: AddVaultForm,
) -> Result<VaultSummaryDto> {
    let emitter: Arc<dyn Emitter> = Arc::new(AppEmitter(app));
    let mut d = state.inner().create_team_vault(emitter, name, form).await?;
    if let Ok(id) = parse_id(&d.id) {
        d.account = state.inner().learn_account(id).await;
    }
    Ok(d)
}

/// Gives the personal vault a remote: refuses a non-empty repository, pushes the whole history
/// and syncs from then on. Progress arrives as `VAULT_EVENT`.
#[tauri::command]
#[specta::specta]
pub async fn set_personal_remote(
    app: AppHandle,
    state: State<'_, Arc<AppState>>,
    form: AddVaultForm,
) -> Result<()> {
    let emitter: Arc<dyn Emitter> = Arc::new(AppEmitter(app));
    let s = state.inner();
    s.set_personal_remote(emitter, form).await?;
    if let Ok(id) = blocking(s, |s| s.with(|u| Ok(u.vaults.personal().id()))).await {
        s.learn_account(id).await;
    }
    Ok(())
}

/// Stops syncing the personal vault; the vault and the repository are kept.
#[tauri::command]
#[specta::specta]
pub async fn remove_personal_remote(state: State<'_, Arc<AppState>>, confirm: bool) -> Result<()> {
    blocking(state.inner(), move |s| s.remove_personal_remote(confirm)).await
}

#[tauri::command]
#[specta::specta]
pub async fn first_use(state: State<'_, Arc<AppState>>, vault_id: String) -> Result<FirstUseDto> {
    blocking(state.inner(), move |s| s.first_use(vault_id)).await
}

#[tauri::command]
#[specta::specta]
pub async fn trust_first_use(
    state: State<'_, Arc<AppState>>,
    vault_id: String,
) -> Result<VaultSummaryDto> {
    let mut d = blocking(state.inner(), move |s| s.trust_first_use(vault_id)).await?;
    if let Ok(id) = parse_id(&d.id) {
        d.account = state.inner().learn_account(id).await;
    }
    Ok(d)
}

#[tauri::command]
#[specta::specta]
pub async fn cancel_vault_setup(state: State<'_, Arc<AppState>>, vault_id: String) -> Result<()> {
    blocking(state.inner(), move |s| s.cancel_vault_setup(vault_id)).await
}

#[tauri::command]
#[specta::specta]
pub async fn token_moves(state: State<'_, Arc<AppState>>) -> Result<TokenMovesDto> {
    blocking(state.inner(), |s| s.token_moves()).await
}

#[tauri::command]
#[specta::specta]
pub async fn choose_token(
    state: State<'_, Arc<AppState>>,
    vault_id: String,
    secret: String,
) -> Result<()> {
    blocking(state.inner(), move |s| s.choose_token(vault_id, secret)).await
}

#[tauri::command]
#[specta::specta]
pub async fn remove_vault(state: State<'_, Arc<AppState>>, vault_id: String) -> Result<()> {
    blocking(state.inner(), move |s| s.remove_vault(vault_id)).await
}

#[tauri::command]
#[specta::specta]
pub async fn vault_overview(
    state: State<'_, Arc<AppState>>,
    vault_id: String,
) -> Result<VaultOverviewDto> {
    blocking(state.inner(), move |s| s.vault_overview(vault_id)).await
}

#[tauri::command]
#[specta::specta]
pub async fn vault_settings(
    state: State<'_, Arc<AppState>>,
    vault_id: String,
) -> Result<VaultSettingsDto> {
    blocking(state.inner(), move |s| s.vault_settings(vault_id)).await
}

#[tauri::command]
#[specta::specta]
pub async fn put_vault_settings(
    state: State<'_, Arc<AppState>>,
    vault_id: String,
    form: VaultSettingsForm,
) -> Result<()> {
    state.inner().save_vault_settings(vault_id, form).await
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::commands::hosts::HostForm;
    use crate::state::test_support::{pv, unlocked, RecordingEmitter};
    use hopkeel_core::verify::TrustState;

    pub(crate) fn emitter() -> Arc<dyn Emitter> {
        Arc::new(RecordingEmitter::default())
    }

    /// An empty bare repository: a local remote.
    pub(crate) fn bare() -> (tempfile::TempDir, String) {
        let d = tempfile::tempdir().unwrap();
        let p = d.path().join("team.git");
        let out = std::process::Command::new("git")
            .args(["init", "--bare", "-q", "-b", "main"])
            .arg(&p)
            .output()
            .unwrap();
        assert!(out.status.success(), "{out:?}");
        (d, p.display().to_string())
    }

    pub(crate) fn form(url: &str) -> AddVaultForm {
        AddVaultForm {
            url: url.into(),
            auth: AuthDto::Agent,
            ca_pem: None,
            token: None,
        }
    }

    pub(crate) fn host(vault: &str, label: &str) -> HostForm {
        serde_json::from_value(serde_json::json!({
            "vault_id": vault, "label": label, "hostname": format!("{label}.example.com"),
            "folder": [], "no_identity": false, "env": {}, "tags": [], "no_proxy": false,
        }))
        .unwrap()
    }

    /// Ready to send › Send all (owner R2), then Sync now: what tests not about the review use
    /// where a round must push a secret change.
    pub(crate) async fn send(s: &Arc<AppState>, id: EntityId) -> Result<SyncStateDto> {
        let vid = id.to_string();
        let last = s
            .ready_to_send(&vid)
            .ok()
            .and_then(|r| r.last().map(|o| o.id.clone()));
        match last {
            Some(c) => s.send_changes(emitter(), &vid, &c).await,
            None => crate::sync_service::round(s, emitter(), id, Op::SyncNow).await,
        }
    }

    pub(crate) async fn app() -> (tempfile::TempDir, Arc<AppState>) {
        let (d, s) = unlocked().await;
        (d, Arc::new(s))
    }

    fn pending_dirs(s: &AppState) -> usize {
        std::fs::read_dir(&s.paths.teams).map_or(0, |rd| {
            rd.flatten()
                .filter(|e| e.file_name().to_string_lossy().starts_with("pending-"))
                .count()
        })
    }

    fn commits(s: &AppState) -> usize {
        s.with(|u| {
            let st = u.vaults.personal().store().unwrap();
            Ok(st.range(None, &st.head()?.unwrap())?.len())
        })
        .unwrap()
    }

    /// A team vault a test build gave folder access opens read-only, with the reason the
    /// webview shows (owner, 2026-11-23), until an admin makes it standard.
    #[tokio::test(flavor = "multi_thread")]
    async fn old_role_vault_opens_read_only_with_the_reason() {
        let (_r, url) = bare();
        let (_d, s) = app().await;
        let v = s
            .create_team_vault(emitter(), "Platform".into(), form(&url))
            .await
            .unwrap();
        let row = |s: &AppState| {
            s.list_vaults()
                .unwrap()
                .into_iter()
                .find(|r| r.id == v.id)
                .unwrap()
        };
        assert!(!row(&s).read_only);
        let me = s.with(|u| Ok(u.keys.person())).unwrap();
        std::fs::write(
            s.paths.teams.join(&v.id).join(".hopkeel/access.toml"),
            format!("[[grant]]\nperson = \"{me}\"\narea = \"prod/\"\nlevel = \"viewer\"\n"),
        )
        .unwrap();
        s.lock().await.unwrap();
        s.unlock("correct horse battery".into()).unwrap();
        let r = row(&s);
        assert!(r.read_only);
        assert_eq!(
            r.read_only_reason,
            Some(ReadOnlyReason::FolderAccess {
                message: hopkeel_core::vault::FOLDER_ACCESS_VAULT.into()
            })
        );
        assert!(
            s.save_host(host(&v.id, "db")).is_err(),
            "nothing is written"
        );
    }

    /// Review M2: a team vault reviews nothing, so an earlier build's acceptances in its trust
    /// file are cleared when it opens (and never count meanwhile).
    #[tokio::test(flavor = "multi_thread")]
    async fn a_team_vault_clears_acceptances_when_it_opens() {
        let (_r, url) = bare();
        let (_d, s) = app().await;
        let v = s
            .create_team_vault(emitter(), "Platform".into(), form(&url))
            .await
            .unwrap();
        let id = parse_id(&v.id).unwrap();
        s.lock().await.unwrap();
        let mut t = TrustState::load(&s.paths.trust, id).unwrap();
        t.accepted.insert(ChangeId("a".repeat(40)));
        t.save(&s.paths.trust).unwrap();
        s.unlock("correct horse battery".into()).unwrap();
        let (accepted, no_review) = s
            .with(|u| {
                let t = u.vaults.get(id).unwrap().trust.clone().unwrap();
                Ok((t.accepted.len(), t.no_review))
            })
            .unwrap();
        assert_eq!((accepted, no_review), (0, true));
    }

    #[tokio::test]
    async fn create_team_vault_requires_empty_remote() {
        let (_r, url) = bare();
        let (_d, s) = app().await;
        let v = s
            .create_team_vault(emitter(), "Platform team".into(), form(&url))
            .await
            .unwrap();
        assert_eq!(
            (v.name.as_str(), v.role),
            ("Platform team", VaultRole::Admin)
        );
        assert_eq!(v.state, SyncStateDto::UpToDate);
        assert!(!v.read_only);
        let listed = s.list_vaults().unwrap();
        assert_eq!(listed.len(), 2);
        assert_eq!(listed[0].role, VaultRole::Owner);
        // The trusted head came back from the remote: nothing counts as unsynced.
        let o = s.vault_overview(v.id.clone()).unwrap();
        assert!(o.trusted_head.is_some());
        assert_eq!(o.unsynced, 0);
        // The personal vault lists it for this person's other devices: no token, no path.
        let list = s.with(|u| Ok(u.vaults.personal().team_list()?)).unwrap();
        assert_eq!(list.len(), 1);
        assert_eq!(
            (list[0].url.as_str(), list[0].auth_kind.as_str()),
            (url.as_str(), "agent")
        );
        // The remote now has a vault: creating there again is refused and leaves nothing.
        let (_d2, s2) = app().await;
        let before = commits(&s2);
        let mut with_token = form(&url);
        with_token.auth = AuthDto::Token;
        with_token.token = Some("never-saved".into());
        let e = s2
            .create_team_vault(emitter(), "Again".into(), with_token)
            .await
            .unwrap_err();
        assert_eq!(e.kind, "NotEmpty", "{e:?}");
        assert_eq!(s2.list_vaults().unwrap().len(), 1);
        assert_eq!(pending_dirs(&s2), 0);
        assert_eq!(commits(&s2), before);
        assert!(!s2.paths.registry.exists());
        // FirstRunVaultFound: the refused address names its vault and who to ask; nothing stays.
        let found = s2.found_team_vault(emitter(), form(&url)).await.unwrap();
        assert_eq!(
            found,
            FoundVaultDto {
                name: "Platform team".into(),
                admins: vec!["test".into()]
            }
        );
        assert_eq!(pending_dirs(&s2), 0);
        assert_eq!(s2.list_vaults().unwrap().len(), 1);
    }

    #[tokio::test]
    async fn a_token_given_at_create_is_sealed_with_the_team_list_in_one_commit() {
        let (_r, url) = bare();
        let (_d, s) = app().await;
        let before = commits(&s);
        let mut f = form(&url);
        f.auth = AuthDto::Token;
        f.token = Some("tok-at-create".into());
        let v = s.create_team_vault(emitter(), "T".into(), f).await.unwrap();
        assert_eq!(commits(&s), before + 1, "secret and team list together");
        let reg = Registry::load(&s.paths.registry).unwrap();
        let Auth::Token { secret } = reg.vaults[0].auth else {
            panic!("token sign-in saved");
        };
        let opened = s
            .with(|u| Ok(u.vaults.personal().get_secret(secret, &u.keys)?))
            .unwrap();
        assert_eq!(
            secrecy::ExposeSecret::expose_secret(&opened),
            "tok-at-create"
        );
        let list = s.with(|u| Ok(u.vaults.personal().team_list()?)).unwrap();
        assert_eq!(list[0].auth_kind, "token");
        assert!(!serde_json::to_string(&v).unwrap().contains("tok-at-create"));
        let vid = reg.vaults[0].id;
        let named = s.with(|u| Ok(u.vaults.personal().token_of(&vid)?)).unwrap();
        assert_eq!(named, Some(secret), "every device of the person finds it");
    }

    /// Owner ruling S(c), moving over: a token only this computer knew is named for every device;
    /// two devices' tokens come back to choose from; the choice deletes the other; a token another
    /// device chose replaces this computer's copy.
    #[tokio::test]
    async fn tokens_move_over_and_two_become_a_choice() {
        let (_r, url) = bare();
        let (_d, s) = app().await;
        let mut f = form(&url);
        f.auth = AuthDto::Token;
        f.token = Some("this-device".into());
        let v = s.create_team_vault(emitter(), "T".into(), f).await.unwrap();
        let vid = parse_id(&v.id).unwrap();
        let own = match Registry::load(&s.paths.registry)
            .unwrap()
            .get(vid)
            .unwrap()
            .auth
        {
            Auth::Token { secret } => secret,
            _ => panic!("token"),
        };
        let none = TokenMovesDto {
            moved: vec![],
            choose: vec![],
        };
        assert_eq!(s.token_moves().unwrap(), none, "already named at create");
        // As before this build: only this computer knew which secret it was.
        s.with(|u| Ok(u.vaults.personal_mut().set_token_of(&vid, None)?))
            .unwrap();
        let m = s.token_moves().unwrap();
        assert_eq!(m.moved, vec!["T".to_string()]);
        assert_eq!(s.token_moves().unwrap(), none, "once");
        let new_secret = |s: &AppState, value: &str| {
            let value = value.to_owned();
            s.with(|u| {
                let r = [u.keys.device_recipient(), u.keys.recovery_recipient()];
                Ok(u.vaults.personal_mut().put_secret(value.into(), &r)?.0)
            })
            .unwrap()
        };
        // Another device named its own at the same time.
        let theirs = new_secret(&s, "home-pc");
        s.with(|u| Ok(u.vaults.personal_mut().add_token_of(&vid, &theirs)?))
            .unwrap();
        let m = s.token_moves().unwrap();
        assert_eq!(m.choose.len(), 1, "{m:?}");
        assert_eq!(m.choose[0].this_computer, Some(own.to_string()));
        assert_eq!(
            m.choose[0].tokens,
            vec![own.to_string(), theirs.to_string()]
        );
        let json = serde_json::to_string(&m).unwrap();
        assert!(
            !json.contains("this-device") && !json.contains("home-pc"),
            "{json}"
        );
        s.choose_token(v.id.clone(), theirs.to_string()).unwrap();
        let reg = Registry::load(&s.paths.registry).unwrap();
        assert_eq!(reg.get(vid).unwrap().auth, Auth::Token { secret: theirs });
        assert!(s
            .with(|u| Ok(u.vaults.personal().get_secret(own, &u.keys).is_err()))
            .unwrap());
        assert_eq!(s.token_moves().unwrap(), none);
        // Review 2026-12-07: another device names a third while this computer's copy still works:
        // the person chooses, nothing is deleted or swapped in.
        let third = new_secret(&s, "work-laptop");
        s.with(|u| Ok(u.vaults.personal_mut().set_token_of(&vid, Some(&third))?))
            .unwrap();
        let m = s.token_moves().unwrap();
        assert_eq!(m.choose.len(), 1, "{m:?}");
        assert_eq!(
            m.choose[0].tokens,
            vec![theirs.to_string(), third.to_string()]
        );
        let reg = Registry::load(&s.paths.registry).unwrap();
        assert_eq!(reg.get(vid).unwrap().auth, Auth::Token { secret: theirs });
        // This computer's own copy is a choice too, named or not.
        s.choose_token(v.id.clone(), theirs.to_string()).unwrap();
        assert!(s
            .with(|u| Ok(u.vaults.personal().get_secret(third, &u.keys).is_err()))
            .unwrap());
        // Once this computer's copy is gone (deleted where the person chose), the named one takes over,
        // and only once it opens here.
        let fourth = new_secret(&s, "home-pc");
        let unopenable = EntityId::new();
        s.with(|u| {
            let p = u.vaults.personal_mut();
            p.set_token_of(&vid, Some(&unopenable))?;
            p.delete_secret(theirs)?;
            Ok(())
        })
        .unwrap();
        assert_eq!(s.token_moves().unwrap(), none);
        let reg = Registry::load(&s.paths.registry).unwrap();
        assert_eq!(
            reg.get(vid).unwrap().auth,
            Auth::Token { secret: theirs },
            "waits until it opens"
        );
        s.with(|u| Ok(u.vaults.personal_mut().set_token_of(&vid, Some(&fourth))?))
            .unwrap();
        assert_eq!(s.token_moves().unwrap(), none);
        let reg = Registry::load(&s.paths.registry).unwrap();
        assert_eq!(reg.get(vid).unwrap().auth, Auth::Token { secret: fourth });
        assert!(s
            .choose_token(v.id.clone(), EntityId::new().to_string())
            .is_err());
    }

    /// Review 2026-12-07: a note that a revoked device could open a token ends only with that token.
    /// X and Y both pending, the note on X: replacing on the computer that signs in with Y keeps X's
    /// note (X is still named and may yet be chosen); replacing on a computer that signs in without
    /// a token keeps it too; it ends once X itself is replaced.
    #[tokio::test]
    async fn a_replace_ends_only_the_note_on_the_token_it_replaced() {
        let (_r, url) = bare();
        let (_d, s) = app().await;
        let mut f = form(&url);
        f.auth = AuthDto::Token;
        f.token = Some("y-value".into());
        let v = s.create_team_vault(emitter(), "T".into(), f).await.unwrap();
        let vid = parse_id(&v.id).unwrap();
        let notes = |s: &AppState| {
            s.list_vaults()
                .unwrap()
                .into_iter()
                .find(|d| d.id == v.id)
                .unwrap()
                .token_readable_by
        };
        let settings = |auth: AuthDto, token: Option<&str>| VaultSettingsForm {
            name: "T".into(),
            auth,
            token: token.map(str::to_owned),
            ca_pem: None,
            paused: false,
        };
        // Another device's X is pending beside this computer's Y; old-laptop could open X.
        let x = s
            .with(|u| {
                let r = [u.keys.device_recipient(), u.keys.recovery_recipient()];
                let p = u.vaults.personal_mut();
                let (x, _) = p.put_secret("x-value".to_string().into(), &r)?;
                p.add_token_of(&vid, &x)?;
                p.put_token_note(&vid, &x, &EntityId::new(), "old-laptop")?;
                Ok(x)
            })
            .unwrap();
        assert_eq!(notes(&s), ["old-laptop"]);
        s.put_vault_settings(v.id.clone(), settings(AuthDto::Token, Some("y-new")))
            .unwrap();
        assert_eq!(notes(&s), ["old-laptop"], "X is still named");
        // This computer signs in without a token now; a new one typed here still leaves X named.
        s.put_vault_settings(v.id.clone(), settings(AuthDto::Agent, None))
            .unwrap();
        s.put_vault_settings(v.id.clone(), settings(AuthDto::Token, Some("z-new")))
            .unwrap();
        assert_eq!(notes(&s), ["old-laptop"], "a non-token computer's replace");
        assert!(s
            .with(|u| Ok(u.vaults.personal().tokens_of(&vid)?.contains(&x)))
            .unwrap());
        // X itself is replaced (here, the person keeps another): the note ends, its file too.
        let keep = s
            .with(|u| Ok(u.vaults.personal().tokens_of(&vid)?))
            .unwrap()
            .into_iter()
            .find(|t| *t != x)
            .unwrap();
        s.choose_token(v.id.clone(), keep.to_string()).unwrap();
        assert!(notes(&s).is_empty());
        let dir = s.paths.vault.join(hopkeel_core::vault::TOKEN_NOTE_DIR);
        assert!(walk(&dir).is_empty(), "no note file left: {:?}", walk(&dir));
    }

    /// Files under `dir`, recursively (empty when it is missing).
    fn walk(dir: &std::path::Path) -> Vec<std::path::PathBuf> {
        let mut out = vec![];
        for e in std::fs::read_dir(dir).into_iter().flatten().flatten() {
            if e.path().is_dir() {
                out.extend(walk(&e.path()));
            } else {
                out.push(e.path());
            }
        }
        out
    }

    /// Owner ruling S(c): the token the personal vault names for a team vault is the one every
    /// device signs in with, ahead of this computer's own copy; a new token moves the name, and
    /// removing the vault takes both away.
    #[tokio::test]
    async fn the_named_token_is_the_one_every_device_signs_in_with() {
        let (_r, url) = bare();
        let (_d, s) = app().await;
        let mut f = form(&url);
        f.auth = AuthDto::Token;
        f.token = Some("this-device".into());
        let v = s.create_team_vault(emitter(), "T".into(), f).await.unwrap();
        let vid = parse_id(&v.id).unwrap();
        async fn token(s: &Arc<AppState>, vid: EntityId) -> String {
            let e = Registry::load(&s.paths.registry)
                .unwrap()
                .get(vid)
                .cloned()
                .unwrap();
            match s.signin_of(&e).await.unwrap() {
                Signin::Token(t) => secrecy::ExposeSecret::expose_secret(&t).to_owned(),
                _ => panic!("token sign-in"),
            }
        }
        // Another device of this person named its own token.
        let other = s
            .with(|u| {
                let recipients = [u.keys.device_recipient(), u.keys.recovery_recipient()];
                let p = u.vaults.personal_mut();
                let (t, _) = p.put_secret("other-device".to_string().into(), &recipients)?;
                p.set_token_of(&vid, Some(&t))?;
                Ok(t)
            })
            .unwrap();
        // Review 2026-12-07: this computer's working copy signs in until the person chooses, so a
        // shared token the server rejects never strands it.
        assert_eq!(token(&s, vid).await, "this-device");
        // A new token here replaces this computer's name only: another device's pending one stays.
        s.put_vault_settings(
            v.id.clone(),
            VaultSettingsForm {
                name: "T".into(),
                auth: AuthDto::Token,
                token: Some("replaced".into()),
                ca_pem: None,
                paused: false,
            },
        )
        .unwrap();
        assert_eq!(token(&s, vid).await, "replaced");
        let names = s
            .with(|u| Ok(u.vaults.personal().tokens_of(&vid)?))
            .unwrap();
        assert_eq!(
            names.len(),
            2,
            "the other device's token is still named: {names:?}"
        );
        assert!(names.contains(&other));
        s.choose_token(
            v.id.clone(),
            names.iter().find(|n| **n != other).unwrap().to_string(),
        )
        .unwrap();
        // Another device adding the listed vault types nothing: the named token signs it in (here
        // it gets as far as finding the vault already on this computer).
        let named = s
            .with(|u| {
                Ok(named_token(u, &url)
                    .map(|t| secrecy::ExposeSecret::expose_secret(&t).to_owned()))
            })
            .unwrap();
        assert_eq!(named.as_deref(), Some("replaced"));
        let mut f = form(&url);
        f.auth = AuthDto::Token;
        let e = s.add_team_vault(emitter(), f).await.unwrap_err();
        assert_eq!(e.kind, "Conflict", "{e:?}");
        let (_r2, other_url) = bare();
        let mut f = form(&other_url);
        f.auth = AuthDto::Token;
        let e = s.add_team_vault(emitter(), f).await.unwrap_err();
        assert_eq!(
            e.message, "enter the access token",
            "an unlisted vault still asks"
        );
        // Removing it from this computer leaves it on the person's other devices: the team-list line
        // and the named token stay.
        s.remove_vault(v.id.clone()).unwrap();
        let (named, listed) = s
            .with(|u| {
                let p = u.vaults.personal();
                Ok((
                    p.token_of(&vid)?,
                    p.team_list()?.iter().any(|l| l.id == vid),
                ))
            })
            .unwrap();
        assert!(
            named.is_some(),
            "the token other devices sign in with stays"
        );
        assert!(listed, "the vault stays listed for the other devices");
    }

    /// A trusted remote whose tree names a vault already on this computer (or another vault than
    /// the one trusted) is refused before anything is written; the existing vault is untouched.
    #[tokio::test]
    async fn register_refuses_a_tree_naming_an_existing_or_other_vault() {
        let (_r, url) = bare();
        let (_d, s) = app().await;
        let a = s
            .create_team_vault(emitter(), "A".into(), form(&url))
            .await
            .unwrap();
        let aid = parse_id(&a.id).unwrap();
        // A second copy of A, as a hostile remote at another URL would deliver it.
        let keys = s.with(|u| Ok(u.keys.clone())).unwrap();
        let copy = s.paths.teams.join(format!("pending-{}", EntityId::new()));
        let r = engine::remote(
            TransportCtx {
                url: RemoteUrl::parse(&url).unwrap(),
                ssh: None,
                https: None,
                rt: tokio::runtime::Handle::current(),
            },
            None,
        );
        let (copy2, keys2) = (copy.clone(), keys.clone());
        let trust = tokio::task::spawn_blocking(move || {
            let mut c = engine::clone_remote(&*r, &copy2, Some(&keys2.public_key())).unwrap();
            let mut trust = TrustState::new(c.vault);
            trust.admins = c.first_use.admins.iter().map(|a| a.2.clone()).collect();
            let _ = engine::checkout_trusted(&mut *c.store, &mut trust, true).unwrap();
            trust
        })
        .await
        .unwrap();
        let reg = std::fs::read_to_string(&s.paths.registry).unwrap();
        let list = s.with(|u| Ok(u.vaults.personal().team_list()?)).unwrap();
        let before = commits(&s);
        let e = s
            .register_team(
                trust.clone(),
                &copy,
                "https://evil.example.com/a.git",
                &Signin::CredentialHelper,
                None,
                None,
            )
            .unwrap_err();
        assert_eq!(e.kind, "Conflict", "{e:?}");
        // Trust for another vault than the tree names.
        let mut other = trust;
        other.vault = EntityId::new();
        let e = s
            .register_team(other, &copy, "x", &Signin::Agent, None, None)
            .unwrap_err();
        assert_eq!(e.kind, "Conflict", "{e:?}");
        assert_eq!(std::fs::read_to_string(&s.paths.registry).unwrap(), reg);
        assert_eq!(
            s.with(|u| Ok(u.vaults.personal().team_list()?)).unwrap(),
            list
        );
        assert_eq!(commits(&s), before);
        assert!(s.vault_overview(aid.to_string()).is_ok());
    }

    /// A setup for a vault that is already here (a race between two adds) is refused before the
    /// trust state is written: the existing vault's trust file and clone are untouched.
    #[tokio::test]
    async fn trusting_a_setup_for_an_existing_vault_leaves_its_trust_alone() {
        let (_r, url) = bare();
        let (_d, s) = app().await;
        let a = s
            .create_team_vault(emitter(), "A".into(), form(&url))
            .await
            .unwrap();
        let aid = parse_id(&a.id).unwrap();
        let trust_file = s.paths.trust.join(format!("{aid}.toml"));
        let before = std::fs::read(&trust_file).unwrap();
        let keys = s.with(|u| Ok(u.keys.clone())).unwrap();
        let dir = s.paths.teams.join(format!("pending-{}", EntityId::new()));
        let r = engine::remote(
            TransportCtx {
                url: RemoteUrl::parse(&url).unwrap(),
                ssh: None,
                https: None,
                rt: tokio::runtime::Handle::current(),
            },
            None,
        );
        let dir2 = dir.clone();
        let c = tokio::task::spawn_blocking(move || {
            engine::clone_remote(&*r, &dir2, Some(&keys.public_key())).unwrap()
        })
        .await
        .unwrap();
        let dto = first_use_dto(
            c.vault,
            "A",
            "h",
            &c.first_use,
            (0, 0, 0),
            AdminRecord::Unrecorded,
        );
        guard(&s.setups).insert(
            aid,
            Setup {
                dir: dir.clone(),
                store: c.store,
                first_use: c.first_use,
                url: url.clone(),
                signin: Signin::Agent,
                ca_pem: None,
                dto,
                helper: ApprovedSlot::default(),
            },
        );
        let e = s.trust_first_use(a.id.clone()).unwrap_err();
        assert_eq!(e.kind, "Conflict", "{e:?}");
        assert_eq!(std::fs::read(&trust_file).unwrap(), before);
        assert!(s.paths.teams.join(&a.id).exists());
        assert!(!dir.exists(), "the refused clone is dropped");
        assert!(s.vault_overview(a.id).is_ok());
    }

    #[tokio::test]
    async fn an_unregistered_clone_left_by_a_crash_is_swept_at_unlock() {
        let (_r, url) = bare();
        let (_d, s) = app().await;
        let team = s
            .create_team_vault(emitter(), "T".into(), form(&url))
            .await
            .unwrap();
        let kept = s.paths.teams.join(&team.id);
        let orphan = s.paths.teams.join(EntityId::new().to_string());
        std::fs::create_dir_all(orphan.join("x")).unwrap();
        // No registry file at all: nothing is swept (a lost registry must not cost the clones).
        let reg = std::fs::read(&s.paths.registry).unwrap();
        std::fs::remove_file(&s.paths.registry).unwrap();
        s.lock().await.unwrap();
        s.unlock("correct horse battery".into()).unwrap();
        assert!(kept.exists() && orphan.exists());
        // With the registry: only the orphan goes.
        std::fs::write(&s.paths.registry, reg).unwrap();
        s.lock().await.unwrap();
        s.unlock("correct horse battery".into()).unwrap();
        assert!(!orphan.exists());
        assert!(kept.exists());
        assert_eq!(s.list_vaults().unwrap().len(), 2);
        assert!(s.paths.vault.exists(), "the personal vault is never swept");
    }

    #[tokio::test]
    async fn add_team_vault_clones_and_waits_for_first_use() {
        let (_r, url) = bare();
        let (_d, a) = app().await;
        let team = a
            .create_team_vault(emitter(), "Platform team".into(), form(&url))
            .await
            .unwrap();
        a.save_host(host(&team.id, "db")).unwrap();
        let tid = parse_id(&team.id).unwrap();
        a.sync_vault(emitter(), tid, Op::SyncNow).await.unwrap();

        let (_d2, b) = app().await;
        let f = b.add_team_vault(emitter(), form(&url)).await.unwrap();
        assert_eq!(f.vault_id, team.id);
        assert_eq!(f.name, "Platform team");
        assert_eq!(f.steps.len(), STEPS as usize, "step N of 7 (M3-R17)");
        assert_eq!(f.steps[4].state, StepState::Current);
        // B is not a member yet: step 4 says so, and the vault will open read-only.
        assert!(f.me.is_none());
        assert_eq!(f.steps[3].state, StepState::Failed);
        assert_eq!(f.hosts, 1);
        // The admin key that signed the anchor is marked: A's device.
        let fp = a
            .with(|u| {
                Ok(u.keys
                    .public_key()
                    .fingerprint(ssh_key::HashAlg::Sha256)
                    .to_string())
            })
            .unwrap();
        assert!(f
            .admins
            .iter()
            .any(|x| x.fingerprint == fp && x.signed_anchor));
        assert_eq!(b.first_use(team.id.clone()).unwrap().vault_id, team.id);

        // Nothing listed before trust.
        assert_eq!(b.list_vaults().unwrap().len(), 1);
        assert!(b.list_hosts().unwrap().is_empty());
        assert!(!b.paths.registry.exists());

        let v = b.trust_first_use(team.id.clone()).unwrap();
        assert!(v.read_only, "not a member at the trusted head");
        assert_eq!(v.role, VaultRole::Member);
        assert_eq!(b.list_vaults().unwrap().len(), 2);
        assert_eq!(b.list_hosts().unwrap().len(), 1);
        assert_eq!(pending_dirs(&b), 0);
        assert!(b.first_use(team.id.clone()).is_err(), "the setup is gone");

        // It reopens at unlock from the registry, still read-only.
        b.lock().await.unwrap();
        b.unlock("correct horse battery".into()).unwrap();
        let listed = b.list_vaults().unwrap();
        assert_eq!(listed.len(), 2);
        assert!(listed[1].read_only);
        assert_eq!(b.list_hosts().unwrap().len(), 1);
    }

    #[tokio::test]
    async fn nothing_listed_before_trust_and_cancel_leaves_nothing() {
        let (_r, url) = bare();
        let (_d, a) = app().await;
        let team = a
            .create_team_vault(emitter(), "T".into(), form(&url))
            .await
            .unwrap();
        a.save_host(host(&team.id, "db")).unwrap();
        a.sync_vault(emitter(), parse_id(&team.id).unwrap(), Op::SyncNow)
            .await
            .unwrap();
        let (_d2, b) = app().await;
        let before = commits(&b);
        b.add_team_vault(emitter(), form(&url)).await.unwrap();
        assert_eq!(pending_dirs(&b), 1);
        assert!(b.list_hosts().unwrap().is_empty());
        assert!(b.vault_overview(team.id.clone()).is_err());
        b.cancel_vault_setup(team.id.clone()).unwrap();
        assert_eq!(pending_dirs(&b), 0);
        assert_eq!(b.list_vaults().unwrap().len(), 1);
        assert_eq!(commits(&b), before);
        // A lock drops a waiting setup too.
        b.add_team_vault(emitter(), form(&url)).await.unwrap();
        b.lock().await.unwrap();
        assert_eq!(pending_dirs(&b), 0);
    }

    #[tokio::test]
    async fn failed_clone_saves_nothing() {
        let (_d, s) = app().await;
        let before = commits(&s);
        let gone = s.paths.root.join("no-such-remote.git");
        let e = s
            .add_team_vault(emitter(), form(&gone.display().to_string()))
            .await
            .unwrap_err();
        assert_ne!(e.kind, "Internal", "{e:?}");
        assert_eq!(pending_dirs(&s), 0);
        assert!(!s.paths.registry.exists());
        assert_eq!(commits(&s), before);
        assert_eq!(s.list_vaults().unwrap().len(), 1);
        // An https remote cannot sign in with the agent, an ssh one not with a token.
        let mut f = form("https://git.example.com/team.git");
        f.token = Some("t".into());
        assert_eq!(
            s.add_team_vault(emitter(), f).await.unwrap_err().kind,
            "InvalidInput"
        );
        let mut f = form("git@git.example.com:team.git");
        f.auth = AuthDto::Token;
        f.token = Some("t".into());
        assert_eq!(
            s.add_team_vault(emitter(), f).await.unwrap_err().kind,
            "InvalidInput"
        );
    }

    #[tokio::test]
    async fn the_account_is_kept_per_device_and_dropped_when_the_server_cant_say() {
        let (_r, url) = bare();
        let (_d, s) = app().await;
        let team = s
            .create_team_vault(emitter(), "T".into(), form(&url))
            .await
            .unwrap();
        let id = parse_id(&team.id).unwrap();
        VaultPrefs::update(&s.paths.registry, id, |p| {
            p.account = Some("priya-ops".into())
        })
        .unwrap();
        let listed = s.list_vaults().unwrap();
        let t = listed.iter().find(|v| v.id == team.id).unwrap();
        assert_eq!(t.account.as_deref(), Some("priya-ops"));
        assert_eq!(t.sign_in, Some(AuthDto::Agent));
        assert_eq!(
            s.vault_settings(team.id.clone())
                .unwrap()
                .account
                .as_deref(),
            Some("priya-ops")
        );
        let before = std::fs::read_to_string(&s.paths.registry).unwrap();
        // Not a token over https: nothing is asked, and the server decides.
        s.learn_account(id).await;
        assert_eq!(s.vault_settings(team.id.clone()).unwrap().account, None);
        assert_eq!(
            std::fs::read_to_string(&s.paths.registry).unwrap(),
            before,
            "vaults.toml stays what older builds read"
        );
    }

    /// A local who-am-I server (the fixture CA's `localhost`): `login` for any request with an
    /// `Authorization` header, else 401. Requests are counted. It closes each connection after its
    /// reply, so it says so: a reused, closed connection would read as the network failing.
    fn whoami_server(login: Option<&'static str>) -> (String, std::sync::mpsc::Receiver<String>) {
        let (port, rx) = hopkeel_core::testing::serve(
            move |req| match login {
                Some(l) if req.to_ascii_lowercase().contains("authorization:") => {
                    let b = format!(r#"{{"login":"{l}"}}"#);
                    format!(
                        "HTTP/1.1 200 OK\r\nConnection: close\r\nContent-Length: {}\r\n\r\n{b}",
                        b.len()
                    )
                    .into_bytes()
                }
                _ => b"HTTP/1.1 401 Unauthorized\r\nConnection: close\r\nContent-Length: 0\r\n\r\n"
                    .to_vec(),
            },
            false,
        );
        (format!("https://localhost:{port}/team/vault.git"), rx)
    }

    /// Points team vault `id` at `url` with the fixture CA and `auth`, as if added that way.
    fn repoint(s: &AppState, id: EntityId, url: &str, auth: Option<Auth>) {
        let mut reg = Registry::load(&s.paths.registry).unwrap();
        let e = reg.get_mut(id).unwrap();
        e.url = url.to_owned();
        e.ca_pem = Some(hopkeel_core::testing::ca_pem());
        if let Some(a) = auth {
            e.auth = a;
        }
        reg.save(&s.paths.registry).unwrap();
    }

    /// Every file under `root`, read as bytes and lossily as text.
    fn all_files(root: &std::path::Path) -> Vec<(PathBuf, String)> {
        let mut out = vec![];
        let mut dirs = vec![root.to_path_buf()];
        while let Some(d) = dirs.pop() {
            for e in std::fs::read_dir(&d).unwrap().flatten() {
                let p = e.path();
                if p.is_dir() {
                    dirs.push(p);
                } else if let Ok(b) = std::fs::read(&p) {
                    out.push((p, String::from_utf8_lossy(&b).into_owned()));
                }
            }
        }
        out
    }

    /// R02: what git's credential helper gave is asked about once, after a sync the person
    /// started, and the account is kept; the helper's secret is in no file and no DTO.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_helper_sign_in_learns_its_account_once_and_keeps_no_secret() {
        const SECRET: &str = "helper-s3cret-pass";
        let (_r, bare_url) = bare();
        let (d, s) = app().await;
        let team = s
            .create_team_vault(emitter(), "T".into(), form(&bare_url))
            .await
            .unwrap();
        let id = parse_id(&team.id).unwrap();
        let (url, rx) = whoami_server(Some("priya"));
        repoint(&s, id, &url, Some(Auth::CredentialHelper));
        // Nothing from the helper yet: nothing asked.
        s.learn_helper_account(id).await;
        assert_eq!(rx.try_iter().count(), 0);
        s.helper_slot(id)
            .lock()
            .unwrap()
            .replace(("priya".into(), SECRET.into()));
        s.learn_helper_account(id).await;
        assert!(rx.try_iter().count() >= 1);
        let t = s
            .list_vaults()
            .unwrap()
            .into_iter()
            .find(|v| v.id == team.id)
            .unwrap();
        assert_eq!(t.account.as_deref(), Some("priya"));
        assert_eq!(t.sign_in, Some(AuthDto::CredentialHelper));
        let settings = s.vault_settings(team.id.clone()).unwrap();
        assert_eq!(settings.account.as_deref(), Some("priya"));
        // Asked once: the next sync doesn't ask again.
        s.learn_helper_account(id).await;
        assert_eq!(rx.try_iter().count(), 0);
        let dtos = [
            serde_json::to_string(&s.list_vaults().unwrap()).unwrap(),
            serde_json::to_string(&settings).unwrap(),
        ];
        for o in dtos {
            assert!(!o.contains(SECRET));
        }
        let files = all_files(d.path());
        assert!(
            files.iter().any(|(_, t)| t.contains("account = \"priya\"")),
            "the scan reads vault-prefs"
        );
        for (p, text) in files {
            assert!(!text.contains(SECRET), "{}", p.display());
        }
        // Locked again (the helper's secret gone), a settings save that keeps the sign-in keeps
        // the account without asking; another sign-in asks again.
        s.helper_slot(id).lock().unwrap().take();
        let form = |auth: AuthDto, token: Option<&str>| VaultSettingsForm {
            name: "T2".into(),
            auth,
            token: token.map(Into::into),
            ca_pem: Some(hopkeel_core::testing::ca_pem()),
            paused: false,
        };
        s.save_vault_settings(team.id.clone(), form(AuthDto::CredentialHelper, None))
            .await
            .unwrap();
        let account = || s.vault_settings(team.id.clone()).unwrap().account;
        assert_eq!(account().as_deref(), Some("priya"));
        assert_eq!(rx.try_iter().count(), 0);
        s.save_vault_settings(team.id.clone(), form(AuthDto::Token, Some("tok")))
            .await
            .unwrap();
        assert!(rx.try_iter().count() >= 1, "a new sign-in is asked");
    }

    /// R02: on unlock, a token vault never asked about is asked once, whatever the server says;
    /// a server that doesn't name it isn't asked again on the next unlock.
    #[tokio::test(flavor = "multi_thread")]
    async fn unlock_backfills_a_token_vaults_account_once() {
        let (_r, bare_url) = bare();
        let (_d, s) = app().await;
        let team = s
            .create_team_vault(emitter(), "T".into(), form(&bare_url))
            .await
            .unwrap();
        let id = parse_id(&team.id).unwrap();
        s.put_vault_settings(
            team.id.clone(),
            VaultSettingsForm {
                name: "T".into(),
                auth: AuthDto::Token,
                token: Some("tok-value".into()),
                ca_pem: None,
                paused: false,
            },
        )
        .unwrap();
        // Offline (nothing listening): not a try, so the next unlock asks again.
        let port = std::net::TcpListener::bind("127.0.0.1:0")
            .unwrap()
            .local_addr()
            .unwrap()
            .port();
        repoint(&s, id, &format!("https://localhost:{port}/t/v.git"), None);
        s.backfill_accounts().await;
        let tried = |s: &AppState| VaultPrefs::load(&s.paths.registry).get(id).account_tried;
        assert_eq!(tried(&s), None, "offline leaves it untried");
        // A definite 401 from every endpoint is an answer: tried.
        let (silent, rx) = whoami_server(None);
        repoint(&s, id, &silent, None);
        s.backfill_accounts().await;
        assert!(rx.try_iter().count() >= 1, "asked once");
        assert!(tried(&s).is_some(), "a definite 401 marks it tried");
        assert_eq!(s.vault_settings(team.id.clone()).unwrap().account, None);
        s.backfill_accounts().await;
        assert_eq!(rx.try_iter().count(), 0, "never asked again for this token");
        // A new token is a new sign-in: asked when it is set.
        let (named, rx2) = whoami_server(Some("priya-ops"));
        repoint(&s, id, &named, None);
        s.put_vault_settings(
            team.id.clone(),
            VaultSettingsForm {
                name: "T".into(),
                auth: AuthDto::Token,
                token: Some("tok-value-2".into()),
                ca_pem: Some(hopkeel_core::testing::ca_pem()),
                paused: false,
            },
        )
        .unwrap();
        assert_eq!(s.learn_account(id).await.as_deref(), Some("priya-ops"));
        assert!(rx2.try_iter().count() >= 1);
        s.backfill_accounts().await;
        assert_eq!(
            rx2.try_iter().count(),
            0,
            "a named account isn't asked again"
        );
        let t = s
            .list_vaults()
            .unwrap()
            .into_iter()
            .find(|v| v.id == team.id)
            .unwrap();
        assert_eq!(t.account.as_deref(), Some("priya-ops"));
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn token_never_crosses_back() {
        let (_r, url) = bare();
        let (_d, s) = app().await;
        let team = s
            .create_team_vault(emitter(), "T".into(), form(&url))
            .await
            .unwrap();
        const TOKEN: &str = "glpat-s3cret-token-value";
        s.put_vault_settings(
            team.id.clone(),
            VaultSettingsForm {
                name: "T".into(),
                auth: AuthDto::Token,
                token: Some(TOKEN.into()),
                ca_pem: None,
                paused: false,
            },
        )
        .unwrap();
        let reg = Registry::load(&s.paths.registry).unwrap();
        let Auth::Token { secret } = reg.vaults[0].auth else {
            panic!("token sign-in saved");
        };
        let opened = s
            .with(|u| Ok(u.vaults.personal().get_secret(secret, &u.keys)?))
            .unwrap();
        assert_eq!(secrecy::ExposeSecret::expose_secret(&opened), TOKEN);
        let settings = s.vault_settings(team.id.clone()).unwrap();
        assert_eq!(settings.auth, AuthDto::Token);
        let out = [
            serde_json::to_string(&settings).unwrap(),
            serde_json::to_string(&s.list_vaults().unwrap()).unwrap(),
            serde_json::to_string(&s.vault_overview(team.id.clone()).unwrap()).unwrap(),
            std::fs::read_to_string(&s.paths.registry).unwrap(),
            std::fs::read_to_string(s.paths.vault.join(hopkeel_core::vault::TEAM_LIST_FILE))
                .unwrap(),
        ];
        for o in out {
            assert!(!o.contains(TOKEN), "{o}");
        }
        // Saving again without a token keeps the sealed one.
        s.put_vault_settings(
            team.id.clone(),
            VaultSettingsForm {
                name: "T".into(),
                auth: AuthDto::Token,
                token: None,
                ca_pem: None,
                paused: true,
            },
        )
        .unwrap();
        let reg = Registry::load(&s.paths.registry).unwrap();
        assert_eq!(reg.vaults[0].auth, Auth::Token { secret });
        assert!(reg.vaults[0].paused);
        // A new token replaces the sealed one, which is deleted.
        s.put_vault_settings(
            team.id.clone(),
            VaultSettingsForm {
                name: "T".into(),
                auth: AuthDto::Token,
                token: Some("second-token".into()),
                ca_pem: None,
                paused: true,
            },
        )
        .unwrap();
        let reg = Registry::load(&s.paths.registry).unwrap();
        let Auth::Token { secret: second } = reg.vaults[0].auth else {
            panic!("still token sign-in");
        };
        assert_ne!(second, secret);
        assert!(s
            .with(|u| Ok(u.vaults.personal().get_secret(secret, &u.keys).is_err()))
            .unwrap());
        let secret = second;
        // Removing the vault deletes its local files, never the remote; the token stays for the
        // person's other devices, which still list it.
        s.remove_vault(team.id.clone()).unwrap();
        assert!(s
            .with(|u| Ok(u.vaults.personal().get_secret(secret, &u.keys).is_ok()))
            .unwrap());
        assert_eq!(s.list_vaults().unwrap().len(), 1);
        assert!(Registry::load(&s.paths.registry).unwrap().vaults.is_empty());
        assert!(!s.paths.teams.join(&team.id).exists());
        assert!(!s.paths.trust.join(format!("{}.toml", team.id)).exists());
        assert_eq!(
            s.with(|u| Ok(u.vaults.personal().team_list()?))
                .unwrap()
                .len(),
            1,
            "still listed for the person's other devices"
        );
        assert!(std::path::Path::new(&url).join("HEAD").exists());
        let pid = pv(&s);
        assert_eq!(s.remove_vault(pid).unwrap_err().kind, "InvalidInput");
    }

    #[tokio::test]
    async fn folder_writes_go_to_the_named_vault_and_renames_need_an_admin() {
        let (_r, url) = bare();
        let (_d, s) = app().await;
        let team = s
            .create_team_vault(emitter(), "T".into(), form(&url))
            .await
            .unwrap();
        let mut h = host(&team.id, "db");
        h.folder = vec!["prod".into()];
        s.save_host(h).unwrap();
        s.rename_folder(team.id.clone(), vec!["prod".into()], "live".into())
            .unwrap();
        let tid = parse_id(&team.id).unwrap();
        s.with(|u| {
            let v = u.vaults.vault(tid)?;
            assert!(v.hosts().all(|(f, _)| f.segments() == ["live".to_string()]));
            Ok(())
        })
        .unwrap();
        // The personal vault has no such folder.
        assert!(s
            .rename_folder(pv(&s), vec!["live".into()], "x".into())
            .is_err());
        // An admin renames the vault as a signed change; settings reflect it.
        s.put_vault_settings(
            team.id.clone(),
            VaultSettingsForm {
                name: "Platform".into(),
                auth: AuthDto::Agent,
                token: None,
                ca_pem: None,
                paused: false,
            },
        )
        .unwrap();
        let st = s.vault_settings(team.id.clone()).unwrap();
        assert_eq!(st.name, "Platform");
        assert!(st.can_rename);
        let o = s.vault_overview(team.id.clone()).unwrap();
        assert_eq!((o.hosts, o.folders), (1, 1));
        assert_eq!(
            o.unsynced, 3,
            "host, folder rename, vault rename: not pushed yet"
        );
        assert!(o.trusted_head.is_some());
        assert_eq!(o.members.len(), 1);
    }

    /// ssh remotes dial through the app's route code: the unknown git host key goes through the
    /// UI prompt (answered here), is pinned in the personal vault, and the identity signs in.
    /// The fixture remote is shared with it_sync, so its contents vary: add is used because it never
    /// writes to the remote. Whatever the remote holds, the dial must get past the host key and sign in.
    #[tokio::test(flavor = "multi_thread")]
    async fn ssh_remote_dials_through_the_route_with_the_ui_host_key_prompt() {
        use crate::commands::session::tests::{live, AutoAnswer};
        if !live() {
            return;
        }
        let (_d, s) = app().await;
        let key = s
            .import_key(
                "git".into(),
                None,
                Some(
                    concat!(
                        env!("CARGO_MANIFEST_DIR"),
                        "/../tests/fixtures/sshd/keys/id_ed25519"
                    )
                    .into(),
                ),
                None,
                pv(&s),
            )
            .unwrap();
        let ident = s
            .save_identity(crate::commands::hosts::IdentityForm {
                vault_id: Some(pv(&s)),
                id: None,
                label: "git".into(),
                username: "git".into(),
                auth_type: crate::commands::hosts::AuthType::Key,
                password: None,
                key_id: Some(key.id),
            })
            .unwrap();
        let auto = Arc::new(AutoAnswer {
            pending: s.prompts.clone(),
            host_key_prompts: Default::default(),
        });
        let before = commits(&s);
        let r = s
            .add_team_vault(
                auto.clone(),
                AddVaultForm {
                    url: "ssh://git@127.0.0.1:2201/home/git/vault.git".into(),
                    auth: AuthDto::Identity(ident),
                    ca_pem: None,
                    token: None,
                },
            )
            .await;
        match r {
            // A team vault some earlier run left there: drop the setup.
            Ok(f) => s.cancel_vault_setup(f.vault_id).unwrap(),
            // An empty remote, or history that is not a vault: refused after the clone.
            Err(e) => assert!(
                matches!(e.kind.as_str(), "NotFound" | "Parse" | "InvalidInput"),
                "the dial and sign-in must succeed: {e:?}"
            ),
        }
        assert_eq!(
            auto.host_key_prompts
                .load(std::sync::atomic::Ordering::SeqCst),
            1
        );
        // The accepted key is pinned in the personal vault (one commit), nothing else written.
        let pins = s
            .with(|u| {
                Ok(u.vaults
                    .personal()
                    .known_hosts()
                    .map(|k| (k.host.clone(), k.port))
                    .collect::<Vec<_>>())
            })
            .unwrap();
        assert_eq!(pins, vec![("127.0.0.1".to_string(), 2201)]);
        assert_eq!(commits(&s), before + 1);
        assert_eq!(pending_dirs(&s), 0);
        assert_eq!(s.list_vaults().unwrap().len(), 1);
    }

    #[tokio::test]
    async fn a_synced_copy_of_a_personal_id_is_refused_and_lifted_on_delete() {
        let (_r, url) = bare();
        let (_d, s) = app().await;
        let team = s
            .create_team_vault(emitter(), "T".into(), form(&url))
            .await
            .unwrap();
        let tid = parse_id(&team.id).unwrap();
        // A personal host created after the team vault was added...
        let id = s.save_host(host(&pv(&s), "mine")).unwrap();
        let eid = parse_id(&id).unwrap();
        let mine = s
            .with(|u| Ok(u.vaults.personal().host(eid).cloned()))
            .unwrap()
            .unwrap();
        // ...and another copy of the team vault pushes a host with the same id.
        let keys = s.with(|u| Ok(u.keys.clone())).unwrap();
        let other = tempfile::tempdir().unwrap();
        let root = other.path().join("v");
        let r = engine::remote(
            TransportCtx {
                url: RemoteUrl::parse(&url).unwrap(),
                ssh: None,
                https: None,
                rt: tokio::runtime::Handle::current(),
            },
            None,
        );
        let (keys2, root2) = (keys.clone(), root.clone());
        tokio::task::spawn_blocking(move || {
            let mut c = engine::clone_remote(&*r, &root2, Some(&keys2.public_key())).unwrap();
            let mut trust = TrustState::new(c.vault);
            trust.admins = c.first_use.admins.iter().map(|a| a.2.clone()).collect();
            let _ = engine::checkout_trusted(&mut *c.store, &mut trust, true).unwrap();
            drop(c);
            let signer: Arc<dyn Signer + Send + Sync> = keys2.clone();
            let (mut v, _) =
                Vault::open_clone(&root2, Some(signer), trust.trusted_head.as_ref()).unwrap();
            v.put_host(
                &hopkeel_core::model::FolderPath::root(),
                hopkeel_core::model::Host {
                    label: "theirs".into(),
                    ..mine
                },
            )
            .unwrap();
            let o = engine::sync(&mut v, &*r, &mut trust, &*keys2, &root2.join("c")).unwrap();
            assert_eq!(o.pushed, 1, "{o:?}");
        })
        .await
        .unwrap();
        assert_eq!(
            s.sync_vault(emitter(), tid, Op::SyncNow)
                .await
                .unwrap()
                .state,
            SyncStateDto::UpToDate
        );
        s.with(|u| {
            assert_eq!(
                u.vaults.find_host(eid)?.unwrap().0,
                u.vaults.personal().id()
            );
            assert!(u
                .vaults
                .vault(tid)?
                .load_errors()
                .iter()
                .any(|e| e.reason.starts_with("theirs: id already used by")));
            Ok(())
        })
        .unwrap();
        assert_eq!(s.get_host(id.clone()).unwrap().label, "mine");
        s.delete_host(id).unwrap();
        s.with(|u| {
            assert_eq!(u.vaults.find_host(eid)?.unwrap().0, tid);
            Ok(())
        })
        .unwrap();
    }

    fn git_out(dir: &str, args: &[&str]) -> String {
        // A fixed identity: `commit-tree` needs one, and CI runners have no git config.
        let out = std::process::Command::new("git")
            .arg("--git-dir")
            .arg(dir)
            .args(args)
            .envs([
                ("GIT_AUTHOR_NAME", "test"),
                ("GIT_AUTHOR_EMAIL", "test@example.invalid"),
                ("GIT_COMMITTER_NAME", "test"),
                ("GIT_COMMITTER_EMAIL", "test@example.invalid"),
            ])
            .output()
            .unwrap();
        assert!(out.status.success(), "{out:?}");
        String::from_utf8(out.stdout).unwrap().trim().to_owned()
    }

    fn personal_head(s: &AppState) -> String {
        s.with(|u| Ok(u.vaults.personal().store().unwrap().head()?.unwrap().0))
            .unwrap()
    }

    #[tokio::test]
    async fn personal_remote_refuses_non_empty_repo() {
        let (_r, url) = bare();
        let (_d, s) = app().await;
        s.create_team_vault(emitter(), "Platform team".into(), form(&url))
            .await
            .unwrap();
        let before = commits(&s);
        let mut f = form(&url);
        f.auth = AuthDto::Token;
        f.token = Some("never-saved".into());
        let e = s.set_personal_remote(emitter(), f).await.unwrap_err();
        assert_eq!(e.kind, "NotEmpty", "{e:?}");
        assert_eq!(e.message, "That address must be empty");
        // The foreign history it fetched to check is not kept as incoming.
        assert!(s
            .with(|u| Ok(u
                .vaults
                .personal()
                .store()
                .unwrap()
                .get_ref(hopkeel_core::sync::INCOMING)?))
            .unwrap()
            .is_none());
        let listed = s.list_vaults().unwrap();
        assert_eq!(listed[0].remote, None);
        assert_eq!(listed[0].state, SyncStateDto::LocalOnly);
        assert_eq!(commits(&s), before, "no token sealed");
        let pid = parse_id(&pv(&s)).unwrap();
        assert!(Registry::load(&s.paths.registry)
            .unwrap()
            .get(pid)
            .is_none());
        assert!(!s.paths.trust.join(format!("{pid}.toml")).exists());
    }

    /// A copy restored from before the remote was set relinks to it: the remote holds this
    /// vault's history plus newer changes of this person, which come in verified (owner,
    /// 2026-12-06, after restoring a backup).
    #[tokio::test(flavor = "multi_thread")]
    async fn personal_remote_relinks_a_repo_that_is_ahead() {
        let (_r, url) = bare();
        let (_d, s) = app().await;
        let pid = parse_id(&pv(&s)).unwrap();
        s.set_personal_remote(emitter(), form(&url)).await.unwrap();
        s.remove_personal_remote(true).unwrap();
        // Another copy of this vault signs a change and pushes it while this one is unlinked.
        let other = tempfile::tempdir().unwrap();
        let dir = other.path().join("c");
        let ok = std::process::Command::new("git")
            .args(["clone", "-q", &url])
            .arg(&dir)
            .status()
            .unwrap();
        assert!(ok.success());
        let keys = s.with(|u| Ok(u.keys.clone())).unwrap();
        let signer: Arc<dyn Signer + Send + Sync> = keys;
        Vault::open(&dir, Some(signer))
            .unwrap()
            .rename("Elsewhere")
            .unwrap();
        let ok = std::process::Command::new("git")
            .arg("-C")
            .arg(&dir)
            .args(["push", "-q", "origin", "HEAD:main"])
            .status()
            .unwrap();
        assert!(ok.success());
        s.set_personal_remote(emitter(), form(&url)).await.unwrap();
        assert_eq!(git_out(&url, &["rev-parse", "main"]), personal_head(&s));
        assert_eq!(
            s.with(|u| Ok(u.vaults.personal().name().to_owned()))
                .unwrap(),
            "Elsewhere"
        );
        let me = &s.list_vaults().unwrap()[0];
        assert_eq!(
            (me.remote.as_deref(), &me.state, me.read_only),
            (Some(url.as_str()), &SyncStateDto::UpToDate, false)
        );
        assert!(Registry::load(&s.paths.registry)
            .unwrap()
            .get(pid)
            .is_some());
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn first_push_sends_history_and_starts_sync() {
        use crate::sync_service::{round, Op};
        let (_r, url) = bare();
        let (_d, s) = app().await;
        s.save_host(host(&pv(&s), "db")).unwrap();
        let pid = parse_id(&pv(&s)).unwrap();
        s.set_personal_remote(emitter(), form(&url)).await.unwrap();
        // The whole history, anchor included, is on the remote.
        assert_eq!(git_out(&url, &["rev-parse", "main"]), personal_head(&s));
        let log = git_out(&url, &["log", "--format=%s", "main"]);
        assert!(log.contains("vault: anchor"), "{log}");
        assert_eq!(
            git_out(&url, &["rev-list", "--count", "main"]),
            commits(&s).to_string()
        );
        let me = &s.list_vaults().unwrap()[0];
        assert_eq!(
            (me.role, me.remote.as_deref(), &me.state, me.read_only),
            (
                VaultRole::Owner,
                Some(url.as_str()),
                &SyncStateDto::UpToDate,
                false
            )
        );
        // Recorded like a team vault, but its own team list is untouched.
        let e = Registry::load(&s.paths.registry).unwrap().get(pid).cloned();
        assert_eq!(e.map(|e| (e.url, e.auth)), Some((url.clone(), Auth::Agent)));
        assert!(s
            .with(|u| Ok(u.vaults.personal().team_list()?))
            .unwrap()
            .is_empty());
        // A second device-like clone verifies it from the anchor on.
        let ctx = s
            .transport(
                emitter(),
                &url,
                &Signin::Agent,
                None,
                true,
                &ApprovedSlot::default(),
            )
            .await
            .unwrap();
        let other = tempfile::tempdir().unwrap();
        let dir = other.path().join("clone");
        let (head, unverified) = tokio::task::spawn_blocking(move || {
            let c = engine::clone_remote(&*engine::remote(ctx, None), &dir, None).unwrap();
            assert_eq!(c.vault, pid);
            assert!(c.first_use.anchor_signer.is_some());
            let mut store = c.store;
            let mut trust = TrustState::new(pid);
            trust.admins = c.first_use.admins.iter().map(|a| a.2.clone()).collect();
            let out = engine::checkout_trusted(&mut *store, &mut trust, false).unwrap();
            (store.head().unwrap().unwrap().0, out.unverified.len())
        })
        .await
        .unwrap();
        assert_eq!((head, unverified), (personal_head(&s), 0));
        // From then on it syncs like any vault: a local change is noticed and pushed by a round.
        s.with(|u| Ok(u.vaults.take_changed())).unwrap();
        s.save_host(host(&pv(&s), "web")).unwrap();
        assert!(s
            .with(|u| Ok(u.vaults.take_changed()))
            .unwrap()
            .contains(&pid));
        let st = round(&s, emitter(), pid, Op::Background).await.unwrap();
        assert_eq!(st, SyncStateDto::UpToDate);
        assert_eq!(git_out(&url, &["rev-parse", "main"]), personal_head(&s));
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn remove_personal_remote_stops_sync_keeps_data() {
        use crate::sync_service::{round, Op};
        let (_r, url) = bare();
        let (_d, s) = app().await;
        let pid = parse_id(&pv(&s)).unwrap();
        const TOKEN: &str = "personal-remote-token";
        let mut f = form(&url);
        f.auth = AuthDto::Token;
        f.token = Some(TOKEN.into());
        s.set_personal_remote(emitter(), f).await.unwrap();
        let reg = Registry::load(&s.paths.registry).unwrap();
        let Some(Auth::Token { secret }) = reg.get(pid).map(|e| e.auth.clone()) else {
            panic!("token sealed");
        };
        assert!(!serde_json::to_string(&s.list_vaults().unwrap())
            .unwrap()
            .contains(TOKEN));
        assert!(!std::fs::read_to_string(&s.paths.registry)
            .unwrap()
            .contains(TOKEN));
        s.save_host(host(&pv(&s), "db")).unwrap();
        let pushed = git_out(&url, &["rev-parse", "main"]);
        assert_eq!(
            s.remove_personal_remote(false).unwrap_err().kind,
            "InvalidInput"
        );
        s.remove_personal_remote(true).unwrap();
        let me = &s.list_vaults().unwrap()[0];
        assert_eq!(
            (me.remote.as_ref(), &me.state),
            (None, &SyncStateDto::LocalOnly)
        );
        assert!(Registry::load(&s.paths.registry)
            .unwrap()
            .get(pid)
            .is_none());
        assert!(!s.paths.trust.join(format!("{pid}.toml")).exists());
        assert!(s
            .with(|u| Ok(u.vaults.personal().get_secret(secret, &u.keys).is_err()))
            .unwrap());
        // Local data kept; the repository untouched, and no more rounds reach it.
        assert!(s
            .with(|u| Ok(u.vaults.personal().hosts().any(|(_, h)| h.label == "db")))
            .unwrap());
        assert!(round(&s, emitter(), pid, Op::SyncNow).await.is_err());
        assert_eq!(git_out(&url, &["rev-parse", "main"]), pushed);
        assert!(!s
            .with(|u| Ok(u.vaults.take_changed()))
            .unwrap()
            .contains(&pid));
        assert_eq!(
            s.remove_personal_remote(true).unwrap_err().kind,
            "InvalidInput"
        );
        // The same repository again: it holds only this vault's own history, so it is taken back.
        s.set_personal_remote(emitter(), form(&url)).await.unwrap();
        assert_eq!(git_out(&url, &["rev-parse", "main"]), personal_head(&s));
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn personal_vault_never_turns_read_only_from_membership_after_remote() {
        use crate::sync_service::{round, Op};
        let (_r, url) = bare();
        let (_d, s) = app().await;
        let pid = parse_id(&pv(&s)).unwrap();
        s.set_personal_remote(emitter(), form(&url)).await.unwrap();
        // Reopened at unlock from the registry: still personal, never a team clone.
        s.lock().await.unwrap();
        s.unlock("correct horse battery".into()).unwrap();
        assert!(!history::open(&s.paths.vault).unwrap().is_team().unwrap());
        let st = round(&s, emitter(), pid, Op::Background).await.unwrap();
        assert_eq!(st, SyncStateDto::UpToDate);
        s.with(|u| {
            let o = u.vaults.get(pid).unwrap();
            assert!(!o.vault.is_team() && !o.vault.read_only());
            assert!(o.trust.is_some(), "it keeps syncing after unlock");
            Ok(())
        })
        .unwrap();
        assert!(!history::open(&s.paths.vault).unwrap().is_team().unwrap());
        assert!(!s.list_vaults().unwrap()[0].read_only);
        s.save_host(host(&pv(&s), "after")).unwrap();
        let st = round(&s, emitter(), pid, Op::SyncNow).await.unwrap();
        assert_eq!(st, SyncStateDto::UpToDate);
        assert_eq!(git_out(&url, &["rev-parse", "main"]), personal_head(&s));
    }

    /// Converted by Task 15r: a recovered device's personal vault is re-created (one genesis
    /// listing only it), so a remote set up after the recovery takes it like any new vault.
    /// (Recovery with a remote already set up, and its confirm, is `replace_remote_needs_confirm`.)
    #[tokio::test]
    async fn a_remote_after_recovery_needs_re_enrolment() {
        let (_r, url) = bare();
        let (_d, s, rk) = recoverable();
        s.lock().await.unwrap();
        s.recover(rk, "new passphrase!".into(), "laptop".into())
            .unwrap();
        s.set_personal_remote(emitter(), form(&url)).await.unwrap();
        assert_eq!(git_out(&url, &["rev-parse", "main"]), personal_head(&s));
        assert_eq!(
            git_out(&url, &["rev-list", "--count", "main"]),
            "1",
            "only the new genesis is pushed"
        );
        let pid = parse_id(&pv(&s)).unwrap();
        assert!(Registry::load(&s.paths.registry)
            .unwrap()
            .get(pid)
            .is_some());
    }

    /// A set-up app with its recovery key (text).
    fn recoverable() -> (tempfile::TempDir, Arc<AppState>, String) {
        let (d, s) = crate::state::test_support::state();
        let rec = s
            .setup("correct horse battery".into(), "dev".into())
            .unwrap();
        let rk: String = serde_json::from_value(serde_json::to_value(&rec).unwrap()).unwrap();
        (d, Arc::new(s), rk)
    }

    fn personal_store(s: &AppState) -> Box<dyn VaultStore> {
        history::open(&s.paths.vault).unwrap()
    }

    /// Another device listed in the personal vault (as a pairing would add it), with its age
    /// identity.
    fn list_other_device(
        s: &AppState,
    ) -> (hopkeel_core::pairing::PairDevice, age::x25519::Identity) {
        let ssh = ssh_key::PrivateKey::random(
            &mut ssh_key::rand_core::OsRng,
            ssh_key::Algorithm::Ed25519,
        )
        .unwrap()
        .public_key()
        .to_openssh()
        .unwrap();
        let ident = age::x25519::Identity::generate();
        let d = hopkeel_core::pairing::PairDevice {
            id: EntityId::new(),
            name: "phone".into(),
            os: "linux".into(),
            age: ident.to_public().to_string(),
            ssh,
        };
        s.with(|u| Ok(u.vaults.personal_mut().add_own_device(&d, &|_, _| {})?))
            .unwrap();
        (d, ident)
    }

    #[tokio::test]
    async fn recovery_regenesis_lists_only_the_new_device_and_reseals() {
        let (_d, s, rk) = recoverable();
        let (phone, phone_key) = list_other_device(&s);
        let secret = s
            .with(|u| {
                Ok(u.vaults
                    .personal_mut()
                    .put_secret("s3cret".to_owned().into(), &[])?
                    .0)
            })
            .unwrap();
        let blob = std::fs::read(s.paths.vault.join(format!("secrets/{secret}.age"))).unwrap();
        assert!(hopkeel_core::crypto::secrets::open(&blob, &phone_key).is_ok());
        s.lock().await.unwrap();
        // The question first: the phone is listed.
        let others = s.recovery_devices().unwrap();
        assert_eq!(others.len(), 1);
        assert_eq!(others[0].id, phone.id.to_string());
        let e = s
            .recover_with(
                rk.clone().into(),
                "new passphrase!".to_owned().into(),
                "laptop".into(),
                false,
                None,
            )
            .unwrap_err();
        assert_eq!(e.kind, "OtherDevices");
        assert_eq!(
            s.app_status(),
            crate::commands::vault::AppStatus::Locked,
            "nothing replaced"
        );
        s.recover_with(
            rk.into(),
            "new passphrase!".to_owned().into(),
            "laptop".into(),
            true,
            None,
        )
        .unwrap();
        let st = personal_store(&s);
        let head = st.head().unwrap().unwrap();
        assert!(st.parents(&head).unwrap().is_empty(), "one genesis commit");
        s.with(|u| {
            let v = u.vaults.personal();
            let m = v.policy().member(u.keys.person()).unwrap();
            assert_eq!(m.devices.len(), 1, "only the new device");
            assert_eq!(m.devices[0].id, u.keys.device());
            assert_eq!(
                secrecy::ExposeSecret::expose_secret(&v.get_secret(secret, &u.keys)?),
                "s3cret"
            );
            // Not sealed to the phone (the lost device) any more; it opened it before.
            let blob = std::fs::read(s.paths.vault.join(format!("secrets/{secret}.age")))?;
            assert!(hopkeel_core::crypto::secrets::open(&blob, &phone_key).is_err());
            Ok(())
        })
        .unwrap();
        assert!(s
            .list_devices()
            .unwrap()
            .iter()
            .all(|d| d.id != phone.id.to_string()));
    }

    #[tokio::test]
    async fn recovery_keeps_old_history_under_a_local_ref() {
        let (_r, url) = bare();
        let (_d, s, rk) = recoverable();
        s.save_host(host(&pv(&s), "db")).unwrap();
        let old = personal_head(&s);
        s.lock().await.unwrap();
        s.recover(rk, "new passphrase!".into(), "laptop".into())
            .unwrap();
        let kept = personal_store(&s)
            .refs_under(hopkeel_core::vault::PRE_RECOVERY)
            .unwrap();
        assert_eq!(kept.len(), 1);
        assert_eq!(kept[0].1 .0, old);
        // The host survives in the new history; the old history is never pushed.
        assert!(s
            .with(|u| Ok(u.vaults.personal().hosts().any(|(_, h)| h.label == "db")))
            .unwrap());
        s.set_personal_remote(emitter(), form(&url)).await.unwrap();
        let has = std::process::Command::new("git")
            .arg("--git-dir")
            .arg(&url)
            .args(["cat-file", "-e", &old])
            .status()
            .unwrap();
        assert!(!has.success(), "the pre-recovery history was pushed");
    }

    /// Recovery with a remote: trust is reset to the new genesis (pinned on this device), kept over
    /// lock and unlock; the remote still holds the old history until the user confirms.
    #[tokio::test(flavor = "multi_thread")]
    async fn recovery_resets_trust_to_the_new_genesis_and_survives_lock_unlock() {
        let (_r, url) = bare();
        let (_d, s, rk) = recoverable();
        s.set_personal_remote(emitter(), form(&url)).await.unwrap();
        let pid = parse_id(&pv(&s)).unwrap();
        let old_remote = git_out(&url, &["rev-parse", "main"]);
        s.lock().await.unwrap();
        let r = s
            .recover_flow(
                emitter(),
                rk,
                "new passphrase!".into(),
                "laptop".into(),
                false,
            )
            .await
            .unwrap();
        assert!(!r.remote_not_reached, "{r:?}");
        let genesis = personal_head(&s);
        let check = |s: &AppState| {
            let t = TrustState::load(&s.paths.trust, pid).unwrap();
            assert_eq!(
                t.trusted_head.as_ref().map(|c| c.0.clone()),
                Some(genesis.clone())
            );
            let fp = s
                .with(|u| {
                    Ok(u.keys
                        .public_key()
                        .fingerprint(ssh_key::HashAlg::Sha256)
                        .to_string())
                })
                .unwrap();
            assert_eq!(t.admins, vec![fp]);
            assert!(s.list_vaults().unwrap()[0].replace_remote);
        };
        check(&s);
        assert_eq!(git_out(&url, &["rev-parse", "main"]), old_remote);
        s.lock().await.unwrap();
        s.unlock("new passphrase!".into()).unwrap();
        check(&s);
        assert_eq!(personal_head(&s), genesis);
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn replace_remote_needs_confirm() {
        use crate::sync_service::{round, Op};
        let (_r, url) = bare();
        let (_d, s, rk) = recoverable();
        s.set_personal_remote(emitter(), form(&url)).await.unwrap();
        let pid = parse_id(&pv(&s)).unwrap();
        let old_remote = git_out(&url, &["rev-parse", "main"]);
        s.lock().await.unwrap();
        s.recover_flow(emitter(), rk, "new passphrase!".into(), "l".into(), false)
            .await
            .unwrap();
        // Rounds never replace it on their own.
        for op in [Op::Background, Op::SyncNow] {
            assert_eq!(
                round(&s, emitter(), pid, op).await.unwrap(),
                SyncStateDto::HistoryRewritten
            );
        }
        assert_eq!(git_out(&url, &["rev-parse", "main"]), old_remote);
        assert!(s.list_vaults().unwrap()[0].replace_remote);
        assert_eq!(
            s.push_my_version(emitter(), &pid.to_string(), false)
                .await
                .unwrap_err()
                .kind,
            "InvalidInput",
            "needs the confirm"
        );
        // Confirmed: the remote's history is replaced by the new one.
        assert_eq!(
            s.push_my_version(emitter(), &pid.to_string(), true)
                .await
                .unwrap(),
            SyncStateDto::UpToDate
        );
        assert_eq!(git_out(&url, &["rev-parse", "main"]), personal_head(&s));
        assert!(!s.list_vaults().unwrap()[0].replace_remote);
        // Syncing on as usual.
        s.save_host(host(&pid.to_string(), "after")).unwrap();
        assert_eq!(
            round(&s, emitter(), pid, Op::SyncNow).await.unwrap(),
            SyncStateDto::UpToDate
        );
        assert_eq!(git_out(&url, &["rev-parse", "main"]), personal_head(&s));
    }

    /// Offline at recovery: it still re-creates the vault, and says the remote wasn't reached.
    #[tokio::test(flavor = "multi_thread")]
    async fn recovery_offline_proceeds_with_a_warning() {
        let (r, url) = bare();
        let (_d, s, rk) = recoverable();
        s.set_personal_remote(emitter(), form(&url)).await.unwrap();
        drop(r);
        s.lock().await.unwrap();
        let out = s
            .recover_flow(emitter(), rk, "new passphrase!".into(), "l".into(), false)
            .await
            .unwrap();
        assert!(out.remote_not_reached);
        let st = personal_store(&s);
        assert!(st.parents(&st.head().unwrap().unwrap()).unwrap().is_empty());
    }

    /// Team vaults are never re-created by a recovery: read-only, with the named reason.
    #[tokio::test(flavor = "multi_thread")]
    async fn team_vault_after_recovery_is_read_only_with_a_named_reason() {
        let (_r, url) = bare();
        let (_d, s, rk) = recoverable();
        let t = s
            .create_team_vault(emitter(), "Platform".into(), form(&url))
            .await
            .unwrap();
        let tid = parse_id(&t.id).unwrap();
        crate::sync_service::round(&s, emitter(), tid, crate::sync_service::Op::SyncNow)
            .await
            .unwrap();
        s.lock().await.unwrap();
        s.recover(rk, "new passphrase!".into(), "laptop".into())
            .unwrap();
        let row = s
            .list_vaults()
            .unwrap()
            .into_iter()
            .find(|v| v.id == t.id)
            .unwrap();
        assert!(row.read_only);
        assert_eq!(
            row.read_only_reason,
            Some(ReadOnlyReason::Recovered {
                message: RECOVERED.into()
            })
        );
        // The personal vault is not read-only and has no reason.
        assert_eq!(s.list_vaults().unwrap()[0].read_only_reason, None);
        let e = s.save_host(host(&t.id, "x")).unwrap_err();
        assert_eq!(e.kind, "ReadOnlyVault");
        // A round neither fails nor re-creates anything.
        crate::sync_service::round(&s, emitter(), tid, crate::sync_service::Op::SyncNow)
            .await
            .unwrap();
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn team_vault_is_never_regenesised() {
        let (_r, url) = bare();
        let (_d, s, rk) = recoverable();
        let t = s
            .create_team_vault(emitter(), "Platform".into(), form(&url))
            .await
            .unwrap();
        let tid = parse_id(&t.id).unwrap();
        crate::sync_service::round(&s, emitter(), tid, crate::sync_service::Op::SyncNow)
            .await
            .unwrap();
        let dir = s
            .with(|u| Ok(u.vaults.get(tid).unwrap().path.clone()))
            .unwrap();
        let head = history::open(&dir).unwrap().head().unwrap();
        s.lock().await.unwrap();
        s.recover(rk, "new passphrase!".into(), "laptop".into())
            .unwrap();
        let st = history::open(&dir).unwrap();
        assert_eq!(st.head().unwrap(), head);
        assert!(st
            .refs_under(hopkeel_core::vault::PRE_RECOVERY)
            .unwrap()
            .is_empty());
        assert_eq!(git_out(&url, &["rev-parse", "main"]), head.unwrap().0);
    }

    #[tokio::test]
    async fn an_unreachable_server_says_so_in_plain_words() {
        let (_d, s) = app().await;
        let e = s
            .set_personal_remote(emitter(), form("ssh://git@127.0.0.1:1/v.git"))
            .await
            .unwrap_err();
        assert_eq!(
            (e.kind.as_str(), e.message.as_str()),
            ("Offline", "Couldn't reach the server. Nothing was sent.")
        );
    }

    #[test]
    fn a_setup_push_refusal_is_plain_text() {
        let e = setup_push_error(Ok(PushOutcome::RemoteAhead)).unwrap_err();
        assert_eq!(
            (e.kind.as_str(), e.message.as_str()),
            (
                "RemoteAhead",
                "The repository changed while setting up. Nothing was sent \u{2014} try again."
            )
        );
        let e = setup_push_error(Err(hopkeel_core::CoreError::Timeout)).unwrap_err();
        assert_eq!(e.kind, "Offline");
        let e = setup_push_error(Ok(PushOutcome::Rejected(PushFailure::other(
            "hook declined",
        ))))
        .unwrap_err();
        assert_eq!(
            e.message,
            "The server refused the change: hook declined. Nothing was sent."
        );
        assert!(setup_push_error(Ok(PushOutcome::Pushed)).is_ok());
    }

    #[tokio::test]
    async fn the_non_empty_check_downloads_nothing() {
        let (_r, url) = bare();
        let (_d2, other) = app().await;
        other
            .create_team_vault(emitter(), "T".into(), form(&url))
            .await
            .unwrap();
        let foreign = git_out(&url, &["rev-parse", "main"]);
        let (_d, s) = app().await;
        let e = s
            .set_personal_remote(emitter(), form(&url))
            .await
            .unwrap_err();
        assert_eq!(e.kind, "NotEmpty");
        let has = std::process::Command::new("git")
            .arg("-C")
            .arg(&s.paths.vault)
            .args(["cat-file", "-e", &foreign])
            .status()
            .unwrap();
        assert!(
            !has.success(),
            "the foreign repository's objects were downloaded"
        );
    }

    /// A personal round waiting on the network holds no lock: commands and Lock go on.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_personal_round_in_fetch_blocks_no_command() {
        use crate::sync_service::{round, Op};
        let (_r, url) = bare();
        let (_d, s) = app().await;
        let pid = parse_id(&pv(&s)).unwrap();
        s.set_personal_remote(emitter(), form(&url)).await.unwrap();
        let (parked_tx, parked_rx) = tokio::sync::oneshot::channel();
        let (resume_tx, resume_rx) = tokio::sync::oneshot::channel();
        guard(&s.hooks.park_at).insert("sync", (parked_tx, resume_rx));
        let r = tokio::spawn({
            let s = s.clone();
            async move { round(&s, emitter(), pid, Op::Background).await }
        });
        let quick = std::time::Duration::from_secs(5);
        tokio::time::timeout(quick, parked_rx)
            .await
            .unwrap()
            .unwrap();
        let s2 = s.clone();
        let saved = tokio::time::timeout(
            quick,
            tokio::task::spawn_blocking(move || s2.save_host(host(&pv(&s2), "db"))),
        )
        .await
        .expect("a host command waited for the round");
        saved.unwrap().unwrap();
        tokio::time::timeout(quick, s.lock())
            .await
            .expect("Lock waited for the round")
            .unwrap();
        resume_tx.send(()).unwrap();
        assert_eq!(r.await.unwrap().unwrap_err().kind, "Locked");
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_damaged_personal_sync_setup_says_so_and_can_be_redone() {
        let (_r, url) = bare();
        let (_d, s) = app().await;
        let pid = parse_id(&pv(&s)).unwrap();
        s.set_personal_remote(emitter(), form(&url)).await.unwrap();
        s.lock().await.unwrap();
        std::fs::write(s.paths.trust.join(format!("{pid}.toml")), "nonsense = [").unwrap();
        s.unlock("correct horse battery".into()).unwrap();
        let me = &s.list_vaults().unwrap()[0];
        assert_eq!(
            me.attention,
            Some(SyncAttention::Error {
                kind: "Damaged".into(),
                message: "Sync setup is damaged \u{2014} remove and add the repository again"
                    .into(),
            })
        );
        s.remove_personal_remote(true).unwrap();
        s.set_personal_remote(emitter(), form(&url)).await.unwrap();
        assert_eq!(s.list_vaults().unwrap()[0].attention, None);
    }

    /// A trust file that parses but holds a trusted head the vault's engine can't read as a change
    /// id is the same damage, said the same way (as before ids were opaque).
    #[tokio::test(flavor = "multi_thread")]
    async fn a_malformed_personal_trusted_head_says_the_sync_setup_is_damaged() {
        let (_r, url) = bare();
        let (_d, s) = app().await;
        let pid = parse_id(&pv(&s)).unwrap();
        s.set_personal_remote(emitter(), form(&url)).await.unwrap();
        s.lock().await.unwrap();
        std::fs::write(
            s.paths.trust.join(format!("{pid}.toml")),
            format!("vault = \"{pid}\"\ntrusted_head = \"nothex\"\n"),
        )
        .unwrap();
        s.unlock("correct horse battery".into()).unwrap();
        assert_eq!(
            s.list_vaults().unwrap()[0].attention,
            Some(SyncAttention::Error {
                kind: "Damaged".into(),
                message: "Sync setup is damaged \u{2014} remove and add the repository again"
                    .into(),
            })
        );
    }

    /// The personal vault over ssh (`HOPKEEL_IT=1`): the first push through the route dial, then
    /// a background round (strict host keys, no prompt) with the state lock held across it.
    #[tokio::test(flavor = "multi_thread")]
    async fn personal_remote_over_ssh_pushes_then_syncs_in_the_background() {
        use crate::commands::session::tests::{live, AutoAnswer};
        use crate::sync_service::{round, Op};
        if !live() {
            return;
        }
        let key = concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../tests/fixtures/sshd/keys/id_ed25519"
        );
        // A fresh empty repository on the fixture server (the shared ones hold other tests' history).
        let repo = format!("/home/git/personal-{}.git", EntityId::new());
        let out = std::process::Command::new("ssh")
            .args(["-i", key, "-p", "2201", "-o", "BatchMode=yes"])
            .args([
                "-o",
                "StrictHostKeyChecking=no",
                "-o",
                "UserKnownHostsFile=/dev/null",
            ])
            .args([
                "git@127.0.0.1",
                "git",
                "init",
                "-q",
                "--bare",
                "-b",
                "main",
                &repo,
            ])
            .output()
            .unwrap();
        assert!(out.status.success(), "{out:?}");
        let (_d, s) = app().await;
        let k = s
            .import_key("git".into(), None, Some(key.into()), None, pv(&s))
            .unwrap();
        let ident = s
            .save_identity(crate::commands::hosts::IdentityForm {
                vault_id: Some(pv(&s)),
                id: None,
                label: "git".into(),
                username: "git".into(),
                auth_type: crate::commands::hosts::AuthType::Key,
                password: None,
                key_id: Some(k.id),
            })
            .unwrap();
        let auto = Arc::new(AutoAnswer {
            pending: s.prompts.clone(),
            host_key_prompts: Default::default(),
        });
        let url = format!("ssh://git@127.0.0.1:2201{repo}");
        s.set_personal_remote(
            auto.clone(),
            AddVaultForm {
                url: url.clone(),
                auth: AuthDto::Identity(ident),
                ca_pem: None,
                token: None,
            },
        )
        .await
        .unwrap();
        let pid = parse_id(&pv(&s)).unwrap();
        assert_eq!(
            s.list_vaults().unwrap()[0].remote.as_deref(),
            Some(url.as_str())
        );
        s.save_host(host(&pv(&s), "db")).unwrap();
        let t = std::time::Instant::now();
        let st = round(&s, emitter(), pid, Op::Background).await.unwrap();
        assert_eq!(st, SyncStateDto::UpToDate);
        assert!(
            t.elapsed() < std::time::Duration::from_secs(10),
            "{:?}",
            t.elapsed()
        );
        // The pushed change comes back as the trusted head on the next round.
        let st = round(&s, emitter(), pid, Op::Background).await.unwrap();
        assert_eq!(st, SyncStateDto::UpToDate);
        let (trusted, local) = s
            .with(|u| {
                let o = u.vaults.get(pid).unwrap();
                Ok((
                    o.trust.as_ref().unwrap().trusted_head.clone(),
                    o.vault.store().unwrap().head()?,
                ))
            })
            .unwrap();
        assert_eq!(trusted, local, "the round pushed the new host");
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn the_owner_pushes_their_version_over_a_rewritten_personal_remote() {
        use crate::sync_service::{round, Op};
        let (_r, url) = bare();
        let (_d, s) = app().await;
        let pid = parse_id(&pv(&s)).unwrap();
        s.set_personal_remote(emitter(), form(&url)).await.unwrap();
        let empty = git_out(&url, &["hash-object", "-t", "tree", "-w", "/dev/null"]);
        let other = git_out(&url, &["commit-tree", &empty, "-m", "rewritten"]);
        git_out(&url, &["update-ref", "refs/heads/main", &other]);
        let st = round(&s, emitter(), pid, Op::Background).await.unwrap();
        assert_eq!(st, SyncStateDto::HistoryRewritten);
        let st = s
            .push_my_version(emitter(), &pid.to_string(), true)
            .await
            .unwrap();
        assert_eq!(st, SyncStateDto::UpToDate);
        assert_eq!(git_out(&url, &["rev-parse", "main"]), personal_head(&s));
    }

    /// M3-R11 on the personal vault: until the force-push lands, the trust on disk keeps its
    /// pending policy and the branch stays where it was (a tip dropping it is never applied).
    #[tokio::test(flavor = "multi_thread")]
    async fn personal_push_my_version_moves_nothing_until_the_push_lands() {
        use crate::sync_service::{round, Op};
        use hopkeel_core::store::ChangeId;
        let (_r, url) = bare();
        let (_d, s) = app().await;
        let pid = parse_id(&pv(&s)).unwrap();
        s.set_personal_remote(emitter(), form(&url)).await.unwrap();
        // A signed change of this person on top of the trusted head, pushed from another clone.
        let other = tempfile::tempdir().unwrap();
        let dir = other.path().join("c");
        let ok = std::process::Command::new("git")
            .args(["clone", "-q", &url])
            .arg(&dir)
            .status()
            .unwrap();
        assert!(ok.success());
        let keys = s.with(|u| Ok(u.keys.clone())).unwrap();
        let signer: Arc<dyn Signer + Send + Sync> = keys;
        Vault::open(&dir, Some(signer))
            .unwrap()
            .rename("Elsewhere")
            .unwrap();
        let ok = std::process::Command::new("git")
            .arg("-C")
            .arg(&dir)
            .args(["push", "-q", "origin", "HEAD:main"])
            .status()
            .unwrap();
        assert!(ok.success());
        // The remote's tip drops a policy change this device waits for.
        let pending = ChangeId("ef".repeat(20));
        s.with(|u| {
            let t = u.vaults.get_mut(pid).unwrap().trust.as_mut().unwrap();
            t.pending_policy = vec![pending.clone()];
            t.save(&s.paths.trust)?;
            Ok(())
        })
        .unwrap();
        let st = round(&s, emitter(), pid, Op::SyncNow).await.unwrap();
        assert_eq!(st, SyncStateDto::HistoryRewritten);
        let before = personal_head(&s);
        let (parked_tx, parked_rx) = tokio::sync::oneshot::channel();
        let (resume_tx, resume_rx) = tokio::sync::oneshot::channel();
        guard(&s.hooks.park_at).insert("push", (parked_tx, resume_rx));
        let task = tokio::spawn({
            let s = s.clone();
            async move { s.push_my_version(emitter(), &pid.to_string(), true).await }
        });
        tokio::time::timeout(std::time::Duration::from_secs(5), parked_rx)
            .await
            .expect("the push never started")
            .unwrap();
        let on_disk = TrustState::load(&s.paths.trust, pid).unwrap();
        assert_eq!(on_disk.pending_policy, vec![pending.clone()]);
        assert_eq!(personal_head(&s), before, "the branch did not move");
        assert_ne!(
            s.with(|u| Ok(u.vaults.personal().name().to_owned()))
                .unwrap(),
            "Elsewhere"
        );
        resume_tx.send(()).unwrap();
        assert_eq!(task.await.unwrap().unwrap(), SyncStateDto::UpToDate);
        assert!(TrustState::load(&s.paths.trust, pid)
            .unwrap()
            .pending_policy
            .is_empty());
        let st = round(&s, emitter(), pid, Op::Background).await.unwrap();
        assert_eq!(st, SyncStateDto::UpToDate);
        assert_eq!(git_out(&url, &["rev-parse", "main"]), personal_head(&s));
    }

    #[test]
    fn only_an_unlisted_device_needs_re_enrolment() {
        let out = engine::SyncOutcome {
            resealed: vec![],
            reseal_refused: false,
            recovered: false,
            kept_aside: false,
            state: SyncState::WaitingForReview { unverified: 1 },
            applied: vec![],
            unverified: vec![],
            conflicts: vec![],
            pushed: 0,
            fetched: true,
            refused: vec![],
            refused_removed: false,
        };
        assert_eq!(
            setup_state(&out, false).unwrap_err().kind,
            "NeedsReEnrolment"
        );
        let e = setup_state(&out, true).unwrap_err();
        assert_eq!(
            (e.kind.as_str(), e.message.as_str()),
            (
                "NeedsReview",
                "Your vault has changes that need review before it can be sent."
            )
        );
    }

    fn record_of(s: &AppState, id: EntityId) -> Option<Vec<String>> {
        s.with(|u| Ok(u.vaults.personal().team_admins(id)?))
            .unwrap()
            .map(|r| r.admins)
    }

    fn added_on(s: &AppState, id: EntityId) -> Option<String> {
        s.with(|u| Ok(u.vaults.personal().team_admins_added_on(id)))
            .unwrap()
    }

    /// The recorded anchor and heads.
    fn record_full(s: &AppState, id: EntityId) -> (String, Vec<String>) {
        let (r, heads) = s
            .with(|u| {
                let v = u.vaults.personal();
                Ok((v.team_admins(id)?, v.team_admins_heads(id)))
            })
            .unwrap();
        (r.unwrap().anchor.unwrap(), heads.unwrap())
    }

    /// Writes a record as another device (`name`) would have: `from`'s anchor and heads, with
    /// `admins`.
    fn put_record(s: &AppState, from: &AppState, id: EntityId, admins: &[String], name: &str) {
        let (anchor, heads) = record_full(from, id);
        put_raw(s, id, &anchor, admins, name, &heads);
    }

    fn put_raw(
        s: &AppState,
        id: EntityId,
        anchor: &str,
        admins: &[String],
        name: &str,
        heads: &[String],
    ) {
        s.with(|u| {
            let v = u.vaults.personal_mut();
            for h in heads {
                v.put_team_admins(id, Some((anchor, admins)), Some((EntityId::new(), name, h)))?;
            }
            Ok(())
        })
        .unwrap();
    }

    /// Edits A's own member in team vault `id` (an admin): the devices are its admin devices.
    fn edit_me(s: &AppState, id: EntityId, f: impl FnOnce(&mut hopkeel_core::policy::Member)) {
        s.with(|u| {
            let person = u.keys.person();
            let v = u.vaults.vault_mut(id)?;
            let mut m = v.policy().member(person).unwrap().clone();
            f(&mut m);
            v.put_members(&m)?;
            Ok(())
        })
        .unwrap();
    }

    fn device_of(s: &AppState) -> String {
        s.with(|u| Ok(u.keys.device_name().to_owned())).unwrap()
    }

    /// A creates a team vault: its personal vault records the admins and the device. B stands in
    /// for A's newly paired device: the record arrives as it would by sync.
    async fn recorded_team() -> (
        (tempfile::TempDir, tempfile::TempDir),
        String,
        Arc<AppState>,
        EntityId,
        Vec<String>,
    ) {
        let (r, url) = bare();
        let (d, a) = app().await;
        let team = a
            .create_team_vault(emitter(), "Platform".into(), form(&url))
            .await
            .unwrap();
        let id = parse_id(&team.id).unwrap();
        let rec = record_of(&a, id).expect("recorded when the vault was created");
        assert_eq!(added_on(&a, id), Some(device_of(&a)));
        assert_eq!(rec.len(), 1);
        assert!(rec[0].starts_with("SHA256:"), "{rec:?}");
        ((r, d), url, a, id, rec)
    }

    #[tokio::test]
    async fn a_listed_vault_whose_admins_match_the_record_is_added_without_asking() {
        let (_r, url, a, id, rec) = recorded_team().await;
        let (_d, b) = app().await;
        put_record(&b, &a, id, &rec, &device_of(&a));
        let before = commits(&b);
        let out = b
            .add_team_vault_checked(emitter(), form(&url))
            .await
            .unwrap();
        let AddTeamVaultDto::Added { vault: v, steps } = out else {
            panic!("asked although the admins match: {out:?}");
        };
        assert_eq!(v.id, id.to_string());
        // The stepper, every step done; the trust step says why nothing was asked.
        assert!(steps.steps.iter().all(|s| s.state == StepState::Done));
        assert_eq!(
            steps.steps[4].detail.as_deref(),
            Some(
                format!(
                    "Added because its admins are the same as when it was added on {}.",
                    device_of(&a)
                )
                .as_str()
            )
        );
        assert!(guard(&b.setups).is_empty(), "nothing waits for trust");
        assert_eq!(pending_dirs(&b), 0);
        assert!(b.list_vaults().unwrap().iter().any(|r| r.id == v.id));
        let trust = TrustState::load(&b.paths.trust, id).unwrap();
        assert_eq!(trust.admins, rec, "pinned to the recorded admins");
        // Trusted from the anchor forward to the head that was compared: the recorded one.
        assert_eq!(trust.trusted_head.map(|h| h.0), record_full(&a, id).1.pop());
        // The record stands as written on the device that added it.
        assert_eq!(record_of(&b, id), Some(rec));
        assert_eq!(added_on(&b, id), Some(device_of(&a)));
        assert_eq!(commits(&b), before + 1, "one commit: the team list");
    }

    #[tokio::test]
    async fn a_listed_vault_whose_admins_changed_asks_and_says_where_it_was_added() {
        let (_r, url, a, id, rec) = recorded_team().await;
        let (_d, b) = app().await;
        put_record(&b, &a, id, &["SHA256:someone-else".into()], "Old laptop");
        let out = b
            .add_team_vault_checked(emitter(), form(&url))
            .await
            .unwrap();
        let AddTeamVaultDto::Trust(dto) = out else {
            panic!("added although the admins changed: {out:?}");
        };
        assert_eq!(
            dto.recorded,
            AdminRecord::Changed {
                added_on: "Old laptop".into(),
                new_admins: rec.clone(),
            }
        );
        // Who the admins are now.
        let now: Vec<&str> = dto.admins.iter().map(|a| a.fingerprint.as_str()).collect();
        assert_eq!(now, vec![rec[0].as_str()]);
        assert!(guard(&b.setups).contains_key(&id), "waits for trust");
        // Trusted here: the record is now what this device trusted.
        b.trust_first_use(dto.vault_id).unwrap();
        assert_eq!(record_of(&b, id), Some(rec));
    }

    #[tokio::test]
    async fn a_listed_vault_with_no_record_asks_as_before_and_records_once_trusted() {
        let (_r, url, _a, id, rec) = recorded_team().await;
        let (_d, b) = app().await;
        let out = b
            .add_team_vault_checked(emitter(), form(&url))
            .await
            .unwrap();
        let AddTeamVaultDto::Trust(dto) = out else {
            panic!("added with no record: {out:?}");
        };
        assert_eq!(dto.recorded, AdminRecord::Unrecorded);
        assert_eq!(dto.steps.len(), STEPS as usize);
        assert_eq!(dto.steps[4].state, StepState::Current);
        assert!(guard(&b.setups).contains_key(&id), "waits for trust");
        b.trust_first_use(dto.vault_id).unwrap();
        assert_eq!(record_of(&b, id), Some(rec));
        assert_eq!(added_on(&b, id), Some(device_of(&b)));
    }

    #[tokio::test]
    async fn a_vault_trusted_before_records_existed_is_backfilled_and_removal_keeps_it() {
        let (_r, _url, a, id, rec) = recorded_team().await;
        a.with(|u| Ok(u.vaults.personal_mut().remove_team_admins(id)?))
            .unwrap();
        assert_eq!(record_of(&a, id), None);
        assert_eq!(added_on(&a, id), None);
        a.with(|u| {
            a.backfill_team_admins(u);
            Ok(())
        })
        .unwrap();
        assert_eq!(record_of(&a, id), Some(rec.clone()));
        assert_eq!(added_on(&a, id), Some(device_of(&a)));
        // Nothing missing: no commit.
        let before = commits(&a);
        a.with(|u| {
            a.backfill_team_admins(u);
            Ok(())
        })
        .unwrap();
        assert_eq!(commits(&a), before);
        a.remove_vault(id.to_string()).unwrap();
        // "Remove from this computer": the person's other devices keep the vault and its record.
        assert_eq!(record_of(&a, id), Some(rec));
        assert_eq!(added_on(&a, id), Some(device_of(&a)));
    }

    /// A record follows only from the admins it holds: one another device already moved on is
    /// left alone.
    #[tokio::test]
    async fn a_record_follows_a_verified_admin_change_only_from_what_it_holds() {
        let (_r, _url, a, id, rec) = recorded_team().await;
        let now = vec!["SHA256:new-admin".to_string()];
        let at = ChangeId("1".repeat(40));
        let before = commits(&a);
        a.with(|u| {
            a.follow_team_admins(u, id, &["SHA256:elsewhere".into()], &now, &at);
            Ok(())
        })
        .unwrap();
        assert_eq!(record_of(&a, id), Some(rec.clone()));
        assert_eq!(commits(&a), before, "nothing it holds: nothing written");
        a.with(|u| {
            a.follow_team_admins(u, id, &rec, &now, &at);
            Ok(())
        })
        .unwrap();
        assert_eq!(record_of(&a, id), Some(now));
        // This device's head moved with it; the anchor stays.
        let (anchor, heads) = record_full(&a, id);
        assert_eq!(heads, vec![at.0]);
        assert_eq!(anchor.len(), 40);
    }

    /// The attack the anchor check stops: a history from another anchor (a fork an old admin
    /// started afresh) whose admins are exactly the recorded ones still asks.
    #[tokio::test]
    async fn a_history_from_another_anchor_asks_even_with_the_same_admins() {
        let (_r, url, a, id, rec) = recorded_team().await;
        let (_d, b) = app().await;
        let (_, heads) = record_full(&a, id);
        put_raw(&b, id, &"0".repeat(40), &rec, "work-laptop", &heads);
        let out = b
            .add_team_vault_checked(emitter(), form(&url))
            .await
            .unwrap();
        let AddTeamVaultDto::Trust(dto) = out else {
            panic!("added a history from another anchor: {out:?}");
        };
        assert!(
            matches!(dto.recorded, AdminRecord::Changed { .. }),
            "{:?}",
            dto.recorded
        );
    }

    /// The attack the head check stops: an admin device added and removed again, the record
    /// following both; the server then serves the head from before the add. The admins there
    /// are the recorded ones, so only "the history holds every recorded head" can catch it. The
    /// same goes for a fork an admin removed since signs past its removal: it can't hold the head
    /// recorded after it.
    #[tokio::test]
    async fn a_rollback_to_before_a_recorded_admin_change_asks() {
        let (_r, url, a, id, rec) = recorded_team().await;
        let (_, first) = record_full(&a, id);
        let x = ssh_key::PrivateKey::random(
            &mut ssh_key::rand_core::OsRng,
            ssh_key::Algorithm::Ed25519,
        )
        .unwrap();
        let xfp = x
            .public_key()
            .fingerprint(ssh_key::HashAlg::Sha256)
            .to_string();
        let xid = EntityId::new();
        edit_me(&a, id, |m| {
            let mut d = m.devices[0].clone();
            d.id = xid;
            d.name = "old laptop".into();
            d.ssh = x.public_key().to_openssh().unwrap();
            m.devices.push(d);
        });
        // Sent, then trusted on the next fetch: the record follows.
        for _ in 0..2 {
            a.sync_vault(emitter(), id, Op::SyncNow).await.unwrap();
        }
        let mut with_x = rec.clone();
        with_x.push(xfp);
        with_x.sort();
        assert_eq!(record_of(&a, id), Some(with_x));
        edit_me(&a, id, |m| m.devices.retain(|d| d.id != xid));
        for _ in 0..2 {
            a.sync_vault(emitter(), id, Op::SyncNow).await.unwrap();
        }
        assert_eq!(record_of(&a, id), Some(rec.clone()));
        let (_, now) = record_full(&a, id);
        assert_ne!(now, first, "the head moved with the record");

        // At the recorded head the vault adds itself: the setup is sound.
        let (_d0, b0) = app().await;
        put_record(&b0, &a, id, &rec, "work-laptop");
        let out = b0
            .add_team_vault_checked(emitter(), form(&url))
            .await
            .unwrap();
        assert!(matches!(out, AddTeamVaultDto::Added { .. }), "{out:?}");

        // Rolled back to the first head: the same admins, but not the recorded history.
        let out = std::process::Command::new("git")
            .arg("--git-dir")
            .arg(&url)
            .args(["update-ref", "refs/heads/main", &first[0]])
            .output()
            .unwrap();
        assert!(out.status.success(), "{out:?}");
        let (_d, b) = app().await;
        put_record(&b, &a, id, &rec, "work-laptop");
        let out = b
            .add_team_vault_checked(emitter(), form(&url))
            .await
            .unwrap();
        let AddTeamVaultDto::Trust(dto) = out else {
            panic!("added a rolled-back history: {out:?}");
        };
        assert!(
            matches!(dto.recorded, AdminRecord::Changed { .. }),
            "{:?}",
            dto.recorded
        );
    }

    fn trusted(s: &AppState, id: EntityId) -> String {
        TrustState::load(&s.paths.trust, id)
            .unwrap()
            .trusted_head
            .unwrap()
            .0
    }

    /// The server serves `rev` (a commit, or a branch of `from`'s clone forced over it).
    fn serve(url: &str, args: &[&str]) {
        let out = std::process::Command::new("git")
            .arg("--git-dir")
            .arg(url)
            .args(args)
            .output()
            .unwrap();
        assert!(out.status.success(), "{out:?}");
    }

    async fn sync_twice(s: &Arc<AppState>, id: EntityId) {
        // Sent, then trusted on the next fetch.
        for _ in 0..2 {
            s.sync_vault(emitter(), id, Op::SyncNow).await.unwrap();
        }
    }

    /// A new device with `a`'s record, as sync would bring it, adds `url`: it must ask.
    async fn asks(a: &AppState, url: &str, id: EntityId, rec: &[String]) {
        let (_d, b) = app().await;
        put_record(&b, a, id, rec, "work-laptop");
        let out = b
            .add_team_vault_checked(emitter(), form(url))
            .await
            .unwrap();
        let AddTeamVaultDto::Trust(dto) = out else {
            panic!("added without asking: {out:?}");
        };
        assert!(
            matches!(dto.recorded, AdminRecord::Changed { .. }),
            "{:?}",
            dto.recorded
        );
    }

    /// An admin added and removed again, both seen in one move of the trusted head: the admins
    /// end where they began, but the head is still recorded. The removed admin, holding the
    /// server, forks from between the two (removing itself, so the admins match the record):
    /// the fork lacks the recorded head and asks.
    #[tokio::test]
    async fn a_fork_from_between_an_admin_added_and_removed_in_one_round_asks() {
        let (_r, url, a, id, rec) = recorded_team().await;
        let (_, first) = record_full(&a, id);
        let (_dc, cara) = app().await;
        let cb = cara
            .with(|u| crate::commands::members::my_bundle(u))
            .unwrap();
        a.add_person_bundle(emitter(), id, &cb, Role::Admin)
            .unwrap();
        a.sync_vault(emitter(), id, Op::SyncNow).await.unwrap();
        cara.add_team_vault(emitter(), form(&url)).await.unwrap();
        cara.trust_first_use(id.to_string()).unwrap();
        // Sent, not yet trusted here: the next move covers both changes.
        assert_eq!(trusted(&a, id), first[0]);
        let cp = cara.with(|u| Ok(u.keys.person())).unwrap();
        a.remove_person(emitter(), &id.to_string(), &cp.to_string())
            .unwrap();
        sync_twice(&a, id).await;
        assert_eq!(
            record_of(&a, id),
            Some(rec.clone()),
            "the admins are as before"
        );
        assert_eq!(
            record_full(&a, id).1,
            vec![trusted(&a, id)],
            "the head is recorded"
        );

        cara.with(|u| Ok(u.vaults.vault_mut(id)?.remove_member(cp)?))
            .unwrap();
        let dir = cara.paths.teams.join(id.to_string());
        let out = std::process::Command::new("git")
            .arg("-C")
            .arg(&dir)
            .args(["push", "-q", "-f", &url, "HEAD:main"])
            .output()
            .unwrap();
        assert!(out.status.success(), "{out:?}");
        // The fork verifies with the admins recorded: had only the first head been recorded,
        // it would have been added without asking.
        let (anchor, _) = record_full(&a, id);
        let (_d0, b0) = app().await;
        put_raw(&b0, id, &anchor, &rec, "work-laptop", &first);
        let out = b0
            .add_team_vault_checked(emitter(), form(&url))
            .await
            .unwrap();
        assert!(matches!(out, AddTeamVaultDto::Added { .. }), "{out:?}");
        asks(&a, &url, id, &rec).await;
    }

    /// A member added and revoked: no admin change, but each move is recorded, so a rollback to
    /// before the revocation asks.
    #[tokio::test]
    async fn a_rollback_past_a_member_revocation_asks() {
        let (_r, url, a, id, rec) = recorded_team().await;
        let (_db, ben) = app().await;
        let bb = ben
            .with(|u| crate::commands::members::my_bundle(u))
            .unwrap();
        a.add_person_bundle(emitter(), id, &bb, Role::Member)
            .unwrap();
        sync_twice(&a, id).await;
        let with_ben = trusted(&a, id);
        assert_eq!(record_full(&a, id).1, vec![with_ben.clone()]);
        let bp = ben.with(|u| Ok(u.keys.person())).unwrap();
        a.remove_person(emitter(), &id.to_string(), &bp.to_string())
            .unwrap();
        sync_twice(&a, id).await;
        assert_eq!(record_full(&a, id).1, vec![trusted(&a, id)]);
        assert_eq!(record_of(&a, id), Some(rec.clone()));
        serve(&url, &["update-ref", "refs/heads/main", &with_ben]);
        asks(&a, &url, id, &rec).await;
    }

    /// A device whose file (an earlier build's) names no head gets its own head on backfill,
    /// once; until then the file is left out of the heads.
    #[tokio::test]
    async fn backfill_adds_this_devices_head_to_a_file_that_names_none() {
        let (_r, _url, a, id, _rec) = recorded_team().await;
        let (dev, name) = a
            .with(|u| Ok((u.keys.device(), u.keys.device_name().to_owned())))
            .unwrap();
        let file = a
            .paths
            .vault
            .join(hopkeel_core::vault::TEAM_ADMINS_DIR)
            .join(id.to_string())
            .join("added-on")
            .join(format!("{dev}.toml"));
        std::fs::write(&file, format!("name = \"{name}\"\n")).unwrap();
        let heads = |s: &AppState| {
            s.with(|u| Ok(u.vaults.personal().team_admins_heads(id)))
                .unwrap()
        };
        assert_eq!(heads(&a), Some(vec![]));
        a.with(|u| {
            a.backfill_team_admins(u);
            Ok(())
        })
        .unwrap();
        assert_eq!(heads(&a), Some(vec![trusted(&a, id)]));
        let before = commits(&a);
        a.with(|u| {
            a.backfill_team_admins(u);
            Ok(())
        })
        .unwrap();
        assert_eq!(commits(&a), before, "nothing missing: no commit");
    }
}
