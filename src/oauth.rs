//! Spotify Web API sign-in with PKCE. The phone's page (see `pair`) asks
//! Spotify with the TV's challenge and passes the short-lived code back;
//! the TV, which alone holds the verifier, trades it for a session and
//! keeps the refresh token.

use crate::error::{Error, Result};
use crate::http::{self, Body};
use serde::{Deserialize, Serialize};
use std::sync::{Arc, Condvar, Mutex};
use std::time::{SystemTime, UNIX_EPOCH};

pub const CALLBACK_URL: &str = "https://ghadisaab.github.io/tvos-encore/oauth-callback/";
pub const SESSION_KEY: &str = "spotify-web-session";
pub const CLIENT_ID_KEY: &str = "spotify-web-client-id";

const TOKEN_URL: &str = "https://accounts.spotify.com/api/token";

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Session {
    pub client_id: String,
    pub access_token: String,
    pub refresh_token: String,
    pub expires_at: u64,
}

impl Session {
    pub fn expired(&self) -> bool {
        self.expires_at <= now_secs().saturating_add(30)
    }
}

/// The signed-in session, shared by every request off the UI thread.
///
/// Spotify replaces the refresh token on every refresh and the old one
/// stops working, so two requests refreshing at once would sign the TV
/// out. The first to find it expired refreshes it; the others wait for
/// that one and use its session. The lock is never held over the network,
/// so the UI thread (signing in or out) never waits on Spotify.
#[derive(Clone, Default)]
pub struct Shared(Arc<(Mutex<State>, Condvar)>);

#[derive(Default)]
struct State {
    session: Option<Session>,
    refreshing: bool,
    /// Bumped on every sign-in and sign-out: a refresh that finishes
    /// after one is dropped.
    generation: u64,
}

