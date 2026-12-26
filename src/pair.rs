//! Setting up from a phone, on any network: the TV shows a QR code for a
//! page on GitHub Pages; what the phone sends back (the Soloist key, the
//! Spotify sign-in) goes through Encore's relay (relay/), on a random
//! topic, sealed with AES-GCM under a key that only the QR code holds (it
//! is in the address's `#` part, which browsers never send). The relay
//! sees noise; the TV opens what it can and drops the rest.

use aes_gcm::aead::{Aead, KeyInit};
use aes_gcm::{Aes256Gcm, Nonce};
use base64::engine::general_purpose::URL_SAFE_NO_PAD as B64;
use base64::Engine;
use serde::Deserialize;
use sha2::{Digest, Sha256};
use std::collections::HashSet;
use std::io::{self, Read};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

/// The phone's page.
pub const PAGE: &str = "https://ghadisaab.github.io/tvos-encore/pair/";
/// Where the phone's sealed messages wait for the TV.
pub const RELAY: &str = "https://encore-relay.gsaab.dev";

/// How often the TV looks: often while someone is likely setting up, then
/// less, for a TV left on its QR code.
const LOOK: Duration = Duration::from_secs(2);
const LOOK_IDLE: Duration = Duration::from_secs(10);
const IDLE_AFTER: Duration = Duration::from_secs(600);

/// What the phone asks for: the steps its page shows.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Steps {
    pub key: bool,
    pub account: bool,
}

/// What the phone sent: any of a Soloist key, a sign-in code (with the
/// client ID it was made for, if the phone brought its own).
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
pub struct Message {
    #[serde(default)]
    pub key: Option<String>,
    #[serde(default)]
    pub code: Option<String>,
    #[serde(default)]
    pub client_id: Option<String>,
}

pub struct Pairing {
    url: String,
    steps: Steps,
    verifier: String,
    stop: Arc<AtomicBool>,
}

impl Pairing {
    /// Listen for the phone; `on` gets each message (on the relay's thread)
    /// and this page's `verifier`.
    pub fn start(device: &str, steps: Steps, client_id: &str, on: impl Fn(Message, &str) + Send + 'static) -> io::Result<Self> {
        let topic = format!("encore-{}", hex(&random(16)?));
        let key = random(32)?;
        let verifier = B64.encode(random(32)?);
        let url = page_url(&topic, &key, device, steps, client_id, &challenge(&verifier));
        let cipher = Aes256Gcm::new_from_slice(&key).map_err(io::Error::other)?;
        let stop = Arc::new(AtomicBool::new(false));
        let (s, v) = (stop.clone(), verifier.clone());
        std::thread::Builder::new().name("encore-pair".into()).spawn(move || listen(RELAY, &topic, &cipher, &s, |m| on(m, &v)))?;
        Ok(Self { url, steps, verifier, stop })
    }

    /// The address for the QR code.
    pub fn url(&self) -> &str {
        &self.url
    }

    pub fn steps(&self) -> Steps {
        self.steps
    }

    /// The PKCE secret the phone's sign-in was asked with.
    pub fn verifier(&self) -> &str {
        &self.verifier
    }
}

impl Drop for Pairing {
    fn drop(&mut self) {
        // The relay's thread notices before it looks again, and says
        // nothing more.
        self.stop.store(true, Ordering::SeqCst);
    }
}

fn page_url(topic: &str, key: &[u8], device: &str, steps: Steps, client_id: &str, challenge: &str) -> String {
    let need: Vec<&str> = [(steps.key, "key"), (steps.account, "account")].into_iter().filter(|(on, _)| *on).map(|(_, s)| s).collect();
    let fragment = url::form_urlencoded::Serializer::new(String::new())
        .append_pair("t", topic)
        .append_pair("k", &B64.encode(key))
        .append_pair("d", device)
        .append_pair("c", client_id)
        .append_pair("p", challenge)
        .append_pair("need", &need.join(","))
        .finish();
    format!("{PAGE}#{fragment}")
}

fn challenge(verifier: &str) -> String {
    B64.encode(Sha256::digest(verifier))
}

