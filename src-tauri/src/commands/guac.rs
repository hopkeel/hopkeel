//! Remote desktop through an Apache Guacamole server (M3b): the device-local server list, signing
//! in (a form for password servers, the single sign-on window for SSO ones), and the tunnel relay.
//!
//! - **Token in Rust only (M3b-R1).** The auth token and the identity provider's `id_token` or
//!   `state` never reach the webview, a log or the disk. Events and command results carry the
//!   sign-in state and user name only.
//! - **The sign-in window (M3b-R2, M3b-R9).** A separate window with no IPC (no capability
//!   names its label, and its pages are remote), its own data directory, and nothing of ours
//!   injected. Every navigation goes through [`ReturnWatch`]; the return to the server is
//!   cancelled before it loads, so the server's page never runs, and the answer is exchanged
//!   here. Its title names the identity provider's host.
//! - **The tunnel (M3b-R4).** Opened in core; batches go to the tab over a raw `Channel` with
//!   the terminal's credit flow control (`guac_ack`), so a slow tab holds the server back.
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use hopkeel_core::guac::servers::{Clipboard, ServerEntry, Servers};
use hopkeel_core::guac::sessions::{Attempt, Finished, SignInState};
use hopkeel_core::guac::signin::{Finish, Nav, ReturnWatch};
use hopkeel_core::guac::tunnel::{self, TunnelEnd, TunnelParams};
use hopkeel_core::guac::{
    Connection, Field, FieldKind, Protocol, Server, Session, SignIn, SsoRedirect,
};
use hopkeel_core::model::EntityId;
use hopkeel_core::CoreError;
use secrecy::SecretString;
use serde::{Deserialize, Serialize};
use specta::Type;
use tauri::ipc::Channel;
use tauri::{AppHandle, Manager, Runtime, State};
use tokio::sync::mpsc;

use super::session::{Credit, RawBytes};
use crate::error::{AppError, Result};
use crate::state::{guard, parse_id, AppState, Emitter};

/// The event name for [`GuacEvent`], sent to the main window only.
pub const GUAC_EVENT: &str = "guac";
/// A single sign-on not finished in this long is cancelled.
pub const SIGNIN_TIMEOUT: Duration = Duration::from_secs(5 * 60);
/// The sign-in window's label prefix. No capability names it, so it has no IPC.
pub const SIGNIN_LABEL: &str = "guac-signin-";
/// Tab input waiting for the tunnel before `guac_send` waits too.
const INPUT_QUEUE: usize = 64;

/// What the app keeps for remote desktop: sign-ins and open tunnels, in memory only.
#[derive(Default)]
pub struct Guac {
    sessions: hopkeel_core::guac::sessions::Sessions,
    /// One client per server address, reused by sign-in, connection lists and tunnels.
    clients: Mutex<HashMap<String, Arc<Server>>>,
    tunnels: Mutex<HashMap<String, Live>>,
    /// Each server's clipboard setting, once changed on this run. Read and written only with
    /// `tunnels` held, so a tunnel starts with the toggle as it is when it is added, however
    /// long it took to connect (final review M1, N4). A server not in it has its file value.
    share: Mutex<HashMap<EntityId, Clipboard>>,
    /// Tests trust the fixture CA; the app trusts what the OS trusts (M3b-R3).
    #[cfg(test)]
    pub(crate) test_ca: Option<String>,
    /// Tests keep the sign-in window open this long after its finish, so a return that
    /// wasn't cancelled would have time to reach the server (and show in its log).
    #[cfg(test)]
    pub(crate) hold_window: Duration,
}

/// An open tunnel: where tab input goes, its unacked output, and its close. Dropping it (a
/// close, sign-out, server removal or page reload) ends the tunnel, even one held back by a
/// tab that stopped acking (review I1).
struct Live {
    server: EntityId,
    input: mpsc::Sender<String>,
    credit: Arc<Credit>,
    control: tunnel::Control,
}

impl Drop for Live {
    fn drop(&mut self) {
        self.control.close();
    }
}

// ---- What the UI sees ----------------------------------------------------------------------

/// A server's sign-in state. Holds no token.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Type)]
#[serde(tag = "kind")]
pub enum GuacSignInState {
    SignedOut,
    SigningIn,
    SignedIn {
        username: String,
    },
    /// Signed in earlier, but the server no longer accepts it.
    SignInNeeded,
}

impl From<SignInState> for GuacSignInState {
    fn from(s: SignInState) -> Self {
        match s {
            SignInState::SignedOut => Self::SignedOut,
            SignInState::SigningIn => Self::SigningIn,
            SignInState::SignedIn { username } => Self::SignedIn { username },
            SignInState::SignInNeeded => Self::SignInNeeded,
        }
    }
}

/// A server in the device-local list, with its sign-in state.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Type)]
pub struct GuacServer {
    pub id: String,
    pub name: String,
    pub url: String,
    pub stay_signed_in: bool,
    pub clipboard: GuacClipboard,
    /// Whether "Stay signed in" can be offered on this device: not on macOS before 14, which
    /// can't keep a sign-in's cookies apart from the app's (every sign-in is private there).
    pub can_stay_signed_in: bool,
    pub state: GuacSignInState,
}

/// What adding a server gave: the server, and whether this call added it (false: it was
/// already listed at that address, and undoing this add must leave it).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Type)]
pub struct GuacAdded {
    pub server: GuacServer,
    pub added: bool,
}

/// Which way clipboard text passes between this computer and a server's desktops (M3b-R7, G7).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Type)]
pub enum GuacClipboard {
    Off,
    /// Remote desktop to this computer only.
    ToThisComputer,
    /// This computer to the remote desktop only.
    ToRemote,
    Both,
}

impl From<Clipboard> for GuacClipboard {
    fn from(c: Clipboard) -> Self {
        match c {
            Clipboard::Off => Self::Off,
            Clipboard::ToThisComputer => Self::ToThisComputer,
            Clipboard::ToRemote => Self::ToRemote,
            Clipboard::Both => Self::Both,
        }
    }
}

impl From<GuacClipboard> for Clipboard {
    fn from(c: GuacClipboard) -> Self {
        match c {
            GuacClipboard::Off => Self::Off,
            GuacClipboard::ToThisComputer => Self::ToThisComputer,
            GuacClipboard::ToRemote => Self::ToRemote,
            GuacClipboard::Both => Self::Both,
        }
    }
}

/// A server's sign-in changed (sent to the main window only).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Type)]
pub struct GuacEvent {
    pub server_id: String,
    pub state: GuacSignInState,
}

/// A field a password server asks for. The form is the UI's (G4).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Type)]
pub struct GuacField {
    /// The name to answer with.
    pub name: String,
    pub kind: GuacFieldKind,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Type)]
#[serde(tag = "kind")]
pub enum GuacFieldKind {
    Username,
    Password,
    /// A one-time code from an authenticator app.
    Code,
    /// A one-time code from a key the user hasn't added to an app yet. The key itself is not
    /// sent here: showing it needs its own ruling (G4).
    Enrol {
        digits: u32,
        period: u32,
        issuer: Option<String>,
    },
}

/// One answer to a [`GuacField`]. The value is wrapped in a `SecretString` on arrival.
#[derive(Deserialize, Type)]
pub struct GuacAnswer {
    pub name: String,
    pub value: String,
}

/// How a sign-in ended.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Type)]
#[serde(tag = "kind")]
pub enum GuacSignIn {
    SignedIn {
        username: String,
    },
    /// The server needs these fields (answer all of them, with those already given).
    Needs {
        fields: Vec<GuacField>,
    },
}

/// How a server signs people in, as the app can tell without signing in.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Type)]
#[serde(tag = "kind")]
pub enum GuacMethod {
    /// A user name and password (and maybe a one-time code), in the app's own form.
    Password,
    /// Single sign-on at this identity provider host, in the sign-in window.
    SingleSignOn { idp_host: String },
    /// The server let the app in without asking (anonymous access).
    Open,
}

/// The method a first, empty sign-in round shows. A server that let the app straight in hands
/// back its session, so the caller signs that out.
fn method(first: SignIn) -> (GuacMethod, Option<Session>) {
    match first {
        SignIn::Done(session) => (GuacMethod::Open, Some(session)),
        SignIn::Needs(_) => (GuacMethod::Password, None),
        SignIn::Redirect { sso, .. } => (
            GuacMethod::SingleSignOn {
                idp_host: sso.idp_host,
            },
            None,
        ),
    }
}

/// A connection the signed-in user may open.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Type)]
pub struct GuacConnection {
    pub id: String,
    pub data_source: String,
    pub name: String,
    /// `rdp`, `vnc`, `ssh` or the server's own name for another protocol.
    pub protocol: String,
    /// The connection groups above it, outermost first.
    pub groups: Vec<String>,
    /// Sessions open on it now, anyone's, as the server counts them; null when unknown.
    pub active: Option<u32>,
    /// The names of its shared views the user may read. The app can't open one yet.
    pub shared_views: Vec<String>,
    /// A pool and how many members it has: the server opens whichever is free. `id` is the
    /// pool's, so the app can't open it as a connection yet. Null for a connection.
    pub pool: Option<u32>,
}

impl From<Connection> for GuacConnection {
    fn from(c: Connection) -> Self {
        let protocol = match c.protocol {
            Protocol::Rdp => "rdp".into(),
            Protocol::Vnc => "vnc".into(),
            Protocol::Ssh => "ssh".into(),
            Protocol::Other(p) => p,
        };
        Self {
            id: c.id,
            data_source: c.data_source,
            name: c.name,
            protocol,
            groups: c.groups,
            active: c.active,
            shared_views: c.shared_views,
            pool: c.pool,
        }
    }
}

/// A tunnel's end, after its last data.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Type)]
#[serde(tag = "kind")]
pub enum GuacTunnelEvent {
    /// The tab closed it.
    Closed,
    /// The desktop or the server chose to end it; a sentence for the user. Never retried.
    Ended { message: String },
    /// Nobody chose to end it (the network, a quiet or failed server, an unreachable desktop); a
    /// sentence for the user. The tab may try once more.
    Dropped { message: String },
    /// The server no longer accepts the sign-in.
    SignInNeeded,
}

