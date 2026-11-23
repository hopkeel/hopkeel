//! The quiet retry after a refused sign-in (owner 2026-11-22). When a server refuses a saved
//! vault credential, the vault may simply be behind: a teammate changed the password and the
//! server already has it. So: sync that vault once in the background way (never the credential
//! helper, never a prompt), resolve the host again, and only when a credential changed, dial once
//! more. At most one retry per connect; never on a host-key or other non-sign-in error. Only the
//! kind of credential and the fact that it changed reach the webview; no value is ever logged.
use std::future::Future;

use hopkeel_core::change::Signer as _;
use hopkeel_core::model::EntityId;
use hopkeel_core::ssh::{credential_print, saved_on, Hop, SavedCredential};
use hopkeel_core::verify::TeamView;
use hopkeel_core::CoreError;
use serde::Serialize;
use specta::Type;

use crate::state::AppState;

/// A saved credential, as the connecting view names it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Type)]
pub enum CredentialKind {
    Password,
    Key,
    OneTimeCode,
    ProxyPassword,
}

impl From<SavedCredential> for CredentialKind {
    fn from(c: SavedCredential) -> Self {
        match c {
            SavedCredential::Password => Self::Password,
            SavedCredential::Key => Self::Key,
            SavedCredential::OneTimeCode => Self::OneTimeCode,
            SavedCredential::ProxyPassword => Self::ProxyPassword,
        }
    }
}

/// One line of the quiet retry in the connecting view (never a value).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Type)]
#[serde(tag = "type")]
pub enum SignInNote {
    /// "Sign-in was refused with the saved password."
    Refused { kind: CredentialKind },
    /// "It was changed recently, so Hopkeel got the latest from <vault> and tried again."
    Retried { vault: String },
    /// "Connected."
    Connected,
    /// "<by> changed the <kind> <at> and you have that change. The server still refuses it."
    StillRefused {
        host: String,
        kind: CredentialKind,
        by: String,
        /// Unix seconds.
        at: u32,
    },
}

/// Who last set a credential and when, from the vault's history (display only, never trust).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Blame {
    /// Their name as the team view verifies the change's signer.
    pub by: String,
    /// Unix seconds.
    pub at: i64,
    /// This device's own person set it.
    pub mine: bool,
}

/// How recent someone else's change must be for a refusal of an unchanged credential to name them.
pub const RECENT_SECS: i64 = 30 * 24 * 3600;

/// What a connect's route is and where it came from. `known` goes with the hops into each dial:
/// a retry dials with what the refresh read afresh (a host key just accepted included).
pub struct Route<'a, K> {
    pub hops: Vec<Hop>,
    pub known: K,
    /// The host's label, for "Couldn't sign in to <host>" when no hop is named.
    pub host: &'a str,
    /// The vault it lives in, by name.
    pub vault: &'a str,
}

/// Dials `route` with `dial`; when a saved credential is refused, runs `refresh` once (sync the
/// vault quietly, then resolve the host again; None when that couldn't run) and dials once more
/// only if any saved credential changed. `blame` names who last set the refused credential (its
/// kind, and the hop that refused it when known); it is
/// told when the retry fails too, or, with nothing changed, when someone else set it within
/// [`RECENT_SECS`] of `now`. Every other outcome is the dial's own.
pub async fn dial_with_retry<C, K, D, DF, R, RF, B, BF>(
    route: Route<'_, K>,
    dial: D,
    refresh: R,
    blame: B,
    note: &(dyn Fn(SignInNote) + Send + Sync),
    now: i64,
) -> Result<C, CoreError>
where
    D: Fn(Vec<Hop>, K) -> DF,
    DF: Future<Output = Result<C, CoreError>>,
    R: FnOnce() -> RF,
    RF: Future<Output = Option<(Vec<Hop>, K)>>,
    B: FnOnce(SavedCredential, Option<String>) -> BF,
    BF: Future<Output = Option<Blame>>,
{
    let Route {
        hops,
        known,
        host,
        vault,
    } = route;
    let (saved, print) = (saved_on(&hops), credential_print(&hops));
    let e = match dial(hops, known).await {
        Ok(c) => return Ok(c),
        Err(e) => e,
    };
    let Some(kind) = saved.refused(&e) else {
        return Err(e);
    };
    note(SignInNote::Refused { kind: kind.into() });
    let fresh = refresh()
        .await
        .filter(|(h, _)| credential_print(h) != print);
    let (e, retried) = match fresh {
        Some((hops, known)) => {
            note(SignInNote::Retried {
                vault: vault.to_owned(),
            });
            let again = saved_on(&hops);
            match dial(hops, known).await {
                Ok(c) => {
                    note(SignInNote::Connected);
                    return Ok(c);
                }
                Err(e2) if again.refused(&e2).is_some() => (e2, true),
                Err(e2) => return Err(e2),
            }
        }
        None => (e, false),
    };
    let hop = match &e {
        CoreError::AuthFailed { hop, .. } => Some(hop.clone()),
        _ => None,
    };
    // The server that refused: a jump host's own sign-in is named as itself.
    let refused_at = hop.clone().unwrap_or_else(|| host.to_owned());
    let named = blame(kind, hop)
        .await
        .filter(|b| !b.mine && (retried || now.saturating_sub(b.at) <= RECENT_SECS));
    if let Some(b) = named {
        note(SignInNote::StillRefused {
            host: refused_at,
            kind: kind.into(),
            by: b.by,
            at: u32::try_from(b.at.max(0)).unwrap_or(u32::MAX),
        });
    }
    Err(e)
}

