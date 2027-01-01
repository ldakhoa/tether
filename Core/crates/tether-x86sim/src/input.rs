//! Live touches, keys and buttons: one line of text each on a socket in the phone's folder, as
//! x86sim's documentation describes it (`docs/protocols/SIMHID.md`). A touch is there in well under
//! a millisecond, where a launcher command first has to start a program.
use std::fmt::Write as _;
use std::path::{Path, PathBuf};
use std::time::Duration;

use tether_core::model::{DeviceResult, HidKey, KeyPhase, Point, Size, TouchPhase, TouchPoint};
use tokio::io::AsyncWriteExt;
use tokio::net::UnixStream;
use tokio::sync::Mutex;

use crate::failure;

const ANSWERS_WITHIN: Duration = Duration::from_millis(500);
/// A touch that begins this close to a border, as a part of the display's width, came from
/// outside the display: the system's own gestures, such as going home, start that way.
const BORDER: f64 = 0.04;

pub struct Input {
    socket: PathBuf,
    state: Mutex<State>,
}

#[derive(Default)]
struct State {
    stream: Option<UnixStream>,
    fingers: Fingers,
}

impl Input {
    /// The input of the phone in `folder`.
    pub fn of(folder: &Path) -> Self {
        Self {
            socket: folder.join("data/simhid.sock"),
            state: Mutex::default(),
        }
    }

    /// Sends one command.
    pub async fn send(&self, line: &str) -> DeviceResult<()> {
        let mut state = self.state.lock().await;
        self.write(&mut state, format!("{line}\n")).await
    }

    /// The fingers whose state changed, on a display of `size` points.
    pub async fn touches(&self, touches: &[TouchPoint], size: Size) -> DeviceResult<()> {
        let mut state = self.state.lock().await;
        let lines = state.fingers.lines(touches, size);
        if lines.is_empty() {
            return Ok(());
        }
        let sent = self.write(&mut state, lines).await;
        if sent.is_err() {
            state.fingers = Fingers::default();
        }
        sent
    }

    pub async fn key(&self, key: HidKey, phase: KeyPhase) -> DeviceResult<()> {
        let phase = match phase {
            KeyPhase::Down => "down",
            KeyPhase::Up => "up",
        };
        self.send(&format!("key {phase} {}", key.0)).await
    }

    async fn write(&self, state: &mut State, lines: String) -> DeviceResult<()> {
        // The simulator may have started again since the last command.
        for _ in 0..2 {
            if state.stream.is_none() {
                state.stream = Some(self.connect().await?);
            }
            if let Some(stream) = &mut state.stream {
                let written = stream.write_all(lines.as_bytes());
                if let Ok(Ok(())) = tokio::time::timeout(ANSWERS_WITHIN, written).await {
                    return Ok(());
                }
            }
            state.stream = None;
        }
        Err(failure("The simulator takes no input."))
    }

    async fn connect(&self) -> DeviceResult<UnixStream> {
        // A path that is too long for a socket is a link to a shorter one.
        let socket = tokio::fs::canonicalize(&self.socket)
            .await
            .unwrap_or_else(|_| self.socket.clone());
        UnixStream::connect(socket)
            .await
            .map_err(|_| failure("The simulator takes no input."))
    }
}

/// The fingers on the display. The simulator takes one or two and calls both by one command, so a
/// second finger ends the touch of the first and begins one with both.
#[derive(Default)]
struct Fingers {
    down: Vec<(u8, Place)>,
    told: Told,
}

/// A part of the display's width and height.
type Place = (f64, f64);

#[derive(Default, Clone, Copy, PartialEq, Eq)]
enum Told {
    #[default]
    Nothing,
    One,
    Two,
    /// One of two fingers left. The other one no longer counts.
    Over,
}

impl Fingers {
    fn lines(&mut self, touches: &[TouchPoint], size: Size) -> String {
        let mut lines = String::new();
        let place = |at: Point| {
            (
                (at.x / size.width).clamp(0.0, 1.0),
                (at.y / size.height).clamp(0.0, 1.0),
            )
        };
        let (mut moved, mut left) = (false, false);
        for touch in touches {
            let finger = touch.finger;
            let known = self.down.iter().position(|(id, _)| *id == finger);
            match (touch.phase, known) {
                (TouchPhase::Began, known) => {
                    if known.is_some() {
                        // Its end got lost.
                        self.say("up", &mut lines);
                        *self = Self::default();
                    }
                    if self.down.len() < 2 && self.told != Told::Over {
                        if self.told == Told::One {
                            self.say("up", &mut lines);
                        }
                        self.down.push((finger, place(touch.location)));
                        self.told = Told::Nothing;
                    }
                }
                (_, None) => {}
                (phase, Some(index)) => {
                    self.down[index].1 = place(touch.location);
                    moved |= phase == TouchPhase::Moved;
                    left |= phase != TouchPhase::Moved;
                }
            }
        }
        if self.told == Told::Nothing && !self.down.is_empty() {
            self.told = if self.down.len() == 2 {
                Told::Two
            } else {
                Told::One
            };
            self.say("down", &mut lines);
            if self.told == Told::One
                && let Some(edge) = edge(self.down[0].1, size)
            {
                lines.insert_str(lines.len() - 1, &format!(" {edge}"));
            }
        } else if moved {
            self.say("move", &mut lines);
        }
        if left {
            self.say("up", &mut lines);
            self.down.retain(|(id, _)| {
                !touches.iter().any(|touch| {
                    touch.finger == *id
                        && matches!(touch.phase, TouchPhase::Ended | TouchPhase::Cancelled)
                })
            });
            self.told = if self.down.is_empty() {
                Told::Nothing
            } else {
                Told::Over
            };
        }
        lines
    }

