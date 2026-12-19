//! The playback's story, in the log: what happens between asking for music
//! and its first sound, step by step with how long each took, then how the
//! sound goes while it plays.
//!
//! A *start* is numbered, so its lines are easy to pick out of the log:
//!
//! ```text
//! play 3: OK on the remote: Context { .. }
//! play 3 +212 ms: Spotify's Web API took it
//! play 3 +640 ms: Soloist plays “Night Drive” (spotify:track:1)
//! play 3 +702 ms: Soloist opened its sound: 44100 Hz, 2 channels
//! play 3 +790 ms: Matte's player opened the stream
//! play 3: sound after 803 ms (Web API 212, Soloist plays 640, ...)
//! ```
//!
//! One that makes no sound in [`STALLED`] says how far it got. The steps
//! come from several threads (the UI, the WebSocket, the sound), so the
//! state is the process's, behind a lock. [`Trace`] itself only takes times
//! and gives lines, for the tests.

use log::Level;
use std::fmt::Display;
use std::sync::{Mutex, MutexGuard};
use std::time::{Duration, Instant};

/// A start without sound after this long is told, with how far it got.
pub const STALLED: Duration = Duration::from_secs(8);
/// Music starting this soon after a start ended is still that one: Soloist
/// tells of it a little after its sound comes.
const SETTLE: Duration = Duration::from_secs(2);
/// Matte's player keeps 250 ms ahead: samples later than this are heard as
/// a gap.
const LATE: Duration = Duration::from_millis(300);
/// No samples, or none taken, for this long: told while it lasts.
pub const STUCK: Duration = Duration::from_secs(2);
/// How the sound goes is told this long after it starts, then this often.
const FIRST_REPORT: Duration = Duration::from_secs(5);
const REPORT: Duration = Duration::from_secs(30);
/// Quieter than this (of 32768, about -60 dB) is silence.
const SILENCE: u16 = 32;

/// The steps from asking to hearing, in order.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Step {
    /// Spotify's Web API took the request.
    WebApi,
    /// Soloist said it plays.
    Soloist,
    /// Soloist opened, emptied or went on with its stream.
    Stream,
    /// Its first samples came.
    Samples,
    /// Matte's player opened the stream.
    Player,
}

impl Step {
    fn name(self) -> &'static str {
        match self {
            Step::WebApi => "Web API",
            Step::Soloist => "Soloist plays",
            Step::Stream => "stream",
            Step::Samples => "samples",
            Step::Player => "Matte's player",
        }
    }
}

/// A line for the log.
pub type Line = (Level, String);

/// Music asked for, until its first sound.
struct Start {
    at: Instant,
    /// The first time of each step, as they came.
    steps: Vec<(Step, Duration)>,
    stalled: bool,
}

/// The sound since the last report.
struct Flow {
    rate: u32,
    channels: u16,
    /// Samples count from here: the stream opened, or went on after a hold.
    since: Instant,
    report_at: Instant,
    reported: bool,
    bytes: u64,
    peak: u16,
    /// The longest waits for Soloist's samples and for the player to take them.
    soloist: Duration,
    player: Duration,
    gaps: u32,
    /// Being written since.
    writing: Option<Instant>,
    stuck: bool,
    /// Something other than silence was played.
    audible: bool,
}

impl Flow {
    /// `d`, ending `now`, without what came before the stream went on.
    fn wait(&self, d: Duration, now: Instant) -> Duration {
        d.min(now.saturating_duration_since(self.since))
    }

    fn restart(&mut self, now: Instant) {
        (self.report_at, self.bytes, self.peak, self.gaps) = (now, 0, 0, 0);
        (self.soloist, self.player) = (Duration::ZERO, Duration::ZERO);
    }

    fn report(&mut self, now: Instant) -> Option<Line> {
        if self.bytes == 0 {
            return None;
        }
        let sound = self.bytes as f64 / (self.rate as f64 * self.channels as f64 * 2.0);
        let line = format!(
            "playing: {sound:.1} s of sound in {:.1} s, loudest {}, longest wait {} ms for Soloist, {} ms for Matte's player, {} gaps",
            now.saturating_duration_since(self.report_at).as_secs_f64(),
            decibels(self.peak),
            self.soloist.as_millis(),
            self.player.as_millis(),
            self.gaps
        );
        self.reported = true;
        self.restart(now);
        Some((Level::Info, line))
    }
}

