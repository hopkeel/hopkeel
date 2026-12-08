//! [`SyncProvider`] over git: libgit2 with the Hopkeel transports, or its local transport.
use std::cell::Cell;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use git2::{
    AutotagOption, Direction, ErrorCode, FetchOptions, ObjectType, Oid, PushOptions, Remote,
    RemoteCallbacks, Repository,
};

use super::transport::{register_transports, with_ctx, RemoteUrl, TransportCtx};
use super::{check_ref, FailKind, PushFailure, PushOutcome, SyncProvider, FETCHED, INCOMING};
use crate::store::{git_oid, ChangeId, GitStore, VaultStore};
use crate::{CoreError, Result};

const MAIN: &str = "refs/heads/main";
/// The one file in a `push_ref` payload commit (ruling S5).
const DATA: &str = "data";

/// One fetch may bring in at most this many bytes; above it the fetch is aborted.
pub const MAX_FETCH_BYTES: u64 = 512 << 20;
/// `fetch_refs` refuses a prefix holding more refs than this.
pub const MAX_REFS: usize = 64;
/// A `push_ref` payload is at most this big; larger ones are never pushed or returned.
pub const MAX_REF_BYTES: usize = 64 << 10;

/// A git remote reached through [`TransportCtx`].
pub struct GitRemote {
    ctx: Arc<TransportCtx>,
    max_fetch: u64,
    /// Runs between a push's check of the remote and its send (tests move the remote there).
    before_push: Option<Box<dyn Fn() + Send + Sync>>,
}

/// A throwaway bare repo for remote operations that have no store; removed on drop.
struct Scratch(PathBuf);

