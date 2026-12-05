//! The Guacamole REST client against the fixture stack (M3b G0/G1): `HOPKEEL_IT_GUAC=1
//! scripts/it-up.sh`, then `HOPKEEL_IT_GUAC=1 cargo test -p hopkeel-core --test it_guac`.
//! Skipped unless `HOPKEEL_IT_GUAC=1`. Users and connections: tests/fixtures/guacamole/README.
//! RDP comes first: it is the protocol people use most.
// Marks the whole file as test code, so clippy.toml's allow-unwrap/expect-in-tests covers the helpers too.
#![cfg(test)]
use std::path::PathBuf;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use hopkeel_core::guac::{Connection, FieldKind, Protocol, Server, Session, SignIn};
use hopkeel_core::totp::{code_at, TotpParams, TotpSecret};
use hopkeel_core::CoreError;
use secrecy::SecretString;

const PASSWORD: &str = "https://localhost:9441/";
const OPENID: &str = "https://localhost:9442/";
const SAML: &str = "https://localhost:9443/";

#[expect(
    clippy::print_stderr,
    reason = "tells the developer why the tests were skipped"
)]
fn enabled() -> bool {
    let on = std::env::var("HOPKEEL_IT_GUAC").as_deref() == Ok("1");
    if !on {
        eprintln!("skipping: set HOPKEEL_IT_GUAC=1 and run HOPKEEL_IT_GUAC=1 scripts/it-up.sh");
    }
    on
}

fn ca_pem() -> String {
    let p = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../tests/fixtures/gitea/ca/ca.pem");
    std::fs::read_to_string(p).unwrap()
}

fn server(url: &str) -> Server {
    Server::with_test_ca(url, &ca_pem()).unwrap()
}

fn s(v: &str) -> SecretString {
    SecretString::from(v.to_string())
}

fn password_sign_in(user: &str, password: &str) -> Session {
    let (u, p) = (s(user), s(password));
    match server(PASSWORD)
        .sign_in(&[("username", &u), ("password", &p)])
        .unwrap()
    {
        SignIn::Done(session) => session,
        other => panic!("{user}: expected Done, got {other:?}"),
    }
}

fn by_name<'a>(list: &'a [Connection], name: &str) -> &'a Connection {
    list.iter()
        .find(|c| c.name == name)
        .unwrap_or_else(|| panic!("no {name} in {list:?}"))
}

// ---- RDP first -------------------------------------------------------------------------------

#[test]
fn rdp_desktop_is_listed_after_a_password_sign_in() {
    if !enabled() {
        return;
    }
    let session = password_sign_in("ben", "ben-it-password");
    assert_eq!(session.username, "ben");
    let list = server(PASSWORD).connections(&session).unwrap();
    let rdp = by_name(&list, "Office RDP");
    assert_eq!(rdp.protocol, Protocol::Rdp);
    assert_eq!(rdp.groups, vec!["Desktops".to_string()]);
    assert_eq!(rdp.data_source, "postgresql");
}

#[test]
fn the_connection_tree_keeps_nested_groups_and_protocols() {
    if !enabled() {
        return;
    }
    let session = password_sign_in("ben", "ben-it-password");
    let mut got: Vec<(String, Protocol, String)> = server(PASSWORD)
        .connections(&session)
        .unwrap()
        .into_iter()
        .map(|c| (c.name, c.protocol, c.groups.join("/")))
        .collect();
    got.sort_by(|a, b| a.0.cmp(&b.0));
    assert_eq!(
        got,
        vec![
            ("Build SSH".into(), Protocol::Ssh, String::new()),
            ("Lab VNC".into(), Protocol::Vnc, "Desktops/Lab".into()),
            ("Office RDP".into(), Protocol::Rdp, "Desktops".into()),
        ]
    );
}

// ---- What each server expects ----------------------------------------------------------------

