//! Which gamepad packets to send and when. The platform reads the
//! controllers into [`PadState`]s on a timer; [`PadSender::tick`] turns them
//! into packets for `tr-pad` on the host.

use std::time::Instant;

use tr_core::pad::{KEEPALIVE, MAX_PADS, Packet, PadState};

/// Disconnects are resent this many times (UDP may drop one).
const GONE_RESENDS: u8 = 3;

#[derive(Debug, Default, Clone, Copy)]
struct Slot {
    last: Option<PadState>,
    last_sent: Option<Instant>,
    gone_left: u8,
}

pub struct PadSender {
    session: u32,
    seq: u32,
    slots: [Slot; MAX_PADS as usize],
}

pub type States = [Option<PadState>; MAX_PADS as usize];

impl PadSender {
    pub fn new(session: u32) -> Self {
        Self {
            session,
            seq: 0,
            slots: [Slot::default(); MAX_PADS as usize],
        }
    }

    /// A session id that differs between runs, so the daemon resets its
    /// sequence check when the app restarts.
    pub fn random_session() -> u32 {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.subsec_nanos() ^ (d.as_secs() as u32))
            .unwrap_or_default();
        nanos ^ std::process::id().rotate_left(16)
    }

    fn packet(&mut self, index: usize, state: Option<PadState>) -> Packet {
        self.seq = self.seq.wrapping_add(1);
        Packet {
            index: index as u8,
            state,
            session: self.session,
            seq: self.seq,
        }
    }

    /// Packets to send now: a state when it changed or the keepalive is
    /// due, a disconnect (a few times) when a controller went away.
    pub fn tick(&mut self, now: Instant, states: &States) -> Vec<Packet> {
        let mut out = Vec::new();
        for (i, state) in states.iter().enumerate() {
            let slot = self.slots[i];
            match state {
                Some(s) => {
                    let due = slot.last != Some(*s)
                        || slot
                            .last_sent
                            .is_none_or(|t| now.saturating_duration_since(t) >= KEEPALIVE);
                    if due {
                        let p = self.packet(i, Some(*s));
                        out.push(p);
                        self.slots[i] = Slot {
                            last: Some(*s),
                            last_sent: Some(now),
                            gone_left: GONE_RESENDS,
                        };
                    }
                }
                None if slot.gone_left > 0 && (slot.last.is_some() || slot.last_sent.is_some()) => {
                    let p = self.packet(i, None);
                    out.push(p);
                    self.slots[i] = Slot {
                        last: None,
                        last_sent: Some(now),
                        gone_left: slot.gone_left - 1,
                    };
                }
                None => {}
            }
        }
        out
    }

    /// Disconnect every pad the host knows about (end of the session), all
    /// resends at once since no more ticks will come.
    pub fn disconnect_all(&mut self) -> Vec<Packet> {
        let mut out = Vec::new();
        for i in 0..self.slots.len() {
            if self.slots[i].last.is_some() {
                for _ in 0..GONE_RESENDS {
                    let p = self.packet(i, None);
                    out.push(p);
                }
            }
            self.slots[i] = Slot::default();
        }
        out
    }
}

/// While the window is not focused the controller still works on this Mac
/// (and GameController stops updating us), so the host gets every pad in
/// its rest position instead of whatever was held when focus went.
pub fn at_rest(states: &States) -> States {
    states.map(|s| s.map(|_| PadState::NEUTRAL))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;
    use tr_core::pad::buttons;

    fn pressed(b: u32) -> Option<PadState> {
        Some(PadState {
            buttons: b,
            ..PadState::NEUTRAL
        })
    }

    #[test]
    fn sends_on_change_and_on_keepalive_only() {
        let mut s = PadSender::new(7);
        let t = Instant::now();
        let st = [pressed(buttons::A), None, None, None];
        assert_eq!(s.tick(t, &st).len(), 1);
        assert!(s.tick(t + Duration::from_millis(8), &st).is_empty());
        assert_eq!(s.tick(t + KEEPALIVE, &st).len(), 1, "keepalive");
        let changed = [pressed(buttons::B), None, None, None];
        let p = s.tick(t + KEEPALIVE + Duration::from_millis(1), &changed);
        assert_eq!(p.len(), 1);
        assert_eq!(p[0].state.unwrap().buttons, buttons::B);
    }

    #[test]
    fn seq_increases_across_pads_and_session_is_kept() {
        let mut s = PadSender::new(99);
        let t = Instant::now();
        let p = s.tick(t, &[pressed(0), pressed(0), None, pressed(0)]);
        let seqs: Vec<_> = p.iter().map(|p| (p.index, p.seq, p.session)).collect();
        assert_eq!(seqs, [(0, 1, 99), (1, 2, 99), (3, 3, 99)]);
    }

    #[test]
    fn gone_controller_is_announced_three_times_then_silence() {
        let mut s = PadSender::new(1);
        let t = Instant::now();
        s.tick(t, &[pressed(buttons::Y), None, None, None]);
        let none: States = [None; 4];
        for k in 1..=3 {
            let p = s.tick(t + Duration::from_millis(k), &none);
            assert_eq!(p.len(), 1);
            assert_eq!(p[0].state, None);
        }
        assert!(s.tick(t + Duration::from_secs(1), &none).is_empty());
    }

    #[test]
    fn never_seen_slots_send_nothing() {
        let mut s = PadSender::new(1);
        assert!(s.tick(Instant::now(), &[None; 4]).is_empty());
        assert!(s.disconnect_all().is_empty());
    }

    #[test]
    fn controller_coming_back_is_sent_right_away() {
        let mut s = PadSender::new(1);
        let t = Instant::now();
        let st = [pressed(0), None, None, None];
        s.tick(t, &st);
        s.tick(t + Duration::from_millis(1), &[None; 4]);
        // Same state as before it left: still sent, the daemon removed it.
        assert_eq!(s.tick(t + Duration::from_millis(2), &st).len(), 1);
    }

    #[test]
    fn disconnect_all_covers_known_pads_and_resets() {
        let mut s = PadSender::new(1);
        let t = Instant::now();
        s.tick(t, &[pressed(0), None, pressed(buttons::A), None]);
        let p = s.disconnect_all();
        assert_eq!(p.len(), 6);
        assert!(p.iter().all(|p| p.state.is_none()));
        assert_eq!(p.iter().filter(|p| p.index == 2).count(), 3);
        // After the reset the old slots do not resend anything.
        assert!(s.tick(t + Duration::from_secs(1), &[None; 4]).is_empty());
    }

    #[test]
    fn at_rest_keeps_presence_but_drops_input() {
        let st = [pressed(buttons::A), None, pressed(buttons::B), None];
        assert_eq!(
            at_rest(&st),
            [Some(PadState::NEUTRAL), None, Some(PadState::NEUTRAL), None]
        );
    }
}