impl From<TunnelEnd> for GuacTunnelEvent {
    fn from(e: TunnelEnd) -> Self {
        match e {
            TunnelEnd::Closed => Self::Closed,
            TunnelEnd::Ended(message) => Self::Ended { message },
            TunnelEnd::Dropped(message) => Self::Dropped { message },
            TunnelEnd::SignInNeeded => Self::SignInNeeded,
        }
    }
}

// ---- Errors in plain words -----------------------------------------------------------------

pub(crate) fn cancelled() -> AppError {
    AppError::new("Cancelled", "Sign-in was cancelled")
}

pub(crate) fn expired() -> AppError {
    AppError::new("SignInExpired", "The sign-in expired. Try again.")
}

/// The server refused the answer the identity provider at `idp_host` sent back for `field`.
/// Guacamole answers a spent answer and a bad one alike, so the field decides (final review
/// M3): a SAML `state` comes from the server's own callback a moment before, so a refusal means
/// it was spent or expired; an OpenID `id_token` carries a fresh nonce used once, so a refusal
/// is most likely the server's single sign-on set-up (a missing user name claim, say).
fn exchange_refused(field: &str, idp_host: &str) -> AppError {
    if field == "state" {
        return expired();
    }
    AppError::new(
        "AuthFailed",
        format!(
            "The server didn't accept the sign-in from {idp_host}. Ask its administrator to \
             check the single sign-on settings."
        ),
    )
}

/// The single sign-on window's ending as an error, or the answer to exchange.
fn sso_ending(f: Finish) -> std::result::Result<(String, SecretString), AppError> {
    match f {
        Finish::Answer { field, value } => Ok((field, value)),
        Finish::Refused(Some(said)) => Err(AppError::new(
            "AuthFailed",
            format!("The identity provider refused the sign-in: {said}"),
        )),
        Finish::Refused(None) => Err(AppError::new(
            "AuthFailed",
            "The identity provider refused the sign-in.",
        )),
        Finish::NotAccepted => Err(AppError::new(
            "AuthFailed",
            "The single sign-on was not accepted.",
        )),
    }
}

// ---- The sign-in window --------------------------------------------------------------------

/// `guac-signin-<server id>`.
#[must_use]
pub fn signin_label(id: EntityId) -> String {
    format!("{SIGNIN_LABEL}{id}")
}

/// The window title: the server's name, and where the user is typing their password
/// (M3b-R9 part 2), so a server that sends them to a look-alike host shows it.
#[must_use]
pub fn signin_title(server_name: &str, idp_host: &str) -> String {
    format!("Sign in to {server_name} — at {idp_host}")
}

/// The title for a page the window loaded: the host the user is typing at now, which moves when
/// the first identity provider hands over to another (final review M4). `None` for a page
/// with no host (`about:blank`): the title stays.
#[must_use]
pub fn page_title(server_name: &str, url: &tauri::Url) -> Option<String> {
    if url.scheme() != "https" {
        return None;
    }
    url.host_str().map(|h| signin_title(server_name, h))
}

/// `<root>/<server id>/<idp host>`: the window's data, kept per identity provider host so
/// "Stay signed in" never hands one host's cookies to another.
///
/// Errors: `InvalidInput` for a host that isn't a plain DNS name or address.
pub fn signin_dir(root: &Path, id: EntityId, idp_host: &str) -> Result<PathBuf> {
    let ok = !idp_host.is_empty()
        && idp_host.len() <= 253
        && idp_host != "."
        && idp_host != ".."
        && idp_host
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '[' | ']' | ':'));
    if !ok {
        return Err(AppError::invalid(
            "the single sign-on host isn't a plain host name",
        ));
    }
    // ':' and brackets (an IPv6 address) are not safe in every file system.
    let host: String = idp_host
        .chars()
        .map(|c| if matches!(c, '[' | ']' | ':') { '_' } else { c })
        .collect();
    Ok(root.join(id.to_string()).join(host))
}

/// Removes every kept sign-in folder except the hosts of servers that stay signed in. Returns
/// the macOS data stores of the folders removed (one per server and identity provider host),
/// for [`forget_stores`]. Best effort: run at startup, and after a server is removed or stops
/// staying signed in.
#[must_use]
pub fn sweep(root: &Path, servers: &[ServerEntry]) -> Vec<[u8; 16]> {
    let mut stores = vec![];
    let Ok(dirs) = std::fs::read_dir(root) else {
        return stores;
    };
    for d in dirs.flatten() {
        let name = d.file_name();
        let keep = servers
            .iter()
            .any(|s| s.stay_signed_in && name.to_str() == Some(s.id.to_string().as_str()));
        if keep {
            continue;
        }
        if let Some(id) = name.to_str().and_then(|n| n.parse::<EntityId>().ok()) {
            for host in std::fs::read_dir(d.path()).into_iter().flatten().flatten() {
                if let Some(h) = host.file_name().to_str() {
                    stores.push(data_store_id(id, h));
                }
            }
        }
        // Best effort: a folder another run still holds goes next time.
        let _ = std::fs::remove_dir_all(d.path());
    }
    stores
}

/// The data store a kept sign-in uses on macOS 14+ (WKWebView has no data directory): a
/// version 8 UUID from the server id and the identity provider host's folder name, so each
/// pair has its own store and can be wiped alone (review I3). Other platforms keep the data in
/// the folder itself.
pub(crate) fn data_store_id(id: EntityId, host_dir: &str) -> [u8; 16] {
    use sha2::Digest;
    let mut h = sha2::Sha256::new();
    h.update(b"hopkeel guac sign-in store\0");
    h.update(id.to_string().as_bytes());
    h.update(b"\0");
    h.update(host_dir.as_bytes());
    let digest = h.finalize();
    let mut u = [0u8; 16];
    u.copy_from_slice(&digest[..16]);
    u[6] = (u[6] & 0x0f) | 0x80;
    u[8] = (u[8] & 0x3f) | 0x80;
    u
}

/// Deletes macOS data stores [`sweep`] reported. Best effort, in the background; nothing to do
/// elsewhere.
pub fn forget_stores<R: Runtime>(app: &AppHandle<R>, stores: Vec<[u8; 16]>) {
    #[cfg(target_vendor = "apple")]
    for s in stores {
        let app = app.clone();
        tauri::async_runtime::spawn(async move {
            // Best effort: one that is still in use goes at the next sweep.
            let _ = app.remove_data_store(s).await;
        });
    }
    #[cfg(not(target_vendor = "apple"))]
    let _ = (app, stores);
}

/// Whether this device can keep a sign-in window's cookies apart per server and identity
/// provider host, for "Stay signed in": Linux and Windows by data directory, macOS 14 and
/// later by a data store of its own. Before macOS 14 every sign-in is private browsing.
#[must_use]
pub fn can_stay_signed_in() -> bool {
    stay_supported(cfg!(target_os = "macos"), macos_major())
}

fn stay_supported(macos: bool, major: Option<u32>) -> bool {
    !macos || major.is_some_and(|m| m >= 14)
}

/// The running macOS's major version; `None` elsewhere or when it can't be read (which then
/// counts as too old: private browsing is the safe side).
fn macos_major() -> Option<u32> {
    #[cfg(target_os = "macos")]
    {
        let plist =
            std::fs::read_to_string("/System/Library/CoreServices/SystemVersion.plist").ok()?;
        product_major(&plist)
    }
    #[cfg(not(target_os = "macos"))]
    None
}

/// The major version in a `SystemVersion.plist`'s `ProductVersion`.
#[cfg(any(target_os = "macos", test))]
fn product_major(plist: &str) -> Option<u32> {
    let after = plist.split("<key>ProductVersion</key>").nth(1)?;
    let value = after.split("<string>").nth(1)?.split("</string>").next()?;
    value.trim().split('.').next()?.parse().ok()
}

/// The window's navigation rule: [`ReturnWatch`] decides; a finish is handed to the waiting
/// sign-in (the first one only) and its navigation is cancelled. Runs on the UI thread, so it
/// only decides and hands over. Never logs the URL: it may carry the token. The waiting sign-in
/// shares `watch`, to read the last address it refused.
pub(crate) fn navigation_rule(
    watch: Arc<Mutex<ReturnWatch>>,
    tx: mpsc::Sender<Finish>,
) -> impl Fn(&tauri::Url) -> bool + Send + 'static {
    move |url| match guard(&watch).check(url) {
        Nav::Allow => true,
        Nav::Block => false,
        Nav::Finish(f) => {
            // The watch finishes once; a full channel can't happen with capacity 1.
            let _ = tx.try_send(f);
            false
        }
    }
}

/// Opens the sign-in window at the identity provider. It gets no capability (none names
/// `guac-signin-*`), opens no new windows, downloads nothing, and keeps its data in `dir`;
/// with "Stay signed in" off it is private browsing as well (nothing written), and `dir` is
/// wiped on close.
pub(crate) fn open_signin_window<R: Runtime, M: Manager<R>>(
    m: &M,
    entry: &ServerEntry,
    sso: &SsoRedirect,
    dir: PathBuf,
    nav: impl Fn(&tauri::Url) -> bool + Send + 'static,
) -> Result<tauri::WebviewWindow<R>> {
    let url: tauri::Url = sso
        .url
        .parse()
        .map_err(|_| AppError::new("Guac", "the single sign-on address can't be opened"))?;
    let stay = entry.stay_signed_in && can_stay_signed_in();
    let mut b = tauri::WebviewWindowBuilder::new(
        m,
        signin_label(entry.id),
        tauri::WebviewUrl::External(url),
    )
    .title(signin_title(&entry.name, &sso.idp_host))
    .inner_size(480.0, 680.0)
    .min_inner_size(360.0, 480.0)
    .center()
    .focused(true)
    .incognito(!stay);
    if stay {
        // macOS keeps the data in its own store (no data directory there); the folder still
        // marks the pair, so the sweep knows which store to delete.
        let host_dir = dir.file_name().and_then(|n| n.to_str()).unwrap_or_default();
        b = b.data_store_identifier(data_store_id(entry.id, host_dir));
        let _ = std::fs::create_dir_all(&dir);
    }
    let name = entry.name.clone();
    b.data_directory(dir)
        .on_navigation(nav)
        // The main frame only: the title names the page the user is typing on (final review
        // M4), never a frame inside it.
        .on_page_load(move |w, p| {
            if let Some(t) = page_title(&name, p.url()) {
                // Best effort: a window that is closing has no title to keep.
                let _ = w.set_title(&t);
            }
        })
        .on_new_window(|_, _| tauri::webview::NewWindowResponse::Deny)
        .on_download(|_, _| false)
        .build()
        .map_err(|e| AppError::new("Internal", format!("the sign-in window didn't open: {e}")))
}

