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
//! - ONLY `DecryptionFailed` (the scrypt stanza AEAD failed to unwrap the file key) -> `WrongPassphrase`
//! - every other `decrypt` error (`InvalidMac`, `NoMatchingKeys`, `InvalidHeader`, `UnknownFormat`,
//!   `ExcessiveWork`, `Io`, ...) -> `KeyFileDamaged`. age (0.11.5 as locked) checks the header MAC only
//!   after the passphrase unwrapped the file key, so `InvalidMac` means the header is damaged.
//! - header decrypts but the payload stream fails (truncated/corrupt body) -> `KeyFileDamaged`
//! - payload not in our format, `device.pub.toml`/`recovery.pub` missing, bad, or not matching the
//!   decrypted keys -> `KeyFileDamaged`
//!
//! Limit: a corrupted scrypt salt, `log_n` or stanza body also fails the unwrap AEAD, so it is
//! indistinguishable from a wrong passphrase and reported as `WrongPassphrase`.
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

use super::unlock_code::UNLOCK_CODE_FILE;
use crate::model::EntityId;
use crate::{CoreError, Result};

const MAGIC: &[u8; 4] = b"HLK1";
const DEVICE_FILE: &str = "device.age";
const PUB_FILE: &str = "device.pub.toml";
const RECOVERY_FILE: &str = "recovery.pub";
/// Written by `recover`: this device key came from a recovery (see `recovered_pending`).
const RECOVERED_FILE: &str = "recovered.toml";

#[derive(Serialize, Deserialize)]
struct RecoveredFile {
    /// Unix seconds.
    at: i64,
    /// Team vaults that list this device again.
    #[serde(default)]
    cleared: Vec<EntityId>,
}

/// The recovery recipient before `set_recovery`, kept until every vault has the new one.
const RECOVERY_BAK: &str = "recovery.pub.bak";

#[derive(Serialize, Deserialize)]
struct PubFile {
    device_id: EntityId,
    /// The person this device belongs to; absent in key stores made before M3, which fall
    /// back to `derived_person` until the next write of this file (recover) persists it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    person_id: Option<EntityId>,
    name: String,
    age_recipient: String,
    ssh_public_key: String,
}

/// The recovery identity: an extra recipient of everything, shown once.
pub struct RecoveryKey(Identity);

