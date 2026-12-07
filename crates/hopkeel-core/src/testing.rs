//! Fixtures shared by this crate's integration tests (feature `test-support`). Never enabled for
//! dependents; only from dev-dependencies, like `test-kdf`.
#![expect(
    clippy::unwrap_used,
    reason = "test fixtures: a setup that fails should fail the test there"
)]

use crate::change::Signer;
use crate::crypto::KeyStore;
use crate::model::{AuthMethod, EntityId, FolderPath, Identity};
use crate::policy::{Device, Member, Role};
use crate::store::ChangeId;
use crate::sync::creator_trust;
use crate::vault::Vault;
use crate::verify::advance;

/// The folder at `segs` (root when empty).
#[must_use]
pub fn folder(segs: &[&str]) -> FolderPath {
    FolderPath::new(segs.iter().map(|s| s.to_string()).collect()).unwrap()
}

/// `ks`'s person as a team member with `role` and that one device.
#[must_use]
pub fn member_of(ks: &KeyStore, role: Role) -> Member {
    Member {
        id: ks.person(),
        slug: ks.device_name().to_owned(),
        name: ks.device_name().to_owned(),
        role,
        recovery: ks.recovery_recipient().to_string(),
        devices: vec![Device {
            id: ks.device(),
            name: ks.device_name().to_owned(),
            age: ks.age_recipient().to_string(),
            ssh: ks.public_key().to_openssh().unwrap(),
            added: 1,
            added_by: None,
        }],
    }
}

/// An identity `root` signing in with the password sealed as `secret`.
#[must_use]
pub fn password_identity(label: &str, secret: EntityId) -> Identity {
    Identity {
        totp: None,
        id: EntityId::new(),
        slug: String::new(),
        label: label.into(),
        username: "root".into(),
        auth: AuthMethod::Password { secret },
    }
}

/// The vault's latest change.
#[must_use]
pub fn head(v: &Vault) -> ChangeId {
    v.store().unwrap().head().unwrap().unwrap()
}

/// The paths the change `c` lists in its manifest.
#[must_use]
pub fn files_of(v: &Vault, c: &ChangeId) -> Vec<String> {
    let msg = v.store().unwrap().message(c).unwrap();
    let s = crate::change::extract(&msg).unwrap().unwrap();
    s.manifest.files.iter().map(|f| f.path.clone()).collect()
}

/// Every change on top of the vault's genesis verifies for a device that pinned `admin`.
pub fn assert_verifies(v: &Vault, admin: &KeyStore) {
    let mut t = creator_trust(v.id(), admin);
    let h = head(v);
    let a = advance(v.store().unwrap(), &mut t, &h).unwrap();
    assert!(a.unverified.is_empty(), "{:?}", a.unverified);
    assert_eq!(a.new_head, Some(h));
}
