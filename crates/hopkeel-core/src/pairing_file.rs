//! The pairing file (SS-R9) and what a nearby approval carries (SS-R5): one approval for one
//! pairing request, with the personal vault's first copy, from the approving device to the new
//! one. The same bytes go over the nearby channel or in a file carried between the computers.
//!
//! ```text
//! MAGIC ‖ request digest (64 hex) ‖ "\n" ‖ age(to the request's age key, inner) ‖ tag
//! tag   = HMAC-SHA256(K(long), everything before it)
//! inner = u32 BE length ‖ TOML { header, signature } ‖ pack
//! ```
//!
//! - The header names the request (its digest), the vault and its tip, the pack's sha256, when
//!   the file stops being valid, and the approver's name and ssh key. The approver's device key
//!   signs it (sshsig, namespace [`NAMESPACE`]), so the format, request, expiry and pack are all
//!   covered.
//! - Only the new device can read it: it is encrypted to the age key in its own request.
//! - Only someone who saw that request's long code could have made it: the tag is keyed by
//!   `K(long)`, which a file's holder can't guess offline (140 bits).
//! - The digest outside the encryption is public (the request is too, on a repository): it lets
//!   a computer say "this file is for another computer" before anything else.
//! - The signer is trusted only once the vault's own verified history shows that exact key added
//!   this device (`pairing::approved_in`, run by the caller).
use hmac::Mac;
use secrecy::{ExposeSecret, SecretSlice};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use ssh_key::{HashAlg, LineEnding, SshSig};

use crate::change::Signer;
use crate::keybundle::check_name;
use crate::model::EntityId;
use crate::pairing::{digest, Approval, PairingKey};
use crate::store::ChangeId;
use crate::{CoreError, Result};

/// How long a file is valid after it was made (owner, 2026-12-07).
pub const WINDOW_SECS: i64 = 30 * 60;
/// The largest file: a personal vault's whole history, with room.
pub const MAX_BYTES: usize = 32 << 20;
/// The sshsig namespace of a pairing file's header.
pub const NAMESPACE: &str = "hopkeel-pairing-file";
/// What a pairing file is saved as.
pub const EXTENSION: &str = "hopkeel";
const MAGIC: &[u8] = b"hopkeel pairing file 1\n";
const DIGEST_LEN: usize = 64;
const TAG: usize = 32;

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Header {
    format: u32,
    /// sha256 (hex) of the request bytes this approves.
    request: String,
    /// Unix seconds: valid before this.
    expires: i64,
    vault: EntityId,
    tip: String,
    /// sha256 (hex) of the pack.
    pack: String,
    /// The approving device's name and OpenSSH public key.
    name: String,
    ssh: String,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Inner {
    header: String,
    signature: String,
}

fn hex256(b: &[u8]) -> String {
    data_encoding::HEXLOWER.encode(&Sha256::digest(b))
}

/// A pairing file for request `req` (its exact bytes), keyed by its long code's `key`, encrypted
/// to `to` (the request's age key) and signed by `signer`: the history up to `tip` of `vault`.
#[expect(
    clippy::too_many_arguments,
    reason = "each is a distinct, checked input"
)]
pub fn make(
    key: &PairingKey,
    req: &[u8],
    to: &age::x25519::Recipient,
    signer: &dyn Signer,
    name: &str,
    vault: EntityId,
    tip: &ChangeId,
    pack: &[u8],
    expires: i64,
) -> Result<Vec<u8>> {
    let too_big = || {
        CoreError::InvalidInput(
            "your personal vault is too large to send this way: use a repository".into(),
        )
    };
    if pack.len() > MAX_BYTES {
        return Err(too_big());
    }
    let header = toml::to_string(&Header {
        format: 1,
        request: digest(req),
        expires,
        vault,
        tip: tip.0.clone(),
        pack: hex256(pack),
        name: name.to_owned(),
        ssh: signer
            .public_key()
            .to_openssh()
            .map_err(|e| CoreError::Crypto(e.to_string()))?,
    })
    .map_err(|e| CoreError::Parse(e.to_string()))?;
    let signature = signer
        .sign(NAMESPACE, header.as_bytes())?
        .to_pem(LineEnding::LF)
        .map_err(|e| CoreError::Crypto(e.to_string()))?;
    let inner = toml::to_string(&Inner { header, signature })
        .map_err(|e| CoreError::Parse(e.to_string()))?;
    let len = u32::try_from(inner.len()).map_err(|_| too_big())?;
    let mut plain = Vec::with_capacity(4 + inner.len() + pack.len());
    plain.extend_from_slice(&len.to_be_bytes());
    plain.extend_from_slice(inner.as_bytes());
    plain.extend_from_slice(pack);
    let sealed = crate::crypto::secrets::seal(&SecretSlice::from(plain), std::slice::from_ref(to))?;
    let mut out = Vec::with_capacity(MAGIC.len() + DIGEST_LEN + 1 + sealed.len() + TAG);
    out.extend_from_slice(MAGIC);
    out.extend_from_slice(digest(req).as_bytes());
    out.push(b'\n');
    out.extend_from_slice(&sealed);
    let tag = key.mac(&out)?.finalize().into_bytes();
    out.extend_from_slice(&tag);
    if out.len() > MAX_BYTES {
        return Err(too_big());
    }
    Ok(out)
}

