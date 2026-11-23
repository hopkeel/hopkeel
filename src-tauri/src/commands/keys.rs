//! The Keychain: SSH keys stored sealed in the vault. Private key material is never returned.
//!
//! **Install** (`install_key`) appends a key's public line to `~/.ssh/authorized_keys` on chosen
//! hosts, each reached the usual way (`route`: its own identity, strict host-key checking).
//!
//! **Rotate** (`rotate_key`) replaces a key everywhere it is used, never changing what it may do.
//! The hosts are those whose identity uses the old key; if any of them does not resolve (a
//! dangling or cyclic jump) the whole rotation is refused up front (`Conflict`). The old key keeps
//! working on all of them until every one has proven the new key. Per run:
//!
//! ```text
//! Generate ──fail──▶ every host Failed                       (vault untouched)
//!    │ new key in memory only, never sent to the UI or logged
//!    ▼
//! Install+Verify, ≤4 hosts at once, per host:
//!    Queued → Connecting → Installing → Verifying → Verified | Failed
//!    (Installing first reads authorized_keys: a line for the old key with options (from=,
//!     restrict, command=, …) fails the host before anything is written, since the new plain
//!     line would widen access. Verifying = a fresh dial of the host's last hop with the new key
//!     alone: `dial_fresh` → `ConnectionPool::connect_fresh`, never a pooled connection or the
//!     agent; it also drains and saves host keys the pool collected meanwhile.)
//!    │ any host not Verified, or cancelled (cancel_run / lock) ──▶ best effort: the new line is
//!    │   removed from every host it was added to; then Verified hosts → NotSwitched
//!    │   (vault untouched; the private key is dropped)
//!    ▼
//! Commit: `keys::rotate_commit`, ONE vault commit: seal the new key and switch every identity
//!    using the old key, refused if a host now using it (resolvable or not) was not verified
//!    │ refused or locked ──▶ same cleanup, Verified hosts → NotSwitched (vault untouched)
//!    ▼
//! Remove, ≤4 hosts at once, per host (now signing in with the new key):
//!    Connecting → Removing → Rotated { old_removed } | RemoveFailed
//!    A removal failure or cancel is reported per host and never rolls back the commit; the old
//!    line then stays and the old key still signs in there.
//! ```
//!
//! Every run ends with `KeyEvent::Finished`. A cancel lands between awaits: a remote step that
//! had already run on the server (a line appended or removed) can still be reported as failed
//! or cancelled.
use std::collections::HashMap;
use std::future::Future;

use hopkeel_core::import::ssh_config;
use hopkeel_core::keys::{self, KeyKind, NewKey};
use hopkeel_core::keys_install::{self, InstallOutcome};
use hopkeel_core::model::{AuthMethod, EntityId, SshKey};
use hopkeel_core::ssh::known_hosts::fingerprint;
use hopkeel_core::vault::Vault;
use hopkeel_core::CoreError;
use secrecy::SecretString;
use serde::{Deserialize, Serialize};
use specta::Type;
use std::sync::Arc;
use tauri::ipc::Channel;
use tauri::{AppHandle, State};
use tokio::sync::{watch, Semaphore};
use tokio::task::JoinSet;

use super::run::{check_hosts, RunEnd, PARALLEL};
use super::session::{AppEmitter, Sink};
use super::vault::ImportReportDto;
use crate::error::{AppError, Result};
use crate::state::{blocking, guard, parse_id, AppState, Emitter, RouteTarget, Unlocked};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize, Type)]
#[serde(rename_all = "lowercase")]
pub enum KeyType {
    #[default]
    Ed25519,
    Rsa4096,
    Ecdsa256,
}

#[derive(Debug, Clone, Serialize, Type)]
pub struct KeySummary {
    pub id: String,
    pub label: String,
    pub key_type: String,
    pub fingerprint: String,
    pub has_passphrase: bool,
    pub vault_id: String,
    /// Identity ids that use this key.
    pub used_by: Vec<String>,
    /// Hosts whose resolved identity uses this key: what a rotation installs on.
    pub hosts: u32,
    /// YYYY-MM-DD.
    pub created: String,
}

fn secret(s: Option<String>) -> Option<SecretString> {
    s.filter(|s| !s.is_empty()).map(SecretString::from)
}

/// `vid` is the vault holding `k`.
fn summary(u: &Unlocked, vid: EntityId, k: &SshKey) -> Result<KeySummary> {
    let v = u.vaults.vault(vid)?;
    Ok(KeySummary {
        id: k.id.to_string(),
        label: k.label.clone(),
        key_type: k.key_type.clone(),
        fingerprint: ssh_key_fingerprint(&k.public_key),
        // Recorded when the key was stored: listing never decrypts.
        has_passphrase: k.encrypted || k.passphrase.is_some(),
        vault_id: vid.to_string(),
        used_by: used_by(v, k.id),
        hosts: u32::try_from(keys::hosts_using_key(v, k.id).len()).unwrap_or(u32::MAX),
        created: k.created.clone(),
    })
}

fn ssh_key_fingerprint(line: &str) -> String {
    ssh_key::PublicKey::from_openssh(line)
        .map(|k| fingerprint(&k))
        .unwrap_or_else(|_| "<unparseable key>".into())
}

fn used_by(v: &Vault, id: EntityId) -> Vec<String> {
    v.identities()
        .filter(|i| i.auth == AuthMethod::Key { key: id })
        .map(|i| i.id.to_string())
        .collect()
}

/// The open vault the UI named for a new key.
fn check_vault(u: &Unlocked, vault_id: &str) -> Result<EntityId> {
    let id = parse_id(vault_id)?;
    u.vaults.vault(id)?;
    Ok(id)
}

/// The key and the vault holding it.
fn key(u: &Unlocked, id: EntityId) -> Result<(EntityId, SshKey)> {
    u.vaults
        .find_key(id)?
        .map(|(v, k)| (v, k.clone()))
        .ok_or_else(|| AppError::not_found("key"))
}

impl AppState {
    pub fn list_keys(&self) -> Result<Vec<KeySummary>> {
        self.with(|u| {
            u.vaults
                .iter()
                .flat_map(|o| o.vault.keys().map(move |k| (o.vault.id(), k)))
                .map(|(v, k)| summary(u, v, k))
                .collect()
        })
    }

    pub fn generate_key(
        &self,
        label: String,
        key_type: Option<KeyType>,
        passphrase: Option<String>,
        vault_id: String,
    ) -> Result<KeySummary> {
        let passphrase = secret(passphrase);
        let kind = kind(key_type);
        self.with(|u| check_vault(u, &vault_id))?;
        // Outside the state lock: RSA-4096 generation takes seconds.
        let new = keys::generate(kind, &label, passphrase)?;
        self.with(|u| {
            let vid = check_vault(u, &vault_id)?;
            let k = keys::add_key(u.vaults.vault_mut(vid)?, &u.keys, &label, new)?;
            summary(u, vid, &k)
        })
    }

    /// Exactly one of `pem` (key text) or `path` (a file the user picked).
    pub fn import_key(
        &self,
        label: String,
        pem: Option<String>,
        path: Option<String>,
        passphrase: Option<String>,
        vault_id: String,
    ) -> Result<KeySummary> {
        self.with(|u| check_vault(u, &vault_id))?;
        let text = match (pem, path) {
            (Some(p), None) => SecretString::from(p),
            // Read in core, which refuses symlinks and non-regular files.
            (None, Some(path)) => keys::read_key_file(std::path::Path::new(&path))?,
            _ => return Err(AppError::invalid("give either pem or path")),
        };
        let passphrase = secret(passphrase);
        self.with(|u| {
            let vid = check_vault(u, &vault_id)?;
            let k = keys::import_key(u.vaults.vault_mut(vid)?, &u.keys, &label, text, passphrase)?;
            summary(u, vid, &k)
        })
    }

    pub fn import_ssh_dir(&self, vault_id: String) -> Result<ImportReportDto> {
        let vid = parse_id(&vault_id)?;
        self.with(|u| {
            let v = u.vaults.vault_mut(vid)?;
            Ok(ssh_config::import_ssh_dir(&self.paths.ssh_dir, v, &u.keys)?.into())
        })
    }

    pub fn public_key(&self, id: String) -> Result<String> {
        let id = parse_id(&id)?;
        self.with(|u| Ok(key(u, id)?.1.public_key))
    }

    pub fn rename_key(&self, id: String, label: String) -> Result<KeySummary> {
        let id = parse_id(&id)?;
        self.with(|u| {
            let (vid, mut k) = key(u, id)?;
            k.label = label;
            k.slug = String::new();
            u.vaults.vault_mut(vid)?.put_key(k)?;
            summary(u, vid, &key(u, id)?.1)
        })
    }

    /// `old` None uses the stored passphrase (if any); `new` None removes the passphrase.
    pub fn change_key_passphrase(
        &self,
        id: String,
        old: Option<String>,
        new: Option<String>,
    ) -> Result<KeySummary> {
        let id = parse_id(&id)?;
        let (old, new) = (secret(old), secret(new));
        self.with(|u| {
            let vid = u.vaults.owner(id)?;
            let k = keys::change_passphrase(u.vaults.vault_mut(vid)?, &u.keys, id, old, new)?;
            summary(u, vid, &k)
        })
    }

