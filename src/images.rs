//! Pictures: covers fetched off the UI thread, a few at a time, decoded
//! at the size they're drawn (the renderer scales by picking pixels, so a
//! picture made at its size looks best and costs least), and kept in a
//! small cache. Covers are shown whole, never blurred, cropped or written
//! on (Spotify's design guidelines); what is behind them is painted in
//! their colours (`Palette`). Their round corners are cut here, once, so
//! the GPU doesn't clip each cover on every frame.
//!
//! `demo:` URLs are drawn here instead, for the headless screenshots.

use crate::palette::Palette;
use matte_app::CacheStorage;
use slint::{Rgba8Pixel, SharedPixelBuffer};
use std::collections::{HashMap, HashSet, VecDeque};
use std::time::{Duration, Instant};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Size {
    /// In a list: 56 px.
    Thumb,
    /// A tile: 300 px, 330 px focused.
    Tile,
    /// A page's, the player's or the focused record's cover.
    Art,
    /// An artist, round: a tile, and big.
    Round,
    RoundArt,
}

impl Size {
    fn px(self) -> u32 {
        match self {
            Size::Thumb => 64,
            Size::Tile | Size::Round => 330,
            Size::Art | Size::RoundArt => 640,
        }
    }

    /// The corners' radius: 8 px at the size it shows (4 px in a list), as
    /// Spotify asks; an artist is a circle.
    fn radius(self) -> f32 {
        match self {
            Size::Thumb => 4.5,
            Size::Tile | Size::Art => 9.0,
            Size::Round | Size::RoundArt => self.px() as f32 / 2.0,
        }
    }

    /// The same for an artist's picture.
    pub fn round(self) -> Size {
        match self {
            Size::Tile => Size::Round,
            Size::Art => Size::RoundArt,
            s => s,
        }
    }
}

/// What a fetch makes, off the UI thread (`slint::Image` isn't `Send`).
pub struct Decoded {
    pixels: SharedPixelBuffer<Rgba8Pixel>,
    palette: Palette,
}

#[derive(Clone)]
pub struct Picture {
    pub image: slint::Image,
    pub palette: Palette,
}

type Key = (String, Size);

/// At most this many fetches at once.
pub const RUNNING: usize = 4;
/// Limit both metadata and decoded pixels. A large cover costs nearly
/// four tiles, before any GPU copies.
const PIXEL_BUDGET: usize = 48 * 1024 * 1024;
fn bytes(size: Size) -> usize {
    let edge = size.px() as usize;
    4 * edge * edge
}

const KEEP: usize = 150;
/// How long a picture that failed is left alone before it's asked for
/// again: the network may be back.
pub const RETRY: Duration = Duration::from_secs(30);

#[derive(Default)]
pub struct Images {
    done: HashMap<Key, Picture>,
    decoded_bytes: usize,
    synchronous_demo: bool,
    order: VecDeque<Key>,
    waiting: VecDeque<Key>,
    asked: HashSet<Key>,
    failed: HashMap<String, Instant>,
    running: usize,
    /// Asked for since the last `start`: what's on screen and near it.
    wanted: HashSet<Key>,
}

impl Images {
    pub fn new(synchronous_demo: bool) -> Self {
        Self { synchronous_demo, ..Self::default() }
    }

    pub fn get(&self, url: &str, size: Size) -> Option<&Picture> {
        self.done.get(&(url.to_string(), size))
    }

    /// The picture if there is one; asked for if not. `demo:` pictures
    /// are synchronous only for scripted screenshots.
    pub fn want(&mut self, url: &str, size: Size) -> Option<Picture> {
        if url.is_empty() || self.failed.get(url).is_some_and(|at| at.elapsed() < RETRY) {
            return None;
        }
        let key = (url.to_string(), size);
        if let Some(p) = self.done.get(&key) {
            return Some(p.clone());
        }
        self.wanted.insert(key.clone());
        if self.synchronous_demo && url.starts_with("demo:") {
            self.finished(key.clone(), Ok(demo(url, size)));
            return self.done.get(&key).cloned();
        }
        if self.asked.insert(key.clone()) {
            self.waiting.push_back(key);
        }
        None
    }

