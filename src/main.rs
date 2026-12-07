//! Encore: the TV as a Spotify Connect speaker. Spotify's own headless
//! player, Soloist, runs as Encore's child (downloaded from Spotify, see
//! update.rs); the viewer picks the TV in the Spotify app on their phone,
//! and Encore shows what plays, driving Soloist over its WebSocket API.
//! Soloist's sound reaches the system player through our libpulse
//! (pulse/) and the bridge (bridge.rs).

slint::include_modules!();

mod art;
mod bridge;
mod daemon;
mod demo;
mod recent;
mod setup;
mod soloist;
mod update;
mod ws;

use bridge::{Ask, Bridge};
use serde_json::json;
use slint::{ComponentHandle, Model, ModelRc, Timer, TimerMode, VecModel};
use soloist::{Incoming, Options, Position, Repeat, Status, Track};
use std::cell::RefCell;
use std::collections::HashMap;
use std::net::SocketAddr;
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::Arc;
use std::time::Duration;
use tvos_app::{Action, App, AudioEvent, Event};

/// How the message line reads.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Tone {
    Info,
    Warning,
    Error,
}

/// The controls fade when left alone this long.
const CONTROLS_FADE: Duration = Duration::from_secs(5);
/// Ambient mode after this long without a key.
const AMBIENT_AFTER: Duration = Duration::from_secs(180);
/// A press shorter than this skips; held, it seeks.
const HOLD: Duration = Duration::from_millis(350);
const SEEK_STEP_MS: u64 = 5_000;
const JUMP_MS: u64 = 15_000;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Phase {
    /// No key yet (or it was refused): the setup page.
    Setup,
    /// Soloist is being fetched or started.
    Starting,
    /// Running, nothing playing here.
    Ready,
    Playing,
}

enum Link {
    None,
    Live(ws::Ws),
    /// Headless: each command is a short synchronous exchange.
    Headless(SocketAddr),
}

pub struct Encore {
    app: App,
    ui: slint::Weak<EncoreWindow>,
    data: PathBuf,
    store: Arc<update::Store>,
    key: Option<String>,
    device: String,
    pub phase: Phase,
    setup: Option<setup::Server>,
    setup_url: String,
    qr: Option<slint::Image>,
    pub download: Option<f32>,
    daemon: Option<daemon::Daemon>,
    /// Counts launches: news from an older one is ignored.
    epoch: u64,
    retries: u32,
    link: Link,
    bridge: Option<Arc<Bridge>>,
    logged_in: bool,
    active: bool,
    status: Status,
    track: Option<Track>,
    context: Option<soloist::Context>,
    position: Position,
    options: Options,
    queue: Vec<Track>,
    message: Option<(String, Tone)>,
    controls_visible: bool,
    on_controls: bool,
    control: i32,
    queue_open: bool,
    queue_focus: usize,
    ambient: bool,
    drift: u32,
    /// Seeking with a held arrow: where to.
    scrub: Option<u64>,
    /// An arrow was pressed: skip unless it is held.
    pressed: Option<Action>,
    art_url: Option<String>,
    art_front_a: bool,
    thumbs: HashMap<String, slint::Image>,
    recents: recent::Recents,
    pending_play: Option<String>,
    fade: Timer,
    idle: Timer,
    hold: Timer,
    scrub_done: Timer,
    tick: Timer,
    m_queue: Rc<VecModel<QueueTile>>,
}

thread_local! {
    static ENCORE: RefCell<Option<Encore>> = const { RefCell::new(None) };
}

pub fn with(f: impl FnOnce(&mut Encore)) {
    ENCORE.with(|s| {
        if let Some(s) = s.borrow_mut().as_mut() {
            f(s);
            s.sync();
        }
    });
}

/// Run `f` on the app's state from any thread (on the UI thread, later).
pub fn later(f: impl FnOnce(&mut Encore) + Send + 'static) {
    let _ = slint::invoke_from_event_loop(move || with(f));
}

fn device_name() -> String {
    let host = std::fs::read_to_string("/proc/sys/kernel/hostname").unwrap_or_default();
    let host = host.trim();
    if host.is_empty() || host.eq_ignore_ascii_case("tvos") || host.eq_ignore_ascii_case("localhost") {
        return "TV".into();
    }
    let mut c = host.chars();
    c.next().map(|f| f.to_uppercase().collect::<String>() + c.as_str()).unwrap_or_else(|| "TV".into())
}

/// The app's own folder: bin/.., where lib/ and share/ are.
fn app_dir() -> Option<PathBuf> {
    Some(std::env::current_exe().ok()?.parent()?.parent()?.to_path_buf())
}

