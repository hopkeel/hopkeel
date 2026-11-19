//! What to connect to, how to ask the user, and user authentication on an open session.
use std::path::PathBuf;
use std::sync::Arc;

use async_trait::async_trait;
use russh::client::{AuthResult, Handle, Handler, KeyboardInteractiveAuthResponse};
use russh::keys::agent::client::{AgentClient, AgentStream};
use russh::keys::{decode_secret_key, HashAlg, PrivateKey, PrivateKeyWithHashAlg};
use russh::{AgentAuthError, MethodKind, MethodSet};
use secrecy::{ExposeSecret, SecretString};

use super::log::{quote, ConnLog};
use crate::error::{CoreError, Result};

/// One SSH server on a route, with its credentials already resolved from the vault.
/// `Debug` is written by hand and redacts `auth` (RS-10).
pub struct Hop {
    /// Shown to the user in prompts and errors.
    pub label: String,
    /// Hostname or address to dial.
    pub host: String,
    /// TCP port, usually 22.
    pub port: u16,
    /// The SSH user name to sign in as.
    pub username: String,
    /// The vault identity the credentials came from; never secret. Part of the pool key.
    pub identity: Option<crate::model::EntityId>,
    pub auth: ResolvedAuth,
}

/// How to authenticate on a hop, with any secret already decrypted. `Debug` never prints a
/// password, private key or passphrase (RS-10).
pub enum ResolvedAuth {
    Password(SecretString),
    /// OpenSSH, PKCS#1 RSA PEM or PKCS#8 text, each optionally encrypted. SEC1
    /// (`BEGIN EC PRIVATE KEY`) is refused with a conversion hint.
    Key {
        private_key: SecretString,
        passphrase: Option<SecretString>,
    },
    /// `SSH_AUTH_SOCK` on Unix; the OpenSSH named pipe, then Pageant, on Windows.
    Agent,
    KeyboardInteractive,
    /// SSH `none` authentication: the server needs only a username.
    None,
    /// Like `ssh user@host`: none, then the agent, keyboard-interactive and a password
    /// prompt, on one session. Nothing is stored.
    Default,
}

// Lists every field by name, so a field added later is not printed until someone decides to.
impl std::fmt::Debug for Hop {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Hop")
            .field("label", &self.label)
            .field("host", &self.host)
            .field("port", &self.port)
            .field("username", &self.username)
            .field("identity", &self.identity)
            .field("auth", &self.auth)
            .finish()
    }
}

impl std::fmt::Debug for ResolvedAuth {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::Password(_) => "Password(<redacted>)",
            Self::Key {
                passphrase: Some(_),
                ..
            } => "Key { private_key: <redacted>, passphrase: <redacted> }",
            Self::Key {
                passphrase: None, ..
            } => "Key { private_key: <redacted>, passphrase: None }",
            Self::Agent => "Agent",
            Self::KeyboardInteractive => "KeyboardInteractive",
            Self::None => "None",
            Self::Default => "Default",
        })
    }
}

/// The user's answer to an unknown host key.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HostKeyDecision {
    AcceptAndSave,
    AcceptOnce,
    Reject,
}

/// User interaction needed while connecting. `hop` is the hop's label.
#[async_trait]
pub trait Prompter: Send + Sync {
    async fn host_key(
        &self,
        hop: &str,
        host: &str,
        port: u16,
        fingerprint: &str,
        randomart: &str,
    ) -> HostKeyDecision;
    /// One answer per prompt; `bool` is whether the answer may be echoed. `None` cancels.
    async fn keyboard_interactive(
        &self,
        hop: &str,
        name: &str,
        instructions: &str,
        prompts: Vec<(String, bool)>,
    ) -> Option<Vec<SecretString>>;
    async fn key_passphrase(&self, hop: &str) -> Option<SecretString>;
}

fn cancelled(hop: &Hop, what: &'static str) -> CoreError {
    CoreError::Cancelled {
        hop: hop.label.clone(),
        what,
    }
}

fn failed(hop: &Hop, reason: impl Into<String>) -> CoreError {
    CoreError::AuthFailed {
        hop: hop.label.clone(),
        reason: reason.into(),
    }
}

fn offered(methods: &MethodSet) -> String {
    format!("server offers: {}", method_names(methods))
}

fn method_names(methods: &MethodSet) -> String {
    let names: Vec<&str> = methods.iter().map(<&str>::from).collect();
    names.join(", ")
}

