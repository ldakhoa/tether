//! What the terminal sends while `tether watch` runs, read into keys, mouse reports and pastes.
//! Nothing here touches a terminal.
//!
//! The mouse is reported in the SGR form (`ESC [ < button ; x ; y M` for a press or a move, `m`
//! for a release), in cells, or in pixels when the terminal takes mode 1016. Pastes come between
//! `ESC [ 200 ~` and `ESC [ 201 ~` (bracketed paste, mode 2004).

/// Mouse reporting: presses and releases (1000), moves with a button down (1002), every move,
/// for hovering over the toolbar (1003), in the SGR form (1006).
pub const MOUSE_ON: &[u8] = b"\x1b[?1000h\x1b[?1002h\x1b[?1003h\x1b[?1006h";
/// Mouse positions in pixels instead of cells (SGR-Pixels), when the terminal has it.
pub const PIXELS_ON: &[u8] = b"\x1b[?1016h";
/// Pastes marked as such, so that they are typed as text rather than read as keys.
pub const PASTE_ON: &[u8] = b"\x1b[?2004h";
/// Every mode above, off, in the opposite order. Turning off a mode that was never on is harmless.
pub const CONTROL_OFF: &[u8] =
    b"\x1b[?2004l\x1b[?1016l\x1b[?1006l\x1b[?1003l\x1b[?1002l\x1b[?1000l";
/// Asks whether the terminal knows mode 1016 (DECRQM).
pub const PIXELS_QUERY: &[u8] = b"\x1b[?1016$p";

/// Whether the terminal's reply to [`PIXELS_QUERY`] says it knows mode 1016: set or reset, now or
/// for good. "Not recognised" (0) and "permanently reset" (4) are no.
pub fn knows_pixels(reply: &[u8]) -> bool {
    [b"1".as_slice(), b"2", b"3"]
        .iter()
        .any(|state| find(reply, &[b"\x1b[?1016;", *state, b"$y"].concat()).is_some())
}

fn find(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    haystack
        .windows(needle.len())
        .position(|window| window == needle)
}

/// A key, as a terminal without any keyboard protocol of its own sends it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Key {
    /// A printable character.
    Char(char),
    /// A letter or one of `@[\]^_` held with Control, as the letter (lower case) or symbol.
    Control(char),
    Enter,
    Tab,
    Backspace,
    Escape,
    Up,
    Down,
    Left,
    Right,
    /// The forward delete key.
    Delete,
    Home,
    End,
    PageUp,
    PageDown,
    /// Shift-Tab.
    BackTab,
}

/// A mouse button.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Button {
    Left,
    Middle,
    Right,
}

/// What the mouse did.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MouseKind {
    Press(Button),
    Release,
    /// Moved with a button down.
    Drag,
    /// Moved with no button down.
    Move,
    /// The wheel: up, down, left, right.
    Wheel(i8, i8),
}

/// The keys held during a mouse report. Shift is not kept: many terminals use it for their own
/// selection.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Held {
    pub alt: bool,
    pub control: bool,
}

/// A mouse report: what happened, and where, counted from 0 in cells or pixels as reported.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Mouse {
    pub kind: MouseKind,
    pub x: u32,
    pub y: u32,
    pub held: Held,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Input {
    Key(Key),
    Mouse(Mouse),
    Paste(String),
}

/// Reads input a chunk at a time. A sequence cut between two reads is kept for the next one,
/// except a lone Esc at the end of a read, which is the Esc key.
#[derive(Debug, Default)]
pub struct Parser {
    pending: Vec<u8>,
    /// Inside a bracketed paste: what it holds so far.
    paste: Option<Vec<u8>>,
}

/// How a paste ends.
const PASTE_END: &[u8] = b"\x1b[201~";

impl Parser {
    /// Forgets what was half read.
    pub fn reset(&mut self) {
        self.pending.clear();
        self.paste = None;
    }

