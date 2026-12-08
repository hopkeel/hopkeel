//! Hosts, identities and folder settings. Forms carry ids as strings and never carry
//! secret plaintext back to the webview.
use std::collections::BTreeMap;
use std::sync::Arc;

use hopkeel_core::crypto::KeyStore;
use hopkeel_core::model::{
    AuthMethod, EntityId, EnvValue, FolderPath, FolderSettings, Host, Identity, Proxy, ProxyKind,
    TerminalPrefs,
};
use hopkeel_core::vault::Vault;
use secrecy::SecretString;
use serde::{Deserialize, Serialize};
use specta::Type;
use tauri::State;

use crate::error::{AppError, Result};
use crate::state::{blocking, parse_id, AppState};
use hopkeel_core::export::ssh_config::{export_ssh_config as export_core, ExportNote};

#[derive(Debug, Clone, Serialize, Type)]
pub struct HostSummary {
    pub id: String,
    pub vault_id: String,
    pub label: String,
    pub folder: Vec<String>,
    pub hostname: String,
    pub port: u16,
    pub tags: Vec<String>,
    /// Jump hosts in connection order, first hop first.
    pub chain_labels: Vec<String>,
    /// The same jump hosts' ids (labels need not be unique).
    pub chain_ids: Vec<String>,
    /// The host's own username, else the resolved identity's.
    pub username: Option<String>,
    /// Label of the resolved identity; `None` when there is none or `no_identity` applies.
    pub identity: Option<String>,
    /// The same resolved identity's id (the tab menu's "Edit identity…").
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[specta(optional)]
    pub identity_id: Option<String>,
    pub auth: Option<AuthType>,
    /// Resolved terminal settings (folder inheritance, nearest wins as a whole); the UI builds a
    /// session's terminal from them before connecting, so the first PTY size uses that font.
    pub terminal: Option<TerminalForm>,
    /// A one-time code resolves for this host (its own, its identity's or a folder's).
    pub totp: bool,
    /// Resolved startup snippet (the host's, else the nearest folder's); run after the shell's first output.
    pub startup_snippet: Option<String>,
}

/// What an ssh_config export wrote; counts are `u32` (TypeScript `number`).
#[derive(Debug, Clone, Serialize, Type)]
pub struct ExportReportDto {
    pub written: u32,
    pub skipped: Vec<ExportNoteDto>,
    /// For example a proxy that ssh_config cannot express.
    pub warnings: Vec<ExportNoteDto>,
}

/// A skipped host or a warning; `folder` and `label` tell same-named hosts apart.
#[derive(Debug, Clone, Serialize, Type)]
pub struct ExportNoteDto {
    /// The `Host` block name.
    pub name: String,
    pub label: String,
    pub folder: Vec<String>,
    pub message: String,
}

impl From<ExportNote> for ExportNoteDto {
    fn from(n: ExportNote) -> Self {
        Self {
            name: n.name,
            label: n.label,
            folder: n.folder,
            message: n.message,
        }
    }
}

const EXPORT_MAX_HOSTS: usize = 1000;
const COPY_MAX_ITEMS: usize = 1000;

/// What `copy_to_vault` does: say what a copy or a move would bring and whether it may go ahead
/// (nothing written), copy, or move (copy, then remove the originals).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, Type)]
#[serde(rename_all = "snake_case")]
pub enum CopyMode {
    PreviewCopy,
    PreviewMove,
    Copy,
    Move,
}

/// What `copy_to_vault` copies or moves, from vault `from` into folder `target` of vault `to`.
#[derive(Debug, Clone, Deserialize, Type)]
pub struct CopyToVaultForm {
    pub from: String,
    pub hosts: Vec<String>,
    pub folders: Vec<Vec<String>>,
    /// Hosts copied along and never removed, e.g. a jump host the selection uses ("Also copy
    /// bastion-eu").
    pub also_copy: Vec<String>,
    pub to: String,
    pub target: Vec<String>,
    /// For a copy or move: the preview's `readers_digest` the person confirmed. When it no longer
    /// matches who would be sealed to, the write is refused (owner R3 review F3).
    pub readers_digest: Option<String>,
}

/// "Who can open these changed": a write whose readers differ from the confirmed preview's.
pub const READERS_CHANGED: &str = "Who can open these changed. Review again.";
/// Its error kind: the UI keys on this, not on the sentence.
pub const READERS_CHANGED_KIND: &str = "ReadersChanged";

/// Something a copy between vaults leaves out or changes.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Type)]
#[serde(tag = "kind")]
pub enum NotCopiedDto {
    /// A jump host outside the selection: offer "Also copy <label>".
    JumpHost { id: String, label: String },
    /// `different_key`: the target knows another key for it; else the copy is out of a team
    /// vault, whose host keys this device never trusts from a copy.
    KnownHost {
        host: String,
        port: u16,
        different_key: bool,
    },
    /// Settings the copies inherited from this folder, outside the selection.
    InheritedSettings { folder: Vec<String> },
    /// A tunnel that started with its host; the copy does not.
    AutoStart { tunnel: String },
    /// Into Personal: a Run on connect set by others (not approved on this device) is not copied;
    /// `host` is the host or folder that set it.
    RunOnConnect { host: String },
}

/// Who will be able to read what lands in `folder`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Type)]
pub struct FolderReadersDto {
    pub folder: Vec<String>,
    pub people: Vec<String>,
}

/// "Encrypted for …" for one folder written: the other people its secrets are sealed to, from the
/// team's verified policy only (as the first-secret confirm). None: they can't be named from what
/// is verified now. Empty: this person only.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Type)]
pub struct EncryptedForDto {
    pub folder: Vec<String>,
    pub names: Option<Vec<String>>,
}

/// One folder a copy or move could land in, and why this device may not write there (None: it
/// may).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Type)]
pub struct DestinationDto {
    pub path: Vec<String>,
    pub refused: Option<String>,
}

/// A copy or move between vaults, or its preview: counts and labels only, never a value.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Type)]
pub struct CopyToVaultDto {
    pub hosts: u32,
    /// Identities copied anew (anything carrying a secret is always copied).
    pub identities: u32,
    pub keys: u32,
    /// Saved secrets sealed anew for the target vault's readers.
    pub secrets: u32,
    pub not_copied: Vec<NotCopiedDto>,
    /// What the target already had and the copies use: "identity ops-agent".
    pub reused: Vec<String>,
    pub readers: Vec<FolderReadersDto>,
    /// A move: identities and keys copied but kept in the source, still used there.
    pub still_used: Vec<String>,
    /// A move whose copy landed but whose originals stayed: why, naming both vaults.
    pub kept: Option<String>,
    /// A preview's "Encrypted for …", per folder written; empty into Personal.
    pub encrypted_for: Vec<EncryptedForDto>,
    /// A preview of a team target: who the secrets would be sealed to, per folder (opaque). The
    /// copy or move sends it back, and is refused if it changed.
    pub readers_digest: Option<String>,
    /// The change will wait in Ready to send (a team target, and it adds secrets or the vault has
    /// "Ask before sending" on).
    pub waits: bool,
    /// A move into a team vault: the originals stay in the source until the copy is sent.
    pub deferred: bool,
}

impl CopyToVaultDto {
    fn new(
        s: hopkeel_core::vault::CopySummary,
        still_used: Vec<String>,
        kept: Option<String>,
    ) -> Self {
        use hopkeel_core::vault::NotCopied;
        let n = |x: usize| u32::try_from(x).unwrap_or(u32::MAX);
        Self {
            hosts: n(s.hosts),
            identities: n(s.identities),
            keys: n(s.keys),
            secrets: n(s.secrets),
            not_copied: s
                .not_copied
                .into_iter()
                .map(|x| match x {
                    NotCopied::JumpHost { id, label } => NotCopiedDto::JumpHost {
                        id: id.to_string(),
                        label,
                    },
                    NotCopied::KnownHost {
                        host,
                        port,
                        different_key,
                    } => NotCopiedDto::KnownHost {
                        host,
                        port,
                        different_key,
                    },
                    NotCopied::InheritedSettings { folder } => NotCopiedDto::InheritedSettings {
                        folder: folder.segments().to_vec(),
                    },
                    NotCopied::AutoStart { tunnel } => NotCopiedDto::AutoStart { tunnel },
                    NotCopied::RunOnConnect { on } => NotCopiedDto::RunOnConnect { host: on },
                })
                .collect(),
            reused: s.reused,
            readers: s
                .readers
                .into_iter()
                .map(|(f, people)| FolderReadersDto {
                    folder: f.segments().to_vec(),
                    people,
                })
                .collect(),
            still_used,
            kept,
            encrypted_for: vec![],
            readers_digest: None,
            waits: false,
            deferred: false,
        }
    }
}

/// The confirm's "Encrypted for …" for a copy into `to`, per folder written (see
/// `CopyToVaultDto::encrypted_for`); none into Personal.
fn encrypted_for(
    to: &crate::state::OpenVault,
    signer: &dyn hopkeel_core::change::Signer,
    s: &hopkeel_core::vault::CopySummary,
) -> Vec<EncryptedForDto> {
    if !to.vault.is_team() {
        return vec![];
    }
    s.readers
        .iter()
        .map(|(f, _)| EncryptedForDto {
            folder: f.segments().to_vec(),
            names: to.trust.as_ref().and_then(|trust| {
                hopkeel_core::sync::outbox::secret_readers(
                    &to.vault,
                    trust,
                    signer,
                    Some(&area_of(f)),
                )
            }),
        })
        .collect()
}

/// A folder as a policy area: "prod/db/".
fn area_of(f: &hopkeel_core::model::FolderPath) -> String {
    format!("{}/", f.segments().join("/"))
}

/// Who the secrets of a copy into team vault `to` are sealed to, per folder written, as one
/// opaque string; None into Personal.
fn readers_digest(
    to: &Vault,
    signer: &dyn hopkeel_core::change::Signer,
    s: &hopkeel_core::vault::CopySummary,
) -> Option<String> {
    use sha2::{Digest, Sha256};
    if !to.is_team() {
        return None;
    }
    let mut h = Sha256::new();
    for (f, _) in &s.readers {
        h.update(area_of(f).as_bytes());
        for id in hopkeel_core::sync::outbox::sealing_readers(to, signer, Some(&area_of(f))) {
            h.update(b" ");
            h.update(id.to_string().as_bytes());
        }
        h.update(b"\n");
    }
    Some(
        h.finalize()
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect::<String>(),
    )
}

/// A moved host (`original`, in the source) and its copy (`copy`, in the target).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct CopyPairDto {
    pub original: String,
    pub copy: String,
}

/// A move between vaults that hasn't finished (owner R3): its copy waits to be sent (into a team
/// vault the originals stay until then), or the app stopped before it could check the copy
/// (`change` None), or removing the originals failed (`stuck`). Device-local, ids and names only.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct PendingMoveDto {
    /// This move's id: Finish and Keep both name it.
    pub id: String,
    pub from: String,
    pub from_name: String,
    pub to: String,
    pub to_name: String,
    pub hosts: Vec<String>,
    pub folders: Vec<Vec<String>>,
    /// The hosts moved (not those copied along): Ready to send's row says it.
    pub moved: u32,
    /// The target's change holding the copy, once written (opaque).
    pub change: Option<String>,
    /// Why removing the originals failed: the person decides (Finish, Keep both).
    pub stuck: Option<String>,
    /// The source vault's head when the copy was made (opaque): only what still matches it is
    /// removed; what changed since was never copied, and stays.
    pub source_at: Option<String>,
    /// Each moved host and its copy in the target. An original is removed only while its copy is
    /// still there; a rewritten change that still holds the copies isn't a discard.
    pub copied: Vec<CopyPairDto>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize, Type)]
pub struct TerminalForm {
    pub theme: Option<String>,
    pub font_family: Option<String>,
    pub font_size: Option<f32>,
    pub encoding: Option<String>,
    pub term: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "snake_case")]
pub enum ProxyType {
    Socks5,
    Http,
}

/// A first-hop proxy. `password` is input only: sealed on save, never sent back (`None` on
/// load). `has_password` says whether one is stored; on save, `true` with no `password`
/// keeps the stored one. No derived Debug: it can hold a password.
#[derive(Clone, Serialize, Deserialize, Type)]
pub struct ProxyForm {
    pub kind: ProxyType,
    pub host: String,
    pub port: u16,
    pub username: Option<String>,
    pub password: Option<String>,
    pub has_password: bool,
}

impl std::fmt::Debug for ProxyForm {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ProxyForm")
            .field("kind", &self.kind)
            .field("host", &self.host)
            .field("port", &self.port)
            .field("username", &self.username)
            .finish_non_exhaustive()
    }
}

impl ProxyForm {
    fn load(p: &Proxy) -> Self {
        Self {
            kind: match p.kind {
                ProxyKind::Socks5 => ProxyType::Socks5,
                ProxyKind::Http => ProxyType::Http,
            },
            host: p.host.clone(),
            port: p.port,
            username: p.username.clone(),
            password: None,
            has_password: p.password.is_some(),
        }
    }
}

/// "Run on connect": a snippet or None (`no_startup_snippet`), not both.
fn check_snippet_choice(snippet: Option<EntityId>, none: bool) -> Result<()> {
    if snippet.is_some() && none {
        return Err(AppError::invalid("choose a snippet or none, not both"));
    }
    Ok(())
}

/// Rejects a bad form before anything is written; `no_proxy` excludes a proxy.
fn check_proxy(proxy: &Option<ProxyForm>, no_proxy: bool) -> Result<()> {
    let Some(p) = proxy else { return Ok(()) };
    if no_proxy {
        return Err(AppError::invalid("choose a proxy or none, not both"));
    }
    if p.host.trim().is_empty() || p.host.contains(char::is_whitespace) || p.port == 0 {
        return Err(AppError::invalid(
            "a proxy needs a host without spaces and a port",
        ));
    }
    // A DNS name is at most 253 bytes; a control character could end a line it is written to.
    let control = |s: &str| s.contains(char::is_control);
    if p.host.len() > 253 || control(&p.host) || p.username.as_deref().is_some_and(control) {
        return Err(AppError::invalid(
            "a proxy host is at most 253 characters, and no field may hold a control character",
        ));
    }
    let user = p
        .username
        .as_deref()
        .map(str::trim)
        .filter(|u| !u.is_empty());
    if let Some(u) = user {
        if u.contains(':') {
            return Err(AppError::invalid(
                "a proxy username must not contain a colon",
            ));
        }
        if p.password.as_deref().is_none_or(str::is_empty) && !p.has_password {
            return Err(AppError::invalid("a proxy username needs a password"));
        }
    }
    Ok(())
}

/// Builds the `Proxy` for `form` inside `v`'s open batch. A given password is sealed; otherwise
/// the old one is kept when `has_password`. Also returns the old secret that is no longer used:
/// the caller deletes it only after the host or folder is saved, so a failed save loses nothing.
fn store_proxy(
    v: &mut Vault,
    keys: &KeyStore,
    form: Option<ProxyForm>,
    old: Option<&Proxy>,
) -> hopkeel_core::Result<(Option<Proxy>, Option<EntityId>)> {
    let recipients = [keys.device_recipient(), keys.recovery_recipient()];
    let old_secret = old.and_then(|p| p.password);
    let new = match form {
        None => None,
        Some(f) => {
            let username = f
                .username
                .map(|u| u.trim().to_string())
                .filter(|u| !u.is_empty());
            // Wrapped at once; the IPC layer's own copy of the request is outside our reach.
            let given = f.password.filter(|p| !p.is_empty()).map(SecretString::from);
            let password = match (&username, given) {
                (None, _) => None,
                (Some(_), Some(p)) => Some(v.put_secret(p, &recipients)?.0),
                (Some(_), None) => old_secret.filter(|_| f.has_password),
            };
            Some(Proxy {
                kind: match f.kind {
                    ProxyType::Socks5 => ProxyKind::Socks5,
                    ProxyType::Http => ProxyKind::Http,
                },
                host: f.host.trim().to_string(),
                port: f.port,
                username,
                password,
            })
        }
    };
    let kept = new.as_ref().and_then(|p| p.password);
    Ok((new, old_secret.filter(|s| Some(*s) != kept)))
}

/// One variable in an editor. Plain: `value` is the text. Sealed (P94): `value` is sealed on save,
/// or with no `value` the stored secret `keep` names stays (it follows the row through a rename);
/// on load a sealed variable has no `value`, only `keep`. No derived Debug: it can hold a secret.
#[derive(Clone, Serialize, Deserialize, Type)]
pub struct EnvVar {
    pub value: Option<String>,
    pub sealed: bool,
    pub keep: Option<String>,
    /// Set only from the editor's Unseal toggle: without it, a plain value for a variable that is
    /// sealed now is sealed again, never written plain (P100 defence in depth).
    pub unseal: bool,
}

impl std::fmt::Debug for EnvVar {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("EnvVar")
            .field("sealed", &self.sealed)
            .field("keep", &self.keep)
            .field("unseal", &self.unseal)
            .finish_non_exhaustive()
    }
}

impl EnvVar {
    fn load(v: &EnvValue) -> Self {
        match v {
            EnvValue::Plain(s) => Self {
                value: Some(s.clone()),
                sealed: false,
                keep: None,
                unseal: false,
            },
            EnvValue::Sealed { sealed } => Self {
                value: None,
                sealed: true,
                keep: Some(sealed.to_string()),
                unseal: false,
            },
        }
    }
}

fn load_env(e: &BTreeMap<String, EnvValue>) -> BTreeMap<String, EnvVar> {
    e.iter()
        .map(|(k, v)| (k.clone(), EnvVar::load(v)))
        .collect()
}

/// Whose variables: a host's own, or a folder's (root is empty).
#[derive(Debug, Clone, Deserialize, Type)]
#[serde(tag = "type", content = "value")]
pub enum EnvOwner {
    Host(String),
    /// A folder (root is empty) in vault `vault_id`.
    Folder {
        vault_id: String,
        path: Vec<String>,
    },
}

