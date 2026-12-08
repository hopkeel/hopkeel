//! Pairing a new device (M3-R15, P111). The new device clones the personal vault's remote, makes a
//! 6-character code (`K7F 4QX`), and pushes `refs/hopkeel/pairing/<random 128-bit id>/request`
//! holding its device keys, name, OS and time, with `check = HMAC-SHA256(key = K(code), body)`.
//! The code never travels in the repo. The existing device fetches the requests, finds the one the
//! typed code checks, and shows six compare words, `sha256(code ‖ request bytes)` over a fixed
//! 2048-word list: a request the remote forged or changed shows other words. Approval writes
//! `…/<id>/approved` naming the approver's device and signing-key fingerprint, checked by the same
//! key and bound to the request bytes, for the new device's reverse check. A request expires 600 s
//! after its `time`; an expired one is ignored and deleted.
//!
//! The request and the approval are sibling refs (`<id>/request`, `<id>/approved`): git cannot
//! hold a ref `<id>` and a ref `<id>/approved` at once.
//!
//! Two codes, independent and both random (SS-R5, owner 2026-12-07). The short code (30 bits,
//! typed) is only ever the nearby channel's SPAKE2 password: an online guess, a few tries. The
//! long code ([`LongCode`], 140 bits, copied and pasted, never typed) keys everything stored or
//! carried: the request's and the approval's check, the compare words and the pairing file. So a
//! repository host or anyone holding a pairing file has nothing a short code would let them
//! guess offline, and no route takes the short code where the long one is due.
use std::rc::Rc;

use hmac::{Hmac, Mac};
use secrecy::{ExposeSecret, SecretString};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use ssh_key::rand_core::{OsRng, RngCore};
use zeroize::Zeroizing;

use crate::change::{extract, Kind};
use crate::keybundle::{age_key, check_name, ssh_fp};
use crate::model::EntityId;
use crate::store::{ChangeId, VaultStore};
use crate::sync::policy_at;
use crate::verify::{Judge, Verdict};
use crate::{CoreError, Result};

/// A request is good for this long after its `time`.
pub const EXPIRY_SECS: i64 = 600;
/// Where pairing requests and approvals live on the remote.
pub const PAIRING_PREFIX: &str = "refs/hopkeel/pairing/";
/// Characters in a code.
pub const CODE_LEN: usize = 6;
/// A request stamped further than this in the future is not believed.
const SKEW_SECS: i64 = 120;
const ALPHABET: &[u8; 32] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZ234567";
const DOMAIN: &[u8] = b"hopkeel pairing code v1\0";
const MAX_OS: usize = 32;
/// scrypt work factor for `K(code)`, as the invite's.
#[cfg(not(feature = "test-kdf"))]
const KDF_LOG_N: u8 = 15;
#[cfg(feature = "test-kdf")]
const KDF_LOG_N: u8 = 4;

const WORD_FILE: &str = include_str!("pairing_words.txt");

type HmacSha256 = Hmac<Sha256>;

fn bad(why: impl Into<String>) -> CoreError {
    CoreError::InvalidInput(why.into())
}

/// The compare-word list: 2048 words, in file order (the order is part of the format).
pub fn word_list() -> Vec<&'static str> {
    WORD_FILE.lines().filter(|l| !l.is_empty()).collect()
}

/// A pairing code, canonical (6 uppercase base32 characters). No `Debug`: it is secret.
#[derive(Clone)]
pub struct PairingCode(SecretString);

impl PairingCode {
    /// 30 random bits from the OS.
    pub fn generate() -> PairingCode {
        PairingCode(random_code(CODE_LEN))
    }

    /// As typed: case, spaces and dashes don't matter (`k7f 4qx`).
    pub fn parse(s: &str) -> Result<PairingCode> {
        canonical(s, CODE_LEN)
            .map(|c| PairingCode(SecretString::from(c)))
            .ok_or_else(|| bad("a pairing code is 6 letters and digits, like K7F 4QX"))
    }

