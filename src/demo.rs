//! Made-up states for headless screenshots and tests
//! (`tvos-encore --headless --script "playing-demo shot:x.png"`): the
//! steps the SDK hands over (`App::on_script_step`). No Soloist, no
//! network: what Soloist would say goes through the same code as its
//! WebSocket's messages (`soloist:<file.json>` feeds one from a file),
//! and the Web API's answers are made up here. Covers are drawn from
//! their names (`demo:` URLs, images.rs).

use crate::nav::{Page, Tab};
use crate::Encore;
use std::net::SocketAddr;
use tvos_encore::catalog::{Item, Kind};
use tvos_encore::error::Error;
use tvos_encore::manager::Status;
use tvos_encore::oauth::Session;
use tvos_encore::soloist::Event;
use tvos_encore::spotify::{self, Catalog, Detail, Shelf};
use tvos_encore::ws::News;

/// What a connected Soloist says first, playing.
/// The phone page's address, as a TV would show it (made up).
pub const PAIR_URL: &str = "https://ghadisaab.github.io/tvos-encore/pair/#t=encore-5f0c2a9e81d34b7a6c15e2f0a1b2c3d4&k=Q2x1ZVNreUJsdWVTZWFCbHVlV2F0ZXJCbHVlUmF5MDE&d=Living+room&c=&p=E9Melhoa2OwvFrEMTJguCHaoeK1t8URWbuGJSstw-cM&need=key%2Caccount";

const PLAYING: &str = r#"{
  "type": "playback_state", "status": "playing",
  "item": {"uri": "spotify:track:nightdrive", "entity_type": "track", "decorations": {
    "identity": {"name": "Night Drive"},
    "visual_identity": {"cover": [{"url": "demo:album:citylights", "size": "large"}]},
    "creators": [{"uri": "spotify:artist:lanterns", "entity_type": "artist", "decorations": {"identity": {"name": "The Lanterns"}}}],
    "parent": {"entity": {"uri": "spotify:album:citylights", "entity_type": "album", "decorations": {"identity": {"name": "City Lights"}}}},
    "playback": {"duration_ms": 215000, "content_ratings": ["explicit"]}}},
  "context": {"uri": "spotify:playlist:evening", "entity_type": "playlist", "decorations": {"identity": {"name": "Evening Drive"}}},
  "position": {"position_ms": 83000, "timestamp_ms": 0, "speed": 1.0},
  "volume": 60, "is_active": true,
  "options": {"shuffle": true, "repeat": "off", "playback_speed": 1.0, "modes": {}},
  "available_actions": {}
}"#;

fn running(days_left: Option<i64>) -> Status {
    Status::Running { ws: SocketAddr::from(([127, 0, 0, 1], 1)), version: "2.0.0.8".into(), days_left }
}

fn feed(e: &mut Encore, json: &str) {
    match Event::parse(json) {
        Ok(ev) => e.news(News::Event(ev)),
        Err(err) => {
            log::error!("encore demo: {err}");
            std::process::exit(1);
        }
    }
}

fn item(kind: &str, id: &str, title: &str, subtitle: &str) -> Item {
    Item {
        uri: format!("spotify:{kind}:{id}"),
        kind: Kind::parse(kind),
        title: title.into(),
        subtitle: subtitle.into(),
        image_url: format!("demo:{kind}:{id}"),
        ..Default::default()
    }
}

fn track(id: &str, title: &str, by: &str, album: &str, secs: u64) -> Item {
    Item {
        duration_ms: secs * 1000,
        album_uri: format!("spotify:album:{album}"),
        artist_uri: "spotify:artist:lanterns".into(),
        image_url: format!("demo:album:{album}"),
        explicit: matches!(id, "nightdrive" | "gold"),
        ..item("track", id, title, by)
    }
}

fn songs() -> Vec<Item> {
    [
        ("nightdrive", "Night Drive", "The Lanterns", "citylights", 215),
        ("morninglight", "Morning Light", "Ana Lima", "sunrise", 198),
        ("paperboats", "Paper Boats", "Leo & the Tide", "harbour", 241),
        ("slowrivers", "Slow Rivers", "Mira", "deltas", 263),
        ("neonrain", "Neon Rain", "The Lanterns", "citylights", 187),
        ("gold", "Golden Hour", "Kasa", "summerfiles", 204),
        ("satellites", "Satellites", "Orbitals", "lowearth", 232),
        ("velvet", "Velvet Sky", "Juniper Lane", "velvet", 219),
    ]
    .iter()
    .map(|(id, t, by, al, s)| track(id, t, by, al, *s))
    .collect()
}