const ENV_MAX: usize = 256;
/// Bytes in one value: each is sent with `set_env` on every connect (TB-06).
const ENV_VALUE_MAX: usize = 32 * 1024;

/// TB-06: names follow the shell rule, a value is at most 32 KiB, a plain variable has a value, a sealed one a value or a
/// `keep`, and no `keep` appears twice. Whether `keep` is this owner's is checked in `store_env`.
fn check_env(env: &BTreeMap<String, EnvVar>) -> Result<()> {
    if env.len() > ENV_MAX {
        return Err(AppError::invalid(format!("at most {ENV_MAX} variables")));
    }
    let mut kept = std::collections::HashSet::new();
    for (k, v) in env {
        hopkeel_core::model::check_env_name(k)?;
        if v.value.as_ref().is_some_and(|x| x.len() > ENV_VALUE_MAX) {
            return Err(AppError::invalid(format!("{k} is longer than 32 KiB")));
        }
        match (v.sealed, &v.value, &v.keep) {
            (false, None, _) => {
                return Err(AppError::invalid(format!("{k} needs a value")));
            }
            (true, None, None) => {
                return Err(AppError::invalid(format!("{k} has no sealed value")));
            }
            (true, None, Some(id)) if !kept.insert(id.clone()) => {
                return Err(AppError::invalid("a sealed value is kept twice"));
            }
            _ => {}
        }
    }
    Ok(())
}

/// The form's variables for storage: new sealed values are sealed, kept ones must be among `old`'s.
/// Returns them with the old secrets no longer used, to delete after the write.
fn store_env(
    v: &mut Vault,
    keys: &KeyStore,
    form: BTreeMap<String, EnvVar>,
    old: Option<&BTreeMap<String, EnvValue>>,
) -> hopkeel_core::Result<(BTreeMap<String, EnvValue>, Vec<EntityId>)> {
    let recipients = [keys.device_recipient(), keys.recovery_recipient()];
    let old_ids: Vec<EntityId> = old
        .into_iter()
        .flat_map(|e| e.values().filter_map(EnvValue::sealed_id))
        .collect();
    // Sealed now: the name is, or the row keeps one of the stored secrets (a rename).
    let sealed_now = |k: &str, keep: &Option<String>| {
        old.and_then(|e| e.get(k))
            .and_then(EnvValue::sealed_id)
            .is_some()
            || old_ids
                .iter()
                .any(|id| keep.as_deref() == Some(id.to_string().as_str()))
    };
    let mut out = BTreeMap::new();
    for (k, var) in form {
        // Defence in depth (P100): only the Unseal toggle turns a sealed variable plain.
        let seal = var.sealed || (!var.unseal && sealed_now(&k, &var.keep));
        let value = match (seal, var.value, var.keep) {
            (false, Some(s), _) => EnvValue::Plain(s),
            // Wrapped at once; the IPC layer's own copy of the request is outside our reach.
            (true, Some(s), _) => EnvValue::Sealed {
                sealed: v.put_secret(SecretString::from(s), &recipients)?.0,
            },
            (true, None, Some(id)) => {
                let id = old_ids
                    .iter()
                    .copied()
                    .find(|o| o.to_string() == id)
                    .ok_or_else(|| {
                        hopkeel_core::CoreError::InvalidInput(format!(
                            "{k}: that sealed value is not stored here"
                        ))
                    })?;
                EnvValue::Sealed { sealed: id }
            }
            _ => {
                return Err(hopkeel_core::CoreError::InvalidInput(format!(
                    "{k} has no value"
                )))
            }
        };
        out.insert(k, value);
    }
    let used: Vec<EntityId> = out.values().filter_map(EnvValue::sealed_id).collect();
    let stale = old_ids.into_iter().filter(|o| !used.contains(o)).collect();
    Ok((out, stale))
}

#[derive(Debug, Clone, Serialize, Deserialize, Type)]
pub struct HostForm {
    pub id: Option<String>,
    /// The vault a new host goes in; required without `id`, ignored with it.
    pub vault_id: Option<String>,
    pub label: String,
    pub hostname: String,
    pub port: Option<u16>,
    /// Overrides the identity's username; empty means none.
    pub username: Option<String>,
    pub folder: Vec<String>,
    pub identity: Option<String>,
    /// Sign in with the username only; excludes `identity`.
    pub no_identity: bool,
    pub jump: Option<Vec<String>>,
    pub env: BTreeMap<String, EnvVar>,
    pub startup_snippet: Option<String>,
    pub tags: Vec<String>,
    pub terminal: Option<TerminalForm>,
    /// Run the read-only OS probe on connect: `None` inherits (nearest folder, then Settings).
    pub detect_os: Option<bool>,
    /// Forward the local SSH agent to the host: `None` inherits (nearest folder, then off).
    pub agent_forward: Option<bool>,
    /// Dial the first hop through this proxy; `None` inherits.
    pub proxy: Option<ProxyForm>,
    /// Connect directly; stops proxy inheritance. Excludes `proxy`.
    pub no_proxy: bool,
    /// Run on connect: None; stops startup-snippet inheritance. Excludes `startup_snippet`.
    #[serde(default)]
    pub no_startup_snippet: bool,
    /// The snippet the editor showed for `startup_snippet` (`seen_hash` of its id and body): a
    /// save approves it on this device only while the stored body still matches.
    #[serde(default)]
    pub startup_seen: Option<String>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, Type)]
pub struct FolderSettingsForm {
    pub identity: Option<String>,
    /// Sign in with the username only; excludes `identity`.
    pub no_identity: bool,
    pub jump: Option<Vec<String>>,
    pub env: Option<BTreeMap<String, EnvVar>>,
    pub startup_snippet: Option<String>,
    pub terminal: Option<TerminalForm>,
    /// Run the read-only OS probe on connect: `None` inherits (nearest folder, then Settings).
    pub detect_os: Option<bool>,
    /// Forward the local SSH agent to the host: `None` inherits (nearest folder, then off).
    pub agent_forward: Option<bool>,
    pub proxy: Option<ProxyForm>,
    pub no_proxy: bool,
    /// Run on connect: None; stops startup-snippet inheritance. Excludes `startup_snippet`.
    #[serde(default)]
    pub no_startup_snippet: bool,
    /// As `HostForm::startup_seen`.
    #[serde(default)]
    pub startup_seen: Option<String>,
}

/// "Ask each time" in the editor is `keyboard_interactive`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "snake_case")]
pub enum AuthType {
    Password,
    Key,
    Agent,
    KeyboardInteractive,
    /// Username only; no secret.
    None,
}

#[derive(Debug, Clone, Serialize, Type)]
pub struct IdentitySummary {
    pub id: String,
    pub label: String,
    pub username: String,
    pub auth_type: AuthType,
    pub vault_id: String,
}

/// Input only. `password` is sealed on receipt and never sent back; on an existing
/// password identity, `None` keeps the stored one. No Debug: it can hold a password.
#[derive(Deserialize, Type)]
pub struct IdentityForm {
    pub id: Option<String>,
    pub label: String,
    pub username: String,
    pub auth_type: AuthType,
    pub password: Option<String>,
    pub key_id: Option<String>,
    /// The vault a new identity goes in; required without `id`, ignored with it.
    pub vault_id: Option<String>,
}

/// What the editor loads: flags only, never the secret.
#[derive(Debug, Clone, Serialize, Type)]
pub struct IdentityView {
    pub id: String,
    pub label: String,
    pub username: String,
    pub auth_type: AuthType,
    pub key_id: Option<String>,
    pub has_password: bool,
}

fn auth_type(a: &AuthMethod) -> AuthType {
    match a {
        AuthMethod::Password { .. } => AuthType::Password,
        AuthMethod::Key { .. } => AuthType::Key,
        AuthMethod::Agent => AuthType::Agent,
        AuthMethod::KeyboardInteractive => AuthType::KeyboardInteractive,
        AuthMethod::None => AuthType::None,
    }
}

fn folder(segments: Vec<String>) -> Result<FolderPath> {
    FolderPath::new(segments).map_err(|e| AppError::invalid(e.to_string()))
}

fn ids(v: Option<Vec<String>>) -> Result<Option<Vec<EntityId>>> {
    v.map(|v| v.iter().map(|s| parse_id(s)).collect())
        .transpose()
}

fn opt_id(v: Option<String>) -> Result<Option<EntityId>> {
    v.as_deref().map(parse_id).transpose()
}

fn strs(v: &Option<Vec<EntityId>>) -> Option<Vec<String>> {
    v.as_ref()
        .map(|v| v.iter().map(ToString::to_string).collect())
}

/// The vault a new entity goes in: the UI must name it; nothing defaults to the personal vault.
pub(crate) fn create_vault(vault_id: Option<&str>) -> Result<EntityId> {
    parse_id(vault_id.ok_or_else(|| AppError::invalid("Choose a vault"))?)
}

/// A host's label, address and username as the editor checks them (also a conflict's edit).
pub(super) fn check_host_text(label: &str, hostname: &str, username: Option<&str>) -> Result<()> {
    if username.is_some_and(|u| u.contains(char::is_whitespace)) {
        return Err(AppError::invalid("username must not contain spaces"));
    }
    if hostname.trim().is_empty() || label.trim().is_empty() {
        return Err(AppError::invalid("label and hostname are required"));
    }
    Ok(())
}

/// References must exist, or the host would fail to resolve later.
pub(super) fn check_refs(
    v: &Vault,
    identity: Option<EntityId>,
    jump: &Option<Vec<EntityId>>,
    snippet: Option<EntityId>,
) -> Result<()> {
    if identity.is_some_and(|i| v.identity(i).is_none()) {
        return Err(AppError::invalid("unknown identity"));
    }
    if jump.iter().flatten().any(|j| v.host(*j).is_none()) {
        return Err(AppError::invalid("unknown jump host"));
    }
    if snippet.is_some_and(|s| v.snippet(s).is_none()) {
        return Err(AppError::invalid("unknown snippet"));
    }
    Ok(())
}

impl From<TerminalPrefs> for TerminalForm {
    fn from(t: TerminalPrefs) -> Self {
        Self {
            theme: t.theme,
            font_family: t.font_family,
            font_size: t.font_size,
            encoding: t.encoding,
            term: t.term,
        }
    }
}

impl From<TerminalForm> for TerminalPrefs {
    fn from(t: TerminalForm) -> Self {
        Self {
            theme: t.theme,
            font_family: t.font_family,
            font_size: t.font_size,
            encoding: t.encoding,
            term: t.term,
        }
    }
}

/// Jump hosts of `id`, transitively, first hop first, each once. Unresolvable hosts give
/// no chain rather than failing the whole list.
fn chain(v: &Vault, id: EntityId, out: &mut Vec<EntityId>) {
    let Ok(r) = v.resolve_host(id) else { return };
    for j in r.jump {
        chain(v, j, out);
        if !out.contains(&j) {
            out.push(j);
        }
    }
}

impl AppState {
    /// Writes the hosts as `ssh_config` to `path`: absolute, outside Hopkeel's data, not through a
    /// symlink, replaced atomically (temp file beside it, then rename).
    pub fn export_ssh_config(
        &self,
        host_ids: Vec<String>,
        path: String,
    ) -> Result<ExportReportDto> {
        use std::io::Write;
        if host_ids.is_empty() || host_ids.len() > EXPORT_MAX_HOSTS {
            return Err(AppError::invalid(format!(
                "export 1 to {EXPORT_MAX_HOSTS} hosts at a time"
            )));
        }
        let ids = ids(Some(host_ids))?.unwrap_or_default();
        let target = crate::commands::sftp::absolute(&path)?;
        let name = target
            .file_name()
            .and_then(|n| n.to_str())
            .ok_or_else(|| AppError::invalid(format!("{path:?} is not a file path")))?
            .to_owned();
        if target
            .symlink_metadata()
            .is_ok_and(|m| m.is_symlink() || m.is_dir())
        {
            return Err(AppError::invalid(format!(
                "{path:?} is a symlink or folder; choose a file"
            )));
        }
        let dir = target.parent().unwrap_or(std::path::Path::new("."));
        crate::commands::sftp::outside(
            &crate::commands::sftp::protected(&self.paths),
            &crate::commands::sftp::resolve(&target),
        )?;
        let rep = self.with(|u| {
            let mut found = vec![];
            for i in &ids {
                if u.vaults.find_host(*i)?.is_some() {
                    found.push(*i);
                }
            }
            if found.is_empty() {
                return Err(AppError::invalid("no hosts selected"));
            }
            let v = u.vaults.single_owner(&found)?;
            Ok(export_core(u.vaults.vault(v)?, &ids)?)
        })?;
        if rep.written == 0 {
            let why: Vec<String> = rep
                .skipped
                .iter()
                .map(|n| format!("{} ({})", n.name, n.message))
                .collect();
            return Err(AppError::invalid(format!(
                "no host could be exported: {}",
                why.join("; ")
            )));
        }
        let tmp = dir.join(format!(".{name}.{}.tmp", EntityId::new()));
        let res = (|| -> std::io::Result<()> {
            let mut o = std::fs::OpenOptions::new();
            o.write(true).create_new(true);
            #[cfg(unix)]
            std::os::unix::fs::OpenOptionsExt::mode(&mut o, 0o600);
            let mut f = o.open(&tmp)?;
            f.write_all(rep.text.as_bytes())?;
            f.sync_all()?;
            std::fs::rename(&tmp, &target)
        })();
        if res.is_err() {
            // Best effort: the write error is the one to report.
            let _ = std::fs::remove_file(&tmp);
        }
        res?;
        Ok(ExportReportDto {
            written: u32::try_from(rep.written).unwrap_or(u32::MAX),
            skipped: rep.skipped.into_iter().map(Into::into).collect(),
            warnings: rep.warnings.into_iter().map(Into::into).collect(),
        })
    }

    pub fn list_hosts(&self) -> Result<Vec<HostSummary>> {
        self.with(|u| {
            Ok(u.vaults
                .iter()
                .flat_map(|o| o.vault.hosts().map(move |(f, h)| (&o.vault, f, h)))
                .map(|(v, f, h)| {
                    let mut jumps = vec![];
                    chain(v, h.id, &mut jumps);
                    // An unresolvable host (dangling ref) lists without login details.
                    let r = v.resolve_host(h.id).ok();
                    let terminal = r.as_ref().and_then(|r| r.terminal.clone()).map(Into::into);
                    let totp = r.as_ref().is_some_and(|r| r.totp.is_some());
                    let startup_snippet = r
                        .as_ref()
                        .and_then(|r| r.startup_snippet)
                        .map(|i| i.to_string());
                    let ident = r.and_then(|r| r.identity);
                    HostSummary {
                        id: h.id.to_string(),
                        vault_id: v.id().to_string(),
                        label: h.label.clone(),
                        folder: f.segments().to_vec(),
                        hostname: h.hostname.clone(),
                        port: h.port.unwrap_or(22),
                        tags: h.tags.clone(),
                        chain_labels: jumps
                            .iter()
                            .filter_map(|j| v.host(*j).map(|j| j.label.clone()))
                            .collect(),
                        chain_ids: jumps
                            .iter()
                            .filter(|j| v.host(**j).is_some())
                            .map(|j| j.to_string())
                            .collect(),
                        username: h
                            .username
                            .clone()
                            .or_else(|| ident.as_ref().map(|i| i.username.clone())),
                        identity: ident.as_ref().map(|i| i.label.clone()),
                        identity_id: ident.as_ref().map(|i| i.id.to_string()),
                        auth: ident.as_ref().map(|i| auth_type(&i.auth)),
                        terminal,
                        totp,
                        startup_snippet,
                    }
                })
                .collect())
        })
    }

    pub fn get_host(&self, id: String) -> Result<HostForm> {
        let id = parse_id(&id)?;
        self.with(|u| {
            let v = u.vaults.of_host(id)?;
            let (f, h) = v
                .hosts()
                .find(|(_, h)| h.id == id)
                .ok_or_else(|| AppError::not_found("host"))?;
            Ok(HostForm {
                id: Some(h.id.to_string()),
                vault_id: Some(v.id().to_string()),
                label: h.label.clone(),
                hostname: h.hostname.clone(),
                port: h.port,
                username: h.username.clone(),
                folder: f.segments().to_vec(),
                identity: h.identity.map(|i| i.to_string()),
                no_identity: h.no_identity,
                jump: strs(&h.jump),
                env: load_env(&h.env),
                // None wins over a snippet merged in beside it: the editor shows what runs.
                startup_snippet: h
                    .startup_snippet
                    .filter(|_| !h.no_startup_snippet)
                    .map(|i| i.to_string()),
                tags: h.tags.clone(),
                terminal: h.terminal.clone().map(Into::into),
                detect_os: h.detect_os,
                agent_forward: h.agent_forward,
                proxy: h.proxy.as_ref().map(ProxyForm::load),
                no_proxy: h.no_proxy,
                no_startup_snippet: h.no_startup_snippet,
                startup_seen: None,
            })
        })
    }

