//! Questions to the person at the terminal, with a hidden answer for a password.
//!
//! While a password is typed the terminal neither shows it nor turns Control-C into a signal: a
//! signal would end the program with the terminal's echo still off. The keys that end or correct
//! a line are read here instead, and the terminal is put back however the question ends.

use std::io::{self, BufRead, IsTerminal, Read, Write};

use rustix::termios::{
    LocalModes, OptionalActions, SpecialCodeIndex, Termios, tcgetattr, tcsetattr,
};

/// The answer to a question nobody will answer any more.
pub(crate) const STOPPED: &str = "Stopped.";
/// More than any password may have, so that a stuck key does not fill memory.
const MOST: usize = 4096;

/// Whoever answers: the terminal, or a test.
pub(crate) trait Ask {
    /// Shows a sentence between two questions.
    fn say(&mut self, text: &str);
    /// One line, without its end and the spaces around it.
    fn line(&mut self, question: &str) -> Result<String, String>;
    /// One line that is not shown.
    fn hidden(&mut self, question: &str) -> Result<String, String>;
}

/// The person at this terminal. The questions go to standard error, so that standard output
/// holds only what the command prints.
pub(crate) struct Terminal(());

impl Terminal {
    /// None unless a person can both read the questions and answer them.
    pub(crate) fn open() -> Option<Self> {
        (io::stdin().is_terminal() && io::stderr().is_terminal()).then_some(Self(()))
    }
}

/// Puts the terminal back when dropped.
struct Restore(Termios);

impl Drop for Restore {
    fn drop(&mut self) {
        let _ = tcsetattr(io::stdin(), OptionalActions::Flush, &self.0);
    }
}

impl Ask for Terminal {
    fn say(&mut self, text: &str) {
        eprintln!("{text}");
    }

    fn line(&mut self, question: &str) -> Result<String, String> {
        eprint!("{question}");
        let _ = io::stderr().flush();
        let mut line = String::new();
        match io::stdin().lock().read_line(&mut line) {
            Ok(0) => {
                eprintln!();
                Err(STOPPED.to_owned())
            }
            Ok(_) => Ok(line.trim().to_owned()),
            Err(error) => Err(error.to_string()),
        }
    }

    fn hidden(&mut self, question: &str) -> Result<String, String> {
        let input = io::stdin();
        let before = tcgetattr(&input).map_err(|error| error.to_string())?;
        let mut hidden = before.clone();
        hidden
            .local_modes
            .remove(LocalModes::ECHO | LocalModes::ICANON | LocalModes::ISIG | LocalModes::IEXTEN);
        // Return as soon as one byte is there.
        hidden.special_codes[SpecialCodeIndex::VMIN] = 1;
        hidden.special_codes[SpecialCodeIndex::VTIME] = 0;
        let restore = Restore(before);
        tcsetattr(&input, OptionalActions::Flush, &hidden).map_err(|error| error.to_string())?;
        eprint!("{question}");
        let _ = io::stderr().flush();
        let answer = read_hidden(&mut input.lock());
        drop(restore);
        eprintln!();
        answer
    }
}

/// Reads up to the end of the line, byte by byte, with the keys a terminal would handle itself:
/// Backspace, Control-U for a new start, Control-C and Control-D.
fn read_hidden(input: &mut impl Read) -> Result<String, String> {
    let mut typed: Vec<u8> = Vec::new();
    loop {
        let mut byte = [0_u8];
        match input.read(&mut byte) {
            Ok(0) => return Err(STOPPED.to_owned()),
            Ok(_) => {}
            Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
            Err(error) => return Err(error.to_string()),
        }
        match byte[0] {
            b'\n' | b'\r' => {
                return String::from_utf8(typed)
                    .map_err(|_| "The terminal sent something that is not text.".to_owned());
            }
            0x03 => return Err(STOPPED.to_owned()),
            0x04 if typed.is_empty() => return Err(STOPPED.to_owned()),
            0x08 | 0x7f => {
                // A whole character goes, however many bytes it has.
                while let Some(last) = typed.pop() {
                    if last & 0xc0 != 0x80 {
                        break;
                    }
                }
            }
            0x15 => typed.clear(),
            byte if byte < 0x20 => {}
            byte if typed.len() < MOST => typed.push(byte),
            _ => return Err("That is too long.".to_owned()),
        }
    }
}

/// Answers written down before the questions, for tests.
#[cfg(test)]
pub(crate) mod script {
    use super::{Ask, STOPPED};
    use std::collections::VecDeque;

    #[derive(Default)]
    pub(crate) struct Script {
        answers: VecDeque<String>,
        /// Every question and sentence shown, in order.
        pub(crate) shown: Vec<String>,
    }

    impl Script {
        /// The answers in order. When they run out, the person has pressed Control-C.
        pub(crate) fn new(answers: &[&str]) -> Self {
            Self {
                answers: answers.iter().map(|answer| (*answer).to_owned()).collect(),
                shown: Vec::new(),
            }
        }

        pub(crate) fn left(&self) -> usize {
            self.answers.len()
        }
    }

    impl Ask for Script {
        fn say(&mut self, text: &str) {
            self.shown.push(text.to_owned());
        }

        fn line(&mut self, question: &str) -> Result<String, String> {
            self.shown.push(question.to_owned());
            self.answers.pop_front().ok_or_else(|| STOPPED.to_owned())
        }

        fn hidden(&mut self, question: &str) -> Result<String, String> {
            self.line(question)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn typed(keys: &[u8]) -> Result<String, String> {
        read_hidden(&mut &*keys)
    }

    #[test]
    fn a_hidden_line_is_corrected_with_the_usual_keys() {
        assert_eq!(typed(b"correct horse\n").unwrap(), "correct horse");
        assert_eq!(typed(b"correct horsf\x7fe\r").unwrap(), "correct horse");
        assert_eq!(typed(b"wrong\x15right\n").unwrap(), "right");
        assert_eq!(typed(b"\x7f\x7fok\n").unwrap(), "ok");
        // One press of Backspace takes a whole character.
        assert_eq!(typed("gr\u{fc}\x7fu\n".as_bytes()).unwrap(), "gru");
        assert_eq!(typed(" a b \n".as_bytes()).unwrap(), " a b ");
    }

    #[test]
    fn control_c_and_the_end_of_input_stop_without_an_answer() {
        for keys in [&b"secret\x03"[..], b"\x04", b"secret", b""] {
            assert_eq!(typed(keys).unwrap_err(), STOPPED);
        }
        // Control-D in the middle of a line does nothing, as in a shell.
        assert_eq!(typed(b"sec\x04ret\n").unwrap(), "secret");
        assert!(typed(&[b'a'; MOST + 1]).is_err());
    }
}
