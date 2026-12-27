//! Spotify's Web API, used alongside Soloist: the catalog (Home's shelves,
//! the library, search, an album's or a playlist's page), the viewer's
//! saved songs, and starting music on the TV in its context (an album
//! from its fifth song). It never decodes audio: the sound is always
//! Soloist's.
//!
//! Every shelf loads on its own: one endpoint failing (Spotify retires
//! some for new apps) leaves the others on screen.

use crate::catalog::{Item, Kind};
use crate::error::{Error, Result};
use crate::http::{self, Body};
use crate::trace;
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use url::Url;

const BASE: &str = "https://api.spotify.com/v1";
const LIMIT: u64 = 4 << 20;
/// Tiles are drawn about this wide; Spotify has 64, 300 and 640.
const TILE_WIDTH: u32 = 300;

/// A row of music, titled: Home's, the library's, search's.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Shelf {
    pub title: String,
    pub items: Vec<Item>,
}

/// What Home and the library show: the viewer's own music.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Catalog {
    pub recent: Vec<Item>,
    pub top_tracks: Vec<Item>,
    pub top_artists: Vec<Item>,
    pub playlists: Vec<Item>,
    pub albums: Vec<Item>,
    pub artists: Vec<Item>,
    pub shows: Vec<Item>,
    /// It holds the viewer's music (from Spotify, or kept from before).
    #[serde(default)]
    pub loaded: bool,
}

impl Catalog {
    /// Home: what to play now, then the viewer's favourites.
    pub fn home(&self) -> Vec<Shelf> {
        let mut shelves = Vec::new();
        let mut add = |title: &str, items: &[Item]| {
            if !items.is_empty() {
                shelves.push(Shelf { title: title.into(), items: items.iter().take(24).cloned().collect() });
            }
        };
        add("Recently played", &self.recent);
        add("Your playlists", &self.playlists);
        add("On repeat", &self.top_tracks);
        add("Your top artists", &self.top_artists);
        add("Saved albums", &self.albums);
        add("Podcasts", &self.shows);
        shelves
    }

    /// The library: everything saved, by kind, Liked Songs first.
    pub fn library(&self) -> Vec<Shelf> {
        let mut playlists = vec![liked_songs()];
        playlists.extend(self.playlists.iter().cloned());
        let mut shelves = vec![Shelf { title: "Playlists".into(), items: playlists }];
        for (title, items) in [("Albums", &self.albums), ("Artists", &self.artists), ("Podcasts", &self.shows)] {
            if !items.is_empty() {
                shelves.push(Shelf { title: title.into(), items: items.clone() });
            }
        }
        shelves
    }
}

/// The saved songs, as a playlist.
pub fn liked_songs() -> Item {
    Item { kind: Kind::Collection, title: "Liked Songs".into(), subtitle: "Playlist · You".into(), ..Default::default() }
}

/// An album's, a playlist's, an artist's or a show's page.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Detail {
    /// What it is, as Spotify names it now (a link opened bare has no
    /// name until this comes).
    pub header: Item,
    /// The big picture.
    pub image_url: String,
    /// Under the title: "Album · 2021 · 12 songs, 43 min".
    pub meta: String,
    pub description: String,
    /// Its songs or episodes, playable in its context.
    pub tracks: Vec<Item>,
    /// An artist's albums and singles.
    pub albums: Vec<Item>,
    /// The context `tracks` play in: the album, the playlist, the show.
    /// Empty: they play as a list of URIs (an artist's popular songs, Liked
    /// Songs).
    pub context_uri: String,
}

/// The Web API, as one signed-in account (its access token).
pub struct Api {
    token: String,
}

/// URIs for a query: `spotify:track:x,spotify:album:y`, escaped.
fn uris_query(uris: &[&str]) -> String {
    uris.join(",").replace(':', "%3A").replace(',', "%2C")
}

/// The most songs a page lists: enough for nearly every playlist, few
/// enough to load in a moment.
const MAX_LIST: usize = 500;

/// The most albums Spotify sends of an artist's at once (since 2026; it
/// answers 400 to more), and how many their page shows.
const ARTIST_ALBUMS_PAGE: usize = 10;
const ARTIST_ALBUMS: u64 = 30;

fn artist_albums_url(id: &str, at: usize) -> String {
    format!("{BASE}/artists/{id}/albums?include_groups=album,single&limit={ARTIST_ALBUMS_PAGE}&offset={at}")
}

/// Where the pages after a list's first start. None after an empty one:
/// Spotify has nothing to list, whatever total it gives.
fn rest_at(sent: usize, total: Option<u64>, step: usize) -> impl Iterator<Item = usize> {
    let total = if sent == 0 { 0 } else { (total.unwrap_or(0) as usize).min(MAX_LIST) };
    (sent..total).step_by(step)
}

/// Ask, and once more a moment later if Spotify's server failed (5xx): it
/// does now and then, for one request among many.
fn again<T>(ask: impl Fn() -> Result<T>) -> Result<T> {
    match ask() {
        Err(Error::Http(http::Error::Status(500..=599))) => {
            std::thread::sleep(AGAIN_AFTER);
            ask()
        }
        r => r,
    }
}

const AGAIN_AFTER: std::time::Duration = std::time::Duration::from_secs(1);

/// What came of each part of a catalog.
struct Parts {
    recent: Result<Vec<Item>>,
    top_tracks: Result<Vec<Item>>,
    top_artists: Result<Vec<Item>>,
    playlists: Result<Vec<Item>>,
    albums: Result<Vec<Item>>,
    artists: Result<Vec<Item>>,
    shows: Result<Vec<Item>>,
}

impl Parts {
    /// The catalog, with what was there `before` for the parts that failed,
    /// and whether none did.
    fn over(self, before: Catalog) -> Result<(Catalog, bool)> {
        let mut errors = Vec::new();
        let mut take = |name: &str, r: Result<Vec<Item>>, before: Vec<Item>| {
            r.unwrap_or_else(|err| {
                log::warn!("encore: Spotify {name}: {err}");
                errors.push(err);
                before
            })
        };
        let c = Catalog {
            recent: take("recently played", self.recent, before.recent),
            top_tracks: take("top tracks", self.top_tracks, before.top_tracks),
            top_artists: take("top artists", self.top_artists, before.top_artists),
            playlists: take("playlists", self.playlists, before.playlists),
            albums: take("albums", self.albums, before.albums),
            artists: take("followed artists", self.artists, before.artists),
            shows: take("shows", self.shows, before.shows),
            loaded: true,
        };
        // Nothing at all came: say so (signed out, offline).
        if errors.len() == 7 {
            return Err(errors.swap_remove(0));
        }
        Ok((c, errors.is_empty()))
    }
}

