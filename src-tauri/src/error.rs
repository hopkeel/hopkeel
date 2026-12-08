//! The one error type every command returns: `{ kind, message }`. Messages come from
//! `CoreError`'s Display, which never carries secret material.
use hopkeel_core::CoreError;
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
    /// Where the blocking pins live, so the UI can say how to clear them.
    pub sources: Vec<PinSource>,
}

/// Mirrors the core `PinSource`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Type)]
pub enum PinSource {
    /// A saved key in the vault (Keychain > Known hosts).
    Vault,
    /// A line in the user's `~/.ssh/known_hosts`.
    UserFile,
    /// An `@revoked` line in `~/.ssh/known_hosts` matches the presented key.
    Revoked,
}

impl From<hopkeel_core::ssh::known_hosts::PinSource> for PinSource {
    fn from(s: hopkeel_core::ssh::known_hosts::PinSource) -> Self {
        use hopkeel_core::ssh::known_hosts::PinSource as C;
        match s {
            C::Vault => Self::Vault,
            C::UserFile => Self::UserFile,
            C::Revoked => Self::Revoked,
        }
    }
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
        let mut out = Self::new(e.kind(), e.to_string());
        if let CoreError::HostKeyMismatch(m) = &e {
            out.details = Some(Box::new(MismatchDetails {
                hop: m.hop.clone(),
                host: m.host.clone(),
                port: m.port,
                presented: m.presented.clone(),
                expected: m.expected.clone(),
                sources: m.sources.iter().map(|&s| s.into()).collect(),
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
    fn cancelled_prompt_is_its_own_kind() {
        let e: AppError = CoreError::Cancelled {
            hop: "bastion".into(),
            what: "password prompt",
        }
        .into();
        let v = serde_json::to_value(&e).unwrap();
        assert_eq!(v["kind"], "Cancelled");
        assert_eq!(v["message"], "password prompt cancelled for bastion");
    }

    #[test]
    fn a_device_not_in_the_vault_is_its_own_kind_in_plain_words() {
        let e: AppError = CoreError::NotInVault {
            vault: "Platform team".into(),
            admins: vec!["Priya".into(), "Marco".into()],
        }
        .into();
        assert_eq!(e.kind, "NotInVault");
        assert_eq!(
            e.message,
            "This device isn't in Platform team yet. Add it from Settings › Devices on another of your computers, or ask Priya and Marco."
        );
    }

    #[test]
    fn mismatch_serialises_details_and_others_null() {
        let e: AppError = CoreError::HostKeyMismatch(Box::new(hopkeel_core::Mismatch {
            hop: "bastion".into(),
            host: "h.example".into(),
            port: 22,
            presented: "SHA256:new".into(),
            expected: vec!["SHA256:old".into()],
            sources: vec![
                hopkeel_core::ssh::known_hosts::PinSource::Vault,
                hopkeel_core::ssh::known_hosts::PinSource::UserFile,
            ],
        }))
        .into();
        let v = serde_json::to_value(&e).unwrap();
        assert_eq!(v["kind"], "HostKeyMismatch");
        assert_eq!(
            v["details"]["sources"],
            serde_json::json!(["Vault", "UserFile"])
        );
        assert_eq!(v["details"]["expected"][0], "SHA256:old");
        assert_eq!(v["details"]["port"], 22);
        let n = serde_json::to_value(AppError::locked()).unwrap();
        assert!(n["details"].is_null());
    }
}
