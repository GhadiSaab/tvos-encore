//! Made-up states for headless screenshots and tests
//! (`tvos-encore --headless --script "playing-demo shot:x.png"`): the
//! steps the SDK hands over (`App::on_script_step`). No Soloist, no
//! network: what Soloist would say goes through the same code as its
//! WebSocket's messages (`soloist:<file.json>` feeds one from a file).

use crate::Encore;
use slint::{Rgb8Pixel, SharedPixelBuffer};
use std::net::SocketAddr;
use tvos_encore::manager::Status;
use tvos_encore::soloist::Event;
use tvos_encore::ws::News;

/// What a connected Soloist says first, playing.
const PLAYING: &str = r#"{
  "type": "playback_state", "status": "playing",
  "item": {"uri": "spotify:track:demo1", "entity_type": "track", "decorations": {
    "identity": {"name": "Night Drive"},
    "visual_identity": {"cover": [{"url": "demo:cover", "size": "large"}]},
    "creators": [{"uri": "spotify:artist:a", "entity_type": "artist", "decorations": {"identity": {"name": "The Lanterns"}}}],
    "parent": {"entity": {"uri": "spotify:album:x", "entity_type": "album", "decorations": {"identity": {"name": "City Lights"}}}},
    "playback": {"duration_ms": 215000, "content_ratings": ["explicit"]}}},
  "context": {"uri": "spotify:playlist:p", "entity_type": "playlist", "decorations": {"identity": {"name": "Evening"}}},
  "position": {"position_ms": 83000, "timestamp_ms": 0, "speed": 1.0},
  "volume": 60, "is_active": true,
  "options": {"shuffle": true, "repeat": "off", "playback_speed": 1.0, "modes": {}},
  "available_actions": {}
}"#;

const QUEUE: &str = r#"{"type": "queue_changed", "previous": [], "upcoming": [
  {"uid": "1", "source": "context", "item": {"uri": "spotify:track:2", "entity_type": "track", "decorations": {"identity": {"name": "Morning Light"}, "creators": [{"decorations": {"identity": {"name": "Ana Lima"}}}]}}},
  {"uid": "2", "source": "queue", "item": {"uri": "spotify:track:3", "entity_type": "track", "decorations": {"identity": {"name": "Paper Boats"}, "creators": [{"decorations": {"identity": {"name": "Leo & the Tide"}}}]}}},
  {"uid": "3", "source": "context", "item": {"uri": "spotify:track:4", "entity_type": "track", "decorations": {"identity": {"name": "Slow Rivers"}, "creators": [{"decorations": {"identity": {"name": "Mira"}}}]}}}
]}"#;

fn running(days_left: Option<i64>) -> Status {
    Status::Running { ws: SocketAddr::from(([127, 0, 0, 1], 1)), version: "2.0.0.8".into(), days_left }
}

fn feed(e: &mut Encore, json: &str) {
    match Event::parse(json) {
        Ok(ev) => e.news(News::Event(ev)),
        Err(err) => {
            log::error!("encore demo: {err}");
            std::process::exit(1);
        }
    }
}

/// A made-up cover: a warm gradient.
fn cover() -> slint::Image {
    let mut buf = SharedPixelBuffer::<Rgb8Pixel>::new(600, 600);
    let w = buf.width() as usize;
    for (i, p) in buf.make_mut_slice().iter_mut().enumerate() {
        let (x, y) = ((i % w) as f32 / 600.0, (i / w) as f32 / 600.0);
        *p = Rgb8Pixel { r: (217.0 - 120.0 * y) as u8, g: (72.0 + 60.0 * x) as u8, b: (15.0 + 140.0 * (x * y)) as u8 };
    }
    slint::Image::from_rgb8(buf)
}

/// Run one of the demo steps; whether `step` is one.
pub fn step(e: &mut Encore, step: &str) -> bool {
    match step {
        "need-key-demo" => e.status(Status::NeedKey),
        "downloading-demo" => e.status(Status::Downloading { bytes: 6_300_000 }),
        "starting-demo" => e.status(Status::Starting),
        "failed-demo" => e.status(Status::Failed("Spotify's player couldn't be downloaded. Check the TV's connection to the internet.".into())),
        "bad-key-demo" => e.status(Status::BadKey),
        // Soloist up, nobody has picked the TV yet.
        "waiting-demo" => {
            e.status(running(Some(80)));
            feed(e, r#"{"type": "auth_state", "logged_in": false, "is_active": false, "device_name": "Living room"}"#);
        }
        // A phone picked it: a track plays, with what comes next.
        "playing-demo" | "expiring-demo" => {
            e.status(running(Some(if step == "expiring-demo" { 9 } else { 80 })));
            feed(e, r#"{"type": "auth_state", "logged_in": true, "is_active": true, "device_name": "Living room"}"#);
            feed(e, PLAYING);
            feed(e, QUEUE);
            let cover = cover();
            e.cover = Some(cover.clone());
            e.images.insert("demo:cover".into(), cover);
            e.draw();
        }
        _ => {
            if let Some(link) = step.strip_prefix("link:") {
                let Some(id) = e.link_input else {
                    log::error!("encore demo: link: before opening the link keyboard");
                    std::process::exit(1);
                };
                e.text(id, Some(link.to_string()));
                return true;
            }
            let Some(file) = step.strip_prefix("soloist:") else { return false };
            match std::fs::read_to_string(file) {
                Ok(json) => feed(e, &json),
                Err(err) => {
                    log::error!("{file}: {err}");
                    std::process::exit(1);
                }
            }
        }
    }
    true
}
