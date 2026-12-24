//! Game mouse: turns relative movement, buttons and wheel into packets for
//! `tr-pad` on the host (see [`tr_core::mouse`]), and its acks into a ping.

use std::collections::VecDeque;
use std::time::{Duration, Instant};

use tr_core::input::Button;
use tr_core::mouse::{Ack, MouseState, Packet, Status, WHEEL_NOTCH, buttons};
use tr_core::pad::KEEPALIVE;

use crate::meter::Ping;

/// The end of game mode is sent this many times (UDP may drop one).
const OFF_RESENDS: usize = 3;
/// Without any answer for this long after switching on, there is nobody (or
/// an older `tr-pad`) at the other end.
const NO_ANSWER: Duration = Duration::from_secs(2);
/// How far back the ping looks.
const PING_WINDOW: Duration = Duration::from_secs(5);
/// Pixels of a smooth scroll that make one wheel notch.
const PIXELS_PER_NOTCH: f64 = 40.0;

/// Whether the host's end works.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Health {
    /// Fine, or too early to tell.
    Ok,
    NoAnswer,
    NoDevice,
}

#[derive(Debug)]
pub struct MouseSender {
    session: u32,
    seq: u32,
    /// When game mode was switched on.
    active: Option<Instant>,
    state: MouseState,
    /// Movement too small to send yet, so slow movement adds up.
    rest: [f64; 4],
    last_probe: Option<Instant>,
    /// Probes on their way: seq and when they left.
    pending: VecDeque<(u32, Instant)>,
    /// Round trips by when they came back.
    trips: VecDeque<(Instant, Duration)>,
    status: Option<Status>,
}

fn bit(b: Button) -> u8 {
    match b {
        Button::Left => buttons::LEFT,
        Button::Right => buttons::RIGHT,
        Button::Middle => buttons::MIDDLE,
        Button::Back => buttons::BACK,
        Button::Forward => buttons::FORWARD,
    }
}

/// Add `d` to a wrapping total, keeping the fraction for later.
fn add(total: &mut i32, rest: &mut f64, d: f64) {
    if !d.is_finite() {
        return;
    }
    *rest += d;
    let whole = rest.trunc();
    *rest -= whole;
    *total = total.wrapping_add(whole as i32);
}

impl MouseSender {
    pub fn new(session: u32) -> Self {
        Self {
            session,
            seq: 0,
            active: None,
            state: MouseState::default(),
            rest: [0.0; 4],
            last_probe: None,
            pending: VecDeque::new(),
            trips: VecDeque::new(),
            status: None,
        }
    }

    fn packet(&mut self, want_ack: Option<Instant>) -> Packet {
        self.seq = self.seq.wrapping_add(1);
        if let Some(now) = want_ack {
            self.last_probe = Some(now);
            self.pending.push_back((self.seq, now));
        }
        Packet {
            state: self.active.map(|_| self.state),
            want_ack: want_ack.is_some(),
            session: self.session,
            seq: self.seq,
        }
    }

    /// Switch on. The first packet tells the host where the totals start.
    pub fn start(&mut self, now: Instant) -> Packet {
        self.active = Some(now);
        self.status = None;
        self.state.buttons = 0;
        self.rest = [0.0; 4];
        self.packet(Some(now))
    }

    /// Switch off; the host releases every button.
    pub fn stop(&mut self) -> Vec<Packet> {
        if self.active.take().is_none() {
            return Vec::new();
        }
        (0..OFF_RESENDS).map(|_| self.packet(None)).collect()
    }

    /// A packet if the state differs from `before`.
    fn changed(&mut self, before: MouseState) -> Option<Packet> {
        (self.active.is_some() && self.state != before).then(|| self.packet(None))
    }

    /// Points moved, y downwards.
    pub fn motion(&mut self, dx: f64, dy: f64) -> Option<Packet> {
        let before = self.state;
        add(&mut self.state.x, &mut self.rest[0], dx);
        add(&mut self.state.y, &mut self.rest[1], dy);
        self.changed(before)
    }

