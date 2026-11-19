//! SSH key management for the Keychain: generate, import, re-encrypt. Private key text and
//! passphrases stay in `secrecy`/`zeroize` types and are sealed into `secrets/` at once.
//!
//! Generation and re-encryption use `ssh-key` 0.6 (OpenSSH format, bcrypt-pbkdf +
//! aes256-ctr); connect decodes with russh's own `ssh-key`, so tests cover that roundtrip.
use secrecy::{ExposeSecret, SecretString};
use ssh_key::rand_core::OsRng;
use ssh_key::{Algorithm, EcdsaCurve, LineEnding, PrivateKey};

use crate::crypto::KeyStore;
use crate::import::ssh_config::{fp, parse_key_text, today};
use crate::model::{AuthMethod, EntityId, SshKey};
use crate::ssh::ResolvedAuth;
use crate::vault::Vault;
use crate::{CoreError, Result};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum KeyKind {
    Ed25519,
    Rsa4096,
    Ecdsa256,
}

fn invalid(e: impl std::fmt::Display) -> CoreError {
    CoreError::InvalidKey(e.to_string())
}

fn recipients(ks: &KeyStore) -> [age::x25519::Recipient; 2] {
    [ks.device_recipient(), ks.recovery_recipient()]
}

/// OpenSSH text of `key`, encrypted with `passphrase` when given.
fn openssh(key: &PrivateKey, passphrase: Option<&SecretString>) -> Result<SecretString> {
    let text = match passphrase {
        Some(p) => key
            .encrypt(&mut OsRng, p.expose_secret())
            .map_err(invalid)?
            .to_openssh(LineEnding::LF),
        None => key.to_openssh(LineEnding::LF),
    }
    .map_err(invalid)?;
    Ok(SecretString::from(text.as_str().to_owned()))
}

/// A parsed or generated key not yet in the vault. Private text stays in a `SecretString`.
/// No `Debug`: it holds the private key (RS-10).
#[derive(Clone)]
pub struct NewKey {
    text: SecretString,
    public: String,
    comment: String,
    /// Sealed beside the key; only for an encrypted key.
    passphrase: Option<SecretString>,
    encrypted: bool,
}

impl NewKey {
    /// The OpenSSH public key line.
    pub fn public(&self) -> &str {
        &self.public
    }

    /// Sign in with this key alone (never the agent): how a rotation verifies it before sealing.
    pub fn auth(&self) -> ResolvedAuth {
        ResolvedAuth::Key {
            private_key: self.text.clone(),
            passphrase: self.passphrase.clone(),
        }
    }
}

/// Hosts whose identity signs in with key `id`, including hosts that do not resolve (a dangling
/// or cyclic jump): a rotation must reach them all or not switch.
pub fn hosts_using_key(v: &Vault, id: EntityId) -> Vec<EntityId> {
    let uses = |h: EntityId| {
        v.identity_of(h)
            .and_then(|i| v.identity(i))
            .is_some_and(|i| i.auth == AuthMethod::Key { key: id })
    };
    v.hosts().map(|(_, h)| h.id).filter(|h| uses(*h)).collect()
}

/// Step 3 of a rotation (see `src-tauri` `commands::keys`): refused with `Conflict`, changing
/// nothing, unless every host now using `old` (resolvable or not) is in `verified`. Then the new key is sealed and
/// every identity using `old` switches to it, in one commit. `old` itself stays in the vault.
pub fn rotate_commit(
    v: &mut Vault,
    ks: &KeyStore,
    old: EntityId,
    label: &str,
    new: NewKey,
    verified: &[EntityId],
) -> Result<SshKey> {
    let old_key = v
        .key(old)
        .cloned()
        .ok_or_else(|| CoreError::NotFound(format!("key {old}")))?;
    let unverified = hosts_using_key(v, old)
        .into_iter()
        .filter(|h| !verified.contains(h))
        .count();
    if unverified > 0 {
        return Err(CoreError::Conflict(format!(
            "{unverified} host(s) using the key were not verified with the new key"
        )));
    }
    let identities: Vec<_> = v
        .identities()
        .filter(|i| i.auth == AuthMethod::Key { key: old })
        .cloned()
        .collect();
    v.batch(
        |k: &SshKey| format!("key: rotate {} to {}", old_key.slug, k.slug),
        |v| {
            let k = add_key(v, ks, label, new)?;
            for mut i in identities {
                i.auth = AuthMethod::Key { key: k.id };
                v.put_identity(i)?;
            }
            Ok(k)
        },
    )
}

