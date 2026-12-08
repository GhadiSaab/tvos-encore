//! Encore on TV OS's Home: a row of what played on this TV and one of the
//! viewer's playlists, like an app's Top Shelf (TV OS's
//! docs/apps/content.md). The shell keeps them while Encore isn't running;
//! OK on a card opens its Spotify URI back in Encore (`Event::Open`).
//!
//! Cards have 16:9 pictures, which Home needs as files: the cover on its
//! own blurred copy, made off the UI thread into the data folder. A row
//! is published once its pictures are made (or couldn't be), so its cards
//! don't come without them and then change.

use crate::{post, Encore};
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use tvos_app::{Channel, ChannelKind, ContentItem, Tone};
use tvos_encore::catalog::{self, Item, Kind};
use tvos_encore::episodes::{Episodes, Progress};
use tvos_encore::spotify::Catalog;

/// The channels' ids.
pub const RECENT: &str = "recent";
pub const PLAYLISTS: &str = "playlists";
/// Cards in a row.
const CARDS: usize = 12;
/// The pictures' folder, in the data folder.
const DIR: &str = "home";
/// A card picture: 16:9, sharp on Home's 400 × 225 card grown on focus.
const W: u32 = 640;
const H: u32 = 360;

#[derive(Default)]
pub struct Home {
    /// What each channel was last published as (`None`: unpublished).
    /// Empty at start: the shell may hold rows from a run before.
    published: HashMap<&'static str, Option<Channel>>,
    /// Pictures being made, by cover URL.
    making: HashSet<String>,
    /// Covers whose picture couldn't be made: their card goes without.
    failed: HashSet<String>,
    /// A link that came before Soloist was up (a card picked on Home
    /// starts Encore with it): opened once it is.
    pending: Option<String>,
}

/// A card picture's file for a cover.
fn picture_path(dir: &Path, cover: &str) -> PathBuf {
    use sha2::{Digest, Sha256};
    let hash = Sha256::digest(cover.as_bytes());
    let hex: String = hash[..12].iter().map(|b| format!("{b:02x}")).collect();
    dir.join(format!("{hex}.jpg"))
}

/// What a card says under it: Spotify's words, as Encore's own tiles.
fn subtitle(item: &Item) -> String {
    if item.subtitle.is_empty() {
        item.kind.label().into()
    } else {
        item.subtitle.clone()
    }
}

