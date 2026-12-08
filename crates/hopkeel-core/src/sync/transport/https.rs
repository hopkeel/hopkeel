//! `hopkeel-https`: a stateless (RPC) smart subtransport over ureq + rustls (ring). Each libgit2
//! action is one HTTP request: `GET …/info/refs?service=…` or a `POST …/git-…-pack` of what
//! libgit2 wrote. Redirects are followed by hand and only within the same https origin, so
//! credentials never reach another host.
use std::io::{Read, Write};
use std::process::{Command, Stdio};
use std::sync::Arc;
use std::time::Duration;

use base64ct::{Base64, Encoding};
use git2::transport::{Service, SmartSubtransport, SmartSubtransportStream};
use secrecy::{ExposeSecret, SecretString};
use zeroize::Zeroizing;

use super::{lookup, Credential, Entry, HttpsCtx, RemoteUrl, IDLE_TIMEOUT};
use crate::{CoreError, Result};

const MAX_REDIRECTS: usize = 3;
/// shortcut: a whole response is capped at 512 MiB; raise it if vault packs ever get near.
const MAX_BODY: u64 = 512 << 20;

pub(super) struct Sub;

/// Credentials `git credential fill` returned, held for the call.
pub(super) struct Filled {
    user: String,
    pass: SecretString,
    approved: bool,
}

/// `https://host[:port]` (lower-cased host, explicit port) and the rest of the URL; `None` for
/// anything but an https URL. Userinfo is dropped.
/// The network did not get us to the server (no route, refused, reset): retried as offline.
fn unreachable(e: &std::io::Error) -> bool {
    use std::io::ErrorKind as K;
    matches!(
        e.kind(),
        K::ConnectionRefused
            | K::ConnectionReset
            | K::ConnectionAborted
            | K::NotConnected
            | K::HostUnreachable
            | K::NetworkUnreachable
            | K::AddrNotAvailable
            | K::NetworkDown
    )
}

fn origin(url: &str) -> Option<(String, &str)> {
    let rest = url
        .get(..8)?
        .eq_ignore_ascii_case("https://")
        .then(|| &url[8..])?;
    let cut = rest.find(['/', '?', '#']).unwrap_or(rest.len());
    let (auth, tail) = rest.split_at(cut);
    let hp = auth.rsplit_once('@').map_or(auth, |(_, hp)| hp);
    let (host, port) = super::host_port(hp).ok()?;
    let host = host.to_ascii_lowercase();
    let host = if host.contains(':') {
        format!("[{host}]")
    } else {
        host
    };
    Some((format!("https://{host}:{}", port.unwrap_or(443)), tail))
}

/// Where a redirect from `from` to `location` may go: the same https origin only.
fn follow(from: &str, location: &str) -> Result<String> {
    let (here, _) = origin(from).ok_or_else(|| CoreError::Remote("bad request URL".into()))?;
    if location.starts_with('/') && !location.starts_with("//") {
        return Ok(format!("{here}{location}"));
    }
    match origin(location) {
        Some((there, tail)) if there == here => Ok(format!("{there}{tail}")),
        Some((there, _)) => Err(CoreError::Remote(format!(
            "redirect to another host refused: {}",
            there.trim_start_matches("https://")
        ))),
        None => Err(CoreError::Remote(
            "redirect refused: not an https URL on the same host".into(),
        )),
    }
}

pub(crate) fn agent(
    ca_pem: Option<&str>,
    idle: Duration,
) -> std::result::Result<ureq::Agent, String> {
    use ureq::tls::{parse_pem, PemItem, RootCerts, TlsConfig, TlsProvider};
    let roots = match ca_pem {
        Some(pem) => {
            let certs: Vec<_> = parse_pem(pem.as_bytes())
                .filter_map(|i| match i {
                    Ok(PemItem::Certificate(c)) => Some(c),
                    _ => None,
                })
                .collect();
            if certs.is_empty() {
                return Err("the CA holds no PEM certificate".into());
            }
            RootCerts::new_with_certs(&certs)
        }
        None => RootCerts::PlatformVerifier,
    };
    let tls = TlsConfig::builder()
        .provider(TlsProvider::Rustls)
        .unversioned_rustls_crypto_provider(Arc::new(rustls::crypto::ring::default_provider()))
        .root_certs(roots)
        .build();
    Ok(ureq::Agent::config_builder()
        .tls_config(tls)
        .https_only(true)
        .max_redirects(0)
        .http_status_as_error(false)
        .user_agent("git/2.0 (hopkeel)")
        .timeout_connect(Some(Duration::from_secs(15)))
        .timeout_recv_response(Some(Duration::from_secs(120)))
        .timeout_per_read(Some(idle))
        .timeout_per_write(Some(idle))
        .build()
        .into())
}

/// The forges' who-am-I calls, tried in order on the repository's own host: Gitea and Forgejo,
/// GitLab, GitHub Enterprise, GitHub (owner decision, R02). shortcut: a forge under a sub-path is
/// not found, so the server decides; add that only on the owner's word.
const WHOAMI: [&str; 4] = ["/api/v1/user", "/api/v4/user", "/api/v3/user", "/user"];
/// A who-am-I answer is a small JSON object; anything larger is not one.
const WHOAMI_MAX: u64 = 64 << 10;
/// The whole lookup, every endpoint and sign-in form together, ends by then: a stalling host
/// holds the command that asks no longer than this.
const WHOAMI_DEADLINE: Duration = Duration::from_secs(8);

