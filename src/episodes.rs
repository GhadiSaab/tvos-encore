//! Where each podcast episode stopped: noted on this TV while it plays,
//! so the next play picks it up there, rows show how far each one is, and
//! Home has the ones to go back to. Spotify's own resume point (an
//! episode's `resume_point`, with the `user-read-playback-position`
//! scope) stands in for episodes this TV hasn't played.

use crate::catalog::{Item, Kind};
use serde::{Deserialize, Serialize};

/// In local storage.
pub const KEY: &str = "episode-progress";
/// Episodes remembered.
const KEPT: usize = 60;
/// Under this, an episode wasn't really started.
pub const STARTED_MS: u64 = 10_000;
/// The last of an episode (credits, a trailer): it counts as played.
const END_MS: u64 = 30_000;
/// Resuming goes back a little, to pick up the sentence.
const BACK_MS: u64 = 3_000;

/// One episode's place.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Place {
    pub item: Item,
    pub at_ms: u64,
    pub duration_ms: u64,
    pub finished: bool,
    /// When it was noted (Unix seconds).
    pub when: u64,
}

impl Place {
    /// How far through, 0 to 1.
    pub fn fraction(&self) -> f32 {
        if self.duration_ms == 0 {
            return 0.0;
        }
        (self.at_ms as f32 / self.duration_ms as f32).clamp(0.0, 1.0)
    }

    /// In steps of 2 %: what a row's bar shows.
    fn step(&self) -> u64 {
        self.at_ms * 50 / self.duration_ms.max(1)
    }
}

/// Played to (or nearly to) its end.
pub fn finished(at_ms: u64, duration_ms: u64) -> bool {
    duration_ms > 0 && (at_ms + END_MS >= duration_ms || at_ms as f64 >= duration_ms as f64 * 0.95)
}

/// How far an episode is, for its row or tile.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Progress {
    NotStarted,
    /// Started: how far (0 to 1) and what's left (ms).
    Started {
        fraction: f32,
        left_ms: u64,
    },
    Played,
}

/// The episodes noted, the latest first.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Episodes {
    #[serde(default)]
    pub places: Vec<Place>,
}

impl Episodes {
    pub fn place(&self, uri: &str) -> Option<&Place> {
        self.places.iter().find(|p| p.item.uri == uri)
    }

    /// `item` is at `at_ms` now. Whether what the rows show changed (an
    /// episode started or finished, its bar moved, another one on top).
    pub fn note(&mut self, item: &Item, at_ms: u64, duration_ms: u64, when: u64) -> bool {
        if item.kind != Kind::Episode || item.uri.is_empty() {
            return false;
        }
        let duration_ms = if duration_ms > 0 { duration_ms } else { item.duration_ms };
        let done = finished(at_ms, duration_ms);
        let old = self.places.iter().position(|p| p.item.uri == item.uri);
        // Barely started: nothing to keep, and nothing to lose (an episode
        // starting over is at 0 a moment before it resumes, and a played
        // one stays played until it's really under way again).
        if at_ms < STARTED_MS && !done {
            return false;
        }
        let before = old.map(|i| self.places.remove(i));
        let finished = done;
        let mut item = item.clone();
        item.resume_ms = 0;
        item.played = false;
        let place = Place { item, at_ms, duration_ms, finished, when };
        let changed = old != Some(0) || before.as_ref().is_none_or(|b| b.finished != place.finished || b.step() != place.step());
        self.places.insert(0, place);
        self.places.truncate(KEPT);
        changed
    }

    /// Where to start `item`: where it stopped (here, or on Spotify), a
    /// little before; from the start once it was played.
    pub fn start_at(&self, item: &Item) -> u64 {
        if item.kind != Kind::Episode {
            return 0;
        }
        let (at, done) = match self.place(&item.uri) {
            Some(p) => (p.at_ms, p.finished),
            None => (item.resume_ms, item.played),
        };
        if done || at < STARTED_MS {
            0
        } else {
            at.saturating_sub(BACK_MS)
        }
    }

    pub fn progress(&self, item: &Item) -> Progress {
        if item.kind != Kind::Episode {
            return Progress::NotStarted;
        }
        let (at, duration, done) = match self.place(&item.uri) {
            Some(p) => (p.at_ms, p.duration_ms, p.finished),
            None => (item.resume_ms, item.duration_ms, item.played),
        };
        if done {
            Progress::Played
        } else if at >= STARTED_MS && duration > 0 {
            Progress::Started { fraction: (at as f32 / duration as f32).clamp(0.0, 1.0), left_ms: duration.saturating_sub(at) }
        } else {
            Progress::NotStarted
        }
    }

