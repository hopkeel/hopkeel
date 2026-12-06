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

// ---- The tunnel (G3): RDP first, then VNC and SSH ---------------------------------------------

use hopkeel_core::guac::protocol;
use hopkeel_core::guac::servers::Clipboard;
use hopkeel_core::guac::tunnel::{Control, TunnelEnd, TunnelParams};

/// What a test saw on a tunnel: every batch handed to the app, in order, and how it ended.
struct Watched {
    batches: Vec<String>,
    end: Option<TunnelEnd>,
}

impl Watched {
    fn all(&self) -> String {
        self.batches.concat()
    }

    fn opcodes(&self) -> Vec<String> {
        protocol::parse_all(&self.all())
            .unwrap()
            .iter()
            .map(|i| i.opcode().to_string())
            .collect()
    }
}

/// How long one try waits for a target's first drawn frame, and how many fresh tunnels a target
/// gets before the run gives up on it.
const FIRST_FRAME: Duration = Duration::from_secs(30);
const READY_TRIES: u32 = 3;

/// Every desktop behind the fixture, each drawing a first frame through a real tunnel, once per
/// run. A container's healthcheck only proves its port accepts; on a freshly started stack on a
/// busy machine, guacd's first connection to a target can take longer than a test's wait. A try
/// that draws nothing in time is closed and a fresh tunnel opened, so no test races a cold target.
#[expect(
    clippy::print_stderr,
    reason = "tells the developer that a target was slow and how long the stack took to be ready"
)]
fn targets_ready() {
    static READY: std::sync::OnceLock<()> = std::sync::OnceLock::new();
    READY.get_or_init(|| {
        let t0 = std::time::Instant::now();
        let session = password_sign_in("ben", "ben-it-password");
        let g = server(PASSWORD);
        let list = g.connections(&session).unwrap();
        let rt = tokio::runtime::Runtime::new().unwrap();
        for name in ["Office RDP", "Lab VNC", "Build SSH"] {
            let conn = by_name(&list, name).clone();
            let drew = (1..=READY_TRIES).any(|n| {
                let ok = rt.block_on(first_frame(&g, &session, &conn));
                if !ok {
                    eprintln!("{name}: no first frame in try {n} of {READY_TRIES}; opening a fresh tunnel");
                }
                ok
            });
            assert!(drew, "{name}: no first frame in {READY_TRIES} tries of {FIRST_FRAME:?}");
        }
        eprintln!("guac targets ready in {:?}", t0.elapsed());
    });
}

/// One try: opens `conn`, answers each `sync`, and says whether a drawn frame came within
/// [`FIRST_FRAME`]. The tunnel is closed either way.
async fn first_frame(g: &Server, session: &Session, conn: &Connection) -> bool {
    let params = TunnelParams {
        data_source: conn.data_source.clone(),
        connection: conn.id.clone(),
        width: 1024,
        height: 768,
        dpi: 96,
    };
    let Ok(t) = g.open_tunnel(session, &params).await else {
        return false;
    };
    let (in_tx, in_rx) = tokio::sync::mpsc::channel(64);
    let (out_tx, mut out_rx) = tokio::sync::mpsc::channel(8);
    let relay = tokio::spawn(t.run(in_rx, out_tx, Control::new(Clipboard::Off)));
    let deadline = tokio::time::Instant::now() + FIRST_FRAME;
    let mut all = String::new();
    let mut drew = false;
    while let Ok(Some(b)) = tokio::time::timeout_at(deadline, out_rx.recv()).await {
        for i in protocol::parse_all(&b).unwrap_or_default() {
            if i.opcode() == "sync" {
                let ts = i.arg(0).unwrap_or("0").to_string();
                let _ = in_tx.send(protocol::encode("sync", &[&ts])).await;
            }
        }
        all.push_str(&b);
        if draws_a_frame(&all) {
            drew = true;
            break;
        }
    }
    drop(in_tx);
    drop(out_rx);
    let _ = relay.await;
    drew
}

