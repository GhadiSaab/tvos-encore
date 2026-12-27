//! What Encore asks of Matte, installed either way: the old way (a package
//! in `/data/apps`, `matte-app`, the shell's socket on fd 3) or sandboxed
//! (an OCI app, `matte-sdk`, the system's APIs in `$MATTE_API_DIR`).
//!
//! [`Host`] has the methods of `matte_app::App` that Encore uses, so the
//! rest of Encore doesn't tell the two apart; [`Event`] is what either
//! says, in Encore's terms. Headless (tests, screenshots) is the old way's.

use crate::sandboxed::{self, Heard, System};
use matte_app::{Action, Channel, TextRequest, Tone};
use matte_storage::{CacheStorage, LocalStorage};
use std::cell::{Cell, RefCell};
use std::path::{Path, PathBuf};
use std::rc::Rc;
use tvos_encore::audio::Pipe;

pub use matte_sdk::Intent;

/// What Matte says, for Encore.
#[derive(Debug)]
pub enum Event {
    Action(Action),
    Open(Intent),
    ReduceMotion(bool),
    /// Covered (false) or uncovered by the system.
    Visible(bool),
    /// The audio stream asked for: its pipe.
    AudioStarted(Pipe),
    /// It ended, with why for the viewer.
    AudioEnded(Option<String>),
    /// The keyboard's answer to request `id` (`None`: cancelled).
    Text {
        id: u32,
        text: Option<String>,
    },
    Stop,
}

/// Encore's link to Matte (cheap to clone; the UI thread's).
#[derive(Clone)]
pub struct Host(Rc<Inner>);

struct Inner {
    kind: Kind,
    data: PathBuf,
    local: LocalStorage,
    cache: CacheStorage,
}

enum Kind {
    Installed(matte_app::App),
    Sandboxed {
        app: Box<dyn System>,
        /// The keyboard's requests: the system has one at a time, unnamed.
        next_text: Cell<u32>,
        text: Cell<u32>,
    },
}

/// What handles [`Event`]s ([`Host::on_event`]).
type Handler = Rc<dyn Fn(Event)>;

thread_local! {
    static HANDLER: RefCell<Option<Handler>> = const { RefCell::new(None) };
}

/// Sandboxed: the folders the system gives (decision 0038 in Matte).
const DATA: &str = "/data";
const VALUES: &str = "/data/values";
const CACHED: &str = "/cache/values";

/// Connect to Matte, before any Slint component is made.
pub fn start() -> Result<Host, String> {
    let headless = std::env::args().any(|a| a == "--headless");
    #[cfg(feature = "profile-sandbox")]
    let headless = headless && !crate::profile::enabled();
    if std::env::var_os("MATTE_API_DIR").is_none() || headless {
        let app = matte_app::start().map_err(|e| e.to_string())?;
        let inner =
            Inner { data: app.data_dir().to_path_buf(), local: app.local_storage().clone(), cache: app.cache_storage().clone(), kind: Kind::Installed(app) };
        return Ok(Host(Rc::new(inner)));
    }
    Stderr::install();
    let app = sandboxed::connect().map_err(|e| format!("the system's APIs: {e}"))?;
    #[cfg(feature = "profile-sandbox")]
    let (data, values, cached) = if crate::profile::enabled() { (".", "values", "cache") } else { (DATA, VALUES, CACHED) };
    #[cfg(not(feature = "profile-sandbox"))]
    let (data, values, cached) = (DATA, VALUES, CACHED);
    let inner = Inner {
        data: PathBuf::from(data),
        local: LocalStorage::new(values),
        cache: CacheStorage::new(cached),
        kind: Kind::Sandboxed { app, next_text: Cell::new(1), text: Cell::new(0) },
    };
    Ok(Host(Rc::new(inner)))
}

/// Sandboxed, the log is the app's standard error (appd keeps it:
/// `matte-appctl logs`), in the old way's format. `RUST_LOG` (the
/// manifest's `env`) sets the level: info by default. appd keeps the lines
/// as they come: each says when it was (UTC).
struct Stderr;

