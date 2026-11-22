//! One-time codes (TOTP) on hosts, folders and identities. The pasted key is sealed on receipt
//! and never sent back: the webview only ever gets codes.
use std::sync::Arc;

use hopkeel_core::model::{EntityId, FolderPath, TotpConfig};
use hopkeel_core::totp::{self, Algorithm, TotpSecret};
use hopkeel_core::vault::{TotpSource, Vault};
use hopkeel_core::CoreError;
use secrecy::{ExposeSecret, SecretString};
use serde::{Deserialize, Serialize};
use specta::Type;
use tauri::State;

use crate::error::{AppError, Result};
use crate::state::{blocking, parse_id, AppState};

/// Where a code is set or asked for.
#[derive(Debug, Clone, Deserialize, Type)]
#[serde(tag = "type", content = "value")]
pub enum TotpTarget {
    Host(String),
    /// A folder (root is empty) in vault `vault_id`.
    Folder {
        vault_id: String,
        path: Vec<String>,
    },
    Identity(String),
}

/// The level the resolved config comes from.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Type)]
#[serde(tag = "type", content = "value")]
pub enum TotpFrom {
    /// Set on the target itself.
    Own,
    /// A folder above, by its path (root is empty).
    Folder(Vec<String>),
    /// The host's identity, by its label.
    Identity(String),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Type)]
pub enum TotpAlgorithm {
    Sha1,
    Sha256,
    Sha512,
}

/// The current code and the resolved settings. Never the key. No `Debug`: it holds a code.
#[derive(Clone, Serialize, Type)]
pub struct TotpCode {
    pub code: String,
    /// Seconds until the code changes.
    pub remaining: u32,
    pub digits: u8,
    pub period: u32,
    pub algorithm: TotpAlgorithm,
    pub from: TotpFrom,
    pub autofill: bool,
    pub auto_send: bool,
}

enum Target {
    Host(EntityId),
    Folder(EntityId, FolderPath),
    Identity(EntityId),
}

fn target(t: TotpTarget) -> Result<Target> {
    Ok(match t {
        TotpTarget::Host(id) => Target::Host(parse_id(&id)?),
        TotpTarget::Folder { vault_id, path } => Target::Folder(
            parse_id(&vault_id)?,
            FolderPath::new(path).map_err(|e| AppError::invalid(e.to_string()))?,
        ),
        TotpTarget::Identity(id) => Target::Identity(parse_id(&id)?),
    })
}

pub(crate) fn unix_now() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs())
}

/// The config the target resolves, and where from.
fn resolved(v: &Vault, t: &Target) -> Result<Option<(TotpFrom, TotpConfig)>> {
    Ok(match t {
        Target::Host(id) => v.resolve_host(*id)?.totp.map(|(src, c)| {
            let from = match src {
                TotpSource::Host => TotpFrom::Own,
                TotpSource::Folder(p) => TotpFrom::Folder(p.segments().to_vec()),
                TotpSource::Identity(i) => {
                    TotpFrom::Identity(v.identity(i).map(|i| i.label.clone()).unwrap_or_default())
                }
            };
            (from, c)
        }),
        Target::Folder(_, p) => v.folder_totp(p).map(|(at, c)| {
            let from = if &at == p {
                TotpFrom::Own
            } else {
                TotpFrom::Folder(at.segments().to_vec())
            };
            (from, c)
        }),
        Target::Identity(id) => v
            .identity(*id)
            .ok_or_else(|| AppError::not_found("identity"))?
            .totp
            .clone()
            .map(|c| (TotpFrom::Own, c)),
    })
}

/// The target's own config (not inherited).
fn own(v: &Vault, t: &Target) -> Result<Option<TotpConfig>> {
    Ok(match t {
        Target::Host(id) => v
            .host(*id)
            .ok_or_else(|| AppError::not_found("host"))?
            .totp
            .clone(),
        Target::Folder(_, p) => v.folder_settings(p).and_then(|s| s.totp.clone()),
        Target::Identity(id) => v
            .identity(*id)
            .ok_or_else(|| AppError::not_found("identity"))?
            .totp
            .clone(),
    })
}

