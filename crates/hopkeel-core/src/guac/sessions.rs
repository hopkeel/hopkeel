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

    /// Ends a sign-in with `session`; ignored (returning `false`) if `a` is no longer the
    /// newest attempt, say because the server was signed out meanwhile.
    pub fn finish(&self, a: Attempt, session: Session) -> bool {
        self.with(a.server, |s| {
            if s.attempt != a.n || s.state() != SignInState::SigningIn {
                return false;
            }
            s.state = Some(SignInState::SignedIn {
                username: session.username.clone(),
            });
            s.before = None;
            s.session = Some(Arc::new(session));
            true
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

    /// The signed-in session, for a REST call or a tunnel.
    ///
    /// Errors: `SignInNeeded` when not signed in.
    pub fn session(&self, id: EntityId) -> Result<Arc<Session>> {
        self.with(id, |s| s.session.clone().ok_or(CoreError::SignInNeeded))
    }

    /// The server refused the session: forget it; the state becomes `SignInNeeded`. Returns
    /// `true` when that changed the state.
    pub fn expired(&self, id: EntityId) -> bool {
        self.with(id, |s| {
            let was = s.session.take().is_some();
            if was && s.state() != SignInState::SigningIn {
                s.state = Some(SignInState::SignInNeeded);
            }
            if s.state() == SignInState::SigningIn {
                s.before = Some(SignInState::SignInNeeded);
            }
            was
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

    #[test]
    fn a_sign_in_goes_signed_out_signing_in_signed_in() {
        let t = Sessions::new();
        let id = EntityId::new();
        assert_eq!(t.state(id), SignInState::SignedOut);
        assert!(matches!(t.session(id), Err(CoreError::SignInNeeded)));
        let a = t.begin(id).unwrap();
        assert_eq!(t.state(id), SignInState::SigningIn);
        assert!(t.begin(id).is_err(), "one at a time");
        assert!(t.finish(a, session("ana")));
        assert_eq!(
            t.state(id),
            SignInState::SignedIn {
                username: "ana".into()
            }
        );
        assert_eq!(t.session(id).unwrap().username, "ana");
    }

    #[test]
    fn an_abandoned_sign_in_goes_back() {
        let t = Sessions::new();
        let id = EntityId::new();
        let a = t.begin(id).unwrap();
        t.abandon(a);
        assert_eq!(t.state(id), SignInState::SignedOut);
        // From "sign-in needed", a cancelled sign-in leaves it needed.
        let a = t.begin(id).unwrap();
        assert!(t.finish(a, session("ana")));
        assert!(t.expired(id));
        assert_eq!(t.state(id), SignInState::SignInNeeded);
        let a = t.begin(id).unwrap();
        t.abandon(a);
        assert_eq!(t.state(id), SignInState::SignInNeeded);
    }

    #[test]
    fn expiry_forgets_the_session() {
        let t = Sessions::new();
        let id = EntityId::new();
        let a = t.begin(id).unwrap();
        assert!(t.finish(a, session("ana")));
        assert!(t.expired(id));
        assert!(!t.expired(id), "only once");
        assert!(matches!(t.session(id), Err(CoreError::SignInNeeded)));
    }

    #[test]
    fn a_sign_out_wins_over_a_sign_in_under_way() {
        let t = Sessions::new();
        let id = EntityId::new();
        let a = t.begin(id).unwrap();
        assert!(t.sign_out(id).is_none());
        assert!(!t.finish(a, session("ana")), "a stale attempt can't finish");
        assert_eq!(t.state(id), SignInState::SignedOut);
        assert!(t.session(id).is_err());
    }

    #[test]
    fn servers_are_independent() {
        let t = Sessions::new();
        let (x, y) = (EntityId::new(), EntityId::new());
        let a = t.begin(x).unwrap();
        assert!(t.finish(a, session("ana")));
        assert_eq!(t.state(y), SignInState::SignedOut);
        let b = t.begin(y).unwrap();
        assert!(!t.finish(
            Attempt {
                server: y,
                n: b.n + 1
            },
            session("ben")
        ));
    }
}
