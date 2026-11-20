//! Two-step unlock (Task 32): `unlock-totp.age` in the key directory holds the one-time-code key, its parameters,
//! the last accepted step and when it was set up, sealed to this device's age identity. Present = on, missing = off;
//! a file that cannot be read or decrypted is `UnlockCodeDamaged` and never unlocks (the recovery key does).
//!
//! Plaintext (UTF-8 lines): `HLU1`, base32 key, algorithm, digits, period, last used step (empty = none), set-up
//! unix time.
//!
//! Honest limit: the key is sealed with the device key, so it stops someone who only knows the passphrase, not
//! someone who also copies this directory.
use std::fmt::Write as _;
use std::fs;
use std::path::Path;

use secrecy::{ExposeSecret, SecretSlice, SecretString};
use ssh_key::rand_core::{OsRng, RngCore};
use zeroize::Zeroizing;

use super::keystore::{refuse_symlink, remove_leftovers, replace};
use super::{secrets, KeyStore};
use crate::totp::{self, Algorithm, TotpParams, TotpSecret};
use crate::{CoreError, Result};

pub const UNLOCK_CODE_FILE: &str = "unlock-totp.age";
const MAGIC: &str = "HLU1";
/// Steps either side of now that are accepted (clock drift).
const WINDOW: u8 = 1;
const KEY_BYTES: usize = 20;
const ISSUER: &str = "Hopkeel";

/// The two-step unlock key and its state. No derived `Debug` (RS-10).
pub struct UnlockCode {
    secret: TotpSecret,
    params: TotpParams,
    last_used_step: Option<u64>,
    set_up_at: u64,
}

impl std::fmt::Debug for UnlockCode {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("UnlockCode(<redacted>)")
    }
}

/// A QR code's modules, row-major, `true` = dark. No quiet zone. The modules encode the setup key: no derived
/// `Debug` (RS-10).
pub struct QrMatrix {
    pub width: usize,
    pub version: u8,
    pub dark: Vec<bool>,
}

/// Encode `data` as a QR code (error correction M).
pub fn qr_matrix(data: &[u8]) -> Result<QrMatrix> {
    let q = qrcode::QrCode::new(data).map_err(|e| CoreError::Internal(format!("qr code: {e}")))?;
    let version = match q.version() {
        qrcode::Version::Normal(v) | qrcode::Version::Micro(v) => u8::try_from(v).unwrap_or(0),
    };
    Ok(QrMatrix {
        width: q.width(),
        version,
        dark: q
            .into_colors()
            .into_iter()
            .map(|c| c == qrcode::Color::Dark)
            .collect(),
    })
}

fn damaged() -> CoreError {
    CoreError::UnlockCodeDamaged
}

/// RFC 3986 unreserved characters kept, everything else `%XX` (UTF-8 bytes).
fn percent_encode(s: &str) -> String {
    let mut out = String::with_capacity(s.len() * 3);
    for b in s.bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'.' | b'_' | b'~') {
            out.push(char::from(b));
        } else {
            let _ = write!(out, "%{b:02X}");
        }
    }
    out
}

impl std::fmt::Debug for QrMatrix {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("QrMatrix")
            .field("width", &self.width)
            .field("version", &self.version)
            .finish_non_exhaustive()
    }
}

impl UnlockCode {
    /// A fresh 160-bit key from the OS RNG, SHA-1 / 6 digits / 30 s (what every authenticator app supports).
    pub fn generate(set_up_at: u64) -> Self {
        let mut key = Zeroizing::new(vec![0u8; KEY_BYTES]);
        OsRng.fill_bytes(&mut key);
        Self {
            secret: TotpSecret::new(key),
            params: TotpParams::default(),
            last_used_step: None,
            set_up_at,
        }
    }

    /// The key as uppercase base32, for typing into an app.
    pub fn secret_base32(&self) -> SecretString {
        self.secret.to_base32()
    }

    /// `otpauth://totp/Hopkeel:<device>?secret=…&issuer=Hopkeel`, for the scan code. The key always has the
    /// defaults every app assumes (SHA1, 6 digits, 30 s), so they are left out: a shorter link is a smaller code.
    pub fn uri(&self, device_name: &str) -> SecretString {
        let key = self.secret_base32();
        let mut s = String::with_capacity(80 + device_name.len() * 3);
        let _ = write!(
            s,
            "otpauth://totp/{ISSUER}:{}?secret={}&issuer={ISSUER}",
            percent_encode(device_name),
            key.expose_secret(),
        );
        SecretString::from(s)
    }

