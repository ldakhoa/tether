//! Hardware keyboard layouts and key names. Single keys use the same US positions as Swift.

mod layout;

pub use layout::{HardwareText, KeyboardLayout};

use crate::model::{HidKey, KeyModifiers, Keystroke};

impl HidKey {
    pub const RETURN: Self = Self(0x28);
    pub const ESCAPE: Self = Self(0x29);
    pub const DELETE_BACKWARD: Self = Self(0x2A);
    pub const TAB: Self = Self(0x2B);
    pub const SPACE: Self = Self(0x2C);
    pub const HOME: Self = Self(0x4A);
    pub const PAGE_UP: Self = Self(0x4B);
    pub const DELETE_FORWARD: Self = Self(0x4C);
    pub const END: Self = Self(0x4D);
    pub const PAGE_DOWN: Self = Self(0x4E);
    pub const RIGHT_ARROW: Self = Self(0x4F);
    pub const LEFT_ARROW: Self = Self(0x50);
    pub const DOWN_ARROW: Self = Self(0x51);
    pub const UP_ARROW: Self = Self(0x52);
    pub const LEFT_CONTROL: Self = Self(0xE0);
    pub const LEFT_SHIFT: Self = Self(0xE1);
    pub const LEFT_OPTION: Self = Self(0xE2);
    pub const LEFT_COMMAND: Self = Self(0xE3);

    /// Names an agent or a config file would use, sorted.
    pub const NAMED_KEYS: &'static [(&'static str, HidKey)] = &[
        ("backspace", Self::DELETE_BACKWARD),
        ("delete", Self::DELETE_BACKWARD),
        ("down", Self::DOWN_ARROW),
        ("end", Self::END),
        ("enter", Self::RETURN),
        ("esc", Self::ESCAPE),
        ("escape", Self::ESCAPE),
        ("forwarddelete", Self::DELETE_FORWARD),
        ("home", Self::HOME),
        ("left", Self::LEFT_ARROW),
        ("pagedown", Self::PAGE_DOWN),
        ("pageup", Self::PAGE_UP),
        ("return", Self::RETURN),
        ("right", Self::RIGHT_ARROW),
        ("space", Self::SPACE),
        ("tab", Self::TAB),
        ("up", Self::UP_ARROW),
    ];

    /// The key names, sorted, for error messages.
    pub fn key_names() -> Vec<&'static str> {
        Self::NAMED_KEYS.iter().map(|(name, _)| *name).collect()
    }

    /// Looks up "return", "escape", "up", "f"… Single characters resolve through the US layout,
    /// ignoring any shift.
    pub fn from_name(name: &str) -> Option<Self> {
        let lowered = name.to_lowercase();
        if let Some((_, key)) = Self::NAMED_KEYS.iter().find(|(n, _)| *n == lowered) {
            return Some(*key);
        }
        let mut chars = lowered.chars();
        match (chars.next(), chars.next()) {
            (Some(c), None) => keystroke_for(c).map(|stroke| stroke.key),
            _ => None,
        }
    }
}

/// The keystroke that types `character` on a US keyboard, if any.
pub fn keystroke_for(character: char) -> Option<Keystroke> {
    let shift = KeyModifiers::SHIFT;
    if character.is_ascii_lowercase() {
        return Some(Keystroke::plain(HidKey(
            0x04 + (character as u16 - 'a' as u16),
        )));
    }
    if character.is_ascii_uppercase() {
        return Some(Keystroke::new(
            HidKey(0x04 + (character as u16 - 'A' as u16)),
            shift,
        ));
    }
    const DIGITS: &str = "1234567890";
    const SHIFTED_DIGITS: &str = "!@#$%^&*()";
    if let Some(offset) = DIGITS.find(character) {
        return Some(Keystroke::plain(HidKey(0x1E + offset as u16)));
    }
    if let Some(offset) = SHIFTED_DIGITS.find(character) {
        return Some(Keystroke::new(HidKey(0x1E + offset as u16), shift));
    }
    const SYMBOLS: [(u16, char, char); 11] = [
        (0x2D, '-', '_'),
        (0x2E, '=', '+'),
        (0x2F, '[', '{'),
        (0x30, ']', '}'),
        (0x31, '\\', '|'),
        (0x33, ';', ':'),
        (0x34, '\'', '"'),
        (0x35, '`', '~'),
        (0x36, ',', '<'),
        (0x37, '.', '>'),
        (0x38, '/', '?'),
    ];
    for (usage, plain, shifted) in SYMBOLS {
        if character == plain {
            return Some(Keystroke::plain(HidKey(usage)));
        }
        if character == shifted {
            return Some(Keystroke::new(HidKey(usage), shift));
        }
    }
    match character {
        ' ' => Some(Keystroke::plain(HidKey::SPACE)),
        '\n' => Some(Keystroke::plain(HidKey::RETURN)),
        '\t' => Some(Keystroke::plain(HidKey::TAB)),
        _ => None,
    }
}