/// Opens connection `name` as ben, answers every `sync` like a client, waits for a first drawn
/// frame, then runs `then` with the input side and waits for `want` in what comes back.
///
/// Like [`targets_ready`], a tunnel that ends or draws nothing within [`FIRST_FRAME`] is closed
/// and a fresh one opened, up to [`READY_TRIES`]: on a busy machine a desktop can drop a new
/// tunnel before its first frame (a VNC run once saw no opening `size`, the tunnel having
/// ended at once). The input under test goes only to a tunnel that has drawn, and what the
/// test checks comes from that tunnel alone.
#[expect(
    clippy::print_stderr,
    reason = "tells the developer that a tunnel drew nothing and a fresh one was opened"
)]
fn watch_tunnel(
    name: &str,
    then: impl FnOnce(&tokio::sync::mpsc::Sender<String>) -> Vec<String> + Send + 'static,
    want: impl Fn(&str) -> bool + Send + 'static,
) -> Watched {
    targets_ready();
    let session = password_sign_in("ben", "ben-it-password");
    let g = server(PASSWORD);
    let conn = by_name(&g.connections(&session).unwrap(), name).clone();
    let rt = tokio::runtime::Runtime::new().unwrap();
    let name = name.to_string();
    rt.block_on(async move {
        let params = TunnelParams {
            data_source: conn.data_source.clone(),
            connection: conn.id.clone(),
            width: 1024,
            height: 768,
            dpi: 96,
        };
        let mut then = Some(then);
        for n in 1..=READY_TRIES {
            let t = g.open_tunnel(&session, &params).await.unwrap();
            let (in_tx, in_rx) = tokio::sync::mpsc::channel(64);
            let (out_tx, mut out_rx) = tokio::sync::mpsc::channel(8);
            let relay = tokio::spawn(t.run(in_rx, out_tx, Control::new(Clipboard::Off)));
            let mut seen = Watched {
                batches: vec![],
                end: None,
            };
            // First a drawn frame, answering each `sync` like a client.
            let first_by = tokio::time::Instant::now() + FIRST_FRAME;
            let mut drew = false;
            while let Ok(Some(b)) = tokio::time::timeout_at(first_by, out_rx.recv()).await {
                answer_syncs(&in_tx, &b).await;
                seen.batches.push(b);
                if draws_a_frame(&seen.all()) {
                    drew = true;
                    break;
                }
            }
            if !drew {
                eprintln!(
                    "{name}: no first frame in try {n} of {READY_TRIES} (opcodes {:?}); opening a fresh tunnel",
                    seen.opcodes().iter().take(20).collect::<Vec<_>>()
                );
                drop(in_tx);
                drop(out_rx);
                let _ = relay.await;
                continue;
            }
            // Then the input under test, and what comes back after it.
            for msg in (then.take().unwrap())(&in_tx) {
                in_tx.send(msg).await.unwrap();
            }
            let deadline = tokio::time::Instant::now() + Duration::from_secs(45);
            let mut after_then = String::new();
            loop {
                let b = match tokio::time::timeout_at(deadline, out_rx.recv()).await {
                    Ok(Some(b)) => b,
                    Ok(None) => break,
                    Err(_) => panic!(
                        "{name}: timed out; opcodes so far {:?}",
                        seen.opcodes().iter().take(40).collect::<Vec<_>>()
                    ),
                };
                answer_syncs(&in_tx, &b).await;
                seen.batches.push(b.clone());
                after_then.push_str(&b);
                if want(&after_then) {
                    break;
                }
            }
            drop(in_tx);
            seen.end = Some(relay.await.unwrap());
            return seen;
        }
        panic!("{name}: no first frame in {READY_TRIES} tries of {FIRST_FRAME:?}");
    })
}

