//! One-time codes: RFC 6238 TOTP over RFC 4226 HOTP, and the key or `otpauth://` link parser.
//!
//! Codes and keys are never logged. The key lives in [`TotpSecret`], zeroized on drop.
use data_encoding::{Encoding, Specification};
use hmac::{Hmac, Mac};
use secrecy::SecretString;
use serde::{Deserialize, Serialize};
use zeroize::{Zeroize, Zeroizing};

use crate::ssh::os_detect::clean;

/// The display label from a link is cut to this.
pub const LABEL_MAX: usize = 64;
/// Keys shorter than this (bits) are refused.
const MIN_KEY_BITS: usize = 80;

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum TotpError {
    #[error("this is a counter-based (HOTP) link; only time-based codes are supported")]
    Hotp,
    #[error("unsupported algorithm; use SHA1, SHA256 or SHA512")]
    UnknownAlgorithm,
    #[error("codes must have 6 or 8 digits")]
    BadDigits,
    #[error("the period must be 15 to 120 seconds")]
    BadPeriod,
    #[error("the key is not valid base32")]
    BadBase32,
    #[error("the key is too short (at least 80 bits, 16 base32 characters)")]
    TooShort,
    #[error("the link has no secret")]
    MissingSecret,
    #[error("not a key or an otpauth://totp/ link")]
    BadLink,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Algorithm {
    #[default]
    Sha1,
    Sha256,
    Sha512,
}

/// Digits, period and algorithm; only valid combinations can be built.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TotpParams {
    algorithm: Algorithm,
    digits: u8,
    period: u32,
}

impl Default for TotpParams {
    fn default() -> Self {
        Self {
            algorithm: Algorithm::Sha1,
            digits: 6,
            period: 30,
        }
    }
}

impl TotpParams {
    pub fn new(algorithm: Algorithm, digits: u8, period: u32) -> Result<Self, TotpError> {
        if !matches!(digits, 6 | 8) {
            return Err(TotpError::BadDigits);
        }
        if !(15..=120).contains(&period) {
            return Err(TotpError::BadPeriod);
        }
        Ok(Self {
            algorithm,
            digits,
            period,
        })
    }
    pub fn algorithm(&self) -> Algorithm {
        self.algorithm
    }
    pub fn digits(&self) -> u8 {
        self.digits
    }
    pub fn period(&self) -> u32 {
        self.period
    }
    /// The time step `unix_time` falls in.
    pub fn step(&self, unix_time: u64) -> u64 {
        unix_time / u64::from(self.period)
    }
}

/// The shared key. No derived `Debug` (RS-10).
pub struct TotpSecret(Zeroizing<Vec<u8>>);

impl std::fmt::Debug for TotpSecret {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("TotpSecret(<redacted>)")
    }
}

impl TotpSecret {
    pub fn new(bytes: Zeroizing<Vec<u8>>) -> Self {
        Self(bytes)
    }

    /// A bare base32 key: any case, spaces, dashes and `=` padding allowed, at least 80 bits.
    pub fn from_base32(text: &str) -> Result<Self, TotpError> {
        // Filtering and ASCII uppercasing never grow the text, so this never reallocates.
        let mut norm = Zeroizing::new(String::with_capacity(text.len()));
        norm.extend(
            text.chars()
                .filter(|c| !matches!(c, ' ' | '-' | '\t'))
                .map(|c| c.to_ascii_uppercase()),
        );
        let bytes = Zeroizing::new(
            base32()
                .decode(norm.trim_end_matches('=').as_bytes())
                .map_err(|_| TotpError::BadBase32)?,
        );
        if bytes.len() * 8 < MIN_KEY_BITS {
            return Err(TotpError::TooShort);
        }
        Ok(Self(bytes))
    }

    /// Canonical form for sealing in the vault: uppercase base32 without padding.
    pub fn to_base32(&self) -> SecretString {
        // The encoder's String moves straight into the SecretString, which zeroizes it on drop.
        SecretString::from(base32().encode(&self.0))
    }
}

