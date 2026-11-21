//! The one-time invite (M3-R20). An admin makes an invite: a 10-character base32 code, valid for
//! 7 days, single use, shown once with its invite text
//! `hopkeel://join?v=1&url=…&ca=…&admin=<SHA256 fingerprint>&code=…`. The invitee clones, pins
//! trust on first use to the `admin` fingerprint, and pushes `refs/hopkeel/join/<id>/request`
//! holding their key bundle and `check = HMAC-SHA256(key = K(code), body)`. The admin's device
//! matches `check` against its pending invites. The code never travels in the repo.
//!
//! Codes are kept hashed at rest: the admin's device stores `K(code) = scrypt(code, domain)`,
//! never the code, and the HMAC is keyed by `K(code)` on both sides so the stored hash can check it.
//! scrypt makes guessing a code from a request's `check` (or a stolen `invites.toml`) costly.
use hmac::{Hmac, Mac};
use secrecy::{ExposeSecret, SecretString};
use serde::{Deserialize, Serialize};
use sha2::Sha256;
use ssh_key::rand_core::{OsRng, RngCore};
use zeroize::Zeroizing;

use crate::keybundle::KeyBundle;
use crate::model::EntityId;
use crate::policy::Level;
use crate::sync::transport::RemoteUrl;
use crate::verify::{FirstUse, TrustState};
use crate::{CoreError, Result};

/// How long an invite is valid.
pub const LIFETIME_SECS: i64 = 7 * 24 * 3600;
/// Where join requests live on the remote.
pub const JOIN_PREFIX: &str = "refs/hopkeel/join/";
/// Characters in a code.
pub const CODE_LEN: usize = 10;
/// A pasted invite text is never longer than this (a CA certificate fits well within it).
pub const MAX_TEXT: usize = 16 << 10;
const ALPHABET: &[u8; 32] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZ234567";
/// A request stamped further than this in the future is not believed.
const SKEW_SECS: i64 = 3600;
const DOMAIN: &[u8] = b"hopkeel invite code v1\0";
/// scrypt work factor for `K(code)`: 2^15 × 8 × 128 B = 32 MiB, about 0.1 s.
#[cfg(not(feature = "test-kdf"))]
const KDF_LOG_N: u8 = 15;
#[cfg(feature = "test-kdf")]
const KDF_LOG_N: u8 = 4;

type HmacSha256 = Hmac<Sha256>;

fn bad(why: impl Into<String>) -> CoreError {
    CoreError::InvalidInput(why.into())
}

/// A one-time code, canonical (10 uppercase base32 characters, no dash). No `Debug`: it is secret.
#[derive(Clone)]
pub struct InviteCode(SecretString);

impl InviteCode {
    /// 50 random bits from the OS.
    pub fn generate() -> InviteCode {
        let mut b = Zeroizing::new([0u8; CODE_LEN]);
        OsRng.fill_bytes(&mut *b);
        // 256 is a multiple of 32: every character is uniform.
        let s: String = b
            .iter()
            .map(|x| char::from(ALPHABET[usize::from(x & 31)]))
            .collect();
        InviteCode(SecretString::from(s))
    }

    /// As typed: case, spaces and dashes don't matter (`k7f4q-x2abc`).
    pub fn parse(s: &str) -> Result<InviteCode> {
        let c: String = s
            .chars()
            .filter(|c| *c != '-' && !c.is_whitespace())
            .map(|c| c.to_ascii_uppercase())
            .collect();
        if c.len() != CODE_LEN || !c.bytes().all(|b| ALPHABET.contains(&b)) {
            return Err(bad(
                "an invite code is 10 letters and digits, like ABCDE-FGH23",
            ));
        }
        Ok(InviteCode(SecretString::from(c)))
    }

    /// `XXXXX-XXXXX`, to show once.
    pub fn shown(&self) -> SecretString {
        let c = self.0.expose_secret();
        SecretString::from(format!("{}-{}", &c[..5], &c[5..]))
    }

    /// `K(code)`: what the admin's device keeps instead of the code, and the HMAC key.
    pub fn key(&self) -> Result<InviteKey> {
        let params = scrypt::Params::new(KDF_LOG_N, 8, 1, 32)
            .map_err(|e| CoreError::Crypto(e.to_string()))?;
        let mut k = Zeroizing::new([0u8; 32]);
        scrypt::scrypt(self.0.expose_secret().as_bytes(), DOMAIN, &params, &mut *k)
            .map_err(|e| CoreError::Crypto(e.to_string()))?;
        Ok(InviteKey(k))
    }
}

