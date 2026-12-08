//! The libgit2 transports behind [`super::GitRemote`] (M3-R1, M3-R2).
//!
//! libgit2 picks a transport by URL prefix and its factory sees only the URL, so each fetch or
//! push registers its [`TransportCtx`] here for the call's duration ([`with_ctx`]) and hands
//! libgit2 a rewritten URL carrying the context's id: `hopkeel-ssh://<id>/<percent-encoded URL>`.
//! Local paths go to libgit2's built-in local transport unchanged.
pub(crate) mod https;
mod ssh;

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, LazyLock, Mutex, OnceLock};

use secrecy::SecretString;

pub use https::{account_of, account_of_login, WhoAmI};
pub use ssh::dial_strict;

use crate::ssh::Connection;
use crate::{CoreError, Result};

/// A read or write that makes no progress for this long fails (both transports).
pub const IDLE_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(60);

const SSH_PREFIX: &str = "hopkeel-ssh";
const HTTPS_PREFIX: &str = "hopkeel-https";

/// A remote as the user typed it, checked. `http://`, `git://` and https URLs carrying a
/// password are refused.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RemoteUrl {
    /// `ssh://[user@]host[:port]/path` or scp-style `[user@]host:path`; `path` is kept raw and
    /// given to `git-upload-pack` / `git-receive-pack` as typed.
    Ssh {
        user: Option<String>,
        host: String,
        port: u16,
        path: String,
    },
    /// `url` is the whole URL as typed (no trailing `/`); `host` is its host name.
    Https {
        url: String,
        host: String,
    },
    Local(PathBuf),
}

fn bad(why: &str) -> CoreError {
    CoreError::InvalidInput(format!("repository address: {why}"))
}

/// `host[:port]` or `[v6][:port]` → (host, port); `None` port when absent.
fn host_port(auth: &str) -> Result<(String, Option<u16>)> {
    let (host, port) = match auth.strip_prefix('[') {
        Some(rest) => {
            let (h, after) = rest.split_once(']').ok_or_else(|| bad("unclosed ["))?;
            match after {
                "" => (h, None),
                a => (
                    h,
                    Some(a.strip_prefix(':').ok_or_else(|| bad("junk after ]"))?),
                ),
            }
        }
        None => match auth.rsplit_once(':') {
            Some((h, p)) => (h, Some(p)),
            None => (auth, None),
        },
    };
    if host.is_empty() {
        return Err(bad("no host"));
    }
    let port = match port {
        None => None,
        Some(p) => match p.parse::<u16>() {
            Ok(n) if n > 0 => Some(n),
            _ => return Err(bad("bad port")),
        },
    };
    Ok((host.to_owned(), port))
}

/// Any control character, literal or percent-encoded (`%00`–`%1F`, `%7F`). A line break in a
/// URL could inject fields into `git credential` input (CVE-2020-5260 class).
fn has_control(s: &str) -> bool {
    let b = s.as_bytes();
    s.chars().any(char::is_control)
        || b.windows(3).any(|w| {
            w[0] == b'%'
                && matches!(
                    (w[1].to_ascii_uppercase(), w[2].to_ascii_uppercase()),
                    (b'0' | b'1', b'0'..=b'9' | b'A'..=b'F') | (b'7', b'F')
                )
        })
}

/// Userinfo holding a password: a `:`, literal or percent-encoded.
fn has_password(user: &str) -> bool {
    user.contains(':') || user.to_ascii_lowercase().contains("%3a")
}

/// Splits `user@rest` on the last `@`; an empty user is refused.
fn user_at(s: &str) -> Result<(Option<String>, &str)> {
    match s.rsplit_once('@') {
        Some(("", _)) => Err(bad("empty user name")),
        Some((u, rest)) => Ok((Some(u.to_owned()), rest)),
        None => Ok((None, s)),
    }
}

