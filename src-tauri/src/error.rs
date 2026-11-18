//! The one error type every command returns: `{ kind, message }`. Messages come from
//! `CoreError`'s Display, which never carries secret material.
use hopline_core::CoreError;
use serde::Serialize;
use specta::Type;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Type)]
pub struct AppError {
    pub kind: String,
    pub message: String,
    /// Structured fields for errors the UI renders specially (host-key mismatch); null otherwise.
    pub details: Option<Box<MismatchDetails>>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Type)]
pub struct MismatchDetails {
    pub hop: String,
    pub host: String,
    pub port: u16,
    pub presented: String,
    pub expected: Vec<String>,
}

pub type Result<T> = std::result::Result<T, AppError>;

impl AppError {
    pub fn new(kind: &str, message: impl Into<String>) -> Self {
        Self {
            kind: kind.into(),
            message: message.into(),
            details: None,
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
        let mut out = Self::new(kind, e.to_string());
        if let CoreError::HostKeyMismatch {
            hop,
            host,
            port,
            presented,
            expected,
        } = &e
        {
            out.details = Some(Box::new(MismatchDetails {
                hop: hop.clone(),
                host: host.clone(),
                port: *port,
                presented: presented.clone(),
                expected: expected.clone(),
            }));
        }
        out
    }
}

impl From<std::io::Error> for AppError {
    fn from(e: std::io::Error) -> Self {
        CoreError::from(e).into()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mismatch_serialises_details_and_others_null() {
        let e: AppError = CoreError::HostKeyMismatch {
            hop: "bastion".into(),
            host: "h.example".into(),
            port: 22,
            presented: "SHA256:new".into(),
            expected: vec!["SHA256:old".into()],
        }
        .into();
        let v = serde_json::to_value(&e).unwrap();
        assert_eq!(v["kind"], "HostKeyMismatch");
        assert_eq!(v["details"]["expected"][0], "SHA256:old");
        assert_eq!(v["details"]["port"], 22);
        let n = serde_json::to_value(AppError::locked()).unwrap();
        assert!(n["details"].is_null());
    }
}