/// RFC 4648 base32 without padding, ignoring nonzero trailing bits (some issuers set them).
fn base32() -> Encoding {
    let mut spec = Specification::new();
    spec.symbols.push_str("ABCDEFGHIJKLMNOPQRSTUVWXYZ234567");
    spec.check_trailing_bits = false;
    #[expect(
        clippy::expect_used,
        reason = "a fixed, valid specification; the unit tests build it on every run"
    )]
    spec.encoding().expect("valid base32 specification")
}

/// RFC 4226 HOTP value for `counter`, `digits` long, zero-padded.
fn hotp(secret: &TotpSecret, algorithm: Algorithm, digits: u8, counter: u64) -> String {
    let msg = counter.to_be_bytes();
    #[expect(clippy::expect_used, reason = "HMAC accepts keys of any length")]
    let mac: Vec<u8> = match algorithm {
        Algorithm::Sha1 => {
            let mut m = Hmac::<sha1::Sha1>::new_from_slice(&secret.0).expect("any key length");
            m.update(&msg);
            m.finalize().into_bytes().to_vec()
        }
        Algorithm::Sha256 => {
            let mut m = Hmac::<sha2::Sha256>::new_from_slice(&secret.0).expect("any key length");
            m.update(&msg);
            m.finalize().into_bytes().to_vec()
        }
        Algorithm::Sha512 => {
            let mut m = Hmac::<sha2::Sha512>::new_from_slice(&secret.0).expect("any key length");
            m.update(&msg);
            m.finalize().into_bytes().to_vec()
        }
    };
    let mac = Zeroizing::new(mac);
    // Dynamic truncation: the low nibble of the last byte picks a 4-byte window.
    let off = usize::from(mac[mac.len() - 1] & 0x0f);
    let bin = u32::from_be_bytes([mac[off] & 0x7f, mac[off + 1], mac[off + 2], mac[off + 3]]);
    let n = bin % 10u32.pow(u32::from(digits));
    format!("{n:0width$}", width = usize::from(digits))
}

/// The code for `unix_time`.
pub fn code_at(secret: &TotpSecret, params: &TotpParams, unix_time: u64) -> String {
    hotp(
        secret,
        params.algorithm,
        params.digits,
        params.step(unix_time),
    )
}

/// Seconds until the code for `unix_time` changes, 1 to `period`.
pub fn remaining(params: &TotpParams, unix_time: u64) -> u32 {
    let p = u64::from(params.period);
    // < period, so it fits.
    (p - unix_time % p) as u32
}

fn ct_eq(a: &[u8], b: &[u8]) -> bool {
    a.len() == b.len() && a.iter().zip(b).fold(0u8, |acc, (x, y)| acc | (x ^ y)) == 0
}

/// The step `code` matches within ±`window` steps of `unix_time`, never one at or before
/// `last_used_step` (replay). Every candidate is computed and compared in constant time.
pub fn verify(
    secret: &TotpSecret,
    params: &TotpParams,
    code: &str,
    unix_time: u64,
    window: u8,
    last_used_step: Option<u64>,
) -> Option<u64> {
    let now = params.step(unix_time);
    let w = u64::from(window);
    let mut found = None;
    for step in now.saturating_sub(w)..=now.saturating_add(w) {
        let ok = ct_eq(
            hotp(secret, params.algorithm, params.digits, step).as_bytes(),
            code.as_bytes(),
        );
        if ok && last_used_step.is_none_or(|l| step > l) && found.is_none() {
            found = Some(step);
        }
    }
    found
}

/// What the user pasted, parsed.
#[derive(Debug)]
pub struct Parsed {
    pub secret: TotpSecret,
    pub params: TotpParams,
    /// From the link's label or issuer: sanitised, at most [`LABEL_MAX`] chars. Display only.
    pub label: Option<String>,
}