impl RecoveryKey {
    /// A new recovery identity (regenerate_recovery): shown once, never stored.
    pub fn generate() -> Self {
        Self(Identity::generate())
    }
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
    person: EntityId,
    name: String,
    identity: Identity,
    ssh: ssh_key::PrivateKey,
    /// Replaced in place by `set_recovery` (regenerate_recovery, or adopting the person's new one),
    /// so every vault signing with this store follows it.
    recovery: std::sync::Mutex<Recipient>,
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

pub(super) fn refuse_symlink(p: &Path) -> Result<()> {
    match p.symlink_metadata() {
        Ok(m) if m.file_type().is_symlink() => {
            Err(CoreError::Conflict(format!("{} is a symlink", p.display())))
        }
        _ => Ok(()),
    }
}

/// Make the renames/links durable (unix only; directories cannot be fsynced on Windows).
fn sync_dir(dir: &Path) -> std::io::Result<()> {
    #[cfg(unix)]
    fs::File::open(dir)?.sync_all()?;
    #[cfg(not(unix))]
    let _ = dir;
    Ok(())
}

/// A unique temp path next to `dir/name`.
fn tmp_for(dir: &Path, name: &str) -> PathBuf {
    dir.join(format!(".{name}.{}.tmp", ulid::Ulid::generate()))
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

/// Scrypt-encrypt `payload` with `passphrase`. `log_n: None` is age's default, the work factor `create` uses.
fn seal(payload: &[u8], passphrase: &SecretString, log_n: Option<u8>) -> Result<Vec<u8>> {
    if log_n.is_some_and(|n| !(1..=30).contains(&n)) {
        return Err(CoreError::Crypto(
            "scrypt work factor must be 1..=30".into(),
        ));
    }
    let mut r = age::scrypt::Recipient::new(passphrase.clone());
    if let Some(n) = log_n {
        r.set_work_factor(n);
    }
    let enc = age::Encryptor::with_recipients(std::iter::once(&r as _)).map_err(crypto)?;
    let mut out = vec![];
    let mut w = enc.wrap_output(&mut out)?;
    w.write_all(payload)?;
    w.finish()?;
    Ok(out)
}

/// Atomically replace `dir/name` with `bytes`: an fsynced temp is renamed over it, so `name` holds the old bytes or
/// the new ones at every moment, then the directory is synced. Once the rename succeeds the new file is live, so a
/// failed directory sync is not reported as a failure (there is no warning path in core). `rename` is `fs::rename`
/// outside tests.
pub(crate) fn replace(
    dir: &Path,
    name: &str,
    bytes: &[u8],
    rename: impl Fn(&Path, &Path) -> std::io::Result<()>,
) -> std::io::Result<()> {
    let tmp = tmp_for(dir, name);
    let res = write_tmp(&tmp, bytes).and_then(|()| rename(&tmp, &dir.join(name)));
    if res.is_err() {
        let _ = fs::remove_file(&tmp); // best effort; the next change removes it
    }
    res?;
    let _ = sync_dir(dir);
    Ok(())
}

/// Removes `.device.age.*.tmp` and `.unlock-totp.age.*.tmp` left in `dir` by an interrupted write. Callers hold the
/// key-file lock, so no live write owns them. `device.age.*.bak` (kept by `recover` so a regretted recovery loses
/// nothing) is left alone. A failure is returned, naming the file only.
pub(super) fn remove_leftovers(dir: &Path) -> Result<()> {
    for e in fs::read_dir(dir)? {
        let e = e?;
        let n = e.file_name();
        let n = n.to_string_lossy();
        let tmp = [DEVICE_FILE, UNLOCK_CODE_FILE]
            .iter()
            .any(|f| n.starts_with(&format!(".{f}.")))
            && n.ends_with(".tmp");
        if tmp && e.file_type()?.is_file() {
            fs::remove_file(e.path()).map_err(|err| {
                CoreError::Conflict(format!("could not remove {}: {err}", e.path().display()))
            })?;
        }
    }
    Ok(())
}

/// The person id of a key store made before M3 (no `person_id`): derived from its recovery
/// recipient, which recovery keeps, so it is stable until the id is persisted.
fn derived_person(recovery: &Recipient) -> EntityId {
    use sha2::Digest;
    let h = sha2::Sha256::new()
        .chain_update(b"hopkeel-person\0")
        .chain_update(recovery.to_string())
        .finalize();
    let mut b = [0u8; 16];
    b.copy_from_slice(&h[..16]);
    EntityId::from_bytes(b)
}

fn fresh(
    name: &str,
    person: EntityId,
    passphrase: &SecretString,
    log_n: Option<u8>,
) -> Result<Fresh> {
    let identity = Identity::generate();
    let ssh = ssh_key::PrivateKey::random(&mut OsRng, Algorithm::Ed25519).map_err(crypto)?;
    let id = EntityId::new();

    let age_str = identity.to_string();
    let ssh_str = ssh.to_openssh(LineEnding::LF).map_err(crypto)?;
    let mut payload = Zeroizing::new(Vec::with_capacity(
        MAGIC.len() + 8 + age_str.expose_secret().len() + ssh_str.len(),
    ));
    payload.extend_from_slice(MAGIC);
    put_field(&mut payload, age_str.expose_secret().as_bytes());
    put_field(&mut payload, ssh_str.as_bytes());

    let device_age = seal(&payload, passphrase, log_n)?;

    let pub_toml = toml::to_string(&PubFile {
        device_id: id,
        person_id: Some(person),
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

/// Writes a new key store's three files into `dir`, refusing if any exists. Every file is
/// published with hard_link, which fails instead of overwriting, so a concurrent create that lost
/// the race cannot clobber the winner. device.age goes last (it is the commit point); on failure
/// only the files linked here are removed.
fn write_new(dir: &Path, recovery: &[u8], pub_toml: &[u8], device_age: &[u8]) -> Result<()> {
    refuse_symlink(dir)?;
    for n in [DEVICE_FILE, PUB_FILE, RECOVERY_FILE] {
        let p = dir.join(n);
        if p.symlink_metadata().is_ok() {
            return Err(CoreError::Conflict(format!(
                "{} already exists",
                p.display()
            )));
        }
    }
    let mut b = fs::DirBuilder::new();
    b.recursive(true);
    #[cfg(unix)]
    std::os::unix::fs::DirBuilderExt::mode(&mut b, 0o700);
    b.create(dir)?;
    // shortcut: needs a filesystem with hard links (not FAT/exFAT).
    let names = [RECOVERY_FILE, PUB_FILE, DEVICE_FILE];
    let tmps: Vec<PathBuf> = names.iter().map(|n| tmp_for(dir, n)).collect();
    let mut linked = vec![];
    let res = (|| -> std::io::Result<()> {
        write_tmp(&tmps[0], recovery)?;
        write_tmp(&tmps[1], pub_toml)?;
        write_tmp(&tmps[2], device_age)?;
        for (t, n) in tmps.iter().zip(names) {
            fs::hard_link(t, dir.join(n))?;
            linked.push(dir.join(n));
        }
        sync_dir(dir)
    })();
    for t in &tmps {
        let _ = fs::remove_file(t);
    }
    if let Err(e) = res {
        for l in linked {
            let _ = fs::remove_file(l);
        }
        return Err(e.into());
    }
    Ok(())
}

/// A new device's keys while it pairs (M3-R15): made in memory, `device.age` already sealed under
/// the passphrase (which is not kept), and written as a key store only once paired
/// (`KeyStore::create_paired`). It belongs to no person yet, and no recovery key is made for it.
/// No `Debug`: it holds private keys.
pub struct PendingDevice {
    id: EntityId,
    name: String,
    identity: Identity,
    ssh: ssh_key::PrivateKey,
    device_age: Vec<u8>,
}

impl PendingDevice {
    /// Fresh device keys, sealed under `passphrase` with age's default scrypt work factor.
    pub fn new(passphrase: &SecretString, name: &str) -> Result<PendingDevice> {
        Self::new_inner(passphrase, name, None)
    }

    /// Test-only (feature `test-kdf`), see `KeyStore::create_with_work_factor`.
    #[cfg(feature = "test-kdf")]
    pub fn new_with_work_factor(
        passphrase: &SecretString,
        name: &str,
        log_n: u8,
    ) -> Result<PendingDevice> {
        Self::new_inner(passphrase, name, Some(log_n))
    }

    fn new_inner(
        passphrase: &SecretString,
        name: &str,
        log_n: Option<u8>,
    ) -> Result<PendingDevice> {
        // The person in `pub_toml` is a placeholder: `create_paired` writes the real one.
        let f = fresh(name, EntityId::new(), passphrase, log_n)?;
        Ok(PendingDevice {
            id: f.id,
            name: name.to_owned(),
            identity: f.identity,
            ssh: f.ssh,
            device_age: f.device_age,
        })
    }

    pub fn id(&self) -> EntityId {
        self.id
    }
    pub fn name(&self) -> &str {
        &self.name
    }
    pub fn age_recipient(&self) -> Recipient {
        self.identity.to_public()
    }
    pub fn public_key(&self) -> ssh_key::PublicKey {
        self.ssh.public_key().clone()
    }
    /// Decrypts what was sealed to this device's age key (a pairing file, SS-R9).
    pub fn open(&self, blob: &[u8]) -> Result<secrecy::SecretSlice<u8>> {
        super::secrets::open(blob, &self.identity)
    }
}

impl KeyStore {
    /// `dirs::data_dir()/hopkeel/device/`, outside any vault.
    pub fn default_dir() -> Option<PathBuf> {
        dirs::data_dir().map(|d| d.join("hopkeel").join("device"))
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

    /// Test-only (feature `test-kdf`): a low scrypt work factor keeps the suite fast.
    #[cfg(feature = "test-kdf")]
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
        let person = EntityId::new();
        let f = fresh(name, person, passphrase, log_n)?;
        let recovery = RecoveryKey(Identity::generate());
        let rec_pub = recovery.recipient();
        write_new(
            dir,
            rec_pub.to_string().as_bytes(),
            f.pub_toml.as_bytes(),
            &f.device_age,
        )?;
        Ok((
            KeyStore {
                id: f.id,
                person,
                name: name.to_owned(),
                identity: f.identity,
                ssh: f.ssh,
                recovery: rec_pub.into(),
            },
            recovery,
        ))
    }

    /// A paired device's key store (M3-R15): `pending`'s keys, for `person`, with that person's
    /// `recovery` recipient read from the verified personal vault. No recovery key is made here
    /// or ever was for this device. Refuses if `dir/device.age` exists.
    pub fn create_paired(
        dir: &Path,
        pending: PendingDevice,
        person: EntityId,
        recovery: &str,
    ) -> Result<KeyStore> {
        let recovery: Recipient = recovery.trim().parse().map_err(|_| {
            CoreError::InvalidKey("the recovery key is not an age public key".into())
        })?;
        let pub_toml = toml::to_string(&PubFile {
            device_id: pending.id,
            person_id: Some(person),
            name: pending.name.clone(),
            age_recipient: pending.identity.to_public().to_string(),
            ssh_public_key: pending.ssh.public_key().to_openssh().map_err(crypto)?,
        })
        .map_err(|e| CoreError::Parse(e.to_string()))?;
        write_new(
            dir,
            recovery.to_string().as_bytes(),
            pub_toml.as_bytes(),
            &pending.device_age,
        )?;
        Ok(KeyStore {
            id: pending.id,
            person,
            name: pending.name,
            identity: pending.identity,
            ssh: pending.ssh,
            recovery: recovery.into(),
        })
    }

    /// Decrypt `dir/device.age`. Read-only; see the module docs for the error mapping.
    pub fn unlock(dir: &Path, passphrase: &SecretString) -> Result<KeyStore> {
        Self::open(dir, passphrase).map(|(ks, _)| ks)
    }

    /// `unlock`, also returning the decrypted payload so it can be re-sealed byte for byte.
    fn open(dir: &Path, passphrase: &SecretString) -> Result<(KeyStore, Zeroizing<Vec<u8>>)> {
        for p in [
            dir,
            &dir.join(DEVICE_FILE),
            &dir.join(PUB_FILE),
            &dir.join(RECOVERY_FILE),
        ] {
            refuse_symlink(p)?;
        }
        let blob = fs::read(dir.join(DEVICE_FILE))?;
        let dec = age::Decryptor::new_buffered(&blob[..]).map_err(damaged)?;
        if !dec.is_scrypt() {
            return Err(damaged("not a passphrase-encrypted file"));
        }
        let ident = age::scrypt::Identity::new(passphrase.clone());
        let mut r = dec
            .decrypt(std::iter::once(&ident as _))
            .map_err(|e| match e {
                DecryptError::DecryptionFailed => CoreError::WrongPassphrase,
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
        if p.age_recipient != identity.to_public().to_string()
            || ssh.public_key().to_openssh().ok().as_deref() != Some(p.ssh_public_key.as_str())
        {
            return Err(damaged("public key file does not match device key"));
        }
        let recovery = fs::read_to_string(dir.join(RECOVERY_FILE))
            .map_err(damaged)?
            .trim()
            .parse::<Recipient>()
            .map_err(|_| damaged("bad recovery.pub"))?;
        let ks = KeyStore {
            id: p.device_id,
            person: p.person_id.unwrap_or_else(|| derived_person(&recovery)),
            name: p.name,
            identity,
            ssh,
            recovery: recovery.into(),
        };
        Ok((ks, buf))
    }

    /// Re-seal `dir/device.age` (the same age identity and SSH key) under `new`, after proving `current` exactly as
    /// `unlock` does (same errors). Device id, `device.pub.toml` and `recovery.pub` are untouched; nothing in any vault
    /// changes. The file is replaced atomically: a crash leaves the old file or the new one. Key-file temps left by
    /// an interrupted write are removed first; `recover`'s `device.age.*.bak` backups are kept.
    pub fn change_passphrase(dir: &Path, current: &SecretString, new: &SecretString) -> Result<()> {
        Self::change_inner(dir, current, new, None)
    }

    /// When `dir/device.age` was last written: the passphrase was set (create, recover) or changed.
    pub fn passphrase_set_at(dir: &Path) -> Result<std::time::SystemTime> {
        Ok(fs::metadata(dir.join(DEVICE_FILE))?.modified()?)
    }

    /// Test-only (feature `test-kdf`), see `create_with_work_factor`.
    #[cfg(feature = "test-kdf")]
    pub fn change_passphrase_with_work_factor(
        dir: &Path,
        current: &SecretString,
        new: &SecretString,
        log_n: u8,
    ) -> Result<()> {
        Self::change_inner(dir, current, new, Some(log_n))
    }

    fn change_inner(
        dir: &Path,
        current: &SecretString,
        new: &SecretString,
        log_n: Option<u8>,
    ) -> Result<()> {
        if current.expose_secret() == new.expose_secret() {
            return Err(CoreError::Conflict(
                "the new passphrase is the same as the current one".into(),
            ));
        }
        let (_, payload) = Self::open(dir, current)?;
        remove_leftovers(dir)?;
        let sealed = seal(&payload, new, log_n)?;
        Ok(replace(dir, DEVICE_FILE, &sealed, |a, b| fs::rename(a, b))?)
    }

    /// Replace the device keypair using the recovery key, protecting it with `new_passphrase`.
    /// The new files are fully written before anything is replaced; the old key file is kept as
    /// `device.age.<ulid>.bak` (still encrypted under the old passphrase; unique, so no earlier
    /// backup is ever overwritten) so a failed or regretted recovery loses nothing. The recovery recipient is unchanged. The caller then calls
    /// `Vault::reseal_all` with the recovery identity so secrets decrypt on the new device key.
    /// `device_name: None` keeps the stored name. `unlock-totp.age` is left for the caller to remove once the vault is
    /// re-sealed: it was sealed to the old device key, so until then it fails closed as damaged.
    pub fn recover(
        dir: &Path,
        recovery: SecretString,
        new_passphrase: &SecretString,
        device_name: Option<&str>,
    ) -> Result<KeyStore> {
        Self::recover_inner(dir, recovery, new_passphrase, device_name, None)
    }

    /// Test-only (feature `test-kdf`), see `create_with_work_factor`.
    #[cfg(feature = "test-kdf")]
    pub fn recover_with_work_factor(
        dir: &Path,
        recovery: SecretString,
        new_passphrase: &SecretString,
        device_name: Option<&str>,
        log_n: u8,
    ) -> Result<KeyStore> {
        Self::recover_inner(dir, recovery, new_passphrase, device_name, Some(log_n))
    }

    fn recover_inner(
        dir: &Path,
        recovery: SecretString,
        new_passphrase: &SecretString,
        device_name: Option<&str>,
        log_n: Option<u8>,
    ) -> Result<KeyStore> {
        for p in [
            dir,
            &dir.join(DEVICE_FILE),
            &dir.join(PUB_FILE),
            &dir.join(RECOVERY_FILE),
            &dir.join(UNLOCK_CODE_FILE),
        ] {
            refuse_symlink(p)?;
        }
        let rk = RecoveryKey::from_secret(&recovery)?;
        let stored: Recipient = fs::read_to_string(dir.join(RECOVERY_FILE))
            .map_err(damaged)?
            .trim()
            .parse()
            .map_err(|_| damaged("bad recovery.pub"))?;
        if stored.to_string() != rk.recipient().to_string() {
            return Err(CoreError::WrongRecoveryKey);
        }
        let old = fs::read_to_string(dir.join(PUB_FILE))
            .ok()
            .and_then(|s| toml::from_str::<PubFile>(&s).ok());
        // The person stays: the id on record, else the pre-M3 derived one, now persisted.
        let person = old
            .as_ref()
            .and_then(|p| p.person_id)
            .unwrap_or_else(|| derived_person(&stored));
        let name = match device_name {
            Some(n) => n.to_owned(),
            None => old.map_or_else(|| "recovered device".to_owned(), |p| p.name),
        };

        let f = fresh(&name, person, new_passphrase, log_n)?;
        let (new_age, new_pub) = (tmp_for(dir, DEVICE_FILE), tmp_for(dir, PUB_FILE));
        let res = (|| -> std::io::Result<()> {
            write_tmp(&new_age, &f.device_age)?;
            write_tmp(&new_pub, f.pub_toml.as_bytes())?;
            let (device, backup) = (
                dir.join(DEVICE_FILE),
                dir.join(format!("{DEVICE_FILE}.{}.bak", ulid::Ulid::generate())),
            );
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
            sync_dir(dir)
        })();
        let _ = fs::remove_file(&new_age);
        let _ = fs::remove_file(&new_pub);
        res?;
        // The device key is replaced: team vaults name the reason until an admin re-adds it. A
        // failed marker write only loses the named reason (they still read as not a member).
        let at = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| i64::try_from(d.as_secs()).unwrap_or(i64::MAX));
        if let Ok(body) = toml::to_string(&RecoveredFile {
            at,
            cleared: vec![],
        }) {
            let _ = replace(dir, RECOVERED_FILE, body.as_bytes(), |a, b| {
                fs::rename(a, b)
            });
        }
        Ok(KeyStore {
            id: f.id,
            person,
            name,
            identity: f.identity,
            ssh: f.ssh,
            recovery: stored.into(),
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
        self.recovery
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone()
    }

    /// Replace the recovery recipient (`recovery.pub`, then this store's copy). The old file is
    /// kept as `recovery.pub.bak` until `drop_recovery_backup` (every vault updated). A key store
    /// made before M3 gets its person id written first, as its person was derived from the old
    /// recovery key.
    pub fn set_recovery(&self, dir: &Path, new: &Recipient) -> Result<()> {
        Self::write_recovery(dir, self.person, new)?;
        *self
            .recovery
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = new.clone();
        Ok(())
    }

    /// `set_recovery` on the files alone, for `person` (written into a pre-M3 `device.pub.toml`
    /// first). Recovery uses it, while locked, to accept the recovery key the person's verified
    /// personal vault names when this computer's `recovery.pub` is older.
    pub fn write_recovery(dir: &Path, person: EntityId, new: &Recipient) -> Result<()> {
        for p in [
            dir,
            &dir.join(PUB_FILE),
            &dir.join(RECOVERY_FILE),
            &dir.join(RECOVERY_BAK),
        ] {
            refuse_symlink(p)?;
        }
        let text = fs::read_to_string(dir.join(PUB_FILE)).map_err(damaged)?;
        let mut p: PubFile = toml::from_str(&text).map_err(damaged)?;
        if p.person_id.is_none() {
            p.person_id = Some(person);
            let body = toml::to_string(&p).map_err(|e| CoreError::Parse(e.to_string()))?;
            replace(dir, PUB_FILE, body.as_bytes(), |a, b| fs::rename(a, b))?;
        }
        let old = fs::read(dir.join(RECOVERY_FILE)).map_err(damaged)?;
        replace(dir, RECOVERY_BAK, &old, |a, b| fs::rename(a, b))?;
        replace(dir, RECOVERY_FILE, new.to_string().as_bytes(), |a, b| {
            fs::rename(a, b)
        })?;
        Ok(())
    }

    /// Takes `recovery` (the recipient text the person's members file names) as this store's
    /// recovery key when it parses and differs, with no backup kept. Ok(true) when it changed.
    pub fn adopt_recovery(&self, dir: &Path, recovery: &str) -> Result<bool> {
        let Ok(r) = recovery.trim().parse::<Recipient>() else {
            return Ok(false);
        };
        if r.to_string() == self.recovery_recipient().to_string() {
            return Ok(false);
        }
        self.set_recovery(dir, &r)?;
        Self::drop_recovery_backup(dir)?;
        Ok(true)
    }

    /// (device id, person id) as `dir` records them, without unlocking: recovery asks about the
    /// person's other devices before it replaces this one.
    pub fn stored_ids(dir: &Path) -> Result<(EntityId, EntityId)> {
        let p: PubFile = toml::from_str(&fs::read_to_string(dir.join(PUB_FILE)).map_err(damaged)?)
            .map_err(damaged)?;
        let person = match p.person_id {
            Some(id) => id,
            None => derived_person(
                &fs::read_to_string(dir.join(RECOVERY_FILE))
                    .map_err(damaged)?
                    .trim()
                    .parse()
                    .map_err(|_| damaged("bad recovery.pub"))?,
            ),
        };
        Ok((p.device_id, person))
    }

    /// Whether `rk` is the recovery key `dir/recovery.pub` names (checked before recovery dials
    /// anything).
    pub fn is_recovery_key(dir: &Path, rk: &RecoveryKey) -> Result<bool> {
        let stored: Recipient = fs::read_to_string(dir.join(RECOVERY_FILE))
            .map_err(damaged)?
            .trim()
            .parse()
            .map_err(|_| damaged("bad recovery.pub"))?;
        Ok(stored.to_string() == rk.recipient().to_string())
    }

    /// This device key was made by a recovery, and team vault `vault` hasn't listed it since
    /// (an admin re-adding it clears that vault: `clear_recovered`). Read from `recovered.toml`.
    pub fn recovered_pending(dir: &Path, vault: EntityId) -> bool {
        Self::read_recovered(dir).is_some_and(|m| !m.cleared.contains(&vault))
    }

    /// Team vault `vault` lists this (recovered) device again.
    pub fn clear_recovered(dir: &Path, vault: EntityId) -> Result<()> {
        let Some(mut m) = Self::read_recovered(dir) else {
            return Ok(());
        };
        if m.cleared.contains(&vault) {
            return Ok(());
        }
        m.cleared.push(vault);
        let body = toml::to_string(&m).map_err(|e| CoreError::Parse(e.to_string()))?;
        Ok(replace(dir, RECOVERED_FILE, body.as_bytes(), |a, b| {
            fs::rename(a, b)
        })?)
    }

    fn read_recovered(dir: &Path) -> Option<RecoveredFile> {
        let text = fs::read_to_string(dir.join(RECOVERED_FILE)).ok()?;
        toml::from_str(&text).ok()
    }

    /// Every vault has the new recovery: the old `recovery.pub.bak` goes. Gone already is fine.
    pub fn drop_recovery_backup(dir: &Path) -> Result<()> {
        match fs::remove_file(dir.join(RECOVERY_BAK)) {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(e.into()),
            _ => Ok(()),
        }
    }
    /// The decryption identity; for use inside `hopkeel-core` only, never expose to the UI.
    pub fn device_identity(&self) -> &Identity {
        &self.identity
    }
}

/// The device's Ed25519 key signs changes, for the person in `device.pub.toml`.
impl crate::change::Signer for KeyStore {
    fn person(&self) -> EntityId {
        self.person
    }
    fn device(&self) -> EntityId {
        self.id
    }
    fn public_key(&self) -> ssh_key::PublicKey {
        self.signing_public_key()
    }
    fn device_name(&self) -> &str {
        &self.name
    }
    fn age_recipient(&self) -> age::x25519::Recipient {
        self.device_recipient()
    }
    fn sign(&self, namespace: &str, msg: &[u8]) -> Result<ssh_key::SshSig> {
        self.ssh
            .sign(namespace, ssh_key::HashAlg::Sha512, msg)
            .map_err(crypto)
    }
    fn age_identity(&self) -> Option<&Identity> {
        Some(&self.identity)
    }
    fn recovery(&self) -> Option<Recipient> {
        Some(self.recovery_recipient())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn replace_failing_rename_keeps_the_old_file_and_cleans_up() {
        let d = tempfile::tempdir().unwrap();
        fs::write(d.path().join("f"), b"old").unwrap();
        let fail = |_: &Path, _: &Path| Err(std::io::Error::other("injected"));
        assert!(replace(d.path(), "f", b"new", fail).is_err());
        assert_eq!(fs::read(d.path().join("f")).unwrap(), b"old");
        assert_eq!(fs::read_dir(d.path()).unwrap().count(), 1, "no temp left");

        replace(d.path(), "f", b"new", |a, b| fs::rename(a, b)).unwrap();
        assert_eq!(fs::read(d.path().join("f")).unwrap(), b"new");
        assert_eq!(fs::read_dir(d.path()).unwrap().count(), 1);
    }

    /// regenerate_recovery keeps the person: a pre-M3 key store (person derived from the old
    /// recovery key) gets its id written before `recovery.pub` changes.
    #[test]
    fn set_recovery_keeps_the_person_and_a_backup() {
        let d = tempfile::tempdir().unwrap();
        let pass = SecretString::from("p");
        let (_, rk) = KeyStore::create_inner(d.path(), &pass, "laptop", Some(1)).unwrap();
        // Made before M3: no person id on record.
        let mut p: PubFile =
            toml::from_str(&fs::read_to_string(d.path().join(PUB_FILE)).unwrap()).unwrap();
        p.person_id = None;
        fs::write(d.path().join(PUB_FILE), toml::to_string(&p).unwrap()).unwrap();
        let ks = KeyStore::unlock(d.path(), &pass).unwrap();
        let person = ks.person;
        assert_eq!(person, derived_person(&rk.recipient()));
        let new = RecoveryKey::generate();
        ks.set_recovery(d.path(), &new.recipient()).unwrap();
        assert_eq!(
            ks.recovery_recipient().to_string(),
            new.recipient().to_string()
        );
        assert_eq!(
            fs::read_to_string(d.path().join(RECOVERY_BAK)).unwrap(),
            rk.recipient().to_string()
        );
        let again = KeyStore::unlock(d.path(), &pass).unwrap();
        assert_eq!(again.person, person, "the person stays");
        assert_eq!(KeyStore::stored_ids(d.path()).unwrap().1, person);
        // The old key no longer recovers; the new one does, keeping the person.
        assert!(matches!(
            KeyStore::recover_inner(d.path(), rk.display(), &pass, None, Some(1)),
            Err(CoreError::WrongRecoveryKey)
        ));
        let r = KeyStore::recover_inner(d.path(), new.display(), &pass, None, Some(1)).unwrap();
        assert_eq!(r.person, person);
        KeyStore::drop_recovery_backup(d.path()).unwrap();
        KeyStore::drop_recovery_backup(d.path()).unwrap();
        assert!(!d.path().join(RECOVERY_BAK).exists());
    }

    #[test]
    fn a_paired_key_store_has_the_persons_recovery_and_no_key_of_its_own() {
        let d = tempfile::tempdir().unwrap();
        let pass = SecretString::from("p");
        let pending = PendingDevice::new_inner(&pass, "phone", Some(1)).unwrap();
        let (id, key) = (pending.id(), pending.public_key());
        let person = EntityId::new();
        let rec = Identity::generate().to_public();
        assert!(KeyStore::create_paired(
            d.path(),
            PendingDevice::new_inner(&pass, "x", Some(1)).unwrap(),
            person,
            "nope"
        )
        .is_err());
        assert_eq!(
            fs::read_dir(d.path()).unwrap().count(),
            0,
            "nothing written"
        );
        let got = KeyStore::create_paired(d.path(), pending, person, &rec.to_string()).unwrap();
        let again = KeyStore::unlock(d.path(), &pass).unwrap();
        for k in [&got, &again] {
            assert_eq!((k.person, k.id), (person, id));
            assert_eq!(k.recovery_recipient().to_string(), rec.to_string());
            assert_eq!(k.signing_public_key(), key);
            assert_eq!(k.device_name(), "phone");
        }
        let other = PendingDevice::new_inner(&pass, "y", Some(1)).unwrap();
        assert!(KeyStore::create_paired(d.path(), other, person, &rec.to_string()).is_err());
    }

    #[test]
    fn leftovers_are_removed_and_nothing_else() {
        let d = tempfile::tempdir().unwrap();
        for n in [
            "device.age",
            "device.pub.toml",
            "recovery.pub",
            "device.age.01J.bak",
            ".device.age.01J.tmp",
            ".device.pub.toml.01J.tmp",
            ".unlock-totp.age.01J.tmp",
            "unlock-totp.age",
        ] {
            fs::write(d.path().join(n), b"x").unwrap();
        }
        remove_leftovers(d.path()).unwrap();
        let mut left: Vec<_> = fs::read_dir(d.path())
            .unwrap()
            .map(|e| e.unwrap().file_name().into_string().unwrap())
            .collect();
        left.sort();
        assert_eq!(
            left,
            [
                ".device.pub.toml.01J.tmp",
                "device.age",
                "device.age.01J.bak",
                "device.pub.toml",
                "recovery.pub",
                "unlock-totp.age"
            ]
        );
    }
}