/// Answers each `sync` in `batch` like a client, or the desktop stops sending.
async fn answer_syncs(input: &tokio::sync::mpsc::Sender<String>, batch: &str) {
    for i in protocol::parse_all(batch).unwrap() {
        if i.opcode() == "sync" {
            let ts = i.arg(0).unwrap().to_string();
            let _ = input.send(protocol::encode("sync", &[&ts])).await;
        }
    }
}

fn key(keysym: u32) -> Vec<String> {
    let k = keysym.to_string();
    vec![
        protocol::encode("key", &[&k, "1"]),
        protocol::encode("key", &[&k, "0"]),
    ]
}

/// A drawing instruction and the frame it belongs to.
fn draws_a_frame(text: &str) -> bool {
    let ops: Vec<String> = protocol::parse_all(text)
        .map(|v| v.iter().map(|i| i.opcode().to_string()).collect())
        .unwrap_or_default();
    ops.iter()
        .any(|o| ["img", "blob", "png", "rect", "copy", "cfill", "jpeg"].contains(&o.as_str()))
        && ops.iter().any(|o| o == "sync")
}

#[test]
fn rdp_desktop_opens_a_tunnel_and_redraws_after_input() {
    if !enabled() {
        return;
    }
    // A key goes through, then a new display size: with display-update resizing the desktop
    // redraws at the new size, which a key alone on an idle desktop may not do.
    let seen = watch_tunnel(
        "Office RDP",
        |_| {
            let mut v = key(0xff0d); // Return
            v.push(protocol::encode("size", &["800", "600"]));
            v
        },
        draws_a_frame,
    );
    let ops = seen.opcodes();
    assert!(
        ops.contains(&"size".to_string()),
        "{:?}",
        &ops[..ops.len().min(30)]
    );
    assert!(ops.contains(&"sync".to_string()));
    // The tunnel's own instructions never reach the app; the web app did the handshake, so no
    // `ready` either.
    assert!(!ops.iter().any(|o| o.is_empty()));
    assert!(!ops.iter().any(|o| o == "ready"));
    assert_eq!(seen.end, Some(TunnelEnd::Closed));
}

#[test]
fn vnc_desktop_opens_a_tunnel_and_takes_a_key() {
    if !enabled() {
        return;
    }
    // A mouse move after the key: the desktop's pointer is drawn by the server.
    let seen = watch_tunnel(
        "Lab VNC",
        |_| {
            let mut v = key(0x78); // x
            v.push(protocol::encode("mouse", &["500", "400", "0"]));
            v.push(protocol::encode("mouse", &["520", "420", "0"]));
            v
        },
        |t| {
            protocol::parse_all(t)
                .map(|v| v.iter().any(|i| i.opcode() == "sync"))
                .unwrap_or(false)
        },
    );
    let ops = seen.opcodes();
    assert!(
        ops.contains(&"size".to_string()),
        "{:?}",
        &ops[..ops.len().min(30)]
    );
    assert!(draws_a_frame(&seen.all()));
    assert_eq!(seen.end, Some(TunnelEnd::Closed));
}

#[test]
fn ssh_terminal_opens_a_tunnel_and_echoes_a_key() {
    if !enabled() {
        return;
    }
    // A typed character echoes, which draws.
    let seen = watch_tunnel("Build SSH", |_| key(0x78), draws_a_frame);
    assert!(seen.opcodes().contains(&"sync".to_string()));
    assert_eq!(seen.end, Some(TunnelEnd::Closed));
}

