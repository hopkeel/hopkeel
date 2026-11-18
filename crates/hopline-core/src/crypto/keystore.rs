//! Device key store (spec §6.3). `device.age` holds the age X25519 identity and the SSH
//! ed25519 signing key, age-scrypt-encrypted with the master passphrase. Private keys
//! never leave this directory, which must be outside any vault.
//!
//! `device.age` plaintext (binary): `b"HLK1"`, then two fields, each a u32 big-endian
//! length followed by UTF-8 bytes: the `AGE-SECRET-KEY-1…` string, the OpenSSH private key.
//!
//! Unlock error mapping from `age::DecryptError` (decided in this order):
//! - header unparseable/truncated (`Decryptor::new_buffered` fails, any variant) -> `KeyFileDamaged`
//! - header parses but is not a scrypt recipient (`!is_scrypt()`) -> `KeyFileDamaged`
//! - `DecryptionFailed` (scrypt AEAD), `NoMatchingKeys`, `InvalidMac`, `KeyDecryptionFailed`
//!   -> `WrongPassphrase`
//! - `InvalidHeader`, `UnknownFormat`, `ExcessiveWork`, `Io`, anything else in `decrypt` -> `KeyFileDamaged`
//! - header decrypts but the payload stream fails (truncated/corrupt body) -> `KeyFileDamaged`
//! - payload decrypts but is not our format, or `device.pub.toml`/`recovery.pub` is
//!   missing or unparseable -> `KeyFileDamaged`
//!
//! Unlock never writes.

use std::fs;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};

use age::x25519::{Identity, Recipient};
use age::DecryptError;
use secrecy::{ExposeSecret, SecretString};
use serde::{Deserialize, Serialize};
use ssh_key::rand_core::OsRng;
use ssh_key::{Algorithm, LineEnding};
use zeroize::Zeroizing;

use crate::model::EntityId;
use crate::{CoreError, Result};

const MAGIC: &[u8; 4] = b"HLK1";
const DEVICE_FILE: &str = "device.age";
const BACKUP_FILE: &str = "device.age.bak";
const PUB_FILE: &str = "device.pub.toml";
const RECOVERY_FILE: &str = "recovery.pub";

#[derive(Serialize, Deserialize)]
struct PubFile {
    device_id: EntityId,
    name: String,
    age_recipient: String,
    ssh_public_key: String,
}

/// The recovery identity: an extra recipient of everything, shown once.
pub struct RecoveryKey(Identity);

impl RecoveryKey {
    /// The `AGE-SECRET-KEY-1…` string to show the user once.
    pub fn display(&self) -> SecretString {
        self.0.to_string()
    }
    pub fn recipient(&self) -> Recipient {
        self.0.to_public()
    }
    pub fn identity(&self) -> &Identity {
        &self.0
    }
    pub fn from_secret(s: &SecretString) -> Result<Self> {
        s.expose_secret()
            .trim()
            .parse::<Identity>()
            .map(Self)
            .map_err(|_| CoreError::Parse("not a valid recovery key".into()))
    }
}

impl std::fmt::Debug for RecoveryKey {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("RecoveryKey(<redacted>)")
    }
}

pub struct KeyStore {
    id: EntityId,
    name: String,
    identity: Identity,
    ssh: ssh_key::PrivateKey,
    recovery: Recipient,
}

impl std::fmt::Debug for KeyStore {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("KeyStore")
            .field("id", &self.id)
            .field("name", &self.name)
            .finish_non_exhaustive()
    }
}

fn damaged(e: impl std::fmt::Display) -> CoreError {
    CoreError::KeyFileDamaged(e.to_string())
}

fn crypto(e: impl std::fmt::Display) -> CoreError {
    CoreError::Crypto(e.to_string())
}

fn put_field(out: &mut Vec<u8>, f: &[u8]) {
    out.extend_from_slice(&(f.len() as u32).to_be_bytes());
    out.extend_from_slice(f);
}

fn take_field<'a>(b: &mut &'a [u8]) -> Option<&'a str> {
    let n = u32::from_be_bytes(b.get(..4)?.try_into().ok()?) as usize;
    let f = b.get(4..4usize.checked_add(n)?)?;
    *b = &b[4 + n..];
    std::str::from_utf8(f).ok()
}

fn tmp_for(path: &Path) -> PathBuf {
    let name = path.file_name().expect("file name").to_string_lossy();
    path.with_file_name(format!(".{name}.{}.tmp", ulid::Ulid::generate()))
}

/// `create_new` (never overwrites) with mode 0600 on unix, fsynced.
fn write_tmp(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    let mut o = fs::OpenOptions::new();
    o.write(true).create_new(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut o, 0o600);
    let mut f = o.open(path)?;
    f.write_all(bytes)?;
    f.sync_all()
}

/// Everything freshly generated for one device, serialized and ready to write.
struct Fresh {
    id: EntityId,
    identity: Identity,
    ssh: ssh_key::PrivateKey,
    device_age: Vec<u8>,
    pub_toml: String,
}

