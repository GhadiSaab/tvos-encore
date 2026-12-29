//! Soloist and what plays: starting it, its WebSocket's news, the sound
//! into Matte's stream, and starting music from the screens.

use crate::nav::Page;
use crate::{exe_dir, post, Encore};
use matte_app::Tone;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};
use tvos_encore::audio::{self, SinkCall};
use tvos_encore::catalog::{self, Item, Kind};
use tvos_encore::manager::{self, Ask, Config, Manager, Status};
use tvos_encore::soloist::{Command, Event, Playback, Position};
use tvos_encore::spotify::Play;
use tvos_encore::trace;
use tvos_encore::turns::{self, Turns};
use tvos_encore::ws::{self, News};

/// Where the name phones show is kept.
const NAME_KEY: &str = "device-name";

pub struct Player {
    pub manager: Option<Manager>,
    pub status: Status,
    pub client: Option<ws::Client>,
    pub playback: Playback,
    pub audio: Option<audio::Server>,
    turns: Turns,
    /// The name phones show.
    pub device_name: String,
    /// The expiry warning was shown this run.
    warned: bool,
    /// An episode Soloist was asked to play, and where it should be once
    /// it plays.
    pub seek_to: Option<(String, u64)>,
    /// When music was last asked for on the remote, on Encore's clock:
    /// Now Playing waits for it.
    asked: Option<f64>,
    /// Music Spotify took for this TV and that hasn't come yet: its song,
    /// and whether the TV was told to take it over.
    awaited: Option<(String, bool)>,
    /// What played here when music was last asked for: it goes on until the
    /// music asked for comes, and isn't it.
    before: Option<Before>,
    /// The music asked for, as the player shows it until it comes.
    pub starting: Option<Item>,
    /// The DJ was asked for something else: on the way to where it talks
    /// next.
    change: Option<Change>,
}

/// Skipping the songs left before the DJ talks again, as its button does in
/// Spotify's own apps.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Change {
    at: f64,
    /// Songs it may still skip.
    left: u8,
}

/// The DJ plays about five songs between its words. More than this many, or
/// this long in ms: what plays then stays.
const CHANGE_SKIPS: u8 = 15;
const CHANGE_WAIT: f64 = 8_000.0;

/// What played on this TV when something else was asked for.
#[derive(Debug, Clone, PartialEq)]
struct Before {
    uri: String,
    position: Position,
    playing: bool,
}

/// What to do about music Spotify took for this TV and that isn't here.
#[derive(Debug, PartialEq, Eq)]
enum Rescue {
    /// Take over what the account plays, wherever it does.
    Activate,
    /// Still nothing: play the song here, without Spotify's Web API.
    PlayUri(String),
}

/// How long after it was asked for music that isn't here is taken over, then
/// played by Soloist alone, in ms.
const TAKE_OVER: f64 = 2_500.0;
const PLAY_ALONE: f64 = 5_000.0;

impl Player {
    pub fn new(device_name: String) -> Player {
        Player {
            manager: None,
            status: Status::NeedKey,
            client: None,
            playback: Playback::default(),
            audio: None,
            turns: Turns::default(),
            device_name,
            warned: false,
            seek_to: None,
            asked: None,
            awaited: None,
            before: None,
            starting: None,
            change: None,
        }
    }

    /// The music asked for that hasn't come yet at `now`.
    pub fn on_its_way(&self, now: f64) -> Option<&Item> {
        if self.changing(now) {
            return self.starting.as_ref();
        }
        let since = now - self.asked.filter(|at| waits(*at, now))?;
        self.starting.as_ref().filter(|i| !self.came(&i.uri, since))
    }

    /// Whether the DJ talks: between its songs Soloist plays what it says,
    /// which isn't a song.
    pub fn dj_talks(&self) -> bool {
        self.playing_uri().starts_with("spotify:media:")
    }

    pub fn dj_plays(&self) -> bool {
        self.playback.has_track() && self.playback.context.as_ref().is_some_and(|c| c.uri == crate::music::DJ)
    }

    fn changing(&self, now: f64) -> bool {
        self.change.is_some_and(|c| now - c.at < CHANGE_WAIT)
    }

    /// The viewer asked for something else: what the DJ was asked waits no
    /// more.
    pub fn stop_changing(&mut self) {
        self.change = None;
    }

    /// Something else plays at `now`, on the way to the DJ's words: whether
    /// to skip it too.
    fn change_goes_on(&mut self, now: f64) -> bool {
        let still = self.changing(now) && self.dj_plays() && !self.dj_talks();
        self.change = self.change.filter(|c| still && c.left > 0).map(|c| Change { left: c.left - 1, ..c });
        self.change.is_some()
    }

    /// Music is asked for at `now`.
    fn asks(&mut self, now: f64) {
        self.asked = Some(now);
        self.awaited = None;
        self.change = None;
        self.before = self.playback.has_track().then(|| Before { uri: self.playing_uri(), position: self.playback.position, playing: self.playback.playing() });
    }

