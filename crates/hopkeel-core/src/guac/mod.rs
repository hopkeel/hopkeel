//! A client for an Apache Guacamole server's REST API (M3b): sign in, list connections, sign out.
//!
//! Sign-in is driven by what the server says it expects (`expected` in its 403 answer), never by
//! guessing its auth type: user name and password, then a one-time code round when TOTP is on,
//! or a single sign-on redirect whose identity-provider URL is handed back to the caller.
//!
//! The auth token stays in this process (M3b-R1): it is held as a [`SecretString`], sent only in
//! the `Guacamole-Token` header (never in a URL), and never logged or put in an error.
//! TLS is strict, against the OS trust store (M3b-R3).
//!
//! The REST calls block on the network; the app runs them through `spawn_blocking`. The tunnel
//! ([`tunnel`]) is async.
pub mod protocol;
pub mod servers;
pub mod sessions;
pub mod signin;
pub mod tunnel;
mod wire;

use std::time::Duration;

use secrecy::{ExposeSecret, SecretString};
use zeroize::Zeroizing;

use crate::{CoreError, Result};

/// How long a single REST call may sit idle before it fails as timed out.
const IDLE: Duration = Duration::from_secs(30);
const TOKEN_HEADER: &str = "Guacamole-Token";
const FORM: &str = "application/x-www-form-urlencoded";
/// Replaces the shared agent's git user agent, which this server has no use for.
const USER_AGENT: &str = "hopkeel";
/// The largest `/api/tokens` answer read (a real one is well under 1 KiB).
const TOKEN_REPLY_CAP: usize = 64 * 1024;

/// A Guacamole server: its base URL (always ending in `/`) and an HTTPS agent for it.
pub struct Server {
    base: String,
    agent: ureq::Agent,
    /// The same trust as `agent`, for the tunnel's WebSocket.
    tls: std::sync::Arc<rustls::ClientConfig>,
}

/// A signed-in session. The token is secret: this type has no `Debug` that shows it.
pub struct Session {
    token: SecretString,
    /// The user name the server signed in.
    pub username: String,
    /// The auth provider that signed the user in (`postgresql`, `openid`, `saml`, …).
    pub data_source: String,
    /// The data sources this session may read connections from. Not always including
    /// `data_source`: an SSO provider holds identities, not connections.
    pub data_sources: Vec<String>,
}

impl Session {
    /// A session with a made-up token, for the app's tests. Test builds only (the `test-ca`
    /// feature).
    #[cfg(feature = "test-ca")]
    #[must_use]
    pub fn for_tests(username: &str) -> Self {
        Session {
            token: SecretString::from("test-token".to_string()),
            username: username.into(),
            data_source: "postgresql".into(),
            data_sources: vec![],
        }
    }
}

impl std::fmt::Debug for Session {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Session")
            .field("username", &self.username)
            .field("data_source", &self.data_source)
            .field("token", &"<redacted>")
            .finish()
    }
}

/// One field the server asks for before it signs someone in.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Field {
    /// The form name to answer with (`username`, `password`, `guac-totp`, `id_token`, `state`).
    pub name: String,
    /// What the field is.
    pub kind: FieldKind,
}

/// The kinds of sign-in field Hopkeel can fill.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FieldKind {
    /// The user name.
    Username,
    /// The password.
    Password,
    /// A one-time code from an authenticator app (Guacamole's TOTP extension).
    Code,
    /// A one-time code from a key the user hasn't set up yet: show the [`Enrolment`] (QR code
    /// or key) so they can add it to their app, then ask for a code from it.
    Enrol(Enrolment),
    /// Single sign-on at an identity provider; the answer comes back to the server.
    Redirect(SsoRedirect),
}

/// A checked single sign-on address (M3b-R9): absolute `https:`, with a host and no user name
/// or password; for OpenID, coming back to the server's own origin.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SsoRedirect {
    /// The identity provider's sign-in URL, as the server built it (nonce or request inside).
    pub url: String,
    /// The identity provider's host, to show the person signing in where they are.
    pub idp_host: String,
    /// OpenID: the `redirect_uri` the identity provider sends the `id_token` back to. `None`
    /// for SAML, which comes back through the server's own callback to [`Server::url`].
    pub return_to: Option<String>,
}

/// TOTP enrolment details, offered while the user's key is unconfirmed. The key, its
/// `otpauth:` URI and the QR code of it are secret; `Debug` shows none of them.
#[derive(Clone)]
pub struct Enrolment {
    secret: SecretString,
    key_uri: SecretString,
    qr_code: SecretString,
    /// Code length.
    pub digits: u32,
    /// Seconds per code.
    pub period: u32,
    /// The hash (`sha1`, `sha256`, `sha512`).
    pub mode: String,
    /// The issuer name the server puts in the key URI.
    pub issuer: Option<String>,
}