pub fn catalog() -> Catalog {
    Catalog {
        recent: vec![
            item("album", "citylights", "City Lights", "The Lanterns"),
            item("playlist", "evening", "Evening Drive", "Playlist · Encore"),
            item("album", "sunrise", "Sunrise Sessions", "Ana Lima"),
            item("artist", "mira", "Mira", "Artist"),
            item("album", "harbour", "Harbour", "Leo & the Tide"),
            item("playlist", "focus", "Deep Focus", "Playlist · Encore"),
            item("album", "lowearth", "Low Earth", "Orbitals"),
        ],
        playlists: vec![
            item("playlist", "evening", "Evening Drive", "Playlist · You"),
            item("playlist", "focus", "Deep Focus", "Playlist · You"),
            item("playlist", "sundays", "Slow Sundays", "Playlist · You"),
            item("playlist", "run", "Morning Run", "Playlist · You"),
            item("playlist", "kitchen", "Kitchen Disco", "Playlist · You"),
            item("playlist", "rain", "Rainy Window", "Playlist · You"),
        ],
        top_tracks: songs(),
        top_artists: vec![
            item("artist", "lanterns", "The Lanterns", "Artist"),
            item("artist", "analima", "Ana Lima", "Artist"),
            item("artist", "mira", "Mira", "Artist"),
            item("artist", "orbitals", "Orbitals", "Artist"),
            item("artist", "kasa", "Kasa", "Artist"),
            item("artist", "juniper", "Juniper Lane", "Artist"),
        ],
        albums: vec![
            item("album", "citylights", "City Lights", "The Lanterns"),
            item("album", "deltas", "Deltas", "Mira"),
            item("album", "summerfiles", "Summer Files", "Kasa"),
            item("album", "velvet", "Velvet", "Juniper Lane"),
            item("album", "lowearth", "Low Earth", "Orbitals"),
        ],
        artists: vec![item("artist", "lanterns", "The Lanterns", "Artist"), item("artist", "mira", "Mira", "Artist"), item("artist", "kasa", "Kasa", "Artist")],
        shows: vec![
            item("show", "afterdark", "After Dark", "Encore Radio"),
            item("show", "makers", "The Makers", "Workshop Media"),
            item("show", "longform", "Long Form", "Quiet Studio"),
        ],
        loaded: true,
    }
}

/// A page's made-up content, as the Web API would give it.
pub fn detail(i: &Item) -> Detail {
    let mut header = i.clone();
    if header.image_url.is_empty() {
        header.image_url = format!("demo:{}:{}", i.kind.as_str(), i.id());
    }
    if header.title.starts_with("Spotify ") || header.title.is_empty() {
        header.title = "City Lights".into();
        header.subtitle = "The Lanterns".into();
    }
    let mut d = Detail { image_url: header.image_url.clone(), ..Default::default() };
    match i.kind {
        Kind::Artist => {
            d.tracks = songs().into_iter().filter(|s| s.subtitle == "The Lanterns").collect();
            d.albums = catalog().albums;
            d.meta = spotify::join_dot(&["Artist", "Indie Pop"]);
        }
        Kind::Album => {
            let names = ["Night Drive", "Neon Rain", "Paper Moon", "Overpass", "Glasshouse", "Last Train", "City Lights", "After Hours", "Home Again"];
            d.tracks = names
                .iter()
                .enumerate()
                .map(|(n, t)| Item { album_uri: header.uri.clone(), ..track(&format!("t{n}{}", i.id()), t, &header.subtitle, i.id(), 180 + 17 * n as u64) })
                .collect();
            d.context_uri = header.uri.clone();
            header.artist_uri = "spotify:artist:lanterns".into();
            d.meta = spotify::join_dot(&["Album", "2025", "9 songs, 33 min"]);
        }
        Kind::Show => {
            d.tracks = (1..=6).map(|n| episode(n, &header.title)).collect();
            d.context_uri = header.uri.clone();
            d.meta = spotify::join_dot(&["Podcast", &header.subtitle, "48 episodes"]);
        }
        _ => {
            d.tracks = songs();
            d.context_uri = header.uri.clone();
            d.meta = spotify::join_dot(&["Playlist", "You", "8 songs, 29 min"]);
            d.description = "Long roads, low lights, the windows down.".into();
        }
    }
    d.header = header;
    d
}