#[derive(Deserialize)]
struct Waiting {
    messages: Vec<Sealed>,
}

#[derive(Deserialize)]
struct Sealed {
    id: String,
    message: String,
}

fn listen(relay: &str, topic: &str, cipher: &Aes256Gcm, stop: &AtomicBool, on: impl Fn(Message)) {
    let agent = ureq::AgentBuilder::new().timeout_connect(Duration::from_secs(10)).timeout(Duration::from_secs(20)).build();
    let url = format!("{relay}/{topic}");
    let (mut taken, mut unreadable) = (HashSet::new(), HashSet::new());
    let mut active = Instant::now();
    while !stop.load(Ordering::SeqCst) {
        match look(&agent, &url) {
            Ok(messages) => {
                for Sealed { id, message } in messages {
                    if stop.load(Ordering::SeqCst) {
                        return;
                    }
                    if unreadable.contains(&id) {
                        continue;
                    }
                    if !taken.contains(&id) {
                        let Some(m) = open(cipher, &message) else {
                            log::warn!("encore: a message on the pairing relay didn't open");
                            unreadable.insert(id);
                            continue;
                        };
                        active = Instant::now();
                        on(m);
                        taken.insert(id.clone());
                    }
                    // The phone waits for this. If it fails, the message is
                    // still there at the next look, and only this is redone.
                    if let Err(err) = agent.delete(&format!("{url}/{id}")).call() {
                        log::warn!("encore: the pairing relay wasn't told a message arrived: {err}");
                    }
                }
            }
            Err(err) => log::warn!("encore: the pairing relay: {err}"),
        }
        let next = Instant::now() + if active.elapsed() < IDLE_AFTER { LOOK } else { LOOK_IDLE };
        while Instant::now() < next {
            if stop.load(Ordering::SeqCst) {
                return;
            }
            std::thread::sleep(Duration::from_millis(100));
        }
    }
}

/// What waits on the relay for this TV.
fn look(agent: &ureq::Agent, url: &str) -> Result<Vec<Sealed>, String> {
    let body = agent.get(url).call().map_err(|e| e.to_string())?.into_string().map_err(|e| e.to_string())?;
    serde_json::from_str::<Waiting>(&body).map(|w| w.messages).map_err(|e| e.to_string())
}

/// A sealed message: base64url of a 12-byte nonce, then the ciphertext.
fn open(cipher: &Aes256Gcm, sealed: &str) -> Option<Message> {
    let b = B64.decode(sealed.trim().trim_end_matches('=')).ok()?;
    if b.len() < 12 {
        return None;
    }
    let (nonce, ct) = b.split_at(12);
    let plain = cipher.decrypt(Nonce::from_slice(nonce), ct).ok()?;
    serde_json::from_slice(&plain).ok()
}

pub(crate) fn random(len: usize) -> io::Result<Vec<u8>> {
    let mut b = vec![0; len];
    std::fs::File::open("/dev/urandom")?.read_exact(&mut b)?;
    Ok(b)
}

fn hex(b: &[u8]) -> String {
    b.iter().map(|x| format!("{x:02x}")).collect()
}

