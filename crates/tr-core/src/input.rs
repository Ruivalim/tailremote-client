//! Wire encoding for input events sent to a TailRemote host.
//!
//! The host decodes these in `tr_host_media_on_datachannel_message`
//! (linux/src/host/tr_host_media.c upstream). All integers are little endian.
//! Pointer coordinates are normalized to the captured display: 0.0..=1.0
//! mapped to 0..=65535.

/// Modifier bitmask, same values as the host's `TR_MOD_*`.
pub mod mods {
    pub const SHIFT: u8 = 1 << 0;
    pub const CTRL: u8 = 1 << 1;
    pub const ALT: u8 = 1 << 2;
    pub const META: u8 = 1 << 3;
}

const OP_MOUSE_MOVE: u8 = 0x01;
const OP_MOUSE_DOWN: u8 = 0x02;
const OP_MOUSE_UP: u8 = 0x03;
const OP_WHEEL: u8 = 0x04;
const OP_KEY_DOWN: u8 = 0x05;
const OP_KEY_UP: u8 = 0x06;
const OP_TEXT: u8 = 0x07;

/// Longest DOM key code the host accepts (length is a single byte, and the
/// host copies it into a 256 byte buffer with a NUL).
const MAX_CODE_LEN: usize = 255;

/// Mouse buttons, numbered like DOM `MouseEvent.button`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Button {
    Left,
    Middle,
    Right,
    Back,
    Forward,
}

impl Button {
    fn wire(self) -> u8 {
        match self {
            Button::Left => 0,
            Button::Middle => 1,
            Button::Right => 2,
            Button::Back => 3,
            Button::Forward => 4,
        }
    }
}

/// Which data channel a message should go on.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Lane {
    /// Ordered and reliable ("input").
    Reliable,
    /// Unordered, no retransmits ("mouse"). Only for hover moves: a lost one
    /// is replaced by the next.
    Lossy,
}

#[derive(Debug, Clone, PartialEq)]
pub enum InputEvent {
    /// Pointer position, normalized to the display (0.0..=1.0).
    MouseMove { x: f64, y: f64, mods: u8 },
    MouseButton {
        button: Button,
        down: bool,
        x: f64,
        y: f64,
        mods: u8,
    },
    /// Scroll in pixels, DOM sign convention (positive `dy` scrolls down).
    Wheel { dx: f32, dy: f32, mods: u8 },
    /// `code` is a DOM `KeyboardEvent.code` such as `KeyA` or `MetaLeft`.
    Key {
        code: String,
        down: bool,
        repeat: bool,
        mods: u8,
    },
    /// Literal text, for IME or paste-like input.
    Text(String),
}

fn norm_u16(v: f64) -> u16 {
    if !v.is_finite() {
        return 0;
    }
    (v.clamp(0.0, 1.0) * 65535.0).round() as u16
}

/// Stateful encoder: keeps the pointer sequence number the host uses to drop
/// stale moves arriving out of order on the lossy channel.
#[derive(Debug, Default)]
pub struct Encoder {
    seq: u32,
}

impl Encoder {
    pub fn new() -> Self {
        Self::default()
    }

    fn next_seq(&mut self) -> u32 {
        self.seq = self.seq.wrapping_add(1);
        if self.seq == 0 {
            self.seq = 1;
        }
        self.seq
    }