fn joined<T>(r: std::thread::Result<Result<T>>) -> Result<T> {
    r.unwrap_or_else(|_| Err(Error::Decode("a request panicked".into())))
}

impl Api {
    pub fn new(access_token: impl Into<String>) -> Self {
        Self { token: access_token.into() }
    }

    /// Search, grouped by kind.
    pub fn search(&self, query: &str) -> Result<Vec<Shelf>> {
        let mut url = Url::parse(&format!("{BASE}/search")).expect("Spotify search URL");
        url.query_pairs_mut().append_pair("q", query).append_pair("type", "track,album,artist,playlist,show,episode").append_pair("limit", "10");
        let r: SearchResponse = self.get(url.as_str())?;
        let shelves = [
            ("Songs", r.tracks.items.into_iter().flatten().map(RawTrack::into_item).collect::<Vec<_>>()),
            ("Artists", r.artists.items.into_iter().flatten().map(RawArtist::into_item).collect()),
            ("Albums", r.albums.items.into_iter().flatten().map(RawAlbum::into_item).collect()),
            ("Playlists", r.playlists.items.into_iter().flatten().map(RawPlaylist::into_item).collect()),
            ("Podcasts", r.shows.items.into_iter().flatten().map(RawShow::into_item).collect()),
            ("Episodes", r.episodes.items.into_iter().flatten().map(RawEpisode::into_item).collect()),
        ];
        Ok(shelves.into_iter().filter(|(_, items)| !items.is_empty()).map(|(title, items)| Shelf { title: title.into(), items }).collect())
    }

    /// The viewer's music, each part at once; a part that fails stays as
    /// it was `before`. And whether every part came.
    pub fn catalog(&self, before: Catalog) -> Result<(Catalog, bool)> {
        let parts = std::thread::scope(|s| {
            let recent = s.spawn(|| again(|| self.recent()));
            let top_tracks = s.spawn(|| again(|| self.page::<RawTrack>(&format!("{BASE}/me/top/tracks?limit=30&time_range=short_term"))));
            let top_artists = s.spawn(|| again(|| self.page::<RawArtist>(&format!("{BASE}/me/top/artists?limit=30&time_range=medium_term"))));
            let playlists = s.spawn(|| again(|| self.page::<Option<RawPlaylist>>(&format!("{BASE}/me/playlists?limit=50"))));
            let albums = s.spawn(|| again(|| self.page::<SavedAlbum>(&format!("{BASE}/me/albums?limit=50"))));
            let artists = s.spawn(|| again(|| self.get::<FollowedArtists>(&format!("{BASE}/me/following?type=artist&limit=50"))));
            let shows = s.spawn(|| again(|| self.page::<SavedShow>(&format!("{BASE}/me/shows?limit=50"))));
            Parts {
                recent: joined(recent.join()),
                top_tracks: joined(top_tracks.join()).map(|p| p.into_iter().map(RawTrack::into_item).collect()),
                top_artists: joined(top_artists.join()).map(|p| p.into_iter().map(RawArtist::into_item).collect()),
                playlists: joined(playlists.join()).map(|p| p.into_iter().flatten().map(RawPlaylist::into_item).collect()),
                albums: joined(albums.join()).map(|p| p.into_iter().map(|a| a.album.into_item()).collect()),
                artists: joined(artists.join()).map(|f| f.artists.items.into_iter().map(RawArtist::into_item).collect()),
                shows: joined(shows.join()).map(|p| p.into_iter().map(|s| s.show.into_item()).collect()),
            }
        });
        parts.over(before)
    }

    fn recent(&self) -> Result<Vec<Item>> {
        let recent: Vec<RecentEntry> = self.page(&format!("{BASE}/me/player/recently-played?limit=50"))?;
        let mut seen = std::collections::HashSet::new();
        Ok(recent.into_iter().map(|p| p.track.into_item()).filter(|i| seen.insert(i.uri.clone())).collect())
    }

    fn page<T: DeserializeOwned>(&self, url: &str) -> Result<Vec<T>> {
        self.get::<ApiPage<T>>(url).map(|p| p.items)
    }

    /// The rest of a list Spotify sends in pages, after its first, `items`
    /// (`sent` of them): the other pages side by side, up to `MAX_LIST` in all.
    fn rest<T: DeserializeOwned + Send>(&self, items: &mut Vec<T>, sent: usize, total: Option<u64>, step: usize, url: impl Fn(usize) -> String) {
        let urls: Vec<String> = rest_at(sent, total, step).map(url).collect();
        let pages: Vec<_> = std::thread::scope(|s| {
            let running: Vec<_> = urls.iter().map(|u| s.spawn(move || self.page::<T>(u))).collect();
            running.into_iter().map(|h| joined(h.join())).collect()
        });
        for page in pages {
            match page {
                Ok(page) => items.extend(page),
                Err(err) => {
                    log::warn!("encore: the rest of a list: {err}");
                    break;
                }
            }
        }
    }

    /// An album with all its songs: Spotify sends the first 50 with it.
    fn album(&self, id: &str) -> Result<FullAlbum> {
        let mut a: FullAlbum = self.get(&format!("{BASE}/albums/{id}"))?;
        let (sent, total) = (a.tracks.sent, a.tracks.total);
        self.rest(&mut a.tracks.items, sent, total, 50, |at| format!("{BASE}/albums/{id}/tracks?limit=50&offset={at}"));
        Ok(a)
    }

    /// An artist's albums and singles, the newest `ARTIST_ALBUMS`.
    fn artist_albums(&self, id: &str) -> Result<Vec<Option<RawAlbum>>> {
        let url = |at: usize| artist_albums_url(id, at);
        let first: ApiPage<Option<RawAlbum>> = self.get(&url(0))?;
        let mut albums = first.items;
        let total = first.total.map(|t| t.min(ARTIST_ALBUMS));
        self.rest(&mut albums, first.sent, total, ARTIST_ALBUMS_PAGE, url);
        Ok(albums)
    }