// ---- AppState ------------------------------------------------------------------------------

impl AppState {
    fn guac_servers_file(&self) -> Servers {
        Servers::in_dir(&self.paths.root)
    }

    fn guac_entry(&self, id: EntityId) -> Result<ServerEntry> {
        Ok(self.guac_servers_file().get(id)?)
    }

    /// The client for `entry`'s address, built once.
    fn guac_client(&self, entry: &ServerEntry) -> Result<Arc<Server>> {
        let mut clients = guard(&self.guac.clients);
        if let Some(c) = clients.get(&entry.url) {
            return Ok(c.clone());
        }
        #[cfg(test)]
        let s = match &self.guac.test_ca {
            Some(ca) => Server::with_test_ca(&entry.url, ca)?,
            None => Server::new(&entry.url)?,
        };
        #[cfg(not(test))]
        let s = Server::new(&entry.url)?;
        let s = Arc::new(s);
        clients.insert(entry.url.clone(), s.clone());
        Ok(s)
    }

    fn guac_emit(&self, emitter: &dyn Emitter, id: EntityId) {
        emitter.guac(&GuacEvent {
            server_id: id.to_string(),
            state: self.guac.sessions.state(id).into(),
        });
    }

    /// A REST or tunnel call made with `session` said it is gone: forget it (if it is still
    /// the one held) and tell the UI.
    fn guac_expired(&self, emitter: &dyn Emitter, id: EntityId, session: &Arc<Session>) {
        if self.guac.sessions.expired(id, session) {
            self.guac_emit(emitter, id);
        }
    }

    pub fn guac_list(&self) -> Result<Vec<GuacServer>> {
        Ok(self
            .guac_servers_file()
            .list()?
            .into_iter()
            .map(|s| GuacServer {
                id: s.id.to_string(),
                state: self.guac.sessions.state(s.id).into(),
                name: s.name,
                url: s.url,
                stay_signed_in: s.stay_signed_in,
                clipboard: s.clipboard.into(),
                can_stay_signed_in: can_stay_signed_in(),
            })
            .collect())
    }

    /// Returns the macOS data stores to forget (see [`sweep`]).
    pub fn guac_set_options(
        &self,
        id: EntityId,
        stay_signed_in: Option<bool>,
        clipboard: Option<Clipboard>,
    ) -> Result<Vec<[u8; 16]>> {
        if stay_signed_in == Some(true) && !can_stay_signed_in() {
            return Err(AppError::invalid(
                "\"Stay signed in\" needs macOS 14 or later",
            ));
        }
        let file = self.guac_servers_file();
        // A clipboard change writes the file, the flag and the open tunnels in one hold of
        // `tunnels`, so two quick toggles can't leave the file and the flag disagreeing.
        let tunnels = clipboard.map(|_| guard(&self.guac.tunnels));
        file.update(id, |e| {
            if let Some(v) = stay_signed_in {
                e.stay_signed_in = v;
            }
            if let Some(v) = clipboard {
                e.clipboard = v;
            }
        })?;
        if let (Some(mode), Some(tunnels)) = (clipboard, tunnels) {
            // Open sessions follow the toggle at once (each new clipboard stream reads it), and
            // so does a tunnel still connecting, which reads `share` when it is added.
            guard(&self.guac.share).insert(id, mode);
            for t in tunnels.values().filter(|t| t.server == id) {
                t.control.set_clipboard(mode);
            }
        }
        if stay_signed_in == Some(false) {
            return Ok(sweep(&self.paths.guac_signin, &file.list()?));
        }
        Ok(vec![])
    }

    /// Closes `id`'s tunnels (their tabs get `Closed`).
    fn guac_close_server_tunnels(&self, id: EntityId) {
        guard(&self.guac.tunnels).retain(|_, t| t.server != id);
    }

    pub fn guac_sign_out_local(&self, id: EntityId) -> Option<Arc<Session>> {
        // The session first: a tunnel still connecting then finds it gone (`guac_add_tunnel`).
        let session = self.guac.sessions.sign_out(id);
        self.guac_close_server_tunnels(id);
        session
    }

    /// Returns the session to sign out on the server, and the macOS data stores to forget.
    pub fn guac_remove(&self, id: EntityId) -> Result<Removed> {
        let file = self.guac_servers_file();
        let entry = file.get(id).ok();
        let session = self.guac_sign_out_local(id);
        let sign_out = match (entry, session) {
            (Some(e), Some(s)) => Some((self.guac_client(&e)?, s)),
            _ => None,
        };
        file.remove(id)?;
        let stores = sweep(&self.paths.guac_signin, &file.list()?);
        Ok(Removed { sign_out, stores })
    }

    /// Closes every tunnel: the main window is loading a page, so no tab is left to read them.
    pub fn guac_close_all(&self) {
        guard(&self.guac.tunnels).clear();
    }

    /// Where `data` goes, once checked: complete, well-formed client instructions only.
    pub fn guac_input(&self, session_id: &str, data: &str) -> Result<mpsc::Sender<String>> {
        tunnel::check_from_app(data)?;
        guard(&self.guac.tunnels)
            .get(session_id)
            .map(|t| t.input.clone())
            .ok_or_else(|| AppError::not_found("remote desktop session"))
    }

    pub fn guac_ack(&self, session_id: &str, bytes: u32) -> Result<()> {
        guard(&self.guac.tunnels)
            .get(session_id)
            .ok_or_else(|| AppError::not_found("remote desktop session"))?
            .credit
            .ack(bytes as usize);
        Ok(())
    }

    /// Drops the tunnel's input; the relay then tells the server and closes. Unknown ids are
    /// ignored (the tunnel may have ended on its own).
    pub fn guac_close(&self, session_id: &str) {
        guard(&self.guac.tunnels).remove(session_id);
    }

    /// Adds the tunnel server `id` opened with `session`; returns its id and control.
    /// `file_share` is the server's clipboard setting as read before the tunnel connected.
    fn guac_add_tunnel(
        &self,
        id: EntityId,
        session: &Arc<Session>,
        file_share: Clipboard,
        input: mpsc::Sender<String>,
        credit: Arc<Credit>,
    ) -> Result<(String, tunnel::Control)> {
        let mut tunnels = guard(&self.guac.tunnels);
        // Signed out, signed in again, or the app locked while it connected: not kept. Sign-out
        // and lock drop the session before they clear the tunnels, so checking here, under the
        // tunnels lock, leaves no gap.
        let held = self
            .guac
            .sessions
            .session(id)
            .is_ok_and(|s| Arc::ptr_eq(&s, session));
        if !held {
            return Err(CoreError::SignInNeeded.into());
        }
        let share = guard(&self.guac.share)
            .get(&id)
            .copied()
            .unwrap_or(file_share);
        let control = tunnel::Control::new(share);
        let sid = EntityId::new().to_string();
        tunnels.insert(
            sid.clone(),
            Live {
                server: id,
                input,
                credit,
                control: control.clone(),
            },
        );
        Ok((sid, control))
    }

    /// Locking the app (final review M5, lead's ruling): every server is signed out here and
    /// every tunnel closed, as SSH sessions end on lock. Returns each session with its
    /// server's client, to sign out there in the background. The kept sign-in folders stay,
    /// so with "Stay signed in" the next sign-in is silent.
    pub(crate) fn guac_lock(&self) -> SignOuts {
        // The sessions first: a tunnel still connecting then finds its session gone.
        let taken = self.guac.sessions.sign_out_all();
        guard(&self.guac.tunnels).clear();
        taken
            .into_iter()
            .filter_map(|(id, session)| {
                // A server removed meanwhile has nobody to tell.
                let entry = self.guac_entry(id).ok()?;
                Some((self.guac_client(&entry).ok()?, session))
            })
            .collect()
    }
}

/// Sessions held here no longer, each with its server's client: sign them out there.
pub(crate) type SignOuts = Vec<(Arc<Server>, Arc<Session>)>;

/// What removing a server leaves to do outside the state.
pub struct Removed {
    /// The session to sign out on the server, best effort.
    pub sign_out: Option<(Arc<Server>, Arc<Session>)>,
    /// macOS data stores to forget.
    pub stores: Vec<[u8; 16]>,
}

/// Signs `session` out on the server in the background, best effort: it is valid there but no
/// longer held here (review M1).
pub(crate) fn sign_out_on_server(server: Arc<Server>, session: Arc<Session>) {
    tauri::async_runtime::spawn_blocking(move || {
        // Best effort: the server forgets it on its own when it expires.
        let _ = server.sign_out(&session);
    });
}

/// Closes server `id`'s sign-in window, if one is open: its sign-in then ends as cancelled.
fn close_signin_window<R: Runtime>(app: &AppHandle<R>, id: EntityId) {
    if let Some(w) = app.get_webview_window(&signin_label(id)) {
        // Best effort: a window already closing is gone either way.
        let _ = w.destroy();
    }
}

/// Closes every sign-in window, as locking the app does (final review M5): their sign-ins end
/// as cancelled, and the lock already made them finish into nothing.
pub(crate) fn close_signin_windows<R: Runtime>(app: &AppHandle<R>) {
    for (label, w) in app.webview_windows() {
        if label.starts_with(SIGNIN_LABEL) {
            // Best effort: a window already closing is gone either way.
            let _ = w.destroy();
        }
    }
}

/// A connection's size and density as the tunnel takes them.
fn display(width: u32, height: u32, dpi: u32) -> Result<(u32, u32, u32)> {
    if !(1..=16384).contains(&width) || !(1..=16384).contains(&height) {
        return Err(AppError::invalid(
            "a remote desktop display is 1 to 16384 pixels each way",
        ));
    }
    if !(24..=1200).contains(&dpi) {
        return Err(AppError::invalid(
            "a remote desktop display density is 24 to 1200",
        ));
    }
    Ok((width, height, dpi))
}

