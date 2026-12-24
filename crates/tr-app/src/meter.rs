//! The numbers over the picture: frames per second, and the round trip to
//! `tr-pad` on the host. The peak matters as much as the average, since one
//! slow packet is what a stutter is.

use std::collections::VecDeque;
use std::time::{Duration, Instant};

const FPS_WINDOW: Duration = Duration::from_secs(1);

/// Counts frames over the last second.
#[derive(Debug, Default)]
pub struct Frames {
    at: VecDeque<Instant>,
}

impl Frames {
    pub fn push(&mut self, now: Instant) {
        self.at.push_back(now);
        self.trim(now);
    }

    pub fn fps(&mut self, now: Instant) -> usize {
        self.trim(now);
        self.at.len()
    }

    fn trim(&mut self, now: Instant) {
        while self
            .at
            .front()
            .is_some_and(|t| now.saturating_duration_since(*t) >= FPS_WINDOW)
        {
            self.at.pop_front();
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Ping {
    pub average: Duration,
    pub peak: Duration,
}

fn ms(d: Duration) -> u128 {
    (d.as_micros() + 500) / 1000
}

pub fn text(fps: usize, ping: Option<Ping>) -> String {
    match ping {
        Some(p) => format!(
            "{fps} fps  ·  {} ms  ·  peak {} ms",
            ms(p.average),
            ms(p.peak)
        ),
        None => format!("{fps} fps"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn counts_only_the_last_second() {
        let mut f = Frames::default();
        let t = Instant::now();
        assert_eq!(f.fps(t), 0);
        for i in 0..120 {
            f.push(t + Duration::from_micros(16_667) * i);
        }
        let end = t + Duration::from_micros(16_667) * 119;
        assert!((59..=61).contains(&f.fps(end)), "{}", f.fps(end));
        // The picture stopped: the count must fall, not freeze.
        assert_eq!(f.fps(end + FPS_WINDOW), 0);
    }

    #[test]
    fn text_rounds_and_leaves_out_an_unknown_ping() {
        assert_eq!(text(60, None), "60 fps");
        let p = Ping {
            average: Duration::from_micros(3_500),
            peak: Duration::from_micros(75_400),
        };
        assert_eq!(text(58, Some(p)), "58 fps  ·  4 ms  ·  peak 75 ms");
    }
}