    fn album_tracks(a: FullAlbum) -> (String, Vec<Item>) {
        let cover = tile_image(&a.images);
        let tracks = a
            .tracks
            .items
            .into_iter()
            .map(|t| {
                let mut i = t.into_item();
                i.image_url = cover.clone();
                i.album_uri = a.uri.clone();
                i
            })
            .collect();
        (a.uri, tracks)
    }

    /// An item's page. Every part but the first is optional.
    pub fn detail(&self, item: &Item) -> Result<Detail> {
        let id = item.id().to_string();
        let mut d = Detail { header: item.clone(), image_url: item.image_url.clone(), ..Default::default() };
        match item.kind {
            Kind::Album => {
                let a = self.album(&id)?;
                let year = a.release_date.get(..4).unwrap_or_default().to_string();
                let kind = match a.album_type.as_str() {
                    "single" => "Single",
                    "compilation" => "Compilation",
                    _ => "Album",
                };
                d.header = Item {
                    uri: a.uri.clone(),
                    kind: Kind::Album,
                    title: a.name.clone(),
                    subtitle: join_names(a.artists.iter().map(|x| x.name.as_str())),
                    image_url: tile_image(&a.images),
                    artist_uri: a.artists.first().map(|x| x.uri.clone()).unwrap_or_default(),
                    ..Default::default()
                };
                d.image_url = large_image(&a.images);
                let total = a.total_tracks;
                let (uri, tracks) = Self::album_tracks(a);
                let minutes = tracks.iter().map(|t| t.duration_ms).sum::<u64>() / 60_000;
                d.meta = join_dot(&[kind, &year, &songs_and_minutes(total.max(tracks.len() as u64), minutes)]);
                d.tracks = tracks;
                d.context_uri = uri;
            }
            Kind::Playlist => {
                let p: FullPlaylist = self.get(&format!("{BASE}/playlists/{id}?additional_types=track,episode"))?;
                // Spotify lists the songs of the viewer's own playlists only
                // (`items`; `tracks` before 2026).
                let first = p.items.or(p.tracks).unwrap_or_default();
                let (total, sent, mut entries) = (first.total, first.sent, first.items);
                self.rest(&mut entries, sent, total, 50, |at| format!("{BASE}/playlists/{id}/items?limit=50&offset={at}&additional_types=track,episode"));
                d.tracks = entries.into_iter().filter_map(|e| e.track.or(e.item)).filter_map(PlaylistTrack::into_item).collect();
                let saves = p.followers.map(|f| f.total).unwrap_or(0);
                let minutes = d.tracks.iter().map(|t| t.duration_ms).sum::<u64>() / 60_000;
                let owner = p.owner.display_name;
                let saves = if saves > 0 { format!("{} saves", thousands(saves)) } else { String::new() };
                d.meta = join_dot(&["Playlist", &owner, &saves, &songs_and_minutes(total.unwrap_or(d.tracks.len() as u64), minutes)]);
                d.description = strip_tags(&p.description);
                d.header = Item {
                    uri: p.uri.clone(),
                    kind: Kind::Playlist,
                    title: p.name,
                    subtitle: if owner.is_empty() { "Playlist".into() } else { format!("By {owner}") },
                    image_url: tile_image(&p.images),
                    ..Default::default()
                };
                d.image_url = large_image(&p.images);
                d.context_uri = p.uri;
            }
            Kind::Artist => {
                let (a, top, albums) = std::thread::scope(|s| {
                    let albums = s.spawn(|| self.artist_albums(&id));
                    let a = self.get::<FullArtist>(&format!("{BASE}/artists/{id}"));
                    let top = a.as_ref().map_err(Clone::clone).and_then(|a| self.popular(&a.name, &a.uri));
                    (a, top, joined(albums.join()))
                });
                let a = a?;
                d.tracks = top.unwrap_or_else(|err| {
                    log::warn!("encore: an artist's top songs: {err}");
                    Vec::new()
                });
                d.albums = albums.map(|p| p.into_iter().flatten().map(RawAlbum::into_item).collect()).unwrap_or_else(|err| {
                    log::warn!("encore: an artist's albums: {err}");
                    Vec::new()
                });
                let genre = a.genres.first().map(|g| title_case(g)).unwrap_or_default();
                d.meta = join_dot(&["Artist", &genre]);
                d.image_url = large_image(&a.images);
                d.header = Item {
                    artist_uri: a.uri.clone(),
                    uri: a.uri,
                    kind: Kind::Artist,
                    title: a.name,
                    subtitle: "Artist".into(),
                    image_url: tile_image(&a.images),
                    ..Default::default()
                };
            }
            Kind::Show => {
                let s: FullShow = self.get(&format!("{BASE}/shows/{id}"))?;
                let cover = tile_image(&s.images);
                d.tracks = s
                    .episodes
                    .items
                    .into_iter()
                    .flatten()
                    .map(|e| {
                        let mut i = e.into_item();
                        if i.image_url.is_empty() {
                            i.image_url = cover.clone();
                        }
                        i.subtitle = s.name.clone();
                        i.album_uri = s.uri.clone();
                        i
                    })
                    .collect();
                d.meta = join_dot(&["Podcast", &format!("{} episodes", s.total_episodes)]);
                d.description = strip_tags(&s.description);
                d.image_url = large_image(&s.images);
                d.header = Item { uri: s.uri.clone(), kind: Kind::Show, title: s.name, subtitle: "Podcast".into(), image_url: cover, ..Default::default() };
                d.context_uri = s.uri;
            }
            Kind::Collection => {
                let page: ApiPage<SavedTrack> = self.get(&format!("{BASE}/me/tracks?limit=50"))?;
                let mut saved = page.items;
                self.rest(&mut saved, page.sent, page.total, 50, |at| format!("{BASE}/me/tracks?limit=50&offset={at}"));
                d.tracks = saved.into_iter().map(|s| s.track.into_item()).collect();
                d.meta = join_dot(&["Playlist", &songs_and_minutes(page.total.unwrap_or(d.tracks.len() as u64), 0)]);
                d.header = liked_songs();
            }
            Kind::Track => {
                let t: RawTrack = self.get(&format!("{BASE}/tracks/{id}"))?;
                let album = t.album.as_ref().map(|a| (a.uri.clone(), a.name.clone(), large_image(&a.images), a.release_date.clone()));
                let item = t.into_item();
                if let Some((album_uri, album_name, image, date)) = album {
                    d.image_url = image;
                    d.meta = join_dot(&["Song", &album_name, date.get(..4).unwrap_or_default(), &clock(item.duration_ms)]);
                    // The rest of the album, to keep listening.
                    let album_id = album_uri.rsplit(':').next().unwrap_or_default();
                    if let Ok(a) = self.album(album_id) {
                        let (uri, tracks) = Self::album_tracks(a);
                        d.tracks = tracks;
                        d.context_uri = uri;
                    }
                }
                d.header = item;
            }
            Kind::Episode => {
                let e: RawEpisode = self.get(&format!("{BASE}/episodes/{id}"))?;
                d.description = strip_tags(&e.description);
                d.image_url = large_image(&e.images);
                let item = e.into_item();
                d.meta = join_dot(&["Episode", &item.subtitle, &clock(item.duration_ms)]);
                d.header = item;
            }
            _ => {}
        }
        if d.image_url.is_empty() {
            d.image_url = d.header.image_url.clone();
        }
        Ok(d)
    }