#[test]
fn each_server_says_what_it_expects() {
    if !enabled() {
        return;
    }
    let SignIn::Needs(fields) = server(PASSWORD).sign_in(&[]).unwrap() else {
        panic!("the password server should ask for fields")
    };
    let kinds: Vec<_> = fields.iter().map(|f| (f.name.as_str(), &f.kind)).collect();
    assert_eq!(
        kinds,
        vec![
            ("username", &FieldKind::Username),
            ("password", &FieldKind::Password)
        ]
    );

    let SignIn::Redirect { field, sso } = server(OPENID).sign_in(&[]).unwrap() else {
        panic!("the OpenID server should redirect")
    };
    assert_eq!(field, "id_token");
    assert_eq!(sso.idp_host, "localhost");
    assert_eq!(sso.return_to.as_deref(), Some(OPENID));
    let url = sso.url;
    assert!(
        url.starts_with("https://localhost:9444/realms/hopkeel/protocol/openid-connect/auth?"),
        "{url}"
    );
    assert!(url.contains("response_type=id_token"), "{url}");
    assert!(
        url.contains("redirect_uri=https%3A%2F%2Flocalhost%3A9442%2F"),
        "{url}"
    );
    assert!(url.contains("nonce="), "{url}");

    let SignIn::Redirect { field, sso } = server(SAML).sign_in(&[]).unwrap() else {
        panic!("the SAML server should redirect")
    };
    assert_eq!(field, "state");
    assert_eq!(sso.return_to, None);
    let url = sso.url;
    assert!(
        url.starts_with("https://localhost:9444/realms/hopkeel/protocol/saml?SAMLRequest="),
        "{url}"
    );
    assert!(url.contains("RelayState="), "{url}");
}

// ---- Password, TOTP, LDAP --------------------------------------------------------------------

#[test]
fn a_wrong_password_is_refused_in_plain_words() {
    if !enabled() {
        return;
    }
    let (u, p) = (s("ben"), s("not-his-password"));
    let e = server(PASSWORD)
        .sign_in(&[("username", &u), ("password", &p)])
        .unwrap_err();
    assert!(matches!(e, CoreError::AuthFailed { .. }), "{e}");
    let msg = e.to_string();
    assert!(msg.contains("not accepted"), "{msg}");
    assert!(!msg.contains("not-his-password"), "{msg}");
}

#[test]
fn password_then_totp_code_signs_in() {
    if !enabled() {
        return;
    }
    let g = server(PASSWORD);
    let (u, p) = (s("ana"), s("ana-it-password"));
    let SignIn::Needs(fields) = g.sign_in(&[("username", &u), ("password", &p)]).unwrap() else {
        panic!("ana should be asked for a code")
    };
    assert_eq!(fields.len(), 1);
    assert_eq!(fields[0].name, "guac-totp");
    assert_eq!(fields[0].kind, FieldKind::Code);

    let wrong = s("000000");
    let e = g
        .sign_in(&[("username", &u), ("password", &p), ("guac-totp", &wrong)])
        .unwrap_err();
    assert!(matches!(e, CoreError::AuthFailed { .. }), "{e}");

    // The RFC 6238 SHA-1 test seed, as seeded for ana in db/002-hopkeel.sql. The extension
    // refuses a reused code, so this is the only test that signs ana in, and a run straight after
    // another one waits for the next 30-second step.
    let secret = TotpSecret::from_base32("GEZDGNBVGY3TQOJQGEZDGNBVGY3TQOJQ").unwrap();
    let params = TotpParams::default();
    let now = || {
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_secs()
    };
    let try_code = |t: u64| {
        let code = s(&code_at(&secret, &params, t));
        g.sign_in(&[("username", &u), ("password", &p), ("guac-totp", &code)])
    };
    let first = now();
    let session = match try_code(first) {
        Ok(SignIn::Done(session)) => session,
        Err(CoreError::AuthFailed { .. }) => {
            let deadline = std::time::Instant::now() + Duration::from_secs(35);
            while params.step(now()) == params.step(first) {
                assert!(std::time::Instant::now() < deadline, "no new TOTP step");
                std::thread::sleep(Duration::from_millis(250));
            }
            let Ok(SignIn::Done(session)) = try_code(now()) else {
                panic!("the next code should sign ana in")
            };
            session
        }
        other => panic!("the code should sign ana in, got {other:?}"),
    };
    assert_eq!(session.username, "ana");
    assert!(!g.connections(&session).unwrap().is_empty());
}

#[test]
fn a_user_without_a_totp_key_is_offered_enrolment() {
    if !enabled() {
        return;
    }
    use secrecy::ExposeSecret;
    let (u, p) = (s("cara"), s("cara-it-password"));
    let SignIn::Needs(fields) = server(PASSWORD)
        .sign_in(&[("username", &u), ("password", &p)])
        .unwrap()
    else {
        panic!("cara should be asked to enrol")
    };
    assert_eq!(fields[0].name, "guac-totp");
    let FieldKind::Enrol(en) = &fields[0].kind else {
        panic!("expected Enrol, got {:?}", fields[0].kind)
    };
    assert!(TotpSecret::from_base32(en.secret().expose_secret()).is_ok());
    assert!(en.key_uri().expose_secret().starts_with("otpauth://totp/"));
    assert!(en.qr_code().expose_secret().starts_with("data:image/png"));
    assert_eq!((en.digits, en.period), (6, 30));
}