    pub fn feed(&mut self, bytes: &[u8]) -> Vec<Input> {
        self.pending.extend_from_slice(bytes);
        let mut out = Vec::new();
        let mut at = 0;
        loop {
            if let Some(paste) = &mut self.paste {
                let rest = &self.pending[at..];
                match find(rest, PASTE_END) {
                    Some(end) => {
                        paste.extend_from_slice(&rest[..end]);
                        let text = String::from_utf8_lossy(paste).into_owned();
                        out.push(Input::Paste(text));
                        self.paste = None;
                        at += end + PASTE_END.len();
                        continue;
                    }
                    None => {
                        // Keep what could be the start of the end marker.
                        let keep = (1..PASTE_END.len())
                            .rev()
                            .find(|n| rest.len() >= *n && rest.ends_with(&PASTE_END[..*n]))
                            .unwrap_or(0);
                        paste.extend_from_slice(&rest[..rest.len() - keep]);
                        at = self.pending.len() - keep;
                        break;
                    }
                }
            }
            let rest = &self.pending[at..];
            if rest.is_empty() {
                break;
            }
            match read_one(rest) {
                Read::Done(length, input) => {
                    at += length;
                    match input {
                        Some(Read2::Input(input)) => out.push(input),
                        Some(Read2::PasteStart) => self.paste = Some(Vec::new()),
                        None => {}
                    }
                }
                Read::Partial => {
                    // A lone Esc at the end of a read is the key; a longer start waits.
                    if rest == b"\x1b" {
                        out.push(Input::Key(Key::Escape));
                        at += 1;
                    }
                    break;
                }
            }
        }
        self.pending.drain(..at);
        out
    }
}

enum Read2 {
    Input(Input),
    PasteStart,
}

enum Read {
    /// Bytes used, and what they were, if anything this command uses.
    Done(usize, Option<Read2>),
    /// The start of a sequence whose end has not arrived.
    Partial,
}

fn key(length: usize, key: Key) -> Read {
    Read::Done(length, Some(Read2::Input(Input::Key(key))))
}

/// Reads the first key or sequence of `bytes`, which is not empty.
fn read_one(bytes: &[u8]) -> Read {
    let first = bytes[0];
    match first {
        0x1b => read_escape(bytes),
        b'\r' | b'\n' => key(1, Key::Enter),
        b'\t' => key(1, Key::Tab),
        0x7f | 0x08 => key(1, Key::Backspace),
        0x00 => key(1, Key::Control('@')),
        0x01..=0x1a => key(1, Key::Control(char::from(b'a' + first - 1))),
        0x1c..=0x1f => key(1, Key::Control(char::from(b'\\' + first - 0x1c))),
        _ => {
            // One UTF-8 character.
            let length = match first {
                0xc0..=0xdf => 2,
                0xe0..=0xef => 3,
                0xf0..=0xf7 => 4,
                _ => 1,
            };
            if bytes.len() < length {
                return Read::Partial;
            }
            match std::str::from_utf8(&bytes[..length])
                .ok()
                .and_then(|text| text.chars().next())
            {
                Some(character) if !character.is_control() => key(length, Key::Char(character)),
                _ => Read::Done(1, None),
            }
        }
    }
}

fn read_escape(bytes: &[u8]) -> Read {
    let Some(&second) = bytes.get(1) else {
        return Read::Partial;
    };
    match second {
        b'[' => read_csi(bytes),
        b'O' => match bytes.get(2) {
            None => Read::Partial,
            Some(b'A') => key(3, Key::Up),
            Some(b'B') => key(3, Key::Down),
            Some(b'C') => key(3, Key::Right),
            Some(b'D') => key(3, Key::Left),
            Some(b'H') => key(3, Key::Home),
            Some(b'F') => key(3, Key::End),
            Some(_) => Read::Done(3, None),
        },
        // Esc twice: the first is the key.
        0x1b => key(1, Key::Escape),
        // A string (graphics replies among them): skipped to its terminator.
        b'_' | b'P' | b']' => match find(bytes, b"\x1b\\") {
            Some(end) => Read::Done(end + 2, None),
            None => match bytes.iter().position(|b| *b == 0x07) {
                Some(bell) => Read::Done(bell + 1, None),
                None => Read::Partial,
            },
        },
        // Another key held with Alt: not used, skipped.
        _ => Read::Done(2, None),
    }
}

