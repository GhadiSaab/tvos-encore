//! A cover's colours, for what is behind it: two that glow and a deep one
//! under them. Taken from the cover, then set to where white words read on
//! any of them.

use slint::Color;

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Palette {
    /// The cover's main colour.
    pub a: Color,
    /// Its second colour, or a neighbour of the first.
    pub b: Color,
    /// The first, nearly black: the ground.
    pub base: Color,
}

/// Encore's own, where there's no cover: a deep green and blue.
impl Default for Palette {
    fn default() -> Self {
        Palette::from_hues((158.0, 0.62), (212.0, 0.55))
    }
}

/// Hues are counted in this many bins.
const BINS: usize = 18;
/// The most light a glowing colour gives (relative luminance): white words
/// on it keep a contrast of 5 to 1.
const LIGHT: f32 = 0.155;

impl Palette {
    /// The DJ's: Encore's own blue and violet.
    pub fn dj() -> Palette {
        Palette::from_hues((226.0, 0.82), (288.0, 0.72))
    }

    /// The colours of a cover (a small copy of it is enough).
    pub fn of(cover: &image::RgbImage) -> Palette {
        // Each bin: how much there is of it, its hue and its saturation,
        // both weighed.
        let mut bins = [(0.0f32, 0.0f32, 0.0f32); BINS];
        let mut light = 0.0;
        for p in cover.pixels() {
            let (h, s, v) = hsv(p.0);
            light += v;
            // Vivid pixels count; dark and grey ones say little.
            let weight = s * s * v;
            let bin = &mut bins[(h / 360.0 * BINS as f32) as usize % BINS];
            bin.0 += weight;
            bin.1 += weight * h;
            bin.2 += weight * s;
        }
        let pixels = (cover.width() * cover.height()).max(1) as f32;
        let colour = |bin: &(f32, f32, f32)| (bin.1 / bin.0, bin.2 / bin.0);
        let first = (0..BINS).max_by(|&i, &j| bins[i].0.total_cmp(&bins[j].0)).unwrap_or(0);
        // Black and white, or nearly: greys, a little warm, lighter for a
        // light cover.
        if bins[first].0 / pixels < 0.012 {
            let v = 0.24 + 0.14 * light / pixels;
            return Palette { a: colour_of(30.0, 0.10, v), b: colour_of(220.0, 0.12, v * 0.8), base: colour_of(30.0, 0.12, 0.07) };
        }
        let (h, s) = colour(&bins[first]);
        // Another colour of its own, if there's enough of it.
        let apart = |i: usize| (i + BINS - first) % BINS;
        let second = (0..BINS).filter(|&i| (2..=BINS - 2).contains(&apart(i))).max_by(|&i, &j| bins[i].0.total_cmp(&bins[j].0));
        let second = second.filter(|&i| bins[i].0 > 0.08 * bins[first].0).map(|i| colour(&bins[i]));
        Palette::from_hues((h, s), second.unwrap_or((h + 32.0, s * 0.9)))
    }

    fn from_hues(a: (f32, f32), b: (f32, f32)) -> Palette {
        let vivid = |s: f32| s.clamp(0.35, 0.86);
        Palette { a: colour_of(a.0, vivid(a.1), 0.74), b: colour_of(b.0, vivid(b.1), 0.56), base: colour_of(a.0, vivid(a.1), 0.13) }
    }
}

fn hsv(p: [u8; 3]) -> (f32, f32, f32) {
    let [r, g, b] = p.map(|c| c as f32 / 255.0);
    let (max, min) = (r.max(g).max(b), r.min(g).min(b));
    let d = max - min;
    if d <= 0.0 {
        return (0.0, 0.0, max);
    }
    let h = if max == r {
        (g - b) / d
    } else if max == g {
        (b - r) / d + 2.0
    } else {
        (r - g) / d + 4.0
    };
    ((h * 60.0).rem_euclid(360.0), d / max, max)
}

/// That colour, made darker until it's under `LIGHT`.
fn colour_of(h: f32, s: f32, v: f32) -> Color {
    let channel = |n: f32| {
        let k = (n + h.rem_euclid(360.0) / 60.0) % 6.0;
        v * (1.0 - s * k.min(4.0 - k).clamp(0.0, 1.0))
    };
    let rgb = [channel(5.0), channel(3.0), channel(1.0)];
    let y = luminance(rgb);
    let dim = if y > LIGHT { (LIGHT / y).powf(1.0 / 2.2) } else { 1.0 };
    let [r, g, b] = rgb.map(|c| (c * dim * 255.0).round() as u8);
    Color::from_rgb_u8(r, g, b)
}

fn luminance(rgb: [f32; 3]) -> f32 {
    let [r, g, b] = rgb.map(|c| c.powf(2.2));
    0.2126 * r + 0.7152 * g + 0.0722 * b
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::{Rgb, RgbImage};

    fn hue(c: Color) -> f32 {
        hsv([c.red(), c.green(), c.blue()]).0
    }

    #[test]
    fn a_cover_s_two_main_colours_are_found() {
        // Mostly grey, some red, less blue.
        let cover = RgbImage::from_fn(32, 32, |x, y| match (x, y) {
            (0..=11, _) => Rgb([200, 20, 30]),
            (12..=15, _) => Rgb([20, 60, 220]),
            _ => Rgb([120, 120, 120]),
        });
        let p = Palette::of(&cover);
        assert!(!(20.0..=340.0).contains(&hue(p.a)), "red: {:?}", p.a);
        assert!((210.0..=240.0).contains(&hue(p.b)), "blue: {:?}", p.b);
        assert!(!(25.0..=335.0).contains(&hue(p.base)), "the ground is the first, dark: {:?}", p.base);
    }

    #[test]
    fn white_words_read_on_any_cover_s_colours() {
        for h in 0..36 {
            let c = colour_of(h as f32 * 10.0, 1.0, 1.0);
            let bright = RgbImage::from_pixel(32, 32, Rgb([c.red(), c.green(), c.blue()]));
            for cover in [bright, RgbImage::from_pixel(32, 32, Rgb([255; 3])), RgbImage::from_pixel(32, 32, Rgb([250, 240, 20]))] {
                let p = Palette::of(&cover);
                for c in [p.a, p.b, p.base] {
                    let y = luminance([c.red(), c.green(), c.blue()].map(|v| v as f32 / 255.0));
                    assert!(1.05 / (y + 0.05) >= 4.5, "{c:?}");
                }
            }
        }
    }

    #[test]
    fn a_black_and_white_cover_stays_grey() {
        let p = Palette::of(&RgbImage::from_fn(32, 32, |x, _| if x % 2 == 0 { Rgb([240; 3]) } else { Rgb([10; 3]) }));
        assert!(hsv([p.a.red(), p.a.green(), p.a.blue()]).1 < 0.15, "{:?}", p.a);
    }
}