/// Where `url`'s account is asked: github.com's API lives on api.github.com (ruling, R02); every
/// other host is asked on its own origin. `None` for anything but an https URL.
fn whoami_urls(url: &str) -> Option<Vec<String>> {
    let (base, _) = origin(url)?;
    Some(if base == "https://github.com:443" {
        vec!["https://api.github.com/user".to_owned()]
    } else {
        WHOAMI.iter().map(|p| format!("{base}{p}")).collect()
    })
}

/// What a who-am-I lookup learned (R02).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum WhoAmI {
    /// The server named the account.
    Named(String),
    /// The server answered and named none: a 2xx without a usable name, or a definite
    /// 401, 403 or 404 from every endpoint. Asking again with the same sign-in won't change it.
    NotSaid,
    /// The server wasn't reached, didn't answer in time or answered otherwise: ask again later.
    Unanswered,
}

impl WhoAmI {
    /// The account, when the server named one.
    #[must_use]
    pub fn account(self) -> Option<String> {
        match self {
            Self::Named(a) => Some(a),
            _ => None,
        }
    }

    /// Whether the server answered, so this sign-in needn't be asked again.
    #[must_use]
    pub fn answered(&self) -> bool {
        !matches!(self, Self::Unanswered)
    }
}

/// The account an access token signs in as on the forge behind https remote `url`, asked over the
/// same strict TLS as the git transport (`ca_pem` pinned, no redirects, https only). The token
/// travels only in the `Authorization` header, to `url`'s own host (github.com: api.github.com).
/// Best effort, within [`WHOAMI_DEADLINE`]: see [`WhoAmI`].
pub fn account_of(url: &str, ca_pem: Option<&str>, token: &SecretString) -> WhoAmI {
    let t = token.expose_secret();
    if t.contains(char::is_control) {
        return WhoAmI::NotSaid;
    }
    let bearer = Zeroizing::new(format!("Bearer {t}"));
    whoami(url, ca_pem, &[bearer], WHOAMI_DEADLINE)
}

/// [`account_of`] for what git's credential helper gave: the password as a token first, then the
/// user and password as Basic auth (forges that take a password or a token in its place).
pub fn account_of_login(
    url: &str,
    ca_pem: Option<&str>,
    user: &str,
    pass: &SecretString,
) -> WhoAmI {
    let p = pass.expose_secret();
    if p.contains(char::is_control) || user.contains(char::is_control) {
        return WhoAmI::NotSaid;
    }
    let raw = Zeroizing::new(format!("{user}:{p}"));
    let auths = [
        Zeroizing::new(format!("Bearer {p}")),
        Zeroizing::new(format!("Basic {}", Base64::encode_string(raw.as_bytes()))),
    ];
    whoami(url, ca_pem, &auths, WHOAMI_DEADLINE)
}

/// Asks each who-am-I endpoint with each `Authorization` value in turn until one names an account
/// or `limit` has passed since the start.
fn whoami(url: &str, ca_pem: Option<&str>, auths: &[Zeroizing<String>], limit: Duration) -> WhoAmI {
    let Some(urls) = whoami_urls(url) else {
        return WhoAmI::NotSaid;
    };
    let end = std::time::Instant::now() + limit;
    // A CA that won't load is the vault's settings, not the server's answer: ask again later.
    let Ok(agent) = agent(ca_pem, limit) else {
        return WhoAmI::Unanswered;
    };
    // Answered: some 2xx, or every try a definite 401/403/404.
    let (mut ok, mut definite) = (false, true);
    for (u, auth) in urls.iter().flat_map(|u| auths.iter().map(move |a| (u, a))) {
        let left = end.saturating_duration_since(std::time::Instant::now());
        if left.is_zero() {
            definite = false;
            break;
        }
        let Ok(r) = agent
            .get(u)
            .header("Authorization", auth.as_str())
            .header("Accept", "application/json")
            .config()
            .timeout_global(Some(left))
            .build()
            .call()
        else {
            definite = false;
            continue;
        };
        match r.status().as_u16() {
            200..=299 => {
                ok = true;
                let name = r
                    .into_body()
                    .with_config()
                    .limit(WHOAMI_MAX)
                    .read_to_string()
                    .ok()
                    .and_then(|b| account_in(&b));
                if let Some(a) = name {
                    return WhoAmI::Named(a);
                }
            }
            401 | 403 | 404 => {}
            _ => definite = false,
        }
    }
    if ok || definite {
        WhoAmI::NotSaid
    } else {
        WhoAmI::Unanswered
    }
}

/// The account name in a who-am-I answer: `login` (Gitea, Forgejo, GitHub) or `username`
/// (GitLab). Shown to people as who they are, so only a forge login's own characters pass
/// (`[A-Za-z0-9._@+-]`, 1 to 100): no bidi, zero-width or look-alike letters to spoof a name.
fn account_in(body: &str) -> Option<String> {
    let v: serde_json::Value = serde_json::from_str(body).ok()?;
    ["login", "username"].iter().find_map(|k| {
        let name = v.get(k)?.as_str()?;
        ((1..=100).contains(&name.len())
            && name
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || "._@+-".contains(c)))
        .then(|| name.to_owned())
    })
}

