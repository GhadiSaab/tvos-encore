//! The viewer's music: the records and the library's shelves, search, what
//! played here, and what's in Liked Songs.

use crate::Encore;
use matte_app::Tone;
use std::collections::{HashMap, HashSet, VecDeque};
use std::time::{Duration, Instant};
use tvos_encore::catalog::{Item, Kind, Library};
use tvos_encore::episodes::Episodes;
use tvos_encore::error::{Error, Result};
use tvos_encore::soloist::Entity;
use tvos_encore::spotify::{Catalog, Detail, Shelf};

pub const SEARCHES_KEY: &str = "recent-searches";
/// The mixes played on this TV.
pub const MIXES_KEY: &str = "mixes";
/// Spotify's DJ, a playlist only Spotify's own players play.
pub const DJ: &str = "spotify:playlist:37i9dQZF1EYkqdzj48dyYq";
/// Records in a section, at most.
const MOST: usize = 80;
/// Home's and the library's music as last loaded, in the cache: shown at
/// once on the next start while Spotify is asked again.
pub const CATALOG_KEY: &str = "catalog-v1";

/// Search: what was asked, what came, what was asked before.
#[derive(Default)]
pub struct Search {
    pub query: String,
    pub results: Vec<Shelf>,
    pub searching: bool,
    pub error: String,
    pub history: Vec<String>,
}

/// Pages fetched lately, in memory: one opened again within a few minutes,
/// or fetched while its tile had the focus, shows without asking Spotify.
#[derive(Default)]
pub struct Pages {
    kept: HashMap<String, (Detail, Instant)>,
    order: VecDeque<String>,
    /// Being fetched ahead now.
    pub fetching: HashSet<String>,
}

/// How long a fetched page is taken as it is.
const PAGE_FRESH: Duration = Duration::from_secs(300);
/// Pages kept in memory.
const PAGES_KEPT: usize = 24;

impl Pages {
    /// `key`'s page, if it was fetched lately.
    pub fn fresh(&self, key: &str) -> Option<&Detail> {
        self.kept.get(key).filter(|(_, at)| at.elapsed() < PAGE_FRESH).map(|(d, _)| d)
    }

    pub fn put(&mut self, key: String, detail: Detail) {
        self.order.retain(|k| *k != key);
        self.order.push_back(key.clone());
        self.kept.insert(key, (detail, Instant::now()));
        while self.order.len() > PAGES_KEPT {
            if let Some(old) = self.order.pop_front() {
                self.kept.remove(&old);
            }
        }
    }
}

pub struct Music {
    /// What played on this TV, for when Spotify has no history to give.
    pub recent: Library,
    /// Playlists that played on this TV and aren't in the viewer's own:
    /// Daily Mixes, Discover Weekly… Spotify's Web API doesn't list them.
    pub mixes: Library,
    /// What a guest played on this TV, while they have it.
    pub guest: Library,
    pub catalog: Catalog,
    /// The whole catalog came from Spotify since Encore started (not only
    /// from the cache).
    pub fresh: bool,
    pub loading: bool,
    /// Why the catalog didn't load.
    pub error: Option<Error>,
    pub search: Search,
    /// Songs in Liked Songs (and albums saved, artists followed), as far
    /// as Encore knows.
    pub saved: HashMap<String, bool>,
    /// Bumped whenever what the tabs' rows are made of changes (the
    /// catalog, what played here, search): the rows are made again only
    /// then, not on every key press.
    pub version: u64,
    pub pages: Pages,
    /// Where podcast episodes stopped (episodes.rs), and when that was
    /// last saved.
    pub episodes: Episodes,
    pub episodes_saved: Option<std::time::Instant>,
}

impl Music {
    pub fn new(recent: Library, history: Vec<String>) -> Music {
        Music {
            recent,
            mixes: Library::default(),
            guest: Library::default(),
            catalog: Catalog::default(),
            fresh: false,
            loading: false,
            error: None,
            search: Search { history, ..Default::default() },
            saved: HashMap::new(),
            version: 0,
            pages: Pages::default(),
            episodes: Episodes::default(),
            episodes_saved: None,
        }
    }

    /// Everything of the account's: signed out, or another one in. What
    /// played on this TV stays, and what was searched.
    pub fn forget_account(&mut self) {
        self.catalog = Catalog::default();
        self.fresh = false;
        self.loading = false;
        self.error = None;
        self.search = Search { history: std::mem::take(&mut self.search.history), ..Default::default() };
        self.saved.clear();
        self.pages = Pages::default();
        self.touch();
    }