fn write_own(v: &mut Vault, t: &Target, totp: Option<TotpConfig>) -> hopkeel_core::Result<()> {
    match t {
        Target::Host(id) => {
            let (folder, mut h) = v
                .hosts()
                .find(|(_, h)| h.id == *id)
                .map(|(f, h)| (f.clone(), h.clone()))
                .ok_or_else(|| CoreError::NotFound("host".into()))?;
            h.totp = totp;
            v.put_host(&folder, h)?;
        }
        Target::Folder(_, p) => {
            let mut s = v.folder_settings(p).cloned().unwrap_or_default();
            s.totp = totp;
            v.put_folder_settings(p, s)?;
        }
        Target::Identity(id) => {
            let mut i = v
                .identity(*id)
                .cloned()
                .ok_or_else(|| CoreError::NotFound("identity".into()))?;
            i.totp = totp;
            v.put_identity(i)?;
        }
    }
    Ok(())
}

/// The vault a target lives in; a folder names its own.
fn owner(u: &crate::state::Unlocked, t: &Target) -> Result<hopkeel_core::model::EntityId> {
    match t {
        Target::Host(id) | Target::Identity(id) => u.vaults.owner(*id),
        Target::Folder(v, _) => Ok(u.vaults.vault(*v)?.id()),
    }
}

impl AppState {
    /// The current code for what `target` resolves, or `None` when nothing sets one.
    pub fn totp_code(&self, t: TotpTarget) -> Result<Option<TotpCode>> {
        let t = target(t)?;
        self.with(|u| {
            let vid = owner(u, &t)?;
            let Some((from, c)) = resolved(u.vaults.vault(vid)?, &t)? else {
                return Ok(None);
            };
            let key = u.vaults.vault(vid)?.get_secret(c.secret, &u.keys)?;
            let secret = TotpSecret::from_base32(key.expose_secret()).map_err(|_| {
                AppError::new("Crypto", "the stored one-time-code key is unreadable")
            })?;
            let now = unix_now();
            Ok(Some(TotpCode {
                code: totp::code_at(&secret, &c.params, now),
                remaining: totp::remaining(&c.params, now),
                digits: c.params.digits(),
                period: c.params.period(),
                algorithm: match c.params.algorithm() {
                    Algorithm::Sha1 => TotpAlgorithm::Sha1,
                    Algorithm::Sha256 => TotpAlgorithm::Sha256,
                    Algorithm::Sha512 => TotpAlgorithm::Sha512,
                },
                from,
                autofill: c.autofill,
                auto_send: c.auto_send,
            }))
        })
    }

    /// Seals the pasted key or `otpauth://` link as the target's own code, replacing (and
    /// deleting) any key it had; a replaced config keeps its fill settings. One commit.
    pub fn set_totp(&self, t: TotpTarget, input: String) -> Result<()> {
        // Wrapped at once; the IPC layer's own copy of the request is outside our reach.
        let input = SecretString::from(input);
        let t = target(t)?;
        let parsed =
            totp::parse(input.expose_secret()).map_err(|e| AppError::invalid(e.to_string()))?;
        self.with(|u| {
            let vid = owner(u, &t)?;
            let old = own(u.vaults.vault(vid)?, &t)?;
            let recipients = [u.keys.device_recipient(), u.keys.recovery_recipient()];
            u.vaults.vault_mut(vid)?.batch(
                |_| "totp: set one-time code".to_string(),
                |v| {
                    let (secret, _) = v.put_secret(parsed.secret.to_base32(), &recipients)?;
                    let cfg = TotpConfig {
                        secret,
                        params: parsed.params,
                        autofill: old.as_ref().is_none_or(|o| o.autofill),
                        auto_send: old.as_ref().is_some_and(|o| o.auto_send),
                    };
                    write_own(v, &t, Some(cfg))?;
                    if let Some(o) = &old {
                        v.delete_secret(o.secret)?;
                    }
                    Ok(())
                },
            )?;
            Ok(())
        })
    }

    /// The target's own fill settings; it must have its own code.
    pub fn set_totp_options(&self, t: TotpTarget, autofill: bool, auto_send: bool) -> Result<()> {
        let t = target(t)?;
        self.with(|u| {
            let vid = owner(u, &t)?;
            let mut c = own(u.vaults.vault(vid)?, &t)?
                .ok_or_else(|| AppError::not_found("one-time code set here"))?;
            c.autofill = autofill;
            c.auto_send = auto_send;
            Ok(write_own(u.vaults.vault_mut(vid)?, &t, Some(c))?)
        })
    }

