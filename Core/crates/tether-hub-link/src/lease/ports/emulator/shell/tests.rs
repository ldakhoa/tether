//! The shell of an emulator, against an adb daemon made for the test.

use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

use super::*;

/// What a command does after it started.
#[derive(Clone, Copy, PartialEq)]
enum Does {
    /// Prints on both outputs and ends with status 7.
    Print,
    /// Prints what it reads and ends when its input ends.
    Echo,
    /// Runs until something kills it.
    Stay,
    /// Goes away with the whole daemon.
    Restart,
    /// Never answers that it started.
    Silent,
}

struct Daemon {
    does: Does,
    services: Mutex<Vec<String>>,
    /// Whether a process of the command still runs.
    runs: AtomicBool,
    /// How often it was asked to kill, and whether it does.
    kills: AtomicUsize,
    obeys: bool,
}

struct Dial(Arc<Daemon>);

#[async_trait::async_trait]
impl AdbDial for Dial {
    async fn dial(&self) -> Option<AdbSocket> {
        let (ours, theirs) = tokio::io::duplex(1 << 20);
        tokio::spawn(self.0.clone().serve(theirs));
        Some(AdbSocket {
            socket: Box::new(ours),
            max_payload: MAX_PAYLOAD,
            banner: Vec::new(),
        })
    }
}

fn piece(kind: u8, bytes: &[u8]) -> Vec<u8> {
    let mut piece = vec![kind];
    piece.extend((bytes.len() as u32).to_le_bytes());
    piece.extend(bytes);
    piece
}

impl Daemon {
    async fn serve(self: Arc<Self>, mut socket: DuplexStream) {
        /// The daemon's own number of the one stream a connection has here.
        const OWN: u32 = 9;
        let mut input = Vec::new();
        while let Ok(packet) = Packet::read(&mut socket).await {
            let theirs = packet.from;
            let write = |payload: Vec<u8>| Packet {
                payload,
                ..Packet::new(WRITE, OWN, theirs)
            };
            let mut answers = Vec::new();
            match packet.command {
                OPEN => {
                    let service = String::from_utf8(packet.payload).unwrap();
                    self.services.lock().unwrap().push(service.clone());
                    if service.starts_with("exec:") {
                        self.kills.fetch_add(1, Ordering::SeqCst);
                        if self.obeys {
                            self.runs.store(false, Ordering::SeqCst);
                        }
                        let reply = if self.obeys { "gone\ngone\n" } else { "gone\n" };
                        answers.push(Packet::new(OKAY, OWN, theirs));
                        answers.push(write(reply.into()));
                        answers.push(Packet::new(CLOSE, OWN, theirs));
                    } else {
                        self.runs.store(true, Ordering::SeqCst);
                        if self.does != Does::Silent {
                            answers.push(Packet::new(OKAY, OWN, theirs));
                        }
                        match self.does {
                            Does::Print => {
                                let mut all = piece(STDOUT, b"\0out\r\n");
                                all.extend(piece(STDERR, b"\xfferr"));
                                all.extend(piece(EXIT, &[7]));
                                answers.push(write(all));
                                self.runs.store(false, Ordering::SeqCst);
                            }
                            Does::Restart => {
                                answers.push(write(piece(STDOUT, b"bye")));
                            }
                            _ => {}
                        }
                    }
                }
                WRITE => {
                    answers.push(Packet::new(OKAY, OWN, theirs));
                    input.extend(packet.payload);
                    let closed = input.ends_with(&piece(CLOSE_STDIN, b""));
                    if self.does == Does::Echo && closed {
                        let mut all = std::mem::take(&mut input);
                        all.truncate(all.len() - 5);
                        // The same framing goes back with another kind.
                        let mut at = 0;
                        while at < all.len() {
                            assert_eq!(all[at], STDIN);
                            all[at] = STDOUT;
                            let length = all[at + 1..at + 5].try_into().unwrap();
                            at += 5 + u32::from_le_bytes(length) as usize;
                        }
                        // As a real daemon, it waits for each write to be taken.
                        all.extend(piece(EXIT, &[0]));
                        for payload in all.chunks(STREAM_BUFFER) {
                            write(payload.to_vec()).write(&mut socket).await.unwrap();
                            while Packet::read(&mut socket).await.unwrap().command != OKAY {}
                        }
                    }
                }
                _ => {}
            }
            let restarts = self.does == Does::Restart && packet.command == OKAY;
            for answer in answers {
                if answer.write(&mut socket).await.is_err() {
                    return;
                }
            }
            if restarts {
                return;
            }
        }
    }
}