fn fresh(name: &str, passphrase: &SecretString, log_n: Option<u8>) -> Result<Fresh> {
    let identity = Identity::generate();
    let ssh = ssh_key::PrivateKey::random(&mut OsRng, Algorithm::Ed25519).map_err(crypto)?;
    let id = EntityId::new();

    let age_str = identity.to_string();
    let ssh_str = ssh.to_openssh(LineEnding::LF).map_err(crypto)?;
    let mut payload = Zeroizing::new(MAGIC.to_vec());
    put_field(&mut payload, age_str.expose_secret().as_bytes());
    put_field(&mut payload, ssh_str.as_bytes());

    let mut r = age::scrypt::Recipient::new(passphrase.clone());
    if let Some(n) = log_n {
        r.set_work_factor(n);
    }
    let enc = age::Encryptor::with_recipients(std::iter::once(&r as _)).map_err(crypto)?;
    let mut device_age = vec![];
    let mut w = enc.wrap_output(&mut device_age)?;
    w.write_all(&payload)?;
    w.finish()?;

    let pub_toml = toml::to_string(&PubFile {
        device_id: id,
        name: name.to_owned(),
        age_recipient: identity.to_public().to_string(),
        ssh_public_key: ssh.public_key().to_openssh().map_err(crypto)?,
    })
    .map_err(|e| CoreError::Parse(e.to_string()))?;
    Ok(Fresh {
        id,
        identity,
        ssh,
        device_age,
        pub_toml,
    })
}

impl KeyStore {
    /// `dirs::data_dir()/hopline/device/`, outside any vault.
    pub fn default_dir() -> Option<PathBuf> {
        dirs::data_dir().map(|d| d.join("hopline").join("device"))
    }

    /// Generate a device keypair and recovery key. Refuses if `dir/device.age` exists.
    /// The recovery key is returned (never stored) and must be shown to the user once.
    pub fn create(
        dir: &Path,
        passphrase: &SecretString,
        device_name: &str,
    ) -> Result<(KeyStore, RecoveryKey)> {
        Self::create_inner(dir, passphrase, device_name, None)
    }

    /// Test-only: a low scrypt work factor keeps the suite fast. Production never calls this.
    #[doc(hidden)]
    pub fn create_with_work_factor(
        dir: &Path,
        passphrase: &SecretString,
        device_name: &str,
        log_n: u8,
    ) -> Result<(KeyStore, RecoveryKey)> {
        Self::create_inner(dir, passphrase, device_name, Some(log_n))
    }

    fn create_inner(
        dir: &Path,
        passphrase: &SecretString,
        name: &str,
        log_n: Option<u8>,
    ) -> Result<(KeyStore, RecoveryKey)> {
        let device = dir.join(DEVICE_FILE);
        if device.symlink_metadata().is_ok() {
            return Err(CoreError::Conflict(format!(
                "{} already exists",
                device.display()
            )));
        }
        let mut b = fs::DirBuilder::new();
        b.recursive(true);
        #[cfg(unix)]
        std::os::unix::fs::DirBuilderExt::mode(&mut b, 0o700);
        b.create(dir)?;

        let f = fresh(name, passphrase, log_n)?;
        let recovery = RecoveryKey(Identity::generate());
        let rec_pub = recovery.recipient();

        // device.age is the commit point and goes last; hard_link fails if it appeared meanwhile.
        let tmps: Vec<PathBuf> = [RECOVERY_FILE, PUB_FILE, DEVICE_FILE]
            .iter()
            .map(|n| tmp_for(&dir.join(n)))
            .collect();
        let res = (|| -> std::io::Result<()> {
            write_tmp(&tmps[0], rec_pub.to_string().as_bytes())?;
            write_tmp(&tmps[1], f.pub_toml.as_bytes())?;
            write_tmp(&tmps[2], &f.device_age)?;
            fs::rename(&tmps[0], dir.join(RECOVERY_FILE))?;
            fs::rename(&tmps[1], dir.join(PUB_FILE))?;
            // shortcut: hard links are needed for no-overwrite publish; FAT-like fs unsupported.
            fs::hard_link(&tmps[2], &device)
        })();
        for t in &tmps {
            let _ = fs::remove_file(t);
        }
        res?;
        Ok((
            KeyStore {
                id: f.id,
                name: name.to_owned(),
                identity: f.identity,
                ssh: f.ssh,
                recovery: rec_pub,
            },
            recovery,
        ))
    }