    pub fn save_host(&self, form: HostForm) -> Result<String> {
        let id = opt_id(form.id)?;
        let vault_id = form.vault_id;
        let identity = opt_id(form.identity)?;
        if identity.is_some() && form.no_identity {
            return Err(AppError::invalid("choose an identity or none, not both"));
        }
        let jump = ids(form.jump)?;
        let startup_snippet = opt_id(form.startup_snippet)?;
        check_snippet_choice(startup_snippet, form.no_startup_snippet)?;
        let folder = folder(form.folder)?;
        let username = form
            .username
            .map(|u| u.trim().to_string())
            .filter(|u| !u.is_empty());
        check_host_text(&form.label, &form.hostname, username.as_deref())?;
        check_proxy(&form.proxy, form.no_proxy)?;
        check_env(&form.env)?;
        self.with(|u| {
            // A new host goes where the form says; an existing one stays in the vault that holds it.
            // An edit of a host deleted meanwhile (a stale editor) must not re-create it; checked
            // first, so that is the error even when its refs went with it.
            let vid = match id {
                Some(id) => u
                    .vaults
                    .find_host(id)?
                    .map(|(v, _)| v)
                    .ok_or_else(|| AppError::not_found("this host was deleted"))?,
                None => create_vault(vault_id.as_deref())?,
            };
            check_refs(u.vaults.vault(vid)?, identity, &jump, startup_snippet)?;
            let id = id.unwrap_or_else(EntityId::new);
            let old = u.vaults.vault(vid)?.host(id);
            // Run on connect before this save, and whether the form sets the host's own pointer to
            // something new (approved here); a rename with it unchanged sets nothing.
            let run_before =
                old.and_then(|_| super::run_on_connect::before(u.vaults.vault(vid).ok()?, id));
            // A new pointer, whose body the editor showed as it is stored now (else it is saved but
            // not approved: the next connect asks).
            let sets = startup_snippet.is_some_and(|sid| {
                Some(sid) != old.and_then(|h| h.startup_snippet)
                    && u.vaults.vault(vid).is_ok_and(|v| {
                        super::run_on_connect::seen_matches(v, sid, form.startup_seen.as_deref())
                    })
            });
            // The form never carries the one-time-code config; it has its own commands.
            let totp = old.and_then(|h| h.totp.clone());
            let old_proxy = old.and_then(|h| h.proxy.clone());
            let old_env = old.map(|h| h.env.clone());
            let label = form.label.clone();
            u.vaults.vault_mut(vid)?.batch(
                |_| format!("host: save {label}"),
                |v| {
                    let (proxy, stale) = store_proxy(v, &u.keys, form.proxy, old_proxy.as_ref())?;
                    let (env, stale_env) = store_env(v, &u.keys, form.env, old_env.as_ref())?;
                    v.put_host(
                        &folder,
                        Host {
                            totp,
                            id,
                            slug: String::new(),
                            label: form.label,
                            hostname: form.hostname,
                            port: form.port,
                            username,
                            identity,
                            no_identity: form.no_identity,
                            proxy,
                            no_proxy: form.no_proxy,
                            no_startup_snippet: form.no_startup_snippet,
                            jump,
                            env,
                            startup_snippet,
                            tags: form.tags,
                            terminal: form.terminal.map(Into::into),
                            detect_os: form.detect_os,
                            agent_forward: form.agent_forward,
                        },
                    )?;
                    for s in stale.into_iter().chain(stale_env) {
                        v.delete_secret(s)?;
                    }
                    Ok(())
                },
            )?;
            // Still under this lock: approvals come from exactly what was just written.
            super::run_on_connect::host_saved(
                &self.paths.trust,
                u.vaults.vault(vid)?,
                id,
                run_before.as_ref(),
                sets,
            )?;
            Ok(id.to_string())
        })
        .inspect(|_| self.prune_tunnel_runs())
    }

    pub fn delete_host(&self, id: String) -> Result<()> {
        self.delete_hosts(vec![id])
    }

    /// Deletes hosts (duplicates ignored), each with its secrets and its own tunnels, as one
    /// commit, all or nothing (see `Vault::delete_hosts`).
    pub fn delete_hosts(&self, ids: Vec<String>) -> Result<()> {
        if ids.is_empty() || ids.len() > COPY_MAX_ITEMS {
            return Err(AppError::invalid(format!(
                "delete 1 to {COPY_MAX_ITEMS} hosts at a time"
            )));
        }
        let ids = ids
            .iter()
            .map(|s| parse_id(s))
            .collect::<Result<Vec<_>>>()?;
        let res = self.with(|u| {
            let v = u.vaults.single_owner(&ids)?;
            u.vaults.vault_mut(v)?.delete_hosts(&ids)?;
            Ok(())
        });
        // Also after a failure: part of it may have been written.
        self.prune_tunnel_runs();
        res
    }

    pub fn move_host(&self, id: String, to: Vec<String>) -> Result<()> {
        let id = parse_id(&id)?;
        let to = folder(to)?;
        self.with(|u| {
            u.vaults.of_mut(id)?.move_host(id, &to)?;
            Ok(())
        })?;
        // Out of a folder: that folder's tunnels no longer run through it.
        self.prune_tunnel_runs();
        Ok(())
    }

    pub fn move_folder(
        &self,
        vault_id: String,
        from: Vec<String>,
        to_parent: Vec<String>,
    ) -> Result<()> {
        let vid = parse_id(&vault_id)?;
        let (from, to_parent) = (folder(from)?, folder(to_parent)?);
        self.with(|u| {
            u.vaults.vault_mut(vid)?.move_folder(&from, &to_parent)?;
            Ok(())
        })?;
        // Hosts moved together with their folder: its tunnels' runs still apply.
        self.prune_tunnel_runs();
        Ok(())
    }

    pub fn rename_folder(&self, vault_id: String, from: Vec<String>, name: String) -> Result<()> {
        let vid = parse_id(&vault_id)?;
        let from = folder(from)?;
        // The new name is one folder name: no separators, not empty.
        folder(vec![name.clone()])?;
        self.with(|u| {
            u.vaults.vault_mut(vid)?.rename_folder(&from, &name)?;
            Ok(())
        })?;
        self.prune_tunnel_runs();
        Ok(())
    }

    pub fn check_new_folder(&self, vault_id: String, path: Vec<String>) -> Result<()> {
        let vid = parse_id(&vault_id)?;
        let f = folder(path)?;
        self.with(|u| Ok(u.vaults.vault(vid)?.check_new_folder(&f)?))
    }

    pub fn delete_folder(&self, vault_id: String, path: Vec<String>) -> Result<()> {
        let vid = parse_id(&vault_id)?;
        let f = folder(path)?;
        let res = self.with(|u| {
            u.vaults.vault_mut(vid)?.delete_folder(&f)?;
            Ok(())
        });
        // Also after a failure: part of it may have been written.
        self.prune_tunnel_runs();
        res
    }

    /// Copies hosts and folders into `target` (see `Vault::copy_entries`); secrets are re-sealed
    /// in core and never leave it.
    pub fn copy_entries(
        &self,
        vault_id: String,
        hosts: Vec<String>,
        folders: Vec<Vec<String>>,
        target: Vec<String>,
    ) -> Result<()> {
        let vid = parse_id(&vault_id)?;
        let n = hosts.len() + folders.len();
        if n == 0 || n > COPY_MAX_ITEMS {
            return Err(AppError::invalid(format!(
                "copy 1 to {COPY_MAX_ITEMS} items at a time"
            )));
        }
        let hosts = hosts
            .iter()
            .map(|h| parse_id(h))
            .collect::<Result<Vec<_>>>()?;
        let folders = folders
            .into_iter()
            .map(folder)
            .collect::<Result<Vec<_>>>()?;
        let target = folder(target)?;
        hopkeel_core::vault::check_copy_items(&hosts, &folders)?;
        self.with(|u| {
            // Within one vault: a host from another is not found there.
            u.vaults
                .vault_mut(vid)?
                .copy_entries(&hosts, &folders, &target, &u.keys)?;
            Ok(())
        })
    }

    /// Copies or moves hosts and folders between vaults (see
    /// `hopkeel_core::vault::copy_between`), or with a preview mode says what that would bring
    /// and whether it may go ahead, writing nothing; both previews judge the target's write rule
    /// and re-seal, and a move's preview the source's. Secrets are decrypted and re-sealed in
    /// core and never leave it. Both vaults sync after a write (their local-change rounds). A
    /// move leaves a device-local marker until it finishes (`pending_moves`).
    pub fn copy_to_vault(&self, form: CopyToVaultForm, mode: CopyMode) -> Result<CopyToVaultDto> {
        let (fid, tid) = (parse_id(&form.from)?, parse_id(&form.to)?);
        if fid == tid {
            return Err(AppError::invalid(
                "both are the same vault: copy or move inside it",
            ));
        }
        let n = form.hosts.len() + form.folders.len();
        if n == 0 || n + form.also_copy.len() > COPY_MAX_ITEMS {
            return Err(AppError::invalid(format!(
                "copy 1 to {COPY_MAX_ITEMS} items at a time"
            )));
        }
        let parse = |v: &[String]| v.iter().map(|h| parse_id(h)).collect::<Result<Vec<_>>>();
        let hosts = parse(&form.hosts)?;
        let also = parse(&form.also_copy)?;
        let folders = form
            .folders
            .iter()
            .cloned()
            .map(folder)
            .collect::<Result<Vec<_>>>()?;
        let target = folder(form.target.clone())?;
        hopkeel_core::vault::check_copy_items(&hosts, &folders)?;
        // Hosts with a running session: a move keeps the identity they sign in with. Read before
        // the state lock, never inside it.
        let sessions: Vec<EntityId> = crate::state::guard(&self.sessions)
            .values()
            .filter_map(|x| x.host)
            .collect();
        let missing = |u: &crate::state::Unlocked| {
            let gone = if u.vaults.get(fid).is_none() {
                fid
            } else {
                tid
            };
            self.vault_missing(gone)
        };
        let out = self.with(|u| {
            let (Some(a), Some(b)) = (u.vaults.get(fid), u.vaults.get(tid)) else {
                return Err(missing(u));
            };
            let held = held_outside(self, u, &sessions)?;
            // Into Personal, which never asks: only Run on connect approved on this device comes.
            let approved = if a.vault.is_team() && !b.vault.is_team() {
                Some(self.approved_levels(u, fid)?)
            } else {
                None
            };
            let sel = hopkeel_core::vault::Selection {
                hosts: &hosts,
                folders: &folders,
                also: &also,
                held: &held,
                keep_run: approved.as_ref().map(|(h, f)| (h.as_slice(), f.as_slice())),
            };
            let moving = matches!(mode, CopyMode::PreviewMove | CopyMode::Move);
            // A move that would be refused says so now, before anything is written.
            let still = if moving {
                a.vault.may_move_out(&sel)?
            } else {
                vec![]
            };
            let plan = a.vault.plan_copy(&b.vault, &sel, &target, &u.keys)?;
            let digest = readers_digest(&b.vault, &*u.keys, plan.summary());
            let team = b.vault.is_team();
            let waits = team && (plan.summary().secrets > 0 || b.vault.hold_all());
            if let CopyMode::PreviewCopy | CopyMode::PreviewMove = mode {
                return Ok(CopyToVaultDto {
                    encrypted_for: encrypted_for(b, &*u.keys, plan.summary()),
                    readers_digest: digest,
                    waits,
                    deferred: team && moving,
                    ..CopyToVaultDto::new(plan.summary().clone(), still, None)
                });
            }
            // A team target needs the readers the person confirmed (a missing one is refused too).
            if digest.is_some() && form.readers_digest != digest {
                return Err(AppError::new(READERS_CHANGED_KIND, READERS_CHANGED));
            }
            // It holds the decrypted secrets: dropped now; the copy plans again under this lock.
            drop(plan);
            let (from_name, to_name) = (a.vault.name().to_owned(), b.vault.name().to_owned());
            let mut marker = moving.then(|| PendingMoveDto {
                id: EntityId::new().to_string(),
                from: form.from.clone(),
                from_name,
                to: form.to.clone(),
                to_name: to_name.clone(),
                hosts: form.hosts.clone(),
                folders: form.folders.clone(),
                moved: 0,
                change: None,
                stuck: None,
                source_at: None,
                copied: vec![],
            });
            // Written before the copy: a crash after it leaves a trace (offered at unlock).
            if let Some(m) = &marker {
                self.put_move(fid, m)?;
            }
            let forget = |m: &Option<PendingMoveDto>| {
                if let Some(m) = m {
                    self.drop_move(fid, &m.id);
                }
            };
            let Some((a, b)) = u.vaults.pair_mut(fid, tid) else {
                forget(&marker);
                return Err(AppError::invalid("unknown vault"));
            };
            let o = match hopkeel_core::vault::copy_between(a, b, &sel, &target, &u.keys, false) {
                Ok(o) => o,
                Err(e) => {
                    forget(&marker);
                    return Err(e.into());
                }
            };
            let change = b.store().and_then(|st| st.head().ok().flatten());
            // The moved hosts and their copies (not those copied along: they never go).
            let pairs: Vec<CopyPairDto> = o
                .summary
                .copies
                .iter()
                .filter(|(orig, _)| !also.contains(orig))
                .map(|(orig, copy)| CopyPairDto {
                    original: orig.to_string(),
                    copy: copy.to_string(),
                })
                .collect();
            let mut dto = CopyToVaultDto {
                waits,
                ..CopyToVaultDto::new(o.summary, still, None)
            };
            let Some(m) = marker.as_mut() else {
                return Ok(dto);
            };
            m.change = change.map(|c| c.0);
            m.source_at = a
                .store()
                .and_then(|st| st.head().ok().flatten())
                .map(|c| c.0);
            m.copied = pairs;
            m.moved = dto
                .hosts
                .saturating_sub(u32::try_from(also.len()).unwrap_or(u32::MAX));
            if team {
                // Into a team vault the originals stay until the copy has gone out
                // (`settle_moves`); a Discard of it leaves them where they are. A marker that
                // can't be updated reads as unfinished at the next unlock.
                let _ = self.put_move(fid, m);
                dto.deferred = true;
                return Ok(dto);
            }
            // Into Personal the copy is safe at once: the originals go now.
            let _ = self.put_move(fid, m);
            dto.kept = match self.remove_originals(u, fid, m, &sessions, false) {
                super::moves::Removed::Done(_) => None,
                super::moves::Removed::Stuck(why) => Some(why),
                super::moves::Removed::Later => Some(format!(
                    "Copied to {to_name}; the originals are still in {}.",
                    m.from_name
                )),
            };
            Ok(dto)
        })?;
        if let CopyMode::Copy | CopyMode::Move = mode {
            self.prune_tunnel_runs();
        }
        Ok(out)
    }

    /// Every folder of vault `vault_id` a copy or move could land in (the top level, every folder
    /// it holds, and `extra`: folders that exist only in the Hosts tab), each with why this
    /// device may not add hosts there, as that vault's peers would judge it (see
    /// `Vault::may_write_into`). One call per vault for the picker; nothing is written.
    pub fn copy_destinations(
        &self,
        vault_id: String,
        extra: Vec<Vec<String>>,
    ) -> Result<Vec<DestinationDto>> {
        let vid = parse_id(&vault_id)?;
        if extra.len() > COPY_MAX_ITEMS {
            return Err(AppError::invalid("too many folders"));
        }
        let extra = extra.into_iter().map(folder).collect::<Result<Vec<_>>>()?;
        self.with(|u| {
            let v = u.vaults.vault(vid).map_err(|_| self.vault_missing(vid))?;
            let mut all: std::collections::BTreeSet<hopkeel_core::model::FolderPath> =
                v.folder_paths().into_iter().collect();
            all.extend(extra);
            let root = folder(vec![])?;
            Ok(std::iter::once(root)
                .chain(all)
                .map(|f| DestinationDto {
                    path: f.segments().to_vec(),
                    refused: v
                        .may_write_into(&f)
                        .err()
                        .map(|e| AppError::from(e).message),
                })
                .collect())
        })
    }

    pub fn get_folder_settings(
        &self,
        vault_id: String,
        path: Vec<String>,
    ) -> Result<FolderSettingsForm> {
        let vid = parse_id(&vault_id)?;
        let path = folder(path)?;
        self.with(|u| {
            let s = u
                .vaults
                .vault(vid)?
                .folder_settings(&path)
                .cloned()
                .unwrap_or_default();
            Ok(FolderSettingsForm {
                identity: s.identity.map(|i| i.to_string()),
                no_identity: s.no_identity,
                jump: strs(&s.jump),
                env: s.env.as_ref().map(load_env),
                startup_snippet: s
                    .startup_snippet
                    .filter(|_| !s.no_startup_snippet)
                    .map(|i| i.to_string()),
                terminal: s.terminal.map(Into::into),
                detect_os: s.detect_os,
                agent_forward: s.agent_forward,
                proxy: s.proxy.as_ref().map(ProxyForm::load),
                no_proxy: s.no_proxy,
                no_startup_snippet: s.no_startup_snippet,
                startup_seen: None,
            })
        })
    }

    pub fn save_folder_settings(
        &self,
        vault_id: String,
        path: Vec<String>,
        form: FolderSettingsForm,
    ) -> Result<()> {
        let vid = parse_id(&vault_id)?;
        let path = folder(path)?;
        let seen = form.startup_seen.clone();
        let identity = opt_id(form.identity)?;
        if identity.is_some() && form.no_identity {
            return Err(AppError::invalid("choose an identity or none, not both"));
        }
        let jump = ids(form.jump)?;
        let startup_snippet = opt_id(form.startup_snippet)?;
        check_snippet_choice(startup_snippet, form.no_startup_snippet)?;
        check_proxy(&form.proxy, form.no_proxy)?;
        form.env.as_ref().map(check_env).transpose()?;
        self.with(|u| {
            let v = u.vaults.vault(vid)?;
            check_refs(v, identity, &jump, startup_snippet)?;
            let old = v.folder_settings(&path);
            // Under this lock: the form sets a new pointer, and the body it showed is the one
            // stored now (a teammate's change synced in meanwhile is saved, not approved).
            let sets = startup_snippet.is_some_and(|sid| {
                Some(sid) != old.and_then(|s| s.startup_snippet)
                    && super::run_on_connect::seen_matches(v, sid, seen.as_deref())
            });
            let totp = old.and_then(|s| s.totp.clone());
            let old_proxy = old.and_then(|s| s.proxy.clone());
            let old_env = old.and_then(|s| s.env.clone());
            u.vaults.vault_mut(vid)?.batch(
                |_| "folder: settings".to_string(),
                |v| {
                    let (proxy, stale) = store_proxy(v, &u.keys, form.proxy, old_proxy.as_ref())?;
                    let (env, stale_env) =
                        store_env(v, &u.keys, form.env.unwrap_or_default(), old_env.as_ref())?;
                    v.put_folder_settings(
                        &path,
                        FolderSettings {
                            totp,
                            identity,
                            no_identity: form.no_identity,
                            proxy,
                            no_proxy: form.no_proxy,
                            no_startup_snippet: form.no_startup_snippet,
                            jump,
                            env: (!env.is_empty()).then_some(env),
                            startup_snippet,
                            terminal: form.terminal.map(Into::into),
                            detect_os: form.detect_os,
                            agent_forward: form.agent_forward,
                        },
                    )?;
                    for s in stale.into_iter().chain(stale_env) {
                        v.delete_secret(s)?;
                    }
                    Ok(())
                },
            )?;
            // This device set the folder's pointer: the hosts it reaches now are approved here,
            // under this same lock.
            if let (true, Some(sid)) = (sets, startup_snippet) {
                super::run_on_connect::folder_saved(
                    &self.paths.trust,
                    u.vaults.vault(vid)?,
                    &path,
                    sid,
                )?;
            }
            Ok(())
        })
    }

