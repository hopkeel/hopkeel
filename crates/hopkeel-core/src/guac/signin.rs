//! What the single sign-on window may load, and when it has come back (M3b-R9 parts 3–5).
//!
//! The app's sign-in window asks [`ReturnWatch::check`] about every navigation before it
//! happens, and only acts on the answer: this module holds every rule, so they are tested
//! here rather than through a webview.
//!
//! - Only `https:` is loaded (plus `about:blank`/`about:srcdoc`, which load nothing). Anything
//!   else is cancelled without ending the sign-in: an identity provider's page may hold frames
//!   or probe addresses the window simply refuses, and the window can't tell a frame from the
//!   page. The last address refused off https (plain http, another app; not scripts or the
//!   page's own data) is kept as `scheme://host` ([`ReturnWatch::last_blocked`]), so a sign-in
//!   that then never comes back can say where it tried to go.
//! - The return is matched on the parsed address, never by prefix: OpenID comes back to the
//!   `redirect_uri` (scheme, host, port, path) with `id_token` or `error` in the fragment; SAML
//!   comes back to the server root with a non-empty `state` in the query, after the identity
//!   provider's POST to the server's `api/ext/saml/callback`, the one other server address the
//!   window may load.
//! - Any other address on the server's origin is cancelled and ends the sign-in: the server's
//!   own page never loads.
//! - The first return wins. After it, everything is cancelled.
use secrecy::SecretString;
use url::Url;

use super::SsoRedirect;
use crate::{CoreError, Result};

/// What to do with one navigation of the sign-in window.
#[derive(Debug)]
#[must_use]
pub enum Nav {
    /// Load it.
    Allow,
    /// Don't load it; the sign-in goes on.
    Block,
    /// Don't load it; the sign-in has ended with this.
    Finish(Finish),
}

/// How a single sign-on ended in the window.
#[derive(Debug)]
pub enum Finish {
    /// The identity provider came back with this answer for the server: exchange it once,
    /// with [`super::Server::exchange_id_token`] (`id_token`) or
    /// [`super::Server::exchange_state`] (`state`).
    Answer {
        /// The form field: `id_token` or `state`.
        field: String,
        /// The answer. Secret: never shown, logged or kept.
        value: SecretString,
    },
    /// The identity provider said no; its own words if it gave any (cleaned, short).
    Refused(Option<String>),
    /// It came back without an answer, or somewhere it shouldn't have.
    NotAccepted,
}

#[derive(Debug)]
enum Mode {
    /// OpenID: the `id_token` comes back to `back` in the fragment.
    OpenId { back: Url },
    /// SAML: the server's callback, then the server root with `?state=`.
    Saml { callback: Url },
}

/// Watches one sign-in window's navigations for its return. One per window.
#[derive(Debug)]
pub struct ReturnWatch {
    mode: Mode,
    field: String,
    server: Url,
    done: bool,
    /// The last address refused off https, as `scheme://host` (never a path or query).
    blocked: Option<String>,
}

impl ReturnWatch {
    /// A watch for the sign-in `sso` the server at `server_url` asked for, answering `field`.
    ///
    /// Errors: `Guac` when the address can't be checked: an OpenID sign-in (`id_token`) with no
    /// return address, or a server address that doesn't parse. Core already refused bad
    /// addresses when it read `expected`; this is the same check, kept where it is used.
    pub fn new(field: &str, sso: &SsoRedirect, server_url: &str) -> Result<Self> {
        let refuse =
            || CoreError::Guac("asked for single sign-on at an address Hopkeel won't open".into());
        let server = Url::parse(server_url).map_err(|_| refuse())?;
        let mode = match field {
            "id_token" => {
                let back = sso.return_to.as_deref().ok_or_else(refuse)?;
                let back = Url::parse(back).map_err(|_| refuse())?;
                if back.origin() != server.origin() {
                    return Err(refuse());
                }
                Mode::OpenId { back }
            }
            "state" => Mode::Saml {
                callback: server.join("api/ext/saml/callback").map_err(|_| refuse())?,
            },
            _ => return Err(refuse()),
        };
        Ok(ReturnWatch {
            mode,
            field: field.to_string(),
            server,
            done: false,
            blocked: None,
        })
    }