    /// The fetches to start now, once a draw has asked for what it shows.
    /// Pictures asked for before but not by this draw (scrolled past, a
    /// page closed) are dropped instead of fetched.
    pub fn start(&mut self) -> Vec<(String, Size)> {
        let wanted = std::mem::take(&mut self.wanted);
        self.waiting.retain(|k| {
            let keep = wanted.contains(k);
            if !keep {
                self.asked.remove(k);
            }
            keep
        });
        let mut jobs = Vec::new();
        while self.running < RUNNING {
            let Some(key) = self.waiting.pop_back() else { break };
            self.running += 1;
            jobs.push(key);
        }
        jobs
    }

    pub fn finished(&mut self, key: Key, result: Result<Decoded, String>) {
        if self.asked.remove(&key) {
            self.running = self.running.saturating_sub(1);
        }
        match result {
            Ok(d) => {
                let picture = Picture { image: slint::Image::from_rgba8_premultiplied(d.pixels), palette: d.palette };
                if self.done.insert(key.clone(), picture).is_none() {
                    self.decoded_bytes += bytes(key.1);
                    self.order.push_back(key);
                }
                while self.done.len() > KEEP || self.decoded_bytes > PIXEL_BUDGET {
                    let Some(old) = self.order.pop_front() else { break };
                    self.done.remove(&old);
                    self.decoded_bytes -= bytes(old.1);
                }
            }
            Err(err) => {
                log::warn!("encore: a picture: {err}");
                self.failed.insert(key.0, Instant::now());
            }
        }
    }

    pub fn clear(&mut self) {
        *self = Images::new(self.synchronous_demo);
    }
}

/// Fetch (from the cache if it was fetched before) and decode, on a
/// worker thread.
pub fn fetch(url: &str, size: Size, cache: &CacheStorage) -> Result<Decoded, String> {
    if url.starts_with("demo:") {
        return Ok(demo(url, size));
    }
    let bytes = cover_bytes(url, cache)?;
    let img = match image::load_from_memory(&bytes) {
        Ok(img) => img.to_rgb8(),
        Err(err) => {
            // Not a picture after all: don't keep it.
            let _ = cache.remove(&cache_key(url));
            return Err(err.to_string());
        }
    };
    Ok(decode(img, size))
}

/// A cover's bytes: from the cache, or fetched and kept there.
pub fn cover_bytes(url: &str, cache: &CacheStorage) -> Result<Vec<u8>, String> {
    let key = cache_key(url);
    let bytes = match cached_cover(url, cache) {
        Some(bytes) => bytes,
        None => {
            let bytes = tvos_encore::http::get(url, None, 8 << 20).map_err(|e| e.to_string())?;
            if let Err(err) = cache.set(&key, &bytes) {
                log::warn!("encore: a cover couldn't be kept: {err}");
            }
            bytes
        }
    };
    Ok(bytes)
}

/// A cover, if it's on the TV already. A power cut soon after it was kept
/// leaves its file empty: that one isn't there, so it's fetched again.
pub fn cached_cover(url: &str, cache: &CacheStorage) -> Option<Vec<u8>> {
    cache.get(&cache_key(url)).ok().flatten().filter(|bytes| !bytes.is_empty())
}

/// A cover's name in the cache: its address, hashed (keys are letters,
/// digits and dashes).
fn cache_key(url: &str) -> String {
    use sha2::{Digest, Sha256};
    let hash = Sha256::digest(url.as_bytes());
    let hex: String = hash[..12].iter().map(|b| format!("{b:02x}")).collect();
    format!("cover-{hex}")
}

