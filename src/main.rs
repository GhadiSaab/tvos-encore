//! Encore: Spotify on TV OS (decision 0041 in TV OS).
//!
//! Spotify's Soloist plays: Encore downloads and runs it, hands its sound
//! to TV OS's audio stream and is its screen. Around it, a TV music app on
//! Spotify's Web API: Home, Search, the library, albums, playlists,
//! artists and podcasts, Now Playing and Up Next.
//!
//! - `main.rs`: Encore's state, Soloist, the Web API and pictures.
//! - `nav.rs`: the pages and what the remote does on them.
//! - `draw.rs`: the state on screen, changing only what changed.
//! - `images.rs`: covers, fetched and decoded off the UI thread.
//! - `demo.rs`: made-up states for headless screenshots and tests.

mod demo;
mod draw;
mod images;
mod nav;

use images::{Images, Size};
use nav::{Grid, Page, Tab};
use std::cell::RefCell;
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Arc;
use tvos_app::{AudioEvent, Event, TextRequest, Tone};
use tvos_encore::audio::{self, SinkCall};
use tvos_encore::catalog::{self, Item, Library};
use tvos_encore::manager::{self, Ask, Config, Manager, Status};
use tvos_encore::oauth;
use tvos_encore::pair::{self, Pairing, Steps};
use tvos_encore::soloist::{Command, Playback};
use tvos_encore::spotify::{self, Catalog, Play, Shelf};
use tvos_encore::ws::{self, News};

slint::include_modules!();

const SEARCHES_KEY: &str = "recent-searches";
/// Set once setting up was finished, or left for later.
const SETUP_DONE_KEY: &str = "setup-done";

/// Search: what was asked, what came, what was asked before.
#[derive(Default)]
pub struct Search {
    pub query: String,
    pub results: Vec<Shelf>,
    pub searching: bool,
    pub error: String,
    pub history: Vec<String>,
}

/// The system keyboard, open for one of these.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Input {
    Key,
    Name,
    Search,
}

/// One step of setting up, as the screen lists it.
#[derive(Debug, Clone, PartialEq)]
pub struct SetupStep {
    pub title: String,
    pub detail: String,
    pub done: bool,
}

pub struct Encore {
    pub app: tvos_app::App,
    pub ui: EncoreWindow,
    pub device_name: String,

    // Soloist.
    pub manager: Option<Manager>,
    pub status: Status,
    pub client: Option<ws::Client>,
    pub playback: Playback,
    pub audio: Option<audio::Server>,
    /// The phone's page, listening, and its address for the QR code.
    pub pairing: Option<Pairing>,
    pub url: String,
    /// Setting a new key while one works.
    pub changing_key: bool,
    /// Setting up: the steps stay on screen, ticked off as the phone
    /// sends each, until the last is done or the viewer leaves it for later.
    pub setup: bool,
    pub warned: bool,

    // Music.
    pub recent: Library,
    pub catalog: Catalog,
    pub catalog_loading: bool,
    pub catalog_error: String,
    pub search: Search,
    /// Songs in Liked Songs, as far as Encore knows.
    pub saved: HashMap<String, bool>,
    pub images: Images,

    // Where the viewer is.
    pub tab: Tab,
    pub on_bar: bool,
    pub bar_focus: usize,
    /// Home, Search and Library each keep their place.
    pub grids: [Grid; 3],
    pub settings_focus: usize,
    pub confirm_forget: bool,
    /// Pages over the tabs, the top one on screen.
    pub pages: Vec<Page>,

    // Spotify's Web API.
    pub web_session: Option<oauth::Session>,
    pub client_id: String,
    pub input: Option<(u32, Input)>,

