//! Export hosts as an OpenSSH `ssh_config` that `import::ssh_config` reads back.
//!
//! Each host is written with its resolved settings (folder inheritance applied) and tunnels.
//! Private keys and passwords are never written: a key identity becomes an `IdentityFile`
//! line for the user to fill in. Block names are unique (ruling P48): the slug, or
//! `<folder>-<slug>` when hosts in different folders share one.
//! Each block carries its host's DIRECT jumps, and OpenSSH follows each hop's own `ProxyJump`
//! recursively. shortcut: for a multi-entry list `[j1, j2]` where j2 has jumps of its own,
//! OpenSSH's command-line `-J` override skips j2's; upgrade by flattening such chains.

use std::collections::{HashMap, HashSet};
use std::fmt::Write;

use serde::Serialize;

use crate::model::*;
use crate::vault::paths::slugify;
use crate::vault::Vault;
use crate::Result;

/// A skipped host or a warning, with enough to tell same-named hosts apart.
#[derive(Debug, Clone, Serialize)]
pub struct ExportNote {
    /// The `Host` block name (or the slug, for a skipped host).
    pub name: String,
    pub label: String,
    pub folder: Vec<String>,
    pub message: String,
}

/// What `export_ssh_config` produced.
#[derive(Debug, Clone, Default, Serialize)]
pub struct ExportReport {
    /// The file text.
    pub text: String,
    /// Hosts written, including jump hosts added to the selection.
    pub written: usize,
    /// Left out of the file.
    pub skipped: Vec<ExportNote>,
    /// Written, but the user should know.
    pub warnings: Vec<ExportNote>,
}

struct Block {
    id: EntityId,
    slug: String,
    label: String,
    folder: Vec<String>,
    jump: Vec<EntityId>,
    hostname: String,
    port: Option<u16>,
    user: Option<String>,
    key_slug: Option<String>,
    agent_forward: bool,
    proxy: Option<String>,
    forwards: Vec<String>,
    warnings: Vec<String>,
}

/// Writes the hosts `ids` (then any jump hosts they need) as `ssh_config` text.
///
/// A host with a control character or double quote in a value, or whose jump host was left
/// out, is skipped with a reason; an unknown id is skipped too. Never errors on one host.
pub fn export_ssh_config(vault: &Vault, ids: &[EntityId]) -> Result<ExportReport> {
    let mut rep = ExportReport::default();
    let mut queue: Vec<EntityId> = vec![];
    for id in ids {
        if !queue.contains(id) {
            queue.push(*id);
        }
    }
    let mut blocks: Vec<Block> = vec![];
    let mut i = 0;
    while i < queue.len() {
        let id = queue[i];
        i += 1;
        match block(vault, id) {
            Ok(b) => {
                for j in &b.jump {
                    if !queue.contains(j) {
                        queue.push(*j);
                    }
                }
                blocks.push(b);
            }
            Err(n) => rep.skipped.push(n),
        }
    }
    // A host whose jump host was dropped would point at nothing; drop it too, until stable.
    loop {
        let live: HashSet<EntityId> = blocks.iter().map(|b| b.id).collect();
        let Some(p) = blocks
            .iter()
            .position(|b| b.jump.iter().any(|j| !live.contains(j)))
        else {
            break;
        };
        let b = blocks.remove(p);
        rep.skipped.push(note(
            &b,
            b.slug.clone(),
            "a jump host could not be exported",
        ));
    }
    let names = names(&blocks);
    let mut out =
        String::from("# Exported by Hopkeel. Private keys and passwords are never written.\n");
    for b in &blocks {
        out.push('\n');
        render(&mut out, b, &names);
        let n = &names[&b.id];
        rep.warnings
            .extend(b.warnings.iter().map(|w| note(b, n.clone(), w)));
    }
    rep.written = blocks.len();
    rep.text = out;
    Ok(rep)
}

fn note(b: &Block, name: String, message: &str) -> ExportNote {
    ExportNote {
        name,
        label: b.label.clone(),
        folder: b.folder.clone(),
        message: message.into(),
    }
}