/// The request URL without userinfo, and the user name it carried.
fn split_user(url: &str) -> (String, Option<String>) {
    match url.split_once("://").and_then(|(_, rest)| {
        let auth = &rest[..rest.find('/').unwrap_or(rest.len())];
        auth.rsplit_once('@').map(|(u, _)| u.to_owned())
    }) {
        Some(u) => (url.replacen(&format!("{u}@"), "", 1), Some(u)),
        None => (url.to_owned(), None),
    }
}

/// Runs `<git> credential <op>` with `input`. `git` missing is `Unavailable`.
fn git_credential(git: &str, op: &str, input: &str) -> Result<Zeroizing<String>> {
    let mut child = Command::new(git)
        .args(["credential", op])
        // A GUI app has no terminal: fail instead of prompting on one. Set but empty, the
        // askpass variables also stop git's fallback to `core.askPass` and SSH_ASKPASS: only the
        // helper the user configured may interact.
        .env("GIT_TERMINAL_PROMPT", "0")
        .env("GIT_ASKPASS", "")
        .env("SSH_ASKPASS", "")
        // Outside any repository: a repo's own `credential.helper` must never run.
        .current_dir(std::env::temp_dir())
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|e| match e.kind() {
            std::io::ErrorKind::NotFound => {
                CoreError::Unavailable("git credential helper not found".into())
            }
            _ => CoreError::Io(e),
        })?;
    if let Some(mut stdin) = child.stdin.take() {
        stdin.write_all(input.as_bytes())?;
    }
    let out = child.wait_with_output()?;
    let text = Zeroizing::new(String::from_utf8_lossy(&out.stdout).into_owned());
    // Scrub the raw buffer too; `text` is a copy.
    let mut raw = out.stdout;
    zeroize::Zeroize::zeroize(&mut raw);
    if !out.status.success() {
        return Err(CoreError::AuthFailed {
            hop: "git credential".into(),
            reason: format!("git credential {op} failed"),
        });
    }
    Ok(text)
}

/// The helper's input for this remote (`protocol`, `host`, `path`) plus `fields`. Any value
/// holding a line break or NUL is refused, as git itself does: it could inject `host=` and draw
/// out another host's credential (CVE-2020-5260 class). The error never echoes the value.
fn describe(url: &str, fields: &[(&str, &str)]) -> Result<Zeroizing<String>> {
    let rest = url.split_once("://").map_or(url, |(_, r)| r);
    let (auth, path) = rest.split_at(rest.find('/').unwrap_or(rest.len()));
    let host = auth.rsplit_once('@').map_or(auth, |(_, h)| h);
    let path = path.trim_start_matches('/');
    let mut out = Zeroizing::new(String::from("protocol=https\n"));
    for (k, v) in [("host", host), ("path", path)].iter().chain(fields) {
        if v.contains(['\n', '\r', '\0']) {
            return Err(CoreError::InvalidInput(format!(
                "credential {k} holds a line break or NUL"
            )));
        }
        out.push_str(&format!("{k}={v}\n"));
    }
    out.push('\n');
    Ok(out)
}

impl Entry {
    fn https_url(&self) -> std::result::Result<&str, CoreError> {
        match &self.ctx.url {
            RemoteUrl::Https { url, .. } => Ok(url),
            _ => Err(CoreError::Internal(
                "hopkeel-https: not an https repository address".into(),
            )),
        }
    }

    fn host(&self) -> String {
        match &self.ctx.url {
            RemoteUrl::Https { host, .. } => host.clone(),
            _ => String::new(),
        }
    }

    /// `Authorization` header value, if this remote has credentials.
    fn authorization(&self) -> Result<Option<Zeroizing<String>>> {
        let basic = |u: &str, p: &str| {
            let raw = Zeroizing::new(format!("{u}:{p}"));
            Some(Zeroizing::new(format!(
                "Basic {}",
                Base64::encode_string(raw.as_bytes())
            )))
        };
        let Some(h) = &self.ctx.https else {
            return Ok(None);
        };
        match &h.cred {
            Credential::Token { user, token } => Ok(basic(user, token.expose_secret())),
            Credential::Helper(_) => {
                let mut f = self.helper.lock().unwrap_or_else(|e| e.into_inner());
                if f.is_none() {
                    let url = self.https_url()?;
                    let user = split_user(url).1;
                    let fields: Vec<(&str, &str)> =
                        user.iter().map(|u| ("username", u.as_str())).collect();
                    let out = git_credential(&self.git, "fill", &describe(url, &fields)?)?;
                    let field = |k: &str| {
                        out.lines()
                            .find_map(|l| l.strip_prefix(k).map(str::to_owned))
                    };
                    let (Some(user), Some(pass)) = (field("username="), field("password=")) else {
                        return Err(CoreError::AuthFailed {
                            hop: self.host(),
                            reason: "git credential helper gave no credentials".into(),
                        });
                    };
                    // Goes into a header and back to the helper: no control characters.
                    if user.contains(char::is_control) || pass.contains(char::is_control) {
                        return Err(CoreError::AuthFailed {
                            hop: self.host(),
                            reason: "git credential helper gave a malformed credential".into(),
                        });
                    }
                    *f = Some(Filled {
                        user,
                        pass: SecretString::from(pass),
                        approved: false,
                    });
                }
                Ok(f.as_ref()
                    .and_then(|f| basic(&f.user, f.pass.expose_secret())))
            }
            Credential::Agent | Credential::Connection(_) => Ok(None),
        }
    }

