//! Apple hardware keyboard layouts. The device interprets the HID usages according to its
//! selected layout. Choosing a layout here never changes the device's settings.

use std::time::Duration;

use unicode_normalization::UnicodeNormalization;

use super::keystroke_for;
use crate::device::{DeviceSession, current_cancellation, pause};
use crate::model::{DeviceError, DevicePlatform, DeviceResult, HidKey, KeyModifiers, Keystroke};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HardwareText {
    pub layout: KeyboardLayout,
    pub strokes: Vec<Keystroke>,
}

impl HardwareText {
    /// Match the backend's submit pause. Let the field take in a run of text before Tab leaves
    /// it or a final Return submits it. The caller sends any separate submit after checking focus.
    pub async fn send(
        &self,
        session: &dyn DeviceSession,
        submit_follows: bool,
    ) -> DeviceResult<()> {
        self.send_checked(session, submit_follows, |_| std::future::ready(Ok(())))
            .await
    }

    pub(crate) async fn send_checked<E: From<DeviceError>, F: Future<Output = Result<(), E>>>(
        &self,
        session: &dyn DeviceSession,
        submit_follows: bool,
        check: impl Fn(usize) -> F,
    ) -> Result<(), E> {
        let last_text = self
            .strokes
            .iter()
            .rposition(|s| !matches!(s.key, HidKey::RETURN | HidKey::TAB));
        let mut run = 0;
        for (index, &stroke) in self.strokes.iter().enumerate() {
            if current_cancellation().is_some_and(|token| token.is_cancelled()) {
                return Err(DeviceError::Cancelled.into());
            }
            if matches!(stroke.key, HidKey::TAB | HidKey::RETURN) {
                if stroke.key == HidKey::TAB || last_text.is_none_or(|last| index > last) {
                    submit_pause(run).await?;
                }
                run = 0;
            } else {
                run += 1;
            }
            check(index).await?;
            session.press(stroke).await?;
        }
        if submit_follows {
            submit_pause(run).await?;
        }
        Ok(())
    }
}