/// Which file and field hold the refused credential `kind` on a route to `target`, given the
/// refusing hop's identity and host when known: the hop's own identity (password, key, one-time
/// code), else the hop's host (one-time code); a proxy is the destination's (`build_hops`: the
/// host being opened decides it). None: no one can be named.
// shortcut: a password or key with no identity file names no one; resolve the source if that case matters.
pub(crate) fn blame_place(
    kind: SavedCredential,
    target: EntityId,
    refusing: Option<(Option<EntityId>, EntityId)>,
) -> Option<(EntityId, &'static str)> {
    let (identity, hop) = match refusing {
        Some((i, h)) => (i, Some(h)),
        None => (None, None),
    };
    match (kind, identity, hop) {
        (SavedCredential::Password | SavedCredential::Key, Some(i), _) => Some((i, "auth")),
        (SavedCredential::OneTimeCode, Some(i), _) => Some((i, "totp")),
        (SavedCredential::OneTimeCode, None, Some(h)) => Some((h, "totp")),
        (SavedCredential::ProxyPassword, _, _) => Some((target, "proxy")),
        _ => None,
    }
}

/// How far back "who set it" looks.
const BLAME_STEPS: usize = 2_000;

impl AppState {
    /// Who last set the saved credential `kind` that host `host`'s route signs in with (through
    /// `identity`, the refusing hop's, when it has one), as the team view names that change's
    /// signer, and when. Display only; None when it can't be told.
    pub(crate) fn credential_blame(
        &self,
        host: EntityId,
        kind: SavedCredential,
        refusing: Option<(Option<EntityId>, EntityId)>,
    ) -> Option<Blame> {
        let (vault, file, field, me) = self
            .with(|u| {
                let v = u.vaults.of_host(host)?;
                let Some((owner, field)) = blame_place(kind, host, refusing) else {
                    return Ok(None);
                };
                Ok(v.entity_file(owner)
                    .map(|f| (v.id(), f, field, u.keys.person())))
            })
            .ok()??;
        let (path, trust) = super::activity::snapshot(self, vault).ok()??;
        let st = hopkeel_core::store::open(&path).ok()?;
        let head = st.head().ok()??;
        let c = st
            .last_change_setting(&head, &file, field, BLAME_STEPS)
            .ok()??;
        let who = TeamView::new(&*st, &trust).signer(&*st, &c).ok()?.ok()?;
        Some(Blame {
            by: who.person,
            at: st.time(&c).ok()?,
            mine: who.id == me,
        })
    }
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::{Arc, Mutex};

    use hopkeel_core::ssh::ResolvedAuth;
    use secrecy::{ExposeSecret, SecretString};

    use super::*;

    fn hops(pw: &str) -> Vec<Hop> {
        vec![Hop {
            label: "db".into(),
            host: "db.example.com".into(),
            port: 22,
            username: "root".into(),
            identity: None,
            auth: ResolvedAuth::Password(SecretString::from(pw.to_owned())),
            totp: None,
            proxy: None,
            agent_forward: false,
        }]
    }

    fn refused() -> CoreError {
        CoreError::AuthFailed {
            hop: "db".into(),
            reason: "server offers: password".into(),
        }
    }