/// The picture at `size`, whole (one that isn't square leaves room at its
/// sides), its corners cut, and its colours.
fn decode(img: image::RgbImage, size: Size) -> Decoded {
    use image::imageops::{resize, FilterType};
    let px = size.px();
    let long = img.width().max(img.height()).max(1);
    let side = |n: u32| (n as u64 * px as u64 / long as u64).max(1) as u32;
    let art = resize(&img, side(img.width()), side(img.height()), FilterType::Triangle);
    let palette = Palette::of(&resize(&art, 32, 32, FilterType::Triangle));
    let (w, h) = art.dimensions();
    let (x0, y0) = ((px - w) / 2, (px - h) / 2);
    let radius = size.radius().min(w.min(h) as f32 / 2.0);
    // Give Mesa native four-byte texels. Expand the opaque RGB cover on
    // the decoder thread instead of repacking it during the first upload.
    let mut pixels = SharedPixelBuffer::<Rgba8Pixel>::new(px, px);
    let out = pixels.make_mut_slice();
    for (x, y, p) in art.enumerate_pixels() {
        let a = corner(x, w, y, h, radius);
        let c = |v: u8| (v as f32 * a + 0.5) as u8;
        out[((y0 + y) * px + x0 + x) as usize] = Rgba8Pixel::new(c(p[0]), c(p[1]), c(p[2]), c(255));
    }
    Decoded { pixels, palette }
}

/// How much of the pixel at `x`, `y` a `w` × `h` picture with round corners
/// covers.
fn corner(x: u32, w: u32, y: u32, h: u32, radius: f32) -> f32 {
    let past = |v: u32, n: u32| {
        let v = v as f32 + 0.5;
        (radius - v).max(v - (n as f32 - radius)).max(0.0)
    };
    let (dx, dy) = (past(x, w), past(y, h));
    if dx == 0.0 || dy == 0.0 {
        return 1.0;
    }
    (radius - dx.hypot(dy) + 0.5).clamp(0.0, 1.0)
}