fn decibels(peak: u16) -> String {
    if peak < SILENCE {
        "silence".into()
    } else {
        format!("{:.0} dB", 20.0 * (peak as f64 / 32768.0).log10())
    }
}

fn peak_of(s16le: &[u8]) -> u16 {
    s16le.as_chunks::<2>().0.iter().map(|s| i16::from_le_bytes(*s).unsigned_abs()).max().unwrap_or(0)
}

#[derive(Default)]
pub struct Trace {
    number: u32,
    start: Option<Start>,
    ended: Option<Instant>,
    flow: Option<Flow>,
    /// Soloist holds its stream (paused).
    held: bool,
}

impl Trace {
    pub const fn new() -> Trace {
        Trace { number: 0, start: None, ended: None, flow: None, held: false }
    }

    /// Music was asked for: `why`, and what.
    pub fn begin(&mut self, why: &str, now: Instant) -> Vec<Line> {
        let mut out = Vec::new();
        if let Some(s) = self.start.take() {
            out.push((Level::Info, format!("play {}: no sound yet after {} ms, and something else asked for", self.number, ms(now, s.at))));
        }
        self.number += 1;
        self.start = Some(Start { at: now, steps: Vec::new(), stalled: false });
        if let Some(f) = &mut self.flow {
            // Silence between songs is heard anew.
            f.audible = false;
        }
        out.push((Level::Info, format!("play {}: {why}", self.number)));
        out
    }

    /// A line, with how long the start under way has taken.
    pub fn note(&self, level: Level, text: &str, now: Instant) -> Line {
        match &self.start {
            Some(s) => (level, format!("play {} +{} ms: {text}", self.number, ms(now, s.at))),
            None => (level, text.to_string()),
        }
    }

    fn step(&mut self, step: Step, now: Instant) {
        if let Some(s) = &mut self.start {
            if s.steps.iter().all(|(done, _)| *done != step) {
                s.steps.push((step, now.saturating_duration_since(s.at)));
            }
        }
    }

    pub fn web_api(&mut self, now: Instant) -> Vec<Line> {
        self.step(Step::WebApi, now);
        vec![self.note(Level::Info, "Spotify's Web API took it", now)]
    }

    /// Soloist says it plays `what`. With nothing asked for here, a phone
    /// did, or the next song came.
    pub fn soloist_plays(&mut self, what: &str, now: Instant) -> Vec<Line> {
        let mut out = Vec::new();
        if self.start.is_none() && self.ended.is_none_or(|t| now.saturating_duration_since(t) > SETTLE) {
            out = self.begin("not from the remote: a phone, or the next song", now);
        }
        self.step(Step::Soloist, now);
        out.push(self.note(Level::Info, &format!("Soloist plays {what}"), now));
        out
    }

    /// The music won't come, for a reason that isn't a fault: it was paused
    /// on the remote (`asked`), or Soloist stopped playing. That is the last
    /// song's end if it hasn't played this one yet.
    pub fn give_up(&mut self, why: &str, asked: bool, now: Instant) -> Vec<Line> {
        let played = self.start.as_ref().is_some_and(|s| asked || s.steps.iter().any(|(d, _)| *d == Step::Soloist));
        if !played {
            return Vec::new();
        }
        let line = self.note(Level::Info, &format!("ended before any sound: {why}"), now);
        self.start = None;
        vec![line]
    }

    /// Soloist opened a stream, or emptied it (`flushed`: a skip, a seek).
    pub fn stream(&mut self, rate: u32, channels: u16, flushed: bool, now: Instant) -> Vec<Line> {
        let mut out = self.close_flow(now);
        self.step(Step::Stream, now);
        let what = if flushed { "Soloist emptied its sound (a skip, a seek): a new stream" } else { "Soloist opened its sound" };
        out.push(self.note(Level::Info, &format!("{what}: {rate} Hz, {channels} channels"), now));
        if !flushed {
            self.held = false;
        }
        out
    }

    /// Soloist holds its stream, or goes on.
    pub fn hold(&mut self, held: bool, now: Instant) -> Vec<Line> {
        self.held = held;
        let mut out = Vec::new();
        if let Some(f) = &mut self.flow {
            if held {
                out.extend(f.report(now));
            }
            f.since = now;
            f.stuck = false;
            f.restart(now);
        }
        if !held {
            self.step(Step::Stream, now);
        }
        out.push(self.note(Level::Info, if held { "Soloist holds its sound (paused)" } else { "Soloist goes on with its sound" }, now));
        out
    }

