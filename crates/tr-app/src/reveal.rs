//! When the session toolbar shows: on connect and when asked for, hiding by
//! itself after a moment unless pinned or in use.

use std::time::{Duration, Instant};

/// Same as the web viewer.
const HIDE_AFTER: Duration = Duration::from_millis(2400);

#[derive(Debug)]
pub struct Reveal {
    pinned: bool,
    visible: bool,
    hide_at: Instant,
}

impl Reveal {
    /// Visible from the start, so a new session shows where the bar is.
    pub fn new(pinned: bool, now: Instant) -> Self {
        Self {
            pinned,
            visible: true,
            hide_at: now + HIDE_AFTER,
        }
    }

    pub fn visible(&self) -> bool {
        self.visible
    }

    pub fn pinned(&self) -> bool {
        self.pinned
    }

    pub fn show(&mut self, now: Instant) {
        self.visible = true;
        self.hide_at = now + HIDE_AFTER;
    }

    pub fn set_pinned(&mut self, pinned: bool, now: Instant) {
        self.pinned = pinned;
        self.show(now);
    }

    /// Hide if it is time. `in_use`: the pointer is over the bar or one of
    /// its menus is open. Returns when to ask again, `None` when there is
    /// nothing left to wait for.
    pub fn tick(&mut self, now: Instant, in_use: bool) -> Option<Duration> {
        if self.pinned || !self.visible {
            return None;
        }
        if in_use {
            self.hide_at = now + HIDE_AFTER;
        }
        let left = self.hide_at.saturating_duration_since(now);
        if left.is_zero() {
            self.visible = false;
            return None;
        }
        Some(left)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const MS: Duration = Duration::from_millis(1);

    #[test]
    fn hides_exactly_when_the_time_is_up() {
        let t = Instant::now();
        let mut r = Reveal::new(false, t);
        assert_eq!(r.tick(t, false), Some(HIDE_AFTER));
        assert_eq!(r.tick(t + HIDE_AFTER - MS, false), Some(MS));
        assert!(r.visible());
        assert_eq!(r.tick(t + HIDE_AFTER, false), None);
        assert!(!r.visible());
    }

    #[test]
    fn use_restarts_the_countdown_even_when_overdue() {
        let t = Instant::now();
        let mut r = Reveal::new(false, t);
        let late = t + HIDE_AFTER * 3;
        assert_eq!(r.tick(late, true), Some(HIDE_AFTER));
        assert!(r.visible());
        assert_eq!(r.tick(late + HIDE_AFTER, false), None);
        assert!(!r.visible());
    }

    #[test]
    fn pinned_stays_and_unpinning_starts_a_full_countdown() {
        let t = Instant::now();
        let mut r = Reveal::new(true, t);
        let later = t + HIDE_AFTER * 10;
        assert_eq!(r.tick(later, false), None);
        assert!(r.visible());
        r.set_pinned(false, later);
        assert_eq!(r.tick(later, false), Some(HIDE_AFTER));
    }

    #[test]
    fn a_late_tick_does_not_bring_a_hidden_bar_back() {
        let t = Instant::now();
        let mut r = Reveal::new(false, t);
        r.tick(t + HIDE_AFTER, false);
        assert_eq!(r.tick(t + HIDE_AFTER * 2, true), None);
        assert!(!r.visible());
        r.show(t + HIDE_AFTER * 2);
        assert!(r.visible());
    }
}
