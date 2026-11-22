//! Import `~/.ssh/config` into the personal vault as one commit.
//!
//! Hand-rolled parser with OpenSSH's first-value-wins rule. Supported: `Host` (including
//! wildcard blocks as defaults), `HostName`, `User`, `Port`, `IdentityFile`, `ProxyJump`,
//! `Local/Remote/DynamicForward`, `Include`. `Match` blocks are skipped with a reason.
//! shortcut: `%h`-style tokens are not expanded, and relative `IdentityFile` paths resolve
//! against `~/.ssh`; upgrade if real configs need more.

use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};

use russh::keys::{decode_secret_key, HashAlg, PrivateKey, PublicKey};
use secrecy::{ExposeSecret, SecretString};
use serde::Serialize;
use zeroize::Zeroizing;

use crate::crypto::KeyStore;
use crate::model::*;
use crate::vault::Vault;
use crate::{CoreError, Result};

const MAX_INCLUDE_DEPTH: usize = 8;

#[derive(Debug, Clone, Default, Serialize)]
pub struct ImportReport {
    pub hosts_added: usize,
    pub identities_added: usize,
    pub keys_added: usize,
    pub tunnels_added: usize,
    /// (subject, reason)
    pub skipped: Vec<(String, String)>,
    /// (subject, note): imported, but the user should know.
    pub notes: Vec<(String, String)>,
}

struct Block {
    /// None for a `Match` block, which never applies.
    pats: Option<Vec<String>>,
    opts: Vec<(String, String)>,
}

/// Merged options for one alias: single-valued keys keep the first value seen,
/// `identityfile` and the forwards accumulate.
#[derive(Default)]
struct Opts {
    first: HashMap<String, String>,
    multi: HashMap<String, Vec<String>>,
}

const MULTI: [&str; 4] = [
    "identityfile",
    "localforward",
    "remoteforward",
    "dynamicforward",
];

pub fn import_ssh_config(path: &Path, vault: &mut Vault, keys: &KeyStore) -> Result<ImportReport> {
    let mut report = ImportReport::default();
    let mut lines = vec![];
    read_lines(path, 0, &mut lines, &mut report.skipped, true)?;
    let blocks = blocks(lines, &mut report.skipped);
    vault.batch(
        |r: &ImportReport| format!("import: ssh_config ({} hosts)", r.hosts_added),
        |v| run(v, keys, &blocks, report),
    )
}

fn run(
    v: &mut Vault,
    ks: &KeyStore,
    blocks: &[Block],
    mut rep: ImportReport,
) -> Result<ImportReport> {
    let folder = FolderPath::new(vec!["imported".into()])?;
    let mut st = St {
        labels: v
            .hosts()
            .filter(|(f, _)| **f == folder)
            .map(|(_, h)| (h.label.clone(), h.id))
            .collect(),
        fps: vault_fps(v),
        key_cache: HashMap::new(),
        user: os_user(),
    };
    let mut aliases: Vec<String> = vec![];
    for b in blocks {
        for p in b.pats.iter().flatten() {
            if !p.contains(['*', '?', '!']) && !aliases.contains(p) {
                aliases.push(p.clone());
            }
        }
    }
    // Reserve ids first so ProxyJump can refer to hosts defined later in the file.
    let mut fresh = vec![];
    for a in aliases {
        if st.labels.contains_key(&a) {
            rep.skipped.push((a, "already imported".into()));
        } else {
            let id = EntityId::new();
            st.labels.insert(a.clone(), id);
            fresh.push((a, id));
        }
    }
    for (alias, id) in fresh {
        let o = lookup(blocks, &alias);
        let user = o
            .first
            .get("user")
            .cloned()
            .unwrap_or_else(|| st.user.clone());
        let port = match o.first.get("port").map(|p| p.parse::<u16>()) {
            Some(Ok(p)) => Some(p),
            Some(Err(_)) => {
                rep.skipped
                    .push((alias.clone(), "invalid Port ignored".into()));
                None
            }
            None => None,
        };
        let mut key = None;
        for raw in o.multi.get("identityfile").into_iter().flatten() {
            if let Some(k) = import_key(v, ks, &mut st, &mut rep, raw)? {
                key = Some(k);
                break;
            }
        }
        let auth = key.map_or(AuthMethod::Agent, |key| AuthMethod::Key { key });
        let identity = identity_for(v, &mut rep, &user, auth)?;
        let mut jump = vec![];
        let pj = o
            .first
            .get("proxyjump")
            .and_then(|s| tokens(s).into_iter().next());
        if let Some(pj) = pj.filter(|s| !s.eq_ignore_ascii_case("none")) {
            for hop in pj.split(',').map(str::trim).filter(|s| !s.is_empty()) {
                jump.push(jump_host(v, &mut st, &mut rep, &folder, hop)?);
            }
        }
        let mut h = new_host(
            &alias,
            o.first.get("hostname").map_or(&alias, |s| s),
            port,
            Some(identity),
        );
        h.id = id;
        h.jump = (!jump.is_empty()).then_some(jump);
        v.put_host(&folder, h)?;
        rep.hosts_added += 1;
        for (kind, name) in [
            (TunnelKind::Local, "localforward"),
            (TunnelKind::Remote, "remoteforward"),
            (TunnelKind::Dynamic, "dynamicforward"),
        ] {
            for val in o.multi.get(name).into_iter().flatten() {
                match tunnel(&alias, id, kind, val) {
                    Some(t) => {
                        v.put_tunnel(t)?;
                        rep.tunnels_added += 1;
                    }
                    None => rep
                        .skipped
                        .push((format!("{alias} {name}"), "unparseable forward".into())),
                }
            }
        }
    }
    Ok(rep)
}

