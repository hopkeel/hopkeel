//! Pairing with no repository (SS-R5, SS-R9). The approving device makes one approval with the
//! personal vault's first copy (`AppState::make_ready`): the new device takes it nearby when it
//! asks, or the person saves it as a pairing file and opens it on the new device. Either way it is
//! the same bytes (`hopkeel_core::pairing_file`), and the new device checks them the same way:
//! made for its own request, by someone with its long code, not expired, and then the history it
//! carries verifies as a fetched one would (`verify_paired_history`). Nothing is trusted until the
//! person confirms who approved.
use std::io::{Read as _, Write as _};
use std::sync::Arc;

use hopkeel_core::model::EntityId;
use hopkeel_core::pairing_file::{self, Refused, MAX_BYTES};
use hopkeel_core::store as history;
use serde::Serialize;
use specta::Type;
use tauri::State;

use super::devices::{verify_paired_history, Verified};
use super::vaults::remove_under;
use crate::error::{AppError, Result};
use crate::state::{blocking, guard, AppState};

/// Why a pairing file was refused (board PairByFile 6).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Type)]
#[serde(rename_all = "snake_case")]
pub enum PairingFileRefusal {
    OtherComputer,
    Expired,
    Changed,
}

/// A pairing file opened on the new device (board PairByFile 5), or why not.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Type)]
#[serde(tag = "state", rename_all = "snake_case")]
pub enum PairingFileDto {
    /// Made for this request, signed by `name` (a device of this person, as the history it
    /// carries shows), valid until `until`: the words are this request's, to compare.
    Opened {
        name: String,
        fingerprint: String,
        words: Vec<String>,
        until: u32,
    },
    /// `until`: when an expired file stopped working.
    Refused {
        why: PairingFileRefusal,
        until: Option<u32>,
    },
}

fn refused(r: Refused) -> PairingFileDto {
    let (why, until) = match r {
        Refused::OtherComputer => (PairingFileRefusal::OtherComputer, None),
        Refused::Expired { until } => (PairingFileRefusal::Expired, Some(until)),
        Refused::Changed => (PairingFileRefusal::Changed, None),
    };
    PairingFileDto::Refused {
        why,
        until: until.map(|t| u32::try_from(t.max(0)).unwrap_or(u32::MAX)),
    }
}

/// The vault id `.hopkeel/vault.toml` names at `tip`.
fn vault_at(store: &dyn history::VaultStore, tip: &history::ChangeId) -> Result<EntityId> {
    let meta = store
        .read_at(tip, hopkeel_core::policy::META_FILE)?
        .ok_or_else(|| AppError::new("Parse", "the copy has no vault.toml"))?;
    let t: toml::Table = std::str::from_utf8(&meta)
        .ok()
        .and_then(|s| s.parse().ok())
        .ok_or_else(|| AppError::new("Parse", "the copy's vault.toml"))?;
    let id = t
        .get("id")
        .and_then(toml::Value::as_str)
        .ok_or_else(|| AppError::new("Parse", "the copy's vault id"))?;
    crate::state::parse_id(id)
}

