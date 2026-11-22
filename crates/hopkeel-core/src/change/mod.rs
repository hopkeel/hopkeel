//! Signed change-set manifests (M3-R4): every commit Hopkeel makes with a signer carries one,
//! signed by the device's Ed25519 key. Later verification reads these, never git's own signatures.

mod manifest;
pub mod summary;
pub mod waiting;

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
    /// The device's age identity, to re-seal secrets when who reads them changes (§6.4). None:
    /// this signer cannot open secrets, so a change needing a re-seal is refused.
    fn age_identity(&self) -> Option<&age::x25519::Identity> {
        None
    }
    /// The person's recovery recipient: a personal vault seals every secret to it.
    fn recovery(&self) -> Option<age::x25519::Recipient> {
        None
    }
}
