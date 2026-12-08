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
    opened(blob, identity)?.ok_or_else(|| crypto(age::DecryptError::NoMatchingKeys))
}

/// [`open`], but `None` when the blob isn't sealed to `identity`.
pub(crate) fn opened(blob: &[u8], identity: &Identity) -> Result<Option<SecretSlice<u8>>> {
    let dec = age::Decryptor::new_buffered(blob).map_err(crypto)?;
    let mut r = match dec.decrypt(std::iter::once(identity as _)) {
        Ok(r) => r,
        Err(age::DecryptError::NoMatchingKeys) => return Ok(None),
        Err(e) => return Err(crypto(e)),
    };
    // Plaintext is smaller than the ciphertext, so reading never reallocates.
    let mut buf = Vec::with_capacity(blob.len());
    let res = r.read_to_end(&mut buf);
    // Exact-size copy: converting `buf` directly could shrink it by realloc and leave the
    // plaintext in freed memory.
    let out = res.map(|n| SecretSlice::from(buf[..n].to_vec()));
    buf.zeroize();
    Ok(Some(out?))
}