impl Scratch {
    fn new() -> Result<(Scratch, Repository)> {
        let dir = std::env::temp_dir().join(format!("hopkeel-sync-{}", ulid::Ulid::generate()));
        let repo = Repository::init_bare(&dir)?;
        Ok((Scratch(dir), repo))
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        // Best effort: a leftover temp dir holds no secrets.
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn remote_tip(remote: &Remote<'_>, name: &str) -> Result<Option<Oid>> {
    Ok(remote
        .list()?
        .iter()
        .find(|h| h.name() == name)
        .map(|h| h.oid()))
}

/// No tags, and aborted once more than `cap` bytes have come in (`over` is then set).
fn fetch_opts(cap: u64, over: &Cell<bool>) -> FetchOptions<'_> {
    let mut cb = RemoteCallbacks::new();
    cb.transfer_progress(move |p| {
        let ok = (p.received_bytes() as u64) <= cap;
        if !ok {
            over.set(true);
        }
        ok
    });
    let mut o = FetchOptions::new();
    o.download_tags(AutotagOption::None);
    o.remote_callbacks(cb);
    o
}

/// The error for a fetch the byte cap stopped, or `e`.
fn capped(over: &Cell<bool>, cap: u64, e: git2::Error) -> CoreError {
    if over.get() {
        CoreError::Remote(format!("the fetch exceeds {} KiB", cap >> 10))
    } else {
        e.into()
    }
}

/// Room for a payload commit's or tree's own bytes beyond the data.
const SLACK: usize = 4 << 10;
/// What `fetch_refs` may download: every allowed ref at its largest.
const REFS_BUDGET: u64 = (MAX_REFS * (MAX_REF_BYTES + SLACK)) as u64;

/// True when object `id` is a `kind` of at most `max` bytes, judged from its header alone, so
/// a deflated multi-GiB object is never inflated.
fn fits(odb: &git2::Odb<'_>, id: Oid, kind: ObjectType, max: usize) -> bool {
    odb.read_header(id)
        .is_ok_and(|(size, k)| k == kind && size <= max)
}

/// The payload of a `push_ref` commit: parentless, one blob named `data`; else None. Each
/// object's size is checked before it is loaded.
fn payload(repo: &Repository, id: Oid) -> Option<Vec<u8>> {
    let odb = repo.odb().ok()?;
    if !fits(&odb, id, ObjectType::Commit, MAX_REF_BYTES + SLACK) {
        return None;
    }
    let commit = repo.find_commit(id).ok()?;
    if commit.parent_count() != 0 || !fits(&odb, commit.tree_id(), ObjectType::Tree, SLACK) {
        return None;
    }
    let tree = commit.tree().ok()?;
    let entry = tree.get_name(DATA)?;
    if tree.len() != 1 || !fits(&odb, entry.id(), ObjectType::Blob, MAX_REF_BYTES) {
        return None;
    }
    Some(repo.find_blob(entry.id()).ok()?.content().to_vec())
}

/// Compare-and-swap `main` in a local bare repo from `old` to `new`; false when it moved.
/// libgit2's local transport writes refs without comparing, so this replaces its ref update.
fn local_cas(path: &Path, old: Option<Oid>, new: Oid) -> Result<bool> {
    let repo = Repository::open(path)?;
    let msg = "hopkeel: push";
    let r = match old {
        Some(o) => repo.reference_matching(MAIN, new, true, o, msg).map(drop),
        None => repo.reference(MAIN, new, false, msg).map(drop),
    };
    match r {
        Ok(()) => Ok(true),
        Err(e) if matches!(e.code(), ErrorCode::Modified | ErrorCode::Exists) => Ok(false),
        Err(e) => Err(e.into()),
    }
}

/// `rejected` text from the server that means "fetch first".
/// The most of a server's `remote:` text kept from one push: the last of it, where a hook's reason comes.
const SAID_BYTES: usize = 16 << 10;
/// The most of it shown: a hook's reason is a line or two.
const SAID_CHARS: usize = 400;
/// The last lines of it shown.
const SAID_LINES: usize = 6;
/// git's own progress lines, which say nothing about a refusal.
const PROGRESS: [&str; 11] = [
    "Enumerating objects",
    "Counting objects",
    "Compressing objects",
    "Writing objects",
    "Delta compression",
    "Total ",
    "Resolving deltas",
    "Receiving objects",
    "Unpacking objects",
    "Checking connectivity",
    "Processing ",
];

/// What a server said during a push, for a person to read: git's progress lines dropped, terminal colours and
/// control characters stripped, anything that looks like a secret hidden ([`redact`]), its last [`SAID_LINES`]
/// lines on one line, at most [`SAID_CHARS`] (the end kept). `None` when it said nothing else.
fn server_said(raw: &[u8]) -> Option<String> {
    let text = String::from_utf8_lossy(raw);
    let mut lines: Vec<String> = Vec::new();
    for l in text.split(['\r', '\n']) {
        let l = redact(crate::change::summary::clean(&no_ansi(l)).trim());
        // Gitea sends "error: error: Not allowed…": the prefix says nothing the card doesn't.
        let mut l = l.as_str();
        while let Some(r) = l.strip_prefix("error:") {
            l = r.trim_start();
        }
        let l = l.to_owned();
        if !l.is_empty() && !PROGRESS.iter().any(|p| l.starts_with(p)) && !lines.contains(&l) {
            lines.push(l);
        }
    }
    let all = lines[lines.len().saturating_sub(SAID_LINES)..].join(" ");
    let n = all.chars().count();
    let out = if n > SAID_CHARS {
        format!("…{}", all.chars().skip(n - SAID_CHARS).collect::<String>())
    } else {
        all
    };
    (!out.is_empty()).then_some(out)
}

/// `s` without terminal escape sequences (`ESC [ … letter`); a lone ESC goes too.
fn no_ansi(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut it = s.chars().peekable();
    while let Some(c) = it.next() {
        if c != '\u{1b}' {
            out.push(c);
            continue;
        }
        if it.peek() == Some(&'[') {
            it.next();
            for c in it.by_ref() {
                if c.is_ascii_alphabetic() {
                    break;
                }
            }
        }
    }
    out
}

const HIDDEN: &str = "[hidden]";
/// A key that names a secret (`private_token=`, `Private-Token:`, `"password":`).
const SECRET_KEYS: [&str; 8] = [
    "token",
    "pass",
    "secret",
    "key",
    "auth",
    "pwd",
    "sig",
    "credential",
];
/// Prefixes of well-known access tokens (GitLab, GitHub, Slack).
const TOKEN_PREFIXES: [&str; 18] = [
    "glpat-",
    "glptt-",
    "glrt-",
    "gldt-",
    "glcbt-",
    "glsoat-",
    "gloas-",
    "glft-",
    "ghp_",
    "gho_",
    "ghs_",
    "ghu_",
    "ghr_",
    "github_pat_",
    "xoxb-",
    "xoxp-",
    "xoxa-",
    "xoxe-",
];

/// Whether `k` (quotes and a trailing `:` or `=` aside) names a secret.
fn secret_key(k: &str) -> bool {
    let k = k
        .trim_matches(|c: char| "\"'`:=,{}[]()".contains(c))
        .to_ascii_lowercase();
    !k.is_empty() && SECRET_KEYS.iter().any(|s| k.contains(s))
}

/// `s` with anything that looks like a secret hidden, word by word. A server's refusal never needs such words, so
/// the rule is broad rather than a list of formats:
/// - after `Bearer`, `Basic` or `token`, and after a key naming a secret written `key:` or `"key":`, the next word;
/// - the value of `key=value`, `key:value` and `"key":"value"` inside a word when the key names a secret;
/// - a URL's `user:password@`, with or without a scheme, however many URLs a word holds;
/// - any piece shaped like a secret: 20+ characters mixing letters and digits, a run of 32+ hex digits, a JWT, or a
///   well-known token prefix.
fn redact(s: &str) -> String {
    let mut out: Vec<String> = Vec::new();
    let mut hide_next = false;
    let mut after_token = false;
    for w in s.split_whitespace() {
        // After "token", a plain word ("your token has expired") stays; anything else (quoted, digits, `+/=`) goes.
        let plain = w.chars().all(|c| c.is_ascii_alphabetic());
        let bare = w
            .trim_matches(|c: char| "\"'`,;()[]{}".contains(c))
            .to_ascii_lowercase();
        // "Authorization: Bearer x": the scheme stays, the word after it goes.
        let scheme = matches!(bare.as_str(), "bearer" | "basic");
        out.push(if (hide_next && !scheme) || (after_token && !plain) {
            HIDDEN.to_owned()
        } else {
            no_secret_pieces(&no_secret_pairs(&no_userinfo(w)))
        });
        after_token = bare == "token";
        hide_next = scheme || (bare.ends_with(':') && !bare.contains("//") && secret_key(&bare));
    }
    out.join(" ")
}

/// Whether `p` (letters, digits and `+/=_-~.`) is shaped like a secret.
fn secret_shaped(p: &str) -> bool {
    let core = p.trim_matches(|c: char| ".=".contains(c));
    let (letters, digits) = (
        core.chars().any(|c| c.is_ascii_alphabetic()),
        core.chars().any(|c| c.is_ascii_digit()),
    );
    let mut hex_run = 0usize;
    let mut longest_hex = 0usize;
    for c in core.chars() {
        hex_run = if c.is_ascii_hexdigit() {
            hex_run + 1
        } else {
            0
        };
        longest_hex = longest_hex.max(hex_run);
    }
    let jwt = core.starts_with("eyJ") && core.split('.').filter(|x| !x.is_empty()).count() >= 3;
    let prefixed = TOKEN_PREFIXES
        .iter()
        .any(|t| core.starts_with(t) && core.len() > t.len());
    prefixed
        || jwt
        || longest_hex >= 32
        || (core.len() >= 20 && letters && digits && !core.contains('.'))
}

/// `w` with each secret-shaped piece hidden, wherever it sits (in quotes, after `=` or `:`).
fn no_secret_pieces(w: &str) -> String {
    let mut out = String::with_capacity(w.len());
    let mut part = String::new();
    let flush = |part: &mut String, out: &mut String| {
        out.push_str(if secret_shaped(part) { HIDDEN } else { part });
        part.clear();
    };
    for c in w.chars() {
        if c.is_ascii_alphanumeric() || "+=_-~.".contains(c) {
            part.push(c);
        } else {
            flush(&mut part, &mut out);
            out.push(c);
        }
    }
    flush(&mut part, &mut out);
    out
}

/// `w` with every URL's `user:password@` taken out. After a `://`, the userinfo ends at the last `@` when the
/// user part before its first `:` is plain (so a password may hold `/ ? #`), else the authority ends at `/ ? #`
/// (`https://host?email=a@b` keeps its query). With no scheme, when a `:` comes before the first `@` and no `/`
/// before it (`oauth2:TOKEN@host`, not `git@host:path`).
fn no_userinfo(w: &str) -> String {
    let Some(i) = w.find("://") else {
        return match w.find('@') {
            Some(at) if w[..at].contains(':') && !w[..at].contains('/') => w[at + 1..].to_owned(),
            _ => w.to_owned(),
        };
    };
    let (head, rest) = w.split_at(i + 3);
    // The rest of this URL runs to the next one's scheme, if the word holds another.
    let next = rest
        .find("://")
        .and_then(|j| {
            rest[..j]
                .rfind(|c: char| !c.is_ascii_alphanumeric() && c != '+' && c != '.' && c != '-')
        })
        .map_or(rest.len(), |k| k + 1);
    let (url, more) = rest.split_at(next);
    let end = url.find(['/', '?', '#']).unwrap_or(url.len());
    let user_plain = |u: &str| {
        u.split(':')
            .next()
            .is_some_and(|x| !x.contains(['/', '?', '#']))
    };
    let cut = match url.rfind('@') {
        Some(at) if url[..at].contains(':') && user_plain(&url[..at]) => Some(at),
        _ => url[..end].rfind('@'),
    };
    let url = cut.map_or(url, |at| &url[at + 1..]);
    format!(
        "{head}{url}{}",
        if more.is_empty() {
            String::new()
        } else {
            no_userinfo(more)
        }
    )
}

/// `w` with the value of each `key=value` or `key:value` (split at `?`, `&`, `;` and `,`) hidden when the key names
/// a secret, JSON's `"key":"value"` included.
fn no_secret_pairs(w: &str) -> String {
    let mut out = String::with_capacity(w.len());
    for part in w.split_inclusive(['?', '&', ';', ',']) {
        let (body, sep) = match part.char_indices().last() {
            Some((i, c)) if "?&;,".contains(c) => (&part[..i], &part[i..]),
            _ => (part, ""),
        };
        // `://` is a scheme, not a pair.
        let at = body
            .char_indices()
            .find(|&(i, c)| (c == '=' || c == ':') && !body[i..].starts_with("://"))
            .map(|(i, _)| i);
        match at {
            Some(i) if secret_key(&body[..i]) && i + 1 < body.len() => {
                let value = &body[i + 1..];
                // Brackets closing around the value stay, and quotes around it.
                let inner = value.trim_end_matches(['}', ']']);
                let quote = inner.chars().next().filter(|c| "\"'".contains(*c));
                out.push_str(&body[..=i]);
                out.extend(quote);
                out.push_str(HIDDEN);
                out.extend(quote.filter(|q| inner.len() > 1 && inner.ends_with(*q)));
                out.push_str(&value[inner.len()..]);
            }
            _ => out.push_str(body),
        }
        out.push_str(sep);
    }
    out
}

/// What one push did.
#[derive(Debug, PartialEq, Eq)]
enum Push {
    Done,
    /// The repository has changes this push didn't build on (libgit2's or the ref's own words).
    Behind(String),
    /// Refused for another reason, with what the server said.
    Refused(PushFailure),
}

/// A refusal in libgit2's or the ref's own words `m`, classified on those alone (a hook saying "only fast-forward
/// allowed" is a refusal, not the repository being ahead); what the server `said` is added after.
fn refusal(m: String, said: &[u8]) -> Push {
    if behind(&m) {
        return Push::Behind(m);
    }
    let said = server_said(said);
    Push::Refused(PushFailure {
        kind: classify(&m, said.as_deref()),
        reason: m,
        said,
    })
}

/// The kind of a refusal, from libgit2's or the ref's own words and what the server said. Only wordings seen from a
/// real server are matched (each with where it comes from); anything else is `Other`, which shows the server's own
/// words and is never wrong.
fn classify(reason: &str, said: Option<&str>) -> FailKind {
    let all = format!("{reason} {}", said.unwrap_or_default()).to_lowercase();
    let has = |pats: &[&str]| pats.iter().any(|p| all.contains(p));
    if has(&[
        // Gitea 28 (tests/fixtures/gitea): "Branch main is protected from force push".
        "protected from force push",
        // GitLab lib/gitlab/checks/branch_check.rb: "You are not allowed to force push code to a protected branch".
        "not allowed to force push",
    ]) {
        FailKind::ForcePush
    } else if has(&[
        // Gitea 28: "Not allowed to push to protected branch main".
        "not allowed to push to protected branch",
        // GitLab branch_check.rb: "You are not allowed to push code to protected branches on this project." and,
        // into an empty project, "…the default branch is protected and your role does not allow it."
        "not allowed to push code to protected branches",
        "default branch is protected",
        // Not GitHub's GH006/GH013: their reason (a review, a status check, any ruleset) is on the next line, and
        // "sign in with an account that can" would be wrong advice; they stay Other with the server's words.
    ]) {
        FailKind::Protected
    } else if has(&[
        // Gitea 28: "User permission denied for writing."
        "permission denied for writing",
        // GitLab lib/gitlab/git_access.rb: "You are not allowed to push code to this project.", "You are not
        // allowed to upload code…", "This deploy key does not have write access to this project."
        "not allowed to push code to this project",
        "not allowed to upload code",
        "does not have write access",
    ]) {
        FailKind::NoWrite
    } else if has(&[
        // GitLab ee/lib/ee/gitlab/checks/push_rules/commit_check.rb: "Author's email '…' does not follow the
        // pattern", "Committer email '…' is not verified.", "You cannot push commits for '…'".
        "s email '",
        "committer email '",
        "you cannot push commits for",
        // GitHub docs: "GH007: Your push would publish a private email address".
        "gh007",
    ]) {
        FailKind::PushRule
    } else if has(&[
        // GitLab ee/lib/ee/gitlab/checks/file_size_limit_check.rb: "…blobs which exceed the <N>MiB limit"; older
        // push rules: "File \"…\" is larger than the allowed size of <N> MB".
        "blobs which exceed",
        "larger than the allowed size",
    ]) {
        FailKind::TooLarge
    } else {
        FailKind::Other
    }
}

fn behind(msg: &str) -> bool {
    [
        "fast-forward",
        "fastforward",
        "fetch first",
        "stale",
        "cannot lock ref",
        "but expected",
    ]
    .iter()
    .any(|m| msg.contains(m))
}

impl GitRemote {
    pub fn new(ctx: TransportCtx) -> GitRemote {
        GitRemote {
            ctx: Arc::new(ctx),
            max_fetch: MAX_FETCH_BYTES,
            before_push: None,
        }
    }