    /// Samples came from Soloist.
    pub fn samples(&mut self, now: Instant) -> Vec<Line> {
        match &self.start {
            // An older song's, until Soloist does something about this one.
            Some(s) if s.moved() && s.steps.iter().all(|(d, _)| *d != Step::Samples) => {
                self.step(Step::Samples, now);
                vec![self.note(Level::Info, "Soloist's first samples", now)]
            }
            _ => Vec::new(),
        }
    }

    /// Matte's player opened the stream, after `took`.
    pub fn opened(&mut self, rate: u32, channels: u16, took: Duration, now: Instant) -> Vec<Line> {
        self.step(Step::Player, now);
        self.flow = Some(Flow {
            rate,
            channels,
            since: now,
            report_at: now,
            reported: false,
            bytes: 0,
            peak: 0,
            soloist: Duration::ZERO,
            player: Duration::ZERO,
            gaps: 0,
            writing: None,
            stuck: false,
            audible: false,
        });
        vec![self.note(Level::Info, &format!("Matte's player opened the stream (waited {} ms for it)", took.as_millis()), now)]
    }

    /// Samples go to the player, after `waited` for them.
    pub fn writing(&mut self, waited: Duration, now: Instant) -> Vec<Line> {
        let held = self.held;
        let Some(f) = &mut self.flow else { return Vec::new() };
        f.writing = Some(now);
        // The first ones of a stream aren't late.
        if held || f.bytes == 0 {
            return Vec::new();
        }
        let waited = f.wait(waited, now);
        f.soloist = f.soloist.max(waited);
        f.stuck = false;
        if waited < LATE {
            return Vec::new();
        }
        f.gaps += 1;
        vec![(Level::Warn, format!("a gap in the sound: Soloist's samples came {} ms late", waited.as_millis()))]
    }

    /// The player took `samples`.
    pub fn wrote(&mut self, samples: &[u8], now: Instant) -> Vec<Line> {
        let held = self.held;
        let mut out = Vec::new();
        let peak = peak_of(samples);
        let Some(f) = &mut self.flow else { return out };
        let took = f.writing.take().map_or(Duration::ZERO, |t| now.saturating_duration_since(t));
        if !held {
            f.player = f.player.max(f.wait(took, now));
        }
        f.stuck = false;
        f.bytes += samples.len() as u64;
        f.peak = f.peak.max(peak);
        let now_audible = !f.audible && peak >= SILENCE;
        f.audible |= now_audible;
        let due = if f.reported { REPORT } else { FIRST_REPORT };
        let report = if now.saturating_duration_since(f.report_at) >= due { f.report(now) } else { None };

        if self.start.as_ref().is_some_and(Start::moved) {
            if let Some(s) = self.start.take() {
                self.ended = Some(now);
                let steps: Vec<String> = s.steps.iter().map(|(step, at)| format!("{} {}", step.name(), at.as_millis())).collect();
                let quiet = if peak < SILENCE { ", silent so far" } else { "" };
                out.push((Level::Info, format!("play {}: sound after {} ms ({}){quiet}", self.number, ms(now, s.at), steps.join(", "))));
            }
        } else if now_audible {
            out.push((Level::Info, format!("the sound isn't silence any more ({})", decibels(peak))));
        }
        out.extend(report);
        out
    }

    /// The stream is over: `why`.
    pub fn closed(&mut self, why: &str, now: Instant) -> Vec<Line> {
        let mut out = self.close_flow(now);
        out.push(self.note(Level::Info, why, now));
        out
    }

    fn close_flow(&mut self, now: Instant) -> Vec<Line> {
        self.flow.take().and_then(|mut f| f.report(now)).into_iter().collect()
    }

    /// No samples from Soloist for `waited` and still none.
    pub fn starved(&mut self, waited: Duration, now: Instant) -> Vec<Line> {
        let held = self.held;
        match &mut self.flow {
            Some(f) if !held && !f.stuck && f.bytes > 0 && f.wait(waited, now) >= STUCK => {
                f.stuck = true;
                vec![(Level::Warn, format!("no samples from Soloist for {} ms: the music ended, or it's loading", f.wait(waited, now).as_millis()))]
            }
            _ => Vec::new(),
        }
    }