async fn submit_pause(run: u64) -> DeviceResult<()> {
    if run > 0 {
        pause(Duration::from_millis((run * 100).clamp(500, 5000))).await?;
    }
    Ok(())
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum KeyboardLayout {
    Us,
    French,
    German,
    British,
}

const SHIFT: KeyModifiers = KeyModifiers::SHIFT;
const OPTION: KeyModifiers = KeyModifiers::OPTION;
const OPTION_SHIFT: KeyModifiers = KeyModifiers(OPTION.0 | SHIFT.0);
const PLAIN: KeyModifiers = KeyModifiers::NONE;

impl KeyboardLayout {
    pub const NAMES: &'static [&'static str] =
        &["us", "fr", "de", "gb", "uk", "french", "german", "british"];

    pub fn parse(name: &str) -> Result<Self, String> {
        match name.to_ascii_lowercase().as_str() {
            "us" => Ok(Self::Us),
            "fr" | "french" => Ok(Self::French),
            "de" | "german" => Ok(Self::German),
            "gb" | "uk" | "british" => Ok(Self::British),
            _ => Err(format!("layout must be one of {}.", Self::NAMES.join(", "))),
        }
    }

    /// Prepare the entire run before changing a field. On failure report the position only,
    /// so a diagnostic cannot reveal a password.
    pub fn prepare(self, text: &str) -> Result<HardwareText, String> {
        let mut strokes = Vec::with_capacity(text.len());
        for (index, c) in text.nfc().enumerate() {
            if let Some(stroke) = self.direct(c) {
                strokes.push(stroke);
            } else if let Some((accent, base)) = accent_and_base(c) {
                strokes.push(self.dead_key(accent));
                strokes.push(self.direct(base).expect("accented letter or space"));
            } else {
                return Err(format!(
                    "the selected hardware keyboard layout cannot type character {}. No keys were sent.",
                    index + 1
                ));
            }
        }
        Ok(HardwareText {
            layout: self,
            strokes,
        })
    }

    /// Select all in a focused field. Android selects with Control; its Command-A opens the
    /// assistant.
    pub fn select_all(self, platform: DevicePlatform) -> Keystroke {
        let key = self.direct('a').expect("every layout has A").key;
        let modifier = match platform {
            DevicePlatform::Android => KeyModifiers::CONTROL,
            _ => KeyModifiers::COMMAND,
        };
        Keystroke::new(key, modifier)
    }

    fn direct(self, c: char) -> Option<Keystroke> {
        if c.is_ascii_alphabetic() {
            let position = match (self, c.to_ascii_lowercase()) {
                (Self::French, 'a') => 'q',
                (Self::French, 'q') => 'a',
                (Self::French, 'w') => 'z',
                (Self::French, 'z') => 'w',
                (Self::French, 'm') => ';',
                (Self::German, 'y') => 'z',
                (Self::German, 'z') => 'y',
                (_, letter) => letter,
            };
            return Some(at(
                position,
                if c.is_ascii_uppercase() { SHIFT } else { PLAIN },
            ));
        }
        if matches!(c, ' ' | '\n' | '\t') {
            return keystroke_for(c);
        }
        match self {
            Self::Us | Self::British => match (self, c) {
                (Self::British, '£') => Some(at('3', SHIFT)),
                (Self::British, '#') => Some(at('3', OPTION)),
                (Self::British, '€') => Some(at('2', OPTION)),
                (Self::Us, '£') => Some(at('3', OPTION)),
                (Self::Us, '€') => Some(at('2', OPTION_SHIFT)),
                _ => keystroke_for(c)
                    .or_else(|| row(c, OPTION, "åçøœßæ", "acoqs'"))
                    .or_else(|| row(c, OPTION_SHIFT, "ÅÇØŒÆ", "acoq'")),
            },
            Self::French => row(c, PLAIN, "&é\"'(§è!çà)-$ù<,;:=", "1234567890-=]'`m,./")
                .or_else(|| row(c, SHIFT, "1234567890°_*£%>?./+", "1234567890-=]\\'`m,./"))
                .or_else(|| row(c, OPTION, "ßœæ{Çø}€@", "boq590-]\\"))
                .or_else(|| row(c, OPTION_SHIFT, "|ŒÆ[åØ]#\\Å", "loq560-\\.w")),
            Self::German => row(c, PLAIN, "1234567890ßü+#öä<,.-", "1234567890-[]\\;'`,./")
                .or_else(|| row(c, SHIFT, "!\"§$%&/()=?Ü*'ÖÄ>;:_", "1234567890-[]\\;'`,./"))
                .or_else(|| row(c, OPTION, "åç€@ø[]|{}œæ", "acelo56789;'"))
                .or_else(|| row(c, OPTION_SHIFT, "ÅÇØ£\\°ŒÆ", "aco47[;'")),
        }
    }

    fn dead_key(self, accent: char) -> Keystroke {
        match (self, accent) {
            (_, '~') => at('n', OPTION),
            (Self::French, '´') => at('1', OPTION_SHIFT),
            (Self::French, '`') => at('\\', PLAIN),
            (Self::French, '^') => at('[', PLAIN),
            (Self::French, '¨') => at('[', SHIFT),
            (Self::German, '´') => at('=', PLAIN),
            (Self::German, '`') => at('=', SHIFT),
            (Self::German, '^') => at('6', OPTION_SHIFT),
            (_, '´') => at('e', OPTION),
            (_, '`') => at('`', OPTION),
            (_, '^') => at('i', OPTION),
            (_, '¨') => at('u', OPTION),
            _ => unreachable!("unknown accent"),
        }
    }
}

/// Positions are printed as the unshifted US legends of the same physical keys.
fn at(position: char, modifiers: KeyModifiers) -> Keystroke {
    let key = keystroke_for(position).expect("US key position").key;
    Keystroke::new(key, modifiers)
}

fn row(c: char, modifiers: KeyModifiers, characters: &str, positions: &str) -> Option<Keystroke> {
    debug_assert_eq!(characters.chars().count(), positions.len());
    let index = characters.chars().position(|candidate| c == candidate)?;
    Some(at(positions.as_bytes()[index] as char, modifiers))
}