    /// Encode one event. Returns `None` when the event cannot be represented
    /// (empty key code, code too long, empty text).
    pub fn encode(&mut self, ev: &InputEvent) -> Option<(Lane, Vec<u8>)> {
        match ev {
            InputEvent::MouseMove { x, y, mods } => {
                let mut b = Vec::with_capacity(10);
                b.push(OP_MOUSE_MOVE);
                b.push(*mods);
                b.extend_from_slice(&norm_u16(*x).to_le_bytes());
                b.extend_from_slice(&norm_u16(*y).to_le_bytes());
                b.extend_from_slice(&self.next_seq().to_le_bytes());
                Some((Lane::Lossy, b))
            }
            InputEvent::MouseButton {
                button,
                down,
                x,
                y,
                mods,
            } => {
                let mut b = Vec::with_capacity(11);
                b.push(if *down { OP_MOUSE_DOWN } else { OP_MOUSE_UP });
                b.push(*mods);
                b.push(button.wire());
                b.extend_from_slice(&norm_u16(*x).to_le_bytes());
                b.extend_from_slice(&norm_u16(*y).to_le_bytes());
                b.extend_from_slice(&self.next_seq().to_le_bytes());
                Some((Lane::Reliable, b))
            }
            InputEvent::Wheel { dx, dy, mods } => {
                let mut b = Vec::with_capacity(15);
                b.push(OP_WHEEL);
                b.push(*mods);
                // bit0: pixel deltas. bit1 (has coords) left off: the host
                // scrolls wherever the pointer already is.
                b.push(0x01);
                b.extend_from_slice(&0u16.to_le_bytes());
                b.extend_from_slice(&0u16.to_le_bytes());
                let fin = |v: f32| if v.is_finite() { v } else { 0.0 };
                b.extend_from_slice(&fin(*dx).to_le_bytes());
                b.extend_from_slice(&fin(*dy).to_le_bytes());
                Some((Lane::Reliable, b))
            }
            InputEvent::Key {
                code,
                down,
                repeat,
                mods,
            } => {
                let bytes = code.as_bytes();
                if bytes.is_empty() || bytes.len() > MAX_CODE_LEN {
                    return None;
                }
                let mut b = Vec::with_capacity(4 + bytes.len());
                b.push(if *down { OP_KEY_DOWN } else { OP_KEY_UP });
                b.push(*mods);
                b.push(u8::from(*repeat));
                b.push(bytes.len() as u8);
                b.extend_from_slice(bytes);
                Some((Lane::Reliable, b))
            }
            InputEvent::Text(text) => {
                // The host strips NULs; do it here so length matches content.
                let bytes: Vec<u8> = text.bytes().filter(|&c| c != 0).collect();
                if bytes.is_empty() || bytes.len() > u16::MAX as usize {
                    return None;
                }
                let mut b = Vec::with_capacity(3 + bytes.len());
                b.push(OP_TEXT);
                b.extend_from_slice(&(bytes.len() as u16).to_le_bytes());
                b.extend_from_slice(&bytes);
                Some((Lane::Reliable, b))
            }
        }
    }
}

/// Text control messages the client sends on the reliable channel.
pub const REQUEST_KEYFRAME: &[u8] = b"request-keyframe";

#[cfg(test)]
mod tests {
    use super::*;

    fn le16(b: &[u8], at: usize) -> u16 {
        u16::from_le_bytes([b[at], b[at + 1]])
    }
    fn le32(b: &[u8], at: usize) -> u32 {
        u32::from_le_bytes(b[at..at + 4].try_into().unwrap())
    }
    fn lef32(b: &[u8], at: usize) -> f32 {
        f32::from_le_bytes(b[at..at + 4].try_into().unwrap())
    }

    #[test]
    fn mouse_move_layout_matches_host() {
        let mut e = Encoder::new();
        let (lane, b) = e
            .encode(&InputEvent::MouseMove {
                x: 0.5,
                y: 1.0,
                mods: mods::SHIFT,
            })
            .unwrap();
        assert_eq!(lane, Lane::Lossy);
        assert_eq!(b.len(), 10, "host requires len == 10");
        assert_eq!(b[0], 0x01);
        assert_eq!(b[1], mods::SHIFT);
        assert_eq!(le16(&b, 2), 32768);
        assert_eq!(le16(&b, 4), 65535);
        assert_eq!(le32(&b, 6), 1);
    }