impl AppState {
    /// New device: an approval that came nearby or in a pairing file (blocking work). Opened
    /// against this device's own request and key; its history goes into a `pending-` directory
    /// and is verified as `confirm_pairing` verifies a fetched one. Kept for the person to
    /// confirm; anything that doesn't check is refused, and nothing of it stays.
    pub(crate) fn receive_approval(&self, bytes: &[u8]) -> Result<PairingFileDto> {
        let now = self.pairings.now();
        let (opened, me, me_key, request, words) = {
            let m = guard(&self.pairings.mine);
            let m = m.as_ref().ok_or_else(|| AppError::not_found("pairing"))?;
            let decrypt = |b: &[u8]| m.pending.open(b);
            let o = match pairing_file::open(bytes, &m.key, &m.bytes, &decrypt, now) {
                Ok(o) => o,
                Err(r) => return Ok(refused(r)),
            };
            let words = hopkeel_core::pairing::words(&m.long, &m.bytes)
                .iter()
                .map(|w| (*w).to_owned())
                .collect::<Vec<_>>();
            (
                o,
                m.pending.id(),
                m.pending.public_key(),
                m.request.clone(),
                words,
            )
        };
        let dir = self
            .paths
            .teams
            .join(format!("pending-{}", EntityId::new()));
        let checked = (|| {
            let mut store = history::init(&dir)?;
            store.unpack(&opened.pack)?;
            if vault_at(&*store, &opened.tip)? != opened.vault {
                return Err(AppError::new("Forbidden", "the copy is another vault"));
            }
            store.set_ref(hopkeel_core::sync::INCOMING, Some(&opened.tip))?;
            verify_paired_history(
                &mut *store,
                opened.vault,
                me,
                &me_key,
                &opened.approval.fingerprint,
            )
        })();
        let (trust, person, recovery) = match checked {
            Ok(x) => x,
            Err(e) => {
                remove_under(&self.paths.teams, &dir);
                // A disk that couldn't take the copy is said as such; anything else in it
                // didn't check.
                if e.kind == "Io" {
                    return Err(e);
                }
                return Ok(refused(Refused::Changed));
            }
        };
        let mut mine = guard(&self.pairings.mine);
        let Some(m) = mine.as_mut().filter(|m| m.request == request) else {
            drop(mine);
            remove_under(&self.paths.teams, &dir);
            return Err(AppError::not_found("pairing"));
        };
        let dto = PairingFileDto::Opened {
            name: opened.approval.name.clone(),
            fingerprint: opened.approval.fingerprint.clone(),
            words,
            until: u32::try_from(opened.expires.max(0)).unwrap_or(u32::MAX),
        };
        let old = m.verified.replace(Verified {
            dir,
            trust,
            person,
            recovery,
            approval: opened.approval,
            until: opened.expires,
        });
        drop(mine);
        if let Some(v) = old {
            remove_under(&self.paths.teams, &v.dir);
        }
        Ok(dto)
    }

    /// New device: Pair this device › Open pairing file.
    pub(crate) fn open_pairing_file(&self, path: &str) -> Result<PairingFileDto> {
        let p = super::sftp::absolute(path)?;
        let meta = std::fs::metadata(&p)
            .map_err(|e| AppError::new("Io", format!("couldn't open {}: {e}", p.display())))?;
        if !meta.is_file() {
            return Err(AppError::invalid(format!("{path:?} is not a file")));
        }
        let mut bytes = vec![];
        std::fs::File::open(&p)?
            .take(u64::try_from(MAX_BYTES).unwrap_or(u64::MAX) + 1)
            .read_to_end(&mut bytes)?;
        if bytes.len() > MAX_BYTES {
            return Ok(refused(Refused::Changed));
        }
        self.receive_approval(&bytes)
    }

    /// Existing device: writes the pairing file for the request with digest `digest` to `path`
    /// (checked as Save output checks its target). Returns until when it is valid.
    pub(crate) fn save_pairing_file(&self, digest: &str, path: &str) -> Result<u32> {
        self.with(|_| Ok(()))?;
        let now = self.pairings.now();
        let (file, expires) = {
            let ready = guard(&self.pairings.ready);
            let r = ready
                .get(digest)
                .filter(|r| r.expires > now)
                .ok_or_else(|| {
                    AppError::not_found("this approval expired: approve the new device again")
                })?;
            (r.file.clone(), r.expires)
        };
        let mut f = super::session::open_save_file(&super::sftp::protected(&self.paths), path)?;
        f.set_len(0)?;
        f.write_all(&file)?;
        f.sync_all()?;
        Ok(u32::try_from(expires.max(0)).unwrap_or(u32::MAX))
    }
}

/// New device: opens a pairing file saved on another of this person's devices (SS-R9).
#[tauri::command]
#[specta::specta]
pub async fn open_pairing_file(
    state: State<'_, Arc<AppState>>,
    path: String,
) -> Result<PairingFileDto> {
    blocking(state.inner(), move |s| s.open_pairing_file(&path)).await
}

/// Existing device: saves the pairing file of an approval made here; returns until when it is
/// valid (Unix seconds).
#[tauri::command]
#[specta::specta]
pub async fn save_pairing_file(
    state: State<'_, Arc<AppState>>,
    digest: String,
    path: String,
) -> Result<u32> {
    blocking(state.inner(), move |s| s.save_pairing_file(&digest, &path)).await
}
