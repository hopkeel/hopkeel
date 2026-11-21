//! A person's public keys as one file (M3-R14): Settings › "Share my keys…" saves it as
//! `<name>.hopkeel-keys`, and an admin's Add person (or an invite's join request) reads it. Public
//! keys only: nothing in it is secret. Every key is checked on read.
use serde::{Deserialize, Serialize};
use ssh_key::HashAlg;

use crate::model::EntityId;
use crate::policy::{Device, Member, Role};
use crate::{CoreError, Result};

/// The file extension, without the dot.
pub const EXTENSION: &str = "hopkeel-keys";
/// A bundle file is never bigger than this (a join request carries one within a 64 KiB ref).
pub const MAX_BYTES: usize = 32 << 10;
const MAX_DEVICES: usize = 32;
const MAX_NAME: usize = 100;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BundleDevice {
    pub id: EntityId,
    pub name: String,
    /// age recipient.
    pub age: String,
    /// OpenSSH public key line.
    pub ssh: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct KeyBundle {
    pub format: u32,
    pub person: EntityId,
    pub name: String,
    /// The person's recovery age recipient.
    pub recovery: String,
    pub devices: Vec<BundleDevice>,
}

fn bad(why: impl Into<String>) -> CoreError {
    CoreError::InvalidKey(why.into())
}

pub(crate) fn check_name(what: &str, n: &str) -> Result<()> {
    if n.trim().is_empty() || n.chars().count() > MAX_NAME || n.chars().any(char::is_control) {
        return Err(bad(format!(
            "{what} is 1 to {MAX_NAME} characters, with no control characters"
        )));
    }
    Ok(())
}

pub(crate) fn age_key(what: &str, s: &str) -> Result<()> {
    s.parse::<age::x25519::Recipient>()
        .map(|_| ())
        .map_err(|_| bad(format!("{what} is not an age public key")))
}

/// The `SHA256:` fingerprint of a device's ssh key, which must be ed25519 (what Hopkeel devices
/// sign with; nothing else is accepted from a bundle).
pub(crate) fn ssh_fp(s: &str) -> Result<String> {
    let k = ssh_key::PublicKey::from_openssh(s)
        .map_err(|_| bad("a device's ssh key is not an OpenSSH public key"))?;
    if k.algorithm() != ssh_key::Algorithm::Ed25519 {
        return Err(bad("a device's ssh key must be ed25519"));
    }
    Ok(k.fingerprint(HashAlg::Sha256).to_string())
}

impl KeyBundle {
    /// Parses and checks a bundle: format 1, a name, a recovery key and 1 to 32 devices, each with
    /// a distinct id and valid age and ssh public keys.
    pub fn parse(text: &str) -> Result<KeyBundle> {
        if text.len() > MAX_BYTES {
            return Err(bad("a key bundle is at most 32 KiB"));
        }
        let mut b: KeyBundle =
            toml::from_str(text).map_err(|_| bad("not a Hopkeel key bundle (.hopkeel-keys)"))?;
        b.check()?;
        // Age keys in their canonical form: a vault never lands another spelling of a key.
        b.recovery = crate::policy::canon_age(&b.recovery);
        for d in &mut b.devices {
            d.age = crate::policy::canon_age(&d.age);
        }
        Ok(b)
    }

    fn check(&self) -> Result<()> {
        if self.format != 1 {
            return Err(bad(format!(
                "key bundle format {} is not supported",
                self.format
            )));
        }
        check_name("the person's name", &self.name)?;
        age_key("the recovery key", &self.recovery)?;
        if self.devices.is_empty() || self.devices.len() > MAX_DEVICES {
            return Err(bad(format!(
                "a key bundle lists 1 to {MAX_DEVICES} devices"
            )));
        }
        let mut ids = std::collections::BTreeSet::new();
        let mut fps = std::collections::BTreeSet::new();
        for d in &self.devices {
            check_name("a device name", &d.name)?;
            age_key("a device's age key", &d.age)?;
            if !ids.insert(d.id) || !fps.insert(ssh_fp(&d.ssh)?) {
                return Err(bad("a key bundle lists a device twice"));
            }
        }
        Ok(())
    }

    pub fn to_toml(&self) -> Result<String> {
        toml::to_string(self).map_err(|e| CoreError::Parse(e.to_string()))
    }

    /// The bundle of `m`'s devices that have an age key (a provisional entry has none).
    pub fn from_member(m: &Member) -> Result<KeyBundle> {
        let b = KeyBundle {
            format: 1,
            person: m.id,
            name: m.name.clone(),
            recovery: m.recovery.clone(),
            devices: m
                .devices
                .iter()
                .filter(|d| !d.age.is_empty())
                .map(|d| BundleDevice {
                    id: d.id,
                    name: d.name.clone(),
                    age: d.age.clone(),
                    ssh: d.ssh.clone(),
                })
                .collect(),
        };
        b.check()?;
        Ok(b)
    }

    /// The members-file entry for this person (role `role`), devices added now by `by`.
    pub fn member(&self, role: Role, by: EntityId, now: i64) -> Member {
        Member {
            id: self.person,
            slug: self.person.to_string(),
            name: self.name.clone(),
            role,
            recovery: self.recovery.clone(),
            devices: self
                .devices
                .iter()
                .map(|d| Device {
                    id: d.id,
                    name: d.name.clone(),
                    age: d.age.clone(),
                    ssh: d.ssh.clone(),
                    added: now,
                    added_by: Some(by),
                })
                .collect(),
        }
    }

    /// The recovery key's fingerprint: `SHA256:` and the unpadded base64 of the SHA-256 of its
    /// recipient text, to compare by eye.
    pub fn recovery_fingerprint(&self) -> String {
        use sha2::Digest;
        let d = sha2::Sha256::digest(self.recovery.as_bytes());
        format!("SHA256:{}", data_encoding::BASE64_NOPAD.encode(&d))
    }

    /// A digest of the whole bundle (SHA-256 of its canonical TOML, hex): Approve names the exact
    /// bundle the admin was shown.
    pub fn digest(&self) -> Result<String> {
        use sha2::Digest;
        Ok(data_encoding::HEXLOWER.encode(&sha2::Sha256::digest(self.to_toml()?.as_bytes())))
    }

    /// The `SHA256:` fingerprint of the first device's ssh key (what Members shows, M3-R17).
    pub fn fingerprint(&self) -> Result<String> {
        let d = self
            .devices
            .first()
            .ok_or_else(|| bad("a key bundle lists no device"))?;
        ssh_fp(&d.ssh)
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use ssh_key::rand_core::OsRng;

    const RSA: &str = "ssh-rsa AAAAB3NzaC1yc2EAAAADAQABAAAAgQC9XCRBGUGqfzLiYkqrT3V9yaYcckFFQW8SEToy41+K2PLB/K1YtV25LJ0lY7wZKLkHuxc0DSqwMsXAjdDEDRlUjCoV+MhgAvUN6UkEIv/MWAFBuaEkRs/jza0bE016+PAGFB3a6gw8hI7cJOEUAtC37D7xFsPrM9o3+NTkFWUB/w==";

    pub(crate) fn bundle(name: &str) -> KeyBundle {
        let ssh = ssh_key::PrivateKey::random(&mut OsRng, ssh_key::Algorithm::Ed25519)
            .unwrap()
            .public_key()
            .to_openssh()
            .unwrap();
        KeyBundle {
            format: 1,
            person: EntityId::new(),
            name: name.into(),
            recovery: age::x25519::Identity::generate().to_public().to_string(),
            devices: vec![BundleDevice {
                id: EntityId::new(),
                name: format!("{name}-laptop"),
                age: age::x25519::Identity::generate().to_public().to_string(),
                ssh,
            }],
        }
    }

    /// A key file may spell its age keys in uppercase (bech32 allows it): they are stored in
    /// the canonical form, and the recovery fingerprint is the canonical key's.
    #[test]
    fn age_keys_are_stored_canonical() {
        let b = bundle("Ben");
        let mut up = b.clone();
        up.recovery = b.recovery.to_uppercase();
        up.devices[0].age = b.devices[0].age.to_uppercase();
        let parsed = KeyBundle::parse(&up.to_toml().unwrap()).unwrap();
        assert_eq!(parsed.recovery, b.recovery);
        assert_eq!(parsed.devices[0].age, b.devices[0].age);
        assert_eq!(parsed.recovery_fingerprint(), b.recovery_fingerprint());
    }

    #[test]
    fn bundle_round_trips_as_toml() {
        let b = bundle("ana");
        let text = b.to_toml().unwrap();
        assert_eq!(KeyBundle::parse(&text).unwrap(), b);
        assert!(b.fingerprint().unwrap().starts_with("SHA256:"));
        let m = b.member(Role::Member, EntityId::new(), 5);
        assert_eq!(KeyBundle::from_member(&m).unwrap(), b);
    }

    #[test]
    fn bundle_with_bad_key_is_rejected() {
        let good = bundle("ana");
        type Edit = Box<dyn Fn(&mut KeyBundle)>;
        let cases: Vec<(&str, Edit)> = vec![
            ("recovery", Box::new(|b| b.recovery = "age1nope".into())),
            ("age", Box::new(|b| b.devices[0].age = "x".into())),
            (
                "ssh",
                Box::new(|b| b.devices[0].ssh = "ssh-ed25519 AAAA".into()),
            ),
            ("format", Box::new(|b| b.format = 2)),
            ("name", Box::new(|b| b.name = " ".into())),
            ("rsa", Box::new(|b| b.devices[0].ssh = RSA.into())),
            ("devices", Box::new(|b| b.devices.clear())),
            (
                "twice",
                Box::new(|b| {
                    let d = b.devices[0].clone();
                    b.devices.push(d);
                }),
            ),
        ];
        for (what, f) in cases {
            let mut b = good.clone();
            f(&mut b);
            let text = toml::to_string(&b).unwrap();
            let e = KeyBundle::parse(&text).unwrap_err();
            assert_eq!(e.kind(), "InvalidKey", "{what}: {e}");
        }
        // Unknown keys and junk are refused, not ignored.
        let extra = format!("{}secret = \"x\"\n", good.to_toml().unwrap());
        assert!(KeyBundle::parse(&extra).is_err());
        assert!(KeyBundle::parse("not toml [").is_err());
        assert!(KeyBundle::parse(&"#".repeat(MAX_BYTES + 1)).is_err());
    }
}
