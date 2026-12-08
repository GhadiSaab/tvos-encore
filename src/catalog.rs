//! The music Encore knows without a Web API: what Soloist played and
//! Spotify items the viewer opened from a link.

use crate::soloist::Entity;
use serde::{Deserialize, Serialize};

pub const RECENT_KEY: &str = "recent-music";
const RECENT_LIMIT: usize = 12;

/// What a piece of music is, as Spotify names it (`spotify:<kind>:<id>`).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Kind {
    Track,
    Episode,
    Album,
    Playlist,
    /// Liked Songs.
    Collection,
    Artist,
    Show,
    /// Anything else Soloist names (and what older versions stored).
    #[default]
    #[serde(other)]
    Other,
}

impl Kind {
    /// Spotify's word: a URI's middle part, an entity's `entity_type`.
    pub fn parse(word: &str) -> Kind {
        match word {
            "track" => Kind::Track,
            "episode" => Kind::Episode,
            "album" => Kind::Album,
            "playlist" => Kind::Playlist,
            "collection" => Kind::Collection,
            "artist" => Kind::Artist,
            "show" => Kind::Show,
            _ => Kind::Other,
        }
    }

    /// Spotify's word for it.
    pub fn as_str(self) -> &'static str {
        match self {
            Kind::Track => "track",
            Kind::Episode => "episode",
            Kind::Album => "album",
            Kind::Playlist => "playlist",
            Kind::Collection => "collection",
            Kind::Artist => "artist",
            Kind::Show => "show",
            Kind::Other => "other",
        }
    }

    /// The word for it on screen.
    pub fn label(self) -> &'static str {
        match self {
            Kind::Album => "Album",
            Kind::Playlist | Kind::Collection => "Playlist",
            Kind::Artist => "Artist",
            Kind::Show => "Podcast",
            Kind::Episode => "Episode",
            Kind::Track | Kind::Other => "Song",
        }
    }

    /// Plays at once when picked (a song, an episode), rather than opening
    /// a page of its own.
    pub fn plays(self) -> bool {
        matches!(self, Kind::Track | Kind::Episode)
    }
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Item {
    pub uri: String,
    pub kind: Kind,
    pub title: String,
    pub subtitle: String,
    pub image_url: String,
    /// A track's or an episode's length; 0 when unknown.
    #[serde(default)]
    pub duration_ms: u64,
    /// A track's album, an episode's show: "Go to album".
    #[serde(default)]
    pub album_uri: String,
    /// A track's or an album's first artist: "Go to artist".
    #[serde(default)]
    pub artist_uri: String,
    #[serde(default)]
    pub explicit: bool,
    /// An episode's place on Spotify (its `resume_point`), and whether
    /// it was played to the end: see episodes.rs.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub resume_ms: u64,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub played: bool,
}

fn is_zero(n: &u64) -> bool {
    *n == 0
}

impl Item {
    pub fn from_entity(entity: &Entity) -> Option<Self> {
        if entity.uri.is_empty() && entity.name().is_empty() {
            return None;
        }
        Some(Self {
            uri: entity.uri.clone(),
            kind: Kind::parse(&entity.entity_type),
            title: entity.name().to_string(),
            subtitle: entity.by(),
            image_url: entity.cover("large").unwrap_or_default().to_string(),
            duration_ms: entity.duration_ms().unwrap_or(0),
            album_uri: entity.parent().map(|p| p.uri.clone()).unwrap_or_default(),
            explicit: entity.explicit(),
            ..Default::default()
        })
    }

    /// Whether Soloist can queue it: tracks only.
    pub fn queueable(&self) -> bool {
        self.kind == Kind::Track && !self.uri.is_empty()
    }

    /// The Spotify ID, the URI's last part.
    pub fn id(&self) -> &str {
        self.uri.rsplit_once(':').map(|(_, id)| id).unwrap_or_default()
    }

    pub fn mono(&self) -> String {
        let letters: String = self.title.split_whitespace().filter_map(|word| word.chars().next()).take(2).collect();
        if letters.is_empty() {
            "En".into()
        } else {
            letters
        }
    }

