//! Reading a line from the terminal without showing it.
//!
//! The terminal hands over each key as it is pressed, with its echo and its signal keys off, so
//! Control-C arrives as a key and the settings are put back before the command ends. A signal from
//! elsewhere (`kill`, a closed window) puts them back too.

use std::fs::File;
use std::os::fd::{AsRawFd, RawFd};
use std::sync::atomic::{AtomicPtr, Ordering};

/// What was typed up to Return.
#[derive(PartialEq, Eq)]
pub enum Line {
    Entered(String),
    /// Control-D on an empty line, or the terminal closed.
    Ended,
    /// Control-C.
    Interrupted,
}

/// Reads keys up to Return, with Delete and Control-U as line editing. Keys that type nothing are
/// left out.
pub fn read_line(keys: impl IntoIterator<Item = u8>) -> Line {
    let mut line = String::new();
    for key in keys {
        match key {
            b'\r' | b'\n' => return Line::Entered(line),
            0x03 => return Line::Interrupted,
            0x04 if line.is_empty() => return Line::Ended,
            0x08 | 0x7f => {
                line.pop();
            }
            0x15 => line.clear(),
            key if key.is_ascii_control() => {}
            // A passcode is ASCII digits; any other byte only has to make the line a wrong one.
            key => line.push(char::from(key)),
        }
    }
    Line::Ended
}

/// The signals that would end the command with the echo still off.
const SIGNALS: [libc::c_int; 4] = [libc::SIGINT, libc::SIGTERM, libc::SIGHUP, libc::SIGQUIT];

struct Before {
    terminal: RawFd,
    settings: libc::termios,
    actions: [libc::sigaction; SIGNALS.len()],
}

/// What [`put_back`] restores while a line is read; null otherwise.
static BEFORE: AtomicPtr<Before> = AtomicPtr::new(std::ptr::null_mut());

/// Restores the terminal, then lets the signal do what it did before.
extern "C" fn put_back(signal: libc::c_int) {
    // SAFETY: only async-signal-safe calls. The pointer is null or a `Before` that is never freed.
    unsafe {
        let Some(before) = BEFORE.load(Ordering::Acquire).as_ref() else {
            return;
        };
        libc::tcsetattr(before.terminal, libc::TCSANOW, &before.settings);
        if let Some(index) = SIGNALS.iter().position(|known| *known == signal) {
            libc::sigaction(signal, &before.actions[index], std::ptr::null_mut());
            libc::raise(signal);
        }
    }
}

/// The terminal shows nothing that is typed until this is dropped. One at a time: the caller holds
/// the prompt's lock.
pub struct Hidden(&'static Before);

impl Hidden {
    /// `None` when the terminal's settings cannot be changed. Input typed earlier is thrown away.
    pub fn start(terminal: &File) -> Option<Self> {
        let terminal = terminal.as_raw_fd();
        // SAFETY: plain C structures, filled by the calls below, on a descriptor the caller keeps
        // open for longer than this value.
        unsafe {
            let mut settings: libc::termios = std::mem::zeroed();
            if libc::tcgetattr(terminal, &mut settings) != 0 {
                return None;
            }
            // Leaked on purpose: a signal handler on another thread may still read it.
            let before: &'static mut Before = Box::leak(Box::new(Before {
                terminal,
                settings,
                actions: std::mem::zeroed(),
            }));
            let mut action: libc::sigaction = std::mem::zeroed();
            action.sa_sigaction = put_back as extern "C" fn(libc::c_int) as libc::sighandler_t;
            libc::sigemptyset(&mut action.sa_mask);
            for (signal, previous) in SIGNALS.iter().zip(&mut before.actions) {
                libc::sigaction(*signal, std::ptr::null(), previous);
            }
            let before: &'static Before = before;
            BEFORE.store(std::ptr::from_ref(before).cast_mut(), Ordering::Release);
            for signal in SIGNALS {
                libc::sigaction(signal, &action, std::ptr::null_mut());
            }
            // From here on, dropping puts everything back.
            let hidden = Self(before);
            let mut quiet = settings;
            quiet.c_lflag &= !(libc::ECHO | libc::ECHONL | libc::ICANON | libc::ISIG);
            quiet.c_cc[libc::VMIN] = 1;
            quiet.c_cc[libc::VTIME] = 0;
            if libc::tcsetattr(terminal, libc::TCSAFLUSH, &quiet) != 0 {
                return None;
            }
            // It succeeds when any of the changes was made, so look at the one that matters.
            let mut now: libc::termios = std::mem::zeroed();
            if libc::tcgetattr(terminal, &mut now) != 0 || now.c_lflag & libc::ECHO != 0 {
                return None;
            }
            Some(hidden)
        }
    }
}