    /// The sealed value of variable `name` that `owner` sets itself, for `copy_env_value` (P100: it stays in Rust).
    pub fn sealed_env_value(&self, owner: EnvOwner, name: String) -> Result<SecretString> {
        enum Owner {
            Host(EntityId),
            Folder(EntityId, FolderPath),
        }
        let owner = match owner {
            EnvOwner::Host(h) => Owner::Host(parse_id(&h)?),
            EnvOwner::Folder { vault_id, path } => {
                Owner::Folder(parse_id(&vault_id)?, folder(path)?)
            }
        };
        self.with(|u| {
            let env = match &owner {
                Owner::Host(h) => u.vaults.find_host(*h)?.map(|(_, h)| &h.env),
                Owner::Folder(v, f) => u
                    .vaults
                    .vault(*v)?
                    .folder_settings(f)
                    .and_then(|s| s.env.as_ref()),
            };
            let id = env
                .and_then(|e| e.get(&name))
                .and_then(EnvValue::sealed_id)
                .ok_or_else(|| AppError::not_found("no saved sealed value by that name"))?;
            // The sealed value lives in the vault that holds the host or the folder.
            let v = match &owner {
                Owner::Host(h) => u.vaults.of_host(*h)?,
                Owner::Folder(v, _) => u.vaults.vault(*v)?,
            };
            Ok(v.get_secret(id, &u.keys)?)
        })
    }

    pub fn list_identities(&self) -> Result<Vec<IdentitySummary>> {
        self.with(|u| {
            Ok(u.vaults
                .iter()
                .flat_map(|o| o.vault.identities().map(move |i| (&o.vault, i)))
                .map(|(v, i)| IdentitySummary {
                    id: i.id.to_string(),
                    vault_id: v.id().to_string(),
                    label: i.label.clone(),
                    username: i.username.clone(),
                    auth_type: auth_type(&i.auth),
                })
                .collect())
        })
    }

    pub fn get_identity(&self, id: String) -> Result<IdentityView> {
        let id = parse_id(&id)?;
        self.with(|u| {
            let (_, i) = u
                .vaults
                .find_identity(id)?
                .ok_or_else(|| AppError::not_found("identity"))?;
            Ok(IdentityView {
                id: i.id.to_string(),
                label: i.label.clone(),
                username: i.username.clone(),
                auth_type: auth_type(&i.auth),
                key_id: match i.auth {
                    AuthMethod::Key { key } => Some(key.to_string()),
                    _ => None,
                },
                has_password: matches!(i.auth, AuthMethod::Password { .. }),
            })
        })
    }

    /// `save_identity_expecting` with no key expectation (tests that did not load the identity).
    #[cfg(test)]
    pub fn save_identity(&self, form: IdentityForm) -> Result<String> {
        self.save_identity_expecting(form, None)
    }

    /// One commit: the sealed password (if any), the identity, and removal of a password
    /// secret it no longer uses. An edit of an identity deleted meanwhile is `NotFound`.
    ///
    /// `expected_key` is the key id the editor loaded. A key-identity save that would write that
    /// key back over a different stored one (a rotation switched it while the editor was open)
    /// is refused with `Conflict`, so a stale editor never reverts every host on the identity to
    /// the retired key. Submitting another key than the loaded one is a deliberate choice and
    /// goes through.
    pub fn save_identity_expecting(
        &self,
        form: IdentityForm,
        expected_key: Option<String>,
    ) -> Result<String> {
        let IdentityForm {
            id,
            label,
            username,
            auth_type,
            password,
            key_id,
            vault_id,
        } = form;
        // Wrapped at once; the IPC layer's own copy of the request is outside our reach.
        let password = password.filter(|p| !p.is_empty()).map(SecretString::from);
        let id = opt_id(id)?;
        let key_id = opt_id(key_id)?;
        let expected_key = opt_id(expected_key)?;
        if label.trim().is_empty() || username.trim().is_empty() {
            return Err(AppError::invalid("label and username are required"));
        }
        self.with(|u| {
            let vid = match id {
                Some(i) => u
                    .vaults
                    .find_identity(i)?
                    .map(|(v, _)| v)
                    .ok_or_else(|| AppError::not_found("this identity was deleted"))?,
                None => create_vault(vault_id.as_deref())?,
            };
            let v = u.vaults.vault(vid)?;
            let old = id.and_then(|i| v.identity(i)).map(|i| i.auth.clone());
            let stored_key = match &old {
                Some(AuthMethod::Key { key }) => Some(*key),
                _ => None,
            };
            if auth_type == AuthType::Key
                && expected_key.is_some()
                && key_id == expected_key
                && stored_key != expected_key
            {
                return Err(AppError::new(
                    "Conflict",
                    "This identity's key was rotated; reopen it",
                ));
            }
            let totp = id.and_then(|i| v.identity(i)?.totp.clone());
            let old_secret = match old {
                Some(AuthMethod::Password { secret }) => Some(secret),
                _ => None,
            };
            if auth_type == AuthType::Key && key_id.is_none_or(|k| v.key(k).is_none()) {
                return Err(AppError::invalid("choose an existing key"));
            }
            if auth_type == AuthType::Password && password.is_none() && old_secret.is_none() {
                return Err(AppError::invalid("a password is required"));
            }
            let recipients = [u.keys.device_recipient(), u.keys.recovery_recipient()];
            let id = id.unwrap_or_else(EntityId::new);
            let verb = if old.is_some() { "update" } else { "add" };
            u.vaults.vault_mut(vid)?.batch(
                |slug: &String| format!("identity: {verb} {slug}"),
                |v| {
                    let auth = match auth_type {
                        AuthType::Password => match password {
                            Some(p) => AuthMethod::Password {
                                secret: v.put_secret(p, &recipients)?.0,
                            },
                            #[expect(
                                clippy::expect_used,
                                reason = "a password identity without a new or old secret was rejected above"
                            )]
                            None => AuthMethod::Password {
                                secret: old_secret.expect("checked above"),
                            },
                        },
                        #[expect(
                            clippy::expect_used,
                            reason = "a key identity without a key id was rejected above"
                        )]
                        AuthType::Key => AuthMethod::Key {
                            key: key_id.expect("checked above"),
                        },
                        AuthType::Agent => AuthMethod::Agent,
                        AuthType::KeyboardInteractive => AuthMethod::KeyboardInteractive,
                        AuthType::None => AuthMethod::None,
                    };
                    let replaced =
                        old_secret.filter(|s| auth != AuthMethod::Password { secret: *s });
                    v.put_identity(Identity {
                        totp,
                        id,
                        slug: String::new(),
                        label,
                        username,
                        auth,
                    })?;
                    if let Some(s) = replaced {
                        v.delete_secret(s)?;
                    }
                    Ok(v.identity(id).map(|i| i.slug.clone()).unwrap_or_default())
                },
            )?;
            Ok(id.to_string())
        })
    }
}

#[tauri::command]
#[specta::specta]
pub async fn list_hosts(state: State<'_, Arc<AppState>>) -> Result<Vec<HostSummary>> {
    blocking(state.inner(), move |s| s.list_hosts()).await
}

#[tauri::command]
#[specta::specta]
pub async fn get_host(state: State<'_, Arc<AppState>>, id: String) -> Result<HostForm> {
    blocking(state.inner(), move |s| s.get_host(id)).await
}

/// Returns the host id (new or existing).
#[tauri::command]
#[specta::specta]
pub async fn save_host(state: State<'_, Arc<AppState>>, form: HostForm) -> Result<String> {
    blocking(state.inner(), move |s| s.save_host(form)).await
}

#[tauri::command]
#[specta::specta]
pub async fn export_ssh_config(
    state: State<'_, Arc<AppState>>,
    host_ids: Vec<String>,
    path: String,
) -> Result<ExportReportDto> {
    blocking(state.inner(), move |s| s.export_ssh_config(host_ids, path)).await
}

#[tauri::command]
#[specta::specta]
pub async fn delete_host(state: State<'_, Arc<AppState>>, id: String) -> Result<()> {
    blocking(state.inner(), move |s| s.delete_host(id)).await
}

#[tauri::command]
#[specta::specta]
pub async fn move_host(
    state: State<'_, Arc<AppState>>,
    id: String,
    folder: Vec<String>,
) -> Result<()> {
    blocking(state.inner(), move |s| s.move_host(id, folder)).await
}

#[tauri::command]
#[specta::specta]
pub async fn move_folder(
    state: State<'_, Arc<AppState>>,
    vault_id: String,
    from: Vec<String>,
    to_parent: Vec<String>,
) -> Result<()> {
    blocking(state.inner(), move |s| {
        s.move_folder(vault_id, from, to_parent)
    })
    .await
}

/// Deletes hosts (the selection), with their own secrets and tunnels, as one commit.
#[tauri::command]
#[specta::specta]
pub async fn delete_hosts(state: State<'_, Arc<AppState>>, ids: Vec<String>) -> Result<()> {
    blocking(state.inner(), move |s| s.delete_hosts(ids)).await
}

/// Renames folder `from` to `name` in its parent (hosts, settings and tunnels with it).
#[tauri::command]
#[specta::specta]
pub async fn rename_folder(
    state: State<'_, Arc<AppState>>,
    vault_id: String,
    from: Vec<String>,
    name: String,
) -> Result<()> {
    blocking(state.inner(), move |s| {
        s.rename_folder(vault_id, from, name)
    })
    .await
}

/// Whether `name` is allowed for a new or renamed folder (core's strict rule); the error says why not.
#[tauri::command]
#[specta::specta]
pub fn check_folder_name(name: String) -> Result<()> {
    Ok(hopkeel_core::vault::paths::validate_new_segment(&name)?)
}

/// Whether a folder at `path` may be created now: core's whole new-folder rule (`Vault::check_new_folder`), so the
/// New folder dialog also refuses a name that differs only in case from a sibling. The error says why not.
#[tauri::command]
#[specta::specta]
pub async fn check_new_folder(
    state: State<'_, Arc<AppState>>,
    vault_id: String,
    path: Vec<String>,
) -> Result<()> {
    blocking(state.inner(), move |s| s.check_new_folder(vault_id, path)).await
}

/// Deletes a folder with its hosts, nested folders, their secrets and tunnels, as one commit.
#[tauri::command]
#[specta::specta]
pub async fn delete_folder(
    state: State<'_, Arc<AppState>>,
    vault_id: String,
    path: Vec<String>,
) -> Result<()> {
    blocking(state.inner(), move |s| s.delete_folder(vault_id, path)).await
}

/// Cut / Copy / Paste's Copy: duplicates `hosts` and `folders` into `target` as one commit.
#[tauri::command]
#[specta::specta]
pub async fn copy_entries(
    state: State<'_, Arc<AppState>>,
    vault_id: String,
    hosts: Vec<String>,
    folders: Vec<Vec<String>>,
    target: Vec<String>,
) -> Result<()> {
    blocking(state.inner(), move |s| {
        s.copy_entries(vault_id, hosts, folders, target)
    })
    .await
}

/// Where the unfinished-move marker of moves out of vault `from` lives (device-local, beside its
/// trust file; removed with the vault).
pub(crate) fn pending_move_path(trust: &std::path::Path, from: EntityId) -> std::path::PathBuf {
    trust.join(format!("{from}.pending-move.toml"))
}

/// What uses the vaults' identities from outside them, so a move keeps those: a team vault's sync
/// sign-in (device-local registry), and the hosts with a running session. Hopkeel never loads a
/// key into the ssh agent, so there is nothing to find there.
pub(super) fn held_outside(
    s: &AppState,
    u: &crate::state::Unlocked,
    sessions: &[EntityId],
) -> Result<Vec<hopkeel_core::vault::Held>> {
    use hopkeel_core::vault::Held;
    let reg = crate::registry::Registry::load(&s.paths.registry)?;
    let mut out: Vec<Held> = reg
        .vaults
        .iter()
        .filter_map(|e| match e.auth {
            crate::registry::Auth::Identity { id } => {
                let name = u
                    .vaults
                    .get(e.id)
                    .map_or_else(|| "a team vault".to_owned(), |o| o.vault.name().to_owned());
                Some(Held::Identity {
                    id,
                    why: format!("it signs in to {name}'s sync"),
                })
            }
            _ => None,
        })
        .collect();
    out.extend(sessions.iter().map(|&host| Held::Session { host }));
    Ok(out)
}

/// Copies or moves hosts and folders between vaults, or previews it; see
/// `AppState::copy_to_vault`.
#[tauri::command]
#[specta::specta]
pub async fn copy_to_vault(
    state: State<'_, Arc<AppState>>,
    form: CopyToVaultForm,
    mode: CopyMode,
) -> Result<CopyToVaultDto> {
    blocking(state.inner(), move |s| s.copy_to_vault(form, mode)).await
}

/// Moves between vaults that haven't finished; `clear` (a move id) forgets that one first (Keep
/// both).
#[tauri::command]
#[specta::specta]
pub async fn pending_moves(
    state: State<'_, Arc<AppState>>,
    clear: Option<String>,
) -> Result<Vec<PendingMoveDto>> {
    blocking(state.inner(), move |s| s.pending_moves(clear)).await
}

/// Every folder of a vault a copy or move could land in, each with why this device may not add
/// hosts there (the picker's greyed folders); one call per vault.
#[tauri::command]
#[specta::specta]
pub async fn copy_destinations(
    state: State<'_, Arc<AppState>>,
    vault_id: String,
    extra: Vec<Vec<String>>,
) -> Result<Vec<DestinationDto>> {
    blocking(state.inner(), move |s| s.copy_destinations(vault_id, extra)).await
}

/// Finish: removes an unfinished move's originals now, if its copy is safe (else says why).
#[tauri::command]
#[specta::specta]
pub async fn finish_move(state: State<'_, Arc<AppState>>, id: String) -> Result<Option<String>> {
    blocking(state.inner(), move |s| s.finish_move(&id)).await
}

#[tauri::command]
#[specta::specta]
pub async fn get_folder_settings(
    state: State<'_, Arc<AppState>>,
    vault_id: String,
    folder: Vec<String>,
) -> Result<FolderSettingsForm> {
    blocking(state.inner(), move |s| {
        s.get_folder_settings(vault_id, folder)
    })
    .await
}

#[tauri::command]
#[specta::specta]
pub async fn save_folder_settings(
    state: State<'_, Arc<AppState>>,
    vault_id: String,
    folder: Vec<String>,
    form: FolderSettingsForm,
) -> Result<()> {
    blocking(state.inner(), move |s| {
        s.save_folder_settings(vault_id, folder, form)
    })
    .await
}

#[tauri::command]
#[specta::specta]
pub async fn list_identities(state: State<'_, Arc<AppState>>) -> Result<Vec<IdentitySummary>> {
    blocking(state.inner(), move |s| s.list_identities()).await
}

#[tauri::command]
#[specta::specta]
pub async fn get_identity(state: State<'_, Arc<AppState>>, id: String) -> Result<IdentityView> {
    blocking(state.inner(), move |s| s.get_identity(id)).await
}

