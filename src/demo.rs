//! Headless steps (docs/apps/testing.md in TV OS) for made-up states:
//! never Spotify, never a real Soloist.
//!
//! | Step | |
//! |---|---|
//! | `fake:<port>` | Talk to a fake Soloist on 127.0.0.1:`port` (tests/render.rs). |
//! | `setup-demo` | The setup screen, with a made-up address and a download under way. |
//! | `key-demo` | A key was pasted. |
//! | `refused` | Soloist refused the key. |
//! | `expiring` | The build kept is about to expire. |
//! | `ambient` | Idle long enough for ambient mode. |

use crate::{daemon, Encore, Phase, Tone};

pub fn step(s: &mut Encore, step: &str) -> bool {
    if let Some(port) = step.strip_prefix("fake:") {
        let Ok(port) = port.parse::<u16>() else { return false };
        s.link_headless(([127, 0, 0, 1], port).into());
        return true;
    }
    match step {
        "setup-demo" => {
            s.phase = Phase::Setup;
            s.show_setup_url("http://192.168.1.20:8080/0123456789abcdef".into());
            s.download = Some(0.42);
        }
        "key-demo" => {
            s.key_given("demo-key-0123456789".into());
            s.download = None;
        }
        "refused" => {
            s.soloist_ended(daemon::Exit::KeyRefused);
            s.show_setup_url("http://192.168.1.20:8080/0123456789abcdef".into());
        }
        "expiring" => s.say("Spotify's player stops working in 6 days: connect the TV to the internet to update it", Tone::Warning),
        "ambient" => s.go_ambient(),
        _ => return false,
    }
    true
}