    pub fn button(&mut self, b: Button, down: bool) -> Option<Packet> {
        let before = self.state;
        if down {
            self.state.buttons |= bit(b);
        } else {
            self.state.buttons &= !bit(b);
        }
        self.changed(before)
    }

    /// Pixels scrolled, y downwards.
    pub fn wheel(&mut self, dx: f64, dy: f64) -> Option<Packet> {
        let before = self.state;
        let k = f64::from(WHEEL_NOTCH) / PIXELS_PER_NOTCH;
        add(&mut self.state.wheel_x, &mut self.rest[2], dx * k);
        add(&mut self.state.wheel_y, &mut self.rest[3], dy * k);
        self.changed(before)
    }

    /// Call often. Returns the regular packet that keeps held buttons alive
    /// on the host and measures the ping; when game mode is off, only if
    /// `measure`.
    pub fn tick(&mut self, now: Instant, measure: bool) -> Option<Packet> {
        while self
            .pending
            .front()
            .is_some_and(|(_, t)| now.saturating_duration_since(*t) > PING_WINDOW)
        {
            self.pending.pop_front();
        }
        let due = self
            .last_probe
            .is_none_or(|t| now.saturating_duration_since(t) >= KEEPALIVE);
        ((self.active.is_some() || measure) && due).then(|| self.packet(Some(now)))
    }

    /// An ack that came in at `at`.
    pub fn on_ack(&mut self, ack: Ack, at: Instant) {
        if ack.session != self.session {
            return;
        }
        let Some(i) = self.pending.iter().position(|(s, _)| *s == ack.seq) else {
            return;
        };
        let (_, sent) = self.pending.remove(i).expect("just found");
        self.trips
            .push_back((at, at.saturating_duration_since(sent)));
        // An answer to a probe from before switching on says nothing about
        // the device.
        if self.active.is_some_and(|t| sent >= t) {
            self.status = Some(ack.status);
        }
    }

    pub fn health(&self, now: Instant) -> Health {
        match (self.active, self.status) {
            (Some(_), Some(Status::Failed)) => Health::NoDevice,
            (Some(t), None) if now.saturating_duration_since(t) >= NO_ANSWER => Health::NoAnswer,
            _ => Health::Ok,
        }
    }

