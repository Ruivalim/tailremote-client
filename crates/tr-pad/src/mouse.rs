//! The game mouse: running totals from the client become relative movement
//! on a virtual mouse. Created on first use and kept while game mode goes on
//! and off, since compositors take a moment to pick up a new device.

use std::io;
use std::time::Instant;

use tr_core::mouse::{Ack, MouseState, Packet, Status, WHEEL_NOTCH, buttons as b};
use tr_core::pad::{STALE_AFTER, Sequencer};

use crate::daemon::{Device, REMOVE_AFTER};
use crate::xpad::{EV_KEY, EV_SYN, Ev, SYN_REPORT};

pub const EV_REL: u16 = 0x02;
pub const REL_X: u16 = 0x00;
pub const REL_Y: u16 = 0x01;
pub const REL_HWHEEL: u16 = 0x06;
pub const REL_WHEEL: u16 = 0x08;
pub const REL_WHEEL_HI_RES: u16 = 0x0b;
pub const REL_HWHEEL_HI_RES: u16 = 0x0c;

pub const KEYS: &[(u8, u16)] = &[
    (b::LEFT, 0x110),    // BTN_LEFT
    (b::RIGHT, 0x111),   // BTN_RIGHT
    (b::MIDDLE, 0x112),  // BTN_MIDDLE
    (b::BACK, 0x113),    // BTN_SIDE
    (b::FORWARD, 0x114), // BTN_EXTRA
];
pub const AXES: &[u16] = &[
    REL_X,
    REL_Y,
    REL_HWHEEL,
    REL_WHEEL,
    REL_WHEEL_HI_RES,
    REL_HWHEEL_HI_RES,
];

/// Events from `prev` to `next`: movement first, so that a click in the same
/// packet lands where the pointer got to. `notch` keeps the part of a wheel
/// notch still to come, for programs that only know whole ones.
fn diff(prev: &MouseState, next: &MouseState, notch: &mut [i32; 2]) -> Vec<Ev> {
    let mut out = Vec::new();
    let mut rel = |code, v: i32| {
        if v != 0 {
            out.push((EV_REL, code, v));
        }
    };
    rel(REL_X, next.x.wrapping_sub(prev.x));
    rel(REL_Y, next.y.wrapping_sub(prev.y));
    // Linux's vertical wheel is positive upwards, ours downwards.
    let wheel = [
        (
            next.wheel_x.wrapping_sub(prev.wheel_x),
            REL_HWHEEL_HI_RES,
            REL_HWHEEL,
        ),
        (
            prev.wheel_y.wrapping_sub(next.wheel_y),
            REL_WHEEL_HI_RES,
            REL_WHEEL,
        ),
    ];
    for ((d, fine, coarse), rest) in wheel.into_iter().zip(notch) {
        rel(fine, d);
        let sum = rest.saturating_add(d);
        rel(coarse, sum / WHEEL_NOTCH);
        *rest = sum % WHEEL_NOTCH;
    }
    for &(bit, code) in KEYS {
        let is = next.buttons & bit != 0;
        if (prev.buttons & bit != 0) != is {
            out.push((EV_KEY, code, i32::from(is)));
        }
    }
    if !out.is_empty() {
        out.push((EV_SYN, SYN_REPORT, 0));
    }
    out
}

pub struct Mouse<D, F> {
    dev: Option<D>,
    create: F,
    seq: Sequencer,
    session: u32,
    /// What the device last got.
    state: MouseState,
    /// Whether `state`'s totals are ones to measure movement from.
    following: bool,
    notch: [i32; 2],
    last_rx: Instant,
}

impl<D: Device, F: FnMut() -> io::Result<D>> Mouse<D, F> {
    pub fn new(create: F, now: Instant) -> Self {
        Self {
            dev: None,
            create,
            seq: Sequencer::default(),
            session: 0,
            state: MouseState::default(),
            following: false,
            notch: [0; 2],
            last_rx: now,
        }
    }

    fn apply(&mut self, next: MouseState) {
        let mut notch = self.notch;
        let evs = diff(&self.state, &next, &mut notch);
        if evs.is_empty() {
            return;
        }
        let Some(dev) = self.dev.as_mut() else {
            return;
        };
        match dev.emit(&evs) {
            // On failure the totals stay behind, so the next packet makes
            // up for it.
            Ok(()) => (self.state, self.notch) = (next, notch),
            Err(e) => log::warn!("writing to the virtual mouse: {e}"),
        }
    }

    /// Release the buttons and stop following the totals.
    fn release(&mut self) {
        self.apply(MouseState {
            buttons: 0,
            ..self.state
        });
        self.following = false;
        self.notch = [0; 2];
    }

    /// Returns the answer, if the client wants one.
    pub fn on_packet(&mut self, p: Packet, now: Instant) -> Option<Ack> {
        let mut status = match (&p.state, &self.dev) {
            (None, _) => Status::Idle,
            (Some(_), Some(_)) => Status::Ready,
            (Some(_), None) => Status::Failed,
        };
        if self.seq.accept(p.session, p.seq) {
            match p.state {
                Some(next) => status = self.on_state(next, p.session, now),
                None if self.following => {
                    self.release();
                    log::info!("game mouse off");
                }
                None => {}
            }
        }
        p.want_ack.then_some(Ack {
            status,
            session: p.session,
            seq: p.seq,
        })
    }

