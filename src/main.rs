//! Encore: the TV as a Spotify Connect speaker (decision 0034 in TV OS).
//! Spotify's Soloist plays; Encore downloads and runs it, hands its sound
//! to TV OS's audio stream, and is its screen: setting up, what plays,
//! the controls.

mod demo;

use slint::{ComponentHandle, ModelRc, Rgb8Pixel, SharedPixelBuffer, VecModel};
use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::Arc;
use tvos_app::{Action, AudioEvent, Event, TextRequest, Tone};
use tvos_encore::audio::{self, SinkCall};
use tvos_encore::catalog::{self, Item as CatalogItem, Library};
use tvos_encore::manager::{self, Ask, Config, Manager, Paths, Status};
use tvos_encore::setup;
use tvos_encore::soloist::{clock, Command, Playback, Repeat};
use tvos_encore::ws::{self, News};

slint::include_modules!();

/// The screens (`place` in the UI).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Place {
    Setup = 0,
    Status = 1,
    Waiting = 2,
    Home = 3,
    Playing = 4,
    Detail = 5,
    Queue = 6,
    Link = 7,
    Settings = 8,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum View {
    Home,
    Playing,
    Detail,
    Queue,
    Link,
}

/// The controls under the progress bar, left to right.
const CONTROLS: usize = 6;
const PLAY: usize = 2;

pub struct Encore {
    pub app: tvos_app::App,
    pub ui: EncoreWindow,
    pub paths: Paths,
    pub device_name: String,
    pub manager: Option<Manager>,
    pub status: Status,
    pub client: Option<ws::Client>,
    pub playback: Playback,
    pub audio: Option<audio::Server>,
    pub page: Option<setup::Page>,
    /// The setup page's address, shown as a QR code.
    pub url: String,
    pub settings: bool,
    pub view: View,
    pub library: Library,
    pub detail: Option<CatalogItem>,
    pub images: HashMap<String, slint::Image>,
    pub fetching_images: HashSet<String>,
    /// Setting a new key while one works.
    pub changing_key: bool,
    pub focus: usize,
    pub cover_url: String,
    pub cover: Option<slint::Image>,
    pub key_input: Option<u32>,
    pub name_input: Option<u32>,
    pub link_input: Option<u32>,
    pub link_error: String,
    /// Forget the account: asked once, done on the second OK.
    pub confirm_forget: bool,
    pub warned: bool,
    /// The clock positions are read at: the wall clock, or, headless, a
    /// fixed one.
    pub now_ms: Option<f64>,
}

thread_local! {
    static ENCORE: RefCell<Option<Encore>> = const { RefCell::new(None) };
}

fn with(f: impl FnOnce(&mut Encore)) {
    ENCORE.with(|e| {
        if let Ok(mut e) = e.try_borrow_mut() {
            if let Some(e) = e.as_mut() {
                f(e);
            }
        }
    });
}

/// Run `f` on the UI thread.
fn post(f: impl FnOnce(&mut Encore) + Send + 'static) {
    let _ = slint::invoke_from_event_loop(move || with(f));
}

/// The name phones show: the box's, or "TV".
fn default_name() -> String {
    std::fs::read_to_string("/proc/sys/kernel/hostname")
        .ok()
        .map(|h| h.trim().to_string())
        .filter(|h| !h.is_empty() && h != "localhost" && h != "(none)")
        .unwrap_or_else(|| "TV".into())
}