fn check_answers(answers: Vec<GuacAnswer>) -> Result<Vec<(String, SecretString)>> {
    if answers.len() > 8 {
        return Err(AppError::invalid("at most 8 sign-in answers"));
    }
    answers
        .into_iter()
        .map(|a| {
            let name_ok = !a.name.is_empty()
                && a.name.len() <= 64
                && a.name
                    .chars()
                    .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_'));
            let value = SecretString::from(a.value);
            if !name_ok {
                return Err(AppError::invalid("a sign-in answer has a bad field name"));
            }
            if secrecy::ExposeSecret::expose_secret(&value).len() > 1024 {
                return Err(AppError::invalid("a sign-in answer is at most 1024 bytes"));
            }
            Ok((a.name, value))
        })
        .collect()
}

fn field(f: Field) -> Option<GuacField> {
    let kind = match f.kind {
        FieldKind::Username => GuacFieldKind::Username,
        FieldKind::Password => GuacFieldKind::Password,
        FieldKind::Code => GuacFieldKind::Code,
        FieldKind::Enrol(e) => GuacFieldKind::Enrol {
            digits: e.digits,
            period: e.period,
            issuer: e.issuer.clone(),
        },
        FieldKind::Redirect(_) => return None,
    };
    Some(GuacField { name: f.name, kind })
}

async fn on_blocking<T: Send + 'static>(
    f: impl FnOnce() -> hopkeel_core::Result<T> + Send + 'static,
) -> Result<T> {
    tauri::async_runtime::spawn_blocking(f)
        .await
        .map_err(|e| AppError::new("Internal", e.to_string()))?
        .map_err(Into::into)
}

/// Signs in to server `id`: one round with `answers` (none to start), then either signed in,
/// more fields for the UI's form, or the single sign-on window.
pub(crate) async fn sign_in<R: Runtime>(
    app: &AppHandle<R>,
    state: &Arc<AppState>,
    emitter: &dyn Emitter,
    id: EntityId,
    answers: Vec<(String, SecretString)>,
) -> Result<GuacSignIn> {
    let entry = crate::state::blocking(state, move |s| s.guac_entry(id)).await?;
    if let Some(w) = app.get_webview_window(&signin_label(id)) {
        let _ = w.set_focus();
        return Err(AppError::new(
            "SignInOpen",
            "The sign-in window is already open",
        ));
    }
    let server = state.guac_client(&entry)?;
    let attempt = state.guac.sessions.begin(id)?;
    state.guac_emit(emitter, id);
    let r = sign_in_round(app, state, &entry, server.clone(), answers).await;
    match r {
        Ok(Round::Done(session)) => {
            let username = session.username.clone();
            let finished = state.guac.sessions.finish(attempt, session);
            state.guac_emit(emitter, id);
            match finished {
                Finished::Won { replaced } => {
                    if let Some(old) = replaced {
                        // Its tunnels go with it: the server ends them when it signs out.
                        state.guac_close_server_tunnels(id);
                        sign_out_on_server(server, old);
                    }
                    Ok(GuacSignIn::SignedIn { username })
                }
                Finished::Lost(session) => {
                    // Signed out (or removed) while this sign-in finished.
                    sign_out_on_server(server, Arc::new(session));
                    Err(cancelled())
                }
            }
        }
        Ok(Round::Needs(fields)) => {
            abandon(state, emitter, attempt, id);
            Ok(GuacSignIn::Needs { fields })
        }
        Err(e) => {
            abandon(state, emitter, attempt, id);
            Err(e)
        }
    }
}

fn abandon(state: &AppState, emitter: &dyn Emitter, a: Attempt, id: EntityId) {
    state.guac.sessions.abandon(a);
    state.guac_emit(emitter, id);
}

enum Round {
    Done(Session),
    Needs(Vec<GuacField>),
}

async fn sign_in_round<R: Runtime>(
    app: &AppHandle<R>,
    state: &Arc<AppState>,
    entry: &ServerEntry,
    server: Arc<Server>,
    answers: Vec<(String, SecretString)>,
) -> Result<Round> {
    let s = server.clone();
    let first = on_blocking(move || {
        let refs: Vec<(&str, &SecretString)> =
            answers.iter().map(|(k, v)| (k.as_str(), v)).collect();
        s.sign_in(&refs)
    })
    .await?;
    match first {
        SignIn::Done(session) => Ok(Round::Done(session)),
        SignIn::Needs(fields) => Ok(Round::Needs(fields.into_iter().filter_map(field).collect())),
        SignIn::Redirect { field, sso } => {
            let (field, value) = single_sign_on(app, state, entry, &server, &field, &sso).await?;
            let field_name = field.clone();
            let s = server.clone();
            let session = on_blocking(move || match field.as_str() {
                "id_token" => s.exchange_id_token(&value),
                _ => s.exchange_state(&value),
            })
            .await
            .map_err(|e| {
                if e.kind == "AuthFailed" {
                    exchange_refused(&field_name, &sso.idp_host)
                } else {
                    e
                }
            })?;
            Ok(Round::Done(session))
        }
    }
}

/// Runs the sign-in window to its end: the answer to exchange, or why there is none.
async fn single_sign_on<R: Runtime>(
    app: &AppHandle<R>,
    state: &AppState,
    entry: &ServerEntry,
    server: &Server,
    field: &str,
    sso: &SsoRedirect,
) -> Result<(String, SecretString)> {
    let root = state.paths.guac_signin.as_path();
    let watch = Arc::new(Mutex::new(ReturnWatch::new(field, sso, server.url())?));
    let dir = signin_dir(root, entry.id, &sso.idp_host)?;
    let (tx, mut rx) = mpsc::channel::<Finish>(1);
    let window = open_signin_window(app, entry, sso, dir, navigation_rule(watch.clone(), tx))?;
    let (gone_tx, mut gone_rx) = mpsc::channel::<()>(1);
    window.on_window_event(move |e| {
        if matches!(e, tauri::WindowEvent::Destroyed) {
            // The receiver may have gone already: nothing to tell.
            let _ = gone_tx.try_send(());
        }
    });
    let ending = wait_ending(&mut rx, &mut gone_rx, SIGNIN_TIMEOUT).await;
    #[cfg(test)]
    tokio::time::sleep(state.guac.hold_window).await;
    #[cfg(not(test))]
    let _ = state;
    // Success, failure, time-out or the user's close: the window goes either way.
    let _ = window.destroy();
    let _ = tokio::time::timeout(Duration::from_secs(3), gone_rx.recv()).await;
    if !(entry.stay_signed_in && can_stay_signed_in()) {
        // Best effort; the startup sweep catches what this misses.
        let _ = std::fs::remove_dir_all(root.join(entry.id.to_string()));
    }
    let blocked = guard(&watch).last_blocked().map(str::to_string);
    ending_result(ending, blocked)
}

/// How the sign-in window ended.
#[derive(Debug)]
enum Ending {
    /// The navigation rule finished it.
    Finish(Finish),
    /// The user closed it.
    Closed,
    /// [`SIGNIN_TIMEOUT`] passed.
    TimedOut,
}

/// Waits for the window's ending: its finish, the user's close, or `limit` passing.
async fn wait_ending(
    finish: &mut mpsc::Receiver<Finish>,
    gone: &mut mpsc::Receiver<()>,
    limit: Duration,
) -> Ending {
    tokio::select! {
        f = finish.recv() => f.map_or(Ending::Closed, Ending::Finish),
        _ = gone.recv() => Ending::Closed,
        () = tokio::time::sleep(limit) => Ending::TimedOut,
    }
}

/// The window's ending as the answer to exchange, or an error in plain words.
fn ending_result(
    e: Ending,
    blocked: Option<String>,
) -> std::result::Result<(String, SecretString), AppError> {
    match (e, blocked) {
        (Ending::Finish(f), _) => sso_ending(f),
        // It never came back after the window refused an address: say which (lead's M4
        // ruling). Scheme and host only, so nothing the address carried is shown.
        (Ending::Closed | Ending::TimedOut, Some(b)) => Err(AppError::new(
            "SignInBlocked",
            format!("The sign-in tried to open an address Hopkeel won't load ({b})."),
        )),
        (Ending::Closed, None) => Err(cancelled()),
        (Ending::TimedOut, None) => Err(AppError::new(
            "SignInTimedOut",
            "The sign-in took longer than 5 minutes. Try again.",
        )),
    }
}

/// Opens a tunnel to a connection; returns the session id. Batches go to `on_data`, then
/// exactly one `GuacTunnelEvent`.
#[expect(
    clippy::too_many_arguments,
    reason = "a command's arguments are its IPC signature"
)]
pub(crate) async fn open(
    state: &Arc<AppState>,
    emitter: Arc<dyn Emitter>,
    id: EntityId,
    data_source: String,
    connection_id: String,
    (width, height, dpi): (u32, u32, u32),
    on_data: Arc<dyn Fn(Vec<u8>) -> bool + Send + Sync>,
    on_event: Arc<dyn Fn(GuacTunnelEvent) + Send + Sync>,
) -> Result<String> {
    let entry = crate::state::blocking(state, move |s| s.guac_entry(id)).await?;
    let session = state.guac.sessions.session(id)?;
    let server = state.guac_client(&entry)?;
    let params = TunnelParams {
        data_source,
        connection: connection_id,
        width,
        height,
        dpi,
    };
    let t = match server.open_tunnel(&session, &params).await {
        Ok(t) => t,
        Err(CoreError::SignInNeeded) => {
            state.guac_expired(emitter.as_ref(), id, &session);
            return Err(CoreError::SignInNeeded.into());
        }
        Err(e) => return Err(e.into()),
    };
    let (in_tx, in_rx) = mpsc::channel(INPUT_QUEUE);
    let (out_tx, out_rx) = mpsc::channel::<String>(tunnel::QUEUE);
    let credit = Arc::new(Credit::new());
    let (session_id, control) =
        state.guac_add_tunnel(id, &session, entry.clipboard, in_tx, credit.clone())?;
    let forward = forward(out_rx, credit, control.clone(), on_data);
    let state = state.clone();
    let sid = session_id.clone();
    tauri::async_runtime::spawn(async move {
        // Both end together: the relay's end closes the batch queue, which ends the forwarder
        // after the last batch, so the end event always follows the data.
        let (end, ()) = tokio::join!(t.run(in_rx, out_tx, control), forward);
        guard(&state.guac.tunnels).remove(&sid);
        if end == TunnelEnd::SignInNeeded {
            state.guac_expired(emitter.as_ref(), id, &session);
        }
        on_event(end.into());
    });
    Ok(session_id)
}