    /// Whether `song`, asked for `since` ms ago, is what is on this TV, and not
    /// what was there before.
    fn came(&self, song: &str, since: f64) -> bool {
        let p = &self.playback;
        if !p.has_track() {
            return false;
        }
        let Some(before) = &self.before else { return true };
        let uri = self.playing_uri();
        uri == song
            || uri != before.uri
            // The same song again (its album was asked for): from the top.
            || (p.position != before.position && p.position.position_ms <= since)
            // Paused since: the viewer wants no music any more.
            || (before.playing && !p.playing())
    }

    /// Music asked for that Spotify plays elsewhere, or nowhere: what brings
    /// it here at `now`, each step once.
    fn rescue(&mut self, now: f64) -> Option<Rescue> {
        let since = now - self.asked?;
        // Not before TAKE_OVER: Spotify can start it here and move it away
        // within a second.
        let came = self.awaited.as_ref().is_some_and(|(song, _)| self.came(song, since));
        if !self.playback.logged_in || (since >= TAKE_OVER && came) {
            self.awaited = None;
        }
        let (_, taken) = self.awaited.as_mut()?;
        if since >= PLAY_ALONE {
            return self.awaited.take().map(|(uri, _)| Rescue::PlayUri(uri));
        }
        if since >= TAKE_OVER && !*taken {
            *taken = true;
            // Already the one playing: its song is on its way.
            return (!self.playback.active).then_some(Rescue::Activate);
        }
        None
    }

    /// Whether Now Playing has something to show at `now`: a song here, or
    /// one asked for a moment ago. Between the two Soloist tells the rest
    /// piece by piece: that the TV is the one playing, what's next, the song.
    fn shows(&self, now: f64) -> bool {
        self.playback.has_track() || (self.playback.logged_in && self.asked.is_some_and(|at| waits(at, now)))
    }

    /// Whether music asked for had its time by `now` and doesn't play here:
    /// said once.
    fn never_came(&mut self, now: f64) -> bool {
        self.asked.take_if(|at| !waits(*at, now)).is_some() && !self.playback.has_track()
    }

    pub fn ask(&self, a: Ask) {
        if let Some(m) = &self.manager {
            m.ask(a);
        }
    }

    pub fn send(&self, c: Command) {
        match c {
            Command::Play => trace::begin("play on the remote"),
            Command::SkipNext => trace::begin("next on the remote"),
            Command::SkipPrev => trace::begin("previous on the remote"),
            Command::Pause => trace::give_up("pausing", true),
            _ => {}
        }
        trace::info(format_args!("asking Soloist: {c:?}"));
        match &self.client {
            Some(cl) => cl.send(c),
            None => trace::warn("not sent: there's no connection to Soloist"),
        }
    }

    pub fn need_key(&self) -> bool {
        self.status == Status::NeedKey
    }

    pub fn running(&self) -> bool {
        matches!(self.status, Status::Running { .. })
    }

    pub fn playing_uri(&self) -> String {
        self.playback.item.as_ref().map(|i| i.uri.clone()).unwrap_or_default()
    }

    pub fn play_pause(&self) {
        self.send(if self.playback.playing() { Command::Pause } else { Command::Play });
    }
}

/// Whether music asked for `at` may still come at `now`, both in ms.
fn waits(at: f64, now: f64) -> bool {
    (0.0..trace::STALLED.as_millis() as f64).contains(&(now - at))
}

/// Matte supplies the display name at launch. Its hostname loses spaces,
/// case and accents. Older sandboxes have only the placeholder "app".
fn system_name(display: Option<&str>, hostname: Option<&str>) -> String {
    display
        .map(str::trim)
        .filter(|n| !n.is_empty())
        .or_else(|| hostname.map(str::trim).filter(|h| !matches!(*h, "" | "localhost" | "(none)" | "app")))
        .unwrap_or("TV")
        .to_owned()
}

fn default_name() -> String {
    let display = std::env::var("MATTE_DEVICE_NAME").ok();
    let hostname = std::fs::read_to_string("/proc/sys/kernel/hostname").ok();
    system_name(display.as_deref(), hostname.as_deref())
}

pub fn device_name(store: &matte_storage::LocalStorage) -> String {
    store.get_string(NAME_KEY).ok().flatten().filter(|n| !n.trim().is_empty()).unwrap_or_else(default_name)
}

fn save_name(store: &matte_storage::LocalStorage, text: &str) -> std::io::Result<()> {
    match text.trim() {
        "" => store.remove(NAME_KEY).map(|_| ()),
        name => store.set(NAME_KEY, name),
    }
}

pub fn expiry_text(days: i64) -> String {
    if days <= 0 {
        "Spotify's player is out of date and can't update: connect the TV to the internet.".into()
    } else {
        format!("Spotify's player stops working in {days} days unless it updates: keep the TV online.")
    }
}