    pub fn set_up_at(&self) -> u64 {
        self.set_up_at
    }

    /// Whether `code` is valid at `unix_time` (±1 step, constant-time compare). A match records its step, so that
    /// code and every earlier one are refused from then on (replay). The caller persists with `save`.
    pub fn accept(&mut self, code: &str, unix_time: u64) -> bool {
        match totp::verify(
            &self.secret,
            &self.params,
            code,
            unix_time,
            WINDOW,
            self.last_used_step,
        ) {
            Some(step) => {
                self.last_used_step = Some(step);
                true
            }
            None => false,
        }
    }

    /// Whether two-step is on: `dir/unlock-totp.age` exists. Only "not found" is off; a symlink (even a dangling
    /// one) or any other error is an error, so a fault never reads as off.
    pub fn is_on(dir: &Path) -> Result<bool> {
        let p = dir.join(UNLOCK_CODE_FILE);
        refuse_symlink(&p)?;
        match p.symlink_metadata() {
            Ok(_) => Ok(true),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(false),
            Err(e) => Err(e.into()),
        }
    }

    /// Decrypt with the device identity. Any read, decrypt or format failure is `UnlockCodeDamaged`.
    pub fn load(dir: &Path, keys: &KeyStore) -> Result<Self> {
        let p = dir.join(UNLOCK_CODE_FILE);
        refuse_symlink(&p)?;
        let blob = fs::read(&p).map_err(|_| damaged())?;
        let plain = secrets::open(&blob, keys.device_identity()).map_err(|_| damaged())?;
        let text = std::str::from_utf8(plain.expose_secret()).map_err(|_| damaged())?;
        let f: Vec<&str> = text.split('\n').collect();
        let [magic, key, alg, digits, period, last, at, ""] = f[..] else {
            return Err(damaged());
        };
        if magic != MAGIC {
            return Err(damaged());
        }
        let algorithm = match alg {
            "sha1" => Algorithm::Sha1,
            "sha256" => Algorithm::Sha256,
            "sha512" => Algorithm::Sha512,
            _ => return Err(damaged()),
        };
        let params = TotpParams::new(
            algorithm,
            digits.parse().map_err(|_| damaged())?,
            period.parse().map_err(|_| damaged())?,
        )
        .map_err(|_| damaged())?;
        let last_used_step = match last {
            "" => None,
            n => Some(n.parse().map_err(|_| damaged())?),
        };
        Ok(Self {
            secret: TotpSecret::from_base32(key).map_err(|_| damaged())?,
            params,
            last_used_step,
            set_up_at: at.parse().map_err(|_| damaged())?,
        })
    }

    /// Seal to the device recipient and replace `dir/unlock-totp.age` atomically (0600 temp, fsync, rename). The
    /// caller holds the key-file lock.
    pub fn save(&self, dir: &Path, keys: &KeyStore) -> Result<()> {
        refuse_symlink(dir)?;
        refuse_symlink(&dir.join(UNLOCK_CODE_FILE))?;
        let alg = match self.params.algorithm() {
            Algorithm::Sha1 => "sha1",
            Algorithm::Sha256 => "sha256",
            Algorithm::Sha512 => "sha512",
        };
        let key = self.secret_base32();
        // Sized up front so the buffer holding the key never reallocates.
        let mut text = Zeroizing::new(String::with_capacity(160));
        let _ = write!(
            text,
            "{MAGIC}\n{}\n{alg}\n{}\n{}\n{}\n{}\n",
            key.expose_secret(),
            self.params.digits(),
            self.params.period(),
            self.last_used_step
                .map(|s| s.to_string())
                .unwrap_or_default(),
            self.set_up_at
        );
        let sealed = secrets::seal(
            &SecretSlice::from(text.as_bytes().to_vec()),
            &[keys.device_recipient()],
        )?;
        remove_leftovers(dir)?;
        Ok(replace(dir, UNLOCK_CODE_FILE, &sealed, |a, b| {
            fs::rename(a, b)
        })?)
    }

    /// Turn two-step off. Missing already is fine; a symlink is refused.
    pub fn remove(dir: &Path) -> Result<()> {
        let p = dir.join(UNLOCK_CODE_FILE);
        refuse_symlink(&p)?;
        match fs::remove_file(&p) {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(e.into()),
            _ => Ok(()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn percent_encoding_keeps_unreserved_only() {
        assert_eq!(percent_encode("a-Z_9.~"), "a-Z_9.~");
        assert_eq!(percent_encode("a b:é"), "a%20b%3A%C3%A9");
    }
}