struct St {
    labels: HashMap<String, EntityId>,
    fps: HashMap<String, EntityId>,
    /// Raw IdentityFile value -> key id (None = already reported as skipped).
    key_cache: HashMap<String, Option<EntityId>>,
    user: String,
}

fn new_host(label: &str, hostname: &str, port: Option<u16>, identity: Option<EntityId>) -> Host {
    Host {
        detect_os: None,
        agent_forward: None,
        totp: None,
        id: EntityId::new(),
        slug: String::new(),
        label: label.into(),
        hostname: hostname.into(),
        port,
        username: None,
        identity,
        no_identity: false,
        proxy: None,
        no_proxy: false,
        no_startup_snippet: false,
        jump: None,
        env: Default::default(),
        startup_snippet: None,
        tags: vec![],
        terminal: None,
    }
}

pub fn os_user() -> String {
    ["USER", "USERNAME"]
        .iter()
        .find_map(|k| std::env::var(k).ok().filter(|s| !s.is_empty()))
        .unwrap_or_else(|| "user".into())
}

pub(crate) fn fp(k: &PublicKey) -> String {
    k.fingerprint(HashAlg::Sha256).to_string()
}

fn identity_for(
    v: &mut Vault,
    rep: &mut ImportReport,
    user: &str,
    auth: AuthMethod,
) -> Result<EntityId> {
    if let Some(i) = v
        .identities()
        .find(|i| i.username == user && i.auth == auth)
    {
        return Ok(i.id);
    }
    let how = match &auth {
        AuthMethod::Key { key } => v.key(*key).map_or("key".into(), |k| k.label.clone()),
        _ => "agent".into(),
    };
    let id = EntityId::new();
    v.put_identity(Identity {
        totp: None,
        id,
        slug: String::new(),
        label: format!("{user} ({how})"),
        username: user.into(),
        auth,
    })?;
    rep.identities_added += 1;
    Ok(id)
}

/// A hop naming an imported host resolves to it; anything else is a `[user@]host[:port]`
/// literal, created once as a host in `imported/`.
fn jump_host(
    v: &mut Vault,
    st: &mut St,
    rep: &mut ImportReport,
    folder: &FolderPath,
    hop: &str,
) -> Result<EntityId> {
    if let Some(id) = st.labels.get(hop) {
        return Ok(*id);
    }
    let (user, rest) = hop.rsplit_once('@').unwrap_or(("", hop));
    let (host, port) = match rest.rsplit_once(':') {
        Some((h, p)) if !h.contains(':') || h.ends_with(']') => match p.parse::<u16>() {
            Ok(p) => (h, Some(p)),
            Err(_) => (rest, None),
        },
        _ => (rest, None),
    };
    let user = if user.is_empty() {
        st.user.clone()
    } else {
        user.to_owned()
    };
    let identity = identity_for(v, rep, &user, AuthMethod::Agent)?;
    let h = new_host(hop, host.trim_matches(['[', ']']), port, Some(identity));
    let id = h.id;
    v.put_host(folder, h)?;
    rep.hosts_added += 1;
    st.labels.insert(hop.into(), id);
    Ok(id)
}

