//! Soloist's WebSocket API (developer.spotify.com/documentation/soloist):
//! what it says, read into what Encore shows, and the commands it takes.

use serde_json::{json, Value};

#[derive(Debug, Clone, Default, PartialEq)]
pub struct Track {
    pub uri: String,
    pub title: String,
    pub artists: String,
    pub album: String,
    /// The biggest cover there is.
    pub cover: Option<String>,
    /// A small one, for the queue and Home.
    pub thumb: Option<String>,
    pub duration_ms: u64,
    pub explicit: bool,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum Status {
    #[default]
    Idle,
    Playing,
    Paused,
    Buffering,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum Repeat {
    #[default]
    Off,
    Context,
    Track,
}

#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct Position {
    pub position_ms: u64,
    /// Wall clock (ms since 1970) when it was there.
    pub timestamp_ms: u64,
    pub speed: f64,
}

impl Position {
    /// Where it is at `now_ms` (wall clock), moving at `speed`.
    pub fn at(&self, now_ms: u64, moving: bool) -> u64 {
        if !moving {
            return self.position_ms;
        }
        let ran = now_ms.saturating_sub(self.timestamp_ms) as f64 * self.speed;
        self.position_ms + ran as u64
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Options {
    pub shuffle: bool,
    pub repeat: Repeat,
}

/// What a context is called ("Playlist · Chill"), from its entity.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Context {
    pub uri: String,
    pub name: String,
    pub kind: String,
}

#[derive(Debug, Clone, PartialEq)]
pub enum Incoming {
    Auth { logged_in: bool, is_active: bool, device_name: String },
    State {
        status: Status,
        track: Option<Track>,
        context: Option<Context>,
        position: Option<Position>,
        volume: Option<u32>,
        is_active: bool,
        options: Options,
    },
    TrackChanged(Option<Track>),
    PlaybackChanged(Status),
    Volume(u32),
    DeviceChanged { is_active: Option<bool> },
    ContextChanged(Option<Context>),
    OptionsChanged(Options),
    Position(Position),
    Queue(Vec<Track>),
    CommandResult(String),
    Error(String),
    Other(String),
}

fn name(entity: &Value) -> String {
    entity["decorations"]["identity"]["name"].as_str().unwrap_or_default().to_string()
}

fn size_rank(s: &str) -> u8 {
    match s {
        "small" => 1,
        "default" => 2,
        "large" => 3,
        "xlarge" => 4,
        _ => 0,
    }
}

pub fn track(item: &Value) -> Option<Track> {
    let uri = item["uri"].as_str()?.to_string();
    let d = &item["decorations"];
    let covers: Vec<(&str, u8)> = d["visual_identity"]["cover"]
        .as_array()
        .map(|a| a.iter().filter_map(|c| Some((c["url"].as_str()?, size_rank(c["size"].as_str().unwrap_or(""))))).collect())
        .unwrap_or_default();
    let cover = covers.iter().max_by_key(|c| c.1).map(|c| c.0.to_string());
    // The smallest at least "default" (300 px), else whatever there is.
    let thumb = covers
        .iter()
        .filter(|c| c.1 >= 2)
        .min_by_key(|c| c.1)
        .or_else(|| covers.iter().max_by_key(|c| c.1))
        .map(|c| c.0.to_string());
    let artists: Vec<String> =
        d["creators"].as_array().map(|a| a.iter().map(|c| name(&c["entity"])).filter(|n| !n.is_empty()).collect()).unwrap_or_default();
    let explicit = d["playback"]["content_ratings"]
        .as_array()
        .is_some_and(|r| r.iter().any(|x| x.to_string().to_ascii_lowercase().contains("explicit")));
    Some(Track {
        uri,
        title: name(item),
        artists: artists.join(", "),
        album: name(&d["parent"]["entity"]),
        cover,
        thumb,
        duration_ms: d["playback"]["duration_ms"].as_u64().unwrap_or(0),
        explicit,
    })
}

fn context(v: &Value) -> Option<Context> {
    let uri = v["uri"].as_str()?.to_string();
    Some(Context { name: name(v), kind: v["entity_type"].as_str().unwrap_or_default().to_string(), uri })
}

fn status(v: &Value) -> Status {
    match v.as_str() {
        Some("playing") => Status::Playing,
        Some("paused") => Status::Paused,
        Some("buffering") => Status::Buffering,
        _ => Status::Idle,
    }
}

fn position(v: &Value) -> Option<Position> {
    Some(Position {
        position_ms: v["position_ms"].as_u64()?,
        timestamp_ms: v["timestamp_ms"].as_u64().unwrap_or(0),
        speed: v["speed"].as_f64().unwrap_or(1.0),
    })
}

fn options(v: &Value) -> Options {
    let repeat = match v["repeat"].as_str() {
        Some("context") => Repeat::Context,
        Some("track") => Repeat::Track,
        _ => Repeat::Off,
    };
    Options { shuffle: v["shuffle"].as_bool().unwrap_or(false), repeat }
}

pub fn parse(text: &str) -> Option<Incoming> {
    let v: Value = serde_json::from_str(text).ok()?;
    let kind = v["type"].as_str()?;
    Some(match kind {
        "auth_state" => Incoming::Auth {
            logged_in: v["logged_in"].as_bool().unwrap_or(false),
            is_active: v["is_active"].as_bool().unwrap_or(false),
            device_name: v["device_name"].as_str().unwrap_or_default().to_string(),
        },
        "playback_state" => Incoming::State {
            status: status(&v["status"]),
            track: track(&v["item"]),
            context: context(&v["context"]),
            position: position(&v["position"]),
            volume: v["volume"].as_u64().map(|x| x as u32),
            is_active: v["is_active"].as_bool().unwrap_or(false),
            options: options(&v["options"]),
        },
        "track_changed" => Incoming::TrackChanged(track(&v["item"])),
        "playback_changed" => Incoming::PlaybackChanged(status(&v["status"])),
        "volume_changed" => Incoming::Volume(v["volume"].as_u64().unwrap_or(0) as u32),
        "device_changed" => Incoming::DeviceChanged { is_active: v["is_active"].as_bool() },
        "context_changed" => Incoming::ContextChanged(context(&v["context"])),
        "options_changed" => Incoming::OptionsChanged(options(&v["options"])),
        "position_sync" => Incoming::Position(position(&v["position"])?),
        "queue_changed" => Incoming::Queue(
            v["upcoming"].as_array().map(|a| a.iter().filter_map(|e| track(&e["item"])).collect()).unwrap_or_default(),
        ),
        "command_result" => Incoming::CommandResult(v["command"].as_str().unwrap_or_default().to_string()),
        "error" => Incoming::Error(v["message"].as_str().unwrap_or_default().to_string()),
        other => Incoming::Other(other.to_string()),
    })
}

/// A command, as text for the socket.
pub fn command(name: &str, args: Value) -> String {
    let mut v = json!({ "type": "command", "command": name });
    if let (Some(o), Value::Object(a)) = (v.as_object_mut(), args) {
        o.extend(a);
    }
    v.to_string()
}

pub fn simple(name: &str) -> String {
    command(name, Value::Null)
}

#[cfg(test)]
pub mod sample {
    //! What a Soloist says, for the tests and the headless demo.
    pub fn track_json(n: u32, title: &str, artist: &str, album: &str) -> String {
        format!(
            r#"{{"uri":"spotify:track:t{n}","entity_type":"track","decorations":{{"identity":{{"name":"{title}"}},"visual_identity":{{"cover":[{{"url":"http://127.0.0.1/c{n}-s.jpg","size":"small"}},{{"url":"http://127.0.0.1/c{n}-d.jpg","size":"default"}},{{"url":"http://127.0.0.1/c{n}-xl.jpg","size":"xlarge"}}]}},"parent":{{"entity":{{"uri":"spotify:album:a{n}","entity_type":"album","decorations":{{"identity":{{"name":"{album}"}}}}}}}},"creators":[{{"entity":{{"uri":"spotify:artist:x","entity_type":"artist","decorations":{{"identity":{{"name":"{artist}"}}}}}}}}],"playback":{{"duration_ms":210000,"content_ratings":["EXPLICIT"]}}}}}}"#
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_a_track() {
        let t = track(&serde_json::from_str(&sample::track_json(1, "My Song", "Artist", "Album")).unwrap()).unwrap();
        assert_eq!(t.title, "My Song");
        assert_eq!(t.artists, "Artist");
        assert_eq!(t.album, "Album");
        assert_eq!(t.cover.as_deref(), Some("http://127.0.0.1/c1-xl.jpg"));
        assert_eq!(t.thumb.as_deref(), Some("http://127.0.0.1/c1-d.jpg"));
        assert_eq!(t.duration_ms, 210_000);
        assert!(t.explicit);
    }

    #[test]
    fn reads_events() {
        let e = parse(r#"{ "type": "auth_state", "logged_in": true, "is_active": false, "device_name": "Living room" }"#);
        assert_eq!(e, Some(Incoming::Auth { logged_in: true, is_active: false, device_name: "Living room".into() }));
        let e = parse(r#"{"type":"position_sync","position":{"position_ms":45000,"timestamp_ms":1000,"speed":1.0}}"#);
        assert_eq!(e, Some(Incoming::Position(Position { position_ms: 45000, timestamp_ms: 1000, speed: 1.0 })));
        let e = parse(r#"{"type":"options_changed","options":{"shuffle":true,"repeat":"track"}}"#);
        assert_eq!(e, Some(Incoming::OptionsChanged(Options { shuffle: true, repeat: Repeat::Track })));
        let q = format!(r#"{{"type":"queue_changed","previous":[],"upcoming":[{{"uid":"u","source":"queue","item":{}}}]}}"#, sample::track_json(2, "B", "C", "D"));
        assert!(matches!(parse(&q), Some(Incoming::Queue(t)) if t.len() == 1 && t[0].title == "B"));
        let s = format!(
            r#"{{"type":"playback_state","status":"paused","item":{},"context":{{"uri":"spotify:playlist:p","entity_type":"playlist","decorations":{{"identity":{{"name":"Chill"}}}}}},"position":{{"position_ms":5,"timestamp_ms":1,"speed":1.0}},"volume":65,"is_active":true,"options":{{"shuffle":false,"repeat":"context"}}}}"#,
            sample::track_json(1, "A", "B", "C")
        );
        match parse(&s) {
            Some(Incoming::State { status, track, context, volume, is_active, options, .. }) => {
                assert_eq!(status, Status::Paused);
                assert_eq!(track.unwrap().title, "A");
                assert_eq!(context.unwrap().name, "Chill");
                assert_eq!(volume, Some(65));
                assert!(is_active);
                assert_eq!(options.repeat, Repeat::Context);
            }
            e => panic!("{e:?}"),
        }
    }

    #[test]
    fn writes_commands() {
        assert_eq!(simple("pause"), r#"{"command":"pause","type":"command"}"#);
        let c: Value = serde_json::from_str(&command("seek", json!({"position_ms": 1000}))).unwrap();
        assert_eq!(c["position_ms"], 1000);
        assert_eq!(c["type"], "command");
    }

    #[test]
    fn the_position_runs_while_playing() {
        let p = Position { position_ms: 1000, timestamp_ms: 10_000, speed: 1.0 };
        assert_eq!(p.at(12_000, true), 3000);
        assert_eq!(p.at(12_000, false), 1000);
    }
}