impl Shared {
    pub fn new(session: Option<Session>) -> Self {
        let shared = Self::default();
        shared.lock().session = session;
        shared
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, State> {
        self.0 .0.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Signed in, or out.
    pub fn set(&self, session: Option<Session>) {
        let mut state = self.lock();
        state.session = session;
        state.generation += 1;
    }

    /// A session good for a request, refreshed first if it's old: the
    /// session, and whether it's new (to be saved).
    pub fn fresh(&self) -> Result<(Session, bool)> {
        self.fresh_with(refresh)
    }

    fn fresh_with(&self, refresh: impl FnOnce(&Session) -> Result<Session>) -> Result<(Session, bool)> {
        let mut state = self.lock();
        while state.refreshing {
            state = self.0 .1.wait(state).unwrap_or_else(|e| e.into_inner());
        }
        let session = state.session.clone().ok_or(Error::SignedOut)?;
        if !session.expired() {
            return Ok((session, false));
        }
        state.refreshing = true;
        let generation = state.generation;
        drop(state);
        let result = refresh(&session);
        let mut state = self.lock();
        state.refreshing = false;
        self.0 .1.notify_all();
        // Signed in or out meanwhile: however this one went, it's the old
        // account's.
        if state.generation != generation {
            return state.session.clone().map(|s| (s, false)).ok_or(Error::SignedOut);
        }
        let refreshed = result?;
        state.session = Some(refreshed.clone());
        Ok((refreshed, true))
    }
}

/// Trade the phone's code for a session.
pub fn exchange(client_id: &str, verifier: &str, code: &str) -> Result<Session> {
    let bytes = form_post(
        &[("grant_type", "authorization_code"), ("code", code), ("redirect_uri", CALLBACK_URL), ("client_id", client_id), ("code_verifier", verifier)],
        128 << 10,
    )?;
    session_from_response(client_id, &bytes)
}

fn refresh(session: &Session) -> Result<Session> {
    if session.refresh_token.is_empty() {
        return Err(Error::SignIn("Spotify didn't provide a refresh token".into()));
    }
    let bytes = form_post(&[("grant_type", "refresh_token"), ("refresh_token", &session.refresh_token), ("client_id", &session.client_id)], 128 << 10)?;
    let mut refreshed = session_from_response(&session.client_id, &bytes)?;
    if refreshed.refresh_token.is_empty() {
        refreshed.refresh_token = session.refresh_token.clone();
    }
    Ok(refreshed)
}

fn form_post(fields: &[(&str, &str)], limit: u64) -> Result<Vec<u8>> {
    // A refused grant (400) means the code or the refresh token is spent:
    // signing in again is the way out.
    http::request("POST", TOKEN_URL, None, Body::Form(fields), limit).map_err(|err| match err {
        http::Error::Status(code @ (400 | 401)) => Error::SignIn(format!("Spotify answered {code}")),
        err => Error::Http(err),
    })
}

fn now_secs() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default().as_secs()
}

fn session_from_response(client_id: &str, bytes: &[u8]) -> Result<Session> {
    #[derive(Deserialize)]
    struct Response {
        access_token: String,
        #[serde(default)]
        refresh_token: String,
        expires_in: u64,
    }
    let response: Response = serde_json::from_slice(bytes)?;
    if response.access_token.is_empty() {
        return Err(Error::SignIn("Spotify did not return an access token".into()));
    }
    Ok(Session {
        client_id: client_id.to_string(),
        access_token: response.access_token,
        refresh_token: response.refresh_token,
        expires_at: now_secs().saturating_add(response.expires_in),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn token_response_sets_an_expiry() {
        let session = session_from_response("client", br#"{"access_token":"access","refresh_token":"refresh","expires_in":3600}"#).unwrap();
        assert_eq!(session.client_id, "client");
        assert_eq!(session.refresh_token, "refresh");
        assert!(!session.expired());
        assert!(session.access_token == "access");
    }

    #[test]
    fn a_fresh_session_is_used_as_it_is() {
        let s = Session { client_id: "c".into(), access_token: "a".into(), refresh_token: "r".into(), expires_at: u64::MAX };
        let shared = Shared::new(Some(s.clone()));
        assert_eq!(shared.fresh(), Ok((s, false)));
        assert_eq!(Shared::new(None).fresh(), Err(Error::SignedOut));
    }

    #[test]
    fn requests_finding_it_expired_at_once_refresh_it_once() {
        use std::sync::atomic::{AtomicUsize, Ordering};
        let old = Session { client_id: "c".into(), access_token: "old".into(), refresh_token: "r1".into(), expires_at: 0 };
        let shared = Shared::new(Some(old));
        let refreshes = Arc::new(AtomicUsize::new(0));
        let threads: Vec<_> = (0..8)
            .map(|_| {
                let (shared, refreshes) = (shared.clone(), refreshes.clone());
                std::thread::spawn(move || {
                    shared
                        .fresh_with(|s| {
                            refreshes.fetch_add(1, Ordering::SeqCst);
                            std::thread::sleep(std::time::Duration::from_millis(50));
                            Ok(Session { access_token: "new".into(), refresh_token: "r2".into(), expires_at: u64::MAX, ..s.clone() })
                        })
                        .unwrap()
                })
            })
            .collect();
        let tokens: Vec<String> = threads.into_iter().map(|t| t.join().unwrap().0.access_token).collect();
        assert_eq!(refreshes.load(Ordering::SeqCst), 1, "one refresh for all");
        assert!(tokens.iter().all(|t| t == "new"), "{tokens:?}");
    }

    #[test]
    fn a_refresh_finishing_after_a_sign_out_is_dropped() {
        let old = Session { client_id: "c".into(), access_token: "old".into(), refresh_token: "r".into(), expires_at: 0 };
        let shared = Shared::new(Some(old));
        let r = shared.fresh_with(|s| {
            shared.set(None);
            Ok(Session { expires_at: u64::MAX, ..s.clone() })
        });
        assert_eq!(r, Err(Error::SignedOut));
        assert_eq!(shared.fresh(), Err(Error::SignedOut));
    }

    #[test]
    fn a_refresh_refused_after_signing_in_again_leaves_the_new_session() {
        let old = Session { client_id: "c".into(), access_token: "old".into(), refresh_token: "r".into(), expires_at: 0 };
        let new = Session { access_token: "new".into(), expires_at: u64::MAX, ..old.clone() };
        let shared = Shared::new(Some(old));
        let r = shared.fresh_with(|_| {
            shared.set(Some(new.clone()));
            Err(Error::SignIn("spent".into()))
        });
        assert_eq!(r, Ok((new, false)));
    }

    #[test]
    fn an_expired_session_without_a_refresh_token_asks_to_sign_in_again() {
        let s = Session { client_id: "c".into(), access_token: "a".into(), refresh_token: String::new(), expires_at: 0 };
        assert!(matches!(Shared::new(Some(s)).fresh(), Err(Error::SignIn(_))));
    }
}
