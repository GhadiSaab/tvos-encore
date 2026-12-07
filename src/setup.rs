//! Setting up from a phone: while Encore asks for a key, it serves a small
//! page on the home network, at an address with a one-time token in it
//! (shown as a QR code on the TV). The key typed there comes back to the
//! app; nothing else is served.

use std::io::{self, BufRead, BufReader, Read, Write};
use std::net::{Ipv4Addr, SocketAddr, SocketAddrV4, TcpListener, TcpStream, UdpSocket};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Duration;

pub struct Page {
    url: String,
    stop: Arc<AtomicBool>,
    addr: SocketAddr,
}

/// This box's address on the home network: the interface the default
/// route leaves from (no packet is sent).
pub(crate) fn lan_ip() -> Option<Ipv4Addr> {
    let s = UdpSocket::bind("0.0.0.0:0").ok()?;
    s.connect("192.0.2.1:9").ok()?;
    match s.local_addr().ok()? {
        SocketAddr::V4(addr) => Some(*addr.ip()),
        SocketAddr::V6(_) => None,
    }
}

fn usable_ip(ip: Ipv4Addr) -> bool {
    !ip.is_unspecified() && !ip.is_loopback() && !ip.is_multicast() && !ip.is_broadcast()
}

pub(crate) struct Endpoints {
    pub(crate) bind: SocketAddrV4,
    pub(crate) advertised: Option<SocketAddrV4>,
}

impl Endpoints {
    fn new(local: Option<Ipv4Addr>, cmdline: &str) -> Option<Self> {
        let local = local.filter(|ip| usable_ip(*ip))?;
        let advertised = match cmdline.split_whitespace().find_map(|arg| arg.strip_prefix("tvos.encore-setup=")) {
            None => None,
            Some(value) => {
                let addr: SocketAddrV4 = value.parse().ok()?;
                if !usable_ip(*addr.ip()) || addr.port() == 0 {
                    return None;
                }
                Some(addr)
            }
        };
        let bind = SocketAddrV4::new(local, advertised.map_or(0, |addr| addr.port()));
        Some(Self { bind, advertised })
    }

    pub(crate) fn url(&self, bound: SocketAddr, token: &str) -> String {
        let address = self.advertised.map(SocketAddr::V4).unwrap_or(bound);
        format!("http://{address}/{token}")
    }
}

pub(crate) fn endpoints() -> io::Result<Option<Endpoints>> {
    let cmdline = std::fs::read_to_string("/proc/cmdline").unwrap_or_default();
    Ok(Endpoints::new(lan_ip(), &cmdline))
}

pub(crate) fn token() -> io::Result<String> {
    let mut b = [0u8; 12];
    std::fs::File::open("/dev/urandom")?.read_exact(&mut b)?;
    Ok(b.iter().map(|x| format!("{x:02x}")).collect())
}

impl Page {
    /// Serve the page; `key` gets what is sent from it (on the page's thread).
    pub fn serve(device: &str, key: impl Fn(String) + Send + 'static) -> io::Result<Option<Page>> {
        endpoints().map(|endpoints| endpoints.map(|endpoints| Self::serve_at(endpoints, device, key)).transpose())?
    }

    fn serve_at(endpoints: Endpoints, device: &str, key: impl Fn(String) + Send + 'static) -> io::Result<Page> {
        let listener = TcpListener::bind(endpoints.bind)?;
        let addr = listener.local_addr()?;
        let token = token()?;
        let url = endpoints.url(addr, &token);
        let stop = Arc::new(AtomicBool::new(false));
        let s = stop.clone();
        let device = device.to_string();
        std::thread::Builder::new().name("encore-setup".into()).spawn(move || {
            for conn in listener.incoming() {
                if s.load(Ordering::SeqCst) {
                    return;
                }
                if let Ok(c) = conn {
                    let _ = c.set_read_timeout(Some(Duration::from_secs(10)));
                    if let Some(k) = answer(c, &token, &device) {
                        key(k);
                    }
                }
            }
        })?;
        Ok(Page { url, stop, addr })
    }

    pub fn url(&self) -> &str {
        &self.url
    }
}

impl Drop for Page {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
        let _ = TcpStream::connect_timeout(&self.addr, Duration::from_millis(200));
    }
}

