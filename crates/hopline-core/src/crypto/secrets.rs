use std::io::{Read, Write};

use age::x25519::{Identity, Recipient};
use secrecy::{ExposeSecret, SecretSlice};
use zeroize::Zeroize;

use crate::{CoreError, Result};

fn crypto(e: impl std::fmt::Display) -> CoreError {
    CoreError::Crypto(e.to_string())
}

/// Encrypt `plain` to every recipient (binary age format).
pub fn seal(plain: &SecretSlice<u8>, recipients: &[Recipient]) -> Result<Vec<u8>> {
    let enc = age::Encryptor::with_recipients(recipients.iter().map(|r| r as _)).map_err(crypto)?;
    let mut out = vec![];
    let mut w = enc.wrap_output(&mut out)?;
    w.write_all(plain.expose_secret())?;
    w.finish()?;
    Ok(out)
}

/// Decrypt a blob made by [`seal`]. Any failure is `CoreError::Crypto` (no detail leaks).
pub fn open(blob: &[u8], identity: &Identity) -> Result<SecretSlice<u8>> {
    let dec = age::Decryptor::new_buffered(blob).map_err(crypto)?;
    let mut r = dec
        .decrypt(std::iter::once(identity as _))
        .map_err(crypto)?;
    // Plaintext is smaller than the ciphertext, so this never reallocates (which would
    // leave an unzeroized copy behind).
    let mut buf = Vec::with_capacity(blob.len());
    if let Err(e) = r.read_to_end(&mut buf) {
        buf.zeroize();
        return Err(e.into());
    }
    Ok(SecretSlice::from(buf))
}