    /// Whether each of `uris` (songs, albums, playlists, podcasts,
    /// artists; at most 40) is in the viewer's library.
    pub fn saved(&self, uris: &[&str]) -> Result<Vec<bool>> {
        if uris.is_empty() {
            return Ok(Vec::new());
        }
        self.get(&format!("{BASE}/me/library/contains?uris={}", uris_query(uris)))
    }

    /// Put something in the library (Liked Songs, a saved album, a
    /// followed artist) or take it out.
    /// Spotify's reference puts the URIs in the address and its migration
    /// guide in a JSON body: the address first, the body if that's refused.
    pub fn set_saved(&self, uri: &str, saved: bool) -> Result<()> {
        let method = if saved { "PUT" } else { "DELETE" };
        self.send(method, &format!("{BASE}/me/library?uris={}", uris_query(&[uri])), None).or_else(|err| match err {
            Error::Http(http::Error::Status(400)) => self.send(method, &format!("{BASE}/me/library"), Some(json!({ "uris": [uri] }))),
            err => Err(err),
        })
    }

    /// An artist's popular songs: Spotify's search for their songs, which
    /// it orders by popularity, keeping theirs.
    fn popular(&self, name: &str, uri: &str) -> Result<Vec<Item>> {
        let mut url = Url::parse(&format!("{BASE}/search")).expect("Spotify search URL");
        url.query_pairs_mut().append_pair("q", &format!("artist:\"{name}\"")).append_pair("type", "track").append_pair("limit", "10");
        let r: SearchResponse = self.get(url.as_str())?;
        Ok(r.tracks.items.into_iter().flatten().filter(|t| t.artists.iter().any(|a| a.uri == uri)).map(RawTrack::into_item).collect())
    }

    /// Start music on the TV's Soloist (found among the viewer's devices by
    /// its own ID, `device_id`, or by its name) in its context, from
    /// `offset`. Err when the TV isn't one of this account's devices, or
    /// can't be told from another: then the caller plays the URI alone
    /// through Soloist.
    pub fn play_on(&self, device_name: &str, device_id: Option<&str>, play: &Play, at_ms: u64) -> Result<()> {
        let Devices { devices } = self.get(&format!("{BASE}/me/player/devices"))?;
        let device = this_tv(&devices, device_name, device_id);
        trace::info(format_args!(
            "the account has {} devices to play on, {} called “{device_name}”; this TV: {}",
            devices.len(),
            devices.iter().filter(|d| d.called(device_name)).count(),
            match (device, device_id) {
                (None, _) => "not found",
                (Some(d), Some(id)) if d.id.eq_ignore_ascii_case(id) => "found by its ID",
                (Some(_), Some(_)) => "found by its name, its ID isn't there",
                (Some(_), None) => "found by its name, its ID isn't known",
            }
        ));
        let device = device.ok_or_else(|| Error::NotADevice(device_name.to_string()))?;
        let body = match play {
            Play::Context { context_uri, offset_uri } if offset_uri.is_empty() => json!({"context_uri": context_uri}),
            Play::Context { context_uri, offset_uri } => json!({"context_uri": context_uri, "offset": {"uri": offset_uri}}),
            Play::Uris { uris, offset } => json!({"uris": uris, "offset": {"position": offset}}),
        };
        // Where to start the first: an episode resumes.
        let mut body = body;
        if at_ms > 0 {
            body["position_ms"] = json!(at_ms);
        }
        self.send("PUT", &format!("{BASE}/me/player/play?device_id={}", device.id), Some(body))
    }

    fn get<T: DeserializeOwned>(&self, url: &str) -> Result<T> {
        read(&http::get(url, Some(&self.token), LIMIT)?)
    }

    fn send(&self, method: &str, url: &str, body: Option<Value>) -> Result<()> {
        let json = body.map(|b| b.to_string());
        let body = json.as_deref().map_or(Body::None, Body::Json);
        // A write refused with 403 isn't about the account's list: say
        // what Spotify said.
        http::request(method, url, Some(&self.token), body, LIMIT).map(drop).map_err(Error::Http)
    }
}

/// An answer of Spotify's. Any value may be null (a playlist without a
/// description, a device without an ID): the same as not being there.
fn read<T: DeserializeOwned>(bytes: &[u8]) -> Result<T> {
    let mut value: Value = serde_json::from_slice(bytes)?;
    drop_nulls(&mut value);
    Ok(serde_json::from_value(value)?)
}

fn drop_nulls(value: &mut Value) {
    match value {
        Value::Object(fields) => {
            fields.retain(|_, v| !v.is_null());
            fields.values_mut().for_each(drop_nulls);
        }
        Value::Array(items) => items.iter_mut().for_each(drop_nulls),
        _ => {}
    }
}

/// What to start playing, and where in it.
#[derive(Debug, Clone, PartialEq)]
pub enum Play {
    Context { context_uri: String, offset_uri: String },
    Uris { uris: Vec<String>, offset: usize },
}