impl Drop for Hidden {
    fn drop(&mut self) {
        // SAFETY: restores what `start` read, on the same descriptor.
        unsafe {
            libc::tcsetattr(self.0.terminal, libc::TCSAFLUSH, &self.0.settings);
            for (signal, action) in SIGNALS.iter().zip(&self.0.actions) {
                libc::sigaction(*signal, action, std::ptr::null_mut());
            }
        }
        BEFORE.store(std::ptr::null_mut(), Ordering::Release);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{BufReader, Read, Write};
    use std::os::fd::FromRawFd;

    fn typed(keys: &str) -> Line {
        read_line(keys.bytes())
    }

    #[test]
    fn keys_edit_the_line_and_control_c_ends_it() {
        assert!(typed("482913\r") == Line::Entered("482913".into()));
        assert!(typed("48\x7f\x7f1\x08482913\n77") == Line::Entered("482913".into()));
        assert!(typed("99\x15482913\n") == Line::Entered("482913".into()));
        assert!(typed("\n") == Line::Entered(String::new()));
        assert!(typed("48\x03") == Line::Interrupted);
        assert!(typed("\x04") == Line::Ended);
        // The terminal closed before Return: what was typed is not an answer.
        assert!(typed("482913") == Line::Ended);
    }

    fn echoes(terminal: &File) -> bool {
        // SAFETY: reads the settings of a terminal the test owns.
        unsafe {
            let mut settings: libc::termios = std::mem::zeroed();
            assert_eq!(libc::tcgetattr(terminal.as_raw_fd(), &mut settings), 0);
            settings.c_lflag & libc::ECHO != 0
        }
    }

    #[test]
    fn a_terminal_shows_nothing_while_it_is_hidden_and_shows_again_after() {
        let (mut keyboard, mut terminal) = {
            let (mut ours, mut theirs) = (0, 0);
            let none = std::ptr::null_mut();
            // SAFETY: opens a pseudo-terminal of the test's own.
            unsafe {
                assert_eq!(
                    libc::openpty(&mut ours, &mut theirs, none, none.cast(), none.cast()),
                    0
                );
                (File::from_raw_fd(ours), File::from_raw_fd(theirs))
            }
        };
        assert!(echoes(&terminal));
        let hidden = Hidden::start(&terminal).expect("a terminal can hide what is typed");
        assert!(!echoes(&terminal));
        keyboard.write_all(b"482913\r").unwrap();
        let line = read_line(BufReader::new(&terminal).bytes().map_while(Result::ok));
        assert!(line == Line::Entered("482913".into()));
        drop(hidden);
        assert!(echoes(&terminal));

        // All that came back to the screen is what is written now, not what was typed.
        terminal.write_all(b"done").unwrap();
        let mut screen = [0; 64];
        let count = keyboard.read(&mut screen).unwrap();
        assert_eq!(&screen[..count], b"done");
    }

    #[test]
    fn what_is_not_a_terminal_cannot_hide_it() {
        assert!(Hidden::start(&File::open("/dev/null").unwrap()).is_none());
    }
}