/// Seal the key text (and passphrase) and add the key, as one commit.
pub fn add_key(v: &mut Vault, ks: &KeyStore, label: &str, new: NewKey) -> Result<SshKey> {
    let NewKey {
        text,
        public,
        comment,
        passphrase,
        encrypted,
    } = new;
    let key_type = public.split(' ').next().unwrap_or_default().to_owned();
    v.batch(
        |k: &SshKey| format!("key: add {}", k.slug),
        |v| {
            let (secret, _) = v.put_secret(text, &recipients(ks))?;
            let passphrase = passphrase
                .map(|p| v.put_secret(p, &recipients(ks)).map(|(id, _)| id))
                .transpose()?;
            let key = SshKey {
                id: EntityId::new(),
                slug: String::new(),
                label: label.to_owned(),
                key_type,
                public_key: public,
                comment,
                created: today(),
                secret,
                passphrase,
                encrypted,
            };
            v.put_key(key.clone())?;
            Ok(v.key(key.id).cloned().unwrap_or(key))
        },
    )
}

/// Generate a key (no vault access, so callers can run it outside any lock; RSA is slow).
/// RSA keys are 4096 bits (the `ssh-key` default).
pub fn generate(kind: KeyKind, label: &str, passphrase: Option<SecretString>) -> Result<NewKey> {
    let alg = match kind {
        KeyKind::Ed25519 => Algorithm::Ed25519,
        KeyKind::Rsa4096 => Algorithm::Rsa { hash: None },
        KeyKind::Ecdsa256 => Algorithm::Ecdsa {
            curve: EcdsaCurve::NistP256,
        },
    };
    let mut key = PrivateKey::random(&mut OsRng, alg).map_err(invalid)?;
    key.set_comment(label);
    Ok(NewKey {
        text: openssh(&key, passphrase.as_ref())?,
        public: key.public_key().to_openssh().map_err(invalid)?,
        comment: label.to_owned(),
        encrypted: passphrase.is_some(),
        passphrase,
    })
}

/// Parse private key text (OpenSSH, PKCS#1 or PKCS#8 PEM). `passphrase` is the key's own
/// passphrase: verified and kept when the key is encrypted, dropped when it is not.
pub fn parse(text: SecretString, passphrase: Option<SecretString>) -> Result<NewKey> {
    let (k, enc) = parse_key_text(
        text.expose_secret(),
        passphrase.as_ref().map(|p| p.expose_secret()),
    )
    .map_err(invalid)?;
    let public = k
        .public_key()
        .to_openssh()
        .map_err(|_| CoreError::Parse("public key encoding".into()))?;
    Ok(NewKey {
        text,
        public,
        comment: k.comment().to_string(),
        passphrase: passphrase.filter(|_| enc),
        encrypted: enc,
    })
}

/// A private key file, read in core: symlinks and non-regular files are refused.
pub fn read_key_file(path: &std::path::Path) -> Result<SecretString> {
    crate::import::ssh_config::read_key_file(path).map_err(invalid)
}

pub fn generate_key(
    v: &mut Vault,
    ks: &KeyStore,
    label: &str,
    kind: KeyKind,
    passphrase: Option<SecretString>,
) -> Result<SshKey> {
    add_key(v, ks, label, generate(kind, label, passphrase)?)
}