fn main() {
    let app = match tvos_app::start() {
        Ok(a) => a,
        Err(e) => {
            eprintln!("tvos-encore: {e}");
            std::process::exit(1);
        }
    };
    let ui = EncoreWindow::new().expect("the window");
    ui.set_reduce_motion(app.preferences().reduce_motion);
    let data = app.data_dir().to_path_buf();
    let device_name = app.local_storage().get_string("device-name").ok().flatten().filter(|n| !n.trim().is_empty()).unwrap_or_else(default_name);
    let library = match app.local_storage().get_json::<Library>(catalog::RECENT_KEY) {
        Ok(Some(library)) => library,
        Ok(None) => Library::default(),
        Err(err) => {
            log::warn!("encore: recent music couldn't be read: {err}");
            Library::default()
        }
    };
    let headless = tvos_app::headless();
    let encore = Encore {
        app: app.clone(),
        ui: ui.clone_strong(),
        paths: Paths::new(&data, &builds_dir()),
        device_name,
        manager: None,
        status: Status::NeedKey,
        client: None,
        playback: Playback::default(),
        audio: None,
        page: None,
        url: String::new(),
        settings: false,
        view: View::Home,
        library,
        detail: None,
        images: HashMap::new(),
        fetching_images: HashSet::new(),
        changing_key: false,
        focus: 0,
        cover_url: String::new(),
        cover: None,
        key_input: None,
        name_input: None,
        link_input: None,
        link_error: String::new(),
        confirm_forget: false,
        warned: false,
        now_ms: None,
    };
    ENCORE.with(|e| *e.borrow_mut() = Some(encore));

    if headless {
        // No Soloist, no network: the screens, with made-up states
        // (src/demo.rs).
        with(|e| {
            e.now_ms = Some(0.0);
            e.device_name = "Living room".into();
            e.url = "http://192.168.1.20:41234/5f0c2a9e81d34b7a6c15e2f0".into();
            e.status(Status::NeedKey);
        });
        app.on_script_step(|step| {
            let mut handled = false;
            with(|e| handled = demo::step(e, step));
            handled
        });
    } else {
        with(|e| e.start_soloist(&data));
    }

    app.on_event(|event| with(|e| e.event(event)));
    let ticker = slint::Timer::default();
    ticker.start(slint::TimerMode::Repeated, std::time::Duration::from_millis(500), || {
        with(|e| {
            if e.place() == Place::Playing {
                e.draw_position();
            }
        })
    });
    ui.show().expect("show the window");
    if let Err(e) = app.run() {
        eprintln!("tvos-encore: {e}");
    }
    with(|e| e.shutdown());
}

impl Encore {
    fn start_soloist(&mut self, data: &std::path::Path) {
        // The bridge's socket: short, for a Unix socket's path.
        let socket = data.join("run/pulse.sock");
        let post_sink: audio::Post = Arc::new(|call| post(move |e| e.sink(call)));
        match audio::Server::bind(&socket, audio::Posting(post_sink)) {
            Ok(s) => self.audio = Some(s),
            Err(err) => log::error!("encore: the sound socket: {err}"),
        }
        if !self.app.has_feature(tvos_app::audio::FEATURE) {
            log::warn!("encore: this TV OS has no audio streams; Soloist's sound goes nowhere");
        }
        let config = Config {
            data: data.to_path_buf(),
            builds: builds_dir(),
            lib_dir: exe_dir().join("../lib"),
            pulse_socket: socket,
            device_name: self.device_name.clone(),
            soloist: std::env::var_os("ENCORE_SOLOIST").map(PathBuf::from),
            url: manager::release_url().into(),
        };
        self.manager = Some(Manager::spawn(config, |s| post(move |e| e.status(s))));
    }

    fn shutdown(&mut self) {
        self.client = None;
        self.page = None;
        if let Some(mut m) = self.manager.take() {
            m.stop();
        }
        self.audio = None;
    }

    fn ask(&self, a: Ask) {
        if let Some(m) = &self.manager {
            m.ask(a);
        }
    }

    fn send(&self, c: Command) {
        log::info!("encore: {c:?}");
        if let Some(cl) = &self.client {
            cl.send(c);
        }
    }

    /// The bridge's stream, for the system's.
    fn sink(&mut self, call: SinkCall) {
        match call {
            SinkCall::Start { rate, channels } => self.app.audio_start(rate, channels),
            SinkCall::Pause => self.app.audio_pause(),
            SinkCall::Resume => self.app.audio_resume(),
            SinkCall::Stop => self.app.audio_stop(),
        }
    }

