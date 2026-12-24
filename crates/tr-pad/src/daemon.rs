//! Pads by index: create the virtual device on first sight, apply state
//! changes, release everything when packets stop, remove on disconnect.

use std::io;
use std::time::{Duration, Instant};

use tr_core::pad::{MAX_PADS, Packet, PadState, STALE_AFTER, Sequencer};

use crate::xpad::{Ev, diff};

/// A virtual pad. Dropping it removes the device.
pub trait Device {
    fn emit(&mut self, events: &[Ev]) -> io::Result<()>;
}

/// Silence after which an idle device is removed altogether. Long, because
/// games lose track of a pad that disappears and comes back.
pub const REMOVE_AFTER: Duration = Duration::from_secs(600);

struct Slot<D> {
    dev: D,
    state: PadState,
    last_rx: Instant,
}

pub struct Daemon<D, F> {
    slots: Vec<Option<Slot<D>>>,
    seqs: Vec<Sequencer>,
    create: F,
}

impl<D: Device, F: FnMut(u8) -> io::Result<D>> Daemon<D, F> {
    pub fn new(create: F) -> Self {
        Self {
            slots: (0..MAX_PADS).map(|_| None).collect(),
            seqs: (0..MAX_PADS).map(|_| Sequencer::default()).collect(),
            create,
        }
    }

    #[cfg(test)]
    pub fn active(&self) -> usize {
        self.slots.iter().flatten().count()
    }

    fn apply(slot: &mut Slot<D>, next: PadState) {
        let evs = diff(&slot.state, &next);
        if evs.is_empty() {
            return;
        }
        match slot.dev.emit(&evs) {
            Ok(()) => slot.state = next,
            Err(e) => log::warn!("writing to the virtual pad: {e}"),
        }
    }

    pub fn on_packet(&mut self, p: Packet, now: Instant) {
        let i = usize::from(p.index);
        if i >= self.slots.len() || !self.seqs[i].accept(p.session, p.seq) {
            return;
        }
        match p.state {
            Some(next) => {
                if self.slots[i].is_none() {
                    match (self.create)(p.index) {
                        Ok(dev) => {
                            log::info!("pad {i}: virtual Xbox 360 pad created");
                            self.slots[i] = Some(Slot {
                                dev,
                                state: PadState::NEUTRAL,
                                last_rx: now,
                            });
                        }
                        Err(e) => {
                            log::warn!("pad {i}: could not create the virtual pad: {e}");
                            return;
                        }
                    }
                }
                let slot = self.slots[i].as_mut().expect("just created");
                slot.last_rx = now;
                Self::apply(slot, next);
            }
            None => {
                if let Some(mut slot) = self.slots[i].take() {
                    Self::apply(&mut slot, PadState::NEUTRAL);
                    log::info!("pad {i}: controller gone, virtual pad removed");
                }
            }
        }
    }

