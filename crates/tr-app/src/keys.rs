//! Keyboard state shared by every platform: which keys the host currently
//! thinks are down, the modifier byte, and the escape shortcut.
//!
//! Platform code turns native key events into DOM `code` strings and feeds
//! them to [`Keyboard::handle`]; what comes back is what to send.

use std::fmt;

use tr_core::input::{InputEvent, mods};

/// The modifier bit a DOM code stands for, if it is a modifier key.
pub fn modifier_bit(code: &str) -> Option<u8> {
    Some(match code {
        "ShiftLeft" | "ShiftRight" => mods::SHIFT,
        "ControlLeft" | "ControlRight" => mods::CTRL,
        "AltLeft" | "AltRight" => mods::ALT,
        "MetaLeft" | "MetaRight" => mods::META,
        _ => return None,
    })
}

/// A key plus an exact set of modifiers, e.g. Ctrl+Option+Shift+Q.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Hotkey {
    pub mods: u8,
    pub code: String,
}

impl Default for Hotkey {
    fn default() -> Self {
        Self {
            mods: mods::CTRL | mods::ALT | mods::SHIFT,
            code: "KeyQ".into(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HotkeyParseError(pub String);

impl fmt::Display for HotkeyParseError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "bad shortcut: {}", self.0)
    }
}

impl std::error::Error for HotkeyParseError {}

/// DOM code for a key name as people write it: `Q` is `KeyQ`, `5` is
/// `Digit5`, `F4` stays `F4`, `Esc` is `Escape`. Anything else is taken as a
/// DOM code already (`Backquote`, `ArrowLeft`).
fn key_name_to_code(name: &str) -> Option<String> {
    let mut chars = name.chars();
    if let (Some(c), None) = (chars.next(), chars.clone().next()) {
        if c.is_ascii_alphabetic() {
            return Some(format!("Key{}", c.to_ascii_uppercase()));
        }
        if c.is_ascii_digit() {
            return Some(format!("Digit{c}"));
        }
        return None;
    }
    let lower = name.to_ascii_lowercase();
    Some(match lower.as_str() {
        "esc" | "escape" => "Escape".into(),
        "space" => "Space".into(),
        "tab" => "Tab".into(),
        "enter" | "return" => "Enter".into(),
        "backspace" => "Backspace".into(),
        "delete" | "del" => "Delete".into(),
        _ if name.chars().all(|c| c.is_ascii_alphanumeric()) => name.to_string(),
        _ => return None,
    })
}

impl std::str::FromStr for Hotkey {
    type Err = HotkeyParseError;

    /// Parse `Ctrl+Option+Shift+Q`. Modifier names: Ctrl/Control,
    /// Alt/Option/Opt, Shift, Cmd/Command/Meta/Super. Exactly one key.
    fn from_str(s: &str) -> Result<Self, Self::Err> {
        let err = |m: &str| HotkeyParseError(format!("{s:?}: {m}"));
        let mut m = 0u8;
        let mut code = None;
        for part in s.split('+').map(str::trim) {
            if part.is_empty() {
                return Err(err("empty part"));
            }
            let bit = match part.to_ascii_lowercase().as_str() {
                "ctrl" | "control" => Some(mods::CTRL),
                "alt" | "option" | "opt" => Some(mods::ALT),
                "shift" => Some(mods::SHIFT),
                "cmd" | "command" | "meta" | "super" => Some(mods::META),
                _ => None,
            };
            match bit {
                Some(b) => m |= b,
                None if code.is_some() => return Err(err("more than one key")),
                None => code = Some(key_name_to_code(part).ok_or_else(|| err("unknown key"))?),
            }
        }
        let code = code.ok_or_else(|| err("no key, only modifiers"))?;
        if modifier_bit(&code).is_some() {
            return Err(err("the key cannot be a modifier"));
        }
        if m == 0 {
            // A bare key would make that key unusable on the host.
            return Err(err("needs at least one modifier"));
        }
        Ok(Self { mods: m, code })
    }
}

impl fmt::Display for Hotkey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        for (bit, name) in [
            (mods::CTRL, "Ctrl"),
            (mods::ALT, "Option"),
            (mods::SHIFT, "Shift"),
            (mods::META, "Cmd"),
        ] {
            if self.mods & bit != 0 {
                write!(f, "{name}+")?;
            }
        }
        let key = self
            .code
            .strip_prefix("Key")
            .or_else(|| self.code.strip_prefix("Digit"))
            .filter(|k| k.len() == 1)
            .unwrap_or(&self.code);
        f.write_str(key)
    }
}

/// What the app should do with a key event.
#[derive(Debug, PartialEq)]
pub enum KeyAction {
    /// Forward these to the host (possibly none).
    Send(Vec<InputEvent>),
    /// The escape shortcut was pressed: send these key-ups (everything the
    /// host still holds), then release capture and close the session.
    Escape(Vec<InputEvent>),
    /// The game mouse shortcut was pressed: send these key-ups, then switch
    /// the mouse over.
    ToggleGame(Vec<InputEvent>),
}

