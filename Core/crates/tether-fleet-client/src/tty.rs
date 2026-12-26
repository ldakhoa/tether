//! The terminal of the person who runs a command: raw mode, signals, keys and size, for the lists
//! of `join` and for `tether watch`, and one line typed as an answer.
//!
//! Keys are read from `/dev/tty`; what is drawn goes to standard output, which the command has
//! checked is a terminal. Waiting uses `select`, which unlike `poll` also works on
//! `/dev/tty` under macOS.

use std::fs::{File, OpenOptions};
use std::io::{self, BufRead, BufReader, IsTerminal, Read, Write};
use std::os::fd::{AsRawFd, RawFd};
use std::os::unix::net::UnixStream;
use std::sync::atomic::{AtomicBool, AtomicI32, Ordering};
use std::time::{Duration, Instant};

/// What ended a wait.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Event {
    /// Quit with this exit status.
    Stop(i32),
    Resized,
    /// Another thread has something, or the time is up.
    Woke,
    /// The person typed, pasted or used the mouse: the bytes the terminal sent.
    Input(Vec<u8>),
}

/// The terminal's size, as `TIOCGWINSZ` reports it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Window {
    pub rows: u16,
    pub columns: u16,
    /// Zero when the terminal does not say.
    pub width: u16,
    /// Zero when the terminal does not say.
    pub height: u16,
}

/// Whether a person is at this command's terminal.
pub fn available() -> bool {
    io::stdin().is_terminal() && io::stderr().is_terminal() && open().is_ok()
}

fn open() -> io::Result<File> {
    OpenOptions::new().read(true).write(true).open("/dev/tty")
}

/// Asks the person at this terminal for one line. `None` when nobody is here.
pub fn line(question: &str) -> Option<String> {
    if !available() {
        return None;
    }
    let mut terminal = open().ok()?;
    // Typed before the question was shown: not an answer to it.
    flush_input(&terminal);
    terminal.write_all(question.as_bytes()).ok()?;
    terminal.flush().ok()?;
    let mut line = String::new();
    match BufReader::new(terminal).read_line(&mut line) {
        Ok(0) | Err(_) => None,
        Ok(_) => Some(line.trim().to_owned()),
    }
}

/// Throws away what was typed and not read yet.
fn flush_input(terminal: &File) {
    // SAFETY: tcflush on a terminal that is open for as long as the call takes.
    unsafe {
        libc::tcflush(terminal.as_raw_fd(), libc::TCIFLUSH);
    }
}

/// The signal asking this command to stop, or 0.
static STOP: AtomicI32 = AtomicI32::new(0);
static RESIZED: AtomicBool = AtomicBool::new(false);
/// Where a signal writes a byte to end a wait, or -1.
static WAKE: AtomicI32 = AtomicI32::new(-1);

const SIGNALS: [libc::c_int; 4] = [libc::SIGINT, libc::SIGTERM, libc::SIGHUP, libc::SIGWINCH];

extern "C" fn remember_signal(signal: libc::c_int) {
    if signal == libc::SIGWINCH {
        RESIZED.store(true, Ordering::SeqCst);
    } else {
        STOP.store(signal, Ordering::SeqCst);
    }
    let wake = WAKE.load(Ordering::SeqCst);
    if wake >= 0 {
        // SAFETY: write is async-signal-safe, and the descriptor does not block.
        unsafe {
            libc::write(wake, [0u8].as_ptr().cast(), 1);
        }
    }
}

/// The terminal in raw mode (no echo, no line editing, Control-C is a byte) with the signals
/// that end or resize the view caught, until it is dropped.
pub struct Terminal {
    input: File,
    saved: libc::termios,
    previous: [libc::sighandler_t; SIGNALS.len()],
    woken: UnixStream,
    waker: UnixStream,
}