#[test]
fn a_signed_out_token_cannot_open_a_tunnel() {
    if !enabled() {
        return;
    }
    let g = server(PASSWORD);
    let session = password_sign_in("ben", "ben-it-password");
    let conn = by_name(&g.connections(&session).unwrap(), "Office RDP").clone();
    g.sign_out(&session).unwrap();
    let rt = tokio::runtime::Runtime::new().unwrap();
    let end = rt.block_on(async {
        let params = TunnelParams {
            data_source: conn.data_source.clone(),
            connection: conn.id.clone(),
            width: 1024,
            height: 768,
            dpi: 96,
        };
        match g.open_tunnel(&session, &params).await {
            Err(e) => Err(e),
            Ok(t) => {
                let (_in_tx, in_rx) = tokio::sync::mpsc::channel(4);
                let (out_tx, mut out_rx) = tokio::sync::mpsc::channel(8);
                let relay = tokio::spawn(t.run(in_rx, out_tx, Control::new(Clipboard::Off)));
                while out_rx.recv().await.is_some() {}
                Ok(relay.await.unwrap())
            }
        }
    });
    // Either the upgrade is refused or the tunnel ends at once: both mean "sign in again".
    match end {
        Err(CoreError::SignInNeeded) | Ok(TunnelEnd::SignInNeeded) => {}
        other => panic!("expected sign-in needed, got {other:?}"),
    }
}

/// Final review I1: a connection only one session may hold, opened a second time while the
/// first is up, is refused "in use" (close 1008, reason 517), never read as an expired sign-in.
#[test]
fn a_connection_in_use_is_refused_in_plain_words_not_as_a_sign_in() {
    if !enabled() {
        return;
    }
    targets_ready();
    let session = password_sign_in("dana", "dana-it-password");
    let g = server(PASSWORD);
    let conn = by_name(&g.connections(&session).unwrap(), "Solo SSH").clone();
    let params = TunnelParams {
        data_source: conn.data_source.clone(),
        connection: conn.id.clone(),
        width: 1024,
        height: 768,
        dpi: 96,
    };
    let rt = tokio::runtime::Runtime::new().unwrap();
    rt.block_on(async {
        // The first holds the connection: wait until it draws, so the server counts it.
        let t = g.open_tunnel(&session, &params).await.unwrap();
        let (in_tx, in_rx) = tokio::sync::mpsc::channel(64);
        let (out_tx, mut out_rx) = tokio::sync::mpsc::channel(8);
        let first = tokio::spawn(t.run(in_rx, out_tx, Control::new(Clipboard::Off)));
        let mut all = String::new();
        let deadline = tokio::time::Instant::now() + FIRST_FRAME;
        while !draws_a_frame(&all) {
            let b = tokio::time::timeout_at(deadline, out_rx.recv())
                .await
                .expect("Solo SSH drew no first frame")
                .expect("Solo SSH ended before it drew");
            for i in protocol::parse_all(&b).unwrap() {
                if i.opcode() == "sync" {
                    let ts = i.arg(0).unwrap().to_string();
                    let _ = in_tx.send(protocol::encode("sync", &[&ts])).await;
                }
            }
            all.push_str(&b);
        }

        // The second, with the same sign-in: in use, and the sign-in still works after.
        let second = match g.open_tunnel(&session, &params).await {
            Err(e) => panic!("the upgrade itself was refused: {e}"),
            Ok(t) => {
                let (_in2, in_rx2) = tokio::sync::mpsc::channel(4);
                let (out_tx2, mut out_rx2) = tokio::sync::mpsc::channel(8);
                let relay = tokio::spawn(t.run(in_rx2, out_tx2, Control::new(Clipboard::Off)));
                while out_rx2.recv().await.is_some() {}
                relay.await.unwrap()
            }
        };
        assert_eq!(
            second,
            TunnelEnd::Ended("That connection is in use.".into())
        );
        assert!(!g.connections(&session).unwrap().is_empty());

        // Free the seat for the next run.
        drop(in_tx);
        drop(out_rx);
        assert_eq!(first.await.unwrap(), TunnelEnd::Closed);
    });
    g.sign_out(&session).unwrap();
}