    pub fn status(&mut self, s: Status) {
        if let (Status::Running { ws, .. }, false) = (&s, tvos_app::headless()) {
            let addr = *ws;
            self.playback = Playback::default();
            self.client = Some(ws::Client::spawn(addr, |n| post(move |e| e.news(n))));
        } else {
            self.client = None;
        }
        if let Status::Running { days_left: Some(d), .. } = &s {
            if *d <= manager::WARN_DAYS && !self.warned {
                self.warned = true;
                self.app.notify(expiry_text(*d), Tone::Warning);
            }
        }
        let setting_up = s == Status::NeedKey;
        self.status = s;
        if setting_up {
            self.open_page();
        } else if !self.changing_key {
            self.page = None;
        }
        self.focus = 0;
        self.draw();
    }

    /// Serve the setup page (a real run only).
    fn open_page(&mut self) {
        if self.page.is_some() || tvos_app::headless() {
            return;
        }
        self.url.clear();
        match setup::Page::serve(&self.device_name, |key| post(move |e| e.key(key))) {
            Ok(Some(p)) => {
                self.url = p.url().to_string();
                self.page = Some(p);
            }
            Ok(None) => {}
            Err(err) => log::error!("encore: the setup page: {err}"),
        }
    }

    /// A key, from the phone or the keyboard.
    fn key(&mut self, key: String) {
        if !manager::plausible_key(&key) {
            self.app.flash("That doesn't look like a key", Tone::Warning);
            return;
        }
        self.changing_key = false;
        self.page = None;
        self.app.flash("Key saved", Tone::Success);
        self.ask(Ask::Key(key));
    }

    pub fn news(&mut self, n: News) {
        match n {
            News::Connected => {
                self.send(Command::GetState);
                self.send(Command::GetQueue(50));
            }
            News::Event(ev) => {
                let had_track = self.playback.has_track();
                let item_may_change = matches!(ev, tvos_encore::soloist::Event::PlaybackState { .. } | tvos_encore::soloist::Event::TrackChanged { .. });
                let queue_may_change = matches!(ev, tvos_encore::soloist::Event::TrackChanged { .. });
                if self.playback.apply(ev) {
                    if item_may_change {
                        self.remember_playing();
                    }
                    if !had_track && self.playback.has_track() && self.view == View::Home {
                        self.view = View::Playing;
                    }
                    if queue_may_change {
                        self.send(Command::GetQueue(50));
                    }
                    self.fetch_cover();
                    self.draw();
                }
            }
            News::Disconnected(why) => log::warn!("encore: Soloist's WebSocket: {why}"),
        }
    }

    /// Get the cover of what plays, if it changed.
    fn fetch_cover(&mut self) {
        let url = self.playback.item.as_ref().and_then(|i| i.cover("large")).unwrap_or_default().to_string();
        if url == self.cover_url {
            return;
        }
        self.cover_url = url.clone();
        self.cover = self.images.get(&url).cloned();
        if url.is_empty() {
            return;
        }
        self.fetch_image(&url);
    }

    fn fetch_image(&mut self, url: &str) {
        if url.is_empty() || tvos_app::headless() || self.images.contains_key(url) || !self.fetching_images.insert(url.to_string()) {
            return;
        }
        let url = url.to_string();
        std::thread::spawn(move || {
            let pixels = tvos_http::Client::default().get(&url, &Vec::new(), 8 << 20).map_err(|e| e.to_string()).and_then(|b| decode_cover(&b));
            match pixels {
                Ok(p) => post(move |e| {
                    e.fetching_images.remove(&url);
                    let image = slint::Image::from_rgb8(p);
                    e.images.insert(url.clone(), image.clone());
                    if e.cover_url == url {
                        e.cover = Some(image);
                    }
                    e.draw();
                }),
                Err(err) => {
                    log::warn!("encore: a cover: {err}");
                    post(move |e| {
                        e.fetching_images.remove(&url);
                    });
                }
            }
        });
    }