/// `m:ss`; empty for 0.
pub fn clock(ms: u64) -> String {
    if ms == 0 {
        return String::new();
    }
    let s = ms / 1000;
    if s >= 3600 {
        format!("{}:{:02}:{:02}", s / 3600, s / 60 % 60, s % 60)
    } else {
        format!("{}:{:02}", s / 60, s % 60)
    }
}

fn songs_and_minutes(songs: u64, minutes: u64) -> String {
    let songs = if songs == 1 { "1 song".to_string() } else { format!("{songs} songs") };
    match minutes {
        0 => songs,
        m if m >= 60 => format!("{songs}, {} h {} min", m / 60, m % 60),
        m => format!("{songs}, {m} min"),
    }
}

fn thousands(n: u64) -> String {
    match n {
        n if n >= 1_000_000 => format!("{:.1}M", n as f64 / 1e6).replace(".0M", "M"),
        n if n >= 10_000 => format!("{}K", n / 1000),
        n => n.to_string(),
    }
}

pub fn join_dot(parts: &[&str]) -> String {
    parts.iter().filter(|p| !p.is_empty()).copied().collect::<Vec<_>>().join(" · ")
}

fn title_case(s: &str) -> String {
    s.split(' ')
        .map(|w| {
            let mut c = w.chars();
            c.next().map(|f| f.to_uppercase().collect::<String>() + c.as_str()).unwrap_or_default()
        })
        .collect::<Vec<_>>()
        .join(" ")
}

/// Playlist descriptions come with HTML links and entities.
fn strip_tags(s: &str) -> String {
    let mut out = String::new();
    let mut in_tag = false;
    for c in s.chars() {
        match c {
            '<' => in_tag = true,
            '>' => in_tag = false,
            c if !in_tag => out.push(c),
            _ => {}
        }
    }
    out.replace("&amp;", "&").replace("&#x27;", "'").replace("&quot;", "\"").replace("&lt;", "<").replace("&gt;", ">")
}

#[derive(Deserialize, Default)]
struct SearchResponse {
    #[serde(default)]
    tracks: ApiPage<Option<RawTrack>>,
    #[serde(default)]
    albums: ApiPage<Option<RawAlbum>>,
    #[serde(default)]
    artists: ApiPage<Option<RawArtist>>,
    #[serde(default)]
    playlists: ApiPage<Option<RawPlaylist>>,
    #[serde(default)]
    shows: ApiPage<Option<RawShow>>,
    #[serde(default)]
    episodes: ApiPage<Option<RawEpisode>>,
}

#[derive(Deserialize)]
struct RecentEntry {
    track: RawTrack,
}

struct ApiPage<T> {
    items: Vec<T>,
    /// How many Spotify sent, those left out too: where the next page starts.
    sent: usize,
    total: Option<u64>,
}

impl<T> Default for ApiPage<T> {
    fn default() -> Self {
        Self { items: Vec::new(), sent: 0, total: None }
    }
}

/// An entry Encore can't read (a song gone from Spotify) is left out,
/// and the rest of the list stays.
impl<'de, T: DeserializeOwned> Deserialize<'de> for ApiPage<T> {
    fn deserialize<D>(deserializer: D) -> std::result::Result<Self, D::Error>
    where
        D: serde::Deserializer<'de>,
    {
        #[derive(Deserialize)]
        struct Page {
            #[serde(default)]
            items: Vec<Value>,
            #[serde(default)]
            total: Option<u64>,
        }
        let page = Page::deserialize(deserializer)?;
        let read = |entry| serde_json::from_value(entry).map_err(|err| log::warn!("encore: an entry from Spotify left out: {err}")).ok();
        let sent = page.items.len();
        Ok(Self { sent, items: page.items.into_iter().filter_map(read).collect(), total: page.total })
    }
}

#[derive(Deserialize, Default)]
struct ApiImage {
    #[serde(default)]
    url: String,
    #[serde(default)]
    width: Option<u32>,
}

/// The smallest picture at least a tile wide (Spotify lists them largest
/// first, and some have no sizes).
fn tile_image(images: &[ApiImage]) -> String {
    images
        .iter()
        .filter(|i| i.width.is_some_and(|w| w >= TILE_WIDTH))
        .min_by_key(|i| i.width)
        .or_else(|| images.first())
        .map(|i| i.url.clone())
        .unwrap_or_default()
}

fn large_image(images: &[ApiImage]) -> String {
    images.iter().max_by_key(|i| i.width.unwrap_or(0)).map(|i| i.url.clone()).unwrap_or_default()
}

#[derive(Deserialize)]
struct RawTrack {
    #[serde(default)]
    uri: String,
    #[serde(default)]
    name: String,
    #[serde(default)]
    artists: Vec<RawArtist>,
    #[serde(default)]
    album: Option<RawAlbum>,
    #[serde(default)]
    duration_ms: u64,
    #[serde(default)]
    explicit: bool,
}

impl RawTrack {
    fn into_item(self) -> Item {
        Item {
            uri: self.uri,
            kind: Kind::Track,
            title: self.name,
            subtitle: join_names(self.artists.iter().map(|artist| artist.name.as_str())),
            image_url: self.album.as_ref().map(|album| tile_image(&album.images)).unwrap_or_default(),
            duration_ms: self.duration_ms,
            album_uri: self.album.map(|a| a.uri).unwrap_or_default(),
            artist_uri: self.artists.first().map(|a| a.uri.clone()).unwrap_or_default(),
            explicit: self.explicit,
            ..Default::default()
        }
    }
}

#[derive(Deserialize)]
struct RawAlbum {
    #[serde(default)]
    uri: String,
    #[serde(default)]
    name: String,
    #[serde(default)]
    artists: Vec<RawArtist>,
    #[serde(default)]
    images: Vec<ApiImage>,
    #[serde(default)]
    release_date: String,
    #[serde(default)]
    album_type: String,
}