/// The token went over the wire (the proxy logs the tunnel URL, server side); it must appear in
/// nothing the core hands the app: batches, endings, errors and their Debug forms.
#[test]
fn the_token_never_reaches_the_app() {
    if !enabled() {
        return;
    }
    let since = std::process::Command::new("date")
        .args(["-u", "+%Y-%m-%dT%H:%M:%SZ"])
        .output()
        .unwrap();
    let since = String::from_utf8(since.stdout).unwrap().trim().to_string();
    let seen = watch_tunnel("Build SSH", |_| key(0x78), draws_a_frame);
    let session = password_sign_in("ben", "ben-it-password");
    let g = server(PASSWORD);
    let bad = TunnelParams {
        data_source: "postgresql".into(),
        connection: "does-not-exist".into(),
        width: 1024,
        height: 768,
        dpi: 96,
    };
    let rt = tokio::runtime::Runtime::new().unwrap();
    let mut shown = vec![
        format!("{:?}", seen.end),
        seen.all(),
        format!("{session:?}"),
    ];
    rt.block_on(async {
        match g.open_tunnel(&session, &bad).await {
            Err(e) => shown.push(format!("{e} {e:?}")),
            Ok(t) => {
                shown.push(format!("{t:?}"));
                let (_in_tx, in_rx) = tokio::sync::mpsc::channel(4);
                let (out_tx, mut out_rx) = tokio::sync::mpsc::channel(8);
                let relay = tokio::spawn(t.run(in_rx, out_tx, Control::new(Clipboard::Off)));
                while let Some(b) = out_rx.recv().await {
                    shown.push(b);
                }
                shown.push(format!("{:?}", relay.await.unwrap()));
            }
        }
    });
    std::thread::sleep(Duration::from_millis(500));
    let log = std::process::Command::new("docker")
        .args(["logs", "--since", &since, "hopkeel-it-guac-tls-1"])
        .output()
        .unwrap();
    let log =
        String::from_utf8_lossy(&log.stdout).to_string() + &String::from_utf8_lossy(&log.stderr);
    let tokens: Vec<String> = log
        .lines()
        .filter_map(|l| l.split("websocket-tunnel?token=").nth(1))
        .map(|rest| rest.split(['&', ' ']).next().unwrap().to_string())
        .filter(|t| t.len() >= 16)
        .collect();
    assert!(!tokens.is_empty(), "the proxy log shows no tunnel token");
    for t in &tokens {
        for s in &shown {
            assert!(!s.contains(t.as_str()), "the token reached the app");
        }
    }
}

// ---- Frame-relay latency (G6) ----------------------------------------------------------------

/// Batches measured, at least; the budget for the 95th percentile.
const PERF_BATCHES: usize = 600;
const PERF_BUDGET: Duration = Duration::from_millis(16);

/// The `sync` timestamps in a batch, found without parsing its (possibly large) image data.
fn sync_stamps(batch: &str) -> Vec<&str> {
    batch
        .match_indices("4.sync,")
        .filter(|(at, _)| *at == 0 || batch.as_bytes()[at - 1] == b';')
        .filter_map(|(at, m)| {
            let rest = &batch[at + m.len()..];
            let (len, value) = rest.split_once('.')?;
            value.get(..len.parse::<usize>().ok()?)
        })
        .collect()
}

/// The 50th, 95th and 99th percentiles and the largest, nearest rank.
fn percentiles(mut v: Vec<Duration>) -> [Duration; 4] {
    v.sort();
    let at = |p: f64| {
        let rank = (p * v.len() as f64).ceil() as usize;
        v[rank.clamp(1, v.len()) - 1]
    };
    [at(0.50), at(0.95), at(0.99), v[v.len() - 1]]
}

fn ms(d: Duration) -> String {
    format!("{:.2}", d.as_secs_f64() * 1000.0)
}