    /// Tell the credential helper whether its credentials worked (best effort).
    fn verdict(&self, ok: bool) {
        let mut f = self.helper.lock().unwrap_or_else(|e| e.into_inner());
        let (Some(filled), Ok(url)) = (f.as_mut(), self.https_url()) else {
            return;
        };
        if ok && filled.approved {
            return;
        }
        let fields = [
            ("username", filled.user.as_str()),
            ("password", filled.pass.expose_secret()),
        ];
        // Best effort: a helper that cannot store or forget must not fail the sync; input that
        // `describe` refuses is simply not sent.
        if let Ok(input) = describe(url, &fields) {
            let _ = git_credential(&self.git, if ok { "approve" } else { "reject" }, &input);
        }
        if ok {
            filled.approved = true;
            if let Some(HttpsCtx {
                cred: Credential::Helper(slot),
                ..
            }) = &self.ctx.https
            {
                *slot.lock().unwrap_or_else(|e| e.into_inner()) =
                    Some((filled.user.clone(), filled.pass.clone()));
            }
        } else {
            *f = None;
        }
    }
}

/// ureq reports a body timeout as an `io::Error` wrapping its own `Timeout`.
fn timed_out(e: &std::io::Error) -> bool {
    e.kind() == std::io::ErrorKind::TimedOut
        || e.get_ref()
            .and_then(|i| i.downcast_ref::<ureq::Error>())
            .is_some_and(|u| matches!(u, ureq::Error::Timeout(_)))
}

struct Stream {
    entry: Arc<Entry>,
    url: String,
    /// `(content type, accept)` of the POST; `None` for the GET.
    post: Option<(&'static str, &'static str)>,
    /// The advertisement content type the GET must answer with.
    expect: &'static str,
    body: Vec<u8>,
    resp: Option<Box<dyn Read + Send>>,
}

impl Stream {
    fn send(&self) -> Result<ureq::http::Response<ureq::Body>> {
        let agent = self
            .entry
            .agent
            .get_or_init(|| {
                agent(
                    self.entry
                        .ctx
                        .https
                        .as_ref()
                        .and_then(|h| h.ca_pem.as_deref()),
                    IDLE_TIMEOUT,
                )
            })
            .as_ref()
            .map_err(|e| CoreError::Remote(e.clone()))?;
        let auth = self.entry.authorization()?;
        // Not reaching the server at all is `Io` (the sync engine's "offline"); anything the
        // server or TLS said (a bad certificate is an io error too) stays `Remote`.
        let remote = |e: ureq::Error| match e {
            ureq::Error::Timeout(_) => CoreError::Timeout,
            ureq::Error::Io(e) if unreachable(&e) => CoreError::Io(e),
            ureq::Error::HostNotFound | ureq::Error::ConnectionFailed => {
                CoreError::Io(std::io::Error::other(e.to_string()))
            }
            e => CoreError::Remote(e.to_string()),
        };
        let mut url = self.url.clone();
        for _ in 0..=MAX_REDIRECTS {
            let r = match self.post {
                None => {
                    let mut q = agent.get(&url);
                    if let Some(a) = &auth {
                        q = q.header("Authorization", a.as_str());
                    }
                    q.call().map_err(remote)?
                }
                Some((ctype, accept)) => {
                    let mut q = agent
                        .post(&url)
                        .header("Content-Type", ctype)
                        .header("Accept", accept);
                    if let Some(a) = &auth {
                        q = q.header("Authorization", a.as_str());
                    }
                    q.send(&self.body[..]).map_err(remote)?
                }
            };
            if !r.status().is_redirection() {
                return Ok(r);
            }
            let location = r
                .headers()
                .get("location")
                .and_then(|l| l.to_str().ok())
                .ok_or_else(|| CoreError::Remote("redirect without a location".into()))?;
            url = follow(&url, location)?;
        }
        Err(CoreError::Remote("too many redirects".into()))
    }

    fn open(&mut self) -> Result<Box<dyn Read + Send>> {
        let r = self.send()?;
        let status = r.status().as_u16();
        if status == 401 {
            self.entry.verdict(false);
            return Err(CoreError::AuthFailed {
                hop: self.entry.host(),
                reason: "HTTP 401: the server refused the credentials".into(),
            });
        }
        if !r.status().is_success() {
            return Err(CoreError::Remote(format!(
                "HTTP {status} from {}",
                self.entry.host()
            )));
        }
        let ctype = r
            .headers()
            .get("content-type")
            .and_then(|c| c.to_str().ok())
            .unwrap_or("");
        if !ctype.starts_with(self.expect) {
            return Err(CoreError::Remote(format!(
                "{} doesn't answer the way Hopkeel expects (content type {ctype:?})",
                self.entry.host()
            )));
        }
        self.entry.verdict(true);
        Ok(Box::new(
            r.into_body().into_with_config().limit(MAX_BODY).reader(),
        ))
    }
}

