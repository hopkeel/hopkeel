//! A small team vault for the policy tests.

use std::collections::BTreeMap;

use ssh_key::rand_core::OsRng;
use ssh_key::{Algorithm, PrivateKey};

use super::*;
use crate::model::*;

pub(crate) fn ssh_line() -> String {
    ssh_key_pair().public_key().to_openssh().unwrap()
}

fn ssh_key_pair() -> PrivateKey {
    PrivateKey::random(&mut OsRng, Algorithm::Ed25519).unwrap()
}

pub(crate) fn age_line() -> String {
    age::x25519::Identity::generate().to_public().to_string()
}

pub(crate) fn identity(slug: &str, auth: AuthMethod) -> Identity {
    Identity {
        id: EntityId::new(),
        slug: slug.into(),
        label: slug.into(),
        username: "root".into(),
        auth,
        totp: None,
    }
}

fn member(slug: &str, role: Role, key: &PrivateKey) -> Member {
    Member {
        id: EntityId::new(),
        slug: slug.into(),
        name: slug.into(),
        role,
        recovery: age_line(),
        devices: vec![Device {
            id: EntityId::new(),
            name: format!("{slug}-laptop"),
            age: age_line(),
            ssh: key.public_key().to_openssh().unwrap(),
            added: 1,
            added_by: None,
        }],
    }
}