/// A bare base32 key (default parameters) or an `otpauth://totp/<label>?secret=…` link.
pub fn parse(input: &str) -> Result<Parsed, TotpError> {
    let input = input.trim();
    let Some((scheme, rest)) = input.split_once("://") else {
        return Ok(Parsed {
            secret: TotpSecret::from_base32(input)?,
            params: TotpParams::default(),
            label: None,
        });
    };
    if !scheme.eq_ignore_ascii_case("otpauth") {
        return Err(TotpError::BadLink);
    }
    let (kind, rest) = rest.split_once('/').ok_or(TotpError::BadLink)?;
    if kind.eq_ignore_ascii_case("hotp") {
        return Err(TotpError::Hotp);
    }
    if !kind.eq_ignore_ascii_case("totp") {
        return Err(TotpError::BadLink);
    }
    let (label, query) = rest.split_once('?').unwrap_or((rest, ""));
    let (mut secret, mut issuer) = (None, None);
    let (mut algorithm, mut digits, mut period) = (Algorithm::Sha1, 6u8, 30u32);
    for pair in query.split('&').filter(|p| !p.is_empty()) {
        let (k, v) = pair.split_once('=').unwrap_or((pair, ""));
        match k.to_ascii_lowercase().as_str() {
            "secret" => secret = Some(Zeroizing::new(percent_decode(v))),
            "issuer" => issuer = Some(percent_decode(v)),
            "digits" => digits = v.parse().map_err(|_| TotpError::BadDigits)?,
            "period" => period = v.parse().map_err(|_| TotpError::BadPeriod)?,
            "algorithm" => {
                algorithm = match v.to_ascii_uppercase().as_str() {
                    "SHA1" => Algorithm::Sha1,
                    "SHA256" => Algorithm::Sha256,
                    "SHA512" => Algorithm::Sha512,
                    _ => return Err(TotpError::UnknownAlgorithm),
                }
            }
            _ => {}
        }
    }
    let params = TotpParams::new(algorithm, digits, period)?;
    let secret = TotpSecret::from_base32(secret.as_deref().ok_or(TotpError::MissingSecret)?)?;
    let label = [percent_decode(label), issuer.unwrap_or_default()]
        .iter()
        .map(|s| clean(s, LABEL_MAX))
        .find(|s| !s.is_empty());
    Ok(Parsed {
        secret,
        params,
        label,
    })
}