/// Why a pairing file is refused: each has the board's words (PairByFile 6).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Refused {
    /// Made for another pairing request.
    OtherComputer,
    /// Valid until `until` (Unix seconds), which has passed.
    Expired { until: i64 },
    /// It doesn't match what was signed: altered, truncated, or not a pairing file.
    Changed,
}

/// A pairing file that opened and checks: the approver as its header names it (to confirm, and
/// to check against the history), and the history to verify.
pub struct Opened {
    pub approval: Approval,
    pub vault: EntityId,
    pub tip: ChangeId,
    pub pack: Vec<u8>,
    pub expires: i64,
}

/// Opens a pairing file for request `req` (this device's, keyed by its long code's `key`) at
/// `now`: `decrypt` is this device's age key. Nothing in it is trusted yet: the caller verifies
/// the history (`pairing::approved_in`) before using it.
pub fn open(
    bytes: &[u8],
    key: &PairingKey,
    req: &[u8],
    decrypt: &dyn Fn(&[u8]) -> Result<SecretSlice<u8>>,
    now: i64,
) -> std::result::Result<Opened, Refused> {
    if bytes.len() > MAX_BYTES {
        return Err(Refused::Changed);
    }
    let rest = bytes.strip_prefix(MAGIC).ok_or(Refused::Changed)?;
    let named = rest.get(..DIGEST_LEN).ok_or(Refused::Changed)?;
    if named != digest(req).as_bytes() {
        return Err(Refused::OtherComputer);
    }
    let body_len = bytes.len().checked_sub(TAG).ok_or(Refused::Changed)?;
    let start = MAGIC.len() + DIGEST_LEN + 1;
    if body_len <= start || bytes.get(start - 1) != Some(&b'\n') {
        return Err(Refused::Changed);
    }
    let (body, tag) = bytes.split_at(body_len);
    let mac_ok = key.mac(body).is_ok_and(|m| m.verify_slice(tag).is_ok());
    if !mac_ok {
        return Err(Refused::Changed);
    }
    let plain = decrypt(&body[start..]).map_err(|_| Refused::Changed)?;
    let p = plain.expose_secret();
    let read = || -> Option<Opened> {
        let n = usize::try_from(u32::from_be_bytes(p.get(..4)?.try_into().ok()?)).ok()?;
        let inner: Inner = toml::from_str(std::str::from_utf8(p.get(4..4 + n)?).ok()?).ok()?;
        let pack = p.get(4 + n..)?.to_vec();
        let h: Header = toml::from_str(&inner.header).ok()?;
        let ssh = ssh_key::PublicKey::from_openssh(&h.ssh).ok()?;
        let sig = SshSig::from_pem(&inner.signature).ok()?;
        ssh.verify(NAMESPACE, inner.header.as_bytes(), &sig).ok()?;
        let ok = h.format == 1
            && h.request == digest(req)
            && h.pack == hex256(&pack)
            && check_name("", &h.name).is_ok();
        ok.then_some(())?;
        Some(Opened {
            approval: Approval {
                name: h.name,
                fingerprint: ssh.fingerprint(HashAlg::Sha256).to_string(),
            },
            vault: h.vault,
            tip: ChangeId::parse(&h.tip).ok()?,
            pack,
            expires: h.expires,
        })
    };
    let o = read().ok_or(Refused::Changed)?;
    if now >= o.expires {
        return Err(Refused::Expired { until: o.expires });
    }
    Ok(o)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::pairing::{request, tests::device, LongCode};
    use ssh_key::rand_core::OsRng;

    struct Approver(ssh_key::PrivateKey);

    impl Signer for Approver {
        fn person(&self) -> EntityId {
            EntityId::new()
        }
        fn device(&self) -> EntityId {
            EntityId::new()
        }
        fn public_key(&self) -> ssh_key::PublicKey {
            self.0.public_key().clone()
        }
        fn device_name(&self) -> &str {
            "work-laptop"
        }
        fn age_recipient(&self) -> age::x25519::Recipient {
            age::x25519::Identity::generate().to_public()
        }
        fn sign(&self, namespace: &str, msg: &[u8]) -> Result<SshSig> {
            self.0
                .sign(namespace, HashAlg::Sha512, msg)
                .map_err(|e| CoreError::Crypto(e.to_string()))
        }
    }

    struct Case {
        key: PairingKey,
        req: Vec<u8>,
        me: age::x25519::Identity,
        file: Vec<u8>,
        signer: Approver,
    }

    const TIP: &str = "0123456789abcdef0123456789abcdef01234567";

    fn case(pack: &[u8], expires: i64) -> Case {
        let long = LongCode::generate();
        let key = long.key().unwrap();
        let me = age::x25519::Identity::generate();
        let mut d = device("home-pc");
        d.age = me.to_public().to_string();
        let (_, req) = request(&d, &key, 1_000).unwrap();
        let signer =
            Approver(ssh_key::PrivateKey::random(&mut OsRng, ssh_key::Algorithm::Ed25519).unwrap());
        let file = make(
            &key,
            &req,
            &me.to_public(),
            &signer,
            "work-laptop",
            EntityId::new(),
            &ChangeId(TIP.into()),
            pack,
            expires,
        )
        .unwrap();
        Case {
            key,
            req,
            me,
            file,
            signer,
        }
    }

    fn open_as(
        c: &Case,
        file: &[u8],
        me: &age::x25519::Identity,
        now: i64,
    ) -> std::result::Result<Opened, Refused> {
        open(
            file,
            &c.key,
            &c.req,
            &|b| crate::crypto::secrets::open(b, me),
            now,
        )
    }

    #[test]
    fn the_right_device_opens_it_and_sees_who_signed() {
        let c = case(b"the pack", 2_800);
        let o = open_as(&c, &c.file, &c.me, 2_000).unwrap();
        assert_eq!(o.pack, b"the pack");
        assert_eq!(o.tip, ChangeId(TIP.into()));
        assert_eq!(o.expires, 2_800);
        assert_eq!(o.approval.name, "work-laptop");
        assert_eq!(
            o.approval.fingerprint,
            c.signer
                .0
                .public_key()
                .fingerprint(HashAlg::Sha256)
                .to_string()
        );
        // Nothing of the pack shows outside the encryption.
        assert!(!c.file.windows(8).any(|w| w == b"the pack"));
    }

    #[test]
    fn another_devices_file_is_for_another_computer() {
        let mine = case(b"p", 2_800);
        let theirs = case(b"p", 2_800);
        assert_eq!(
            open_as(&mine, &theirs.file, &mine.me, 2_000).err(),
            Some(Refused::OtherComputer)
        );
        // The same request, opened with another device's key: it can't be read, so it's refused
        // as changed, never opened.
        let stranger = age::x25519::Identity::generate();
        assert!(open_as(&mine, &mine.file, &stranger, 2_000).is_err());
    }

    #[test]
    fn past_its_window_it_has_expired() {
        let c = case(b"p", 2_800);
        assert!(open_as(&c, &c.file, &c.me, 2_799).is_ok());
        assert_eq!(
            open_as(&c, &c.file, &c.me, 2_800).err(),
            Some(Refused::Expired { until: 2_800 })
        );
    }

    /// Any byte changed, anywhere (the age header, the body, the tag), or the file cut short or
    /// grown: changed. Only a changed request digest reads as another computer's.
    #[test]
    fn any_change_is_refused() {
        let c = case(&[7u8; 4096], 2_800);
        let digest_at = MAGIC.len()..MAGIC.len() + DIGEST_LEN;
        let step = (c.file.len() / 97).max(1);
        for i in (0..c.file.len()).step_by(step).chain([c.file.len() - 1]) {
            let mut f = c.file.clone();
            f[i] ^= 0x20;
            let want = if digest_at.contains(&i) {
                Refused::OtherComputer
            } else {
                Refused::Changed
            };
            assert_eq!(open_as(&c, &f, &c.me, 2_000).err(), Some(want), "byte {i}");
        }
        for f in [
            c.file[..c.file.len() - 1].to_vec(),
            [c.file.as_slice(), b"x"].concat(),
            c.file[..MAGIC.len() + DIGEST_LEN].to_vec(),
            vec![],
        ] {
            assert!(open_as(&c, &f, &c.me, 2_000).is_err());
        }
    }

    /// Made by someone without the long code (another key), even for this request and to this
    /// device's key: changed.
    #[test]
    fn a_file_without_the_long_code_is_refused() {
        let c = case(b"p", 2_800);
        let forged = make(
            &LongCode::generate().key().unwrap(),
            &c.req,
            &c.me.to_public(),
            &c.signer,
            "work-laptop",
            EntityId::new(),
            &ChangeId(TIP.into()),
            b"p",
            2_800,
        )
        .unwrap();
        assert_eq!(
            open_as(&c, &forged, &c.me, 2_000).err(),
            Some(Refused::Changed)
        );
    }

    #[test]
    fn a_vault_over_the_cap_is_refused_when_made() {
        let c = case(b"p", 2_800);
        let e = make(
            &c.key,
            &c.req,
            &c.me.to_public(),
            &c.signer,
            "work-laptop",
            EntityId::new(),
            &ChangeId(TIP.into()),
            &vec![0u8; MAX_BYTES + 1],
            2_800,
        );
        assert!(matches!(e, Err(CoreError::InvalidInput(_))));
    }
}
