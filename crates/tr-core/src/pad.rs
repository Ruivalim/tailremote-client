//! Gamepad side channel. Not part of TailRemote: its host has no gamepad
//! support, so controllers go over UDP to our own daemon (`tr-pad`) on the
//! host, which creates a virtual Xbox 360 pad.
//!
//! Every packet carries the whole state of one pad, so a lost packet is
//! simply replaced by the next one. The client resends the state every
//! [`KEEPALIVE`]; the daemon releases everything when packets stop.
//!
//! Layout (32 bytes, little endian):
//!
//! | Off | Size | Field |
//! | --- | --- | --- |
//! | 0 | 4 | magic `TRPD` |
//! | 4 | 1 | version (1) |
//! | 5 | 1 | pad index (0..=3) |
//! | 6 | 1 | flags: bit0 connected (0 means the controller went away) |
//! | 7 | 1 | reserved, 0 |
//! | 8 | 4 | session: random per client run |
//! | 12 | 4 | seq: increases per packet within a session |
//! | 16 | 4 | buttons, [`buttons`] bits |
//! | 20 | 2 x 4 | left x, left y, right x, right y, i16; y grows downwards |
//! | 28 | 1 x 2 | left trigger, right trigger, 0..=255 |
//! | 30 | 2 | reserved, 0 |

use std::time::Duration;

pub const DEFAULT_PORT: u16 = 7444;
pub const PACKET_LEN: usize = 32;
pub const MAX_PADS: u8 = 4;
const MAGIC: &[u8; 4] = b"TRPD";
const VERSION: u8 = 1;
const FLAG_CONNECTED: u8 = 1;

/// How often the client resends an unchanged state.
pub const KEEPALIVE: Duration = Duration::from_millis(100);
/// Silence after which the daemon releases every input of a pad.
pub const STALE_AFTER: Duration = Duration::from_millis(500);