/// Logs one method's result and passes it through. `what` names the method, never a secret.
fn logged(log: &ConnLog, what: &str, r: AuthResult) -> AuthResult {
    match &r {
        AuthResult::Success => log.info(format!("auth {what} · accepted")),
        AuthResult::Failure {
            remaining_methods, ..
        } => log.info(format!(
            "auth {what} · rejected ({})",
            method_names(remaining_methods)
        )),
    }
    r
}

/// Runs the hop's method once. `agent_sock` overrides the agent location (tests).
pub(crate) async fn authenticate<H: Handler>(
    h: &mut Handle<H>,
    hop: &Hop,
    prompter: &dyn Prompter,
    agent_sock: Option<PathBuf>,
    log: &ConnLog,
) -> Result<()> {
    let user = hop.username.clone();
    let res = match &hop.auth {
        // russh copies the password into a String it owns; that copy is not zeroized.
        ResolvedAuth::Password(p) => logged(
            log,
            "password",
            h.authenticate_password(user, p.expose_secret()).await?,
        ),
        ResolvedAuth::Key {
            private_key,
            passphrase,
        } => {
            let key = load_key(hop, private_key, passphrase.as_ref(), prompter, log).await?;
            let what = format!("publickey ({})", key.algorithm().as_str());
            let hash = rsa_hash(h, key.algorithm().is_rsa()).await?;
            let r = h
                .authenticate_publickey(user, PrivateKeyWithHashAlg::new(Arc::new(key), hash))
                .await?;
            logged(log, &what, r)
        }
        ResolvedAuth::KeyboardInteractive => keyboard_interactive(h, hop, prompter, log).await?,
        ResolvedAuth::Agent => agent(h, hop, agent_sock, log).await?,
        ResolvedAuth::None => logged(log, "none", h.authenticate_none(user).await?),
        ResolvedAuth::Default => default_auth(h, hop, prompter, agent_sock, log).await?,
    };
    match res {
        AuthResult::Success => Ok(()),
        AuthResult::Failure {
            remaining_methods, ..
        } => Err(failed(hop, offered(&remaining_methods))),
    }
}

/// Each step uses the methods the server listed after the previous failure.
async fn default_auth<H: Handler>(
    h: &mut Handle<H>,
    hop: &Hop,
    prompter: &dyn Prompter,
    agent_sock: Option<PathBuf>,
    log: &ConnLog,
) -> Result<AuthResult> {
    let mut res = logged(
        log,
        "none",
        h.authenticate_none(hop.username.clone()).await?,
    );
    let offers = |r: &AuthResult| match r {
        AuthResult::Failure {
            remaining_methods, ..
        } => remaining_methods.clone(),
        AuthResult::Success => MethodSet::empty(),
    };
    if matches!(res, AuthResult::Success) {
        return Ok(res);
    }
    if offers(&res).contains(&MethodKind::PublicKey) {
        // No agent, no keys or a refusal are not fatal here; a lost connection is.
        match try_agent(h, hop, agent_sock, log).await? {
            Ok(r) => res = r,
            Err(why) => log.info(format!("auth agent · skipped: {why}")),
        }
    }
    if matches!(res, AuthResult::Success) {
        return Ok(res);
    }
    if offers(&res).contains(&MethodKind::KeyboardInteractive) {
        res = keyboard_interactive(h, hop, prompter, log).await?;
        if matches!(res, AuthResult::Success) {
            return Ok(res);
        }
    }
    if offers(&res).contains(&MethodKind::Password) {
        log.info("auth password · asking");
        let answer = prompter
            .keyboard_interactive(&hop.label, "", "", vec![("Password: ".to_string(), false)])
            .await
            .and_then(|a| a.into_iter().next())
            .ok_or_else(|| cancelled(hop, "password prompt"))?;
        res = logged(
            log,
            "password",
            h.authenticate_password(hop.username.clone(), answer.expose_secret())
                .await?,
        );
    }
    Ok(res)
}