    fn on_state(&mut self, next: MouseState, session: u32, now: Instant) -> Status {
        if self.dev.is_none() {
            match (self.create)() {
                Ok(d) => {
                    log::info!("virtual mouse created");
                    self.dev = Some(d);
                    self.state = MouseState::default();
                    self.following = false;
                }
                Err(e) => {
                    log::warn!("could not create the virtual mouse: {e}");
                    return Status::Failed;
                }
            }
        }
        if !self.following || session != self.session {
            // Take the totals as they are: only the buttons may differ.
            self.state = MouseState {
                buttons: self.state.buttons,
                ..next
            };
            self.following = true;
            self.session = session;
            self.notch = [0; 2];
            log::info!("game mouse on");
        }
        self.last_rx = now;
        self.apply(next);
        Status::Ready
    }

    /// Call regularly: lets go when packets stop, and removes the device
    /// after a long time without use.
    pub fn tick(&mut self, now: Instant) {
        let quiet = now.saturating_duration_since(self.last_rx);
        if self.following && quiet >= STALE_AFTER {
            // Movement made meanwhile is dropped with it: a camera jumping
            // when the network comes back is worse than one that stopped.
            log::info!("no mouse packets for {quiet:?}, releasing");
            self.release();
        }
        if self.dev.is_some() && quiet >= REMOVE_AFTER {
            self.dev = None;
            log::info!("virtual mouse removed");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::RefCell;
    use std::rc::Rc;
    use std::time::Duration;

    #[derive(Default)]
    struct Log {
        created: usize,
        events: Vec<Ev>,
        fail_create: bool,
        fail_writes: bool,
    }
    type Shared = Rc<RefCell<Log>>;

    struct Fake(Shared);
    impl Device for Fake {
        fn emit(&mut self, events: &[Ev]) -> io::Result<()> {
            let mut l = self.0.borrow_mut();
            if l.fail_writes {
                return Err(io::Error::other("boom"));
            }
            l.events.extend_from_slice(events);
            Ok(())
        }
    }

    fn mouse(log: &Shared, now: Instant) -> Mouse<Fake, impl FnMut() -> io::Result<Fake>> {
        let l = log.clone();
        Mouse::new(
            move || {
                if l.borrow().fail_create {
                    return Err(io::Error::other("no uinput"));
                }
                l.borrow_mut().created += 1;
                Ok(Fake(l.clone()))
            },
            now,
        )
    }

    fn at(x: i32, y: i32) -> MouseState {
        MouseState {
            x,
            y,
            ..MouseState::default()
        }
    }

    fn pkt(session: u32, seq: u32, state: Option<MouseState>) -> Packet {
        Packet {
            state,
            want_ack: true,
            session,
            seq,
        }
    }

    fn take(log: &Shared) -> Vec<Ev> {
        std::mem::take(&mut log.borrow_mut().events)
    }

    const SYN: Ev = (EV_SYN, SYN_REPORT, 0);

    #[test]
    fn first_packet_only_sets_the_origin_and_a_lost_one_is_made_up_for() {
        let log = Shared::default();
        let t = Instant::now();
        let mut m = mouse(&log, t);
        m.on_packet(pkt(1, 1, Some(at(1000, -50))), t);
        assert!(take(&log).is_empty());
        m.on_packet(pkt(1, 2, Some(at(1003, -50))), t);
        assert_eq!(take(&log), [(EV_REL, REL_X, 3), SYN]);
        // 3 was lost, 4 has its movement too, and 3 arriving late is old.
        m.on_packet(pkt(1, 4, Some(at(1010, -40))), t);
        m.on_packet(pkt(1, 3, Some(at(1005, -45))), t);
        assert_eq!(take(&log), [(EV_REL, REL_X, 7), (EV_REL, REL_Y, 10), SYN]);
    }

    #[test]
    fn totals_may_wrap() {
        let log = Shared::default();
        let t = Instant::now();
        let mut m = mouse(&log, t);
        m.on_packet(pkt(1, 1, Some(at(i32::MAX, 0))), t);
        m.on_packet(pkt(1, 2, Some(at(i32::MIN + 1, 0))), t);
        assert_eq!(take(&log), [(EV_REL, REL_X, 2), SYN]);
    }

    #[test]
    fn click_comes_after_the_movement_of_the_same_packet() {
        let log = Shared::default();
        let t = Instant::now();
        let mut m = mouse(&log, t);
        m.on_packet(pkt(1, 1, Some(at(0, 0))), t);
        let s = MouseState {
            buttons: b::LEFT,
            ..at(0, 5)
        };
        m.on_packet(pkt(1, 2, Some(s)), t);
        assert_eq!(take(&log), [(EV_REL, REL_Y, 5), (EV_KEY, 0x110, 1), SYN]);
    }

    #[test]
    fn wheel_is_fine_grained_and_also_whole_notches() {
        let log = Shared::default();
        let t = Instant::now();
        let mut m = mouse(&log, t);
        let wheel = |wheel_x, wheel_y| {
            Some(MouseState {
                wheel_x,
                wheel_y,
                ..MouseState::default()
            })
        };
        m.on_packet(pkt(1, 1, wheel(0, 0)), t);
        m.on_packet(pkt(1, 2, wheel(0, 60)), t);
        assert_eq!(take(&log), [(EV_REL, REL_WHEEL_HI_RES, -60), SYN]);
        m.on_packet(pkt(1, 3, wheel(240, 120)), t);
        assert_eq!(
            take(&log),
            [
                (EV_REL, REL_HWHEEL_HI_RES, 240),
                (EV_REL, REL_HWHEEL, 2),
                (EV_REL, REL_WHEEL_HI_RES, -60),
                (EV_REL, REL_WHEEL, -1),
                SYN
            ]
        );
    }

    #[test]
    fn silence_releases_the_buttons_and_does_not_jump_afterwards() {
        let log = Shared::default();
        let t = Instant::now();
        let mut m = mouse(&log, t);
        let held = |x| {
            Some(MouseState {
                buttons: b::RIGHT,
                ..at(x, 0)
            })
        };
        m.on_packet(pkt(1, 1, held(0)), t);
        take(&log);
        m.tick(t + STALE_AFTER / 2);
        assert!(take(&log).is_empty());
        m.tick(t + STALE_AFTER);
        assert_eq!(take(&log), [(EV_KEY, 0x111, 0), SYN]);
        m.tick(t + STALE_AFTER * 2);
        assert!(take(&log).is_empty(), "released once");
        // Back: the button is held again, the 5000 meanwhile are not played.
        m.on_packet(pkt(1, 2, held(5000)), t + STALE_AFTER * 3);
        assert_eq!(take(&log), [(EV_KEY, 0x111, 1), SYN]);
    }

    #[test]
    fn a_new_session_starts_from_its_own_totals() {
        let log = Shared::default();
        let t = Instant::now();
        let mut m = mouse(&log, t);
        let s = MouseState {
            buttons: b::LEFT,
            ..at(900, 900)
        };
        m.on_packet(pkt(1, 50, Some(s)), t);
        take(&log);
        m.on_packet(pkt(2, 1, Some(at(0, 0))), t);
        assert_eq!(take(&log), [(EV_KEY, 0x110, 0), SYN], "no jump back");
    }

    #[test]
    fn off_releases_but_keeps_the_device_until_long_idle() {
        let log = Shared::default();
        let t = Instant::now();
        let mut m = mouse(&log, t);
        let s = MouseState {
            buttons: b::BACK,
            ..at(1, 1)
        };
        m.on_packet(pkt(1, 1, Some(s)), t);
        take(&log);
        let a = m.on_packet(pkt(1, 2, None), t).unwrap();
        assert_eq!((a.status, a.session, a.seq), (Status::Idle, 1, 2));
        m.on_packet(pkt(1, 3, None), t);
        assert_eq!(take(&log), [(EV_KEY, 0x113, 0), SYN]);
        m.on_packet(pkt(1, 4, Some(at(1, 1))), t);
        assert_eq!(log.borrow().created, 1);
        m.tick(t + REMOVE_AFTER);
        m.on_packet(pkt(1, 5, Some(at(1, 1))), t + REMOVE_AFTER);
        assert_eq!(log.borrow().created, 2);
    }

    #[test]
    fn measuring_the_ping_creates_no_device() {
        let log = Shared::default();
        let t = Instant::now();
        let mut m = mouse(&log, t);
        assert_eq!(
            m.on_packet(pkt(1, 1, None), t).unwrap().status,
            Status::Idle
        );
        let quiet = Packet {
            want_ack: false,
            ..pkt(1, 2, None)
        };
        assert_eq!(m.on_packet(quiet, t), None);
        assert_eq!(log.borrow().created, 0);
    }

    #[test]
    fn a_missing_device_is_reported_and_tried_again() {
        let log = Shared::default();
        let t = Instant::now();
        let mut m = mouse(&log, t);
        log.borrow_mut().fail_create = true;
        let a = m.on_packet(pkt(1, 1, Some(at(0, 0))), t).unwrap();
        assert_eq!(a.status, Status::Failed);
        log.borrow_mut().fail_create = false;
        let a = m.on_packet(pkt(1, 2, Some(at(0, 0))), t).unwrap();
        assert_eq!(a.status, Status::Ready);
    }

    #[test]
    fn movement_of_a_failed_write_comes_with_the_next() {
        let log = Shared::default();
        let t = Instant::now();
        let mut m = mouse(&log, t);
        m.on_packet(pkt(1, 1, Some(at(0, 0))), t);
        log.borrow_mut().fail_writes = true;
        m.on_packet(pkt(1, 2, Some(at(4, 0))), t);
        log.borrow_mut().fail_writes = false;
        m.on_packet(pkt(1, 3, Some(at(6, 0))), t + Duration::from_millis(8));
        assert_eq!(take(&log), [(EV_REL, REL_X, 6), SYN]);
    }
}