/// Where Soloist's builds go. Installed the old way: Encore's own folder,
/// next to bin/ and lib/, as Matte runs programs only from apps' folders.
/// Sandboxed: its data, as nothing on a disk runs there (Soloist runs from
/// memory), and its image is read-only.
fn builds_dir(sandboxed: bool, data: &Path) -> PathBuf {
    if sandboxed {
        data.join("soloist")
    } else {
        exe_dir().join("../soloist")
    }
}

impl Encore {
    pub fn start_soloist(&mut self, data: &Path) {
        // The bridge's socket: short, for a Unix socket's path.
        let socket = data.join("run/pulse.sock");
        let post_sink: audio::Post = Arc::new(|call| post(move |e| e.sink(call)));
        match audio::Server::bind(&socket, audio::Posting(post_sink)) {
            Ok(s) => self.player.audio = Some(s),
            Err(err) => log::error!("encore: the sound socket: {err}"),
        }
        if !self.app.has_audio() {
            log::warn!("encore: this Matte has no audio streams; Soloist's sound goes nowhere");
        }
        let config = Config {
            data: data.to_path_buf(),
            builds: builds_dir(self.app.sandboxed(), data),
            lib_dir: exe_dir().join("../lib"),
            pulse_socket: socket,
            device_name: self.player.device_name.clone(),
            soloist: std::env::var_os("ENCORE_SOLOIST").map(PathBuf::from),
            from_memory: self.app.sandboxed(),
            url: manager::release_url().into(),
        };
        self.player.manager = Some(Manager::spawn(config, |s| post(move |e| e.status(s))));
    }

    pub fn shutdown(&mut self) {
        self.note_episode();
        // Home's row as it is now (Home stops Encore).
        self.publish_home();
        self.player.client = None;
        self.account.pairing = None;
        if let Some(mut m) = self.player.manager.take() {
            m.stop();
        }
        self.player.audio = None;
    }

    /// The bridge's stream, for the system's.
    fn sink(&mut self, call: SinkCall) {
        let now = Instant::now();
        for call in self.player.turns.call(call, now) {
            self.ask_player(call);
        }
        if let Some(wait) = self.player.turns.due(now) {
            slint::Timer::single_shot(wait + Duration::from_millis(5), || crate::with(|e| e.next_stream()));
        }
    }

    /// The stream that waited for the last one, if its time has come.
    fn next_stream(&mut self) {
        for call in self.player.turns.check(Instant::now()) {
            self.ask_player(call);
        }
    }

    /// Matte gave a stream's pipe.
    pub fn audio_started(&mut self, pipe: audio::Pipe) {
        trace::info("Matte's player gave the stream's pipe");
        match self.player.turns.started(Instant::now()) {
            turns::News::Give(gen, call) => {
                if let Some(a) = &self.player.audio {
                    a.started(gen, pipe);
                }
                if let Some(call) = call {
                    self.ask_player(call);
                }
            }
            // Not wanted any more: this pipe closes unused.
            turns::News::Ask(calls) => calls.into_iter().for_each(|c| self.ask_player(c)),
            turns::News::Current => {}
        }
    }

    /// Matte ended a stream; `err`: why, if it isn't as asked.
    pub fn audio_ended(&mut self, err: Option<String>) {
        let news = self.player.turns.ended(err.is_some(), Instant::now());
        match (&err, &news) {
            (Some(err), turns::News::Ask(_)) => trace::info(format_args!("Matte's player ended a stream of no use any more: {err}")),
            (Some(err), _) => trace::warn(format_args!("Matte's player ended the stream: {err}")),
            (None, _) => trace::info("Matte's player ended the stream"),
        }
        let (calls, trouble) = after_the_end(err, news);
        calls.into_iter().for_each(|c| self.ask_player(c));
        if let Some(err) = trouble {
            // The player stopped it: tell the phone it is paused.
            self.app.flash(err, Tone::Warning);
            self.player.send(Command::Pause);
        }
    }

    fn ask_player(&self, call: SinkCall) {
        trace::info(format_args!("asking Matte's player: {call:?}"));
        match call {
            SinkCall::Start { rate, channels, .. } => self.app.audio_start(rate, channels),
            SinkCall::Pause => self.app.audio_pause(),
            SinkCall::Resume => self.app.audio_resume(),
            SinkCall::Stop => self.app.audio_stop(),
        }
    }

    /// What the manager says about Soloist.
    pub fn status(&mut self, s: Status) {
        trace::info(format_args!("Soloist: {s:?}"));
        if let (Status::Running { ws, .. }, false) = (&s, matte_app::headless()) {
            let addr = *ws;
            self.player.playback = Playback::default();
            self.player.client = Some(ws::Client::spawn(addr, |n| post(move |e| e.news(n))));
        } else {
            self.player.client = None;
        }
        if let Status::Running { days_left: Some(d), .. } = &s {
            if *d <= manager::WARN_DAYS && !self.player.warned {
                self.player.warned = true;
                self.app.notify(expiry_text(*d), Tone::Warning);
            }
        }
        self.player.status = s;
        self.soloist_changed();
        if self.player.running() && !self.music.fresh {
            self.load_catalog();
        }
        self.open_pending_link();
    }

