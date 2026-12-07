//! First run: Soloist needs a key made with the viewer's Spotify account,
//! too long to type with a remote. The TV serves a small page on the home
//! network (its address in a QR code, with a one-time token in it); the
//! viewer opens it on their phone, gets a key from Spotify's page and
//! pastes it. The key is kept readable by Encore only.

use std::io::{BufRead, BufReader, Read, Write};
use std::net::{SocketAddr, TcpListener, TcpStream, UdpSocket};
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Duration;

/// Where Spotify explains Soloist and makes keys.
pub const KEY_PAGE: &str = "https://developer.spotify.com/documentation/soloist";

pub fn load_key(path: &Path) -> Option<String> {
    std::fs::read_to_string(path).ok().map(|k| k.trim().to_string()).filter(|k| valid_key(k))
}

pub fn save_key(path: &Path, key: &str) -> std::io::Result<()> {
    use std::os::unix::fs::OpenOptionsExt;
    let tmp = path.with_extension("tmp");
    let _ = std::fs::remove_file(&tmp);
    let mut f = std::fs::OpenOptions::new().write(true).create_new(true).mode(0o600).open(&tmp)?;
    f.write_all(key.as_bytes())?;
    f.sync_all()?;
    std::fs::rename(tmp, path)
}

pub fn valid_key(k: &str) -> bool {
    (8..=512).contains(&k.len()) && k.bytes().all(|b| b.is_ascii_alphanumeric() || b"-_.:=+/".contains(&b))
}

/// The box's address on the home network (no packet is sent).
pub fn lan_ip() -> Option<std::net::IpAddr> {
    let s = UdpSocket::bind("0.0.0.0:0").ok()?;
    s.connect("192.0.2.1:9").ok()?;
    Some(s.local_addr().ok()?.ip()).filter(|ip| !ip.is_loopback() && !ip.is_unspecified())
}

pub fn token() -> String {
    let mut b = [0u8; 8];
    if let Ok(mut f) = std::fs::File::open("/dev/urandom") {
        let _ = f.read_exact(&mut b);
    }
    b.iter().map(|x| format!("{x:02x}")).collect()
}

pub struct Server {
    pub url: String,
    stop: Arc<AtomicBool>,
    addr: SocketAddr,
}

impl Server {
    /// Serve the page on `port` (0: any); `on_key` gets a pasted key.
    pub fn start(ip: std::net::IpAddr, port: u16, device: &str, on_key: impl Fn(String) + Send + 'static) -> std::io::Result<Server> {
        let listener = TcpListener::bind((std::net::Ipv4Addr::UNSPECIFIED, port))?;
        let addr = listener.local_addr()?;
        let token = token();
        let url = format!("http://{ip}:{}/{token}", addr.port());
        let stop = Arc::new(AtomicBool::new(false));
        let (stop2, device) = (stop.clone(), device.to_string());
        std::thread::Builder::new().name("encore-setup".into()).spawn(move || {
            for conn in listener.incoming() {
                if stop2.load(Ordering::SeqCst) {
                    return;
                }
                if let Ok(c) = conn {
                    let _ = c.set_read_timeout(Some(Duration::from_secs(10)));
                    if let Some(key) = serve(c, &token, &device) {
                        on_key(key);
                    }
                }
            }
        })?;
        Ok(Server { url, stop, addr })
    }

    pub fn stop(&self) {
        self.stop.store(true, Ordering::SeqCst);
        let _ = TcpStream::connect(("127.0.0.1", self.addr.port()));
    }
}

impl Drop for Server {
    fn drop(&mut self) {
        self.stop();
    }
}

fn html_escape(s: &str) -> String {
    s.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;").replace('"', "&quot;")
}

