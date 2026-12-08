//! The viewer's music: Home's and the library's shelves, search, what
//! played here, and what's in Liked Songs.

use crate::Encore;
use std::collections::HashMap;
use tvos_app::Tone;
use tvos_encore::catalog::{Item, Kind, Library};
use tvos_encore::error::{Error, Result};
use tvos_encore::spotify::{Catalog, Shelf};

pub const SEARCHES_KEY: &str = "recent-searches";

/// Search: what was asked, what came, what was asked before.
#[derive(Default)]
pub struct Search {
    pub query: String,
    pub results: Vec<Shelf>,
    pub searching: bool,
    pub error: String,
    pub history: Vec<String>,
}

pub struct Music {
    /// What played on this TV, for when Spotify has no history to give.
    pub recent: Library,
    pub catalog: Catalog,
    pub loading: bool,
    /// Why the catalog didn't load.
    pub error: Option<Error>,
    pub search: Search,
    /// Songs in Liked Songs (and albums saved, artists followed), as far
    /// as Encore knows.
    pub saved: HashMap<String, bool>,
}

impl Music {
    pub fn new(recent: Library, history: Vec<String>) -> Music {
        Music { recent, catalog: Catalog::default(), loading: false, error: None, search: Search { history, ..Default::default() }, saved: HashMap::new() }
    }

    pub fn is_saved(&self, uri: &str) -> bool {
        self.saved.get(uri).copied().unwrap_or(false)
    }
}

/// Why Home and Library are empty, for the viewer: an account Spotify
/// won't let use the household's app says how to fix it.
pub fn catalog_message(err: &Error) -> &'static str {
    match err {
        Error::NotListed => {
            "Spotify won't let this account use your Spotify app yet. On Spotify for Developers, open your app, Settings, User Management, add this account's email, then sign in again."
        }
        _ => "Your music couldn't load. Check the TV's connection, then open Home again.",
    }
}

impl Encore {
    pub fn load_catalog(&mut self) {
        if !self.account.signed_in() || self.music.loading {
            return;
        }
        self.music.loading = true;
        self.web(
            |api| api.catalog(),
            |e, r| {
                e.music.loading = false;
                match r {
                    Ok(c) => {
                        e.music.catalog = c;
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
        let search = &mut self.music.search;
        search.history.retain(|q| !q.eq_ignore_ascii_case(&query));
        search.history.insert(0, query.clone());
        search.history.truncate(8);
        let _ = self.app.local_storage().set_json(SEARCHES_KEY, &search.history);
        search.query = query.clone();
        search.error.clear();
        search.searching = true;
        search.results.clear();
        if tvos_app::headless() {
            return self.found(Ok(crate::demo::search(&query)));
        }
        self.web(move |api| api.search(&query), |e, r| e.found(r));
    }

    fn found(&mut self, r: Result<Vec<Shelf>>) {
        self.music.search.searching = false;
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
