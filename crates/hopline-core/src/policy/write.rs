//! The write rule (M3-R7): may this person's device change this path?

use std::collections::HashSet;

use super::access::{same_key, Device, Level, Member, Policy, Role};
use super::refs::{folder_areas, host_area, parse, Index, Node};
use super::{Tree, MEMBERS_DIR};
use crate::model::*;
use crate::vault::paths::*;
use crate::Result;

/// Whether `signer` (signing with `signer_device`) may change `path` from its `before` content
/// to its `after` content; a deletion is a write of the path. The full M3-R7 rule:
/// - `hosts/<folder>/…` needs editor on the folder; its `_folder.toml` also needs editor on
///   every area below with a rule of its own (they inherit the settings). The root folder, and a
///   top-level folder named `snippets` or `views`, are admins only.
/// - `tunnels/…` needs editor on its owner's area (the host's folder, or its folder as for
///   `_folder.toml`), both before and after.
/// - `snippets/…` and `views/…` need editor on that area.
/// - `identities/`, `keys/`, `known_hosts/`, `secrets/` need editor on the area of every host
///   or folder settings that reach the file, before and after; a file nothing reaches needs any
///   editor grant.
/// - `.hopline/members/<x>.toml`: admins, or the person in it changing only their devices,
///   signed by one of their existing devices. Everything else needs admin.
pub fn may_write(
    p: &Policy,
    signer: &Member,
    signer_device: &Device,
    path: &str,
    before: &dyn Tree,
    after: &dyn Tree,
) -> Result<bool> {
    if signer.role == Role::Admin {
        return Ok(true);
    }
    let editor = |area: &str| p.level(signer.id, area) == Level::Editor;
    let all_editor =
        |areas: Option<Vec<String>>| areas.is_some_and(|a| a.iter().all(|a| editor(a)));
    let Some((top, rest)) = path.split_once('/') else {
        return Ok(false);
    };
    let mut segs: Vec<String> = rest.split('/').map(str::to_owned).collect();
    let file = segs.pop().unwrap_or_default();
    Ok(match top {
        HOSTS_DIR if file == FOLDER_SETTINGS_FILE => all_editor(folder_areas(p, &segs)),
        HOSTS_DIR => host_area(&segs).is_some_and(|a| editor(&a)),
        SNIPPETS_DIR | VIEWS_DIR => {
            let dir = path.rsplit_once('/').map_or("", |(d, _)| d);
            editor(&format!("{dir}/"))
        }
        TUNNELS_DIR => {
            let mut ok = true;
            for t in [before, after] {
                let Some(bytes) = t.read(path)? else { continue };
                let Some(tunnel) = parse::<Tunnel>(&bytes) else {
                    return Ok(false);
                };
                let areas = match (tunnel.host, tunnel.folder) {
                    (Some(h), _) => Index::of(t)?.host_areas(h),
                    (None, Some(f)) => folder_areas(p, f.segments()),
                    (None, None) => None,
                };
                ok &= all_editor(areas);
            }
            ok
        }
        IDENTITIES_DIR | KEYS_DIR | KNOWN_HOSTS_DIR | SECRETS_DIR => {
            let mut targets = HashSet::new();
            for t in [before, after] {
                targets.extend(node_of(top, &file, t.read(path)?.as_deref()));
            }
            let mut reached = false;
            for t in [before, after] {
                for areas in Index::of(t)?.referrers(p, &targets) {
                    reached = true;
                    if !all_editor(areas) {
                        return Ok(false);
                    }
                }
            }
            reached
                || p.grants
                    .iter()
                    .any(|g| g.person == signer.id && g.level == Level::Editor)
        }
        ".hopline" if path.starts_with(&format!("{MEMBERS_DIR}/")) => {
            own_devices_only(p, signer, signer_device, path, before, after)?
        }
        _ => false,
    })
}

