//! Answering Tether's questions in the terminal this command runs in.
//!
//! When the Tether that serves the socket has nobody to ask (a standalone daemon started in the
//! background, or by this very command), it asks the caller instead, over the same connection
//! ([`tether_core::terminal`]). This command offers that only when a person is plainly here: its
//! standard input and standard error are both a terminal and `/dev/tty` opens. It then asks on
//! `/dev/tty` itself, never on standard input, and throws away anything typed before the question
//! appeared, so input prepared in advance cannot answer it. Run from a script, a pipe or an agent's
//! shell, it offers nothing and the call fails with exit code 7.
//!
//! A passcode is read the same way with the terminal's echo off ([`ask_passcode`]).

use std::fs::{File, OpenOptions};
use std::io::{BufRead, BufReader, IsTerminal, Read, Write};
use std::os::fd::AsRawFd;

use tether_core::host::Passcode;
use tether_core::terminal::{PasscodeReply, Question, Reply};

use hidden::Hidden;

mod hidden;

/// Where a question is shown and answered.
pub trait Console {
    fn show(&mut self, text: &str);
    /// One line, without its newline; `None` at end of input.
    fn read_line(&mut self) -> Option<String>;
    /// One line that is not shown while it is typed; `None` when it cannot be hidden, or at end
    /// of input.
    fn read_hidden(&mut self) -> Option<String>;
}

/// Answers a question from the server, or `None` when nobody can answer.
pub trait Asker: Send {
    fn ask(&mut self, question: &Question) -> Option<Reply>;

    /// Asks `client`'s person for the passcode of `device`, without showing it
    /// ([`Question::Passcode`]).
    fn ask_passcode(&mut self, client: &str, device: &str) -> Option<PasscodeReply>;
}

/// Whether a person is at this command's terminal.
pub fn available() -> bool {
    std::io::stdin().is_terminal()
        && std::io::stderr().is_terminal()
        && OpenOptions::new()
            .read(true)
            .write(true)
            .open("/dev/tty")
            .is_ok()
}

/// The controlling terminal, opened for each question.
pub struct Tty;

/// One question at a time.
static PROMPT: std::sync::Mutex<()> = std::sync::Mutex::new(());

impl Asker for Tty {
    fn ask(&mut self, question: &Question) -> Option<Reply> {
        let _guard = PROMPT.lock().ok()?;
        let mut console = TtyConsole::open()?;
        answer(question, &mut console)
    }

    fn ask_passcode(&mut self, client: &str, device: &str) -> Option<PasscodeReply> {
        let _guard = PROMPT.lock().ok()?;
        let mut console = TtyConsole::open()?;
        ask_passcode(client, device, &mut console)
    }
}

struct TtyConsole {
    write: File,
    read: BufReader<File>,
}

impl TtyConsole {
    fn open() -> Option<Self> {
        let file = OpenOptions::new()
            .read(true)
            .write(true)
            .open("/dev/tty")
            .ok()?;
        // Typed before the question was shown: not an answer to it.
        // SAFETY: tcflush on a descriptor this function owns.
        unsafe {
            libc::tcflush(file.as_raw_fd(), libc::TCIFLUSH);
        }
        Some(Self {
            write: file.try_clone().ok()?,
            read: BufReader::new(file),
        })
    }
}

impl Console for TtyConsole {
    fn show(&mut self, text: &str) {
        let _ = self.write.write_all(text.as_bytes());
        let _ = self.write.flush();
    }

    fn read_line(&mut self) -> Option<String> {
        let mut line = String::new();
        match self.read.read_line(&mut line) {
            Ok(0) | Err(_) => None,
            Ok(_) => Some(line.trim().to_owned()),
        }
    }

    fn read_hidden(&mut self) -> Option<String> {
        let hidden = Hidden::start(&self.write)?;
        let line = hidden::read_line(self.read.by_ref().bytes().map_while(Result::ok));
        drop(hidden);
        self.show("\n");
        match line {
            hidden::Line::Entered(line) => Some(line),
            hidden::Line::Ended => None,
            hidden::Line::Interrupted => {
                // As Control-C does everywhere else in this command, now that the echo is back.
                // SAFETY: raises the signal the terminal would have sent.
                unsafe {
                    libc::raise(libc::SIGINT);
                }
                None
            }
        }
    }
}

/// How many unreadable answers before giving up as if nobody were there.
const ATTEMPTS: usize = 3;