    pub fn place(&self) -> Place {
        if self.changing_key {
            return Place::Setup;
        }
        match self.status {
            Status::NeedKey => Place::Setup,
            Status::Running { .. } if self.settings => Place::Settings,
            Status::Running { .. } if !self.playback.active => Place::Waiting,
            Status::Running { .. } => match self.view {
                View::Home => Place::Home,
                View::Playing => Place::Playing,
                View::Detail => Place::Detail,
                View::Queue => Place::Queue,
                View::Link => Place::Link,
            },
            _ => Place::Status,
        }
    }

    fn remember_playing(&mut self) {
        let Some(item) = self.playback.item.as_ref().and_then(CatalogItem::from_entity) else {
            return;
        };
        let image = item.image_url.clone();
        self.library.remember(item);
        if let Err(err) = self.app.local_storage().set_json(catalog::RECENT_KEY, &self.library) {
            log::warn!("encore: recent music couldn't be saved: {err}");
        }
        self.fetch_image(&image);
    }

    fn event(&mut self, event: Event) {
        match event {
            Event::Action { action, .. } => self.action(action),
            Event::Preferences(p) => self.ui.set_reduce_motion(p.reduce_motion),
            Event::Audio(AudioEvent::Started { path }) => {
                if let Some(a) = &self.audio {
                    a.started(path);
                }
            }
            Event::Audio(AudioEvent::Ended { error: Some(err) }) => {
                // The player stopped it: tell the phone it is paused.
                self.app.flash(err, Tone::Warning);
                self.send(Command::Pause);
            }
            Event::TextEntered { id, text } => self.text(id, text),
            Event::Stop => self.shutdown(),
            _ => {}
        }
    }

    fn text(&mut self, id: u32, text: Option<String>) {
        if Some(id) == self.key_input {
            self.key_input = None;
            if let Some(k) = text {
                self.key(k);
            }
        } else if Some(id) == self.name_input {
            self.name_input = None;
            let Some(name) = text.map(|t| t.trim().to_string()) else { return };
            let name = if name.is_empty() { default_name() } else { name };
            if name != self.device_name {
                let _ = self.app.local_storage().set("device-name", name.as_bytes());
                self.device_name = name.clone();
                self.ask(Ask::Rename(name));
                self.draw();
            }
        } else if Some(id) == self.link_input {
            self.link_input = None;
            let Some(link) = text else { return };
            match catalog::spotify_uri(&link) {
                Ok(uri) => {
                    self.link_error.clear();
                    self.open_detail(CatalogItem::from_uri(uri));
                }
                Err(err) => {
                    self.link_error = err;
                    self.draw();
                }
            }
        }
    }

