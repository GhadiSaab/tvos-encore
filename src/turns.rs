//! One stream asked of Matte at a time, and none dropped half open.
//!
//! Fast forward makes Soloist drop its sound several times within a few
//! milliseconds, and each time the sound goes on in a new stream. Matte's
//! player opens a stream on a thread of its own, and one that ends
//! meanwhile can make it wait for that stream for ever, or end the next one
//! with the error of the last. So:
//!
//! - a stream wanted while Matte opens another takes that one's pipe, as
//!   nothing was written into it yet;
//! - a stream that just opened plays (held) for [`SETTLE`] before the next
//!   takes its place;
//! - of those that waited, only the newest is asked for.

use crate::audio::SinkCall;
use std::time::{Duration, Instant};

/// Matte answers within its own 5 seconds; without an answer after this,
/// the next stream is asked for anyway.
const LATE: Duration = Duration::from_secs(6);

/// How long the player has with a stream's first samples to open it.
const SETTLE: Duration = Duration::from_millis(300);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Next {
    Start { gen: u64, rate: u32, channels: u16, held: bool },
    Stop,
}

#[derive(Default)]
pub struct Turns {
    /// Until when Matte may still be busy with the last stream.
    busy: Option<Instant>,
    /// Matte owes an answer for it.
    asked: bool,
    /// The last stream asked for.
    gen: u64,
    format: (u32, u16),
    /// What to ask once Matte is done with it.
    next: Option<Next>,
}

/// What Matte's news means for the stream.
#[derive(Debug, PartialEq, Eq)]
pub enum News {
    /// Its pipe is for this generation; ask this too.
    Give(u64, Option<SinkCall>),
    /// It's of no use any more: ask this instead.
    Ask(Vec<SinkCall>),
    /// It's the stream that should play.
    Current,
}

impl Turns {
    fn busy(&self, now: Instant) -> bool {
        self.busy.is_some_and(|until| now < until)
    }

    fn start(&mut self, gen: u64, rate: u32, channels: u16, now: Instant) -> SinkCall {
        self.busy = Some(now + LATE);
        self.asked = true;
        self.gen = gen;
        self.format = (rate, channels);
        SinkCall::Start { gen, rate, channels }
    }

    /// Soloist's sound asks for `call`: what to ask Matte now.
    pub fn call(&mut self, call: SinkCall, now: Instant) -> Vec<SinkCall> {
        if !self.busy(now) {
            self.next = None;
            return vec![match call {
                SinkCall::Start { gen, rate, channels } => self.start(gen, rate, channels, now),
                other => other,
            }];
        }
        match (call, &mut self.next) {
            (SinkCall::Start { gen, rate, channels }, next) => *next = Some(Next::Start { gen, rate, channels, held: false }),
            (SinkCall::Stop, next) => *next = Some(Next::Stop),
            (SinkCall::Pause, Some(Next::Start { held, .. })) => *held = true,
            (SinkCall::Resume, Some(Next::Start { held, .. })) => *held = false,
            (SinkCall::Pause | SinkCall::Resume, Some(Next::Stop)) => {}
            (SinkCall::Pause | SinkCall::Resume, None) => return vec![call],
        }
        Vec::new()
    }

    /// Matte gave a stream's pipe.
    pub fn started(&mut self, now: Instant) -> News {
        self.asked = false;
        self.busy = Some(now + SETTLE);
        match self.next {
            None => News::Give(self.gen, None),
            Some(Next::Start { gen, rate, channels, held }) if (rate, channels) == self.format => {
                self.next = None;
                self.gen = gen;
                News::Give(gen, Some(if held { SinkCall::Pause } else { SinkCall::Resume }))
            }
            Some(_) => News::Ask(self.go_on(true, now)),
        }
    }

    /// Matte ended a stream, or refused it (`failed`).
    pub fn ended(&mut self, failed: bool, now: Instant) -> News {
        // While it owes an answer: the end of the stream before.
        if !failed && self.asked {
            return News::Current;
        }
        self.asked = false;
        self.busy = None;
        if self.next.is_none() {
            return News::Current;
        }
        News::Ask(self.go_on(false, now))
    }

    /// When [`Turns::check`] has something to do, if nothing comes first.
    pub fn due(&self, now: Instant) -> Option<Duration> {
        self.next?;
        Some(self.busy.map_or(Duration::ZERO, |until| until.saturating_duration_since(now)))
    }

    /// What waited, if its time has come.
    pub fn check(&mut self, now: Instant) -> Vec<SinkCall> {
        if self.next.is_none() || self.busy(now) {
            return Vec::new();
        }
        self.go_on(true, now)
    }