/// Shows `question` on `console` and reads the answer. An approval is allowed only by "y" or
/// "yes"; Return alone declines. A hand-over is done on Return (or "done"), declined by "n".
pub fn answer(question: &Question, console: &mut dyn Console) -> Option<Reply> {
    match question {
        Question::Approve {
            title,
            detail,
            erases_data,
            ..
        } => {
            let mut text = format!("\n{title}\n");
            if let Some(detail) = detail {
                text.push_str(&format!("{detail}\n"));
            }
            if *erases_data {
                text.push_str("This cannot be undone.\n");
            }
            console.show(&text);
            for _ in 0..ATTEMPTS {
                console.show("Allow it this once? [y/N] ");
                match console.read_line()?.to_lowercase().as_str() {
                    "y" | "yes" => return Some(Reply::Yes),
                    "" | "n" | "no" => return Some(Reply::No),
                    _ => console.show("Type y to allow it or n to decline.\n"),
                }
            }
            None
        }
        Question::HandOver {
            client,
            device,
            message,
        } => {
            let target = device
                .as_deref()
                .map(|name| format!(" on {name}"))
                .unwrap_or_default();
            console.show(&format!("\n{client} needs you{target}: {message}\n"));
            for _ in 0..ATTEMPTS {
                console.show("Press Return when you are done, or type n if you will not: ");
                match console.read_line()?.to_lowercase().as_str() {
                    "" | "done" | "y" | "yes" => return Some(Reply::Yes),
                    "n" | "no" => return Some(Reply::No),
                    _ => console.show("Press Return when done, or type n.\n"),
                }
            }
            None
        }
        // Only `ask_passcode` can answer this one with a yes.
        Question::Passcode { .. } => Some(Reply::No),
    }
}

/// Asks the person at this terminal to confirm what this command is about to do. `None` when
/// nobody is here.
pub fn confirm(text: &str, question: &str) -> Option<bool> {
    if !available() {
        return None;
    }
    confirm_on(&mut TtyConsole::open()?, text, question)
}

/// Asks the person at this terminal for one line. `None` when nobody is here.
pub fn line(question: &str) -> Option<String> {
    if !available() {
        return None;
    }
    let mut console = TtyConsole::open()?;
    console.show(question);
    console.read_line()
}

/// Only "y" or "yes" is a yes; Return alone is a no.
fn confirm_on(console: &mut dyn Console, text: &str, question: &str) -> Option<bool> {
    console.show(&format!("{text}\n"));
    for _ in 0..ATTEMPTS {
        console.show(question);
        match console.read_line()?.to_lowercase().as_str() {
            "y" | "yes" => return Some(true),
            "" | "n" | "no" => return Some(false),
            _ => console.show("Type y or n.\n"),
        }
    }
    None
}

/// Asks for a passcode on `console`, once. Return alone declines, and so does anything that is
/// not a passcode: nothing is sent to the device then.
pub fn ask_passcode(
    client: &str,
    device: &str,
    console: &mut dyn Console,
) -> Option<PasscodeReply> {
    console.show(&format!(
        "\n{client} asks for the passcode of {device}, to unlock it once. Nothing is shown while you type, and it goes only to Tether on this Mac.\nPasscode, or Return alone to decline: "
    ));
    let line = console.read_hidden()?;
    let trimmed = line.trim();
    if trimmed.is_empty() {
        return Some(PasscodeReply::Declined);
    }
    // Spaces around digits are a slip; a passcode with letters may contain them.
    let is_digits = trimmed.bytes().all(|byte| byte.is_ascii_digit());
    let line = if is_digits { trimmed } else { line.as_str() };
    Some(match Passcode::new(line) {
        Some(passcode) => PasscodeReply::Typed(passcode),
        None => {
            console.show("A passcode has 1 to 128 letters, digits and symbols of a US keyboard, so nothing was sent to the device.\n");
            PasscodeReply::Declined
        }
    })
}

#[cfg(test)]
pub mod tests {
    use super::*;
    use std::collections::VecDeque;

    /// A terminal that answers from a script and records what it was shown.
    #[derive(Default)]
    pub struct FakeConsole {
        pub lines: VecDeque<String>,
        /// What is typed where nothing is shown.
        pub hidden: VecDeque<String>,
        pub shown: String,
    }

    impl FakeConsole {
        pub fn typing(lines: &[&str]) -> Self {
            Self {
                lines: lines.iter().map(|l| (*l).to_owned()).collect(),
                ..Self::default()
            }
        }

        pub fn typing_hidden(line: &str) -> Self {
            Self {
                hidden: [line.to_owned()].into(),
                ..Self::default()
            }
        }
    }

    impl Console for FakeConsole {
        fn show(&mut self, text: &str) {
            self.shown.push_str(text);
        }
        fn read_line(&mut self) -> Option<String> {
            self.lines.pop_front()
        }
        fn read_hidden(&mut self) -> Option<String> {
            self.hidden.pop_front()
        }
    }

    pub fn open_url() -> Question {
        Question::Approve {
            client: "tether-cli".into(),
            tool: "open_url".into(),
            title: "Open https://example.com on Test iPhone?".into(),
            detail: Some("tether-cli wants to open this URL.".into()),
            erases_data: false,
        }
    }