fn main() {
    let app = match tvos_app::start() {
        Ok(a) => a,
        Err(e) => {
            log::error!("{e}");
            std::process::exit(2);
        }
    };
    let ui = EncoreWindow::new().expect("window");
    ui.set_reduce_motion(app.preferences().reduce_motion);
    let m_queue = Rc::new(VecModel::default());
    ui.set_queue(ModelRc::from(m_queue.clone()));
    let data = app.data_dir().to_path_buf();
    let headless = tvos_app::headless();
    let device = if headless { "Living room".to_string() } else { device_name() };
    ui.set_device_name(device.clone().into());
    let encore = Encore {
        app: app.clone(),
        ui: ui.as_weak(),
        store: Arc::new(update::Store::new(data.join("soloist"))),
        key: setup::load_key(&data.join("key")),
        recents: recent::Recents::load(&data),
        data,
        device,
        phase: Phase::Starting,
        setup: None,
        setup_url: String::new(),
        qr: None,
        download: None,
        daemon: None,
        epoch: 0,
        retries: 0,
        link: Link::None,
        bridge: None,
        logged_in: false,
        active: false,
        status: Status::Idle,
        track: None,
        context: None,
        position: Position::default(),
        options: Options::default(),
        queue: Vec::new(),
        message: None,
        controls_visible: true,
        on_controls: false,
        control: 2,
        queue_open: false,
        queue_focus: 0,
        ambient: false,
        drift: 0,
        scrub: None,
        pressed: None,
        art_url: None,
        art_front_a: true,
        thumbs: HashMap::new(),
        pending_play: None,
        fade: Timer::default(),
        idle: Timer::default(),
        hold: Timer::default(),
        scrub_done: Timer::default(),
        tick: Timer::default(),
        m_queue,
    };
    ENCORE.with(|s| *s.borrow_mut() = Some(encore));
    app.on_event(|e| with(|s| s.event(e)));
    if headless {
        // Made-up states and a fake Soloist for pictures: never Spotify.
        app.on_script_step(|step| {
            let mut known = false;
            with(|s| known = demo::step(s, step));
            known
        });
    }
    ui.show().expect("show");
    if let Err(e) = app.run() {
        log::error!("{e}");
    }
}

impl Encore {
    fn event(&mut self, e: Event) {
        match e {
            Event::Open(uri) => {
                if let Some(u) = uri.as_deref().and_then(recent::play_uri) {
                    self.pending_play = Some(u.to_string());
                }
                if self.epoch == 0 {
                    self.begin();
                }
                self.play_pending();
            }
            Event::Action { action, repeat } => self.action(action, repeat),
            Event::Preferences(p) => {
                if let Some(ui) = self.ui.upgrade() {
                    ui.set_reduce_motion(p.reduce_motion);
                }
            }
            Event::Audio(AudioEvent::Started { path }) => {
                if let Some(b) = &self.bridge {
                    b.started(path);
                }
            }
            Event::Audio(AudioEvent::Ended { error }) => {
                if let Some(e) = &error {
                    self.say(format!("No sound: {e}"), Tone::Error);
                }
                if let Some(b) = &self.bridge {
                    b.ended(error);
                }
            }
            Event::Stop => self.shutdown(),
            _ => {}
        }
    }

    /// First open: set up, or fetch and start Soloist.
    fn begin(&mut self) {
        self.epoch = 1;
        self.tick.start(TimerMode::Repeated, Duration::from_millis(250), || with(|s| s.ticked()));
        self.idle_again();
        if !self.app.has_feature(tvos_app::audio::FEATURE) {
            self.say("Update TV OS to hear Encore", Tone::Error);
        }
        if self.key.is_none() {
            self.to_setup();
        }
        if tvos_app::headless() {
            // Never Spotify's network nor a real Soloist: demo steps.
            return;
        }
        self.publish();
        self.ensure_soloist();
    }

    fn shutdown(&mut self) {
        self.link = Link::None;
        if let Some(mut d) = self.daemon.take() {
            d.stop();
        }
        if let Some(b) = self.bridge.take() {
            b.close();
        }
        self.setup = None;
        self.app.audio_stop();
    }

    pub fn say(&mut self, text: impl Into<String>, tone: Tone) {
        self.message = Some((text.into(), tone));
    }