/// None = skipped (the reason is already in the report).
fn import_key(
    v: &mut Vault,
    ks: &KeyStore,
    st: &mut St,
    rep: &mut ImportReport,
    raw: &str,
) -> Result<Option<EntityId>> {
    if let Some(c) = st.key_cache.get(raw) {
        return Ok(*c);
    }
    let path = expand(raw);
    let parsed = match load_key(&path) {
        Ok(p) => Some(p),
        Err(why) => {
            rep.skipped.push((raw.to_owned(), why));
            None
        }
    };
    let id = match parsed {
        None => None,
        Some((pk, text, enc)) => {
            if enc {
                rep.notes.push((
                    raw.to_owned(),
                    "key is passphrase-protected; you will be asked for it on connect".into(),
                ));
            }
            let public = pk.public_key();
            let print = fp(public);
            if let Some(id) = st.fps.get(&print) {
                Some(*id)
            } else {
                let (secret, _) =
                    v.put_secret(text, &[ks.device_recipient(), ks.recovery_recipient()])?;
                let label = path
                    .file_name()
                    .map_or(raw.to_owned(), |n| n.to_string_lossy().into_owned());
                let id = EntityId::new();
                v.put_key(SshKey {
                    id,
                    slug: String::new(),
                    label,
                    key_type: public.algorithm().as_str().to_owned(),
                    public_key: public
                        .to_openssh()
                        .map_err(|_| CoreError::Parse("public key encoding".into()))?,
                    comment: pk.comment().to_string(),
                    created: today(),
                    secret,
                    passphrase: None,
                    encrypted: enc,
                })?;
                rep.keys_added += 1;
                st.fps.insert(print, id);
                Some(id)
            }
        }
    };
    st.key_cache.insert(raw.to_owned(), id);
    Ok(id)
}

/// Ok = (key, original text, passphrase-protected OpenSSH key). Err is a reason fit for
/// the report: never key bytes. The text is stored as read; `ssh/auth.rs` decodes it at connect.
fn load_key(path: &Path) -> std::result::Result<(PrivateKey, SecretString, bool), String> {
    let text = read_key_file(path)?;
    let (key, enc) = parse_key_text(text.expose_secret(), None)?;
    Ok((key, text, enc))
}

/// A private key file's text. Refuses symlinks and anything not a regular file; Err is a
/// reason fit for display.
pub(crate) fn read_key_file(path: &Path) -> std::result::Result<SecretString, String> {
    let io = |e: std::io::Error| format!("cannot read: {}", e.kind());
    let m = path.symlink_metadata().map_err(io)?;
    if m.file_type().is_symlink() {
        return Err("symlink refused".into());
    }
    if !m.is_file() {
        return Err("not a regular file".into());
    }
    let bytes = Zeroizing::new(fs::read(path).map_err(io)?);
    let text = std::str::from_utf8(&bytes).map_err(|_| "not a text private key")?;
    Ok(SecretString::from(text.to_owned()))
}

/// Parse private key text. Ok = (key, passphrase-protected). An encrypted OpenSSH key parses
/// without `passphrase` (its public half is readable); an encrypted PEM key needs it. A given
/// passphrase is verified against an encrypted key and ignored for a plain one. Err is a
/// reason fit for display: never key bytes.
pub(crate) fn parse_key_text(
    text: &str,
    passphrase: Option<&str>,
) -> std::result::Result<(PrivateKey, bool), String> {
    const WRONG: &str = "wrong passphrase or unreadable private key";
    if text.contains("-----BEGIN EC PRIVATE KEY-----") {
        return Err("EC key in SEC1 format is not supported; convert it with: ssh-keygen -p -m PKCS8 -f <file>".into());
    }
    if text.contains("-----BEGIN OPENSSH PRIVATE KEY-----") {
        // The public half of an encrypted OpenSSH key is readable without the passphrase.
        let k = PrivateKey::from_openssh(text).map_err(|_| "unreadable OpenSSH private key")?;
        let enc = k.is_encrypted();
        if let (true, Some(p)) = (enc, passphrase) {
            k.decrypt(p).map_err(|_| WRONG)?;
        }
        Ok((k, enc))
    } else if text.contains("ENCRYPTED") {
        let p = passphrase
            .ok_or("encrypted PEM key: import it from the Keychain with its passphrase")?;
        Ok((decode_secret_key(text, Some(p)).map_err(|_| WRONG)?, true))
    } else {
        let k = decode_secret_key(text, None).map_err(|_| "not a supported private key")?;
        Ok((k, false))
    }
}