    /// `XXX XXX`, to show on the new device.
    pub fn shown(&self) -> SecretString {
        let c = self.0.expose_secret();
        SecretString::from(format!("{} {}", &c[..3], &c[3..]))
    }

    /// `K(code) = scrypt(code, domain)`: the HMAC key on both sides. Blocking work (RS-11).
    pub fn key(&self) -> Result<PairingKey> {
        let params = scrypt::Params::new(KDF_LOG_N, 8, 1, 32)
            .map_err(|e| CoreError::Crypto(e.to_string()))?;
        let mut k = Zeroizing::new([0u8; 32]);
        scrypt::scrypt(self.0.expose_secret().as_bytes(), DOMAIN, &params, &mut *k)
            .map_err(|e| CoreError::Crypto(e.to_string()))?;
        Ok(PairingKey(k))
    }
}

/// Characters in a long code: 28 × 5 = 140 bits.
pub const LONG_LEN: usize = 28;
const LONG_DOMAIN: &[u8] = b"hopkeel pairing long code v1\0";

/// `n` characters, each uniform over the 32-character alphabet (256 is a multiple of 32).
fn random_code(n: usize) -> SecretString {
    let mut b = Zeroizing::new(vec![0u8; n]);
    OsRng.fill_bytes(&mut b);
    SecretString::from(
        b.iter()
            .map(|x| char::from(ALPHABET[usize::from(x & 31)]))
            .collect::<String>(),
    )
}

/// As typed or pasted: case, spaces and dashes don't matter. `None` unless `n` alphabet
/// characters.
fn canonical(s: &str, n: usize) -> Option<String> {
    let c: String = s
        .chars()
        .filter(|c| *c != '-' && !c.is_whitespace())
        .map(|c| c.to_ascii_uppercase())
        .collect();
    (c.len() == n && c.bytes().all(|b| ALPHABET.contains(&b))).then_some(c)
}

/// The long code (SS-R5): what the request, the approval, the words and the pairing file are
/// keyed by. No `Debug`: it is secret.
pub struct LongCode(SecretString);

impl LongCode {
    /// 140 random bits from the OS.
    pub fn generate() -> LongCode {
        LongCode(random_code(LONG_LEN))
    }

    /// As pasted: case, spaces and dashes don't matter.
    pub fn parse(s: &str) -> Result<LongCode> {
        canonical(s, LONG_LEN)
            .map(|c| LongCode(SecretString::from(c)))
            .ok_or_else(|| bad("paste the long code the new device shows (28 letters and digits)"))
    }

    /// `R4KQ 7XWM …`: groups of four, to copy.
    pub fn shown(&self) -> SecretString {
        let groups: Vec<&str> = self
            .0
            .expose_secret()
            .as_bytes()
            .chunks(4)
            .map(|g| std::str::from_utf8(g).unwrap_or(""))
            .collect();
        SecretString::from(groups.join(" "))
    }

    /// `K(long) = HMAC-SHA256(domain, code)`: 140 random bits need no stretching.
    pub fn key(&self) -> Result<PairingKey> {
        let mut m = HmacSha256::new_from_slice(LONG_DOMAIN)
            .map_err(|e| CoreError::Crypto(e.to_string()))?;
        m.update(self.0.expose_secret().as_bytes());
        let mut k = Zeroizing::new([0u8; 32]);
        k.copy_from_slice(&m.finalize().into_bytes());
        Ok(PairingKey(k))
    }
}

/// `K(code)` or `K(long)`. No `Debug`: it checks requests and signs approvals.
pub struct PairingKey(Zeroizing<[u8; 32]>);