    /// Call regularly: releases pads that went quiet, removes long idle
    /// ones.
    pub fn tick(&mut self, now: Instant) {
        for (i, s) in self.slots.iter_mut().enumerate() {
            let Some(slot) = s else { continue };
            let quiet = now.saturating_duration_since(slot.last_rx);
            if quiet >= REMOVE_AFTER {
                log::info!("pad {i}: idle for {quiet:?}, virtual pad removed");
                *s = None;
            } else if quiet >= STALE_AFTER && slot.state != PadState::NEUTRAL {
                log::info!("pad {i}: no packets for {quiet:?}, releasing everything");
                Self::apply(slot, PadState::NEUTRAL);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::RefCell;
    use std::rc::Rc;
    use tr_core::pad::buttons;

    #[derive(Default)]
    struct Log {
        created: Vec<u8>,
        dropped: usize,
        events: Vec<Ev>,
        fail_writes: bool,
    }

    struct Fake(Rc<RefCell<Log>>);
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
    impl Drop for Fake {
        fn drop(&mut self) {
            self.0.borrow_mut().dropped += 1;
        }
    }

    fn daemon(log: &Rc<RefCell<Log>>) -> Daemon<Fake, impl FnMut(u8) -> io::Result<Fake>> {
        let l = log.clone();
        Daemon::new(move |i| {
            l.borrow_mut().created.push(i);
            Ok(Fake(l.clone()))
        })
    }

    fn pkt(index: u8, seq: u32, b: Option<u32>) -> Packet {
        Packet {
            index,
            state: b.map(|buttons| PadState {
                buttons,
                ..PadState::NEUTRAL
            }),
            session: 9,
            seq,
        }
    }

    #[test]
    fn creates_once_and_applies_changes() {
        let log = Rc::default();
        let mut d = daemon(&log);
        let t = Instant::now();
        d.on_packet(pkt(0, 1, Some(buttons::A)), t);
        d.on_packet(pkt(0, 2, Some(buttons::A)), t); // keepalive, no change
        d.on_packet(pkt(0, 3, Some(0)), t);
        let l = log.borrow();
        assert_eq!(l.created, [0]);
        assert_eq!(
            l.events,
            [(1, 0x130, 1), (0, 0, 0), (1, 0x130, 0), (0, 0, 0)]
        );
    }

    #[test]
    fn stale_and_reordered_packets_are_ignored() {
        let log = Rc::default();
        let mut d = daemon(&log);
        let t = Instant::now();
        d.on_packet(pkt(1, 5, Some(buttons::B)), t);
        d.on_packet(pkt(1, 4, Some(0)), t); // arrived late: must not release B
        assert_eq!(log.borrow().events.len(), 2);
    }

    #[test]
    fn silence_releases_then_eventually_removes() {
        let log = Rc::default();
        let mut d = daemon(&log);
        let t = Instant::now();
        d.on_packet(pkt(0, 1, Some(buttons::RB)), t);
        d.tick(t + STALE_AFTER / 2);
        assert_eq!(log.borrow().events.len(), 2, "not yet");
        d.tick(t + STALE_AFTER);
        assert_eq!(&log.borrow().events[2..], [(1, 0x137, 0), (0, 0, 0)]);
        d.tick(t + STALE_AFTER * 2);
        assert_eq!(
            log.borrow().events.len(),
            4,
            "released once, not every tick"
        );
        assert_eq!(d.active(), 1);
        d.tick(t + REMOVE_AFTER);
        assert_eq!(d.active(), 0);
        assert_eq!(log.borrow().dropped, 1);
    }

    #[test]
    fn disconnect_releases_and_removes_and_duplicates_are_harmless() {
        let log = Rc::default();
        let mut d = daemon(&log);
        let t = Instant::now();
        d.on_packet(pkt(2, 1, Some(buttons::Y)), t);
        d.on_packet(pkt(2, 2, None), t);
        d.on_packet(pkt(2, 2, None), t); // resent disconnect
        d.on_packet(pkt(2, 3, None), t);
        let l = log.borrow();
        assert_eq!(&l.events[2..], [(1, 0x134, 0), (0, 0, 0)]);
        assert_eq!(l.dropped, 1);
        assert_eq!(d.active(), 0);
    }

    #[test]
    fn pads_are_independent_and_create_failure_is_retried() {
        let log: Rc<RefCell<Log>> = Rc::default();
        let l = log.clone();
        let mut fail_first = true;
        let mut d = Daemon::new(move |i| {
            if std::mem::take(&mut fail_first) {
                return Err(io::Error::other("no uinput"));
            }
            l.borrow_mut().created.push(i);
            Ok(Fake(l.clone()))
        });
        let t = Instant::now();
        d.on_packet(pkt(0, 1, Some(buttons::A)), t);
        assert_eq!(d.active(), 0);
        d.on_packet(pkt(0, 2, Some(buttons::A)), t);
        d.on_packet(pkt(3, 1, Some(buttons::B)), t);
        assert_eq!(log.borrow().created, [0, 3]);
        assert_eq!(d.active(), 2);
    }

    #[test]
    fn failed_write_is_retried_on_the_next_packet() {
        let log: Rc<RefCell<Log>> = Rc::default();
        let mut d = daemon(&log);
        let t = Instant::now();
        log.borrow_mut().fail_writes = true;
        d.on_packet(pkt(0, 1, Some(buttons::A)), t);
        log.borrow_mut().fail_writes = false;
        // Same state again: since the first write failed, it is sent now.
        d.on_packet(pkt(0, 2, Some(buttons::A)), t);
        assert_eq!(log.borrow().events, [(1, 0x130, 1), (0, 0, 0)]);
    }
}