    /// Removes the target's own code and its sealed key (the target then inherits). One commit.
    pub fn remove_totp(&self, t: TotpTarget) -> Result<()> {
        let t = target(t)?;
        self.with(|u| {
            let vid = owner(u, &t)?;
            let Some(old) = own(u.vaults.vault(vid)?, &t)? else {
                return Ok(());
            };
            u.vaults.vault_mut(vid)?.batch(
                |_| "totp: remove one-time code".to_string(),
                |v| {
                    write_own(v, &t, None)?;
                    v.delete_secret(old.secret)?;
                    Ok(())
                },
            )?;
            Ok(())
        })
    }
}

#[tauri::command]
#[specta::specta]
pub async fn totp_code(
    state: State<'_, Arc<AppState>>,
    target: TotpTarget,
) -> Result<Option<TotpCode>> {
    blocking(state.inner(), move |s| s.totp_code(target)).await
}

/// `input` is a base32 key or an `otpauth://totp/` link; it is sealed and never returned.
#[tauri::command]
#[specta::specta]
pub async fn set_totp(
    state: State<'_, Arc<AppState>>,
    target: TotpTarget,
    input: String,
) -> Result<()> {
    blocking(state.inner(), move |s| s.set_totp(target, input)).await
}

#[tauri::command]
#[specta::specta]
pub async fn set_totp_options(
    state: State<'_, Arc<AppState>>,
    target: TotpTarget,
    autofill: bool,
    auto_send: bool,
) -> Result<()> {
    blocking(state.inner(), move |s| {
        s.set_totp_options(target, autofill, auto_send)
    })
    .await
}

