//! The one error type every command returns: `{ kind, message }`. Messages come from
//! `CoreError`'s Display, which never carries secret material.
use hopline_core::CoreError;
use serde::Serialize;
use specta::Type;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Type)]
pub struct AppError {
    pub kind: String,
    pub message: String,
}

pub type Result<T> = std::result::Result<T, AppError>;

impl AppError {
    pub fn new(kind: &str, message: impl Into<String>) -> Self {
        Self {
            kind: kind.into(),
            message: message.into(),
        }
    }
    pub fn locked() -> Self {
        Self::new("Locked", "the vault is locked")
    }
    pub fn invalid(message: impl Into<String>) -> Self {
        Self::new("InvalidInput", message)
    }
    pub fn not_found(message: impl Into<String>) -> Self {
        Self::new("NotFound", message)
    }
}

impl From<CoreError> for AppError {
    fn from(e: CoreError) -> Self {
        let kind = match &e {
            CoreError::Io(_) => "Io",
            CoreError::Git(_) => "Git",
            CoreError::Parse(_) => "Parse",
            CoreError::ReadOnlyVault => "ReadOnlyVault",
            CoreError::DanglingRef { .. } => "DanglingRef",
            CoreError::JumpCycle(_) => "JumpCycle",
            CoreError::NotFound(_) => "NotFound",
            CoreError::Conflict(_) => "Conflict",
            CoreError::WrongPassphrase => "WrongPassphrase",
            CoreError::KeyFileDamaged(_) => "KeyFileDamaged",
            CoreError::WrongRecoveryKey => "WrongRecoveryKey",
            CoreError::Crypto(_) => "Crypto",
            CoreError::HostKeyMismatch { .. } => "HostKeyMismatch",
            CoreError::HostKeyRejected => "HostKeyRejected",
            CoreError::AuthFailed { .. } => "AuthFailed",
            CoreError::Ssh(_) => "Ssh",
            CoreError::Timeout => "Timeout",
            CoreError::InvalidKey(_) => "InvalidKey",
        };
        Self::new(kind, e.to_string())
    }
}

impl From<std::io::Error> for AppError {
    fn from(e: std::io::Error) -> Self {
        CoreError::from(e).into()
    }
}
