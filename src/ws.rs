//! The connection to Soloist's WebSocket API, on a thread: what it says
//! goes to `on`, commands go out through [`Ws::send`].

use crate::soloist::{self, Incoming};
use serde_json::json;
use std::net::{SocketAddr, TcpStream};
use std::sync::mpsc::{self, Receiver, Sender, TryRecvError};
use std::time::{Duration, Instant};
use tungstenite::{Message, WebSocket};

#[derive(Debug)]
pub enum WsEvent {
    Message(Box<Incoming>),
    Closed(String),
}

pub struct Ws {
    tx: Sender<String>,
}

impl Ws {
    pub fn send(&self, command: String) {
        let _ = self.tx.send(command);
    }
}

/// What is asked as soon as it is connected: the whole picture.
pub fn hello() -> Vec<String> {
    vec![soloist::simple("get_auth_state"), soloist::simple("get_state"), soloist::command("get_queue", json!({ "limit": 20 }))]
}

fn open(addr: SocketAddr) -> Result<WebSocket<TcpStream>, String> {
    let tcp = TcpStream::connect_timeout(&addr, Duration::from_secs(3)).map_err(|e| e.to_string())?;
    let _ = tcp.set_nodelay(true);
    let (ws, _) = tungstenite::client(format!("ws://{addr}/"), tcp).map_err(|e| e.to_string())?;
    // Short reads: commands waiting go out between them.
    ws.get_ref().set_read_timeout(Some(Duration::from_millis(50))).map_err(|e| e.to_string())?;
    Ok(ws)
}

fn would_block(e: &tungstenite::Error) -> bool {
    matches!(e, tungstenite::Error::Io(io) if matches!(io.kind(), std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut))
}

pub fn connect(addr: SocketAddr, mut on: impl FnMut(WsEvent) + Send + 'static) -> Ws {
    let (tx, rx): (Sender<String>, Receiver<String>) = mpsc::channel();
    for c in hello() {
        let _ = tx.send(c);
    }
    std::thread::Builder::new()
        .name("encore-ws".into())
        .spawn(move || {
            let mut ws = match open(addr) {
                Ok(ws) => ws,
                Err(e) => return on(WsEvent::Closed(e)),
            };
            loop {
                loop {
                    match rx.try_recv() {
                        Ok(c) => {
                            if let Err(e) = ws.send(Message::Text(c)) {
                                return on(WsEvent::Closed(e.to_string()));
                            }
                        }
                        Err(TryRecvError::Empty) => break,
                        // The app let go of it: done.
                        Err(TryRecvError::Disconnected) => {
                            let _ = ws.close(None);
                            return;
                        }
                    }
                }
                match ws.read() {
                    Ok(Message::Text(t)) => {
                        if let Some(m) = soloist::parse(&t) {
                            on(WsEvent::Message(Box::new(m)));
                        }
                    }
                    Ok(Message::Close(_)) => return on(WsEvent::Closed("Soloist closed the connection".into())),
                    Ok(_) => {}
                    Err(e) if would_block(&e) => {}
                    Err(e) => return on(WsEvent::Closed(e.to_string())),
                }
            }
        })
        .expect("thread");
    Ws { tx }
}

/// Headless: connect, send `commands`, and read until Soloist is quiet for
/// `quiet` (or `max` has passed). Pictures then don't depend on timing.
pub fn exchange(addr: SocketAddr, commands: &[String], quiet: Duration, max: Duration) -> Result<Vec<Incoming>, String> {
    let mut ws = open(addr)?;
    for c in commands {
        ws.send(Message::Text(c.clone())).map_err(|e| e.to_string())?;
    }
    let start = Instant::now();
    let mut last = Instant::now();
    let mut out = Vec::new();
    while last.elapsed() < quiet && start.elapsed() < max {
        match ws.read() {
            Ok(Message::Text(t)) => {
                last = Instant::now();
                out.extend(soloist::parse(&t));
            }
            Ok(Message::Close(_)) => break,
            Ok(_) => {}
            Err(e) if would_block(&e) => {}
            Err(e) => return Err(e.to_string()),
        }
    }
    let _ = ws.close(None);
    Ok(out)
}