/// Import every `id_*` private key file in `dir` (normally `~/.ssh`), skipping `.pub` files,
/// symlinks and keys already in the vault (by fingerprint). One commit, none if nothing new.
pub fn import_ssh_dir(dir: &Path, vault: &mut Vault, keys: &KeyStore) -> Result<ImportReport> {
    let mut files: Vec<PathBuf> = match fs::read_dir(dir) {
        Ok(rd) => rd
            .filter_map(|e| e.ok())
            .map(|e| e.path())
            .filter(|p| {
                p.file_name()
                    .is_some_and(|n| n.to_string_lossy().starts_with("id_"))
                    && p.extension().is_none_or(|x| x != "pub")
            })
            .collect(),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => vec![],
        Err(e) => return Err(e.into()),
    };
    files.sort();
    vault.batch(
        |r: &ImportReport| format!("import: ssh keys ({} keys)", r.keys_added),
        |v| {
            let mut report = ImportReport::default();
            let mut st = St {
                labels: HashMap::new(),
                fps: vault_fps(v),
                key_cache: HashMap::new(),
                user: String::new(),
            };
            for f in files {
                import_key(v, keys, &mut st, &mut report, &f.to_string_lossy())?;
            }
            Ok(report)
        },
    )
}

fn vault_fps(v: &Vault) -> HashMap<String, EntityId> {
    v.keys()
        .filter_map(|k| Some((fp(&PublicKey::from_openssh(&k.public_key).ok()?), k.id)))
        .collect()
}

fn tunnel(alias: &str, host: EntityId, kind: TunnelKind, val: &str) -> Option<Tunnel> {
    let t = tokens(val);
    let (bind, bind_port) = split_addr(t.first()?)?;
    let (target_host, target_port) = match kind {
        TunnelKind::Dynamic if t.len() == 1 => (None, None),
        TunnelKind::Dynamic => return None,
        _ if t.len() == 2 => {
            let (h, p) = split_addr(&t[1])?;
            (Some(h?), Some(p))
        }
        _ => return None,
    };
    let bind_addr = bind.unwrap_or_else(|| "127.0.0.1".into());
    let k = format!("{kind:?}").to_lowercase();
    Some(Tunnel {
        id: EntityId::new(),
        slug: String::new(),
        label: format!("{alias} {k} {bind_addr}:{bind_port}"),
        host: Some(host),
        folder: None,
        kind,
        bind_addr,
        bind_port,
        target_host,
        target_port,
        auto_start: false,
    })
}

/// `[host:]port` -> (host, port); brackets around an IPv6 host are dropped.
fn split_addr(s: &str) -> Option<(Option<String>, u16)> {
    match s.rsplit_once(':') {
        Some((h, p)) => Some((Some(h.trim_matches(['[', ']']).to_owned()), p.parse().ok()?)),
        None => Some((None, s.parse().ok()?)),
    }
}

fn lookup(blocks: &[Block], alias: &str) -> Opts {
    let mut o = Opts::default();
    for b in blocks
        .iter()
        .filter(|b| b.pats.as_ref().is_some_and(|p| matches(p, alias)))
    {
        for (k, val) in &b.opts {
            let word = tokens(val).into_iter().next();
            if k == "identityfile" {
                o.multi.entry(k.clone()).or_default().extend(word);
            } else if MULTI.contains(&k.as_str()) {
                o.multi.entry(k.clone()).or_default().push(val.clone());
            } else if let Some(w) = word {
                o.first.entry(k.clone()).or_insert(w);
            }
        }
    }
    o
}

/// Some positive pattern matches and no `!` pattern does.
fn matches(pats: &[String], alias: &str) -> bool {
    let neg = pats.iter().filter_map(|p| p.strip_prefix('!'));
    pats.iter().any(|p| glob(p, alias)) && !neg.into_iter().any(|p| glob(p, alias))
}

/// `*` and `?`, case-insensitive.
fn glob(pat: &str, text: &str) -> bool {
    fn go(p: &[char], t: &[char]) -> bool {
        match p.split_first() {
            None => t.is_empty(),
            Some(('*', rest)) => (0..=t.len()).any(|i| go(rest, &t[i..])),
            Some((c, rest)) => t
                .first()
                .is_some_and(|x| (*c == '?' || c == x) && go(rest, &t[1..])),
        }
    }
    let l = |s: &str| s.to_lowercase().chars().collect::<Vec<_>>();
    go(&l(pat), &l(text))
}

fn blocks(lines: Vec<(String, String)>, skipped: &mut Vec<(String, String)>) -> Vec<Block> {
    // Options before the first Host line apply to every host.
    let mut out = vec![Block {
        pats: Some(vec!["*".into()]),
        opts: vec![],
    }];
    for (k, val) in lines {
        match k.as_str() {
            "host" => out.push(Block {
                pats: Some(tokens(&val)),
                opts: vec![],
            }),
            "match" => {
                skipped.push((
                    format!("Match {val}"),
                    "Match blocks are not supported".into(),
                ));
                out.push(Block {
                    pats: None,
                    opts: vec![],
                });
            }
            #[expect(
                clippy::expect_used,
                reason = "`out` starts with the global block and only grows"
            )]
            _ => out.last_mut().expect("seeded").opts.push((k, val)),
        }
    }
    out
}

