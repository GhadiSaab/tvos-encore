//! The connection to Soloist's WebSocket, on its own thread: what Soloist
//! says comes out as [`News`], commands go in with [`Client::send`]. It
//! connects again by itself if the connection drops, until stopped.

use crate::soloist::{Command, Event};
use crate::trace;
use std::net::{SocketAddr, TcpStream};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::Arc;
use std::time::{Duration, Instant};
use tungstenite::{Message, WebSocket};

/// What the connection has to say.
#[allow(clippy::large_enum_variant)]
#[derive(Debug, Clone, PartialEq)]
pub enum News {
    Connected,
    Event(Event),
    /// Lost; trying again.
    Disconnected(String),
}

pub struct Client {
    tx: Sender<Command>,
    stop: Arc<AtomicBool>,
}

impl Client {
    /// Connect to Soloist at `addr`, telling `news` (on the client's thread).
    pub fn spawn(addr: SocketAddr, news: impl Fn(News) + Send + 'static) -> Client {
        let (tx, rx) = mpsc::channel();
        let stop = Arc::new(AtomicBool::new(false));
        let s = stop.clone();
        std::thread::Builder::new().name("encore-ws".into()).spawn(move || run(addr, rx, &s, &news)).expect("spawn the WebSocket thread");
        Client { tx, stop }
    }

    pub fn send(&self, c: Command) {
        let _ = self.tx.send(c);
    }

    pub fn stop(&self) {
        self.stop.store(true, Ordering::SeqCst);
    }
}

impl Drop for Client {
    fn drop(&mut self) {
        self.stop();
    }
}

fn run(addr: SocketAddr, rx: Receiver<Command>, stop: &AtomicBool, news: &dyn Fn(News)) {
    // Since when it's being connected to, and whether the log knows it fails.
    let mut since = Instant::now();
    let mut told = false;
    while !stop.load(Ordering::SeqCst) {
        match connect(addr) {
            Err(why) if !told => {
                told = true;
                trace::warn(format_args!("Soloist's WebSocket doesn't answer, trying again: {why}"));
            }
            Err(_) => {}
            Ok(mut ws) => {
                trace::info(format_args!("connected to Soloist's WebSocket after {} ms", since.elapsed().as_millis()));
                // Whatever was asked while there was no connection is stale.
                while let Ok(c) = rx.try_recv() {
                    trace::warn(format_args!("not sent, there was no connection to Soloist: {c:?}"));
                }
                news(News::Connected);
                let why = serve(&mut ws, &rx, stop, news);
                let _ = ws.close(None);
                if stop.load(Ordering::SeqCst) {
                    return;
                }
                news(News::Disconnected(why));
                (since, told) = (Instant::now(), false);
            }
        }
        std::thread::sleep(Duration::from_millis(500));
    }
}

fn connect(addr: SocketAddr) -> Result<WebSocket<TcpStream>, String> {
    let tcp = TcpStream::connect_timeout(&addr, Duration::from_secs(2)).map_err(|e| e.to_string())?;
    tcp.set_nodelay(true).ok();
    let (ws, _) = tungstenite::client(format!("ws://{addr}/"), tcp).map_err(|e| e.to_string())?;
    ws.get_ref().set_read_timeout(Some(Duration::from_millis(50))).map_err(|e| e.to_string())?;
    Ok(ws)
}

/// Talk until the connection ends; why it did.
fn serve(ws: &mut WebSocket<TcpStream>, rx: &Receiver<Command>, stop: &AtomicBool, news: &dyn Fn(News)) -> String {
    loop {
        if stop.load(Ordering::SeqCst) {
            return "stopped".into();
        }
        while let Ok(c) = rx.try_recv() {
            for m in c.messages() {
                trace::note(log::Level::Debug, format_args!("to Soloist: {m}"));
                if let Err(e) = ws.send(Message::text(m)) {
                    return e.to_string();
                }
            }
        }
        match ws.read() {
            Ok(Message::Text(t)) => {
                trace::note(log::Level::Trace, format_args!("from Soloist: {}", t.as_str()));
                match Event::parse(t.as_str()) {
                    Ok(e) => news(News::Event(e)),
                    Err(e) => trace::warn(format_args!("a message from Soloist not understood: {e}")),
                }
            }
            Ok(Message::Close(_)) => return "closed by Soloist".into(),
            Ok(_) => {}
            Err(tungstenite::Error::Io(e)) if matches!(e.kind(), std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut) => {}
            Err(e) => return e.to_string(),
        }
    }
}