fn read_csi(bytes: &[u8]) -> Read {
    // Parameters and intermediates, then a final byte from @ to ~.
    let Some(end) = bytes[2..]
        .iter()
        .position(|b| (0x40..=0x7e).contains(b))
        .map(|end| end + 2)
    else {
        return if bytes.len() > 64 {
            // Not a sequence that will ever end: drop it, none of it is a key.
            Read::Done(bytes.len(), None)
        } else {
            Read::Partial
        };
    };
    let length = end + 1;
    let parameters = &bytes[2..end];
    let done = |input: Option<Input>| Read::Done(length, input.map(Read2::Input));
    match bytes[end] {
        b'M' | b'm' if parameters.first() == Some(&b'<') => {
            done(mouse(&parameters[1..], bytes[end] == b'm').map(Input::Mouse))
        }
        b'A' => key(length, Key::Up),
        b'B' => key(length, Key::Down),
        b'C' => key(length, Key::Right),
        b'D' => key(length, Key::Left),
        b'H' => key(length, Key::Home),
        b'F' => key(length, Key::End),
        b'Z' => key(length, Key::BackTab),
        b'~' => match parameters {
            b"200" => Read::Done(length, Some(Read2::PasteStart)),
            b"3" => key(length, Key::Delete),
            b"1" | b"7" => key(length, Key::Home),
            b"4" | b"8" => key(length, Key::End),
            b"5" => key(length, Key::PageUp),
            b"6" => key(length, Key::PageDown),
            _ => done(None),
        },
        _ => done(None),
    }
}