    fn to_setup(&mut self) {
        self.phase = Phase::Setup;
        if self.setup.is_some() || tvos_app::headless() {
            return;
        }
        let Some(ip) = setup::lan_ip() else {
            self.say("Connect the TV to your network to set up Encore", Tone::Warning);
            return;
        };
        let device = self.device.clone();
        match setup::Server::start(ip, 0, &device, |key| later(move |s| s.key_given(key))) {
            Ok(server) => {
                self.show_setup_url(server.url.clone());
                self.setup = Some(server);
            }
            Err(e) => self.say(format!("The setup page couldn't start ({e})"), Tone::Error),
        }
    }

    pub fn show_setup_url(&mut self, url: String) {
        let scale = self.ui.upgrade().map_or(1.0, |u| u.window().scale_factor());
        // 480 logical pixels, a whole number of physical pixels per module.
        let modules = qrcode::QrCode::new(url.as_bytes()).map_or(41, |c| c.width() as u32) + 8;
        let px = ((480.0 * scale) as u32 / modules).max(1);
        self.qr = setup::qr(&url, px).map(|(rgb, side)| {
            slint::Image::from_rgb8(slint::SharedPixelBuffer::clone_from_slice(&rgb, side, side))
        });
        self.setup_url = url;
    }

    pub fn key_given(&mut self, key: String) {
        if let Err(e) = setup::save_key(&self.data.join("key"), &key) {
            self.say(format!("The key couldn't be kept ({e})"), Tone::Error);
            return;
        }
        self.key = Some(key);
        self.setup = None;
        self.message = None;
        self.phase = Phase::Starting;
        self.retries = 0;
        if !tvos_app::headless() {
            self.ensure_soloist();
        }
    }

    /// Download Soloist if it is missing or due a check, then launch it.
    fn ensure_soloist(&mut self) {
        let now = update::now();
        if !self.store.due(now) {
            self.warn_expiry(now);
            self.launch();
            return;
        }
        let have = self.store.binary().is_some();
        if !have {
            self.download = Some(0.0);
        }
        let store = self.store.clone();
        std::thread::spawn(move || {
            let mut last = 0.0f32;
            let r = store.update(update::now(), |etag| {
                update::download(etag, |got, total| {
                    let p = total.map_or(0.0, |t| got as f32 / t.max(1) as f32);
                    if !have && p - last >= 0.01 {
                        last = p;
                        later(move |s| s.download = Some(p));
                    }
                })
            });
            later(move |s| s.soloist_checked(r));
        });
    }

    fn soloist_checked(&mut self, r: Result<update::Outcome, String>) {
        self.download = None;
        match (r, self.store.binary().is_some()) {
            (r, false) => {
                let e = r.err().unwrap_or_else(|| "nothing was installed".into());
                self.say(format!("Spotify's player couldn't be downloaded: {e}"), Tone::Error);
                // Again in a minute.
                Timer::single_shot(Duration::from_secs(60), || with(|s| s.ensure_soloist()));
            }
            (r, true) => {
                if let Err(e) = r {
                    log::warn!("Soloist update: {e}");
                }
                self.warn_expiry(update::now());
                if self.daemon.is_none() {
                    self.launch();
                }
            }
        }
    }

    fn warn_expiry(&mut self, now: u64) {
        if let Some(days) = self.store.expiring(now) {
            self.say(format!("Spotify's player stops working in {days} days: connect the TV to the internet to update it"), Tone::Warning);
        }
    }

    /// Start Soloist with the bridge listening, then connect to it.
    fn launch(&mut self) {
        let (Some(key), Some(binary)) = (self.key.clone(), self.store.binary()) else { return };
        if self.phase == Phase::Setup {
            return;
        }
        self.epoch += 1;
        let epoch = self.epoch;
        let socket = self.data.join("audio.sock");
        if self.bridge.is_none() {
            match Bridge::listen(&socket, |ask| later(move |s| s.ask(ask))) {
                Ok(b) => self.bridge = Some(b),
                Err(e) => log::warn!("sound bridge: {e}"),
            }
        }
        let app = app_dir();
        let paths = daemon::Paths {
            binary,
            data: self.data.join("soloist-data"),
            cache: self.data.join("soloist-cache"),
            lib: app.as_ref().map(|a| a.join("lib")).filter(|l| l.exists()),
            certs: app.as_ref().map(|a| a.join("share/cacert.pem")).filter(|c| c.exists()),
            audio_socket: socket,
            log: self.data.join("soloist.log"),
        };
        let device = self.device.clone();
        std::thread::spawn(move || {
            let r = daemon::Daemon::start(&paths, &key, &device, 60, |line| log::info!("soloist: {line}"));
            later(move |s| s.launched(epoch, r));
        });
    }