    fn action(&mut self, a: Action) {
        let place = self.place();
        // The media keys, wherever Encore is.
        match a {
            Action::PlayPause => return self.play_pause(),
            Action::Play => return self.send(Command::Play),
            Action::Pause => return self.send(Command::Pause),
            Action::FastForward => return self.send(Command::SkipNext),
            Action::Rewind => return self.send(Command::SkipPrev),
            _ => {}
        }
        match (place, a) {
            (Place::Settings, Action::Back) => {
                self.settings = false;
                self.confirm_forget = false;
                self.focus = 0;
            }
            (Place::Setup, Action::Back) if self.changing_key => {
                self.changing_key = false;
                self.page = None;
                self.focus = 0;
            }
            (Place::Home, Action::Back) | (Place::Waiting, Action::Back) | (Place::Setup, Action::Back) => return self.app.close(),
            (Place::Playing | Place::Detail | Place::Queue | Place::Link, Action::Back) => {
                self.view = View::Home;
                self.focus = 0;
            }
            (Place::Status, Action::Back) => return self.app.close(),
            (Place::Setup, Action::Ok) => self.type_key(),
            (Place::Status, Action::Ok) => match self.status {
                Status::BadKey => self.change_key(),
                Status::Failed(_) => self.ask(Ask::Retry),
                _ => {}
            },
            (Place::Waiting, Action::Ok) => self.open_settings(),
            (Place::Home, Action::Left) => self.focus = self.focus.saturating_sub(1),
            (Place::Home, Action::Right) => self.focus = (self.focus + 1).min(self.home_items().saturating_sub(1)),
            (Place::Home, Action::Up) => self.focus = self.focus.saturating_sub(4),
            (Place::Home, Action::Down) => self.focus = (self.focus + 4).min(self.home_items().saturating_sub(1)),
            (Place::Home, Action::Ok) => self.home_action(),
            (Place::Link, Action::Ok) => self.type_link(),
            (Place::Detail, Action::Left) => self.focus = 0,
            (Place::Detail, Action::Right) if self.can_queue_detail() => self.focus = 1,
            (Place::Detail, Action::Ok) => self.detail_action(),
            (Place::Queue, Action::Up) => self.focus = self.focus.saturating_sub(1),
            (Place::Queue, Action::Down) => self.focus = (self.focus + 1).min(self.playback.upcoming.len().saturating_sub(1)),
            (Place::Queue, Action::Ok) => {
                if let Some(item) = self.playback.upcoming.get(self.focus).and_then(|entry| CatalogItem::from_entity(&entry.item)) {
                    self.open_detail(item);
                }
            }
            (Place::Playing, Action::Left) => self.focus = self.focus.saturating_sub(1),
            (Place::Playing, Action::Right) => self.focus = (self.focus + 1).min(CONTROLS - 1),
            (Place::Playing, Action::Ok) => self.control(),
            (Place::Settings, Action::Up) => {
                self.focus = self.focus.saturating_sub(1);
                self.confirm_forget = false;
            }
            (Place::Settings, Action::Down) => {
                self.focus = (self.focus + 1).min(self.setting_rows().len() - 1);
                self.confirm_forget = false;
            }
            (Place::Settings, Action::Ok) => self.setting(),
            _ => return,
        }
        self.draw();
    }

    fn play_pause(&mut self) {
        self.send(if self.playback.playing() { Command::Pause } else { Command::Play });
    }

    fn home_items(&self) -> usize {
        4 + self.library.recent.len().min(4)
    }

    fn home_action(&mut self) {
        match self.focus {
            0 => {
                self.view = View::Link;
                self.link_error.clear();
                self.focus = 0;
            }
            1 => {
                self.view = View::Queue;
                self.focus = 0;
            }
            2 if self.playback.has_track() => {
                self.view = View::Playing;
                self.focus = PLAY;
            }
            2 => {}
            3 => self.open_settings(),
            n => {
                if let Some(item) = self.library.recent.get(n - 4).cloned() {
                    self.open_detail(item);
                }
            }
        }
    }

    fn open_detail(&mut self, item: CatalogItem) {
        self.fetch_image(&item.image_url);
        self.detail = Some(item);
        self.view = View::Detail;
        self.focus = 0;
    }

    fn can_queue_detail(&self) -> bool {
        self.detail.as_ref().is_some_and(|item| matches!(item.kind.as_str(), "track" | "episode"))
    }

    fn detail_action(&mut self) {
        let Some(item) = self.detail.clone() else { return };
        if item.uri.is_empty() {
            self.app.flash("This item has no Spotify address", Tone::Warning);
            return;
        }
        match self.focus {
            0 => {
                self.send(Command::PlayUri(item.uri));
                self.view = View::Playing;
                self.focus = PLAY;
                self.app.flash("Playing on this TV", Tone::Success);
            }
            1 if self.can_queue_detail() => {
                self.send(Command::AddToQueue(item.uri));
                self.app.flash("Added to the queue", Tone::Success);
            }
            _ => {}
        }
    }

    fn control(&mut self) {
        match self.focus {
            0 => self.send(Command::SetShuffle(!self.playback.shuffle)),
            1 => self.send(Command::SkipPrev),
            PLAY => self.play_pause(),
            3 => self.send(Command::SkipNext),
            4 => self.send(Command::SetRepeat(Repeat::parse(&self.playback.repeat).next())),
            _ => self.open_settings(),
        }
    }