/// The items of each row, from what Encore knows: what played on this
/// TV first, then what the account played elsewhere.
pub fn rows(recent: &[Item], catalog: &Catalog, episodes: &Episodes, signed_in: bool) -> [(&'static str, Vec<Item>); 2] {
    let elsewhere = if signed_in { catalog.recent.as_slice() } else { &[] };
    let mut played: Vec<Item> = Vec::new();
    // Podcasts to go back to first, then what played.
    let continuing: Vec<Item> = episodes.continuing().map(|p| p.item.clone()).collect();
    for item in continuing.iter().chain(recent).chain(elsewhere) {
        if played.len() < CARDS && !item.uri.is_empty() && !played.iter().any(|p| p.uri == item.uri) {
            played.push(item.clone());
        }
    }
    let playlists =
        if signed_in && catalog.loaded { catalog.playlists.iter().filter(|i| !i.uri.is_empty()).take(CARDS).cloned().collect() } else { Vec::new() };
    [(RECENT, played), (PLAYLISTS, playlists)]
}

impl Encore {
    fn home_dir(&self) -> PathBuf {
        self.app.data_dir().join(DIR)
    }

    /// Bring Home's rows up to date: after something played, the
    /// library loaded, a sign-out or forgetting the account.
    pub fn publish_home(&mut self) {
        if tvos_app::headless() {
            return;
        }
        let dir = self.home_dir();
        let rows = rows(&self.music.recent.recent, &self.music.catalog, &self.music.episodes, self.account.signed_in());
        let mut wanted = HashSet::new();
        for (id, items) in &rows {
            // Pictures first: a row waits for its own.
            let mut ready = true;
            let covers: Vec<String> = items.iter().map(|i| i.image_url.clone()).filter(|u| !u.is_empty() && !self.home.failed.contains(u)).collect();
            for cover in covers {
                let path = picture_path(&dir, &cover);
                wanted.insert(path.clone());
                if !path.exists() {
                    ready = false;
                    self.make_picture(cover, path);
                }
            }
            if ready {
                self.publish_row(id, items, &dir);
            }
        }
        // Pictures of cards gone from both rows.
        if self.home.making.is_empty() {
            if let Ok(entries) = std::fs::read_dir(&dir) {
                for e in entries.flatten() {
                    if !wanted.contains(&e.path()) {
                        let _ = std::fs::remove_file(e.path());
                    }
                }
            }
        }
    }

    fn publish_row(&mut self, id: &'static str, items: &[Item], dir: &Path) {
        let channel = (!items.is_empty()).then(|| Channel {
            id: id.into(),
            kind: if id == RECENT { ChannelKind::ContinueWatching } else { ChannelKind::Other },
            title: if id == RECENT { "Recently Played".into() } else { "Your Playlists".into() },
            items: items
                .iter()
                .map(|item| ContentItem {
                    id: item.id().into(),
                    title: item.title.clone(),
                    subtitle: subtitle(item),
                    uri: item.uri.clone(),
                    image: (!item.image_url.is_empty() && !self.home.failed.contains(&item.image_url))
                        .then(|| picture_path(dir, &item.image_url).to_string_lossy().into_owned()),
                    progress: match self.music.episodes.progress(item) {
                        Progress::Started { fraction, .. } => Some(fraction),
                        _ => None,
                    },
                    ..Default::default()
                })
                .collect(),
        });
        if self.home.published.get(id) == Some(&channel) {
            return;
        }
        match &channel {
            Some(c) => self.app.publish(c.clone()),
            None => self.app.unpublish(id),
        }
        self.home.published.insert(id, channel);
    }

    fn make_picture(&mut self, cover: String, path: PathBuf) {
        if !self.home.making.insert(cover.clone()) {
            return;
        }
        let cache = self.app.cache_storage().clone();
        self.fetch.run(move || {
            let made = crate::images::cover_bytes(&cover, &cache).and_then(|bytes| write_card(&bytes, &path));
            post(move |e| {
                e.home.making.remove(&cover);
                if let Err(err) = made {
                    log::warn!("encore: a picture for Home: {err}");
                    e.home.failed.insert(cover);
                }
                e.publish_home();
            });
        });
    }

    /// Soloist is up, or setting up is done: the link that waited opens.
    pub fn open_pending_link(&mut self) {
        if self.player.running() && self.player.playback.auth_known && !self.account.setup {
            if let Some(link) = self.home.pending.take() {
                self.open_link(&link);
            }
        }
    }

    /// Forgetting the account: Home shows nothing of it.
    pub fn forget_home(&mut self) {
        self.home.pending = None;
        for id in [RECENT, PLAYLISTS] {
            self.app.unpublish(id);
            self.home.published.insert(id, None);
        }
        let _ = std::fs::remove_dir_all(self.home_dir());
    }

    /// A card on Home (or another app) opened a Spotify link in Encore: a
    /// song or an episode plays, the rest opens on its page.
    pub fn open_link(&mut self, link: &str) {
        let uri = match catalog::spotify_uri(link) {
            Ok(uri) => uri,
            Err(_) => {
                log::warn!("encore: can't open {link}");
                return self.app.flash("Encore can't open this link", Tone::Warning);
            }
        };
        // Soloist first (Encore was just started with the link), and
        // setting up: the link waits.
        if self.account.setup || !self.player.running() || !self.player.playback.auth_known {
            self.home.pending = Some(link.to_string());
            return;
        }
        let kind = Kind::parse(uri.split(':').nth(1).unwrap_or_default());
        // What Encore knows of it (its album, its picture), if anything.
        let known = self.music.recent.recent.iter().chain(self.music.catalog.playlists.iter()).find(|i| i.uri == uri).cloned();
        let item = known.unwrap_or(Item { uri, kind, ..Default::default() });
        self.account.changing_key = false;
        self.nav.pages.clear();
        self.nav.home();
        // A song plays, once the TV was picked in Spotify; until then its
        // page shows it (Play there says how).
        if item.kind.plays() && self.player.playback.logged_in {
            self.activate(crate::nav::Entry::Music(item));
            if self.player.playback.has_track() {
                self.open(crate::nav::Page::now_playing());
            }
        } else {
            self.open(crate::nav::Page::detail(item));
        }
    }
}

/// The card picture for a cover: the cover, rounded and lifted by a soft
/// shadow, on its blurred, dimmed copy filling the card. Written next to
/// its place, then moved there, so Home never reads half a picture.
fn write_card(bytes: &[u8], path: &Path) -> Result<(), String> {
    use image::imageops::{resize, FilterType};
    use image::{Rgb, RgbImage};
    let cover = image::load_from_memory(bytes).map_err(|e| e.to_string())?.to_rgb8();
    // The backdrop: down to 12 × 12 and back up, smoothly; dimmed.
    let small = resize(&cover, 12, 12, FilterType::Triangle);
    let mut card: RgbImage = resize(&small, W, H, FilterType::Triangle);
    for p in card.pixels_mut() {
        p.0 = p.0.map(|c| (c as f32 * 0.55) as u8);
    }
    // The cover: 80 % of the card's height, in the middle.
    let side = H * 4 / 5;
    let art = image::DynamicImage::ImageRgb8(cover).resize_to_fill(side, side, FilterType::Lanczos3).to_rgb8();
    let (x0, y0) = ((W - side) / 2, (H - side) / 2);
    let radius = 10.0_f32;
    // Its shadow: darker towards the cover, 28 px around, a little lower.
    let (spread, drop) = (28.0_f32, 8.0_f32);
    for y in 0..H {
        for x in 0..W {
            let d = rect_distance(x as f32 + 0.5, y as f32 + 0.5 - drop, x0 as f32, y0 as f32, side as f32, radius);
            if d < spread {
                let t = 1.0 - (d.max(0.0) / spread);
                let k = 1.0 - 0.55 * t * t;
                let p = card.get_pixel_mut(x, y);
                p.0 = p.0.map(|c| (c as f32 * k) as u8);
            }
        }
    }
    // The cover over it, its corners rounded and smoothed.
    for (x, y, px) in art.enumerate_pixels() {
        let d = rect_distance(x0 as f32 + x as f32 + 0.5, y0 as f32 + y as f32 + 0.5, x0 as f32, y0 as f32, side as f32, radius);
        let a = (0.5 - d).clamp(0.0, 1.0);
        if a > 0.0 {
            let under = *card.get_pixel(x0 + x, y0 + y);
            let mix = |i: usize| (px.0[i] as f32 * a + under.0[i] as f32 * (1.0 - a)) as u8;
            card.put_pixel(x0 + x, y0 + y, Rgb([mix(0), mix(1), mix(2)]));
        }
    }
    let dir = path.parent().ok_or("no folder")?;
    std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
    let partial = path.with_extension("jpg.partial");
    {
        let file = std::fs::File::create(&partial).map_err(|e| e.to_string())?;
        let mut out = std::io::BufWriter::new(file);
        image::codecs::jpeg::JpegEncoder::new_with_quality(&mut out, 88).encode_image(&card).map_err(|e| e.to_string())?;
    }
    std::fs::rename(&partial, path).map_err(|e| e.to_string())
}

/// How far (x, y) is outside a square with rounded corners (negative
/// inside).
fn rect_distance(x: f32, y: f32, x0: f32, y0: f32, side: f32, r: f32) -> f32 {
    let (cx, cy, half) = (x0 + side / 2.0, y0 + side / 2.0, side / 2.0 - r);
    let (dx, dy) = ((x - cx).abs() - half, (y - cy).abs() - half);
    let outside = (dx.max(0.0).powi(2) + dy.max(0.0).powi(2)).sqrt();
    outside + dx.max(dy).min(0.0) - r
}

#[cfg(test)]
mod tests {
    use super::*;

    fn item(uri: &str, kind: Kind) -> Item {
        Item { uri: uri.into(), kind, title: uri.into(), ..Default::default() }
    }

    #[test]
    fn rows_hold_what_played_and_the_playlists_once_signed_in() {
        let recent = vec![item("spotify:track:a", Kind::Track), item("", Kind::Track), item("spotify:episode:b", Kind::Episode)];
        let catalog = Catalog {
            recent: vec![item("spotify:track:b", Kind::Track), item("spotify:track:a", Kind::Track)],
            playlists: (0..20).map(|n| item(&format!("spotify:playlist:{n}"), Kind::Playlist)).collect(),
            loaded: true,
            ..Default::default()
        };
        let uris = |items: &[Item]| items.iter().map(|i| i.uri.clone()).collect::<Vec<_>>();
        let [(_, played), (_, playlists)] = rows(&recent, &catalog, &Episodes::default(), true);
        assert_eq!(uris(&played), ["spotify:track:a", "spotify:episode:b", "spotify:track:b"], "here first, then elsewhere, once each; no card without a URI");
        assert_eq!(playlists.len(), CARDS);
        let [(_, played), (_, playlists)] = rows(&recent, &catalog, &Episodes::default(), false);
        assert_eq!(uris(&played), ["spotify:track:a", "spotify:episode:b"]);
        assert!(playlists.is_empty(), "signed out: no playlists on Home");
    }

    #[test]
    fn a_card_picture_is_16_by_9_with_the_cover_in_the_middle() {
        let mut cover = image::RgbImage::new(300, 300);
        for p in cover.pixels_mut() {
            p.0 = [220, 40, 40];
        }
        let mut png = Vec::new();
        image::DynamicImage::ImageRgb8(cover).write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png).unwrap();
        let dir = std::env::temp_dir().join(format!("encore-home-{}", std::process::id()));
        let path = picture_path(&dir, "https://i.scdn.co/image/x");
        write_card(&png, &path).unwrap();
        let card = image::open(&path).unwrap().to_rgb8();
        assert_eq!((card.width(), card.height()), (W, H));
        let mid = card.get_pixel(W / 2, H / 2).0;
        assert!(mid[0] > 190 && mid[1] < 80, "the cover in the middle: {mid:?}");
        let edge = card.get_pixel(8, 8).0;
        assert!(edge[0] < 140, "the backdrop dimmed: {edge:?}");
        assert!(!path.with_extension("jpg.partial").exists());
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn rounded_square_distance() {
        assert!(rect_distance(50.0, 50.0, 0.0, 0.0, 100.0, 10.0) < -40.0);
        assert!(rect_distance(1.0, 1.0, 0.0, 0.0, 100.0, 10.0) > 0.0, "a rounded corner");
        assert!(rect_distance(50.0, 0.5, 0.0, 0.0, 100.0, 10.0) < 0.0);
        assert!((rect_distance(50.0, -5.0, 0.0, 0.0, 100.0, 10.0) - 5.0).abs() < 0.01);
    }
}