/// `parse`, then `add_key` unless the vault already holds this key (`Conflict`).
pub fn import_key(
    v: &mut Vault,
    ks: &KeyStore,
    label: &str,
    text: SecretString,
    passphrase: Option<SecretString>,
) -> Result<SshKey> {
    let new = parse(text, passphrase)?;
    let print = |line: &str| {
        russh::keys::PublicKey::from_openssh(line)
            .ok()
            .map(|p| fp(&p))
    };
    let mine = print(&new.public);
    if v.keys().any(|k| print(&k.public_key) == mine) {
        return Err(CoreError::Conflict(
            "this key is already in the vault".into(),
        ));
    }
    add_key(v, ks, label, new)
}

/// Whether the stored private key is passphrase-protected.
pub fn is_encrypted(v: &Vault, ks: &KeyStore, key: &SshKey) -> Result<bool> {
    let text = v.get_secret(key.secret, ks)?;
    Ok(parse_key_text(text.expose_secret(), None).map_or_else(
        // Encrypted PEM is the only kind that does not parse without its passphrase.
        |_| text.expose_secret().contains("ENCRYPTED"),
        |(_, enc)| enc,
    ))
}

/// Re-encrypt key `id` from `old` to `new` (None = no passphrase), stored as OpenSSH. The new
/// key text and passphrase replace the old secrets in one commit.
pub fn change_passphrase(
    v: &mut Vault,
    ks: &KeyStore,
    id: EntityId,
    old: Option<SecretString>,
    new: Option<SecretString>,
) -> Result<SshKey> {
    let key = v
        .key(id)
        .cloned()
        .ok_or_else(|| CoreError::NotFound(format!("key {id}")))?;
    let text = v.get_secret(key.secret, ks)?;
    let old = old.or_else(|| key.passphrase.and_then(|p| v.get_secret(p, ks).ok()));
    let decoded = russh::keys::decode_secret_key(
        text.expose_secret(),
        old.as_ref().map(|p| p.expose_secret()),
    )
    .map_err(|_| invalid("wrong passphrase or unreadable private key"))?;
    // Cross the russh/ssh-key version boundary through plain OpenSSH text.
    let plain = decoded
        .to_openssh(russh::keys::ssh_key::LineEnding::LF)
        .map_err(invalid)?;
    let key06 = PrivateKey::from_openssh(plain.as_str()).map_err(invalid)?;
    drop(plain);
    let new_text = openssh(&key06, new.as_ref())?;
    v.batch(
        |k: &SshKey| format!("key: change passphrase {}", k.slug),
        |v| {
            let mut k = key.clone();
            k.secret = v.put_secret(new_text, &recipients(ks))?.0;
            k.encrypted = new.is_some();
            k.passphrase = new
                .map(|p| v.put_secret(p, &recipients(ks)).map(|(id, _)| id))
                .transpose()?;
            v.put_key(k.clone())?;
            v.delete_secret(key.secret)?;
            if let Some(p) = key.passphrase {
                v.delete_secret(p)?;
            }
            Ok(k)
        },
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn env() -> (tempfile::TempDir, Vault, KeyStore) {
        let d = tempfile::tempdir().unwrap();
        let (ks, _) = KeyStore::create_with_work_factor(
            &d.path().join("dev"),
            &SecretString::from("pw".to_owned()),
            "t",
            1,
        )
        .unwrap();
        let v = Vault::create(&d.path().join("v"), "personal").unwrap();
        (d, v, ks)
    }

    fn pass(s: &str) -> Option<SecretString> {
        Some(SecretString::from(s.to_owned()))
    }

    fn ident_host(v: &mut Vault, key: EntityId) -> (EntityId, EntityId) {
        let i = crate::model::Identity {
            id: EntityId::new(),
            slug: String::new(),
            label: "ops".into(),
            username: "ops".into(),
            auth: AuthMethod::Key { key },
            totp: None,
        };
        let iid = i.id;
        v.put_identity(i).unwrap();
        let h = crate::model::Host {
            id: EntityId::new(),
            slug: String::new(),
            label: "web".into(),
            hostname: "web".into(),
            port: None,
            username: None,
            identity: Some(iid),
            no_identity: false,
            jump: None,
            env: Default::default(),
            startup_snippet: None,
            tags: vec![],
            terminal: None,
            totp: None,
            detect_os: None,
            agent_forward: None,
            proxy: None,
            no_proxy: false,
        };
        let hid = h.id;
        v.put_host(&crate::model::FolderPath::root(), h).unwrap();
        (iid, hid)
    }

    #[test]
    fn rotate_commit_needs_every_host_verified_then_switches_in_one_commit() {
        let (d, mut v, ks) = env();
        let old = generate_key(&mut v, &ks, "old", KeyKind::Ed25519, None).unwrap();
        let (iid, web) = ident_host(&mut v, old.id);
        let (iid2, db) = ident_host(&mut v, old.id);
        assert_eq!(hosts_using_key(&v, old.id).len(), 2);
        let head = || {
            git2::Repository::open(d.path().join("v"))
                .unwrap()
                .head()
                .unwrap()
                .peel_to_commit()
                .unwrap()
                .id()
        };
        let before = head();
        let new = generate(KeyKind::Ed25519, "new", None).unwrap();
        let e = rotate_commit(&mut v, &ks, old.id, "new", new.clone(), &[web]);
        assert!(matches!(e, Err(CoreError::Conflict(_))), "{e:?}");
        assert_eq!(head(), before, "nothing committed");
        assert_eq!(v.keys().count(), 1);
        assert_eq!(
            v.identity(iid).unwrap().auth,
            AuthMethod::Key { key: old.id }
        );

        // A host using the key whose jump host is gone still counts, and can never be verified.
        let (_, broken) = ident_host(&mut v, old.id);
        let (_, gone) = ident_host(&mut v, EntityId::new());
        let mut h = v.host(broken).unwrap().clone();
        h.jump = Some(vec![gone]);
        v.put_host(&crate::model::FolderPath::root(), h).unwrap();
        v.delete_host(gone).unwrap();
        assert!(v.resolve_host(broken).is_err());
        assert!(hosts_using_key(&v, old.id).contains(&broken));
        let before = head();
        let e = rotate_commit(&mut v, &ks, old.id, "new", new.clone(), &[web, db]);
        assert!(matches!(e, Err(CoreError::Conflict(_))), "{e:?}");
        assert_eq!(head(), before);
        v.delete_host(broken).unwrap();
        let before = head();
        let k = rotate_commit(&mut v, &ks, old.id, "new", new, &[web, db]).unwrap();
        let repo = git2::Repository::open(d.path().join("v")).unwrap();
        assert_eq!(
            repo.find_commit(head()).unwrap().parent_id(0).unwrap(),
            before
        );
        for i in [iid, iid2] {
            assert_eq!(v.identity(i).unwrap().auth, AuthMethod::Key { key: k.id });
        }
        assert!(v.key(old.id).is_some(), "the old key stays");
        assert!(hosts_using_key(&v, old.id).is_empty());
        let text = v.get_secret(k.secret, &ks).unwrap();
        russh::keys::decode_secret_key(text.expose_secret(), None).unwrap();
    }

    #[test]
    fn generated_encrypted_key_decodes_with_russh() {
        let (_d, mut v, ks) = env();
        for kind in [KeyKind::Ed25519, KeyKind::Ecdsa256] {
            let k = generate_key(&mut v, &ks, "gen", kind, pass("hunter2")).unwrap();
            assert!(is_encrypted(&v, &ks, &k).unwrap());
            assert!(k.encrypted);
            let text = v.get_secret(k.secret, &ks).unwrap();
            let back =
                russh::keys::decode_secret_key(text.expose_secret(), Some("hunter2")).unwrap();
            // The comment of an encrypted key is inside the encrypted part, so compare key data.
            assert!(back
                .public_key()
                .to_openssh()
                .unwrap()
                .starts_with(&k.public_key));
            let p = v.get_secret(k.passphrase.unwrap(), &ks).unwrap();
            assert_eq!(p.expose_secret(), "hunter2");
        }
    }

    #[test]
    fn change_passphrase_replaces_secrets_in_one_commit() {
        let (d, mut v, ks) = env();
        let k = generate_key(&mut v, &ks, "gen", KeyKind::Ed25519, None).unwrap();
        assert!(!is_encrypted(&v, &ks, &k).unwrap());
        let head = |d: &tempfile::TempDir| {
            git2::Repository::open(d.path().join("v"))
                .unwrap()
                .head()
                .unwrap()
                .peel_to_commit()
                .unwrap()
                .id()
        };
        let before = head(&d);
        let k2 = change_passphrase(&mut v, &ks, k.id, None, pass("new")).unwrap();
        let repo = git2::Repository::open(d.path().join("v")).unwrap();
        let c = repo.find_commit(head(&d)).unwrap();
        assert_eq!(c.parent_id(0).unwrap(), before);
        assert!(v.get_secret(k.secret, &ks).is_err(), "old secret removed");
        assert!(is_encrypted(&v, &ks, &k2).unwrap() && k2.encrypted);
        let text = v.get_secret(k2.secret, &ks).unwrap();
        russh::keys::decode_secret_key(text.expose_secret(), Some("new")).unwrap();
        // Wrong old passphrase is refused; stored passphrase is used when old is None.
        assert!(matches!(
            change_passphrase(&mut v, &ks, k.id, pass("nope"), None),
            Err(CoreError::InvalidKey(_))
        ));
        let k3 = change_passphrase(&mut v, &ks, k.id, None, None).unwrap();
        assert!(!is_encrypted(&v, &ks, &k3).unwrap() && !k3.encrypted);
        assert!(k3.passphrase.is_none());
    }

    #[test]
    fn encrypted_pem_imports_with_passphrase() {
        let (_d, mut v, ks) = env();
        let key = PrivateKey::random(&mut OsRng, Algorithm::Ed25519).unwrap();
        let plain = key.to_openssh(LineEnding::LF).unwrap();
        let rkey = russh::keys::decode_secret_key(&plain, None).unwrap();
        let mut pem = vec![];
        russh::keys::encode_pkcs8_pem_encrypted(&rkey, b"pw", 2, &mut pem).unwrap();
        let text = || SecretString::from(String::from_utf8(pem.clone()).unwrap());
        assert!(matches!(
            import_key(&mut v, &ks, "k", text(), None),
            Err(CoreError::InvalidKey(_))
        ));
        assert!(matches!(
            import_key(&mut v, &ks, "k", text(), pass("wrong")),
            Err(CoreError::InvalidKey(_))
        ));
        let k = import_key(&mut v, &ks, "k", text(), pass("pw")).unwrap();
        assert!(is_encrypted(&v, &ks, &k).unwrap() && k.encrypted);
        assert_eq!(
            v.get_secret(k.passphrase.unwrap(), &ks)
                .unwrap()
                .expose_secret(),
            "pw"
        );
        let stored = v.get_secret(k.secret, &ks).unwrap();
        russh::keys::decode_secret_key(stored.expose_secret(), Some("pw")).unwrap();
        assert!(k.public_key.starts_with("ssh-ed25519 "));
    }

    #[test]
    fn import_rejects_garbage_and_sec1_with_hint() {
        let (_d, mut v, ks) = env();
        let e = import_key(
            &mut v,
            &ks,
            "x",
            SecretString::from("nope".to_owned()),
            None,
        );
        assert!(matches!(e, Err(CoreError::InvalidKey(_))));
        let sec1 = "-----BEGIN EC PRIVATE KEY-----\nAAAA\n-----END EC PRIVATE KEY-----\n";
        match import_key(&mut v, &ks, "x", SecretString::from(sec1.to_owned()), None) {
            Err(CoreError::InvalidKey(m)) => assert!(m.contains("ssh-keygen -p -m PKCS8"), "{m}"),
            other => panic!("{other:?}"),
        }
    }
}