/// `%XX` and `+` decoding; invalid escapes are kept as typed, invalid UTF-8 is replaced.
fn percent_decode(s: &str) -> String {
    let b = s.as_bytes();
    // Decoding never grows the text, so this never reallocates; it may hold the key.
    let mut out = Zeroizing::new(Vec::with_capacity(b.len()));
    let mut i = 0;
    while i < b.len() {
        let hex = |c: u8| (c as char).to_digit(16);
        match b[i] {
            b'%' if i + 2 < b.len() => match (hex(b[i + 1]), hex(b[i + 2])) {
                (Some(h), Some(l)) => {
                    out.push((h * 16 + l) as u8);
                    i += 3;
                    continue;
                }
                _ => out.push(b'%'),
            },
            b'+' => out.push(b' '),
            c => out.push(c),
        }
        i += 1;
    }
    match String::from_utf8(std::mem::take(&mut *out)) {
        Ok(s) => s,
        Err(e) => {
            let mut v = e.into_bytes();
            let s = String::from_utf8_lossy(&v).into_owned();
            v.zeroize();
            s
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn secret(s: &str) -> TotpSecret {
        TotpSecret::new(Zeroizing::new(s.as_bytes().to_vec()))
    }

    #[test]
    fn rfc4226_appendix_d() {
        let k = secret("12345678901234567890");
        let want = [
            "755224", "287082", "359152", "969429", "338314", "254676", "287922", "162583",
            "399871", "520489",
        ];
        for (c, w) in want.iter().enumerate() {
            assert_eq!(hotp(&k, Algorithm::Sha1, 6, c as u64), *w, "count {c}");
        }
    }

    #[test]
    fn rfc6238_appendix_b() {
        let seeds = [
            (Algorithm::Sha1, "12345678901234567890"),
            (Algorithm::Sha256, "12345678901234567890123456789012"),
            (
                Algorithm::Sha512,
                "1234567890123456789012345678901234567890123456789012345678901234",
            ),
        ];
        let table: [(u64, [&str; 3]); 6] = [
            (59, ["94287082", "46119246", "90693936"]),
            (1111111109, ["07081804", "68084774", "25091201"]),
            (1111111111, ["14050471", "67062674", "99943326"]),
            (1234567890, ["89005924", "91819424", "93441116"]),
            (2000000000, ["69279037", "90698825", "38618901"]),
            (20000000000, ["65353130", "77737706", "47863826"]),
        ];
        for (t, codes) in table {
            for ((alg, seed), want) in seeds.iter().zip(codes) {
                let p = TotpParams::new(*alg, 8, 30).unwrap();
                assert_eq!(code_at(&secret(seed), &p, t), want, "{alg:?} at {t}");
            }
        }
    }

    #[test]
    fn remaining_counts_down_within_the_period() {
        let p = TotpParams::default();
        assert_eq!(remaining(&p, 0), 30);
        assert_eq!(remaining(&p, 29), 1);
        assert_eq!(remaining(&p, 30), 30);
        assert_eq!(
            remaining(&TotpParams::new(Algorithm::Sha1, 6, 60).unwrap(), 75),
            45
        );
    }

    #[test]
    fn params_validated() {
        assert_eq!(
            TotpParams::new(Algorithm::Sha1, 7, 30),
            Err(TotpError::BadDigits)
        );
        assert_eq!(
            TotpParams::new(Algorithm::Sha1, 6, 14),
            Err(TotpError::BadPeriod)
        );
        assert_eq!(
            TotpParams::new(Algorithm::Sha1, 6, 121),
            Err(TotpError::BadPeriod)
        );
        assert!(TotpParams::new(Algorithm::Sha512, 8, 120).is_ok());
        assert!(TotpParams::new(Algorithm::Sha256, 6, 15).is_ok());
    }

    // "12345678901234567890" in base32.
    const B32: &str = "GEZDGNBVGY3TQOJQGEZDGNBVGY3TQOJQ";

    #[test]
    fn bare_key_accepts_case_spaces_dashes_and_padding() {
        let want = code_at(&secret("12345678901234567890"), &TotpParams::default(), 59);
        for input in [
            B32.to_string(),
            B32.to_lowercase(),
            "gezd gnbv gy3t qojq gezd-gnbv-gy3t-qojq".to_string(),
            format!("  {B32}====  "),
        ] {
            let p = parse(&input).unwrap();
            assert_eq!(p.params, TotpParams::default());
            assert_eq!(p.label, None);
            assert_eq!(code_at(&p.secret, &p.params, 59), want, "{input}");
        }
    }

    #[test]
    fn bare_key_rejects_bad_base32_and_short_keys() {
        assert_eq!(parse("GEZDGNBVGY3TQOJ1").unwrap_err(), TotpError::BadBase32);
        assert_eq!(
            parse("not base32 at all!").unwrap_err(),
            TotpError::BadBase32
        );
        // 15 characters = 75 bits.
        assert_eq!(parse("GEZDGNBVGY3TQOJ").unwrap_err(), TotpError::TooShort);
        assert_eq!(parse("").unwrap_err(), TotpError::TooShort);
        assert!(parse("GEZDGNBVGY3TQOJQ").is_ok(), "16 characters = 80 bits");
    }

    #[test]
    fn otpauth_link_parses_parameters_and_label() {
        let p = parse(&format!(
            "otpauth://totp/Example%20Co:alice%40example.com?secret={B32}&issuer=Example+Co&digits=8&period=60&algorithm=sha256"
        ))
        .unwrap();
        assert_eq!(p.params, TotpParams::new(Algorithm::Sha256, 8, 60).unwrap());
        assert_eq!(p.label.as_deref(), Some("Example Co:alice@example.com"));
        let p = parse(&format!("OTPAUTH://TOTP/?secret={B32}&issuer=Acme")).unwrap();
        assert_eq!(p.params, TotpParams::default());
        assert_eq!(p.label.as_deref(), Some("Acme"));
    }

    #[test]
    fn otpauth_label_is_capped_and_sanitised() {
        let long = "x".repeat(100);
        let p = parse(&format!("otpauth://totp/a%E2%80%AEb%0A{long}?secret={B32}")).unwrap();
        let l = p.label.unwrap();
        assert_eq!(l.chars().count(), LABEL_MAX);
        assert!(l.starts_with("abx"), "{l}");
    }

    #[test]
    fn otpauth_link_rejections_are_typed() {
        let cases = [
            (
                format!("otpauth://hotp/x?secret={B32}&counter=1"),
                TotpError::Hotp,
            ),
            (
                format!("otpauth://totp/x?secret={B32}&algorithm=MD5"),
                TotpError::UnknownAlgorithm,
            ),
            (
                format!("otpauth://totp/x?secret={B32}&digits=7"),
                TotpError::BadDigits,
            ),
            (
                format!("otpauth://totp/x?secret={B32}&digits=six"),
                TotpError::BadDigits,
            ),
            (
                format!("otpauth://totp/x?secret={B32}&period=10"),
                TotpError::BadPeriod,
            ),
            (
                format!("otpauth://totp/x?secret={B32}&period=600"),
                TotpError::BadPeriod,
            ),
            (
                "otpauth://totp/x?secret=GEZD0NBV1Y3TQOJQ".into(),
                TotpError::BadBase32,
            ),
            ("otpauth://totp/x?issuer=a".into(), TotpError::MissingSecret),
            (format!("https://totp/x?secret={B32}"), TotpError::BadLink),
            (
                format!("otpauth://steam/x?secret={B32}"),
                TotpError::BadLink,
            ),
            ("otpauth://totp".into(), TotpError::BadLink),
        ];
        for (input, want) in cases {
            assert_eq!(parse(&input).unwrap_err(), want, "{input}");
        }
    }

    #[test]
    fn errors_never_echo_the_key() {
        for input in [
            format!("{B32}!"),
            format!("otpauth://totp/x?secret={B32}&digits=9"),
        ] {
            let e = parse(&input).unwrap_err().to_string();
            assert!(!e.contains("GEZD"), "{e}");
        }
    }

    #[test]
    fn base32_roundtrip_is_canonical() {
        use secrecy::ExposeSecret;
        let p = parse("gezd gnbv gy3t qojq gezd gnbv gy3t qojq").unwrap();
        assert_eq!(p.secret.to_base32().expose_secret(), B32);
        assert_eq!(format!("{:?}", p.secret), "TotpSecret(<redacted>)");
    }

    #[test]
    fn verify_accepts_the_window_and_refuses_replay() {
        let k = secret("12345678901234567890");
        let p = TotpParams::default();
        let t = 1_111_111_111;
        let step = p.step(t);
        let code = |dt: i64| code_at(&k, &p, (t as i64 + dt) as u64);
        assert_eq!(verify(&k, &p, &code(0), t, 1, None), Some(step));
        assert_eq!(verify(&k, &p, &code(-30), t, 1, None), Some(step - 1));
        assert_eq!(verify(&k, &p, &code(30), t, 1, None), Some(step + 1));
        assert_eq!(
            verify(&k, &p, &code(60), t, 1, None),
            None,
            "outside the window"
        );
        assert_eq!(
            verify(&k, &p, &code(30), t, 0, None),
            None,
            "window 0 is now only"
        );
        assert_eq!(
            verify(&k, &p, &code(0), t, 1, Some(step)),
            None,
            "replayed step"
        );
        assert_eq!(verify(&k, &p, &code(-30), t, 1, Some(step - 1)), None);
        assert_eq!(verify(&k, &p, &code(30), t, 1, Some(step)), Some(step + 1));
        assert_eq!(verify(&k, &p, "12345", t, 1, None), None, "wrong length");
        assert_eq!(verify(&k, &p, "", t, 1, None), None);
    }

    #[test]
    fn percent_decoding() {
        assert_eq!(percent_decode("a%20b+c%3d"), "a b c=");
        assert_eq!(percent_decode("100%"), "100%");
        assert_eq!(percent_decode("%zz%4"), "%zz%4");
        assert_eq!(percent_decode("a%FFb"), "a\u{FFFD}b");
    }
}