    /// The records: what played, here and then elsewhere, and the albums
    /// saved; one of each sleeve.
    pub fn records(&self) -> Vec<Item> {
        let played = self.recent.recent.iter().chain(&self.catalog.recent).filter(|i| i.kind != Kind::Artist);
        one_of_each(played.chain(&self.catalog.albums), |i| if i.kind == Kind::Track && !i.album_uri.is_empty() { &i.album_uri } else { &i.uri })
    }

    /// A guest's: what they played.
    pub fn guest_records(&self) -> Vec<Item> {
        one_of_each(self.guest.recent.iter(), |i| if i.album_uri.is_empty() { &i.uri } else { &i.album_uri })
    }

    /// The mixes played here, then the viewer's playlists.
    pub fn mixes(&self) -> Vec<Item> {
        one_of_each(self.mixes.recent.iter().chain(&self.catalog.playlists), |i| &i.uri)
    }

    /// The artists played most, then those followed.
    pub fn artists(&self) -> Vec<Item> {
        one_of_each(self.catalog.top_artists.iter().chain(&self.catalog.artists), |i| &i.uri)
    }

    /// Music plays from `context`: whether it's a mix to keep.
    pub fn keep_mix(&mut self, context: &Entity) -> bool {
        let ours = context.uri == DJ || self.catalog.playlists.iter().any(|p| p.uri == context.uri);
        if ours || !context.uri.starts_with("spotify:playlist:") || context.name().is_empty() {
            return false;
        }
        let mix = Item {
            uri: context.uri.clone(),
            kind: Kind::Playlist,
            title: context.name().into(),
            subtitle: "Played on this TV".into(),
            image_url: context.cover("large").unwrap_or_default().into(),
            ..Default::default()
        };
        if self.mixes.recent.first() == Some(&mix) {
            return false;
        }
        self.mixes.remember(mix);
        self.touch();
        true
    }

    /// What the rows are made of changed.
    pub fn touch(&mut self) {
        self.version += 1;
    }

    /// What a link names, as Encore knows it (its name, its album, its
    /// picture), or in words of its own until Spotify says.
    pub fn item(&self, uri: String) -> Item {
        let c = &self.catalog;
        let shelves = [&self.recent.recent, &self.mixes.recent, &c.recent, &c.playlists, &c.albums, &c.artists, &c.shows, &c.top_tracks, &c.top_artists];
        let episodes = self.episodes.places.iter().map(|p| &p.item);
        let known = shelves.into_iter().flatten().chain(episodes).find(|i| i.uri == uri && !i.title.is_empty()).cloned();
        known.unwrap_or_else(|| Item::from_uri(uri))
    }

    pub fn is_saved(&self, uri: &str) -> bool {
        self.saved.get(uri).copied().unwrap_or(false)
    }
}

/// `items`, the first of each `sleeve`, those with a name.
fn one_of_each<'a>(items: impl Iterator<Item = &'a Item>, sleeve: impl Fn(&'a Item) -> &'a String) -> Vec<Item> {
    let mut seen = HashSet::new();
    items.filter(|i| !i.title.is_empty() && seen.insert(sleeve(i))).take(MOST).cloned().collect()
}

/// Why the records and Library are empty, for the viewer: an account Spotify
/// won't let use the household's app says how to fix it.
pub fn catalog_message(err: &Error) -> &'static str {
    match err {
        Error::NotListed => {
            "Spotify won't let this account use your Spotify app yet. On Spotify for Developers, open your app, Settings, User Management, add this account's email, then sign in again."
        }
        _ => "Your music couldn't load. Check the TV's connection, then open Records again.",
    }
}

impl Encore {
    pub fn load_catalog(&mut self) {
        if !self.account.has_session() || self.music.loading {
            return;
        }
        self.music.loading = true;
        let before = self.music.catalog.clone();
        self.web(
            move |api| api.catalog(before),
            |e, r| {
                e.music.loading = false;
                match r {
                    Ok((c, whole)) => {
                        if let Err(err) = e.app.cache_storage().set_json(CATALOG_KEY, &c) {
                            log::warn!("encore: your music couldn't be kept: {err}");
                        }
                        e.music.catalog = c;
                        // A part missing is asked for again at the next tab.
                        e.music.fresh = whole;
                        e.music.touch();
                        e.publish_home();
                        e.music.error = None;
                    }
                    Err(err) => {
                        log::warn!("encore: your music couldn't load: {err}");
                        e.music.error = Some(err);
                    }
                }
            },
        );
    }