    /// What Soloist's WebSocket says.
    pub fn news(&mut self, n: News) {
        match n {
            News::Connected => {
                self.player.send(Command::GetAuthState);
                self.player.send(Command::GetState);
                self.player.send(Command::GetQueue(50));
            }
            News::Event(ev) => {
                // An episode playing: where it was, in case it changes.
                let was = self
                    .player
                    .playback
                    .item
                    .as_ref()
                    .and_then(Item::from_entity)
                    .filter(|i| i.kind == Kind::Episode)
                    .map(|i| (i, self.player.playback.position.at(self.now()) as u64));
                let had_track = self.player.playback.has_track();
                let old_uri = self.player.playing_uri();
                let new_queue = matches!(ev, Event::TrackChanged { .. } | Event::ContextChanged { .. });
                let old_status = self.player.playback.status.clone();
                log_event(&ev);
                if !self.player.playback.apply(ev) {
                    return;
                }
                self.log_playing(&old_uri, &old_status);
                let uri = self.player.playing_uri();
                if uri != old_uri && self.player.change.is_some() {
                    let now = self.now();
                    if self.player.change_goes_on(now) {
                        return self.player.send(Command::SkipNext);
                    }
                    if !self.player.playback.playing() {
                        self.player.send(Command::Play);
                    }
                }
                if uri != old_uri {
                    // The episode that played: where it stopped.
                    if let Some((item, at)) = &was {
                        self.note_episode_at(item, *at, true);
                    }
                    self.check_saved(&uri);
                }
                // What plays, in the recent list: Soloist tells the URI
                // first and its name and cover a moment later.
                self.remember_playing();
                self.keep_mix();
                // An episode resuming through Soloist alone: there now.
                if let Some((want, at)) = self.player.seek_to.clone() {
                    if want == uri && self.player.playback.playing() {
                        self.player.seek_to = None;
                        self.player.send(Command::Seek(at));
                    }
                }
                // Where an episode is (paused, sought).
                if self.player.seek_to.is_none() {
                    self.note_episode();
                }
                if new_queue {
                    self.player.send(Command::GetQueue(50));
                }
                // A phone picked the TV: show what plays, unless the
                // viewer is somewhere in the app.
                if !had_track && self.player.playback.has_track() && self.nav.idle() && !self.account.setup {
                    self.open(Page::now_playing());
                }
                self.leave_now_playing();
            }
            News::Disconnected(why) => trace::warn(format_args!("Soloist's WebSocket: {why}")),
        }
        self.open_pending_link();
    }

    /// Close Now Playing and Up Next once nothing plays here.
    fn leave_now_playing(&mut self) {
        if !self.player.shows(self.now()) {
            self.nav.pages.retain(|p| !matches!(p, Page::NowPlaying { .. } | Page::Queue { .. }));
        }
    }

    /// Whether Soloist went from one song to another, or from not playing
    /// to playing, for the log.
    fn log_playing(&self, old_uri: &str, old_status: &str) {
        let p = &self.player.playback;
        let uri = self.player.playing_uri();
        if p.active && p.status == "playing" && !uri.is_empty() && (old_status != "playing" || uri != old_uri) {
            let at = tvos_encore::soloist::clock(p.position.at(self.now()));
            trace::soloist_plays(&format!("{} at {at}", entity(&p.item)));
        } else if p.status != old_status && !p.playing() {
            trace::give_up(&format!("Soloist is {}", p.status), false);
        }
    }

    /// Once a second: say what should play and doesn't: to the viewer, and
    /// in the log with the end of Soloist's own, which may say why.
    pub fn watch_playback(&mut self) {
        self.next_stream();
        match self.player.rescue(self.now()) {
            Some(Rescue::Activate) => {
                trace::warn(format_args!("the music isn't on this TV: taking it over"));
                self.player.send(Command::Activate);
            }
            Some(Rescue::PlayUri(uri)) => {
                trace::warn(format_args!("the music still isn't on this TV: playing through Soloist alone"));
                if !self.player.playback.active {
                    self.player.send(Command::Activate);
                }
                self.player.asked = Some(self.now());
                self.player.send(Command::PlayUri(uri));
            }
            None => {}
        }
        if self.player.change.is_some() && !self.player.changing(self.now()) {
            self.player.stop_changing();
            self.draw();
        }
        if self.player.never_came(self.now()) {
            self.leave_now_playing();
            self.app.flash("The music didn't start on this TV. Try again", Tone::Warning);
            self.draw();
        }
        if !trace::check() {
            return;
        }
        let p = &self.player.playback;
        trace::warn(format_args!(
            "Soloist says: {}, this TV is {}, signed in: {}, volume {:?}, last error {:?}",
            if p.status.is_empty() { "nothing yet" } else { &p.status },
            if p.active { "the one playing" } else { "not the one playing" },
            p.logged_in,
            p.volume,
            p.error
        ));
        manager::log_soloists_end(self.app.data_dir());
    }