impl PairingKey {
    /// The key itself, for the nearby channel's password (M3-R21).
    pub(crate) fn bytes(&self) -> &[u8; 32] {
        &self.0
    }
    pub(crate) fn mac(&self, body: &[u8]) -> Result<HmacSha256> {
        let mut m =
            HmacSha256::new_from_slice(&*self.0).map_err(|e| CoreError::Crypto(e.to_string()))?;
        m.update(body);
        Ok(m)
    }

    fn check(&self, body: &str) -> Result<String> {
        Ok(data_encoding::HEXLOWER.encode(&self.mac(body.as_bytes())?.finalize().into_bytes()))
    }

    /// Constant-time.
    fn verify(&self, body: &str, check: &str) -> bool {
        let Ok(c) = data_encoding::HEXLOWER.decode(check.as_bytes()) else {
            return false;
        };
        self.mac(body.as_bytes())
            .is_ok_and(|m| m.verify_slice(&c).is_ok())
    }
}

/// The new device as its request describes it: public keys only.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PairDevice {
    pub id: EntityId,
    pub name: String,
    pub os: String,
    /// age recipient.
    pub age: String,
    /// OpenSSH ed25519 public key line.
    pub ssh: String,
}

impl PairDevice {
    /// Name, OS and keys checked as a key bundle's device is.
    pub fn check(&self) -> Result<()> {
        check_name("a device name", &self.name)?;
        if self.os.is_empty()
            || self.os.len() > MAX_OS
            || !self
                .os
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'_')
        {
            return Err(CoreError::InvalidKey(
                "a device's OS is 1 to 32 letters and digits".into(),
            ));
        }
        age_key("a device's age key", &self.age)?;
        ssh_fp(&self.ssh).map(|_| ())
    }

    /// The `SHA256:` fingerprint of its ssh key (checked: ed25519).
    pub fn fingerprint(&self) -> Result<String> {
        ssh_fp(&self.ssh)
    }

    /// Its age key: what its pairing file is encrypted to.
    pub fn recipient(&self) -> Result<age::x25519::Recipient> {
        self.age
            .parse()
            .map_err(|_| CoreError::InvalidKey("a device's age key".into()))
    }
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Body {
    format: u32,
    /// Unix seconds.
    time: i64,
    device: PairDevice,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct ApprovedBody {
    format: u32,
    /// sha256 (hex) of the request bytes this approves.
    request: String,
    /// The approving device's name and `SHA256:` signing-key fingerprint.
    name: String,
    fingerprint: String,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Wire {
    body: String,
    check: String,
}

fn wire(key: &PairingKey, body: String) -> Result<Vec<u8>> {
    let check = key.check(&body)?;
    Ok(toml::to_string(&Wire { body, check })
        .map_err(|e| CoreError::Parse(e.to_string()))?
        .into_bytes())
}

fn unwire(bytes: &[u8]) -> Option<Wire> {
    toml::from_str(std::str::from_utf8(bytes).ok()?).ok()
}

/// sha256 (hex) of request bytes: what Approve is bound to.
pub fn digest(bytes: &[u8]) -> String {
    data_encoding::HEXLOWER.encode(&Sha256::digest(bytes))
}

/// The ref and bytes of a pairing request for `device`, checked by `key` (the code's). Never
/// holds the code.
pub fn request(device: &PairDevice, key: &PairingKey, now: i64) -> Result<(String, Vec<u8>)> {
    device.check()?;
    let body = toml::to_string(&Body {
        format: 1,
        time: now,
        device: device.clone(),
    })
    .map_err(|e| CoreError::Parse(e.to_string()))?;
    let bytes = wire(key, body)?;
    let mut id = [0u8; 16];
    OsRng.fill_bytes(&mut id);
    let name = format!(
        "{PAIRING_PREFIX}{}/request",
        data_encoding::HEXLOWER.encode(&id)
    );
    Ok((name, bytes))
}

/// The six compare words for a request: 6 × 11 bits of `sha256(long code ‖ request bytes)`.
pub fn words(code: &LongCode, req: &[u8]) -> [&'static str; 6] {
    let list = word_list();
    let h = Sha256::new()
        .chain_update(code.0.expose_secret().as_bytes())
        .chain_update(req)
        .finalize();
    let bits = u128::from_be_bytes(h[..16].try_into().unwrap_or([0; 16]));
    std::array::from_fn(|i| {
        let n = (bits >> (128 - 11 * (i + 1))) & 0x7ff;
        list.get(usize::try_from(n).unwrap_or(0))
            .copied()
            .unwrap_or("")
    })
}

/// What travels nearby on a pairing (SS-R5), inside the short code's SPAKE2 channel.
pub enum Nearby {
    /// The new device's request, with its long code: the approver checks the request and shows
    /// the words with it, and keys what it sends back with it.
    Request {
        long: LongCode,
        name: String,
        bytes: Vec<u8>,
    },
    /// The new device asks for its approval, naming its request by digest.
    Poll { digest: String },
}

/// `R ‖ long code ‖ request payload`.
#[must_use]
pub fn nearby_request(long: &LongCode, name: &str, bytes: &[u8]) -> Vec<u8> {
    let mut out = vec![b'R'];
    out.extend_from_slice(long.0.expose_secret().as_bytes());
    out.extend_from_slice(&crate::nearby::request_payload(name, bytes));
    out
}

/// `P ‖ request digest`.
#[must_use]
pub fn nearby_poll(digest: &str) -> Vec<u8> {
    let mut out = vec![b'P'];
    out.extend_from_slice(digest.as_bytes());
    out
}

/// A pairing message read back, if well-formed.
#[must_use]
pub fn read_nearby(p: &[u8]) -> Option<Nearby> {
    match p.split_first()? {
        (b'R', rest) => {
            let long = LongCode::parse(std::str::from_utf8(rest.get(..LONG_LEN)?).ok()?).ok()?;
            let (name, bytes) = crate::nearby::read_request(rest.get(LONG_LEN..)?)?;
            Some(Nearby::Request { long, name, bytes })
        }
        (b'P', rest) => {
            let d = std::str::from_utf8(rest).ok()?;
            let hex = d
                .bytes()
                .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b));
            (d.len() == 64 && hex).then(|| Nearby::Poll {
                digest: d.to_owned(),
            })
        }
        _ => None,
    }
}