impl RawAlbum {
    fn into_item(self) -> Item {
        let year = self.release_date.get(..4).unwrap_or_default().to_string();
        let by = join_names(self.artists.iter().map(|artist| artist.name.as_str()));
        let kind = if self.album_type == "single" { "Single" } else { "Album" };
        Item {
            artist_uri: self.artists.first().map(|a| a.uri.clone()).unwrap_or_default(),
            uri: self.uri,
            kind: Kind::Album,
            title: self.name,
            subtitle: if by.is_empty() { join_dot(&[kind, &year]) } else { by },
            image_url: tile_image(&self.images),
            ..Default::default()
        }
    }
}

#[derive(Deserialize)]
struct FullAlbum {
    #[serde(default)]
    uri: String,
    #[serde(default)]
    name: String,
    #[serde(default)]
    artists: Vec<RawArtist>,
    #[serde(default)]
    images: Vec<ApiImage>,
    #[serde(default)]
    release_date: String,
    #[serde(default)]
    album_type: String,
    #[serde(default)]
    total_tracks: u64,
    #[serde(default)]
    tracks: ApiPage<RawTrack>,
}

#[derive(Deserialize)]
struct RawArtist {
    #[serde(default)]
    uri: String,
    #[serde(default)]
    name: String,
    #[serde(default)]
    images: Vec<ApiImage>,
}

impl RawArtist {
    fn into_item(self) -> Item {
        Item {
            artist_uri: self.uri.clone(),
            uri: self.uri,
            kind: Kind::Artist,
            title: self.name,
            subtitle: "Artist".into(),
            image_url: tile_image(&self.images),
            ..Default::default()
        }
    }
}

#[derive(Deserialize)]
struct FullArtist {
    #[serde(default)]
    uri: String,
    #[serde(default)]
    name: String,
    #[serde(default)]
    images: Vec<ApiImage>,
    #[serde(default)]
    genres: Vec<String>,
}

#[derive(Deserialize)]
struct Followers {
    #[serde(default)]
    total: u64,
}

#[derive(Deserialize)]
struct FollowedArtists {
    artists: ApiPage<RawArtist>,
}

#[derive(Deserialize)]
struct RawPlaylist {
    #[serde(default)]
    uri: String,
    #[serde(default)]
    name: String,
    #[serde(default)]
    owner: PlaylistOwner,
    #[serde(default)]
    images: Option<Vec<ApiImage>>,
}

impl RawPlaylist {
    fn into_item(self) -> Item {
        Item {
            uri: self.uri,
            kind: Kind::Playlist,
            title: self.name,
            subtitle: if self.owner.display_name.is_empty() { "Playlist".into() } else { format!("Playlist · {}", self.owner.display_name) },
            image_url: tile_image(self.images.as_deref().unwrap_or_default()),
            ..Default::default()
        }
    }
}

#[derive(Deserialize)]
struct FullPlaylist {
    #[serde(default)]
    uri: String,
    #[serde(default)]
    name: String,
    #[serde(default)]
    description: String,
    #[serde(default)]
    owner: PlaylistOwner,
    #[serde(default)]
    images: Vec<ApiImage>,
    #[serde(default)]
    followers: Option<Followers>,
    /// Spotify renamed the entries `items`; either may come.
    #[serde(default)]
    tracks: Option<ApiPage<PlaylistEntry>>,
    #[serde(default)]
    items: Option<ApiPage<PlaylistEntry>>,
}

#[derive(Deserialize, Default)]
struct PlaylistOwner {
    #[serde(default)]
    display_name: String,
}

#[derive(Deserialize)]
struct PlaylistEntry {
    #[serde(default)]
    track: Option<PlaylistTrack>,
    #[serde(default)]
    item: Option<PlaylistTrack>,
}

/// A playlist's entry: a track or an episode, by its `type`.
#[derive(Deserialize)]
struct PlaylistTrack {
    #[serde(default, rename = "type")]
    kind: String,
    #[serde(flatten)]
    rest: serde_json::Map<String, Value>,
}

impl PlaylistTrack {
    fn into_item(self) -> Option<Item> {
        let rest = Value::Object(self.rest);
        if self.kind == "episode" {
            serde_json::from_value::<RawEpisode>(rest).ok().map(RawEpisode::into_item)
        } else {
            serde_json::from_value::<RawTrack>(rest).ok().map(RawTrack::into_item).filter(|i| !i.uri.is_empty() && !i.uri.starts_with("spotify:local:"))
        }
    }
}

#[derive(Deserialize)]
struct RawShow {
    #[serde(default)]
    uri: String,
    #[serde(default)]
    name: String,
    #[serde(default)]
    images: Vec<ApiImage>,
}

impl RawShow {
    fn into_item(self) -> Item {
        Item { uri: self.uri, kind: Kind::Show, title: self.name, subtitle: "Podcast".into(), image_url: tile_image(&self.images), ..Default::default() }
    }
}

#[derive(Deserialize)]
struct FullShow {
    #[serde(default)]
    uri: String,
    #[serde(default)]
    name: String,
    #[serde(default)]
    description: String,
    #[serde(default)]
    images: Vec<ApiImage>,
    #[serde(default)]
    total_episodes: u64,
    #[serde(default)]
    episodes: ApiPage<Option<RawEpisode>>,
}

#[derive(Deserialize)]
struct RawEpisode {
    #[serde(default)]
    uri: String,
    #[serde(default)]
    name: String,
    #[serde(default)]
    description: String,
    #[serde(default)]
    duration_ms: u64,
    #[serde(default)]
    explicit: bool,
    #[serde(default)]
    images: Vec<ApiImage>,
    #[serde(default)]
    show: Option<RawShow>,
    /// With the user-read-playback-position scope.
    #[serde(default)]
    resume_point: Option<ResumePoint>,
}

#[derive(Deserialize)]
struct ResumePoint {
    #[serde(default)]
    fully_played: bool,
    #[serde(default)]
    resume_position_ms: u64,
}

impl RawEpisode {
    fn into_item(self) -> Item {
        let own = tile_image(&self.images);
        let (subtitle, show_image, show_uri) = self.show.map_or((String::new(), String::new(), String::new()), |show| {
            let image = tile_image(&show.images);
            (show.name, image, show.uri)
        });
        Item {
            uri: self.uri,
            kind: Kind::Episode,
            title: self.name,
            subtitle,
            image_url: if own.is_empty() { show_image } else { own },
            duration_ms: self.duration_ms,
            album_uri: show_uri,
            explicit: self.explicit,
            resume_ms: self.resume_point.as_ref().map_or(0, |r| r.resume_position_ms),
            played: self.resume_point.as_ref().is_some_and(|r| r.fully_played),
            ..Default::default()
        }
    }
}