    /// Started and not finished, the latest first.
    pub fn continuing(&self) -> impl Iterator<Item = &Place> {
        self.places.iter().filter(|p| !p.finished && p.at_ms >= STARTED_MS)
    }
}

/// "12 min left", "1 h 5 min left".
pub fn left(ms: u64) -> String {
    let min = ms.div_ceil(60_000).max(1);
    if min >= 60 {
        format!("{} h {} min left", min / 60, min % 60)
    } else {
        format!("{min} min left")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const HOUR: u64 = 3_600_000;

    fn episode(n: u32) -> Item {
        Item { uri: format!("spotify:episode:{n}"), kind: Kind::Episode, title: format!("Episode {n}"), duration_ms: HOUR, ..Default::default() }
    }

    #[test]
    fn an_episode_stopped_halfway_resumes_there_a_little_before() {
        let mut e = Episodes::default();
        let ep = episode(1);
        assert!(!e.note(&ep, 4_000, HOUR, 1), "barely started: nothing kept");
        assert_eq!(e.start_at(&ep), 0);
        assert!(e.note(&ep, HOUR / 2, HOUR, 2));
        assert_eq!(e.start_at(&ep), HOUR / 2 - BACK_MS);
        assert_eq!(e.progress(&ep), Progress::Started { fraction: 0.5, left_ms: HOUR / 2 });
        assert_eq!(e.continuing().count(), 1);
    }

    #[test]
    fn starting_over_a_moment_before_resuming_loses_nothing() {
        let mut e = Episodes::default();
        let ep = episode(1);
        e.note(&ep, HOUR / 2, HOUR, 1);
        assert!(!e.note(&ep, 0, HOUR, 2));
        assert_eq!(e.start_at(&ep), HOUR / 2 - BACK_MS);
    }

    #[test]
    fn near_its_end_it_counts_as_played_and_starts_over() {
        let mut e = Episodes::default();
        let ep = episode(1);
        e.note(&ep, HOUR - 20_000, HOUR, 1);
        assert_eq!(e.progress(&ep), Progress::Played);
        assert_eq!(e.start_at(&ep), 0);
        assert_eq!(e.continuing().count(), 0);
        // Played again: still played at its start, under way after.
        assert!(!e.note(&ep, 2_000, HOUR, 2));
        assert_eq!(e.progress(&ep), Progress::Played);
        e.note(&ep, 60_000, HOUR, 3);
        assert!(matches!(e.progress(&ep), Progress::Started { .. }));
    }

    #[test]
    fn the_rows_change_only_when_the_bar_would_move() {
        let mut e = Episodes::default();
        let ep = episode(1);
        assert!(e.note(&ep, 600_000, HOUR, 1));
        assert!(!e.note(&ep, 605_000, HOUR, 2), "under 2 %: same bar");
        assert!(e.note(&ep, 700_000, HOUR, 3));
        // Another on top, then this one again: the order changed.
        assert!(e.note(&episode(2), 600_000, HOUR, 4));
        assert!(e.note(&ep, 700_000, HOUR, 5));
        assert_eq!(e.continuing().map(|p| p.item.uri.as_str()).collect::<Vec<_>>(), ["spotify:episode:1", "spotify:episode:2"]);
    }

    #[test]
    fn spotify_s_resume_point_stands_in_for_episodes_not_played_here() {
        let e = Episodes::default();
        let mut ep = episode(1);
        ep.resume_ms = 1_200_000;
        assert_eq!(e.start_at(&ep), 1_200_000 - BACK_MS);
        assert!(matches!(e.progress(&ep), Progress::Started { left_ms: 2_400_000, .. }));
        ep.played = true;
        assert_eq!(e.start_at(&ep), 0);
        assert_eq!(e.progress(&ep), Progress::Played);
        // Songs have no place.
        let song = Item { kind: Kind::Track, resume_ms: 50_000, ..episode(2) };
        assert_eq!(e.start_at(&song), 0);
    }

    #[test]
    fn sixty_are_kept_and_what_s_left_reads_well() {
        let mut e = Episodes::default();
        for n in 0..70 {
            e.note(&episode(n), 600_000, HOUR, n as u64);
        }
        assert_eq!(e.places.len(), KEPT);
        assert_eq!(e.places[0].item.uri, "spotify:episode:69");
        assert_eq!(left(12 * 60_000 - 1), "12 min left");
        assert_eq!(left(65 * 60_000), "1 h 5 min left");
        assert_eq!(left(10), "1 min left");
    }
}