fn daemon(does: Does, obeys: bool) -> (Shell, Arc<Daemon>) {
    let daemon = Arc::new(Daemon {
        does,
        services: Mutex::default(),
        runs: AtomicBool::new(false),
        kills: AtomicUsize::new(0),
        obeys,
    });
    let shell = Shell {
        dial: Arc::new(Dial(daemon.clone())),
    };
    (shell, daemon)
}

fn command(words: &[&str], input: Vec<u8>) -> Command {
    Command {
        words: words.iter().map(|word| (*word).into()).collect(),
        input,
        limit: Duration::from_secs(60),
    }
}

/// Run a command to its end, and give its result with all it printed.
async fn run(shell: &Shell, command: Command) -> (Result<u8, Code>, Vec<u8>, Vec<u8>) {
    let cancel = CancellationToken::new();
    let (output, mut printed) = mpsc::channel(4);
    let running = shell.start(command, &cancel).await.unwrap();
    let finish = async {
        let result = running.finish(&output, &cancel).await;
        drop(output);
        result
    };
    let collect = async {
        let (mut stdout, mut stderr) = (Vec::new(), Vec::new());
        while let Some(piece) = printed.recv().await {
            match piece {
                Output::Stdout(bytes) => stdout.extend(bytes),
                Output::Stderr(bytes) => stderr.extend(bytes),
                Output::Started => panic!("the shell does not say so itself"),
            }
        }
        (stdout, stderr)
    };
    let (result, (stdout, stderr)) = tokio::join!(finish, collect);
    (result, stdout, stderr)
}

#[test]
fn every_word_stays_one_word_of_the_guests_shell() {
    let words = ["echo", "a b", "it's", "$(reboot)", "`x`;y&&z", "", "-c\nls"];
    let words: Vec<String> = words.map(Into::into).into();
    assert_eq!(
        service("1f", &words),
        "shell,v2,raw:export TETHER_RUN=1f; 'echo' 'a b' 'it'\\''s' '$(reboot)' '`x`;y&&z' '' \
         '-c\nls'"
    );
}

#[test]
fn a_real_shell_reads_the_words_as_they_were() {
    let words = [
        "printf", "%s|", "a b", "it's", "$HOME", "`id`", "x;y", "", "*",
    ];
    let words: Vec<String> = words.map(Into::into).into();
    let service = service("1f", &words);
    let line = service.strip_prefix("shell,v2,raw:").unwrap();
    let printed = std::process::Command::new("/bin/sh")
        .args(["-c", line])
        .output()
        .unwrap();
    assert_eq!(printed.stdout, b"a b|it's|$HOME|`id`|x;y||*|");
}

/// The script reads `/proc`, so only Linux can run it.
#[cfg(target_os = "linux")]
#[test]
fn the_script_kills_what_has_the_mark_and_nothing_else() {
    let start = |mark: &str| {
        std::process::Command::new("/bin/sleep")
            .arg("600")
            .env(MARK, mark)
            .spawn()
            .unwrap()
    };
    let mark = random_name();
    let mut marked = start(&mark);
    let mut other = start("another");
    let service = ending(&mark);
    let printed = std::process::Command::new("/bin/sh")
        .args(["-c", service.strip_prefix("exec:").unwrap()])
        .output()
        .unwrap();
    let other_runs = other.try_wait().unwrap().is_none();
    other.kill().unwrap();
    other.wait().unwrap();
    assert!(!marked.wait().unwrap().success());
    assert!(other_runs);
    let printed = String::from_utf8(printed.stdout).unwrap();
    assert!(printed.lines().any(|line| line == GONE), "{printed}");
}

#[tokio::test(start_paused = true)]
async fn both_outputs_arrive_byte_for_byte_with_the_status() {
    let (shell, daemon) = daemon(Does::Print, true);
    let (result, stdout, stderr) = run(&shell, command(&["id"], Vec::new())).await;
    assert_eq!(result, Ok(7));
    assert_eq!(stdout, b"\0out\r\n");
    assert_eq!(stderr, b"\xfferr");
    assert_eq!(daemon.kills.load(Ordering::SeqCst), 0);
    let services = daemon.services.lock().unwrap();
    assert!(services[0].ends_with("; 'id'\0"), "{services:?}");
}

