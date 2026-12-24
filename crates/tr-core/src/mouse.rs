//! Relative mouse side channel. TailRemote's protocol only knows absolute
//! pointer positions, which cannot turn a camera in a game, so in game mode
//! the mouse goes over UDP to `tr-pad` on the host, like the gamepads do
//! (same port, see [`crate::pad`]).
//!
//! Movement is sent as running totals, not as steps: a lost packet costs
//! nothing, because the next one still carries its movement. The totals wrap
//! around, and only differences between packets mean anything.
//!
//! Packet (32 bytes, little endian):
//!
//! | Off | Size | Field |
//! | --- | --- | --- |
//! | 0 | 4 | magic `TRMS` |
//! | 4 | 1 | version (1) |
//! | 5 | 1 | flags: bit0 active (0 means game mode is off), bit1 wants an ack |
//! | 6 | 1 | buttons, [`buttons`] bits |
//! | 7 | 1 | reserved, 0 |
//! | 8 | 4 | session: random per connection |
//! | 12 | 4 | seq: increases per packet within a session |
//! | 16 | 4 x 2 | total x, y, i32; y grows downwards |
//! | 24 | 4 x 2 | total wheel x, y, i32, 120 per notch; y grows downwards |
//!
//! Ack (16 bytes), sent back to whoever asked: magic `TRMA`, version,
//! [`Status`], two reserved bytes, then the session and seq of the packet it
//! answers. Its round trip is what the app shows as ping.

use crate::pad::PACKET_LEN;

pub const ACK_LEN: usize = 16;
/// Wheel units per notch, as in Linux's high resolution wheel events.
pub const WHEEL_NOTCH: i32 = 120;
const MAGIC: &[u8; 4] = b"TRMS";
const ACK_MAGIC: &[u8; 4] = b"TRMA";
const VERSION: u8 = 1;
const FLAG_ACTIVE: u8 = 1;
const FLAG_ACK: u8 = 2;