/// Unique block names (P48): the slug when unique; else `<folder>-<slug>` (`root-` for the top
/// folder), with `-2`, `-3`, ... if that still clashes, in folder path then id order.
fn names(blocks: &[Block]) -> HashMap<EntityId, String> {
    let mut count: HashMap<&str, usize> = HashMap::new();
    for b in blocks {
        *count.entry(&b.slug).or_default() += 1;
    }
    let mut out = HashMap::new();
    let mut used: HashSet<String> = HashSet::new();
    let mut dup: Vec<&Block> = vec![];
    for b in blocks {
        if count[b.slug.as_str()] == 1 {
            used.insert(b.slug.clone());
            out.insert(b.id, b.slug.clone());
        } else {
            dup.push(b);
        }
    }
    dup.sort_by_key(|b| (b.folder.clone(), b.id.to_string()));
    for b in dup {
        // Folder names allow almost anything; only the slug alphabet is safe in a Host pattern or ProxyJump list.
        let dir: Vec<String> = b
            .folder
            .iter()
            .map(|s| {
                if s.chars().any(|c| c.is_ascii_alphanumeric()) {
                    slugify(s)
                } else {
                    "f".into()
                }
            })
            .collect();
        let base = if dir.is_empty() {
            format!("root-{}", b.slug)
        } else {
            format!("{}-{}", dir.join("-"), b.slug)
        };
        let mut name = base.clone();
        let mut n = 2;
        while used.contains(&name) {
            name = format!("{base}-{n}");
            n += 1;
        }
        used.insert(name.clone());
        out.insert(b.id, name);
    }
    out
}

/// A value is unsafe to write when a newline or other control character (or a quote) could end
/// the line or the quoting; ssh reads `'` and `\` as quoting too.
fn bad(s: &str) -> bool {
    s.chars()
        .any(|c| c.is_control() || matches!(c, '"' | '\'' | '\\'))
}

/// Quoted when a space or `#` would otherwise split or end the value.
fn q(s: &str) -> String {
    if s.contains([' ', '#']) {
        format!("\"{s}\"")
    } else {
        s.to_owned()
    }
}

fn addr(h: &str) -> String {
    if h.contains(':') {
        format!("[{h}]")
    } else {
        h.to_owned()
    }
}