/// `text` as a QR code (low error correction: a screen is clean, and the
/// modules come out bigger): its modules, `size` × `size`, true for dark.
pub fn qr(text: &str) -> Option<(usize, Vec<bool>)> {
    let q = qrcodegen::QrCode::encode_text(text, qrcodegen::QrCodeEcc::Low).ok()?;
    let n = q.size() as usize;
    let mut m = Vec::with_capacity(n * n);
    for y in 0..n as i32 {
        for x in 0..n as i32 {
            m.push(q.get_module(x, y));
        }
    }
    Some((n, m))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn seal(cipher: &Aes256Gcm, nonce: [u8; 12], json: &str) -> String {
        let mut out = nonce.to_vec();
        out.extend(cipher.encrypt(Nonce::from_slice(&nonce), json.as_bytes()).unwrap());
        B64.encode(out)
    }

    #[test]
    fn the_address_holds_the_steps_and_the_key_after_the_hash() {
        let url = page_url("encore-ab", &[7; 32], "Living room", Steps { key: true, account: true }, "", "chal");
        let (page, fragment) = url.split_once('#').unwrap();
        assert_eq!(page, PAGE, "nothing secret before the #");
        let f: std::collections::HashMap<_, _> = url::form_urlencoded::parse(fragment.as_bytes()).into_owned().collect();
        assert_eq!((f["t"].as_str(), f["d"].as_str(), f["c"].as_str(), f["p"].as_str()), ("encore-ab", "Living room", "", "chal"));
        assert_eq!(B64.decode(&f["k"]).unwrap(), [7; 32]);
        assert_eq!(f["need"], "key,account");
        let url = page_url("t", &[0; 32], "TV", Steps { key: false, account: true }, "id", "c");
        assert!(url.ends_with("need=account"), "{url}");
        assert!(qr(&url).is_some());
    }

    #[test]
    fn only_messages_sealed_with_the_tv_s_key_open() {
        let cipher = Aes256Gcm::new_from_slice(&[1; 32]).unwrap();
        let sealed = seal(&cipher, [9; 12], r#"{"key":"spak_abc123","client_id":null}"#);
        assert_eq!(open(&cipher, &sealed), Some(Message { key: Some("spak_abc123".into()), ..Default::default() }));
        let m = open(&cipher, &seal(&cipher, [3; 12], r#"{"code":"AQB","client_id":"id"}"#)).unwrap();
        assert_eq!((m.code.as_deref(), m.client_id.as_deref()), (Some("AQB"), Some("id")));
        let other = Aes256Gcm::new_from_slice(&[2; 32]).unwrap();
        assert_eq!(open(&other, &sealed), None, "another TV's key");
        assert_eq!(open(&cipher, "not-base64!"), None);
        assert_eq!(open(&cipher, &B64.encode([0; 8])), None, "too short");
    }

    /// A relay that never forgets a message: the first DELETE fails.
    #[test]
    fn a_message_is_taken_once_and_the_relay_is_told() {
        use std::io::{BufRead, BufReader, Write};
        let cipher = Aes256Gcm::new_from_slice(&[1; 32]).unwrap();
        let good = seal(&cipher, [9; 12], r#"{"key":"spak_abc123"}"#);
        let body = format!(r#"{{"messages":[{{"id":"noise","message":"AAAA"}},{{"id":"good","message":"{good}"}}]}}"#);
        let server = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let relay = format!("http://{}", server.local_addr().unwrap());
        let stop = Arc::new(AtomicBool::new(false));
        let (got, messages) = std::sync::mpsc::channel();
        let s = stop.clone();
        let tv = std::thread::spawn(move || listen(&relay, "encore-ab", &cipher, &s, |m| got.send(m).unwrap()));
        let mut asked = Vec::new();
        while asked.len() < 4 {
            let (mut c, _) = server.accept().unwrap();
            let mut lines = BufReader::new(c.try_clone().unwrap()).lines().map(Result::unwrap);
            let request = lines.next().unwrap();
            lines.find(|l| l.is_empty());
            let (status, body) = match request.starts_with("GET") {
                true => ("200 OK", body.as_str()),
                false if asked.len() == 1 => ("500 Oops", ""),
                false => ("200 OK", ""),
            };
            asked.push(request.trim_end_matches(" HTTP/1.1").to_string());
            if asked.len() == 4 {
                stop.store(true, Ordering::SeqCst);
            }
            write!(c, "HTTP/1.1 {status}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len()).unwrap();
        }
        tv.join().unwrap();
        assert_eq!(asked, ["GET /encore-ab", "DELETE /encore-ab/good", "GET /encore-ab", "DELETE /encore-ab/good"]);
        assert_eq!(messages.iter().map(|m| m.key.unwrap()).collect::<Vec<_>>(), ["spak_abc123"], "once, though seen twice");
    }

    #[test]
    fn the_challenge_is_the_verifier_s_sha256() {
        // RFC 7636, appendix B.
        assert_eq!(challenge("dBjftJeZ4CVP-mB92K27uhbUJU1p1r_wW1gFWFOEjXk"), "E9Melhoa2OwvFrEMTJguCHaoeK1t8URWbuGJSstw-cM");
    }
}