/// Returns the identity id. A given password is sealed at once and never returned.
/// `expected_key`: the key id the editor loaded (see `AppState::save_identity_expecting`).
#[tauri::command]
#[specta::specta]
pub async fn save_identity(
    state: State<'_, Arc<AppState>>,
    form: IdentityForm,
    expected_key: Option<String>,
) -> Result<String> {
    blocking(state.inner(), move |s| {
        s.save_identity_expecting(form, expected_key)
    })
    .await
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::state::test_support::*;

    /// A personal host in prod/ with a proxy password, and an empty team vault this person
    /// administers: (temp dirs, state, host id, team id).
    async fn personal_and_team() -> (
        (tempfile::TempDir, tempfile::TempDir),
        Arc<AppState>,
        String,
        String,
    ) {
        use crate::commands::vaults::tests::{app, bare, emitter, form};
        let (r, url) = bare();
        let (d, s) = app().await;
        let t = s
            .create_team_vault(emitter(), "ARIA".into(), form(&url))
            .await
            .unwrap();
        let mut f = host_form("gpu-1").in_vault(&s);
        f.proxy = Some(ProxyForm {
            kind: ProxyType::Socks5,
            host: "proxy.example.com".into(),
            port: 1080,
            username: Some("me".into()),
            password: Some("pr0xy-s3cret".into()),
            has_password: false,
        });
        let id = s.save_host(f).unwrap();
        ((r, d), s, id, t.id)
    }

    fn cf(
        from: &str,
        hosts: &[&str],
        folders: &[&[&str]],
        to: &str,
        target: &[&str],
    ) -> CopyToVaultForm {
        let v = |x: &[&str]| x.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        CopyToVaultForm {
            from: from.into(),
            hosts: v(hosts),
            folders: folders.iter().map(|f| v(f)).collect(),
            also_copy: vec![],
            to: to.into(),
            target: v(target),
            readers_digest: None,
        }
    }

    /// A copy or move as the confirm sends it: its preview first, then the write with the readers
    /// the preview named (a team target requires them).
    fn go(s: &AppState, mut f: CopyToVaultForm, mode: CopyMode) -> Result<CopyToVaultDto> {
        let preview = if mode == CopyMode::Move {
            CopyMode::PreviewMove
        } else {
            CopyMode::PreviewCopy
        };
        f.readers_digest = s.copy_to_vault(f.clone(), preview)?.readers_digest;
        s.copy_to_vault(f, mode)
    }

    /// Runs a sync round of `vault` now.
    async fn sync_now(s: &Arc<AppState>, vault: &str) {
        use crate::commands::vaults::tests::emitter;
        crate::sync_service::round(
            s,
            emitter(),
            parse_id(vault).unwrap(),
            crate::sync_service::Op::SyncNow,
        )
        .await
        .unwrap();
    }

    /// The labels of `vault`'s hosts.
    fn labels_in(s: &AppState, vault: &str) -> Vec<String> {
        s.list_hosts()
            .unwrap()
            .into_iter()
            .filter(|h| h.vault_id == vault)
            .map(|h| h.label)
            .collect()
    }

    /// Owner R3 review F1: a move into a team vault copies now and removes the originals only once
    /// the copy has gone out. Ready to send says so; Send then removes them.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_move_into_a_team_vault_removes_the_originals_once_sent() {
        use crate::commands::vaults::tests::emitter;
        let (_d, s, _, tid) = personal_and_team().await;
        let p = pv(&s);
        sync_now(&s, &tid).await;
        let pre = s
            .copy_to_vault(
                cf(&p, &[], &[&["prod"]], &tid, &["aria"]),
                CopyMode::PreviewMove,
            )
            .unwrap();
        assert!(pre.deferred && pre.waits, "{pre:?}");
        let done = go(
            &s,
            cf(&p, &[], &[&["prod"]], &tid, &["aria"]),
            CopyMode::Move,
        )
        .unwrap();
        assert!(done.deferred && done.kept.is_none(), "{done:?}");
        // Both: the originals stay in Personal until the copy is sent.
        assert_eq!(labels_in(&s, &p), ["gpu-1"]);
        assert_eq!(labels_in(&s, &tid), ["gpu-1"]);
        let moves = s.pending_moves(None).unwrap();
        assert_eq!(moves.len(), 1);
        assert!(moves[0].change.is_some() && moves[0].stuck.is_none());
        // A round of either vault doesn't remove them while the copy waits.
        sync_now(&s, &tid).await;
        assert_eq!(labels_in(&s, &p), ["gpu-1"]);
        let rows = s.ready_to_send(&tid).unwrap();
        assert_eq!(rows.len(), 1);
        assert_eq!(
            rows[0].text,
            "Move: 1 host from personal (originals removed once sent)"
        );
        // Send: the copy goes out, and the originals go.
        s.send_changes(emitter(), &tid, &rows[0].id).await.unwrap();
        assert_eq!(labels_in(&s, &p), Vec::<String>::new());
        assert_eq!(labels_in(&s, &tid), ["gpu-1"]);
        assert_eq!(s.pending_moves(None).unwrap(), vec![]);
    }

    /// Owner R3 review R1-1: while the copy waits to be sent, the originals stay editable. What
    /// changes in them meanwhile was never copied: Send removes nothing, the move is stuck naming
    /// it, and Finish removes only the unchanged rest.
    #[tokio::test(flavor = "multi_thread")]
    async fn what_changes_while_a_move_waits_survives_send() {
        use crate::commands::vaults::tests::emitter;
        for case in [
            "a host added",
            "a sealed password changed",
            "a key replaced",
        ] {
            let (_d, s, id, tid) = personal_and_team().await;
            let p = pv(&s);
            // gpu-1 signs in with an identity and its key; web stays in Personal (another folder).
            let k1 = s.generate_key("k1".into(), None, None, p.clone()).unwrap();
            let ident = s
                .save_identity(IdentityForm {
                    vault_id: Some(p.clone()),
                    id: None,
                    label: "ops".into(),
                    username: "root".into(),
                    auth_type: AuthType::Key,
                    password: None,
                    key_id: Some(k1.id.clone()),
                })
                .unwrap();
            let mut f = s.get_host(id.clone()).unwrap();
            f.identity = Some(ident.clone());
            s.save_host(f).unwrap();
            sync_now(&s, &tid).await;
            go(
                &s,
                cf(&p, &[], &[&["prod"]], &tid, &["aria"]),
                CopyMode::Move,
            )
            .unwrap();
            match case {
                "a host added" => {
                    s.save_host(host_form("gpu-2").in_vault(&s)).unwrap();
                }
                "a sealed password changed" => {
                    let mut f = s.get_host(id.clone()).unwrap();
                    f.proxy = f.proxy.map(|x| ProxyForm {
                        password: Some("n3w-s3cret".into()),
                        ..x
                    });
                    s.save_host(f).unwrap();
                }
                _ => {
                    let k2 = s.generate_key("k2".into(), None, None, p.clone()).unwrap();
                    s.save_identity(IdentityForm {
                        vault_id: None,
                        id: Some(ident.clone()),
                        label: "ops".into(),
                        username: "root".into(),
                        auth_type: AuthType::Key,
                        password: None,
                        key_id: Some(k2.id),
                    })
                    .unwrap();
                }
            }
            let rows = s.ready_to_send(&tid).unwrap();
            s.send_changes(emitter(), &tid, &rows[0].id).await.unwrap();
            assert!(
                labels_in(&s, &p).contains(&"gpu-1".to_string()),
                "{case}: nothing removed"
            );
            let ms = s.pending_moves(None).unwrap();
            assert_eq!(ms.len(), 1, "{case}");
            let why = ms[0].stuck.clone().unwrap_or_default();
            assert!(
                why.contains("changed in personal since the move"),
                "{case}: {why}"
            );
            // Finish: the unchanged rest goes; what changed stays, named.
            let note = s.finish_move(&ms[0].id).unwrap().unwrap_or_default();
            assert!(note.starts_with("Kept in personal: "), "{case}: {note}");
            assert_eq!(s.pending_moves(None).unwrap(), vec![], "{case}");
            let left = labels_in(&s, &p);
            match case {
                "a host added" => assert_eq!(left, ["gpu-2"], "{case}"),
                "a sealed password changed" => assert_eq!(left, ["gpu-1"], "{case}"),
                _ => {
                    assert_eq!(left, Vec::<String>::new(), "{case}");
                    assert!(s.list_identities().unwrap().iter().any(|i| i.id == ident));
                }
            }
        }
    }

    /// Owner R3 review R2-1: the person deleted the copy in the target before sending. Send must
    /// not remove the original: it stays, and the move is stuck naming it. Finish keeps it too.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_move_whose_copy_was_deleted_keeps_the_original() {
        use crate::commands::vaults::tests::emitter;
        let (_d, s, id, tid) = personal_and_team().await;
        let p = pv(&s);
        sync_now(&s, &tid).await;
        go(
            &s,
            cf(&p, &[], &[&["prod"]], &tid, &["aria"]),
            CopyMode::Move,
        )
        .unwrap();
        let m = s.pending_moves(None).unwrap().remove(0);
        assert_eq!(m.copied.len(), 1);
        assert_eq!(m.copied[0].original, id);
        s.delete_hosts(vec![m.copied[0].copy.clone()]).unwrap();
        let rows = s.ready_to_send(&tid).unwrap();
        let last = rows.last().unwrap().id.clone();
        s.send_changes(emitter(), &tid, &last).await.unwrap();
        assert_eq!(labels_in(&s, &tid), Vec::<String>::new());
        assert_eq!(labels_in(&s, &p), ["gpu-1"], "the original stays");
        let why = s.pending_moves(None).unwrap()[0]
            .stuck
            .clone()
            .unwrap_or_default();
        assert!(
            why.starts_with("The copy of gpu-1 is no longer in ARIA"),
            "{why}"
        );
        // Finish removes only what has a copy: gpu-1 stays.
        s.finish_move(&m.id).unwrap();
        assert_eq!(labels_in(&s, &p), ["gpu-1"]);
        assert_eq!(s.pending_moves(None).unwrap(), vec![]);
    }

    /// Review R2-2: a move recorded without a snapshot is never settled by itself.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_move_without_a_snapshot_waits_for_the_person() {
        use crate::commands::vaults::tests::emitter;
        let (_d, s, _, tid) = personal_and_team().await;
        let p = pv(&s);
        sync_now(&s, &tid).await;
        go(
            &s,
            cf(&p, &[], &[&["prod"]], &tid, &["aria"]),
            CopyMode::Move,
        )
        .unwrap();
        let m = s.pending_moves(None).unwrap().remove(0);
        s.put_move(
            parse_id(&p).unwrap(),
            &PendingMoveDto {
                source_at: None,
                copied: vec![],
                ..m.clone()
            },
        )
        .unwrap();
        let rows = s.ready_to_send(&tid).unwrap();
        s.send_changes(emitter(), &tid, &rows[0].id).await.unwrap();
        assert_eq!(
            labels_in(&s, &p),
            ["gpu-1"],
            "nothing removed without a snapshot"
        );
        let left = s.pending_moves(None).unwrap();
        assert!(left[0]
            .stuck
            .as_deref()
            .unwrap_or_default()
            .contains("older build"));
        assert_eq!(s.finish_move(&m.id).unwrap_err().kind, "InvalidInput");
    }

    /// Owner R3 review R1-2: a change rewritten under another id (re-encryption, squash) that
    /// still holds the copies is not a discard: the move is stuck, and Finish works once the
    /// copies have gone out.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_rewritten_copy_is_not_taken_for_a_discard() {
        use crate::commands::vaults::tests::emitter;
        let (_d, s, _, tid) = personal_and_team().await;
        let p = pv(&s);
        sync_now(&s, &tid).await;
        go(
            &s,
            cf(&p, &[], &[&["prod"]], &tid, &["aria"]),
            CopyMode::Move,
        )
        .unwrap();
        let from = parse_id(&p).unwrap();
        let m = s.pending_moves(None).unwrap().remove(0);
        assert_eq!(m.copied.len(), 1);
        assert!(m.source_at.is_some());
        // As if a re-encryption gave the copy's change a new id.
        s.put_move(
            from,
            &PendingMoveDto {
                change: Some("0".repeat(40)),
                ..m.clone()
            },
        )
        .unwrap();
        s.settle_moves();
        let now = s.pending_moves(None).unwrap();
        assert!(
            now[0]
                .stuck
                .as_deref()
                .unwrap_or_default()
                .contains("can't tell"),
            "{now:?}"
        );
        assert_eq!(labels_in(&s, &p), ["gpu-1"]);
        assert_eq!(
            s.finish_move(&m.id).unwrap_err().kind,
            "InvalidInput",
            "not out yet"
        );
        // Once the copies are in the remote's main, Finish removes the originals.
        let rows = s.ready_to_send(&tid).unwrap();
        s.send_changes(emitter(), &tid, &rows[0].id).await.unwrap();
        s.finish_move(&m.id).unwrap();
        assert_eq!(labels_in(&s, &p), Vec::<String>::new());
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_discarded_move_keeps_the_originals() {
        let (_d, s, _, tid) = personal_and_team().await;
        let p = pv(&s);
        sync_now(&s, &tid).await;
        go(
            &s,
            cf(&p, &[], &[&["prod"]], &tid, &["aria"]),
            CopyMode::Move,
        )
        .unwrap();
        let rows = s.ready_to_send(&tid).unwrap();
        s.discard_waiting(&tid, &rows[0].id).unwrap();
        assert_eq!(
            labels_in(&s, &p),
            ["gpu-1"],
            "the originals were never touched"
        );
        assert_eq!(labels_in(&s, &tid), Vec::<String>::new());
        assert_eq!(s.pending_moves(None).unwrap(), vec![]);
        // Later rounds leave them be.
        sync_now(&s, &tid).await;
        assert_eq!(labels_in(&s, &p), ["gpu-1"]);
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_team_to_team_move_keeps_the_originals_until_the_copy_is_sent() {
        use crate::commands::vaults::tests::{bare, emitter, form};
        let (_d, s, _, a) = personal_and_team().await;
        let (_rb, url_b) = bare();
        let b = s
            .create_team_vault(emitter(), "Infra".into(), form(&url_b))
            .await
            .unwrap()
            .id;
        let p = pv(&s);
        sync_now(&s, &a).await;
        sync_now(&s, &b).await;
        // gpu-1 lands in team A (sent), then moves from A to B.
        go(&s, cf(&p, &[], &[&["prod"]], &a, &[]), CopyMode::Copy).unwrap();
        let rows = s.ready_to_send(&a).unwrap();
        let last = rows.last().unwrap().id.clone();
        s.send_changes(emitter(), &a, &last).await.unwrap();
        go(&s, cf(&a, &[], &[&["prod"]], &b, &[]), CopyMode::Move).unwrap();
        // A's round doesn't send a removal: A still holds gpu-1 while B's copy waits.
        sync_now(&s, &a).await;
        assert_eq!(labels_in(&s, &a), ["gpu-1"]);
        assert!(s.ready_to_send(&a).unwrap().is_empty());
        let rows = s.ready_to_send(&b).unwrap();
        assert_eq!(
            rows[0].text,
            "Move: 1 host from ARIA (originals removed once sent)"
        );
        s.send_changes(emitter(), &b, &rows[0].id).await.unwrap();
        // B's copy is out: A's originals go, through A's own rules, and A's next round sends it.
        assert_eq!(labels_in(&s, &a), Vec::<String>::new());
        assert_eq!(labels_in(&s, &b), ["gpu-1"]);
        sync_now(&s, &a).await;
        assert_eq!(s.pending_moves(None).unwrap(), vec![]);
    }

    /// A crash between the copy going out and removing the originals: the next unlock finishes it.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_move_whose_copy_went_out_before_a_crash_finishes_at_next_unlock() {
        use crate::commands::vaults::tests::emitter;
        let (_d, s, _, tid) = personal_and_team().await;
        let p = pv(&s);
        sync_now(&s, &tid).await;
        go(
            &s,
            cf(&p, &[], &[&["prod"]], &tid, &["aria"]),
            CopyMode::Move,
        )
        .unwrap();
        // The marker is out of sight while the copy is sent, as if the app stopped right after.
        let marker = pending_move_path(&s.paths.trust, parse_id(&p).unwrap());
        let kept = std::fs::read(&marker).unwrap();
        std::fs::remove_file(&marker).unwrap();
        let rows = s.ready_to_send(&tid).unwrap();
        s.send_changes(emitter(), &tid, &rows[0].id).await.unwrap();
        std::fs::write(&marker, kept).unwrap();
        assert_eq!(labels_in(&s, &p), ["gpu-1"]);
        s.lock().await.unwrap();
        s.unlock("correct horse battery".into()).unwrap();
        assert_eq!(labels_in(&s, &p), Vec::<String>::new());
        assert_eq!(s.pending_moves(None).unwrap(), vec![]);
    }

    /// Owner R3 review F3: the names shown are bound to who gets sealed to.
    #[tokio::test]
    async fn a_copy_whose_readers_changed_since_the_preview_is_refused() {
        let (_d, s, _, tid) = personal_and_team().await;
        let p = pv(&s);
        let preview = || {
            s.copy_to_vault(
                cf(&p, &[], &[&["prod"]], &tid, &["aria"]),
                CopyMode::PreviewCopy,
            )
            .unwrap()
            .readers_digest
        };
        let seen = preview();
        assert!(seen.is_some());
        // Someone new can open everything in the vault (an admin) after the confirm was shown.
        let kd = tempfile::tempdir().unwrap();
        let (ben, _) = KeyStore::create_with_work_factor(
            kd.path(),
            &secrecy::SecretString::from("p"),
            "ben",
            1,
        )
        .unwrap();
        use hopkeel_core::change::Signer;
        let member = hopkeel_core::policy::Member {
            id: ben.person(),
            slug: "ben".into(),
            name: "Ben".into(),
            role: hopkeel_core::policy::Role::Admin,
            recovery: ben.recovery_recipient().to_string(),
            devices: vec![hopkeel_core::policy::Device {
                id: ben.device(),
                name: "ben".into(),
                age: ben.age_recipient().to_string(),
                ssh: ben.public_key().to_openssh().unwrap(),
                added: 1,
                added_by: None,
            }],
        };
        let t = parse_id(&tid).unwrap();
        s.with(|u| {
            u.vaults.vault_mut(t)?.put_members(&member)?;
            Ok(())
        })
        .unwrap();
        let mut f = cf(&p, &[], &[&["prod"]], &tid, &["aria"]);
        f.readers_digest = seen.clone();
        let e = s.copy_to_vault(f, CopyMode::Copy).unwrap_err();
        assert_eq!(
            (e.kind.as_str(), e.message.as_str()),
            (READERS_CHANGED_KIND, READERS_CHANGED)
        );
        // A team target requires them: none sent is refused the same way (review R1-3).
        let e = s
            .copy_to_vault(cf(&p, &[], &[&["prod"]], &tid, &["aria"]), CopyMode::Copy)
            .unwrap_err();
        assert_eq!(e.kind, READERS_CHANGED_KIND);
        assert_eq!(labels_in(&s, &tid), Vec::<String>::new(), "nothing written");
        // Reviewed again: the new answer goes through.
        let now = preview();
        assert_ne!(now, seen);
        let mut f = cf(&p, &[], &[&["prod"]], &tid, &["aria"]);
        f.readers_digest = now;
        s.copy_to_vault(f, CopyMode::Copy).unwrap();
        assert_eq!(labels_in(&s, &tid), ["gpu-1"]);
    }

    /// Owner R3 review F6: the preview says whether the change will wait in Ready to send.
    #[tokio::test]
    async fn the_preview_says_when_the_change_will_wait() {
        let (_d, s, _, tid) = personal_and_team().await;
        let p = pv(&s);
        let plain = s.save_host(host_form("plain").in_vault(&s)).unwrap();
        let waits = |h: &str| {
            s.copy_to_vault(cf(&p, &[h], &[], &tid, &[]), CopyMode::PreviewCopy)
                .unwrap()
                .waits
        };
        assert!(waits_secret(&s, &p, &tid));
        assert!(!waits(&plain), "no secret, Ask before sending off");
        s.set_send_review(&tid, true).unwrap();
        assert!(waits(&plain), "Ask before sending on");
        let back = s
            .copy_to_vault(cf(&tid, &[], &[], &p, &[]), CopyMode::PreviewCopy)
            .map(|d| d.waits);
        assert!(!matches!(back, Ok(true)), "Personal never waits");
    }

    fn waits_secret(s: &AppState, p: &str, tid: &str) -> bool {
        s.copy_to_vault(cf(p, &[], &[&["prod"]], tid, &[]), CopyMode::PreviewCopy)
            .unwrap()
            .waits
    }

    #[tokio::test]
    async fn copy_to_vault_previews_moves_and_never_returns_a_secret() {
        let (_d, s, id, tid) = personal_and_team().await;
        let p = pv(&s);
        let run = |mode| s.copy_to_vault(cf(&p, &[], &[&["prod"]], &tid, &["aria"]), mode);
        // Watched from here: the next local change in each vault is noticed.
        s.with(|u| Ok(u.vaults.take_changed())).unwrap();

        let pre = run(CopyMode::PreviewMove).unwrap();
        assert_eq!((pre.hosts, pre.secrets), (1, 1));
        assert_eq!(pre.kept, None);
        assert_eq!(pre.readers[0].folder, ["aria", "prod"]);
        assert_eq!(pre.readers[0].people.len(), 1, "{:?}", pre.readers);
        let json = serde_json::to_string(&pre).unwrap();
        assert!(
            !json.contains("pr0xy") && !json.contains("age-encryption"),
            "{json}"
        );
        assert_eq!(s.list_hosts().unwrap().len(), 1, "a preview writes nothing");

        let done = go(
            &s,
            cf(&p, &[], &[&["prod"]], &tid, &["aria"]),
            CopyMode::Move,
        )
        .unwrap();
        assert_eq!((done.hosts, done.secrets, &done.kept), (1, 1, &None));
        let json = serde_json::to_string(&done).unwrap();
        assert!(!json.contains("pr0xy"), "{json}");
        let hosts: Vec<_> = s
            .list_hosts()
            .unwrap()
            .into_iter()
            .filter(|h| h.vault_id == tid)
            .collect();
        assert_eq!(hosts.len(), 1);
        assert_eq!(hosts[0].folder, ["aria", "prod"]);
        assert_ne!(hosts[0].id, id, "a new id in the team vault");
        // Into a team vault the originals wait for the copy to be sent (see the test below).
        assert!(done.deferred);
        assert_eq!(s.pending_moves(None).unwrap().len(), 1);
        // The team vault syncs after (its local-change round).
        let tvid = parse_id(&tid).unwrap();
        let changed = s.with(|u| Ok(u.vaults.take_changed())).unwrap();
        assert!(changed.contains(&tvid), "{changed:?}");
    }

    /// The confirm's "Encrypted for …" comes from the team's verified policy (R2's path), the
    /// person themselves left out, as the first-secret confirm; a copy into Personal is for this
    /// person only.
    #[tokio::test(flavor = "multi_thread")]
    async fn copy_preview_names_who_from_the_team_view() {
        use crate::commands::vaults::tests::emitter;
        use crate::sync_service::{round, Op};
        let (_d, s, _, tid) = personal_and_team().await;
        // The folder readers list names the creator; the confirm names only the others.
        let pre = s
            .copy_to_vault(
                cf(&pv(&s), &[], &[&["prod"]], &tid, &["aria"]),
                CopyMode::PreviewCopy,
            )
            .unwrap();
        assert_eq!(pre.readers[0].people.len(), 1);
        let p = pv(&s);
        let run = || {
            s.copy_to_vault(
                cf(&p, &[], &[&["prod"]], &tid, &["aria"]),
                CopyMode::PreviewCopy,
            )
            .unwrap()
            .encrypted_for
        };
        // Per folder written (owner R3 review F5).
        let only_me = vec![EncryptedForDto {
            folder: vec!["aria".into(), "prod".into()],
            names: Some(vec![]),
        }];
        assert_eq!(run(), only_me);
        round(&s, emitter(), parse_id(&tid).unwrap(), Op::SyncNow)
            .await
            .unwrap();
        // The creator is the only admin: no one else is named.
        assert_eq!(run(), only_me);
        go(
            &s,
            cf(&p, &[], &[&["prod"]], &tid, &["aria"]),
            CopyMode::Copy,
        )
        .unwrap();
        let back = s
            .copy_to_vault(cf(&tid, &[], &[&["aria"]], &p, &[]), CopyMode::PreviewCopy)
            .unwrap();
        assert_eq!(back.encrypted_for, vec![], "into Personal: no one to name");
    }

    #[tokio::test]
    async fn a_move_preview_says_up_front_what_would_refuse_it() {
        let (_d, s, id, tid) = personal_and_team().await;
        let p = pv(&s);
        // A host that stays in the personal vault jumps through gpu-1.
        let mut f = host_form("db").in_vault(&s);
        f.folder = vec!["ops".into()];
        f.jump = Some(vec![id.clone()]);
        s.save_host(f).unwrap();
        let e = s
            .copy_to_vault(cf(&p, &[], &[&["prod"]], &tid, &[]), CopyMode::PreviewMove)
            .unwrap_err();
        assert_eq!(e.kind, "Conflict");
        assert!(
            e.message.contains("db jumps through gpu-1"),
            "{}",
            e.message
        );
        // Copying ops alone: the jump to gpu-1 is offered as "Also copy", by id.
        let pre = s
            .copy_to_vault(cf(&p, &[], &[&["ops"]], &tid, &[]), CopyMode::PreviewCopy)
            .unwrap();
        assert_eq!(
            pre.not_copied,
            vec![NotCopiedDto::JumpHost {
                id: id.clone(),
                label: "gpu-1".into()
            }]
        );
        let mut with = cf(&p, &[], &[&["ops"]], &tid, &[]);
        with.also_copy = vec![id];
        let pre = s.copy_to_vault(with, CopyMode::PreviewCopy).unwrap();
        assert!(pre.not_copied.is_empty(), "{:?}", pre.not_copied);
        assert_eq!(pre.hosts, 2);
        // The move itself is refused the same way, before the target is touched (review F10).
        let e = s
            .copy_to_vault(cf(&p, &[], &[&["prod"]], &tid, &[]), CopyMode::Move)
            .unwrap_err();
        assert_eq!(e.kind, "Conflict");
        assert_eq!(labels_in(&s, &tid), Vec::<String>::new());
        assert_eq!(s.pending_moves(None).unwrap(), vec![]);
    }

    /// Owner R3 review F2: a move whose removal failed waits for the person: Finish once it can,
    /// or Keep both. Into Personal the removal is at once (team -> Personal).
    #[cfg(unix)]
    #[tokio::test]
    async fn an_unfinished_move_waits_for_finish_or_keep_both() {
        use std::os::unix::fs::PermissionsExt;
        let (_d, s, _, tid) = personal_and_team().await;
        let p = pv(&s);
        go(
            &s,
            cf(&p, &[], &[&["prod"]], &tid, &["aria"]),
            CopyMode::Copy,
        )
        .unwrap();
        let root = s
            .with(|u| Ok(u.vaults.get(parse_id(&tid).unwrap()).unwrap().path.clone()))
            .unwrap();
        let locked = root.join("hosts").join("aria").join("prod");
        std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o555)).unwrap();
        if std::fs::write(locked.join("probe"), b"").is_ok() {
            return; // root: permissions are not enforced
        }
        let r = go(
            &s,
            cf(&tid, &[], &[&["aria"]], &p, &["back"]),
            CopyMode::Move,
        );
        let kept = r.unwrap().kept.unwrap();
        assert!(kept.contains("the originals are still in"), "{kept}");
        let ms = s.pending_moves(None).unwrap();
        assert_eq!(ms.len(), 1);
        let m = ms[0].clone();
        assert_eq!((m.from.as_str(), m.to.as_str()), (tid.as_str(), p.as_str()));
        assert!(m.stuck.is_some() && m.change.is_some());
        // Finish while it still can't: refused with why, and kept.
        assert_eq!(s.finish_move(&m.id).unwrap_err().kind, "Conflict");
        std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o755)).unwrap();
        // Only while unlocked.
        s.lock().await.unwrap();
        assert_eq!(s.pending_moves(None).unwrap_err().kind, "Locked");
        s.unlock("correct horse battery".into()).unwrap();
        s.finish_move(&m.id).unwrap();
        assert_eq!(labels_in(&s, &tid), Vec::<String>::new());
        assert_eq!(s.pending_moves(None).unwrap(), vec![]);

        // A move the app stopped before checking (no change noted): Finish says why; Keep both.
        let t = parse_id(&tid).unwrap();
        let unknown = PendingMoveDto {
            id: "m1".into(),
            change: None,
            stuck: None,
            ..m
        };
        s.put_move(t, &unknown).unwrap();
        assert_eq!(s.finish_move("m1").unwrap_err().kind, "InvalidInput");
        assert_eq!(s.pending_moves(Some("m1".into())).unwrap(), vec![]);
        assert!(!pending_move_path(&s.paths.trust, t).exists());
    }

    #[tokio::test]
    async fn a_removed_vaults_move_marker_goes_with_it() {
        let (_d, s, _, tid) = personal_and_team().await;
        let t = parse_id(&tid).unwrap();
        let m = PendingMoveDto {
            id: "m1".into(),
            from: tid.clone(),
            from_name: "ARIA".into(),
            to: pv(&s),
            to_name: "Personal".into(),
            hosts: vec![],
            folders: vec![vec!["x".into()]],
            moved: 0,
            change: None,
            stuck: None,
            source_at: None,
            copied: vec![],
        };
        s.put_move(t, &m).unwrap();
        assert_eq!(s.pending_moves(None).unwrap(), vec![m]);
        s.remove_vault(tid).unwrap();
        assert!(!pending_move_path(&s.paths.trust, t).exists());
        assert_eq!(s.pending_moves(None).unwrap(), vec![]);
    }

    #[tokio::test]
    async fn a_move_keeps_the_identity_a_team_vault_signs_in_with() {
        let (_d, s, _, tid) = personal_and_team().await;
        let p = pv(&s);
        // The team vault's sync signs in with a personal identity that a prod host also uses.
        let ident = s
            .save_identity(IdentityForm {
                vault_id: Some(p.clone()),
                id: None,
                label: "git-ssh".into(),
                username: "git".into(),
                auth_type: AuthType::Agent,
                password: None,
                key_id: None,
            })
            .unwrap();
        let mut f = host_form("app").in_vault(&s);
        f.identity = Some(ident.clone());
        s.save_host(f).unwrap();
        let mut reg = crate::registry::Registry::load(&s.paths.registry).unwrap();
        let t = parse_id(&tid).unwrap();
        for e in reg.vaults.iter_mut().filter(|e| e.id == t) {
            e.auth = crate::registry::Auth::Identity {
                id: parse_id(&ident).unwrap(),
            };
        }
        reg.save(&s.paths.registry).unwrap();
        let pre = s
            .copy_to_vault(
                cf(&p, &[], &[&["prod"]], &tid, &["aria"]),
                CopyMode::PreviewMove,
            )
            .unwrap();
        assert_eq!(
            pre.still_used,
            ["identity git-ssh: copied, kept here (it signs in to ARIA's sync)"]
        );
        go(
            &s,
            cf(&p, &[], &[&["prod"]], &tid, &["aria"]),
            CopyMode::Move,
        )
        .unwrap();
        assert!(s
            .list_identities()
            .unwrap()
            .iter()
            .any(|i| i.id == ident && i.vault_id == p));
    }

    /// Owner R3 review F8: every folder of a vault (empty ones too, and the tab's own), judged in
    /// one call.
    #[tokio::test]
    async fn copy_destinations_lists_every_folder_with_why() {
        let (_d, s, _, tid) = personal_and_team().await;
        let p = pv(&s);
        // A folder with settings only, no host.
        s.save_folder_settings(
            p.clone(),
            vec!["empty".into()],
            FolderSettingsForm::default(),
        )
        .unwrap();
        let ds = s
            .copy_destinations(p.clone(), vec![vec!["new".into()]])
            .unwrap();
        let paths: Vec<String> = ds.iter().map(|d| d.path.join("/")).collect();
        assert_eq!(paths, ["", "empty", "new", "prod"]);
        assert!(ds.iter().all(|d| d.refused.is_none()));
        // This person administers the team vault.
        assert!(s.copy_destinations(tid.clone(), vec![]).unwrap()[0]
            .refused
            .is_none());
        let bad = s
            .copy_destinations(tid, vec![vec!["..".into()]])
            .unwrap_err();
        assert_eq!(bad.kind, "InvalidInput");
        let unknown = s
            .copy_destinations(EntityId::new().to_string(), vec![])
            .unwrap_err();
        assert_eq!(unknown.kind, "InvalidInput");
    }

    #[tokio::test]
    async fn copy_to_vault_validates_and_reports_a_busy_vault() {
        let (_d, s, id, tid) = personal_and_team().await;
        let p = pv(&s);
        let kind = |r: Result<CopyToVaultDto>| r.unwrap_err().kind;
        let copy = |f| go(&s, f, CopyMode::Copy);
        assert_eq!(
            kind(copy(cf(&p, &[], &[&["prod"]], &p, &[]))),
            "InvalidInput"
        );
        assert_eq!(kind(copy(cf(&p, &[], &[], &tid, &[]))), "InvalidInput");
        assert_eq!(
            kind(copy(cf(&p, &[], &[&[".."]], &tid, &[]))),
            "InvalidInput"
        );
        assert_eq!(
            kind(copy(cf(&p, &[&id], &[&["prod"]], &tid, &[]))),
            "InvalidInput",
            "a host inside a listed folder"
        );
        let mut twice = cf(&p, &[&id], &[], &tid, &[]);
        twice.also_copy = vec![id.clone()];
        assert_eq!(kind(copy(twice)), "InvalidInput", "listed twice");
        let unknown = EntityId::new().to_string();
        assert_eq!(
            kind(copy(cf(&p, &[], &[&["prod"]], &unknown, &[]))),
            "InvalidInput"
        );
        // A round holds the team vault (it is out of the set): Busy, and nothing written.
        let tvid = parse_id(&tid).unwrap();
        let run = s.sync.begin(tvid).unwrap();
        let held = s.with(|u| Ok(u.vaults.take(tvid))).unwrap().unwrap();
        for mode in [CopyMode::PreviewCopy, CopyMode::Copy] {
            assert_eq!(
                kind(s.copy_to_vault(cf(&p, &[], &[&["prod"]], &tid, &[]), mode)),
                "Busy"
            );
        }
        assert_eq!(
            s.copy_destinations(tid.clone(), vec![]).unwrap_err().kind,
            "Busy"
        );
        s.with(|u| u.vaults.put_back(held.0, held.1)).unwrap();
        drop(run);
        assert_eq!(s.list_hosts().unwrap().len(), 1);
        // Back: the copy goes through.
        let done = copy(cf(&p, &[], &[&["prod"]], &tid, &[])).unwrap();
        assert_eq!(done.hosts, 1);
        assert_eq!(s.list_hosts().unwrap().len(), 2);
    }

    fn host_form(label: &str) -> HostForm {
        HostForm {
            vault_id: None,
            id: None,
            label: label.into(),
            hostname: format!("{label}.example.com"),
            port: None,
            username: None,
            folder: vec!["prod".into()],
            identity: None,
            no_identity: false,
            jump: None,
            env: BTreeMap::new(),
            startup_snippet: None,
            tags: vec!["web".into()],
            terminal: None,
            detect_os: None,
            agent_forward: None,
            proxy: None,
            no_proxy: false,
            no_startup_snippet: false,
            startup_seen: None,
        }
    }

    #[tokio::test]
    async fn copy_entries_validates_and_copies() {
        let (_d, s) = unlocked().await;
        let id = s.save_host(host_form("web").in_vault(&s)).unwrap();
        let kind = |r: Result<()>| r.unwrap_err().kind;
        assert_eq!(
            kind(s.copy_entries(pv(&s), vec![], vec![], vec![])),
            "InvalidInput"
        );
        assert_eq!(
            kind(s.copy_entries(pv(&s), vec!["nope".into()], vec![], vec![])),
            "InvalidInput"
        );
        assert_eq!(
            kind(s.copy_entries(pv(&s), vec![], vec![vec!["..".into()]], vec![])),
            "InvalidInput"
        );
        assert_eq!(
            kind(s.copy_entries(
                pv(&s),
                vec![],
                vec![vec!["prod".into()]],
                vec!["prod".into()]
            )),
            "Conflict"
        );
        assert_eq!(
            kind(s.copy_entries(pv(&s), vec![id.clone(), id.clone()], vec![], vec![])),
            "InvalidInput"
        );
        assert_eq!(
            kind(s.copy_entries(
                pv(&s),
                vec![],
                vec![vec!["prod".into()], vec!["prod".into(), "db".into()]],
                vec![]
            )),
            "InvalidInput"
        );
        assert_eq!(
            kind(s.copy_entries(pv(&s), vec![id.clone()], vec![vec!["prod".into()]], vec![])),
            "InvalidInput"
        );
        s.copy_entries(pv(&s), vec![id.clone()], vec![], vec!["prod".into()])
            .unwrap();
        let mut labels: Vec<_> = s
            .list_hosts()
            .unwrap()
            .into_iter()
            .map(|h| h.label)
            .collect();
        labels.sort();
        assert_eq!(labels, ["web", "web (copy)"]);
    }

    /// I3: the OS-probe override round-trips through the host and folder forms.
    #[tokio::test]
    async fn detect_os_override_roundtrips() {
        let (_d, s) = unlocked().await;
        let mut f = host_form("probe").in_vault(&s);
        f.detect_os = Some(false);
        let id = s.save_host(f).unwrap();
        assert_eq!(s.get_host(id).unwrap().detect_os, Some(false));
        s.save_folder_settings(
            pv(&s),
            vec!["x".into()],
            FolderSettingsForm {
                detect_os: Some(true),
                ..Default::default()
            },
        )
        .unwrap();
        assert_eq!(
            s.get_folder_settings(pv(&s), vec!["x".into()])
                .unwrap()
                .detect_os,
            Some(true)
        );
    }

    #[tokio::test]
    async fn export_ssh_config_writes_file_and_validates() {
        let (d, s) = unlocked().await;
        let id = s.save_host(host_form("web").in_vault(&s)).unwrap();
        let out = tempfile::tempdir().unwrap();
        let f = out.path().join("config");
        let r = s
            .export_ssh_config(vec![id.clone()], f.display().to_string())
            .unwrap();
        assert_eq!(r.written, 1);
        let text = std::fs::read_to_string(&f).unwrap();
        assert!(text.contains("HostName web.example.com"));
        // Nothing but the file is left beside it.
        assert_eq!(std::fs::read_dir(out.path()).unwrap().count(), 1);

        let bad = |ids: Vec<String>, p: String| s.export_ssh_config(ids, p).unwrap_err().kind;
        assert_eq!(bad(vec![], f.display().to_string()), "InvalidInput");
        assert_eq!(
            bad(vec![id.clone(); 1001], f.display().to_string()),
            "InvalidInput"
        );
        assert_eq!(
            bad(vec!["nope".into()], f.display().to_string()),
            "InvalidInput"
        );
        assert_eq!(
            bad(vec![id.clone()], "relative/config".into()),
            "InvalidInput"
        );
        let inside = d.path().join("config");
        assert_eq!(
            bad(vec![id.clone()], inside.display().to_string()),
            "InvalidInput"
        );
        assert!(!inside.exists());
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(&f).unwrap().permissions().mode();
            assert_eq!(mode & 0o077, 0, "file is private: {mode:o}");
            let link = out.path().join("link");
            std::os::unix::fs::symlink(&f, &link).unwrap();
            assert_eq!(bad(vec![id], link.display().to_string()), "InvalidInput");
        }
    }

    #[tokio::test]
    async fn export_with_every_host_skipped_errors_and_leaves_the_target() {
        let (_d, s) = unlocked().await;
        let mut f = host_form("bad").in_vault(&s);
        f.hostname = "x.example.com\nProxyCommand evil".into();
        let id = s.save_host(f).unwrap();
        let out = tempfile::tempdir().unwrap();
        let target = out.path().join("config");
        std::fs::write(&target, "keep me").unwrap();
        let e = s
            .export_ssh_config(vec![id], target.display().to_string())
            .unwrap_err();
        assert_eq!(e.kind, "InvalidInput");
        assert!(e.message.contains("control character"), "{}", e.message);
        assert_eq!(std::fs::read_to_string(&target).unwrap(), "keep me");
        assert_eq!(std::fs::read_dir(out.path()).unwrap().count(), 1);
    }

    #[tokio::test]
    async fn commands_fail_when_locked() {
        let (_d, s) = state();
        assert_eq!(s.list_hosts().unwrap_err().kind, "Locked");
        let (_d, s) = unlocked().await;
        s.lock().await.unwrap();
        assert_eq!(s.list_hosts().unwrap_err().kind, "Locked");
        assert_eq!(s.list_identities().unwrap_err().kind, "Locked");
        assert_eq!(s.list_keys().unwrap_err().kind, "Locked");
        assert_eq!(s.list_views().unwrap_err().kind, "Locked");
        assert_eq!(
            s.save_host(host_form("a").in_vault(&s)).unwrap_err().kind,
            "Locked"
        );
    }

    #[tokio::test]
    async fn saving_a_deleted_host_is_not_found_and_never_recreates_it() {
        let (_d, s) = unlocked().await;
        let id = s.save_host(host_form("db-1").in_vault(&s)).unwrap();
        s.delete_host(id.clone()).unwrap();
        let mut f = host_form("db-1").in_vault(&s);
        f.id = Some(id);
        assert_eq!(s.save_host(f).unwrap_err().kind, "NotFound");
        assert!(s.list_hosts().unwrap().is_empty());
        // A new host (no id) still saves.
        s.save_host(host_form("db-2").in_vault(&s)).unwrap();
    }

    #[tokio::test]
    async fn delete_hosts_removes_the_selection_in_one_commit() {
        let (d, s) = unlocked().await;
        let a = s.save_host(host_form("a").in_vault(&s)).unwrap();
        let b = s.save_host(host_form("b").in_vault(&s)).unwrap();
        s.save_host(host_form("c").in_vault(&s)).unwrap();
        let commits = || {
            let out = std::process::Command::new("git")
                .args(["rev-list", "--count", "HEAD"])
                .current_dir(d.path().join("vaults/personal"))
                .output()
                .unwrap();
            String::from_utf8(out.stdout).unwrap().trim().to_owned()
        };
        let before: u32 = commits().parse().unwrap();
        s.delete_hosts(vec![a, b]).unwrap();
        assert_eq!(commits().parse::<u32>().unwrap(), before + 1);
        let left: Vec<_> = s
            .list_hosts()
            .unwrap()
            .into_iter()
            .map(|h| h.label)
            .collect();
        assert_eq!(left, ["c"]);
        assert_eq!(s.delete_hosts(vec![]).unwrap_err().kind, "InvalidInput");
    }

    /// Second pass A-M4: a stale edit of a deleted host whose identity is also gone says the host
    /// was deleted, not that the identity is unknown.
    #[tokio::test]
    async fn saving_a_deleted_host_reports_the_host_before_its_refs() {
        let (_d, s) = unlocked().await;
        let id = s.save_host(host_form("db-1").in_vault(&s)).unwrap();
        s.delete_host(id.clone()).unwrap();
        let mut f = host_form("db-1").in_vault(&s);
        f.id = Some(id);
        f.identity = Some(EntityId::new().to_string());
        assert_eq!(s.save_host(f).unwrap_err().kind, "NotFound");
    }

    fn pw_identity(id: Option<String>) -> IdentityForm {
        IdentityForm {
            vault_id: None,
            id,
            label: "Deploy".into(),
            username: "deploy".into(),
            auth_type: AuthType::Agent,
            password: None,
            key_id: None,
        }
    }

    /// Second pass A-M1: an edit of an identity deleted meanwhile (a vault reload under a stale
    /// editor) is NotFound and never re-creates it.
    #[tokio::test]
    async fn saving_a_deleted_identity_is_not_found_and_never_recreates_it() {
        let (_d, s) = unlocked().await;
        let id = s.save_identity(pw_identity(None).in_vault(&s)).unwrap();
        let eid = parse_id(&id).unwrap();
        s.with(|u| Ok(u.vaults.personal_mut().delete_identity(eid)?))
            .unwrap();
        assert_eq!(
            s.save_identity(pw_identity(Some(id)).in_vault(&s))
                .unwrap_err()
                .kind,
            "NotFound"
        );
        assert!(s.list_identities().unwrap().is_empty());
        s.save_identity(pw_identity(None).in_vault(&s)).unwrap();
    }

    #[tokio::test]
    async fn save_identity_never_echoes_secret() {
        let (_d, s) = unlocked().await;
        let secret = "s3cr3t-Pa55w0rd";
        let id = s
            .save_identity(IdentityForm {
                vault_id: pid(&s),
                id: None,
                label: "Deploy".into(),
                username: "deploy".into(),
                auth_type: AuthType::Password,
                password: Some(secret.into()),
                key_id: None,
            })
            .unwrap();
        let view = s.get_identity(id.clone()).unwrap();
        assert!(view.has_password);
        let json = serde_json::to_string(&view).unwrap()
            + &serde_json::to_string(&s.list_identities().unwrap()).unwrap();
        assert!(!json.contains(secret), "{json}");
        // The secret was sealed, not written in the clear.
        let vault = std::fs::read_dir(s.paths.vault.join("identities")).unwrap();
        for f in vault {
            let body = std::fs::read_to_string(f.unwrap().path()).unwrap();
            assert!(!body.contains(secret));
        }
        // Saving again without a password keeps the stored one.
        s.save_identity(IdentityForm {
            vault_id: pid(&s),
            id: Some(id.clone()),
            label: "Deploy".into(),
            username: "deploy2".into(),
            auth_type: AuthType::Password,
            password: None,
            key_id: None,
        })
        .unwrap();
        assert!(s.get_identity(id).unwrap().has_password);
    }

    #[tokio::test]
    async fn none_identity_drops_password_secret_and_host_username_roundtrips() {
        let (_d, s) = unlocked().await;
        let form = |auth_type, password: Option<&str>, id| IdentityForm {
            vault_id: pid(&s),
            id,
            label: "Dev".into(),
            username: "dev".into(),
            auth_type,
            password: password.map(Into::into),
            key_id: None,
        };
        let id = s
            .save_identity(form(AuthType::Password, Some("pw"), None))
            .unwrap();
        let secrets = || {
            std::fs::read_dir(s.paths.vault.join("secrets"))
                .unwrap()
                .count()
        };
        assert_eq!(secrets(), 1);
        s.save_identity(form(AuthType::None, None, Some(id.clone())))
            .unwrap();
        assert_eq!(secrets(), 0);
        let v = s.get_identity(id).unwrap();
        assert!(!v.has_password && v.auth_type == AuthType::None);

        let mut f = host_form("pi").in_vault(&s);
        f.username = Some("  admin ".into());
        let hid = s.save_host(f.clone()).unwrap();
        assert_eq!(s.get_host(hid).unwrap().username.as_deref(), Some("admin"));
        f.username = Some("  ".into());
        let hid = s.save_host(f.clone()).unwrap();
        assert_eq!(s.get_host(hid).unwrap().username, None);
        f.username = Some("a b".into());
        assert_eq!(s.save_host(f).unwrap_err().kind, "InvalidInput");
    }

    /// Task R: the listed route (`chain_labels` + the host) is the dialled one, hop for hop, also
    /// with nested and repeated jumps, so a lost hop's index marks the right node.
    #[tokio::test]
    async fn chain_labels_match_the_dialled_route_with_nested_jumps() {
        let (_d, s) = unlocked().await;
        let host_form = |l: &str| HostForm {
            username: Some("u".into()),
            ..host_form(l)
        };
        let a = s.save_host(host_form("a").in_vault(&s)).unwrap();
        let mut f = host_form("b").in_vault(&s);
        f.jump = Some(vec![a.clone()]);
        let b = s.save_host(f).unwrap();
        let mut f = host_form("c").in_vault(&s);
        f.jump = Some(vec![b.clone(), a.clone()]);
        let c = s.save_host(f).unwrap();
        let mut f = host_form("db").in_vault(&s);
        f.jump = Some(vec![c, b]);
        let db = s.save_host(f).unwrap();
        let row = s
            .list_hosts()
            .unwrap()
            .into_iter()
            .find(|h| h.id == db)
            .unwrap();
        let dialled: Vec<String> = s
            .with(|u| {
                let log = hopkeel_core::ssh::ConnLog::new(|_| {});
                Ok(hopkeel_core::ssh::chain::build_hops(
                    u.vaults.personal(),
                    &u.keys,
                    parse_id(&db)?,
                    &log,
                )?
                .into_iter()
                .map(|h| h.label)
                .collect())
            })
            .unwrap();
        assert_eq!(dialled, ["a", "b", "c", "db"]);
        assert_eq!([row.chain_labels, vec![row.label]].concat(), dialled);
    }

    #[tokio::test]
    async fn hosts_list_with_chain() {
        let (_d, s) = unlocked().await;
        let bastion = s.save_host(host_form("bastion").in_vault(&s)).unwrap();
        let mut f = host_form("db").in_vault(&s);
        f.jump = Some(vec![bastion.clone()]);
        let db = s.save_host(f).unwrap();
        let list = s.list_hosts().unwrap();
        let row = list.iter().find(|h| h.id == db).unwrap();
        assert_eq!(row.chain_labels, vec!["bastion".to_string()]);
        assert_eq!(row.chain_ids.len(), 1);
        assert_eq!(row.folder, vec!["prod".to_string()]);
        assert_eq!(row.port, 22);
        assert_eq!(
            (row.username.clone(), row.identity.clone(), row.auth),
            (None, None, None)
        );
        let ident = s
            .save_identity(IdentityForm {
                vault_id: pid(&s),
                id: None,
                label: "Dev".into(),
                username: "dev".into(),
                auth_type: AuthType::Agent,
                password: None,
                key_id: None,
            })
            .unwrap();
        let mut f = host_form("app").in_vault(&s);
        f.identity = Some(ident);
        let app = s.save_host(f.clone()).unwrap();
        let find = |id: &str| {
            s.list_hosts()
                .unwrap()
                .into_iter()
                .find(|h| h.id == id)
                .unwrap()
        };
        let r = find(&app);
        assert_eq!(
            (r.username.as_deref(), r.identity.as_deref(), r.auth),
            (Some("dev"), Some("Dev"), Some(AuthType::Agent))
        );
        f.id = Some(app.clone());
        f.username = Some("root".into());
        s.save_host(f.clone()).unwrap();
        assert_eq!(find(&app).username.as_deref(), Some("root"));
        f.identity = None;
        f.no_identity = true;
        s.save_host(f).unwrap();
        let r = find(&app);
        assert_eq!(
            (r.username.as_deref(), r.identity, r.auth),
            (Some("root"), None, None)
        );
        assert_eq!(s.get_host(db.clone()).unwrap().jump, Some(vec![bastion]));
        s.move_host(db.clone(), vec![]).unwrap();
        assert!(s.get_host(db.clone()).unwrap().folder.is_empty());
        let mut bad = host_form("x").in_vault(&s);
        bad.identity = Some(hopkeel_core::model::EntityId::new().to_string());
        assert_eq!(s.save_host(bad).unwrap_err().kind, "InvalidInput");
    }

    #[tokio::test]
    async fn no_identity_roundtrips_and_excludes_identity() {
        let (_d, s) = unlocked().await;
        let mut f = host_form("db").in_vault(&s);
        f.no_identity = true;
        let id = s.save_host(f).unwrap();
        assert!(s.get_host(id).unwrap().no_identity);
        let mut both = host_form("x").in_vault(&s);
        both.no_identity = true;
        both.identity = Some(hopkeel_core::model::EntityId::new().to_string());
        assert_eq!(s.save_host(both).unwrap_err().kind, "InvalidInput");
        let fs = FolderSettingsForm {
            no_identity: true,
            ..Default::default()
        };
        s.save_folder_settings(pv(&s), vec!["prod".into()], fs)
            .unwrap();
        assert!(
            s.get_folder_settings(pv(&s), vec!["prod".into()])
                .unwrap()
                .no_identity
        );
    }

    fn proxy_form(password: Option<&str>, has_password: bool) -> ProxyForm {
        ProxyForm {
            kind: ProxyType::Socks5,
            host: "px.example.com".into(),
            port: 1080,
            username: Some("me".into()),
            password: password.map(Into::into),
            has_password,
        }
    }

    /// The proxy password is sealed on save, never sent back, kept on `None` and removed with the host.
    #[tokio::test]
    async fn proxy_password_is_sealed_kept_and_cleaned_up() {
        use secrecy::ExposeSecret;
        let (_d, s) = unlocked().await;
        let secret_of = |id: &str| {
            s.with(|u| {
                let h = u
                    .vaults
                    .personal()
                    .host(parse_id(id)?)
                    .and_then(|h| h.proxy.clone());
                Ok(h.and_then(|p| p.password))
            })
            .unwrap()
        };
        let mut f = host_form("px").in_vault(&s);
        f.proxy = Some(proxy_form(Some("hunter2"), false));
        let id = s.save_host(f.clone()).unwrap();
        let back = s.get_host(id.clone()).unwrap();
        let p = back.proxy.unwrap();
        assert_eq!((p.password, p.has_password), (None, true));
        let sec = secret_of(&id).unwrap();
        let read = |sec| {
            s.with(|u| {
                Ok(u.vaults
                    .personal()
                    .get_secret(sec, &u.keys)
                    .unwrap()
                    .expose_secret()
                    .to_string())
            })
            .unwrap()
        };
        assert_eq!(read(sec), "hunter2");

        // No new password, has_password: the stored one stays.
        f.id = Some(id.clone());
        f.proxy = Some(proxy_form(None, true));
        s.save_host(f.clone()).unwrap();
        assert_eq!(secret_of(&id), Some(sec));

        // A new password replaces it and the old secret is deleted.
        f.proxy = Some(proxy_form(Some("other"), true));
        s.save_host(f.clone()).unwrap();
        let sec2 = secret_of(&id).unwrap();
        assert_ne!(sec2, sec);
        assert_eq!(read(sec2), "other");
        assert!(s
            .with(|u| Ok(u.vaults.personal().get_secret(sec, &u.keys).is_err()))
            .unwrap());

        // Deleting the host takes the secret with it.
        s.delete_host(id).unwrap();
        assert!(s
            .with(|u| Ok(u.vaults.personal().get_secret(sec2, &u.keys).is_err()))
            .unwrap());
    }

    fn plain(v: &str) -> EnvVar {
        EnvVar {
            value: Some(v.into()),
            sealed: false,
            keep: None,
            unseal: false,
        }
    }
    fn seal_new(v: &str) -> EnvVar {
        EnvVar {
            value: Some(v.into()),
            sealed: true,
            keep: None,
            unseal: false,
        }
    }
    fn keep(id: &str) -> EnvVar {
        EnvVar {
            value: None,
            sealed: true,
            keep: Some(id.into()),
            unseal: false,
        }
    }

    /// T9d (A): a team vault value not sealed to this device (a paired device the vault hasn't
    /// added) is NotInVault in plain words, naming the vault and its admin, not age's raw error.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_team_value_not_sealed_to_this_device_says_who_can_add_it() {
        let (_dirs, s, _, team) = personal_and_team().await;
        let mut f = host_form("db");
        f.vault_id = Some(team.clone());
        f.env = BTreeMap::from([("DB_PASSWORD".into(), seal_new("s3cret"))]);
        let id = s.save_host(f).unwrap();
        let sec = s.get_host(id.clone()).unwrap().env["DB_PASSWORD"]
            .keep
            .clone()
            .unwrap();
        // Sealed again for someone else only, as it is on a device the vault hasn't added.
        let elsewhere = age::x25519::Identity::generate().to_public();
        let blob = hopkeel_core::crypto::secrets::seal(
            &secrecy::SecretSlice::from(b"s3cret".to_vec()),
            &[elsewhere],
        )
        .unwrap();
        let file = s
            .paths
            .teams
            .join(&team)
            .join("secrets")
            .join(format!("{sec}.age"));
        assert!(file.exists(), "{file:?}");
        std::fs::write(file, blob).unwrap();
        let me = s.with(|u| Ok(u.keys.device_name().to_owned())).unwrap();
        let e = s
            .sealed_env_value(EnvOwner::Host(id), "DB_PASSWORD".into())
            .unwrap_err();
        assert_eq!(e.kind, "NotInVault");
        assert_eq!(
            e.message,
            format!(
                "This device isn't in ARIA yet. {me} can add it from Settings › Devices on their computer."
            )
        );
    }

    /// P94/P100: a sealed variable is sealed on save, comes back as an id only, survives a rename,
    /// is read (for the backend copy) only for its owner, and its secret goes when replaced, unsealed or removed.
    #[tokio::test]
    async fn sealed_env_is_sealed_kept_renamed_and_cleaned_up() {
        let (d, s) = unlocked().await;
        let mut f = host_form("db").in_vault(&s);
        f.env = BTreeMap::from([
            ("LANG".into(), plain("C")),
            ("DB_PASSWORD".into(), seal_new("s3cret-value")),
        ]);
        let id = s.save_host(f.clone()).unwrap();
        let back = s.get_host(id.clone()).unwrap().env;
        assert_eq!(back["LANG"].value.as_deref(), Some("C"));
        let pw = &back["DB_PASSWORD"];
        assert!(pw.sealed && pw.value.is_none());
        let sec = pw.keep.clone().unwrap();
        let read = |o: EnvOwner, n: &str| {
            use secrecy::ExposeSecret;
            s.sealed_env_value(o, n.into())
                .map(|v| v.expose_secret().to_string())
        };
        assert_eq!(
            read(EnvOwner::Host(id.clone()), "DB_PASSWORD").unwrap(),
            "s3cret-value"
        );
        let file = walkdir_find(d.path(), "hosts")
            .unwrap()
            .join("prod/db.toml");
        let text = std::fs::read_to_string(file).unwrap();
        assert!(!text.contains("s3cret"), "{text}");

        // Renamed with its keep: same secret. Another host can't read or keep it.
        f.id = Some(id.clone());
        f.env = BTreeMap::from([("PGPASSWORD".into(), keep(&sec))]);
        s.save_host(f.clone()).unwrap();
        let back = s.get_host(id.clone()).unwrap().env;
        assert_eq!(back.keys().collect::<Vec<_>>(), ["PGPASSWORD"]);
        assert_eq!(back["PGPASSWORD"].keep.as_deref(), Some(sec.as_str()));
        let other = s.save_host(host_form("other").in_vault(&s)).unwrap();
        assert_eq!(
            read(EnvOwner::Host(other.clone()), "PGPASSWORD")
                .unwrap_err()
                .kind,
            "NotFound"
        );
        let mut g = host_form("other").in_vault(&s);
        g.id = Some(other);
        g.env = BTreeMap::from([("X".into(), keep(&sec))]);
        assert_eq!(s.save_host(g).unwrap_err().kind, "InvalidInput");

        // Replaced: a new secret, the old one deleted.
        f.env = BTreeMap::from([("PGPASSWORD".into(), seal_new("next"))]);
        s.save_host(f.clone()).unwrap();
        let sec2 = s.get_host(id.clone()).unwrap().env["PGPASSWORD"]
            .keep
            .clone()
            .unwrap();
        assert_ne!(sec2, sec);
        assert_eq!(
            read(EnvOwner::Host(id.clone()), "PGPASSWORD").unwrap(),
            "next"
        );
        let gone = |i: &str| {
            s.with(|u| {
                Ok(u.vaults
                    .personal()
                    .get_secret(parse_id(i)?, &u.keys)
                    .is_err())
            })
            .unwrap()
        };
        assert!(gone(&sec));

        // A plain value for a sealed name without the Unseal flag is sealed again, never written plain.
        f.env = BTreeMap::from([("PGPASSWORD".into(), plain("plain-but-sealed"))]);
        s.save_host(f.clone()).unwrap();
        let sec3 = s.get_host(id.clone()).unwrap().env["PGPASSWORD"].clone();
        assert!(sec3.sealed && sec3.value.is_none(), "stays sealed");
        let file = walkdir_find(d.path(), "hosts")
            .unwrap()
            .join("prod/db.toml");
        let text = std::fs::read_to_string(file).unwrap();
        assert!(!text.contains("plain-but-sealed"), "{text}");
        assert!(gone(&sec2));
        let sec2 = sec3.keep.unwrap();

        // Unsealed (the explicit flag): stored as plain text, the secret deleted.
        let mut unsealed = plain("next");
        unsealed.unseal = true;
        f.env = BTreeMap::from([("PGPASSWORD".into(), unsealed)]);
        s.save_host(f.clone()).unwrap();
        assert!(gone(&sec2));
        assert_eq!(
            s.get_host(id).unwrap().env["PGPASSWORD"].value.as_deref(),
            Some("next")
        );
    }

    #[tokio::test]
    async fn env_is_validated() {
        let (_d, s) = unlocked().await;
        let bad = |env: BTreeMap<String, EnvVar>| {
            let mut f = host_form("v").in_vault(&s);
            f.env = env;
            s.save_host(f).unwrap_err().kind
        };
        assert_eq!(
            bad(BTreeMap::from([("1X".into(), plain("a"))])),
            "InvalidInput"
        );
        let none = EnvVar {
            value: None,
            sealed: false,
            keep: None,
            unseal: false,
        };
        assert_eq!(bad(BTreeMap::from([("A".into(), none)])), "InvalidInput");
        let id = EntityId::new().to_string();
        assert_eq!(
            bad(BTreeMap::from([
                ("A".into(), keep(&id)),
                ("B".into(), keep(&id))
            ])),
            "InvalidInput"
        );
        assert_eq!(
            bad(BTreeMap::from([("A".into(), keep(&id))])),
            "InvalidInput"
        );
    }

    #[tokio::test]
    async fn folder_sealed_env_roundtrips_and_reads() {
        let (_d, s) = unlocked().await;
        let fs = FolderSettingsForm {
            env: Some(BTreeMap::from([("API_KEY".into(), seal_new("k-123"))])),
            ..Default::default()
        };
        s.save_folder_settings(pv(&s), vec!["prod".into()], fs)
            .unwrap();
        let got = s
            .get_folder_settings(pv(&s), vec!["prod".into()])
            .unwrap()
            .env
            .unwrap();
        let sec = got["API_KEY"].keep.clone().unwrap();
        assert!(got["API_KEY"].value.is_none());
        {
            use secrecy::ExposeSecret;
            let v = s
                .sealed_env_value(
                    EnvOwner::Folder {
                        vault_id: pv(&s),
                        path: vec!["prod".into()],
                    },
                    "API_KEY".into(),
                )
                .unwrap();
            assert_eq!(v.expose_secret(), "k-123");
        }
        // Emptied: no env table and the secret deleted.
        let empty = FolderSettingsForm {
            env: Some(BTreeMap::new()),
            ..Default::default()
        };
        s.save_folder_settings(pv(&s), vec!["prod".into()], empty)
            .unwrap();
        assert!(s
            .get_folder_settings(pv(&s), vec!["prod".into()])
            .unwrap()
            .env
            .is_none());
        assert_eq!(
            s.sealed_env_value(
                EnvOwner::Folder {
                    vault_id: pv(&s),
                    path: vec!["prod".into()],
                },
                "API_KEY".into()
            )
            .unwrap_err()
            .kind,
            "NotFound"
        );
        assert!(s
            .with(|u| Ok(u
                .vaults
                .personal()
                .get_secret(parse_id(&sec)?, &u.keys)
                .is_err()))
            .unwrap());
    }

    #[test]
    fn env_values_are_capped_at_32_kib() {
        let var = |n: usize| EnvVar {
            value: Some("x".repeat(n)),
            sealed: false,
            keep: None,
            unseal: false,
        };
        let one = |v| BTreeMap::from([("K".to_owned(), v)]);
        assert!(check_env(&one(var(ENV_VALUE_MAX))).is_ok());
        let e = check_env(&one(var(ENV_VALUE_MAX + 1))).unwrap_err();
        assert!(
            e.message.contains("K is longer than 32 KiB"),
            "{}",
            e.message
        );
    }

    /// The New folder dialog asks as you type: core's whole new-folder rule, sibling case clashes included.
    #[tokio::test]
    async fn check_new_folder_refuses_a_case_only_clash_with_a_sibling() {
        let (_d, s) = unlocked().await;
        s.save_host(host_form("web").in_vault(&s)).unwrap();
        let path = |p: &[&str]| p.iter().map(|x| (*x).to_owned()).collect::<Vec<_>>();
        assert!(s.check_new_folder(pv(&s), path(&["prod"])).is_ok());
        assert!(s.check_new_folder(pv(&s), path(&["prod", "db"])).is_ok());
        assert!(s.check_new_folder(pv(&s), path(&["staging"])).is_ok());
        let e = s.check_new_folder(pv(&s), path(&["Prod"])).unwrap_err();
        assert_eq!(e.kind, "NameTaken");
        assert!(
            e.message.contains("already exists as prod"),
            "{}",
            e.message
        );
        assert!(s.check_new_folder(pv(&s), path(&["PROD", "db"])).is_err());
        assert_eq!(
            s.check_new_folder(pv(&s), path(&["aux"])).unwrap_err().kind,
            "InvalidInput"
        );
    }

    #[test]
    fn check_folder_name_uses_the_strict_rule() {
        assert!(check_folder_name("prod".into()).is_ok());
        let e = check_folder_name("aux".into()).unwrap_err();
        assert_eq!(e.kind, "InvalidInput");
        assert!(e.message.contains("Windows reserves"), "{}", e.message);
        assert!(check_folder_name("a/b".into()).is_err());
        assert!(check_folder_name("name.".into()).is_err());
    }

    /// Run on connect (P96): a folder's snippet reaches the hosts under it, a host's own wins, and
    /// None (`no_startup_snippet`) turns it off for that host or for a whole subfolder.
    #[tokio::test]
    async fn login_snippet_inherited_and_none_turns_it_off() {
        let (_d, s) = unlocked().await;
        let snip = |label: &str| {
            s.save_snippet(crate::commands::snippets::SnippetForm {
                id: None,
                vault_id: Some(pv(&s)),
                label: label.into(),
                body: "echo hi\n".into(),
            })
            .unwrap()
        };
        let (env, own) = (snip("Load env"), snip("Own"));
        let folder = |path: &[&str], f: FolderSettingsForm| {
            s.save_folder_settings(pv(&s), path.iter().map(|p| (*p).into()).collect(), f)
                .unwrap()
        };
        folder(
            &["gpu"],
            FolderSettingsForm {
                startup_snippet: Some(env.clone()),
                ..Default::default()
            },
        );
        folder(
            &["gpu", "quiet"],
            FolderSettingsForm {
                no_startup_snippet: true,
                ..Default::default()
            },
        );
        let host = |label: &str, folder: &[&str], snippet: Option<&String>, off: bool| {
            let mut f = host_form(label).in_vault(&s);
            f.folder = folder.iter().map(|p| (*p).into()).collect();
            f.startup_snippet = snippet.cloned();
            f.no_startup_snippet = off;
            s.save_host(f).unwrap()
        };
        let inherits = host("a", &["gpu"], None, false);
        let overrides = host("b", &["gpu"], Some(&own), false);
        let off = host("c", &["gpu"], None, true);
        let quiet = host("d", &["gpu", "quiet"], None, false);
        let resolved = |id: &str| {
            s.list_hosts()
                .unwrap()
                .into_iter()
                .find(|h| h.id == id)
                .unwrap()
                .startup_snippet
        };
        assert_eq!(resolved(&inherits), Some(env.clone()));
        assert_eq!(resolved(&overrides), Some(own.clone()));
        assert_eq!(resolved(&off), None);
        assert_eq!(resolved(&quiet), None);
        // The off switch round-trips through the editor's form, and excludes a snippet of its own.
        assert!(s.get_host(off.clone()).unwrap().no_startup_snippet);
        assert!(
            s.get_folder_settings(pv(&s), vec!["gpu".into(), "quiet".into()])
                .unwrap()
                .no_startup_snippet
        );
        let mut both = s.get_host(off).unwrap();
        both.startup_snippet = Some(own);
        assert_eq!(s.save_host(both).unwrap_err().kind, "InvalidInput");
    }

    #[tokio::test]
    async fn folder_proxy_roundtrips_and_excludes_no_proxy() {
        let (_d, s) = unlocked().await;
        let fs = FolderSettingsForm {
            proxy: Some(proxy_form(Some("pw"), false)),
            ..Default::default()
        };
        s.save_folder_settings(pv(&s), vec!["prod".into()], fs)
            .unwrap();
        let got = s.get_folder_settings(pv(&s), vec!["prod".into()]).unwrap();
        assert!(got
            .proxy
            .is_some_and(|p| p.has_password && p.password.is_none()));
        let both = FolderSettingsForm {
            proxy: Some(proxy_form(None, false)),
            no_proxy: true,
            no_startup_snippet: false,
            ..Default::default()
        };
        assert_eq!(
            s.save_folder_settings(pv(&s), vec!["prod".into()], both)
                .unwrap_err()
                .kind,
            "InvalidInput"
        );
        let mut bad = host_form("bad").in_vault(&s);
        bad.proxy = Some(ProxyForm {
            port: 0,
            ..proxy_form(None, false)
        });
        assert_eq!(s.save_host(bad).unwrap_err().kind, "InvalidInput");
    }

    /// A save that fails at the put step must leave the stored proxy password readable.
    #[tokio::test]
    async fn failed_save_keeps_the_old_proxy_secret() {
        use secrecy::ExposeSecret;
        let (d, s) = unlocked().await;
        let mut f = host_form("keep").in_vault(&s);
        f.proxy = Some(proxy_form(Some("hunter2"), false));
        let id = s.save_host(f.clone()).unwrap();
        let sec = s
            .with(|u| {
                Ok(u.vaults
                    .personal()
                    .host(parse_id(&id)?)
                    .unwrap()
                    .proxy
                    .clone()
                    .unwrap()
                    .password)
            })
            .unwrap()
            .unwrap();
        // A file where the new folder's directory must go makes the put fail.
        let hosts = walkdir_find(d.path(), "hosts").expect("hosts dir");
        std::fs::write(hosts.join("blocked"), b"x").unwrap();
        f.id = Some(id.clone());
        f.folder = vec!["blocked".into()];
        f.proxy = Some(proxy_form(Some("replacement"), true));
        assert!(s.save_host(f).is_err());
        let still = s
            .with(|u| {
                Ok(u.vaults
                    .personal()
                    .get_secret(sec, &u.keys)
                    .unwrap()
                    .expose_secret()
                    .to_string())
            })
            .unwrap();
        assert_eq!(still, "hunter2");
    }

    fn walkdir_find(dir: &std::path::Path, name: &str) -> Option<std::path::PathBuf> {
        for e in std::fs::read_dir(dir).ok()?.flatten() {
            let p = e.path();
            if p.is_dir() {
                if p.file_name().is_some_and(|n| n == name) {
                    return Some(p);
                }
                if let Some(f) = walkdir_find(&p, name) {
                    return Some(f);
                }
            }
        }
        None
    }

    #[tokio::test]
    async fn proxy_username_needs_password_and_no_colon() {
        let (_d, s) = unlocked().await;
        let mut f = host_form("u").in_vault(&s);
        f.proxy = Some(proxy_form(None, false));
        assert_eq!(s.save_host(f.clone()).unwrap_err().kind, "InvalidInput");
        f.proxy = Some(ProxyForm {
            username: Some("a:b".into()),
            ..proxy_form(Some("pw"), false)
        });
        assert_eq!(s.save_host(f).unwrap_err().kind, "InvalidInput");
    }

    /// M9: a proxy host over 253 bytes, or any field with a control character, is refused.
    #[test]
    fn proxy_host_is_capped_and_control_free() {
        let p = |host: &str, user: Option<&str>| {
            check_proxy(
                &Some(ProxyForm {
                    host: host.into(),
                    username: user.map(Into::into),
                    ..proxy_form(Some("pw"), false)
                }),
                false,
            )
        };
        assert!(p("proxy.example.com", Some("u")).is_ok());
        assert!(p(&"a".repeat(253), None).is_ok());
        for bad in [
            p(&"a".repeat(254), None),
            p("a\u{7f}b", None),
            p("p", Some("u\u{1b}")),
        ] {
            assert_eq!(bad.unwrap_err().kind, "InvalidInput");
        }
    }
}