    fn go_on(&mut self, open: bool, now: Instant) -> Vec<SinkCall> {
        self.busy = None;
        self.asked = false;
        let mut calls = Vec::new();
        if open {
            calls.push(SinkCall::Stop);
        }
        if let Some(Next::Start { gen, rate, channels, held }) = self.next.take() {
            calls.push(self.start(gen, rate, channels, now));
            if held {
                calls.push(SinkCall::Pause);
            }
        }
        calls
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use SinkCall::{Pause, Resume, Stop};

    fn start(gen: u64) -> SinkCall {
        SinkCall::Start { gen, rate: 44_100, channels: 2 }
    }

    /// What a seek asks: Soloist holds its sound, drops it and goes on.
    fn seek(t: &mut Turns, gen: u64, now: Instant) -> Vec<SinkCall> {
        [Pause, Stop, start(gen), Resume].into_iter().flat_map(|c| t.call(c, now)).collect()
    }

    #[test]
    fn one_seek_asks_at_once() {
        let (mut t, now) = (Turns::default(), Instant::now());
        assert_eq!(seek(&mut t, 1, now), [Pause, Stop, start(1), Resume]);
        assert_eq!(t.ended(false, now), News::Current, "the stream before");
        assert_eq!(t.started(now), News::Give(1, None));
        assert_eq!(t.due(now), None);
        assert_eq!(seek(&mut t, 2, now + SETTLE), [Pause, Stop, start(2), Resume]);
    }

    #[test]
    fn seeks_while_a_stream_opens_take_its_pipe() {
        let (mut t, now) = (Turns::default(), Instant::now());
        seek(&mut t, 1, now);
        assert_eq!(seek(&mut t, 2, now), [Pause], "that stream is held; nothing else is asked");
        assert!(seek(&mut t, 3, now).is_empty());
        assert_eq!(t.started(now), News::Give(3, Some(Resume)));
        t.call(start(4), now + SETTLE);
        t.call(start(5), now + SETTLE);
        t.call(Pause, now + SETTLE);
        assert_eq!(t.started(now + SETTLE), News::Give(5, Some(Pause)));
    }

    #[test]
    fn a_stream_that_just_opened_is_not_dropped_at_once() {
        let (mut t, now) = (Turns::default(), Instant::now());
        seek(&mut t, 1, now);
        t.started(now);
        assert_eq!(seek(&mut t, 2, now), [Pause], "no old sound meanwhile");
        assert!(seek(&mut t, 3, now + SETTLE / 2).is_empty());
        assert_eq!(t.due(now + SETTLE / 2), Some(SETTLE / 2));
        assert!(t.check(now + SETTLE / 2).is_empty());
        assert_eq!(t.check(now + SETTLE), [Stop, start(3)]);
        assert_eq!(t.ended(false, now + SETTLE), News::Current);
        assert_eq!(t.started(now + SETTLE), News::Give(3, None));
    }

    #[test]
    fn a_stream_that_fails_makes_way_for_the_next() {
        let (mut t, now) = (Turns::default(), Instant::now());
        seek(&mut t, 1, now);
        seek(&mut t, 2, now);
        assert_eq!(t.ended(true, now), News::Ask(vec![start(2)]));
        assert_eq!(t.ended(true, now), News::Current, "the one wanted: the viewer is told");
        assert_eq!(seek(&mut t, 3, now)[2], start(3), "and the next is asked for at once");
        t.started(now);
        seek(&mut t, 4, now);
        assert_eq!(t.ended(false, now), News::Ask(vec![start(4)]), "ended by Matte while the next waited");
    }

    #[test]
    fn another_format_needs_another_stream() {
        let (mut t, now) = (Turns::default(), Instant::now());
        t.call(start(1), now);
        let other = SinkCall::Start { gen: 2, rate: 48_000, channels: 2 };
        t.call(other, now);
        assert_eq!(t.started(now), News::Ask(vec![Stop, other]));
        t.call(Stop, now);
        assert_eq!(t.started(now), News::Ask(vec![Stop]));
        assert_eq!(t.call(start(3), now), [start(3)]);
    }

    #[test]
    fn an_answer_that_never_comes_doesn_t_stop_the_music() {
        let (mut t, now) = (Turns::default(), Instant::now());
        t.call(start(1), now);
        t.call(start(2), now);
        assert!(t.check(now + LATE / 2).is_empty());
        assert_eq!(t.check(now + LATE), [Stop, start(2)]);
        assert_eq!(t.call(start(3), now + LATE * 3), [start(3)]);
    }
}
