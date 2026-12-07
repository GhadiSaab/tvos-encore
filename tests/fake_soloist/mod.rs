//! A fake Soloist: its WebSocket API on 127.0.0.1, answering Encore's
//! commands with the events a real one sends, about made-up tracks (their
//! covers `demo:<n>`, drawn by Encore, never fetched). It remembers the
//! commands it got, for the tests to check.

use serde_json::{json, Value};
use std::net::TcpListener;
use std::sync::{Arc, Mutex};
use tungstenite::Message;

pub struct Fake {
    pub port: u16,
    pub commands: Arc<Mutex<Vec<Value>>>,
}

fn entity(uri: &str, kind: &str, name: &str) -> Value {
    json!({ "uri": uri, "entity_type": kind, "decorations": { "identity": { "name": name } } })
}

pub fn track(n: u32, title: &str, artist: &str, album: &str) -> Value {
    json!({
        "uri": format!("spotify:track:t{n}"),
        "entity_type": "track",
        "decorations": {
            "identity": { "name": title },
            "visual_identity": { "cover": [ { "url": format!("demo:{n}"), "size": "xlarge" }, { "url": format!("demo:{n}"), "size": "default" } ] },
            "parent": { "entity": entity(&format!("spotify:album:a{n}"), "album", album) },
            "creators": [ { "entity": entity("spotify:artist:x", "artist", artist) } ],
            "playback": { "duration_ms": 214_000, "content_ratings": if n == 1 { json!(["EXPLICIT"]) } else { json!([]) } }
        }
    })
}

struct State {
    logged_in: bool,
    active: bool,
    playing: bool,
    position: u64,
    current: usize,
    shuffle: bool,
    tracks: Vec<Value>,
}

impl State {
    fn playback(&self) -> Value {
        json!({
            "type": "playback_state",
            "status": if !self.active { "idle" } else if self.playing { "playing" } else { "paused" },
            "item": if self.active { self.tracks[self.current].clone() } else { Value::Null },
            "context": entity("spotify:playlist:p1", "playlist", "Late Night Drive"),
            "position": { "position_ms": self.position, "timestamp_ms": 1_000_000, "speed": 1.0 },
            "volume": 65,
            "is_active": self.active,
            "options": { "shuffle": self.shuffle, "repeat": "off", "playback_speed": 1.0, "modes": {} },
            "available_actions": {}
        })
    }

    fn queue(&self) -> Value {
        let upcoming: Vec<Value> = self.tracks[self.current + 1..]
            .iter()
            .map(|t| json!({ "uid": t["uri"], "source": "context", "item": t }))
            .collect();
        json!({ "type": "queue_changed", "previous": [], "upcoming": upcoming })
    }

    fn answer(&mut self, c: &Value) -> Vec<Value> {
        let name = c["command"].as_str().unwrap_or("");
        let mut out = match name {
            "get_auth_state" => vec![json!({ "type": "auth_state", "logged_in": self.logged_in, "is_active": self.active, "device_name": "Living room" })],
            "get_state" => vec![self.playback()],
            "get_queue" => vec![self.queue()],
            "pause" => {
                self.playing = false;
                vec![json!({ "type": "playback_changed", "status": "paused" })]
            }
            "play" => {
                self.playing = true;
                vec![json!({ "type": "playback_changed", "status": "playing" })]
            }
            "skip_next" | "skip_prev" => {
                self.current = if name == "skip_next" { (self.current + 1).min(self.tracks.len() - 1) } else { self.current.saturating_sub(1) };
                self.position = 0;
                vec![json!({ "type": "track_changed", "item": self.tracks[self.current] }), self.queue()]
            }
            "seek" => {
                self.position = c["position_ms"].as_u64().unwrap_or(0);
                vec![json!({ "type": "position_sync", "position": { "position_ms": self.position, "timestamp_ms": 1_000_000, "speed": 1.0 } })]
            }
            "set_shuffle" => {
                self.shuffle = c["enabled"].as_bool().unwrap_or(false);
                vec![json!({ "type": "options_changed", "options": { "shuffle": self.shuffle, "repeat": "off" } })]
            }
            _ => vec![],
        };
        out.push(json!({ "type": "command_result", "command": name }));
        out
    }
}

/// Start one: `active`, a phone chose it and plays the first of four tracks.
pub fn start(active: bool) -> Fake {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let commands = Arc::new(Mutex::new(Vec::new()));
    let state = Arc::new(Mutex::new(State {
        logged_in: active,
        active,
        playing: true,
        position: 73_000,
        current: 0,
        shuffle: false,
        tracks: vec![
            track(1, "Neon Harbour", "The Night Shift", "Low Tide"),
            track(2, "Paper Satellites", "Mira Vale", "Orbit"),
            track(3, "Glasshouse", "Odd Weather", "Seasons"),
            track(4, "Slow Motion City", "The Night Shift", "Low Tide"),
        ],
    }));
    let seen = commands.clone();
    std::thread::spawn(move || {
        for conn in listener.incoming() {
            let Ok(conn) = conn else { continue };
            let (state, seen) = (state.clone(), seen.clone());
            std::thread::spawn(move || {
                let Ok(mut ws) = tungstenite::accept(conn) else { return };
                while let Ok(m) = ws.read() {
                    let Message::Text(t) = m else { continue };
                    let Ok(c) = serde_json::from_str::<Value>(&t) else { continue };
                    seen.lock().unwrap().push(c.clone());
                    let answers = state.lock().unwrap().answer(&c);
                    for a in answers {
                        if ws.send(Message::Text(a.to_string())).is_err() {
                            return;
                        }
                    }
                }
            });
        }
    });
    Fake { port, commands }
}

impl Fake {
    /// The names of the commands it got, in order.
    pub fn names(&self) -> Vec<String> {
        self.commands.lock().unwrap().iter().filter_map(|c| c["command"].as_str().map(String::from)).collect()
    }
}