    /// Removes the key and its sealed secrets in one commit.
    pub fn delete_key(&self, id: String) -> Result<()> {
        let id = parse_id(&id)?;
        self.with(|u| {
            let (vid, k) = key(u, id)?;
            if !used_by(u.vaults.vault(vid)?, id).is_empty() {
                return Err(AppError::new(
                    "KeyInUse",
                    "an identity uses this key; change it first",
                ));
            }
            u.vaults.vault_mut(vid)?.batch(
                |_: &()| format!("key: delete {}", k.slug),
                |v| {
                    v.delete_key(id)?;
                    v.delete_secret(k.secret)?;
                    if let Some(p) = k.passphrase {
                        v.delete_secret(p)?;
                    }
                    Ok(())
                },
            )?;
            Ok(())
        })
    }
}

/// One host's place in an install or a rotation (module doc). Ends in `Added`, `AlreadyPresent`,
/// `Rotated`, `NotSwitched`, `RemoveFailed` or `Failed`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Type)]
#[serde(tag = "type", content = "data")]
pub enum KeyStep {
    Queued,
    Connecting,
    /// Adding the public line to `authorized_keys`.
    Installing,
    /// Signing in with the new key alone on a fresh connection.
    Verifying,
    /// The new key works here; waiting for the other hosts before switching.
    Verified,
    /// Identities switched; removing the old key's line.
    Removing,
    /// Install: the line was added.
    Added,
    /// Install: the exact line was already there.
    AlreadyPresent,
    /// Rotation done here. `old_removed` false: no line for the old key was found.
    Rotated {
        old_removed: bool,
    },
    /// Verified, but the rotation stopped (reason) before switching: the old key still works here.
    NotSwitched(String),
    /// Identities switched, but the old line could not be removed (reason); it still signs in here.
    RemoveFailed(String),
    /// A rotation from Credentials to rotate: identities switched and shared, the old line left
    /// in place for now (`remove_old_key` takes it off); the old key still signs in here.
    Switched,
    /// Could not connect, install or verify (reason). In a rotation nothing was switched.
    Failed(String),
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Type)]
pub struct HostStep {
    pub host_id: String,
    pub step: KeyStep,
}

/// What an install or rotation run sends: each host's steps, then `Finished` once, last.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Type)]
#[serde(tag = "type", content = "data")]
pub enum KeyEvent {
    Step(HostStep),
    /// The run's own last step failed after the hosts (why); sent before `Finished`.
    Failed(String),
    Finished,
}

/// The key a rotation generates. No `Debug`: it carries the passphrase (RS-10).
#[derive(Deserialize, Type)]
pub struct NewKeyForm {
    /// 1–128 characters.
    pub label: String,
    /// Defaults to ed25519.
    pub key_type: Option<KeyType>,
    /// Encrypts the stored key; sealed beside it.
    pub passphrase: Option<String>,
}

const LABEL_MAX: usize = 128;

fn kind(t: Option<KeyType>) -> KeyKind {
    match t.unwrap_or_default() {
        KeyType::Ed25519 => KeyKind::Ed25519,
        KeyType::Rsa4096 => KeyKind::Rsa4096,
        KeyType::Ecdsa256 => KeyKind::Ecdsa256,
    }
}

fn step(host: &str, step: KeyStep) -> KeyEvent {
    KeyEvent::Step(HostStep {
        host_id: host.to_owned(),
        step,
    })
}

/// Longest options text quoted back from a remote authorized_keys line.
const OPTIONS_SHOWN: usize = 200;

/// An authorized_keys options field's names only (`command, from, no-pty`): a `command="…"`
/// or `environment="…"` value may hold a secret (M10).
fn option_names(opts: &str) -> String {
    let (mut names, mut cur, mut quoted, mut value) = (vec![], String::new(), false, false);
    let mut chars = opts.chars();
    while let Some(c) = chars.next() {
        match c {
            // `\"` inside a quoted value is part of it, not its end.
            '\\' if quoted => {
                chars.next();
            }
            '"' => quoted = !quoted,
            ',' if !quoted => {
                names.push(std::mem::take(&mut cur));
                value = false;
            }
            '=' if !quoted => value = true,
            _ if !value && !quoted => cur.push(c),
            _ => {}
        }
    }
    names.push(cur);
    names.retain(|n| !n.is_empty());
    names.join(", ").chars().take(OPTIONS_SHOWN).collect()
}

/// The reason alone, as a host row shows it.
fn reason(e: CoreError) -> String {
    match e {
        CoreError::Ssh(m) => m,
        CoreError::Timeout => "No answer in time".into(),
        e => AppError::from(e).message,
    }
}

/// Task 13's run shape: at most `PARALLEL` hosts at once, each reporting `Connecting` once it has a
/// slot; `stop` changing or closing ends every unfinished host with `fail("Cancelled")`, a panic
/// ends only its host with `fail("internal error")`. Every host's last step is sent and returned.
async fn each_host<F, Fut>(
    hosts: &[String],
    stop: &watch::Receiver<()>,
    sink: &Sink<KeyEvent>,
    fail: fn(String) -> KeyStep,
    one: F,
) -> Vec<(String, KeyStep)>
where
    F: Fn(String) -> Fut,
    Fut: Future<Output = KeyStep> + Send + 'static,
{
    let gate = Arc::new(Semaphore::new(PARALLEL));
    let mut tasks = JoinSet::new();
    let mut ids = HashMap::new();
    for h in hosts {
        let (gate, sink, mut stop) = (gate.clone(), sink.clone(), stop.clone());
        let (host, work) = (h.clone(), one(h.clone()));
        let task = tasks.spawn(async move {
            let run = async {
                // Never closed, so the permit always comes.
                let _slot = gate.acquire().await;
                sink(step(&host, KeyStep::Connecting));
                work.await
            };
            let end = tokio::select! {
                s = run => s,
                _ = stop.changed() => fail("Cancelled".into()),
            };
            (host, end)
        });
        ids.insert(task.id(), h.clone());
    }
    let mut out = Vec::with_capacity(hosts.len());
    while let Some(done) = tasks.join_next_with_id().await {
        let (h, end) = match done {
            Ok((_, r)) => r,
            Err(e) => match ids.get(&e.id()) {
                Some(h) => (h.clone(), fail("internal error".into())),
                None => continue,
            },
        };
        sink(step(&h, end.clone()));
        out.push((h, end));
    }
    out
}

impl AppState {
    /// Installs key `key_id`'s public line on `host_ids` (1–200 distinct); returns the run id at
    /// once (`cancel_run` stops it); every host's steps go to `sink`.
    pub fn install_key(
        self: &Arc<Self>,
        emitter: Arc<dyn Emitter>,
        key_id: String,
        host_ids: Vec<String>,
        sink: Sink<KeyEvent>,
    ) -> Result<String> {
        let id = parse_id(&key_id)?;
        let hosts = check_hosts(host_ids)?;
        let line = self.with(|u| Ok(key(u, id)?.1.public_key))?;
        let line: Arc<str> = keys_install::canonical(&line)?.into();
        let (run_id, stop) = self.start_run()?;
        let state = self.clone();
        let end = RunEnd {
            state: self.clone(),
            id: run_id.clone(),
            last: Some((sink.clone(), KeyEvent::Finished)),
        };
        tokio::spawn(async move {
            let _end = end;
            for h in &hosts {
                sink(step(h, KeyStep::Queued));
            }
            each_host(&hosts, &stop, &sink, KeyStep::Failed, |h| {
                let (state, emitter, line, sink) =
                    (state.clone(), emitter.clone(), line.clone(), sink.clone());
                async move {
                    let routed = match state.route(emitter, RouteTarget::Host(h.clone())).await {
                        Ok(r) => r,
                        Err(e) => return KeyStep::Failed(e.message),
                    };
                    sink(step(&h, KeyStep::Installing));
                    match keys_install::install(&routed.conn, &line).await {
                        Ok(InstallOutcome::Added) => KeyStep::Added,
                        Ok(InstallOutcome::AlreadyPresent) => KeyStep::AlreadyPresent,
                        Err(e) => KeyStep::Failed(reason(e)),
                    }
                }
            })
            .await;
        });
        Ok(run_id)
    }

    /// Rotates key `key_id` to a new key made from `form` on every host using it (module doc);
    /// returns the run id at once.
    #[cfg(test)]
    pub fn rotate_key(
        self: &Arc<Self>,
        emitter: Arc<dyn Emitter>,
        key_id: String,
        form: NewKeyForm,
        sink: Sink<KeyEvent>,
    ) -> Result<String> {
        self.rotate_key_for(emitter, key_id, form, None, sink)
    }