/// `K(code)`. No `Debug`: it checks requests.
pub struct InviteKey(Zeroizing<[u8; 32]>);

impl InviteKey {
    /// The key itself, for the nearby channel's password (M3-R21).
    pub(crate) fn bytes(&self) -> &[u8; 32] {
        &self.0
    }
    pub fn to_hex(&self) -> String {
        data_encoding::HEXLOWER.encode(&*self.0)
    }
    pub fn from_hex(s: &str) -> Result<InviteKey> {
        let v = data_encoding::HEXLOWER
            .decode(s.as_bytes())
            .map_err(|_| CoreError::Parse("invite key is not hex".into()))?;
        let a: [u8; 32] = v
            .try_into()
            .map_err(|_| CoreError::Parse("invite key is not 32 bytes".into()))?;
        Ok(InviteKey(Zeroizing::new(a)))
    }
    fn mac(&self, body: &[u8]) -> Result<HmacSha256> {
        let mut m =
            HmacSha256::new_from_slice(&*self.0).map_err(|e| CoreError::Crypto(e.to_string()))?;
        m.update(body);
        Ok(m)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct InviteGrant {
    pub area: String,
    pub level: Level,
}

/// A pending invite as the admin's device keeps it (device-local, never committed). The code is
/// held only as `key` (`K(code)`, hex). No `Debug`: `key` checks requests.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Invite {
    pub id: EntityId,
    pub vault: EntityId,
    pub key: String,
    /// The folder access the joiner gets (as a member).
    pub grants: Vec<InviteGrant>,
    /// Unix seconds.
    pub created: i64,
    pub expires: i64,
    #[serde(default)]
    pub used: bool,
    /// The approved request's ref, deleted from the remote once the approval is pushed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub request: Option<String>,
    /// Who that request adds: the ref goes only once they are in the trusted policy.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub joiner: Option<EntityId>,
}

impl Invite {
    pub fn new(
        vault: EntityId,
        code: &InviteCode,
        grants: Vec<InviteGrant>,
        now: i64,
    ) -> Result<Invite> {
        Ok(Invite {
            id: EntityId::new(),
            vault,
            key: code.key()?.to_hex(),
            grants,
            created: now,
            expires: now.saturating_add(LIFETIME_SECS),
            used: false,
            request: None,
            joiner: None,
        })
    }

