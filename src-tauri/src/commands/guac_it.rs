//! The single sign-on window end to end, in a real window (M3b G2): the app's own sign-in flow
//! opens the window at the fixture's Keycloak, the test types into Keycloak's form inside that
//! window, and the flow must come back signed in, with the Guacamole server's page never
//! requested (the TLS proxy's access log shows every path asked for).
//!
//! Needs the Guacamole fixture (`HOPKEEL_IT_GUAC=1 scripts/it-up.sh`), `HOPKEEL_IT_GUAC=1`, and
//! a display; Linux only (it reaches into WebKitGTK to trust the fixture's certificate for
//! `localhost`, test code only). Run it alone: one Tauri event loop per process.
//! `HOPKEEL_IT_GUAC=1 cargo test -p hopkeel guac_it -- --test-threads=1`
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use hopkeel_core::guac::servers::Servers;
use tauri::Manager;

use super::*;
use crate::state::Emitter;

const OPENID: &str = "https://localhost:9442/";
const SAML: &str = "https://localhost:9443/";

fn ca_dir() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../tests/fixtures/gitea/ca")
}

#[expect(
    clippy::print_stderr,
    reason = "tells the developer why the test was skipped"
)]
fn enabled() -> bool {
    let fixture = std::env::var("HOPKEEL_IT_GUAC").as_deref() == Ok("1");
    let display =
        std::env::var_os("DISPLAY").is_some() || std::env::var_os("WAYLAND_DISPLAY").is_some();
    if !(fixture && display && cfg!(target_os = "linux")) {
        eprintln!("skipping: needs HOPKEEL_IT_GUAC=1, the Guacamole fixture and a display (Linux)");
    }
    fixture && display && cfg!(target_os = "linux")
}

#[derive(Default)]
struct Events(Mutex<Vec<GuacEvent>>);

impl Emitter for Events {
    fn prompt(&self, _: &crate::commands::prompt::PromptRequest) {}
    fn guac(&self, e: &GuacEvent) {
        guard(&self.0).push(e.clone());
    }
}

/// Every request the sign-in window made through the TLS proxy since `since` (RFC 3339), by
/// path. The core's REST calls and tunnels send `User-Agent: hopkeel`; the window sends its
/// browser's. (Telling them apart matters: nginx logs a WebSocket when it closes, which can be
/// after an earlier test has finished.)
fn window_paths(since: &str) -> Vec<String> {
    let out = std::process::Command::new("docker")
        .args(["logs", "--since", since, "hopkeel-it-guac-tls-1"])
        .output()
        .unwrap();
    let text =
        String::from_utf8_lossy(&out.stdout).to_string() + &String::from_utf8_lossy(&out.stderr);
    text.lines()
        .filter_map(|l| {
            // Combined format: … "METHOD PATH PROTO" status bytes "referer" "user agent"
            let quoted: Vec<&str> = l.split('"').collect();
            let req = quoted.get(1)?;
            let agent = quoted.get(5)?;
            if *agent == "hopkeel" {
                return None;
            }
            req.split(' ').nth(1).map(str::to_string)
        })
        .collect()
}

/// Trusts the fixture's server certificate for `localhost` in this window's web context, then
/// reloads (the first load failed on it). Test code only.
#[cfg(target_os = "linux")]
fn trust_fixture(w: &tauri::WebviewWindow) {
    let pem = std::fs::read_to_string(ca_dir().join("server.pem")).unwrap();
    w.with_webview(move |pw| {
        use webkit2gtk::{WebContextExt, WebViewExt};
        let view = pw.inner();
        let cert = webkit2gtk::gio::TlsCertificate::from_pem(&pem).unwrap();
        if let Some(ctx) = view.context() {
            ctx.allow_tls_certificate_for_host(&cert, "localhost");
        }
        view.reload();
    })
    .unwrap();
}

#[cfg(not(target_os = "linux"))]
fn trust_fixture(_: &tauri::WebviewWindow) {}

/// Types into Keycloak's login form in the sign-in window until the window goes away.
async fn drive_keycloak(app: tauri::AppHandle, label: String, user: &'static str) {
    let deadline = Instant::now() + Duration::from_secs(60);
    let w = loop {
        if let Some(w) = app.get_webview_window(&label) {
            break w;
        }
        assert!(Instant::now() < deadline, "the sign-in window never opened");
        tokio::time::sleep(Duration::from_millis(50)).await;
    };
    // Out of the way on a shared desktop; WebKit keeps loading.
    let _ = w.hide();
    trust_fixture(&w);
    let js = format!(
        "(() => {{ const u = document.getElementById('username'); \
           const p = document.getElementById('password'); \
           if (u && p && !window.__typed) {{ window.__typed = 1; u.value = '{user}'; \
           p.value = '{user}-it-password'; u.form.submit(); }} }})()"
    );
    while app.get_webview_window(&label).is_some() && Instant::now() < deadline {
        let _ = w.eval(&js);
        tokio::time::sleep(Duration::from_millis(300)).await;
    }
}