    pub fn remember_playing(&mut self) {
        let Some(item) = self.player.playback.item.as_ref().and_then(Item::from_entity) else {
            return;
        };
        // Not before it has a name; once only (Soloist says a lot).
        let guest = self.account.guest();
        let played = if guest { &mut self.music.guest } else { &mut self.music.recent };
        if self.player.dj_talks() || item.title.is_empty() || played.recent.first() == Some(&item) {
            return;
        }
        // A guest's songs aren't the account's: kept until they leave.
        if guest {
            played.remember(item);
            return self.music.touch();
        }
        self.music.recent.remember(item);
        self.music.touch();
        if let Err(err) = self.app.local_storage().set_json(catalog::RECENT_KEY, &self.music.recent) {
            log::warn!("encore: recent music couldn't be saved: {err}");
        }
        self.publish_home();
    }

    /// The mix that plays, if it's one Spotify wouldn't list.
    fn keep_mix(&mut self) {
        let Some(context) = self.player.playback.context.clone().filter(|_| self.player.playback.has_track() && !self.account.guest()) else { return };
        if self.music.keep_mix(&context) {
            if let Err(err) = self.app.local_storage().set_json(crate::music::MIXES_KEY, &self.music.mixes) {
                log::warn!("encore: the mixes couldn't be saved: {err}");
            }
        }
    }

    /// Spotify's DJ. Only Soloist can play it: the Web API doesn't know it.
    pub fn start_dj(&mut self) {
        if self.player.dj_plays() {
            if !self.player.playback.playing() {
                self.player.send(Command::Play);
            }
            return self.open(Page::now_playing());
        }
        if !self.ready_to_play() {
            return;
        }
        trace::begin("the DJ");
        if !self.player.playback.active {
            self.player.send(Command::Activate);
        }
        self.player.send(Command::PlayUri(crate::music::DJ.into()));
        self.player.starting = Some(Item { title: "DJ".into(), subtitle: "Tuning in…".into(), ..Item::from_uri(crate::music::DJ.into()) });
        let now = self.now();
        self.player.asks(now);
        self.open(Page::now_playing());
    }

    /// The DJ's button: something else. Soloist has no command for it, but
    /// its queue goes up to the DJ's next words: skip to them.
    pub fn change_dj(&mut self) {
        let now = self.now();
        if self.player.changing(now) || !self.player.dj_plays() {
            return;
        }
        self.player.change = Some(Change { at: now, left: CHANGE_SKIPS });
        self.player.starting = Some(Item { title: "DJ".into(), subtitle: "Finding something else…".into(), ..Item::from_uri(crate::music::DJ.into()) });
        self.player.send(Command::SkipNext);
    }

    /// The name phones show, from the keyboard.
    pub fn rename(&mut self, text: &str) {
        if !text.trim().is_empty() && text.trim() == self.player.device_name {
            return;
        }
        let store = self.app.local_storage();
        if let Err(err) = save_name(store, text) {
            log::warn!("encore: could not save the Spotify name: {err}");
            self.app.flash("Couldn't save the name", Tone::Warning);
            return;
        }
        let name = device_name(store);
        if name != self.player.device_name {
            self.player.device_name = name.clone();
            self.player.ask(Ask::Rename(name));
        }
    }

    /// Start music on the TV: through the Web API, in its context, when
    /// the TV is one of the signed-in account's devices; Soloist alone
    /// otherwise (`fallback`, a URI Soloist plays).
    /// Where an episode playing is: noted, and saved every 10 s while it
    /// plays (at once when it pauses, changes or finishes).
    pub fn note_episode(&mut self) {
        let Some(item) = self.player.playback.item.as_ref().and_then(Item::from_entity) else { return };
        let at = self.player.playback.position.at(self.now()) as u64;
        self.note_episode_at(&item, at, !self.player.playback.playing());
    }