    #[test]
    fn coordinates_clamp_and_reject_nan() {
        let mut e = Encoder::new();
        let (_, b) = e
            .encode(&InputEvent::MouseMove {
                x: -3.0,
                y: f64::NAN,
                mods: 0,
            })
            .unwrap();
        assert_eq!(le16(&b, 2), 0);
        assert_eq!(le16(&b, 4), 0);
        let (_, b) = e
            .encode(&InputEvent::MouseMove {
                x: 7.0,
                y: f64::INFINITY,
                mods: 0,
            })
            .unwrap();
        assert_eq!(le16(&b, 2), 65535);
        assert_eq!(le16(&b, 4), 0);
    }

    #[test]
    fn sequence_increases_and_skips_zero_on_wrap() {
        // The host treats seq 0 as "no ordering"; after wrap we must not emit
        // it, or a stale move could slip past the out-of-order check.
        let mut e = Encoder { seq: u32::MAX - 1 };
        let mv = InputEvent::MouseMove {
            x: 0.0,
            y: 0.0,
            mods: 0,
        };
        let s1 = le32(&e.encode(&mv).unwrap().1, 6);
        let s2 = le32(&e.encode(&mv).unwrap().1, 6);
        assert_eq!(s1, u32::MAX);
        assert_eq!(s2, 1);
    }

    #[test]
    fn button_layout_matches_host() {
        let mut e = Encoder::new();
        let (lane, b) = e
            .encode(&InputEvent::MouseButton {
                button: Button::Right,
                down: false,
                x: 0.0,
                y: 0.25,
                mods: mods::CTRL | mods::META,
            })
            .unwrap();
        assert_eq!(lane, Lane::Reliable, "buttons must not be dropped");
        assert_eq!(b.len(), 11);
        assert_eq!(b[0], 0x03);
        assert_eq!(b[1], mods::CTRL | mods::META);
        assert_eq!(b[2], 2);
        assert_eq!(le16(&b, 3), 0);
        assert_eq!(le16(&b, 5), 16384);
        assert_eq!(le32(&b, 7), 1);
    }

    #[test]
    fn wheel_layout_matches_host() {
        let mut e = Encoder::new();
        let (_, b) = e
            .encode(&InputEvent::Wheel {
                dx: -1.5,
                dy: f32::NAN,
                mods: 0,
            })
            .unwrap();
        assert_eq!(b.len(), 15);
        assert_eq!(b[0], 0x04);
        assert_eq!(b[2] & 0x02, 0, "no coords: host must not warp the pointer");
        assert_eq!(lef32(&b, 7), -1.5);
        assert_eq!(lef32(&b, 11), 0.0);
    }

    #[test]
    fn key_layout_matches_host() {
        let mut e = Encoder::new();
        let (lane, b) = e
            .encode(&InputEvent::Key {
                code: "MetaLeft".into(),
                down: true,
                repeat: true,
                mods: mods::META,
            })
            .unwrap();
        assert_eq!(lane, Lane::Reliable);
        assert_eq!(b[0], 0x05);
        assert_eq!(b[1], mods::META);
        assert_eq!(b[2], 1);
        assert_eq!(b[3] as usize, "MetaLeft".len());
        assert_eq!(&b[4..], b"MetaLeft");
    }

    #[test]
    fn key_rejects_empty_and_oversized_codes() {
        let mut e = Encoder::new();
        let key = |code: String| InputEvent::Key {
            code,
            down: true,
            repeat: false,
            mods: 0,
        };
        assert!(e.encode(&key(String::new())).is_none());
        assert!(e.encode(&key("A".repeat(256))).is_none());
        assert!(e.encode(&key("A".repeat(255))).is_some());
    }

    #[test]
    fn text_strips_nul_and_handles_utf8() {
        let mut e = Encoder::new();
        let (_, b) = e.encode(&InputEvent::Text("a\0ç".into())).unwrap();
        assert_eq!(b[0], 0x07);
        assert_eq!(le16(&b, 1) as usize, "aç".len());
        assert_eq!(&b[3..], "aç".as_bytes());
        assert!(e.encode(&InputEvent::Text("\0".into())).is_none());
        assert!(e.encode(&InputEvent::Text("x".repeat(70_000))).is_none());
    }
}
