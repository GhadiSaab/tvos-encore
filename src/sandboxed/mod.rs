//! Encore as a sandboxed app: the system's APIs in `$MATTE_API_DIR`.
//!
//! Matte renamed them after 0.3.1, `org.matte.*` to `dev.mattetv.*`, and
//! answers only to the one set or the other. matte-sdk has the names built
//! in, so Encore carries it twice, before and after ([`org`],
//! [`mattetv`]), asks the box which it speaks, and has the rest behind
//! [`System`]. `platform.rs` and `system.rs` are written once and compiled
//! with each. When no box runs a Matte that old any more: delete `org.rs`
//! and its SDK in Cargo.toml.

mod mattetv;
mod org;

use crate::host::Event;
use matte_app::{Channel, TextRequest, Tone};
use std::io::{BufRead, BufReader, Write};
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::time::Duration;

/// A call that failed, in the system's words.
pub type Answer = Result<(), String>;

/// What Encore asks of the system, whichever names it goes by.
pub trait System {
    /// Set what hears the system. `Text` carries no request's id: there is
    /// one at a time, the caller's to name. The audio stream's news comes
    /// too, on the UI thread like the rest.
    fn on_event(&self, f: Box<dyn Fn(Heard)>);
    fn request_quit(&self) -> Answer;
    fn notify(&self, text: &str, tone: Tone, keep: bool) -> Answer;
    fn publish(&self, channel: &Channel) -> Answer;
    fn unpublish(&self, id: &str) -> Answer;
    fn request_text(&self, request: &TextRequest) -> Answer;
    fn audio_start(&self, rate: u32, channels: u16) -> Answer;
    fn audio_pause(&self) -> Answer;
    fn audio_resume(&self) -> Answer;
    fn audio_stop(&self) -> Answer;
}

/// What the system says.
pub enum Heard {
    Event(Event),
    /// The keyboard's answer (`None`: cancelled).
    Text(Option<String>),
}

/// The names a box's APIs go by.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Names {
    /// `org.matte.*`
    Org,
    /// `dev.mattetv.*`
    Mattetv,
}

/// Connect to the system and draw on it (Slint's platform), before any
/// Slint component is made.
pub fn connect() -> Result<Box<dyn System>, String> {
    let dir = std::env::var_os("MATTE_API_DIR").map_or_else(|| PathBuf::from("/run/matte"), PathBuf::from);
    let names = names(&dir).map_err(|e| format!("which APIs it has: {e}"))?;
    log::info!("encore: the system's APIs are {}", if names == Names::Org { "org.matte" } else { "dev.mattetv" });
    match names {
        Names::Org => org::connect(),
        Names::Mattetv => mattetv::connect(),
    }
}

/// Ask the `lifecycle` API, which every app has, what it is called: every
/// Varlink service answers `GetInfo`, whatever its own names.
fn names(dir: &Path) -> std::io::Result<Names> {
    let mut s = UnixStream::connect(dir.join("lifecycle.sock"))?;
    s.set_read_timeout(Some(Duration::from_secs(5)))?;
    s.write_all(b"{\"method\":\"org.varlink.service.GetInfo\",\"parameters\":{}}\0")?;
    let mut reply = Vec::new();
    BufReader::new(s).read_until(0, &mut reply)?;
    reply.pop();
    let reply: serde_json::Value = serde_json::from_slice(&reply)?;
    let interfaces = reply["parameters"]["interfaces"].as_array().ok_or_else(|| std::io::Error::other(format!("not an answer: {reply}")))?;
    // A name of neither kind is a Matte still to come: its latest is the
    // best guess, and the log says what it answers.
    let old = interfaces.iter().filter_map(|i| i.as_str()).any(|i| i.starts_with("org.matte."));
    Ok(if old { Names::Org } else { Names::Mattetv })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::net::UnixListener;

    /// A box whose `lifecycle` API answers `reply` to one question.
    fn asked(test: &str, reply: &'static str) -> std::io::Result<Names> {
        let dir = std::env::temp_dir().join(format!("encore-names-{test}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let l = UnixListener::bind(dir.join("lifecycle.sock")).unwrap();
        let server = std::thread::spawn(move || {
            let (s, _) = l.accept().unwrap();
            let mut question = Vec::new();
            BufReader::new(&s).read_until(0, &mut question).unwrap();
            assert_eq!(question.pop(), Some(0));
            let q: serde_json::Value = serde_json::from_slice(&question).unwrap();
            assert_eq!(q["method"], "org.varlink.service.GetInfo");
            (&s).write_all(reply.as_bytes()).unwrap();
        });
        let names = names(&dir);
        server.join().unwrap();
        let _ = std::fs::remove_dir_all(&dir);
        names
    }

    #[test]
    fn a_box_says_which_names_it_has() {
        let old = "{\"parameters\":{\"vendor\":\"Matte\",\"interfaces\":[\"org.varlink.service\",\"org.matte.lifecycle.v1\"]}}\0";
        let new = "{\"parameters\":{\"vendor\":\"Matte\",\"interfaces\":[\"org.varlink.service\",\"dev.mattetv.lifecycle.v1\"]}}\0";
        assert_eq!(asked("old", old).unwrap(), Names::Org);
        assert_eq!(asked("new", new).unwrap(), Names::Mattetv);
    }

    #[test]
    fn no_answer_is_an_error() {
        assert!(asked("closed", "").is_err());
        assert!(asked("fault", "{\"error\":\"org.varlink.service.MethodNotFound\",\"parameters\":{}}\0").is_err());
    }
}