fn host(slug: &str, hostname: &str) -> Host {
    Host {
        id: EntityId::new(),
        slug: slug.into(),
        label: slug.into(),
        hostname: hostname.into(),
        port: None,
        username: None,
        identity: None,
        no_identity: false,
        jump: None,
        env: BTreeMap::new(),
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

pub(crate) struct World {
    pub tree: BTreeMap<String, Vec<u8>>,
    pub policy: Policy,
    pub admin: Member,
    /// Editor on `prod/`, viewer on `prod/databases/`.
    pub prod: Member,
    pub prod_key: PrivateKey,
    /// Editor on `staging/`.
    pub staging: Member,
    /// Viewer on `prod/`, none on `prod/secret/`.
    pub viewer: Member,
    /// Editor on `snippets/`.
    pub snippets: Member,
    pub identity_prod: EntityId,
    pub path_of_identity_prod: String,
    pub prod_key_secret: EntityId,
    pub prod_totp_secret: EntityId,
    pub stg_secret: EntityId,
    /// Secrets nothing references, made by the prod and the staging editor.
    pub orphan_of_prod: EntityId,
    pub orphan_of_staging: EntityId,
    /// An identity nothing references, with `orphan_of_prod` as its password.
    pub orphan_identity: EntityId,
    /// Secret → the person who made it.
    pub creators: BTreeMap<EntityId, EntityId>,
}

impl World {
    pub(crate) fn new() -> World {
        let prod_key = ssh_key_pair();
        let admin = member("admin", Role::Admin, &ssh_key_pair());
        let prod = member("prod", Role::Member, &prod_key);
        let staging = member("staging", Role::Member, &ssh_key_pair());
        let viewer = member("viewer", Role::Member, &ssh_key_pair());
        let snippets = member("snippets", Role::Member, &ssh_key_pair());
        let grant = |m: &Member, area: &str, level| Grant {
            person: m.id,
            area: area.into(),
            level,
        };
        let grants = vec![
            grant(&prod, "prod/", Level::Editor),
            grant(&prod, "prod/databases/", Level::Viewer),
            grant(&staging, "staging/", Level::Editor),
            grant(&viewer, "prod/", Level::Viewer),
            grant(&viewer, "prod/secret/", Level::None),
            grant(&snippets, "snippets/", Level::Editor),
        ];
        let (prod_key_secret, prod_totp_secret, stg_secret) =
            (EntityId::new(), EntityId::new(), EntityId::new());

        let key = SshKey {
            id: EntityId::new(),
            slug: "prod-key".into(),
            label: "prod".into(),
            key_type: "ssh-ed25519".into(),
            public_key: ssh_line(),
            comment: String::new(),
            created: "2026-11-20".into(),
            secret: prod_key_secret,
            passphrase: None,
            encrypted: false,
        };
        let id_prod = identity("prod", AuthMethod::Key { key: key.id });
        let id_stg = identity("stg", AuthMethod::Password { secret: stg_secret });
        let id_folder = identity("folder", AuthMethod::Agent);
        let (orphan_of_prod, orphan_of_staging) = (EntityId::new(), EntityId::new());
        let id_orphan = identity(
            "orphan",
            AuthMethod::Password {
                secret: orphan_of_prod,
            },
        );
        let mut web = host("web", "web.prod.example");
        web.identity = Some(id_prod.id);
        web.totp = Some(TotpConfig {
            secret: prod_totp_secret,
            params: crate::totp::TotpParams::new(crate::totp::Algorithm::Sha1, 6, 30).unwrap(),
            autofill: true,
            auto_send: false,
        });
        let mut app = host("app", "app.staging.example");
        app.identity = Some(id_stg.id);
        let prod_folder = FolderSettings {
            identity: Some(id_folder.id),
            ..Default::default()
        };
        let tunnel = Tunnel {
            id: EntityId::new(),
            slug: "web-db".into(),
            label: "db".into(),
            host: Some(web.id),
            folder: None,
            kind: TunnelKind::Local,
            bind_addr: "127.0.0.1".into(),
            bind_port: 5432,
            target_host: Some("db".into()),
            target_port: Some(5432),
            auto_start: false,
        };
        let known = KnownHostEntry {
            id: EntityId::new(),
            slug: "web".into(),
            host: "web.prod.example".into(),
            port: 22,
            key_type: "ssh-ed25519".into(),
            public_key: "AAAA".into(),
        };

        let mut tree = BTreeMap::new();
        let mut put = |path: String, body: String| tree.insert(path, body.into_bytes());
        put(META_FILE.into(), "id = \"x\"\n".into());
        for m in [&admin, &prod, &staging, &viewer, &snippets] {
            put(
                format!("{MEMBERS_DIR}/{}.toml", m.slug),
                m.to_toml().unwrap(),
            );
        }
        put(ACCESS_FILE.into(), access::access_toml(&grants).unwrap());
        put("hosts/prod/web.toml".into(), ser(&web));
        put("hosts/prod/_folder.toml".into(), ser(&prod_folder));
        put("hosts/staging/app.toml".into(), ser(&app));
        put("identities/prod.toml".into(), ser(&id_prod));
        put("identities/stg.toml".into(), ser(&id_stg));
        put("identities/folder.toml".into(), ser(&id_folder));
        put("identities/orphan.toml".into(), ser(&id_orphan));
        put("keys/prod-key.toml".into(), ser(&key));
        put("tunnels/web-db.toml".into(), ser(&tunnel));
        put("known_hosts/web.toml".into(), ser(&known));
        for s in [
            prod_key_secret,
            prod_totp_secret,
            stg_secret,
            orphan_of_prod,
            orphan_of_staging,
        ] {
            put(format!("secrets/{s}.age"), "sealed".into());
        }
        let creators = BTreeMap::from([(orphan_of_prod, prod.id), (orphan_of_staging, staging.id)]);
        let policy = Policy::load(&tree).unwrap();
        assert!(policy.errors.is_empty(), "{:?}", policy.errors);
        World {
            tree,
            policy,
            admin,
            prod,
            prod_key,
            staging,
            viewer,
            snippets,
            identity_prod: id_prod.id,
            path_of_identity_prod: "identities/prod.toml".into(),
            prod_key_secret,
            prod_totp_secret,
            stg_secret,
            orphan_of_prod,
            orphan_of_staging,
            orphan_identity: id_orphan.id,
            creators,
        }
    }

    /// `creators` as `may_write`'s lookup.
    pub(crate) fn creator(&self) -> impl Fn(EntityId) -> Result<Option<EntityId>> + '_ {
        |s| Ok(self.creators.get(&s).copied())
    }
}

fn ser<T: serde::Serialize>(v: &T) -> String {
    toml::to_string(v).unwrap()
}