/// `refs/hopkeel/pairing/<id>/request` → `<id>` (32 lowercase hex), if it is one.
pub fn request_id(name: &str) -> Option<&str> {
    name.strip_prefix(PAIRING_PREFIX)
        .and_then(|r| r.strip_suffix("/request"))
        .filter(|id| {
            id.len() == 32
                && id
                    .bytes()
                    .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
        })
}

/// `…/<id>/request` → `…/<id>/approved`.
pub fn approved_ref(request_ref: &str) -> String {
    format!("{}/approved", request_ref.trim_end_matches("/request"))
}

/// A request the typed code checks.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Request {
    pub name: String,
    pub device: PairDevice,
    pub time: i64,
}

#[derive(Debug, PartialEq, Eq)]
pub enum Found {
    /// The code checks it, and it is fresh.
    Match(Request),
    /// Not this code's (another pairing, or a wrong code), or an approval: left alone.
    Ignore,
    /// Junk, a bad ref name, or expired: delete it from the remote.
    Delete,
}

/// Stamped further ahead than this device's clock allows: left alone (that device's clock may be
/// fast), and never matched.
fn future(time: i64, now: i64) -> bool {
    time.saturating_sub(now) > SKEW_SECS
}

/// Judge the ref `name` holding `bytes` against the key of the code the user typed. Expired
/// requests are `Delete` whoever made them; one stamped in the future is `Ignore`. The check is
/// constant-time.
pub fn match_request(name: &str, bytes: &[u8], key: &PairingKey, now: i64) -> Found {
    if name.ends_with("/approved") {
        return Found::Ignore;
    }
    let parsed = (|| {
        request_id(name)?;
        let w = unwire(bytes)?;
        let body: Body = toml::from_str(&w.body).ok()?;
        let fresh = now.saturating_sub(body.time) < EXPIRY_SECS;
        (body.format == 1 && fresh && body.device.check().is_ok()).then_some((w, body))
    })();
    let Some((w, body)) = parsed else {
        return Found::Delete;
    };
    if future(body.time, now) || !key.verify(&w.body, &w.check) {
        return Found::Ignore;
    }
    Found::Match(Request {
        name: name.to_owned(),
        device: body.device,
        time: body.time,
    })
}