impl RemoteUrl {
    pub fn parse(s: &str) -> Result<RemoteUrl> {
        let s = s.trim();
        if s.is_empty() {
            return Err(bad("empty"));
        }
        if has_control(s) {
            return Err(bad("control characters are not allowed"));
        }
        if let Some((scheme, rest)) = s.split_once("://") {
            let (auth, path) = rest.split_at(rest.find('/').unwrap_or(rest.len()));
            return match scheme.to_ascii_lowercase().as_str() {
                "https" => {
                    let (user, hp) = user_at(auth)?;
                    // Credentials never live in the URL (and never in an error).
                    if user.as_deref().is_some_and(has_password) {
                        return Err(bad("https URLs must not carry a password"));
                    }
                    let (host, _) = host_port(hp)?;
                    Ok(RemoteUrl::Https {
                        url: s.trim_end_matches('/').to_owned(),
                        host,
                    })
                }
                "ssh" => {
                    let (user, hp) = user_at(auth)?;
                    if user.as_deref().is_some_and(has_password) {
                        return Err(bad("ssh URLs must not carry a password"));
                    }
                    let (host, port) = host_port(hp)?;
                    if path.len() < 2 {
                        return Err(bad("the address has no path"));
                    }
                    Ok(RemoteUrl::Ssh {
                        user,
                        host,
                        port: port.unwrap_or(22),
                        path: path.to_owned(),
                    })
                }
                "http" | "git" => Err(bad("only https, ssh and local paths are allowed (unencrypted transports are refused)")),
                _ => Err(bad("unsupported scheme")),
            };
        }
        // scp-style `[user@]host:path`: a colon before any slash, and not a Windows drive (`C:\`).
        let b = s.as_bytes();
        let drive = b.len() >= 3
            && b[0].is_ascii_alphabetic()
            && b[1] == b':'
            && matches!(b[2], b'\\' | b'/');
        match s.split_once(':') {
            Some((auth, path)) if !auth.contains(['/', '\\']) && !drive => {
                let (user, host) = user_at(auth)?;
                if host.is_empty() || path.is_empty() {
                    return Err(bad("expected [user@]host:path"));
                }
                // `user:pass@host:path` splits at the first colon; refuse rather than guess.
                let first = path.split('/').next().unwrap_or("");
                if user.as_deref().is_some_and(has_password) {
                    return Err(bad("ssh URLs must not carry a password"));
                }
                if user.is_none() && first.contains('@') {
                    return Err(bad(
                        "an scp-style path must not contain '@' (write ssh://user@host/path)",
                    ));
                }
                // git-upload-pack would read it as an option.
                if path.starts_with('-') {
                    return Err(bad("the address's path must not start with '-'"));
                }
                Ok(RemoteUrl::Ssh {
                    user,
                    host: host.to_owned(),
                    port: 22,
                    path: path.to_owned(),
                })
            }
            _ => Ok(RemoteUrl::Local(PathBuf::from(s))),
        }
    }

    /// The URL in its usual spelling (what the rewritten libgit2 URL carries).
    fn display(&self) -> String {
        match self {
            RemoteUrl::Ssh {
                user,
                host,
                port,
                path,
            } => {
                let user = user.as_ref().map(|u| format!("{u}@")).unwrap_or_default();
                let host = if host.contains(':') {
                    format!("[{host}]")
                } else {
                    host.clone()
                };
                if *port == 22 && !path.starts_with('/') {
                    format!("{user}{host}:{path}")
                } else {
                    format!("ssh://{user}{host}:{port}{path}")
                }
            }
            RemoteUrl::Https { url, .. } => url.clone(),
            RemoteUrl::Local(p) => p.display().to_string(),
        }
    }
}

/// Everything but RFC 3986 unreserved characters as `%XX`.
fn percent_encode(s: &str) -> String {
    s.bytes()
        .map(|b| match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'.' | b'_' | b'~' => {
                (b as char).to_string()
            }
            _ => format!("%{b:02X}"),
        })
        .collect()
}

/// `(user, password)` from a `git credential fill` the server accepted.
pub type ApprovedSlot = Arc<Mutex<Option<(String, SecretString)>>>;

/// How a remote proves who we are.
pub enum Credential {
    /// ssh through the agent (the app dials the connection).
    Agent,
    /// ssh over this already-authenticated connection.
    Connection(Arc<Connection>),
    /// https through `git credential fill/approve/reject`; needs `git` on PATH. Credentials the
    /// server accepted are also put in the slot, so a later round that must not run the helper
    /// (a background one) can sign in with them as a token.
    Helper(ApprovedSlot),
    /// https Basic auth with an access token.
    Token { user: String, token: SecretString },
}

/// https settings for one vault.
///
/// Trust: with `ca_pem` set, **only** that CA (PEM, one or more certificates) is trusted, not the
/// OS store as well: ureq 3.5 takes either the platform verifier or a fixed root set, never both
/// (controller ruling, Task 6; stricter than the plan's "OS store plus the vault's CA"). Without
/// it, the OS trust store through rustls-platform-verifier.
pub struct HttpsCtx {
    pub ca_pem: Option<String>,
    pub cred: Credential,
}

/// Everything one fetch or push needs that libgit2 cannot carry.
pub struct TransportCtx {
    pub url: RemoteUrl,
    /// The app-dialled connection for an ssh remote (strict host keys, agent, Keychain).
    pub ssh: Option<Arc<Connection>>,
    pub https: Option<HttpsCtx>,
    /// The runtime the ssh connection lives on; the transport bridges to it with `block_on`.
    pub rt: tokio::runtime::Handle,
}

