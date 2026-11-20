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

use super::{lookup, Credential, Entry, RemoteUrl};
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

fn agent(ca_pem: Option<&str>) -> std::result::Result<ureq::Agent, String> {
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
                return Err("the vault's CA holds no PEM certificate".into());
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
        .build()
        .into())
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
        // A GUI app has no terminal: fail instead of prompting on one.
        .env("GIT_TERMINAL_PROMPT", "0")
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
                "hopkeel-https: not an https remote".into(),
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
            Credential::Helper => {
                let mut f = self.helper.lock().unwrap_or_else(|e| e.into_inner());
                if f.is_none() {
                    let url = self.https_url()?;
                    let user = split_user(url).1;
                    let fields: Vec<(&str, &str)> =
                        user.iter().map(|u| ("username", u.as_str())).collect();
                    let out = git_credential("git", "fill", &describe(url, &fields)?)?;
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
            let _ = git_credential("git", if ok { "approve" } else { "reject" }, &input);
        }
        if ok {
            filled.approved = true;
        } else {
            *f = None;
        }
    }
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
                )
            })
            .as_ref()
            .map_err(|e| CoreError::Remote(e.clone()))?;
        let auth = self.entry.authorization()?;
        let remote = |e: ureq::Error| CoreError::Remote(e.to_string());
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
                "{} is not a smart git server (content type {ctype:?})",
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
        resp.read(buf)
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
