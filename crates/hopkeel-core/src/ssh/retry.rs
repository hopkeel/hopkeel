//! What the quiet retry after a refused sign-in needs to know (owner 2026-11-22): whether a
//! saved credential was refused, which kind, and whether a refresh from the vault changed any
//! credential. Values never leave here: only the kind, and whether two prints are equal.
use secrecy::ExposeSecret;
use sha2::{Digest, Sha256};

use super::auth::{Hop, ResolvedAuth};
use crate::CoreError;

/// A saved vault credential a server can refuse.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SavedCredential {
    Password,
    Key,
    OneTimeCode,
    ProxyPassword,
}

/// A digest of every saved credential a route signs in with. Compared, never shown, logged or
/// sent: no `Debug`, no serialisation.
#[derive(PartialEq, Eq)]
pub struct CredentialPrint([u8; 32]);

/// The print of `hops`' saved credentials (passwords, keys and their passphrases, one-time code
/// secrets, proxy passwords), in hop order.
#[must_use]
pub fn credential_print(hops: &[Hop]) -> CredentialPrint {
    let mut h = Sha256::new();
    // Each field is length-prefixed and tagged, so values can't run into each other.
    let mut put = |tag: u8, b: &[u8]| {
        h.update([tag]);
        h.update((b.len() as u64).to_le_bytes());
        h.update(b);
    };
    for hop in hops {
        put(0, b"hop");
        match &hop.auth {
            ResolvedAuth::Password(p) => put(1, p.expose_secret().as_bytes()),
            ResolvedAuth::Key {
                private_key,
                passphrase,
            } => {
                put(2, private_key.expose_secret().as_bytes());
                if let Some(p) = passphrase {
                    put(3, p.expose_secret().as_bytes());
                }
            }
            _ => put(4, b""),
        }
        if let Some(t) = &hop.totp {
            put(5, t.secret.to_base32().expose_secret().as_bytes());
        }
        if let Some(p) = hop.proxy.as_ref().and_then(|p| p.password.as_ref()) {
            put(6, p.expose_secret().as_bytes());
        }
    }
    CredentialPrint(h.finalize().into())
}

/// Which saved credential each hop of a route signs in with, by label (the route itself moves
/// into the dial): enough to name what a refusal refused.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SavedOn {
    hops: Vec<(String, Option<SavedCredential>)>,
    proxy: bool,
}

/// What `hops` sign in with (see [`SavedOn`]).
#[must_use]
pub fn saved_on(hops: &[Hop]) -> SavedOn {
    SavedOn {
        hops: hops
            .iter()
            .map(|h| {
                let k = match h.auth {
                    ResolvedAuth::Password(_) => Some(SavedCredential::Password),
                    ResolvedAuth::Key { .. } => Some(SavedCredential::Key),
                    _ if h.totp.is_some() => Some(SavedCredential::OneTimeCode),
                    _ => None,
                };
                (h.label.clone(), k)
            })
            .collect(),
        proxy: hops
            .first()
            .and_then(|h| h.proxy.as_ref())
            .is_some_and(|p| p.password.is_some()),
    }
}

impl SavedOn {
    /// The saved credential `e` says was refused, or None: not a refused sign-in (a host-key
    /// mismatch, a timeout, a cancelled prompt…), or nothing saved was used there.
    #[must_use]
    pub fn refused(&self, e: &CoreError) -> Option<SavedCredential> {
        match e {
            CoreError::AuthFailed { hop, .. } => self
                .hops
                .iter()
                .find(|(l, _)| l == hop)
                .and_then(|(_, k)| *k),
            // Our own SOCKS5 words, or the server's HTTP status line (net::proxy).
            CoreError::Proxy(m)
                if self.proxy && (m.contains("authentication failed") || m.contains("407")) =>
            {
                Some(SavedCredential::ProxyPassword)
            }
            _ => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use secrecy::SecretString;

    fn hop(auth: ResolvedAuth) -> Hop {
        Hop {
            label: "web".into(),
            host: "web.example.com".into(),
            port: 22,
            username: "root".into(),
            identity: None,
            auth,
            totp: None,
            proxy: None,
            agent_forward: false,
        }
    }

    fn pw(s: &str) -> ResolvedAuth {
        ResolvedAuth::Password(SecretString::from(s.to_owned()))
    }

    #[test]
    fn print_changes_with_any_saved_value_only() {
        assert!(credential_print(&[hop(pw("a"))]) == credential_print(&[hop(pw("a"))]));
        assert!(credential_print(&[hop(pw("a"))]) != credential_print(&[hop(pw("b"))]));
        assert!(
            credential_print(&[hop(ResolvedAuth::Agent)])
                == credential_print(&[hop(ResolvedAuth::Agent)])
        );
    }

    #[test]
    fn only_a_refused_saved_credential_counts() {
        let refused = |hop: &str| CoreError::AuthFailed {
            hop: hop.into(),
            reason: "server offers: publickey".into(),
        };
        let hops = [hop(pw("a"))];
        assert_eq!(
            saved_on(&hops).refused(&refused("web")),
            Some(SavedCredential::Password)
        );
        assert_eq!(
            saved_on(&[hop(ResolvedAuth::Agent)]).refused(&refused("web")),
            None
        );
        assert_eq!(saved_on(&hops).refused(&refused("other")), None);
        assert_eq!(saved_on(&hops).refused(&CoreError::Timeout), None);
        assert_eq!(saved_on(&hops).refused(&CoreError::HostKeyRejected), None);
    }
}