/// `PrivateKey` zeroizes its secret half on drop.
async fn load_key(
    hop: &Hop,
    text: &SecretString,
    passphrase: Option<&SecretString>,
    prompter: &dyn Prompter,
    log: &ConnLog,
) -> Result<PrivateKey> {
    // russh would hand SEC1 to its PKCS#8 decoder and fail with an opaque parse error.
    if text
        .expose_secret()
        .contains("-----BEGIN EC PRIVATE KEY-----")
    {
        return Err(failed(
            hop,
            "EC key in SEC1 format is not supported yet; convert it with: ssh-keygen -p -m PKCS8 -f <file>",
        ));
    }
    // Decrypting runs the key's KDF (bcrypt-pbkdf, scrypt): keep it off the runtime workers. The
    // outer Result is the blocking task itself (it panicked or was cancelled), not the key.
    let decode = |p: Option<&SecretString>| {
        let (text, p) = (text.clone(), p.cloned());
        let task = tokio::task::spawn_blocking(move || {
            decode_secret_key(text.expose_secret(), p.as_ref().map(|s| s.expose_secret()))
        });
        async move {
            task.await.map_err(|e| {
                CoreError::Internal(format!("decoding the private key for {}: {e}", hop.label))
            })
        }
    };
    let unreadable = || failed(hop, "wrong passphrase or unreadable private key");
    match decode(passphrase).await? {
        Ok(k) => Ok(k),
        Err(e)
            if passphrase.is_none()
                && (matches!(e, russh::keys::Error::KeyIsEncrypted)
                    // Encrypted PKCS#8 without a passphrase fails as a plain parse error.
                    || text.expose_secret().contains("BEGIN ENCRYPTED PRIVATE KEY")) =>
        {
            log.info("private key is encrypted · asking for its passphrase");
            let p = prompter
                .key_passphrase(&hop.label)
                .await
                .ok_or_else(|| cancelled(hop, "key passphrase prompt"))?;
            decode(Some(&p)).await?.map_err(|_| unreadable())
        }
        Err(_) => Err(unreadable()),
    }
}

/// Never ssh-rsa (SHA-1): SHA-256 when the server advertises nothing better.
async fn rsa_hash<H: Handler>(h: &Handle<H>, is_rsa: bool) -> Result<Option<HashAlg>> {
    if !is_rsa {
        return Ok(None);
    }
    let best = h.best_supported_rsa_hash().await?.flatten();
    Ok(Some(best.unwrap_or(HashAlg::Sha256)))
}

async fn keyboard_interactive<H: Handler>(
    h: &mut Handle<H>,
    hop: &Hop,
    prompter: &dyn Prompter,
    log: &ConnLog,
) -> Result<AuthResult> {
    let mut r = h
        .authenticate_keyboard_interactive_start(hop.username.clone(), None::<String>)
        .await?;
    loop {
        match r {
            KeyboardInteractiveAuthResponse::Success => {
                return Ok(logged(log, "keyboard-interactive", AuthResult::Success))
            }
            KeyboardInteractiveAuthResponse::Failure {
                remaining_methods,
                partial_success,
            } => {
                return Ok(logged(
                    log,
                    "keyboard-interactive",
                    AuthResult::Failure {
                        remaining_methods,
                        partial_success,
                    },
                ))
            }
            KeyboardInteractiveAuthResponse::InfoRequest {
                name,
                instructions,
                prompts,
            } => {
                // Servers may send an empty round; answer it without bothering the user.
                // Only the server's prompt text is logged, quoted and capped; never an answer.
                for p in &prompts {
                    log.info(format!(
                        "auth keyboard-interactive · server asks {}",
                        quote(&p.prompt)
                    ));
                }
                let answers = if prompts.is_empty() {
                    vec![]
                } else {
                    let prompts = prompts.into_iter().map(|p| (p.prompt, p.echo)).collect();
                    prompter
                        .keyboard_interactive(&hop.label, &name, &instructions, prompts)
                        .await
                        .ok_or_else(|| cancelled(hop, "keyboard-interactive prompt"))?
                };
                let answers = answers
                    .iter()
                    .map(|a| a.expose_secret().to_string())
                    .collect();
                r = h.authenticate_keyboard_interactive_respond(answers).await?;
            }
        }
    }
}

type Agent = AgentClient<Box<dyn AgentStream + Send + Unpin>>;

#[cfg(unix)]
async fn connect_agent(sock: Option<PathBuf>) -> std::result::Result<Agent, String> {
    let path = sock
        .or_else(|| std::env::var_os("SSH_AUTH_SOCK").map(PathBuf::from))
        .ok_or("SSH_AUTH_SOCK is not set")?;
    AgentClient::connect_uds(path)
        .await
        .map(AgentClient::dynamic)
        .map_err(|e| e.to_string())
}

