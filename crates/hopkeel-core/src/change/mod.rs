//! Signed change-set manifests (M3-R4): every commit Hopkeel makes with a signer carries one,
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
    /// The device's name, as its members-file entry carries it.
    fn device_name(&self) -> &str;
    /// The device's age recipient: secrets are sealed to it.
    fn age_recipient(&self) -> age::x25519::Recipient;
    /// An sshsig over `msg` in `namespace`.
    fn sign(&self, namespace: &str, msg: &[u8]) -> Result<ssh_key::SshSig>;
}