impl Enrolment {
    /// An enrolment with key `secret`, for the app's tests of what crosses to the webview.
    /// Test builds only (the `test-ca` feature).
    #[cfg(feature = "test-ca")]
    #[must_use]
    pub fn for_tests(secret: &str, digits: u32, period: u32, issuer: Option<&str>) -> Self {
        Enrolment {
            secret: SecretString::from(secret.to_string()),
            key_uri: SecretString::from(format!("otpauth://totp/x?secret={secret}")),
            qr_code: SecretString::from("data:image/png;base64,AA==".to_string()),
            digits,
            period,
            mode: "sha1".into(),
            issuer: issuer.map(str::to_string),
        }
    }

    /// The key, base32, for typing into an authenticator app.
    #[must_use]
    pub fn secret(&self) -> &SecretString {
        &self.secret
    }

    /// The `otpauth://totp/…` URI holding the key.
    #[must_use]
    pub fn key_uri(&self) -> &SecretString {
        &self.key_uri
    }

    /// The key URI as a QR code, a `data:image/png;base64,…` URL (may be empty).
    #[must_use]
    pub fn qr_code(&self) -> &SecretString {
        &self.qr_code
    }
}

impl std::fmt::Debug for Enrolment {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Enrolment")
            .field("digits", &self.digits)
            .field("period", &self.period)
            .field("mode", &self.mode)
            .field("secret", &"<redacted>")
            .finish_non_exhaustive()
    }
}

impl PartialEq for Enrolment {
    fn eq(&self, o: &Self) -> bool {
        self.secret.expose_secret() == o.secret.expose_secret()
            && self.key_uri.expose_secret() == o.key_uri.expose_secret()
            && self.qr_code.expose_secret() == o.qr_code.expose_secret()
            && (self.digits, self.period, &self.mode, &self.issuer)
                == (o.digits, o.period, &o.mode, &o.issuer)
    }
}

impl Eq for Enrolment {}

/// Where a sign-in attempt stands.
#[derive(Debug)]
pub enum SignIn {
    /// Signed in.
    Done(Session),
    /// The server needs these fields (the first round, or the one-time code round). Answer all
    /// of them, together with the ones already given, in the next [`Server::sign_in`].
    Needs(Vec<Field>),
    /// The server signs people in through an identity provider at `url`. What comes back is
    /// exchanged with [`Server::exchange_id_token`] (OpenID) or [`Server::exchange_state`] (SAML).
    Redirect {
        /// The field the answer goes in: `id_token` (OpenID) or `state` (SAML).
        field: String,
        /// Where to sign in, already checked.
        sso: SsoRedirect,
    },
}

/// A connection the signed-in user may open.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Connection {
    /// The connection's identifier within its data source.
    pub id: String,
    /// The data source that holds it; opening it needs both.
    pub data_source: String,
    /// The name the server shows for it.
    pub name: String,
    /// What it speaks.
    pub protocol: Protocol,
    /// The names of the connection groups above it, outermost first; empty at the root.
    /// shortcut: by name, so two sibling groups with the same name merge into one folder.
    pub groups: Vec<String>,
    /// Sessions open on it now, anyone's, as the server counts them; `None` when the server
    /// sent no usable count.
    pub active: Option<u32>,
    /// The names of its shared views (sharing profiles) the user may read.
    pub shared_views: Vec<String>,
    /// A pool (a balancing group) and how many members it has: the server opens whichever is
    /// free. `id` is the group's, so it can't be opened as a connection. Its members are
    /// listed too, under a group of its name. `None` for a connection.
    pub pool: Option<u32>,
}

/// A connection's protocol.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Protocol {
    /// Remote Desktop Protocol.
    Rdp,
    /// VNC (RFB).
    Vnc,
    /// SSH, shown as a terminal by the server.
    Ssh,
    /// Anything else the server offers (`telnet`, `kubernetes`, …), by its name.
    Other(String),
}

impl Protocol {
    fn from_wire(s: &str) -> Self {
        match s {
            "rdp" => Protocol::Rdp,
            "vnc" => Protocol::Vnc,
            "ssh" => Protocol::Ssh,
            other => Protocol::Other(other.to_string()),
        }
    }
}

impl Server {
    /// A server at `url` (`https://host[:port][/path]`), trusted through the OS trust store.
    ///
    /// Errors: `InvalidInput` for anything but an https URL.
    pub fn new(url: &str) -> Result<Self> {
        Self::build(url, None)
    }

