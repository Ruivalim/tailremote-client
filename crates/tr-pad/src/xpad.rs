//! Pad state to Linux input events, laid out like the kernel's xpad driver
//! does for a wired Xbox 360 pad. Steam and SDL recognise that device by its
//! ids and expect exactly these codes.

use tr_core::pad::{PadState, buttons as b};

pub const EV_SYN: u16 = 0x00;
pub const EV_KEY: u16 = 0x01;
pub const EV_ABS: u16 = 0x03;
pub const SYN_REPORT: u16 = 0;

pub const ABS_X: u16 = 0x00;
pub const ABS_Y: u16 = 0x01;
pub const ABS_Z: u16 = 0x02;
pub const ABS_RX: u16 = 0x03;
pub const ABS_RY: u16 = 0x04;
pub const ABS_RZ: u16 = 0x05;
pub const ABS_HAT0X: u16 = 0x10;
pub const ABS_HAT0Y: u16 = 0x11;

/// Button bit to key code. xpad reports X as BTN_X (0x133, alias of
/// BTN_NORTH) and Y as BTN_Y (0x134, BTN_WEST); SDL's mapping for this
/// device relies on it.
pub const KEYS: &[(u32, u16)] = &[
    (b::A, 0x130),     // BTN_SOUTH
    (b::B, 0x131),     // BTN_EAST
    (b::X, 0x133),     // BTN_X / BTN_NORTH
    (b::Y, 0x134),     // BTN_Y / BTN_WEST
    (b::LB, 0x136),    // BTN_TL
    (b::RB, 0x137),    // BTN_TR
    (b::BACK, 0x13a),  // BTN_SELECT
    (b::START, 0x13b), // BTN_START
    (b::GUIDE, 0x13c), // BTN_MODE
    (b::LS, 0x13d),    // BTN_THUMBL
    (b::RS, 0x13e),    // BTN_THUMBR
];

/// (code, min, max, fuzz, flat) for every axis the device declares.
pub const AXES: &[(u16, i32, i32, i32, i32)] = &[
    (ABS_X, -32768, 32767, 16, 128),
    (ABS_Y, -32768, 32767, 16, 128),
    (ABS_RX, -32768, 32767, 16, 128),
    (ABS_RY, -32768, 32767, 16, 128),
    (ABS_Z, 0, 255, 0, 0),
    (ABS_RZ, 0, 255, 0, 0),
    (ABS_HAT0X, -1, 1, 0, 0),
    (ABS_HAT0Y, -1, 1, 0, 0),
];

pub const VENDOR: u16 = 0x045e;
pub const PRODUCT: u16 = 0x028e;
pub const VERSION: u16 = 0x0110;
pub const BUS_USB: u16 = 0x03;

/// One input event: (type, code, value).
pub type Ev = (u16, u16, i32);

/// D-pad bits to hat values. Opposite directions together cancel out.
fn hat(s: &PadState) -> (i32, i32) {
    let on = |bit| i32::from(s.buttons & bit != 0);
    (on(b::RIGHT) - on(b::LEFT), on(b::DOWN) - on(b::UP))
}

fn axes(s: &PadState) -> [(u16, i32); 6] {
    [
        (ABS_X, s.lx.into()),
        (ABS_Y, s.ly.into()),
        (ABS_RX, s.rx.into()),
        (ABS_RY, s.ry.into()),
        (ABS_Z, s.lt.into()),
        (ABS_RZ, s.rt.into()),
    ]
}

/// Events that take a device from `prev` to `next`, ending in a SYN_REPORT;
/// empty when nothing changed.
pub fn diff(prev: &PadState, next: &PadState) -> Vec<Ev> {
    let mut out = Vec::new();
    for &(bit, code) in KEYS {
        let (was, is) = (prev.buttons & bit != 0, next.buttons & bit != 0);
        if was != is {
            out.push((EV_KEY, code, i32::from(is)));
        }
    }
    let (ph, nh) = (hat(prev), hat(next));
    if ph.0 != nh.0 {
        out.push((EV_ABS, ABS_HAT0X, nh.0));
    }
    if ph.1 != nh.1 {
        out.push((EV_ABS, ABS_HAT0Y, nh.1));
    }
    for ((code, was), (_, is)) in axes(prev).into_iter().zip(axes(next)) {
        if was != is {
            out.push((EV_ABS, code, is));
        }
    }
    if !out.is_empty() {
        out.push((EV_SYN, SYN_REPORT, 0));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn nothing_changed_means_no_events() {
        assert!(diff(&PadState::NEUTRAL, &PadState::NEUTRAL).is_empty());
    }

    #[test]
    fn buttons_use_xpad_codes_and_end_with_syn() {
        let next = PadState {
            buttons: b::A | b::X | b::GUIDE,
            ..PadState::NEUTRAL
        };
        assert_eq!(
            diff(&PadState::NEUTRAL, &next),
            [
                (EV_KEY, 0x130, 1),
                (EV_KEY, 0x133, 1),
                (EV_KEY, 0x13c, 1),
                (EV_SYN, SYN_REPORT, 0)
            ]
        );
        // Releasing only X reports only X.
        let after = PadState {
            buttons: b::A | b::GUIDE,
            ..next
        };
        assert_eq!(
            diff(&next, &after),
            [(EV_KEY, 0x133, 0), (EV_SYN, SYN_REPORT, 0)]
        );
    }

    #[test]
    fn dpad_becomes_a_hat_and_opposites_cancel() {
        let up_left = PadState {
            buttons: b::UP | b::LEFT,
            ..PadState::NEUTRAL
        };
        assert_eq!(
            diff(&PadState::NEUTRAL, &up_left),
            [
                (EV_ABS, ABS_HAT0X, -1),
                (EV_ABS, ABS_HAT0Y, -1),
                (EV_SYN, 0, 0)
            ]
        );
        let both = PadState {
            buttons: b::LEFT | b::RIGHT,
            ..PadState::NEUTRAL
        };
        assert!(
            diff(&PadState::NEUTRAL, &both).is_empty(),
            "left+right is centre"
        );
    }

    #[test]
    fn axes_report_only_what_moved_including_extremes() {
        let a = PadState {
            lx: -32768,
            rt: 255,
            ..PadState::NEUTRAL
        };
        assert_eq!(
            diff(&PadState::NEUTRAL, &a),
            [
                (EV_ABS, ABS_X, -32768),
                (EV_ABS, ABS_RZ, 255),
                (EV_SYN, 0, 0)
            ]
        );
        let back = diff(&a, &PadState::NEUTRAL);
        assert_eq!(
            back,
            [(EV_ABS, ABS_X, 0), (EV_ABS, ABS_RZ, 0), (EV_SYN, 0, 0)]
        );
    }

    #[test]
    fn every_button_bit_except_the_dpad_has_a_key() {
        let dpad = b::UP | b::DOWN | b::LEFT | b::RIGHT;
        let mapped = KEYS.iter().fold(0, |acc, (bit, _)| acc | bit);
        assert_eq!(mapped | dpad, b::ALL);
        assert_eq!(mapped & dpad, 0);
    }
}
