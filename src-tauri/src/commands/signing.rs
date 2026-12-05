//! Commit signing (§6.5, board M3Signing): Settings › Security › Commit signing (this device's
//! signing key and each team vault's trusted admins), and the review token a host list reloads
//! on. (The shield badge on host rows went with the review queue for team vaults, owner
//! 2026-11-23.)
use std::collections::hash_map::DefaultHasher;
use std::hash::{Hash, Hasher};
use std::path::PathBuf;
use std::sync::Arc;

use hopkeel_core::change::summary::bounded;
use hopkeel_core::change::Signer;
use hopkeel_core::model::EntityId;
use hopkeel_core::policy::Policy;
use hopkeel_core::store::{self as history, ChangeId};
use hopkeel_core::sync::INCOMING;
use hopkeel_core::verify::{TeamView, TrustState};
use serde::Serialize;
use specta::Type;
use ssh_key::HashAlg;
use tauri::State;

use crate::error::Result;
use crate::state::{blocking, AppState, OpenVault};

/// What a vault's review state was read at: the last fetch, the trusted head, a hash of this
/// device's acceptances and the vault's name. Cheap to take under the state lock.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct Key {
    tip: Option<ChangeId>,
    head: Option<ChangeId>,
    accepted: u64,
    name: String,
}

impl Key {
    fn of(o: &OpenVault) -> Option<Key> {
        let t = o.trust.as_ref()?;
        let mut h = DefaultHasher::new();
        t.accepted.hash(&mut h);
        Some(Key {
            tip: o.vault.store()?.get_ref(INCOMING).ok()?,
            head: t.trusted_head.clone(),
            accepted: h.finish(),
            name: o.vault.name().to_owned(),
        })
    }

    /// A short token the UI compares across rounds: the host list reloads only when it moves.
    pub fn token(&self) -> String {
        let mut h = DefaultHasher::new();
        self.hash(&mut h);
        format!("{:016x}", h.finish())
    }
}

/// Device count per trusted admin, named by `p`: "Priya (2 devices), You".
fn admins_text(p: &Policy, pins: &[String], me: EntityId) -> String {
    let mut people: Vec<(EntityId, String, usize)> = vec![];
    let mut unknown = 0;
    for pin in pins {
        let found = p.members.iter().find(|m| {
            m.devices.iter().any(|d| {
                ssh_key::PublicKey::from_openssh(&d.ssh)
                    .is_ok_and(|k| k.fingerprint(HashAlg::Sha256).to_string() == *pin)
            })
        });
        match found {
            Some(m) => match people.iter_mut().find(|(id, _, _)| *id == m.id) {
                Some(e) => e.2 += 1,
                None => {
                    let name = if m.id == me {
                        "You".to_owned()
                    } else if m.name.is_empty() {
                        "An unnamed member".to_owned()
                    } else {
                        bounded(&m.name, 40)
                    };
                    people.push((m.id, name, 1));
                }
            },
            None => unknown += 1,
        }
    }
    let mut parts: Vec<String> = people
        .into_iter()
        .map(|(_, n, c)| match c {
            1 => n,
            c => format!("{n} ({c} devices)"),
        })
        .collect();
    match unknown {
        0 => {}
        1 => parts.push("1 device this vault no longer lists".into()),
        n => parts.push(format!("{n} devices this vault no longer lists")),
    }
    if parts.is_empty() {
        "none pinned".into()
    } else {
        parts.join(", ")
    }
}

#[derive(Debug, Clone, Serialize, Type)]
pub struct TrustedAdminsDto {
    pub vault_id: String,
    pub vault: String,
    /// "Priya (2 devices), You": the admin devices this device pinned on first use, by person,
    /// named as the team's head names them.
    pub admins: String,
}

#[derive(Debug, Clone, Serialize, Type)]
pub struct CommitSigningDto {
    /// "ed25519".
    pub algorithm: String,
    /// `SHA256:…` of this device's signing key (its public half).
    pub fingerprint: String,
    /// Team vaults in opening order.
    pub vaults: Vec<TrustedAdminsDto>,
}

impl AppState {
    /// The vault's review token after a round (see [`Key::token`]); empty without a remote.
    pub fn review_token(&self, id: EntityId) -> String {
        self.with(|u| Ok(u.vaults.get(id).and_then(Key::of).map(|k| k.token())))
            .ok()
            .flatten()
            .unwrap_or_default()
    }