    fn launched(&mut self, epoch: u64, r: Result<daemon::Daemon, daemon::Exit>) {
        if epoch != self.epoch {
            return;
        }
        match r {
            Ok(d) => {
                let addr = d.ws;
                self.daemon = Some(d);
                self.connect(addr);
            }
            Err(e) => self.soloist_ended(e),
        }
    }

    fn connect(&mut self, addr: SocketAddr) {
        let epoch = self.epoch;
        self.link = Link::Live(ws::connect(addr, move |ev| later(move |s| s.ws_event(epoch, ev))));
    }

    fn ws_event(&mut self, epoch: u64, ev: ws::WsEvent) {
        if epoch != self.epoch {
            return;
        }
        match ev {
            ws::WsEvent::Message(m) => self.apply(m),
            ws::WsEvent::Closed(why) => {
                log::warn!("Soloist's connection: {why}");
                self.link = Link::None;
                // Still running: connect again.
                if let Some(addr) = self.daemon.as_ref().map(|d| d.ws) {
                    Timer::single_shot(Duration::from_secs(1), move || {
                        with(|s| {
                            if s.epoch == epoch && matches!(s.link, Link::None) && s.daemon.is_some() {
                                s.connect(addr);
                            }
                        })
                    });
                }
            }
        }
    }

    pub fn soloist_ended(&mut self, e: daemon::Exit) {
        self.daemon = None;
        self.link = Link::None;
        self.active = false;
        match e {
            daemon::Exit::Expired => {
                self.say("Updating Spotify's player…", Tone::Info);
                // Ask again whatever the ETag says.
                let _ = std::fs::remove_file(self.data.join("soloist/meta.json"));
                self.ensure_soloist();
            }
            daemon::Exit::KeyRefused => {
                let _ = std::fs::remove_file(self.data.join("key"));
                self.key = None;
                self.say("Spotify refused the key: scan the code to enter another", Tone::Error);
                self.to_setup();
            }
            daemon::Exit::Failed(why) => {
                log::warn!("{why}");
                self.retries += 1;
                if self.retries > 5 {
                    self.say(format!("Spotify's player keeps stopping: {why}"), Tone::Error);
                    return;
                }
                self.say("Spotify's player stopped: starting it again…", Tone::Warning);
                let delay = Duration::from_secs(2u64.pow(self.retries.min(5)));
                Timer::single_shot(delay, || with(|s| s.launch()));
            }
        }
    }

    fn ask(&mut self, a: Ask) {
        match a {
            Ask::Start { rate, channels } => self.app.audio_start(rate, channels),
            Ask::Pause => self.app.audio_pause(),
            Ask::Resume => self.app.audio_resume(),
            Ask::Stop => self.app.audio_stop(),
        }
    }

    /// Every quarter second: the progress, Soloist still running.
    fn ticked(&mut self) {
        if let Some(d) = self.daemon.as_mut() {
            if let Some(e) = d.ended(&self.data.join("soloist.log")) {
                self.soloist_ended(e);
            }
        }
    }
}

// What Soloist says, and what Encore asks it.
impl Encore {
    pub fn apply(&mut self, m: Incoming) {
        match m {
            Incoming::Auth { logged_in, is_active, device_name } => {
                self.logged_in = logged_in;
                self.active = is_active;
                if !device_name.is_empty() {
                    self.device = device_name;
                }
                if self.phase == Phase::Starting {
                    self.phase = Phase::Ready;
                    self.retries = 0;
                    if self.message.as_ref().is_some_and(|(_, t)| *t != Tone::Error) {
                        self.message = None;
                    }
                }
                self.play_pending();
            }
            Incoming::State { status, track, context, position, volume: _, is_active, options } => {
                self.status = status;
                self.active = is_active;
                self.context = context;
                self.options = options;
                if let Some(p) = position {
                    self.position = p;
                }
                self.set_track(track);
            }
            Incoming::TrackChanged(t) => self.set_track(t),
            Incoming::PlaybackChanged(s) => {
                // Where it is, frozen at the change and moving again from now.
                let now = self.now_ms();
                self.position = Position {
                    position_ms: self.position.at(now, self.status == Status::Playing),
                    timestamp_ms: now,
                    speed: self.position.speed,
                };
                self.status = s;
            }
            Incoming::DeviceChanged { is_active } => {
                if let Some(a) = is_active {
                    self.active = a;
                }
                self.send(soloist::simple("get_state"));
            }
            Incoming::ContextChanged(c) => {
                self.context = c;
                self.remember();
            }
            Incoming::OptionsChanged(o) => self.options = o,
            Incoming::Position(p) => {
                if self.scrub.is_none() {
                    self.position = p;
                }
            }
            Incoming::Queue(q) => {
                self.queue = q;
                self.queue_focus = self.queue_focus.min(self.queue.len().saturating_sub(1));
                self.load_thumbs();
            }
            Incoming::Error(e) => {
                log::warn!("Soloist: {e}");
                if e.contains("auth") {
                    self.say(format!("Choose “{}” in the Spotify app first", self.device), Tone::Warning);
                }
            }
            Incoming::Volume(_) | Incoming::CommandResult(_) | Incoming::Other(_) => {}
        }
        if self.phase == Phase::Ready || self.phase == Phase::Playing {
            let playing = self.active && self.track.is_some();
            self.phase = if playing { Phase::Playing } else { Phase::Ready };
            if !playing {
                self.queue_open = false;
                self.ambient = false;
            }
        }
    }

