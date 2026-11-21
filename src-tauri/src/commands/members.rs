//! Members & access (Task 14 adds the commands). Here: re-encryption progress and outcome
//! (spec §6.4), sent as `REENCRYPT_EVENT` for the card and the notification panel. Labels and
//! ids only: never a secret's value.
use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use hopkeel_core::model::EntityId;
use hopkeel_core::policy::RotateItem;
use serde::Serialize;
use specta::Type;

use super::vaults::SyncStateDto;
use crate::state::{guard, Emitter};

/// One per progress step and per outcome (`ReencryptEvent`).
pub const REENCRYPT_EVENT: &str = "reencrypt";

/// A credential the removed party could read before, to rotate (it stays in git history).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Type)]
pub struct RotateItemDto {
    pub secret: String,
    pub label: String,
    /// "SSH key", "password", "one-time code", "proxy password", "variable NAME"…
    pub kind: String,
}

impl From<&RotateItem> for RotateItemDto {
    fn from(r: &RotateItem) -> Self {
        Self {
            secret: r.secret.to_string(),
            label: r.label.clone(),
            kind: r.kind.clone(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Type)]
#[serde(tag = "phase", rename_all = "snake_case")]
pub enum ReencryptPhase {
    Running {
        done: u32,
        total: u32,
    },
    /// Committed and pushed (`at`: Unix seconds).
    Done {
        at: u32,
    },
    /// Committed but not pushed; the reason is for the user. Retry is a sync.
    Failed {
        reason: String,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Type)]
pub struct ReencryptEvent {
    pub vault_id: String,
    /// Who the access change was about ("old-laptop"); empty for a re-seal of this device's own
    /// queued changes after someone else's removal.
    pub subject: String,
    pub secrets: u32,
    /// People the secrets are now sealed to.
    pub people: u32,
    /// What the removed party could read before; empty when nobody was removed.
    pub rotate: Vec<RotateItemDto>,
    /// This device's queued local changes were re-sealed before their push.
    pub queued: bool,
    /// Unsynced changes an interrupted re-encryption had set aside were put back first.
    pub recovered: bool,
    /// Unsynced changes an interrupted re-encryption set aside are kept aside (the branch moved
    /// on since); they stay recoverable under their ref.
    pub kept_aside: bool,
    pub phase: ReencryptPhase,
}

/// What a sync round did about re-encryption itself.
pub struct RoundReseal<'a> {
    /// Re-sealed before its push (the rotation list).
    pub resealed: &'a [RotateItemDto],
    /// A needed re-seal this device can't make: nothing pushed.
    pub refused: bool,
    /// Unsynced changes an interrupted re-encryption had set aside were put back.
    pub recovered: bool,
    /// ... or are kept aside, the branch having moved on.
    pub kept_aside: bool,
}

/// Re-encryptions committed but not yet pushed, by vault: the next round of that vault reports
/// Done or Failed for them. Lock drops them.
#[derive(Default, Clone)]
pub struct Reencrypts(Arc<Mutex<HashMap<EntityId, ReencryptEvent>>>);

impl Reencrypts {
    /// Keep `e` until its vault's next round says whether it was pushed.
    #[cfg_attr(
        not(test),
        expect(
            dead_code,
            reason = "Task 14's member and device commands start re-encryptions"
        )
    )]
    pub fn record(&self, vault: EntityId, e: ReencryptEvent) {
        guard(&self.0).insert(vault, e);
    }

    /// The event a finished round raises: for a pending re-encryption of `vault`, or for the round
    /// itself having re-sealed `resealed` before its push (they are the rotation list: the removed
    /// party could read them) or refused to (`refused`). Pushed (`UpToDate`, or `Conflicts`, which
    /// pushes too) is Done; any other end is Failed and stays pending, so the next round reports
    /// again.
    pub fn after_round(
        &self,
        vault: EntityId,
        state: &SyncStateDto,
        r: &RoundReseal<'_>,
        at: u32,
    ) -> Option<ReencryptEvent> {
        let (resealed, refused) = (r.resealed, r.refused);
        let mut pending = guard(&self.0);
        let mut e = match pending.remove(&vault) {
            Some(e) => e,
            None if !resealed.is_empty() || refused || r.recovered || r.kept_aside => {
                ReencryptEvent {
                    vault_id: vault.to_string(),
                    subject: String::new(),
                    secrets: u32::try_from(resealed.len()).unwrap_or(u32::MAX),
                    people: 0,
                    rotate: resealed.to_vec(),
                    queued: true,
                    recovered: false,
                    kept_aside: false,
                    phase: ReencryptPhase::Done { at },
                }
            }
            None => return None,
        };
        e.recovered = r.recovered;
        e.kept_aside = r.kept_aside;
        e.phase = match state {
            // A round left with conflicts still pushed (theirs kept, mine saved aside).
            SyncStateDto::UpToDate | SyncStateDto::Conflicts { .. } if !refused => {
                ReencryptPhase::Done { at }
            }
            other => ReencryptPhase::Failed {
                reason: not_pushed(other),
            },
        };
        // A refused re-seal is reported each round until resolved; it is not pending work.
        if matches!(e.phase, ReencryptPhase::Failed { .. }) && !e.queued {
            pending.insert(vault, e.clone());
        }
        Some(e)
    }

    pub fn clear(&self) {
        guard(&self.0).clear();
    }
}