    pub fn commit_signing(&self) -> Result<CommitSigningDto> {
        // The pins and names are read under the lock; the team's head policy outside it.
        let (algorithm, fingerprint, me, vaults) = self.with(|u| {
            let k = u.keys.signing_public_key();
            let algorithm = match k.algorithm() {
                ssh_key::Algorithm::Ed25519 => "ed25519".to_owned(),
                a => a.as_str().to_owned(),
            };
            let vaults: Vec<(EntityId, String, PathBuf, TrustState)> = u
                .vaults
                .iter()
                .filter(|o| o.vault.is_team())
                .filter_map(|o| {
                    Some((
                        o.vault.id(),
                        o.vault.name().to_owned(),
                        o.path.clone(),
                        o.trust.clone()?,
                    ))
                })
                .collect();
            Ok((
                algorithm,
                k.fingerprint(HashAlg::Sha256).to_string(),
                u.keys.person(),
                vaults,
            ))
        })?;
        Ok(CommitSigningDto {
            algorithm,
            fingerprint,
            vaults: vaults
                .into_iter()
                .map(|(id, name, path, t)| {
                    // Named as the team's head names them, never a change only this device
                    // accepted; a history that can't be read names no one.
                    let policy = history::open(&path)
                        .ok()
                        .and_then(|st| TeamView::new(&*st, &t).team_policy(&*st).ok().flatten());
                    TrustedAdminsDto {
                        vault_id: id.to_string(),
                        vault: bounded(&name, 60),
                        admins: match policy {
                            Some(p) => admins_text(&p, &t.admins, me),
                            // M-C: never "N devices no longer listed" for a policy unread.
                            None => "couldn't be read".to_owned(),
                        },
                    }
                })
                .collect(),
        })
    }
}

#[tauri::command]
#[specta::specta]
pub async fn commit_signing(state: State<'_, Arc<AppState>>) -> Result<CommitSigningDto> {
    blocking(state.inner(), move |s| s.commit_signing()).await
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::commands::vaults::tests::{app, bare, emitter, form};

    #[tokio::test(flavor = "multi_thread")]
    async fn commit_signing_shows_this_devices_key_and_each_vaults_pinned_admins() {
        let (_r, url) = bare();
        let (_d, s) = app().await;
        let none = s.commit_signing().unwrap();
        assert!(none.vaults.is_empty(), "the personal vault is not listed");
        let v = s
            .create_team_vault(emitter(), "Platform team".into(), form(&url))
            .await
            .unwrap();
        let c = s.commit_signing().unwrap();
        let fp = s
            .with(|u| {
                Ok(u.keys
                    .signing_public_key()
                    .fingerprint(HashAlg::Sha256)
                    .to_string())
            })
            .unwrap();
        assert_eq!((c.algorithm.as_str(), &c.fingerprint), ("ed25519", &fp));
        assert!(c.fingerprint.starts_with("SHA256:"));
        assert_eq!(c.vaults.len(), 1);
        let t = &c.vaults[0];
        assert_eq!(
            (t.vault_id.as_str(), t.vault.as_str(), t.admins.as_str()),
            (v.id.as_str(), "Platform team", "You")
        );
    }

    #[test]
    fn admins_are_counted_by_pinned_device_and_unknown_pins_said() {
        let me = EntityId::new();
        let ks = |n| {
            let d = tempfile::tempdir().unwrap();
            hopkeel_core::crypto::KeyStore::create_with_work_factor(
                d.path(),
                &secrecy::SecretString::from("p"),
                n,
                1,
            )
            .unwrap()
            .0
        };
        let (a, b, c) = (ks("a"), ks("b"), ks("c"));
        let dev = |k: &hopkeel_core::crypto::KeyStore| hopkeel_core::policy::Device {
            id: EntityId::new(),
            name: "d".into(),
            age: String::new(),
            ssh: k.public_key().to_openssh().unwrap(),
            added: 1,
            added_by: None,
        };
        let member = |id, name: &str, devices| hopkeel_core::policy::Member {
            id,
            slug: String::new(),
            name: name.into(),
            role: hopkeel_core::policy::Role::Admin,
            recovery: String::new(),
            devices,
        };
        let p = Policy {
            members: vec![
                member(EntityId::new(), "Priya", vec![dev(&a), dev(&b)]),
                member(me, "Me", vec![dev(&c)]),
            ],
            ..Policy::default()
        };
        let pin = |k: &hopkeel_core::crypto::KeyStore| {
            k.public_key().fingerprint(HashAlg::Sha256).to_string()
        };
        assert_eq!(
            admins_text(&p, &[pin(&a), pin(&b), pin(&c)], me),
            "Priya (2 devices), You"
        );
        assert_eq!(
            admins_text(&p, &[pin(&a), "SHA256:gone".into()], me),
            "Priya, 1 device this vault no longer lists"
        );
    }
}