pub mod buttons {
    pub const LEFT: u8 = 1 << 0;
    pub const RIGHT: u8 = 1 << 1;
    pub const MIDDLE: u8 = 1 << 2;
    pub const BACK: u8 = 1 << 3;
    pub const FORWARD: u8 = 1 << 4;
    pub const ALL: u8 = (1 << 5) - 1;
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct MouseState {
    pub buttons: u8,
    pub x: i32,
    pub y: i32,
    pub wheel_x: i32,
    pub wheel_y: i32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Packet {
    /// `None` while game mode is off.
    pub state: Option<MouseState>,
    pub want_ack: bool,
    pub session: u32,
    pub seq: u32,
}

fn u32_at(b: &[u8], o: usize) -> u32 {
    u32::from_le_bytes([b[o], b[o + 1], b[o + 2], b[o + 3]])
}

impl Packet {
    pub fn encode(&self) -> [u8; PACKET_LEN] {
        let mut b = [0u8; PACKET_LEN];
        b[0..4].copy_from_slice(MAGIC);
        b[4] = VERSION;
        if self.state.is_some() {
            b[5] |= FLAG_ACTIVE;
        }
        if self.want_ack {
            b[5] |= FLAG_ACK;
        }
        b[8..12].copy_from_slice(&self.session.to_le_bytes());
        b[12..16].copy_from_slice(&self.seq.to_le_bytes());
        let s = self.state.unwrap_or_default();
        b[6] = s.buttons & buttons::ALL;
        for (i, v) in [s.x, s.y, s.wheel_x, s.wheel_y].into_iter().enumerate() {
            b[16 + 4 * i..20 + 4 * i].copy_from_slice(&v.to_le_bytes());
        }
        b
    }

    /// `None` for anything that is not a well formed packet of this version.
    /// Unknown button bits are dropped.
    pub fn decode(b: &[u8]) -> Option<Self> {
        if b.len() != PACKET_LEN || &b[0..4] != MAGIC || b[4] != VERSION {
            return None;
        }
        let i32_at = |o| u32_at(b, o) as i32;
        Some(Self {
            state: (b[5] & FLAG_ACTIVE != 0).then(|| MouseState {
                buttons: b[6] & buttons::ALL,
                x: i32_at(16),
                y: i32_at(20),
                wheel_x: i32_at(24),
                wheel_y: i32_at(28),
            }),
            want_ack: b[5] & FLAG_ACK != 0,
            session: u32_at(b, 8),
            seq: u32_at(b, 12),
        })
    }
}

/// What the daemon says about its virtual mouse.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Status {
    /// Game mode is off.
    Idle,
    /// The virtual mouse is up.
    Ready,
    /// The virtual mouse could not be created (no access to uinput).
    Failed,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Ack {
    pub status: Status,
    pub session: u32,
    pub seq: u32,
}

impl Ack {
    pub fn encode(&self) -> [u8; ACK_LEN] {
        let mut b = [0u8; ACK_LEN];
        b[0..4].copy_from_slice(ACK_MAGIC);
        b[4] = VERSION;
        b[5] = match self.status {
            Status::Idle => 0,
            Status::Ready => 1,
            Status::Failed => 2,
        };
        b[8..12].copy_from_slice(&self.session.to_le_bytes());
        b[12..16].copy_from_slice(&self.seq.to_le_bytes());
        b
    }

    pub fn decode(b: &[u8]) -> Option<Self> {
        if b.len() != ACK_LEN || &b[0..4] != ACK_MAGIC || b[4] != VERSION {
            return None;
        }
        Some(Self {
            status: match b[5] {
                0 => Status::Idle,
                1 => Status::Ready,
                2 => Status::Failed,
                _ => return None,
            },
            session: u32_at(b, 8),
            seq: u32_at(b, 12),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample() -> Packet {
        Packet {
            state: Some(MouseState {
                buttons: buttons::LEFT | buttons::FORWARD,
                x: -2,
                y: i32::MAX,
                wheel_x: 120,
                wheel_y: i32::MIN,
            }),
            want_ack: true,
            session: 0xdead_beef,
            seq: 42,
        }
    }

    #[test]
    fn round_trips_and_pins_the_layout() {
        let p = sample();
        let b = p.encode();
        assert_eq!(&b[0..4], b"TRMS");
        assert_eq!((b[4], b[5], b[6], b[7]), (1, 3, 0b10001, 0));
        assert_eq!(&b[8..12], &0xdead_beef_u32.to_le_bytes());
        assert_eq!(&b[12..16], &42u32.to_le_bytes());
        assert_eq!(&b[16..20], &(-2i32).to_le_bytes());
        assert_eq!(&b[20..24], &i32::MAX.to_le_bytes());
        assert_eq!(&b[24..28], &120i32.to_le_bytes());
        assert_eq!(&b[28..32], &i32::MIN.to_le_bytes());
        assert_eq!(Packet::decode(&b), Some(p));
    }

    #[test]
    fn inactive_packet_carries_no_state() {
        let p = Packet {
            state: None,
            want_ack: false,
            ..sample()
        };
        let b = p.encode();
        assert_eq!(b[5], 0);
        assert!(b[16..].iter().all(|&x| x == 0));
        assert_eq!(Packet::decode(&b), Some(p));
    }

    #[test]
    fn rejects_malformed_packets_and_the_other_channel() {
        let good = sample().encode();
        assert!(Packet::decode(&good[..31]).is_none());
        assert!(Packet::decode(&[]).is_none());
        for at in [0, 4] {
            let mut b = good;
            b[at] = 9;
            assert!(Packet::decode(&b).is_none(), "byte {at}");
        }
        // Both channels share a port and a size: neither may take the
        // other's packets.
        assert!(crate::pad::Packet::decode(&good).is_none());
        let pad = crate::pad::Packet {
            index: 0,
            state: None,
            session: 1,
            seq: 1,
        };
        assert!(Packet::decode(&pad.encode()).is_none());
    }

    #[test]
    fn unknown_button_bits_are_dropped() {
        let mut b = sample().encode();
        b[6] = 0xff;
        let s = Packet::decode(&b).unwrap().state.unwrap();
        assert_eq!(s.buttons, buttons::ALL);
    }

    #[test]
    fn ack_round_trips_and_rejects_garbage() {
        for status in [Status::Idle, Status::Ready, Status::Failed] {
            let a = Ack {
                status,
                session: 7,
                seq: u32::MAX,
            };
            assert_eq!(Ack::decode(&a.encode()), Some(a));
        }
        let mut b = Ack {
            status: Status::Ready,
            session: 7,
            seq: 1,
        }
        .encode();
        assert!(Ack::decode(&b[..15]).is_none());
        b[5] = 3;
        assert!(Ack::decode(&b).is_none(), "unknown status");
        assert!(Ack::decode(&sample().encode()).is_none());
    }
}