    /// Not used and not expired.
    pub fn live(&self, now: i64) -> bool {
        !self.used && now < self.expires
    }
}

/// What an invite text says.
pub struct InviteText {
    pub url: String,
    pub ca: Option<String>,
    /// `SHA256:` fingerprint of the admin device that signed the vault's anchor: the TOFU pin.
    pub admin_fp: String,
    pub code: InviteCode,
}

const UNRESERVED: &[u8] = b"-._~";

fn pct(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for b in s.bytes() {
        if b.is_ascii_alphanumeric() || UNRESERVED.contains(&b) {
            out.push(char::from(b));
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

fn unpct(s: &str) -> Result<String> {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'%' {
            let hex = s.get(i + 1..i + 3).ok_or_else(|| bad("bad % escape"))?;
            out.push(u8::from_str_radix(hex, 16).map_err(|_| bad("bad % escape"))?);
            i += 3;
        } else {
            out.push(b[i]);
            i += 1;
        }
    }
    String::from_utf8(out).map_err(|_| bad("not UTF-8"))
}

/// `k=v&k=v` (percent-decoded): each key once, only keys in `allowed`, `v` non-empty.
pub(crate) fn query(q: &str, allowed: &[&str]) -> Result<Vec<(String, String)>> {
    let mut out: Vec<(String, String)> = vec![];
    for part in q.split('&') {
        let (k, v) = part
            .split_once('=')
            .ok_or_else(|| bad("a link parameter has no value"))?;
        let (k, v) = (unpct(k)?, unpct(v)?);
        if !allowed.contains(&k.as_str()) {
            return Err(bad(format!("unknown link parameter {k:?}")));
        }
        if v.is_empty() || out.iter().any(|(o, _)| *o == k) {
            return Err(bad(format!("link parameter {k:?} is empty or repeated")));
        }
        out.push((k, v));
    }
    Ok(out)
}

/// The invite text for an invite (secret: it carries the code).
pub fn invite_text(url: &str, ca: Option<&str>, admin_fp: &str, code: &InviteCode) -> SecretString {
    let mut t = format!("hopkeel://join?v=1&url={}", pct(url));
    if let Some(ca) = ca {
        t.push_str("&ca=");
        t.push_str(&pct(ca));
    }
    t.push_str(&format!(
        "&admin={}&code={}",
        pct(admin_fp),
        code.0.expose_secret()
    ));
    SecretString::from(t)
}

fn check_fp(fp: &str) -> Result<()> {
    let ok = fp.strip_prefix("SHA256:").is_some_and(|b| {
        b.len() == 43
            && b.bytes()
                .all(|c| c.is_ascii_alphanumeric() || c == b'+' || c == b'/')
    });
    if ok {
        Ok(())
    } else {
        Err(bad(
            "the invite's admin fingerprint is not a SHA256: fingerprint",
        ))
    }
}

/// The parameters of `hopkeel://join?…` (the part after `?`), each checked.
pub(crate) fn parse_join_query(q: &str) -> Result<InviteText> {
    let params = query(q, &["v", "url", "ca", "admin", "code"])?;
    let get = |k: &str| params.iter().find(|(p, _)| p == k).map(|(_, v)| v.as_str());
    if get("v") != Some("1") {
        return Err(bad("this invite is for a newer version of Hopkeel"));
    }
    let url = get("url").ok_or_else(|| bad("the invite has no url"))?;
    RemoteUrl::parse(url)?;
    if matches!(RemoteUrl::parse(url)?, RemoteUrl::Local(_)) {
        return Err(bad("an invite's url is an ssh or https remote"));
    }
    let ca = get("ca").map(str::to_owned);
    if ca
        .as_deref()
        .is_some_and(|c| !c.trim_start().starts_with("-----BEGIN CERTIFICATE-----"))
    {
        return Err(bad("the invite's CA is not a PEM certificate"));
    }
    let admin_fp = get("admin").ok_or_else(|| bad("the invite has no admin fingerprint"))?;
    check_fp(admin_fp)?;
    let code = InviteCode::parse(get("code").ok_or_else(|| bad("the invite has no code"))?)?;
    Ok(InviteText {
        url: url.to_owned(),
        ca,
        admin_fp: admin_fp.to_owned(),
        code,
    })
}

/// Parses a pasted invite text, `hopkeel://join?v=1&url=…&admin=…&code=…` (`ca` optional).
pub fn parse_invite_text(s: &str) -> Result<InviteText> {
    if s.len() > MAX_TEXT {
        return Err(bad("an invite text is at most 16 KiB"));
    }
    let q = s
        .trim()
        .strip_prefix("hopkeel://join?")
        .ok_or_else(|| bad("an invite text starts with hopkeel://join?"))?;
    parse_join_query(q)
}

/// The invitee's trust for the clone: pinned to the invite's admin fingerprint alone, which must be
/// the key that signed the vault's anchor. Anything else stops the join (a warning, not a prompt).
pub fn pin_trust(vault: EntityId, fu: &FirstUse, admin_fp: &str) -> Result<TrustState> {
    if fu.anchor_signer.as_deref() != Some(admin_fp) {
        return Err(CoreError::Forbidden(
            "this vault was not created by the admin who sent the invite. Don't join it: ask the admin for a new invite".into(),
        ));
    }
    let mut t = TrustState::new(vault);
    t.admins = vec![admin_fp.to_owned()];
    Ok(t)
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Body {
    format: u32,
    /// Unix seconds.
    time: i64,
    bundle: KeyBundle,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Wire {
    body: String,
    check: String,
}

/// The ref and bytes of a join request carrying `bundle`, checked by `code`. Never holds the code.
pub fn join_request(bundle: &KeyBundle, code: &InviteCode, now: i64) -> Result<(String, Vec<u8>)> {
    let body = toml::to_string(&Body {
        format: 1,
        time: now,
        bundle: bundle.clone(),
    })
    .map_err(|e| CoreError::Parse(e.to_string()))?;
    let check =
        data_encoding::HEXLOWER.encode(&code.key()?.mac(body.as_bytes())?.finalize().into_bytes());
    let wire =
        toml::to_string(&Wire { body, check }).map_err(|e| CoreError::Parse(e.to_string()))?;
    let mut id = [0u8; 16];
    OsRng.fill_bytes(&mut id);
    let name = format!(
        "{JOIN_PREFIX}{}/request",
        data_encoding::HEXLOWER.encode(&id)
    );
    Ok((name, wire.into_bytes()))
}

/// A request matched to an invite.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Request {
    pub name: String,
    pub bundle: KeyBundle,
    pub time: i64,
}

#[derive(Debug, PartialEq, Eq)]
pub enum Match {
    /// `check` matches `invites[i]`, which is live.
    Invite(usize, Request),
    /// No invite of this device's matches: another admin's, or a wrong code. Left alone.
    Ignore,
    /// Delete from the remote: not a request, out of date, or for an invite used or expired
    /// (refused).
    Delete,
}

fn ref_ok(name: &str) -> bool {
    name.strip_prefix(JOIN_PREFIX)
        .and_then(|r| r.strip_suffix("/request"))
        .is_some_and(|id| {
            id.len() == 32
                && id
                    .bytes()
                    .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
        })
}

/// Judge the join request `bytes` at ref `name` against this device's invites for the vault.
/// The check is constant-time.
pub fn match_request(name: &str, bytes: &[u8], invites: &[Invite], now: i64) -> Match {
    let parsed = (|| {
        if !ref_ok(name) {
            return None;
        }
        let wire: Wire = toml::from_str(std::str::from_utf8(bytes).ok()?).ok()?;
        let body: Body = toml::from_str(&wire.body).ok()?;
        let check = data_encoding::HEXLOWER.decode(wire.check.as_bytes()).ok()?;
        let fresh = now.saturating_sub(body.time) <= LIFETIME_SECS
            && body.time.saturating_sub(now) <= SKEW_SECS;
        let bundle = KeyBundle::parse(&body.bundle.to_toml().ok()?).ok()?;
        (body.format == 1 && fresh).then_some((wire.body, check, body.time, bundle))
    })();
    let Some((body, check, time, bundle)) = parsed else {
        return Match::Delete;
    };
    for (i, inv) in invites.iter().enumerate() {
        let Ok(key) = InviteKey::from_hex(&inv.key) else {
            continue;
        };
        let Ok(mac) = key.mac(body.as_bytes()) else {
            continue;
        };
        if mac.verify_slice(&check).is_ok() {
            if !inv.live(now) || time > inv.expires {
                return Match::Delete;
            }
            return Match::Invite(
                i,
                Request {
                    name: name.to_owned(),
                    bundle,
                    time,
                },
            );
        }
    }
    Match::Ignore
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::keybundle::tests::bundle;

    const FP: &str = "SHA256:AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA";

    fn text(code: &InviteCode) -> String {
        invite_text(
            "https://git.example.com/team/vault.git",
            Some("-----BEGIN CERTIFICATE-----\nMIIB\n-----END CERTIFICATE-----\n"),
            FP,
            code,
        )
        .expose_secret()
        .to_owned()
    }

    #[test]
    fn code_is_ten_base32_shown_dashed_and_parses_loosely() {
        let c = InviteCode::generate();
        let shown = c.shown().expose_secret().to_owned();
        assert_eq!(shown.len(), 11);
        assert_eq!(&shown[5..6], "-");
        let again = InviteCode::parse(&shown.to_lowercase()).unwrap();
        assert_eq!(again.key().unwrap().to_hex(), c.key().unwrap().to_hex());
        for bad in ["ABCDE-FGH2", "ABCDE-FGH201", "ABCDE-FGH21", ""] {
            assert!(InviteCode::parse(bad).is_err(), "{bad}");
        }
        assert_ne!(
            InviteCode::generate().key().unwrap().to_hex(),
            c.key().unwrap().to_hex(),
            "random"
        );
    }

    #[test]
    fn invite_text_round_trips_and_refuses_extras() {
        let c = InviteCode::generate();
        let t = text(&c);
        let p = parse_invite_text(&t).unwrap();
        assert_eq!(p.url, "https://git.example.com/team/vault.git");
        assert_eq!(p.admin_fp, FP);
        assert!(p.ca.unwrap().contains("MIIB"));
        assert_eq!(p.code.key().unwrap().to_hex(), c.key().unwrap().to_hex());
        for t in [
            t.replace("v=1", "v=2"),
            format!("{t}&run=ls"),
            format!("{t}&code=AAAAAAAAAA"),
            t.replace("hopkeel://join?", "https://join?"),
            t.replace("SHA256%3A", "MD5%3A"),
            "hopkeel://join?v=1&url=%2Ftmp%2Fx&admin=x&code=AAAAAAAAAA".into(),
        ] {
            assert!(parse_invite_text(&t).is_err(), "{t}");
        }
    }

    #[test]
    fn invite_is_single_use_and_expires() {
        let c = InviteCode::generate();
        let b = bundle("ana");
        let now = 1_000_000;
        let mut inv = Invite::new(EntityId::new(), &c, vec![], now).unwrap();
        let (name, bytes) = join_request(&b, &c, now + 10).unwrap();
        match match_request(&name, &bytes, std::slice::from_ref(&inv), now + 20) {
            Match::Invite(0, r) => {
                assert_eq!((r.bundle, r.name.as_str()), (b.clone(), name.as_str()))
            }
            m => panic!("{m:?}"),
        }
        // Used: refused (and the request is deleted).
        inv.used = true;
        assert_eq!(
            match_request(&name, &bytes, std::slice::from_ref(&inv), now + 20),
            Match::Delete
        );
        // Expired after 7 days.
        inv.used = false;
        let late = now + LIFETIME_SECS;
        assert!(!inv.live(late));
        let (name, bytes) = join_request(&b, &c, late).unwrap();
        assert_eq!(
            match_request(&name, &bytes, std::slice::from_ref(&inv), late),
            Match::Delete
        );
        assert!(inv.live(late - 1));
    }

    #[test]
    fn join_request_never_contains_the_code() {
        let c = InviteCode::generate();
        let (name, bytes) = join_request(&bundle("ana"), &c, 5).unwrap();
        let canon = c.0.expose_secret().to_owned();
        let shown = c.shown().expose_secret().to_owned();
        let hay = format!("{name}\n{}", String::from_utf8(bytes).unwrap());
        for needle in [
            canon.as_str(),
            shown.as_str(),
            &canon.to_lowercase(),
            &c.key().unwrap().to_hex(),
        ] {
            assert!(!hay.contains(needle), "{needle} in the request");
        }
        assert!(ref_ok(&name), "{name}");
    }

    #[test]
    fn wrong_code_request_is_ignored() {
        let right = InviteCode::generate();
        let b = bundle("ana");
        let inv = Invite::new(EntityId::new(), &right, vec![], 100).unwrap();
        let (name, bytes) = join_request(&b, &InviteCode::generate(), 110).unwrap();
        assert_eq!(
            match_request(&name, &bytes, std::slice::from_ref(&inv), 120),
            Match::Ignore
        );
        // A tampered body (another bundle under the right code's check) is ignored too.
        let (_, good) = join_request(&b, &right, 110).unwrap();
        let tampered = String::from_utf8(good)
            .unwrap()
            .replace("ana-laptop", "eve-laptop")
            .into_bytes();
        assert_eq!(
            match_request(&name, &tampered, std::slice::from_ref(&inv), 120),
            Match::Ignore
        );
        // Junk, a bad ref name, or a stale request is deleted.
        assert_eq!(
            match_request(&name, b"junk", std::slice::from_ref(&inv), 120),
            Match::Delete
        );
        assert_eq!(
            match_request(
                "refs/hopkeel/join/x/request",
                &bytes,
                std::slice::from_ref(&inv),
                120
            ),
            Match::Delete
        );
        assert_eq!(
            match_request(
                &name,
                &bytes,
                std::slice::from_ref(&inv),
                110 + LIFETIME_SECS + 1
            ),
            Match::Delete
        );
    }

    #[test]
    fn invitee_pins_admin_fingerprint_from_invite() {
        let v = EntityId::new();
        let fu = |signer: Option<&str>| FirstUse {
            admins: vec![("priya".into(), "laptop".into(), FP.into())],
            me: None,
            anchor_signer: signer.map(str::to_owned),
        };
        let t = pin_trust(v, &fu(Some(FP)), FP).unwrap();
        assert_eq!(t.admins, vec![FP.to_string()]);
        // Listed as an admin but not the anchor's signer, or no signer: stop.
        let other = "SHA256:BBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBB";
        for f in [fu(Some(other)), fu(None)] {
            let e = pin_trust(v, &f, FP).unwrap_err();
            assert_eq!(e.kind(), "Forbidden");
        }
    }
}