    fn set_track(&mut self, t: Option<Track>) {
        let changed = t.as_ref().map(|t| &t.uri) != self.track.as_ref().map(|t| &t.uri);
        let art = t.as_ref().and_then(|t| t.cover.clone());
        self.track = t;
        if art != self.art_url {
            self.art_url = art.clone();
            if let Some(url) = art {
                self.load_art(url);
            }
        }
        if changed {
            self.remember();
        }
    }

    pub fn now_ms(&self) -> u64 {
        if tvos_app::headless() {
            // Pictures don't depend on the time.
            return self.position.timestamp_ms;
        }
        std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_millis() as u64)
    }

    fn position_ms(&self) -> u64 {
        let p = self.position.at(self.now_ms(), self.status == Status::Playing);
        self.track.as_ref().map_or(p, |t| if t.duration_ms > 0 { p.min(t.duration_ms) } else { p })
    }

    pub fn send(&mut self, command: String) {
        match &self.link {
            Link::Live(ws) => ws.send(command),
            Link::Headless(addr) => match ws::exchange(*addr, &[command], Duration::from_millis(150), Duration::from_secs(2)) {
                Ok(ms) => ms.into_iter().for_each(|m| self.apply(m)),
                Err(e) => log::warn!("fake Soloist: {e}"),
            },
            Link::None => {}
        }
    }

    /// Headless: a fake Soloist at `addr` (tests/render.rs).
    pub fn link_headless(&mut self, addr: SocketAddr) {
        self.link = Link::Headless(addr);
        self.phase = Phase::Starting;
        match ws::exchange(addr, &ws::hello(), Duration::from_millis(150), Duration::from_secs(2)) {
            Ok(ms) => ms.into_iter().for_each(|m| self.apply(m)),
            Err(e) => self.say(format!("fake Soloist: {e}"), Tone::Error),
        }
    }

    fn play_pending(&mut self) {
        if matches!(self.link, Link::None) || !self.logged_in {
            if self.pending_play.is_some() && self.phase == Phase::Ready {
                self.say(format!("Choose “{}” in the Spotify app once to sign in", self.device), Tone::Info);
            }
            return;
        }
        if let Some(uri) = self.pending_play.take() {
            self.send(soloist::simple("activate"));
            self.send(soloist::command("play", json!({ "uri": uri })));
        }
    }

    fn toggle(&mut self) {
        let playing = self.status == Status::Playing;
        // At once on screen; Soloist confirms.
        let now = self.now_ms();
        self.position = Position { position_ms: self.position_ms(), timestamp_ms: now, speed: self.position.speed };
        self.status = if playing { Status::Paused } else { Status::Playing };
        self.send(soloist::simple(if playing { "pause" } else { "play" }));
    }

    fn seek_to(&mut self, ms: u64) {
        let ms = self.track.as_ref().map_or(ms, |t| ms.min(t.duration_ms.saturating_sub(1000)));
        self.position = Position { position_ms: ms, timestamp_ms: self.now_ms(), speed: self.position.speed };
        self.send(soloist::command("seek", json!({ "position_ms": ms })));
    }

    fn control_pressed(&mut self, c: i32) {
        match c {
            0 => {
                let on = !self.options.shuffle;
                self.options.shuffle = on;
                self.send(soloist::command("set_shuffle", json!({ "enabled": on })));
            }
            1 => self.send(soloist::simple("skip_prev")),
            2 => self.toggle(),
            3 => self.send(soloist::simple("skip_next")),
            4 => {
                // Off, all, one, off.
                let next = match self.options.repeat {
                    Repeat::Off => Repeat::Context,
                    Repeat::Context => Repeat::Track,
                    Repeat::Track => Repeat::Off,
                };
                self.options.repeat = next;
                self.send(soloist::command("set_repeat_context", json!({ "enabled": next == Repeat::Context })));
                self.send(soloist::command("set_repeat_track", json!({ "enabled": next == Repeat::Track })));
            }
            _ => {}
        }
    }

    fn idle_again(&mut self) {
        self.controls_visible = true;
        self.fade.start(TimerMode::SingleShot, CONTROLS_FADE, || {
            with(|s| {
                if !s.on_controls && !s.queue_open && s.scrub.is_none() {
                    s.controls_visible = false;
                }
            })
        });
        self.idle.start(TimerMode::SingleShot, AMBIENT_AFTER, || with(|s| s.go_ambient()));
    }

    pub fn go_ambient(&mut self) {
        if self.phase == Phase::Playing {
            self.ambient = true;
            self.queue_open = false;
            self.on_controls = false;
            self.drift_on();
        }
    }

    fn drift_on(&mut self) {
        self.drift += 1;
        if !self.ambient || tvos_app::headless() {
            return;
        }
        Timer::single_shot(Duration::from_secs(20), || with(|s| s.drift_on()));
    }

    fn action(&mut self, a: Action, repeat: bool) {
        if self.ambient {
            // Any key wakes it, and does nothing else.
            self.ambient = false;
            self.idle_again();
            return;
        }
        let shown = self.controls_visible;
        self.idle_again();
        match self.phase {
            Phase::Setup | Phase::Starting | Phase::Ready => {
                if a == Action::Back {
                    self.app.close();
                }
            }
            Phase::Playing if self.queue_open => match a {
                Action::Left => self.queue_focus = self.queue_focus.saturating_sub(1),
                Action::Right => self.queue_focus = (self.queue_focus + 1).min(self.queue.len().saturating_sub(1)),
                Action::Up | Action::Back => self.queue_open = false,
                Action::PlayPause | Action::Ok => self.toggle(),
                _ => {}
            },
            Phase::Playing if self.on_controls => match a {
                Action::Left => self.control = (self.control - 1).max(0),
                Action::Right => self.control = (self.control + 1).min(4),
                Action::Ok => self.control_pressed(self.control),
                Action::PlayPause => self.toggle(),
                Action::Down | Action::Back => self.on_controls = false,
                _ => {}
            },
            Phase::Playing => match a {
                Action::Ok | Action::PlayPause | Action::Play | Action::Pause => {
                    let playing = self.status == Status::Playing;
                    if a == Action::Ok || a == Action::PlayPause || (a == Action::Play) != playing {
                        self.toggle();
                    }
                }
                Action::Left | Action::Right if !repeat => {
                    // A press skips, a hold seeks: wait to know which.
                    self.pressed = Some(a);
                    self.hold.start(TimerMode::SingleShot, HOLD, || {
                        with(|s| {
                            if let Some(a) = s.pressed.take() {
                                s.send(soloist::simple(if a == Action::Left { "skip_prev" } else { "skip_next" }));
                            }
                        })
                    });
                }
                Action::Left | Action::Right => {
                    self.pressed = None;
                    self.hold.stop();
                    let from = self.scrub.unwrap_or_else(|| self.position_ms());
                    let to = if a == Action::Left { from.saturating_sub(SEEK_STEP_MS) } else { from + SEEK_STEP_MS };
                    let to = self.track.as_ref().map_or(to, |t| to.min(t.duration_ms));
                    self.scrub = Some(to);
                    // Let go: seek there.
                    self.scrub_done.start(TimerMode::SingleShot, HOLD, || {
                        with(|s| {
                            if let Some(to) = s.scrub.take() {
                                s.seek_to(to);
                            }
                        })
                    });
                }
                Action::FastForward => self.seek_to(self.position_ms() + JUMP_MS),
                Action::Rewind => self.seek_to(self.position_ms().saturating_sub(JUMP_MS)),
                Action::Down => {
                    self.queue_open = true;
                    self.queue_focus = 0;
                }
                Action::Up => {
                    self.on_controls = true;
                    self.control = 2;
                }
                Action::Back => {
                    if shown {
                        self.controls_visible = false;
                        self.fade.stop();
                    } else {
                        self.app.close();
                    }
                }
                _ => {}
            },
        }
    }
}