/// Hands batches to the tab while it keeps up with its acks. Ends when the relay does, or on
/// `control`'s close even while waiting for an ack; a batch the tab can't take (it is gone)
/// closes the tunnel (review I1).
async fn forward(
    mut batches: mpsc::Receiver<String>,
    credit: Arc<Credit>,
    control: tunnel::Control,
    on_data: Arc<dyn Fn(Vec<u8>) -> bool + Send + Sync>,
) {
    loop {
        tokio::select! {
            () = credit.below_high_water() => {}
            () = control.closed() => return,
        }
        let Some(batch) = batches.recv().await else {
            return;
        };
        credit.sent(batch.len());
        if !on_data(batch.into_bytes()) {
            control.close();
            return;
        }
    }
}

// ---- Commands ------------------------------------------------------------------------------

/// The device-local server list, each with its sign-in state.
#[tauri::command]
#[specta::specta]
pub async fn guac_servers(state: State<'_, Arc<AppState>>) -> Result<Vec<GuacServer>> {
    crate::state::blocking(state.inner(), AppState::guac_list).await
}

/// Adds a server (an `https://` address with no user name or password).
#[tauri::command]
#[specta::specta]
pub async fn guac_add_server(
    state: State<'_, Arc<AppState>>,
    name: String,
    url: String,
) -> Result<GuacAdded> {
    crate::state::blocking(state.inner(), move |s| {
        let (e, added) = s.guac_servers_file().add_new(&name, &url)?;
        Ok(GuacAdded {
            server: GuacServer {
                id: e.id.to_string(),
                // One already listed may be signed in.
                state: s.guac.sessions.state(e.id).into(),
                name: e.name,
                url: e.url,
                stay_signed_in: e.stay_signed_in,
                clipboard: e.clipboard.into(),
                can_stay_signed_in: can_stay_signed_in(),
            },
            added,
        })
    })
    .await
}

/// Removes a server: signs out (here and, best effort, on the server), closes its tunnels and
/// wipes its sign-in window data.
#[tauri::command]
#[specta::specta]
pub async fn guac_remove_server(
    app: AppHandle,
    state: State<'_, Arc<AppState>>,
    server_id: String,
) -> Result<()> {
    let id = parse_id(&server_id)?;
    let st = state.inner().clone();
    let removed = crate::state::blocking(&st, move |s| s.guac_remove(id)).await?;
    close_signin_window(&app, id);
    forget_stores(&app, removed.stores);
    if let Some((server, session)) = removed.sign_out {
        // Best effort: the server forgets the session on its own when it expires.
        let _ = on_blocking(move || server.sign_out(&session)).await;
    }
    st.guac_emit(&super::session::AppEmitter(app), id);
    Ok(())
}

/// Changes a server's choices; a `null` leaves one as it is. Turning "Stay signed in" off
/// wipes the kept identity provider cookies.
#[tauri::command]
#[specta::specta]
pub async fn guac_set_server_options(
    app: AppHandle,
    state: State<'_, Arc<AppState>>,
    server_id: String,
    stay_signed_in: Option<bool>,
    clipboard: Option<GuacClipboard>,
) -> Result<()> {
    let id = parse_id(&server_id)?;
    let stores = crate::state::blocking(state.inner(), move |s| {
        s.guac_set_options(id, stay_signed_in, clipboard.map(Into::into))
    })
    .await?;
    forget_stores(&app, stores);
    Ok(())
}

/// Signs in to a server. With no answers: a password server answers `Needs` with its fields; a
/// single sign-on server opens the sign-in window and answers once it is done. Errors in plain
/// words: `Cancelled` (the window closed), `SignInTimedOut` (5 minutes passed), `SignInBlocked`
/// (closed or timed out after the window refused an address that isn't https; the words name
/// its scheme and host), `AuthFailed` (refused), `SignInExpired`.
#[tauri::command]
#[specta::specta]
pub async fn guac_sign_in(
    app: AppHandle,
    state: State<'_, Arc<AppState>>,
    server_id: String,
    answers: Vec<GuacAnswer>,
) -> Result<GuacSignIn> {
    let id = parse_id(&server_id)?;
    let answers = check_answers(answers)?;
    let emitter = super::session::AppEmitter(app.clone());
    sign_in(&app, state.inner(), &emitter, id, answers).await
}

/// Signs out of a server, here and on the server; its tunnels close.
#[tauri::command]
#[specta::specta]
pub async fn guac_sign_out(
    app: AppHandle,
    state: State<'_, Arc<AppState>>,
    server_id: String,
) -> Result<()> {
    let id = parse_id(&server_id)?;
    let st = state.inner().clone();
    let entry = crate::state::blocking(&st, move |s| s.guac_entry(id)).await?;
    let session = st.guac_sign_out_local(id);
    close_signin_window(&app, id);
    st.guac_emit(&super::session::AppEmitter(app), id);
    if let Some(session) = session {
        let server = st.guac_client(&entry)?;
        on_blocking(move || server.sign_out(&session)).await?;
    }
    Ok(())
}

/// The connections the signed-in user may open on a server.
#[tauri::command]
#[specta::specta]
pub async fn guac_connections(
    app: AppHandle,
    state: State<'_, Arc<AppState>>,
    server_id: String,
) -> Result<Vec<GuacConnection>> {
    let id = parse_id(&server_id)?;
    let st = state.inner().clone();
    let entry = crate::state::blocking(&st, move |s| s.guac_entry(id)).await?;
    let session = st.guac.sessions.session(id)?;
    let server = st.guac_client(&entry)?;
    let used = session.clone();
    match on_blocking(move || server.connections(&session)).await {
        Err(e) if e.kind == "SignInNeeded" => {
            st.guac_expired(&super::session::AppEmitter(app), id, &used);
            Err(e)
        }
        r => Ok(r?.into_iter().map(Into::into).collect()),
    }
}

/// How a server signs people in: asks it with an empty sign-in round, opens no window and
/// changes no sign-in state. The round is `Server::sign_in`, so a single sign-on address goes
/// through the same `wire::sso` checks as a real sign-in: Settings only ever shows an identity
/// provider host Hopkeel would open, and an address it wouldn't comes back as that error. A
/// server that lets the app straight in has its session signed out at once; no token is kept or
/// logged.
#[tauri::command]
#[specta::specta]
pub async fn guac_sign_in_method(
    state: State<'_, Arc<AppState>>,
    server_id: String,
) -> Result<GuacMethod> {
    let id = parse_id(&server_id)?;
    let st = state.inner().clone();
    let entry = crate::state::blocking(&st, move |s| s.guac_entry(id)).await?;
    let server = st.guac_client(&entry)?;
    let s = server.clone();
    let (m, session) = method(on_blocking(move || s.sign_in(&[])).await?);
    if let Some(session) = session {
        // Best effort: an anonymous session nobody uses expires on the server anyway.
        let _ = on_blocking(move || server.sign_out(&session)).await;
    }
    Ok(m)
}

/// Cancels server `server_id`'s sign-in, if one is under way: a late return from its window is
/// dropped, and the window closes.
#[tauri::command]
#[specta::specta]
pub async fn guac_cancel_sign_in(
    app: AppHandle,
    state: State<'_, Arc<AppState>>,
    server_id: String,
) -> Result<()> {
    let id = parse_id(&server_id)?;
    let emitter = super::session::AppEmitter(app.clone());
    cancel_sign_in(&app, state.inner(), &emitter, id);
    Ok(())
}

/// Cancels server `id`'s sign-in: the attempt ends first, so whatever the window returns late
/// signs nobody in, the UI hears the state go back, then the window closes.
fn cancel_sign_in<R: Runtime>(
    app: &AppHandle<R>,
    state: &AppState,
    emitter: &dyn Emitter,
    id: EntityId,
) {
    if state.guac.sessions.cancel(id) {
        state.guac_emit(emitter, id);
    }
    cancel_window(app, id);
}

/// Server `id`'s sign-in window, if open.
fn signin_window<R: Runtime>(app: &AppHandle<R>, id: EntityId) -> Option<tauri::WebviewWindow<R>> {
    app.get_webview_window(&signin_label(id))
}

/// Destroys the sign-in window of server `id`, if open: the waiting sign-in sees it gone.
fn cancel_window<R: Runtime>(app: &AppHandle<R>, id: EntityId) {
    if let Some(w) = signin_window(app, id) {
        // Already closing: nothing more to do.
        let _ = w.destroy();
    }
}

/// Opens a remote desktop session: instruction batches arrive on `on_data` (UTF-8 text in an
/// `ArrayBuffer`; ack each with `guac_ack`), then one `GuacTunnelEvent` on `on_event`.
#[expect(
    clippy::too_many_arguments,
    reason = "a command's arguments are its IPC signature"
)]
#[tauri::command]
#[specta::specta]
pub async fn guac_open(
    app: AppHandle,
    state: State<'_, Arc<AppState>>,
    server_id: String,
    data_source: String,
    connection_id: String,
    width: u32,
    height: u32,
    dpi: u32,
    on_data: Channel<RawBytes>,
    on_event: Channel<GuacTunnelEvent>,
) -> Result<String> {
    let id = parse_id(&server_id)?;
    let size = display(width, height, dpi)?;
    open(
        state.inner(),
        Arc::new(super::session::AppEmitter(app)),
        id,
        data_source,
        connection_id,
        size,
        // A send that fails means the tab is gone.
        Arc::new(move |b| on_data.send(RawBytes(b)).is_ok()),
        Arc::new(move |e| {
            let _ = on_event.send(e);
        }),
    )
    .await
}