#[test]
fn an_ldap_user_signs_in_with_a_password() {
    if !enabled() {
        return;
    }
    let session = password_sign_in("lee", "lee-it-password");
    assert_eq!(session.data_source, "ldap");
    let list = server(PASSWORD).connections(&session).unwrap();
    assert_eq!(by_name(&list, "Office RDP").protocol, Protocol::Rdp);
}

#[test]
fn a_signed_out_token_needs_a_new_sign_in() {
    if !enabled() {
        return;
    }
    let g = server(PASSWORD);
    let other = password_sign_in("ben", "ben-it-password");
    let session = password_sign_in("ben", "ben-it-password");
    assert!(!g.connections(&session).unwrap().is_empty());
    g.sign_out(&session).unwrap();
    let e = g.connections(&session).unwrap_err();
    assert!(matches!(e, CoreError::SignInNeeded), "{e}");
    // Signing out twice is fine, and the user's other session is untouched.
    g.sign_out(&session).unwrap();
    assert!(!g.connections(&other).unwrap().is_empty());
}

// ---- Single sign-on through Keycloak ---------------------------------------------------------

/// A tiny browser for Keycloak's login form: strict TLS against the fixture CA, no redirects
/// followed, cookies carried by hand.
struct Browser {
    agent: ureq::Agent,
    cookies: Vec<String>,
}

impl Browser {
    fn new() -> Self {
        use ureq::tls::{parse_pem, PemItem, RootCerts, TlsConfig, TlsProvider};
        let certs: Vec<_> = parse_pem(ca_pem().as_bytes())
            .filter_map(|i| match i {
                Ok(PemItem::Certificate(c)) => Some(c),
                _ => None,
            })
            .collect();
        let tls = TlsConfig::builder()
            .provider(TlsProvider::Rustls)
            .unversioned_rustls_crypto_provider(std::sync::Arc::new(
                rustls::crypto::ring::default_provider(),
            ))
            .root_certs(RootCerts::new_with_certs(&certs))
            .build();
        let agent = ureq::Agent::config_builder()
            .tls_config(tls)
            .max_redirects(0)
            .http_status_as_error(false)
            .timeout_global(Some(Duration::from_secs(30)))
            .build()
            .into();
        Browser {
            agent,
            cookies: vec![],
        }
    }

    fn keep(&mut self, r: &ureq::http::Response<ureq::Body>) {
        for c in r.headers().get_all("set-cookie") {
            let pair = c.to_str().unwrap().split(';').next().unwrap().to_string();
            let name = pair.split('=').next().unwrap().to_string();
            self.cookies.retain(|k| !k.starts_with(&format!("{name}=")));
            self.cookies.push(pair);
        }
    }

    /// Status, `Location` and body.
    fn get(&mut self, url: &str) -> (u16, String, String) {
        let r = self
            .agent
            .get(url)
            .header("Cookie", self.cookies.join("; "))
            .call()
            .unwrap();
        self.finish(r)
    }

    fn post(&mut self, url: &str, form: &[(&str, &str)]) -> (u16, String, String) {
        let r = self
            .agent
            .post(url)
            .header("Cookie", self.cookies.join("; "))
            .send_form(form.iter().copied())
            .unwrap();
        self.finish(r)
    }

    fn finish(&mut self, r: ureq::http::Response<ureq::Body>) -> (u16, String, String) {
        self.keep(&r);
        let status = r.status().as_u16();
        let location = r
            .headers()
            .get("location")
            .map(|l| l.to_str().unwrap().to_string())
            .unwrap_or_default();
        (status, location, r.into_body().read_to_string().unwrap())
    }

    /// Opens the identity provider's URL and signs in on its form: returns the final answer.
    fn idp_sign_in(&mut self, url: &str, user: &str) -> (u16, String, String) {
        let (status, _, page) = self.get(url);
        assert_eq!(status, 200, "Keycloak login page: {page}");
        let action = attr_after(&page, "<form", "action");
        let password = format!("{user}-it-password");
        self.post(
            &action,
            &[
                ("username", user),
                ("password", &password),
                ("credentialId", ""),
            ],
        )
    }
}