    fn open_settings(&mut self) {
        self.settings = true;
        self.confirm_forget = false;
        self.focus = 0;
    }

    fn type_key(&mut self) {
        let id = self.app.text_input(TextRequest {
            title: "Soloist key".into(),
            subtitle: "From Spotify for Developers".into(),
            secret: true,
            min_len: 8,
            max_len: 512,
            done_label: "Save".into(),
            ..Default::default()
        });
        self.key_input = Some(id);
    }

    fn type_link(&mut self) {
        let id = self.app.text_input(TextRequest {
            title: "Spotify link or URI".into(),
            subtitle: "Paste a track, album, playlist, artist, show or episode".into(),
            layout: tvos_app::TextLayout::Address,
            min_len: 8,
            max_len: 512,
            done_label: "Open".into(),
            ..Default::default()
        });
        self.link_input = Some(id);
    }

    fn change_key(&mut self) {
        self.changing_key = true;
        self.settings = false;
        self.focus = 0;
        self.open_page();
    }

    pub fn setting_rows(&self) -> Vec<SettingRow> {
        let row = |label: &str, value: &str, description: &str, icon: slint::SharedString, kind: i32, tone: i32| SettingRow {
            label: label.into(),
            value: value.into(),
            description: description.into(),
            icon,
            kind,
            tone,
            ..Default::default()
        };
        let icons = Icons::get(&self.ui);
        vec![
            row("Name on Spotify", &self.device_name, "What phones show in their list of devices", icons.get_tv(), 0, 0),
            row("Soloist key", "Set", "Set a new key, from your phone or with the remote", icons.get_keyboard(), 0, 0),
            if self.confirm_forget {
                row("Press OK again to forget", "", "The key and the account go; setting up starts over", icons.get_alert(), 0, 3)
            } else {
                row("Forget the account", "", "The key and the account go; setting up starts over", icons.get_alert(), 0, 3)
            },
        ]
    }

    fn setting(&mut self) {
        match self.focus {
            0 => {
                let id = self.app.text_input(TextRequest {
                    title: "Name on Spotify".into(),
                    subtitle: "What phones show".into(),
                    initial: self.device_name.clone(),
                    max_len: 64,
                    done_label: "Save".into(),
                    empty_hint: "Empty: this TV's own name".into(),
                    ..Default::default()
                });
                self.name_input = Some(id);
            }
            1 => self.change_key(),
            _ if self.confirm_forget => {
                self.confirm_forget = false;
                self.settings = false;
                self.app.flash("The account was forgotten", Tone::Info);
                self.library = Library::default();
                self.detail = None;
                self.images.clear();
                if let Err(err) = self.app.local_storage().remove(catalog::RECENT_KEY) {
                    log::warn!("encore: recent music couldn't be removed: {err}");
                }
                self.ask(Ask::Forget);
                if self.manager.is_none() {
                    // Headless: nothing else will say so.
                    self.status(Status::NeedKey);
                }
            }
            _ => self.confirm_forget = true,
        }
    }

    fn now(&self) -> f64 {
        self.now_ms.unwrap_or_else(|| std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap_or_default().as_secs_f64() * 1000.0)
    }

    fn draw_position(&self) {
        let dur = self.playback.item.as_ref().and_then(|i| i.duration_ms()).unwrap_or(0) as f64;
        let mut at = self.playback.position.at(self.now());
        if dur > 0.0 {
            at = at.min(dur);
        }
        self.ui.set_elapsed(clock(at).into());
        self.ui.set_total(if dur > 0.0 { clock(dur).into() } else { "".into() });
        self.ui.set_progress(if dur > 0.0 { (at / dur) as f32 } else { 0.0 });
    }

    fn music_card(&self, item: &CatalogItem) -> MusicCard {
        let picture = self.images.get(&item.image_url);
        MusicCard {
            uri: item.uri.as_str().into(),
            title: item.title.as_str().into(),
            subtitle: item.subtitle.as_str().into(),
            kind: item.kind_label().into(),
            mono: item.mono().into(),
            color: music_color(&item.kind),
            has_picture: picture.is_some(),
            picture: picture.cloned().unwrap_or_default(),
        }
    }