fn block(v: &Vault, id: EntityId) -> std::result::Result<Block, ExportNote> {
    let (slug, label) = v.host(id).map_or_else(
        || (format!("{id:?}"), String::new()),
        |h| (h.slug.clone(), h.label.clone()),
    );
    let folder: Vec<String> = v
        .hosts()
        .find(|(_, h)| h.id == id)
        .map(|(f, _)| f.segments().to_vec())
        .unwrap_or_default();
    let skip = |why: &str| ExportNote {
        name: slug.clone(),
        label: label.clone(),
        folder: folder.clone(),
        message: why.into(),
    };
    let r = v.resolve_host(id).map_err(|e| skip(&e.to_string()))?;
    let h = &r.host;
    let jump_slugs: Vec<&str> = r
        .jump
        .iter()
        .map(|j| v.host(*j).map(|x| x.slug.as_str()))
        .collect::<Option<_>>()
        .ok_or_else(|| skip("a jump host no longer exists"))?;
    let user = h
        .username
        .clone()
        .or_else(|| r.identity.as_ref().map(|i| i.username.clone()));
    let mut warnings = vec![];
    let key_slug = match r.identity.as_ref().map(|i| &i.auth) {
        Some(AuthMethod::Key { key }) => {
            let k = v.key(*key).map(|k| k.slug.clone());
            if k.is_none() {
                warnings.push("identity key is missing; IdentityFile omitted".to_owned());
            }
            k
        }
        _ => None,
    };
    // Variables are not exported; sealed ones are named so nobody expects them in the file (P94).
    let sealed: Vec<&str> = r
        .env
        .iter()
        .filter(|(_, v)| v.sealed_id().is_some())
        .map(|(k, _)| k.as_str())
        .collect();
    if !sealed.is_empty() {
        warnings.push(format!(
            "Sealed variables not exported: {}",
            sealed.join(", ")
        ));
    }
    let tunnels = v.tunnels_for_host(id);
    let mut fields: Vec<&str> = vec![&h.slug, &h.hostname];
    fields.extend(user.as_deref());
    fields.extend(key_slug.as_deref());
    fields.extend(jump_slugs.iter().copied());
    if let Some(p) = &r.proxy {
        fields.push(&p.host);
    }
    for (t, _) in &tunnels {
        fields.push(&t.bind_addr);
        fields.extend(t.target_host.as_deref());
    }
    if fields.iter().any(|f| bad(f)) {
        return Err(skip(
            "a value has a control character, a quote or a backslash",
        ));
    }
    let proxy = r.proxy.as_ref().map(|p| {
        let kind = match p.kind {
            ProxyKind::Socks5 => "socks5",
            ProxyKind::Http => "http",
        };
        let w = format!("Proxy not exported: {kind} {}:{}", p.host, p.port);
        warnings.push(w.clone());
        w
    });
    let forwards = tunnels
        .iter()
        .filter_map(|(tn, _)| {
            let bind = q(&format!("{}:{}", addr(&tn.bind_addr), tn.bind_port));
            match (tn.kind, &tn.target_host, tn.target_port) {
                (TunnelKind::Dynamic, ..) => Some(format!("DynamicForward {bind}")),
                (kind, Some(th), Some(tp)) => {
                    let key = if kind == TunnelKind::Local {
                        "LocalForward"
                    } else {
                        "RemoteForward"
                    };
                    Some(format!("{key} {bind} {}", q(&format!("{}:{tp}", addr(th)))))
                }
                _ => None,
            }
        })
        .collect();
    Ok(Block {
        id,
        slug: h.slug.clone(),
        label: h.label.clone(),
        folder,
        jump: r.jump,
        hostname: h.hostname.clone(),
        port: h.port,
        user,
        key_slug,
        agent_forward: r.agent_forward,
        proxy,
        forwards,
        warnings,
    })
}

