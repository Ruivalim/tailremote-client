//! macOS virtual key codes (`kVK_*` from Carbon's Events.h) to DOM `code`
//! strings. Both `NSEvent.keyCode` and the event tap's
//! `kCGKeyboardEventKeycode` use these numbers, so one table serves both.

/// DOM code for a virtual key code, or `None` for keys we do not forward
/// (Fn, and anything unknown).
pub fn dom_code(vk: u16) -> Option<&'static str> {
    Some(match vk {
        0x00 => "KeyA",
        0x01 => "KeyS",
        0x02 => "KeyD",
        0x03 => "KeyF",
        0x04 => "KeyH",
        0x05 => "KeyG",
        0x06 => "KeyZ",
        0x07 => "KeyX",
        0x08 => "KeyC",
        0x09 => "KeyV",
        0x0A => "IntlBackslash",
        0x0B => "KeyB",
        0x0C => "KeyQ",
        0x0D => "KeyW",
        0x0E => "KeyE",
        0x0F => "KeyR",
        0x10 => "KeyY",
        0x11 => "KeyT",
        0x12 => "Digit1",
        0x13 => "Digit2",
        0x14 => "Digit3",
        0x15 => "Digit4",
        0x16 => "Digit6",
        0x17 => "Digit5",
        0x18 => "Equal",
        0x19 => "Digit9",
        0x1A => "Digit7",
        0x1B => "Minus",
        0x1C => "Digit8",
        0x1D => "Digit0",
        0x1E => "BracketRight",
        0x1F => "KeyO",
        0x20 => "KeyU",
        0x21 => "BracketLeft",
        0x22 => "KeyI",
        0x23 => "KeyP",
        0x24 => "Enter",
        0x25 => "KeyL",
        0x26 => "KeyJ",
        0x27 => "Quote",
        0x28 => "KeyK",
        0x29 => "Semicolon",
        0x2A => "Backslash",
        0x2B => "Comma",
        0x2C => "Slash",
        0x2D => "KeyN",
        0x2E => "KeyM",
        0x2F => "Period",
        0x30 => "Tab",
        0x31 => "Space",
        0x32 => "Backquote",
        0x33 => "Backspace",
        0x35 => "Escape",
        0x36 => "MetaRight",
        0x37 => "MetaLeft",
        0x38 => "ShiftLeft",
        0x39 => "CapsLock",
        0x3A => "AltLeft",
        0x3B => "ControlLeft",
        0x3C => "ShiftRight",
        0x3D => "AltRight",
        0x3E => "ControlRight",
        0x40 => "F17",
        0x41 => "NumpadDecimal",
        0x43 => "NumpadMultiply",
        0x45 => "NumpadAdd",
        0x47 => "NumLock",
        0x48 => "AudioVolumeUp",
        0x49 => "AudioVolumeDown",
        0x4A => "AudioVolumeMute",
        0x4B => "NumpadDivide",
        0x4C => "NumpadEnter",
        0x4E => "NumpadSubtract",
        0x4F => "F18",
        0x50 => "F19",
        0x51 => "NumpadEqual",
        0x52 => "Numpad0",
        0x53 => "Numpad1",
        0x54 => "Numpad2",
        0x55 => "Numpad3",
        0x56 => "Numpad4",
        0x57 => "Numpad5",
        0x58 => "Numpad6",
        0x59 => "Numpad7",
        0x5A => "F20",
        0x5B => "Numpad8",
        0x5C => "Numpad9",
        0x5D => "IntlYen",
        0x5E => "IntlRo",
        0x5F => "NumpadComma",
        0x60 => "F5",
        0x61 => "F6",
        0x62 => "F7",
        0x63 => "F3",
        0x64 => "F8",
        0x65 => "F9",
        0x66 => "Lang2",
        0x67 => "F11",
        0x68 => "Lang1",
        0x69 => "F13",
        0x6A => "F16",
        0x6B => "F14",
        0x6D => "F10",
        0x6E => "ContextMenu",
        0x6F => "F12",
        0x71 => "F15",
        0x72 => "Insert",
        0x73 => "Home",
        0x74 => "PageUp",
        0x75 => "Delete",
        0x76 => "F4",
        0x77 => "End",
        0x78 => "F2",
        0x79 => "PageDown",
        0x7A => "F1",
        0x7B => "ArrowLeft",
        0x7C => "ArrowRight",
        0x7D => "ArrowDown",
        0x7E => "ArrowUp",
        // Special keys on the top row of recent Apple keyboards arrive as
        // their own codes (Mission Control, Launchpad); forward them as the
        // function key they sit on.
        0xA0 => "F3",
        0x83 => "F4",
        _ => return None,
    })
}

