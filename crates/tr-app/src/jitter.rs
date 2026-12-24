//! Audio jitter buffer: decoded PCM goes in as packets arrive, the output
//! device pulls it at its own pace.
//!
//! Network packets come in bursts and gaps; the device wants a steady flow.
//! The buffer waits until `target` is queued before playing (priming), plays
//! silence and primes again when it runs dry, and drops the oldest audio
//! when more than `max` piles up (after a stall), so latency stays bounded
//! instead of growing forever.

use std::collections::VecDeque;

pub struct Jitter {
    buf: VecDeque<f32>,
    channels: usize,
    target: usize,
    max: usize,
    primed: bool,
    underruns: u64,
    dropped_frames: u64,
}

impl Jitter {
    /// `target` and `max` in frames (one sample per channel).
    pub fn new(channels: usize, target: usize, max: usize) -> Self {
        assert!(channels > 0 && target > 0 && max > target);
        Self {
            buf: VecDeque::with_capacity((max + target) * channels),
            channels,
            target,
            max,
            primed: false,
            underruns: 0,
            dropped_frames: 0,
        }
    }

    pub fn queued_frames(&self) -> usize {
        self.buf.len() / self.channels
    }

    pub fn underruns(&self) -> u64 {
        self.underruns
    }

    pub fn dropped_frames(&self) -> u64 {
        self.dropped_frames
    }

    /// Queue interleaved samples. A trailing partial frame is ignored so
    /// channels never get swapped.
    pub fn push(&mut self, samples: &[f32]) {
        let whole = samples.len() - samples.len() % self.channels;
        self.buf.extend(&samples[..whole]);
        let frames = self.queued_frames();
        if frames > self.max {
            let drop = (frames - self.target) * self.channels;
            self.buf.drain(..drop);
            self.dropped_frames += (frames - self.target) as u64;
        }
    }

    /// Fill `out` (interleaved) with audio, or silence while priming.
    pub fn pull(&mut self, out: &mut [f32]) {
        if !self.primed {
            if self.queued_frames() < self.target {
                out.fill(0.0);
                return;
            }
            self.primed = true;
        }
        let n = out.len().min(self.buf.len());
        for (o, s) in out.iter_mut().zip(self.buf.drain(..n)) {
            *o = s;
        }
        if n < out.len() {
            out[n..].fill(0.0);
            self.primed = false;
            self.underruns += 1;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ramp(frames: usize, start: f32) -> Vec<f32> {
        (0..frames * 2).map(|i| start + i as f32).collect()
    }

    #[test]
    fn silent_until_target_then_plays_in_order() {
        let mut j = Jitter::new(2, 4, 16);
        j.push(&ramp(3, 0.0));
        let mut out = [9.0; 4];
        j.pull(&mut out);
        assert_eq!(out, [0.0; 4], "3 frames < target 4: priming");
        assert_eq!(j.queued_frames(), 3, "priming does not consume");
        j.push(&ramp(1, 6.0));
        let mut out = [0.0; 6];
        j.pull(&mut out);
        assert_eq!(out, [0.0, 1.0, 2.0, 3.0, 4.0, 5.0]);
    }

    #[test]
    fn running_dry_pads_with_silence_and_primes_again() {
        let mut j = Jitter::new(2, 2, 16);
        j.push(&ramp(2, 1.0));
        let mut out = [7.0; 6];
        j.pull(&mut out);
        assert_eq!(out, [1.0, 2.0, 3.0, 4.0, 0.0, 0.0]);
        assert_eq!(j.underruns(), 1);
        // One frame back is not enough to resume: target is 2.
        j.push(&ramp(1, 10.0));
        let mut out = [7.0; 2];
        j.pull(&mut out);
        assert_eq!(out, [0.0, 0.0]);
    }

    #[test]
    fn pile_up_drops_oldest_down_to_target() {
        let mut j = Jitter::new(2, 2, 4);
        j.push(&ramp(5, 0.0)); // 5 > max 4: keep the newest 2
        assert_eq!(j.queued_frames(), 2);
        assert_eq!(j.dropped_frames(), 3);
        let mut out = [0.0; 4];
        j.pull(&mut out);
        assert_eq!(out, [6.0, 7.0, 8.0, 9.0], "newest audio kept");
    }

    #[test]
    fn partial_frames_never_swap_channels() {
        let mut j = Jitter::new(2, 1, 8);
        j.push(&[1.0, 2.0, 3.0]); // half a frame trailing
        j.push(&[4.0, 5.0]);
        let mut out = [0.0; 4];
        j.pull(&mut out);
        assert_eq!(out, [1.0, 2.0, 4.0, 5.0]);
    }

    #[test]
    fn empty_push_and_empty_pull_are_harmless() {
        let mut j = Jitter::new(2, 1, 8);
        j.push(&[]);
        j.pull(&mut []);
        assert_eq!(j.queued_frames(), 0);
        assert_eq!(j.underruns(), 0);
    }
}
