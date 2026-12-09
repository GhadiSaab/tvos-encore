//! Soloist's WebSocket API (developer.spotify.com/documentation/soloist,
//! reference/websocket-api): its events, its commands, and what Encore
//! keeps of them to draw.

use serde::Deserialize;
use serde_json::{json, Value};

/// An entity: a track, an episode, an album, a playlist…
#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct Entity {
    pub uri: String,
    pub entity_type: String,
    pub decorations: Decorations,
}

#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct Decorations {
    pub identity: Identity,
    pub visual_identity: VisualIdentity,
    pub parent: Option<Parent>,
    pub creators: Vec<Creator>,
    pub playback: PlaybackInfo,
}

#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct Identity {
    pub name: String,
}

#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct VisualIdentity {
    pub cover: Vec<Cover>,
}

#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct Cover {
    pub url: String,
    pub size: String,
}

#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct Parent {
    pub entity: Option<Box<Entity>>,
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(untagged)]
pub enum Creator {
    Wrapped { entity: Entity },
    Direct(Entity),
}

impl Creator {
    fn name(&self) -> &str {
        match self {
            Self::Wrapped { entity } | Self::Direct(entity) => entity.name(),
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct PlaybackInfo {
    pub duration_ms: Option<u64>,
    pub content_ratings: Vec<String>,
}

impl Entity {
    pub fn name(&self) -> &str {
        &self.decorations.identity.name
    }

    /// Its artists (a track) or show (an episode), joined.
    pub fn by(&self) -> String {
        let names: Vec<&str> = self.decorations.creators.iter().map(|c| c.name()).filter(|n| !n.is_empty()).collect();
        if !names.is_empty() {
            return names.join(", ");
        }
        self.parent().map(|p| p.name().to_string()).unwrap_or_default()
    }

    /// The album of a track, the show of an episode.
    pub fn parent(&self) -> Option<&Entity> {
        self.decorations.parent.as_ref().and_then(|p| p.entity.as_deref())
    }

    /// The cover closest to `want` (small, default, large, xlarge), its
    /// parent's if it has none.
    pub fn cover(&self, want: &str) -> Option<&str> {
        const ORDER: [&str; 4] = ["small", "default", "large", "xlarge"];
        let rank = |s: &str| ORDER.iter().position(|o| *o == s).unwrap_or(1) as i32;
        let covers = &self.decorations.visual_identity.cover;
        let best = covers.iter().filter(|c| !c.url.is_empty()).min_by_key(|c| (rank(&c.size) - rank(want)).abs());
        best.map(|c| c.url.as_str()).or_else(|| self.parent().and_then(|p| p.cover(want)))
    }

    pub fn duration_ms(&self) -> Option<u64> {
        self.decorations.playback.duration_ms
    }

    pub fn explicit(&self) -> bool {
        self.decorations.playback.content_ratings.iter().any(|r| r.eq_ignore_ascii_case("explicit"))
    }
}

/// Where the track is: `position_ms` at `timestamp_ms`, moving at `speed`.
#[derive(Debug, Clone, Copy, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct Position {
    pub position_ms: f64,
    pub timestamp_ms: f64,
    pub speed: f64,
}

impl Position {
    /// Where it is at `now_ms` (wall clock), never before the start.
    pub fn at(&self, now_ms: f64) -> f64 {
        (self.position_ms + (now_ms - self.timestamp_ms).max(0.0) * self.speed).max(0.0)
    }
}

#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct Options {
    pub shuffle: bool,
    pub repeat: String,
}

#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct QueueEntry {
    pub uid: String,
    pub source: String,
    pub item: Entity,
}