    /// [`AppState::rotate_key`]; with `removal` (a Credentials to rotate list naming this key),
    /// the commit also records the new key on that item and the run stops there (`Switched`):
    /// the old key comes off its hosts later, with `remove_old_key`.
    pub fn rotate_key_for(
        self: &Arc<Self>,
        emitter: Arc<dyn Emitter>,
        key_id: String,
        form: NewKeyForm,
        removal: Option<String>,
        sink: Sink<KeyEvent>,
    ) -> Result<String> {
        let old = parse_id(&key_id)?;
        let removal = removal.as_deref().map(parse_id).transpose()?;
        let label = form.label.trim().to_owned();
        if label.is_empty() || label.chars().count() > LABEL_MAX {
            return Err(AppError::invalid(format!(
                "the key name must be 1 to {LABEL_MAX} characters"
            )));
        }
        let (old_line, hosts) = self.with(|u| {
            let (vid, k) = key(u, old)?;
            let v = u.vaults.vault(vid)?;
            // Before any server is touched: a rotation ends in a new sealed key (review M5).
            v.check_secrets_writable()?;
            // The list item, found by where it sits (a passphrase change gives the key text a new
            // id), and its mark target, known before any server is touched (review round 1, I3).
            let item = match removal {
                Some(r) => {
                    let item = v
                        .rotation_item_for_key(r, old)?
                        .ok_or_else(|| AppError::not_found("this key on that list"))?;
                    if let Some(why) = v.may_mark_rotated(r, item.secret)? {
                        return Err(AppError::new("Forbidden", why));
                    }
                    Some((r, item.secret))
                }
                None => None,
            };
            let hosts = keys::hosts_using_key(v, old);
            let broken: Vec<String> = hosts
                .iter()
                .filter(|h| v.resolve_host(**h).is_err())
                .filter_map(|h| v.host(*h).map(|x| x.label.clone()))
                .collect();
            if !broken.is_empty() {
                return Err(AppError::new(
                    "Conflict",
                    format!(
                        "These hosts use this key but can't be reached as configured: {}. Fix them first.",
                        broken.join(", ")
                    ),
                ));
            }
            Ok(((k.public_key, item), hosts))
        })?;
        let (old_line, removal) = old_line;
        let old_line: Arc<str> = keys_install::canonical(&old_line)?.into();
        let (run_id, stop) = self.start_run()?;
        let state = self.clone();
        let end = RunEnd {
            state: self.clone(),
            id: run_id.clone(),
            last: Some((sink.clone(), KeyEvent::Finished)),
        };
        let new = (label, kind(form.key_type), secret(form.passphrase));
        tokio::spawn(async move {
            let _end = end;
            state
                .rotate(emitter, (old, removal), new, old_line, hosts, stop, sink)
                .await;
        });
        Ok(run_id)
    }

    #[expect(
        clippy::too_many_arguments,
        reason = "the spawned body of rotate_key; each argument is one input it validated"
    )]
    async fn rotate(
        self: &Arc<Self>,
        emitter: Arc<dyn Emitter>,
        (old, removal): (EntityId, Option<(EntityId, EntityId)>),
        (label, kind, passphrase): (String, KeyKind, Option<SecretString>),
        old_line: Arc<str>,
        hosts: Vec<EntityId>,
        stop: watch::Receiver<()>,
        sink: Sink<KeyEvent>,
    ) {
        let ids: Vec<String> = hosts.iter().map(ToString::to_string).collect();
        for h in &ids {
            sink(step(h, KeyStep::Queued));
        }
        let fail_all = |why: String| {
            for h in &ids {
                sink(step(h, KeyStep::Failed(why.clone())));
            }
        };
        // Off the async runtime: RSA-4096 generation takes seconds (RS-11).
        let l = label.clone();
        let new = match blocking(self, move |_| Ok(keys::generate(kind, &l, passphrase)?)).await {
            Ok(n) => Arc::new(n),
            Err(e) => return fail_all(e.message),
        };
        let new_line: Arc<str> = match keys_install::canonical(new.public()) {
            Ok(l) => l.into(),
            Err(e) => return fail_all(reason(e)),
        };

        // Steps 1–2: install the new line and verify the new key, host by host.
        let added: Arc<std::sync::Mutex<Vec<String>>> = Arc::default();
        let phase1 = each_host(&ids, &stop, &sink, KeyStep::Failed, |h| {
            let (state, emitter, sink, added) =
                (self.clone(), emitter.clone(), sink.clone(), added.clone());
            let (old_line, line, new) = (old_line.clone(), new_line.clone(), new.clone());
            async move {
                let lines = (&*old_line, &*line);
                state
                    .install_verify(emitter, h, lines, &new, &sink, &added)
                    .await
            }
        })
        .await;
        let verified: Vec<EntityId> = phase1
            .iter()
            .filter(|(_, s)| *s == KeyStep::Verified)
            .filter_map(|(h, _)| parse_id(h).ok())
            .collect();
        #[cfg(test)]
        self.park("before_commit").await;

        // Step 3: one commit, only when every host verified and nothing cancelled.
        let commit = if !matches!(stop.has_changed(), Ok(false)) {
            Err("Cancelled".to_owned())
        } else if verified.len() != hosts.len() {
            Err("Another host failed; nothing was switched".to_owned())
        } else {
            let new = NewKey::clone(&new);
            blocking(self, move |s| {
                s.with(|u| {
                    let vid = u.vaults.owner(old)?;
                    let (v, ks) = (u.vaults.vault_mut(vid)?, &u.keys);
                    let Some((r, secret)) = removal else {
                        return Ok(keys::rotate_commit(v, ks, old, &label, new, &verified)?);
                    };
                    // One change: the switch and the item's link to the new key.
                    Ok(v.batch(
                        |k: &SshKey| format!("key: rotate to {}", k.slug),
                        |v| {
                            let k = keys::rotate_commit(v, ks, old, &label, new, &verified)?;
                            v.mark_key_replaced(r, secret, k.id)?;
                            Ok(k)
                        },
                    )?)
                })
            })
            .await
            .map(drop)
            .map_err(|e| e.message)
        };
        drop(new);
        if let Err(why) = commit {
            // Best effort, not cancellable: the new line is useless now, so take it off again.
            let added = std::mem::take(&mut *guard(&added));
            let (_keep, never) = watch::channel(());
            let quiet: Sink<KeyEvent> = Arc::new(|_| {});
            each_host(&added, &never, &quiet, KeyStep::Failed, |h| {
                let (state, emitter, line) = (self.clone(), emitter.clone(), new_line.clone());
                async move {
                    if let Ok(r) = state.route(emitter, RouteTarget::Host(h)).await {
                        let _ = keys_install::remove(&r.conn, &line).await;
                    }
                    KeyStep::Queued
                }
            })
            .await;
            for (h, s) in &phase1 {
                if *s == KeyStep::Verified {
                    sink(step(h, KeyStep::NotSwitched(why.clone())));
                }
            }
            return;
        }
        #[cfg(test)]
        self.park("after_commit").await;
        if removal.is_some() {
            for h in &ids {
                sink(step(h, KeyStep::Switched));
            }
            return;
        }
        self.remove_line(emitter, &ids, &stop, &sink, old_line)
            .await;
    }

    /// Steps 4–5 of a rotation: take `old_line` off `ids` (now signing in with the new key); a
    /// failure here never undoes the switch.
    async fn remove_line(
        self: &Arc<Self>,
        emitter: Arc<dyn Emitter>,
        ids: &[String],
        stop: &watch::Receiver<()>,
        sink: &Sink<KeyEvent>,
        old_line: Arc<str>,
    ) -> Vec<(String, KeyStep)> {
        each_host(ids, stop, sink, KeyStep::RemoveFailed, |h| {
            let (state, emitter, line, sink) = (
                self.clone(),
                emitter.clone(),
                old_line.clone(),
                sink.clone(),
            );
            async move {
                let routed = match state.route(emitter, RouteTarget::Host(h.clone())).await {
                    Ok(r) => r,
                    Err(e) => return KeyStep::RemoveFailed(e.message),
                };
                sink(step(&h, KeyStep::Removing));
                match keys_install::remove(&routed.conn, &line).await {
                    Ok(old_removed) => KeyStep::Rotated { old_removed },
                    Err(e) => KeyStep::RemoveFailed(reason(e)),
                }
            }
        })
        .await
    }

    /// The last step of a key rotation from Credentials to rotate: takes the old key's line off
    /// every host now using the key that replaced it, then marks the item done when every host
    /// managed. Refused before any server is touched when the item has no new key yet, or this
    /// person may not change the key. Returns the run id at once.
    pub fn remove_old_key(
        self: &Arc<Self>,
        emitter: Arc<dyn Emitter>,
        vault_id: &str,
        removal: &str,
        secret: &str,
        sink: Sink<KeyEvent>,
    ) -> Result<String> {
        let (vid, removal, secret) = (parse_id(vault_id)?, parse_id(removal)?, parse_id(secret)?);
        let (old_line, hosts) = self.with(|u| {
            let v = u.vaults.vault(vid)?;
            let (item, mark) = v
                .rotation_item(removal, secret)?
                .ok_or_else(|| AppError::not_found("credential to rotate"))?;
            let conflict = |m: &str| AppError::new("Conflict", m);
            let new = match mark {
                Some(m) if m.done => return Err(conflict("This credential is already changed.")),
                Some(m) => m.new_key,
                None => None,
            }
            .ok_or_else(|| conflict("Add the new key to the hosts first."))?;
            let old_id = item
                .owner
                .as_deref()
                .and_then(|o| o.strip_prefix("key:"))
                .and_then(|k| k.parse::<EntityId>().ok())
                .ok_or_else(|| AppError::not_found("key"))?;
            let old = v.key(old_id).ok_or_else(|| AppError::not_found("key"))?;
            // Never trust the link blindly (review round 1, I2): a real, other key that every
            // identity switched to, and hosts that sign in with it.
            if new == old_id || v.key(new).is_none() {
                return Err(conflict("The recorded new key isn't a different key in this vault."));
            }
            let in_use = v.identities().any(|i| i.auth == AuthMethod::Key { key: old_id })
                || !keys::hosts_using_key(v, old_id).is_empty();
            if in_use {
                return Err(conflict(
                    "Something still signs in with the old key. Rotate it again from the list first.",
                ));
            }
            let hosts: Vec<String> = keys::hosts_using_key(v, new)
                .iter()
                .map(ToString::to_string)
                .collect();
            if hosts.is_empty() {
                return Err(conflict(
                    "No host signs in with this key, so there's nothing to remove. Mark it changed instead.",
                ));
            }
            if let Some(why) = v.may_mark_rotated(removal, secret)? {
                return Err(AppError::new("Forbidden", why));
            }
            Ok((old.public_key.clone(), hosts))
        })?;
        let old_line: Arc<str> = keys_install::canonical(&old_line)?.into();
        let (run_id, stop) = self.start_run()?;
        let state = self.clone();
        let end = RunEnd {
            state: self.clone(),
            id: run_id.clone(),
            last: Some((sink.clone(), KeyEvent::Finished)),
        };
        tokio::spawn(async move {
            let _end = end;
            for h in &hosts {
                sink(step(h, KeyStep::Queued));
            }
            let ends = state
                .remove_line(emitter, &hosts, &stop, &sink, old_line)
                .await;
            if ends
                .iter()
                .all(|(_, s)| matches!(s, KeyStep::Rotated { .. }))
            {
                // The list shows what is left when it reloads after `Finished`; a failed mark says so.
                let marked = blocking(&state, move |s| {
                    s.with(|u| Ok(u.vaults.vault_mut(vid)?.mark_rotated(removal, secret)?))
                })
                .await;
                if let Err(e) = marked {
                    sink(KeyEvent::Failed(format!(
                        "The old key is off every host, but marking it changed failed: {}",
                        e.message
                    )));
                }
            }
        });
        Ok(run_id)
    }

    /// A test holding the rotation at `at` (`before_commit`, `after_commit`): it is told, then
    /// waits to be released.
    #[cfg(test)]
    pub(crate) async fn park(&self, at: &'static str) {
        let p = guard(&self.hooks.park_at).remove(at);
        if let Some((parked, resume)) = p {
            let _ = parked.send(());
            let _ = resume.await;
        }
    }

    /// Steps 1–2 of a rotation on one host: `(old, new)` canonical lines. A host where the new
    /// line was added goes in `added`.
    async fn install_verify(
        self: &Arc<Self>,
        emitter: Arc<dyn Emitter>,
        host: String,
        (old, line): (&str, &str),
        new: &NewKey,
        sink: &Sink<KeyEvent>,
        added: &std::sync::Mutex<Vec<String>>,
    ) -> KeyStep {
        {
            let routed = match self
                .route(emitter.clone(), RouteTarget::Host(host.clone()))
                .await
            {
                Ok(r) => r,
                Err(e) => return KeyStep::Failed(e.message),
            };
            sink(step(&host, KeyStep::Installing));
            // The new line is plain: installing it beside a restricted old line would widen access.
            match keys_install::restrictions(&routed.conn, old).await {
                Ok(None) => {}
                Ok(Some(opts)) => {
                    let opts = option_names(&opts);
                    return KeyStep::Failed(format!(
                        "The old key has restrictions on this host ({opts}); rotate it by hand"
                    ));
                }
                Err(e) => return KeyStep::Failed(reason(e)),
            }
            match keys_install::install(&routed.conn, line).await {
                Ok(InstallOutcome::Added) => guard(added).push(host.clone()),
                Ok(InstallOutcome::AlreadyPresent) => {}
                Err(e) => return KeyStep::Failed(reason(e)),
            }
        }
        sink(step(&host, KeyStep::Verifying));
        match self.dial_fresh(emitter, &host, new.auth()).await {
            Ok(_) => KeyStep::Verified,
            Err(e) => KeyStep::Failed(format!("The new key was not accepted: {}", e.message)),
        }
    }
}