    /// A server that accepts only `good`; counts dials.
    fn server(
        good: &'static str,
        dials: Arc<AtomicUsize>,
    ) -> impl Fn(Vec<Hop>, ()) -> std::future::Ready<Result<u8, CoreError>> {
        move |h: Vec<Hop>, ()| {
            dials.fetch_add(1, Ordering::SeqCst);
            let ok = matches!(&h[0].auth, ResolvedAuth::Password(p) if p.expose_secret() == good);
            std::future::ready(if ok { Ok(7) } else { Err(refused()) })
        }
    }

    type Notes = Arc<Mutex<Vec<SignInNote>>>;

    fn notes() -> (Notes, impl Fn(SignInNote) + Send + Sync) {
        let n: Notes = Arc::default();
        let m = n.clone();
        (n, move |x| m.lock().unwrap().push(x))
    }

    fn route(pw: &str) -> Route<'static, ()> {
        Route {
            hops: hops(pw),
            known: (),
            host: "db",
            vault: "Platform",
        }
    }

    const NOW: i64 = 1_800_000_000;

    fn priya(at: i64) -> Option<Blame> {
        Some(Blame {
            by: "Priya".into(),
            at,
            mine: false,
        })
    }

    #[tokio::test]
    async fn auth_refused_syncs_and_retries_once_with_newer_credential() {
        let dials = Arc::new(AtomicUsize::new(0));
        let synced = Arc::new(AtomicUsize::new(0));
        let (seen, note) = notes();
        let s = synced.clone();
        let got = dial_with_retry(
            route("old"),
            server("new", dials.clone()),
            || {
                s.fetch_add(1, Ordering::SeqCst);
                std::future::ready(Some((hops("new"), ())))
            },
            |_, _| std::future::ready(None),
            &note,
            NOW,
        )
        .await;
        assert_eq!(got.unwrap(), 7);
        assert_eq!(dials.load(Ordering::SeqCst), 2);
        assert_eq!(synced.load(Ordering::SeqCst), 1);
        assert_eq!(
            *seen.lock().unwrap(),
            vec![
                SignInNote::Refused {
                    kind: CredentialKind::Password
                },
                SignInNote::Retried {
                    vault: "Platform".into()
                },
                SignInNote::Connected,
            ]
        );
    }

    #[tokio::test]
    async fn no_retry_when_credential_unchanged_or_error_not_auth() {
        // Nothing changed in the vault: one dial, the refusal stands, no one is named for an
        // old change.
        let dials = Arc::new(AtomicUsize::new(0));
        let (seen, note) = notes();
        let e = dial_with_retry(
            route("old"),
            server("new", dials.clone()),
            || std::future::ready(Some((hops("old"), ()))),
            |_, _| std::future::ready(priya(NOW - RECENT_SECS - 1)),
            &note,
            NOW,
        )
        .await
        .unwrap_err();
        assert!(matches!(e, CoreError::AuthFailed { .. }));
        assert_eq!(dials.load(Ordering::SeqCst), 1);
        assert_eq!(
            *seen.lock().unwrap(),
            vec![SignInNote::Refused {
                kind: CredentialKind::Password
            }]
        );
        // The sync couldn't run quietly: skipped, no retry.
        let dials = Arc::new(AtomicUsize::new(0));
        let (_, note) = notes();
        dial_with_retry(
            route("old"),
            server("new", dials.clone()),
            || std::future::ready(None),
            |_, _| std::future::ready(None),
            &note,
            NOW,
        )
        .await
        .unwrap_err();
        assert_eq!(dials.load(Ordering::SeqCst), 1);
        // Not a sign-in refusal (a changed host key, a timeout): no sync, no retry, no note.
        for err in [CoreError::HostKeyRejected, CoreError::Timeout] {
            let dials = Arc::new(AtomicUsize::new(0));
            let synced = Arc::new(AtomicUsize::new(0));
            let (seen, note) = notes();
            let (d, s) = (dials.clone(), synced.clone());
            let e = dial_with_retry(
                route("old"),
                move |_, ()| {
                    d.fetch_add(1, Ordering::SeqCst);
                    std::future::ready(Err::<u8, _>(match &err {
                        CoreError::Timeout => CoreError::Timeout,
                        _ => CoreError::HostKeyRejected,
                    }))
                },
                || {
                    s.fetch_add(1, Ordering::SeqCst);
                    std::future::ready(Some((hops("new"), ())))
                },
                |_, _| std::future::ready(priya(NOW)),
                &note,
                NOW,
            )
            .await
            .unwrap_err();
            assert!(!matches!(e, CoreError::AuthFailed { .. }));
            assert_eq!(dials.load(Ordering::SeqCst), 1);
            assert_eq!(synced.load(Ordering::SeqCst), 0);
            assert!(seen.lock().unwrap().is_empty());
        }
        // Never a second retry: the newer credential is refused too, and that is the end.
        let dials = Arc::new(AtomicUsize::new(0));
        let (_, note) = notes();
        dial_with_retry(
            route("old"),
            server("other", dials.clone()),
            || std::future::ready(Some((hops("new"), ()))),
            |_, _| std::future::ready(None),
            &note,
            NOW,
        )
        .await
        .unwrap_err();
        assert_eq!(dials.load(Ordering::SeqCst), 2);
    }

    /// Review round 1, I4: the retry dials with what the refresh read (the known hosts, the host
    /// key the first dial accepted included), never the copy from before the first dial.
    #[tokio::test]
    async fn the_retry_dials_with_what_the_refresh_read() {
        let seen: Arc<Mutex<Vec<&'static str>>> = Arc::default();
        let (_, note) = notes();
        let s = seen.clone();
        let route = Route {
            hops: hops("old"),
            known: "read before the first dial",
            host: "db",
            vault: "Platform",
        };
        let got = dial_with_retry(
            route,
            move |h: Vec<Hop>, k: &'static str| {
                s.lock().unwrap().push(k);
                let ok =
                    matches!(&h[0].auth, ResolvedAuth::Password(p) if p.expose_secret() == "new");
                std::future::ready(if ok { Ok(1u8) } else { Err(refused()) })
            },
            || std::future::ready(Some((hops("new"), "read by the refresh"))),
            |_, _| std::future::ready(None),
            &note,
            NOW,
        )
        .await;
        assert_eq!(got.unwrap(), 1);
        assert_eq!(
            *seen.lock().unwrap(),
            vec!["read before the first dial", "read by the refresh"]
        );
    }

    /// Review round 1, M2: blame reads the file of the hop that refused, not the destination's.
    #[test]
    fn blame_reads_the_refusing_hops_file() {
        let (target, jump, ident) = (EntityId::new(), EntityId::new(), EntityId::new());
        let otp = SavedCredential::OneTimeCode;
        assert_eq!(
            blame_place(otp, target, Some((None, jump))),
            Some((jump, "totp"))
        );
        assert_eq!(
            blame_place(otp, target, Some((Some(ident), jump))),
            Some((ident, "totp"))
        );
        assert_eq!(
            blame_place(SavedCredential::Password, target, Some((Some(ident), jump))),
            Some((ident, "auth"))
        );
        assert_eq!(
            blame_place(SavedCredential::Password, target, Some((None, jump))),
            None
        );
        assert_eq!(
            blame_place(SavedCredential::ProxyPassword, target, None),
            Some((target, "proxy"))
        );
    }

    #[tokio::test]
    async fn retry_failure_names_who_changed_it() {
        // The newer password is refused too: name who changed it.
        let (seen, note) = notes();
        dial_with_retry(
            route("old"),
            server("other", Arc::default()),
            || std::future::ready(Some((hops("new"), ()))),
            |_, _| std::future::ready(priya(NOW - 300)),
            &note,
            NOW,
        )
        .await
        .unwrap_err();
        let last = seen.lock().unwrap().last().cloned();
        assert_eq!(
            last,
            Some(SignInNote::StillRefused {
                host: "db".into(),
                kind: CredentialKind::Password,
                by: "Priya".into(),
                at: u32::try_from(NOW - 300).unwrap(),
            })
        );
        // Nothing changed, but someone else set it within 30 days: named too.
        let (seen, note) = notes();
        dial_with_retry(
            route("old"),
            server("new", Arc::default()),
            || std::future::ready(Some((hops("old"), ()))),
            |_, _| std::future::ready(priya(NOW - 3600)),
            &note,
            NOW,
        )
        .await
        .unwrap_err();
        assert!(matches!(
            seen.lock().unwrap().last(),
            Some(SignInNote::StillRefused { by, .. }) if by == "Priya"
        ));
        // Set by this person: no one to ask.
        let (seen, note) = notes();
        dial_with_retry(
            route("old"),
            server("new", Arc::default()),
            || std::future::ready(Some((hops("old"), ()))),
            |_, _| {
                std::future::ready(Some(Blame {
                    by: "me".into(),
                    at: NOW,
                    mine: true,
                }))
            },
            &note,
            NOW,
        )
        .await
        .unwrap_err();
        assert!(!seen
            .lock()
            .unwrap()
            .iter()
            .any(|n| matches!(n, SignInNote::StillRefused { .. })));
    }
}