/// A registered context plus what the transport learns during the call.
struct Entry {
    ctx: Arc<TransportCtx>,
    /// The first typed failure (401, redirect, TLS), which libgit2 would flatten to text.
    failure: Mutex<Option<CoreError>>,
    /// Built on first use, shared by the call's requests.
    agent: OnceLock<std::result::Result<ureq::Agent, String>>,
    /// Credentials `git credential fill` gave for this call.
    helper: Mutex<Option<https::Filled>>,
    /// The `git` binary the credential helper runs through (tests substitute a stub).
    git: String,
}

impl Entry {
    fn fail(&self, e: CoreError) {
        let mut f = self.failure.lock().unwrap_or_else(|e| e.into_inner());
        if f.is_none() {
            *f = Some(e);
        }
    }
}

static CTXS: LazyLock<Mutex<HashMap<u64, Arc<Entry>>>> = LazyLock::new(Default::default);
static NEXT: AtomicU64 = AtomicU64::new(1);

/// Keeps a context registered; dropping it unregisters.
#[must_use]
pub struct CtxGuard {
    id: u64,
    entry: Arc<Entry>,
}

impl CtxGuard {
    /// The typed failure the transport recorded, if any.
    pub fn take_failure(&self) -> Option<CoreError> {
        self.entry
            .failure
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .take()
    }
}

impl Drop for CtxGuard {
    fn drop(&mut self) {
        CTXS.lock()
            .unwrap_or_else(|e| e.into_inner())
            .remove(&self.id);
    }
}

/// Register `ctx` for one call; returns the URL to give libgit2.
pub fn with_ctx(ctx: impl Into<Arc<TransportCtx>>) -> (String, CtxGuard) {
    register(ctx.into(), "git".into())
}

/// `with_ctx` with the `git` binary for the credential helper.
fn register(ctx: Arc<TransportCtx>, git: String) -> (String, CtxGuard) {
    let id = NEXT.fetch_add(1, Ordering::Relaxed);
    let url = match &ctx.url {
        RemoteUrl::Local(p) => p.display().to_string(),
        RemoteUrl::Ssh { .. } => {
            format!("{SSH_PREFIX}://{id}/{}", percent_encode(&ctx.url.display()))
        }
        RemoteUrl::Https { .. } => format!(
            "{HTTPS_PREFIX}://{id}/{}",
            percent_encode(&ctx.url.display())
        ),
    };
    let entry = Arc::new(Entry {
        ctx,
        failure: Mutex::new(None),
        agent: OnceLock::new(),
        helper: Mutex::new(None),
        git,
    });
    CTXS.lock()
        .unwrap_or_else(|e| e.into_inner())
        .insert(id, entry.clone());
    (url, CtxGuard { id, entry })
}

/// The registered entry a rewritten URL names.
fn lookup(url: &str) -> std::result::Result<Arc<Entry>, git2::Error> {
    let gone = || git2::Error::from_str("hopkeel transport: no context for this URL");
    let id = url
        .split_once("://")
        .and_then(|(_, rest)| rest.split('/').next())
        .and_then(|id| id.parse::<u64>().ok())
        .ok_or_else(gone)?;
    CTXS.lock()
        .unwrap_or_else(|e| e.into_inner())
        .get(&id)
        .cloned()
        .ok_or_else(gone)
}

