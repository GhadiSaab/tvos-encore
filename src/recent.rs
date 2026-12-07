//! Recently played, as a row on Home (decision 0022, docs/apps/content.md
//! in TV OS): what was played here, newest first. A card opens
//! `encore://play/<spotify uri>`, which plays it again here.

use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use tvos_app::{Channel, ChannelKind, ContentItem};

const MAX: usize = 12;
pub const SCHEME: &str = "encore://play/";

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Recent {
    /// The playlist or album it was played from, else the track.
    pub uri: String,
    pub title: String,
    pub subtitle: String,
    pub cover: Option<String>,
    /// Its card for Home, once made.
    pub card: Option<String>,
}

pub struct Recents {
    file: PathBuf,
    pub art_dir: PathBuf,
    pub items: Vec<Recent>,
}

/// A file name for `uri`'s card.
pub fn card_name(uri: &str) -> String {
    let mut h: u64 = 0xcbf29ce484222325;
    for b in uri.bytes() {
        h = (h ^ b as u64).wrapping_mul(0x100000001b3);
    }
    format!("{h:016x}.png")
}

/// The Spotify URI of `encore://play/<uri>`.
pub fn play_uri(uri: &str) -> Option<&str> {
    uri.strip_prefix(SCHEME).filter(|u| u.starts_with("spotify:") && u.len() < 200)
}

impl Recents {
    pub fn load(data: &Path) -> Recents {
        let file = data.join("recent.json");
        let items = std::fs::read(&file).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default();
        Recents { file, art_dir: data.join("cards"), items }
    }

    fn save(&self) {
        let tmp = self.file.with_extension("tmp");
        if std::fs::write(&tmp, serde_json::to_vec(&self.items).unwrap_or_default()).is_ok() {
            let _ = std::fs::rename(tmp, &self.file);
        }
    }

    /// Played now: first in the row. Whether the row changed.
    pub fn played(&mut self, r: Recent) -> bool {
        if self.items.first().is_some_and(|f| f.uri == r.uri && f.title == r.title) {
            return false;
        }
        let card = self.items.iter().find(|x| x.uri == r.uri && x.cover == r.cover).and_then(|x| x.card.clone());
        self.items.retain(|x| x.uri != r.uri);
        self.items.insert(0, Recent { card: r.card.clone().or(card), ..r });
        for gone in self.items.drain(MAX.min(self.items.len())..) {
            if let Some(c) = gone.card {
                let _ = std::fs::remove_file(c);
            }
        }
        self.save();
        true
    }

    pub fn set_card(&mut self, uri: &str, card: String) {
        if let Some(x) = self.items.iter_mut().find(|x| x.uri == uri) {
            x.card = Some(card);
            self.save();
        }
    }

    pub fn channel(&self) -> Channel {
        Channel {
            id: "recent".into(),
            kind: ChannelKind::Other,
            title: "Recently played".into(),
            items: self
                .items
                .iter()
                .map(|r| ContentItem {
                    id: card_name(&r.uri),
                    title: r.title.clone(),
                    subtitle: r.subtitle.clone(),
                    uri: format!("{SCHEME}{}", r.uri),
                    image: r.card.clone(),
                    ..Default::default()
                })
                .collect(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn r(uri: &str, title: &str) -> Recent {
        Recent { uri: uri.into(), title: title.into(), subtitle: String::new(), cover: None, card: None }
    }

    #[test]
    fn newest_first_without_twins() {
        let dir = std::env::temp_dir().join(format!("encore-recent-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let mut rs = Recents::load(&dir);
        assert!(rs.played(r("spotify:playlist:a", "Chill")));
        assert!(!rs.played(r("spotify:playlist:a", "Chill")));
        assert!(rs.played(r("spotify:album:b", "Album")));
        assert!(rs.played(r("spotify:playlist:a", "Chill")));
        let c = Recents::load(&dir).channel();
        assert_eq!(c.title, "Recently played");
        assert_eq!(c.items.iter().map(|i| i.uri.as_str()).collect::<Vec<_>>(), ["encore://play/spotify:playlist:a", "encore://play/spotify:album:b"]);
        for i in 0..20 {
            rs.played(r(&format!("spotify:track:{i}"), "T"));
        }
        assert_eq!(rs.items.len(), MAX);
        assert_eq!(play_uri("encore://play/spotify:album:b"), Some("spotify:album:b"));
        assert_eq!(play_uri("encore://play/https://x"), None);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