    /// The last address the window refused because it isn't https (plain http, another app),
    /// as `scheme://host`, for the words of a sign-in that then never came back.
    #[must_use]
    pub fn last_blocked(&self) -> Option<&str> {
        self.blocked.as_deref()
    }

    /// The decision for one navigation to `url`, before it loads.
    pub fn check(&mut self, url: &Url) -> Nav {
        if self.done {
            return Nav::Block;
        }
        match url.scheme() {
            "https" => {}
            "about" if matches!(url.path(), "blank" | "srcdoc") => return Nav::Allow,
            // Stays in the page (a script, the page's own data): refused, the sign-in goes on.
            "about" | "javascript" | "data" | "blob" => return Nav::Block,
            // Plain http, or another app: refused, and the sign-in goes on (a frame may probe
            // such an address, and the window can't tell a frame from the page). Its scheme
            // and host are kept, never its path or query, to name it if the sign-in stalls.
            scheme => {
                let host = url.host_str().unwrap_or_default();
                self.blocked = Some(format!("{scheme}://{host}"));
                return Nav::Block;
            }
        }
        // The OpenID return is on the server's origin (checked in `new`): any other origin is
        // the identity provider's business.
        if url.origin() != self.server.origin() {
            return Nav::Allow;
        }
        let end = match &self.mode {
            Mode::OpenId { back } if same_address(url, back) => openid_return(url),
            Mode::Saml { callback } if same_address(url, callback) => return Nav::Allow,
            Mode::Saml { .. } if same_address(url, &self.server) => saml_return(url),
            _ => Finish::NotAccepted,
        };
        self.done = true;
        if let Finish::Answer { value, .. } = end {
            return Nav::Finish(Finish::Answer {
                field: self.field.clone(),
                value,
            });
        }
        Nav::Finish(end)
    }
}

/// Scheme, host, port and path equal: the parts an identity provider can't vary. The query and
/// fragment carry the answer.
fn same_address(a: &Url, b: &Url) -> bool {
    a.scheme() == b.scheme()
        && a.host() == b.host()
        && a.port_or_known_default() == b.port_or_known_default()
        && a.path() == b.path()
}

/// Every value of `key` in an `a=1&b=2` string, decoded (`+` and `%XX`). For the refusal's
/// words only: answers go through [`single`].
fn values(pairs: &str, key: &str) -> Vec<String> {
    url::form_urlencoded::parse(pairs.as_bytes())
        .filter(|(k, _)| k == key)
        .map(|(_, v)| v.into_owned())
        .collect()
}

/// The one non-empty value of `key`, or `None` if it is missing, empty or given twice. Only
/// that value is decoded, into a wiped buffer (review M5); the others are only counted.
fn single(pairs: &str, key: &str) -> Option<SecretString> {
    let mut found = None;
    let mut count = 0;
    for pair in pairs.split('&').filter(|p| !p.is_empty()) {
        let (k, v) = pair.split_once('=').unwrap_or((pair, ""));
        // Keys are not secret.
        if url::form_urlencoded::parse(format!("{k}=").as_bytes()).any(|(k, _)| k == key) {
            count += 1;
            found = Some(v);
        }
    }
    match (count, found) {
        (1, Some(raw)) if !raw.is_empty() => decode_secret(raw),
        _ => None,
    }
}