#[tokio::test(start_paused = true)]
async fn a_command_reads_its_input_to_the_end() {
    let (shell, _daemon) = daemon(Does::Echo, true);
    let input: Vec<u8> = (0..300_000u32).map(|at| (at % 251) as u8).collect();
    let (result, stdout, _) = run(&shell, command(&["cat"], input.clone())).await;
    assert_eq!(result, Ok(0));
    assert!(stdout == input);
}

#[tokio::test(start_paused = true)]
async fn the_time_limit_ends_the_command_in_the_guest() {
    let (shell, daemon) = daemon(Does::Stay, true);
    let (result, ..) = run(&shell, command(&["sleep", "600"], Vec::new())).await;
    assert_eq!(result, Err(Code::CommandTimedOut));
    assert!(!daemon.runs.load(Ordering::SeqCst));
    // The same command is what it kills.
    let services = daemon.services.lock().unwrap();
    let mark = services[0]
        .split_once(&format!("{MARK}="))
        .and_then(|(_, rest)| rest.split_once(';'))
        .unwrap()
        .0;
    assert_eq!(services[1], format!("{}\0", ending(mark)));
}

#[tokio::test(start_paused = true)]
async fn a_command_that_may_go_on_is_not_called_ended() {
    let (shell, daemon) = daemon(Does::Stay, false);
    let (result, ..) = run(&shell, command(&["sleep", "600"], Vec::new())).await;
    assert_eq!(result, Err(Code::CommandUnsure));
    assert_eq!(daemon.kills.load(Ordering::SeqCst), 1);
}

#[tokio::test(start_paused = true)]
async fn the_end_of_the_hold_and_a_reader_that_left_end_the_command() {
    let (shell, daemon) = daemon(Does::Stay, true);
    let cancel = CancellationToken::new();
    let (output, _printed) = mpsc::channel(4);
    let running = shell
        .start(command(&["sleep"], Vec::new()), &cancel)
        .await
        .unwrap();
    cancel.cancel();
    assert_eq!(running.finish(&output, &cancel).await, Err(Code::Ended));
    assert!(!daemon.runs.load(Ordering::SeqCst));

    let (shell, daemon) = self::daemon(Does::Print, true);
    let (output, printed) = mpsc::channel(4);
    drop(printed);
    let cancel = CancellationToken::new();
    let running = shell
        .start(command(&["yes"], Vec::new()), &cancel)
        .await
        .unwrap();
    assert_eq!(running.finish(&output, &cancel).await, Err(Code::Ended));
    assert_eq!(daemon.kills.load(Ordering::SeqCst), 1);
}

#[tokio::test(start_paused = true)]
async fn a_command_that_takes_the_daemon_with_it_has_no_status() {
    let (shell, _daemon) = daemon(Does::Restart, true);
    let (result, stdout, _) = run(&shell, command(&["reboot"], Vec::new())).await;
    assert_eq!(result, Err(Code::CommandLost));
    assert_eq!(stdout, b"bye");
}

#[tokio::test(start_paused = true)]
async fn a_command_that_did_not_answer_is_ended_too() {
    let (shell, daemon) = daemon(Does::Silent, true);
    let cancel = CancellationToken::new();
    let started = shell.start(command(&["ls"], Vec::new()), &cancel).await;
    assert_eq!(started.err(), Some(Code::DeviceFailed));
    assert!(!daemon.runs.load(Ordering::SeqCst));
    cancel.cancel();
    let started = shell.start(command(&["ls"], Vec::new()), &cancel).await;
    assert_eq!(started.err(), Some(Code::Ended));
}

#[tokio::test(start_paused = true)]
async fn a_command_the_daemon_cannot_take_whole_is_refused() {
    let (shell, daemon) = daemon(Does::Print, true);
    // Each of these takes four characters once it is quoted.
    let word = "'".repeat(super::super::super::super::commands::MAX_COMMAND_BYTES - 2);
    let cancel = CancellationToken::new();
    let started = shell
        .start(command(&["x", &word], Vec::new()), &cancel)
        .await;
    assert_eq!(started.err(), Some(Code::InvalidRequest));
    assert!(daemon.services.lock().unwrap().is_empty());
}