/// The node a derived file stands for, from its content (a secret: from its file name).
fn node_of(dir: &str, file: &str, bytes: Option<&[u8]>) -> Option<Node> {
    if dir == SECRETS_DIR {
        let id = ulid::Ulid::from_string(file.strip_suffix(".age")?).ok()?;
        return Some(Node::Secret(EntityId::from_bytes(id.to_bytes())));
    }
    let bytes = bytes?;
    Some(match dir {
        IDENTITIES_DIR => Node::Identity(parse::<Identity>(bytes)?.id),
        KEYS_DIR => Node::Key(parse::<SshKey>(bytes)?.id),
        _ => {
            let k = parse::<KnownHostEntry>(bytes)?;
            Node::Known(k.host.to_ascii_lowercase(), k.port)
        }
    })
}

/// A person changing only the devices in their own members file: the file exists before and
/// after, is theirs both times, keeps `role`, `name` and `recovery`, the signing device is
/// already in it, and no device it lists has a key another person's device has.
fn own_devices_only(
    p: &Policy,
    signer: &Member,
    device: &Device,
    path: &str,
    before: &dyn Tree,
    after: &dyn Tree,
) -> Result<bool> {
    let read = |t: &dyn Tree| -> Result<Option<Member>> {
        Ok(t.read(path)?.and_then(|b| Member::parse(&b).ok()))
    };
    let (Some(b), Some(a)) = (read(before)?, read(after)?) else {
        return Ok(false);
    };
    let others: Vec<&Device> = p
        .members
        .iter()
        .filter(|m| m.id != signer.id)
        .flat_map(|m| &m.devices)
        .collect();
    let taken = |d: &Device| {
        ssh_key::PublicKey::from_openssh(&d.ssh)
            .is_ok_and(|k| others.iter().any(|o| same_key(&o.ssh, &k)))
    };
    Ok(b.id == signer.id
        && a.id == signer.id
        && (a.role, &a.name, &a.recovery) == (b.role, &b.name, &b.recovery)
        && b.devices
            .iter()
            .any(|d| d.id == device.id && d.ssh == device.ssh)
        && !a.devices.iter().any(taken))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::policy::fixture::*;
    use crate::policy::{Grant, Role, ACCESS_FILE, MEMBERS_DIR, META_FILE};

    /// May `who` change `path` from the world's tree to `after` (None: delete it)?
    fn may(w: &World, who: &Member, path: &str, after: Option<Vec<u8>>) -> bool {
        let mut t = w.tree.clone();
        match after {
            Some(b) => t.insert(path.into(), b),
            None => t.remove(path),
        };
        may_write(&w.policy, who, &who.devices[0], path, &w.tree, &t).unwrap()
    }

    fn touched(w: &World, path: &str) -> Vec<u8> {
        let mut b = w.tree[path].clone();
        b.extend_from_slice(b"\n");
        b
    }

    #[test]
    fn editor_cannot_change_entities_used_by_unwritable_hosts() {
        let w = World::new();
        // The staging editor really is an editor (on staging), so each refusal comes from the
        // reference chain, not a missing grant.
        assert!(may(
            &w,
            &w.staging,
            "hosts/staging/app.toml",
            Some(touched(&w, "hosts/staging/app.toml"))
        ));
        for path in [
            w.path_of_identity_prod.as_str(),
            "keys/prod-key.toml",
            &format!("secrets/{}.age", w.prod_key_secret),
            &format!("secrets/{}.age", w.prod_totp_secret),
            "known_hosts/web.toml",
            "tunnels/web-db.toml",
            "hosts/prod/web.toml",
        ] {
            assert!(
                !may(&w, &w.staging, path, Some(touched(&w, path))),
                "edit {path}"
            );
            assert!(!may(&w, &w.staging, path, None), "delete {path}");
            assert!(
                may(&w, &w.prod, path, Some(touched(&w, path))),
                "prod edits {path}"
            );
        }
        // A viewer on prod may not edit either.
        assert!(!may(
            &w,
            &w.viewer,
            "keys/prod-key.toml",
            Some(touched(&w, "keys/prod-key.toml"))
        ));
    }

    #[test]
    fn a_duplicated_host_id_does_not_hand_over_its_tunnels() {
        let mut w = World::new();
        // An editor on `aaa/` (sorts before `prod/`) adds a host reusing prod web's id.
        w.policy.grants.push(Grant {
            person: w.staging.id,
            area: "aaa/".into(),
            level: Level::Editor,
        });
        let dup = w.tree["hosts/prod/web.toml"].clone();
        assert!(may(&w, &w.staging, "hosts/aaa/web.toml", Some(dup.clone())));
        w.tree.insert("hosts/aaa/web.toml".into(), dup);
        let path = "tunnels/web-db.toml";
        assert!(!may(&w, &w.staging, path, Some(touched(&w, path))));
        assert!(!may(&w, &w.staging, path, None));
        // A tunnel whose host is nowhere is admins only.
        w.tree.remove("hosts/aaa/web.toml");
        w.tree.remove("hosts/prod/web.toml");
        assert!(!may(&w, &w.prod, path, Some(touched(&w, path))));
    }

    #[test]
    fn editor_may_change_identity_used_only_by_their_hosts() {
        let w = World::new();
        let path = "identities/stg.toml";
        assert!(may(&w, &w.staging, path, Some(touched(&w, path))));
        assert!(may(
            &w,
            &w.staging,
            &format!("secrets/{}.age", w.stg_secret),
            Some(b"x".to_vec())
        ));
        assert!(!may(&w, &w.prod, path, Some(touched(&w, path))));
        // A new identity nothing uses needs any editor grant; a viewer has none.
        let new = toml::to_string(&identity("new", AuthMethod::Agent))
            .unwrap()
            .into_bytes();
        assert!(may(
            &w,
            &w.staging,
            "identities/new.toml",
            Some(new.clone())
        ));
        assert!(!may(&w, &w.viewer, "identities/new.toml", Some(new)));
    }

    #[test]
    fn rewriting_an_id_cannot_hijack_a_referenced_entity() {
        let w = World::new();
        // The staging editor rewrites their own identity to carry the id prod's host uses.
        let mut stolen: Identity =
            toml::from_str(std::str::from_utf8(&w.tree["identities/stg.toml"]).unwrap()).unwrap();
        stolen.id = w.identity_prod;
        let body = toml::to_string(&stolen).unwrap().into_bytes();
        assert!(!may(
            &w,
            &w.staging,
            "identities/stg.toml",
            Some(body.clone())
        ));
        assert!(!may(&w, &w.staging, "identities/other.toml", Some(body)));
        // A known_hosts entry moved to prod's address and port.
        let kh = KnownHostEntry {
            id: EntityId::new(),
            slug: "x".into(),
            host: "WEB.prod.example".into(),
            port: 22,
            key_type: "ssh-ed25519".into(),
            public_key: "k".into(),
        };
        assert!(!may(
            &w,
            &w.staging,
            "known_hosts/x.toml",
            Some(toml::to_string(&kh).unwrap().into_bytes())
        ));
    }

    #[test]
    fn folder_settings_references_count() {
        let w = World::new();
        // prod/_folder.toml uses the folder identity; prod/databases/ inherits it, where the prod
        // editor is only a viewer.
        let path = "identities/folder.toml";
        assert!(!may(&w, &w.staging, path, Some(touched(&w, path))));
        assert!(!may(&w, &w.prod, path, Some(touched(&w, path))));
        assert!(may(&w, &w.admin, path, Some(touched(&w, path))));
    }

    #[test]
    fn editor_on_parent_cannot_edit_folder_settings_inherited_by_a_restricted_child() {
        let w = World::new();
        let path = "hosts/prod/_folder.toml";
        assert!(!may(&w, &w.prod, path, Some(touched(&w, path))));
        assert!(may(&w, &w.admin, path, Some(touched(&w, path))));
        // A folder with no restricted child is fine.
        assert!(may(
            &w,
            &w.prod,
            "hosts/prod/web/_folder.toml",
            Some(b"".to_vec())
        ));
        assert!(may(
            &w,
            &w.staging,
            "hosts/staging/_folder.toml",
            Some(b"".to_vec())
        ));
        // Host files follow the nearest rule.
        assert!(may(&w, &w.prod, "hosts/prod/new.toml", Some(b"x".to_vec())));
        assert!(!may(
            &w,
            &w.prod,
            "hosts/prod/databases/pg.toml",
            Some(b"x".to_vec())
        ));
        // The root and top-level folders named like other areas are admins only.
        assert!(!may(&w, &w.prod, "hosts/top.toml", Some(b"x".to_vec())));
        assert!(!may(&w, &w.prod, "hosts/_folder.toml", Some(b"".to_vec())));
        assert!(!may(
            &w,
            &w.snippets,
            "hosts/snippets/a.toml",
            Some(b"x".to_vec())
        ));
        // Snippets and views need editor on that area.
        assert!(may(&w, &w.snippets, "snippets/a.toml", Some(b"x".to_vec())));
        assert!(!may(&w, &w.prod, "snippets/a.toml", Some(b"x".to_vec())));
        assert!(!may(&w, &w.snippets, "views/a.toml", Some(b"x".to_vec())));
    }

    #[test]
    fn member_may_add_own_device_but_not_change_role() {
        let w = World::new();
        let path = format!("{MEMBERS_DIR}/{}.toml", w.staging.slug);
        let edit = |f: &dyn Fn(&mut Member)| {
            let mut m = w.staging.clone();
            f(&mut m);
            Some(m.to_toml().unwrap().into_bytes())
        };
        let mut new_dev = w.staging.devices[0].clone();
        new_dev.id = EntityId::new();
        new_dev.ssh = ssh_line();
        assert!(may(
            &w,
            &w.staging,
            &path,
            edit(&|m| m.devices.push(new_dev.clone()))
        ));
        assert!(may(&w, &w.staging, &path, edit(&|m| m.devices.clear())));
        assert!(!may(&w, &w.staging, &path, edit(&|m| m.role = Role::Admin)));
        assert!(!may(
            &w,
            &w.staging,
            &path,
            edit(&|m| m.name = "Boss".into())
        ));
        assert!(!may(
            &w,
            &w.staging,
            &path,
            edit(&|m| m.recovery = w.admin.recovery.clone())
        ));
        assert!(!may(&w, &w.staging, &path, None), "delete own file");
        // A device key another person already has.
        let mut copied = new_dev.clone();
        copied.ssh = w.prod.devices[0].ssh.clone();
        assert!(!may(
            &w,
            &w.staging,
            &path,
            edit(&|m| m.devices.push(copied.clone()))
        ));
        // Signed by a device that is not in the file.
        let mut t = w.tree.clone();
        t.insert(
            path.clone(),
            edit(&|m| m.devices.push(new_dev.clone())).unwrap(),
        );
        assert!(!may_write(&w.policy, &w.staging, &new_dev, &path, &w.tree, &t).unwrap());
        // Someone else's file.
        let prods = format!("{MEMBERS_DIR}/{}.toml", w.prod.slug);
        let mut other = w.prod.clone();
        other.devices.push(new_dev.clone());
        assert!(!may(
            &w,
            &w.staging,
            &prods,
            Some(other.to_toml().unwrap().into_bytes())
        ));
        // Creating a members file is joining: admins only.
        assert!(!may(
            &w,
            &w.staging,
            &format!("{MEMBERS_DIR}/new.toml"),
            edit(&|_| {})
        ));
        assert!(may(
            &w,
            &w.admin,
            &prods,
            Some(other.to_toml().unwrap().into_bytes())
        ));
    }

    #[test]
    fn non_admin_cannot_touch_access_or_vault_toml() {
        let w = World::new();
        for path in [ACCESS_FILE, META_FILE] {
            assert!(!may(&w, &w.prod, path, Some(b"x".to_vec())), "{path}");
            assert!(!may(&w, &w.prod, path, None), "{path}");
            assert!(may(&w, &w.admin, path, Some(b"x".to_vec())), "{path}");
        }
    }

    #[test]
    fn unknown_path_needs_admin() {
        let w = World::new();
        for path in [
            ".gitignore",
            "README.md",
            "other/x.toml",
            ".hopline/x.toml",
            "hosts",
        ] {
            assert!(!may(&w, &w.prod, path, Some(b"x".to_vec())), "{path}");
            assert!(may(&w, &w.admin, path, Some(b"x".to_vec())), "{path}");
        }
    }
}