/// `raw`, form-decoded (`+` and `%XX`; a `%` not followed by two hex digits stays as it is), as
/// a secret. Decoded into a buffer that is wiped; `None` if the result isn't UTF-8.
fn decode_secret(raw: &str) -> Option<SecretString> {
    fn hex(c: u8) -> Option<u8> {
        char::from(c)
            .to_digit(16)
            .and_then(|d| u8::try_from(d).ok())
    }
    let b = raw.as_bytes();
    let mut out = zeroize::Zeroizing::new(Vec::with_capacity(b.len()));
    let mut i = 0;
    while i < b.len() {
        match b[i] {
            b'+' => out.push(b' '),
            b'%' => match (
                b.get(i + 1).copied().and_then(hex),
                b.get(i + 2).copied().and_then(hex),
            ) {
                (Some(h), Some(l)) => {
                    out.push(h * 16 + l);
                    i += 2;
                }
                _ => out.push(b'%'),
            },
            c => out.push(c),
        }
        i += 1;
    }
    let text = std::str::from_utf8(&out).ok()?;
    Some(SecretString::from(text.to_string()))
}

/// An identity provider's refusal, in its own words if it gave any.
fn refusal(pairs: &str) -> Option<Finish> {
    if values(pairs, "error").is_empty() {
        return None;
    }
    let said = values(pairs, "error_description")
        .into_iter()
        .chain(values(pairs, "error"))
        .map(|s| super::wire::clean(&s))
        .find(|s| !s.trim().is_empty());
    Some(Finish::Refused(said))
}

fn openid_return(url: &Url) -> Finish {
    let fragment = url.fragment().unwrap_or_default();
    if let Some(r) = refusal(fragment).or_else(|| refusal(url.query().unwrap_or_default())) {
        return r;
    }
    match single(fragment, "id_token") {
        Some(value) => Finish::Answer {
            field: String::new(),
            value,
        },
        None => Finish::NotAccepted,
    }
}

