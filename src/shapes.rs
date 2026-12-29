//! The pictures Encore draws itself, once, at the start: the vinyl, the
//! paper on it, soft shadows and the DJ.
//! Made here, they cost the GPU one textured rectangle each; the same in
//! gradients, clips and blurs would cost it many passes a frame.

use slint::{Image, Rgba8Pixel, SharedPixelBuffer};

/// `side` × `side`, each pixel from `f(x, y)` with both from -1 to 1:
/// its light (0 to 1) for each channel, and how opaque it is.
fn paint(side: u32, f: impl Fn(f32, f32) -> ([f32; 3], f32)) -> Image {
    let mut px = SharedPixelBuffer::<Rgba8Pixel>::new(side, side);
    let at = |v: u32| (v as f32 + 0.5) / side as f32 * 2.0 - 1.0;
    for (i, p) in px.make_mut_slice().iter_mut().enumerate() {
        let (c, a) = f(at(i as u32 % side), at(i as u32 / side));
        let a = a.clamp(0.0, 1.0);
        let c = c.map(|v| (v.clamp(0.0, 1.0) * a * 255.0 + 0.5) as u8);
        *p = Rgba8Pixel::new(c[0], c[1], c[2], (a * 255.0 + 0.5) as u8);
    }
    Image::from_rgba8_premultiplied(px)
}

/// 0 to 1, smoothly, as `x` goes from `from` to `to`.
fn smooth(from: f32, to: f32, x: f32) -> f32 {
    let t = ((x - from) / (to - from)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

const VINYL: u32 = 640;

/// A record: near black, fine grooves with a few wider ones between the
/// songs, light across it twice, in its own soft shadow. The disc is the
/// picture's middle, 1 part in 1.12.
pub fn vinyl() -> Image {
    let edge = 2.0 / VINYL as f32;
    paint(VINYL, |x, y| {
        let (x, y) = (x * 1.12, y * 1.12);
        let r = x.hypot(y);
        if r > 1.0 {
            return ([0.0; 3], 0.55 * smooth(1.12, 0.97, r));
        }
        let turn = y.atan2(x);
        let groove = 0.5 + 0.5 * (r * 210.0).sin();
        let song = [0.52, 0.66, 0.79].iter().map(|s| 1.0 - smooth(0.0, 0.006, (r - s).abs())).fold(0.0, f32::max);
        // Two opposite beams, one wider.
        let beam = |at: f32, wide: f32| {
            let d = (turn - at).sin().abs().asin();
            (-(d / wide).powi(2)).exp()
        };
        let shine = 0.17 * beam(0.75, 0.24) + 0.09 * beam(2.2, 0.16);
        let rim = smooth(0.975, 0.99, r);
        let v = 0.055 + 0.035 * groove + shine * (0.6 + 0.4 * groove) - 0.04 * song + 0.10 * rim;
        ([v, v, v * 1.06], 0.45 * smooth(1.0, 1.0 - 2.0 * edge, r) + 0.55)
    })
}

/// What is printed on a label, over its colour: a darker half, a ring and
/// the hole. It's what is seen turning.
pub fn label() -> Image {
    paint(256, |x, y| {
        let r = x.hypot(y);
        if r < 0.13 {
            return ([0.04; 3], smooth(0.13, 0.115, r));
        }
        let half = smooth(-0.012, 0.012, y - 0.25 * x);
        let ring = 1.0 - smooth(0.0, 0.015, (r - 0.80).abs());
        // Three lines of small print.
        let line = |at: f32, long: f32| (1.0 - smooth(0.022, 0.034, (y - at).abs())) * (1.0 - smooth(long - 0.02, long, x.abs()));
        let print = line(-0.55, 0.32).max(line(-0.42, 0.22)).max(line(0.52, 0.27));
        let white = (0.75 * ring).max(0.8 * print);
        let alpha = white.max(0.34 * half) * smooth(1.0, 0.985, r);
        let v = if white > 0.34 * half { 1.0 } else { 0.0 };
        ([v; 3], alpha)
    })
}

/// How far past the picture its shadow goes, each side, as a part of it.
pub const SHADOW_SPREAD: f32 = 0.2;

/// A soft shadow for a square picture (or a circle).
pub fn shadow(round: bool) -> Image {
    let edge = 1.0 / (1.0 + 2.0 * SHADOW_SPREAD);
    paint(192, |x, y| {
        let far = |v: f32| smooth(1.0, edge * 0.80, v.abs());
        let a = if round { far(x.hypot(y)) } else { far(x) * far(y) };
        ([0.0; 3], 0.62 * a)
    })
}

/// One of the DJ's three lights: a rounded, uneven shape going from `near`
/// to `far` and out.
pub fn dj_light(n: usize) -> Image {
    let (near, far, bumps, at) = [
        ([0.12, 0.94, 0.65], [0.05, 0.42, 1.0], 3.0, (-0.22, -0.20)),
        ([1.0, 0.33, 0.66], [0.42, 0.17, 1.0], 2.0, (0.24, -0.10)),
        ([1.0, 0.84, 0.42], [1.0, 0.36, 0.23], 3.0, (0.02, 0.26)),
    ][n % 3];
    paint(320, |x, y| {
        let turn = y.atan2(x);
        let edge = 0.88 + 0.09 * (turn * bumps + n as f32).sin();
        let r = x.hypot(y) / edge;
        let t = smooth(0.0, 0.95, (x - at.0).hypot(y - at.1));
        let c = [0, 1, 2].map(|i| near[i] * (1.0 - t) + far[i] * t);
        (c, 0.94 * smooth(1.0, 0.42, r))
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn alpha(i: &Image, x: f32, y: f32) -> u8 {
        let px = i.to_rgba8_premultiplied().unwrap();
        let at = |v: f32, n: u32| ((v + 1.0) / 2.0 * (n - 1) as f32) as usize;
        px.as_slice()[at(y, px.height()) * px.width() as usize + at(x, px.width())].a
    }

    #[test]
    fn a_record_is_a_disc_and_light_ends_before_its_edge() {
        assert_eq!((alpha(&vinyl(), 0.7, 0.0), alpha(&vinyl(), 0.95, 0.95)), (255, 0));
        for i in [shadow(false), shadow(true), dj_light(0), dj_light(1), dj_light(2)] {
            assert_eq!((alpha(&i, -1.0, 0.0), alpha(&i, 0.0, 1.0)), (0, 0), "a hard edge would show");
            assert!(alpha(&i, 0.0, 0.0) > 100);
        }
    }
}