/// Flatten `path` and its includes into (lowercase keyword, value) pairs in file order.
fn read_lines(
    path: &Path,
    depth: usize,
    out: &mut Vec<(String, String)>,
    skipped: &mut Vec<(String, String)>,
    required: bool,
) -> Result<()> {
    let text = match fs::read_to_string(path) {
        Ok(t) => t,
        Err(e) if !required => {
            skipped.push((
                path.display().to_string(),
                format!("include unreadable: {}", e.kind()),
            ));
            return Ok(());
        }
        Err(e) => return Err(e.into()),
    };
    for line in text.lines() {
        let Some((k, val)) = split_kv(line) else {
            continue;
        };
        if k != "include" {
            out.push((k, val));
        } else if depth >= MAX_INCLUDE_DEPTH {
            skipped.push((
                format!("Include {val}"),
                "include depth limit (8) exceeded".into(),
            ));
        } else {
            for pat in tokens(&val) {
                for f in include_files(&pat) {
                    read_lines(&f, depth + 1, out, skipped, false)?;
                }
            }
        }
    }
    Ok(())
}

/// A `*`/`?` in the last component expands against that directory (sorted); anything else
/// is taken literally, and a missing file is reported by `read_lines`.
fn include_files(pat: &str) -> Vec<PathBuf> {
    let p = expand(pat);
    let name = p
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();
    if !name.contains(['*', '?']) {
        return vec![p];
    }
    let mut v: Vec<PathBuf> = fs::read_dir(p.parent().unwrap_or(Path::new(".")))
        .into_iter()
        .flatten()
        .flatten()
        .filter(|e| glob(&name, &e.file_name().to_string_lossy()))
        .map(|e| e.path())
        .collect();
    v.sort();
    v
}

/// `~/` -> home; other relative paths are taken relative to `~/.ssh`.
fn expand(raw: &str) -> PathBuf {
    let home = dirs::home_dir().unwrap_or_default();
    if let Some(rest) = raw.strip_prefix("~/") {
        home.join(rest)
    } else if raw == "~" {
        home
    } else if Path::new(raw).is_absolute() {
        raw.into()
    } else {
        home.join(".ssh").join(raw)
    }
}

/// `Key value` or `Key=value`; keyword lowercased; None for blanks and comments.
fn split_kv(line: &str) -> Option<(String, String)> {
    let line = line.trim();
    if line.is_empty() || line.starts_with('#') {
        return None;
    }
    let i = line
        .find(|c: char| c.is_whitespace() || c == '=')
        .unwrap_or(line.len());
    let val = line[i..].trim_start().trim_start_matches('=').trim();
    Some((line[..i].to_lowercase(), val.to_owned()))
}

/// Whitespace-separated words; double quotes group.
fn tokens(s: &str) -> Vec<String> {
    let (mut out, mut cur, mut quoted, mut any) = (vec![], String::new(), false, false);
    for c in s.chars() {
        match c {
            '"' => {
                quoted = !quoted;
                any = true;
            }
            c if c.is_whitespace() && !quoted => {
                if any {
                    out.push(std::mem::take(&mut cur));
                    any = false;
                }
            }
            c => {
                cur.push(c);
                any = true;
            }
        }
    }
    if any {
        out.push(cur);
    }
    out
}