    fn note_episode_at(&mut self, item: &Item, at_ms: u64, now: bool) {
        if item.kind != Kind::Episode || self.account.guest() {
            return;
        }
        let when = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs());
        let changed = self.music.episodes.note(item, at_ms, item.duration_ms, when);
        if changed {
            self.music.touch();
        }
        let due = self.music.episodes_saved.is_none_or(|t| t.elapsed() >= std::time::Duration::from_secs(10));
        if changed || now || due {
            self.music.episodes_saved = Some(std::time::Instant::now());
            if let Err(err) = self.app.local_storage().set_json(tvos_encore::episodes::KEY, &self.music.episodes) {
                log::warn!("encore: where the episode is couldn't be saved: {err}");
            }
        }
        if changed {
            self.publish_home();
        }
    }

    /// Start `play`; `at_ms` into its first song or episode (an episode
    /// resuming).
    pub fn play(&mut self, play: Play, fallback: String, shuffle: bool, at_ms: u64) {
        if !self.ready_to_play() {
            self.player.starting = None;
            return;
        }
        trace::begin(format_args!("{play:?} from {at_ms} ms, shuffle {shuffle}"));
        let song = fallback.clone();
        let soloist = move |e: &mut Encore| {
            if !e.player.playback.active {
                e.player.send(Command::Activate);
            }
            // Asked again, now: Spotify may have taken long to refuse.
            e.player.asked = Some(e.now());
            // Soloist starts it from the top: seek once it's playing.
            e.player.seek_to = (at_ms > 0).then(|| (fallback.clone(), at_ms));
            e.player.send(Command::PlayUri(fallback));
            e.player.send(Command::SetShuffle(shuffle));
        };
        if !self.account.signed_in() || matte_app::headless() {
            soloist(self);
        } else {
            let name = self.player.device_name.clone();
            let data = self.app.data_dir().to_path_buf();
            self.web(
                move |api| api.play_on(&name, manager::device_id(&data).as_deref(), &play, at_ms),
                move |e, r| match r {
                    Ok(()) => {
                        trace::web_api();
                        e.player.seek_to = None;
                        e.player.awaited = Some((song, false));
                        e.player.send(Command::SetShuffle(shuffle));
                    }
                    Err(err) => {
                        trace::warn(format_args!("playing through Soloist alone: {err}"));
                        soloist(e);
                    }
                },
            );
        }
        let now = self.now();
        self.player.asks(now);
        self.open(Page::now_playing());
    }

    /// Whether Soloist can play; if not, says how to get there.
    fn ready_to_play(&self) -> bool {
        if self.player.playback.logged_in || matte_app::headless() {
            return true;
        }
        trace::warn(format_args!("can't play yet, Soloist isn't signed in ({:?})", self.player.status));
        self.app.flash(format!("Pick “{}” once in Spotify on your phone first", self.player.device_name), Tone::Warning);
        false
    }

    pub fn add_to_queue(&mut self, item: &Item) {
        if item.queueable() {
            if !self.ready_to_play() {
                return;
            }
            self.player.send(Command::AddToQueue(item.uri.clone()));
            self.app.flash(format!("“{}” is up next", item.title), Tone::Success);
        }
    }
}

/// A stream ended: what to ask Matte for next (the stream that waited,
/// however this one ended), and what to tell the viewer, if the sound is over.
fn after_the_end(err: Option<String>, news: turns::News) -> (Vec<SinkCall>, Option<String>) {
    match news {
        turns::News::Ask(calls) => (calls, None),
        _ => (Vec::new(), err),
    }
}

/// A song or where it plays from, for the log: Soloist tells the URI first,
/// the name a moment later.
fn entity(e: &Option<tvos_encore::soloist::Entity>) -> String {
    match e {
        None => "nothing".into(),
        Some(e) if e.name().is_empty() => e.uri.clone(),
        Some(e) => format!("“{}” ({})", e.name(), e.uri),
    }
}