impl Terminal {
    pub fn open() -> io::Result<Self> {
        let input = open()?;
        let (woken, waker) = UnixStream::pair()?;
        woken.set_nonblocking(true)?;
        waker.set_nonblocking(true)?;
        // SAFETY: termios is plain data, filled in by tcgetattr before it is read.
        let mut saved: libc::termios = unsafe { std::mem::zeroed() };
        // SAFETY: a descriptor this function owns and a termios to fill.
        if unsafe { libc::tcgetattr(input.as_raw_fd(), &mut saved) } != 0 {
            return Err(io::Error::last_os_error());
        }
        STOP.store(0, Ordering::SeqCst);
        RESIZED.store(false, Ordering::SeqCst);
        WAKE.store(waker.as_raw_fd(), Ordering::SeqCst);
        let previous = SIGNALS.map(|signal| {
            // SAFETY: the handler only does what a signal handler may.
            unsafe {
                libc::signal(
                    signal,
                    remember_signal as extern "C" fn(libc::c_int) as libc::sighandler_t,
                )
            }
        });
        let terminal = Self {
            input,
            saved,
            previous,
            woken,
            waker,
        };
        let mut raw = saved;
        // SAFETY: changes the flags of a filled termios, then applies it to the same terminal.
        unsafe {
            libc::cfmakeraw(&mut raw);
            if libc::tcsetattr(terminal.input.as_raw_fd(), libc::TCSAFLUSH, &raw) != 0 {
                return Err(io::Error::last_os_error());
            }
        }
        Ok(terminal)
    }

    /// Wakes a [`Terminal::wait`] from another thread.
    pub fn waker(&self) -> io::Result<UnixStream> {
        self.waker.try_clone()
    }
}

impl Drop for Terminal {
    fn drop(&mut self) {
        // SAFETY: restores what `open` found; TCSAFLUSH also throws away unread input, so a
        // late reply is not typed into the shell.
        unsafe {
            libc::tcsetattr(self.input.as_raw_fd(), libc::TCSAFLUSH, &self.saved);
            WAKE.store(-1, Ordering::SeqCst);
            for (signal, previous) in SIGNALS.into_iter().zip(self.previous) {
                libc::signal(signal, previous);
            }
        }
    }
}

impl Terminal {
    pub fn window(&mut self) -> Window {
        // SAFETY: winsize is plain data for TIOCGWINSZ to fill.
        let mut size: libc::winsize = unsafe { std::mem::zeroed() };
        // SAFETY: standard output is open, and the request takes a winsize.
        let answered =
            unsafe { libc::ioctl(libc::STDOUT_FILENO, libc::TIOCGWINSZ, &mut size) } == 0;
        if !answered || size.ws_row == 0 || size.ws_col == 0 {
            return Window {
                rows: 24,
                columns: 80,
                width: 0,
                height: 0,
            };
        }
        Window {
            rows: size.ws_row,
            columns: size.ws_col,
            width: size.ws_xpixel,
            height: size.ws_ypixel,
        }
    }

    pub fn write(&mut self, bytes: &[u8]) -> io::Result<()> {
        let mut out = io::stdout().lock();
        out.write_all(bytes)?;
        out.flush()
    }

    pub fn wait(&mut self, timeout: Duration) -> Event {
        let deadline = Instant::now() + timeout;
        loop {
            if let Some(code) = stop_code() {
                return Event::Stop(code);
            }
            if RESIZED.swap(false, Ordering::SeqCst) {
                return Event::Resized;
            }
            let left = deadline.saturating_duration_since(Instant::now());
            let [typed, woken] =
                readable([self.input.as_raw_fd(), self.woken.as_raw_fd()], Some(left));
            if typed {
                let mut bytes = [0u8; 4096];
                match self.input.read(&mut bytes) {
                    Err(error) if error.kind() == io::ErrorKind::Interrupted => {}
                    // The terminal went away.
                    Ok(0) | Err(_) => return Event::Stop(128 + libc::SIGHUP),
                    Ok(count) => return Event::Input(bytes[..count].to_vec()),
                }
            }
            if woken {
                drain(&mut self.woken);
                // A signal also wakes; its flag is what says so.
                if STOP.load(Ordering::SeqCst) == 0 && !RESIZED.load(Ordering::SeqCst) {
                    return Event::Woke;
                }
            } else if !typed && left.is_zero() {
                return Event::Woke;
            }
        }
    }