fn render(t: &mut String, b: &Block, names: &HashMap<EntityId, String>) {
    // `write!` to a String cannot fail.
    let _ = writeln!(t, "Host {}", q(&names[&b.id]));
    // ssh expands `%` tokens in HostName; `%%` is a literal percent.
    let _ = writeln!(t, "    HostName {}", q(&b.hostname.replace('%', "%%")));
    if let Some(p) = b.port {
        let _ = writeln!(t, "    Port {p}");
    }
    if let Some(u) = &b.user {
        let _ = writeln!(t, "    User {}", q(u));
    }
    if let Some(k) = &b.key_slug {
        let _ = writeln!(t, "    # Save the private key for this host as ~/.ssh/{k}");
        let _ = writeln!(t, "    IdentityFile ~/.ssh/{}", q(k));
    }
    if !b.jump.is_empty() {
        let j: Vec<String> = b.jump.iter().map(|j| q(&names[j])).collect();
        let _ = writeln!(t, "    ProxyJump {}", j.join(","));
    }
    if b.agent_forward {
        let _ = writeln!(t, "    ForwardAgent yes");
    }
    if let Some(w) = &b.proxy {
        let _ = writeln!(t, "    # {w}");
    }
    for f in &b.forwards {
        let _ = writeln!(t, "    {f}");
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::crypto::KeyStore;
    use crate::import::ssh_config::import_ssh_config;
    use secrecy::SecretString;

    struct Env {
        dir: tempfile::TempDir,
        v: Vault,
    }

    fn env() -> Env {
        let dir = tempfile::tempdir().unwrap();
        let v = Vault::create(&dir.path().join("vault"), "t", None).unwrap();
        Env { dir, v }
    }

    fn host(label: &str, hostname: &str) -> Host {
        Host {
            id: EntityId::new(),
            slug: String::new(),
            label: label.into(),
            hostname: hostname.into(),
            port: None,
            username: None,
            identity: None,
            no_identity: false,
            jump: None,
            env: Default::default(),
            startup_snippet: None,
            tags: vec![],
            terminal: None,
            totp: None,
            detect_os: None,
            agent_forward: None,
            proxy: None,
            no_proxy: false,
            no_startup_snippet: false,
        }
    }

    impl Env {
        fn add(&mut self, f: &[&str], h: Host) -> EntityId {
            let id = h.id;
            let f = FolderPath::new(f.iter().map(|s| (*s).to_owned()).collect()).unwrap();
            self.v.put_host(&f, h).unwrap();
            id
        }
        /// A folder name an old vault may hold but a new folder may not take (`*`, `"`): written
        /// under another name, renamed on disk, then reloaded.
        #[cfg(unix)]
        fn add_old(&mut self, f: &str, h: Host) -> EntityId {
            let id = self.add(&["old"], h);
            let root = self.dir.path().join("vault");
            std::fs::rename(root.join("hosts/old"), root.join("hosts").join(f)).unwrap();
            self.v = Vault::open(&root, None).unwrap();
            id
        }
        fn slug(&self, id: EntityId) -> String {
            self.v.host(id).unwrap().slug.clone()
        }
    }

    #[test]
    fn export_then_import_round_trips_hosts_and_jumps() {
        let mut e = env();
        let bastion = e.add(&[], host("bastion", "b.example.com"));
        let mut h = host("db", "10.0.0.5");
        h.port = Some(2222);
        h.username = Some("alice".into());
        h.jump = Some(vec![bastion]);
        let db = e.add(&[], h);
        e.v.put_tunnel(Tunnel {
            id: EntityId::new(),
            slug: String::new(),
            label: "pg".into(),
            host: Some(db),
            folder: None,
            kind: TunnelKind::Local,
            bind_addr: "127.0.0.1".into(),
            bind_port: 5433,
            target_host: Some("localhost".into()),
            target_port: Some(5432),
            auto_start: false,
        })
        .unwrap();
        let rep = export_ssh_config(&e.v, &[db]).unwrap();
        assert_eq!(rep.written, 2);

        let mut other = env();
        let cfg = other.dir.path().join("config");
        std::fs::write(&cfg, &rep.text).unwrap();
        let (ks, _) = KeyStore::create_with_work_factor(
            &other.dir.path().join("dev"),
            &SecretString::from("pw".to_owned()),
            "test",
            4,
        )
        .unwrap();
        import_ssh_config(&cfg, &mut other.v, &ks).unwrap();
        let get = |l: &str| {
            other
                .v
                .hosts()
                .map(|(_, h)| h)
                .find(|h| h.label == l)
                .unwrap()
                .clone()
        };
        let (b, d) = (get("bastion"), get("db"));
        assert_eq!((d.hostname.as_str(), d.port), ("10.0.0.5", Some(2222)));
        assert_eq!(d.jump, Some(vec![b.id]));
        let ts = other.v.tunnels_for_host(d.id);
        assert_eq!(ts.len(), 1);
        assert_eq!(ts[0].0.bind_port, 5433);
        assert_eq!(ts[0].0.target_port, Some(5432));
        let user = other
            .v
            .resolve_host(d.id)
            .unwrap()
            .identity
            .unwrap()
            .username;
        assert_eq!(user, "alice");
    }

    #[test]
    fn jump_hosts_outside_set_are_included() {
        let mut e = env();
        let j2 = e.add(&[], host("j2", "j2.example.com"));
        let mut hj = host("j1", "j1.example.com");
        hj.jump = Some(vec![j2]);
        let j1 = e.add(&[], hj);
        let mut h = host("target", "t.example.com");
        h.jump = Some(vec![j1]);
        let t = e.add(&[], h);
        let rep = export_ssh_config(&e.v, &[t]).unwrap();
        assert_eq!(rep.written, 3, "{}", rep.text);
        assert!(rep.text.contains("Host j1\n"));
        assert!(rep.text.contains("Host j2\n"));
        assert!(rep.text.contains("ProxyJump j1\n"));
        let blk = |n: &str| {
            let at = rep.text.find(&format!("Host {n}\n")).unwrap();
            rep.text[at..].split("\n\n").next().unwrap().to_owned()
        };
        assert!(blk("j1").contains("ProxyJump j2"));
        assert!(!blk("target").contains("j2"));
    }

    #[test]
    fn same_slug_in_two_folders_gets_unique_names_and_the_right_jump() {
        let mut e = env();
        let prod = e.add(&["prod"], host("web", "prod.example.com"));
        let staging = e.add(&["staging"], host("web", "staging.example.com"));
        let root = e.add(&[], host("web", "root.example.com"));
        let mut h = host("app", "app.example.com");
        h.jump = Some(vec![staging]);
        let app = e.add(&[], h);
        let rep = export_ssh_config(&e.v, &[app, prod, root]).unwrap();
        assert_eq!(rep.written, 4, "{}", rep.text);
        for n in ["prod-web", "staging-web", "root-web"] {
            assert_eq!(
                rep.text.matches(&format!("Host {n}\n")).count(),
                1,
                "{}",
                rep.text
            );
        }
        assert!(!rep.text.contains("Host web\n"));
        assert!(rep.text.contains("ProxyJump staging-web\n"));

        let mut other = env();
        let cfg = other.dir.path().join("config");
        std::fs::write(&cfg, &rep.text).unwrap();
        let (ks, _) = KeyStore::create_with_work_factor(
            &other.dir.path().join("dev"),
            &SecretString::from("pw".to_owned()),
            "test",
            4,
        )
        .unwrap();
        import_ssh_config(&cfg, &mut other.v, &ks).unwrap();
        let get = |l: &str| {
            other
                .v
                .hosts()
                .map(|(_, h)| h)
                .find(|h| h.label == l)
                .unwrap()
                .clone()
        };
        let (a, s) = (get("app"), get("staging-web"));
        assert_eq!(s.hostname, "staging.example.com");
        assert_eq!(a.jump, Some(vec![s.id]));
    }

    // The old folder names (`*`, `"`) cannot be created on a Windows filesystem.
    #[cfg(unix)]
    #[test]
    fn folder_names_are_slugified_and_validated_only_when_used() {
        let mut e = env();
        let mut ids = vec![];
        for (i, f) in ["Prod *", "a,b", "!x", "***"].iter().enumerate() {
            ids.push(e.add_old(f, host("web", &format!("h{i}.example.com"))));
        }
        let mut h = host("app", "app.example.com");
        h.jump = Some(vec![ids[1], ids[2]]);
        ids.push(e.add(&[], h));
        let rep = export_ssh_config(&e.v, &ids).unwrap();
        for n in ["prod-web", "a-b-web", "x-web", "f-web"] {
            assert_eq!(
                rep.text.matches(&format!("Host {n}\n")).count(),
                1,
                "{}",
                rep.text
            );
        }
        assert!(
            rep.text.contains("ProxyJump a-b-web,x-web\n"),
            "{}",
            rep.text
        );
        assert!(!rep.text.contains("Host *"));
        // A quote in a folder name only matters when the name is derived from it.
        let solo = e.add_old("say \"hi\"", host("solo", "s.example.com"));
        let rep = export_ssh_config(&e.v, &[solo]).unwrap();
        assert_eq!(rep.written, 1, "{:?}", rep.skipped);
        let dup = e.add(&["say \"hi\""], host("web", "d.example.com"));
        let rep = export_ssh_config(&e.v, &[dup, ids[0]]).unwrap();
        assert_eq!(rep.written, 2, "{:?}", rep.skipped);
        assert!(rep.text.contains("Host say-hi-web\n"));
    }

    #[test]
    fn unique_slug_colliding_with_a_derived_name_gets_a_suffix() {
        let mut e = env();
        let plain = e.add(&[], host("prod-web", "p.example.com"));
        let prod = e.add(&["prod"], host("web", "prod.example.com"));
        let staging = e.add(&["staging"], host("web", "staging.example.com"));
        let mut h = host("app", "app.example.com");
        h.jump = Some(vec![prod, staging]);
        let app = e.add(&[], h);
        let rep = export_ssh_config(&e.v, &[plain, app]).unwrap();
        for n in ["prod-web", "prod-web-2", "staging-web"] {
            assert_eq!(
                rep.text.matches(&format!("Host {n}\n")).count(),
                1,
                "{}",
                rep.text
            );
        }
        // The unique slug keeps its name; the derived one is suffixed.
        let at = rep.text.find("Host prod-web-2\n").unwrap();
        assert!(rep.text[at..].contains("prod.example.com"));
        assert!(
            rep.text.contains("ProxyJump prod-web-2,staging-web\n"),
            "{}",
            rep.text
        );
    }

    #[test]
    fn colliding_folder_names_get_numeric_suffixes_in_stable_order() {
        let mut e = env();
        // "a-b"/web and "a"/"b-web"... both fold to a-b-web; also a unique slug already named a-b-web.
        let x = e.add(&["a-b"], host("web", "x.example.com"));
        let y = e.add(&["a", "b"], host("web", "y.example.com"));
        let rep = export_ssh_config(&e.v, &[x, y]).unwrap();
        assert!(rep.text.contains("Host a-b-web\n"));
        assert!(rep.text.contains("Host a-b-web-2\n"));
        // Folder path order: ["a","b"] sorts before ["a-b"], so it keeps the plain name.
        let at = rep.text.find("y.example.com").unwrap();
        assert!(rep.text[..at].ends_with("Host a-b-web\n    HostName "));
    }

    #[test]
    fn tunnel_addresses_with_spaces_or_hash_are_quoted() {
        let mut e = env();
        let id = e.add(&[], host("t", "t.example.com"));
        e.v.put_tunnel(Tunnel {
            id: EntityId::new(),
            slug: String::new(),
            label: "x".into(),
            host: Some(id),
            folder: None,
            kind: TunnelKind::Local,
            bind_addr: "127.0.0.1".into(),
            bind_port: 1,
            target_host: Some("my host#1".into()),
            target_port: Some(2),
            auto_start: false,
        })
        .unwrap();
        let rep = export_ssh_config(&e.v, &[id]).unwrap();
        assert!(
            rep.text
                .contains("LocalForward 127.0.0.1:1 \"my host#1:2\"\n"),
            "{}",
            rep.text
        );
    }

    #[test]
    fn missing_key_exports_without_identity_file_and_warns() {
        let mut e = env();
        let ident = EntityId::new();
        e.v.put_identity(Identity {
            id: ident,
            slug: String::new(),
            label: "me".into(),
            username: "me".into(),
            auth: AuthMethod::Key {
                key: EntityId::new(),
            },
            totp: None,
        })
        .unwrap();
        let mut h = host("k", "k.example.com");
        h.identity = Some(ident);
        let id = e.add(&["f"], h);
        let rep = export_ssh_config(&e.v, &[id]).unwrap();
        assert_eq!(rep.written, 1);
        assert!(!rep.text.contains("IdentityFile"));
        assert_eq!(rep.warnings.len(), 1);
        assert_eq!(rep.warnings[0].name, "k");
        assert_eq!(rep.warnings[0].folder, vec!["f".to_owned()]);
        assert!(rep.warnings[0].message.contains("key is missing"));
    }

    #[test]
    fn never_writes_private_key() {
        let mut e = env();
        let (secret, _) = {
            let (ks, _) = KeyStore::create_with_work_factor(
                &e.dir.path().join("dev"),
                &SecretString::from("pw".to_owned()),
                "test",
                4,
            )
            .unwrap();
            e.v.put_secret(
                SecretString::from("-----BEGIN OPENSSH PRIVATE KEY-----\nTOPSECRET".to_owned()),
                &[ks.device_recipient(), ks.recovery_recipient()],
            )
            .unwrap()
        };
        let key = EntityId::new();
        e.v.put_key(SshKey {
            id: key,
            slug: String::new(),
            label: "work".into(),
            key_type: "ssh-ed25519".into(),
            public_key: "ssh-ed25519 AAAA".into(),
            comment: String::new(),
            created: "2026-01-01".into(),
            secret,
            passphrase: None,
            encrypted: false,
        })
        .unwrap();
        let ident = EntityId::new();
        e.v.put_identity(Identity {
            id: ident,
            slug: String::new(),
            label: "me".into(),
            username: "me".into(),
            auth: AuthMethod::Key { key },
            totp: None,
        })
        .unwrap();
        let mut h = host("srv", "s.example.com");
        h.identity = Some(ident);
        let id = e.add(&[], h);
        let rep = export_ssh_config(&e.v, &[id]).unwrap();
        let ks = e.v.key(key).unwrap().slug.clone();
        assert!(rep.text.contains(&format!("IdentityFile ~/.ssh/{ks}\n")));
        assert!(rep.text.contains("User me"));
        for bad in ["PRIVATE KEY", "TOPSECRET", "AAAA"] {
            assert!(!rep.text.contains(bad), "{bad}");
        }
    }

    #[test]
    fn control_char_value_skipped_with_reason() {
        let mut e = env();
        let good = e.add(&[], host("good", "g.example.com"));
        let bad = e.add(&[], host("bad", "x.example.com\nProxyCommand evil"));
        let rep = export_ssh_config(&e.v, &[good, bad]).unwrap();
        assert_eq!(rep.written, 1);
        assert_eq!(rep.skipped.len(), 1);
        assert_eq!(rep.skipped[0].name, e.slug(bad));
        assert_eq!(rep.skipped[0].label, "bad");
        assert!(rep.skipped[0].message.contains("control character"));
        assert!(!rep.text.contains("evil"));
    }

    #[test]
    fn proxy_warns_without_credentials_and_agent_forward_inherits() {
        let mut e = env();
        let secret = EntityId::new();
        let mut h = host("p", "p.example.com");
        h.agent_forward = Some(true);
        h.proxy = Some(Proxy {
            kind: ProxyKind::Socks5,
            host: "px".into(),
            port: 1080,
            username: Some("PROXYUSER-7f3a".into()),
            password: Some(secret),
        });
        let id = e.add(&[], h);
        let rep = export_ssh_config(&e.v, &[id]).unwrap();
        assert!(rep.text.contains("# Proxy not exported: socks5 px:1080"));
        assert!(rep.text.contains("ForwardAgent yes"));
        assert!(!rep.text.contains("PROXYUSER-7f3a"));
        assert!(!rep.text.contains(&secret.to_string()));
        assert_eq!(rep.warnings.len(), 1);
    }

    #[test]
    fn sealed_variables_are_skipped_with_a_note() {
        let mut e = env();
        let secret = EntityId::new();
        let mut h = host("s", "s.example.com");
        h.env
            .insert("DB_PASSWORD".into(), EnvValue::Sealed { sealed: secret });
        let id = e.add(&[], h);
        let rep = export_ssh_config(&e.v, &[id]).unwrap();
        assert!(!rep.text.contains(&secret.to_string()));
        assert!(!rep.text.contains("DB_PASSWORD"));
        assert_eq!(rep.warnings.len(), 1);
        assert_eq!(
            rep.warnings[0].message,
            "Sealed variables not exported: DB_PASSWORD"
        );
    }

    #[test]
    fn hostname_percent_is_escaped_and_ssh_quotes_are_refused() {
        let mut e = env();
        let id = e.add(&[], host("p", "fe80::1%eth0"));
        let rep = export_ssh_config(&e.v, &[id]).unwrap();
        assert!(
            rep.text.contains("HostName fe80::1%%eth0\n"),
            "{}",
            rep.text
        );
        for v in ["a'b", "a\\b", "a\"b", "a\nb"] {
            assert!(bad(v), "{v:?}");
        }
        assert!(!bad("a.example.com"));
    }

    #[test]
    fn value_with_space_is_quoted() {
        assert_eq!(q("a b"), "\"a b\"");
        assert_eq!(addr("::1"), "[::1]");
    }
}