/// What Soloist says, in the log: what plays and errors always, what comes
/// often at debug. (The whole messages are there at trace, from `ws.rs`.)
fn log_event(ev: &Event) {
    use log::Level::{Debug, Info, Warn};
    let (level, text) = match ev {
        Event::AuthState { logged_in, is_active, .. } => (Info, format!("signed in: {logged_in}, this TV plays: {is_active}")),
        Event::PlaybackState { status, item, context, position, volume, is_active, .. } => (
            Info,
            format!(
                "{status}, {} in {} at {} ms, speed {}, volume {volume:?}, this TV plays: {is_active}",
                entity(item),
                entity(context),
                position.position_ms,
                position.speed
            ),
        ),
        Event::PlaybackChanged { status } => (Info, status.clone()),
        Event::TrackChanged { item } => (Info, format!("song: {}", entity(item))),
        Event::ContextChanged { context } => (Info, format!("playing from: {}", entity(context))),
        Event::DeviceChanged { is_active, .. } => (Info, format!("this TV plays: {is_active}")),
        Event::VolumeChanged { volume } => (Info, format!("volume {volume}")),
        Event::OptionsChanged { options } => (Info, format!("shuffle {}, repeat {}", options.shuffle, options.repeat)),
        Event::Error { message } => (Warn, format!("error: {message}")),
        Event::CommandResult { command } => (Info, format!("did {command}")),
        Event::PositionSync { position } => (Debug, format!("at {} ms, speed {}", position.position_ms, position.speed)),
        Event::QueueChanged { upcoming, .. } => (Debug, format!("{} songs up next", upcoming.len())),
        Event::Unknown => (Debug, "something this version doesn't know".into()),
    };
    trace::note(level, format_args!("Soloist: {text}"));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn spotify_shows_the_matte_name_with_accents_and_spaces() {
        assert_eq!(system_name(Some("Télé du salon"), Some("tele-du-salon")), "Télé du salon");
        assert_eq!(system_name(Some("Bedroom TV"), None), "Bedroom TV");
    }

    #[test]
    fn now_playing_waits_for_the_music_and_not_for_ever() {
        let event = |p: &mut Player, json: &str| p.playback.apply(Event::parse(json).unwrap());
        let signed_in = r#"{"type":"auth_state","logged_in":true,"is_active":false,"device_name":"TV"}"#;
        let mut p = Player::new("TV".into());
        event(&mut p, signed_in);
        assert!(!p.shows(1_000.0), "nothing asked for");
        p.asked = Some(1_000.0);
        assert!(p.shows(1_000.0) && p.shows(8_900.0));
        assert!(!p.never_came(8_900.0), "it may still come");
        assert!(!p.shows(9_000.0));
        assert!(p.never_came(9_000.0) && !p.never_came(10_000.0), "said once");
        // It came: it shows for as long as it's there.
        p.asked = Some(20_000.0);
        event(&mut p, r#"{"type":"device_changed","is_active":true,"device_name":"TV"}"#);
        event(&mut p, r#"{"type":"track_changed","item":{"uri":"spotify:track:1"}}"#);
        event(&mut p, r#"{"type":"playback_changed","status":"playing"}"#);
        assert!(!p.never_came(60_000.0) && p.shows(60_000.0));
        // Signed out: nothing will come.
        p.asked = Some(60_000.0);
        event(&mut p, r#"{"type":"auth_state","logged_in":false,"is_active":false,"device_name":"TV"}"#);
        assert!(!p.shows(60_000.0));
    }

    #[test]
    fn music_playing_elsewhere_is_brought_here() {
        let event = |p: &mut Player, json: &str| p.playback.apply(Event::parse(json).unwrap());
        let start = || {
            let mut p = Player::new("TV".into());
            event(&mut p, r#"{"type":"auth_state","logged_in":true,"is_active":false,"device_name":"TV"}"#);
            p.asked = Some(1_000.0);
            p.awaited = Some(("spotify:track:1".into(), false));
            p
        };
        // It never comes: taken over, then played alone, each once.
        let mut p = start();
        assert_eq!(p.rescue(2_000.0), None, "it's on its way");
        assert_eq!(p.rescue(3_500.0), Some(Rescue::Activate));
        assert_eq!(p.rescue(4_500.0), None);
        assert_eq!(p.rescue(6_000.0), Some(Rescue::PlayUri("spotify:track:1".into())));
        assert_eq!(p.rescue(7_000.0), None);
        // It came: left alone, also once it stops.
        let mut p = start();
        event(&mut p, r#"{"type":"device_changed","is_active":true,"device_name":"TV"}"#);
        event(&mut p, r#"{"type":"track_changed","item":{"uri":"spotify:track:1"}}"#);
        event(&mut p, r#"{"type":"playback_changed","status":"playing"}"#);
        assert_eq!(p.rescue(1_500.0), None);
        assert_eq!(p.rescue(3_500.0), None);
        event(&mut p, r#"{"type":"device_changed","is_active":false,"device_name":"TV"}"#);
        assert_eq!(p.rescue(6_000.0), None, "moved to another device since: the viewer's choice");
        // It came and went at once: brought back.
        let mut p = start();
        event(&mut p, r#"{"type":"device_changed","is_active":true,"device_name":"TV"}"#);
        event(&mut p, r#"{"type":"track_changed","item":{"uri":"spotify:track:1"}}"#);
        event(&mut p, r#"{"type":"playback_changed","status":"playing"}"#);
        assert_eq!(p.rescue(1_500.0), None);
        event(&mut p, r#"{"type":"device_changed","is_active":false,"device_name":"TV"}"#);
        assert_eq!(p.rescue(3_500.0), Some(Rescue::Activate));
        // Playing through Soloist alone from the start: nothing to bring.
        let mut p = start();
        p.awaited = None;
        assert_eq!(p.rescue(6_000.0), None);
    }

    #[test]
    fn the_dj_s_button_skips_to_its_next_words() {
        let plays = |p: &mut Player, uri: &str, context: &str| {
            let json = format!(
                r#"{{"type":"playback_state","status":"playing","is_active":true,"item":{{"uri":"{uri}"}},"context":{{"uri":"{context}"}},"position":{{}},"volume":100,"options":{{}}}}"#
            );
            p.playback.apply(Event::parse(&json).unwrap());
        };
        let asked = |left| {
            let mut p = Player::new("TV".into());
            p.change = Some(Change { at: 0.0, left });
            p
        };
        let mut p = asked(15);
        for song in ["spotify:track:1", "spotify:track:2"] {
            plays(&mut p, song, crate::music::DJ);
            assert!(p.change_goes_on(100.0), "{song}");
        }
        plays(&mut p, "spotify:media:words", crate::music::DJ);
        assert!(!p.change_goes_on(200.0) && p.change.is_none(), "there");
        plays(&mut p, "spotify:track:3", crate::music::DJ);
        assert!(!p.change_goes_on(300.0), "its next song stays");
        // It never talks, it takes too long, or a phone plays something else.
        let mut p = asked(1);
        plays(&mut p, "spotify:track:1", crate::music::DJ);
        assert!(p.change_goes_on(0.0) && !p.change_goes_on(0.0));
        assert!(!asked(15).change_goes_on(0.0), "nothing plays");
        let mut p = asked(15);
        plays(&mut p, "spotify:track:1", crate::music::DJ);
        assert!(!p.change_goes_on(CHANGE_WAIT));
        let mut p = asked(15);
        plays(&mut p, "spotify:track:1", "spotify:album:a");
        assert!(!p.change_goes_on(0.0));
    }

    #[test]
    fn a_song_that_goes_on_is_not_the_one_asked_for() {
        let event = |p: &mut Player, json: &str| p.playback.apply(Event::parse(json).unwrap());
        // A song plays here, a minute in, when `song` is asked for.
        let start = |song: &str| {
            let mut p = Player::new("TV".into());
            event(&mut p, r#"{"type":"auth_state","logged_in":true,"is_active":true,"device_name":"TV"}"#);
            event(&mut p, r#"{"type":"track_changed","item":{"uri":"spotify:track:old"}}"#);
            event(&mut p, r#"{"type":"playback_changed","status":"playing"}"#);
            event(&mut p, r#"{"type":"position_sync","position":{"position_ms":60000,"timestamp_ms":1000,"speed":1.0}}"#);
            p.asks(1_000.0);
            p.awaited = Some((song.into(), false));
            p
        };
        let alone = |song: &str| Some(Rescue::PlayUri(song.into()));
        // The old one goes on: the new one is played here, once.
        let mut p = start("spotify:track:new");
        assert_eq!(p.rescue(3_500.0), None, "this TV is already the one playing");
        event(&mut p, r#"{"type":"position_sync","position":{"position_ms":64000,"timestamp_ms":5000,"speed":1.0}}"#);
        assert_eq!(p.rescue(6_000.0), alone("spotify:track:new"));
        assert_eq!(p.rescue(7_000.0), None);
        // The new one came, or another of the album asked for.
        for (asked, plays) in [("spotify:track:new", "spotify:track:new"), ("spotify:album:a", "spotify:track:first")] {
            let mut p = start(asked);
            event(&mut p, &format!(r#"{{"type":"track_changed","item":{{"uri":"{plays}"}}}}"#));
            assert_eq!(p.rescue(3_500.0), None);
            assert_eq!(p.rescue(6_000.0), None, "{asked}");
        }
        // The same song: it was asked for again, or starts its album again.
        assert_eq!(start("spotify:track:old").rescue(6_000.0), None);
        let mut p = start("spotify:album:a");
        event(&mut p, r#"{"type":"position_sync","position":{"position_ms":0,"timestamp_ms":1500,"speed":1.0}}"#);
        assert_eq!(p.rescue(6_000.0), None);
        // Paused while it was awaited: nothing starts any more.
        let mut p = start("spotify:track:new");
        event(&mut p, r#"{"type":"playback_changed","status":"paused"}"#);
        assert_eq!(p.rescue(6_000.0), None);
        // Something paused when it was asked for isn't it either.
        let mut p = start("spotify:track:new");
        event(&mut p, r#"{"type":"playback_changed","status":"paused"}"#);
        p.asks(1_000.0);
        p.awaited = Some(("spotify:track:new".into(), false));
        assert_eq!(p.rescue(6_000.0), alone("spotify:track:new"));
    }

    #[test]
    fn a_stream_that_waited_is_asked_for_however_the_last_one_ended() {
        let start = |gen| SinkCall::Start { gen, rate: 44_100, channels: 2 };
        let now = Instant::now();
        for err in [None, Some("the sound couldn't start".to_string())] {
            let mut turns = Turns::default();
            turns.call(start(1), now);
            turns.started(now);
            // A seek just after: the next stream waits for this one to settle.
            assert!(turns.call(start(2), now).is_empty());
            let news = turns.ended(err.is_some(), now);
            assert_eq!(after_the_end(err, news), (vec![start(2)], None));
        }
        // Nothing waited: the viewer is told of trouble, and only of that.
        assert_eq!(after_the_end(None, turns::News::Current), (vec![], None));
        assert_eq!(after_the_end(Some("trouble".into()), turns::News::Current), (vec![], Some("trouble".into())));
    }

    #[test]
    fn older_boxes_fall_back_to_the_hostname_or_tv() {
        assert_eq!(system_name(Some("  "), Some("living-room\n")), "living-room");
        for hostname in [None, Some("app"), Some("localhost"), Some("(none)"), Some(" ")] {
            assert_eq!(system_name(None, hostname), "TV");
        }
    }

    #[test]
    fn clearing_a_custom_name_restores_automatic_naming() {
        let dir = std::env::temp_dir().join(format!("encore-name-{}", std::process::id()));
        let store = matte_storage::LocalStorage::new(&dir);
        save_name(&store, "  My speaker  ").unwrap();
        assert_eq!(device_name(&store), "My speaker");
        save_name(&store, " ").unwrap();
        assert!(!store.contains(NAME_KEY));
        assert_eq!(device_name(&store), default_name());
        std::fs::remove_dir_all(dir).unwrap();
    }
}