/// `HH:MM:SS.mmm` of a time since 1970, UTC.
fn clock(since_1970: std::time::Duration) -> String {
    let s = since_1970.as_secs();
    format!("{:02}:{:02}:{:02}.{:03}", s / 3600 % 24, s / 60 % 60, s % 60, since_1970.subsec_millis())
}

impl Stderr {
    fn install() {
        let level = match std::env::var("RUST_LOG").unwrap_or_default().to_ascii_lowercase().as_str() {
            "error" => log::LevelFilter::Error,
            "warn" => log::LevelFilter::Warn,
            "debug" => log::LevelFilter::Debug,
            "trace" => log::LevelFilter::Trace,
            "off" => log::LevelFilter::Off,
            _ => log::LevelFilter::Info,
        };
        if log::set_logger(&Stderr).is_ok() {
            log::set_max_level(level);
        }
    }
}

impl log::Log for Stderr {
    fn enabled(&self, m: &log::Metadata) -> bool {
        m.level() <= log::max_level()
    }

    fn log(&self, r: &log::Record) {
        if self.enabled(r.metadata()) {
            // Not eprintln!, which panics when the log can't be written; one
            // write a line, so that threads' lines don't mix.
            let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap_or_default();
            let line = format!("{} tvos-encore {}: {}\n", clock(now), r.level().as_str().to_ascii_lowercase(), r.args());
            let _ = std::io::Write::write_all(&mut std::io::stderr().lock(), line.as_bytes());
        }
    }

    fn flush(&self) {}
}

fn deliver(e: Event) {
    let h = HANDLER.with(|h| h.borrow().clone());
    if let Some(h) = h {
        h(e);
    }
}

impl Host {
    /// Sandboxed (an OCI app): nothing on a disk may run, and the box's
    /// own name isn't Encore's to see.
    pub fn sandboxed(&self) -> bool {
        matches!(self.0.kind, Kind::Sandboxed { .. })
    }

    pub fn data_dir(&self) -> &Path {
        &self.0.data
    }

    pub fn local_storage(&self) -> &LocalStorage {
        &self.0.local
    }

    pub fn cache_storage(&self) -> &CacheStorage {
        &self.0.cache
    }

    /// Fewer animations, as the viewer asked (only the old way says).
    pub fn reduce_motion(&self) -> bool {
        match &self.0.kind {
            Kind::Installed(app) => app.preferences().reduce_motion,
            Kind::Sandboxed { .. } => false,
        }
    }

    /// Set what handles [`Event`]s. Sandboxed, the audio stream's news
    /// starts coming too.
    pub fn on_event(&self, f: impl Fn(Event) + 'static) {
        HANDLER.with(|h| *h.borrow_mut() = Some(Rc::new(f)));
        match &self.0.kind {
            Kind::Installed(app) => app.on_event(|e| {
                use matte_app::{AudioEvent, Event as E};
                let e = match e {
                    E::Action { action, .. } => Event::Action(action),
                    E::Open(matte_app::Intent::Launch) => Event::Open(Intent::Launch),
                    E::Open(matte_app::Intent::Uri { uri }) => Event::Open(Intent::Uri(uri)),
                    E::Preferences(p) => Event::ReduceMotion(p.reduce_motion),
                    E::Visible(v) => Event::Visible(v),
                    E::Audio(AudioEvent::Started { path }) => Event::AudioStarted(Pipe::Path(path)),
                    E::Audio(AudioEvent::Ended { error }) => Event::AudioEnded(error),
                    E::TextEntered { id, text } => Event::Text { id, text },
                    E::Stop => Event::Stop,
                    _ => return,
                };
                deliver(e);
            }),
            Kind::Sandboxed { app, .. } => {
                let host = self.clone();
                app.on_event(Box::new(move |e| {
                    deliver(match (e, &host.0.kind) {
                        (Heard::Event(e), _) => e,
                        (Heard::Text(text), Kind::Sandboxed { text: id, .. }) => Event::Text { id: id.get(), text },
                        (Heard::Text(_), Kind::Installed(_)) => return,
                    });
                }));
            }
        }
    }

