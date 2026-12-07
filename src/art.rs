//! Cover art: fetched and decoded off the UI thread, made at the size it
//! is shown (the renderer scales by picking pixels), and the blurred
//! backdrop behind the now-playing screen, made small, blurred and scaled
//! up smoothly.

use image::imageops::{self, FilterType};
use image::{Rgb, RgbImage};
use slint::{Rgb8Pixel, SharedPixelBuffer};

pub const COVER: u32 = 600;
pub const THUMB: u32 = 220;
/// Home's cards (16:9).
pub const CARD: (u32, u32) = (640, 360);

/// The picture at `url`. `demo:<n>` is made up (headless runs never use
/// the network).
pub fn load(url: &str) -> Result<RgbImage, String> {
    if let Some(n) = url.strip_prefix("demo:") {
        return Ok(demo(n.parse().unwrap_or(0)));
    }
    let bytes = tvos_http::Client::default().get(url, &Vec::new(), 8 << 20).map_err(|e| e.to_string())?;
    Ok(image::load_from_memory(&bytes).map_err(|e| e.to_string())?.to_rgb8())
}

/// A made-up cover: two colours, a disc.
pub fn demo(n: u32) -> RgbImage {
    const PALETTE: [[u8; 3]; 6] = [[217, 72, 15], [46, 94, 170], [120, 60, 160], [30, 140, 110], [200, 160, 40], [180, 40, 80]];
    let a = PALETTE[n as usize % PALETTE.len()];
    let b = PALETTE[(n as usize + 2) % PALETTE.len()];
    RgbImage::from_fn(640, 640, |x, y| {
        let t = (x + y) as f32 / 1280.0;
        let (dx, dy) = (x as f32 - 400.0, y as f32 - 260.0);
        let disc = (dx * dx + dy * dy).sqrt() < 150.0;
        let mix = |i: usize| (a[i] as f32 * (1.0 - t) + b[i] as f32 * t) as u8;
        if disc {
            Rgb([245, 240, 230])
        } else {
            Rgb([mix(0), mix(1), mix(2)])
        }
    })
}

/// Square, `side` pixels.
pub fn square(img: &RgbImage, side: u32) -> RgbImage {
    let s = img.width().min(img.height());
    let crop = imageops::crop_imm(img, (img.width() - s) / 2, (img.height() - s) / 2, s, s).to_image();
    imageops::resize(&crop, side, side, FilterType::Triangle)
}

fn blur_small(img: &RgbImage, w: u32, h: u32, dim: f32) -> RgbImage {
    // Centre crop to w:h, shrink to a few dozen pixels, blur, darken.
    let (iw, ih) = (img.width() as f32, img.height() as f32);
    let (cw, ch) = if iw / ih > w as f32 / h as f32 { (ih * w as f32 / h as f32, ih) } else { (iw, iw * h as f32 / w as f32) };
    let crop = imageops::crop_imm(img, ((iw - cw) / 2.0) as u32, ((ih - ch) / 2.0) as u32, cw as u32, ch as u32).to_image();
    let small = imageops::resize(&crop, (w / 40).max(4), (h / 40).max(4), FilterType::Triangle);
    let mut b = imageops::blur(&small, 1.5);
    for p in b.pixels_mut() {
        for c in p.0.iter_mut() {
            *c = (*c as f32 * dim) as u8;
        }
    }
    b
}

/// The backdrop: `w` x `h`, blurred and dimmed.
pub fn backdrop(img: &RgbImage, w: u32, h: u32) -> RgbImage {
    imageops::resize(&blur_small(img, w, h, 0.55), w, h, FilterType::Triangle)
}

/// Home's card: the cover on its own blurred colours, 16:9.
pub fn card(img: &RgbImage) -> RgbImage {
    let (w, h) = CARD;
    let mut out = imageops::resize(&blur_small(img, w, h, 0.8), w, h, FilterType::Triangle);
    let side = h * 3 / 4;
    imageops::overlay(&mut out, &square(img, side), ((w - side) / 2) as i64, ((h - side) / 2) as i64);
    out
}

pub type Pixels = SharedPixelBuffer<Rgb8Pixel>;

pub fn buffer(img: &RgbImage) -> Pixels {
    SharedPixelBuffer::clone_from_slice(img.as_raw(), img.width(), img.height())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sizes() {
        let d = demo(1);
        assert_eq!(square(&d, COVER).dimensions(), (COVER, COVER));
        assert_eq!(backdrop(&d, 1920, 1080).dimensions(), (1920, 1080));
        assert_eq!(card(&d).dimensions(), CARD);
        // Dimmed: never brighter than the cover's brightest.
        assert!(backdrop(&d, 192, 108).pixels().all(|p| p.0.iter().all(|c| *c <= 200)));
    }
}