/// A made-up podcast's episode.
fn episode(n: u64, show: &str) -> Item {
    Item { duration_ms: (1800 + n * 240) * 1000, ..item("episode", &format!("ep{n}"), &format!("Episode {n}: Notes from the night shift"), show) }
}

/// Search's made-up answer: songs and albums with the words in them.
pub fn search(query: &str) -> Vec<Shelf> {
    let q = query.to_lowercase();
    let c = catalog();
    let has = |i: &Item| q.split_whitespace().any(|w| i.title.to_lowercase().contains(w) || i.subtitle.to_lowercase().contains(w));
    [("Songs", songs()), ("Artists", c.top_artists), ("Albums", c.albums), ("Playlists", c.playlists)]
        .into_iter()
        .map(|(t, items)| Shelf { title: t.into(), items: items.into_iter().filter(has).collect() })
        .filter(|s| !s.items.is_empty())
        .collect()
}

fn sign_in(e: &mut Encore) {
    e.account.set_session(Some(Session {
        client_id: "demo-client".into(),
        access_token: "headless-only".into(),
        refresh_token: "headless-only".into(),
        expires_at: u64::MAX,
    }));
    e.music.catalog = catalog();
}

/// Run one of the demo steps; whether `step` is one.
pub fn step(e: &mut Encore, name: &str) -> bool {
    match name {
        "need-key-demo" => e.status(Status::NeedKey),
        // Set up once, getting a new Soloist build.
        "downloading-demo" => {
            e.account.setup = false;
            e.status(Status::Downloading { bytes: 6_300_000 });
        }
        "starting-demo" => {
            e.account.setup = false;
            e.status(Status::Starting);
        }
        // Setting up: the phone sent the key, Soloist is on its way.
        "setup-key-demo" => e.status(Status::Downloading { bytes: 6_300_000 }),
        // Setting up: the phone's steps done, the TV not picked yet.
        "setup-pick-demo" => {
            e.status(running(Some(80)));
            e.account.client_id = "demo-client".into();
            sign_in(e);
            feed(e, r#"{"type": "auth_state", "logged_in": false, "is_active": false, "device_name": "Living room"}"#);
        }
        // Setting up: every step done.
        "setup-done-demo" => {
            step(e, "setup-pick-demo");
            feed(e, r#"{"type": "auth_state", "logged_in": true, "is_active": false, "device_name": "Living room"}"#);
        }
        "failed-demo" => e.status(Status::Failed("Spotify's player couldn't be downloaded. Check the TV's connection to the internet.".into())),
        "bad-key-demo" => e.status(Status::BadKey),
        // Soloist up, never picked from a phone yet, nobody signed in.
        "waiting-demo" => {
            e.account.setup = false;
            e.status(running(Some(80)));
            feed(e, r#"{"type": "auth_state", "logged_in": false, "is_active": false, "device_name": "Living room"}"#);
        }
        // Signed in, the TV paired, nothing playing: Records.
        "home-demo" => {
            e.account.setup = false;
            e.status(running(Some(80)));
            sign_in(e);
            feed(e, r#"{"type": "auth_state", "logged_in": true, "is_active": false, "device_name": "Living room"}"#);
            e.music.search.history = vec!["night drive".into(), "lo-fi beats".into(), "Mira".into(), "podcasts about design".into()];
        }
        // Signed in with an account the household's app doesn't list:
        // Spotify refuses its music (403).
        "not-listed-demo" => {
            step(e, "home-demo");
            e.music.catalog = Default::default();
            e.music.error = Some(Error::NotListed);
        }
        // As before, the TV not picked yet.
        "unpaired-demo" => feed(e, r#"{"type": "auth_state", "logged_in": false, "is_active": false, "device_name": "Living room"}"#),
        // Someone else's phone took the TV, then played something.
        "guest-demo" => {
            step(e, "home-demo");
            e.account.be_guest("friend");
            e.guest_changed();
        }
        "guest-plays-demo" => {
            step(e, "guest-demo");
            feed(e, PLAYING);
        }
        // The DJ between two songs of its own.
        "dj-song-demo" => {
            step(e, "home-demo");
            feed(e, &PLAYING.replace("spotify:playlist:evening", crate::music::DJ).replace("Evening Drive", "DJ"));
        }
        // The DJ talks before its first song.
        "dj-demo" => {
            step(e, "home-demo");
            let talk = PLAYING.replace("spotify:track:nightdrive", "spotify:media:talk").replace("Night Drive", "Up next").replace("The Lanterns", "DJ X");
            feed(e, &talk.replace("spotify:playlist:evening", crate::music::DJ).replace("Evening Drive", "DJ").replace("explicit", ""));
        }
        // Nobody touched the remote for a while.
        "resting-demo" => {
            step(e, "playing-demo");
            e.nav.resting = true;
        }
        // A phone picked it: a track plays, with what comes next.
        "playing-demo" | "expiring-demo" => {
            step(e, "home-demo");
            if name == "expiring-demo" {
                e.status(running(Some(9)));
            }
            feed(e, PLAYING);
            let upcoming: Vec<String> = songs()
                .iter()
                .skip(1)
                .enumerate()
                .map(|(n, s)| {
                    format!(
                        r#"{{"uid": "{n}", "source": "context", "item": {{"uri": "{}", "entity_type": "track", "decorations": {{"identity": {{"name": "{}"}}, "visual_identity": {{"cover": [{{"url": "{}", "size": "large"}}]}}, "creators": [{{"decorations": {{"identity": {{"name": "{}"}}}}}}], "playback": {{"duration_ms": {}}}}}}}}}"#,
                        s.uri, s.title, s.image_url, s.subtitle, s.duration_ms
                    )
                })
                .collect();
            feed(e, &format!(r#"{{"type": "queue_changed", "previous": [], "upcoming": [{}]}}"#, upcoming.join(",")));
            e.music.saved.insert("spotify:track:nightdrive".into(), true);
        }
        "search-demo" => {
            step(e, "playing-demo");
            e.nav.pages.clear();
            e.nav.tab = Tab::Search;
            e.nav.on_bar = false;
            e.music.search.query = "night".into();
            e.music.search.results = vec![
                Shelf { title: "Songs".into(), items: songs().into_iter().take(6).collect() },
                Shelf {
                    title: "Artists".into(),
                    items: vec![
                        item("artist", "lanterns", "The Lanterns", "Artist"),
                        item("artist", "nightowls", "Night Owls", "Artist"),
                        item("artist", "mira", "Mira", "Artist"),
                    ],
                },
                Shelf {
                    title: "Albums".into(),
                    items: vec![item("album", "citylights", "City Lights", "The Lanterns"), item("album", "nightshift", "Night Shift", "Kasa")],
                },
            ];
            e.nav.grids[Tab::Search as usize] = Default::default();
            e.nav.grids[Tab::Search as usize].row = 1;
        }
        "library-demo" => {
            step(e, "playing-demo");
            e.nav.pages.clear();
            e.nav.tab = Tab::Library;
            e.nav.on_bar = true;
            e.nav.bar_focus = Tab::Library as usize;
        }
        "album-demo" => {
            step(e, "playing-demo");
            e.nav.pages.clear();
            e.open(Page::detail(item("album", "citylights", "City Lights", "The Lanterns")));
        }
        // A podcast: one episode played, one under way.
        "podcast-demo" => {
            step(e, "playing-demo");
            e.nav.pages.clear();
            let show = item("show", "nightshift", "Night Shift", "Podcast");
            let first = episode(1, &show.title);
            let second = episode(2, &show.title);
            e.music.episodes.note(&first, first.duration_ms - 5_000, first.duration_ms, 1);
            e.music.episodes.note(&second, second.duration_ms * 2 / 5, second.duration_ms, 2);
            e.open(Page::detail(show));
        }
        "artist-demo" => {
            step(e, "playing-demo");
            e.nav.pages.clear();
            e.open(Page::detail(item("artist", "lanterns", "The Lanterns", "Artist")));
            e.music.saved.insert("spotify:artist:lanterns".into(), true);
        }
        "account-demo" => {
            e.account.setup = false;
            e.status(running(Some(80)));
            feed(e, r#"{"type": "auth_state", "logged_in": true, "is_active": false, "device_name": "Living room"}"#);
            e.spotify_account();
        }
        _ => {
            if let Some(link) = name.strip_prefix("type:") {
                let Some((id, _)) = e.input else {
                    log::error!("encore demo: type: with no keyboard open");
                    std::process::exit(1);
                };
                e.text_entered(id, Some(link.to_string()));
                return true;
            }
            let Some(file) = name.strip_prefix("soloist:") else { return false };
            match std::fs::read_to_string(file) {
                Ok(json) => feed(e, &json),
                Err(err) => {
                    log::error!("{file}: {err}");
                    std::process::exit(1);
                }
            }
        }
    }
    true
}