    /// Looked at about once a second: what should have happened and hasn't.
    /// Whether a start just stalled too (Soloist's own log may say why).
    pub fn check(&mut self, now: Instant) -> (Vec<Line>, bool) {
        let mut out = Vec::new();
        let held = self.held;
        if let Some(f) = &mut self.flow {
            let stuck = f.writing.map(|t| f.wait(now.saturating_duration_since(t), now)).filter(|d| *d >= STUCK);
            if let (Some(d), false, false) = (stuck, held, f.stuck) {
                f.stuck = true;
                out.push((Level::Warn, format!("Matte's player has taken no samples for {} ms", d.as_millis())));
            }
        }
        let flowing = self.flow.is_some();
        let number = self.number;
        let Some(s) = self.start.as_mut().filter(|s| !s.stalled && now.saturating_duration_since(s.at) >= STALLED) else {
            return (out, false);
        };
        s.stalled = true;
        let has = |step| s.steps.iter().any(|(d, _)| *d == step);
        let why = if !s.moved() {
            "Soloist never said it plays"
        } else if held {
            "Soloist holds its sound"
        } else if !has(Step::Samples) {
            "Soloist plays, but sent no samples"
        } else if !flowing {
            "Soloist sends samples, but Matte's player didn't open the stream"
        } else {
            "the stream is open, but Matte's player takes no samples"
        };
        let steps: Vec<String> = s.steps.iter().map(|(step, at)| format!("{} {}", step.name(), at.as_millis())).collect();
        let steps = if steps.is_empty() { "nothing".into() } else { steps.join(", ") };
        out.push((Level::Warn, format!("play {number}: no sound after {} ms: {why} (done: {steps})", ms(now, s.at))));
        (out, true)
    }
}

impl Start {
    /// Soloist did something about it: samples from now on are its own.
    fn moved(&self) -> bool {
        self.steps.iter().any(|(d, _)| matches!(d, Step::Soloist | Step::Stream))
    }
}

fn ms(now: Instant, then: Instant) -> u128 {
    now.saturating_duration_since(then).as_millis()
}

// --- The process's ------------------------------------------------------------

static TRACE: Mutex<Trace> = Mutex::new(Trace::new());

fn trace() -> MutexGuard<'static, Trace> {
    TRACE.lock().unwrap_or_else(|e| e.into_inner())
}

fn emit(lines: Vec<Line>) {
    for (level, line) in lines {
        log::log!(level, "encore: {line}");
    }
}

/// Run `f` on the process's trace and log what it says, the lock let go.
fn with(f: impl FnOnce(&mut Trace, Instant) -> Vec<Line>) {
    let lines = f(&mut trace(), Instant::now());
    emit(lines);
}

pub fn begin(why: impl Display) {
    with(|t, now| t.begin(&why.to_string(), now));
}

pub fn note(level: Level, text: impl Display) {
    if level <= log::max_level() {
        with(|t, now| vec![t.note(level, &text.to_string(), now)]);
    }
}

pub fn info(text: impl Display) {
    note(Level::Info, text);
}

pub fn warn(text: impl Display) {
    note(Level::Warn, text);
}

pub fn web_api() {
    with(Trace::web_api);
}

pub fn soloist_plays(what: &str) {
    with(|t, now| t.soloist_plays(what, now));
}

pub fn give_up(why: &str, asked: bool) {
    with(|t, now| t.give_up(why, asked, now));
}

pub fn stream(rate: u32, channels: u16, flushed: bool) {
    with(|t, now| t.stream(rate, channels, flushed, now));
}

pub fn hold(held: bool) {
    with(|t, now| t.hold(held, now));
}

pub fn samples() {
    with(Trace::samples);
}

pub fn opened(rate: u32, channels: u16, took: Duration) {
    with(|t, now| t.opened(rate, channels, took, now));
}

pub fn writing(waited: Duration) {
    with(|t, now| t.writing(waited, now));
}

pub fn wrote(samples: &[u8]) {
    with(|t, now| t.wrote(samples, now));
}

pub fn closed(why: impl Display) {
    with(|t, now| t.closed(&why.to_string(), now));
}

