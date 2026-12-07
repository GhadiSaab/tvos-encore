//! Pictures: covers fetched off the UI thread, a few at a time, decoded
//! at the size they're drawn (the renderer scales by picking pixels, so a
//! picture made at its size looks best and costs least), and kept in a
//! small cache. A cover drawn big also gets its blurred, dimmed copy for
//! the page behind it, and its colour.
//!
//! `demo:` URLs are drawn here instead, for the headless screenshots.

use slint::{Rgb8Pixel, SharedPixelBuffer};
use std::collections::{HashMap, HashSet, VecDeque};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Size {
    /// In a list: 56 px.
    Thumb,
    /// A tile: 300 px, 330 px focused.
    Tile,
    /// A page's or the player's cover, with its backdrop.
    Art,
}

impl Size {
    fn px(self) -> u32 {
        match self {
            Size::Thumb => 64,
            Size::Tile => 330,
            Size::Art => 640,
        }
    }
}

/// What a fetch makes, off the UI thread (`slint::Image` isn't `Send`).
pub struct Decoded {
    pixels: SharedPixelBuffer<Rgb8Pixel>,
    backdrop: Option<SharedPixelBuffer<Rgb8Pixel>>,
    tint: [u8; 3],
}

#[derive(Clone)]
pub struct Picture {
    pub image: slint::Image,
    pub backdrop: Option<slint::Image>,
    pub tint: slint::Color,
}

type Key = (String, Size);

/// At most this many fetches at once.
const RUNNING: usize = 4;
/// Pictures kept: about 50 MB of tiles at worst.
const KEEP: usize = 150;

#[derive(Default)]
pub struct Images {
    done: HashMap<Key, Picture>,
    order: VecDeque<Key>,
    waiting: VecDeque<Key>,
    asked: HashSet<Key>,
    failed: HashSet<String>,
    running: usize,
}

impl Images {
    pub fn get(&self, url: &str, size: Size) -> Option<&Picture> {
        self.done.get(&(url.to_string(), size))
    }

    /// The picture if there is one; asked for if not. `demo:` pictures
    /// are drawn at once.
    pub fn want(&mut self, url: &str, size: Size) -> Option<Picture> {
        if url.is_empty() || self.failed.contains(url) {
            return None;
        }
        let key = (url.to_string(), size);
        if let Some(p) = self.done.get(&key) {
            return Some(p.clone());
        }
        if url.starts_with("demo:") {
            self.finished(key.clone(), Ok(demo(url, size)));
            return self.done.get(&key).cloned();
        }
        if self.asked.insert(key.clone()) {
            self.waiting.push_back(key);
        }
        None
    }

    /// The fetches to start now.
    pub fn start(&mut self) -> Vec<(String, Size)> {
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
                let picture = Picture {
                    image: slint::Image::from_rgb8(d.pixels),
                    backdrop: d.backdrop.map(slint::Image::from_rgb8),
                    tint: slint::Color::from_rgb_u8(d.tint[0], d.tint[1], d.tint[2]),
                };
                self.order.push_back(key.clone());
                self.done.insert(key, picture);
                while self.done.len() > KEEP {
                    let Some(old) = self.order.pop_front() else { break };
                    self.done.remove(&old);
                }
            }
            Err(err) => {
                log::warn!("encore: a picture: {err}");
                self.failed.insert(key.0);
            }
        }
    }

    pub fn clear(&mut self) {
        *self = Images::default();
    }
}

/// Fetch and decode, on a worker thread.
pub fn fetch(url: &str, size: Size) -> Result<Decoded, String> {
    let bytes = tvos_http::Client::default().get(url, &Vec::new(), 8 << 20).map_err(|e| e.to_string())?;
    let img = image::load_from_memory(&bytes).map_err(|e| e.to_string())?.to_rgb8();
    Ok(decode(img, size))
}

fn decode(img: image::RgbImage, size: Size) -> Decoded {
    use image::imageops::{resize, FilterType};
    let px = size.px();
    let square = image::DynamicImage::ImageRgb8(img).resize_to_fill(px, px, FilterType::Triangle).to_rgb8();
    // Its colour: a 1-pixel average, kept from being too dark or bright.
    let small = resize(&square, 12, 12, FilterType::Triangle);
    let avg = resize(&small, 1, 1, FilterType::Triangle).get_pixel(0, 0).0;
    let tint = avg.map(|c| (c as f32 * 0.55 + 12.0) as u8);
    let backdrop = (size == Size::Art).then(|| {
        // Blurred: down to 12 × 12, back up smoothly; dimmed.
        let mut b = resize(&small, 640, 360, FilterType::Triangle);
        for p in b.pixels_mut() {
            p.0 = p.0.map(|c| (c as f32 * 0.62) as u8);
        }
        SharedPixelBuffer::clone_from_slice(b.as_raw(), b.width(), b.height())
    });
    Decoded { pixels: SharedPixelBuffer::clone_from_slice(square.as_raw(), px, px), backdrop, tint }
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