    /// Like [`Server::new`], but trusting only `ca_pem`. Test builds only (the `test-ca`
    /// feature, enabled from dev-dependencies): the app trusts what the OS trusts (M3b-R3).
    #[cfg(feature = "test-ca")]
    pub fn with_test_ca(url: &str, ca_pem: &str) -> Result<Self> {
        Self::build(url, Some(ca_pem))
    }

    fn build(url: &str, ca_pem: Option<&str>) -> Result<Self> {
        let url = url.trim();
        let ok = url
            .get(..8)
            .is_some_and(|s| s.eq_ignore_ascii_case("https://"))
            && url.len() > 8
            && !url.contains(['?', '#', ' '])
            // No user:password@ in the address: it would end up in error text.
            && !url[8..].split('/').next().unwrap_or_default().contains('@');
        if !ok {
            return Err(CoreError::InvalidInput(
                "a remote desktop server address starts with https://".into(),
            ));
        }
        let base = if url.ends_with('/') {
            url.to_string()
        } else {
            format!("{url}/")
        };
        let agent =
            crate::sync::transport::https::agent(ca_pem, IDLE).map_err(CoreError::InvalidInput)?;
        let tls = tunnel::tls_config(ca_pem).map_err(CoreError::InvalidInput)?;
        Ok(Server { base, agent, tls })
    }

    /// The server's base URL, ending in `/`. An OpenID sign-in comes back here with
    /// `#id_token=`, a SAML one with `?state=`.
    #[must_use]
    pub fn url(&self) -> &str {
        &self.base
    }

    /// One sign-in round: posts `answers` (field name, value) to `/api/tokens`.
    ///
    /// Start with no answers to learn what the server expects. Returns [`SignIn::Done`] once
    /// signed in, [`SignIn::Needs`] for another round, or [`SignIn::Redirect`] for single sign-on.
    /// Errors: `AuthFailed` when every expected field was answered and the server still refused
    /// (wrong password or code), `Guac` for an answer Hopkeel can't use, `Timeout`/`Io` for the
    /// network.
    pub fn sign_in(&self, answers: &[(&str, &SecretString)]) -> Result<SignIn> {
        let pairs: Vec<(&str, &str)> = answers
            .iter()
            .map(|(k, v)| (*k, v.expose_secret()))
            .collect();
        let (status, body) = self.post_tokens(&pairs)?;
        if status == 200 {
            return Ok(SignIn::Done(self.session(&body)?));
        }
        let e = self.api_error(status, &body)?;
        if status == 400 {
            return Err(self.refused(&format!(
                "the server refused the sign-in: {}",
                wire::clean(&e.message)
            )));
        }
        if status != 401 && status != 403 {
            return Err(unexpected(status));
        }
        let fields = wire::fields(e.expected.as_deref().unwrap_or_default(), &self.base)?;
        let all_answered = !answers.is_empty()
            && fields
                .iter()
                .all(|f| answers.iter().any(|(k, _)| *k == f.name));
        if e.kind == "INVALID_CREDENTIALS" && all_answered {
            let sso = fields
                .iter()
                .any(|f| matches!(f.kind, FieldKind::Redirect(_)));
            return Err(self.refused(if sso {
                "the single sign-on was not accepted"
            } else {
                "the user name, password or code was not accepted"
            }));
        }
        if fields.is_empty() {
            return Err(CoreError::Guac(
                "refused the sign-in without saying what it needs".into(),
            ));
        }
        if let Some((name, sso)) = fields.iter().find_map(|f| match &f.kind {
            FieldKind::Redirect(sso) => Some((&f.name, sso)),
            _ => None,
        }) {
            return Ok(SignIn::Redirect {
                field: name.clone(),
                sso: sso.clone(),
            });
        }
        Ok(SignIn::Needs(fields))
    }

    /// Exchanges the `id_token` an OpenID provider sent back (in the `#id_token=` fragment of
    /// the redirect to [`Server::url`]) for a session.
    ///
    /// Errors: `AuthFailed` when the server doesn't accept the token (expired, or its nonce
    /// was not issued by this server).
    pub fn exchange_id_token(&self, id_token: &SecretString) -> Result<Session> {
        self.exchange("id_token", id_token)
    }

    /// Exchanges the `state` a SAML sign-in ends with (the server's own callback redirects to
    /// [`Server::url`] with `?state=`) for a session. A state works once.
    ///
    /// Errors: `AuthFailed` when the server doesn't know the state (used, or expired).
    pub fn exchange_state(&self, state: &SecretString) -> Result<Session> {
        self.exchange("state", state)
    }

