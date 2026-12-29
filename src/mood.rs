//! The light behind every screen: two of the cover's colours glowing over
//! a deep one, drifting slowly, going from one cover's to the next's.
//!
//! It's painted here, small, and the GPU stretches it over the screen in
//! one go. The same as two big see-through pictures took a third of a
//! frame's time on a Raspberry Pi 5.

use crate::palette::Palette;
use slint::{Color, Image, Rgb8Pixel, SharedPixelBuffer};

/// Between two pictures while it moves.
pub const TICK: std::time::Duration = std::time::Duration::from_millis(33);
/// Its size while it moves: there's nothing in it finer than this.
const SMALL: (u32, u32) = (160, 90);
/// Its size when it stands still, without the GPU: that renderer stretches
/// by repeating pixels.
const STILL: (u32, u32) = (640, 360);
/// How bright the lights stay behind lists of words.
const DIM: f32 = 0.45;

/// The lights' colours, the ground's, and how bright the lights are.
type Colours = [f32; 10];

pub struct Mood {
    now: Colours,
    to: Colours,
    /// Seconds it has drifted for.
    phase: f32,
    /// `now` was painted, standing still.
    painted: bool,
}

impl Default for Mood {
    fn default() -> Self {
        let to = colours(Palette::default(), false);
        Mood { now: to, to, phase: 0.0, painted: false }
    }
}

fn colours(p: Palette, dim: bool) -> Colours {
    let c = |c: Color| [c.red() as f32, c.green() as f32, c.blue() as f32];
    let ([a, b, d], [e, f, g], [h, i, j]) = (c(p.a), c(p.b), c(p.base));
    [a, b, d, e, f, g, h, i, j, if dim { DIM } else { 1.0 }]
}

impl Mood {
    /// Go to `palette`'s colours (or stay with the ones there are).
    pub fn set(&mut self, palette: Option<Palette>, dim: bool) {
        if let Some(p) = palette {
            self.to = colours(p, dim);
        }
        self.to[9] = if dim { DIM } else { 1.0 };
    }

    /// The next picture, a `TICK` later.
    pub fn tick(&mut self) -> Image {
        self.phase += TICK.as_secs_f32();
        for (now, to) in self.now.iter_mut().zip(self.to) {
            // Nearly there after a second.
            *now += (to - *now) * 0.13;
        }
        self.painted = false;
        self.paint(SMALL)
    }

    /// Standing still: the picture, if it changed.
    pub fn still(&mut self) -> Option<Image> {
        if self.painted && self.now == self.to {
            return None;
        }
        (self.now, self.painted) = (self.to, true);
        Some(self.paint(STILL))
    }

    fn paint(&self, (w, h): (u32, u32)) -> Image {
        let swing = |speed: f32| 1.0 - (self.phase * speed).cos();
        let (s, t) = (swing(0.17), swing(0.13));
        // Where the lights are and how far they reach, on a 1920 × 1080
        // screen: one from the upper left, one from the lower right.
        let lights = [(250.0 + 310.0 * s, 150.0 + 130.0 * s, 950.0f32), (1720.0 - 350.0 * t, 1180.0 - 120.0 * t, 1000.0f32)];
        let c = &self.now;
        let step = 1920.0 / w as f32;
        let mut px = SharedPixelBuffer::<Rgb8Pixel>::new(w, h);
        for (i, p) in px.make_mut_slice().iter_mut().enumerate() {
            let (i, x) = (i as u32, i as u32 % w);
            let (x, y) = ((x as f32 + 0.5) * step, ((i / w) as f32 + 0.5) * step);
            let mut rgb = [c[6], c[7], c[8]];
            for (n, (cx, cy, reach)) in lights.into_iter().enumerate() {
                let near = 1.0 - ((x - cx).powi(2) + (y - cy).powi(2)) / (reach * reach);
                if near > 0.0 {
                    let strength = near * near.sqrt() * c[9];
                    for (v, light) in rgb.iter_mut().zip(&c[3 * n..]) {
                        *v += (light - *v) * strength;
                    }
                }
            }
            // A little noise, always the same: no steps in the dark parts.
            let noise = (i.wrapping_mul(0x9E37_79B1) >> 24) as f32 / 256.0;
            let [r, g, b] = rgb.map(|v| (v + noise) as u8);
            *p = Rgb8Pixel::new(r, g, b);
        }
        Image::from_rgb8(px)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn it_goes_to_the_cover_s_colours_and_stands_still_once_there() {
        let corner = |i: &Image| i.to_rgb8().unwrap().as_slice()[0];
        let mut m = Mood::default();
        assert!(m.still().is_some() && m.still().is_none(), "painted once");
        m.set(Some(Palette::dj()), false);
        let first = corner(&m.tick());
        let mut last = first;
        for _ in 0..60 {
            last = corner(&m.tick());
        }
        assert!(last.b > first.b + 40, "blue comes, not at once: {first:?} {last:?}");
        // No cover yet: the colours stay, the lights go down for a list.
        m.set(None, true);
        let dim = corner(&m.still().unwrap());
        assert!(dim.b < last.b && dim.b > dim.g, "{dim:?}");
    }
}