/// shortcut: compile-checked only (CI); never run against a live Windows agent.
#[cfg(windows)]
async fn connect_agent(pipe: Option<PathBuf>) -> std::result::Result<Agent, String> {
    let pipe = pipe.map_or_else(
        || r"\\.\pipe\openssh-ssh-agent".into(),
        |p| p.into_os_string(),
    );
    match AgentClient::connect_named_pipe(pipe).await {
        Ok(a) => Ok(a.dynamic()),
        Err(_) => AgentClient::connect_pageant()
            .await
            .map(AgentClient::dynamic)
            .map_err(|e| e.to_string()),
    }
}

async fn agent<H: Handler>(
    h: &mut Handle<H>,
    hop: &Hop,
    sock: Option<PathBuf>,
    log: &ConnLog,
) -> Result<AuthResult> {
    try_agent(h, hop, sock, log)
        .await?
        .map_err(|e| failed(hop, e))
}

/// The inner `Err` is why the agent could not be used; the outer one is fatal.
async fn try_agent<H: Handler>(
    h: &mut Handle<H>,
    hop: &Hop,
    sock: Option<PathBuf>,
    log: &ConnLog,
) -> Result<std::result::Result<AuthResult, String>> {
    let mut agent = match connect_agent(sock).await {
        Ok(a) => a,
        Err(e) => return Ok(Err(format!("no SSH agent available: {e}"))),
    };
    let ids = match agent.request_identities().await {
        Ok(i) => i,
        Err(e) => return Ok(Err(format!("SSH agent error: {e}"))),
    };
    if ids.is_empty() {
        return Ok(Err("SSH agent holds no keys".into()));
    }
    let mut last = Err("SSH agent could not sign".to_string());
    for id in ids {
        let key = id.public_key().into_owned();
        let what = format!("publickey (agent, {})", key.algorithm().as_str());
        let hash = rsa_hash(h, key.algorithm().is_rsa()).await?;
        match h
            .authenticate_publickey_with(hop.username.clone(), key, hash, &mut agent)
            .await
        {
            Ok(AuthResult::Success) => return Ok(Ok(logged(log, &what, AuthResult::Success))),
            Ok(f) => last = Ok(logged(log, &what, f)),
            // The agent declined or failed to sign with this key; try the next one.
            Err(AgentAuthError::Key(_)) => log.info(format!("auth {what} · agent could not sign")),
            Err(AgentAuthError::Send(_)) => {
                return Err(CoreError::Ssh(
                    "connection lost during agent authentication".into(),
                ))
            }
        }
    }
    Ok(last)
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    #[test]
    fn debug_never_prints_secrets() {
        let hop = |auth| Hop {
            label: "db".into(),
            host: "10.0.0.5".into(),
            port: 22,
            username: "root".into(),
            identity: None,
            auth,
        };
        for auth in [
            ResolvedAuth::Password(SecretString::from("hunter2-pw".to_owned())),
            ResolvedAuth::Key {
                private_key: SecretString::from("-----BEGIN KEYMATERIAL-----".to_owned()),
                passphrase: Some(SecretString::from("pp-secret".to_owned())),
            },
        ] {
            let out = format!("{:?}", hop(auth));
            assert!(
                out.contains("10.0.0.5") && out.contains("<redacted>"),
                "{out}"
            );
            for secret in ["hunter2-pw", "KEYMATERIAL", "pp-secret"] {
                assert!(!out.contains(secret), "{out}");
            }
        }
    }
    use russh::keys::{encode_pkcs8_pem, encode_pkcs8_pem_encrypted};
    use std::sync::atomic::{AtomicU32, Ordering};

    pub(crate) struct Asks(pub(crate) AtomicU32);

    #[async_trait]
    impl Prompter for Asks {
        async fn host_key(&self, _: &str, _: &str, _: u16, _: &str, _: &str) -> HostKeyDecision {
            HostKeyDecision::Reject
        }
        async fn keyboard_interactive(
            &self,
            _: &str,
            _: &str,
            _: &str,
            _: Vec<(String, bool)>,
        ) -> Option<Vec<SecretString>> {
            None
        }
        async fn key_passphrase(&self, _: &str) -> Option<SecretString> {
            self.0.fetch_add(1, Ordering::SeqCst);
            Some("pw".to_string().into())
        }
    }

    pub(crate) fn hop() -> Hop {
        Hop {
            label: "h".into(),
            host: "x".into(),
            port: 22,
            username: "u".into(),
            identity: None,
            auth: ResolvedAuth::Agent,
        }
    }

    // openssl ecparam -genkey -name prime256v1 -noout (throwaway test key).
    const SEC1: &str = "-----BEGIN EC PRIVATE KEY-----
MHcCAQEEIBwRhzZEhsWEZIZFQxrOTbTgAqQrIBNV3jxKXVSvOZUXoAoGCCqGSM49
AwEHoUQDQgAE7a1eQNh5jK7u1nfQHSZDrFMAl25F8XiKRhtZD1kIQKV5Lxem6wc+
oJnsVgSQlazTY09F1W813w2dyY4kQZXAag==
-----END EC PRIVATE KEY-----
";

    #[tokio::test]
    async fn sec1_key_has_clear_error() {
        let asks = Asks(AtomicU32::new(0));
        let e = load_key(
            &hop(),
            &SEC1.to_string().into(),
            None,
            &asks,
            &ConnLog::off(),
        )
        .await
        .err()
        .unwrap();
        let CoreError::AuthFailed { reason, .. } = e else {
            panic!("{e:?}")
        };
        assert_eq!(
            reason,
            "EC key in SEC1 format is not supported yet; convert it with: ssh-keygen -p -m PKCS8 -f <file>"
        );
        assert_eq!(asks.0.load(Ordering::SeqCst), 0);
    }

    #[tokio::test]
    async fn pkcs8_plain_and_encrypted_prompts_once() {
        let path = concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../tests/fixtures/sshd/keys/id_ed25519"
        );
        let key = decode_secret_key(&std::fs::read_to_string(path).unwrap(), None).unwrap();
        let (mut plain, mut enc) = (vec![], vec![]);
        encode_pkcs8_pem(&key, &mut plain).unwrap();
        encode_pkcs8_pem_encrypted(&key, b"pw", 2, &mut enc).unwrap();
        let text = |v: Vec<u8>| SecretString::from(String::from_utf8(v).unwrap());
        let hop = Hop {
            label: "h".into(),
            host: "x".into(),
            port: 22,
            username: "u".into(),
            identity: None,
            auth: ResolvedAuth::Agent,
        };
        let asks = Asks(AtomicU32::new(0));

        let got = load_key(&hop, &text(plain), None, &asks, &ConnLog::off())
            .await
            .unwrap();
        assert_eq!(got.public_key().key_data(), key.public_key().key_data());
        assert_eq!(asks.0.load(Ordering::SeqCst), 0);

        let got = load_key(&hop, &text(enc), None, &asks, &ConnLog::off())
            .await
            .unwrap();
        assert_eq!(got.public_key().key_data(), key.public_key().key_data());
        assert_eq!(asks.0.load(Ordering::SeqCst), 1);
    }

    /// Answers no prompt: every prompt is dismissed.
    struct Declines;

    #[async_trait]
    impl Prompter for Declines {
        async fn host_key(&self, _: &str, _: &str, _: u16, _: &str, _: &str) -> HostKeyDecision {
            HostKeyDecision::Reject
        }
        async fn keyboard_interactive(
            &self,
            _: &str,
            _: &str,
            _: &str,
            _: Vec<(String, bool)>,
        ) -> Option<Vec<SecretString>> {
            None
        }
        async fn key_passphrase(&self, _: &str) -> Option<SecretString> {
            None
        }
    }

    #[tokio::test]
    async fn dismissed_passphrase_prompt_is_cancelled() {
        let path = concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../tests/fixtures/sshd/keys/id_ed25519"
        );
        let key = decode_secret_key(&std::fs::read_to_string(path).unwrap(), None).unwrap();
        let mut enc = vec![];
        encode_pkcs8_pem_encrypted(&key, b"pw", 2, &mut enc).unwrap();
        let text = SecretString::from(String::from_utf8(enc).unwrap());
        let e = load_key(&hop(), &text, None, &Declines, &ConnLog::off())
            .await
            .err()
            .unwrap();
        let CoreError::Cancelled { hop, what } = e else {
            panic!("{e:?}")
        };
        assert_eq!((hop.as_str(), what), ("h", "key passphrase prompt"));
    }

    #[test]
    fn cancelled_names_the_prompt_and_hop() {
        assert_eq!(
            cancelled(&hop(), "password prompt").to_string(),
            "password prompt cancelled for h"
        );
        assert_eq!(
            cancelled(&hop(), "keyboard-interactive prompt").to_string(),
            "keyboard-interactive prompt cancelled for h"
        );
    }
}
