//! Where each remote desktop server's sign-in stands, in memory only (M3b-R1): signed out,
//! signing in, signed in as someone, or signed in once but needing it again. The session (with
//! its token) is held here and handed out only to code in this process; what the app shows is
//! [`SignInState`], which holds no token.
use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use super::Session;
use crate::model::EntityId;
use crate::{CoreError, Result};

/// A server's sign-in, as the app may show it. Holds nothing secret.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SignInState {
    /// Not signed in on this run of the app.
    SignedOut,
    /// A sign-in is under way (a form, or the single sign-on window).
    SigningIn,
    /// Signed in as this user.
    SignedIn {
        /// The user name the server signed in.
        username: String,
    },
    /// Was signed in, but the server no longer accepts it.
    SignInNeeded,
}

#[derive(Default)]
struct Slot {
    session: Option<Arc<Session>>,
    /// Before the current sign-in started: where a sign-in that doesn't finish goes back to.
    before: Option<SignInState>,
    state: Option<SignInState>,
    attempt: u64,
}

impl Slot {
    fn state(&self) -> SignInState {
        self.state.clone().unwrap_or(SignInState::SignedOut)
    }
}

/// Every server's sign-in. Cheap to share; all methods lock briefly and never across I/O.
#[derive(Default)]
pub struct Sessions {
    slots: Mutex<HashMap<EntityId, Slot>>,
}

/// How [`Sessions::finish`] went. A session handed back here is valid on the server and no
/// longer held: sign it out there.
#[derive(Debug)]
#[must_use]
pub enum Finished {
    /// Signed in; `replaced` is the session it took over from, if any.
    Won {
        /// The earlier session of this server.
        replaced: Option<Arc<Session>>,
    },
    /// The attempt was no longer the newest (signed out meanwhile): this session isn't kept.
    Lost(Session),
}

/// One sign-in under way, returned by [`Sessions::begin`]. Only the newest attempt may finish.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[must_use]
pub struct Attempt {
    server: EntityId,
    n: u64,
}