    /// Run `f` between a push's check of the remote and its send. For tests only.
    #[doc(hidden)]
    #[must_use]
    pub fn before_push(mut self, f: impl Fn() + Send + Sync + 'static) -> GitRemote {
        self.before_push = Some(Box::new(f));
        self
    }

    /// Run `f` with the libgit2 URL for this remote. A typed failure the transport recorded
    /// (401, TLS, redirect, timeout) wins over libgit2's flattened text.
    fn call<T>(&self, f: impl FnOnce(&str) -> Result<T>) -> Result<T> {
        register_transports()?;
        let (url, guard) = with_ctx(self.ctx.clone());
        f(&url).map_err(|e| guard.take_failure().unwrap_or(e))
    }

    /// Push `specs` over `remote` (connected or not); the server's per-ref refusal, if any. A refusal
    /// carries what the server said on the way (its `remote:` lines, e.g. a hook's reason), which
    /// libgit2 otherwise drops, leaving only "pre-receive hook declined".
    fn push_on(remote: &mut Remote<'_>, specs: &[String]) -> Result<Push> {
        let mut rejected = None;
        let mut said = Vec::new();
        let pushed = {
            let mut cb = RemoteCallbacks::new();
            cb.push_update_reference(|_, status| {
                if let Some(m) = status {
                    rejected = Some(m.to_owned());
                }
                Ok(())
            });
            cb.sideband_progress(|b| {
                said.extend_from_slice(b);
                // The tail is kept: a hook's reason comes after git's chatter.
                if said.len() > 2 * SAID_BYTES {
                    said.drain(..said.len() - SAID_BYTES);
                }
                true
            });
            let mut po = PushOptions::new();
            po.remote_callbacks(cb);
            remote.push(specs, Some(&mut po))
        };
        match pushed {
            // libgit2's own fast-forward check, whatever its wording.
            Err(e) if e.code() == ErrorCode::NotFastForward => {
                Ok(Push::Behind("non-fast-forward".into()))
            }
            Err(e) => match CoreError::from(e) {
                CoreError::Store(m) => match refusal(m, &said) {
                    Push::Refused(f) => Err(CoreError::Store(f.to_string())),
                    p => Ok(p),
                },
                e => Err(e),
            },
            Ok(()) => Ok(rejected.map_or(Push::Done, |m| refusal(m, &said))),
        }
    }