    fn exchange(&self, field: &str, value: &SecretString) -> Result<Session> {
        // An empty answer is a sign-in that failed on the way back (a SAML return to the bare
        // root, say): refused here, not left to the server.
        if value.expose_secret().is_empty() {
            return Err(self.refused("the single sign-on was not accepted"));
        }
        match self.sign_in(&[(field, value)])? {
            SignIn::Done(s) => Ok(s),
            // The server asked again for what was just given: it didn't take it.
            SignIn::Redirect { .. } | SignIn::Needs(_) => {
                Err(self.refused("the single sign-on was not accepted"))
            }
        }
    }

    /// Every connection the session may open, across all its data sources, groups flattened
    /// into each connection's `groups` path.
    ///
    /// A data source that has no tree for this user (404) is skipped, so one odd extension
    /// doesn't hide the rest. With no data sources listed, the signing-in one is read.
    ///
    /// Errors: `SignInNeeded` when the token has expired or was signed out.
    pub fn connections(&self, s: &Session) -> Result<Vec<Connection>> {
        let mut out = vec![];
        let sources = if s.data_sources.is_empty() {
            std::slice::from_ref(&s.data_source)
        } else {
            &s.data_sources[..]
        };
        for ds in sources {
            let path = format!(
                "api/session/data/{}/connectionGroups/ROOT/tree",
                path_segment(ds)
            );
            let Some(body) = self.get(s, &path)? else {
                continue;
            };
            let root: wire::Group = serde_json::from_str(&body).map_err(|e| {
                CoreError::Guac(format!("sent a connection list Hopkeel can't read ({e})"))
            })?;
            out.extend(wire::flatten(&root, ds));
        }
        Ok(out)
    }

    /// Signs the session out on the server (`DELETE /api/session`). Later calls with it fail
    /// with `SignInNeeded`.
    ///
    /// Errors: the network; a token the server already forgot counts as signed out.
    pub fn sign_out(&self, s: &Session) -> Result<()> {
        let r = self
            .agent
            .delete(&format!("{}api/session", self.base))
            .header(TOKEN_HEADER, s.token.expose_secret())
            .header("User-Agent", USER_AGENT)
            .call()
            .map_err(net)?;
        match r.status().as_u16() {
            200..=299 | 401 | 403 => Ok(()),
            other => Err(unexpected(other)),
        }
    }

    /// The body of a session GET; `None` for a 404.
    fn get(&self, s: &Session, path: &str) -> Result<Option<String>> {
        let r = self
            .agent
            .get(&format!("{}{path}", self.base))
            .header(TOKEN_HEADER, s.token.expose_secret())
            .header("User-Agent", USER_AGENT)
            .header("Accept", "application/json")
            .call()
            .map_err(net)?;
        let status = r.status().as_u16();
        // An expired, signed-out or unknown token is answered 403 PERMISSION_DENIED.
        if status == 401 || status == 403 {
            return Err(CoreError::SignInNeeded);
        }
        if status == 404 {
            return Ok(None);
        }
        if status != 200 {
            return Err(unexpected(status));
        }
        read(r).map(Some)
    }

    fn post_tokens(&self, pairs: &[(&str, &str)]) -> Result<(u16, Zeroizing<Vec<u8>>)> {
        let body = wire::form(pairs);
        // The content type is required even for an empty body: without it the server fails the
        // call with an internal error instead of saying what it expects.
        let r = self
            .agent
            .post(&format!("{}api/tokens", self.base))
            .header("Content-Type", FORM)
            .header("User-Agent", USER_AGENT)
            .header("Accept", "application/json")
            .send(body.as_bytes())
            .map_err(net)?;
        let status = r.status().as_u16();
        Ok((status, read_secret(r)?))
    }

    fn session(&self, body: &[u8]) -> Result<Session> {
        let t: wire::TokenReply = serde_json::from_slice(body).map_err(|_| {
            CoreError::Guac("signed in but sent an answer Hopkeel can't read".into())
        })?;
        Ok(Session {
            token: SecretString::from(t.auth_token),
            username: t.username,
            data_source: t.data_source,
            data_sources: t.available,
        })
    }

    fn api_error(&self, status: u16, body: &[u8]) -> Result<wire::ApiError> {
        serde_json::from_slice(body).map_err(|_| unexpected(status))
    }

    fn refused(&self, reason: &str) -> CoreError {
        CoreError::AuthFailed {
            hop: self.base.clone(),
            reason: reason.into(),
        }
    }
}

/// A data source name as one URL path segment.
fn path_segment(s: &str) -> String {
    wire::form(&[("", s)])[1..].replace('+', "%20")
}

fn read(r: ureq::http::Response<ureq::Body>) -> Result<String> {
    r.into_body().read_to_string().map_err(net)
}