/// A made-up cover for the demo: two colours from the name, a soft
/// circle and a band, so screenshots look like music.
pub fn demo(url: &str, size: Size) -> Decoded {
    let h = url.bytes().fold(2166136261u32, |h, b| (h ^ b as u32).wrapping_mul(16777619));
    let hue = |x: u32| -> [f32; 3] {
        let t = (x % 360) as f32 / 60.0;
        let f = |n: f32| {
            let k = (n + t) % 6.0;
            1.0 - k.min(4.0 - k).clamp(0.0, 1.0)
        };
        [f(5.0), f(3.0), f(1.0)]
    };
    let a = hue(h);
    let b = hue(h / 7 + 140);
    let n = 320u32;
    let (cx, cy, r) = (0.3 + (h % 40) as f32 / 100.0, 0.35 + (h / 40 % 30) as f32 / 100.0, 0.22 + (h / 1200 % 20) as f32 / 100.0);
    let band = (h / 50000 % 3) as f32 * 0.2 + 0.45;
    let img = image::RgbImage::from_fn(n, n, |x, y| {
        let (u, v) = (x as f32 / n as f32, y as f32 / n as f32);
        let t = (u * 0.4 + v * 0.6).clamp(0.0, 1.0);
        let mut c = [0.0f32; 3];
        for i in 0..3 {
            c[i] = a[i] * (1.0 - t) * 0.85 + b[i] * t * 0.55 + 0.06;
        }
        let d = ((u - cx).powi(2) + (v - cy).powi(2)).sqrt();
        let glow = (1.0 - (d / r)).clamp(0.0, 1.0).powf(0.8);
        let stripe = if (v - band).abs() < 0.035 { 0.18 } else { 0.0 };
        image::Rgb(c.map(|ch| ((ch + glow * 0.45 + stripe).clamp(0.0, 1.0) * 255.0) as u8))
    });
    decode(img, size)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn large_covers_are_evicted_by_bytes_before_the_count_limit() {
        let mut images = Images::default();
        let pixels = SharedPixelBuffer::new(640, 640);
        let count = PIXEL_BUDGET / bytes(Size::Art);
        for i in 0..=count {
            let d = Decoded { pixels: pixels.clone(), palette: Palette::default() };
            images.finished((i.to_string(), Size::Art), Ok(d));
        }
        assert_eq!(images.done.len(), count);
        assert!(images.get("0", Size::Art).is_none());
        assert_eq!(images.decoded_bytes, count * bytes(Size::Art));
        images.clear();
        assert_eq!(images.decoded_bytes, 0);
    }

    #[test]
    fn a_picture_is_whole_with_its_corners_cut() {
        let at = |d: &Decoded, x: usize, y: usize| d.pixels.as_slice()[y * d.pixels.width() as usize + x];
        // Red on the left, blue on the right, twice as wide as high.
        let img = image::RgbImage::from_fn(400, 200, |x, _| if x < 200 { image::Rgb([200, 0, 0]) } else { image::Rgb([0, 0, 200]) });
        let d = decode(img, Size::Tile);
        assert_eq!(at(&d, 165, 20).a, 0, "nothing above it");
        assert!(at(&d, 1, 165).r > 190 && at(&d, 328, 165).b > 190, "both its ends show");
        let grey = || image::RgbImage::from_pixel(64, 64, image::Rgb([200; 3]));
        let d = decode(grey(), Size::Art);
        assert_eq!((at(&d, 0, 0).a, at(&d, 20, 0).a, at(&d, 320, 320).a), (0, 255, 255));
        let d = decode(grey(), Size::Round);
        assert_eq!((at(&d, 40, 40).a, at(&d, 165, 2).a), (0, 255), "an artist is a circle");
    }

    #[test]
    fn sandbox_demo_covers_use_the_worker_queue() {
        let mut images = Images::default();
        for _ in 0..2 {
            assert!(images.want("demo:album", Size::Tile).is_none());
        }
        assert_eq!(images.start(), [("demo:album".into(), Size::Tile)]);
    }

    #[test]
    fn a_cover_that_failed_is_asked_for_again_later() {
        let mut images = Images::default();
        let url = "https://i/a";
        images.want(url, Size::Tile);
        let job = images.start().remove(0);
        images.finished(job, Err("offline".into()));
        images.want(url, Size::Tile);
        assert!(images.start().is_empty(), "not at once");
        images.failed.insert(url.into(), Instant::now().checked_sub(RETRY).unwrap());
        images.want(url, Size::Tile);
        assert_eq!(images.start().len(), 1);
    }

    #[test]
    fn covers_scrolled_past_before_their_turn_are_not_fetched() {
        let mut images = Images::default();
        for n in 0..8 {
            images.want(&format!("https://i/{n}"), Size::Tile);
        }
        // Four at a time, the latest asked first.
        let first: Vec<String> = images.start().into_iter().map(|(u, _)| u).collect();
        assert_eq!(first, ["https://i/7", "https://i/6", "https://i/5", "https://i/4"]);
        // The next draw shows only 2 and 9: 0, 1 and 3 are dropped.
        images.want("https://i/2", Size::Tile);
        images.want("https://i/9", Size::Tile);
        images.finished(("https://i/7".into(), Size::Tile), Err("gone".into()));
        let next: Vec<String> = images.start().into_iter().map(|(u, _)| u).collect();
        assert_eq!(next, ["https://i/9"], "one slot free, the newest wanted");
        images.finished(("https://i/6".into(), Size::Tile), Err("gone".into()));
        images.want("https://i/2", Size::Tile);
        assert_eq!(images.start(), [("https://i/2".to_string(), Size::Tile)]);
        assert!(images.start().is_empty(), "nothing else was kept waiting");
    }

    #[test]
    fn a_cover_a_power_cut_emptied_is_not_there() {
        let dir = std::env::temp_dir().join(format!("encore-covers-{}", std::process::id()));
        let cache = CacheStorage::new(&dir);
        let url = "https://i/a";
        cache.set(&cache_key(url), b"").unwrap();
        assert_eq!(cached_cover(url, &cache), None);
        cache.set(&cache_key(url), b"a picture").unwrap();
        assert_eq!(cached_cover(url, &cache).as_deref(), Some(&b"a picture"[..]));
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn a_cover_s_cache_key_is_a_valid_store_key() {
        let k = cache_key("https://i.scdn.co/image/ab67616d00001e02ff9ca10b55ce82ae553c8228");
        assert!(k.starts_with("cover-") && k.len() == 30);
        assert!(k.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-'));
    }
}