#[derive(Debug, Default)]
pub struct Keyboard {
    hotkey: Hotkey,
    game: Option<Hotkey>,
    /// Key of a shortcut that is still down: its repeats are not for the
    /// host.
    swallowed: Option<String>,
    /// DOM codes the host has seen go down and not up, in press order.
    held: Vec<String>,
}

impl Keyboard {
    /// `hotkey` wins if both shortcuts are the same.
    pub fn new(hotkey: Hotkey, game: Hotkey) -> Self {
        Self {
            hotkey,
            game: Some(game),
            swallowed: None,
            held: Vec::new(),
        }
    }

    /// Modifier byte from the modifier keys currently held.
    pub fn mods(&self) -> u8 {
        self.held
            .iter()
            .filter_map(|c| modifier_bit(c))
            .fold(0, |a, b| a | b)
    }

    #[cfg(test)]
    pub fn held(&self) -> &[String] {
        &self.held
    }

    pub fn handle(&mut self, code: &str, down: bool, repeat: bool) -> KeyAction {
        if code.is_empty() {
            return KeyAction::Send(Vec::new());
        }
        if self.swallowed.as_deref() == Some(code) {
            if down && repeat {
                return KeyAction::Send(Vec::new());
            }
            self.swallowed = None;
        }
        if down {
            let pressed = |h: &Hotkey| code == h.code && self.mods() == h.mods;
            if pressed(&self.hotkey) {
                return KeyAction::Escape(self.release_all());
            }
            if self.game.as_ref().is_some_and(pressed) {
                self.swallowed = Some(code.to_string());
                return KeyAction::ToggleGame(self.release_all());
            }
            let already = self.held.iter().any(|c| c == code);
            if !already {
                self.held.push(code.to_string());
            }
            KeyAction::Send(vec![InputEvent::Key {
                code: code.to_string(),
                down: true,
                repeat: repeat || already,
                mods: self.mods(),
            }])
        } else {
            let Some(i) = self.held.iter().position(|c| c == code) else {
                // The host never saw it go down (pressed before we had
                // focus, or the escape key itself): nothing to release.
                return KeyAction::Send(Vec::new());
            };
            self.held.remove(i);
            KeyAction::Send(vec![InputEvent::Key {
                code: code.to_string(),
                down: false,
                repeat: false,
                mods: self.mods(),
            }])
        }
    }