/// `HOPKEEL_IT_GUAC=1 HOPKEEL_PERF=1 cargo test --release -p hopkeel-core --test it_guac
/// frame_relay -- --nocapture`, alone (the other tunnel tests load guacd). The RDP desktop
/// redraws while a terminal on it echoes typing at key-repeat speed. Measured per batch, from the WebSocket message holding its first
/// instruction to the consumer's receive: everything the core adds before the app's forwarder
/// takes the batch (framing, parsing, the frame hold, the bounded queue). The Tauri channel and
/// the webview are not in it.
#[test]
#[expect(clippy::print_stderr, reason = "the measurement is the test's output")]
fn frame_relay_latency_stays_within_a_frame() {
    if !enabled() || std::env::var("HOPKEEL_PERF").as_deref() != Ok("1") {
        return;
    }
    use hopkeel_core::guac::tunnel::{perf::Stamp, Flush, QUEUE};
    targets_ready();
    let session = password_sign_in("ben", "ben-it-password");
    let g = server(PASSWORD);
    let conn = by_name(&g.connections(&session).unwrap(), "Office RDP").clone();
    let rt = tokio::runtime::Runtime::new().unwrap();
    let samples: Vec<(Stamp, tokio::time::Instant)> = rt.block_on(async move {
        let params = TunnelParams {
            data_source: conn.data_source.clone(),
            connection: conn.id.clone(),
            width: 1024,
            height: 768,
            dpi: 96,
        };
        let t = g.open_tunnel(&session, &params).await.unwrap();
        let (in_tx, in_rx) = tokio::sync::mpsc::channel(64);
        // Shaped like the app's forwarder: the same bounded queue, read as soon as it can be.
        let (out_tx, mut out_rx) = tokio::sync::mpsc::channel(QUEUE);
        let (stamps_tx, mut stamps) = tokio::sync::mpsc::unbounded_channel();
        let relay = tokio::spawn(t.run(in_rx, out_tx, Control::timed(stamps_tx)));
        let deadline = tokio::time::Instant::now() + Duration::from_secs(120);
        let mut drawn = String::new();
        let mut input: Option<(
            tokio::task::JoinHandle<()>,
            tokio::sync::oneshot::Sender<()>,
        )> = None;
        let mut samples = vec![];
        while samples.len() < PERF_BATCHES {
            let b = match tokio::time::timeout_at(deadline, out_rx.recv()).await {
                Ok(Some(b)) => b,
                other => panic!("{} batches measured, then {other:?}", samples.len()),
            };
            let got = tokio::time::Instant::now();
            let stamp = stamps
                .try_recv()
                .expect("each batch is stamped before it is sent");
            for ts in sync_stamps(&b) {
                let _ = in_tx.send(protocol::encode("sync", &[ts])).await;
            }
            if input.is_some() {
                samples.push((stamp, got));
            } else {
                // Not measured: the first frame, and what the desktop sends before any input.
                drawn.push_str(&b);
                if draws_a_frame(&drawn) {
                    let (stop, stopped) = tokio::sync::oneshot::channel();
                    let typing = tokio::spawn(type_into_a_terminal(in_tx.clone(), stopped));
                    input = Some((typing, stop));
                }
            }
        }
        // Stop typing and close the terminal, still answering frames until it has.
        let (mut typing, stop) = input.unwrap();
        let _ = stop.send(());
        loop {
            tokio::select! {
                r = &mut typing => { r.unwrap(); break; }
                b = out_rx.recv() => {
                    let b = b.expect("the tunnel stays open while the terminal closes");
                    for ts in sync_stamps(&b) {
                        let _ = in_tx.send(protocol::encode("sync", &[ts])).await;
                    }
                }
            }
        }
        tokio::time::sleep(Duration::from_millis(500)).await;
        drop(in_tx);
        assert_eq!(relay.await.unwrap(), TunnelEnd::Closed);
        samples
    });

    let span = |f: fn(&Stamp, tokio::time::Instant) -> Duration| -> [Duration; 4] {
        percentiles(samples.iter().map(|(s, got)| f(s, *got)).collect())
    };
    let rows: [(&str, [Duration; 4]); 5] = [
        ("first message -> received", span(|s, got| got - s.first)),
        ("last message -> received", span(|s, got| got - s.last)),
        ("held for the frame", span(|s, _| s.deliver - s.first)),
        ("waited for queue room", span(|s, _| s.queued - s.deliver)),
        ("queue -> received", span(|s, got| got - s.queued)),
    ];
    let count = |w: Flush| samples.iter().filter(|(s, _)| s.why == w).count();
    let mut bytes: Vec<usize> = samples.iter().map(|(s, _)| s.bytes).collect();
    bytes.sort_unstable();
    let secs = (samples[samples.len() - 1].1 - samples[0].0.first).as_secs_f64();
    eprintln!(
        "frame relay: {} batches in {secs:.1} s ({} sync, {} cap, {} timer, {} end); bytes p50 {} max {}",
        samples.len(),
        count(Flush::Sync),
        count(Flush::Cap),
        count(Flush::Timer),
        count(Flush::End),
        bytes[bytes.len() / 2],
        bytes[bytes.len() - 1],
    );
    eprintln!(
        "{:<28} {:>8} {:>8} {:>8} {:>8}  (ms)",
        "", "p50", "p95", "p99", "max"
    );
    for (name, [p50, p95, p99, max]) in &rows {
        eprintln!(
            "{name:<28} {:>8} {:>8} {:>8} {:>8}",
            ms(*p50),
            ms(*p95),
            ms(*p99),
            ms(*max)
        );
    }
    let p95 = rows[0].1[1];
    assert!(
        p95 < PERF_BUDGET,
        "p95 {} ms is over the {PERF_BUDGET:?} budget",
        ms(p95)
    );
}