/// Installs a key's public line on hosts; returns the run id (`cancel_run` stops it). Steps arrive
/// on `on_event`.
#[tauri::command]
#[specta::specta]
pub async fn install_key(
    app: AppHandle,
    state: State<'_, Arc<AppState>>,
    key_id: String,
    host_ids: Vec<String>,
    on_event: Channel<KeyEvent>,
) -> Result<String> {
    state.inner().install_key(
        Arc::new(AppEmitter(app)),
        key_id,
        host_ids,
        Arc::new(move |e| {
            let _ = on_event.send(e);
        }),
    )
}

/// Rotates a key on every host using it; returns the run id (`cancel_run` stops it). `new` is
/// reserved in TypeScript, hence `new_key`.
#[tauri::command]
#[specta::specta]
pub async fn rotate_key(
    app: AppHandle,
    state: State<'_, Arc<AppState>>,
    key_id: String,
    new_key: NewKeyForm,
    removal: Option<String>,
    on_event: Channel<KeyEvent>,
) -> Result<String> {
    state.inner().rotate_key_for(
        Arc::new(AppEmitter(app)),
        key_id,
        new_key,
        removal,
        Arc::new(move |e| {
            let _ = on_event.send(e);
        }),
    )
}

/// The last step of a key rotation from Credentials to rotate: the old key comes off its hosts
/// (`remove_old_key` on the state); returns the run id (`cancel_run` stops it).
#[tauri::command]
#[specta::specta]
pub async fn remove_old_key(
    app: AppHandle,
    state: State<'_, Arc<AppState>>,
    vault_id: String,
    removal: String,
    secret: String,
    on_event: Channel<KeyEvent>,
) -> Result<String> {
    let s = state.inner().clone();
    blocking(state.inner(), move |_| {
        s.remove_old_key(
            Arc::new(AppEmitter(app)),
            &vault_id,
            &removal,
            &secret,
            Arc::new(move |e| {
                let _ = on_event.send(e);
            }),
        )
    })
    .await
}

#[tauri::command]
#[specta::specta]
pub async fn list_keys(state: State<'_, Arc<AppState>>) -> Result<Vec<KeySummary>> {
    blocking(state.inner(), move |s| s.list_keys()).await
}

/// `key_type` defaults to ed25519. A passphrase encrypts the stored key and is itself
/// sealed, so connecting needs no prompt.
#[tauri::command]
#[specta::specta]
pub async fn generate_key(
    state: State<'_, Arc<AppState>>,
    label: String,
    key_type: Option<KeyType>,
    passphrase: Option<String>,
    vault_id: String,
) -> Result<KeySummary> {
    blocking(state.inner(), move |s| {
        s.generate_key(label, key_type, passphrase, vault_id)
    })
    .await
}

#[tauri::command]
#[specta::specta]
pub async fn import_key(
    state: State<'_, Arc<AppState>>,
    label: String,
    pem: Option<String>,
    path: Option<String>,
    passphrase: Option<String>,
    vault_id: String,
) -> Result<KeySummary> {
    blocking(state.inner(), move |s| {
        s.import_key(label, pem, path, passphrase, vault_id)
    })
    .await
}

/// Imports `~/.ssh/id_*` (not `.pub`, not symlinks), skipping keys already present.
#[tauri::command]
#[specta::specta]
pub async fn import_ssh_dir(
    state: State<'_, Arc<AppState>>,
    vault_id: String,
) -> Result<ImportReportDto> {
    blocking(state.inner(), move |s| s.import_ssh_dir(vault_id)).await
}

#[tauri::command]
#[specta::specta]
pub async fn public_key(state: State<'_, Arc<AppState>>, id: String) -> Result<String> {
    blocking(state.inner(), move |s| s.public_key(id)).await
}

#[tauri::command]
#[specta::specta]
pub async fn rename_key(
    state: State<'_, Arc<AppState>>,
    id: String,
    label: String,
) -> Result<KeySummary> {
    blocking(state.inner(), move |s| s.rename_key(id, label)).await
}

/// `new` is reserved in TypeScript, hence the longer argument names.
#[tauri::command]
#[specta::specta]
pub async fn change_key_passphrase(
    state: State<'_, Arc<AppState>>,
    id: String,
    old_passphrase: Option<String>,
    new_passphrase: Option<String>,
) -> Result<KeySummary> {
    blocking(state.inner(), move |s| {
        s.change_key_passphrase(id, old_passphrase, new_passphrase)
    })
    .await
}

