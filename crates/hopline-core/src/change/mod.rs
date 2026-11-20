//! Signed change-set manifests (M3-R4): every commit Hopline makes with a signer carries one,
//! signed by the device's Ed25519 key. Later verification reads these, never git's own signatures.

mod manifest;

pub use manifest::{embed, extract, FileHash, Kind, Manifest, Signed, NAMESPACE};

use crate::model::EntityId;
use crate::Result;

/// Who signs a change: one device of one person.
pub trait Signer {
    fn person(&self) -> EntityId;
    fn device(&self) -> EntityId;
    fn public_key(&self) -> ssh_key::PublicKey;
    /// An sshsig over `msg` in `namespace`.
    fn sign(&self, namespace: &str, msg: &[u8]) -> Result<ssh_key::SshSig>;
}