fn saml_return(url: &Url) -> Finish {
    match single(url.query().unwrap_or_default(), "state") {
        Some(value) => Finish::Answer {
            field: String::new(),
            value,
        },
        None => Finish::NotAccepted,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_answer_is_decoded_like_a_form_and_only_the_one_kept() {
        // Review M5: one value is decoded, into a wiped buffer, and handed over as a secret.
        use secrecy::ExposeSecret;
        for (raw, want) in [
            ("abc", Some("abc")),
            ("a+b", Some("a b")),
            ("a%2Bb%3D%3D", Some("a+b==")),
            ("%C3%A9", Some("é")),
            ("50%", Some("50%")),
            ("%zz", Some("%zz")),
            ("%4", Some("%4")),
        ] {
            let got = decode_secret(raw);
            assert_eq!(
                got.as_ref()
                    .map(|s| s.expose_secret().to_string())
                    .as_deref(),
                want,
                "{raw}"
            );
        }
        // Not UTF-8 once decoded: refused rather than guessed at.
        assert!(decode_secret("%FF%FE").is_none());
    }
    use secrecy::ExposeSecret;

    const SERVER: &str = "https://rdp.example.com/";

    fn openid(return_to: &str) -> ReturnWatch {
        ReturnWatch::new(
            "id_token",
            &SsoRedirect {
                url: "https://login.idp.example/authorize?nonce=n".into(),
                idp_host: "login.idp.example".into(),
                return_to: Some(return_to.into()),
            },
            SERVER,
        )
        .unwrap()
    }

    fn saml() -> ReturnWatch {
        ReturnWatch::new(
            "state",
            &SsoRedirect {
                url: "https://login.idp.example/saml?SAMLRequest=x".into(),
                idp_host: "login.idp.example".into(),
                return_to: None,
            },
            SERVER,
        )
        .unwrap()
    }

    fn check(w: &mut ReturnWatch, url: &str) -> Nav {
        w.check(&Url::parse(url).unwrap())
    }

    fn answer(n: Nav) -> (String, String) {
        match n {
            Nav::Finish(Finish::Answer { field, value }) => {
                (field, value.expose_secret().to_string())
            }
            other => panic!("expected an answer, got {other:?}"),
        }
    }

    #[test]
    fn the_identity_provider_and_its_redirects_load() {
        let mut w = openid(SERVER);
        for url in [
            "https://login.idp.example/authorize?nonce=n",
            "https://login.idp.example/common/login",
            "https://mfa.other-idp.example/challenge",
            "https://login.idp.example/kmsi#x",
            "about:blank",
            "about:srcdoc",
        ] {
            assert!(matches!(check(&mut w, url), Nav::Allow), "{url}");
        }
    }

    #[test]
    fn what_stays_in_the_page_is_refused_and_the_sign_in_goes_on() {
        // Scripts and the page's own data load nothing from anywhere else: refused quietly.
        let mut w = openid(SERVER);
        for url in [
            "javascript:alert(1)",
            "data:text/html,<p>x</p>",
            "blob:https://login.idp.example/1234",
            "about:config",
        ] {
            assert!(matches!(check(&mut w, url), Nav::Block), "{url}");
        }
        // Still watching: the real return is taken.
        let (_, t) = answer(check(&mut w, "https://rdp.example.com/#id_token=t"));
        assert_eq!(t, "t");
    }

    /// Lead's M4 ruling: an address the window won't load (plain http, another app) is refused
    /// and the sign-in goes on (an identity provider's page may probe such addresses in a frame,
    /// which the window can't tell from the page). The last one is remembered, scheme and host
    /// only, so a sign-in that then stalls can say where it tried to go.
    #[test]
    fn an_address_off_https_is_refused_remembered_and_the_sign_in_goes_on() {
        for (url, want) in [
            (
                "http://login.idp.example/authorize?x=1",
                "http://login.idp.example",
            ),
            (
                "http://rdp.example.com/#id_token=t",
                "http://rdp.example.com",
            ),
            ("file:///etc/passwd", "file://"),
            ("tauri://localhost/", "tauri://localhost"),
            ("hopkeel://open/x", "hopkeel://open"),
            ("ms-outlook://open", "ms-outlook://open"),
            ("msauth://broker/x?code=1", "msauth://broker"),
            ("mailto:help@idp.example", "mailto://"),
            (
                "ws://login.idp.example:8080/socket",
                "ws://login.idp.example",
            ),
        ] {
            let mut w = openid(SERVER);
            assert!(matches!(check(&mut w, url), Nav::Block), "{url}");
            assert_eq!(w.last_blocked(), Some(want), "{url}");
            // What stays in the page is refused quietly and doesn't replace it.
            assert!(matches!(check(&mut w, "javascript:void(0)"), Nav::Block));
            assert_eq!(w.last_blocked(), Some(want), "{url}");
            // Still watching: the real return is taken.
            let (_, t) = answer(check(&mut w, "https://rdp.example.com/#id_token=t"));
            assert_eq!(t, "t");
        }
        // The newest one wins; none until one happens.
        let mut w = openid(SERVER);
        assert_eq!(w.last_blocked(), None);
        let _ = check(&mut w, "http://a.example/");
        let _ = check(&mut w, "msauth://b/");
        assert_eq!(w.last_blocked(), Some("msauth://b"));
    }

    #[test]
    fn an_openid_return_is_cancelled_and_its_token_taken() {
        let mut w = openid(SERVER);
        let (field, token) = answer(check(
            &mut w,
            "https://rdp.example.com/#session_state=s&iss=https%3A%2F%2Fidp&id_token=eyJ.a-b_c.d",
        ));
        assert_eq!(field, "id_token");
        assert_eq!(token, "eyJ.a-b_c.d");
    }

    #[test]
    fn the_fragment_is_url_decoded() {
        let mut w = openid(SERVER);
        let (_, token) = answer(check(
            &mut w,
            "https://rdp.example.com/#id_token=a%2Bb+c%3D",
        ));
        assert_eq!(token, "a+b c=");
    }

    #[test]
    fn the_return_matches_on_the_parsed_address() {
        // Case of scheme and host, and the default port, are not part of the address.
        for url in [
            "https://rdp.example.com/#id_token=t",
            "HTTPS://RDP.Example.COM/#id_token=t",
            "https://rdp.example.com:443/#id_token=t",
            "https://rdp.example.com/?x=1#id_token=t",
        ] {
            let mut w = openid(SERVER);
            let (_, t) = answer(check(&mut w, url));
            assert_eq!(t, "t", "{url}");
        }
        // A return address with a path is matched on that path, with or without its slash.
        let mut w = openid("https://rdp.example.com/guacamole/");
        let (_, t) = answer(check(
            &mut w,
            "https://rdp.example.com/guacamole/#id_token=t",
        ));
        assert_eq!(t, "t");
        let mut w = openid("https://rdp.example.com/guacamole/");
        assert!(matches!(
            check(&mut w, "https://rdp.example.com/guacamole#id_token=t"),
            Nav::Finish(Finish::NotAccepted)
        ));
    }

    #[test]
    fn look_alike_addresses_are_not_the_return() {
        // Other hosts load as identity provider pages and never count as the return.
        for url in [
            "https://rdp.example.com.evil/#id_token=t",
            "https://evil.example/rdp.example.com/#id_token=t",
            "https://rdp.example.co/#id_token=t",
            "https://xrdp.example.com/#id_token=t",
        ] {
            let mut w = openid(SERVER);
            assert!(matches!(check(&mut w, url), Nav::Allow), "{url}");
            assert!(!w.done, "{url}");
        }
        // Another port or a path suffix on the server's own host: not the return, and the
        // server's page must not load, so the sign-in ends.
        for url in [
            "https://rdp.example.com:8443/#id_token=t",
            "https://rdp.example.com/guacamole/#id_token=t",
            "https://rdp.example.com/index.html#id_token=t",
            "https://rdp.example.com/api/session",
        ] {
            let mut w = openid(SERVER);
            let n = check(&mut w, url);
            if url.contains(":8443") {
                // Another port is another origin: just another page, never the return.
                assert!(matches!(n, Nav::Allow), "{url}: {n:?}");
            } else {
                assert!(
                    matches!(n, Nav::Finish(Finish::NotAccepted)),
                    "{url}: {n:?}"
                );
            }
        }
    }

    #[test]
    fn an_openid_error_is_a_refusal_in_its_own_words() {
        let mut w = openid(SERVER);
        let n = check(
            &mut w,
            "https://rdp.example.com/#error=access_denied&error_description=AADSTS50105%3A+The+user+is+not+assigned",
        );
        let Nav::Finish(Finish::Refused(Some(said))) = n else {
            panic!("expected a refusal, got {n:?}")
        };
        assert_eq!(said, "AADSTS50105: The user is not assigned");

        let mut w = openid(SERVER);
        let n = check(&mut w, "https://rdp.example.com/#error=login_required");
        let Nav::Finish(Finish::Refused(Some(said))) = n else {
            panic!("expected a refusal, got {n:?}")
        };
        assert_eq!(said, "login_required");

        // Control characters are stripped from what is shown.
        let mut w = openid(SERVER);
        let n = check(
            &mut w,
            "https://rdp.example.com/#error=x&error_description=a%0Ab%1B",
        );
        let Nav::Finish(Finish::Refused(Some(said))) = n else {
            panic!("expected a refusal, got {n:?}")
        };
        assert_eq!(said, "ab");
    }

    #[test]
    fn an_openid_return_without_one_token_is_not_accepted() {
        for url in [
            "https://rdp.example.com/",
            "https://rdp.example.com/#",
            "https://rdp.example.com/#id_token=",
            "https://rdp.example.com/#session_state=s",
            "https://rdp.example.com/#id_token=a&id_token=b",
            "https://rdp.example.com/?id_token=t",
            "https://rdp.example.com/#xid_token=t",
        ] {
            let mut w = openid(SERVER);
            let n = check(&mut w, url);
            assert!(
                matches!(n, Nav::Finish(Finish::NotAccepted)),
                "{url}: {n:?}"
            );
        }
    }

    #[test]
    fn a_second_return_is_ignored() {
        let mut w = openid(SERVER);
        let _ = answer(check(&mut w, "https://rdp.example.com/#id_token=first"));
        for url in [
            "https://rdp.example.com/#id_token=second",
            "https://login.idp.example/authorize",
            "https://rdp.example.com/",
        ] {
            assert!(matches!(check(&mut w, url), Nav::Block), "{url}");
        }
        // The same after a failure.
        let mut w = openid(SERVER);
        assert!(matches!(
            check(&mut w, "https://rdp.example.com/#error=x"),
            Nav::Finish(Finish::Refused(_))
        ));
        assert!(matches!(
            check(&mut w, "https://rdp.example.com/#id_token=t"),
            Nav::Block
        ));
    }

    #[test]
    fn saml_goes_through_the_callback_then_returns_with_a_state() {
        let mut w = saml();
        assert!(matches!(
            check(&mut w, "https://login.idp.example/saml?SAMLRequest=x"),
            Nav::Allow
        ));
        assert!(matches!(
            check(&mut w, "https://rdp.example.com/api/ext/saml/callback"),
            Nav::Allow
        ));
        let (field, state) = answer(check(&mut w, "https://rdp.example.com/?state=opaque%2Fv"));
        assert_eq!(field, "state");
        assert_eq!(state, "opaque/v");
    }

    #[test]
    fn a_saml_bare_root_is_not_accepted() {
        for url in [
            "https://rdp.example.com/",
            "https://rdp.example.com/?state=",
            "https://rdp.example.com/?other=1",
            "https://rdp.example.com/#state=s",
            "https://rdp.example.com/?state=a&state=b",
        ] {
            let mut w = saml();
            let n = check(&mut w, url);
            assert!(
                matches!(n, Nav::Finish(Finish::NotAccepted)),
                "{url}: {n:?}"
            );
        }
    }

    #[test]
    fn saml_loads_no_other_server_address() {
        for url in [
            "https://rdp.example.com/api/ext/saml/callback/x",
            "https://rdp.example.com/api/ext/saml/callbackx",
            "https://rdp.example.com/index.html?state=s",
            "https://rdp.example.com/api/tokens",
        ] {
            let mut w = saml();
            let n = check(&mut w, url);
            assert!(
                matches!(n, Nav::Finish(Finish::NotAccepted)),
                "{url}: {n:?}"
            );
        }
    }

    #[test]
    fn a_server_under_a_path_keeps_its_callback_under_it() {
        let mut w = ReturnWatch::new(
            "state",
            &SsoRedirect {
                url: "https://login.idp.example/saml".into(),
                idp_host: "login.idp.example".into(),
                return_to: None,
            },
            "https://h.example/guac/",
        )
        .unwrap();
        assert!(matches!(
            check(&mut w, "https://h.example/guac/api/ext/saml/callback"),
            Nav::Allow
        ));
        let (_, s) = answer(check(&mut w, "https://h.example/guac/?state=s"));
        assert_eq!(s, "s");
    }

    #[test]
    fn a_watch_needs_a_checkable_return() {
        let sso = |r: Option<&str>| SsoRedirect {
            url: "https://idp.example/a".into(),
            idp_host: "idp.example".into(),
            return_to: r.map(Into::into),
        };
        assert!(ReturnWatch::new("id_token", &sso(None), SERVER).is_err());
        assert!(ReturnWatch::new("id_token", &sso(Some("https://evil.example/")), SERVER).is_err());
        assert!(ReturnWatch::new("password", &sso(None), SERVER).is_err());
        assert!(ReturnWatch::new("state", &sso(None), "not a url").is_err());
    }

    #[test]
    fn debug_never_shows_the_answer() {
        let mut w = openid(SERVER);
        let n = check(
            &mut w,
            "https://rdp.example.com/#id_token=very-secret-token",
        );
        let shown = format!("{n:?}");
        assert!(!shown.contains("very-secret-token"), "{shown}");
    }
}