/// Runs `body` inside a real Tauri app (Wry) on this thread, and returns what it returned.
/// One per process: GTK has one event loop.
fn with_app<T: Send + 'static>(
    body: impl FnOnce(tauri::AppHandle) -> std::pin::Pin<Box<dyn std::future::Future<Output = T> + Send>>
        + Send
        + 'static,
) -> T {
    let mut ctx = tauri::generate_context!();
    // No main window: only the sign-in window under test.
    ctx.config_mut().app.windows.clear();
    let app = tauri::Builder::default().any_thread().build(ctx).unwrap();
    let (tx, rx) = std::sync::mpsc::channel();
    let handle = app.handle().clone();
    tauri::async_runtime::spawn(async move {
        let out = body(handle.clone()).await;
        let _ = tx.send(out);
        handle.exit(0);
    });
    app.run_return(|_, ev| {
        // Closing the sign-in window (the only one) must not end the app before the test does.
        if let tauri::RunEvent::ExitRequested {
            code: None, api, ..
        } = ev
        {
            api.prevent_exit();
        }
    });
    rx.recv().unwrap()
}

fn state(dir: &std::path::Path) -> Arc<AppState> {
    let mut s = AppState::new(dir.join("data"));
    s.paths.guac_signin = dir.join("guac-signin");
    s.guac.test_ca = Some(std::fs::read_to_string(ca_dir().join("ca.pem")).unwrap());
    // The window stays a moment after its finish: a return that wasn't cancelled would load
    // and show in the proxy's log, for OpenID too (review M7).
    s.guac.hold_window = Duration::from_millis(1500);
    Arc::new(s)
}

/// Signs in to the fixture server at `url` as `user` through the window; returns the server's
/// entry once checked.
async fn sign_in_through_the_window(
    app: &tauri::AppHandle,
    st: &Arc<AppState>,
    url: &str,
    user: &'static str,
) -> std::result::Result<(), String> {
    let entry = Servers::in_dir(&st.paths.root)
        .add("Fixture", url)
        .map_err(|e| e.to_string())?;
    let events = Events::default();
    let driver =
        tauri::async_runtime::spawn(drive_keycloak(app.clone(), signin_label(entry.id), user));
    let r = sign_in(app, st, &events, entry.id, vec![]).await;
    let _ = driver.await;
    let got = r.map_err(|e| format!("{url}: {} {}", e.kind, e.message))?;
    let want = GuacSignIn::SignedIn {
        username: user.into(),
    };
    if got != want {
        return Err(format!("{url}: {got:?}"));
    }
    // The session works: its connection list comes back.
    let session = st
        .guac
        .sessions
        .session(entry.id)
        .map_err(|e| e.to_string())?;
    let server = st.guac_client(&entry).map_err(|e| e.message)?;
    let list = tauri::async_runtime::spawn_blocking(move || server.connections(&session))
        .await
        .map_err(|e| e.to_string())?
        .map_err(|e| e.to_string())?;
    if list.is_empty() {
        return Err(format!("{url}: no connections"));
    }
    // Events: signing in, then signed in. They hold a state and a user name, nothing else.
    let kinds: Vec<_> = guard(&events.0).iter().map(|e| e.state.clone()).collect();
    if kinds
        != [
            GuacSignInState::SigningIn,
            GuacSignInState::SignedIn {
                username: user.into(),
            },
        ]
    {
        return Err(format!("{url}: events {kinds:?}"));
    }
    // The window's data is gone ("Stay signed in" is off).
    if st.paths.guac_signin.join(entry.id.to_string()).exists() {
        return Err(format!("{url}: the window's data was kept"));
    }
    Ok(())
}

fn now_rfc3339() -> String {
    let out = std::process::Command::new("date")
        .args(["-u", "+%Y-%m-%dT%H:%M:%SZ"])
        .output()
        .unwrap();
    String::from_utf8(out.stdout).unwrap().trim().to_string()
}

#[test]
fn single_sign_on_in_the_real_window_never_loads_the_server_page() {
    if !enabled() {
        return;
    }
    let d = tempfile::tempdir().unwrap();
    let st = state(d.path());
    let since = now_rfc3339();
    let s2 = st.clone();
    let results = with_app(move |app| {
        Box::pin(async move {
            vec![
                sign_in_through_the_window(&app, &s2, OPENID, "olivia").await,
                sign_in_through_the_window(&app, &s2, SAML, "sam").await,
            ]
        })
    });
    for r in &results {
        assert!(r.is_ok(), "{results:?}");
    }
    // The servers' own pages never loaded: everything the window asked of the proxy since the
    // start is Keycloak's, or the identity provider's POST to the SAML callback.
    std::thread::sleep(Duration::from_millis(500));
    let paths = window_paths(&since);
    assert!(paths.iter().any(|p| p.starts_with("/realms/")), "{paths:?}");
    let stray: Vec<_> = paths
        .iter()
        .filter(|p| {
            !(p.starts_with("/realms/")
                || p.starts_with("/resources/")
                || p.as_str() == "/api/ext/saml/callback")
        })
        .collect();
    assert!(stray.is_empty(), "the window asked for: {stray:?}");
}