/// Device dependent modifier bits in `CGEventFlags` / `NSEvent.modifierFlags`
/// (IOKit's `NX_DEVICE*KEYMASK`). They tell left from right, which the
/// device independent bits cannot.
const DEVICE_BITS: &[(u16, u64)] = &[
    (0x3B, 0x0000_0001), // left control
    (0x38, 0x0000_0002), // left shift
    (0x3C, 0x0000_0004), // right shift
    (0x37, 0x0000_0008), // left command
    (0x36, 0x0000_0010), // right command
    (0x3A, 0x0000_0020), // left option
    (0x3D, 0x0000_0040), // right option
    (0x3E, 0x0000_2000), // right control
];

/// Caps lock state bit (`NSEventModifierFlagCapsLock`).
const CAPS_LOCK_BIT: u64 = 1 << 16;

/// For a flags-changed event: is this modifier now down? `None` when the
/// key is not a modifier we track. Caps lock reports its toggle state, not
/// whether the key is physically held.
pub fn modifier_down(vk: u16, flags: u64) -> Option<bool> {
    if vk == 0x39 {
        return Some(flags & CAPS_LOCK_BIT != 0);
    }
    DEVICE_BITS
        .iter()
        .find(|(k, _)| *k == vk)
        .map(|(_, bit)| flags & bit != 0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn letters_digits_and_modifiers_map_to_dom_codes() {
        assert_eq!(dom_code(0x00), Some("KeyA"));
        assert_eq!(dom_code(0x0C), Some("KeyQ"));
        // kVK_ANSI_5 and _6 are swapped relative to their digits.
        assert_eq!(dom_code(0x17), Some("Digit5"));
        assert_eq!(dom_code(0x16), Some("Digit6"));
        assert_eq!(dom_code(0x37), Some("MetaLeft"));
        assert_eq!(dom_code(0x36), Some("MetaRight"));
        assert_eq!(dom_code(0x3A), Some("AltLeft"));
        assert_eq!(dom_code(0x33), Some("Backspace"));
        assert_eq!(dom_code(0x75), Some("Delete"));
    }

    #[test]
    fn fn_and_unknown_codes_are_not_forwarded() {
        assert_eq!(dom_code(0x3F), None, "Fn");
        assert_eq!(dom_code(0x34), None);
        assert_eq!(dom_code(0xFFFF), None);
    }

    #[test]
    fn every_letter_and_digit_is_mapped_exactly_once() {
        let mut seen = std::collections::HashSet::new();
        for vk in 0..=0xFF {
            if let Some(c) = dom_code(vk) {
                let is_alnum = (c.starts_with("Key") || c.starts_with("Digit")) && c.len() <= 6;
                if is_alnum {
                    assert!(seen.insert(c), "{c} mapped twice");
                }
            }
        }
        assert_eq!(seen.len(), 36);
    }

    #[test]
    fn modifier_down_tells_left_from_right() {
        // Left shift down, right shift up.
        let flags = 0x2_0000 | 0x2;
        assert_eq!(modifier_down(0x38, flags), Some(true));
        assert_eq!(modifier_down(0x3C, flags), Some(false));
        // Right control uses a bit far from the others.
        assert_eq!(modifier_down(0x3E, 0x4_0000 | 0x2000), Some(true));
        assert_eq!(modifier_down(0x3B, 0x4_0000 | 0x2000), Some(false));
        assert_eq!(modifier_down(0x00, 0xFFFF_FFFF), None, "not a modifier");
    }

    #[test]
    fn caps_lock_reports_toggle_state() {
        assert_eq!(modifier_down(0x39, 1 << 16), Some(true));
        assert_eq!(modifier_down(0x39, 0), Some(false));
    }
}
