//! What plays in a call, and what's lined up after it.

use std::{
    collections::VecDeque,
    time::{Duration, Instant},
};

use crate::{Source, TrackInfo};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct QueuedTrack {
    /// Tells tracks apart, even the same source added twice.
    pub id: u64,
    pub source: Source,
    /// A name known before it plays, like a playlist's.
    pub name: Option<String>,
    /// Known once it starts.
    pub info: Option<TrackInfo>,
}

impl QueuedTrack {
    pub fn title(&self) -> String {
        self.info.as_ref().and_then(|info| info.title.clone()).or_else(|| self.name.clone()).unwrap_or_else(|| self.source.label())
    }
}

/// The track playing and those after it. Each method that needs something
/// played returns the source to hand to [`crate::Connection::play`].
#[derive(Debug, Default)]
pub struct Queue {
    pub current: Option<QueuedTrack>,
    pub upcoming: VecDeque<QueuedTrack>,
    pub paused: bool,
    /// When the current track started or was last resumed, if it's playing.
    since: Option<Instant>,
    /// How far it got before that.
    played: Duration,
    next_id: u64,
}

impl Queue {
    /// Adds to the end; plays it now if nothing is playing.
    pub fn add(&mut self, source: Source) -> Option<Source> {
        self.add_named(source, None)
    }

    /// Adds with a name to show until it plays.
    pub fn add_named(&mut self, source: Source, name: Option<String>) -> Option<Source> {
        self.next_id += 1;
        let track = QueuedTrack { id: self.next_id, source, name, info: None };
        if self.current.is_none() {
            let source = track.source.clone();
            self.start(track);
            return Some(source);
        }
        self.upcoming.push_back(track);
        None
    }

    /// The current track ended, failed or was skipped: on to the next.
    /// Plays `source` now in place of what's playing, keeping what's up next.
    pub fn play_now(&mut self, source: Source, name: Option<String>) -> Source {
        self.next_id += 1;
        self.start(QueuedTrack { id: self.next_id, source: source.clone(), name, info: None });
        source
    }

    pub fn advance(&mut self) -> Option<Source> {
        self.current = None;
        self.since = None;
        self.played = Duration::ZERO;
        self.paused = false;
        let next = self.upcoming.pop_front()?;
        let source = next.source.clone();
        self.start(next);
        Some(source)
    }

    fn start(&mut self, track: QueuedTrack) {
        self.current = Some(track);
        self.paused = false;
        self.played = Duration::ZERO;
        // The clock starts once it really plays.
        self.since = None;
    }

    /// The current track started playing.
    pub fn started(&mut self, info: TrackInfo, now: Instant) {
        if let Some(current) = &mut self.current {
            current.info = Some(info);
            if !self.paused {
                self.since = Some(now);
            }
        }
    }

    pub fn pause(&mut self, now: Instant) {
        if let Some(since) = self.since.take() {
            self.played += now - since;
        }
        self.paused = true;
    }

    pub fn resume(&mut self, now: Instant) {
        self.paused = false;
        if self.current.as_ref().is_some_and(|current| current.info.is_some()) {
            self.since = Some(now);
        }
    }

    /// Moves the clock to `to`, for a seek.
    pub fn seek(&mut self, to: Duration, now: Instant) {
        self.played = to;
        if self.since.is_some() {
            self.since = Some(now);
        }
    }

    /// Whether audio is going out right now.
    pub fn is_playing(&self) -> bool {
        self.since.is_some()
    }

    /// How far into the current track it is.
    pub fn position(&self, now: Instant) -> Duration {
        let position = self.played + self.since.map_or(Duration::ZERO, |since| now - since);
        match self.current.as_ref().and_then(|current| current.info.as_ref()?.duration) {
            Some(duration) => position.min(duration),
            None => position,
        }
    }

    /// Takes a track out of what's lined up.
    pub fn remove(&mut self, id: u64) {
        self.upcoming.retain(|track| track.id != id);
    }

    /// Empties everything, the current track too.
    pub fn clear(&mut self) {
        self.current = None;
        self.upcoming.clear();
        self.since = None;
        self.played = Duration::ZERO;
        self.paused = false;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn link(name: &str) -> Source {
        Source::Link(name.into())
    }

    #[test]
    fn plays_in_order() {
        let mut queue = Queue::default();
        assert_eq!(queue.add(link("a")), Some(link("a")));
        assert_eq!(queue.add(link("b")), None);
        assert_eq!(queue.add(link("c")), None);
        let b = queue.upcoming[0].id;
        queue.remove(b);
        assert_eq!(queue.advance(), Some(link("c")));
        assert_eq!(queue.advance(), None);
        assert!(queue.current.is_none());
        assert_eq!(queue.add(link("d")), Some(link("d")));
    }

    #[test]
    fn plays_now_keeping_whats_next() {
        let mut queue = Queue::default();
        queue.add(link("a"));
        queue.add(link("b"));
        assert_eq!(queue.play_now(link("x"), None), link("x"));
        assert_eq!(queue.current.as_ref().map(|track| track.source.clone()), Some(link("x")));
        assert_eq!(queue.upcoming.len(), 1);
        assert_eq!(queue.advance(), Some(link("b")));
    }

    #[test]
    fn keeps_time_across_pauses() {
        let mut queue = Queue::default();
        let start = Instant::now();
        queue.add(link("a"));
        assert_eq!(queue.position(start + Duration::from_secs(5)), Duration::ZERO);
        queue.started(TrackInfo { duration: Some(Duration::from_secs(60)), ..TrackInfo::default() }, start);
        assert!(queue.is_playing());
        queue.pause(start + Duration::from_secs(10));
        assert_eq!(queue.position(start + Duration::from_secs(30)), Duration::from_secs(10));
        queue.resume(start + Duration::from_secs(30));
        assert_eq!(queue.position(start + Duration::from_secs(35)), Duration::from_secs(15));
        assert_eq!(queue.position(start + Duration::from_secs(500)), Duration::from_secs(60));
    }
}