impl Read for Stream {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        let resp = match &mut self.resp {
            Some(r) => r,
            None => match self.open() {
                Ok(r) => self.resp.insert(r),
                Err(e) => {
                    let text = e.to_string();
                    self.entry.fail(e);
                    return Err(std::io::Error::other(text));
                }
            },
        };
        resp.read(buf).inspect_err(|e| {
            if timed_out(e) {
                self.entry.fail(CoreError::Timeout);
            }
        })
    }
}

impl Write for Stream {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        self.body.extend_from_slice(buf);
        Ok(buf.len())
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

impl SmartSubtransport for Sub {
    fn action(
        &self,
        url: &str,
        action: Service,
    ) -> std::result::Result<Box<dyn SmartSubtransportStream>, git2::Error> {
        let entry = lookup(url)?;
        let base = entry
            .https_url()
            .map(|u| split_user(u).0)
            .map_err(|e| git2::Error::from_str(&e.to_string()))?;
        let (path, post, expect) = match action {
            Service::UploadPackLs => (
                "/info/refs?service=git-upload-pack",
                None,
                "application/x-git-upload-pack-advertisement",
            ),
            Service::ReceivePackLs => (
                "/info/refs?service=git-receive-pack",
                None,
                "application/x-git-receive-pack-advertisement",
            ),
            Service::UploadPack => (
                "/git-upload-pack",
                Some((
                    "application/x-git-upload-pack-request",
                    "application/x-git-upload-pack-result",
                )),
                "application/x-git-upload-pack-result",
            ),
            Service::ReceivePack => (
                "/git-receive-pack",
                Some((
                    "application/x-git-receive-pack-request",
                    "application/x-git-receive-pack-result",
                )),
                "application/x-git-receive-pack-result",
            ),
        };
        Ok(Box::new(Stream {
            entry,
            url: format!("{base}{path}"),
            post,
            expect,
            body: vec![],
            resp: None,
        }))
    }

    fn close(&self) -> std::result::Result<(), git2::Error> {
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn redirects_stay_on_the_same_https_origin() {
        let from = "https://Git.Example:443/v.git/info/refs?service=git-upload-pack";
        assert_eq!(
            follow(from, "/moved/info/refs").unwrap(),
            "https://git.example:443/moved/info/refs"
        );
        assert_eq!(
            follow(from, "https://git.example/x").unwrap(),
            "https://git.example:443/x"
        );
        assert_eq!(
            follow(from, "https://user@git.example:443/x").unwrap(),
            "https://git.example:443/x"
        );
        for (to, needle) in [
            ("https://evil.example/x", "evil.example"),
            ("https://git.example:8443/x", "git.example:8443"),
            (
                "https://git.example.evil.example/x",
                "git.example.evil.example",
            ),
            ("http://git.example/x", "not an https URL"),
            ("//evil.example/x", "not an https URL"),
            ("relative/x", "not an https URL"),
        ] {
            let e = follow(from, to).unwrap_err().to_string();
            assert!(e.contains(needle), "{to}: {e}");
        }
    }

    #[test]
    fn userinfo_is_split_off_the_request_url() {
        assert_eq!(
            split_user("https://priya@h:3443/v.git"),
            ("https://h:3443/v.git".into(), Some("priya".into()))
        );
        assert_eq!(split_user("https://h/a@b"), ("https://h/a@b".into(), None));
        assert_eq!(
            &*describe("https://priya@h:3443/team/v.git", &[("username", "priya")]).unwrap(),
            "protocol=https\nhost=h:3443\npath=team/v.git\nusername=priya\n\n"
        );
    }

    #[test]
    fn credential_input_refuses_line_breaks_and_nul() {
        for (url, fields) in [
            (
                "https://h/v.git",
                vec![("username", "a\nhost=evil.example")],
            ),
            (
                "https://h/v.git",
                vec![("username", "a"), ("password", "p\rq")],
            ),
            ("https://h/v.git", vec![("password", "p\0")]),
            ("https://h/v\nhost=evil.example", vec![]),
            // The userinfo never reaches the input by itself (it comes in as the username field).
            ("https://h\nhost=evil.example/v.git", vec![]),
        ] {
            let e = describe(url, &fields).unwrap_err();
            assert!(matches!(e, CoreError::InvalidInput(_)), "{url:?}: {e}");
            assert!(!e.to_string().contains("evil"), "no field text echoed: {e}");
        }
    }

    #[test]
    fn missing_git_is_unavailable() {
        let e = git_credential("hopkeel-no-such-git-binary", "fill", "").unwrap_err();
        assert!(
            matches!(&e, CoreError::Unavailable(m) if m == "git credential helper not found"),
            "{e}"
        );
    }
}

/// A local TLS server (the Gitea fixture's certificate, `localhost`) for the transport tests.
#[cfg(test)]
pub(crate) mod server_tests {
    use std::io::Read;
    use std::time::{Duration, Instant};