    fn say(&self, phase: &str, lines: &mut String) {
        let _ = match (self.told, &self.down[..]) {
            (Told::One, [(_, (x, y)), ..]) => writeln!(lines, "touch {phase} {x:.5} {y:.5}"),
            (Told::Two, [(_, (x, y)), (_, (x2, y2)), ..]) => {
                writeln!(lines, "touch2 {phase} {x:.5} {y:.5} {x2:.5} {y2:.5}")
            }
            _ => Ok(()),
        };
    }
}

/// The border of the display a touch came over.
fn edge((x, y): Place, size: Size) -> Option<&'static str> {
    let border = BORDER * size.width / size.height;
    if y >= 1.0 - border {
        Some("bottom")
    } else if y <= border {
        Some("top")
    } else if x <= BORDER {
        Some("left")
    } else if x >= 1.0 - BORDER {
        Some("right")
    } else {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::io::{AsyncBufReadExt, BufReader};
    use tokio::net::UnixListener;

    const SIZE: Size = Size::new(400.0, 800.0);

    fn touch(finger: u8, phase: TouchPhase, x: f64, y: f64) -> TouchPoint {
        TouchPoint {
            finger,
            phase,
            location: Point::new(x, y),
        }
    }

    use TouchPhase::{Began, Cancelled, Ended, Moved};

    #[test]
    fn one_finger_begins_moves_and_ends() {
        let mut fingers = Fingers::default();
        assert_eq!(
            fingers.lines(&[touch(0, Began, 200.0, 400.0)], SIZE),
            "touch down 0.50000 0.50000\n"
        );
        assert_eq!(
            fingers.lines(&[touch(0, Moved, 100.0, 400.0)], SIZE),
            "touch move 0.25000 0.50000\n"
        );
        assert_eq!(
            fingers.lines(&[touch(0, Cancelled, 100.0, 900.0)], SIZE),
            "touch up 0.25000 1.00000\n"
        );
        assert_eq!(fingers.lines(&[touch(0, Moved, 1.0, 1.0)], SIZE), "");
    }

    #[test]
    fn a_touch_from_outside_names_its_border() {
        for (x, y, border) in [
            (200.0, 799.0, "bottom"),
            (390.0, 1.0, "top"),
            (2.0, 400.0, "left"),
            (399.0, 400.0, "right"),
        ] {
            let line = Fingers::default().lines(&[touch(0, Began, x, y)], SIZE);
            assert!(line.ends_with(&format!(" {border}\n")), "{line}");
        }
    }

    #[test]
    fn two_fingers_are_one_touch_until_one_of_them_leaves() {
        let mut fingers = Fingers::default();
        fingers.lines(&[touch(0, Began, 100.0, 400.0)], SIZE);
        assert_eq!(
            fingers.lines(&[touch(1, Began, 300.0, 400.0)], SIZE),
            "touch up 0.25000 0.50000\ntouch2 down 0.25000 0.50000 0.75000 0.50000\n"
        );
        assert_eq!(
            fingers.lines(
                &[touch(0, Moved, 40.0, 400.0), touch(1, Moved, 360.0, 400.0)],
                SIZE
            ),
            "touch2 move 0.10000 0.50000 0.90000 0.50000\n"
        );
        assert_eq!(
            fingers.lines(&[touch(1, Ended, 360.0, 400.0)], SIZE),
            "touch2 up 0.10000 0.50000 0.90000 0.50000\n"
        );
        assert_eq!(fingers.lines(&[touch(0, Moved, 80.0, 400.0)], SIZE), "");
        assert_eq!(fingers.lines(&[touch(0, Ended, 80.0, 400.0)], SIZE), "");
        assert!(
            fingers
                .lines(&[touch(0, Began, 80.0, 400.0)], SIZE)
                .starts_with("touch down")
        );
    }

    #[test]
    fn a_pinch_begins_with_both_fingers_and_a_lost_end_is_made_up() {
        let mut fingers = Fingers::default();
        let both = [touch(0, Began, 100.0, 400.0), touch(1, Began, 300.0, 400.0)];
        assert_eq!(
            fingers.lines(&both, SIZE),
            "touch2 down 0.25000 0.50000 0.75000 0.50000\n"
        );
        assert_eq!(
            fingers.lines(&[touch(0, Began, 200.0, 400.0)], SIZE),
            "touch2 up 0.25000 0.50000 0.75000 0.50000\ntouch down 0.50000 0.50000\n"
        );
    }

    #[tokio::test]
    async fn finds_the_socket_again_after_the_simulator_restarted() {
        let folder = tempfile::tempdir().unwrap();
        std::fs::create_dir(folder.path().join("data")).unwrap();
        let socket = folder.path().join("data/simhid.sock");
        let input = Input::of(folder.path());
        assert!(input.send("shake").await.is_err());

        for _ in 0..2 {
            let _ = std::fs::remove_file(&socket);
            let listener = UnixListener::bind(&socket).unwrap();
            let heard = tokio::spawn(async move {
                let (stream, _) = listener.accept().await.unwrap();
                BufReader::new(stream).lines().next_line().await.unwrap()
            });
            // The first line after a restart can still go to the old connection.
            tokio::time::sleep(Duration::from_millis(20)).await;
            input.key(HidKey(4), KeyPhase::Down).await.unwrap();
            assert_eq!(heard.await.unwrap().as_deref(), Some("key down 4"));
        }
    }
}