    /// Key-up for everything held, most recent first, leaving nothing held.
    /// Used on escape, focus loss and disconnect so no key sticks on the
    /// host.
    pub fn release_all(&mut self) -> Vec<InputEvent> {
        let mut out = Vec::with_capacity(self.held.len());
        while let Some(code) = self.held.pop() {
            out.push(InputEvent::Key {
                code,
                down: false,
                repeat: false,
                mods: self.mods(),
            });
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn codes(evs: &[InputEvent]) -> Vec<(String, bool, u8)> {
        evs.iter()
            .map(|e| match e {
                InputEvent::Key {
                    code, down, mods, ..
                } => (code.clone(), *down, *mods),
                other => panic!("not a key: {other:?}"),
            })
            .collect()
    }

    fn sent(a: KeyAction) -> Vec<InputEvent> {
        match a {
            KeyAction::Send(v) => v,
            other => panic!("unexpected {other:?}"),
        }
    }

    #[test]
    fn default_hotkey_round_trips() {
        let h = Hotkey::default();
        assert_eq!(h.to_string(), "Ctrl+Option+Shift+Q");
        assert_eq!("Ctrl+Option+Shift+Q".parse::<Hotkey>().unwrap(), h);
        assert_eq!(" control + alt+SHIFT+ q ".parse::<Hotkey>().unwrap(), h);
    }

    #[test]
    fn hotkey_parses_digits_function_keys_and_dom_codes() {
        let h: Hotkey = "Cmd+5".parse().unwrap();
        assert_eq!((h.mods, h.code.as_str()), (mods::META, "Digit5"));
        assert_eq!(h.to_string(), "Cmd+5");
        let h: Hotkey = "Ctrl+F12".parse().unwrap();
        assert_eq!(h.code, "F12");
        let h: Hotkey = "Opt+Esc".parse().unwrap();
        assert_eq!(h.code, "Escape");
        let h: Hotkey = "Ctrl+Backquote".parse().unwrap();
        assert_eq!(h.code, "Backquote");
    }

    #[test]
    fn hotkey_rejects_nonsense() {
        for bad in [
            "",
            "Q",
            "Ctrl+Shift",
            "Ctrl+Q+W",
            "Ctrl++Q",
            "Ctrl+Shift+ShiftLeft",
            "Ctrl+é",
            "Ctrl+Key-Q",
        ] {
            assert!(bad.parse::<Hotkey>().is_err(), "{bad:?} should fail");
        }
    }

    #[test]
    fn mods_follow_held_modifiers_left_and_right() {
        let mut k = Keyboard::default();
        let v = sent(k.handle("ShiftLeft", true, false));
        // The modifier's own down already carries its bit, like DOM does.
        assert_eq!(codes(&v), [("ShiftLeft".into(), true, mods::SHIFT)]);
        k.handle("ShiftRight", true, false);
        k.handle("ShiftLeft", false, false);
        assert_eq!(k.mods(), mods::SHIFT, "right shift still down");
        let v = sent(k.handle("KeyA", true, false));
        assert_eq!(codes(&v), [("KeyA".into(), true, mods::SHIFT)]);
        k.handle("ShiftRight", false, false);
        assert_eq!(k.mods(), 0);
    }

    #[test]
    fn hotkey_releases_everything_and_swallows_the_key() {
        let mut k = Keyboard::default();
        k.handle("KeyW", true, false); // a key held from before
        k.handle("ControlLeft", true, false);
        k.handle("AltLeft", true, false);
        k.handle("ShiftLeft", true, false);
        let KeyAction::Escape(ups) = k.handle("KeyQ", true, false) else {
            panic!("expected escape");
        };
        let got: Vec<_> = codes(&ups).into_iter().map(|c| (c.0, c.1)).collect();
        assert_eq!(
            got,
            [
                ("ShiftLeft".to_string(), false),
                ("AltLeft".to_string(), false),
                ("ControlLeft".to_string(), false),
                ("KeyW".to_string(), false),
            ]
        );
        assert!(k.held().is_empty());
        // Q never went down on the host, so its up is dropped too.
        assert!(sent(k.handle("KeyQ", false, false)).is_empty());
    }

    #[test]
    fn hotkey_needs_exact_modifiers() {
        let mut k = Keyboard::default();
        for m in ["ControlLeft", "AltLeft", "ShiftLeft", "MetaLeft"] {
            k.handle(m, true, false);
        }
        // Extra Cmd held: this is a different chord, goes to the host.
        let v = sent(k.handle("KeyQ", true, false));
        assert_eq!(v.len(), 1);
        let mut k = Keyboard::default();
        k.handle("ControlLeft", true, false);
        k.handle("ShiftLeft", true, false);
        assert_eq!(sent(k.handle("KeyQ", true, false)).len(), 1);
    }

    #[test]
    fn up_without_down_is_dropped_and_repeat_is_flagged() {
        let mut k = Keyboard::default();
        assert!(sent(k.handle("KeyZ", false, false)).is_empty());
        k.handle("KeyA", true, false);
        // A second down without the repeat flag (some paths lose it) still
        // counts as a repeat and does not double the held entry.
        let v = sent(k.handle("KeyA", true, false));
        assert!(matches!(&v[0], InputEvent::Key { repeat: true, .. }));
        assert_eq!(k.held(), ["KeyA"]);
        assert!(sent(k.handle("", true, false)).is_empty());
    }

    #[test]
    fn game_shortcut_releases_and_its_repeats_never_reach_the_host() {
        let mut k = Keyboard::new(
            Hotkey::default(),
            "Ctrl+Option+Shift+G".parse::<Hotkey>().unwrap(),
        );
        for m in ["ControlLeft", "AltLeft", "ShiftLeft"] {
            k.handle(m, true, false);
        }
        let KeyAction::ToggleGame(ups) = k.handle("KeyG", true, false) else {
            panic!("expected the game toggle");
        };
        assert_eq!(ups.len(), 3);
        // Still holding the chord: neither a toggle per repeat nor a "g".
        assert!(sent(k.handle("KeyG", true, true)).is_empty());
        assert!(sent(k.handle("KeyG", false, false)).is_empty());
        // Afterwards G is an ordinary key again.
        assert_eq!(sent(k.handle("KeyG", true, false)).len(), 1);
    }

    #[test]
    fn escape_wins_over_an_identical_game_shortcut() {
        let mut k = Keyboard::new(Hotkey::default(), Hotkey::default());
        for m in ["ControlLeft", "AltLeft", "ShiftLeft"] {
            k.handle(m, true, false);
        }
        assert!(matches!(
            k.handle("KeyQ", true, false),
            KeyAction::Escape(_)
        ));
    }

    #[test]
    fn release_all_on_empty_is_empty() {
        let mut k = Keyboard::default();
        assert!(k.release_all().is_empty());
        k.handle("MetaLeft", true, false);
        k.handle("Tab", true, false);
        let ups = k.release_all();
        assert_eq!(
            codes(&ups),
            [
                ("Tab".into(), false, mods::META),
                ("MetaLeft".into(), false, 0)
            ]
        );
    }
}