/// Answer one request; the key, if it brought one.
fn answer(mut c: TcpStream, token: &str, device: &str) -> Option<String> {
    let mut r = BufReader::new(c.try_clone().ok()?);
    let mut line = String::new();
    r.read_line(&mut line).ok()?;
    let mut parts = line.split_whitespace();
    let (method, path) = (parts.next()?, parts.next()?);
    let mut length = 0usize;
    loop {
        let mut h = String::new();
        if r.read_line(&mut h).ok()? == 0 || h == "\r\n" || h == "\n" {
            break;
        }
        if let Some((k, v)) = h.split_once(':') {
            if k.eq_ignore_ascii_case("content-length") {
                length = v.trim().parse().unwrap_or(0);
            }
        }
    }
    let ours = path.trim_start_matches('/') == token;
    let reply = |c: &mut TcpStream, status: &str, body: &str| {
        let _ = write!(
            c,
            "HTTP/1.1 {status}\r\nContent-Type: text/html; charset=utf-8\r\nContent-Length: {}\r\nCache-Control: no-store\r\nReferrer-Policy: no-referrer\r\nConnection: close\r\n\r\n{body}",
            body.len()
        );
    };
    match (method, ours) {
        ("GET", true) => {
            reply(&mut c, "200 OK", &page(device, None));
            None
        }
        ("POST", true) if length <= 4096 => {
            let mut body = vec![0u8; length];
            r.read_exact(&mut body).ok()?;
            let key = form_value(&String::from_utf8_lossy(&body), "key").unwrap_or_default();
            if crate::manager::plausible_key(&key) {
                reply(&mut c, "200 OK", &done(device));
                Some(key.trim().to_string())
            } else {
                reply(&mut c, "200 OK", &page(device, Some("That doesn't look like a key. Copy it again from Spotify's page.")));
                None
            }
        }
        _ => {
            reply(&mut c, "404 Not Found", "<!doctype html><title>Not here</title>");
            None
        }
    }
}

/// A field of an `application/x-www-form-urlencoded` body.
pub fn form_value(body: &str, name: &str) -> Option<String> {
    body.split('&').find_map(|kv| {
        let (k, v) = kv.split_once('=')?;
        (k == name).then(|| percent_decode(v))
    })
}