    pub fn from_uri(uri: String) -> Self {
        let kind = uri.strip_prefix("spotify:").and_then(|rest| rest.split_once(':').map(|(kind, _)| Kind::parse(kind))).unwrap_or(Kind::Track);
        let label = match kind {
            Kind::Album => "Spotify album",
            Kind::Playlist => "Spotify playlist",
            Kind::Artist => "Spotify artist",
            Kind::Show => "Spotify show",
            Kind::Episode => "Spotify episode",
            _ => "Spotify track",
        };
        Self { uri, kind, title: label.into(), subtitle: "Ready to play on this TV".into(), ..Default::default() }
    }
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Library {
    #[serde(default)]
    pub recent: Vec<Item>,
}

impl Library {
    pub fn remember(&mut self, item: Item) {
        if item.uri.is_empty() {
            self.recent.retain(|old| old.title != item.title || old.subtitle != item.subtitle);
        } else {
            self.recent.retain(|old| old.uri != item.uri);
        }
        self.recent.insert(0, item);
        self.recent.truncate(RECENT_LIMIT);
    }
}

/// A share link or Spotify URI to the canonical `spotify:<kind>:<id>` form.
pub fn spotify_uri(input: &str) -> Result<String, String> {
    let value = input.trim();
    if let Some(uri) = spotify_uri_parts(value) {
        return Ok(uri);
    }
    let path = value
        .strip_prefix("https://open.spotify.com/")
        .or_else(|| value.strip_prefix("http://open.spotify.com/"))
        .ok_or_else(|| "Paste an open.spotify.com link or a spotify: URI".to_string())?;
    let mut parts = path.split(['/', '?', '#']).filter(|p| !p.is_empty());
    if parts.clone().next().is_some_and(|p| p.starts_with("intl-")) {
        let _ = parts.next();
    }
    let kind = parts.next().unwrap_or_default();
    let id = parts.next().unwrap_or_default();
    spotify_uri_parts(&format!("spotify:{kind}:{id}")).ok_or_else(|| "That Spotify link doesn't name music Encore can play".into())
}

fn spotify_uri_parts(value: &str) -> Option<String> {
    let mut parts = value.strip_prefix("spotify:")?.split(':');
    let kind = parts.next()?;
    let id = parts.next()?;
    if parts.next().is_some()
        || !matches!(kind, "track" | "album" | "playlist" | "artist" | "show" | "episode")
        || id.len() < 8
        || !id.bytes().all(|b| b.is_ascii_alphanumeric())
    {
        return None;
    }
    Some(format!("spotify:{kind}:{id}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalizes_spotify_links_and_uris() {
        assert_eq!(spotify_uri("spotify:playlist:37i9dQZF1DXcBWIGoYBM5M").unwrap(), "spotify:playlist:37i9dQZF1DXcBWIGoYBM5M");
        assert_eq!(spotify_uri(" https://open.spotify.com/track/2JRo0gjbX4rr5WiWgi1Qvf?si=x ").unwrap(), "spotify:track:2JRo0gjbX4rr5WiWgi1Qvf");
        assert_eq!(spotify_uri("https://open.spotify.com/intl-fr/album/4aawyAB9vmqN3uQ7FjRGTy").unwrap(), "spotify:album:4aawyAB9vmqN3uQ7FjRGTy");
        assert!(spotify_uri("https://example.com/track/123456789012").is_err());
        assert!(spotify_uri("spotify:local:abc").is_err());
    }

    #[test]
    fn kinds_keep_the_words_stored_before() {
        let item: Item = serde_json::from_str(r#"{"uri":"spotify:album:a","kind":"album","title":"A","subtitle":"","image_url":""}"#).unwrap();
        assert_eq!(item.kind, Kind::Album);
        let odd: Item = serde_json::from_str(r#"{"uri":"","kind":"","title":"","subtitle":"","image_url":""}"#).unwrap();
        assert_eq!(odd.kind, Kind::Other);
        assert!(serde_json::to_string(&item).unwrap().contains(r#""kind":"album""#));
    }

    #[test]
    fn recent_music_is_newest_first_and_unique() {
        let mut library = Library::default();
        for n in 0..20 {
            library.remember(Item {
                uri: if n == 19 { "spotify:track:shared".into() } else { format!("spotify:track:{n:022}") },
                title: n.to_string(),
                ..Default::default()
            });
        }
        library.remember(Item { uri: "spotify:track:shared".into(), title: "again".into(), ..Default::default() });
        assert_eq!(library.recent.len(), 12);
        assert_eq!(library.recent[0].title, "again");
        assert_eq!(library.recent.iter().filter(|item| item.uri == "spotify:track:shared").count(), 1);
    }
}
