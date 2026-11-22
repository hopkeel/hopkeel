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
    // Plaintext is smaller than the ciphertext, so reading never reallocates.
    let mut buf = Vec::with_capacity(blob.len());
    let res = r.read_to_end(&mut buf);
    // Exact-size copy: converting `buf` directly could shrink it by realloc and leave the
    // plaintext in freed memory.
    let out = res.map(|n| SecretSlice::from(buf[..n].to_vec()));
    buf.zeroize();
    Ok(out?)
}

/// Whether two sealed blobs hold the same value, as `identity` opens them (a re-seal: only who
/// reads it moved). False when either is absent, there is no identity, or either won't open:
/// what can't be compared counts as a change.
pub fn same_value(identity: Option<&Identity>, a: Option<&[u8]>, b: Option<&[u8]>) -> bool {
    let (Some(a), Some(b), Some(id)) = (a, b, identity) else {
        return false;
    };
    match (open(a, id), open(b, id)) {
        (Ok(x), Ok(y)) => x.expose_secret() == y.expose_secret(),
        _ => false,
    }
}