/// Only combinations the hardware layouts actually compose. Space commits a literal dead key.
fn accent_and_base(c: char) -> Option<(char, char)> {
    if matches!(c, '^' | '`' | '~' | '´' | '¨') {
        return Some((c, ' '));
    }
    let mut parts = std::iter::once(c).nfd();
    let letter = parts.next()?;
    let accent = match (parts.next()?, letter.to_ascii_lowercase()) {
        ('\u{300}', 'a' | 'e' | 'i' | 'o' | 'u') => '`',
        ('\u{301}', 'a' | 'e' | 'i' | 'o' | 'u') => '´',
        ('\u{302}', 'a' | 'e' | 'i' | 'o' | 'u') => '^',
        ('\u{303}', 'a' | 'n' | 'o') => '~',
        ('\u{308}', 'a' | 'e' | 'i' | 'o' | 'u' | 'y') => '¨',
        _ => return None,
    };
    parts.next().is_none().then_some((accent, letter))
}

#[cfg(test)]
mod tests {
    use super::KeyboardLayout::*;
    use super::*;

    #[test]
    fn french_azerty_letters_digits_and_dead_keys() {
        let strokes = French.prepare("AqWzm1éèçàùîÉ").unwrap().strokes;
        assert_eq!(
            strokes,
            [
                at('q', SHIFT),
                at('a', PLAIN),
                at('z', SHIFT),
                at('w', PLAIN),
                at(';', PLAIN),
                at('1', SHIFT),
                at('2', PLAIN),
                at('7', PLAIN),
                at('9', PLAIN),
                at('0', PLAIN),
                at('\'', PLAIN),
                at('[', PLAIN),
                at('i', PLAIN),
                at('1', OPTION_SHIFT),
                at('e', SHIFT),
            ]
        );
    }

    #[test]
    fn german_qwertz_symbols_and_umlauts() {
        assert_eq!(
            German.prepare("YzÄöüß@€é").unwrap().strokes,
            [
                at('z', SHIFT),
                at('y', PLAIN),
                at('\'', SHIFT),
                at(';', PLAIN),
                at('[', PLAIN),
                at('-', PLAIN),
                at('l', OPTION),
                at('e', OPTION),
                at('=', PLAIN),
                at('e', PLAIN),
            ]
        );
    }

    #[test]
    fn british_and_us_share_accents_but_differ_on_currency() {
        assert_eq!(
            British.prepare("£#€").unwrap().strokes,
            [at('3', SHIFT), at('3', OPTION), at('2', OPTION)]
        );
        assert_eq!(
            Us.prepare("£#€").unwrap().strokes,
            [at('3', OPTION), at('3', SHIFT), at('2', OPTION_SHIFT)]
        );
        for layout in [Us, British] {
            assert_eq!(
                layout.prepare("Éñüç").unwrap().strokes,
                [
                    at('e', OPTION),
                    at('e', SHIFT),
                    at('n', OPTION),
                    at('n', PLAIN),
                    at('u', OPTION),
                    at('u', PLAIN),
                    at('c', OPTION),
                ]
            );
        }
    }

    #[test]
    fn layouts_cover_printable_ascii_and_only_supported_accents() {
        let ascii: String = (' '..='~').collect();
        for layout in [Us, French, German, British] {
            assert!(layout.prepare(&ascii).is_ok(), "{layout:?}");
            assert!(layout.prepare("ÂÀÇÉÈÊËÎÏÔÙÛÜŸ æœ øßÅ\n\t").is_ok());
            assert_eq!(layout.prepare("e\u{301}"), layout.prepare("é"));
            assert!(layout.prepare("ế").is_err());
            assert!(layout.prepare("😺").is_err());
        }
        assert_eq!(
            French.prepare("^~`").unwrap().strokes,
            [
                at('[', PLAIN),
                at(' ', PLAIN),
                at('n', OPTION),
                at(' ', PLAIN),
                at('\\', PLAIN),
                at(' ', PLAIN)
            ]
        );
        assert_eq!(
            Us.prepare(&ascii).unwrap().strokes,
            crate::keyboard::keystrokes_for(&ascii).unwrap()
        );
    }
}