    /// The remote's `main` as advertised now, over a fresh connection.
    fn main_now(url: &str) -> Result<Option<Oid>> {
        let mut remote = Remote::create_detached(url)?;
        remote.connect(Direction::Fetch)?;
        remote_tip(&remote, MAIN)
    }
}

/// The git store behind `s`: this provider moves git objects only.
fn git(s: &dyn VaultStore) -> Result<&GitStore> {
    s.as_any().downcast_ref().ok_or_else(mismatch)
}

fn git_mut(s: &mut dyn VaultStore) -> Result<&mut GitStore> {
    s.as_any_mut().downcast_mut().ok_or_else(mismatch)
}

fn mismatch() -> CoreError {
    CoreError::InvalidInput("this vault's storage does not match its sync setup".into())
}

impl SyncProvider for GitRemote {
    fn tip(&self) -> Result<Option<ChangeId>> {
        self.call(|url| Ok(Self::main_now(url)?.map(|o| ChangeId(o.to_string()))))
    }

    fn fetch(&self, s: &mut dyn VaultStore) -> Result<Option<ChangeId>> {
        let repo = git(s)?.repo();
        let tip = self.call(|url| {
            let mut remote = repo.remote_anonymous(url)?;
            let over = Cell::new(false);
            remote
                .fetch(
                    &[format!("+{MAIN}:{INCOMING}")],
                    Some(&mut fetch_opts(self.max_fetch, &over)),
                    None,
                )
                .map_err(|e| capped(&over, self.max_fetch, e))?;
            // The advertised refs stay readable after the fetch disconnects.
            remote_tip(&remote, MAIN)
        })?;
        match tip {
            Some(o) => Ok(Some(ChangeId(o.to_string()))),
            None => {
                s.set_ref(INCOMING, None)?;
                Ok(None)
            }
        }
    }

    fn push(
        &self,
        s: &dyn VaultStore,
        head: &ChangeId,
        force_with_lease: Option<&ChangeId>,
    ) -> Result<PushOutcome> {
        self.push_with(s, head, force_with_lease, None)
    }

    fn push_keeping(
        &self,
        s: &dyn VaultStore,
        head: &ChangeId,
        lease: &ChangeId,
        keep: &str,
    ) -> Result<PushOutcome> {
        check_ref(keep)?;
        self.push_with(s, head, Some(lease), Some(keep))
    }

    fn clone_into(&self, dir: &Path) -> Result<Box<dyn VaultStore>> {
        self.clone_into_dir(dir)
    }

    fn is_empty(&self) -> Result<bool> {
        self.is_empty_remote()
    }

    fn push_ref(&self, s: &dyn VaultStore, name: &str, bytes: &[u8]) -> Result<()> {
        self.push_ref_bytes(s, name, bytes)
    }

    fn fetch_refs(&self, s: &mut dyn VaultStore, prefix: &str) -> Result<Vec<super::RefPayload>> {
        self.fetch_ref_payloads(s, prefix)
    }