/// Sends instructions from the tab: complete, well-formed client instructions only, at most
/// 256 KiB. Waits while the tunnel's input queue is full.
#[tauri::command]
#[specta::specta]
pub async fn guac_send(
    state: State<'_, Arc<AppState>>,
    session_id: String,
    data: String,
) -> Result<()> {
    let input = state.guac_input(&session_id, &data)?;
    input
        .send(data)
        .await
        .map_err(|_| AppError::not_found("remote desktop session"))
}

/// Acknowledges `bytes` of batch data the tab has handled.
#[tauri::command]
#[specta::specta]
pub async fn guac_ack(
    state: State<'_, Arc<AppState>>,
    session_id: String,
    bytes: u32,
) -> Result<()> {
    state.guac_ack(&session_id, bytes)
}

/// Closes a remote desktop session; its tab then gets `Closed`.
#[tauri::command]
#[specta::specta]
pub async fn guac_close(state: State<'_, Arc<AppState>>, session_id: String) -> Result<()> {
    state.guac_close(&session_id);
    Ok(())
}

// Linux only: it reaches into WebKitGTK, and `Builder::any_thread` has no macOS form.
#[cfg(test)]
#[cfg(target_os = "linux")]
#[path = "guac_it.rs"]
mod guac_it;

#[cfg(test)]
mod tests {
    use super::*;
    use hopkeel_core::guac::signin::ReturnWatch;

    fn entry(stay: bool) -> ServerEntry {
        ServerEntry {
            id: EntityId::new(),
            name: "Work desktops".into(),
            url: "https://desktops.example/".into(),
            stay_signed_in: stay,
            clipboard: Clipboard::Off,
        }
    }

    fn sso() -> SsoRedirect {
        SsoRedirect {
            url: "https://login.idp.example/authorize?nonce=n&redirect_uri=https%3A%2F%2Fdesktops.example%2F".into(),
            idp_host: "login.idp.example".into(),
            return_to: Some("https://desktops.example/".into()),
        }
    }

    // ---- No IPC in the sign-in window ------------------------------------------------------