    /// Decrypt `dir/device.age`. Read-only; see the module docs for the error mapping.
    pub fn unlock(dir: &Path, passphrase: &SecretString) -> Result<KeyStore> {
        let blob = fs::read(dir.join(DEVICE_FILE))?;
        let dec = age::Decryptor::new_buffered(&blob[..]).map_err(damaged)?;
        if !dec.is_scrypt() {
            return Err(damaged("not a passphrase-encrypted file"));
        }
        let ident = age::scrypt::Identity::new(passphrase.clone());
        let mut r = dec
            .decrypt(std::iter::once(&ident as _))
            .map_err(|e| match e {
                DecryptError::DecryptionFailed
                | DecryptError::NoMatchingKeys
                | DecryptError::InvalidMac
                | DecryptError::KeyDecryptionFailed => CoreError::WrongPassphrase,
                other => damaged(other),
            })?;
        let mut buf = Zeroizing::new(Vec::with_capacity(blob.len()));
        r.read_to_end(&mut buf).map_err(damaged)?;

        let mut rest = buf
            .strip_prefix(MAGIC)
            .ok_or_else(|| damaged("unknown payload format"))?;
        let age_s = take_field(&mut rest).ok_or_else(|| damaged("bad payload"))?;
        let ssh_s = take_field(&mut rest).ok_or_else(|| damaged("bad payload"))?;
        let identity: Identity = age_s.parse().map_err(|_| damaged("bad age identity"))?;
        let ssh = ssh_key::PrivateKey::from_openssh(ssh_s).map_err(|_| damaged("bad ssh key"))?;

        let p: PubFile = toml::from_str(&fs::read_to_string(dir.join(PUB_FILE)).map_err(damaged)?)
            .map_err(damaged)?;
        let recovery = fs::read_to_string(dir.join(RECOVERY_FILE))
            .map_err(damaged)?
            .trim()
            .parse::<Recipient>()
            .map_err(|_| damaged("bad recovery.pub"))?;
        Ok(KeyStore {
            id: p.device_id,
            name: p.name,
            identity,
            ssh,
            recovery,
        })
    }

    /// Replace the device keypair using the recovery key, protecting it with `new_passphrase`.
    /// The new files are fully written before anything is replaced; the old key file is kept as
    /// `device.age.bak` (still encrypted under the old passphrase) so a failed or regretted
    /// recovery loses nothing. The recovery recipient is unchanged. The caller then calls
    /// `Vault::reseal_all` with the recovery identity so secrets decrypt on the new device key.
    pub fn recover(
        dir: &Path,
        recovery: SecretString,
        new_passphrase: &SecretString,
    ) -> Result<KeyStore> {
        Self::recover_inner(dir, recovery, new_passphrase, None)
    }

    /// Test-only, see [`KeyStore::create_with_work_factor`].
    #[doc(hidden)]
    pub fn recover_with_work_factor(
        dir: &Path,
        recovery: SecretString,
        new_passphrase: &SecretString,
        log_n: u8,
    ) -> Result<KeyStore> {
        Self::recover_inner(dir, recovery, new_passphrase, Some(log_n))
    }

    fn recover_inner(
        dir: &Path,
        recovery: SecretString,
        new_passphrase: &SecretString,
        log_n: Option<u8>,
    ) -> Result<KeyStore> {
        let rk = RecoveryKey::from_secret(&recovery)?;
        let stored: Recipient = fs::read_to_string(dir.join(RECOVERY_FILE))
            .map_err(damaged)?
            .trim()
            .parse()
            .map_err(|_| damaged("bad recovery.pub"))?;
        if stored.to_string() != rk.recipient().to_string() {
            return Err(CoreError::WrongRecoveryKey);
        }
        let name = fs::read_to_string(dir.join(PUB_FILE))
            .ok()
            .and_then(|s| toml::from_str::<PubFile>(&s).ok())
            .map_or_else(|| "recovered device".to_owned(), |p| p.name);

        let f = fresh(&name, new_passphrase, log_n)?;
        let (new_age, new_pub) = (
            tmp_for(&dir.join(DEVICE_FILE)),
            tmp_for(&dir.join(PUB_FILE)),
        );
        let res = (|| -> std::io::Result<()> {
            write_tmp(&new_age, &f.device_age)?;
            write_tmp(&new_pub, f.pub_toml.as_bytes())?;
            let (device, backup) = (dir.join(DEVICE_FILE), dir.join(BACKUP_FILE));
            let had_old = device.symlink_metadata().is_ok();
            if had_old {
                fs::rename(&device, &backup)?;
            }
            if let Err(e) =
                fs::rename(&new_age, &device).and_then(|_| fs::rename(&new_pub, dir.join(PUB_FILE)))
            {
                if had_old {
                    let _ = fs::rename(&backup, &device); // roll back
                }
                return Err(e);
            }
            Ok(())
        })();
        let _ = fs::remove_file(&new_age);
        let _ = fs::remove_file(&new_pub);
        res?;
        Ok(KeyStore {
            id: f.id,
            name,
            identity: f.identity,
            ssh: f.ssh,
            recovery: stored,
        })
    }

    pub fn device_recipient(&self) -> Recipient {
        self.identity.to_public()
    }
    pub fn device_id(&self) -> EntityId {
        self.id
    }
    pub fn device_name(&self) -> &str {
        &self.name
    }
    pub fn signing_public_key(&self) -> ssh_key::PublicKey {
        self.ssh.public_key().clone()
    }
    pub fn recovery_recipient(&self) -> Recipient {
        self.recovery.clone()
    }
    /// The decryption identity; for use inside `hopline-core` only, never expose to the UI.
    pub fn device_identity(&self) -> &Identity {
        &self.identity
    }
}