// Pictures, Home's row, and the screen.
impl Encore {
    /// The cover and its backdrop, into the layer not shown; then shown.
    fn load_art(&mut self, url: String) {
        let make = move || -> Option<(art::Pixels, art::Pixels)> {
            let img = art::load(&url).map_err(|e| log::warn!("cover: {e}")).ok()?;
            Some((art::buffer(&art::square(&img, art::COVER)), art::buffer(&art::backdrop(&img, 1920, 1080))))
        };
        let url = self.art_url.clone();
        let done = move |s: &mut Encore, made: Option<(art::Pixels, art::Pixels)>| {
            if s.art_url != url {
                return;
            }
            let Some(ui) = s.ui.upgrade() else { return };
            let (cover, back) = match made {
                Some((c, b)) => (Some(slint::Image::from_rgb8(c)), slint::Image::from_rgb8(b)),
                None => (None, slint::Image::default()),
            };
            let has = cover.is_some();
            let cover = cover.unwrap_or_default();
            if s.art_front_a {
                ui.set_cover_b(cover);
                ui.set_has_cover_b(has);
                ui.set_backdrop_b(back);
            } else {
                ui.set_cover_a(cover);
                ui.set_has_cover_a(has);
                ui.set_backdrop_a(back);
            }
            s.art_front_a = !s.art_front_a;
        };
        if tvos_app::headless() {
            let made = make();
            done(self, made);
        } else {
            std::thread::spawn(move || {
                let made = make();
                later(move |s| done(s, made));
            });
        }
    }