    /// A command named like one of the app's own, so the real ACL applies to it.
    #[tauri::command]
    fn app_status() -> &'static str {
        "ok"
    }

    fn invoke(
        w: &tauri::WebviewWindow<tauri::test::MockRuntime>,
        cmd: &str,
        url: &str,
    ) -> std::result::Result<(), String> {
        tauri::test::get_ipc_response(
            w,
            tauri::webview::InvokeRequest {
                cmd: cmd.into(),
                callback: tauri::ipc::CallbackFn(0),
                error: tauri::ipc::CallbackFn(1),
                url: url.parse().unwrap(),
                body: tauri::ipc::InvokeBody::default(),
                headers: Default::default(),
                invoke_key: tauri::test::INVOKE_KEY.to_string(),
            },
        )
        .map(|_| ())
        .map_err(|e| e.to_string())
    }

    #[test]
    fn the_sign_in_window_has_no_ipc() {
        // The app's real capabilities (generate_context reads them), on the mock runtime.
        let app = tauri::test::mock_builder()
            .invoke_handler(tauri::generate_handler![app_status])
            .build(tauri::generate_context!(test = true))
            .unwrap();
        let main = tauri::WebviewWindowBuilder::new(&app, "main", tauri::WebviewUrl::default())
            .build()
            .unwrap();
        let d = tempfile::tempdir().unwrap();
        let e = entry(false);
        let w = open_signin_window(&app, &e, &sso(), d.path().join("w"), |_| true).unwrap();
        assert_eq!(w.label(), format!("guac-signin-{}", e.id));

        // Control: the same call from the main window's own origin is allowed, so a refusal
        // below is the ACL's doing and not a broken test.
        let local = main.url().unwrap().to_string();
        invoke(&main, "app_status", &local).expect("the main window may call app commands");

        // From the identity provider's page, and even if the window were on the app's origin:
        // the app's commands and the core and plugin ones are all refused.
        for url in ["https://login.idp.example/authorize", &local] {
            for cmd in [
                "app_status",
                "plugin:event|listen",
                "plugin:event|emit",
                "plugin:window|close",
                "plugin:webview|create_webview_window",
                "plugin:notification|notify",
                "plugin:dialog|open",
                "plugin:opener|open_url",
            ] {
                let e = invoke(&w, cmd, url).expect_err(cmd);
                assert!(
                    e.contains("not allowed") || e.contains("denied"),
                    "{cmd} from {url}: {e}"
                );
            }
        }
    }

    #[test]
    fn the_sign_in_method_comes_from_the_first_round() {
        use hopkeel_core::guac::FieldKind;
        let needs = SignIn::Needs(vec![Field {
            name: "username".into(),
            kind: FieldKind::Username,
        }]);
        assert_eq!(method(needs).0, GuacMethod::Password);
        let sso = SignIn::Redirect {
            field: "id_token".into(),
            sso: sso(),
        };
        assert_eq!(
            method(sso).0,
            GuacMethod::SingleSignOn {
                idp_host: "login.idp.example".into()
            }
        );
        let json = serde_json::to_string(&GuacMethod::SingleSignOn {
            idp_host: "login.idp.example".into(),
        })
        .unwrap();
        assert_eq!(
            json,
            r#"{"kind":"SingleSignOn","idp_host":"login.idp.example"}"#
        );
    }

    /// The main window may call exactly the guac commands the UI uses: no spare surface.
    #[test]
    fn the_capability_grants_only_the_guac_commands_the_ui_uses() {
        let caps = include_str!("../../capabilities/default.json");
        let mut granted: Vec<&str> = caps
            .split('"')
            .filter(|w| w.starts_with("allow-guac-"))
            .collect();
        granted.sort_unstable();
        let mut want = vec![
            "allow-guac-ack",
            "allow-guac-add-server",
            "allow-guac-cancel-sign-in",
            "allow-guac-close",
            "allow-guac-connections",
            "allow-guac-grab-keyboard",
            "allow-guac-open",
            "allow-guac-remove-server",
            "allow-guac-send",
            "allow-guac-servers",
            "allow-guac-set-server-options",
            "allow-guac-sign-in",
            "allow-guac-sign-in-method",
            "allow-guac-sign-out",
        ];
        want.sort_unstable();
        assert_eq!(granted, want);
    }

    #[derive(Default)]
    struct Seen(Mutex<Vec<GuacEvent>>);
    impl Emitter for Seen {
        fn prompt(&self, _: &crate::commands::prompt::PromptRequest) {}
        fn guac(&self, e: &GuacEvent) {
            guard(&self.0).push(e.clone());
        }
    }

    #[test]
    fn cancel_ends_the_attempt_so_a_late_return_signs_nobody_in() {
        let app = tauri::test::mock_builder()
            .build(tauri::generate_context!(test = true))
            .unwrap();
        let d = tempfile::tempdir().unwrap();
        let st = AppState::new(d.path().join("data"));
        let id = EntityId::new();
        let seen = Seen::default();
        let a = st.guac.sessions.begin(id).unwrap();
        cancel_sign_in(app.handle(), &st, &seen, id);
        assert_eq!(st.guac.sessions.state(id), SignInState::SignedOut);
        // The old attempt is stale: it can't touch a newer one (core tests that it can't finish).
        let b = st.guac.sessions.begin(id).unwrap();
        st.guac.sessions.abandon(a);
        assert_eq!(st.guac.sessions.state(id), SignInState::SigningIn);
        st.guac.sessions.abandon(b);
        // The UI hears the state go back.
        assert_eq!(
            guard(&seen.0)
                .iter()
                .map(|e| e.state.clone())
                .collect::<Vec<_>>(),
            vec![GuacSignInState::SignedOut]
        );
        // Nothing under way: nothing to say.
        cancel_sign_in(app.handle(), &st, &seen, id);
        assert_eq!(guard(&seen.0).len(), 1);
    }

    #[test]
    fn cancelling_closes_only_that_servers_sign_in_window() {
        let app = tauri::test::mock_builder()
            .build(tauri::generate_context!(test = true))
            .unwrap();
        let d = tempfile::tempdir().unwrap();
        let (a, b) = (entry(false), entry(false));
        // Cancel picks that server's window and no other. (The mock runtime neither drops a
        // destroyed window nor sends its Destroyed event; destroy() itself is Tauri's.)
        for e in [&a, &b] {
            open_signin_window(&app, e, &sso(), d.path().join(e.id.to_string()), |_| true).unwrap();
        }
        let w = signin_window(app.handle(), a.id).unwrap();
        assert_eq!(w.label(), signin_label(a.id));
        assert_ne!(w.label(), signin_label(b.id));
        cancel_window(app.handle(), a.id);
        // No window: nothing to do, no error.
        cancel_window(app.handle(), EntityId::new());
    }

    // ---- The window's navigation rule --------------------------------------------------------

    #[test]
    fn the_navigation_rule_hands_over_the_first_finish_only() {
        let watch = Arc::new(Mutex::new(
            ReturnWatch::new("id_token", &sso(), "https://desktops.example/").unwrap(),
        ));
        let (tx, mut rx) = mpsc::channel(1);
        let rule = navigation_rule(watch.clone(), tx);
        let u = |s: &str| -> tauri::Url { s.parse().unwrap() };
        assert!(rule(&u("https://login.idp.example/authorize")));
        // Refused, remembered for the waiting sign-in, and the sign-in goes on.
        assert!(!rule(&u("http://adfs.corp.example/adfs/ls?x=1")));
        assert!(rx.try_recv().is_err(), "a refusal finishes nothing");
        assert_eq!(
            guard(&watch).last_blocked(),
            Some("http://adfs.corp.example")
        );
        // The return is cancelled (false) and handed over.
        assert!(!rule(&u("https://desktops.example/#id_token=tok-1")));
        assert!(!rule(&u("https://desktops.example/#id_token=tok-2")));
        let Ok(Finish::Answer { field, value }) = rx.try_recv() else {
            panic!("expected the answer")
        };
        assert_eq!(field, "id_token");
        assert_eq!(secrecy::ExposeSecret::expose_secret(&value), "tok-1");
        assert!(rx.try_recv().is_err(), "only the first return");
    }

    #[tokio::test(start_paused = true)]
    async fn the_window_ends_on_its_finish_on_close_or_after_five_minutes() {
        let finish = || Finish::Answer {
            field: "id_token".into(),
            value: SecretString::from("t".to_string()),
        };
        // A finish.
        let (ftx, mut frx) = mpsc::channel(1);
        let (_gtx, mut grx) = mpsc::channel::<()>(1);
        ftx.try_send(finish()).unwrap();
        assert!(matches!(
            wait_ending(&mut frx, &mut grx, SIGNIN_TIMEOUT).await,
            Ending::Finish(Finish::Answer { .. })
        ));
        // The user closes the window.
        let (_ftx, mut frx) = mpsc::channel::<Finish>(1);
        let (gtx, mut grx) = mpsc::channel(1);
        gtx.try_send(()).unwrap();
        assert!(matches!(
            wait_ending(&mut frx, &mut grx, SIGNIN_TIMEOUT).await,
            Ending::Closed
        ));
        // Nothing for five minutes: not a moment before, and it says so (final review M3).
        let (_ftx, mut frx) = mpsc::channel::<Finish>(1);
        let (_gtx, mut grx) = mpsc::channel::<()>(1);
        let started = tokio::time::Instant::now();
        assert!(matches!(
            wait_ending(&mut frx, &mut grx, SIGNIN_TIMEOUT).await,
            Ending::TimedOut
        ));
        assert_eq!(started.elapsed(), Duration::from_secs(300));
    }

    #[test]
    fn endings_read_in_plain_words() {
        let e = sso_ending(Finish::Refused(Some("AADSTS50105: not assigned".into()))).unwrap_err();
        assert_eq!(e.kind, "AuthFailed");
        assert_eq!(
            e.message,
            "The identity provider refused the sign-in: AADSTS50105: not assigned"
        );
        let e = sso_ending(Finish::Refused(None)).unwrap_err();
        assert_eq!(e.message, "The identity provider refused the sign-in.");
        let e = sso_ending(Finish::NotAccepted).unwrap_err();
        assert_eq!(e.message, "The single sign-on was not accepted.");
        // Closing the window is no error to show; the time-out is (final review M3).
        assert_eq!(
            ending_result(Ending::Closed, None).unwrap_err().kind,
            "Cancelled"
        );
        let e = ending_result(Ending::TimedOut, None).unwrap_err();
        assert_eq!(e.kind, "SignInTimedOut");
        assert_eq!(
            e.message,
            "The sign-in took longer than 5 minutes. Try again."
        );
        assert_eq!(cancelled().message, "Sign-in was cancelled");
        assert_eq!(expired().message, "The sign-in expired. Try again.");
    }

    /// Lead's M4 ruling: a refused address doesn't end the sign-in, but a sign-in that then
    /// never comes back (closed, or timed out) names the last one, scheme and host only.
    #[test]
    fn a_stalled_sign_in_names_the_address_it_was_refused() {
        let blocked = || Some("http://adfs.corp.example".to_string());
        for ending in [Ending::Closed, Ending::TimedOut] {
            let e = ending_result(ending, blocked()).unwrap_err();
            assert_eq!(e.kind, "SignInBlocked");
            assert_eq!(
                e.message,
                "The sign-in tried to open an address Hopkeel won't load \
                 (http://adfs.corp.example)."
            );
        }
        // A sign-in that came back is answered as it came back.
        let answer = Ending::Finish(Finish::Answer {
            field: "id_token".into(),
            value: SecretString::from("t".to_string()),
        });
        assert!(ending_result(answer, blocked()).is_ok());
        let e = ending_result(Ending::Finish(Finish::NotAccepted), blocked()).unwrap_err();
        assert_eq!(e.message, "The single sign-on was not accepted.");
    }

    /// Final review M3: the server answers a spent answer and a bad one alike (probed on 1.6:
    /// 403 INVALID_CREDENTIALS, the same message), so the field decides. A SAML state comes
    /// from the server's own callback a moment before: refused, it was spent or expired. An
    /// OpenID token comes with a fresh nonce used once: refused, the server's single sign-on
    /// set-up is the likely cause, and trying again won't help.
    #[test]
    fn a_refused_exchange_says_expired_only_for_a_spent_state() {
        let e = exchange_refused("state", "login.idp.example");
        assert_eq!(e.kind, "SignInExpired");
        assert_eq!(e.message, "The sign-in expired. Try again.");
        let e = exchange_refused("id_token", "login.idp.example");
        assert_eq!(e.kind, "AuthFailed");
        assert_eq!(
            e.message,
            "The server didn't accept the sign-in from login.idp.example. Ask its administrator \
             to check the single sign-on settings."
        );
    }

    /// Final review M4: the title names the host of the page the user is on, so a hand-over to
    /// a federated identity provider shows where they are typing now.
    #[test]
    fn the_window_title_follows_the_page_host() {
        let u = |s: &str| -> tauri::Url { s.parse().unwrap() };
        assert_eq!(
            page_title("Work", &u("https://login.idp.example/authorize?x=1")).as_deref(),
            Some("Sign in to Work — at login.idp.example")
        );
        assert_eq!(
            page_title("Work", &u("https://adfs.corp.example:8443/adfs/ls")).as_deref(),
            Some("Sign in to Work — at adfs.corp.example")
        );
        // A look-alike name shows as the address it really is.
        assert_eq!(
            page_title("Work", &u("https://lоgin.idp.example/")).as_deref(),
            Some("Sign in to Work — at xn--lgin-55d.idp.example")
        );
        assert_eq!(page_title("Work", &u("about:blank")), None);
        assert_eq!(page_title("Work", &u("http://plain.example/")), None);
    }

    // ---- The window's data -------------------------------------------------------------------

    #[test]
    fn the_window_data_is_kept_per_server_and_identity_provider_host() {
        let root = Path::new("/r");
        let id = EntityId::new();
        assert_eq!(
            signin_dir(root, id, "login.idp.example").unwrap(),
            root.join(id.to_string()).join("login.idp.example")
        );
        assert_eq!(
            signin_dir(root, id, "[::1]").unwrap(),
            root.join(id.to_string()).join("___1_")
        );
        for bad in [
            "",
            ".",
            "..",
            "a/b",
            "a\\b",
            "x y",
            "é.example",
            &"a".repeat(254),
        ] {
            assert!(signin_dir(root, id, bad).is_err(), "{bad:?}");
        }
        assert_eq!(
            signin_title("Work desktops", "login.idp.example"),
            "Sign in to Work desktops — at login.idp.example"
        );
    }

    #[test]
    fn the_sweep_keeps_only_servers_that_stay_signed_in() {
        let d = tempfile::tempdir().unwrap();
        let (keep, drop_, gone) = (entry(true), entry(false), EntityId::new());
        for id in [keep.id, drop_.id, gone] {
            std::fs::create_dir_all(d.path().join(id.to_string()).join("h")).unwrap();
        }
        let stores = sweep(d.path(), &[keep.clone(), drop_.clone()]);
        assert!(d.path().join(keep.id.to_string()).exists());
        assert!(!d.path().join(drop_.id.to_string()).exists());
        assert!(!d.path().join(gone.to_string()).exists());
        // On macOS the data lives in a store per server and host: the removed ones are named.
        let mut want = vec![data_store_id(drop_.id, "h"), data_store_id(gone, "h")];
        let mut got = stores;
        want.sort_unstable();
        got.sort_unstable();
        assert_eq!(got, want);
    }

    #[test]
    fn each_server_and_host_has_its_own_data_store() {
        let (a, b) = (EntityId::new(), EntityId::new());
        let s = data_store_id(a, "login.idp.example");
        assert_eq!(
            s,
            data_store_id(a, "login.idp.example"),
            "stable across runs"
        );
        assert_ne!(s, data_store_id(b, "login.idp.example"));
        assert_ne!(s, data_store_id(a, "other.idp.example"));
        // A version 8 (custom) UUID, RFC 9562 variant.
        assert_eq!(s[6] >> 4, 8);
        assert_eq!(s[8] >> 6, 0b10);
    }

    #[test]
    fn stay_signed_in_needs_a_store_of_its_own_on_macos() {
        // Review I3: before macOS 14 WKWebView has only the app's shared store.
        assert!(
            stay_supported(false, None),
            "Linux and Windows keep a folder"
        );
        assert!(stay_supported(true, Some(14)));
        assert!(stay_supported(true, Some(26)));
        assert!(!stay_supported(true, Some(13)));
        assert!(!stay_supported(true, None), "unknown counts as too old");
        let plist = "<dict>\n\t<key>ProductName</key>\n\t<string>macOS</string>\n\t\
                     <key>ProductVersion</key>\n\t<string>14.6.1</string>\n</dict>";
        assert_eq!(product_major(plist), Some(14));
        assert_eq!(product_major("<dict></dict>"), None);
    }

    #[test]
    fn turning_stay_signed_in_off_wipes_the_kept_cookies() {
        let (d, mut s) = crate::state::test_support::state();
        s.paths.guac_signin = d.path().join("guac-signin");
        let e = s
            .guac_servers_file()
            .add("A", "https://a.example/")
            .unwrap();
        assert!(s
            .guac_set_options(e.id, Some(true), None)
            .unwrap()
            .is_empty());
        let kept = s.paths.guac_signin.join(e.id.to_string()).join("idp");
        std::fs::create_dir_all(&kept).unwrap();
        assert!(s
            .guac_set_options(e.id, None, Some(Clipboard::Both))
            .unwrap()
            .is_empty());
        assert!(kept.exists(), "only turning it off wipes");
        let stores = s.guac_set_options(e.id, Some(false), None).unwrap();
        assert!(!kept.exists());
        assert_eq!(stores, vec![data_store_id(e.id, "idp")]);
        let listed = &s.guac_list().unwrap()[0];
        assert!(!listed.stay_signed_in && listed.clipboard == GuacClipboard::Both);
        assert_eq!(listed.state, GuacSignInState::SignedOut);
    }

    // ---- Arguments ---------------------------------------------------------------------------

    #[test]
    fn answers_and_sizes_are_checked() {
        let a = |n: &str, v: &str| GuacAnswer {
            name: n.into(),
            value: v.into(),
        };
        assert!(check_answers(vec![a("username", "ana"), a("guac-totp", "123456")]).is_ok());
        assert!(check_answers(vec![a("", "x")]).is_err());
        assert!(check_answers(vec![a("user name", "x")]).is_err());
        assert!(check_answers(vec![a("p", &"x".repeat(1025))]).is_err());
        assert!(check_answers((0..9).map(|i| a(&format!("f{i}"), "x")).collect()).is_err());
        assert!(display(1280, 800, 96).is_ok());
        for (w, h, dpi) in [
            (0, 800, 96),
            (1280, 0, 96),
            (20000, 800, 96),
            (1280, 800, 0),
        ] {
            assert!(display(w, h, dpi).is_err(), "{w}x{h}@{dpi}");
        }
    }

    fn live(server: EntityId, share: Clipboard) -> (Live, tunnel::Control, mpsc::Receiver<String>) {
        let (input, rx) = mpsc::channel(1);
        let control = tunnel::Control::new(share);
        (
            Live {
                server,
                input,
                credit: Arc::new(Credit::new()),
                control: control.clone(),
            },
            control,
            rx,
        )
    }

    #[test]
    fn every_way_a_session_goes_closes_its_tunnel() {
        // Review I1: dropping a tunnel's entry closes it, whatever it is waiting for.
        let (_d, s) = crate::state::test_support::state();
        let (a, b) = (EntityId::new(), EntityId::new());
        let mut controls = vec![];
        for (name, server) in [("one", a), ("two", a), ("three", b), ("four", b)] {
            let (l, c, _rx) = live(server, Clipboard::Off);
            guard(&s.guac.tunnels).insert(name.into(), l);
            controls.push(c);
        }
        s.guac_close("one");
        assert!(controls[0].is_closed() && !controls[1].is_closed());
        let _ = s.guac_sign_out_local(a);
        assert!(controls[1].is_closed() && !controls[2].is_closed());
        s.guac_close_all();
        assert!(controls.iter().all(tunnel::Control::is_closed));
    }

    #[test]
    fn the_clipboard_toggle_reaches_open_sessions_of_that_server() {
        let (d, mut s) = crate::state::test_support::state();
        s.paths.guac_signin = d.path().join("guac-signin");
        let e = s
            .guac_servers_file()
            .add("A", "https://a.example/")
            .unwrap();
        let (l, mine, _rx) = live(e.id, Clipboard::Off);
        let (l2, other, _rx2) = live(EntityId::new(), Clipboard::Off);
        guard(&s.guac.tunnels).insert("mine".into(), l);
        guard(&s.guac.tunnels).insert("other".into(), l2);
        let _ = s
            .guac_set_options(e.id, None, Some(Clipboard::ToThisComputer))
            .unwrap();
        assert_eq!(
            (mine.clipboard(), other.clipboard()),
            (Clipboard::ToThisComputer, Clipboard::Off)
        );
        let _ = s
            .guac_set_options(e.id, None, Some(Clipboard::Off))
            .unwrap();
        assert_eq!(mine.clipboard(), Clipboard::Off);
    }

    /// A signed-in state with one server; returns it, the server's entry and its session.
    fn signed_in() -> (tempfile::TempDir, AppState, ServerEntry, Arc<Session>) {
        let (d, mut s) = crate::state::test_support::state();
        s.paths.guac_signin = d.path().join("guac-signin");
        let e = s
            .guac_servers_file()
            .add("A", "https://a.example/")
            .unwrap();
        let a = s.guac.sessions.begin(e.id).unwrap();
        let _ = s.guac.sessions.finish(a, Session::for_tests("ana"));
        let session = s.guac.sessions.session(e.id).unwrap();
        (d, s, e, session)
    }

    fn add(
        s: &AppState,
        e: &ServerEntry,
        session: &Arc<Session>,
        file_share: Clipboard,
    ) -> Result<tunnel::Control> {
        let (input, _rx) = mpsc::channel(1);
        s.guac_add_tunnel(e.id, session, file_share, input, Arc::new(Credit::new()))
            .map(|(_, c)| c)
    }

    #[test]
    fn a_tunnel_starts_with_the_clipboard_toggle_as_it_is_now() {
        // Final review M1 (N4): the entry was read before the tunnel connected; the user
        // changed the toggle meanwhile. The tunnel starts with the toggle as it is now.
        let (_d, s, e, session) = signed_in();
        let off = Clipboard::Off;
        let _ = s
            .guac_set_options(e.id, None, Some(Clipboard::ToRemote))
            .unwrap();
        assert_eq!(
            add(&s, &e, &session, off).unwrap().clipboard(),
            Clipboard::ToRemote
        );
        let _ = s.guac_set_options(e.id, None, Some(off)).unwrap();
        assert_eq!(
            add(&s, &e, &session, Clipboard::Both).unwrap().clipboard(),
            off
        );
        // Never changed on this run: the file's value.
        let (_d, s, e, session) = signed_in();
        assert_eq!(
            add(&s, &e, &session, Clipboard::Both).unwrap().clipboard(),
            Clipboard::Both
        );
    }

    #[test]
    fn a_tunnel_whose_session_went_while_it_connected_is_not_kept() {
        // Signed out (or the app locked) while the tunnel connected: it must not land after.
        let (_d, s, e, session) = signed_in();
        let _ = s.guac_sign_out_local(e.id);
        let err = add(&s, &e, &session, Clipboard::Off).unwrap_err();
        assert_eq!(err.kind, "SignInNeeded");
        assert!(guard(&s.guac.tunnels).is_empty());
    }

    #[tokio::test]
    async fn locking_signs_every_server_out_and_closes_every_tunnel() {
        // Final review M5 (lead's ruling): as SSH sessions end on lock.
        let (_d, s, e, session) = signed_in();
        let control = add(&s, &e, &session, Clipboard::Off).unwrap();
        let out = s.guac_lock();
        assert_eq!(out.len(), 1);
        assert!(
            Arc::ptr_eq(&out[0].1, &session),
            "signed out on the server too"
        );
        assert_eq!(out[0].0.url(), "https://a.example/");
        assert!(control.is_closed());
        assert_eq!(s.guac.sessions.state(e.id), SignInState::SignedOut);
        // And locking the app does it.
        let a = s.guac.sessions.begin(e.id).unwrap();
        let _ = s.guac.sessions.finish(a, Session::for_tests("ana"));
        s.lock().await.unwrap();
        assert_eq!(s.guac.sessions.state(e.id), SignInState::SignedOut);
    }

    #[tokio::test(start_paused = true)]
    async fn a_tab_that_stops_acking_or_goes_away_lets_the_tunnel_close() {
        // Waiting for an ack: the close still ends the forwarder.
        let (tx, rx) = mpsc::channel::<String>(4);
        let credit = Arc::new(Credit::new());
        credit.sent(32 * 1024 * 1024);
        let control = tunnel::Control::new(Clipboard::Off);
        tx.send("4.sync,1.1;".into()).await.unwrap();
        let task = tokio::spawn(forward(rx, credit, control.clone(), Arc::new(|_| true)));
        tokio::time::sleep(Duration::from_millis(100)).await;
        assert!(!task.is_finished(), "held back by the missing acks");
        control.close();
        tokio::time::timeout(Duration::from_secs(1), task)
            .await
            .expect("the forwarder ended")
            .unwrap();

        // A batch the tab can't take: the tunnel is closed.
        let (tx, rx) = mpsc::channel::<String>(4);
        let control = tunnel::Control::new(Clipboard::Off);
        tx.send("4.sync,1.1;".into()).await.unwrap();
        forward(
            rx,
            Arc::new(Credit::new()),
            control.clone(),
            Arc::new(|_| false),
        )
        .await;
        assert!(control.is_closed());
    }

    #[test]
    fn tunnel_calls_check_their_session_and_input() {
        let (_d, s) = crate::state::test_support::state();
        let e = s.guac_input("nope", "3.key,5.65307,1.1;").unwrap_err();
        assert_eq!(e.kind, "NotFound");
        let e = s.guac_input("nope", "0.,4.ping,1.1;").unwrap_err();
        assert_eq!(e.kind, "InvalidInput");
        assert_eq!(s.guac_ack("nope", 1).unwrap_err().kind, "NotFound");
        s.guac_close("nope");
    }

    // ---- What crosses to the webview ---------------------------------------------------------

    #[test]
    fn an_enrolment_field_never_carries_the_key() {
        let f = field(Field {
            name: "guac-totp".into(),
            kind: FieldKind::Enrol(hopkeel_core::guac::Enrolment::for_tests(
                "JBSWY3DPEHPK3PXP",
                6,
                30,
                Some("x"),
            )),
        })
        .expect("an enrolment is a field for the form");
        let v = serde_json::to_value(&f).unwrap();
        let text = v.to_string();
        assert!(
            !text.contains("JBSWY3DPEHPK3PXP")
                && !text.contains("otpauth")
                && !text.contains("AA=="),
            "{text}"
        );
        assert_eq!(
            v,
            serde_json::json!({"name":"guac-totp","kind":{"kind":"Enrol","digits":6,"period":30,"issuer":"x"}})
        );
    }

    #[test]
    fn states_and_endings_serialise_without_secrets() {
        let v = serde_json::to_value(GuacEvent {
            server_id: "S".into(),
            state: SignInState::SignedIn {
                username: "ana".into(),
            }
            .into(),
        })
        .unwrap();
        assert_eq!(
            v,
            serde_json::json!({"server_id":"S","state":{"kind":"SignedIn","username":"ana"}})
        );
        let v = serde_json::to_value(GuacTunnelEvent::from(TunnelEnd::Ended("x".into()))).unwrap();
        assert_eq!(v, serde_json::json!({"kind":"Ended","message":"x"}));
        let v =
            serde_json::to_value(GuacTunnelEvent::from(TunnelEnd::Dropped("y".into()))).unwrap();
        assert_eq!(v, serde_json::json!({"kind":"Dropped","message":"y"}));
        let v = serde_json::to_value(GuacTunnelEvent::from(TunnelEnd::SignInNeeded)).unwrap();
        assert_eq!(v, serde_json::json!({"kind":"SignInNeeded"}));
    }
}