    pub fn run_search(&mut self, query: &str) {
        let query = query.trim().to_string();
        if query.is_empty() {
            return;
        }
        if self.account.guest() {
            return self.app.flash("Search comes back with your music", Tone::Info);
        }
        // Only the account can search. (Links open all the same.)
        if !self.account.signed_in() {
            return self.app.flash("Sign in to Spotify to search", Tone::Info);
        }
        let search = &mut self.music.search;
        search.history.retain(|q| !q.eq_ignore_ascii_case(&query));
        search.history.insert(0, query.clone());
        search.history.truncate(8);
        let _ = self.app.local_storage().set_json(SEARCHES_KEY, &search.history);
        search.query = query.clone();
        search.error.clear();
        search.searching = true;
        search.results.clear();
        self.music.touch();
        if matte_app::headless() {
            return self.found(Ok(crate::demo::search(&query)));
        }
        let asked = query.clone();
        self.web(
            move |api| api.search(&query),
            move |e, r| {
                // Another search since: its answer is the one to show.
                if e.music.search.query == asked {
                    e.found(r);
                }
            },
        );
    }

    fn found(&mut self, r: Result<Vec<Shelf>>) {
        self.music.search.searching = false;
        self.music.touch();
        match r {
            Ok(shelves) => {
                self.music.search.results = shelves;
                // Straight to the first result.
                if !self.music.search.results.is_empty() {
                    self.nav.focus_first_result();
                }
            }
            Err(err) => {
                log::warn!("encore: Spotify search: {err}");
                self.music.search.error = "Search didn't work. Check the TV's connection and try again.".into();
            }
        }
    }

    /// Put `item` in the library or take it out: Liked Songs for a song,
    /// following for an artist, saved for the rest.
    pub fn toggle_saved(&mut self, item: &Item) {
        // Theirs isn't this TV's to change, and the account's isn't theirs.
        if self.account.guest() {
            return self.app.flash("Like it on your phone: this TV is signed in to another account", Tone::Info);
        }
        if !self.account.signed_in() {
            return self.spotify_account();
        }
        let now = !self.music.is_saved(&item.uri);
        self.music.saved.insert(item.uri.clone(), now);
        let said = match (item.kind, now) {
            (Kind::Track, true) => "Added to Liked Songs".to_string(),
            (Kind::Track, false) => "Removed from Liked Songs".to_string(),
            (Kind::Artist, true) => format!("Following {}", item.title),
            (Kind::Artist, false) => format!("Unfollowed {}", item.title),
            (_, true) => "Saved to your library".to_string(),
            (_, false) => "Removed from your library".to_string(),
        };
        self.app.flash(said, Tone::Success);
        let uri = item.uri.clone();
        self.web(
            {
                let uri = uri.clone();
                move |api| api.set_saved(&uri, now)
            },
            move |e, r| {
                if let Err(err) = r {
                    log::warn!("encore: the library: {err}");
                    e.music.saved.insert(uri, !now);
                    e.app.flash("Your library couldn't change", Tone::Warning);
                }
            },
        );
    }