    /// The clock positions are read at: the wall clock, or, headless, a
    /// fixed one.
    pub now_ms: Option<f64>,
    pub view: draw::View,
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
    let _ = slint::invoke_from_event_loop(move || {
        with(|e| {
            f(e);
            e.draw();
        })
    });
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
    let store = app.local_storage();
    let device_name = store.get_string("device-name").ok().flatten().filter(|n| !n.trim().is_empty()).unwrap_or_else(default_name);
    let recent = store.get_json::<Library>(catalog::RECENT_KEY).ok().flatten().unwrap_or_default();
    let history = store.get_json::<Vec<String>>(SEARCHES_KEY).ok().flatten().unwrap_or_default();
    let client_id = store.get_string(oauth::CLIENT_ID_KEY).ok().flatten().filter(|id| !id.trim().is_empty()).unwrap_or_default();
    let web_session = store.get_json::<oauth::Session>(oauth::SESSION_KEY).unwrap_or_else(|err| {
        log::warn!("encore: the Spotify account couldn't be read: {err}");
        None
    });
    let setup = web_session.is_none() && store.get_string(SETUP_DONE_KEY).ok().flatten().is_none();
    let view = draw::View::new(&ui);
    let encore = Encore {
        app: app.clone(),
        ui: ui.clone_strong(),
        device_name,
        manager: None,
        status: Status::NeedKey,
        client: None,
        playback: Playback::default(),
        audio: None,
        pairing: None,
        url: String::new(),
        changing_key: false,
        setup,
        warned: false,
        recent,
        catalog: Catalog::default(),
        catalog_loading: false,
        catalog_error: String::new(),
        search: Search { history, ..Default::default() },
        saved: HashMap::new(),
        images: Images::default(),
        tab: Tab::Home,
        on_bar: true,
        bar_focus: 0,
        grids: Default::default(),
        settings_focus: 0,
        confirm_forget: false,
        pages: Vec::new(),
        web_session,
        client_id,
        input: None,
        now_ms: None,
        view,
    };
    ENCORE.with(|e| *e.borrow_mut() = Some(encore));

    if tvos_app::headless() {
        // No Soloist, no network: the screens, with made-up states
        // (src/demo.rs).
        with(|e| {
            e.now_ms = Some(0.0);
            e.device_name = "Living room".into();
            e.status(Status::NeedKey);
        });
        app.on_script_step(|step| {
            let mut handled = false;
            with(|e| {
                handled = demo::step(e, step);
                e.draw();
            });
            handled
        });
    } else {
        with(|e| e.start_soloist(&data));
    }

    app.on_event(|event| {
        with(|e| {
            e.event(event);
            e.draw();
        })
    });
    // Where the song is, twice a second, while it shows.
    let ticker = slint::Timer::default();
    ticker.start(slint::TimerMode::Repeated, std::time::Duration::from_millis(500), || with(|e| e.draw_position()));
    with(|e| e.draw());
    ui.show().expect("show the window");
    if let Err(e) = app.run() {
        eprintln!("tvos-encore: {e}");
    }
    with(|e| e.shutdown());
}