/// What Soloist says. One at a time, never stored: its size is no matter.
#[allow(clippy::large_enum_variant)]
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Event {
    AuthState {
        #[serde(default)]
        logged_in: bool,
        #[serde(default)]
        is_active: bool,
        #[serde(default)]
        device_name: String,
    },
    PlaybackState {
        #[serde(default)]
        status: String,
        #[serde(default)]
        item: Option<Entity>,
        #[serde(default)]
        context: Option<Entity>,
        #[serde(default)]
        position: Position,
        #[serde(default)]
        volume: Option<f64>,
        #[serde(default)]
        is_active: bool,
        #[serde(default)]
        options: Options,
        #[serde(default)]
        available_actions: Option<Value>,
    },
    PlaybackChanged {
        status: String,
    },
    VolumeChanged {
        volume: f64,
    },
    OptionsChanged {
        options: Options,
    },
    TrackChanged {
        #[serde(default)]
        item: Option<Entity>,
    },
    ContextChanged {
        #[serde(default)]
        context: Option<Entity>,
    },
    DeviceChanged {
        #[serde(default)]
        is_active: bool,
        #[serde(default)]
        device_name: String,
    },
    PositionSync {
        position: Position,
    },
    QueueChanged {
        #[serde(default)]
        previous: Vec<QueueEntry>,
        #[serde(default)]
        upcoming: Vec<QueueEntry>,
    },
    CommandResult {
        #[serde(default)]
        command: String,
    },
    Error {
        #[serde(default)]
        message: String,
    },
    /// One this version doesn't know.
    #[serde(other)]
    Unknown,
}

impl Event {
    pub fn parse(text: &str) -> Result<Event, String> {
        serde_json::from_str(text).map_err(|e| e.to_string())
    }
}

/// What Encore asks of Soloist.
#[derive(Debug, Clone, PartialEq)]
pub enum Command {
    GetAuthState,
    GetState,
    GetQueue(u32),
    Play,
    PlayUri(String),
    AddToQueue(String),
    Pause,
    SkipNext,
    SkipPrev,
    Seek(u64),
    SetVolume(u8),
    SetShuffle(bool),
    /// off, context or track: two commands, in the documented order.
    SetRepeat(Repeat),
    Activate,
    Deactivate,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Repeat {
    Off,
    Context,
    Track,
}

impl Repeat {
    pub fn parse(s: &str) -> Repeat {
        match s {
            "context" => Repeat::Context,
            "track" => Repeat::Track,
            _ => Repeat::Off,
        }
    }

    /// The next one, as the remote's button goes round.
    pub fn next(self) -> Repeat {
        match self {
            Repeat::Off => Repeat::Context,
            Repeat::Context => Repeat::Track,
            Repeat::Track => Repeat::Off,
        }
    }
}

impl Command {
    /// The WebSocket messages, in order.
    pub fn messages(&self) -> Vec<String> {
        let c = |name: &str| json!({"type": "command", "command": name});
        let with = |name: &str, key: &str, v: Value| {
            let mut m = c(name);
            m[key] = v;
            m
        };
        let msgs = match self {
            Command::GetAuthState => vec![c("get_auth_state")],
            Command::GetState => vec![c("get_state")],
            Command::GetQueue(n) => vec![with("get_queue", "limit", json!(n))],
            Command::Play => vec![c("play")],
            Command::PlayUri(uri) => vec![with("play", "uri", json!(uri))],
            Command::AddToQueue(uri) => vec![with("add_to_queue", "uri", json!(uri))],
            Command::Pause => vec![c("pause")],
            Command::SkipNext => vec![c("skip_next")],
            Command::SkipPrev => vec![c("skip_prev")],
            Command::Seek(ms) => vec![with("seek", "position_ms", json!(ms))],
            Command::SetVolume(v) => vec![with("set_volume", "volume", json!((*v).min(100)))],
            Command::SetShuffle(on) => vec![with("set_shuffle", "enabled", json!(on))],
            Command::SetRepeat(r) => {
                let (first, then) = match r {
                    Repeat::Off => (("set_repeat_track", false), ("set_repeat_context", false)),
                    Repeat::Context => (("set_repeat_track", false), ("set_repeat_context", true)),
                    Repeat::Track => (("set_repeat_context", false), ("set_repeat_track", true)),
                };
                vec![with(first.0, "enabled", json!(first.1)), with(then.0, "enabled", json!(then.1))]
            }
            Command::Activate => vec![c("activate")],
            Command::Deactivate => vec![c("deactivate")],
        };
        msgs.into_iter().map(|m| m.to_string()).collect()
    }
}

/// What Encore knows of Soloist's state.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Playback {
    /// Soloist said whether it's logged in (`logged_in` means something).
    pub auth_known: bool,
    pub logged_in: bool,
    pub active: bool,
    pub device_name: String,
    /// idle, playing, paused or buffering.
    pub status: String,
    pub item: Option<Entity>,
    pub context: Option<Entity>,
    pub position: Position,
    pub volume: Option<f64>,
    pub shuffle: bool,
    pub repeat: String,
    pub upcoming: Vec<QueueEntry>,
    /// The last error Soloist sent, for the log.
    pub error: Option<String>,
}

