//! Spotify Web API sign-in with PKCE. The TV keeps the verifier and refresh
//! token; a static callback page forwards only the short-lived code to the
//! TV's local setup endpoint.

use crate::setup;
use base64::Engine;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{SocketAddr, TcpListener, TcpStream};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};
use url::Url;

pub const CALLBACK_URL: &str = "https://ghadisaab.github.io/tvos-encore/oauth-callback/";
pub const SESSION_KEY: &str = "spotify-web-session";
pub const CLIENT_ID_KEY: &str = "spotify-web-client-id";

const TOKEN_URL: &str = "https://accounts.spotify.com/api/token";
const AUTHORIZE_URL: &str = "https://accounts.spotify.com/authorize";
const SCOPES: &str = "user-read-private user-read-recently-played user-top-read user-library-read user-library-modify playlist-read-private playlist-read-collaborative user-follow-read user-follow-modify playlist-modify-public user-read-playback-state user-modify-playback-state";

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

#[derive(Debug, Clone, PartialEq)]
pub struct OAuthCode {
    pub code: String,
}

pub struct Flow {
    authorization_url: String,
    client_id: String,
    verifier: String,
    stop: Arc<AtomicBool>,
    addr: SocketAddr,
}

impl Flow {
    pub fn start(client_id: &str, received: impl Fn(OAuthCode) + Send + 'static) -> std::io::Result<Option<Self>> {
        let Some(endpoints) = setup::endpoints()? else {
            return Ok(None);
        };
        let listener = TcpListener::bind(endpoints.bind)?;
        let addr = listener.local_addr()?;
        let token = setup::token()?;
        let callback_url = endpoints.url(addr, &token);
        let verifier = base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(random(32)?);
        let challenge = base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(Sha256::digest(&verifier));
        let nonce = base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(random(18)?);
        let state_value = serde_json::json!({ "callback": callback_url, "nonce": nonce });
        let state = base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(serde_json::to_vec(&state_value).map_err(std::io::Error::other)?);
        let authorization_url = authorize_url(client_id, &state, &challenge);
        let stop = Arc::new(AtomicBool::new(false));
        let expected_state = state;
        let thread_stop = stop.clone();
        std::thread::Builder::new().name("encore-oauth".into()).spawn(move || {
            for conn in listener.incoming() {
                if thread_stop.load(Ordering::SeqCst) {
                    return;
                }
                let Ok(conn) = conn else { continue };
                let _ = conn.set_read_timeout(Some(Duration::from_secs(10)));
                if let Some(code) = answer(conn, &token, &expected_state) {
                    received(OAuthCode { code });
                    return;
                }
            }
        })?;
        Ok(Some(Self { authorization_url, client_id: client_id.to_string(), verifier, stop, addr }))
    }

    pub fn authorization_url(&self) -> &str {
        &self.authorization_url
    }

    pub fn exchange(&self, code: &OAuthCode) -> Result<Session, String> {
        let bytes = form_post(
            &[
                ("grant_type", "authorization_code"),
                ("code", &code.code),
                ("redirect_uri", CALLBACK_URL),
                ("client_id", &self.client_id),
                ("code_verifier", &self.verifier),
            ],
            128 << 10,
        )?;
        session_from_response(&self.client_id, &bytes)
    }
}

impl Drop for Flow {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
        let _ = TcpStream::connect_timeout(&self.addr, Duration::from_millis(200));
    }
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

fn authorize_url(client_id: &str, state: &str, challenge: &str) -> String {
    let mut url = Url::parse(AUTHORIZE_URL).expect("Spotify authorize URL");
    url.query_pairs_mut()
        .append_pair("response_type", "code")
        .append_pair("client_id", client_id)
        .append_pair("redirect_uri", CALLBACK_URL)
        .append_pair("scope", SCOPES)
        .append_pair("state", state)
        .append_pair("code_challenge_method", "S256")
        .append_pair("code_challenge", challenge)
        .append_pair("show_dialog", "true");
    url.into()
}

fn answer(mut stream: TcpStream, token: &str, expected_state: &str) -> Option<String> {
    let mut reader = BufReader::new(stream.try_clone().ok()?);
    let mut line = String::new();
    reader.read_line(&mut line).ok()?;
    let target = line.split_whitespace().nth(1)?;
    let (path, query) = target.split_once('?').unwrap_or((target, ""));
    if path.trim_start_matches('/') != token {
        reply(&mut stream, "404 Not Found", "Not here.");
        return None;
    }
    let values = setup::form_value(query, "code");
    let state = setup::form_value(query, "state")?;
    if state != expected_state {
        reply(&mut stream, "400 Bad Request", "The sign-in does not match this TV.");
        return None;
    }
    let code = values?;
    reply(
        &mut stream,
        "200 OK",
        "<!doctype html><meta name=viewport content=\"width=device-width,initial-scale=1\"><title>Encore</title><style>body{font-family:system-ui;background:#0b0d10;color:#f3f5f8;display:grid;place-items:center;min-height:90vh;text-align:center}</style><h1>Signed in</h1><p>You can return to the TV.</p>",
    );
    Some(code)
}

fn reply(stream: &mut TcpStream, status: &str, body: &str) {
    let _ = write!(
        stream,
        "HTTP/1.1 {status}\r\nContent-Type: text/html; charset=utf-8\r\nContent-Length: {}\r\nCache-Control: no-store\r\nReferrer-Policy: no-referrer\r\nConnection: close\r\n\r\n{body}",
        body.len()
    );
}

fn random(len: usize) -> std::io::Result<Vec<u8>> {
    let mut bytes = vec![0; len];
    std::fs::File::open("/dev/urandom")?.read_exact(&mut bytes)?;
    Ok(bytes)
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
    fn pkce_url_has_a_public_callback_and_a_code_challenge() {
        let url = Url::parse(&authorize_url("public-client", "state", "challenge")).unwrap();
        let query: std::collections::HashMap<_, _> = url.query_pairs().into_owned().collect();
        assert_eq!(query["client_id"], "public-client");
        assert_eq!(query["redirect_uri"], CALLBACK_URL);
        assert_eq!(query["response_type"], "code");
        assert_eq!(query["code_challenge_method"], "S256");
        assert_eq!(query["code_challenge"], "challenge");
        assert_eq!(query["state"], "state");
        assert!(query["scope"].contains("user-library-read"));
    }

    #[test]
    fn token_response_sets_an_expiry() {
        let session = session_from_response("client", br#"{"access_token":"access","refresh_token":"refresh","expires_in":3600}"#).unwrap();
        assert_eq!(session.client_id, "client");
        assert_eq!(session.refresh_token, "refresh");
        assert!(!session.expired());
        assert!(session.access_token == "access");
    }
}
