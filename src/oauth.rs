//! Spotify Web API sign-in with PKCE. The phone's page (see `pair`) asks
//! Spotify with the TV's challenge and passes the short-lived code back;
//! the TV, which alone holds the verifier, trades it for a session and
//! keeps the refresh token.

use serde::{Deserialize, Serialize};
use std::io::Read;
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

/// Trade the phone's code for a session.
pub fn exchange(client_id: &str, verifier: &str, code: &str) -> Result<Session, String> {
    let bytes = form_post(
        &[("grant_type", "authorization_code"), ("code", code), ("redirect_uri", CALLBACK_URL), ("client_id", client_id), ("code_verifier", verifier)],
        128 << 10,
    )?;
    session_from_response(client_id, &bytes)
}

pub fn refresh(session: &Session) -> Result<Session, String> {
    if session.refresh_token.is_empty() {
        return Err("Spotify didn't provide a refresh token".into());
    }
    let bytes = form_post(&[("grant_type", "refresh_token"), ("refresh_token", &session.refresh_token), ("client_id", &session.client_id)], 128 << 10)?;
    let mut refreshed = session_from_response(&session.client_id, &bytes)?;
    if refreshed.refresh_token.is_empty() {
        refreshed.refresh_token = session.refresh_token.clone();
    }
    Ok(refreshed)
}

fn form_post(fields: &[(&str, &str)], limit: u64) -> Result<Vec<u8>, String> {
    let response = ureq::post(TOKEN_URL).set("Accept", "application/json").send_form(fields).map_err(|err| err.to_string())?;
    let mut bytes = Vec::new();
    response.into_reader().take(limit + 1).read_to_end(&mut bytes).map_err(|err| err.to_string())?;
    if bytes.len() as u64 > limit {
        return Err("Spotify's sign-in response was too large".into());
    }
    Ok(bytes)
}

fn now_secs() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default().as_secs()
}

fn session_from_response(client_id: &str, bytes: &[u8]) -> Result<Session, String> {
    #[derive(Deserialize)]
    struct Response {
        access_token: String,
        #[serde(default)]
        refresh_token: String,
        expires_in: u64,
    }
    let response: Response = serde_json::from_slice(bytes).map_err(|err| format!("Spotify sign-in: {err}"))?;
    if response.access_token.is_empty() {
        return Err("Spotify did not return an access token".into());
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
}
