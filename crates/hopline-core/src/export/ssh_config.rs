//! Export hosts as an OpenSSH `ssh_config` that `import::ssh_config` reads back.
//!
//! Each host is written with its resolved settings (folder inheritance applied) and tunnels.
//! Private keys and passwords are never written: a key identity becomes an `IdentityFile`
//! line for the user to fill in. shortcut: a jump host's own jumps are not re-emitted as a
//! chain, each block carries the resolved list; upgrade if OpenSSH semantics need more.

use std::collections::HashSet;
use std::fmt::Write;

use serde::Serialize;

use crate::model::*;
use crate::vault::Vault;
use crate::Result;

/// What `export_ssh_config` produced.
#[derive(Debug, Clone, Default, Serialize)]
pub struct ExportReport {
    /// The file text.
    pub text: String,
    /// Hosts written, including jump hosts added to the selection.
    pub written: usize,
    /// (host, reason): left out of the file.
    pub skipped: Vec<(String, String)>,
    /// (host, note): written, but the user should know.
    pub warnings: Vec<(String, String)>,
}

struct Block {
    id: EntityId,
    slug: String,
    jump: Vec<EntityId>,
    text: String,
    warning: Option<String>,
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
    let mut seen: HashSet<EntityId> = HashSet::new();
    let mut i = 0;
    while i < queue.len() {
        let id = queue[i];
        i += 1;
        if !seen.insert(id) {
            continue;
        }
        match block(vault, id) {
            Ok(b) => {
                for j in &b.jump {
                    if !queue.contains(j) {
                        queue.push(*j);
                    }
                }
                blocks.push(b);
            }
            Err((name, why)) => rep.skipped.push((name, why)),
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
        rep.skipped
            .push((b.slug, "a jump host could not be exported".into()));
    }
    let mut out =
        String::from("# Exported by Hopline. Private keys and passwords are never written.\n");
    for b in &blocks {
        out.push('\n');
        out.push_str(&b.text);
        if let Some(w) = &b.warning {
            rep.warnings.push((b.slug.clone(), w.clone()));
        }
    }
    rep.written = blocks.len();
    rep.text = out;
    Ok(rep)
}

/// A value is unsafe to write when a newline or other control character (or a quote) could end
/// the line or the quoting.
fn bad(s: &str) -> bool {
    s.chars().any(|c| c.is_control() || c == '"')
}

fn q(s: &str) -> String {
    if s.contains(' ') {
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

/// Err = (host name, reason).
fn block(v: &Vault, id: EntityId) -> std::result::Result<Block, (String, String)> {
    let name = v
        .host(id)
        .map_or_else(|| format!("{id:?}"), |h| h.slug.clone());
    let skip = |why: String| (name.clone(), why);
    let r = v.resolve_host(id).map_err(|e| skip(e.to_string()))?;
    let h = &r.host;
    let jump: Vec<&str> = r
        .jump
        .iter()
        .map(|j| v.host(*j).map(|x| x.slug.as_str()))
        .collect::<Option<_>>()
        .ok_or_else(|| skip("a jump host no longer exists".into()))?;
    let user = h
        .username
        .clone()
        .or_else(|| r.identity.as_ref().map(|i| i.username.clone()));
    let key_slug = match r.identity.as_ref().map(|i| &i.auth) {
        Some(AuthMethod::Key { key }) => v.key(*key).map(|k| k.slug.clone()),
        _ => None,
    };
    let tunnels = v.tunnels_for_host(id);
    let mut fields: Vec<&str> = vec![&h.slug, &h.hostname];
    fields.extend(user.as_deref());
    fields.extend(key_slug.as_deref());
    fields.extend(jump.iter().copied());
    if let Some(p) = &r.proxy {
        fields.push(&p.host);
    }
    for (t, _) in &tunnels {
        fields.push(&t.bind_addr);
        fields.extend(t.target_host.as_deref());
    }
    if fields.iter().any(|f| bad(f)) {
        return Err(skip(
            "a value has a control character or a double quote".into(),
        ));
    }

    let mut t = String::new();
    // `write!` to a String cannot fail.
    let _ = writeln!(t, "Host {}", q(&h.slug));
    let _ = writeln!(t, "    HostName {}", q(&h.hostname));
    if let Some(p) = h.port {
        let _ = writeln!(t, "    Port {p}");
    }
    if let Some(u) = &user {
        let _ = writeln!(t, "    User {}", q(u));
    }
    if let Some(k) = &key_slug {
        let _ = writeln!(t, "    # Save the private key for this host as ~/.ssh/{k}");
        let _ = writeln!(t, "    IdentityFile ~/.ssh/{}", q(k));
    }
    if !jump.is_empty() {
        let j: Vec<String> = jump.iter().map(|s| q(s)).collect();
        let _ = writeln!(t, "    ProxyJump {}", j.join(","));
    }
    if r.agent_forward {
        let _ = writeln!(t, "    ForwardAgent yes");
    }
    let warning = r.proxy.as_ref().map(|p| {
        let kind = match p.kind {
            ProxyKind::Socks5 => "socks5",
            ProxyKind::Http => "http",
        };
        let w = format!("Proxy not exported: {kind} {}:{}", p.host, p.port);
        let _ = writeln!(t, "    # {w}");
        w
    });
    for (tn, _) in &tunnels {
        let bind = format!("{}:{}", addr(&tn.bind_addr), tn.bind_port);
        match (tn.kind, &tn.target_host, tn.target_port) {
            (TunnelKind::Dynamic, ..) => {
                let _ = writeln!(t, "    DynamicForward {bind}");
            }
            (kind, Some(th), Some(tp)) => {
                let key = if kind == TunnelKind::Local {
                    "LocalForward"
                } else {
                    "RemoteForward"
                };
                let _ = writeln!(t, "    {key} {bind} {}:{tp}", addr(th));
            }
            _ => {}
        }
    }
    Ok(Block {
        id,
        slug: h.slug.clone(),
        jump: r.jump,
        text: t,
        warning,
    })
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
        let v = Vault::create(&dir.path().join("vault"), "t").unwrap();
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
        }
    }

    impl Env {
        fn add(&mut self, f: &[&str], h: Host) -> EntityId {
            let id = h.id;
            let f = FolderPath::new(f.iter().map(|s| (*s).to_owned()).collect()).unwrap();
            self.v.put_host(&f, h).unwrap();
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
        assert_eq!(rep.skipped[0].0, e.slug(bad));
        assert!(rep.skipped[0].1.contains("control character"));
        assert!(!rep.text.contains("evil"));
    }

    #[test]
    fn proxy_warns_without_credentials_and_agent_forward_inherits() {
        let mut e = env();
        let mut h = host("p", "p.example.com");
        h.agent_forward = Some(true);
        h.proxy = Some(Proxy {
            kind: ProxyKind::Socks5,
            host: "px".into(),
            port: 1080,
            username: Some("pu".into()),
            password: Some(EntityId::new()),
        });
        let id = e.add(&[], h);
        let rep = export_ssh_config(&e.v, &[id]).unwrap();
        assert!(rep.text.contains("# Proxy not exported: socks5 px:1080"));
        assert!(rep.text.contains("ForwardAgent yes"));
        assert!(!rep.text.contains("pu"));
        assert_eq!(rep.warnings.len(), 1);
    }

    #[test]
    fn value_with_space_is_quoted() {
        assert_eq!(q("a b"), "\"a b\"");
        assert_eq!(addr("::1"), "[::1]");
    }
}