fn page(device: &str, note: &str) -> String {
    format!(
        r#"<!doctype html><html><head><meta charset="utf-8"><meta name="viewport" content="width=device-width,initial-scale=1"><title>Encore</title>
<style>body{{font-family:system-ui,sans-serif;background:#0b0d10;color:#eee;max-width:34em;margin:2em auto;padding:0 1em}}a{{color:#ff8a50}}input,button{{font-size:1.1em;width:100%;padding:.6em;margin:.4em 0;border-radius:.4em;border:0}}button{{background:#d9480f;color:#fff}}</style></head>
<body><h1>Encore</h1><p>{note}</p><ol><li>Open <a href="{KEY_PAGE}" target="_blank">Spotify's Soloist page</a>, sign in with a Spotify Premium account and make a key.</li><li>Paste it here.</li></ol>
<form method="post"><input name="key" autocomplete="off" placeholder="Soloist key" required><button>Use this key</button></form>
<p>Then choose “{device}” in the Spotify app.</p></body></html>"#,
        device = html_escape(device),
    )
}

fn respond(mut c: TcpStream, status: &str, body: &str) {
    let _ = write!(
        c,
        "HTTP/1.1 {status}\r\nContent-Type: text/html; charset=utf-8\r\nContent-Length: {}\r\nCache-Control: no-store\r\nConnection: close\r\n\r\n{body}",
        body.len()
    );
}

fn form_value(body: &str, name: &str) -> Option<String> {
    body.split('&').find_map(|kv| {
        let (k, v) = kv.split_once('=')?;
        (k == name).then(|| url_decode(v))
    })
}

fn url_decode(s: &str) -> String {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        match b[i] {
            b'+' => out.push(b' '),
            b'%' if i + 2 < b.len() => {
                match u8::from_str_radix(std::str::from_utf8(&b[i + 1..i + 3]).unwrap_or("zz"), 16) {
                    Ok(v) => {
                        out.push(v);
                        i += 2;
                    }
                    Err(_) => out.push(b'%'),
                }
            }
            x => out.push(x),
        }
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// One request: the page, or a key posted to it.
fn serve(c: TcpStream, token: &str, device: &str) -> Option<String> {
    let mut r = BufReader::new(c.try_clone().ok()?);
    let mut line = String::new();
    r.read_line(&mut line).ok()?;
    let mut parts = line.split_whitespace();
    let (method, path) = (parts.next()?.to_string(), parts.next()?.to_string());
    let mut length = 0usize;
    loop {
        let mut h = String::new();
        if r.read_line(&mut h).ok()? == 0 || h.trim().is_empty() {
            break;
        }
        if let Some((k, v)) = h.split_once(':') {
            if k.eq_ignore_ascii_case("content-length") {
                length = v.trim().parse().unwrap_or(0);
            }
        }
    }
    if path.trim_start_matches('/') != token {
        respond(c, "404 Not Found", "<h1>Not here</h1><p>Scan the code on the TV again.</p>");
        return None;
    }
    match method.as_str() {
        "GET" => {
            respond(c, "200 OK", &page(device, "Set up Encore, the TV's Spotify player."));
            None
        }
        "POST" if length <= 4096 => {
            let mut body = vec![0; length];
            r.read_exact(&mut body).ok()?;
            let key = form_value(&String::from_utf8_lossy(&body), "key").map(|k| k.trim().to_string());
            match key.filter(|k| valid_key(k)) {
                Some(k) => {
                    respond(c, "200 OK", "<!doctype html><meta name=viewport content='width=device-width'><body style='font-family:system-ui;background:#0b0d10;color:#eee'><h1>Thanks</h1><p>Look at the TV.</p>");
                    Some(k)
                }
                None => {
                    respond(c, "400 Bad Request", &page(device, "That doesn't look like a key: copy it again."));
                    None
                }
            }
        }
        _ => {
            respond(c, "405 Method Not Allowed", "");
            None
        }
    }
}

/// The QR code of `text`: dark modules, `scale` pixels each, a quiet zone
/// of 4 modules. Rows of RGB pixels, and the side.
pub fn qr(text: &str, scale: u32) -> Option<(Vec<u8>, u32)> {
    let code = qrcode::QrCode::with_error_correction_level(text, qrcode::EcLevel::M).ok()?;
    let n = code.width() as u32;
    let side = (n + 8) * scale;
    let mut px = vec![255u8; (side * side * 3) as usize];
    let colors = code.to_colors();
    for y in 0..n {
        for x in 0..n {
            if colors[(y * n + x) as usize] == qrcode::Color::Dark {
                for dy in 0..scale {
                    let row = ((y + 4) * scale + dy) * side;
                    for dx in 0..scale {
                        let i = ((row + (x + 4) * scale + dx) * 3) as usize;
                        px[i..i + 3].copy_from_slice(&[0, 0, 0]);
                    }
                }
            }
        }
    }
    Some((px, side))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn http(addr: &str, req: &str) -> String {
        let mut c = TcpStream::connect(addr).unwrap();
        c.write_all(req.as_bytes()).unwrap();
        let mut out = String::new();
        c.read_to_string(&mut out).unwrap();
        out
    }

    #[test]
    fn the_page_takes_a_key_with_the_token_only() {
        let (tx, rx) = std::sync::mpsc::channel();
        let tx = std::sync::Mutex::new(tx);
        let s = Server::start("127.0.0.1".parse().unwrap(), 0, "Living room <TV>", move |k| tx.lock().unwrap().send(k).unwrap()).unwrap();
        let (host, path) = s.url.trim_start_matches("http://").split_once('/').unwrap();
        let page = http(host, &format!("GET /{path} HTTP/1.1\r\nHost: x\r\n\r\n"));
        assert!(page.starts_with("HTTP/1.1 200") && page.contains(KEY_PAGE) && page.contains("Living room &lt;TV&gt;"), "{page}");
        assert!(http(host, "GET /nope HTTP/1.1\r\n\r\n").starts_with("HTTP/1.1 404"));
        let body = "key=abc%2Bdef-123456";
        let r = http(host, &format!("POST /{path} HTTP/1.1\r\nContent-Length: {}\r\n\r\n{body}", body.len()));
        assert!(r.starts_with("HTTP/1.1 200"), "{r}");
        assert_eq!(rx.recv_timeout(Duration::from_secs(5)).unwrap(), "abc+def-123456");
        let body = "key=%3Cscript%3E";
        assert!(http(host, &format!("POST /{path} HTTP/1.1\r\nContent-Length: {}\r\n\r\n{body}", body.len())).starts_with("HTTP/1.1 400"));
    }

    #[test]
    fn the_key_is_private() {
        let p = std::env::temp_dir().join(format!("encore-key-{}", std::process::id()));
        save_key(&p, "abcdefgh1234").unwrap();
        use std::os::unix::fs::PermissionsExt;
        assert_eq!(std::fs::metadata(&p).unwrap().permissions().mode() & 0o777, 0o600);
        assert_eq!(load_key(&p).as_deref(), Some("abcdefgh1234"));
        let _ = std::fs::remove_file(p);
    }

    #[test]
    fn a_qr_code() {
        let (px, side) = qr("http://192.168.1.20:8080/0123456789abcdef", 4).unwrap();
        assert_eq!(px.len() as u32, side * side * 3);
        // Quiet zone white, the finder's corner black.
        assert_eq!(&px[..3], &[255, 255, 255]);
        let i = ((16 * side + 16) * 3) as usize;
        assert_eq!(&px[i..i + 3], &[0, 0, 0]);
    }
}
