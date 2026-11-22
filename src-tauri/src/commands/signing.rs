//! Commit signing (§6.5, board M3Signing): the shield badge on a host an unverified change waiting
//! for review touches, and Settings › Security › Commit signing (this device's signing key and
//! each vault's trusted admins). Badges come from the same pending set as Vault › Changes, read
//! outside the state lock and kept per vault until the last fetch or the trust state changes. A
//! badge names a member only when the team's verifier finds their signature valid; it never holds
//! a secret value or ciphertext.
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use hopkeel_core::change::summary::{waiting_hosts, Waiting};
use hopkeel_core::change::Signer;
use hopkeel_core::model::EntityId;
use hopkeel_core::policy::Policy;
use hopkeel_core::store::{ChangeId, GitStore};
use hopkeel_core::sync::INCOMING;
use hopkeel_core::verify::{Reason, TrustState};
use serde::Serialize;
use specta::Type;
use ssh_key::HashAlg;
use tauri::State;

use super::changes::reason_text;
use crate::error::Result;
use crate::state::{blocking, guard, AppState};

/// What a vault's badges were read at: the last fetch and the whole trust state.
type Key = (Option<ChangeId>, TrustState);
/// One vault's badges, with the state they were read at.
type Entry = (Key, Arc<Vec<Waiting>>);

/// Per vault, the hosts its waiting changes touch, with the state they were read at. Lock drops
/// them.
#[derive(Default)]
pub struct Badges(pub(crate) Mutex<HashMap<EntityId, Entry>>);

impl Badges {
    pub fn clear(&self) {
        guard(&self.0).clear();
    }
}

/// A host row's badge: the tooltip text and how many waiting changes touch the host.
pub struct Badge {
    pub text: String,
    pub waiting: u32,
}

/// Who the change is by, as a badge may say it (board M3Signing: "not signed by a member",
/// "outside Marco's write access"). A name only from the team's verifier (`refused`).
fn lead(w: &Waiting) -> String {
    match (&w.reason, &w.refused) {
        (Reason::OutsideGrants { .. }, Some(n)) => {
            format!("A newer version, outside {n}'s write access")
        }
        (
            Reason::NoManifest
            | Reason::BadSignature
            | Reason::UnknownDevice
            | Reason::OutsideGrants { .. },
            _,
        ) => "A newer version, not signed by a member".to_owned(),
        // The person here comes from this device's own judgement, not the team's: no name.
        (Reason::AccessChangedSince { .. }, _) => {
            "A newer version, signed before its signer's access changed".to_owned()
        }
        (r, _) => {
            let t = reason_text(r, false);
            let mut c = t.chars();
            let first = c.next().map(|f| f.to_lowercase().collect::<String>());
            format!(
                "A newer version ({}{})",
                first.unwrap_or_default(),
                c.as_str()
            )
        }
    }
}

/// "Unverified change waiting" tooltip text for a host: the oldest waiting change that touches it,
/// and how many more do.
pub fn badge_of(ws: &[&Waiting], vault: &str) -> Option<Badge> {
    let w = ws.first()?;
    let more = match ws.len() - 1 {
        0 => String::new(),
        1 => " 1 more change to this host waits too.".to_owned(),
        n => format!(" {n} more changes to this host wait too."),
    };
    Some(Badge {
        text: format!(
            "{}: {}. Hopkeel keeps using the trusted version.{more} Review in {vault} › Changes.",
            lead(w),
            w.text
        ),
        waiting: u32::try_from(ws.len()).unwrap_or(u32::MAX),
    })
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
                        m.name.clone()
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
    /// "Priya (2 devices), You": the admin devices this device pinned on first use, by person.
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
    /// Per vault with a remote, the hosts its waiting changes touch. Read outside the state lock
    /// (a read-only open of the repo) and kept until the last fetch or the trust state changes, so
    /// a host list costs one lookup per vault. Never fails: a vault it can't read badges nothing.
    pub fn waiting(&self) -> HashMap<EntityId, Arc<Vec<Waiting>>> {
        let snap: Vec<(EntityId, PathBuf, Key)> = self
            .with(|u| {
                Ok(u.vaults
                    .iter()
                    .filter_map(|o| {
                        let trust = o.trust.clone()?;
                        let tip = o.vault.store()?.get_ref(INCOMING).ok()?;
                        Some((o.vault.id(), o.path.clone(), (tip, trust)))
                    })
                    .collect())
            })
            .unwrap_or_default();
        let mut out = HashMap::new();
        for (id, path, key) in snap {
            let cached = guard(&self.badges.0)
                .get(&id)
                .filter(|(k, _)| *k == key)
                .map(|(_, w)| w.clone());
            let w = match cached {
                Some(w) => w,
                None => {
                    let w = Arc::new(
                        GitStore::open(&path)
                            .and_then(|st| waiting_hosts(&st, &key.1))
                            .unwrap_or_default(),
                    );
                    guard(&self.badges.0).insert(id, (key, w.clone()));
                    w
                }
            };
            out.insert(id, w);
        }
        guard(&self.badges.0).retain(|id, _| out.contains_key(id));
        out
    }

    pub fn commit_signing(&self) -> Result<CommitSigningDto> {
        self.with(|u| {
            let k = u.keys.signing_public_key();
            let me = u.keys.person();
            let algorithm = match k.algorithm() {
                ssh_key::Algorithm::Ed25519 => "ed25519".to_owned(),
                a => a.as_str().to_owned(),
            };
            Ok(CommitSigningDto {
                algorithm,
                fingerprint: k.fingerprint(HashAlg::Sha256).to_string(),
                vaults: u
                    .vaults
                    .iter()
                    .filter(|o| o.vault.is_team())
                    .filter_map(|o| {
                        let t = o.trust.as_ref()?;
                        Some(TrustedAdminsDto {
                            vault_id: o.vault.id().to_string(),
                            vault: o.vault.name().to_owned(),
                            admins: admins_text(o.vault.policy(), &t.admins, me),
                        })
                    })
                    .collect(),
            })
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

#[cfg(test)]
mod lead_tests {
    use super::*;

    fn w(reason: Reason, refused: Option<&str>) -> Waiting {
        Waiting {
            host: "h".into(),
            change: ChangeId("0".repeat(40)),
            reason,
            refused: refused.map(str::to_owned),
            text: "address set to 10.20.1.50".into(),
        }
    }

    /// A badge names a member only from `refused` (the team's verifier), never from the reason.
    #[test]
    fn badge_names_only_whom_the_team_verifier_refused() {
        let outside = || Reason::OutsideGrants {
            person: "Marco".into(),
            path: "hosts/edge.toml".into(),
        };
        let text = |x: &Waiting| badge_of(&[x], "Platform team").unwrap().text;
        let unconfirmed = text(&w(outside(), None));
        assert!(
            unconfirmed.starts_with("A newer version, not signed by a member: "),
            "{unconfirmed}"
        );
        assert!(!unconfirmed.contains("Marco"));
        assert_eq!(
            text(&w(outside(), Some("Marco"))),
            "A newer version, outside Marco's write access: address set to 10.20.1.50. \
             Hopkeel keeps using the trusted version. Review in Platform team › Changes."
        );
        let changed = text(&w(
            Reason::AccessChangedSince {
                person: "Marco".into(),
            },
            None,
        ));
        assert!(!changed.contains("Marco"), "{changed}");
    }
}