#[derive(Deserialize)]
struct SavedAlbum {
    album: RawAlbum,
}

#[derive(Deserialize)]
struct SavedShow {
    show: RawShow,
}

#[derive(Deserialize)]
struct SavedTrack {
    track: RawTrack,
}

#[derive(Deserialize)]
struct Devices {
    #[serde(default)]
    devices: Vec<Device>,
}

#[derive(Deserialize)]
struct Device {
    #[serde(default)]
    id: String,
    #[serde(default)]
    name: String,
}

impl Device {
    fn called(&self, name: &str) -> bool {
        !self.id.is_empty() && self.name.eq_ignore_ascii_case(name)
    }
}

/// This TV among the account's devices. Its name alone doesn't tell: every
/// Matte is called the same until it's renamed. So the one with Soloist's own
/// ID, `id`. Without it there, the only one with the TV's name, unless its ID
/// looks like Soloist's: then it's another TV's. None: music started
/// on any of them could play in another room.
fn this_tv<'a>(devices: &'a [Device], name: &str, id: Option<&str>) -> Option<&'a Device> {
    if let Some(d) = id.and_then(|id| devices.iter().find(|d| d.id.eq_ignore_ascii_case(id))) {
        return Some(d);
    }
    let mut called = devices.iter().filter(|d| d.called(name));
    match (called.next(), called.next()) {
        (Some(d), None) if !id.is_some_and(|id| alike(id, &d.id)) => Some(d),
        _ => None,
    }
}

/// Whether two IDs are written the same way: as long, dashes in the same places.
fn alike(a: &str, b: &str) -> bool {
    a.len() == b.len() && a.bytes().zip(b.bytes()).all(|(a, b)| (a == b'-') == (b == b'-'))
}