/// Why a round did not push, in words for the failed card.
fn not_pushed(s: &SyncStateDto) -> String {
    match s {
        SyncStateDto::Offline { .. } => "Couldn't reach the server. Nothing was lost.".into(),
        SyncStateDto::PushFailed { reason } => format!("The push failed: {reason}"),
        SyncStateDto::LocalChangesRefused { reason, .. } => reason.clone(),
        SyncStateDto::WaitingForReview { .. } => {
            "Incoming changes wait for review; the push waits with them.".into()
        }
        SyncStateDto::HistoryRewritten => "The remote's history was rewritten.".into(),
        SyncStateDto::Paused => "Sync is paused for this vault.".into(),
        _ => "It wasn't pushed yet; nothing was lost.".into(),
    }
}

/// A `progress(done, total)` for `Vault::reseal_for_policy` that sends Running steps of `base`.
#[cfg_attr(
    not(test),
    expect(
        dead_code,
        reason = "Task 14's member and device commands start re-encryptions"
    )
)]
pub fn progress(emitter: Arc<dyn Emitter>, base: ReencryptEvent) -> impl Fn(usize, usize) {
    move |done, total| {
        let n = |x: usize| u32::try_from(x).unwrap_or(u32::MAX);
        emitter.reencrypt(&ReencryptEvent {
            secrets: n(total),
            phase: ReencryptPhase::Running {
                done: n(done),
                total: n(total),
            },
            ..base.clone()
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rr(resealed: &[RotateItemDto], refused: bool) -> RoundReseal<'_> {
        RoundReseal {
            resealed,
            refused,
            recovered: false,
            kept_aside: false,
        }
    }

    #[test]
    fn a_recovery_is_reported_once() {
        let r = Reencrypts::default();
        let v = EntityId::new();
        let rec = RoundReseal {
            resealed: &[],
            refused: false,
            recovered: true,
            kept_aside: false,
        };
        let e = r.after_round(v, &SyncStateDto::UpToDate, &rec, 5).unwrap();
        assert!(e.recovered && e.secrets == 0);
        assert_eq!(
            r.after_round(v, &SyncStateDto::UpToDate, &rr(&[], false), 6),
            None
        );
    }

    fn removal(v: EntityId) -> ReencryptEvent {
        ReencryptEvent {
            vault_id: v.to_string(),
            subject: "old-laptop".into(),
            secrets: 42,
            people: 3,
            rotate: vec![RotateItemDto {
                secret: EntityId::new().to_string(),
                label: "prod-deploy".into(),
                kind: "SSH key".into(),
            }],
            queued: false,
            recovered: false,
            kept_aside: false,
            phase: ReencryptPhase::Running {
                done: 42,
                total: 42,
            },
        }
    }

    #[test]
    fn a_pending_reencryption_reports_failed_until_pushed() {
        let r = Reencrypts::default();
        let v = EntityId::new();
        assert_eq!(
            r.after_round(v, &SyncStateDto::UpToDate, &rr(&[], false), 1),
            None
        );
        r.record(v, removal(v));
        let e = r
            .after_round(
                v,
                &SyncStateDto::PushFailed {
                    reason: "remote ahead".into(),
                },
                &rr(&[], false),
                2,
            )
            .unwrap();
        assert!(
            matches!(&e.phase, ReencryptPhase::Failed { reason } if reason.contains("remote ahead"))
        );
        assert_eq!(e.rotate.len(), 1, "the rotation list stays with it");
        let e = r
            .after_round(v, &SyncStateDto::UpToDate, &rr(&[], false), 3)
            .unwrap();
        assert_eq!(e.phase, ReencryptPhase::Done { at: 3 });
        assert_eq!(
            r.after_round(v, &SyncStateDto::UpToDate, &rr(&[], false), 4),
            None
        );
    }

    #[test]
    fn a_round_that_resealed_queued_secrets_reports_them() {
        let r = Reencrypts::default();
        let v = EntityId::new();
        let items = removal(v).rotate;
        let e = r
            .after_round(v, &SyncStateDto::UpToDate, &rr(&items, false), 9)
            .unwrap();
        assert!(e.queued && e.subject.is_empty());
        assert_eq!(e.rotate, items, "what was re-sealed is what to rotate");
        assert_eq!((e.secrets, e.phase), (1, ReencryptPhase::Done { at: 9 }));
        // A refused re-seal is a failed event with the reason, every round until resolved.
        let refused = SyncStateDto::LocalChangesRefused {
            count: 2,
            reason: "Only an admin or someone who can read x can make this change".into(),
        };
        for _ in 0..2 {
            let e = r.after_round(v, &refused, &rr(&[], true), 10).unwrap();
            assert!(
                matches!(&e.phase, ReencryptPhase::Failed { reason } if reason.contains("Only an admin")),
                "{e:?}"
            );
        }
        assert_eq!(
            r.after_round(v, &SyncStateDto::UpToDate, &rr(&[], false), 11),
            None
        );
    }

    #[test]
    fn progress_sends_running_steps_with_labels_only() {
        #[derive(Default)]
        struct Rec(Mutex<Vec<ReencryptEvent>>);
        impl Emitter for Rec {
            fn prompt(&self, _: &crate::commands::prompt::PromptRequest) {}
            fn reencrypt(&self, e: &ReencryptEvent) {
                guard(&self.0).push(e.clone());
            }
        }
        let rec = Arc::new(Rec::default());
        let v = EntityId::new();
        let p = progress(rec.clone(), removal(v));
        p(1, 2);
        p(2, 2);
        let got = guard(&rec.0).clone();
        assert_eq!(got.len(), 2);
        assert_eq!(got[0].phase, ReencryptPhase::Running { done: 1, total: 2 });
        assert_eq!(got[1].secrets, 2);
    }
}