impl Playback {
    pub fn playing(&self) -> bool {
        self.status == "playing" || self.status == "buffering"
    }

    /// Something to show: a track, playing or paused, on this device.
    pub fn has_track(&self) -> bool {
        self.active && self.item.as_ref().is_some_and(|i| !i.uri.is_empty() || !i.name().is_empty()) && self.status != "idle"
    }

    /// Playback moved to another device: nothing plays here any more,
    /// though Soloist says no `playback_changed`. Left "playing", Play
    /// would send a pause first and need a second press.
    fn not_here_not_playing(&mut self) {
        if !self.active && self.playing() {
            self.status = "paused".into();
        }
    }

    /// Take in an event. Whether what is drawn changed.
    pub fn apply(&mut self, e: Event) -> bool {
        match e {
            Event::AuthState { logged_in, is_active, device_name } => {
                self.auth_known = true;
                self.logged_in = logged_in;
                self.active = is_active;
                self.not_here_not_playing();
                if !device_name.is_empty() {
                    self.device_name = device_name;
                }
                if !logged_in {
                    self.item = None;
                    self.status = "idle".into();
                }
            }
            Event::PlaybackState { status, item, context, position, volume, is_active, options, .. } => {
                self.auth_known = true;
                self.logged_in = true;
                self.status = status;
                self.item = item;
                self.context = context;
                self.position = position;
                self.volume = volume;
                self.active = is_active;
                self.shuffle = options.shuffle;
                self.repeat = options.repeat;
            }
            Event::PlaybackChanged { status } => self.status = status,
            Event::VolumeChanged { volume } => self.volume = Some(volume),
            Event::OptionsChanged { options } => {
                self.shuffle = options.shuffle;
                self.repeat = options.repeat;
            }
            Event::TrackChanged { item } => self.item = item,
            Event::ContextChanged { context } => self.context = context,
            Event::DeviceChanged { is_active, device_name } => {
                self.active = is_active;
                self.not_here_not_playing();
                if !device_name.is_empty() {
                    self.device_name = device_name;
                }
            }
            Event::PositionSync { position } => self.position = position,
            Event::QueueChanged { upcoming, .. } => self.upcoming = upcoming,
            Event::Error { message } => {
                self.error = Some(message);
                return false;
            }
            Event::CommandResult { .. } | Event::Unknown => return false,
        }
        true
    }
}