/// A `/api/tokens` answer, read into one buffer sized up front and wiped on drop: a successful
/// answer holds the auth token, and a growing buffer would leave copies of it in freed memory.
fn read_secret(r: ureq::http::Response<ureq::Body>) -> Result<Zeroizing<Vec<u8>>> {
    use std::io::Read;
    let too_large = || CoreError::Guac("sent a sign-in answer that is too large".into());
    let declared = r
        .headers()
        .get("content-length")
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.parse::<usize>().ok());
    let cap = match declared {
        Some(n) if n > TOKEN_REPLY_CAP => return Err(too_large()),
        Some(n) => n,
        None => TOKEN_REPLY_CAP,
    };
    // One byte over the cap tells "exactly full" from "more to come".
    let mut buf = Zeroizing::new(vec![0u8; cap + 1]);
    let limit = u64::try_from(cap + 1).unwrap_or(u64::MAX);
    let mut body = r.into_body().into_with_config().limit(limit).reader();
    let mut n = 0;
    while n < buf.len() {
        match body.read(&mut buf[n..]) {
            Ok(0) => break,
            Ok(k) => n += k,
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => {}
            Err(_) if n >= cap => return Err(too_large()),
            Err(e) => return Err(CoreError::Guac(format!("broke off its answer ({e})"))),
        }
    }
    if n > cap {
        return Err(too_large());
    }
    buf.truncate(n);
    Ok(buf)
}

fn unexpected(status: u16) -> CoreError {
    CoreError::Guac(format!("answered with HTTP status {status}"))
}