    fn delete_ref(&self, name: &str) -> Result<()> {
        self.delete_remote_ref(name)
    }
}

impl GitRemote {
    /// `push`, also sending `+<lease>:<keep>` in the same push when `keep` is given (see
    /// [`SyncProvider::push_keeping`]).
    fn push_with(
        &self,
        s: &dyn VaultStore,
        head: &ChangeId,
        force_with_lease: Option<&ChangeId>,
        keep: Option<&str>,
    ) -> Result<PushOutcome> {
        let repo = git(s)?.repo();
        let head = git_oid(head)?;
        let lease = force_with_lease.map(git_oid).transpose()?;
        // The replaced tip, kept under `keep` on its own push first (N2): receive-pack updates
        // refs one by one, so `main` moves only once the server has the keep ref.
        let keep_spec: Option<String> = match (keep, lease) {
            (Some(k), Some(l)) => Some(format!("+{l}:{k}")),
            _ => None,
        };
        let out = self.call(|url| {
            if let Some(k) = &keep_spec {
                let mut r = repo.remote_anonymous(url)?;
                let refused = match Self::push_on(&mut r, std::slice::from_ref(k)) {
                    Ok(Push::Done) => None,
                    Ok(Push::Refused(f)) => Some(f),
                    Ok(Push::Behind(m)) | Err(CoreError::Store(m)) | Err(CoreError::Conflict(m)) => {
                        Some(PushFailure::other(m))
                    }
                    Err(e) => return Err(e),
                };
                if let Some(f) = refused {
                    return Ok(PushOutcome::Rejected(PushFailure {
                        reason: format!(
                            "the server didn't keep the changes this would replace, so nothing was sent ({})",
                            f.reason
                        ),
                        ..f
                    }));
                }
            }
            // One connection for the check and the push: libgit2 sends the advertised id as the
            // old value, so receive-pack refuses if `main` moved in between (compare-and-swap).
            // A local-path remote gets the same guarantee through `local_cas`.
            let mut remote = repo.remote_anonymous(url)?;
            remote.connect(Direction::Push)?;
            let tip = remote_tip(&remote, MAIN)?;
            let force = match lease {
                Some(lease) => {
                    if tip != Some(lease) {
                        return Ok(PushOutcome::RemoteAhead);
                    }
                    true
                }
                None => {
                    if let Some(t) = tip {
                        if t == head {
                            return Ok(PushOutcome::Pushed);
                        }
                        let known = repo.find_commit(t).is_ok();
                        if !known || !repo.graph_descendant_of(head, t)? {
                            return Ok(PushOutcome::RemoteAhead);
                        }
                    }
                    false
                }
            };
            if let Some(f) = &self.before_push {
                f();
            }
            if let RemoteUrl::Local(path) = &self.ctx.url {
                // Objects go over under a temporary ref; `main` then moves by compare-and-swap.
                let tmp = format!("refs/hopkeel/push/{}", ulid::Ulid::generate());
                let specs = vec![format!("+{head}:{tmp}")];
                match Self::push_on(&mut remote, &specs)? {
                    Push::Done => {}
                    Push::Refused(f) => return Ok(PushOutcome::Rejected(f)),
                    // A new ref under a forced spec is never behind: "behind" here is only words that look like
                    // it (a path with "stale" in it), and sending again won't clear it, so it stays a refusal.
                    Push::Behind(m) => return Ok(PushOutcome::Rejected(PushFailure::other(m))),
                }
                let moved = local_cas(path, tip, head);
                // Best effort: a leftover temporary ref holds only objects already pushed.
                let _ = Repository::open(path).and_then(|r| r.find_reference(&tmp)?.delete());
                return Ok(if moved? {
                    PushOutcome::Pushed
                } else {
                    PushOutcome::RemoteAhead
                });
            }
            let spec = format!("{}{head}:{MAIN}", if force { "+" } else { "" });
            match Self::push_on(&mut remote, &[spec]) {
                Err(e) => Err(e),
                Ok(Push::Behind(_)) => Ok(PushOutcome::RemoteAhead),
                // receive-pack reports a lost compare-and-swap only as "failed to update ref":
                // the remote having moved since the check is what tells it apart.
                Ok(Push::Refused(f)) => {
                    if Self::main_now(url)? != tip {
                        Ok(PushOutcome::RemoteAhead)
                    } else {
                        Ok(PushOutcome::Rejected(f))
                    }
                }
                Ok(Push::Done) => Ok(PushOutcome::Pushed),
            }
        })?;
        if out == PushOutcome::Pushed {
            // Confirmed: the remote's main is `head` now. Recorded as fetched, so what the team has
            // (an endorse) reads as sent without another fetch; only a confirmed push writes it.
            // Best effort: the push landed either way, and the next fetch rewrites this ref.
            let _ = repo.reference(INCOMING, head, true, "hopkeel: pushed");
        }
        Ok(out)
    }

    fn clone_into_dir(&self, dir: &Path) -> Result<Box<dyn VaultStore>> {
        let existed = dir.exists();
        let r = GitStore::init(dir).and_then(|mut s| {
            self.fetch(&mut s)?;
            Ok(Box::new(s) as Box<dyn VaultStore>)
        });
        if r.is_err() && !existed {
            // Nothing half-made is left behind; best effort.
            let _ = std::fs::remove_dir_all(dir);
        }
        r
    }

    fn is_empty_remote(&self) -> Result<bool> {
        self.call(|url| Ok(Self::main_now(url)?.is_none()))
    }

    fn push_ref_bytes(&self, s: &dyn VaultStore, name: &str, bytes: &[u8]) -> Result<()> {
        check_ref(name)?;
        if bytes.len() > MAX_REF_BYTES {
            return Err(CoreError::InvalidInput(format!(
                "ref payload over {} KiB",
                MAX_REF_BYTES >> 10
            )));
        }
        let repo = git(s)?.repo();
        let blob = repo.blob(bytes)?;
        let mut tb = repo.treebuilder(None)?;
        tb.insert(DATA, blob, 0o100_644)?;
        let tree = repo.find_tree(tb.write()?)?;
        let sig = crate::store::hopkeel_signature()?;
        // Unsigned for now (ruling S5 allows it until a signer is wired in).
        let id = repo.commit(None, &sig, &sig, "hopkeel ref", &tree, &[])?;
        let spec = format!("+{id}:{name}");
        match self.call(|url| Self::push_on(&mut repo.remote_anonymous(url)?, &[spec]))? {
            Push::Refused(f) => Err(CoreError::Conflict(format!(
                "the repository refused {name}: {}",
                f
            ))),
            Push::Behind(m) => Err(CoreError::Conflict(format!(
                "the repository refused {name}: {}",
                m
            ))),
            Push::Done => Ok(()),
        }
    }

    fn fetch_ref_payloads(
        &self,
        s: &mut dyn VaultStore,
        prefix: &str,
    ) -> Result<Vec<super::RefPayload>> {
        let s = git_mut(s)?;
        if !prefix.ends_with('/') {
            return Err(CoreError::InvalidInput(format!(
                "ref prefix must end in '/': {prefix:?}"
            )));
        }
        check_ref(&format!("{prefix}x"))?;
        let repo = s.repo();
        let heads = self.call(|url| {
            let mut remote = repo.remote_anonymous(url)?;
            remote.connect(Direction::Fetch)?;
            let heads: Vec<_> = remote
                .list()?
                .iter()
                .filter(|h| h.name().starts_with(prefix))
                .map(|h| (h.name().to_owned(), h.oid()))
                .collect();
            // Counted before anything is downloaded.
            if heads.len() > MAX_REFS {
                return Err(CoreError::Remote(format!(
                    "more than {MAX_REFS} refs under {prefix}"
                )));
            }
            let spec = format!("+{prefix}*:{FETCHED}*");
            let over = Cell::new(false);
            let cap = REFS_BUDGET.min(self.max_fetch);
            remote
                .fetch(&[spec], Some(&mut fetch_opts(cap, &over)), None)
                .map_err(|e| capped(&over, cap, e))?;
            Ok(heads)
        })?;
        let mut out: Vec<_> = heads
            .into_iter()
            .map(|(name, id)| {
                let b = payload(repo, id);
                (name, b)
            })
            .collect();
        out.sort();
        // The landing refs were only needed to bring the objects in.
        let landed: Vec<String> = repo
            .references_glob(&format!("{FETCHED}*"))?
            .filter_map(|r| r.ok().and_then(|r| r.name().ok().map(str::to_owned)))
            .collect();
        for n in landed {
            s.set_ref(&n, None)?;
        }
        Ok(out)
    }

