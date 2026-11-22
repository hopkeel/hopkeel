//! Commit signing (§6.5, board M3Signing): the shield badge on a host an unverified change waiting
//! for review touches (or uses something it touches), and Settings › Security › Commit signing
//! (this device's signing key and each team vault's trusted admins). Badges come from the same
//! pending set as Vault › Changes, read outside the state lock and kept per vault until the last
//! fetch, the trusted head or the acceptances change. A badge names a member only when the team's
//! verifier finds their signature valid; it never holds a secret value or ciphertext.
use std::collections::hash_map::DefaultHasher;
use std::collections::HashMap;
use std::hash::{Hash, Hasher};
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

use hopkeel_core::change::summary::bounded;
use hopkeel_core::change::waiting::{waiting_hosts, words, Part, Waiting, WaitingSet};
use hopkeel_core::change::Signer;
use hopkeel_core::model::EntityId;
use hopkeel_core::policy::Policy;
use hopkeel_core::store::{self as history, ChangeId};
use hopkeel_core::sync::INCOMING;
use hopkeel_core::verify::{Reason, TeamView, TrustState};
use serde::Serialize;
use specta::Type;
use ssh_key::HashAlg;
use tauri::State;

use super::changes::reason_text;
use crate::error::Result;
use crate::state::{blocking, guard, AppState, OpenVault};

/// What a vault's badges were read at: the last fetch, the trusted head, a hash of this device's
/// acceptances and the vault's name (in the text). Cheap to take under the state lock.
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

/// One vault's badges by host, with what they were read at.
type Entry = (Key, Arc<HashMap<String, Badge>>);

/// Per vault, its host badges. Lock and removing a vault drop them and move the generation, so a
/// computation started before either is never kept.
#[derive(Default)]
pub struct Badges {
    pub(crate) map: Mutex<HashMap<EntityId, Entry>>,
    generation: AtomicU64,
}

impl Badges {
    pub fn clear(&self) {
        self.generation.fetch_add(1, Ordering::SeqCst);
        guard(&self.map).clear();
    }

    pub fn forget(&self, id: EntityId) {
        self.generation.fetch_add(1, Ordering::SeqCst);
        guard(&self.map).remove(&id);
    }

    fn generation(&self) -> u64 {
        self.generation.load(Ordering::SeqCst)
    }

    /// Keeps `entry` only if nothing dropped the badges since `generation` was read.
    fn keep(&self, generation: u64, id: EntityId, entry: Entry) -> bool {
        let mut m = guard(&self.map);
        if self.generation() != generation {
            return false;
        }
        m.insert(id, entry);
        true
    }
}

/// A host row's badge: the tooltip text and how many waiting changes touch the host.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Badge {
    pub text: String,
    pub waiting: u32,
}