/// Not reaching the server is `Io` or `Timeout`; anything TLS or HTTP said is `Guac`.
fn net(e: ureq::Error) -> CoreError {
    match e {
        ureq::Error::Timeout(_) => CoreError::Timeout,
        ureq::Error::Io(e) => CoreError::Io(e),
        ureq::Error::HostNotFound => {
            CoreError::Guac("couldn't be found (check the address)".into())
        }
        ureq::Error::ConnectionFailed => {
            CoreError::Guac("didn't answer (check the address and port)".into())
        }
        e => CoreError::Guac(format!("couldn't be reached securely ({e})")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sync::transport::https::server_tests::{ca_pem, serve};

    fn ok_json(body: &str) -> Vec<u8> {
        format!(
            "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nConnection: close\r\nContent-Length: {}\r\n\r\n{body}",
            body.len()
        )
        .into_bytes()
    }

    fn status_json(code: u16, body: &str) -> Vec<u8> {
        format!(
            "HTTP/1.1 {code} X\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n{body}",
            body.len()
        )
        .into_bytes()
    }

    fn server(port: u16) -> Server {
        Server::build(&format!("https://localhost:{port}/guac"), Some(&ca_pem())).unwrap()
    }

    fn session() -> Session {
        Session {
            token: SecretString::from("tok-123".to_string()),
            username: "ana".into(),
            data_source: "openid".into(),
            data_sources: vec!["postgresql".into(), "ldap".into()],
        }
    }

    #[test]
    fn only_https_urls_are_servers() {
        for bad in [
            "http://h/",
            "h",
            "https://",
            "ftp://h",
            "https://h/?x=1",
            "https://user:pw@h/",
        ] {
            assert!(Server::build(bad, None).is_err(), "{bad}");
        }
        let s = Server::build("https://h:8443/guac", None).unwrap();
        assert_eq!(s.url(), "https://h:8443/guac/");
    }

    #[test]
    fn the_token_goes_only_in_the_header() {
        let (port, rx) = serve(
            |_| ok_json(r#"{"name":"ROOT","identifier":"ROOT","childConnections":[]}"#),
            false,
        );
        server(port).connections(&session()).unwrap();
        for _ in 0..2 {
            // Bounded: a client that sends fewer requests fails here instead of hanging (N3).
            let req = rx
                .recv_timeout(std::time::Duration::from_secs(5))
                .expect("one request per data source");
            let line = req.lines().next().unwrap();
            assert!(
                !line.contains("tok-123"),
                "token in the request line: {line}"
            );
            assert!(
                req.lines()
                    .any(|l| l.eq_ignore_ascii_case("guacamole-token: tok-123")),
                "{req}"
            );
            assert!(
                req.lines()
                    .any(|l| l.eq_ignore_ascii_case("user-agent: hopkeel")),
                "{req}"
            );
        }
    }

    #[test]
    fn connections_read_every_available_data_source() {
        let (port, rx) = serve(
            |req| {
                if req.contains("/data/postgresql/") {
                    ok_json(
                        r#"{"name":"ROOT","childConnections":[
                        {"name":"Office RDP","identifier":"1","protocol":"rdp"}]}"#,
                    )
                } else {
                    ok_json(r#"{"name":"ROOT"}"#)
                }
            },
            false,
        );
        let got = server(port).connections(&session()).unwrap();
        assert_eq!(got.len(), 1);
        assert_eq!(got[0].protocol, Protocol::Rdp);
        let paths: Vec<String> = (0..2)
            .map(|_| rx.recv().unwrap().lines().next().unwrap().to_string())
            .collect();
        assert_eq!(
            paths,
            vec![
                "GET /guac/api/session/data/postgresql/connectionGroups/ROOT/tree HTTP/1.1",
                "GET /guac/api/session/data/ldap/connectionGroups/ROOT/tree HTTP/1.1",
            ]
        );
    }

    #[test]
    fn a_refused_token_means_sign_in_again() {
        let (port, _rx) = serve(
            |_| {
                status_json(
                    403,
                    r#"{"message":"Permission Denied.","type":"PERMISSION_DENIED"}"#,
                )
            },
            false,
        );
        let e = server(port).connections(&session()).unwrap_err();
        assert!(matches!(e, CoreError::SignInNeeded), "{e}");
    }

    #[test]
    fn an_empty_sign_in_still_sends_the_form_content_type() {
        let (port, rx) = serve(
            |_| {
                status_json(
                    403,
                    r#"{"expected":[{"name":"username","type":"USERNAME"},
                    {"name":"password","type":"PASSWORD"}],"type":"INVALID_CREDENTIALS"}"#,
                )
            },
            false,
        );
        let SignIn::Needs(f) = server(port).sign_in(&[]).unwrap() else {
            panic!("expected Needs")
        };
        assert_eq!(f.len(), 2);
        let req = rx.recv().unwrap();
        assert!(req.starts_with("POST /guac/api/tokens "), "{req}");
        assert!(
            req.lines()
                .any(|l| l.eq_ignore_ascii_case("content-type: application/x-www-form-urlencoded")),
            "{req}"
        );
    }

    #[test]
    fn invalid_credentials_after_answering_everything_is_a_wrong_password() {
        let (port, _rx) = serve(
            |_| {
                status_json(
                    403,
                    r#"{"expected":[{"name":"username","type":"USERNAME"},
                    {"name":"password","type":"PASSWORD"}],"type":"INVALID_CREDENTIALS"}"#,
                )
            },
            false,
        );
        let (u, p) = (SecretString::from("ana"), SecretString::from("nope"));
        let e = server(port)
            .sign_in(&[("username", &u), ("password", &p)])
            .unwrap_err();
        assert!(matches!(e, CoreError::AuthFailed { .. }), "{e}");
        assert!(!e.to_string().contains("nope"));
    }

    #[test]
    fn a_redirect_field_is_sso_discovery() {
        let (port, _rx) = serve(
            |_| {
                status_json(
                    403,
                    r#"{"expected":[{"name":"state","type":"REDIRECT",
                    "redirectUrl":"https://idp.example/saml?SAMLRequest=x"}],
                    "type":"INVALID_CREDENTIALS"}"#,
                )
            },
            false,
        );
        let r = server(port).sign_in(&[]).unwrap();
        let SignIn::Redirect { field, sso } = r else {
            panic!("expected Redirect, got {r:?}")
        };
        assert_eq!(field, "state");
        assert_eq!(sso.url, "https://idp.example/saml?SAMLRequest=x");
        assert_eq!(sso.idp_host, "idp.example");
        assert_eq!(sso.return_to, None);
    }

    /// The server's own root, percent-encoded, from the Host header of the request it got.
    fn own_root(req: &str) -> String {
        let host = req
            .lines()
            .find_map(|l| {
                l.strip_prefix("host: ")
                    .or_else(|| l.strip_prefix("Host: "))
            })
            .unwrap();
        format!(
            "https%3A%2F%2F{}%2Fguac%2F",
            host.trim().replace(':', "%3A")
        )
    }

    #[test]
    fn an_openid_redirect_names_where_it_comes_back() {
        let (port, _rx) = serve(
            |req| {
                status_json(
                    403,
                    &format!(
                        r#"{{"expected":[{{"name":"id_token","type":"REDIRECT",
                        "redirectUrl":"https://login.idp.example/auth?response_type=id_token&redirect_uri={}&nonce=n"}}],
                        "type":"INVALID_CREDENTIALS"}}"#,
                        own_root(req)
                    ),
                )
            },
            false,
        );
        let g = server(port);
        let SignIn::Redirect { sso, .. } = g.sign_in(&[]).unwrap() else {
            panic!("expected Redirect")
        };
        assert_eq!(sso.idp_host, "login.idp.example");
        assert_eq!(sso.return_to.as_deref(), Some(g.url()));
    }

    #[test]
    fn a_refused_id_token_says_single_sign_on() {
        let (port, _rx) = serve(
            |req| {
                status_json(
                    403,
                    &format!(
                        r#"{{"expected":[{{"name":"id_token","type":"REDIRECT",
                        "redirectUrl":"https://idp.example/auth?redirect_uri={}"}}],
                        "type":"INVALID_CREDENTIALS"}}"#,
                        own_root(req)
                    ),
                )
            },
            false,
        );
        let e = server(port)
            .exchange_id_token(&SecretString::from("x.y.z"))
            .unwrap_err();
        assert!(matches!(e, CoreError::AuthFailed { .. }), "{e}");
        assert!(
            e.to_string().contains("single sign-on was not accepted"),
            "{e}"
        );
    }

    #[test]
    fn the_session_debug_hides_the_token() {
        let d = format!("{:?}", session());
        assert!(!d.contains("tok-123") && d.contains("redacted"), "{d}");
    }

    /// A server that answers every request with `reply`.
    fn answering(reply: Vec<u8>) -> Server {
        let (port, _rx) = serve(move |_| reply.clone(), false);
        server(port)
    }

    fn raw(code: u16, ctype: &str, body: &str) -> Vec<u8> {
        format!(
            "HTTP/1.1 {code} X\r\nContent-Type: {ctype}\r\nContent-Length: {}\r\n\r\n{body}",
            body.len()
        )
        .into_bytes()
    }

    /// What one sign-in round came to, in a form a table can hold.
    fn outcome(r: Result<SignIn>) -> String {
        match r {
            Ok(SignIn::Done(s)) => format!("Done({})", s.username),
            Ok(SignIn::Needs(f)) => format!(
                "Needs({})",
                f.iter()
                    .map(|f| f.name.as_str())
                    .collect::<Vec<_>>()
                    .join(",")
            ),
            Ok(SignIn::Redirect { field, .. }) => format!("Redirect({field})"),
            Err(CoreError::AuthFailed { reason, .. }) => format!("AuthFailed({reason})"),
            Err(CoreError::SignInNeeded) => "SignInNeeded".into(),
            Err(CoreError::Guac(m)) => format!("Guac({m})"),
            Err(e) => format!("other({e})"),
        }
    }

    const USER_PASS: &str =
        r#"[{"name":"username","type":"USERNAME"},{"name":"password","type":"PASSWORD"}]"#;
    const TOTP: &str = r#"[{"name":"guac-totp","type":"GUAC_TOTP_CODE"}]"#;
    const SSO: &str = r#"[{"name":"state","type":"REDIRECT",
        "redirectUrl":"https://idp.example/saml?SAMLRequest=x&RelayState=y"}]"#;
    const TOKEN_OK: &str = r#"{"authToken":"tok-9","username":"ana","dataSource":"postgresql","availableDataSources":["postgresql"]}"#;

    #[test]
    fn the_sign_in_decision_table() {
        let err = |code: u16, kind: &str, expected: &str| {
            let exp = if expected.is_empty() {
                String::new()
            } else {
                format!(r#","expected":{expected}"#)
            };
            status_json(code, &format!(r#"{{"message":"m","type":"{kind}"{exp}}}"#))
        };
        let html = |code| raw(code, "text/html", "<html>proxy says no</html>");
        // (what the server answers, the field names answered, the outcome)
        let rows: Vec<(Vec<u8>, &[&str], &str)> = vec![
            (
                err(403, "INVALID_CREDENTIALS", USER_PASS),
                &[],
                "Needs(username,password)",
            ),
            (
                err(401, "INVALID_CREDENTIALS", USER_PASS),
                &[],
                "Needs(username,password)",
            ),
            // An answer that leaves an expected field out is asked again, not called wrong.
            (
                err(403, "INVALID_CREDENTIALS", USER_PASS),
                &["username"],
                "Needs(username,password)",
            ),
            (
                err(403, "INVALID_CREDENTIALS", USER_PASS),
                &["username", "password"],
                "AuthFailed(the user name, password or code was not accepted)",
            ),
            (
                err(403, "INSUFFICIENT_CREDENTIALS", TOTP),
                &["username", "password"],
                "Needs(guac-totp)",
            ),
            (
                status_json(
                    400,
                    r#"{"message":"Provided TOTP code is not valid.","type":"BAD_REQUEST"}"#,
                ),
                &["username", "password", "guac-totp"],
                "AuthFailed(the server refused the sign-in: Provided TOTP code is not valid.)",
            ),
            (err(403, "INVALID_CREDENTIALS", SSO), &[], "Redirect(state)"),
            (
                err(403, "INVALID_CREDENTIALS", SSO),
                &["state"],
                "AuthFailed(the single sign-on was not accepted)",
            ),
            (
                err(403, "INVALID_CREDENTIALS", ""),
                &[],
                "Guac(refused the sign-in without saying what it needs)",
            ),
            (html(403), &[], "Guac(answered with HTTP status 403)"),
            (html(401), &[], "Guac(answered with HTTP status 401)"),
            (
                raw(500, "text/plain", "boom"),
                &[],
                "Guac(answered with HTTP status 500)",
            ),
            (ok_json(TOKEN_OK), &["username", "password"], "Done(ana)"),
        ];
        let value = SecretString::from("v");
        for (reply, names, want) in rows {
            let answers: Vec<(&str, &SecretString)> = names.iter().map(|n| (*n, &value)).collect();
            let got = outcome(answering(reply).sign_in(&answers));
            assert_eq!(got, want, "answers {names:?}");
        }
    }

    #[test]
    fn exchanges_map_every_answer() {
        let state = SecretString::from("st-1");
        // A state the server takes is a session, posted as `state=`.
        let (port, rx) = serve(|_| ok_json(TOKEN_OK), false);
        assert_eq!(server(port).exchange_state(&state).unwrap().username, "ana");
        assert!(rx.recv().unwrap().starts_with("POST /guac/api/tokens "));
        // Asked again for the redirect, or for a password instead: not accepted.
        let again = status_json(
            403,
            r#"{"type":"INSUFFICIENT_CREDENTIALS","expected":[{"name":"state","type":"REDIRECT",
            "redirectUrl":"https://idp.example/saml?SAMLRequest=x"}]}"#,
        );
        let password = status_json(
            403,
            &format!(r#"{{"type":"INVALID_CREDENTIALS","expected":{USER_PASS}}}"#),
        );
        for reply in [again, password] {
            let got = outcome(answering(reply).exchange_state(&state).map(SignIn::Done));
            assert_eq!(got, "AuthFailed(the single sign-on was not accepted)");
        }
    }

    #[test]
    fn an_empty_sso_answer_is_refused_before_any_request() {
        let (port, rx) = serve(|_| ok_json(TOKEN_OK), false);
        let g = server(port);
        let empty = SecretString::from("");
        for got in [g.exchange_state(&empty), g.exchange_id_token(&empty)] {
            assert_eq!(
                outcome(got.map(SignIn::Done)),
                "AuthFailed(the single sign-on was not accepted)"
            );
        }
        assert!(rx
            .recv_timeout(std::time::Duration::from_millis(300))
            .is_err());
    }

    #[test]
    fn sign_out_counts_a_dead_token_as_signed_out() {
        for (code, ok) in [
            (200, true),
            (204, true),
            (401, true),
            (403, true),
            (404, false),
            (500, false),
        ] {
            let got = answering(raw(code, "text/plain", "")).sign_out(&session());
            assert_eq!(got.is_ok(), ok, "{code}: {got:?}");
        }
    }

    #[test]
    fn a_401_on_a_session_call_means_sign_in_again() {
        let e = answering(raw(401, "text/plain", ""))
            .connections(&session())
            .unwrap_err();
        assert!(matches!(e, CoreError::SignInNeeded), "{e}");
    }

    #[test]
    fn a_data_source_without_a_tree_is_skipped() {
        let (port, _rx) = serve(
            |req| {
                if req.contains("/data/postgresql/") {
                    raw(404, "application/json", r#"{"type":"NOT_FOUND"}"#)
                } else {
                    ok_json(
                        r#"{"name":"ROOT","childConnections":[{"name":"L","identifier":"7","protocol":"vnc"}]}"#,
                    )
                }
            },
            false,
        );
        let got = server(port).connections(&session()).unwrap();
        assert_eq!(got.len(), 1);
        assert_eq!(got[0].data_source, "ldap");
    }

    #[test]
    fn no_listed_data_sources_falls_back_to_the_signing_in_one() {
        let (port, rx) = serve(|_| ok_json(r#"{"name":"ROOT"}"#), false);
        let mut s = session();
        s.data_sources.clear();
        server(port).connections(&s).unwrap();
        let line = rx
            .recv_timeout(std::time::Duration::from_secs(5))
            .expect("a tree request");
        assert!(
            line.starts_with("GET /guac/api/session/data/openid/"),
            "{line}"
        );
    }

    #[test]
    fn an_oversized_token_reply_is_refused() {
        let big = format!(
            r#"{{"authToken":"t","username":"{}","dataSource":"x"}}"#,
            "a".repeat(70_000)
        );
        let got = outcome(answering(ok_json(&big)).sign_in(&[]));
        assert_eq!(got, "Guac(sent a sign-in answer that is too large)");
        // Without a Content-Length the cap still holds.
        let chunked = format!("HTTP/1.1 200 OK\r\nConnection: close\r\n\r\n{big}").into_bytes();
        let got = outcome(answering(chunked).sign_in(&[]));
        assert_eq!(got, "Guac(sent a sign-in answer that is too large)");
    }
}
