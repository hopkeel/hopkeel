use thiserror::Error;

#[derive(Debug, Error)]
pub enum CoreError {
    #[error("io error: {0}")]
    Io(#[from] std::io::Error),
    #[error("git error: {0}")]
    Git(#[from] git2::Error),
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
    #[error("wrong passphrase")]
    WrongPassphrase,
    #[error("device key file is damaged: {0}")]
    KeyFileDamaged(String),
    #[error("recovery key does not match this device store")]
    WrongRecoveryKey,
    /// Never carries secret material, only a generic reason.
    #[error("crypto error: {0}")]
    Crypto(String),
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
    fn io_error_converts() {
        let e: CoreError = std::io::Error::other("x").into();
        assert!(matches!(e, CoreError::Io(_)));
    }
}