/// Who the change is by, as a badge may say it (board M3Signing: "not signed by a member",
/// "outside Marco's write access"). A name only from the team's verifier (`refused`).
fn lead(w: &Waiting) -> String {
    let Some(reason) = &w.reason else {
        return "A newer version waits for review".to_owned();
    };
    match (reason, &w.refused) {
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

/// "Unverified change waiting" tooltip text for a host: what all its waiting changes do, most
/// important first (I-A: a later change's security-relevant part is never pushed out by an
/// earlier one), under the lead they share, and how many there are.
pub fn badge_of(ws: &[&Waiting], vault: &str) -> Option<Badge> {
    let w = ws.first()?;
    let first = lead(w);
    let lead = if ws.iter().all(|x| lead(x) == first) {
        first
    } else {
        "Newer versions wait for review".to_owned()
    };
    let parts: Vec<Part> = ws.iter().flat_map(|x| x.parts.iter().cloned()).collect();
    let more = match ws.len() - 1 {
        0 => String::new(),
        1 => " 2 changes to this host wait.".to_owned(),
        n => format!(" {} changes to this host wait.", n + 1),
    };
    Some(Badge {
        text: format!(
            "{lead}: {}. Hopkeel keeps using the trusted version.{more} Review in {} › Changes.",
            words(&parts),
            bounded(vault, 60)
        ),
        waiting: u32::try_from(ws.len()).unwrap_or(u32::MAX),
    })
}

/// A vault's badges by host, worded once.
fn by_host(set: &WaitingSet, vault: &str) -> HashMap<String, Badge> {
    let mut hosts: HashMap<&str, Vec<&Waiting>> = HashMap::new();
    for w in &set.hosts {
        hosts.entry(w.host.as_str()).or_default().push(w);
    }
    hosts
        .into_iter()
        .filter_map(|(h, ws)| Some((h.to_owned(), badge_of(&ws, vault)?)))
        .collect()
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
    /// Per vault with a remote, its host badges. Read outside the state lock (a read-only open of
    /// the repo) and kept until the vault's [`Key`] moves, so a host list costs one lookup per
    /// vault. Never fails: a vault it can't read badges nothing this time, and a failed or
    /// partial read is never kept.
    pub fn waiting(&self) -> HashMap<EntityId, Arc<HashMap<String, Badge>>> {
        let generation = self.badges.generation();
        let mut out = HashMap::new();
        let mut misses: Vec<(EntityId, PathBuf, Key, TrustState)> = vec![];
        // This device's keys, which the verifier opens sealed files with (none while locked).
        let keys = self.with(|u| Ok(u.keys.clone())).ok();
        let _ = self.with(|u| {
            let mut m = guard(&self.badges.map);
            m.retain(|id, _| u.vaults.get(*id).is_some());
            for o in u.vaults.iter() {
                let (Some(key), Some(t)) = (Key::of(o), o.trust.as_ref()) else {
                    continue;
                };
                let id = o.vault.id();
                match m.get(&id).filter(|(k, _)| *k == key) {
                    Some((_, b)) => {
                        out.insert(id, b.clone());
                    }
                    None => misses.push((id, o.path.clone(), key, t.clone())),
                }
            }
            Ok(())
        });
        for (id, path, key, trust) in misses {
            #[cfg(test)]
            if self
                .hooks
                .fail_badges
                .load(std::sync::atomic::Ordering::SeqCst)
            {
                continue;
            }
            // A read that fails is tried once more, then not kept (the next list tries again).
            let opener = keys.as_ref().map(|k| k.device_identity());
            let read = || history::open(&path).and_then(|st| waiting_hosts(&*st, &trust, opener));
            let Ok(set) = read().or_else(|_| read()) else {
                continue;
            };
            #[cfg(test)]
            let set = WaitingSet {
                partial: set.partial || self.hooks.partial_badges.load(Ordering::SeqCst),
                ..set
            };
            let b = Arc::new(by_host(&set, &key.name));
            #[cfg(test)]
            if let Some(f) = guard(&self.hooks.before_keep_badges).clone() {
                f();
            }
            // A partial read (one change that can't be read) is kept too: rereading can't help
            // until the key moves (a new fetch, head or acceptance), and every list would redo it.
            self.badges.keep(generation, id, (key, b.clone()));
            out.insert(id, b);
        }
        out
    }

    /// The vault's review token after a round (see [`Key::token`]); empty without a remote.
    pub fn review_token(&self, id: EntityId) -> String {
        self.with(|u| Ok(u.vaults.get(id).and_then(Key::of).map(|k| k.token())))
            .ok()
            .flatten()
            .unwrap_or_default()
    }

    pub fn commit_signing(&self) -> Result<CommitSigningDto> {
        // The pins and names are read under the lock; the team's head policy outside it.
        let keys = self.with(|u| Ok(u.keys.clone()))?;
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
                    let policy = history::open(&path).ok().and_then(|st| {
                        TeamView::new(&*st, &t, Some(keys.device_identity()))
                            .team_policy(&*st)
                            .ok()
                            .flatten()
                    });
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

#[cfg(test)]
mod lead_tests {
    use super::*;

    fn w(reason: Reason, refused: Option<&str>) -> Waiting {
        Waiting {
            host: "h".into(),
            change: Some(ChangeId("0".repeat(40))),
            reason: Some(reason),
            refused: refused.map(str::to_owned),
            parts: vec![(0, "address set to 10.20.1.50".into())],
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