/// An SGR mouse report's parameters (`button;x;y`, after the `<`), from 1 as terminals count.
fn mouse(parameters: &[u8], release: bool) -> Option<Mouse> {
    let text = std::str::from_utf8(parameters).ok()?;
    let mut numbers = text.split(';').map(|n| n.parse::<u32>().ok());
    let (code, x, y) = (numbers.next()??, numbers.next()??, numbers.next()??);
    if numbers.next().is_some() {
        return None;
    }
    // Bits 2 to 4 are Shift, Alt and Control; bit 5 a move; bits 6 and 7 the wheel and more.
    let moved = code & 32 != 0;
    let button = code & 0b11;
    let kind = if code & 64 != 0 {
        if release {
            return None;
        }
        match button {
            0 => MouseKind::Wheel(0, -1),
            1 => MouseKind::Wheel(0, 1),
            2 => MouseKind::Wheel(-1, 0),
            _ => MouseKind::Wheel(1, 0),
        }
    } else if code & 128 != 0 {
        // Buttons 8 to 11: back and forward, not used.
        return None;
    } else if release {
        MouseKind::Release
    } else if moved {
        if button == 3 {
            MouseKind::Move
        } else {
            MouseKind::Drag
        }
    } else {
        MouseKind::Press(match button {
            0 => Button::Left,
            1 => Button::Middle,
            2 => Button::Right,
            _ => return None,
        })
    };
    Some(Mouse {
        kind,
        x: x.saturating_sub(1),
        y: y.saturating_sub(1),
        held: Held {
            alt: code & 8 != 0,
            control: code & 16 != 0,
        },
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn keys(bytes: &[u8]) -> Vec<Input> {
        Parser::default().feed(bytes)
    }

    fn mouse_at(kind: MouseKind, x: u32, y: u32) -> Input {
        Input::Mouse(Mouse {
            kind,
            x,
            y,
            held: Held::default(),
        })
    }

    #[test]
    fn keys_are_told_apart() {
        assert_eq!(
            keys(b"a\r\x7f\t\x03\x1d"),
            [
                Input::Key(Key::Char('a')),
                Input::Key(Key::Enter),
                Input::Key(Key::Backspace),
                Input::Key(Key::Tab),
                Input::Key(Key::Control('c')),
                Input::Key(Key::Control(']')),
            ]
        );
        assert_eq!(
            keys(b"\x1b[A\x1bOB\x1b[3~\x1b[1;5C"),
            [
                Input::Key(Key::Up),
                Input::Key(Key::Down),
                Input::Key(Key::Delete),
                Input::Key(Key::Right),
            ]
        );
        assert_eq!(
            keys("é€".as_bytes()),
            [Input::Key(Key::Char('é')), Input::Key(Key::Char('€'))]
        );
        // A lone Esc, and Esc twice.
        assert_eq!(keys(b"\x1b"), [Input::Key(Key::Escape)]);
        assert_eq!(
            keys(b"\x1b\x1b"),
            [Input::Key(Key::Escape), Input::Key(Key::Escape)]
        );
        // Alt with a key, a graphics reply and an unknown sequence are skipped.
        assert_eq!(keys(b"\x1bq\x1b_Gi=1;OK\x1b\\\x1b[?62;22c"), []);
    }

    #[test]
    fn sgr_reports_in_cells_and_in_pixels_read_alike() {
        assert_eq!(
            keys(b"\x1b[<0;10;5M\x1b[<32;11;6M\x1b[<0;12;7m"),
            [
                mouse_at(MouseKind::Press(Button::Left), 9, 4),
                mouse_at(MouseKind::Drag, 10, 5),
                mouse_at(MouseKind::Release, 11, 6),
            ]
        );
        // Pixels are larger numbers, no different otherwise.
        assert_eq!(
            keys(b"\x1b[<2;1200;845M\x1b[<35;1201;846M"),
            [
                mouse_at(MouseKind::Press(Button::Right), 1199, 844),
                mouse_at(MouseKind::Move, 1200, 845),
            ]
        );
        // With Control held (16) a press is still a press, and says what is held.
        let control = Held {
            control: true,
            ..Held::default()
        };
        assert_eq!(
            keys(b"\x1b[<16;3;3M"),
            [Input::Mouse(Mouse {
                kind: MouseKind::Press(Button::Left),
                x: 2,
                y: 2,
                held: control,
            })]
        );
        // Alt with a drag (8 + 32), Control with the wheel (16 + 64).
        let held = |bytes: &[u8]| match keys(bytes).as_slice() {
            [Input::Mouse(mouse)] => (mouse.kind, mouse.held),
            other => panic!("{other:?}"),
        };
        assert_eq!(
            held(b"\x1b[<40;3;3M"),
            (
                MouseKind::Drag,
                Held {
                    alt: true,
                    ..Held::default()
                }
            )
        );
        assert_eq!(held(b"\x1b[<80;3;3M"), (MouseKind::Wheel(0, -1), control));
        assert_eq!(keys(b"\x1b[Z"), [Input::Key(Key::BackTab)]);
    }

    #[test]
    fn the_wheel_says_which_way() {
        assert_eq!(
            keys(b"\x1b[<64;5;5M\x1b[<65;5;5M\x1b[<66;5;5M\x1b[<67;5;5M"),
            [
                mouse_at(MouseKind::Wheel(0, -1), 4, 4),
                mouse_at(MouseKind::Wheel(0, 1), 4, 4),
                mouse_at(MouseKind::Wheel(-1, 0), 4, 4),
                mouse_at(MouseKind::Wheel(1, 0), 4, 4),
            ]
        );
    }

    #[test]
    fn garbage_is_dropped_without_losing_what_follows() {
        for garbage in [
            b"\x1b[<0;10M".as_slice(),
            b"\x1b[<99999999999;1;1M",
            b"\x1b[<0;1;2;3M",
            b"\x1b[<128;1;1M",
            b"\xff",
            b"\x1b[?25$y",
        ] {
            let mut bytes = garbage.to_vec();
            bytes.push(b'x');
            assert_eq!(keys(&bytes), [Input::Key(Key::Char('x'))], "{garbage:?}");
        }
        // A sequence that never ends does not hold everything after it.
        let mut endless = b"\x1b[".to_vec();
        endless.extend(std::iter::repeat_n(b'1', 80));
        assert_eq!(keys(&endless), []);
    }

    #[test]
    fn a_sequence_cut_between_reads_is_joined() {
        let mut parser = Parser::default();
        assert_eq!(parser.feed(b"\x1b[<0;10"), []);
        assert_eq!(
            parser.feed(b";5Mq"),
            [
                mouse_at(MouseKind::Press(Button::Left), 9, 4),
                Input::Key(Key::Char('q'))
            ]
        );
        assert_eq!(parser.feed(b"\xc3"), []);
        assert_eq!(parser.feed(b"\xa9"), [Input::Key(Key::Char('é'))]);
        parser.feed(b"\x1b[<0;1");
        parser.reset();
        assert_eq!(parser.feed(b"a"), [Input::Key(Key::Char('a'))]);
    }

    #[test]
    fn a_paste_is_text_even_when_cut_up() {
        assert_eq!(
            keys(b"\x1b[200~hello\r\nq\x1b[Aworld\x1b[201~x"),
            [
                Input::Paste("hello\r\nq\x1b[Aworld".into()),
                Input::Key(Key::Char('x'))
            ]
        );
        let mut parser = Parser::default();
        assert_eq!(parser.feed(b"\x1b[200~one "), []);
        assert_eq!(parser.feed(b"two\x1b[20"), []);
        assert_eq!(parser.feed(b"1~"), [Input::Paste("one two".into())]);
    }

    #[test]
    fn the_pixel_mode_reply_is_read() {
        assert!(knows_pixels(b"\x1b[?1016;2$y\x1b[?62c"));
        assert!(knows_pixels(b"\x1b[?1016;1$y"));
        assert!(!knows_pixels(b"\x1b[?1016;0$y"));
        assert!(!knows_pixels(b"\x1b[?1016;4$y"));
        assert!(!knows_pixels(b"\x1b[?62;22c"));
    }
}