/// `m:ss`, or `h:mm:ss`.
pub fn clock(ms: f64) -> String {
    let s = (ms.max(0.0) / 1000.0) as u64;
    if s >= 3600 {
        format!("{}:{:02}:{:02}", s / 3600, s / 60 % 60, s % 60)
    } else {
        format!("{}:{:02}", s / 60, s % 60)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const STATE: &str = r#"{
      "type": "playback_state", "status": "playing",
      "item": {"uri": "spotify:track:1", "entity_type": "track", "decorations": {
        "identity": {"name": "Night Drive"},
        "visual_identity": {"cover": [{"url": "https://i/s", "size": "small"}, {"url": "https://i/l", "size": "large"}]},
        "creators": [{"entity": {"uri": "spotify:artist:a", "decorations": {"identity": {"name": "Ana"}}}}, {"decorations": {"identity": {"name": "Leo"}}}],
        "parent": {"entity": {"uri": "spotify:album:x", "entity_type": "album", "decorations": {"identity": {"name": "Lights"}}}},
        "playback": {"duration_ms": 215000, "content_ratings": ["explicit"]}}},
      "context": {"uri": "spotify:playlist:p", "entity_type": "playlist", "decorations": {"identity": {"name": "Evening"}}},
      "position": {"position_ms": 45000, "timestamp_ms": 1000, "speed": 1.0},
      "volume": 65, "is_active": true,
      "options": {"shuffle": true, "repeat": "context", "playback_speed": 1.0, "modes": {}},
      "available_actions": {"pause": {}}
    }"#;

    #[test]
    fn a_snapshot_says_what_plays() {
        let mut p = Playback::default();
        assert!(p.apply(Event::parse(STATE).unwrap()));
        let item = p.item.as_ref().unwrap();
        assert_eq!(item.name(), "Night Drive");
        assert_eq!(item.by(), "Ana, Leo");
        assert_eq!(item.parent().unwrap().name(), "Lights");
        assert_eq!(item.cover("large"), Some("https://i/l"));
        assert_eq!(item.cover("xlarge"), Some("https://i/l"));
        assert_eq!(item.cover("small"), Some("https://i/s"));
        assert_eq!(item.duration_ms(), Some(215_000));
        assert!(item.explicit());
        assert!(p.has_track() && p.playing() && p.shuffle);
        assert_eq!(Repeat::parse(&p.repeat), Repeat::Context);
        assert_eq!(p.position.at(3000.0), 47_000.0);
    }

    #[test]
    fn granular_events_update_it() {
        let mut p = Playback::default();
        p.apply(Event::parse(STATE).unwrap());
        p.apply(Event::parse(r#"{"type":"playback_changed","status":"paused"}"#).unwrap());
        p.apply(Event::parse(r#"{"type":"volume_changed","volume":42}"#).unwrap());
        p.apply(Event::parse(r#"{"type":"position_sync","position":{"position_ms":1000,"timestamp_ms":5000,"speed":0.0}}"#).unwrap());
        p.apply(Event::parse(r#"{"type":"queue_changed","previous":[],"upcoming":[{"uid":"u","source":"queue","item":{"uri":"spotify:track:2","entity_type":"track","decorations":{}}}]}"#).unwrap());
        assert_eq!(p.status, "paused");
        assert!(!p.playing());
        assert_eq!(p.volume, Some(42.0));
        assert_eq!(p.position.at(99_000.0), 1000.0, "paused: speed 0");
        assert_eq!(p.upcoming.len(), 1);
        assert!(!p.apply(Event::parse(r#"{"type":"command_result","command":"pause"}"#).unwrap()));
        assert_eq!(Event::parse(r#"{"type":"something_new","x":1}"#).unwrap(), Event::Unknown);
        p.apply(Event::parse(r#"{"type":"auth_state","logged_in":false,"is_active":false,"device_name":"TV"}"#).unwrap());
        assert!(!p.has_track());
    }

    #[test]
    fn playback_moving_away_stops_it_playing_here() {
        let mut p = Playback::default();
        p.apply(Event::parse(STATE).unwrap());
        p.apply(Event::parse(r#"{"type":"device_changed","is_active":false,"device_name":"TV"}"#).unwrap());
        assert!(!p.playing(), "Play must play, not pause, after the phone took over");
        assert_eq!(p.status, "paused");
        p.apply(Event::parse(STATE).unwrap());
        p.apply(Event::parse(r#"{"type":"auth_state","logged_in":true,"is_active":false,"device_name":"TV"}"#).unwrap());
        assert!(!p.playing());
    }

    #[test]
    fn repeat_is_two_commands_in_order() {
        let v = |c: Command| c.messages().iter().map(|m| serde_json::from_str::<Value>(m).unwrap()).collect::<Vec<_>>();
        assert_eq!(
            v(Command::SetRepeat(Repeat::Track)),
            [
                json!({"type": "command", "command": "set_repeat_context", "enabled": false}),
                json!({"type": "command", "command": "set_repeat_track", "enabled": true})
            ]
        );
        assert_eq!(v(Command::Seek(3000)), [json!({"type": "command", "command": "seek", "position_ms": 3000})]);
        assert_eq!(v(Command::PlayUri("spotify:album:a".into())), [json!({"type": "command", "command": "play", "uri": "spotify:album:a"})]);
        assert_eq!(v(Command::AddToQueue("spotify:track:t".into())), [json!({"type": "command", "command": "add_to_queue", "uri": "spotify:track:t"})]);
    }

    #[test]
    fn clocks() {
        assert_eq!(clock(0.0), "0:00");
        assert_eq!(clock(215_000.0), "3:35");
        assert_eq!(clock(3_725_000.0), "1:02:05");
    }
}