fn join_names<'a>(names: impl Iterator<Item = &'a str>) -> String {
    names.filter(|n| !n.is_empty()).collect::<Vec<_>>().join(", ")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn music_starts_on_this_tv_and_not_on_another_of_the_same_name() {
        const OURS: &str = "aaaaaaaa-1111-4222-8333-444444444444";
        const OTHER: &str = "bbbbbbbb-1111-4222-8333-444444444444";
        const CAST: &str = "0123456789abcdef0123456789abcdef";
        let on = |devices: &[(&str, &str)], id: Option<&str>| {
            let list: Vec<Value> = devices.iter().map(|(id, name)| json!({"id": id, "name": name})).collect();
            let Devices { devices } = read(json!({ "devices": list }).to_string().as_bytes()).unwrap();
            this_tv(&devices, "Living room TV", id).map(|d| d.id.clone())
        };
        let (ours, other, phone) = ((OURS, "Living room TV"), (OTHER, "Living room TV"), ("c0ffee", "Phone"));
        // Two TVs of the same name: Soloist's own, wherever it is in the list.
        assert_eq!(on(&[phone, other, ours], Some(OURS)).as_deref(), Some(OURS));
        assert_eq!(on(&[ours, other, phone], Some(OURS)).as_deref(), Some(OURS));
        // Renamed a moment ago: the ID is still the TV's.
        assert_eq!(on(&[(OURS, "Kitchen"), other], Some(OURS)).as_deref(), Some(OURS));
        // Only the other TV is there: not that one.
        assert_eq!(on(&[phone, other], Some(OURS)), None);
        // The ID isn't known: by the name if it says which, else none.
        assert_eq!(on(&[phone, ours], None).as_deref(), Some(OURS));
        assert_eq!(on(&[phone, other, ours], None), None);
        // IDs written another way can't be compared: the name again.
        assert_eq!(on(&[phone, (CAST, "living room tv")], Some(OURS)).as_deref(), Some(CAST));
        assert_eq!(on(&[phone, ("", "Living room TV")], None), None, "one Spotify gives no ID can't be played on");
    }

    #[test]
    fn an_artist_s_albums_are_asked_ten_at_a_time() {
        assert!(artist_albums_url("a", 20).ends_with("/artists/a/albums?include_groups=album,single&limit=10&offset=20"));
        let rest = |sent, total: u64| rest_at(sent, Some(total.min(ARTIST_ALBUMS)), ARTIST_ALBUMS_PAGE).collect::<Vec<_>>();
        assert_eq!(rest(10, 214), [10, 20], "thirty of them");
        assert_eq!(rest(10, 12), [10]);
        assert!(rest(7, 7).is_empty());
    }

    #[test]
    fn library_uris_are_one_escaped_list() {
        assert_eq!(uris_query(&["spotify:track:a", "spotify:artist:b"]), "spotify%3Atrack%3Aa%2Cspotify%3Aartist%3Ab");
    }

    #[test]
    fn nested_spotify_objects_become_catalog_items() {
        let track: RawTrack = serde_json::from_value(serde_json::json!({
            "uri": "spotify:track:t",
            "name": "Night Drive",
            "duration_ms": 215000,
            "artists": [{"uri": "spotify:artist:a", "name": "The Lanterns"}],
            "album": {"uri": "spotify:album:b", "name": "City Lights", "artists": [], "images": [
                {"url": "https://i/640", "width": 640}, {"url": "https://i/300", "width": 300}, {"url": "https://i/64", "width": 64}
            ]}
        }))
        .unwrap();
        let item = track.into_item();
        assert_eq!(item.title, "Night Drive");
        assert_eq!(item.subtitle, "The Lanterns");
        assert_eq!(item.image_url, "https://i/300", "the tile-sized picture");
        assert_eq!(item.album_uri, "spotify:album:b");
        assert_eq!(item.artist_uri, "spotify:artist:a");
        assert_eq!(item.duration_ms, 215000);
    }

    #[test]
    fn search_payloads_are_optional_by_type_and_skip_nulls() {
        let search: SearchResponse =
            serde_json::from_str(r#"{"tracks":{"items":[]},"playlists":{"items":[null,{"uri":"spotify:playlist:p","name":"Mix"}]}}"#).unwrap();
        assert!(search.tracks.items.is_empty());
        assert_eq!(search.playlists.items.into_iter().flatten().count(), 1);
    }

    #[test]
    fn playlists_take_tracks_or_items_and_episodes() {
        let p: FullPlaylist = serde_json::from_value(serde_json::json!({
            "uri": "spotify:playlist:p", "name": "Mix", "owner": {"display_name": "Me", "future": true},
            "items": {"items": [
                {"item": {"type": "track", "uri": "spotify:track:1", "name": "One", "artists": [], "duration_ms": 1000}},
                {"track": {"type": "episode", "uri": "spotify:episode:2", "name": "Two"}},
                {"track": {"type": "track", "uri": "spotify:local:x", "name": "Local"}},
                {"track": null}
            ]},
            "extra": null
        }))
        .unwrap();
        let items: Vec<Item> = p.items.unwrap().items.into_iter().filter_map(|e| e.track.or(e.item)).filter_map(PlaylistTrack::into_item).collect();
        assert_eq!(items.iter().map(|i| i.kind).collect::<Vec<_>>(), [Kind::Track, Kind::Episode]);
    }

    #[test]
    fn a_null_or_an_odd_entry_never_costs_the_rest() {
        let p: FullPlaylist = read(
            br#"{"uri":"spotify:playlist:p","name":"Mine","description":null,"images":null,"owner":{"display_name":null},"items":{"items":[],"total":null}}"#,
        )
        .unwrap();
        assert_eq!((p.name.as_str(), p.description.as_str()), ("Mine", ""));
        let d: Devices = read(br#"{"devices":[{"id":null,"name":"Car"},{"id":"x","name":"TV"}]}"#).unwrap();
        assert_eq!(d.devices.iter().map(|d| d.id.as_str()).collect::<Vec<_>>(), ["", "x"]);
        let saved: ApiPage<SavedTrack> = read(br#"{"items":[{"track":null},{"track":{"uri":"spotify:track:a","name":"A"}}],"total":2}"#).unwrap();
        assert_eq!(saved.sent, 2, "the next page starts after both");
        assert_eq!(saved.items.iter().map(|s| s.track.name.as_str()).collect::<Vec<_>>(), ["A"]);
        let recent: ApiPage<RecentEntry> = read(br#"{"items":[{"track":null},{"track":{"uri":"spotify:track:a","name":"A"}}]}"#).unwrap();
        assert_eq!(recent.items.len(), 1);
        let albums: ApiPage<Option<RawAlbum>> = read(br#"{"items":[null,{"uri":"spotify:album:a","release_date":null}]}"#).unwrap();
        assert_eq!(albums.items.into_iter().flatten().count(), 1);
    }

    #[test]
    fn the_rest_of_a_list_is_asked_for_after_what_came() {
        let at = |sent, total| rest_at(sent, total, 50).collect::<Vec<_>>();
        assert_eq!(at(50, Some(120)), [50, 100]);
        assert_eq!(at(100, Some(120)), [100]);
        assert_eq!(at(50, Some(10_000)).last(), Some(&(MAX_LIST - 50)), "never more than MAX_LIST");
        assert!(at(50, Some(50)).is_empty() && at(50, None).is_empty(), "all of it came");
        assert!(at(0, Some(500)).is_empty(), "an empty first page: nothing to ask for");
    }

    #[test]
    fn words_under_a_title() {
        assert_eq!(join_dot(&["Album", "", "2021", "12 songs, 43 min"]), "Album · 2021 · 12 songs, 43 min");
        assert_eq!(songs_and_minutes(1, 75), "1 song, 1 h 15 min");
        assert_eq!(thousands(1_200_000), "1.2M");
        assert_eq!(thousands(2_000_000), "2M");
        assert_eq!(thousands(45_300), "45K");
        assert_eq!(strip_tags("Best of <a href=\"x\">jazz</a> &amp; soul"), "Best of jazz & soul");
        assert_eq!(clock(215_000), "3:35");
    }

    #[test]
    fn a_part_that_fails_stays_as_it_was() {
        let named = |title: &str| vec![Item { title: title.into(), ..Default::default() }];
        let down = || Err(Error::Http(http::Error::Status(503)));
        let parts = || Parts { recent: down(), top_tracks: down(), top_artists: down(), playlists: down(), albums: down(), artists: down(), shows: down() };
        let before = Catalog { recent: named("before"), albums: named("before"), loaded: true, ..Default::default() };
        let (c, whole) = Parts { albums: Ok(named("now")), playlists: Ok(vec![]), ..parts() }.over(before.clone()).unwrap();
        assert_eq!((c.recent, c.albums, whole), (named("before"), named("now"), false));
        assert_eq!(parts().over(before.clone()), Err(Error::Http(http::Error::Status(503))), "nothing came");
        let all = || Ok(named("now"));
        let (c, whole) = Parts { recent: all(), top_tracks: all(), top_artists: all(), playlists: all(), albums: all(), artists: all(), shows: Ok(vec![]) }
            .over(before)
            .unwrap();
        assert!(whole && c.loaded && c.shows.is_empty() && c.recent == named("now"));
    }

    #[test]
    fn a_failing_server_is_asked_once_more() {
        let asked = std::cell::Cell::new(0);
        let answers = |first: http::Error| {
            asked.set(0);
            again(|| {
                asked.set(asked.get() + 1);
                if asked.get() == 1 {
                    Err(Error::Http(first.clone()))
                } else {
                    Ok(())
                }
            })
        };
        assert_eq!(answers(http::Error::Status(503)), Ok(()));
        // What asking again won't change, or would only make slower.
        assert!(answers(http::Error::Status(400)).is_err() && asked.get() == 1);
        assert!(answers(http::Error::Network("timed out".into())).is_err() && asked.get() == 1);
    }

    #[test]
    fn home_and_library_are_shelves_of_what_there_is() {
        let c = Catalog { recent: vec![Item::default()], albums: vec![Item::default()], loaded: true, ..Default::default() };
        assert_eq!(c.home().iter().map(|s| s.title.as_str()).collect::<Vec<_>>(), ["Recently played", "Saved albums"]);
        let lib = c.library();
        assert_eq!(lib[0].items[0].title, "Liked Songs");
        assert_eq!(lib.iter().map(|s| s.title.as_str()).collect::<Vec<_>>(), ["Playlists", "Albums"]);
    }
}