    /// Throws away what was typed and not read yet.
    pub fn discard_input(&mut self) {
        flush_input(&self.input);
    }
}

/// The exit status for the signal that asked to stop, as a shell reports it.
fn stop_code() -> Option<i32> {
    Some(STOP.load(Ordering::SeqCst))
        .filter(|signal| *signal != 0)
        .map(|signal| 128 + signal)
}

fn drain(stream: &mut UnixStream) {
    let mut bytes = [0u8; 64];
    while matches!(stream.read(&mut bytes), Ok(count) if count > 0) {}
}

/// Which of `descriptors` have something to read, waiting at most `timeout`. None of them when a
/// signal interrupts.
fn readable<const N: usize>(descriptors: [RawFd; N], timeout: Option<Duration>) -> [bool; N] {
    // SAFETY: fd_set is plain data, emptied before use.
    let mut set: libc::fd_set = unsafe { std::mem::zeroed() };
    let mut highest = 0;
    // SAFETY: every descriptor is open and far below FD_SETSIZE in this short-lived command.
    unsafe {
        libc::FD_ZERO(&mut set);
        for descriptor in descriptors {
            libc::FD_SET(descriptor, &mut set);
            highest = highest.max(descriptor);
        }
    }
    let mut limit = timeout.map(|timeout| libc::timeval {
        tv_sec: timeout.as_secs() as libc::time_t,
        tv_usec: timeout.subsec_micros() as libc::suseconds_t,
    });
    // SAFETY: a filled set, and a timeout that outlives the call or none.
    let ready = unsafe {
        libc::select(
            highest + 1,
            &mut set,
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            limit
                .as_mut()
                .map_or(std::ptr::null_mut(), std::ptr::from_mut),
        )
    };
    // SAFETY: the set select filled in.
    descriptors.map(|descriptor| ready > 0 && unsafe { libc::FD_ISSET(descriptor, &set) })
}

/// Whether the bytes of one read ask to quit: q, Control-C, or Esc on its own. The arrow and
/// function keys, which a terminal also sends when its wheel turns, start with the same byte as
/// Esc and are skipped.
pub fn quits(bytes: &[u8]) -> bool {
    let mut rest = bytes;
    while let Some((&first, after)) = rest.split_first() {
        rest = after;
        match first {
            b'q' | 0x03 => return true,
            0x1b => match after.split_first() {
                None | Some((0x1b, _)) => return true,
                // A control or single-shift sequence ends at its first byte from @ to ~.
                Some((b'[' | b'O', sequence)) => {
                    let end = sequence.iter().position(|b| (0x40..=0x7e).contains(b));
                    rest = end.map_or(&[], |end| &sequence[end + 1..]);
                }
                // Another key held with Alt.
                Some((_, after)) => rest = after,
            },
            _ => {}
        }
    }
    false
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn q_escape_and_control_c_quit() {
        for keys in [b"q".as_slice(), b"\x1b", b"\x03", b"abq", b"\x1b[Bq"] {
            assert!(quits(keys), "{keys:?}");
        }
        for keys in [
            b"".as_slice(),
            b"a\r\n",
            b"Q",
            // Arrow up, F1, page down with a modifier, Alt-q.
            b"\x1b[A",
            b"\x1bOP",
            b"\x1b[6;5~",
            b"\x1bq",
            b"\x1b[A\x1b[A",
        ] {
            assert!(!quits(keys), "{keys:?}");
        }
    }
}