    fn load_thumbs(&mut self) {
        let missing: Vec<String> = self.queue.iter().filter_map(|t| t.thumb.clone()).filter(|u| !self.thumbs.contains_key(u)).collect();
        if missing.is_empty() {
            return;
        }
        // Not twice.
        for u in &missing {
            self.thumbs.insert(u.clone(), slint::Image::default());
        }
        let make = move || -> Vec<(String, Option<art::Pixels>)> {
            missing.into_iter().map(|u| {
                let px = art::load(&u).ok().map(|i| art::buffer(&art::square(&i, art::THUMB)));
                (u, px)
            }).collect()
        };
        let done = |s: &mut Encore, made: Vec<(String, Option<art::Pixels>)>| {
            for (u, px) in made {
                match px {
                    Some(px) => {
                        s.thumbs.insert(u, slint::Image::from_rgb8(px));
                    }
                    None => {
                        s.thumbs.remove(&u);
                    }
                }
            }
            if s.thumbs.len() > 200 {
                let keep: Vec<String> = s.queue.iter().filter_map(|t| t.thumb.clone()).collect();
                s.thumbs.retain(|u, _| keep.contains(u));
            }
        };
        if tvos_app::headless() {
            let made = make();
            done(self, made);
        } else {
            std::thread::spawn(move || {
                let made = make();
                later(move |s| done(s, made));
            });
        }
    }

    /// Played here: first in Home's row.
    fn remember(&mut self) {
        let Some(t) = self.track.clone().filter(|_| self.active) else { return };
        let r = match self.context.clone().filter(|c| !c.name.is_empty() && c.kind != "track") {
            Some(c) => recent::Recent {
                uri: c.uri,
                title: c.name,
                subtitle: capitalised(&c.kind),
                cover: t.thumb.clone(),
                card: None,
            },
            None => recent::Recent { uri: t.uri.clone(), title: t.title.clone(), subtitle: t.artists.clone(), cover: t.thumb.clone(), card: None },
        };
        let (uri, cover, had_card) = (r.uri.clone(), r.cover.clone(), r.card.is_some());
        if !self.recents.played(r) {
            return;
        }
        let has_card = had_card || self.recents.items.first().is_some_and(|f| f.card.is_some());
        self.publish();
        let Some(cover) = cover.filter(|_| !has_card) else { return };
        let path = self.recents.art_dir.join(recent::card_name(&uri));
        let make = move || -> Option<String> {
            let img = art::load(&cover).ok()?;
            std::fs::create_dir_all(path.parent()?).ok()?;
            art::card(&img).save(&path).ok()?;
            Some(path.to_string_lossy().into_owned())
        };
        let done = move |s: &mut Encore, card: Option<String>| {
            if let Some(c) = card {
                s.recents.set_card(&uri, c);
                s.publish();
            }
        };
        if tvos_app::headless() {
            let card = make();
            done(self, card);
        } else {
            std::thread::spawn(move || {
                let card = make();
                later(move |s| done(s, card));
            });
        }
    }

    fn publish(&self) {
        if !self.recents.items.is_empty() {
            self.app.publish(self.recents.channel());
        }
    }