    fn draw_track(&self) {
        let p = &self.playback;
        let item = p.item.clone().unwrap_or_default();
        self.ui.set_track_title(item.name().into());
        self.ui.set_by(item.by().as_str().into());
        self.ui.set_album(item.parent().map(|a| a.name().to_string()).unwrap_or_default().as_str().into());
        self.ui.set_from(
            p.context
                .as_ref()
                .map(|c| c.name())
                .filter(|n| !n.is_empty())
                .map(|n| format!("PLAYING FROM {}", n.to_uppercase()))
                .unwrap_or_default()
                .as_str()
                .into(),
        );
        self.ui.set_explicit(item.explicit());
        self.ui.set_playing(p.playing());
        self.ui.set_shuffle(p.shuffle);
        self.ui.set_repeat(match Repeat::parse(&p.repeat) {
            Repeat::Off => 0,
            Repeat::Context => 1,
            Repeat::Track => 2,
        });
        self.ui.set_has_cover(self.cover.is_some());
        self.ui.set_mini_has_track(p.has_track());
        self.ui.set_mini_has_cover(self.cover.is_some());
        if let Some(c) = &self.cover {
            self.ui.set_cover(c.clone());
            self.ui.set_mini_cover(c.clone());
        }
        let rows: Vec<QueueRow> = p.upcoming.iter().take(4).map(|q| QueueRow { title: q.item.name().into(), by: q.item.by().into() }).collect();
        self.ui.set_queue(ModelRc::new(VecModel::from(rows)));
        let warning = match &self.status {
            Status::Running { days_left: Some(d), .. } if *d <= manager::WARN_DAYS => expiry_text(*d),
            _ => String::new(),
        };
        self.ui.set_warning(warning.into());
        self.draw_position();
    }

    pub fn draw(&mut self) {
        let place = self.place();
        let visible_images: Vec<String> = match place {
            Place::Home => self.library.recent.iter().take(4).map(|item| item.image_url.clone()).collect(),
            Place::Queue => self.playback.upcoming.iter().take(12).filter_map(|entry| entry.item.cover("large")).map(str::to_string).collect(),
            _ => Vec::new(),
        };
        for url in visible_images {
            self.fetch_image(&url);
        }
        let ui = &self.ui;
        ui.set_place(place as i32);
        ui.set_focused_control(self.focus as i32);
        ui.set_device_name(self.device_name.as_str().into());
        match place {
            Place::Setup => {
                ui.set_url(self.url.as_str().into());
                if let Some(img) = qr_image(&self.url) {
                    ui.set_qr(img);
                }
            }
            Place::Status => {
                let (title, text, busy, action) = status_words(&self.status);
                ui.set_status_title(title.into());
                ui.set_status_text(text.as_str().into());
                ui.set_busy(busy);
                ui.set_action(action.into());
            }
            Place::Home => {
                let cards: Vec<_> = self.library.recent.iter().take(4).map(|item| self.music_card(item)).collect();
                ui.set_recent(ModelRc::new(VecModel::from(cards)));
                self.draw_track();
            }
            Place::Playing => self.draw_track(),
            Place::Detail => {
                if let Some(item) = &self.detail {
                    ui.set_detail(self.music_card(item));
                }
                self.draw_track();
            }
            Place::Queue => {
                let cards: Vec<_> =
                    self.playback.upcoming.iter().filter_map(|entry| CatalogItem::from_entity(&entry.item)).map(|item| self.music_card(&item)).collect();
                ui.set_full_queue(ModelRc::new(VecModel::from(cards)));
                self.draw_track();
            }
            Place::Link => {
                ui.set_link_error(self.link_error.as_str().into());
            }
            Place::Settings => {
                ui.set_rows(ModelRc::new(VecModel::from(self.setting_rows())));
                let about = match &self.status {
                    Status::Running { version, days_left, .. } => {
                        let left =
                            days_left.map(|d| format!("\nThis build stops working in {d} days; Encore gets the next one by itself.")).unwrap_or_default();
                        format!("Spotify Soloist {version}{left}\n\nEncore {}\nThe music plays while Encore is open.", env!("CARGO_PKG_VERSION"))
                    }
                    _ => format!("Encore {}", env!("CARGO_PKG_VERSION")),
                };
                ui.set_about(about.into());
            }
            Place::Waiting => {}
        }
    }
}