fn percent_decode(s: &str) -> String {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        match b[i] {
            b'+' => out.push(b' '),
            b'%' if i + 2 < b.len() => match u8::from_str_radix(std::str::from_utf8(&b[i + 1..i + 3]).unwrap_or(""), 16) {
                Ok(x) => {
                    out.push(x);
                    i += 2;
                }
                Err(_) => out.push(b'%'),
            },
            x => out.push(x),
        }
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn escape(s: &str) -> String {
    s.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;").replace('"', "&quot;")
}

const STYLE: &str = "body{font-family:system-ui,sans-serif;background:#0B0D10;color:#F3F5F8;max-width:34rem;margin:0 auto;padding:1.5rem;line-height:1.5}\
a{color:#7AB8FF}input{width:100%;box-sizing:border-box;font-size:1.1rem;padding:.8rem;border-radius:.6rem;border:1px solid #2E333B;background:#15181D;color:#F3F5F8}\
button{margin-top:1rem;width:100%;font-size:1.1rem;padding:.8rem;border:0;border-radius:.6rem;background:#1DB954;color:#fff}.err{color:#FF7A7A}ol{padding-left:1.2rem}";

fn page(device: &str, error: Option<&str>) -> String {
    let err = error.map(|e| format!("<p class=err>{}</p>", escape(e))).unwrap_or_default();
    format!(
        "<!doctype html><meta name=viewport content=\"width=device-width,initial-scale=1\"><title>Encore</title><style>{STYLE}</style>\
<h1>Spotify on {d}</h1>\
<ol><li>Open <a href=\"https://developer.spotify.com/dashboard\" target=_blank rel=noreferrer>Spotify for Developers</a> and log in with a Premium account.</li>\
<li>Open <b>Spotify Soloist API Key</b>, accept the terms, and generate a key.</li>\
<li>Copy it here.</li></ol>{err}\
<form method=post><input name=key autocomplete=off autocapitalize=off spellcheck=false placeholder=\"Soloist API key\" required><button>Send to the TV</button></form>\
<p>The key stays on the TV. Once it is set, anyone at home picks the TV in the Spotify app, Free or Premium.</p>",
        d = escape(device)
    )
}

fn done(device: &str) -> String {
    format!(
        "<!doctype html><meta name=viewport content=\"width=device-width,initial-scale=1\"><title>Encore</title><style>{STYLE}</style>\
<h1>Done</h1><p>{d} has the key. Open Spotify, tap the devices icon and pick {d}.</p>",
        d = escape(device)
    )
}

/// `text` as a QR code: its modules, `size` × `size`, true for dark.
pub fn qr(text: &str) -> Option<(usize, Vec<bool>)> {
    let q = qrcodegen::QrCode::encode_text(text, qrcodegen::QrCodeEcc::Medium).ok()?;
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

    fn request(addr: &str, raw: &str) -> String {
        let mut c = TcpStream::connect(addr).unwrap();
        c.write_all(raw.as_bytes()).unwrap();
        let mut out = String::new();
        c.read_to_string(&mut out).unwrap();
        out
    }

    #[test]
    fn the_page_takes_a_key_with_its_token_only() {
        let (tx, rx) = std::sync::mpsc::channel();
        let endpoints = Endpoints { bind: SocketAddrV4::new(Ipv4Addr::LOCALHOST, 0), advertised: None };
        let page = Page::serve_at(endpoints, "Living room", move |k| tx.send(k).unwrap()).unwrap();
        let (_, rest) = page.url().split_once("://").unwrap();
        let (host, token) = rest.split_once('/').unwrap();
        let port = host.rsplit_once(':').unwrap().1;
        let addr = format!("127.0.0.1:{port}");

        let got = request(&addr, &format!("GET /{token} HTTP/1.1\r\nHost: x\r\n\r\n"));
        assert!(got.starts_with("HTTP/1.1 200") && got.contains("Spotify on Living room"), "{got}");
        assert!(request(&addr, "GET /wrong HTTP/1.1\r\n\r\n").starts_with("HTTP/1.1 404"));
        assert!(request(&addr, "POST /wrong HTTP/1.1\r\nContent-Length: 16\r\n\r\nkey=abcdefgh1234").starts_with("HTTP/1.1 404"));
        let bad = request(&addr, &format!("POST /{token} HTTP/1.1\r\nContent-Length: 9\r\n\r\nkey=a+b+c"));
        assert!(bad.contains("doesn't look like a key"));
        let ok = request(&addr, &format!("POST /{token} HTTP/1.1\r\nContent-Length: 20\r\n\r\nkey=abcd%2Defgh-1234"));
        assert!(ok.contains("has the key"), "{ok}");
        assert_eq!(rx.recv_timeout(Duration::from_secs(2)).unwrap(), "abcd-efgh-1234");
        assert!(rx.try_recv().is_err(), "only the good key came");
    }

    #[test]
    fn a_tv_advertises_its_bound_lan_address() {
        let endpoints = Endpoints::new(Some("192.168.1.20".parse().unwrap()), "quiet").unwrap();
        assert_eq!(endpoints.bind.to_string(), "192.168.1.20:0");
        assert_eq!(endpoints.url("192.168.1.20:41234".parse().unwrap(), "abc"), "http://192.168.1.20:41234/abc");
    }

    #[test]
    fn qemu_listens_on_the_guest_but_advertises_the_forwarded_address() {
        let guest = "10.0.2.15".parse().unwrap();
        let endpoints = Endpoints::new(Some(guest), "quiet tvos.encore-setup=192.168.1.139:8765").unwrap();
        assert_eq!(endpoints.bind.to_string(), "10.0.2.15:8765");
        assert_eq!(endpoints.url(endpoints.bind.into(), "abc"), "http://192.168.1.139:8765/abc");
    }

    #[test]
    fn no_qr_without_an_appropriate_address() {
        assert!(Endpoints::new(None, "quiet").is_none());
        assert!(Endpoints::new(Some(Ipv4Addr::LOCALHOST), "quiet").is_none());
        let guest = Some("10.0.2.15".parse().unwrap());
        for value in ["off", "127.0.0.1:8765", "0.0.0.0:8765", "192.168.1.139:0", "broken"] {
            assert!(Endpoints::new(guest, &format!("tvos.encore-setup={value}")).is_none());
        }
    }

    #[test]
    fn form_values_are_decoded() {
        assert_eq!(form_value("a=1&key=x%2By+z", "key").as_deref(), Some("x+y z"));
        assert_eq!(form_value("key=100%", "key").as_deref(), Some("100%"));
        assert_eq!(form_value("a=1", "key"), None);
    }

    #[test]
    fn an_address_is_a_qr_code() {
        let (n, m) = qr("http://192.168.1.20:41234/0123456789abcdef01234567").unwrap();
        assert_eq!(m.len(), n * n);
        assert!(n >= 25);
        // The finder pattern's corner.
        assert!(m[0] && m[6] && !m[7]);
    }
}
