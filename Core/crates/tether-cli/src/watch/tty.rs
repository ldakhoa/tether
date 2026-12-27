//! What `tether watch` adds to the [`Terminal`]: asking whether it shows images.

use std::io;
use std::time::{Duration, Instant};

pub use tether_fleet_client::tty::{Terminal, quits};

use super::input;
use super::kitty::{self, Answer, Window};
use super::{Event, Screen};

/// How long a terminal has to answer the graphics query.
const QUERY_TIMEOUT: Duration = Duration::from_secs(1);

/// Sends the graphics query, asking about files too with `probes` and about mouse reports in
/// pixels with `pixels`, and reads the reply: the answer, and whether the terminal reports
/// the mouse in pixels. `Err` is the exit status when a signal ended the wait.
pub fn detect(
    terminal: &mut Terminal,
    probes: Option<kitty::Probes>,
    pixels: bool,
) -> Result<(Answer, bool), i32> {
    let also = if pixels { input::PIXELS_QUERY } else { b"" };
    if terminal.write(&kitty::query(probes, also)).is_err() {
        return Ok((Answer::Unanswered, false));
    }
    let deadline = Instant::now() + QUERY_TIMEOUT;
    let mut reply = Vec::new();
    loop {
        let left = deadline.saturating_duration_since(Instant::now());
        if left.is_zero() {
            return Ok((Answer::Unanswered, false));
        }
        match terminal.wait(left) {
            // The terminal went away, or a signal asked to stop.
            Event::Stop(code) => return Err(code),
            Event::Input(bytes) => reply.extend_from_slice(&bytes),
            Event::Resized | Event::Woke => continue,
        }
        // The device attributes reply comes last, so the rest has arrived by then.
        match kitty::answer(&reply) {
            Answer::Unanswered => {}
            answer => return Ok((answer, pixels && input::knows_pixels(&reply))),
        }
    }
}

impl Screen for Terminal {
    fn window(&mut self) -> Window {
        Terminal::window(self)
    }

    fn write(&mut self, bytes: &[u8]) -> io::Result<()> {
        Terminal::write(self, bytes)
    }

    fn wait(&mut self, timeout: Duration) -> Event {
        Terminal::wait(self, timeout)
    }

    fn discard_input(&mut self) {
        Terminal::discard_input(self);
    }
}