#[tauri::command]
#[specta::specta]
pub async fn remove_totp(state: State<'_, Arc<AppState>>, target: TotpTarget) -> Result<()> {
    blocking(state.inner(), move |s| s.remove_totp(target)).await
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::commands::hosts::{FolderSettingsForm, HostForm, IdentityForm};
    use crate::state::test_support::*;

    // "12345678901234567890" in base32, the RFC 6238 SHA-1 seed.
    const KEY: &str = "GEZDGNBVGY3TQOJQGEZDGNBVGY3TQOJQ";

    fn host_form(folder: &[&str]) -> HostForm {
        HostForm {
            vault_id: None,
            id: None,
            label: "db".into(),
            hostname: "db.example.com".into(),
            port: None,
            username: Some("u".into()),
            folder: folder.iter().map(|s| s.to_string()).collect(),
            identity: None,
            no_identity: false,
            proxy: None,
            no_proxy: false,
            no_startup_snippet: false,
            jump: None,
            env: Default::default(),
            startup_snippet: None,
            tags: vec![],
            terminal: None,
            detect_os: None,
            agent_forward: None,
            startup_seen: None,
        }
    }

    fn secrets(s: &AppState) -> usize {
        std::fs::read_dir(s.paths.vault.join("secrets"))
            .map(|d| d.count())
            .unwrap_or(0)
    }

    #[tokio::test]
    async fn set_code_resolves_survives_form_saves_and_never_echoes_the_key() {
        let (_d, s) = unlocked().await;
        let id = s.save_host(host_form(&["prod"]).in_vault(&s)).unwrap();
        let host = || TotpTarget::Host(id.clone());
        assert!(s.totp_code(host()).unwrap().is_none());

        s.set_totp(
            TotpTarget::Folder {
                vault_id: pv(&s),
                path: vec!["prod".into()],
            },
            format!("otpauth://totp/x?secret={KEY}&digits=8"),
        )
        .unwrap();
        let c = s.totp_code(host()).unwrap().unwrap();
        assert_eq!(c.from, TotpFrom::Folder(vec!["prod".into()]));
        assert_eq!((c.digits, c.period, c.code.len()), (8, 30, 8));
        assert!(c.autofill && !c.auto_send);
        assert!(s.list_hosts().unwrap()[0].totp);
        let json = serde_json::to_string(&c).unwrap();
        assert!(!json.contains(KEY) && !json.contains("GEZD"), "{json}");

        s.set_totp(host(), KEY.to_lowercase()).unwrap();
        s.set_totp_options(host(), true, true).unwrap();
        let c = s.totp_code(host()).unwrap().unwrap();
        assert_eq!(
            (c.from.clone(), c.digits, c.auto_send),
            (TotpFrom::Own, 6, true)
        );
        // Neither the host nor the folder form save drops it.
        let mut f = s.get_host(id.clone()).unwrap();
        f.label = "db2".into();
        s.save_host(f).unwrap();
        s.save_folder_settings(pv(&s), vec!["prod".into()], FolderSettingsForm::default())
            .unwrap();
        let c = s.totp_code(host()).unwrap().unwrap();
        assert_eq!((c.from.clone(), c.auto_send), (TotpFrom::Own, true));
        assert_eq!(
            s.totp_code(TotpTarget::Folder {
                vault_id: pv(&s),
                path: vec!["prod".into()],
            })
            .unwrap()
            .unwrap()
            .from,
            TotpFrom::Own
        );
        // Replacing keeps the fill settings and deletes the old key.
        let before = secrets(&s);
        s.set_totp(host(), KEY.into()).unwrap();
        assert_eq!(secrets(&s), before);
        assert!(s.totp_code(host()).unwrap().unwrap().auto_send);
        // The key is sealed on disk, never in the clear.
        for e in walk(&s.paths.vault) {
            let body = std::fs::read(&e).unwrap();
            assert!(!String::from_utf8_lossy(&body).contains(KEY), "{e:?}");
        }

        s.remove_totp(host()).unwrap();
        assert_eq!(secrets(&s), before - 1);
        assert_eq!(
            s.totp_code(host()).unwrap().unwrap().from,
            TotpFrom::Folder(vec!["prod".into()])
        );
        s.set_totp(host(), KEY.into()).unwrap();
        s.delete_host(id).unwrap();
        assert_eq!(secrets(&s), before - 1, "deleting the host removes its key");
    }

    #[tokio::test]
    async fn identity_code_and_input_errors() {
        let (_d, s) = unlocked().await;
        let iid = s
            .save_identity(IdentityForm {
                vault_id: pid(&s),
                id: None,
                label: "me".into(),
                username: "me".into(),
                auth_type: crate::commands::hosts::AuthType::Agent,
                password: None,
                key_id: None,
            })
            .unwrap();
        let ident = || TotpTarget::Identity(iid.clone());
        s.set_totp(ident(), KEY.into()).unwrap();
        let mut f = host_form(&[]).in_vault(&s);
        f.identity = Some(iid.clone());
        let hid = s.save_host(f).unwrap();
        assert_eq!(
            s.totp_code(TotpTarget::Host(hid)).unwrap().unwrap().from,
            TotpFrom::Identity("me".into())
        );
        // Saving the identity form keeps the code.
        s.save_identity(IdentityForm {
            vault_id: pid(&s),
            id: Some(iid.clone()),
            label: "me".into(),
            username: "me2".into(),
            auth_type: crate::commands::hosts::AuthType::Agent,
            password: None,
            key_id: None,
        })
        .unwrap();
        assert!(s.totp_code(ident()).unwrap().is_some());

        for (input, want) in [
            ("otpauth://hotp/x?secret=GEZDGNBVGY3TQOJQ", "counter-based"),
            ("GEZD", "too short"),
            ("!!!!!!!!!!!!!!!!", "base32"),
        ] {
            let e = s.set_totp(ident(), input.into()).unwrap_err();
            assert_eq!(e.kind, "InvalidInput", "{input}");
            assert!(e.message.contains(want), "{}", e.message);
        }
        assert_eq!(
            s.set_totp_options(
                TotpTarget::Folder {
                    vault_id: pv(&s),
                    path: vec![],
                },
                true,
                true
            )
            .unwrap_err()
            .kind,
            "NotFound"
        );
    }

    fn walk(dir: &std::path::Path) -> Vec<std::path::PathBuf> {
        let mut out = vec![];
        for e in std::fs::read_dir(dir).unwrap().flatten() {
            let p = e.path();
            if p.file_name().is_some_and(|n| n == ".git") {
                continue;
            }
            if p.is_dir() {
                out.extend(walk(&p));
            } else {
                out.push(p);
            }
        }
        out
    }
}