    // Only the helper tests use these, and they run a shell script: unix only.
    #[cfg(unix)]
    use git2::transport::{Service, SmartSubtransport};

    #[cfg(unix)]
    use super::super::{register, ApprovedSlot, Credential, HttpsCtx, RemoteUrl, TransportCtx};
    use super::*;

    pub(crate) use crate::testing::{ca_pem, serve};

    #[test]
    fn a_stalled_body_times_out() {
        let (port, _rx) = serve(
            |_| b"HTTP/1.1 200 OK\r\nContent-Length: 10\r\n\r\nx".to_vec(),
            true,
        );
        let a = agent(Some(&ca_pem()), Duration::from_millis(300)).unwrap();
        let r = a
            .get(&format!("https://localhost:{port}/x"))
            .call()
            .unwrap();
        let mut body = r.into_body().into_reader();
        let mut buf = vec![];
        let t = Instant::now();
        let e = body.read_to_end(&mut buf).unwrap_err();
        assert!(timed_out(&e), "{e}");
        assert!(t.elapsed() < Duration::from_secs(5));
    }

    #[test]
    fn account_in_reads_login_or_username() {
        assert_eq!(
            account_in(r#"{"id":3,"login":"priya-ops"}"#).as_deref(),
            Some("priya-ops")
        );
        assert_eq!(
            account_in(r#"{"id":3,"username":"priya","name":"Priya"}"#).as_deref(),
            Some("priya")
        );
        for none in [
            "<html>sign in</html>",
            r#"{"login":""}"#,
            r#"{"login":3}"#,
            r#"{"name":"Priya"}"#,
            r#"["login"]"#,
            "{\"login\":\"a\\u0007b\"}",
            // Spoofing: a right-to-left override, a zero-width space, a look-alike letter.
            "{\"login\":\"priya\\u202eops\"}",
            "{\"login\":\"pri\\u200bya\"}",
            "{\"login\":\"pr\\u0456ya\"}",
            r#"{"login":"priya ops"}"#,
        ] {
            assert_eq!(account_in(none), None, "{none}");
        }
        assert_eq!(
            account_in(&format!(r#"{{"login":"{}"}}"#, "a".repeat(101))),
            None
        );
    }

    /// github.com is asked on api.github.com; every other host, Enterprise included, on its own.
    #[test]
    fn whoami_goes_to_the_remotes_own_host_or_githubs_api() {
        assert_eq!(
            whoami_urls("https://github.com/team/vault.git").unwrap(),
            vec!["https://api.github.com/user"]
        );
        assert_eq!(
            whoami_urls("https://someone@GitHub.com:443/team/vault.git").unwrap(),
            vec!["https://api.github.com/user"]
        );
        for (url, base) in [
            (
                "https://git.example.com/t/v.git",
                "https://git.example.com:443",
            ),
            (
                "https://github.com.example.com/t/v.git",
                "https://github.com.example.com:443",
            ),
            (
                "https://gh.example.com:8443/t/v.git",
                "https://gh.example.com:8443",
            ),
            ("https://github.com:8443/t/v.git", "https://github.com:8443"),
        ] {
            let urls = whoami_urls(url).unwrap();
            assert_eq!(urls.len(), 4, "{url}");
            assert!(
                urls.iter().all(|u| u.starts_with(&format!("{base}/"))),
                "{urls:?}"
            );
            assert!(urls.contains(&format!("{base}/api/v3/user")), "{urls:?}");
        }
        assert_eq!(whoami_urls("ssh://git@github.com/t/v.git"), None);
    }

    /// A host that never answers holds the whole lookup no longer than its deadline.
    #[test]
    fn a_stalling_host_ends_the_lookup_at_the_deadline() {
        let (port, _rx) = serve(|_| Vec::new(), true);
        let t = Instant::now();
        let got = whoami(
            &format!("https://localhost:{port}/v.git"),
            Some(&ca_pem()),
            &[Zeroizing::new("Bearer t".to_owned())],
            Duration::from_millis(800),
        );
        assert_eq!(got, WhoAmI::Unanswered, "a timeout leaves it to ask again");
        assert!(t.elapsed() < Duration::from_secs(3), "{:?}", t.elapsed());
    }

    /// Only a server that answered is not asked again: every endpoint a definite 401/403/404, or a
    /// 2xx. A refused connection or another status leaves it to ask again.
    #[test]
    fn only_a_definite_answer_counts_as_asked() {
        let tok = SecretString::from("t");
        let status = |line: &'static str| {
            let (port, _rx) = serve(
                move |req| {
                    let code = if req.starts_with("GET /api/v4/user ") {
                        line
                    } else {
                        "401 Unauthorized"
                    };
                    format!("HTTP/1.1 {code}\r\nConnection: close\r\nContent-Length: 0\r\n\r\n")
                        .into_bytes()
                },
                false,
            );
            account_of(
                &format!("https://localhost:{port}/v.git"),
                Some(&ca_pem()),
                &tok,
            )
        };
        assert_eq!(status("404 Not Found"), WhoAmI::NotSaid);
        assert_eq!(status("403 Forbidden"), WhoAmI::NotSaid);
        assert_eq!(status("200 OK"), WhoAmI::NotSaid, "a 2xx without a name");
        assert_eq!(status("503 Service Unavailable"), WhoAmI::Unanswered);
        assert_eq!(status("302 Found"), WhoAmI::Unanswered);
        assert!(WhoAmI::NotSaid.answered() && !WhoAmI::Unanswered.answered());
        // Nothing listening: offline.
        let port = std::net::TcpListener::bind("127.0.0.1:0")
            .unwrap()
            .local_addr()
            .unwrap()
            .port();
        let got = account_of(
            &format!("https://localhost:{port}/v.git"),
            Some(&ca_pem()),
            &tok,
        );
        assert_eq!(got, WhoAmI::Unanswered);
    }

    /// What git's credential helper gave: the password as a token, then as Basic auth.
    #[test]
    fn a_helper_login_is_tried_as_a_token_then_basic() {
        let (port, rx) = serve(
            |req| {
                if req.contains("Basic ") && req.starts_with("GET /api/v1/user ") {
                    let b = r#"{"login":"priya"}"#;
                    format!("HTTP/1.1 200 OK\r\nContent-Length: {}\r\n\r\n{b}", b.len())
                        .into_bytes()
                } else {
                    b"HTTP/1.1 401 Unauthorized\r\nConnection: close\r\nContent-Length: 0\r\n\r\n"
                        .to_vec()
                }
            },
            false,
        );
        let url = format!("https://localhost:{port}/v.git");
        let got = account_of_login(&url, Some(&ca_pem()), "priya", &SecretString::from("pw"));
        assert_eq!(got, WhoAmI::Named("priya".into()));
        let reqs: Vec<String> = rx.try_iter().collect();
        assert_eq!(reqs.len(), 2, "{reqs:?}");
        assert!(
            reqs[0]
                .to_ascii_lowercase()
                .contains("authorization: bearer pw"),
            "{}",
            reqs[0]
        );
        assert!(reqs[1].contains("Basic cHJpeWE6cHc="), "{}", reqs[1]);
    }

    /// Endpoints in order on the remote's own host, the token in the header only, a redirect
    /// not followed, an HTML 200 not taken: the first JSON answer with a name wins.
    #[test]
    fn account_of_asks_the_same_host_with_the_token_in_a_header() {
        let (port, rx) = serve(
            |req| {
                let path = req.split_whitespace().nth(1).unwrap_or("").to_owned();
                match path.as_str() {
                    "/api/v1/user" => {
                        b"HTTP/1.1 302 Found\r\nConnection: close\r\nLocation: https://example.com/\r\nContent-Length: 0\r\n\r\n".to_vec()
                    }
                    "/api/v4/user" => {
                        let b = r#"{"id":7,"username":"priya-ops"}"#;
                        format!("HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n{b}", b.len()).into_bytes()
                    }
                    _ => b"HTTP/1.1 200 OK\r\nContent-Length: 6\r\n\r\n<html>".to_vec(),
                }
            },
            false,
        );
        let tok = SecretString::from("s3cret-tok");
        let url = format!("https://someone@localhost:{port}/team/vault.git");
        assert_eq!(
            account_of(&url, Some(&ca_pem()), &tok),
            WhoAmI::Named("priya-ops".into())
        );
        let reqs: Vec<String> = rx.try_iter().collect();
        assert_eq!(reqs.len(), 2, "stops at the first answer: {reqs:?}");
        assert!(reqs[0].starts_with("GET /api/v1/user HTTP/1.1"));
        assert!(reqs[1].starts_with("GET /api/v4/user HTTP/1.1"));
        for r in &reqs {
            assert!(r.contains("Bearer s3cret-tok"), "{r}");
            assert_eq!(
                r.matches("s3cret-tok").count(),
                1,
                "only in the header: {r}"
            );
        }
        // Without the pinned CA the OS store doesn't know the fixture: nothing is sent.
        assert_eq!(account_of(&url, None, &tok), WhoAmI::Unanswered);
        assert_eq!(
            account_of("ssh://git@localhost/v.git", None, &tok),
            WhoAmI::NotSaid
        );
    }

    /// A stand-in for `git` that logs each `credential <op>` and its input, and answers `fill`
    /// with `fill_out`.
    #[cfg(unix)]
    fn stub_git(dir: &std::path::Path, fill_out: &str) -> (String, std::path::PathBuf) {
        use std::os::unix::fs::PermissionsExt;
        let log = dir.join("log");
        let out = dir.join("fill.out");
        std::fs::write(&out, fill_out).unwrap();
        let script = dir.join("git");
        std::fs::write(
            &script,
            format!(
                "#!/bin/sh\necho \"op=$2 cwd=$(pwd) askpass=[${{GIT_ASKPASS-unset}}][${{SSH_ASKPASS-unset}}] tp=$GIT_TERMINAL_PROMPT\" >> '{l}'\ncat >> '{l}'\n[ \"$2\" = fill ] && cat '{o}'\nexit 0\n",
                l = log.display(),
                o = out.display()
            ),
        )
        .unwrap();
        std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).unwrap();
        // A process forked by a parallel test can briefly hold the script's write descriptor
        // (ETXTBSY); wait until it is executable before the real run.
        for _ in 0..100 {
            match std::process::Command::new(&script)
                .arg("probe")
                .arg("probe")
                .output()
            {
                Err(e) if e.raw_os_error() == Some(26) => {
                    std::thread::sleep(Duration::from_millis(10));
                }
                _ => break,
            }
        }
        let _ = std::fs::remove_file(&log);
        (script.display().to_string(), log)
    }

    /// One `info/refs` GET through the subtransport, with the helper stub as `git`.
    #[cfg(unix)]
    fn ls_with_helper(
        status: &str,
        fill_out: &str,
    ) -> (
        std::io::Result<usize>,
        Option<CoreError>,
        String,
        Vec<String>,
        ApprovedSlot,
    ) {
        let rt = tokio::runtime::Builder::new_current_thread()
            .build()
            .unwrap();
        let tmp = tempfile::tempdir().unwrap();
        let (git, log) = stub_git(tmp.path(), fill_out);
        let reply = format!(
            "HTTP/1.1 {status}\r\nContent-Type: application/x-git-upload-pack-advertisement\r\nContent-Length: 4\r\n\r\n0000"
        );
        let (port, rx) = serve(move |_| reply.clone().into_bytes(), false);
        let slot = ApprovedSlot::default();
        let (url, guard) = register(
            TransportCtx {
                url: RemoteUrl::parse(&format!("https://priya@localhost:{port}/team/v.git"))
                    .unwrap(),
                ssh: None,
                https: Some(HttpsCtx {
                    ca_pem: Some(ca_pem()),
                    cred: Credential::Helper(slot.clone()),
                }),
                rt: rt.handle().clone(),
            }
            .into(),
            git,
        );
        let mut s = Sub.action(&url, Service::UploadPackLs).unwrap();
        let mut buf = [0u8; 16];
        let r = s.read(&mut buf);
        drop(s);
        let log = std::fs::read_to_string(log).unwrap_or_default();
        (r, guard.take_failure(), log, rx.try_iter().collect(), slot)
    }

    #[cfg(unix)]
    #[test]
    fn helper_fills_before_the_request_and_approves_on_success() {
        let (r, fail, log, reqs, slot) = ls_with_helper("200 OK", "username=u\npassword=p\n");
        assert_eq!(r.unwrap(), 4);
        // Approved credentials are handed back for rounds that must not run the helper.
        let held = slot.lock().unwrap().take().unwrap();
        assert_eq!((held.0.as_str(), held.1.expose_secret()), ("u", "p"));
        // Only the helper the user chose may interact: no askpass fallback, no terminal.
        assert!(log.contains("askpass=[][] tp=0"), "{log}");
        assert!(fail.is_none());
        let fill = log.find("op=fill").unwrap();
        let approve = log.find("op=approve").unwrap();
        assert!(fill < approve, "{log}");
        assert!(!log.contains("op=reject"), "{log}");
        // Fill described the remote (with the URL's user); approve echoed the credentials.
        assert!(log.contains("protocol=https\nhost=localhost:"), "{log}");
        assert!(log.contains("path=team/v.git\nusername=priya\n\n"), "{log}");
        assert!(log.contains("username=u\npassword=p\n\n"), "{log}");
        // Never run inside a repository whose config could name a helper. `pwd` prints the
        // resolved path, and macOS's temp dir sits behind a symlink (/var -> /private/var).
        let tmp = std::fs::canonicalize(std::env::temp_dir()).unwrap();
        assert!(
            log.contains(&format!(
                "cwd={}",
                tmp.display().to_string().trim_end_matches('/')
            )),
            "{log}"
        );
        assert_eq!(reqs.len(), 1);
        assert!(
            reqs[0].contains("authorization: Basic dTpw\r\n")
                || reqs[0].contains("Authorization: Basic dTpw\r\n"),
            "{}",
            reqs[0]
        );
    }

    #[cfg(unix)]
    #[test]
    fn helper_rejects_on_401() {
        let (r, fail, log, _, slot) =
            ls_with_helper("401 Unauthorized", "username=u\npassword=bad\n");
        assert!(
            slot.lock().unwrap().is_none(),
            "nothing kept from a refused fill"
        );
        assert!(r.is_err());
        assert!(
            matches!(fail, Some(CoreError::AuthFailed { .. })),
            "{fail:?}"
        );
        assert!(
            log.contains("op=fill") && log.contains("op=reject"),
            "{log}"
        );
        assert!(!log.contains("op=approve"), "{log}");
        assert!(log.contains("username=u\npassword=bad\n\n"), "{log}");
    }

    #[cfg(unix)]
    #[test]
    fn helper_output_with_a_bad_field_is_refused_before_any_request() {
        for out in [
            "username=u\rx\npassword=p\n",
            "username=u\npassword=p\0q\n",
            "username=u\n",
        ] {
            let (r, fail, log, reqs, _) = ls_with_helper("200 OK", out);
            assert!(r.is_err(), "{out:?}");
            assert!(
                matches!(
                    fail,
                    Some(CoreError::AuthFailed { .. } | CoreError::InvalidInput(_))
                ),
                "{out:?}: {fail:?}"
            );
            assert!(reqs.is_empty(), "{out:?}: no request sent");
            assert!(!log.contains("op=approve"), "{log}");
        }
    }
}