/// Button bits, Xbox names.
pub mod buttons {
    pub const A: u32 = 1 << 0;
    pub const B: u32 = 1 << 1;
    pub const X: u32 = 1 << 2;
    pub const Y: u32 = 1 << 3;
    pub const LB: u32 = 1 << 4;
    pub const RB: u32 = 1 << 5;
    /// View / Back / Share / Minus.
    pub const BACK: u32 = 1 << 6;
    /// Menu / Start / Options / Plus.
    pub const START: u32 = 1 << 7;
    /// Xbox / PS / Home.
    pub const GUIDE: u32 = 1 << 8;
    pub const LS: u32 = 1 << 9;
    pub const RS: u32 = 1 << 10;
    pub const UP: u32 = 1 << 11;
    pub const DOWN: u32 = 1 << 12;
    pub const LEFT: u32 = 1 << 13;
    pub const RIGHT: u32 = 1 << 14;
    pub const ALL: u32 = (1 << 15) - 1;
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct PadState {
    pub buttons: u32,
    pub lx: i16,
    pub ly: i16,
    pub rx: i16,
    pub ry: i16,
    pub lt: u8,
    pub rt: u8,
}

impl PadState {
    /// Nothing pressed, sticks centred.
    pub const NEUTRAL: Self = Self {
        buttons: 0,
        lx: 0,
        ly: 0,
        rx: 0,
        ry: 0,
        lt: 0,
        rt: 0,
    };
}

/// Stick axis from -1.0..=1.0 (GameController style) to i16. NaN is centre.
pub fn axis(v: f32) -> i16 {
    if !v.is_finite() {
        return 0;
    }
    let v = v.clamp(-1.0, 1.0);
    if v >= 0.0 {
        (v * 32767.0).round() as i16
    } else {
        (v * 32768.0).round() as i16
    }
}

/// Trigger from 0.0..=1.0 to 0..=255. NaN is released.
pub fn trigger(v: f32) -> u8 {
    if !v.is_finite() {
        return 0;
    }
    (v.clamp(0.0, 1.0) * 255.0).round() as u8
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Packet {
    pub index: u8,
    /// `None` when the controller went away.
    pub state: Option<PadState>,
    pub session: u32,
    pub seq: u32,
}

impl Packet {
    pub fn encode(&self) -> [u8; PACKET_LEN] {
        let mut b = [0u8; PACKET_LEN];
        b[0..4].copy_from_slice(MAGIC);
        b[4] = VERSION;
        b[5] = self.index;
        b[6] = if self.state.is_some() {
            FLAG_CONNECTED
        } else {
            0
        };
        b[8..12].copy_from_slice(&self.session.to_le_bytes());
        b[12..16].copy_from_slice(&self.seq.to_le_bytes());
        let s = self.state.unwrap_or(PadState::NEUTRAL);
        b[16..20].copy_from_slice(&(s.buttons & buttons::ALL).to_le_bytes());
        for (i, v) in [s.lx, s.ly, s.rx, s.ry].into_iter().enumerate() {
            b[20 + 2 * i..22 + 2 * i].copy_from_slice(&v.to_le_bytes());
        }
        b[28] = s.lt;
        b[29] = s.rt;
        b
    }

    /// `None` for anything that is not a well formed packet of this version
    /// (wrong size, magic, version or pad index). Unknown button bits are
    /// dropped.
    pub fn decode(b: &[u8]) -> Option<Self> {
        if b.len() != PACKET_LEN || &b[0..4] != MAGIC || b[4] != VERSION || b[5] >= MAX_PADS {
            return None;
        }
        let u32_at = |o: usize| u32::from_le_bytes(b[o..o + 4].try_into().unwrap());
        let i16_at = |o: usize| i16::from_le_bytes([b[o], b[o + 1]]);
        let state = (b[6] & FLAG_CONNECTED != 0).then(|| PadState {
            buttons: u32_at(16) & buttons::ALL,
            lx: i16_at(20),
            ly: i16_at(22),
            rx: i16_at(24),
            ry: i16_at(26),
            lt: b[28],
            rt: b[29],
        });
        Some(Self {
            index: b[5],
            state,
            session: u32_at(8),
            seq: u32_at(12),
        })
    }
}

/// Drops reordered and duplicate packets. A different session (the client
/// restarted) starts over.
#[derive(Debug, Default)]
pub struct Sequencer {
    last: Option<(u32, u32)>,
}

impl Sequencer {
    pub fn accept(&mut self, session: u32, seq: u32) -> bool {
        match self.last {
            Some((s, last)) if s == session && seq <= last => false,
            _ => {
                self.last = Some((session, seq));
                true
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample() -> Packet {
        Packet {
            index: 2,
            state: Some(PadState {
                buttons: buttons::A | buttons::LEFT | buttons::GUIDE,
                lx: -32768,
                ly: 32767,
                rx: 1,
                ry: -1,
                lt: 255,
                rt: 7,
            }),
            session: 0xdead_beef,
            seq: 42,
        }
    }

    #[test]
    fn round_trips_and_pins_the_layout() {
        let p = sample();
        let b = p.encode();
        assert_eq!(&b[0..4], b"TRPD");
        assert_eq!((b[4], b[5], b[6], b[7]), (1, 2, 1, 0));
        assert_eq!(&b[8..12], &0xdead_beef_u32.to_le_bytes());
        assert_eq!(&b[12..16], &42u32.to_le_bytes());
        assert_eq!(&b[16..20], &(1u32 | 1 << 13 | 1 << 8).to_le_bytes());
        assert_eq!(&b[20..22], &[0x00, 0x80], "-32768 LE");
        assert_eq!((b[28], b[29], b[30], b[31]), (255, 7, 0, 0));
        assert_eq!(Packet::decode(&b), Some(p));
    }

    #[test]
    fn disconnect_packet_has_no_state_and_neutral_payload() {
        let p = Packet {
            state: None,
            ..sample()
        };
        let b = p.encode();
        assert_eq!(b[6], 0);
        assert!(b[16..30].iter().all(|&x| x == 0));
        assert_eq!(Packet::decode(&b).unwrap().state, None);
    }

    #[test]
    fn rejects_malformed_packets() {
        let good = sample().encode();
        assert!(Packet::decode(&good[..31]).is_none());
        let mut long = good.to_vec();
        long.push(0);
        assert!(Packet::decode(&long).is_none());
        for (at, v) in [(0, b'X'), (4, 2), (5, 4), (5, 255)] {
            let mut b = good;
            b[at] = v;
            assert!(Packet::decode(&b).is_none(), "byte {at} = {v}");
        }
        assert!(Packet::decode(&[]).is_none());
    }

    #[test]
    fn unknown_button_bits_are_dropped_both_ways() {
        let mut p = sample();
        p.state.as_mut().unwrap().buttons = u32::MAX;
        let b = p.encode();
        assert_eq!(
            u32::from_le_bytes(b[16..20].try_into().unwrap()),
            buttons::ALL
        );
        let mut raw = b;
        raw[16..20].copy_from_slice(&u32::MAX.to_le_bytes());
        assert_eq!(
            Packet::decode(&raw).unwrap().state.unwrap().buttons,
            buttons::ALL
        );
    }

    #[test]
    fn axis_and_trigger_hit_the_ends_and_survive_garbage() {
        assert_eq!(axis(1.0), 32767);
        assert_eq!(axis(-1.0), -32768);
        assert_eq!(axis(0.0), 0);
        assert_eq!(axis(5.0), 32767);
        assert_eq!(axis(f32::NAN), 0);
        assert_eq!(axis(f32::NEG_INFINITY), 0);
        assert_eq!(trigger(1.0), 255);
        assert_eq!(trigger(0.5), 128);
        assert_eq!(trigger(-1.0), 0);
        assert_eq!(trigger(f32::NAN), 0);
    }

    #[test]
    fn sequencer_drops_old_and_resets_on_new_session() {
        let mut s = Sequencer::default();
        assert!(s.accept(1, 5));
        assert!(!s.accept(1, 5), "duplicate");
        assert!(!s.accept(1, 3), "reordered");
        assert!(s.accept(1, 6));
        // Client restarted: new session, seq from 1 again.
        assert!(s.accept(2, 1));
        // Any other session counts as a restart, even an older one; a late
        // packet from before a restart is rare and costs one stale frame.
        assert!(s.accept(1, 100));
        assert!(!s.accept(1, 99));
    }
}