/// The bytes of `…/approved` for request `req` (its exact bytes): the approver's device name and
/// signing-key fingerprint, checked by the code's key.
pub fn approval(key: &PairingKey, req: &[u8], name: &str, fingerprint: &str) -> Result<Vec<u8>> {
    let body = toml::to_string(&ApprovedBody {
        format: 1,
        request: digest(req),
        name: name.to_owned(),
        fingerprint: fingerprint.to_owned(),
    })
    .map_err(|e| CoreError::Parse(e.to_string()))?;
    wire(key, body)
}

/// Who approved: shown on the new device ("Approved by work-laptop · SHA256:…") for the user to
/// confirm before anything is trusted.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Approval {
    pub name: String,
    pub fingerprint: String,
}

/// The approval in `bytes`, if the code's key checks it and it approves exactly `req`.
pub fn read_approval(key: &PairingKey, req: &[u8], bytes: &[u8]) -> Option<Approval> {
    let w = unwire(bytes)?;
    if !key.verify(&w.body, &w.check) {
        return None;
    }
    let b: ApprovedBody = toml::from_str(&w.body).ok()?;
    let fp_ok = b.fingerprint.strip_prefix("SHA256:").is_some_and(|s| {
        s.len() == 43
            && s.bytes()
                .all(|c| c.is_ascii_alphanumeric() || c == b'+' || c == b'/')
    });
    (b.format == 1 && b.request == digest(req) && fp_ok && check_name("", &b.name).is_ok())
        .then_some(Approval {
            name: b.name,
            fingerprint: b.fingerprint,
        })
}