/// The value of `attr="…"` in the first tag after `marker`, HTML entities for `&` undone.
fn attr_after(page: &str, marker: &str, attr: &str) -> String {
    let from = page
        .find(marker)
        .unwrap_or_else(|| panic!("no {marker} in {page}"));
    let rest = &page[from..];
    let key = format!("{attr}=\"");
    let start = rest.find(&key).unwrap() + key.len();
    let end = start + rest[start..].find('"').unwrap();
    rest[start..end]
        .replace("&amp;", "&")
        .replace("&#x3d;", "=")
}

/// Undoes `%XX` and `+` in a query value.
fn unescape(v: &str) -> String {
    let b = v.as_bytes();
    let mut out = vec![];
    let mut i = 0;
    while i < b.len() {
        match b[i] {
            b'%' => {
                out.push(u8::from_str_radix(&v[i + 1..i + 3], 16).unwrap());
                i += 3;
            }
            b'+' => {
                out.push(b' ');
                i += 1;
            }
            c => {
                out.push(c);
                i += 1;
            }
        }
    }
    String::from_utf8(out).unwrap()
}

fn param(query: &str, name: &str) -> Option<String> {
    query
        .split('&')
        .find_map(|kv| kv.strip_prefix(&format!("{name}=")))
        .map(unescape)
}

#[test]
fn openid_id_token_from_keycloak_is_exchanged_for_a_session() {
    if !enabled() {
        return;
    }
    let g = server(OPENID);
    let SignIn::Redirect { sso, .. } = g.sign_in(&[]).unwrap() else {
        panic!("the OpenID server should redirect")
    };
    // What the G2 sign-in window will do: follow the IdP's form until it sends the browser back
    // to the server root with the id_token in the fragment.
    let (status, location, _) = Browser::new().idp_sign_in(&sso.url, "olivia");
    assert_eq!(status, 302);
    let (root, fragment) = location.split_once('#').unwrap();
    assert_eq!(root, g.url());
    let id_token = s(&param(fragment, "id_token").expect("an id_token in the fragment"));

    let session = g.exchange_id_token(&id_token).unwrap();
    assert_eq!(session.username, "olivia");
    assert_eq!(session.data_source, "openid");
    let list = g.connections(&session).unwrap();
    assert_eq!(by_name(&list, "Office RDP").protocol, Protocol::Rdp);

    let e = g.exchange_id_token(&s("not.a.token")).unwrap_err();
    assert!(matches!(e, CoreError::AuthFailed { .. }), "{e}");
    assert!(
        e.to_string().contains("single sign-on was not accepted"),
        "{e}"
    );
}

#[test]
fn saml_sign_in_ends_with_a_state_that_is_exchanged_once() {
    if !enabled() {
        return;
    }
    let g = server(SAML);
    let SignIn::Redirect { field, sso } = g.sign_in(&[]).unwrap() else {
        panic!("the SAML server should redirect")
    };
    assert_eq!(field, "state");
    let mut b = Browser::new();
    let (status, _, page) = b.idp_sign_in(&sso.url, "sam");
    // Keycloak answers with a self-posting form to the server's assertion consumer.
    assert_eq!(status, 200, "{page}");
    let acs = attr_after(&page, "<form", "action");
    assert_eq!(acs, format!("{}api/ext/saml/callback", g.url()));
    let response = attr_after(&page, "name=\"SAMLResponse\"", "value");
    let relay = attr_after(&page, "name=\"RelayState\"", "value");
    let (status, location, _) =
        b.post(&acs, &[("SAMLResponse", &response), ("RelayState", &relay)]);
    assert_eq!(status, 303);
    let (root, query) = location.split_once('?').expect("a ?state= on the redirect");
    assert_eq!(root, g.url());
    let state = s(&param(query, "state").expect("a state"));

    let session = g.exchange_state(&state).unwrap();
    assert_eq!(session.username, "sam");
    assert_eq!(session.data_source, "saml");
    assert!(!g.connections(&session).unwrap().is_empty());

    let e = g.exchange_state(&state).unwrap_err();
    assert!(
        matches!(e, CoreError::AuthFailed { .. }),
        "a state works once: {e}"
    );
    assert!(
        e.to_string().contains("single sign-on was not accepted"),
        "{e}"
    );
}