    /// Over the last few seconds; `None` when nothing came back.
    pub fn ping(&mut self, now: Instant) -> Option<Ping> {
        while self
            .trips
            .front()
            .is_some_and(|(t, _)| now.saturating_duration_since(*t) > PING_WINDOW)
        {
            self.trips.pop_front();
        }
        let n = u32::try_from(self.trips.len()).ok().filter(|n| *n > 0)?;
        Some(Ping {
            average: self.trips.iter().map(|(_, d)| *d).sum::<Duration>() / n,
            peak: self.trips.iter().map(|(_, d)| *d).max()?,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const MS: Duration = Duration::from_millis(1);

    fn ack(p: Packet, status: Status) -> Ack {
        Ack {
            status,
            session: p.session,
            seq: p.seq,
        }
    }

    #[test]
    fn slow_movement_adds_up_instead_of_vanishing() {
        let mut m = MouseSender::new(1);
        m.start(Instant::now());
        assert!(m.motion(0.4, 0.0).is_none());
        assert!(m.motion(0.4, 0.0).is_none());
        let s = m.motion(0.4, -3.0).unwrap().state.unwrap();
        assert_eq!((s.x, s.y), (1, -3));
        assert!(m.motion(f64::NAN, f64::INFINITY).is_none());
        assert_eq!(m.motion(1.0, 0.0).unwrap().state.unwrap().x, 2);
    }

    #[test]
    fn totals_wrap_instead_of_overflowing() {
        let mut m = MouseSender::new(1);
        m.start(Instant::now());
        m.state.x = i32::MAX;
        assert_eq!(m.motion(1.0, 0.0).unwrap().state.unwrap().x, i32::MIN);
    }

    #[test]
    fn nothing_is_sent_while_off() {
        let mut m = MouseSender::new(1);
        let t = Instant::now();
        assert!(m.motion(5.0, 5.0).is_none());
        assert!(m.button(Button::Left, true).is_none());
        assert!(m.tick(t, false).is_none());
        assert!(m.stop().is_empty());
        // Measuring alone never carries input.
        assert_eq!(m.tick(t, true).unwrap().state, None);
        // A button from before switching on is not held afterwards.
        assert_eq!(m.start(t).state.unwrap().buttons, 0);
    }

    #[test]
    fn wheel_counts_forty_pixels_as_a_notch() {
        let mut m = MouseSender::new(1);
        m.start(Instant::now());
        let s = m.wheel(0.0, 40.0).unwrap().state.unwrap();
        assert_eq!((s.wheel_x, s.wheel_y), (0, WHEEL_NOTCH));
    }

    #[test]
    fn keepalive_repeats_held_buttons_and_stop_is_sent_three_times() {
        let mut m = MouseSender::new(1);
        let t = Instant::now();
        m.start(t);
        m.button(Button::Right, true).unwrap();
        assert!(m.button(Button::Right, true).is_none(), "no change");
        assert!(m.tick(t + MS, false).is_none());
        let p = m.tick(t + KEEPALIVE, false).unwrap();
        assert!(p.want_ack);
        assert_eq!(p.state.unwrap().buttons, buttons::RIGHT);
        let off = m.stop();
        assert_eq!(off.len(), 3);
        assert!(off.iter().all(|p| p.state.is_none()));
        assert!(off.windows(2).all(|w| w[0].seq < w[1].seq));
    }

    #[test]
    fn silence_and_a_missing_device_are_told_apart() {
        let mut m = MouseSender::new(1);
        let t = Instant::now();
        let p = m.start(t);
        assert_eq!(m.health(t + MS), Health::Ok, "too early");
        assert_eq!(m.health(t + NO_ANSWER), Health::NoAnswer);
        m.on_ack(ack(p, Status::Failed), t + MS);
        assert_eq!(m.health(t + MS), Health::NoDevice);
        let p = m.tick(t + KEEPALIVE, false).unwrap();
        m.on_ack(ack(p, Status::Ready), t + KEEPALIVE + MS);
        // Once it answered, a long hiccup does not end the game mode.
        assert_eq!(m.health(t + NO_ANSWER * 10), Health::Ok);
    }

    #[test]
    fn late_answer_from_before_switching_on_is_not_about_the_device() {
        let mut m = MouseSender::new(1);
        let t = Instant::now();
        let probe = m.tick(t, true).unwrap();
        m.start(t + MS);
        m.on_ack(ack(probe, Status::Idle), t + MS * 2);
        assert_eq!(m.health(t + MS + NO_ANSWER), Health::NoAnswer);
    }

    #[test]
    fn ping_has_average_and_peak_and_forgets() {
        let mut m = MouseSender::new(1);
        let t = Instant::now();
        assert_eq!(m.ping(t), None);
        let a = m.tick(t, true).unwrap();
        let b = m.tick(t + KEEPALIVE, true).unwrap();
        m.on_ack(ack(a, Status::Idle), t + MS * 90);
        m.on_ack(ack(b, Status::Idle), t + KEEPALIVE + MS * 10);
        // Duplicates and other sessions do not count.
        m.on_ack(ack(b, Status::Idle), t + MS * 900);
        m.on_ack(
            Ack {
                status: Status::Idle,
                session: 2,
                seq: 1,
            },
            t,
        );
        let p = m.ping(t + KEEPALIVE + MS * 10).unwrap();
        assert_eq!((p.average, p.peak), (MS * 50, MS * 90));
        assert_eq!(m.ping(t + PING_WINDOW * 2), None);
    }
}