    fn sync(&self) {
        let Some(ui) = self.ui.upgrade() else { return };
        ui.set_screen(match self.phase {
            Phase::Setup => 0,
            Phase::Starting | Phase::Ready => 1,
            Phase::Playing => 2,
        });
        ui.set_device_name(self.device.as_str().into());
        let (text, tone) = match (&self.message, self.phase) {
            (Some((m, t)), _) => (m.clone(), *t),
            (None, Phase::Starting) if self.download.is_none() && self.key.is_some() => ("Starting Spotify's player…".into(), Tone::Info),
            _ => (String::new(), Tone::Info),
        };
        ui.set_message(text.into());
        ui.set_message_tone(match tone {
            Tone::Error => 2,
            Tone::Warning => 1,
            Tone::Info => 0,
        });
        // Setup
        ui.set_has_qr(self.qr.is_some());
        if let Some(q) = &self.qr {
            ui.set_qr(q.clone());
        }
        ui.set_setup_url(self.setup_url.as_str().into());
        ui.set_download_progress(self.download.unwrap_or(-1.0));
        ui.set_download_text(match self.download {
            Some(p) if p > 0.0 => format!("Downloading Spotify's player… {}%", (p * 100.0) as u32).into(),
            Some(_) => "Downloading Spotify's player…".into(),
            None => "".into(),
        });
        // Playing
        let t = self.track.clone().unwrap_or_default();
        ui.set_track_title(t.title.as_str().into());
        ui.set_artist(t.artists.as_str().into());
        let ctx = self.context.as_ref().map(|c| c.name.as_str()).filter(|n| !n.is_empty() && *n != t.album);
        ui.set_album_line(match ctx {
            Some(c) if !t.album.is_empty() => format!("{} · {c}", t.album),
            Some(c) => c.to_string(),
            None => t.album.clone(),
        }.into());
        ui.set_explicit(t.explicit);
        let pos = self.scrub.unwrap_or_else(|| self.position_ms());
        ui.set_scrubbing(self.scrub.is_some());
        ui.set_progress(if t.duration_ms > 0 { pos as f32 / t.duration_ms as f32 } else { 0.0 });
        ui.set_elapsed_text(clock(pos).into());
        ui.set_remaining_text(if t.duration_ms > 0 { format!("-{}", clock(t.duration_ms.saturating_sub(pos))) } else { String::new() }.into());
        ui.set_is_playing(matches!(self.status, Status::Playing | Status::Buffering));
        ui.set_shuffle(self.options.shuffle);
        ui.set_repeat(match self.options.repeat {
            Repeat::Off => 0,
            Repeat::Context => 1,
            Repeat::Track => 2,
        });
        ui.set_art_front_a(self.art_front_a);
        ui.set_controls_visible(self.controls_visible || self.on_controls || self.scrub.is_some() || self.status != Status::Playing);
        ui.set_on_controls(self.on_controls);
        ui.set_control(self.control);
        ui.set_queue_open(self.queue_open);
        ui.set_queue_focus(self.queue_focus as i32);
        let tiles: Vec<QueueTile> = self
            .queue
            .iter()
            .map(|t| {
                let art = t.thumb.as_ref().and_then(|u| self.thumbs.get(u)).cloned().unwrap_or_default();
                QueueTile { title: t.title.as_str().into(), artist: t.artists.as_str().into(), has_art: art.size().width > 0, art }
            })
            .collect();
        update_model(&self.m_queue, tiles);
        ui.set_ambient(self.ambient);
        // Four corners of a slow loop.
        let (dx, dy) = [(0.0, 0.0), (180.0, -60.0), (420.0, 40.0), (240.0, 90.0)][self.drift as usize % 4];
        ui.set_drift_x(dx);
        ui.set_drift_y(dy);
    }
}

fn update_model<T: Clone + PartialEq + 'static>(model: &VecModel<T>, items: Vec<T>) {
    for (i, item) in items.iter().enumerate() {
        if i < model.row_count() {
            if model.row_data(i).as_ref() != Some(item) {
                model.set_row_data(i, item.clone());
            }
        } else {
            model.push(item.clone());
        }
    }
    while model.row_count() > items.len() {
        model.remove(model.row_count() - 1);
    }
}

fn capitalised(s: &str) -> String {
    let mut c = s.chars();
    c.next().map(|f| f.to_uppercase().collect::<String>() + c.as_str()).unwrap_or_default()
}

/// 3:07, 1:02:03
fn clock(ms: u64) -> String {
    let s = ms / 1000;
    if s >= 3600 {
        format!("{}:{:02}:{:02}", s / 3600, s / 60 % 60, s % 60)
    } else {
        format!("{}:{:02}", s / 60, s % 60)
    }
}
