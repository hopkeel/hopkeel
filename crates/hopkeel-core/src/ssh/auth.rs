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
use crate::totp::{code_at, remaining, TotpParams, TotpSecret};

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
    /// Fills one-time-code prompts; set only when the resolved config has `autofill` on.
    pub totp: Option<Arc<TotpFill>>,
    /// Dial this hop through a proxy. Set on the route's first hop only.
    pub proxy: Option<crate::net::proxy::ResolvedProxy>,
    /// Let this hop's server open agent channels back to us. Honoured on a route's final hop only;
    /// the pool forces it off for jump hops and keys connections by it.
    pub agent_forward: bool,
}

/// A one-time-code generator for sign-in, its key already decrypted. No derived `Debug`.
pub struct TotpFill {
    pub secret: TotpSecret,
    pub params: TotpParams,
    /// Answer the prompt without showing it.
    pub auto_send: bool,
}

/// When a code filled at `now` is generated for: the next step when under 3 s are left, since a
/// code about to expire may be stale by the time the server checks it.
fn fill_time(p: &TotpParams, now: u64) -> u64 {
    if remaining(p, now) < 3 {
        now + u64::from(p.period())
    } else {
        now
    }
}

impl TotpFill {
    /// The code to fill at `now` (unix seconds).
    pub fn code_now(&self, now: u64) -> SecretString {
        SecretString::from(code_at(
            &self.secret,
            &self.params,
            fill_time(&self.params, now),
        ))
    }
}

/// One keyboard-interactive question as the prompter shows it. No derived `Debug`: `fill`
/// can hold a code.
pub struct KiQuestion {
    pub text: String,
    /// Whether the answer may be echoed.
    pub echo: bool,
    pub fill: CodeFill,
}

pub enum CodeFill {
    None,
    /// A code from the vault, filled in; the prompter may send it after a short countdown. The
    /// generator lets the prompter offer the current code if the prompt waited (the key stays here).
    Vault(SecretString, Arc<TotpFill>),
    /// Sign-in failed after a code from the vault went out; ask normally and say so.
    /// `vault_code`: the code was the round's only answer, sent as filled, so it was the code
    /// that was rejected; otherwise only "sign-in was rejected" is known.
    Rejected {
        vault_code: bool,
    },
}