impl Encore {
    // -- Soloist ---------------------------------------------------------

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
        self.pairing = None;
        if let Some(mut m) = self.manager.take() {
            m.stop();
        }
        self.audio = None;
    }

    pub fn ask(&self, a: Ask) {
        if let Some(m) = &self.manager {
            m.ask(a);
        }
    }

    pub fn send(&self, c: Command) {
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
            self.open_setup_page();
        } else if self.setup
            && self.web_session.is_none()
            && self.pairing.is_none()
            && matches!(self.status, Status::Downloading { .. } | Status::Starting | Status::Running { .. })
        {
            // Back in the middle of setting up: the phone's steps left.
            self.pair(Steps { key: false, account: true });
        }
        if matches!(self.status, Status::Running { .. }) && !self.catalog.loaded {
            self.load_catalog();
        }
    }

    /// The setup screen's QR code: the key, and the sign-in if not yet.
    fn open_setup_page(&mut self) {
        if !self.pairing.as_ref().is_some_and(|p| p.steps().key) {
            self.pair(Steps { key: true, account: self.web_session.is_none() });
        }
    }

    /// Listen for the phone, asking it for `steps`.
    fn pair(&mut self, steps: Steps) {
        self.pairing = None;
        if tvos_app::headless() {
            self.url = demo::PAIR_URL.into();
            return;
        }
        match Pairing::start(&self.device_name, steps, self.client_id.trim(), |m| post(move |e| e.paired(m))) {
            Ok(p) => {
                self.url = p.url().to_string();
                self.pairing = Some(p);
            }
            Err(err) => {
                log::error!("encore: the phone's page: {err}");
                self.url.clear();
            }
        }
    }

    fn unpair(&mut self) {
        self.pairing = None;
        self.url.clear();
    }

    /// What the phone sent.
    fn paired(&mut self, m: pair::Message) {
        if let Some(key) = m.key {
            self.key(key);
        }
        if let Some(id) = m.client_id.map(|c| c.trim().to_string()).filter(|c| !c.is_empty()) {
            self.save_client_id(id);
        }
        if let Some(code) = m.code {
            self.sign_in(code);
        }
    }

    /// A key, from the phone or the keyboard.
    fn key(&mut self, key: String) {
        if !manager::plausible_key(&key) {
            self.app.flash("That doesn't look like a key", Tone::Warning);
            return;
        }
        self.changing_key = false;
        if self.web_session.is_some() {
            self.unpair();
        }
        // Setting up, the steps on screen say so.
        if !self.setup {
            self.app.flash("Key saved", Tone::Success);
        }
        self.ask(Ask::Key(key));
    }

    pub fn news(&mut self, n: News) {
        match n {
            News::Connected => {
                self.send(Command::GetAuthState);
                self.send(Command::GetState);
                self.send(Command::GetQueue(50));
            }
            News::Event(ev) => {
                use tvos_encore::soloist::Event as E;
                let had_track = self.playback.has_track();
                let old_uri = self.playing_uri();
                let new_queue = matches!(ev, E::TrackChanged { .. } | E::ContextChanged { .. });
                if !self.playback.apply(ev) {
                    return;
                }
                let uri = self.playing_uri();
                if uri != old_uri {
                    self.remember_playing();
                    self.check_saved(&uri);
                }
                if new_queue {
                    self.send(Command::GetQueue(50));
                }
                // A phone picked the TV: show what plays, unless the
                // viewer is somewhere in the app.
                if !had_track && self.playback.has_track() && self.pages.is_empty() && self.on_bar && !self.setup {
                    self.open(Page::now_playing());
                }
                if !self.playback.has_track() {
                    self.pages.retain(|p| !matches!(p, Page::NowPlaying { .. } | Page::Queue { .. }));
                }
            }
            News::Disconnected(why) => log::warn!("encore: Soloist's WebSocket: {why}"),
        }
    }

    pub fn playing_uri(&self) -> String {
        self.playback.item.as_ref().map(|i| i.uri.clone()).unwrap_or_default()
    }

    fn remember_playing(&mut self) {
        let Some(item) = self.playback.item.as_ref().and_then(Item::from_entity) else {
            return;
        };
        self.recent.remember(item);
        if let Err(err) = self.app.local_storage().set_json(catalog::RECENT_KEY, &self.recent) {
            log::warn!("encore: recent music couldn't be saved: {err}");
        }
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
            Event::TextEntered { id, text } => self.text_entered(id, text),
            Event::Stop => self.shutdown(),
            _ => {}
        }
    }

    // -- The keyboard ----------------------------------------------------

    fn keyboard(&mut self, input: Input, request: TextRequest) {
        let id = self.app.text_input(request);
        self.input = Some((id, input));
    }

    pub fn type_key(&mut self) {
        self.keyboard(
            Input::Key,
            TextRequest {
                title: "Soloist key".into(),
                subtitle: "From Spotify for Developers".into(),
                secret: true,
                min_len: 8,
                max_len: 512,
                done_label: "Save".into(),
                ..Default::default()
            },
        );
    }

    pub fn type_search(&mut self) {
        self.keyboard(
            Input::Search,
            TextRequest {
                title: "Search Spotify or paste a link".into(),
                subtitle: "Songs, artists, albums, playlists and podcasts".into(),
                initial: self.search.query.clone(),
                min_len: 1,
                max_len: 512,
                done_label: "Search".into(),
                ..Default::default()
            },
        );
    }

    pub fn type_name(&mut self) {
        self.keyboard(
            Input::Name,
            TextRequest {
                title: "Name on Spotify".into(),
                subtitle: "What phones show".into(),
                initial: self.device_name.clone(),
                max_len: 64,
                done_label: "Save".into(),
                empty_hint: "Empty: this TV's own name".into(),
                ..Default::default()
            },
        );
    }

    pub fn text_entered(&mut self, id: u32, text: Option<String>) {
        let Some((asked, input)) = self.input else { return };
        if asked != id {
            return;
        }
        self.input = None;
        let Some(text) = text else { return };
        match input {
            Input::Key => self.key(text),
            Input::Name => {
                let name = text.trim().to_string();
                let name = if name.is_empty() { default_name() } else { name };
                if name != self.device_name {
                    let _ = self.app.local_storage().set("device-name", name.as_bytes());
                    self.device_name = name.clone();
                    self.ask(Ask::Rename(name));
                }
            }
            Input::Search => match catalog::spotify_uri(&text) {
                Ok(uri) => self.open(Page::detail(Item::from_uri(uri))),
                Err(_) => self.run_search(&text),
            },
        }
    }

    // -- Setting up and settings ----------------------------------------

    pub fn change_key(&mut self) {
        self.changing_key = true;
        self.open_setup_page();
    }

    /// The steps of setting up, in order: each one's title, what it's at,
    /// and whether it's done.
    pub fn setup_steps(&self) -> [SetupStep; 4] {
        let key = self.status != Status::NeedKey && !self.changing_key;
        let app = !self.client_id.trim().is_empty() || self.web_session.is_some();
        let signed_in = self.web_session.is_some();
        let picked = self.playback.logged_in;
        let key_detail = match &self.status {
            Status::NeedKey => "From Spotify for Developers, on the phone's page".to_string(),
            Status::Downloading { bytes } if *bytes > 0 => format!("Saved. Getting Spotify's player, {:.1} MB so far…", *bytes as f64 / 1e6),
            Status::Downloading { .. } => "Saved. Getting Spotify's player…".into(),
            Status::Starting => "Saved. Starting Spotify's player…".into(),
            _ => "Saved".into(),
        };
        let pick_detail = if picked {
            "Done: it plays from the remote now".to_string()
        } else if signed_in && !matches!(self.status, Status::Running { .. }) {
            "Once Spotify's player is ready".into()
        } else {
            "In Spotify on your phone, tap the devices icon and choose it. Only once.".into()
        };
        [
            SetupStep { title: "Your Soloist key".into(), detail: key_detail, done: key },
            SetupStep {
                title: "Your Spotify app".into(),
                detail: if app { "Sent to the TV".into() } else { "Made once on Spotify's site, then sent to the TV".into() },
                done: app,
            },
            SetupStep {
                title: "Sign in to Spotify".into(),
                detail: if signed_in { "Signed in".into() } else { "For Home, search and your library".into() },
                done: signed_in,
            },
            SetupStep { title: format!("Pick “{}” in Spotify", self.device_name), detail: pick_detail, done: picked },
        ]
    }

    /// Setting up is over, done or left for later: Home.
    pub fn finish_setup(&mut self) {
        self.setup = false;
        if self.status != Status::NeedKey && self.web_session.is_some() {
            self.unpair();
        }
        if let Err(err) = self.app.local_storage().set(SETUP_DONE_KEY, b"1") {
            log::warn!("encore: setting up couldn't be marked done: {err}");
        }
        self.pages.retain(|p| !matches!(p, Page::Account));
        self.tab = Tab::Home;
        self.on_bar = true;
        self.bar_focus = 0;
    }

    pub fn forget(&mut self) {
        self.confirm_forget = false;
        self.unpair();
        self.app.flash("The account was forgotten", Tone::Info);
        self.recent = Library::default();
        self.catalog = Catalog::default();
        self.search = Search::default();
        self.web_session = None;
        self.pages.clear();
        self.images.clear();
        self.tab = Tab::Home;
        self.on_bar = true;
        self.bar_focus = 0;
        let store = self.app.local_storage();
        self.client_id.clear();
        self.setup = true;
        for key in [catalog::RECENT_KEY, oauth::SESSION_KEY, oauth::CLIENT_ID_KEY, SEARCHES_KEY, SETUP_DONE_KEY] {
            if let Err(err) = store.remove(key) {
                log::warn!("encore: {key} couldn't be removed: {err}");
            }
        }
        self.ask(Ask::Forget);
        if self.manager.is_none() {
            // Headless: nothing else will say so.
            self.status(Status::NeedKey);
        }
    }

    // -- Spotify's Web API ---------------------------------------------

    /// Sign in, or out.
    pub fn spotify_account(&mut self) {
        if self.web_session.take().is_some() {
            self.catalog = Catalog::default();
            self.search.results.clear();
            if let Err(err) = self.app.local_storage().remove(oauth::SESSION_KEY) {
                log::warn!("encore: the sign-out couldn't be saved: {err}");
            }
            self.app.flash("Signed out of Spotify", Tone::Info);
            return;
        }
        if !self.pairing.as_ref().is_some_and(|p| p.steps().account) {
            self.pair(Steps { key: false, account: true });
        }
        self.open(Page::Account);
    }

    /// The user's own Spotify app, from the phone: kept for signing in
    /// again later.
    fn save_client_id(&mut self, id: String) {
        if id == self.client_id {
            return;
        }
        if let Err(err) = self.app.local_storage().set(oauth::CLIENT_ID_KEY, id.as_bytes()) {
            log::warn!("encore: the client ID couldn't be saved: {err}");
        }
        self.client_id = id;
    }

    /// The phone's sign-in code, for a session.
    fn sign_in(&mut self, code: String) {
        let Some(verifier) = self.pairing.as_ref().map(|p| p.verifier().to_string()) else { return };
        let client_id = self.client_id.trim().to_string();
        std::thread::spawn(move || {
            let result = oauth::exchange(&client_id, &verifier, &code);
            post(move |e| match result {
                Ok(session) => {
                    e.pages.retain(|p| !matches!(p, Page::Account));
                    if e.status != Status::NeedKey {
                        e.unpair();
                    }
                    e.save_web_session(session);
                    if !e.setup {
                        e.app.flash("Signed in to Spotify", Tone::Success);
                    }
                    e.load_catalog();
                }
                Err(err) => {
                    log::warn!("encore: Spotify sign-in failed: {err}");
                    e.app.flash("Spotify sign-in failed: try again from the phone", Tone::Warning);
                }
            });
        });
    }

    fn save_web_session(&mut self, session: oauth::Session) {
        if let Err(err) = self.app.local_storage().set_json(oauth::SESSION_KEY, &session) {
            log::warn!("encore: the Spotify session couldn't be saved: {err}");
        }
        self.web_session = Some(session);
    }

    /// Ask Spotify's Web API off the UI thread (refreshing the session
    /// first if it's old), then `done` on it. Nothing headless.
    pub fn web<T: Send + 'static>(
        &self,
        job: impl FnOnce(&spotify::Api) -> Result<T, String> + Send + 'static,
        done: impl FnOnce(&mut Encore, Result<T, String>) + Send + 'static,
    ) {
        let Some(session) = self.web_session.clone() else { return };
        if tvos_app::headless() {
            return;
        }
        std::thread::spawn(move || {
            let (session, refreshed) = if session.expired() {
                match oauth::refresh(&session) {
                    Ok(s) => (s, true),
                    Err(err) => return post(move |e| done(e, Err(err))),
                }
            } else {
                (session, false)
            };
            let result = job(&spotify::Api::new(session.clone()));
            post(move |e| {
                if refreshed {
                    e.save_web_session(session);
                }
                done(e, result)
            });
        });
    }

    pub fn load_catalog(&mut self) {
        if self.web_session.is_none() || self.catalog_loading {
            return;
        }
        self.catalog_loading = true;
        self.web(
            |api| api.catalog(),
            |e, r| {
                e.catalog_loading = false;
                match r {
                    Ok(c) => {
                        e.catalog = c;
                        e.catalog_error.clear();
                    }
                    Err(err) => {
                        log::warn!("encore: your music couldn't load: {err}");
                        e.catalog_error = catalog_error(&err).into();
                    }
                }
            },
        );
    }

    pub fn run_search(&mut self, query: &str) {
        let query = query.trim().to_string();
        if query.is_empty() {
            return;
        }
        self.search.history.retain(|q| !q.eq_ignore_ascii_case(&query));
        self.search.history.insert(0, query.clone());
        self.search.history.truncate(8);
        let _ = self.app.local_storage().set_json(SEARCHES_KEY, &self.search.history);
        self.search.query = query.clone();
        self.search.error.clear();
        self.search.searching = true;
        self.search.results.clear();
        if tvos_app::headless() {
            return self.found(Ok(demo::search(&query)));
        }
        self.web(move |api| api.search(&query), |e, r| e.found(r));
    }

    fn found(&mut self, r: Result<Vec<Shelf>, String>) {
        self.search.searching = false;
        match r {
            Ok(shelves) => {
                self.search.results = shelves;
                // Straight to the first result.
                if self.tab == Tab::Search && !self.search.results.is_empty() && self.pages.is_empty() {
                    self.on_bar = false;
                    self.grids[Tab::Search as usize] = Grid { row: 1, ..Default::default() };
                }
            }
            Err(err) => {
                log::warn!("encore: Spotify search: {err}");
                self.search.error = "Search didn't work. Check the TV's connection and try again.".into();
            }
        }
    }

    /// Put `item` in the library or take it out: Liked Songs for a song,
    /// following for an artist, saved for the rest.
    pub fn toggle_saved(&mut self, item: &Item) {
        if self.web_session.is_none() {
            return self.spotify_account();
        }
        let now = !self.saved.get(&item.uri).copied().unwrap_or(false);
        self.saved.insert(item.uri.clone(), now);
        let said = match (item.kind.as_str(), now) {
            ("track", true) => "Added to Liked Songs".to_string(),
            ("track", false) => "Removed from Liked Songs".to_string(),
            ("artist", true) => format!("Following {}", item.title),
            ("artist", false) => format!("Unfollowed {}", item.title),
            (_, true) => "Saved to your library".to_string(),
            (_, false) => "Removed from your library".to_string(),
        };
        self.app.flash(said, Tone::Success);
        let uri = item.uri.clone();
        self.web(
            {
                let uri = uri.clone();
                move |api| api.set_saved(&uri, now)
            },
            move |e, r| {
                if let Err(err) = r {
                    log::warn!("encore: the library: {err}");
                    e.saved.insert(uri, !now);
                    e.app.flash("Your library couldn't change", Tone::Warning);
                }
            },
        );
    }

    /// Ask, once, whether `uri` is in the library.
    pub fn check_saved(&mut self, uri: &str) {
        if !uri.starts_with("spotify:") || self.saved.contains_key(uri) {
            return;
        }
        let uri = uri.to_string();
        self.web(
            {
                let uri = uri.clone();
                move |api| api.saved(&[&uri])
            },
            move |e, r| {
                if let Some(saved) = r.ok().and_then(|v| v.first().copied()) {
                    e.saved.insert(uri, saved);
                }
            },
        );
    }

    /// Start music on the TV: through the Web API, in its context, when
    /// the TV is one of the signed-in account's devices; Soloist alone
    /// otherwise (`fallback`, a URI Soloist plays).
    pub fn play(&mut self, play: Play, fallback: String, shuffle: bool) {
        if !self.playback.logged_in && !tvos_app::headless() {
            self.app.flash(format!("Pick “{}” once in Spotify on your phone first", self.device_name), Tone::Warning);
            return;
        }
        log::info!("encore: {play:?}");
        let soloist = move |e: &mut Encore| {
            if !e.playback.active {
                e.send(Command::Activate);
            }
            e.send(Command::PlayUri(fallback));
            e.send(Command::SetShuffle(shuffle));
        };
        if self.web_session.is_none() || tvos_app::headless() {
            soloist(self);
        } else {
            let name = self.device_name.clone();
            self.web(
                move |api| api.play_on(&name, &play),
                move |e, r| match r {
                    Ok(()) => e.send(Command::SetShuffle(shuffle)),
                    Err(err) => {
                        log::info!("encore: playing through Soloist alone: {err}");
                        soloist(e);
                    }
                },
            );
        }
        self.open(Page::now_playing());
    }

    pub fn add_to_queue(&mut self, item: &Item) {
        if item.queueable() {
            self.send(Command::AddToQueue(item.uri.clone()));
            self.app.flash(format!("“{}” is up next", item.title), Tone::Success);
        }
    }

    // -- Pictures ------------------------------------------------------

    /// A picture, fetched if it isn't here yet.
    pub fn picture(&mut self, url: &str, size: Size) -> Option<images::Picture> {
        let p = self.images.want(url, size);
        if !tvos_app::headless() {
            for (url, size) in self.images.start() {
                std::thread::spawn(move || {
                    let r = images::fetch(&url, size);
                    post(move |e| e.images.finished((url, size), r));
                });
            }
        }
        p
    }

    pub fn now(&self) -> f64 {
        self.now_ms.unwrap_or_else(|| std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap_or_default().as_secs_f64() * 1000.0)
    }
}

/// Why Home and Library are empty, for the viewer: an account Spotify
/// won't let use the household's app says how to fix it.
pub fn catalog_error(err: &str) -> &'static str {
    if err == spotify::NOT_LISTED {
        "Spotify won't let this account use your Spotify app yet. On Spotify for Developers, open your app, Settings, User Management, add this account's email, then sign in again."
    } else {
        "Your music couldn't load. Check the TV's connection, then open Home again."
    }
}

pub fn expiry_text(days: i64) -> String {
    if days <= 0 {
        "Spotify's player is out of date and can't update: connect the TV to the internet.".into()
    } else {
        format!("Spotify's player stops working in {days} days unless it updates: keep the TV online.")
    }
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
