//! [`System`] on one of the two SDKs (`super::sdk`): what Encore says and
//! hears, in the SDK's words.

use super::{platform, sdk};
use crate::host::Event;
use crate::sandboxed::{Answer, Heard, System};
use matte_app::{Action, Channel, ChannelKind, TextRequest, Tone};
use std::cell::RefCell;
use std::rc::Rc;
use tvos_encore::audio::Pipe;

/// What hears the system ([`System::on_event`]).
type Handler = Rc<dyn Fn(Heard)>;

thread_local! {
    static HANDLER: RefCell<Option<Handler>> = const { RefCell::new(None) };
}

struct Sdk(&'static sdk::App);

pub fn connect() -> Result<Box<dyn System>, String> {
    let app: &'static sdk::App = Box::leak(Box::new(sdk::App::connect().map_err(|e| e.to_string())?));
    platform::install(app);
    Ok(Box::new(Sdk(app)))
}

fn deliver(e: Heard) {
    let h = HANDLER.with(|h| h.borrow().clone());
    if let Some(h) = h {
        h(e);
    }
}

fn answer(r: Result<(), sdk::Error>) -> Answer {
    r.map_err(|e| e.to_string())
}

impl System for Sdk {
    fn on_event(&self, f: Box<dyn Fn(Heard)>) {
        HANDLER.with(|h| *h.borrow_mut() = Some(f.into()));
        platform::on_event(|e| {
            use sdk::Event as E;
            deliver(match e {
                E::Action(name) => match action(&name) {
                    Some(a) => Heard::Event(Event::Action(a)),
                    None => return,
                },
                E::Open(uri) => Heard::Event(Event::Open(uri)),
                E::Visible(v) => Heard::Event(Event::Visible(v)),
                E::Text(text) => Heard::Text(text),
                E::Stop => Heard::Event(Event::Stop),
                _ => return,
            });
        });
        // The stream's news, read on a thread of its own, handled on the
        // UI thread.
        match self.0.audio_events() {
            Ok(events) => {
                let _ = std::thread::Builder::new().name("encore-audio-events".into()).spawn(move || {
                    for e in events {
                        let e = match e {
                            sdk::AudioEvent::Started(pipe) => Event::AudioStarted(Pipe::File(pipe)),
                            sdk::AudioEvent::Ended(why) => Event::AudioEnded(why),
                        };
                        let _ = slint::invoke_from_event_loop(move || deliver(Heard::Event(e)));
                    }
                });
            }
            Err(e) => log::error!("encore: the audio stream's news: {e}"),
        }
    }

    fn request_quit(&self) -> Answer {
        answer(self.0.request_quit())
    }

    fn notify(&self, text: &str, tone: Tone, keep: bool) -> Answer {
        answer(self.0.notify(text, sdk_tone(tone), keep))
    }

    fn publish(&self, channel: &Channel) -> Answer {
        answer(self.0.publish(&publish_of(channel)))
    }

    fn unpublish(&self, id: &str) -> Answer {
        answer(self.0.unpublish(id))
    }

    fn request_text(&self, request: &TextRequest) -> Answer {
        answer(self.0.request_text_with(&request_of(request)))
    }

    fn audio_start(&self, rate: u32, channels: u16) -> Answer {
        answer(self.0.audio_start(rate, channels))
    }

    fn audio_pause(&self) -> Answer {
        answer(self.0.audio_pause())
    }

    fn audio_resume(&self) -> Answer {
        answer(self.0.audio_resume())
    }

    fn audio_stop(&self) -> Answer {
        answer(self.0.audio_stop())
    }
}

/// An action's name as the shell sends it ("up", "play-pause"...).
fn action(name: &str) -> Option<Action> {
    serde_json::from_value(serde_json::Value::String(name.into())).ok()
}

fn sdk_tone(t: Tone) -> sdk::Tone {
    match t {
        Tone::Success => sdk::Tone::Success,
        Tone::Info => sdk::Tone::Info,
        Tone::Warning => sdk::Tone::Warning,
    }
}

/// The old way's row on Home, as a sandboxed app publishes it.
fn publish_of(c: &Channel) -> sdk::content::Publish {
    use sdk::content::{Item, Kind, Publish};
    let kind = match c.kind {
        ChannelKind::Featured => Kind::Featured,
        ChannelKind::ContinueWatching => Kind::ContinueWatching,
        ChannelKind::UpNext => Kind::UpNext,
        ChannelKind::Trending => Kind::Trending,
        _ => Kind::Other,
    };
    Publish {
        id: c.id.clone(),
        kind,
        title: Some(c.title.clone()).filter(|t| !t.is_empty()),
        items: c
            .items
            .iter()
            .map(|i| Item {
                id: i.id.clone(),
                title: i.title.clone(),
                subtitle: Some(i.subtitle.clone()).filter(|s| !s.is_empty()),
                uri: i.uri.clone(),
                picture: i.image.clone(),
                progress: i.progress.map(f64::from),
                featured: None,
            })
            .collect(),
    }
}

/// The old way's keyboard request, as a sandboxed app asks it. The empty
/// field's hint has no place in it.
fn request_of(r: &TextRequest) -> sdk::RequestText {
    let some = |s: &str| Some(s.to_string()).filter(|s| !s.is_empty());
    sdk::RequestText {
        title: r.title.clone(),
        max_length: r.max_len as i64,
        secret: r.secret,
        subtitle: some(&r.subtitle),
        initial: some(&r.initial),
        min_length: Some(r.min_len as i64).filter(|n| *n > 0),
        done_label: some(&r.done_label),
        layout: None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use matte_app::ContentItem;

    #[test]
    fn actions_come_by_their_shell_names() {
        assert_eq!(action("up"), Some(Action::Up));
        assert_eq!(action("play-pause"), Some(Action::PlayPause));
        assert_eq!(action("back"), Some(Action::Back));
        assert_eq!(action("no-such-key"), None);
    }

    #[test]
    fn home_rows_say_the_same_sandboxed() {
        let c = Channel {
            id: "recent".into(),
            kind: ChannelKind::ContinueWatching,
            title: "Recently Played".into(),
            items: vec![ContentItem {
                id: "a".into(),
                title: "Night Drive".into(),
                subtitle: String::new(),
                uri: "spotify:album:a".into(),
                image: Some("/data/home/a.jpg".into()),
                progress: Some(0.5),
                ..Default::default()
            }],
        };
        let p = publish_of(&c);
        assert_eq!(p.id, "recent");
        assert_eq!(p.kind, sdk::content::Kind::ContinueWatching);
        assert_eq!(p.title.as_deref(), Some("Recently Played"));
        let i = &p.items[0];
        assert_eq!((i.subtitle.as_deref(), i.picture.as_deref(), i.progress), (None, Some("/data/home/a.jpg"), Some(0.5)));
    }

    #[test]
    fn the_keyboard_asks_the_same_sandboxed() {
        let r = TextRequest { title: "Soloist key".into(), secret: true, min_len: 8, max_len: 512, done_label: "Save".into(), ..Default::default() };
        let q = request_of(&r);
        assert_eq!((q.title.as_str(), q.secret, q.max_length, q.min_length), ("Soloist key", true, 512, Some(8)));
        assert_eq!((q.subtitle, q.initial, q.done_label.as_deref()), (None, None, Some("Save")));
    }
}