impl Sessions {
    /// An empty table: every server signed out.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    fn with<T>(&self, id: EntityId, f: impl FnOnce(&mut Slot) -> T) -> T {
        let mut g = self
            .slots
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        f(g.entry(id).or_default())
    }

    /// Where `id`'s sign-in stands.
    #[must_use]
    pub fn state(&self, id: EntityId) -> SignInState {
        self.with(id, |s| s.state())
    }

    /// Starts a sign-in: the state becomes `SigningIn`.
    ///
    /// Errors: `InvalidInput` when one is already under way for this server.
    pub fn begin(&self, id: EntityId) -> Result<Attempt> {
        self.with(id, |s| {
            if s.state() == SignInState::SigningIn {
                return Err(CoreError::InvalidInput(
                    "a sign-in to this server is already under way".into(),
                ));
            }
            s.attempt += 1;
            s.before = Some(s.state());
            s.state = Some(SignInState::SigningIn);
            Ok(Attempt {
                server: id,
                n: s.attempt,
            })
        })
    }

    /// Ends a sign-in with `session`. Refused ([`Finished::Lost`]) if `a` is no longer the
    /// newest attempt, say because the server was signed out meanwhile.
    pub fn finish(&self, a: Attempt, session: Session) -> Finished {
        self.with(a.server, |s| {
            if s.attempt != a.n || s.state() != SignInState::SigningIn {
                return Finished::Lost(session);
            }
            s.state = Some(SignInState::SignedIn {
                username: session.username.clone(),
            });
            s.before = None;
            Finished::Won {
                replaced: s.session.replace(Arc::new(session)),
            }
        })
    }

    /// Ends a sign-in that didn't sign in (cancelled, refused, more fields needed): the state
    /// goes back to what it was before.
    pub fn abandon(&self, a: Attempt) {
        self.with(a.server, |s| {
            if s.attempt == a.n && s.state() == SignInState::SigningIn {
                s.state = s.before.take();
            }
        });
    }

    /// Cancels the sign-in under way for `id`, if any: the state goes back to what it was, and
    /// the attempt moves on, so that attempt's late return finishes nothing. Returns `true` when
    /// one was cancelled.
    pub fn cancel(&self, id: EntityId) -> bool {
        self.with(id, |s| {
            if s.state() != SignInState::SigningIn {
                return false;
            }
            s.attempt += 1;
            s.state = s.before.take();
            true
        })
    }

    /// The signed-in session, for a REST call or a tunnel.
    ///
    /// Errors: `SignInNeeded` when not signed in.
    pub fn session(&self, id: EntityId) -> Result<Arc<Session>> {
        self.with(id, |s| s.session.clone().ok_or(CoreError::SignInNeeded))
    }

    /// The server refused `session`: forget it; the state becomes `SignInNeeded`. Returns
    /// `true` when that changed the state.
    ///
    /// Only `session` itself: a slow call made with an older session must not undo a newer
    /// sign-in (review I2).
    pub fn expired(&self, id: EntityId, session: &Arc<Session>) -> bool {
        self.with(id, |s| {
            if !s
                .session
                .as_ref()
                .is_some_and(|held| Arc::ptr_eq(held, session))
            {
                return false;
            }
            s.session = None;
            if s.state() == SignInState::SigningIn {
                // A sign-in that doesn't finish goes back to "needed", not "signed in".
                s.before = Some(SignInState::SignInNeeded);
            } else {
                s.state = Some(SignInState::SignInNeeded);
            }
            true
        })
    }

    /// Signs out here (the caller tells the server): returns the session to sign out with.
    /// Any sign-in under way is left to finish into nothing.
    pub fn sign_out(&self, id: EntityId) -> Option<Arc<Session>> {
        self.with(id, |s| {
            s.attempt += 1;
            s.state = None;
            s.before = None;
            s.session.take()
        })
    }

    /// Signs every server out here, as locking the app does (final review M5): returns each
    /// held session, to sign out on its server. Sign-ins under way finish into nothing.
    pub fn sign_out_all(&self) -> Vec<(EntityId, Arc<Session>)> {
        let mut g = self
            .slots
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        g.iter_mut()
            .filter_map(|(id, s)| {
                s.attempt += 1;
                s.state = None;
                s.before = None;
                s.session.take().map(|session| (*id, session))
            })
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use secrecy::SecretString;

    fn session(user: &str) -> Session {
        Session {
            token: SecretString::from("tok".to_string()),
            username: user.into(),
            data_source: "postgresql".into(),
            data_sources: vec![],
        }
    }

    fn won(f: Finished) -> Option<Arc<Session>> {
        match f {
            Finished::Won { replaced } => replaced,
            Finished::Lost(_) => panic!("lost"),
        }
    }

    fn sign_in(t: &Sessions, id: EntityId, user: &str) -> Arc<Session> {
        let a = t.begin(id).unwrap();
        let _ = won(t.finish(a, session(user)));
        t.session(id).unwrap()
    }

    #[test]
    fn signing_everyone_out_hands_back_every_session_and_ends_sign_ins() {
        let t = Sessions::new();
        let (a, b, c) = (EntityId::new(), EntityId::new(), EntityId::new());
        let sa = sign_in(&t, a, "ana");
        let sb = sign_in(&t, b, "ben");
        let pending = t.begin(c).unwrap();
        let mut out = t.sign_out_all();
        out.sort_by_key(|(_, s)| s.username.clone());
        assert_eq!(out.len(), 2);
        assert!(out[0].0 == a && Arc::ptr_eq(&out[0].1, &sa));
        assert!(out[1].0 == b && Arc::ptr_eq(&out[1].1, &sb));
        for id in [a, b, c] {
            assert_eq!(t.state(id), SignInState::SignedOut);
            assert!(t.session(id).is_err());
        }
        // The sign-in under way when it happened signs nobody in.
        assert!(matches!(
            t.finish(pending, session("cara")),
            Finished::Lost(_)
        ));
        assert_eq!(t.state(c), SignInState::SignedOut);
    }

    #[test]
    fn a_stale_expiry_leaves_a_newer_session_alone() {
        // Review I2: a slow call made with session A reports it expired after B signed in.
        let t = Sessions::new();
        let id = EntityId::new();
        let a = sign_in(&t, id, "ana");
        let b = sign_in(&t, id, "ana");
        assert!(!t.expired(id, &a), "A is not what the slot holds");
        assert!(Arc::ptr_eq(&t.session(id).unwrap(), &b));
        assert_eq!(
            t.state(id),
            SignInState::SignedIn {
                username: "ana".into()
            }
        );
        assert!(t.expired(id, &b));
        assert_eq!(t.state(id), SignInState::SignInNeeded);
    }

    #[test]
    fn an_expiry_during_a_first_sign_in_keeps_it_signed_out_when_cancelled() {
        // Review I2: no session existed, so a cancelled first sign-in is "signed out".
        let t = Sessions::new();
        let id = EntityId::new();
        let old = Arc::new(session("ana"));
        let a = t.begin(id).unwrap();
        assert!(!t.expired(id, &old));
        t.abandon(a);
        assert_eq!(t.state(id), SignInState::SignedOut);
    }

    #[test]
    fn a_session_that_loses_or_is_replaced_comes_back_to_be_signed_out() {
        // Review M1: both are valid on the server and must be signed out there.
        let t = Sessions::new();
        let id = EntityId::new();
        let first = sign_in(&t, id, "ana");
        let a = t.begin(id).unwrap();
        let replaced = won(t.finish(a, session("ana"))).expect("the first session comes back");
        assert!(Arc::ptr_eq(&replaced, &first));
        let a = t.begin(id).unwrap();
        let _ = t.sign_out(id);
        match t.finish(a, session("late")) {
            Finished::Lost(s) => assert_eq!(s.username, "late"),
            Finished::Won { .. } => panic!("a stale attempt can't win"),
        }
    }

    #[test]
    fn a_sign_in_goes_signed_out_signing_in_signed_in() {
        let t = Sessions::new();
        let id = EntityId::new();
        assert_eq!(t.state(id), SignInState::SignedOut);
        assert!(matches!(t.session(id), Err(CoreError::SignInNeeded)));
        let a = t.begin(id).unwrap();
        assert_eq!(t.state(id), SignInState::SigningIn);
        assert!(t.begin(id).is_err(), "one at a time");
        assert!(won(t.finish(a, session("ana"))).is_none());
        assert_eq!(
            t.state(id),
            SignInState::SignedIn {
                username: "ana".into()
            }
        );
        assert_eq!(t.session(id).unwrap().username, "ana");
    }

    #[test]
    fn a_cancelled_sign_in_goes_back_and_its_late_return_is_dropped() {
        let t = Sessions::new();
        let id = EntityId::new();
        // Nothing under way: nothing to cancel.
        assert!(!t.cancel(id));
        let a = t.begin(id).unwrap();
        assert!(t.cancel(id));
        assert_eq!(t.state(id), SignInState::SignedOut);
        // The window's answer arrives after the cancel: it signs nobody in.
        assert!(matches!(t.finish(a, session("ana")), Finished::Lost(_)));
        assert!(t.session(id).is_err());
        // A new sign-in can start, and its own abandon isn't undone by the old attempt's.
        let b = t.begin(id).unwrap();
        t.abandon(a);
        assert_eq!(t.state(id), SignInState::SigningIn);
        assert!(matches!(t.finish(b, session("ana")), Finished::Won { .. }));
        // A signed-in server stays signed in when there is nothing to cancel.
        assert!(!t.cancel(id));
        assert!(t.session(id).is_ok());
    }

    #[test]
    fn an_abandoned_sign_in_goes_back() {
        let t = Sessions::new();
        let id = EntityId::new();
        let a = t.begin(id).unwrap();
        t.abandon(a);
        assert_eq!(t.state(id), SignInState::SignedOut);
        // From "sign-in needed", a cancelled sign-in leaves it needed.
        let s = sign_in(&t, id, "ana");
        assert!(t.expired(id, &s));
        assert_eq!(t.state(id), SignInState::SignInNeeded);
        let a = t.begin(id).unwrap();
        t.abandon(a);
        assert_eq!(t.state(id), SignInState::SignInNeeded);
    }

    #[test]
    fn expiry_forgets_the_session() {
        let t = Sessions::new();
        let id = EntityId::new();
        let s = sign_in(&t, id, "ana");
        assert!(t.expired(id, &s));
        assert!(!t.expired(id, &s), "only once");
        assert!(matches!(t.session(id), Err(CoreError::SignInNeeded)));
    }

    #[test]
    fn a_sign_out_wins_over_a_sign_in_under_way() {
        let t = Sessions::new();
        let id = EntityId::new();
        let a = t.begin(id).unwrap();
        assert!(t.sign_out(id).is_none());
        assert!(
            matches!(t.finish(a, session("ana")), Finished::Lost(_)),
            "a stale attempt can't finish"
        );
        assert_eq!(t.state(id), SignInState::SignedOut);
        assert!(t.session(id).is_err());
    }

    #[test]
    fn a_sign_in_from_before_a_sign_out_cant_finish_a_newer_one() {
        // Signed out mid sign-in, then signing in again: the first attempt's late answer must
        // not take the second one's place.
        let t = Sessions::new();
        let id = EntityId::new();
        let first = t.begin(id).unwrap();
        let _ = t.sign_out(id);
        let second = t.begin(id).unwrap();
        assert!(matches!(t.finish(first, session("old")), Finished::Lost(_)));
        assert_eq!(t.state(id), SignInState::SigningIn);
        assert!(won(t.finish(second, session("new"))).is_none());
        assert_eq!(t.session(id).unwrap().username, "new");
    }

    #[test]
    fn servers_are_independent() {
        let t = Sessions::new();
        let (x, y) = (EntityId::new(), EntityId::new());
        sign_in(&t, x, "ana");
        assert_eq!(t.state(y), SignInState::SignedOut);
        let b = t.begin(y).unwrap();
        assert!(matches!(
            t.finish(
                Attempt {
                    server: y,
                    n: b.n + 1
                },
                session("ben")
            ),
            Finished::Lost(_)
        ));
    }
}
