use thiserror::Error;

#[derive(Debug, Error)]
pub enum CoreError {
    #[error("io error: {0}")]
    Io(#[from] std::io::Error),
    /// The vault's history store failed (git today); never carries secret material.
    #[error("the vault's history couldn't be read or saved: {0}")]
    Store(String),
    #[error("parse error: {0}")]
    Parse(String),
    #[error("vault was written by a newer version and is read-only")]
    ReadOnlyVault,
    #[error("dangling reference from {from:?} to {to:?}")]
    DanglingRef {
        from: crate::model::EntityId,
        to: crate::model::EntityId,
    },
    #[error("jump cycle: {0:?}")]
    JumpCycle(Vec<crate::model::EntityId>),
    #[error("not found: {0}")]
    NotFound(String),
    #[error("conflict: {0}")]
    Conflict(String),
    /// A name already used where names must differ (a sibling folder, a member): the form's own check, so the UI
    /// keeps it inline. Kept apart from `Conflict`, which is also "the vault changed meanwhile".
    #[error("{0}")]
    NameTaken(String),
    /// Arguments that can never work together (e.g. the same item listed twice).
    #[error("invalid input: {0}")]
    InvalidInput(String),
    #[error("wrong passphrase")]
    WrongPassphrase,
    #[error("device key file is damaged: {0}")]
    KeyFileDamaged(String),
    #[error("recovery key does not match this device store")]
    WrongRecoveryKey,
    /// `unlock-totp.age` cannot be read or decrypted. Unlock fails closed; the recovery key is the way out.
    #[error("two-step data damaged; use your recovery key")]
    UnlockCodeDamaged,
    /// Never carries secret material, only a generic reason.
    #[error("crypto error: {0}")]
    Crypto(String),
    /// Hard block: never prompted. Fingerprints only.
    #[error("host key for {}:{} ({}) has changed: presented {}, expected one of {:?}", .0.host, .0.port, .0.hop, .0.presented, .0.expected)]
    HostKeyMismatch(Box<Mismatch>),
    #[error("host key rejected")]
    HostKeyRejected,
    /// `reason` names the methods the server offered; never secret material.
    #[error("authentication failed for {hop}: {reason}")]
    AuthFailed { hop: String, reason: String },
    /// The user dismissed a prompt (password, key passphrase, keyboard-interactive); `what` names it.
    #[error("{what} cancelled for {hop}")]
    Cancelled { hop: String, what: &'static str },
    #[error("ssh error: {0}")]
    Ssh(String),
    /// Reaching or negotiating with a proxy failed; never carries the proxy's credentials.
    #[error("proxy error: {0}")]
    Proxy(String),
    #[error("timed out")]
    Timeout,
    /// SFTP could not start or stopped; the reason's text is help for the user, quoting server
    /// text only sanitised and capped.
    #[error("{reason}")]
    SftpUnavailable {
        reason: crate::sftp::start::SftpFailure,
    },
    /// Unparseable or undecryptable private key; the reason never holds key bytes.
    #[error("invalid key: {0}")]
    InvalidKey(String),
    /// A tool Hopkeel needs is missing on this machine (e.g. the git credential helper).
    #[error("unavailable: {0}")]
    Unavailable(String),
    /// A sync remote refused or failed the exchange (HTTP status, TLS, redirect, protocol).
    /// Never carries credentials.
    #[error("the repository failed: {0}")]
    Remote(String),
    /// This device is not listed in the team vault's members: it is open read-only.
    #[error("this device is not a member of the vault")]
    NotAMember,
    /// This device can't open the vault's secrets: they aren't sealed to it (a paired device the
    /// team vault hasn't added yet). `admins` names the other admins who can add it; empty when
    /// unknown or when this person is the only admin.
    #[error("This device isn't in {vault} yet. Add it from Settings › Devices on another of your computers{}.", or_ask(.admins))]
    NotInVault { vault: String, admins: Vec<String> },
    /// The vault's policy does not let this device make the change (an admin-only action).
    #[error("not allowed: {0}")]
    Forbidden(String),
    /// A security change (members, access, rules) would sit behind changes waiting to be sent
    /// (owner R2): the text is the count, "2 changes".
    #[error("Send or discard the {0} waiting to be sent first.")]
    WaitingToSend(String),
    /// The remote desktop (Guacamole) server's session has ended: its token expired or was
    /// signed out. The way on is to sign in again.
    #[error("you're signed out of the remote desktop server; sign in again")]
    SignInNeeded,
    /// A remote desktop (Guacamole) server failed or answered something unusable; the text
    /// finishes the sentence. Never carries a token or credentials.
    #[error("the remote desktop server {0}")]
    Guac(String),
    /// A background task failed (panicked or was cancelled); the text says what it was doing.
    #[error("internal error: {0}")]
    Internal(String),
}

impl CoreError {
    /// The variant's name, as the UI's `AppError.kind` and the connection log show it.
    pub fn kind(&self) -> &'static str {
        match self {
            CoreError::Io(_) => "Io",
            CoreError::Store(_) => "Store",
            CoreError::Parse(_) => "Parse",
            CoreError::ReadOnlyVault => "ReadOnlyVault",
            CoreError::DanglingRef { .. } => "DanglingRef",
            CoreError::JumpCycle(_) => "JumpCycle",
            CoreError::NotFound(_) => "NotFound",
            CoreError::Conflict(_) => "Conflict",
            CoreError::NameTaken(_) => "NameTaken",
            CoreError::InvalidInput(_) => "InvalidInput",
            CoreError::WrongPassphrase => "WrongPassphrase",
            CoreError::KeyFileDamaged(_) => "KeyFileDamaged",
            CoreError::WrongRecoveryKey => "WrongRecoveryKey",
            CoreError::UnlockCodeDamaged => "UnlockCodeDamaged",
            CoreError::Crypto(_) => "Crypto",
            CoreError::HostKeyMismatch(_) => "HostKeyMismatch",
            CoreError::HostKeyRejected => "HostKeyRejected",
            CoreError::AuthFailed { .. } => "AuthFailed",
            CoreError::Cancelled { .. } => "Cancelled",
            CoreError::Ssh(_) => "Ssh",
            CoreError::Proxy(_) => "Proxy",
            CoreError::Timeout => "Timeout",
            CoreError::SftpUnavailable { .. } => "SftpUnavailable",
            CoreError::InvalidKey(_) => "InvalidKey",
            CoreError::Unavailable(_) => "Unavailable",
            CoreError::Remote(_) => "Remote",
            CoreError::NotAMember => "NotAMember",
            CoreError::NotInVault { .. } => "NotInVault",
            CoreError::Forbidden(_) => "Forbidden",
            CoreError::WaitingToSend(_) => "WaitingToSend",
            CoreError::SignInNeeded => "SignInNeeded",
            CoreError::Guac(_) => "Guac",
            CoreError::Internal(_) => "Internal",
        }
    }
}

/// "Priya", "Priya and Marco", "Priya, Marco and Sam"; "An admin" when none are known.
/// ", or ask Priya and Marco" (nothing when no one else is known).
fn or_ask(names: &[String]) -> String {
    match names {
        [] => String::new(),
        [one] => format!(", or ask {one}"),
        [rest @ .., last] => format!(", or ask {} and {last}", rest.join(", ")),
    }
}

impl From<russh::Error> for CoreError {
    fn from(e: russh::Error) -> Self {
        CoreError::Ssh(e.to_string())
    }
}

impl From<toml::de::Error> for CoreError {
    fn from(e: toml::de::Error) -> Self {
        CoreError::Parse(e.to_string())
    }
}

pub type Result<T> = std::result::Result<T, CoreError>;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn not_in_vault_names_the_vault_and_its_admins() {
        let e = |admins: &[&str]| {
            CoreError::NotInVault {
                vault: "Platform team".into(),
                admins: admins.iter().map(|&a| a.to_owned()).collect(),
            }
            .to_string()
        };
        let head = "This device isn't in Platform team yet. Add it from Settings › Devices on another of your computers";
        assert_eq!(
            e(&["Priya", "Marco", "Sam"]),
            format!("{head}, or ask Priya, Marco and Sam.")
        );
        assert_eq!(e(&["Priya"]), format!("{head}, or ask Priya."));
        // This person the only admin, or no admins known: their own computers only.
        assert_eq!(e(&[]), format!("{head}."));
    }

    #[test]
    fn io_error_converts() {
        let e: CoreError = std::io::Error::other("x").into();
        assert!(matches!(e, CoreError::Io(_)));
    }
}

/// Details of a changed host key. Boxed in `CoreError` to keep the error small.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Mismatch {
    pub hop: String,
    pub host: String,
    pub port: u16,
    pub presented: String,
    pub expected: Vec<String>,
    /// Where the blocking pins live.
    pub sources: Vec<crate::ssh::known_hosts::PinSource>,
}