/// Returns `None` when any character has no key on this layout (accents, emoji, CJK…).
pub fn keystrokes_for(text: &str) -> Option<Vec<Keystroke>> {
    text.chars().map(keystroke_for).collect()
}

pub const MAX_SEQUENCE: usize = 200;

pub fn modifier_name(name: &str) -> String {
    match name.to_ascii_lowercase().as_str() {
        "cmd" | "meta" => "command".into(),
        "ctrl" => "control".into(),
        "alt" | "opt" => "option".into(),
        other => other.to_owned(),
    }
}

/// A chord uses the same key names as a single press, including a literal "+" key.
pub fn split_chord(mut chord: &str) -> (&str, Vec<String>) {
    let mut modifiers = Vec::new();
    while chord != "+" {
        let Some((modifier, rest)) = chord.split_once('+') else {
            break;
        };
        modifiers.push(modifier_name(modifier));
        chord = rest;
    }
    (chord, modifiers)
}

pub fn named_stroke(name: &str, modifiers: &[String]) -> Result<Keystroke, String> {
    let key = HidKey::from_name(name).ok_or_else(|| {
        format!(
            "unknown key \"{name}\". Use one of {} or a single character.",
            HidKey::key_names().join(", ")
        )
    })?;
    let mut flags = KeyModifiers::NONE;
    for modifier in modifiers {
        flags.insert(match modifier.to_ascii_lowercase().as_str() {
            "shift" => KeyModifiers::SHIFT,
            "control" => KeyModifiers::CONTROL,
            "option" => KeyModifiers::OPTION,
            "command" => KeyModifiers::COMMAND,
            _ => {
                return Err(format!(
                    "unknown modifier \"{modifier}\". Use shift, control, option or command."
                ));
            }
        });
    }
    Ok(Keystroke::new(key, flags))
}

pub fn key_sequence(sequence: &[String]) -> Result<Vec<Keystroke>, String> {
    if sequence.is_empty() || sequence.len() > MAX_SEQUENCE {
        return Err(format!("a sequence needs 1 to {MAX_SEQUENCE} keys."));
    }
    sequence
        .iter()
        .enumerate()
        .map(|(index, chord)| {
            let (name, modifiers) = split_chord(chord);
            // Invalid arguments are recorded verbatim in the activity feed. Never include
            // characters from a sequence there, even when an entry is malformed.
            named_stroke(name, &modifiers).map_err(|_| {
                format!(
                    "invalid key or modifier at position {}. Use a key name, a single character or a shortcut such as shift+tab.",
                    index + 1
                )
            })
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn letters_digits_and_symbols() {
        assert_eq!(keystroke_for('h'), Some(Keystroke::plain(HidKey(0x0B))));
        assert_eq!(
            keystroke_for('H'),
            Some(Keystroke::new(HidKey(0x0B), KeyModifiers::SHIFT))
        );
        assert_eq!(keystroke_for('1'), Some(Keystroke::plain(HidKey(0x1E))));
        assert_eq!(keystroke_for('0'), Some(Keystroke::plain(HidKey(0x27))));
        assert_eq!(
            keystroke_for(')'),
            Some(Keystroke::new(HidKey(0x27), KeyModifiers::SHIFT))
        );
        assert_eq!(
            keystroke_for('?'),
            Some(Keystroke::new(HidKey(0x38), KeyModifiers::SHIFT))
        );
        assert_eq!(keystroke_for('\n'), Some(Keystroke::plain(HidKey::RETURN)));
        assert_eq!(keystroke_for('é'), None);
        assert!(keystrokes_for("héllo").is_none());
        assert_eq!(keystrokes_for("hi").unwrap().len(), 2);
    }

    #[test]
    fn names() {
        assert_eq!(HidKey::from_name("Escape"), Some(HidKey::ESCAPE));
        assert_eq!(HidKey::from_name("a"), Some(HidKey(0x04)));
        assert_eq!(HidKey::from_name("A"), Some(HidKey(0x04)));
        assert_eq!(HidKey::from_name("banana"), None);
        let names = HidKey::key_names();
        assert_eq!(names.len(), 17);
        assert!(names.windows(2).all(|w| w[0] < w[1]));
    }

    #[test]
    fn modifier_order_matches_swift() {
        let all = KeyModifiers(
            KeyModifiers::SHIFT.0
                | KeyModifiers::CONTROL.0
                | KeyModifiers::OPTION.0
                | KeyModifiers::COMMAND.0,
        );
        assert_eq!(
            all.keys(),
            vec![
                HidKey::LEFT_CONTROL,
                HidKey::LEFT_OPTION,
                HidKey::LEFT_SHIFT,
                HidKey::LEFT_COMMAND
            ]
        );
    }
}