/// UTC YYYY-MM-DD (days-to-civil).
pub(crate) fn today() -> String {
    let secs = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs());
    let z = (secs / 86400) as i64 + 719468;
    let era = z.div_euclid(146097);
    let doe = z.rem_euclid(146097);
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = yoe + era * 400 + i64::from(m <= 2);
    format!("{y:04}-{m:02}-{d:02}")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::crypto::KeyStore;
    use crate::model::{AuthMethod, TunnelKind};
    use secrecy::ExposeSecret;
    use std::fs;

    const KEY: &str = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../tests/fixtures/sshd/keys/id_ed25519"
    );

    struct Env {
        dir: tempfile::TempDir,
        vault: Vault,
        ks: KeyStore,
    }

    fn env() -> Env {
        let dir = tempfile::tempdir().unwrap();
        let vault = Vault::create(&dir.path().join("vault"), "t", None).unwrap();
        let (ks, _) = KeyStore::create_with_work_factor(
            &dir.path().join("dev"),
            &SecretString::from("pw".to_owned()),
            "test",
            4,
        )
        .unwrap();
        fs::copy(KEY, dir.path().join("id_a")).unwrap();
        Env { dir, vault, ks }
    }

    impl Env {
        /// Write `body` (with `{d}` replaced by the temp dir) as `config` and import it.
        fn run(&mut self, body: &str) -> ImportReport {
            let cfg = self.write("config", body);
            import_ssh_config(&cfg, &mut self.vault, &self.ks).unwrap()
        }
        fn write(&self, name: &str, body: &str) -> PathBuf {
            let p = self.dir.path().join(name);
            fs::write(&p, body.replace("{d}", self.dir.path().to_str().unwrap())).unwrap();
            p
        }
        fn host(&self, label: &str) -> Host {
            self.vault
                .hosts()
                .map(|(_, h)| h)
                .find(|h| h.label == label)
                .unwrap_or_else(|| panic!("no host {label}"))
                .clone()
        }
        fn commits(&self) -> usize {
            let s = crate::store::GitStore::open(&self.dir.path().join("vault")).unwrap();
            let head = crate::store::VaultStore::head(&s).unwrap().unwrap();
            crate::store::VaultStore::range(&s, None, &head)
                .unwrap()
                .len()
        }
    }

    #[test]
    fn imports_basic_host() {
        let mut e = env();
        let r = e.run("Host web\n  HostName web.example.com\n  User deploy\n  Port=2222\n  IdentityFile {d}/id_a\n");
        assert_eq!((r.hosts_added, r.identities_added), (1, 1));
        let h = e.host("web");
        assert_eq!(h.hostname, "web.example.com");
        assert_eq!(h.port, Some(2222));
        let id = e.vault.identity(h.identity.unwrap()).unwrap();
        assert_eq!(id.username, "deploy");
        let AuthMethod::Key { key } = id.auth else {
            panic!()
        };
        let k = e.vault.key(key).unwrap();
        assert_eq!(k.key_type, "ssh-ed25519");
        assert!(k.passphrase.is_none());
        let pem = e.vault.get_secret(k.secret, &e.ks).unwrap();
        assert!(pem.expose_secret().contains("OPENSSH PRIVATE KEY"));
        let f = FolderPath::new(vec!["imported".into()]).unwrap();
        assert!(e.vault.hosts().all(|(fo, _)| *fo == f));
    }

    #[test]
    fn hostname_defaults_to_alias_and_agent_identity() {
        let mut e = env();
        e.run("host Bare\n user bob\n");
        let h = e.host("Bare");
        assert_eq!(h.hostname, "Bare");
        let id = e.vault.identity(h.identity.unwrap()).unwrap();
        assert_eq!(
            (id.username.as_str(), &id.auth),
            ("bob", &AuthMethod::Agent)
        );
    }

    #[test]
    fn proxyjump_alias_resolved() {
        let mut e = env();
        e.run("Host app\n ProxyJump bastion\nHost bastion\n HostName b.example.com\n");
        let (a, b) = (e.host("app"), e.host("bastion"));
        assert_eq!(a.jump, Some(vec![b.id]));
    }

    #[test]
    fn proxyjump_literal_creates_host() {
        let mut e = env();
        let r = e.run(
            "Host app\n ProxyJump ops@jump.example.com:2200,none2\nHost solo\n ProxyJump none\n",
        );
        let j = e.host("ops@jump.example.com:2200");
        assert_eq!(
            (j.hostname.as_str(), j.port),
            ("jump.example.com", Some(2200))
        );
        assert_eq!(
            e.vault.identity(j.identity.unwrap()).unwrap().username,
            "ops"
        );
        assert_eq!(e.host("app").jump.unwrap()[0], j.id);
        assert_eq!(e.host("solo").jump, None);
        assert_eq!(r.hosts_added, 4); // app, solo, literal jump, literal "none2"
    }

    #[test]
    fn wildcard_defaults_applied() {
        let mut e = env();
        let r = e.run("Host web\n  HostName w\n  Port 22\nHost db-*\n  User dbadmin\nHost *\n  User root\n  Port 9\nHost db-1\nHost !web *\n  ProxyJump x\n");
        assert_eq!(r.hosts_added, 3); // web, db-1, and the literal jump host `x`; patterns are not hosts
        assert_eq!(e.host("web").port, Some(22)); // first value wins
        let u = |h: &Host| {
            e.vault
                .identity(h.identity.unwrap())
                .unwrap()
                .username
                .clone()
        };
        assert_eq!(u(&e.host("web")), "root");
        assert_eq!(u(&e.host("db-1")), "dbadmin");
        assert_eq!(e.host("db-1").port, Some(9));
        assert_eq!(e.host("web").jump, None); // `!web` excludes it
        assert!(e.host("db-1").jump.is_some());
    }

    #[test]
    fn include_followed() {
        let mut e = env();
        e.write("extra_1.conf", "Host inc1\n HostName i1\n");
        e.write("extra_2.conf", "Host inc2\n HostName i2\n");
        e.write("extra_3.txt", "Host nope\n");
        let r = e.run("Include {d}/extra_*.conf\nHost top\n");
        assert_eq!(r.hosts_added, 3);
        assert_eq!(e.host("inc2").hostname, "i2");
    }

    #[test]
    fn include_loop_bounded() {
        let mut e = env();
        let r = e.run("Include {d}/config\nHost loop\n");
        assert_eq!(r.hosts_added, 1);
        assert!(r.skipped.iter().any(|(_, why)| why.contains("depth")));
    }

    #[test]
    fn missing_identity_file_skipped_with_reason() {
        let mut e = env();
        let r = e.run("Host h\n IdentityFile {d}/nope\n");
        assert_eq!(r.hosts_added, 1);
        assert_eq!(r.skipped.len(), 1);
        assert!(r.skipped[0].0.ends_with("nope"));
        let id = e.vault.identity(e.host("h").identity.unwrap()).unwrap();
        assert_eq!(id.auth, AuthMethod::Agent);
        assert_eq!(e.vault.keys().count(), 0);
    }

    #[test]
    fn match_block_skipped() {
        let mut e = env();
        let r = e.run("Host a\n User x\nMatch host a\n User y\n Port 1\n");
        assert!(r.skipped.iter().any(|(k, _)| k.starts_with("Match")));
        assert_eq!(e.host("a").port, None);
    }

    #[test]
    fn rerun_does_not_duplicate() {
        let mut e = env();
        let cfg = "Host a\n IdentityFile {d}/id_a\n LocalForward 8080 db:5432\n";
        e.run(cfg);
        let r = e.run(cfg);
        assert_eq!(r.hosts_added, 0);
        assert!(r.skipped.contains(&("a".into(), "already imported".into())));
        assert_eq!(e.vault.hosts().count(), 1);
        assert_eq!(e.vault.tunnels().count(), 1);
        assert_eq!(e.vault.keys().count(), 1);
    }

    #[test]
    fn key_deduped_by_fingerprint() {
        let mut e = env();
        fs::copy(KEY, e.dir.path().join("id_b")).unwrap();
        let r = e.run("Host a\n IdentityFile {d}/id_a\nHost b\n User u2\n IdentityFile {d}/id_b\n");
        assert_eq!(e.vault.keys().count(), 1);
        assert_eq!(r.identities_added, 2); // same key, different usernames
        assert_ne!(e.host("a").identity, e.host("b").identity);
    }

    #[test]
    fn forwards_become_tunnels() {
        let mut e = env();
        e.run("Host a\n LocalForward 127.0.0.1:8080 db.internal:5432\n RemoteForward 9000 localhost:80\n DynamicForward 1080\n LocalForward bad\n");
        let t: Vec<_> = e.vault.tunnels().cloned().collect();
        assert_eq!(t.len(), 3);
        let l = t.iter().find(|t| t.kind == TunnelKind::Local).unwrap();
        assert_eq!((l.bind_addr.as_str(), l.bind_port), ("127.0.0.1", 8080));
        assert_eq!(
            (l.target_host.as_deref(), l.target_port),
            (Some("db.internal"), Some(5432))
        );
        assert!(t
            .iter()
            .all(|t| !t.auto_start && t.host == Some(e.host("a").id)));
        assert!(t
            .iter()
            .any(|t| t.kind == TunnelKind::Dynamic && t.bind_port == 1080));
    }

    #[test]
    fn single_commit() {
        let mut e = env();
        let before = e.commits();
        let r = e.run("Host a\n IdentityFile {d}/id_a\n ProxyJump u@j\nHost b\n");
        assert_eq!(e.commits(), before + 1);
        let s = crate::store::GitStore::open(&e.dir.path().join("vault")).unwrap();
        let msg = crate::store::VaultStore::message(
            &s,
            &crate::store::VaultStore::head(&s).unwrap().unwrap(),
        )
        .unwrap();
        assert_eq!(msg, format!("import: ssh_config ({} hosts)", r.hosts_added));
        assert_eq!(r.hosts_added, 3);
    }

    #[test]
    fn batch_makes_single_commit() {
        let mut e = env();
        let before = e.commits();
        let n = e
            .vault
            .batch(
                |n: &usize| format!("two ({n})"),
                |v| {
                    let f = FolderPath::root();
                    for l in ["x", "y"] {
                        v.put_host(&f, new_host(l, l, None, None))?;
                    }
                    Ok(2)
                },
            )
            .unwrap();
        assert_eq!((n, e.commits()), (2, before + 1));
        // An error commits nothing.
        let r: Result<()> = e.vault.batch(
            |_| "never".into(),
            |v| {
                v.put_host(&FolderPath::root(), new_host("z", "z", None, None))?;
                Err(CoreError::Conflict("boom".into()))
            },
        );
        assert!(r.is_err());
        assert_eq!(e.commits(), before + 1);
    }

    const FIX: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/../../tests/fixtures/");

    #[test]
    fn pem_keys_imported() {
        for name in ["rsa_pkcs1", "rsa_pkcs8"] {
            let mut e = env();
            let src = format!("{FIX}import/{name}");
            fs::copy(&src, e.dir.path().join("k")).unwrap();
            let r = e.run("Host a\n IdentityFile {d}/k\n");
            assert!(r.skipped.is_empty(), "{name}: {:?}", r.skipped);
            let k = e.vault.keys().next().unwrap().clone();
            assert_eq!(k.key_type, "ssh-rsa");
            let back = e.vault.get_secret(k.secret, &e.ks).unwrap();
            assert_eq!(back.expose_secret(), &fs::read_to_string(&src).unwrap());
            russh::keys::decode_secret_key(back.expose_secret(), None).unwrap();
        }
    }

    #[test]
    fn encrypted_pem_skipped_with_reason() {
        let mut e = env();
        fs::copy(format!("{FIX}import/rsa_pkcs1_enc"), e.dir.path().join("k")).unwrap();
        let r = e.run("Host a\n IdentityFile {d}/k\n");
        assert_eq!(r.hosts_added, 1);
        assert!(
            r.skipped[0].1.contains("encrypted PEM key"),
            "{:?}",
            r.skipped
        );
        assert_eq!(e.vault.keys().count(), 0);
    }

    #[test]
    fn encrypted_openssh_key_noted() {
        let mut e = env();
        fs::copy(format!("{KEY}_enc"), e.dir.path().join("k")).unwrap();
        let r = e.run("Host a\n IdentityFile {d}/k\n");
        assert_eq!(e.vault.keys().count(), 1);
        assert!(
            r.notes[0].1.contains("passphrase-protected"),
            "{:?}",
            r.notes
        );
        assert!(r.skipped.is_empty());
    }

    #[test]
    fn quoted_values_unquoted() {
        let mut e = env();
        fs::copy(KEY, e.dir.path().join("my key")).unwrap();
        let r = e.run("Host a\n HostName \"x.example\"\n User \"bob\"\n Port \"22\"\n IdentityFile \"{d}/my key\"\n");
        assert!(r.skipped.is_empty(), "{:?}", r.skipped);
        let h = e.host("a");
        assert_eq!((h.hostname.as_str(), h.port), ("x.example", Some(22)));
        assert_eq!(
            e.vault.identity(h.identity.unwrap()).unwrap().username,
            "bob"
        );
        assert_eq!(e.vault.keys().count(), 1);
    }

    #[test]
    fn batch_recovers_after_error_panic_and_nests() {
        let mut e = env();
        let f = FolderPath::root();
        let n0 = e.commits();
        let _: Result<()> = e
            .vault
            .batch(|_| "x".into(), |_| Err(CoreError::Conflict("x".into())));
        e.vault
            .put_host(&f, new_host("p", "p", None, None))
            .unwrap();
        assert_eq!(e.commits(), n0 + 1);
        let boom = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let _ = e
                .vault
                .batch(|_: &()| "x".into(), |_| -> Result<()> { panic!("boom") });
        }));
        assert!(boom.is_err());
        e.vault
            .put_host(&f, new_host("q", "q", None, None))
            .unwrap();
        assert_eq!(e.commits(), n0 + 2);
        e.vault
            .batch(
                |_: &()| "outer".into(),
                |v| {
                    v.put_host(&f, new_host("r", "r", None, None))?;
                    v.batch(
                        |_: &()| "inner".into(),
                        |v| v.put_host(&f, new_host("s", "s", None, None)).map(|_| ()),
                    )
                },
            )
            .unwrap();
        assert_eq!(e.commits(), n0 + 3);
    }

    #[test]
    fn glob_and_tokens() {
        assert!(glob("db-*", "db-1") && glob("a?c", "abc") && !glob("a?c", "ac") && glob("*", ""));
        assert_eq!(tokens(r#"a "b c" d"#), ["a", "b c", "d"]);
        assert_eq!(split_kv("Port=22"), Some(("port".into(), "22".into())));
        assert_eq!(
            split_kv("  HostName   x # c"),
            Some(("hostname".into(), "x # c".into()))
        );
        assert_eq!(split_kv("# hi"), None);
    }
}