/// Install the two transports; idempotent. `GitRemote` calls it before every remote operation.
pub fn register_transports() -> Result<()> {
    hopkeel_git_transport::register_once(|| {
        vec![
            (
                SSH_PREFIX,
                Box::new(|r: &git2::Remote<'_>| {
                    git2::transport::Transport::smart(r, false, ssh::Sub)
                }) as hopkeel_git_transport::Factory,
            ),
            (
                HTTPS_PREFIX,
                Box::new(|r: &git2::Remote<'_>| {
                    git2::transport::Transport::smart(r, true, https::Sub)
                }),
            ),
        ]
    })
    .map_err(|e| CoreError::Internal(format!("registering git transports: {e}")))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ssh(user: Option<&str>, host: &str, port: u16, path: &str) -> RemoteUrl {
        RemoteUrl::Ssh {
            user: user.map(Into::into),
            host: host.into(),
            port,
            path: path.into(),
        }
    }

    #[test]
    fn parse_accepts_scp_ssh_https_local_and_refuses_http_git_and_passwords() {
        let ok = |s: &str| RemoteUrl::parse(s).unwrap();
        assert_eq!(
            ok("git@example.com:team/vault.git"),
            ssh(Some("git"), "example.com", 22, "team/vault.git")
        );
        assert_eq!(ok("host:~/v.git"), ssh(None, "host", 22, "~/v.git"));
        // A one-letter host is not a Windows drive.
        assert_eq!(ok("h:v.git"), ssh(None, "h", 22, "v.git"));
        assert_eq!(
            ok("C:/vaults/v.git"),
            RemoteUrl::Local("C:/vaults/v.git".into())
        );
        assert_eq!(
            ok("ssh://git@example.com:2222/srv/vault.git"),
            ssh(Some("git"), "example.com", 2222, "/srv/vault.git")
        );
        assert_eq!(
            ok("ssh://[::1]:2201/v.git"),
            ssh(None, "::1", 2201, "/v.git")
        );
        assert_eq!(ok("ssh://h/v"), ssh(None, "h", 22, "/v"));
        assert_eq!(
            ok("https://git.example.com:3443/priya/vault.git/"),
            RemoteUrl::Https {
                url: "https://git.example.com:3443/priya/vault.git".into(),
                host: "git.example.com".into()
            }
        );
        assert_eq!(
            ok("https://priya@localhost/v.git"),
            RemoteUrl::Https {
                url: "https://priya@localhost/v.git".into(),
                host: "localhost".into()
            }
        );
        assert_eq!(
            ok("/srv/vault.git"),
            RemoteUrl::Local("/srv/vault.git".into())
        );
        assert_eq!(ok("./vault.git"), RemoteUrl::Local("./vault.git".into()));
        assert_eq!(
            ok(r"C:\vaults\v.git"),
            RemoteUrl::Local(r"C:\vaults\v.git".into())
        );

        for bad in [
            "",
            "   ",
            "http://example.com/v.git",
            "HTTP://example.com/v.git",
            "git://example.com/v.git",
            "https://priya:secret@example.com/v.git",
            "https://:secret@example.com/v.git",
            "https:///v.git",
            "https://",
            "ssh:///v.git",
            "ssh://h:notaport/v",
            "ssh://h:0/v",
            "ftp://example.com/v",
            "@host:v",
            "host:",
            // Control characters anywhere (CVE-2020-5260 class: a newline could inject
            // `host=` into the credential helper's input), literal or percent-encoded.
            "https://h/v\n.git",
            "https://h/v.git\nhost=evil.example",
            "https://u\r@h/v.git",
            "https://h/v\0.git",
            "git@h:v\n.git",
            "ssh://h/v\t.git",
            "/srv/v\n.git",
            "https://h/v%0ahost=evil.example",
            "https://h/v%0D.git",
            "https://h/v%00",
            "https://h/v%7f",
            // Passwords in ssh URLs, and an encoded `:` in https userinfo.
            "ssh://u:p@h/v.git",
            "u:p@h:v.git",
            "https://u%3Ap@h/v.git",
            "https://u%3ap@h/v.git",
            // A repo path that git-upload-pack would read as an option.
            "h:-oProxyCommand=x",
            "git@h:--upload-pack=x",
        ] {
            assert!(
                matches!(RemoteUrl::parse(bad), Err(CoreError::InvalidInput(_))),
                "{bad:?} should be refused"
            );
        }
        // The refusal never echoes the password.
        let e = RemoteUrl::parse("host:team@x/v.git").unwrap_err();
        assert!(e.to_string().contains("must not contain '@'"), "{e}");
        let e = RemoteUrl::parse("https://u:hunter2@h/v").unwrap_err();
        assert!(!e.to_string().contains("hunter2"), "{e}");
    }

    #[tokio::test]
    async fn ctx_url_round_trips_and_guard_unregisters() {
        let ctx = |u: &str| TransportCtx {
            url: RemoteUrl::parse(u).unwrap(),
            ssh: None,
            https: None,
            rt: tokio::runtime::Handle::current(),
        };
        let (a, ga) = with_ctx(ctx("git@example.com:team/v.git"));
        let (b, gb) = with_ctx(ctx("https://h.example/v.git"));
        assert!(a.starts_with("hopkeel-ssh://"), "{a}");
        assert!(b.starts_with("hopkeel-https://"), "{b}");
        assert!(a.ends_with("/git%40example.com%3Ateam%2Fv.git"), "{a}");
        // Each URL finds its own context, and only while its guard lives.
        let ea = lookup(&a).unwrap();
        assert!(Arc::ptr_eq(&ea, &ga.entry));
        assert!(Arc::ptr_eq(&lookup(&b).unwrap(), &gb.entry));
        drop(ga);
        assert!(lookup(&a).is_err());
        assert!(lookup(&b).is_ok());
        drop(gb);
        assert!(lookup(&b).is_err());
        // Garbage never matches.
        for bad in [
            "hopkeel-ssh://x/y",
            "hopkeel-ssh://",
            "nonsense",
            "hopkeel-ssh://99999999/z",
        ] {
            assert!(lookup(bad).is_err(), "{bad}");
        }
        // A local path is handed to libgit2 as is.
        let (l, _gl) = with_ctx(ctx("/srv/v.git"));
        assert_eq!(l, "/srv/v.git");
    }
}