/// Sets the desktop's size, opens a terminal from its dock and types into it at key-repeat speed, 30 keys a
/// second, clearing the line now and then: each echo redraws. Ends when `stop` fires, closing the
/// terminal so the shared desktop is left as it was.
async fn type_into_a_terminal(
    input: tokio::sync::mpsc::Sender<String>,
    stop: tokio::sync::oneshot::Receiver<()>,
) {
    const CTRL: u32 = 0xffe3;
    let send = |msgs: Vec<String>| {
        let input = input.clone();
        async move {
            for m in msgs {
                let _ = input.send(m).await;
            }
        }
    };
    let clear_line = || {
        let mut v = vec![protocol::encode("key", &[&CTRL.to_string(), "1"])];
        v.extend(key(u32::from(b'u')));
        v.push(protocol::encode("key", &[&CTRL.to_string(), "0"]));
        v
    };
    // Another test may have left the desktop at another size: the launcher is placed for this one.
    send(vec![protocol::encode("size", &["1024", "768"])]).await;
    tokio::time::sleep(Duration::from_millis(2000)).await;
    // The dock's terminal launcher, at the bottom of the 1024x768 desktop: the pointer comes in
    // from above, as a hand would, or the dock may not take the click.
    for (y, buttons) in [("700", "0"), ("744", "0"), ("744", "1"), ("744", "0")] {
        send(vec![protocol::encode("mouse", &["438", y, buttons])]).await;
        tokio::time::sleep(Duration::from_millis(150)).await;
    }
    tokio::time::sleep(Duration::from_millis(1500)).await;
    let mut tick = tokio::time::interval(Duration::from_millis(33));
    tokio::pin!(stop);
    for n in 0u32.. {
        tokio::select! {
            _ = &mut stop => break,
            _ = tick.tick() => {}
        }
        if n % 60 == 59 {
            send(clear_line()).await;
        } else {
            send(key(u32::from(b'a') + n % 26)).await;
        }
    }
    send(clear_line()).await;
    for c in "exit\r".bytes() {
        let k = if c == b'\r' { 0xff0d } else { u32::from(c) };
        send(key(k)).await;
    }
}
