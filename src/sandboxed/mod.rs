//! Encore as a sandboxed app: the system's APIs in `$MATTE_API_DIR`.

// Matte's file as it is: `platform::app` goes unused here, and its
// handler's type is spelled out.
#[allow(dead_code, clippy::type_complexity)]
mod platform;
mod system;

use crate::host::Event;
use matte_app::{Channel, TextRequest, Tone};

pub use system::connect;

/// A call that failed, in the system's words.
pub type Answer = Result<(), String>;

/// What Encore asks of the system.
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