/// Refused with `KeyInUse` while an identity uses the key.
#[tauri::command]
#[specta::specta]
pub async fn delete_key(state: State<'_, Arc<AppState>>, id: String) -> Result<()> {
    blocking(state.inner(), move |s| s.delete_key(id)).await
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::commands::hosts::{AuthType, IdentityForm};
    use crate::state::test_support::*;

    /// M10: option values (a forced command, an environment) are never quoted back.
    #[test]
    fn restrictions_show_option_names_only() {
        assert_eq!(
            option_names(
                r#"command="echo s3cret,x=1",environment="T=s3cret",no-pty,from="10.0.0.0/8""#
            ),
            "command, environment, no-pty, from"
        );
        assert_eq!(
            option_names(r#"command="echo \"a,b=s3cret\"",no-pty"#),
            "command, no-pty"
        );
        assert_eq!(option_names(""), "");
    }

    fn vault_id(s: &AppState) -> String {
        s.with(|u| Ok(u.vaults.personal().id().to_string()))
            .unwrap()
    }

    #[tokio::test]
    async fn delete_key_in_use_refused() {
        let (_d, s) = unlocked().await;
        let k = s
            .generate_key("deploy".into(), None, None, vault_id(&s))
            .unwrap();
        let ident = s
            .save_identity(IdentityForm {
                vault_id: pid(&s),
                id: None,
                label: "Deploy".into(),
                username: "deploy".into(),
                auth_type: AuthType::Key,
                password: None,
                key_id: Some(k.id.clone()),
            })
            .unwrap();
        assert_eq!(s.list_keys().unwrap()[0].used_by, vec![ident.clone()]);
        assert_eq!(s.delete_key(k.id.clone()).unwrap_err().kind, "KeyInUse");
        s.save_identity(IdentityForm {
            vault_id: pid(&s),
            id: Some(ident),
            label: "Deploy".into(),
            username: "deploy".into(),
            auth_type: AuthType::Agent,
            password: None,
            key_id: None,
        })
        .unwrap();
        s.delete_key(k.id).unwrap();
        assert!(s.list_keys().unwrap().is_empty());
    }

    fn ed25519(pass: Option<&str>) -> String {
        let k = ssh_key::PrivateKey::random(
            &mut ssh_key::rand_core::OsRng,
            ssh_key::Algorithm::Ed25519,
        )
        .unwrap();
        let k = match pass {
            Some(p) => k.encrypt(&mut ssh_key::rand_core::OsRng, p).unwrap(),
            None => k,
        };
        k.to_openssh(ssh_key::LineEnding::LF).unwrap().to_string()
    }

    #[tokio::test]
    async fn import_key_path_goes_through_core_loader() {
        let (d, s) = state();
        let e = s
            .import_key(
                "k".into(),
                None,
                Some("/nonexistent".into()),
                None,
                "v".into(),
            )
            .unwrap_err();
        assert_eq!(e.kind, "Locked", "locked check before any read");
        let (d2, s) = unlocked().await;
        drop(d);
        let real = d2.path().join("real_key");
        std::fs::write(&real, ed25519(None)).unwrap();
        #[cfg(unix)]
        {
            let link = d2.path().join("link_key");
            std::os::unix::fs::symlink(&real, &link).unwrap();
            let e = s
                .import_key(
                    "k".into(),
                    None,
                    Some(link.display().to_string()),
                    None,
                    vault_id(&s),
                )
                .unwrap_err();
            assert_eq!(e.kind, "InvalidKey", "{}", e.message);
        }
        s.import_key(
            "k".into(),
            None,
            Some(real.display().to_string()),
            None,
            vault_id(&s),
        )
        .unwrap();
    }

    #[tokio::test]
    async fn list_keys_never_decrypts() {
        let (d, s) = unlocked().await;
        let ssh = d.path().join("ssh");
        std::fs::create_dir_all(&ssh).unwrap();
        // Encrypted, imported without its passphrase: only the stored flag knows.
        std::fs::write(ssh.join("id_enc"), ed25519(Some("pw"))).unwrap();
        assert_eq!(s.import_ssh_dir(pv(&s)).unwrap().keys_added, 1);
        std::fs::remove_dir_all(s.paths.vault.join("secrets")).unwrap();
        let keys = s.list_keys().unwrap();
        assert!(keys[0].has_passphrase);
    }

    #[tokio::test]
    async fn keys_flow_never_returns_private_material() {
        let (d, s) = unlocked().await;
        let vid = vault_id(&s);
        assert_eq!(
            s.generate_key("x".into(), None, None, "nope".into())
                .unwrap_err()
                .kind,
            "InvalidInput"
        );
        let k = s
            .generate_key(
                "ecdsa".into(),
                Some(KeyType::Ecdsa256),
                Some("pw".into()),
                vid.clone(),
            )
            .unwrap();
        assert!(k.has_passphrase);
        assert!(k.fingerprint.starts_with("SHA256:"));
        let json = serde_json::to_string(&s.list_keys().unwrap()).unwrap();
        assert!(!json.contains("PRIVATE KEY"));
        assert!(s
            .public_key(k.id.clone())
            .unwrap()
            .starts_with("ecdsa-sha2-nistp256 "));
        let k = s
            .change_key_passphrase(k.id, Some("pw".into()), None)
            .unwrap();
        assert!(!k.has_passphrase);
        assert_eq!(
            s.rename_key(k.id, "renamed".into()).unwrap().label,
            "renamed"
        );

        let e = s
            .import_key("bad".into(), Some("junk".into()), None, None, vid.clone())
            .unwrap_err();
        assert_eq!(e.kind, "InvalidKey");
        let sec1 = "-----BEGIN EC PRIVATE KEY-----\nAAAA\n-----END EC PRIVATE KEY-----\n";
        let e = s
            .import_key("ec".into(), Some(sec1.into()), None, None, vid.clone())
            .unwrap_err();
        assert!(
            e.message.contains("ssh-keygen -p -m PKCS8"),
            "{}",
            e.message
        );

        // import_ssh_dir: id_* only, no .pub, no symlinks.
        let ssh = d.path().join("ssh");
        std::fs::create_dir_all(&ssh).unwrap();
        let pk = ssh_key::PrivateKey::random(
            &mut ssh_key::rand_core::OsRng,
            ssh_key::Algorithm::Ed25519,
        )
        .unwrap();
        let text = pk.to_openssh(ssh_key::LineEnding::LF).unwrap();
        std::fs::write(ssh.join("id_ed25519"), text.as_bytes()).unwrap();
        std::fs::write(ssh.join("id_ed25519.pub"), "ssh-ed25519 AAAA x").unwrap();
        std::fs::write(ssh.join("config"), "").unwrap();
        // The symlink points at a different key, so skipping it is observable.
        let other = d.path().join("elsewhere_key");
        std::fs::write(&other, ed25519(None)).unwrap();
        #[cfg(unix)]
        std::os::unix::fs::symlink(&other, ssh.join("id_link")).unwrap();
        let r = s.import_ssh_dir(pv(&s)).unwrap();
        assert_eq!(r.keys_added, 1);
        #[cfg(unix)]
        assert!(
            r.skipped
                .iter()
                .any(|(f, why)| f.ends_with("id_link") && why.contains("symlink")),
            "{:?}",
            r.skipped
        );
        assert_eq!(s.import_ssh_dir(pv(&s)).unwrap().keys_added, 0, "deduped");
        // The same key pasted as text is a conflict.
        let e = s
            .import_key("dup".into(), Some(text.to_string()), None, None, vid)
            .unwrap_err();
        assert_eq!(e.kind, "Conflict");
    }

    // ---- Install and rotate (Task 18) ----

    use crate::commands::run::tests::form;
    use crate::commands::session::tests::{direct_host, live, AutoAnswer};
    use crate::state::Emitter;
    use std::collections::HashMap;
    use std::time::Duration;

    type Seen = Arc<std::sync::Mutex<Vec<HostStep>>>;
    /// Stands for `KeyEvent::Finished` in a recording.
    const FINISHED: &str = "<finished>";
    /// Stands for `KeyEvent::Failed` in a recording.
    const FAILED: &str = "<failed>";

    fn recorder() -> (Seen, Sink<KeyEvent>) {
        let seen: Seen = Arc::default();
        let s = seen.clone();
        let sink: Sink<KeyEvent> = Arc::new(move |e| {
            guard(&s).push(match e {
                KeyEvent::Step(h) => h,
                KeyEvent::Failed(why) => HostStep {
                    host_id: FAILED.into(),
                    step: KeyStep::Failed(why),
                },
                KeyEvent::Finished => HostStep {
                    host_id: FINISHED.into(),
                    step: KeyStep::Queued,
                },
            })
        });
        (seen, sink)
    }

    /// Each host's last step.
    fn finals(seen: &Seen) -> HashMap<String, KeyStep> {
        guard(seen)
            .iter()
            .filter(|e| e.host_id != FINISHED)
            .map(|e| (e.host_id.clone(), e.step.clone()))
            .collect()
    }

    /// Waits (live dials take seconds) until the run is gone from `runs` and has sent `Finished`,
    /// exactly once and last.
    async fn finished(s: &AppState, run: &str, seen: &Seen) {
        let t = std::time::Instant::now();
        while guard(&s.runs).contains_key(run)
            || guard(seen).last().is_none_or(|e| e.host_id != FINISHED)
        {
            assert!(t.elapsed() < Duration::from_secs(90), "{:#?}", guard(seen));
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        let n = guard(seen).iter().filter(|e| e.host_id == FINISHED).count();
        assert_eq!(n, 1);
    }

    /// Holds the next rotation at `at`: returns (told when it got there, release it).
    fn park(
        s: &AppState,
        at: &'static str,
    ) -> (
        tokio::sync::oneshot::Receiver<()>,
        tokio::sync::oneshot::Sender<()>,
    ) {
        let (parked_tx, parked_rx) = tokio::sync::oneshot::channel();
        let (resume_tx, resume_rx) = tokio::sync::oneshot::channel();
        guard(&s.hooks.park_at).insert(at, (parked_tx, resume_rx));
        (parked_rx, resume_tx)
    }

    fn key_identity(s: &AppState, label: &str, user: &str, key: &str) -> String {
        s.save_identity(IdentityForm {
            vault_id: pid(s),
            id: None,
            label: label.into(),
            username: user.into(),
            auth_type: AuthType::Key,
            password: None,
            key_id: Some(key.into()),
        })
        .unwrap()
    }

    fn key_of(s: &AppState, identity: &str) -> String {
        s.get_identity(identity.into()).unwrap().key_id.unwrap()
    }

    fn rotation(label: &str) -> NewKeyForm {
        NewKeyForm {
            label: label.into(),
            key_type: None,
            passphrase: None,
        }
    }

    fn quiet() -> Arc<dyn Emitter> {
        Arc::new(Recorder(Default::default()))
    }

    #[tokio::test]
    async fn install_and_rotate_check_arguments() {
        let (_d, s) = unlocked().await;
        let s = Arc::new(s);
        let k = s
            .generate_key("k".into(), None, None, vault_id(&s))
            .unwrap();
        let host = EntityId::new().to_string();
        let install = |key: &str, hosts: Vec<String>| {
            let (_, sink) = recorder();
            s.install_key(quiet(), key.into(), hosts, sink)
                .unwrap_err()
                .kind
        };
        assert_eq!(install("nope", vec![host.clone()]), "InvalidInput");
        assert_eq!(
            install(&EntityId::new().to_string(), vec![host.clone()]),
            "NotFound"
        );
        assert_eq!(install(&k.id, vec![]), "InvalidInput");
        assert_eq!(
            install(&k.id, vec![host.clone(), host.clone()]),
            "InvalidInput"
        );
        let rotate = |key: &str, label: &str| {
            let (_, sink) = recorder();
            s.rotate_key(quiet(), key.into(), rotation(label), sink)
                .unwrap_err()
                .kind
        };
        assert_eq!(rotate(&k.id, "  "), "InvalidInput");
        assert_eq!(rotate(&k.id, &"x".repeat(LABEL_MAX + 1)), "InvalidInput");
        assert_eq!(rotate(&EntityId::new().to_string(), "new"), "NotFound");
        s.lock().await.unwrap();
        assert_eq!(install(&k.id, vec![host]), "Locked");
        assert_eq!(rotate(&k.id, "new"), "Locked");
    }

    /// No host uses the key: nothing to verify, so the identities switch at once, in one commit.
    #[tokio::test]
    async fn rotate_without_hosts_switches_identities() {
        let (_d, s) = unlocked().await;
        let s = Arc::new(s);
        let old = s
            .generate_key("old".into(), None, None, vault_id(&s))
            .unwrap();
        let ident = key_identity(&s, "ops", "ops", &old.id);
        let (seen, sink) = recorder();
        let run = s
            .rotate_key(quiet(), old.id.clone(), rotation("new"), sink)
            .unwrap();
        finished(&s, &run, &seen).await;
        assert!(finals(&seen).is_empty());
        let new = key_of(&s, &ident);
        assert_ne!(new, old.id);
        let keys = s.list_keys().unwrap();
        assert_eq!(keys.len(), 2, "the old key stays");
        assert!(keys.iter().any(|k| k.id == new && k.label == "new"));
    }

    /// Second pass A-I3: an identity editor loaded before a rotation saves the retired key back;
    /// the backend refuses (Conflict) and the identity keeps the new key. A deliberate pick of
    /// another key, or a save from an editor loaded after the rotation, still goes through.
    #[tokio::test]
    async fn stale_identity_editor_cannot_revert_a_rotated_key() {
        let (_d, s) = unlocked().await;
        let s = Arc::new(s);
        let old = s
            .generate_key("old".into(), None, None, vault_id(&s))
            .unwrap();
        let other = s
            .generate_key("other".into(), None, None, vault_id(&s))
            .unwrap();
        let ident = key_identity(&s, "ops", "ops", &old.id);
        let (seen, sink) = recorder();
        let run = s
            .rotate_key(quiet(), old.id.clone(), rotation("new"), sink)
            .unwrap();
        finished(&s, &run, &seen).await;
        let new = key_of(&s, &ident);
        assert_ne!(new, old.id);
        let edit = |key: &str| IdentityForm {
            vault_id: pid(&s),
            id: Some(ident.clone()),
            label: "ops".into(),
            username: "ops".into(),
            auth_type: AuthType::Key,
            password: None,
            key_id: Some(key.into()),
        };
        let stale = s
            .save_identity_expecting(edit(&old.id), Some(old.id.clone()))
            .unwrap_err();
        assert_eq!(stale.kind, "Conflict");
        assert!(stale.message.contains("rotated"), "{}", stale.message);
        assert_eq!(key_of(&s, &ident), new, "the identity keeps the new key");
        // Loaded after the rotation: saves.
        s.save_identity_expecting(edit(&new), Some(new.clone()))
            .unwrap();
        // A stale editor whose user picked another key on purpose: that choice stands.
        s.save_identity_expecting(edit(&other.id), Some(old.id.clone()))
            .unwrap();
        assert_eq!(key_of(&s, &ident), other.id);
    }

    /// A host that accepts TCP and never speaks: its dial waits until cancelled.
    async fn silent_host(s: &AppState, ident: &str) -> (String, tokio::task::JoinHandle<()>) {
        let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = l.local_addr().unwrap().port();
        let hold = tokio::spawn(async move {
            let mut kept = vec![];
            while let Ok((c, _)) = l.accept().await {
                kept.push(c);
            }
        });
        let h = s
            .save_host(form("silent", "127.0.0.1", port, ident, None).in_vault(s))
            .unwrap();
        (h, hold)
    }

    #[tokio::test]
    async fn cancel_before_commit_changes_nothing() {
        let (_d, s) = unlocked().await;
        let s = Arc::new(s);
        let old = s
            .generate_key("old".into(), None, None, vault_id(&s))
            .unwrap();
        let ident = key_identity(&s, "ops", "ops", &old.id);
        let (h, hold) = silent_host(&s, &ident).await;
        let (seen, sink) = recorder();
        let run = s
            .rotate_key(quiet(), old.id.clone(), rotation("new"), sink)
            .unwrap();
        crate::commands::session::tests::until("connecting", || {
            finals(&seen).get(&h) == Some(&KeyStep::Connecting)
        })
        .await;
        s.cancel_run(&run).unwrap();
        crate::commands::session::tests::until("cancelled", || {
            finals(&seen).get(&h) == Some(&KeyStep::Failed("Cancelled".into()))
        })
        .await;
        hold.abort();
        assert_eq!(key_of(&s, &ident), old.id);
        assert_eq!(
            s.list_keys().unwrap().len(),
            1,
            "the new key was never sealed"
        );
    }

    #[tokio::test]
    async fn lock_before_commit_changes_nothing() {
        let (_d, s) = unlocked().await;
        let s = Arc::new(s);
        let old = s
            .generate_key("old".into(), None, None, vault_id(&s))
            .unwrap();
        let ident = key_identity(&s, "ops", "ops", &old.id);
        let (h, hold) = silent_host(&s, &ident).await;
        let (seen, sink) = recorder();
        s.rotate_key(quiet(), old.id.clone(), rotation("new"), sink)
            .unwrap();
        crate::commands::session::tests::until("connecting", || {
            finals(&seen).get(&h) == Some(&KeyStep::Connecting)
        })
        .await;
        s.lock().await.unwrap();
        crate::commands::session::tests::until("cancelled", || {
            finals(&seen).get(&h) == Some(&KeyStep::Failed("Cancelled".into()))
        })
        .await;
        hold.abort();
        assert!(guard(&s.runs).is_empty());
        s.unlock("correct horse battery".into()).unwrap();
        assert_eq!(key_of(&s, &ident), old.id);
        assert_eq!(
            s.list_keys().unwrap().len(),
            1,
            "the new key was never sealed"
        );
    }

    // Live: the fixture user `keys` (no other test signs in as it). Each test first installs a
    // throwaway key there over the fixture key, rotates that, and restores the file it found.

    /// These tests rewrite `keys`'s authorized_keys; remove's read-then-move would drop a
    /// concurrent append, so they take turns.
    static KEYS_FILE: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

    struct Live {
        s: Arc<AppState>,
        auto: Arc<AutoAnswer>,
        /// `keys` with the fixture key, on direct and on target (via bastion1, bastion2).
        admin: Vec<String>,
        /// Each admin host's authorized_keys as found.
        before: Vec<String>,
        /// The throwaway key: vault id and private text.
        key: String,
        text: String,
        b2: String,
    }

    async fn exec(l: &Live, host: &str, cmd: &str) -> String {
        let r =
            l.s.route(l.auto.clone(), RouteTarget::Host(host.into()))
                .await
                .unwrap();
        let o = r
            .conn
            .exec_run(cmd, 1 << 20, Duration::from_secs(10))
            .await
            .unwrap();
        assert_eq!(o.exit, Some(0), "{}", String::from_utf8_lossy(&o.output));
        String::from_utf8(o.output).unwrap()
    }

    async fn setup(s: AppState) -> Live {
        let s = Arc::new(s);
        let auto = Arc::new(AutoAnswer {
            pending: s.prompts.clone(),
            host_key_prompts: Default::default(),
        });
        let direct = direct_host(&s).await;
        let test = s.get_host(direct).unwrap().identity.unwrap();
        let fixture = key_of(&s, &test);
        let b1 = s
            .save_host(form("bastion1", "127.0.0.1", 2202, &test, None).in_vault(&s))
            .unwrap();
        let b2 = s
            .save_host(form("bastion2", "bastion2", 22, &test, Some(vec![b1.clone()])).in_vault(&s))
            .unwrap();
        let kf = key_identity(&s, "keys/fixture", "keys", &fixture);
        let admin = vec![
            s.save_host(form("keys@direct", "127.0.0.1", 2201, &kf, None).in_vault(&s))
                .unwrap(),
            s.save_host(
                form("keys@target", "target", 22, &kf, Some(vec![b1, b2.clone()])).in_vault(&s),
            )
            .unwrap(),
        ];
        let text = ed25519(None);
        let key = s
            .import_key(
                "throwaway".into(),
                Some(text.clone()),
                None,
                None,
                vault_id(&s),
            )
            .unwrap()
            .id;
        let mut l = Live {
            s,
            auto,
            admin,
            before: vec![],
            key,
            text,
            b2,
        };
        for h in l.admin.clone() {
            let f = exec(&l, &h, "cat .ssh/authorized_keys").await;
            l.before.push(f);
        }
        // Install exercised for real: the throwaway key goes on both through `install_key`.
        let (seen, sink) = recorder();
        let run =
            l.s.install_key(l.auto.clone(), l.key.clone(), l.admin.clone(), sink)
                .unwrap();
        finished(&l.s, &run, &seen).await;
        assert!(
            finals(&seen).values().all(|s| *s == KeyStep::Added),
            "{:#?}",
            guard(&seen)
        );
        l
    }

    /// Puts each admin host's authorized_keys back as `setup` found it.
    async fn restore(l: &Live) {
        for (h, f) in l.admin.iter().zip(&l.before) {
            let cmd = format!(
                "printf '%s' {} > .ssh/authorized_keys",
                hopkeel_core::shell::quote(f)
            );
            exec(l, h, &cmd).await;
            assert_eq!(exec(l, h, "cat .ssh/authorized_keys").await, *f);
        }
    }

    fn throwaway_auth(l: &Live) -> hopkeel_core::ssh::ResolvedAuth {
        hopkeel_core::ssh::ResolvedAuth::Key {
            private_key: SecretString::from(l.text.clone()),
            passphrase: None,
        }
    }

    #[tokio::test]
    async fn rotate_switches_identities_after_all_verify() {
        if !live() {
            return;
        }
        let _file = KEYS_FILE.lock().await;
        let (_d, s) = unlocked().await;
        let l = setup(s).await;
        let s = &l.s;
        let ident = key_identity(s, "keys/throwaway", "keys", &l.key);
        let on_direct = s
            .save_host(form("t@direct", "127.0.0.1", 2201, &ident, None).in_vault(s))
            .unwrap();
        let b1 = s.get_host(l.b2.clone()).unwrap().jump.unwrap()[0].clone();
        let on_target = s
            .save_host(
                form(
                    "t@target",
                    "target",
                    22,
                    &ident,
                    Some(vec![b1, l.b2.clone()]),
                )
                .in_vault(s),
            )
            .unwrap();
        let old_pub = keys_install::canonical(&s.public_key(l.key.clone()).unwrap()).unwrap();
        let (seen, sink) = recorder();
        let run = s
            .rotate_key(l.auto.clone(), l.key.clone(), rotation("rotated"), sink)
            .unwrap();
        finished(s, &run, &seen).await;
        let f = finals(&seen);
        assert_eq!(f.len(), 2, "{f:#?}");
        for h in [&on_direct, &on_target] {
            assert_eq!(
                f[h],
                KeyStep::Rotated { old_removed: true },
                "{:#?}",
                guard(&seen)
            );
        }
        // Every host verified before any removal began.
        let ev = guard(&seen).clone();
        let last_verified = ev
            .iter()
            .rposition(|e| e.step == KeyStep::Verified)
            .unwrap();
        let first_removing = ev.iter().position(|e| e.step == KeyStep::Removing).unwrap();
        assert!(last_verified < first_removing, "{ev:#?}");

        let new = key_of(s, &ident);
        assert_ne!(new, l.key);
        let new_pub = keys_install::canonical(&s.public_key(new).unwrap()).unwrap();
        for h in &l.admin {
            let file = exec(&l, h, "cat .ssh/authorized_keys").await;
            assert!(!file.lines().any(|x| x == old_pub), "{file}");
            assert_eq!(file.lines().filter(|x| *x == new_pub).count(), 1, "{file}");
        }
        // The old key no longer signs in; the switched identity (the new key) does.
        let e = s
            .dial_fresh(l.auto.clone(), &on_target, throwaway_auth(&l))
            .await;
        assert_eq!(e.err().map(|e| e.kind).as_deref(), Some("AuthFailed"));
        assert_eq!(exec(&l, &on_target, "whoami").await, "keys\n");
        assert_eq!(exec(&l, &on_direct, "hostname").await, "direct\n");
        restore(&l).await;
    }

    #[tokio::test]
    async fn rotate_failure_keeps_old_key() {
        if !live() {
            return;
        }
        let _file = KEYS_FILE.lock().await;
        let (_d, s) = unlocked().await;
        let l = setup(s).await;
        let s = &l.s;
        let ident = key_identity(s, "keys/throwaway", "keys", &l.key);
        let on_direct = s
            .save_host(form("t@direct", "127.0.0.1", 2201, &ident, None).in_vault(s))
            .unwrap();
        let closed = s
            .save_host(form("closed", "127.0.0.1", 1, &ident, None).in_vault(s))
            .unwrap();
        let keys_before = s.list_keys().unwrap().len();
        let file_before = exec(&l, &l.admin[0], "cat .ssh/authorized_keys").await;
        let (seen, sink) = recorder();
        let run = s
            .rotate_key(l.auto.clone(), l.key.clone(), rotation("rotated"), sink)
            .unwrap();
        finished(s, &run, &seen).await;
        // The unusable new line was taken off again.
        assert_eq!(
            exec(&l, &l.admin[0], "cat .ssh/authorized_keys").await,
            file_before
        );
        let f = finals(&seen);
        assert!(matches!(&f[&closed], KeyStep::Failed(_)), "{f:#?}");
        assert!(matches!(&f[&on_direct], KeyStep::NotSwitched(_)), "{f:#?}");
        assert!(!guard(&seen).iter().any(|e| e.step == KeyStep::Removing));
        assert_eq!(key_of(s, &ident), l.key, "identities unchanged");
        assert_eq!(s.list_keys().unwrap().len(), keys_before, "nothing sealed");
        // The old key still signs in on its own.
        let c = s
            .dial_fresh(l.auto.clone(), &on_direct, throwaway_auth(&l))
            .await
            .unwrap();
        let o = c
            .exec_run("whoami", 1024, Duration::from_secs(10))
            .await
            .unwrap();
        assert_eq!(o.output, b"keys\n");
        restore(&l).await;
    }

    #[tokio::test]
    async fn rotate_refuses_hosts_that_do_not_resolve() {
        let (_d, s) = unlocked().await;
        let s = Arc::new(s);
        let old = s
            .generate_key("old".into(), None, None, vault_id(&s))
            .unwrap();
        let ident = key_identity(&s, "ops", "ops", &old.id);
        let gone = s
            .save_host(form("gone", "gone", 22, &ident, None).in_vault(&s))
            .unwrap();
        s.save_host(form("web", "web", 22, &ident, Some(vec![gone.clone()])).in_vault(&s))
            .unwrap();
        s.with(|u| Ok(u.vaults.personal_mut().delete_host(parse_id(&gone)?)?))
            .unwrap();
        let (seen, sink) = recorder();
        let e = s
            .rotate_key(quiet(), old.id.clone(), rotation("new"), sink)
            .unwrap_err();
        assert_eq!(e.kind, "Conflict");
        assert_eq!(
            e.message,
            "These hosts use this key but can't be reached as configured: web. Fix them first."
        );
        assert!(guard(&seen).is_empty() && guard(&s.runs).is_empty());
        assert_eq!(key_of(&s, &ident), old.id);
    }

    /// Appends `line` to the admin host's file (`keys`'s authorized_keys on direct).
    async fn append(l: &Live, line: &str) {
        let cmd = format!(
            "printf '%s\\n' {} >> .ssh/authorized_keys",
            hopkeel_core::shell::quote(line)
        );
        exec(l, &l.admin[0], &cmd).await;
    }

    #[tokio::test]
    async fn rotate_refuses_restricted_old_key() {
        if !live() {
            return;
        }
        let _file = KEYS_FILE.lock().await;
        let (_d, s) = unlocked().await;
        let l = setup(s).await;
        let s = &l.s;
        let ident = key_identity(s, "keys/throwaway", "keys", &l.key);
        let on_direct = s
            .save_host(form("t@direct", "127.0.0.1", 2201, &ident, None).in_vault(s))
            .unwrap();
        let old_pub = keys_install::canonical(&s.public_key(l.key.clone()).unwrap()).unwrap();
        // The plain line still lets the old key in; the restricted one must stop the rotation.
        append(&l, &format!("from=\"10.0.0.0/8\" {old_pub}")).await;
        let file = exec(&l, &l.admin[0], "cat .ssh/authorized_keys").await;
        let (seen, sink) = recorder();
        let run = s
            .rotate_key(l.auto.clone(), l.key.clone(), rotation("rotated"), sink)
            .unwrap();
        finished(s, &run, &seen).await;
        assert_eq!(
            finals(&seen)[&on_direct],
            KeyStep::Failed(
                "The old key has restrictions on this host (from); rotate it by hand".into()
            )
        );
        assert!(!guard(&seen).iter().any(|e| e.step == KeyStep::Verifying));
        assert_eq!(key_of(s, &ident), l.key, "nothing switched");
        assert_eq!(
            exec(&l, &l.admin[0], "cat .ssh/authorized_keys").await,
            file,
            "nothing appended or removed"
        );
        restore(&l).await;
    }

    /// Every host verified, then cancelled before the commit: the stop gate refuses it.
    #[tokio::test]
    async fn cancel_after_verify_before_commit_switches_nothing() {
        if !live() {
            return;
        }
        let _file = KEYS_FILE.lock().await;
        let (_d, s) = unlocked().await;
        let l = setup(s).await;
        let s = &l.s;
        let ident = key_identity(s, "keys/throwaway", "keys", &l.key);
        let on_direct = s
            .save_host(form("t@direct", "127.0.0.1", 2201, &ident, None).in_vault(s))
            .unwrap();
        let file = exec(&l, &l.admin[0], "cat .ssh/authorized_keys").await;
        let keys_before = s.list_keys().unwrap().len();
        let (parked, resume) = park(s, "before_commit");
        let (seen, sink) = recorder();
        let run = s
            .rotate_key(l.auto.clone(), l.key.clone(), rotation("rotated"), sink)
            .unwrap();
        tokio::time::timeout(Duration::from_secs(60), parked)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(finals(&seen)[&on_direct], KeyStep::Verified);
        s.cancel_run(&run).unwrap();
        resume.send(()).unwrap();
        finished(s, &run, &seen).await;
        assert_eq!(
            finals(&seen)[&on_direct],
            KeyStep::NotSwitched("Cancelled".into())
        );
        assert_eq!(key_of(s, &ident), l.key);
        assert_eq!(s.list_keys().unwrap().len(), keys_before);
        assert_eq!(
            exec(&l, &l.admin[0], "cat .ssh/authorized_keys").await,
            file,
            "the new line was taken off"
        );
        restore(&l).await;
    }

    /// Cancelled after the commit: removal stops, the switch stands, the old line stays.
    #[tokio::test]
    async fn cancel_after_commit_keeps_the_switch() {
        if !live() {
            return;
        }
        let _file = KEYS_FILE.lock().await;
        let (_d, s) = unlocked().await;
        let l = setup(s).await;
        let s = &l.s;
        let ident = key_identity(s, "keys/throwaway", "keys", &l.key);
        let on_direct = s
            .save_host(form("t@direct", "127.0.0.1", 2201, &ident, None).in_vault(s))
            .unwrap();
        let old_pub = keys_install::canonical(&s.public_key(l.key.clone()).unwrap()).unwrap();
        let (parked, resume) = park(s, "after_commit");
        let (seen, sink) = recorder();
        let run = s
            .rotate_key(l.auto.clone(), l.key.clone(), rotation("rotated"), sink)
            .unwrap();
        tokio::time::timeout(Duration::from_secs(60), parked)
            .await
            .unwrap()
            .unwrap();
        s.cancel_run(&run).unwrap();
        resume.send(()).unwrap();
        finished(s, &run, &seen).await;
        assert_eq!(
            finals(&seen)[&on_direct],
            KeyStep::RemoveFailed("Cancelled".into())
        );
        assert_ne!(key_of(s, &ident), l.key, "the switch stands");
        let file = exec(&l, &l.admin[0], "cat .ssh/authorized_keys").await;
        assert!(file.lines().any(|x| x == old_pub), "{file}");
        restore(&l).await;
    }

    #[tokio::test]
    async fn each_host_fails_a_panicking_host_with_the_phase_step() {
        let (seen, sink) = recorder();
        let (_tx, stop) = watch::channel(());
        let hosts = ["boom".to_owned(), "ok".to_owned()];
        each_host(
            &hosts,
            &stop,
            &sink,
            KeyStep::RemoveFailed,
            |h| async move {
                assert!(h != "boom", "a bug in one host's work");
                KeyStep::Rotated { old_removed: true }
            },
        )
        .await;
        let f = finals(&seen);
        assert_eq!(f["boom"], KeyStep::RemoveFailed("internal error".into()));
        assert_eq!(f["ok"], KeyStep::Rotated { old_removed: true });
    }

    /// A team vault ("Platform") whose admin removed Marco, with key "deploy" that identity
    /// "ops" signs in with (no host uses it). Returns the dirs, the admin's state, the vault id,
    /// the removal, the key and its list item.
    async fn listed_key() -> (
        Vec<tempfile::TempDir>,
        Arc<AppState>,
        String,
        String,
        KeySummary,
        crate::commands::rotation::RotationItemDto,
    ) {
        use crate::commands::members::my_bundle;
        use crate::commands::vaults::tests::{app, bare, emitter, form, send};
        use hopkeel_core::policy::Role;

        let (r, url) = bare();
        let (da, a) = app().await;
        let t = a
            .create_team_vault(emitter(), "Platform".into(), form(&url))
            .await
            .unwrap();
        let tid = parse_id(&t.id).unwrap();
        let (dm, marco) = app().await;
        let mb = marco.with(|u| my_bundle(u)).unwrap();
        a.add_person_bundle(emitter(), tid, &mb, Role::Member, &[])
            .unwrap();
        let k = a
            .generate_key("deploy".into(), None, None, t.id.clone())
            .unwrap();
        a.save_identity(IdentityForm {
            vault_id: Some(t.id.clone()),
            id: None,
            label: "ops".into(),
            username: "ops".into(),
            auth_type: AuthType::Key,
            password: None,
            key_id: Some(k.id.clone()),
        })
        .unwrap();
        send(&a, tid).await.unwrap();
        a.remove_person(emitter(), &t.id, &mb.person.to_string())
            .unwrap();
        let lists = a.rotation_lists(&t.id).unwrap();
        let removal = lists[0].removal.clone();
        let item = lists[0]
            .items
            .iter()
            .find(|i| i.key_id.as_deref() == Some(k.id.as_str()))
            .unwrap()
            .clone();
        (vec![r, da, dm], a, t.id, removal, k, item)
    }

    /// Review round 1, I3: after a passphrase change (the key text gets a new sealed id), Rotate
    /// now from the list still finds its item by where it sits, switches and links the new key.
    /// I2: with no host ever using the key there is nothing to take off: Remove old key is
    /// refused with why, the item offers Mark changed, and that closes it.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_listed_key_rotates_after_a_passphrase_change_and_closes() {
        let (_dirs, a, vid, removal, k, item) = listed_key().await;
        a.change_key_passphrase(k.id.clone(), None, Some("pp".into()))
            .unwrap();
        let (seen, sink) = recorder();
        let run = a
            .rotate_key_for(
                quiet(),
                k.id.clone(),
                rotation("deploy-2"),
                Some(removal.clone()),
                sink,
            )
            .unwrap();
        finished(&a, &run, &seen).await;
        let it = a.rotation_lists(&vid).unwrap()[0]
            .items
            .iter()
            .find(|i| i.secret == item.secret)
            .cloned()
            .unwrap();
        assert!(it.replaced && !it.done, "{it:?}");
        // No host to take the old key off: say so; Mark changed is the way.
        assert_eq!(it.key_id, None, "{it:?}");
        let (_, sink) = recorder();
        let e = a
            .remove_old_key(quiet(), &vid, &removal, &item.secret, sink)
            .unwrap_err();
        assert_eq!(e.kind, "Conflict");
        assert!(e.message.contains("Mark it changed"), "{}", e.message);
        a.mark_rotated(&vid, &removal, &item.secret).unwrap();
        assert!(a.rotation_lists(&vid).unwrap().is_empty());
    }

    /// Review round 1, I2: Remove old key never trusts a link it can't check: not the old key
    /// itself, and not while anything still signs in with the old key.
    #[tokio::test(flavor = "multi_thread")]
    async fn remove_old_key_refuses_a_link_it_cannot_trust() {
        let (_dirs, a, vid, removal, k, item) = listed_key().await;
        let other = a
            .generate_key("other".into(), None, None, vid.clone())
            .unwrap();
        let (rid, sid, old, other) = (
            parse_id(&removal).unwrap(),
            parse_id(&item.secret).unwrap(),
            parse_id(&k.id).unwrap(),
            parse_id(&other.id).unwrap(),
        );
        for to in [old, other] {
            // An admin may write any mark: here one a forger would.
            a.with(|u| {
                u.vaults
                    .vault_mut(parse_id(&vid)?)?
                    .mark_key_replaced(rid, sid, to)?;
                Ok(())
            })
            .unwrap();
            let (_, sink) = recorder();
            let e = a
                .remove_old_key(quiet(), &vid, &removal, &item.secret, sink)
                .unwrap_err();
            assert_eq!(e.kind, "Conflict", "{to}: {}", e.message);
        }
    }
}