    #[test]
    fn an_approval_shows_the_sheet_and_takes_only_yes_as_yes() {
        let mut console = FakeConsole::typing(&["y"]);
        assert_eq!(answer(&open_url(), &mut console), Some(Reply::Yes));
        assert!(
            console
                .shown
                .contains("Open https://example.com on Test iPhone?\n")
        );
        assert!(
            console
                .shown
                .contains("tether-cli wants to open this URL.\n")
        );
        assert!(console.shown.contains("[y/N]"));

        for no in ["n", "no", ""] {
            let mut console = FakeConsole::typing(&[no]);
            assert_eq!(answer(&open_url(), &mut console), Some(Reply::No), "{no:?}");
        }
        // Anything else is asked again; three times, then nobody answered.
        let mut console = FakeConsole::typing(&["always", "YES"]);
        assert_eq!(answer(&open_url(), &mut console), Some(Reply::Yes));
        let mut console = FakeConsole::typing(&["a", "a", "a", "y"]);
        assert_eq!(answer(&open_url(), &mut console), None);
        // The terminal closed: nobody.
        assert_eq!(answer(&open_url(), &mut FakeConsole::default()), None);
    }

    #[test]
    fn an_erasing_call_says_it_cannot_be_undone() {
        let question = Question::Approve {
            client: "tether-cli".into(),
            tool: "delete_simulator".into(),
            title: "Delete TetherTest-A?".into(),
            detail: None,
            erases_data: true,
        };
        let mut console = FakeConsole::typing(&["n"]);
        assert_eq!(answer(&question, &mut console), Some(Reply::No));
        assert!(console.shown.contains("This cannot be undone."));
    }

    #[test]
    fn a_hand_over_waits_for_return() {
        let question = Question::HandOver {
            client: "tether-cli".into(),
            device: Some("Test iPhone".into()),
            message: "Sign in".into(),
        };
        let mut console = FakeConsole::typing(&[""]);
        assert_eq!(answer(&question, &mut console), Some(Reply::Yes));
        assert!(
            console
                .shown
                .contains("tether-cli needs you on Test iPhone: Sign in")
        );
        let mut console = FakeConsole::typing(&["n"]);
        assert_eq!(answer(&question, &mut console), Some(Reply::No));
    }

    #[test]
    fn only_a_typed_yes_confirms() {
        for (typed, answer) in [
            (&["y"][..], Some(true)),
            (&["YES"][..], Some(true)),
            (&[""][..], Some(false)),
            (&["no"][..], Some(false)),
            (&["what", "y"][..], Some(true)),
            (&["a", "b", "c", "y"][..], None),
            (&[][..], None),
        ] {
            let mut console = FakeConsole::typing(typed);
            assert_eq!(confirm_on(&mut console, "Two devices", "Sure? "), answer);
            assert!(console.shown.starts_with("Two devices\nSure? "));
        }
    }

    #[test]
    fn a_passcode_is_asked_once_and_never_shown() {
        for (line, passcode) in [
            ("4829", "4829"),
            (" 482913 ", "482913"),
            ("4829137", "4829137"),
            (" 4829 lake", " 4829 lake"),
        ] {
            let mut console = FakeConsole::typing_hidden(line);
            let typed = Passcode::new(passcode).unwrap();
            assert_eq!(
                ask_passcode("tether-cli", "Test iPhone", &mut console),
                Some(PasscodeReply::Typed(typed))
            );
            assert!(console.shown.contains("the passcode of Test iPhone"));
            assert!(!console.shown.contains("4829"), "{}", console.shown);
        }
        // Return alone declines; so does what is not a passcode, without a second try.
        for wrong in ["", "  ", "48291é"] {
            let mut console = FakeConsole::typing_hidden(wrong);
            console.hidden.push_back("482913".into());
            assert_eq!(
                ask_passcode("tether-cli", "Test iPhone", &mut console),
                Some(PasscodeReply::Declined)
            );
            assert_eq!(console.hidden.len(), 1);
            assert!(wrong.trim().is_empty() || !console.shown.contains(wrong));
        }
        // The terminal closed, or cannot hide what is typed: nobody. A visible line is not read.
        let mut console = FakeConsole::typing(&["482913"]);
        assert_eq!(
            ask_passcode("tether-cli", "Test iPhone", &mut console),
            None
        );
        assert_eq!(console.lines.len(), 1);
        // The plain way to answer never answers it with a yes.
        let question = Question::Passcode {
            client: "tether-cli".into(),
            device: "Test iPhone".into(),
        };
        let mut console = FakeConsole::typing(&["y"]);
        assert_eq!(answer(&question, &mut console), Some(Reply::No));
    }
}