    /// Headless only: the script's own steps (src/demo.rs).
    pub fn on_script_step(&self, f: impl FnMut(&str) -> bool + 'static) {
        if let Kind::Installed(app) = &self.0.kind {
            app.on_script_step(f);
        }
    }

    pub fn run(&self) -> Result<(), String> {
        match &self.0.kind {
            Kind::Installed(app) => app.run().map_err(|e| e.to_string()),
            Kind::Sandboxed { .. } => slint::run_event_loop().map_err(|e| e.to_string()),
        }
    }

    /// The viewer is done with Encore (Back on its first screen).
    pub fn close(&self) {
        match &self.0.kind {
            Kind::Installed(app) => app.close(),
            Kind::Sandboxed { app, .. } => warn(app.request_quit(), "quitting"),
        }
    }

    /// A toast, not kept.
    pub fn flash(&self, text: impl Into<String>, tone: Tone) {
        match &self.0.kind {
            Kind::Installed(app) => app.flash(text, tone),
            Kind::Sandboxed { app, .. } => warn(app.notify(&text.into(), tone, false), "a toast"),
        }
    }

    /// A toast kept in Quick settings' notifications.
    pub fn notify(&self, text: impl Into<String>, tone: Tone) {
        match &self.0.kind {
            Kind::Installed(app) => app.notify(text, tone),
            Kind::Sandboxed { app, .. } => warn(app.notify(&text.into(), tone, true), "a notification"),
        }
    }

    pub fn publish(&self, channel: Channel) {
        match &self.0.kind {
            Kind::Installed(app) => app.publish(channel),
            Kind::Sandboxed { app, .. } => warn(app.publish(&channel), "Home's row"),
        }
    }

    pub fn unpublish(&self, id: impl Into<String>) {
        match &self.0.kind {
            Kind::Installed(app) => app.unpublish(id),
            Kind::Sandboxed { app, .. } => warn(app.unpublish(&id.into()), "Home's row"),
        }
    }

    /// Ask for text with the system keyboard: [`Event::Text`] answers
    /// with the id returned.
    pub fn text_input(&self, request: TextRequest) -> u32 {
        match &self.0.kind {
            Kind::Installed(app) => app.text_input(request),
            Kind::Sandboxed { app, next_text, text } => {
                let id = next_text.get();
                next_text.set(id.wrapping_add(1).max(1));
                text.set(id);
                warn(app.request_text(&request), "the keyboard");
                id
            }
        }
    }

    /// The system plays Encore's own sound (decision 0041 in Matte).
    pub fn has_audio(&self) -> bool {
        match &self.0.kind {
            Kind::Installed(app) => app.has_feature(matte_app::audio::FEATURE),
            // Its manifest asks for the audio API: a box without it
            // doesn't install Encore.
            Kind::Sandboxed { .. } => true,
        }
    }

    pub fn audio_start(&self, rate: u32, channels: u16) {
        match &self.0.kind {
            Kind::Installed(app) => app.audio_start(rate, channels),
            Kind::Sandboxed { app, .. } => warn(app.audio_start(rate, channels), "starting the sound"),
        }
    }

    pub fn audio_pause(&self) {
        match &self.0.kind {
            Kind::Installed(app) => app.audio_pause(),
            Kind::Sandboxed { app, .. } => warn(app.audio_pause(), "pausing the sound"),
        }
    }

    pub fn audio_resume(&self) {
        match &self.0.kind {
            Kind::Installed(app) => app.audio_resume(),
            Kind::Sandboxed { app, .. } => warn(app.audio_resume(), "resuming the sound"),
        }
    }

    pub fn audio_stop(&self) {
        match &self.0.kind {
            Kind::Installed(app) => app.audio_stop(),
            Kind::Sandboxed { app, .. } => warn(app.audio_stop(), "stopping the sound"),
        }
    }
}

fn warn<E: std::fmt::Display>(r: Result<(), E>, what: &str) {
    if let Err(e) = r {
        log::warn!("encore: {what}: {e}");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn log_lines_say_when() {
        assert_eq!(clock(std::time::Duration::from_millis(86_400_000 + 3_723_045)), "01:02:03.045");
    }
}