    /// Ask, once, whether `uri` is in the library.
    pub fn check_saved(&mut self, uri: &str) {
        if !uri.starts_with("spotify:") || self.music.saved.contains_key(uri) {
            return;
        }
        let uri = uri.to_string();
        self.web(
            {
                let uri = uri.clone();
                move |api| api.saved(&[&uri])
            },
            move |e, r| {
                if let Some(saved) = r.ok().and_then(|v| v.first().copied()) {
                    e.music.saved.insert(uri, saved);
                }
            },
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn nothing_of_an_account_stays_for_the_next() {
        let mut m = Music::new(Library::default(), vec!["lo-fi".into()]);
        m.catalog.loaded = true;
        (m.fresh, m.loading, m.error) = (true, true, Some(Error::NotListed));
        m.saved.insert("spotify:track:a".into(), true);
        m.pages.put("page-collection-".into(), Detail::default());
        m.pages.fetching.insert("page-album-b".into());
        (m.search.query, m.search.searching) = ("mira".into(), true);
        let version = m.version;
        m.forget_account();
        assert!(!m.catalog.loaded && !m.fresh && !m.loading && m.error.is_none());
        assert!(!m.is_saved("spotify:track:a") && m.pages.fresh("page-collection-").is_none() && m.pages.fetching.is_empty());
        assert!(m.search.query.is_empty() && !m.search.searching);
        assert_eq!(m.search.history, ["lo-fi"]);
        assert!(m.version > version, "the rows are made again");
    }

    #[test]
    fn records_are_what_played_then_saved_albums_one_of_each() {
        let item = |uri: &str, album: &str| Item { title: uri.into(), album_uri: album.into(), ..Item::from_uri(uri.into()) };
        let song = |id: &str, album: &str| item(&format!("spotify:track:{id}"), &format!("spotify:album:{album}"));
        let mut m = Music::new(Library { recent: vec![song("1", "a")] }, vec![]);
        m.catalog.recent = vec![song("2", "a"), song("3", "b"), item("spotify:artist:x", ""), item("spotify:playlist:p", "")];
        m.catalog.albums = vec![item("spotify:album:b", ""), item("spotify:album:c", "")];
        let uris: Vec<String> = m.records().into_iter().map(|i| i.uri).collect();
        assert_eq!(uris, ["spotify:track:1", "spotify:track:3", "spotify:playlist:p", "spotify:album:c"]);
    }

    #[test]
    fn a_mix_played_here_is_kept_a_playlist_of_yours_is_not_twice() {
        let from =
            |uri: &str, name: &str| -> Entity { serde_json::from_value(serde_json::json!({"uri": uri, "decorations": {"identity": {"name": name}}})).unwrap() };
        let mut m = Music::new(Library::default(), vec![]);
        m.catalog.playlists = vec![Item { title: "Mine".into(), ..Item::from_uri("spotify:playlist:mine".into()) }];
        assert!(m.keep_mix(&from("spotify:playlist:daily", "Daily Mix 1")));
        assert!(!m.keep_mix(&from("spotify:playlist:daily", "Daily Mix 1")), "once");
        for (uri, name) in [("spotify:playlist:mine", "Mine"), (DJ, "DJ"), ("spotify:album:a", "A"), ("spotify:playlist:later", "")] {
            assert!(!m.keep_mix(&from(uri, name)), "{uri}");
        }
        let names: Vec<String> = m.mixes().into_iter().map(|i| i.title).collect();
        assert_eq!(names, ["Daily Mix 1", "Mine"]);
    }

    #[test]
    fn a_link_always_has_a_name() {
        let named = |kind: &str, title: &str| Item { title: title.into(), ..Item::from_uri(format!("spotify:{kind}:{title}")) };
        let mut m = Music::new(Library { recent: vec![named("track", "Played")] }, vec![]);
        m.catalog.playlists = vec![named("playlist", "Mine")];
        m.catalog.albums = vec![named("album", "Saved")];
        m.catalog.shows = vec![named("show", "Followed")];
        let mut episode = named("episode", "Halfway");
        episode.duration_ms = 3_600_000;
        m.episodes.note(&episode, 600_000, 0, 1);
        for known in [named("track", "Played"), named("playlist", "Mine"), named("album", "Saved"), named("show", "Followed"), episode] {
            assert_eq!(m.item(known.uri.clone()), known);
        }
        // Not known, or played before Soloist told its name.
        m.recent.recent.push(Item { uri: "spotify:album:new".into(), ..Default::default() });
        let new = m.item("spotify:album:new".into());
        assert_eq!((new.kind, new.title.as_str()), (Kind::Album, "Spotify album"));
    }

    #[test]
    fn pages_fetched_lately_are_kept_the_newest_two_dozen() {
        let mut pages = Pages::default();
        for n in 0..30 {
            pages.put(format!("page-album-{n}"), Detail { meta: n.to_string(), ..Default::default() });
        }
        assert!(pages.fresh("page-album-5").is_none(), "the oldest went");
        assert_eq!(pages.fresh("page-album-29").map(|d| d.meta.as_str()), Some("29"));
        // Put again, a page is the newest.
        pages.put("page-album-6".into(), Detail::default());
        pages.put("page-album-100".into(), Detail::default());
        assert!(pages.fresh("page-album-6").is_some());
        assert!(pages.fresh("page-album-7").is_none());
    }
}