    fn delete_remote_ref(&self, name: &str) -> Result<()> {
        check_ref(name)?;
        let (_scratch, repo) = Scratch::new()?;
        let spec = format!(":{name}");
        match self.call(|url| Self::push_on(&mut repo.remote_anonymous(url)?, &[spec]))? {
            Push::Refused(f) => Err(CoreError::Conflict(format!(
                "the repository refused deleting {name}: {}",
                f
            ))),
            Push::Behind(m) => Err(CoreError::Conflict(format!(
                "the repository refused deleting {name}: {}",
                m
            ))),
            Push::Done => Ok(()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A hook's reason is kept; git's progress, colours, control characters and a URL's password go.
    #[test]
    fn what_the_server_said_is_its_reason_only() {
        let raw = b"Resolving deltas:  50% (1/2)\rResolving deltas: 100% (2/2), done.\n\
            \x1b[31mGitLab:\x1b[0m You are not allowed to push code to protected branches.\n\
            see https://bob:hunter2@git.example.com/help\x07\n";
        let said = server_said(raw).unwrap();
        assert_eq!(
            said,
            "GitLab: You are not allowed to push code to protected branches. see https://git.example.com/help"
        );
        assert_eq!(
            server_said(b"Counting objects: 100% (3/3), done.\r\n"),
            None
        );
        assert_eq!(
            server_said(b"coverage 80% (needs 90%)\n").as_deref(),
            Some("coverage 80% (needs 90%)"),
            "only git's own progress lines go"
        );
        let long = server_said("x".repeat(2000).as_bytes()).unwrap();
        assert_eq!(long.chars().count(), SAID_CHARS + 1);
        // After chatter, the reason (the end) is what's kept.
        let mut chatty: Vec<u8> = (0..50)
            .flat_map(|i| format!("note {i}\n").into_bytes())
            .collect();
        chatty.extend_from_slice(b"protected branch: main\n");
        assert!(server_said(&chatty)
            .unwrap()
            .ends_with("protected branch: main"));
    }

    /// Secrets in what a server says are hidden in every shape it might send them.
    #[test]
    fn secrets_in_what_the_server_said_are_hidden() {
        for (raw, want) in [
            (
                "see https://h/x?private_token=glpat-abc123&page=2",
                "see https://h/x?private_token=[hidden]&page=2",
            ),
            (
                "Authorization: Bearer abc.def.ghi",
                "Authorization: Bearer [hidden]",
            ),
            (
                "Authorization: Basic dXNlcjpwYXNz",
                "Authorization: Basic [hidden]",
            ),
            (
                "token 0123456789abcdef0123 rejected",
                "token [hidden] rejected",
            ),
            ("your token has expired", "your token has expired"),
            (
                "pushing to oauth2:SECRET@git.example.com/p.git",
                "pushing to git.example.com/p.git",
            ),
            (
                "https://u:p@host/a and git@host:p.git",
                "https://host/a and git@host:p.git",
            ),
            (
                "https://host?email=a@b.example",
                "https://host?email=a@b.example",
            ),
            ("used ghp_0123456789abcdef", "used [hidden]"),
            ("token:\"glpat-abcdef123\",", "token:\"[hidden]\","),
            ("(ghp_0123456789abcdef)", "([hidden])"),
            ("the xoxo sign", "the xoxo sign"),
            ("password=hunter2;user=bob", "password=[hidden];user=bob"),
        ] {
            assert_eq!(redact(raw), want, "{raw}");
        }
    }

    /// Review 2026-12-07: every shape that leaked is hidden, and refusal wording a person needs stays.
    #[test]
    fn every_secret_shape_the_review_found_is_hidden() {
        let hex40 = "0123456789abcdef0123456789abcdef01234567";
        let jwt = "eyJhbGciOiJIUzI1NiJ9.eyJzdWIiOiIxMjMifQ.c2lnbmF0dXJlLXZhbHVl";
        for (said, secret) in [
            (format!("Private-Token: {hex40}"), hex40.to_owned()),
            ("X-Access-Token: x9".to_owned(), "x9".to_owned()),
            (format!("token: {hex40}"), hex40.to_owned()),
            ("password: hunter2".to_owned(), "hunter2".to_owned()),
            (r#"{"password":"hunter2"}"#.to_owned(), "hunter2".to_owned()),
            (
                r#"{"password": "hunter2"}"#.to_owned(),
                "hunter2".to_owned(),
            ),
            (r#"header "Bearer abc""#.to_owned(), "abc".to_owned()),
            ("invalid token '0123abcd'".to_owned(), "0123abcd".to_owned()),
            ("token abc+def/ghi==".to_owned(), "abc+def/ghi==".to_owned()),
            (
                format!("bad credentials {hex40} rejected"),
                hex40.to_owned(),
            ),
            (format!("session {jwt} expired"), jwt.to_owned()),
            ("used ghu_abc123 here".to_owned(), "ghu_abc123".to_owned()),
            ("used glrt-abc123 here".to_owned(), "glrt-abc123".to_owned()),
            (
                "used glsoat-abc123 here".to_owned(),
                "glsoat-abc123".to_owned(),
            ),
            (
                "key a1b2c3d4e5f6g7h8i9j0k1l2 refused".to_owned(),
                "a1b2c3d4e5f6g7h8i9j0k1l2".to_owned(),
            ),
            (
                "see https://a@b:p4/ss?w#rd@git.example.com/x".to_owned(),
                "p4/ss?w#rd".to_owned(),
            ),
            (
                "from https://u:pw1@h.example/x,https://v:pw2@h.example/y".to_owned(),
                "pw2".to_owned(),
            ),
        ] {
            let r = redact(&said);
            assert!(!r.contains(&secret), "{said} -> {r}");
            assert!(r.contains(HIDDEN) || !r.contains('@'), "{said} -> {r}");
        }
        assert_eq!(
            redact(r#"{"password":"hunter2"}"#),
            r#"{"password":"[hidden]"}"#
        );
        for plain in [
            "your token has expired",
            "Not allowed to push to protected branch main",
            "Author's email 'priya@example.com' does not follow the pattern",
            "https://git.example.com/team/vault.git",
            "https://host?email=a@b",
            "coverage 80% (needs 90%)",
        ] {
            assert_eq!(redact(plain), plain);
        }
    }

    /// Each refusal kind from the wordings real servers send (Gitea from the fixture; GitLab and GitHub from their
    /// source and docs); anything else is Other.
    #[test]
    fn refusals_are_recognised_from_what_servers_send() {
        let hook = "pre-receive hook declined";
        for (said, kind) in [
            ("error: error: Not allowed to push to protected branch main", FailKind::Protected),
            ("error: error: Branch main is protected from force push", FailKind::ForcePush),
            ("error: error: User permission denied for writing.", FailKind::NoWrite),
            ("GitLab: You are not allowed to push code to protected branches on this project.", FailKind::Protected),
            ("GitLab: You are not allowed to force push code to a protected branch on this project.", FailKind::ForcePush),
            ("GitLab: You are not allowed to push code to this project.", FailKind::NoWrite),
            ("GitLab: Author's email 'a@b.example' does not follow the pattern '@corp'", FailKind::PushRule),
            ("GitLab: You are attempting to check in one or more blobs which exceed the 10MiB limit:", FailKind::TooLarge),
            ("error: GH006: Protected branch update failed for refs/heads/main.", FailKind::Other),
            ("GH007: Your push would publish a private email address", FailKind::PushRule),
            ("coverage 80% (needs 90%)", FailKind::Other),
        ] {
            assert_eq!(classify(hook, Some(said)), kind, "{said}");
        }
        assert_eq!(classify(hook, None), FailKind::Other);
    }

    /// A refusal is classified on libgit2's or the ref's own words: a hook that mentions fast-forwards is still a
    /// refusal (with its words), and the ref's own "fetch first" is the repository being ahead.
    #[test]
    fn a_hooks_words_never_make_a_refusal_look_like_the_repository_being_ahead() {
        let hook = b"only fast-forward allowed; stale branches refused\n";
        assert_eq!(
            refusal("pre-receive hook declined".into(), hook),
            Push::Refused(PushFailure {
                kind: FailKind::Other,
                reason: "pre-receive hook declined".into(),
                said: Some("only fast-forward allowed; stale branches refused".into()),
            })
        );
        assert_eq!(
            refusal("fetch first".into(), b"protected\n"),
            Push::Behind("fetch first".into())
        );
        assert_eq!(
            refusal("hook declined".into(), b""),
            Push::Refused(PushFailure::other("hook declined"))
        );
    }

    /// A bare local remote and a provider for it.
    fn local() -> (tempfile::TempDir, Repository, GitRemote) {
        let tmp = tempfile::tempdir().unwrap();
        let bare = Repository::init_opts(
            tmp.path().join("r.git"),
            git2::RepositoryInitOptions::new()
                .bare(true)
                .initial_head("main"),
        )
        .unwrap();
        let r = GitRemote::new(TransportCtx {
            url: RemoteUrl::Local(tmp.path().join("r.git")),
            ssh: None,
            https: None,
            rt: tokio::runtime::Handle::current(),
        });
        (tmp, bare, r)
    }

    /// A parentless one-file commit in `repo` at `name`.
    fn put(repo: &Repository, name: &str, file: &str, data: &[u8]) -> Oid {
        let blob = repo.blob(data).unwrap();
        let mut tb = repo.treebuilder(None).unwrap();
        tb.insert(file, blob, 0o100_644).unwrap();
        let tree = repo.find_tree(tb.write().unwrap()).unwrap();
        let sig = git2::Signature::now("t", "t@t").unwrap();
        let id = repo.commit(None, &sig, &sig, "t", &tree, &[]).unwrap();
        repo.reference(name, id, true, "t").unwrap();
        id
    }

    /// Incompressible bytes.
    fn noise(n: usize) -> Vec<u8> {
        let mut x: u64 = 0x2545_f491_4f6c_dd1d;
        (0..n)
            .map(|_| {
                x ^= x << 13;
                x ^= x >> 7;
                x ^= x << 17;
                x as u8
            })
            .collect()
    }

    /// A push judges its head and lease with the store's own id check: only the canonical
    /// spelling names a commit, and an upper-case lease is not the remote's tip.
    #[tokio::test]
    async fn push_takes_only_canonical_ids() {
        let (tmp, bare, r) = local();
        let tip = put(&bare, MAIN, "a", b"1");
        let mut s = GitStore::init(&tmp.path().join("s")).unwrap();
        r.fetch(&mut s).unwrap();
        let head = ChangeId(tip.to_string());
        let short = ChangeId(head.0[..7].to_owned());
        assert!(matches!(
            r.push(&s, &short, None),
            Err(CoreError::InvalidInput(_))
        ));
        let upper = ChangeId(head.0.to_uppercase());
        assert!(matches!(
            r.push(&s, &head, Some(&upper)),
            Err(CoreError::InvalidInput(_))
        ));
        assert_eq!(r.push(&s, &head, Some(&head)).unwrap(), PushOutcome::Pushed);
    }

    /// The objects' temporary ref is new and forced, so a refusal of it (here a stray ref where its folder would
    /// be) is never the repository being ahead, even when libgit2's words name a path with "stale" in it: it stays
    /// a refusal, with those words.
    #[tokio::test]
    async fn a_refused_temporary_ref_is_a_refusal_not_the_repository_being_ahead() {
        let tmp = tempfile::tempdir().unwrap();
        let at = tmp.path().join("stale").join("r.git");
        let bare = Repository::init_opts(
            &at,
            git2::RepositoryInitOptions::new()
                .bare(true)
                .initial_head("main"),
        )
        .unwrap();
        let r = GitRemote::new(TransportCtx {
            url: RemoteUrl::Local(at),
            ssh: None,
            https: None,
            rt: tokio::runtime::Handle::current(),
        });
        let tip = put(&bare, MAIN, "a", b"1");
        put(&bare, "refs/hopkeel/push", "a", b"x");
        let mut s = GitStore::init(&tmp.path().join("s")).unwrap();
        r.fetch(&mut s).unwrap();
        let repo = git(&s).unwrap().repo();
        let parent = repo.find_commit(tip).unwrap();
        let sig = git2::Signature::now("t", "t@t").unwrap();
        let head = repo
            .commit(None, &sig, &sig, "t", &parent.tree().unwrap(), &[&parent])
            .unwrap();
        let out = r.push(&s, &ChangeId(head.to_string()), None).unwrap();
        assert!(
            matches!(&out, PushOutcome::Rejected(f) if f.kind == FailKind::Other && f.reason.contains("stale")),
            "{out:?}"
        );
        assert_eq!(bare.refname_to_id(MAIN).unwrap(), tip);
    }

    #[tokio::test]
    async fn a_fetch_over_the_byte_cap_is_refused() {
        let (tmp, bare, mut r) = local();
        put(&bare, MAIN, "big", &noise(200_000));
        r.max_fetch = 50_000;
        let mut s = GitStore::init(&tmp.path().join("s")).unwrap();
        let e = r.fetch(&mut s).unwrap_err();
        assert!(
            matches!(&e, CoreError::Remote(m) if m.contains("exceeds")),
            "{e}"
        );
        assert_eq!(s.get_ref(INCOMING).unwrap(), None);
        r.max_fetch = MAX_FETCH_BYTES;
        assert!(r.fetch(&mut s).unwrap().is_some());
    }

    #[tokio::test]
    async fn fetch_refs_caps_payload_size_and_ref_count() {
        let (tmp, bare, r) = local();
        let mut s = GitStore::init(&tmp.path().join("s")).unwrap();
        let p = "refs/hopkeel/pairing/a/";
        put(&bare, &format!("{p}small"), DATA, b"ok");
        put(
            &bare,
            &format!("{p}big"),
            DATA,
            &vec![b'x'; MAX_REF_BYTES + 1],
        );
        // An oversized payload is rejected unread, like any other non-payload.
        assert_eq!(
            r.fetch_refs(&mut s, p).unwrap(),
            vec![
                (format!("{p}big"), None),
                (format!("{p}small"), Some(b"ok".to_vec()))
            ]
        );
        // And never pushed.
        let e = r.push_ref(&s, &format!("{p}x"), &vec![0; MAX_REF_BYTES + 1]);
        assert!(matches!(e, Err(CoreError::InvalidInput(_))), "{e:?}");
        assert!(r
            .push_ref(&s, &format!("{p}x"), &vec![0; MAX_REF_BYTES])
            .is_ok());
        // More refs than the cap under one prefix: refused before anything is fetched.
        let q = "refs/hopkeel/pairing/b/";
        for i in 0..=MAX_REFS {
            put(&bare, &format!("{q}{i:03}"), DATA, b"r");
        }
        let e = r.fetch_refs(&mut s, q).unwrap_err();
        assert!(
            matches!(&e, CoreError::Remote(m) if m.contains("more than")),
            "{e}"
        );
    }

    /// `push_keeping` takes the same ref check as `push_ref`: never the fetch scratch space or an
    /// invalid name, and nothing reaches the remote.
    #[tokio::test]
    async fn push_keeping_refuses_reserved_and_invalid_refs() {
        let (tmp, bare, r) = local();
        let tip = put(&bare, MAIN, "a", b"1");
        let mut s = GitStore::init(&tmp.path().join("s")).unwrap();
        r.fetch(&mut s).unwrap();
        let head = ChangeId(tip.to_string());
        for bad in [
            "refs/hopkeel/fetched/x",
            "refs/hopkeel/incoming",
            "refs/hopkeel/a b",
            "refs/heads/keep",
        ] {
            let e = r.push_keeping(&s, &head, &head, bad);
            assert!(matches!(e, Err(CoreError::InvalidInput(_))), "{bad}: {e:?}");
        }
        assert_eq!(bare.references().unwrap().count(), 1);
    }

    #[test]
    fn only_hopkeel_refs_are_accepted() {
        for ok in ["refs/hopkeel/pairing/01H/request", "refs/hopkeel/x"] {
            assert!(check_ref(ok).is_ok(), "{ok}");
        }
        for bad in [
            "refs/heads/main",
            "refs/hopkeel/",
            "refs/hopkeel/incoming",
            "refs/hopkeel/fetched/x",
            "refs/hopkeel/../heads/main",
            "refs/hopkeel/a b",
            "refs/hopkeel/x.lock",
        ] {
            assert!(check_ref(bad).is_err(), "{bad}");
        }
    }

    #[tokio::test]
    async fn oversized_objects_are_judged_by_header_before_loading() {
        let (tmp, bare, r) = local();
        let p = "refs/hopkeel/pairing/z/";
        // 10 MiB of zeros deflates to a few KiB: well under the download budget.
        let id = put(&bare, &format!("{p}zeros"), DATA, &vec![0u8; 10 << 20]);
        let blob = bare
            .find_commit(id)
            .unwrap()
            .tree()
            .unwrap()
            .get_name(DATA)
            .unwrap()
            .id();
        let odb = bare.odb().unwrap();
        assert!(!fits(&odb, blob, ObjectType::Blob, MAX_REF_BYTES));
        // Wrong kind is refused too.
        assert!(!fits(&odb, blob, ObjectType::Commit, usize::MAX));
        assert!(fits(&odb, id, ObjectType::Commit, MAX_REF_BYTES));
        let mut s = GitStore::init(&tmp.path().join("s")).unwrap();
        assert_eq!(
            r.fetch_refs(&mut s, p).unwrap(),
            vec![(format!("{p}zeros"), None)]
        );
    }

    #[tokio::test]
    async fn fetch_refs_download_is_budgeted() {
        let (tmp, bare, r) = local();
        let p = "refs/hopkeel/pairing/n/";
        // Incompressible and over MAX_REFS × (MAX_REF_BYTES + 4 KiB).
        put(&bare, &format!("{p}big"), DATA, &noise(6 << 20));
        let mut s = GitStore::init(&tmp.path().join("s")).unwrap();
        let e = r.fetch_refs(&mut s, p).unwrap_err();
        assert!(
            matches!(&e, CoreError::Remote(m) if m.contains("exceeds")),
            "{e}"
        );
    }
}