impl KiQuestion {
    pub fn plain(text: impl Into<String>, echo: bool) -> Self {
        Self {
            text: text.into(),
            echo,
            fill: CodeFill::None,
        }
    }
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
            .field("totp", &self.totp.as_ref().map(|_| "<redacted>"))
            .field("proxy", &self.proxy)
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
    /// One answer per prompt. `None` cancels.
    async fn keyboard_interactive(
        &self,
        hop: &str,
        name: &str,
        instructions: &str,
        prompts: Vec<KiQuestion>,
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
    let first = match &hop.auth {
        ResolvedAuth::Password(_) => MethodKind::Password,
        ResolvedAuth::Key { .. } | ResolvedAuth::Agent => MethodKind::PublicKey,
        ResolvedAuth::KeyboardInteractive => MethodKind::KeyboardInteractive,
        ResolvedAuth::None => MethodKind::None,
        ResolvedAuth::Default => {
            // The default chain already follows each partial success through every method it has.
            let res = default_auth(h, hop, prompter, agent_sock, log).await?;
            return finish(hop, res);
        }
    };
    let mut tried = vec![first];
    let mut res = step(h, hop, first, prompter, agent_sock.clone(), log).await?;
    // A partial success (say, key then code) goes on with the methods the server still wants,
    // in our usual order, each at most once per attempt.
    while let AuthResult::Failure {
        remaining_methods,
        partial_success: true,
    } = &res
    {
        let can = |m: &MethodKind| match m {
            MethodKind::PublicKey => {
                matches!(hop.auth, ResolvedAuth::Key { .. } | ResolvedAuth::Agent)
            }
            _ => true,
        };
        let Some(next) = [
            MethodKind::PublicKey,
            MethodKind::KeyboardInteractive,
            MethodKind::Password,
        ]
        .into_iter()
        .find(|m| remaining_methods.contains(m) && !tried.contains(m) && can(m)) else {
            break;
        };
        let last = tried.last().copied().unwrap_or(first);
        log.info(format!(
            "auth {} · partial success, continuing with {}",
            <&str>::from(&last),
            <&str>::from(&next)
        ));
        tried.push(next);
        res = step(h, hop, next, prompter, agent_sock.clone(), log).await?;
    }
    finish(hop, res)
}

fn finish(hop: &Hop, res: AuthResult) -> Result<()> {
    match res {
        AuthResult::Success => Ok(()),
        AuthResult::Failure {
            remaining_methods, ..
        } => Err(failed(hop, offered(&remaining_methods))),
    }
}

/// One method with the hop's credentials: its stored key, agent or password, else a prompt.
async fn step<H: Handler>(
    h: &mut Handle<H>,
    hop: &Hop,
    method: MethodKind,
    prompter: &dyn Prompter,
    agent_sock: Option<PathBuf>,
    log: &ConnLog,
) -> Result<AuthResult> {
    let user = hop.username.clone();
    Ok(match (method, &hop.auth) {
        // russh copies the password into a String it owns; that copy is not zeroized.
        (MethodKind::Password, ResolvedAuth::Password(p)) => logged(
            log,
            "password",
            h.authenticate_password(user, p.expose_secret()).await?,
        ),
        (MethodKind::Password, _) => prompted_password(h, hop, prompter, log).await?,
        (
            MethodKind::PublicKey,
            ResolvedAuth::Key {
                private_key,
                passphrase,
            },
        ) => {
            let key = load_key(hop, private_key, passphrase.as_ref(), prompter, log).await?;
            let what = format!("publickey ({})", key.algorithm().as_str());
            let hash = rsa_hash(h, key.algorithm().is_rsa()).await?;
            let r = h
                .authenticate_publickey(user, PrivateKeyWithHashAlg::new(Arc::new(key), hash))
                .await?;
            logged(log, &what, r)
        }
        (MethodKind::PublicKey, _) => agent(h, hop, agent_sock, log).await?,
        (MethodKind::KeyboardInteractive, _) => keyboard_interactive(h, hop, prompter, log).await?,
        _ => logged(log, "none", h.authenticate_none(user).await?),
    })
}

/// Asks for a password and tries it.
async fn prompted_password<H: Handler>(
    h: &mut Handle<H>,
    hop: &Hop,
    prompter: &dyn Prompter,
    log: &ConnLog,
) -> Result<AuthResult> {
    log.info("auth password · asking");
    let answer = prompter
        .keyboard_interactive(
            &hop.label,
            "",
            "",
            vec![KiQuestion::plain("Password: ", false)],
        )
        .await
        .and_then(|a| a.into_iter().next())
        .ok_or_else(|| cancelled(hop, "password prompt"))?;
    Ok(logged(
        log,
        "password",
        h.authenticate_password(hop.username.clone(), answer.expose_secret())
            .await?,
    ))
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
        res = prompted_password(h, hop, prompter, log).await?;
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

/// Whether a keyboard-interactive prompt asks for a one-time code. A prompt that mentions a
/// password is never one (it may want password and code together), unless the password is
/// itself the one-time kind; nor is a menu ("Passcode or option (1-3):"). When unsure, no.
pub(crate) fn is_code_prompt(text: &str) -> bool {
    const WORDS: [&str; 12] = [
        "verification code",
        "one-time",
        "one time",
        "otp",
        "authenticator",
        "2fa",
        "two-factor",
        "two factor",
        "token code",
        "passcode",
        "security code",
        "second factor",
    ];
    let t = text.trim().to_lowercase();
    let word = |w: &str| {
        t.match_indices(w).any(|(i, _)| {
            let before = t[..i].chars().next_back();
            let after = t[i + w.len()..].chars().next();
            !before.is_some_and(char::is_alphanumeric) && !after.is_some_and(char::is_alphanumeric)
        })
    };
    let rest = t
        .replace("one-time password", "")
        .replace("one time password", "");
    let menu = word("option") || t.contains("(1-");
    !rest.contains("password") && !menu && WORDS.iter().any(|w| word(w))
}

/// Auto-fill bookkeeping for one keyboard-interactive attempt: a code from the vault goes out
/// at most once, and a rejection is said once.
#[derive(Default)]
struct FillState {
    used: bool,
    rejected: bool,
    noted: bool,
    /// The vault code was the round's only answer and went out unedited.
    clean: bool,
}

/// Records whether the user changed the filled code before sending it. `codes`: the filled code
/// and the current one (which the dialog's Refresh puts in).
fn note_answer(st: &mut FillState, codes: &[&SecretString], answer: Option<&SecretString>) {
    if answer.is_none_or(|a| !codes.iter().any(|c| a.expose_secret() == c.expose_secret())) {
        st.clean = false;
    }
}

/// The current code, when `answer` is the code filled at `filled_at`, unedited, and its step has
/// since rolled over (the prompt waited). Never undoes the look-ahead: a code generated for the
/// next step is not stale until that step has passed.
fn stale_replacement(
    answer: &SecretString,
    filled: &SecretString,
    t: &TotpFill,
    filled_at: u64,
    now: u64,
) -> Option<SecretString> {
    let p = &t.params;
    (answer.expose_secret() == filled.expose_secret()
        && p.step(fill_time(p, now)) > p.step(fill_time(p, filled_at)))
    .then(|| t.code_now(now))
}

/// Replaces `slot` with the current code when it still holds `filled` and that code is stale.
fn refresh_if_stale(
    slot: &mut SecretString,
    filled: &SecretString,
    t: &TotpFill,
    filled_at: u64,
    now: u64,
    log: &ConnLog,
) {
    if let Some(current) = stale_replacement(slot, filled, t, filled_at, now) {
        log.info("auth keyboard-interactive · filled code expired; sent the current one");
        *slot = current;
    }
}

/// Auto-sent codes of a round whose other prompts were asked waited for the dialog too.
fn refresh_auto(
    auto: &mut [Option<SecretString>],
    t: &TotpFill,
    filled_at: u64,
    now: u64,
    log: &ConnLog,
) {
    for slot in auto.iter_mut().flatten() {
        let filled = slot.clone();
        refresh_if_stale(slot, &filled, t, filled_at, now, log);
    }
}

/// How one prompt of a round is answered.
enum Planned {
    /// Sent without asking.
    Auto(SecretString),
    Ask(CodeFill),
}

/// Decides each prompt of a round at `now` (unix seconds). Fills only when exactly one prompt
/// is a code prompt. Log lines never hold the code.
fn plan_round(
    prompts: &[(String, bool)],
    totp: Option<&Arc<TotpFill>>,
    st: &mut FillState,
    now: u64,
    log: &ConnLog,
) -> Vec<Planned> {
    let codes: Vec<usize> = (0..prompts.len())
        .filter(|&i| is_code_prompt(&prompts[i].0))
        .collect();
    if !codes.is_empty() && st.used && !st.rejected {
        log.info("auth keyboard-interactive · code rejected");
        st.rejected = true;
    }
    let fill_at = match (codes.as_slice(), totp) {
        ([i], Some(t)) if !st.used => Some((*i, t)),
        _ => None,
    };
    (0..prompts.len())
        .map(|i| match fill_at {
            Some((at, t)) if at == i => {
                st.used = true;
                st.clean = prompts.len() == 1;
                let code = t.code_now(now);
                log.info("auth keyboard-interactive · code filled from vault");
                if t.auto_send {
                    log.info("auth keyboard-interactive · code sent automatically");
                    Planned::Auto(code)
                } else {
                    Planned::Ask(CodeFill::Vault(code, t.clone()))
                }
            }
            _ if codes.contains(&i) && st.rejected && !st.noted => {
                st.noted = true;
                Planned::Ask(CodeFill::Rejected {
                    vault_code: st.clean,
                })
            }
            _ => Planned::Ask(CodeFill::None),
        })
        .collect()
}

fn unix_now() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs())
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
    let mut fill = FillState::default();
    loop {
        match r {
            KeyboardInteractiveAuthResponse::Success => {
                return Ok(logged(log, "keyboard-interactive", AuthResult::Success))
            }
            // Servers that end the attempt on a wrong code get one more, asked normally.
            // A partial success means the code was accepted and another method is next.
            KeyboardInteractiveAuthResponse::Failure {
                remaining_methods,
                partial_success: false,
            } if fill.used
                && !fill.rejected
                && remaining_methods.contains(&MethodKind::KeyboardInteractive) =>
            {
                log.info("auth keyboard-interactive · code rejected");
                fill.rejected = true;
                r = h
                    .authenticate_keyboard_interactive_start(hop.username.clone(), None::<String>)
                    .await?;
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
                let prompts: Vec<(String, bool)> =
                    prompts.into_iter().map(|p| (p.prompt, p.echo)).collect();
                let filled_at = unix_now();
                let plan = plan_round(&prompts, hop.totp.as_ref(), &mut fill, filled_at, log);
                let mut asked = vec![];
                let mut auto: Vec<Option<SecretString>> = vec![];
                let mut filled = None;
                for ((text, echo), p) in prompts.into_iter().zip(plan) {
                    match p {
                        Planned::Auto(code) => auto.push(Some(code)),
                        Planned::Ask(fill) => {
                            if let CodeFill::Vault(c, t) = &fill {
                                filled = Some((asked.len(), c.clone(), t.clone()));
                            }
                            auto.push(None);
                            asked.push(KiQuestion { text, echo, fill });
                        }
                    }
                }
                let n = asked.len();
                let mut given = if asked.is_empty() {
                    vec![]
                } else {
                    prompter
                        .keyboard_interactive(&hop.label, &name, &instructions, asked)
                        .await
                        .filter(|a| a.len() == n)
                        .ok_or_else(|| cancelled(hop, "keyboard-interactive prompt"))?
                };
                let now = unix_now();
                if let Some((at, code, t)) = &filled {
                    note_answer(&mut fill, &[code, &t.code_now(now)], given.get(*at));
                    if let Some(a) = given.get_mut(*at) {
                        refresh_if_stale(a, code, t, filled_at, now, log);
                    }
                }
                if let Some(t) = &hop.totp {
                    refresh_auto(&mut auto, t, filled_at, now, log);
                }
                let mut given = given.into_iter();
                let answers = auto
                    .into_iter()
                    .map(|a| a.or_else(|| given.next()))
                    .map(|a| a.map(|a| a.expose_secret().to_string()).unwrap_or_default())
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
            totp: None,
            proxy: None,
            agent_forward: false,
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
            _: Vec<KiQuestion>,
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
            totp: None,
            proxy: None,
            agent_forward: false,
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
            totp: None,
            proxy: None,
            agent_forward: false,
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
            _: Vec<KiQuestion>,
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

    #[test]
    fn code_prompt_table() {
        let cases = [
            // pam_google_authenticator
            ("Verification code: ", true),
            // Duo: a menu, not a pure code prompt.
            ("Passcode or option (1-3): ", false),
            ("Enter a passcode (1-2): ", false),
            // FreeIPA
            ("First Factor: ", false),
            ("Second factor: ", true),
            ("Second Factor (optional): ", true),
            ("Password: ", false),
            ("alice@db's password: ", false),
            ("Password + OTP: ", false),
            ("Enter password and OTP: ", false),
            ("One-time password (OATH) for `alice': ", true),
            // pam_yubico: no listed word.
            ("Yubikey for `alice': ", false),
            ("OTP: ", true),
            ("  otp code  ", true),
            ("Enter your 2FA code: ", true),
            ("Two factor code: ", true),
            ("Authenticator app code: ", true),
            ("Token code: ", true),
            ("Enter PASSCODE: ", true),
            ("Security code: ", true),
            ("One time code: ", true),
            // Whole words only.
            ("HOTP counter: ", false),
            ("Hotplug: ", false),
            ("Username: ", false),
            ("", false),
        ];
        for (text, want) in cases {
            assert_eq!(is_code_prompt(text), want, "{text:?}");
        }
    }

    use std::sync::Mutex;

    fn capture() -> (ConnLog, Arc<Mutex<Vec<String>>>) {
        let lines = Arc::new(Mutex::new(vec![]));
        let l = lines.clone();
        (ConnLog::new(move |x| l.lock().unwrap().push(x.text)), lines)
    }

    fn fill(auto_send: bool) -> Arc<TotpFill> {
        Arc::new(TotpFill {
            secret: TotpSecret::new(zeroize::Zeroizing::new(b"12345678901234567890".to_vec())),
            params: TotpParams::default(),
            auto_send,
        })
    }

    fn q(texts: &[&str]) -> Vec<(String, bool)> {
        texts.iter().map(|t| (t.to_string(), false)).collect()
    }

    fn show(p: &[Planned]) -> Vec<String> {
        p.iter()
            .map(|p| match p {
                Planned::Auto(c) => format!("auto:{}", c.expose_secret()),
                Planned::Ask(CodeFill::Vault(c, _)) => format!("vault:{}", c.expose_secret()),
                Planned::Ask(CodeFill::Rejected { vault_code: true }) => "rejected:code".into(),
                Planned::Ask(CodeFill::Rejected { vault_code: false }) => "rejected:sign-in".into(),
                Planned::Ask(CodeFill::None) => "ask".into(),
            })
            .collect()
    }

    #[test]
    fn plan_round_prefills_once_and_auto_sends() {
        let (log, lines) = capture();
        let f = fill(false);
        let p = TotpParams::default();
        let code = |t| code_at(&f.secret, &p, t);
        let t = 1_111_111_111; // 29 s left
        assert_eq!(remaining(&p, t), 29);

        let mut st = FillState::default();
        let got = plan_round(
            &q(&["Password: ", "Verification code: "]),
            Some(&f),
            &mut st,
            t,
            &log,
        );
        assert_eq!(
            show(&got),
            ["ask".to_string(), format!("vault:{}", code(t))]
        );
        // Fill once: a later round asks normally and says the code was rejected.
        let got = plan_round(&q(&["Verification code: "]), Some(&f), &mut st, t, &log);
        assert_eq!(
            show(&got),
            ["rejected:sign-in"],
            "the code was not the only answer"
        );
        let got = plan_round(&q(&["Verification code: "]), Some(&f), &mut st, t, &log);
        assert_eq!(show(&got), ["ask"], "said once");

        let a = fill(true);
        let mut st = FillState::default();
        let got = plan_round(&q(&["OTP: "]), Some(&a), &mut st, t, &log);
        assert_eq!(show(&got), [format!("auto:{}", code(t))]);

        let text = lines.lock().unwrap().join("\n");
        assert_eq!(
            text,
            [
                "auth keyboard-interactive · code filled from vault",
                "auth keyboard-interactive · code rejected",
                "auth keyboard-interactive · code filled from vault",
                "auth keyboard-interactive · code sent automatically",
            ]
            .join("\n")
        );
        assert!(!text.contains(&code(t)));
    }

    #[test]
    fn plan_round_uses_the_next_code_near_the_boundary() {
        let (log, _) = capture();
        let f = fill(true);
        let p = TotpParams::default();
        // 1_111_111_110 starts a step.
        for (t, next) in [
            (1_111_111_136, false),
            (1_111_111_137, false),
            (1_111_111_138, true),
            (1_111_111_139, true),
        ] {
            let left = remaining(&p, t);
            assert_eq!(left < 3, next, "{t}: {left} s left");
            let want = code_at(&f.secret, &p, if next { t + 30 } else { t });
            let got = plan_round(&q(&["OTP: "]), Some(&f), &mut FillState::default(), t, &log);
            assert_eq!(show(&got), [format!("auto:{want}")], "{t}");
        }
    }

    #[test]
    fn plan_round_never_fills_when_unsure_or_unset() {
        let (log, lines) = capture();
        let f = fill(true);
        let t = 1_111_111_111;
        let none = |prompts: &[&str], totp: Option<&Arc<TotpFill>>| {
            show(&plan_round(
                &q(prompts),
                totp,
                &mut FillState::default(),
                t,
                &log,
            ))
        };
        assert_eq!(none(&["Password + OTP: "], Some(&f)), ["ask"]);
        assert_eq!(none(&["Passcode or option (1-3): "], Some(&f)), ["ask"]);
        assert_eq!(
            none(&["OTP: ", "Verification code: "], Some(&f)),
            ["ask", "ask"],
            "two code prompts"
        );
        assert_eq!(none(&["Verification code: "], None), ["ask"]);
        assert!(lines.lock().unwrap().is_empty());
    }

    /// M1: a filled code sent unedited after its step rolled over (the prompt waited) is replaced
    /// by the current one; an edited answer, a code still current, or a look-ahead code is kept.
    #[test]
    fn a_stale_filled_code_is_replaced_by_the_current_one() {
        let f = fill(false);
        let p = TotpParams::default();
        let code = |t| SecretString::from(code_at(&f.secret, &p, t));
        let t = 1_111_111_111; // 29 s left
        let filled = code(t);
        let swap = |answer: &SecretString, at: u64, now: u64| {
            stale_replacement(answer, &filled, &f, at, now).map(|c| c.expose_secret().to_owned())
        };
        assert_eq!(
            swap(&filled, t, t + 40),
            Some(code(t + 40).expose_secret().to_owned())
        );
        assert_eq!(swap(&filled, t, t + 20), None, "same step");
        let edited = SecretString::from("000000".to_string());
        assert_eq!(swap(&edited, t, t + 40), None, "edited by the user");
        // Filled 2 s before the boundary with the next step's code: still current 5 s later.
        let late = 1_111_111_138;
        let ahead = code(late + 30);
        assert!(stale_replacement(&ahead, &ahead, &f, late, late + 5).is_none());
        // Auto-sent beside an asked prompt: it waited for the dialog too, so it is refreshed as well.
        let (log, lines) = capture();
        let mut auto = vec![None, Some(code(t))];
        refresh_auto(&mut auto, &f, t, t + 40, &log);
        assert_eq!(auto[0].as_ref().map(|c| c.expose_secret().to_owned()), None);
        assert_eq!(
            auto[1].as_ref().map(|c| c.expose_secret().to_owned()),
            Some(code(t + 40).expose_secret().to_owned())
        );
        assert!(!lines
            .lock()
            .unwrap()
            .join("\n")
            .contains(code(t + 40).expose_secret()));
        let mut kept = vec![Some(code(t))];
        refresh_auto(&mut kept, &f, t, t + 20, &log);
        assert_eq!(
            kept[0].as_ref().map(|c| c.expose_secret().to_owned()),
            Some(filled.expose_secret().to_owned())
        );
        // A code refreshed in the dialog counts as unedited.
        let mut st = FillState {
            clean: true,
            ..Default::default()
        };
        note_answer(&mut st, &[&filled, &code(t + 40)], Some(&code(t + 40)));
        assert!(st.clean);
    }

    #[test]
    fn rejection_blames_the_code_only_when_it_was_the_whole_unedited_answer() {
        let (log, _) = capture();
        let f = fill(false);
        let t = 1_111_111_111;
        let again = |st: &mut FillState| {
            show(&plan_round(
                &q(&["Verification code: "]),
                Some(&f),
                st,
                t,
                &log,
            ))
        };
        // Sole prompt, sent as filled.
        let mut st = FillState::default();
        let got = plan_round(&q(&["Verification code: "]), Some(&f), &mut st, t, &log);
        let Some(Planned::Ask(CodeFill::Vault(code, _))) = got.first() else {
            panic!("not filled")
        };
        note_answer(&mut st, &[code], Some(&code.clone()));
        assert_eq!(again(&mut st), ["rejected:code"]);
        // Sole prompt, edited by the user.
        let mut st = FillState::default();
        let got = plan_round(&q(&["Verification code: "]), Some(&f), &mut st, t, &log);
        let Some(Planned::Ask(CodeFill::Vault(code, _))) = got.first() else {
            panic!("not filled")
        };
        note_answer(
            &mut st,
            &[code],
            Some(&SecretString::from("000000".to_string())),
        );
        assert_eq!(again(&mut st), ["rejected:sign-in"]);
        // Auto-sent alone: the code.
        let a = fill(true);
        let mut st = FillState::default();
        plan_round(&q(&["OTP: "]), Some(&a), &mut st, t, &log);
        assert_eq!(again(&mut st), ["rejected:code"]);
        // Never filled again either way.
        assert_eq!(again(&mut st), ["ask"]);
    }
}