/// The new device's reverse check (M3-R15), on history already verified from its genesis anchor
/// up to the trusted `head` of vault `vault`: the change that first lists this device (`me`,
/// `me_key`) in a members file must verify in its own right, as the verifier judges a plain change
/// (kind `change`, its manifest bound to this vault, to its one actual parent and to exactly the
/// files it changes, signed by a device the parent's policy lists, within that device's write
/// rights), and its signing device must have exactly the fingerprint `approver` (what the user
/// confirmed) and belong to the person it lists this device for. Trust that came only from an
/// endorsement or acceptance never satisfies this. Returns that person's id and the recovery
/// recipient that change wrote, which must be unchanged at `head`. Anything else is `Forbidden`.
pub fn approved_in(
    store: &dyn VaultStore,
    vault: EntityId,
    head: &ChangeId,
    me: EntityId,
    me_key: &ssh_key::PublicKey,
    approver: &str,
) -> Result<(EntityId, String)> {
    let stop = || {
        CoreError::Forbidden(
            "this device wasn't added by the device you confirmed. Don't use this vault: start pairing again".into(),
        )
    };
    let listed = |c: &ChangeId| -> Result<Option<(EntityId, String)>> {
        let p = policy_at(store, c)?;
        Ok(p.device_by_key(me_key)
            .filter(|(_, d)| d.id == me)
            .map(|(m, _)| (m.id, m.recovery.clone())))
    };
    for c in store.range(None, head)? {
        let Some((person, _)) = listed(&c)? else {
            continue;
        };
        let parents = store.parents(&c)?;
        let [parent] = parents.as_slice() else {
            return Err(stop());
        };
        let kind_ok = extract(&store.message(&c)?)
            .and_then(Result::ok)
            .is_some_and(|s| s.manifest.kind == Kind::Change);
        if !kind_ok {
            return Err(stop());
        }
        let in_head = |x: &ChangeId| x == head || store.is_ancestor(x, head).unwrap_or(false);
        let verdict = Judge::new(store, Some(vault)).verdict(
            &c,
            &|x| policy_at(store, x).map(Rc::new),
            &in_head,
            true,
        )?;
        let Verdict::Verified { person: by, device } = verdict else {
            return Err(stop());
        };
        let before = policy_at(store, parent)?;
        let key_ok = before
            .member(by)
            .and_then(|m| m.devices.iter().find(|d| d.id == device))
            .and_then(|d| ssh_key::PublicKey::from_openssh(&d.ssh).ok())
            .is_some_and(|k| k.fingerprint(ssh_key::HashAlg::Sha256).to_string() == approver);
        if by != person || !key_ok {
            return Err(stop());
        }
        // Adopted only as the verified change wrote it: still listed at the head for the same
        // person, with the same recovery recipient.
        let at_add = listed(&c)?;
        return listed(head)?
            .filter(|now| Some(now) == at_add.as_ref())
            .ok_or_else(stop);
    }
    Err(stop())
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    pub(crate) fn device(name: &str) -> PairDevice {
        let ssh = ssh_key::PrivateKey::random(&mut OsRng, ssh_key::Algorithm::Ed25519).unwrap();
        PairDevice {
            id: EntityId::new(),
            name: name.into(),
            os: "linux".into(),
            age: age::x25519::Identity::generate().to_public().to_string(),
            ssh: ssh.public_key().to_openssh().unwrap(),
        }
    }

    const FP: &str = "SHA256:AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA";

    #[test]
    fn the_words_list_has_2048_unique_short_words() {
        let l = word_list();
        assert_eq!(l.len(), 2048);
        let set: std::collections::BTreeSet<_> = l.iter().collect();
        assert_eq!(set.len(), 2048);
        assert!(l
            .iter()
            .all(|w| (3..=7).contains(&w.len()) && w.bytes().all(|b| b.is_ascii_lowercase())));
    }

    #[test]
    fn words_are_deterministic_and_change_with_any_request_byte() {
        let c = LongCode::generate();
        let (_, req) = request(&device("laptop"), &c.key().unwrap(), 1_000).unwrap();
        assert_eq!(words(&c, &req), words(&c, &req));
        for i in 0..req.len() {
            let mut r = req.clone();
            r[i] ^= 1;
            assert_ne!(words(&c, &r), words(&c, &req), "byte {i}");
        }
        let other = LongCode::generate();
        assert_ne!(words(&other, &req), words(&c, &req));
        // Golden (checked against an independent sha256 over the file): the list order and the
        // bit layout are part of the format.
        let g = LongCode::parse("ABCD EFGH IJKL MNOP QRST UVWX YZ23").unwrap();
        assert_eq!(
            words(&g, b"hopkeel"),
            ["celery", "tractor", "nest", "robot", "rigid", "giant"]
        );
    }

    /// The long code is at least 128 bits (SS-R5): 28 characters of a 32-character alphabet,
    /// each uniform. A sample shows every character, no two codes alike, and no character far
    /// from its share.
    #[test]
    fn the_long_code_carries_at_least_128_bits() {
        assert_eq!(ALPHABET.len(), 32);
        let bits = LONG_LEN * 5;
        assert!(bits >= 128, "{bits}");
        let n = 2000;
        let mut seen = std::collections::HashSet::new();
        let mut count = [0usize; 32];
        for _ in 0..n {
            let c = LongCode::generate();
            let t = c.0.expose_secret().to_owned();
            assert_eq!(t.len(), LONG_LEN);
            for b in t.bytes() {
                let i = ALPHABET.iter().position(|a| *a == b).unwrap();
                count[i] += 1;
            }
            assert!(seen.insert(t), "a repeated long code");
        }
        // Expected 1750 each; ±25 % is about 20 standard deviations wide.
        let expected = n * LONG_LEN / 32;
        for (i, c) in count.iter().enumerate() {
            assert!(
                c * 4 > expected * 3 && c * 4 < expected * 5,
                "{} came {c} times",
                char::from(ALPHABET[i])
            );
        }
        // Shown in groups of four, pasted back with any spacing or case.
        let c = LongCode::generate();
        let shown = c.shown().expose_secret().to_owned();
        assert_eq!(shown.split(' ').count(), 7);
        let again = LongCode::parse(&shown.to_lowercase().replace(' ', "-")).unwrap();
        assert_eq!(again.0.expose_secret(), c.0.expose_secret());
        // The short code is never a long code, nor the reverse.
        assert!(LongCode::parse("K7F 4QX").is_err());
        assert!(PairingCode::parse(&shown).is_err());
        assert!(LongCode::parse(&shown[..shown.len() - 1]).is_err());
    }

    #[test]
    fn nearby_pairing_messages_round_trip() {
        let long = LongCode::generate();
        let p = nearby_request(&long, "refs/hopkeel/pairing/ab/request", b"bytes");
        match read_nearby(&p) {
            Some(Nearby::Request {
                long: l,
                name,
                bytes,
            }) => {
                assert_eq!(l.0.expose_secret(), long.0.expose_secret());
                assert_eq!(
                    (name.as_str(), bytes.as_slice()),
                    ("refs/hopkeel/pairing/ab/request", &b"bytes"[..])
                );
            }
            _ => panic!("a request"),
        }
        let d = digest(b"x");
        assert!(
            matches!(read_nearby(&nearby_poll(&d)), Some(Nearby::Poll { digest }) if digest == d)
        );
        for junk in [&b""[..], b"P", b"Pabc", b"Rshort", b"X123"] {
            assert!(read_nearby(junk).is_none());
        }
        assert!(read_nearby(&nearby_poll(&d.to_uppercase())).is_none());
    }

    #[test]
    fn code_is_six_base32_shown_split_and_parses_loosely() {
        let c = PairingCode::generate();
        let shown = c.shown().expose_secret().to_owned();
        assert_eq!((shown.len(), &shown[3..4]), (7, " "));
        let again = PairingCode::parse(&shown.to_lowercase().replace(' ', "-")).unwrap();
        assert_eq!(again.0.expose_secret(), c.0.expose_secret());
        for b in ["K7F4Q", "K7F4QXX", "K7F 4Q1", ""] {
            assert!(PairingCode::parse(b).is_err(), "{b}");
        }
    }

    #[test]
    fn request_ref_never_contains_the_code() {
        let c = PairingCode::generate();
        let (name, bytes) = request(&device("laptop"), &c.key().unwrap(), 5).unwrap();
        assert!(request_id(&name).is_some(), "{name}");
        let canon = c.0.expose_secret().to_owned();
        let shown = c.shown().expose_secret().to_owned();
        let key = data_encoding::HEXLOWER.encode(&*c.key().unwrap().0);
        let hay = format!("{name}\n{}", String::from_utf8(bytes).unwrap());
        for needle in [&canon, &shown, &canon.to_lowercase(), &key] {
            assert!(!hay.contains(needle.as_str()), "{needle} in the request");
        }
        // Two requests never share a ref.
        let (n2, _) = request(&device("laptop"), &c.key().unwrap(), 5).unwrap();
        assert_ne!(name, n2);
    }

    #[test]
    fn wrong_code_finds_nothing() {
        let c = PairingCode::generate();
        let d = device("laptop");
        let (name, bytes) = request(&d, &c.key().unwrap(), 100).unwrap();
        match match_request(&name, &bytes, &c.key().unwrap(), 110) {
            Found::Match(r) => assert_eq!((r.device, r.time), (d.clone(), 100)),
            f => panic!("{f:?}"),
        }
        let wrong = PairingCode::parse("AAAAAA").unwrap().key().unwrap();
        assert_eq!(match_request(&name, &bytes, &wrong, 110), Found::Ignore);
        // Junk or a bad ref name is deleted; an approval is never touched.
        let k = c.key().unwrap();
        assert_eq!(match_request(&name, b"junk", &k, 110), Found::Delete);
        assert_eq!(
            match_request("refs/hopkeel/pairing/x/request", &bytes, &k, 110),
            Found::Delete
        );
        assert_eq!(
            match_request(&approved_ref(&name), b"junk", &k, 110),
            Found::Ignore
        );
    }

    #[test]
    fn expired_request_is_ignored_and_deleted() {
        let c = PairingCode::generate();
        let (name, bytes) = request(&device("laptop"), &c.key().unwrap(), 1_000).unwrap();
        let k = c.key().unwrap();
        assert!(matches!(
            match_request(&name, &bytes, &k, 1_000 + EXPIRY_SECS - 1),
            Found::Match(_)
        ));
        assert_eq!(
            match_request(&name, &bytes, &k, 1_000 + EXPIRY_SECS),
            Found::Delete
        );
        // Expired is deleted whoever's it is; stamped in the future is not believed, but left
        // alone (the new device's clock may be fast).
        let other = PairingCode::generate().key().unwrap();
        assert_eq!(
            match_request(&name, &bytes, &other, 1_000 + EXPIRY_SECS),
            Found::Delete
        );
        assert_eq!(
            match_request(&name, &bytes, &k, 1_000 - SKEW_SECS - 1),
            Found::Ignore
        );
    }

    #[test]
    fn forged_request_shows_different_words() {
        let c = LongCode::generate();
        let (name, real) = request(&device("laptop"), &c.key().unwrap(), 100).unwrap();
        // The remote swaps in its own device under the same check: refused, and its words differ.
        let forged = String::from_utf8(real.clone())
            .unwrap()
            .replace("laptop", "laptoq")
            .into_bytes();
        assert_eq!(
            match_request(&name, &forged, &c.key().unwrap(), 110),
            Found::Ignore
        );
        assert_ne!(words(&c, &forged), words(&c, &real));
        // A request of its own, made without the code, shows other words to the user too.
        let (_, own) =
            request(&device("laptop"), &LongCode::generate().key().unwrap(), 100).unwrap();
        assert_ne!(words(&c, &own), words(&c, &real));
    }

    #[test]
    fn approval_is_bound_to_the_request_and_the_code() {
        let c = PairingCode::generate();
        let k = c.key().unwrap();
        let (_, req) = request(&device("laptop"), &c.key().unwrap(), 100).unwrap();
        let a = approval(&k, &req, "work-laptop", FP).unwrap();
        assert_eq!(
            read_approval(&k, &req, &a),
            Some(Approval {
                name: "work-laptop".into(),
                fingerprint: FP.into()
            })
        );
        let (_, other_req) = request(&device("laptop"), &c.key().unwrap(), 100).unwrap();
        assert_eq!(read_approval(&k, &other_req, &a), None, "another request");
        let wrong = PairingCode::generate().key().unwrap();
        assert_eq!(
            read_approval(&wrong, &req, &a),
            None,
            "made without the code"
        );
        let bad_fp = approval(&k, &req, "work-laptop", "MD5:xx").unwrap();
        assert_eq!(read_approval(&k, &req, &bad_fp), None);
    }

    #[test]
    fn a_request_with_bad_keys_is_refused() {
        let c = PairingCode::generate();
        let mut d = device("laptop");
        d.age = "nope".into();
        assert!(request(&d, &c.key().unwrap(), 1).is_err());
        let mut d = device("laptop");
        d.os = "linux; rm".into();
        assert!(request(&d, &c.key().unwrap(), 1).is_err());
    }
}