pub fn starved(waited: Duration) {
    with(|t, now| t.starved(waited, now));
}

/// See [`Trace::check`].
pub fn check() -> bool {
    let (lines, stalled) = trace().check(Instant::now());
    emit(lines);
    stalled
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(t0: Instant, ms: u64) -> Instant {
        t0 + Duration::from_millis(ms)
    }

    fn text(lines: &[Line]) -> String {
        lines.iter().map(|(l, s)| format!("{l} {s}\n")).collect()
    }

    /// `ms` milliseconds of a 44.1 kHz stereo tone, or of silence.
    fn sound(ms: usize, level: i16) -> Vec<u8> {
        level.to_le_bytes().repeat(44_100 * ms / 1000 * 2)
    }

    /// A start from the remote that is heard 800 ms later.
    fn started(t: &mut Trace, t0: Instant) -> String {
        let mut out = t.begin("a song", t0);
        out.extend(t.web_api(at(t0, 200)));
        out.extend(t.soloist_plays("“Night Drive”", at(t0, 600)));
        out.extend(t.stream(44_100, 2, false, at(t0, 650)));
        out.extend(t.samples(at(t0, 660)));
        out.extend(t.samples(at(t0, 670)));
        out.extend(t.opened(44_100, 2, Duration::from_millis(130), at(t0, 780)));
        out.extend(t.writing(Duration::ZERO, at(t0, 780)));
        out.extend(t.wrote(&sound(90, 16_384), at(t0, 800)));
        text(&out)
    }

    #[test]
    fn a_start_is_told_step_by_step_then_summed_up() {
        let (mut t, t0) = (Trace::new(), Instant::now());
        let log = started(&mut t, t0);
        assert!(log.contains("INFO play 1: a song\n"), "{log}");
        assert!(log.contains("play 1 +600 ms: Soloist plays “Night Drive”"), "{log}");
        assert_eq!(log.matches("first samples").count(), 1, "{log}");
        assert!(log.contains("play 1: sound after 800 ms (Web API 200, Soloist plays 600, stream 650, samples 660, Matte's player 780)\n"), "{log}");
        assert!(!log.contains("WARN"), "{log}");
        assert_eq!(t.check(at(t0, 60_000)), (vec![], false), "over: it can't stall");
    }

    #[test]
    fn a_start_without_sound_says_how_far_it_got_once() {
        let t0 = Instant::now();
        let stall = |prepare: &dyn Fn(&mut Trace)| {
            let mut t = Trace::new();
            t.begin("a song", t0);
            prepare(&mut t);
            assert!(!t.check(at(t0, 7_900)).1);
            let (lines, stalled) = t.check(at(t0, 8_000));
            assert!(stalled);
            assert!(!t.check(at(t0, 9_000)).1, "once");
            text(&lines)
        };
        assert!(stall(&|_| {}).contains("Soloist never said it plays (done: nothing)"));
        assert!(stall(&|t| drop(t.soloist_plays("x", t0))).contains("sent no samples"));
        let samples = |t: &mut Trace| {
            t.stream(44_100, 2, false, t0);
            t.samples(t0);
        };
        assert!(stall(&samples).contains("didn't open the stream"));
        let open = |t: &mut Trace| {
            samples(t);
            t.opened(44_100, 2, Duration::ZERO, t0);
            t.writing(Duration::ZERO, t0);
        };
        let log = stall(&open);
        assert!(log.contains("takes no samples"), "{log}");
    }

    #[test]
    fn the_last_songs_samples_arent_the_next_ones_sound() {
        let (mut t, t0) = (Trace::new(), Instant::now());
        started(&mut t, t0);
        t.begin("another", at(t0, 5_000));
        assert_eq!(t.samples(at(t0, 5_050)), vec![]);
        assert!(!text(&t.wrote(&sound(90, 9_000), at(t0, 5_060))).contains("sound after"));
        t.stream(44_100, 2, true, at(t0, 5_300));
        t.samples(at(t0, 5_310));
        t.opened(44_100, 2, Duration::ZERO, at(t0, 5_400));
        assert!(text(&t.wrote(&sound(90, 9_000), at(t0, 5_410))).contains("play 2: sound after 410 ms"));
    }

    #[test]
    fn a_phone_starts_one_but_late_news_of_the_last_doesnt() {
        let (mut t, t0) = (Trace::new(), Instant::now());
        started(&mut t, t0);
        assert_eq!(text(&t.soloist_plays("x", at(t0, 1_000))), "INFO Soloist plays x\n");
        assert!(text(&t.soloist_plays("y", at(t0, 9_000))).contains("play 2: not from the remote"));
    }

    #[test]
    fn the_last_song_ending_doesnt_end_the_next_start() {
        let (mut t, t0) = (Trace::new(), Instant::now());
        t.begin("a song", t0);
        assert_eq!(t.give_up("Soloist is idle", false, at(t0, 100)), vec![]);
        t.soloist_plays("x", at(t0, 200));
        assert!(text(&t.give_up("Soloist is paused", false, at(t0, 300))).contains("play 1 +300 ms: ended before any sound"));
        t.begin("a song", at(t0, 400));
        assert!(text(&t.give_up("paused on the remote", true, at(t0, 500))).contains("play 2"));
        assert_eq!(t.check(at(t0, 60_000)), (vec![], false), "a pause isn't a stall");
    }

    #[test]
    fn gaps_and_stuck_players_are_warnings_but_a_pause_isnt() {
        let (mut t, t0) = (Trace::new(), Instant::now());
        started(&mut t, t0);
        assert_eq!(t.writing(Duration::from_millis(90), at(t0, 900)), vec![]);
        t.wrote(&sound(90, 9_000), at(t0, 990));
        assert!(text(&t.writing(Duration::from_millis(450), at(t0, 1_440))).contains("WARN a gap in the sound: Soloist's samples came 450 ms late"));
        // The player takes nothing: told once while it lasts.
        assert!(text(&t.check(at(t0, 3_500)).0).contains("WARN Matte's player has taken no samples for 2060 ms"));
        assert_eq!(t.check(at(t0, 4_500)).0, vec![]);
        t.wrote(&sound(90, 9_000), at(t0, 4_600));
        // Paused a minute with samples on their way: no one's late.
        t.writing(Duration::ZERO, at(t0, 4_600));
        assert!(text(&t.hold(true, at(t0, 4_700))).contains("1 gaps"));
        assert_eq!(t.check(at(t0, 30_000)).0, vec![]);
        t.hold(false, at(t0, 64_700));
        t.wrote(&sound(90, 9_000), at(t0, 64_720));
        assert_eq!(t.writing(Duration::from_secs(60), at(t0, 64_730)), vec![]);
        t.wrote(&sound(90, 9_000), at(t0, 64_750));
        // The music stops coming: told once.
        assert_eq!(t.starved(Duration::from_secs(1), at(t0, 65_800)), vec![]);
        assert!(text(&t.starved(Duration::from_secs(3), at(t0, 67_800))).contains("WARN no samples from Soloist for 3000 ms"));
        assert_eq!(t.starved(Duration::from_secs(4), at(t0, 68_800)), vec![]);
    }

    #[test]
    fn the_sound_is_reported_soon_then_now_and_then() {
        let (mut t, t0) = (Trace::new(), Instant::now());
        started(&mut t, t0);
        let mut log = Vec::new();
        for n in 1..=700u64 {
            let now = at(t0, 800 + n * 100);
            log.extend(t.writing(Duration::from_millis(5), now));
            log.extend(t.wrote(&sound(100, 16_384), now));
        }
        let log = text(&log);
        assert_eq!(log.lines().count(), 3, "at 5, 35 and 65 s: {log}");
        assert!(
            log.contains("INFO playing: 30.0 s of sound in 30.0 s, loudest -6 dB, longest wait 5 ms for Soloist, 0 ms for Matte's player, 0 gaps"),
            "{log}"
        );
    }

    #[test]
    fn silence_is_told_from_sound() {
        let (mut t, t0) = (Trace::new(), Instant::now());
        t.begin("a song", t0);
        t.stream(44_100, 2, false, t0);
        t.samples(t0);
        t.opened(44_100, 2, Duration::ZERO, t0);
        assert!(text(&t.wrote(&sound(90, 0), at(t0, 10))).contains("silent so far"));
        assert!(text(&t.wrote(&sound(90, 0), at(t0, 6_000))).contains("loudest silence"));
        assert!(text(&t.wrote(&sound(90, 3_277), at(t0, 6_100))).contains("isn't silence any more (-20 dB)"));
    }
}