fn expiry_text(days: i64) -> String {
    if days <= 0 {
        "Spotify's player is out of date and can't update: connect the TV to the internet.".into()
    } else {
        format!("Spotify's player stops working in {days} days unless it updates: keep the TV online.")
    }
}

fn music_color(kind: &str) -> slint::Color {
    match kind {
        "album" => slint::Color::from_rgb_u8(0x8B, 0x5C, 0xF6),
        "playlist" => slint::Color::from_rgb_u8(0x2F, 0x6F, 0xDE),
        "artist" => slint::Color::from_rgb_u8(0xB8, 0x32, 0x80),
        "show" | "episode" => slint::Color::from_rgb_u8(0x0F, 0x8B, 0x8D),
        _ => slint::Color::from_rgb_u8(0xD9, 0x48, 0x0F),
    }
}

/// What the status screen says: a title, words, busy, a button.
fn status_words(s: &Status) -> (&'static str, String, bool, &'static str) {
    match s {
        Status::Downloading { bytes } => {
            let so_far = if *bytes > 0 { format!(" {:.1} MB so far.", *bytes as f64 / 1e6) } else { String::new() };
            ("Getting Spotify's player", format!("Encore downloads Soloist from Spotify once, about 15 MB, and keeps it up to date.{so_far}"), true, "")
        }
        Status::Starting => ("Starting Spotify's player", "A moment.".into(), true, ""),
        Status::BadKey => {
            ("Spotify didn't take the key", "Make a new Soloist key on Spotify for Developers and set it again.".into(), false, "Set the key again")
        }
        Status::Failed(why) => ("Spotify doesn't play right now", why.clone(), false, "Try again"),
        Status::Stopped => ("Stopped", String::new(), false, ""),
        Status::NeedKey | Status::Running { .. } => ("", String::new(), false, ""),
    }
}

/// The setup page's address as a picture: dark modules on white, a module
/// a few pixels wide, drawn pixelated.
fn qr_image(url: &str) -> Option<slint::Image> {
    if url.is_empty() {
        return None;
    }
    let (n, modules) = setup::qr(url)?;
    const SCALE: usize = 8;
    let side = n * SCALE;
    let mut buf = SharedPixelBuffer::<Rgb8Pixel>::new(side as u32, side as u32);
    let px = buf.make_mut_slice();
    for y in 0..side {
        for x in 0..side {
            let dark = modules[(y / SCALE) * n + x / SCALE];
            let v = if dark { 0 } else { 255 };
            px[y * side + x] = Rgb8Pixel { r: v, g: v, b: v };
        }
    }
    Some(slint::Image::from_rgb8(buf))
}

/// A cover, 600 × 600.
fn decode_cover(bytes: &[u8]) -> Result<SharedPixelBuffer<Rgb8Pixel>, String> {
    let img = image::load_from_memory(bytes).map_err(|e| e.to_string())?;
    let img = img.resize_to_fill(600, 600, image::imageops::FilterType::Triangle).to_rgb8();
    Ok(SharedPixelBuffer::clone_from_slice(img.as_raw(), img.width(), img.height()))
}

/// The folder Encore's program is in (bin/ in the package).
fn exe_dir() -> PathBuf {
    std::env::current_exe().ok().and_then(|p| p.parent().map(|d| d.to_path_buf())).unwrap_or_default()
}

/// Where Soloist's builds go: Encore's own folder, next to bin/ and lib/.
/// TV OS runs programs only from apps' folders, never from their data.
fn builds_dir() -> PathBuf {
    exe_dir().join("../soloist")
}
