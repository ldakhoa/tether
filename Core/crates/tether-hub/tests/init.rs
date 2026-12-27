//! `tether-hub init` as a program: without a terminal what it needs, what it writes, and that a
//! hub then starts from it; and at a terminal what it asks.

use std::fs::File;
use std::io::{ErrorKind, Read, Write};
use std::os::unix::fs::PermissionsExt;
use std::path::Path;
use std::process::{Child, Command, Output, Stdio};
use std::time::{Duration, Instant};

use rustix::fs::{Mode, OFlags, fcntl_getfl, fcntl_setfl, open};
use rustix::pty::{OpenptFlags, grantpt, openpt, ptsname, unlockpt};

const PASSWORD: &str = "a password of tests";

/// A program at a pseudo terminal, and what it has shown so far.
struct Attended {
    child: Child,
    master: File,
    log: String,
    /// Where the next question is looked for.
    seen: usize,
}

impl Attended {
    fn start(home: &Path, words: &[&str]) -> Self {
        let master = openpt(OpenptFlags::RDWR | OpenptFlags::NOCTTY).unwrap();
        grantpt(&master).unwrap();
        unlockpt(&master).unwrap();
        let name = ptsname(&master, Vec::new()).unwrap();
        let flags = OFlags::RDWR | OFlags::NOCTTY | OFlags::CLOEXEC;
        let slave = File::from(open(name.as_c_str(), flags, Mode::empty()).unwrap());
        fcntl_setfl(&master, fcntl_getfl(&master).unwrap() | OFlags::NONBLOCK).unwrap();
        let child = Command::new(env!("CARGO_BIN_EXE_tether-hub"))
            .args(words)
            .env_clear()
            .env("HOME", home)
            .stdin(slave.try_clone().unwrap())
            .stdout(slave.try_clone().unwrap())
            .stderr(slave)
            .spawn()
            .unwrap();
        Self {
            child,
            master: master.into(),
            log: String::new(),
            seen: 0,
        }
    }

    /// Reads what there is, or waits a moment. The exit status, once it has one.
    fn read(&mut self, started: Instant) -> Option<Option<i32>> {
        let mut bytes = [0; 4096];
        match self.master.read(&mut bytes) {
            Ok(count) if count > 0 => {
                self.log.push_str(&String::from_utf8_lossy(&bytes[..count]));
            }
            Err(error)
                if error.kind() != ErrorKind::WouldBlock
                    && error.raw_os_error() != Some(rustix::io::Errno::IO.raw_os_error()) =>
            {
                panic!("{error}")
            }
            _ => {
                if let Some(status) = self.child.try_wait().unwrap() {
                    return Some(status.code());
                }
                std::thread::sleep(Duration::from_millis(10));
            }
        }
        if started.elapsed() > Duration::from_secs(60) {
            let _ = self.child.kill();
            let _ = self.child.wait();
            panic!("init timed out: {}", self.log);
        }
        None
    }

    /// Waits for the next question, which must be `question`.
    fn asked(&mut self, question: &str) {
        let started = Instant::now();
        loop {
            if let Some(at) = self.log[self.seen..].find(question) {
                self.seen += at + question.len();
                return;
            }
            if let Some(status) = self.read(started) {
                panic!("ended with {status:?} before “{question}”: {}", self.log);
            }
        }
    }

    fn answer(&mut self, question: &str, keys: &str) {
        self.asked(question);
        self.master.write_all(keys.as_bytes()).unwrap();
    }

    /// The exit status, none when a signal ended it, and all it showed.
    fn end(mut self) -> (Option<i32>, String) {
        let started = Instant::now();
        loop {
            if let Some(status) = self.read(started) {
                return (status, self.log);
            }
        }
    }
}

#[test]
fn at_a_terminal_it_asks_one_question_at_a_time_and_shows_the_command() {
    let home = tempfile::tempdir().unwrap();
    let state = home.path().join(".local/state/tether-hub");
    let mut init = Attended::start(home.path(), &["init"]);
    init.answer("Choose 1, 2 or 3 [1]: ", "\n");
    init.answer("as a service, now and at every login? [y/N] ", "\n");
    init.answer("Email of the first administrator: ", "ana@example.com\n");
    init.answer(
        "Password (at least 8 characters): ",
        &format!("{PASSWORD}\n"),
    );
    init.answer("The same password again: ", &format!("{PASSWORD}\n"));
    init.asked("The same as one command:");
    init.asked("tether-hub init --admin-email ana@example.com --admin-password-file <file> --yes");
    assert!(!state.exists());
    init.answer("Go ahead? [y/N] ", "y\n");
    let (status, log) = init.end();
    assert_eq!(status, Some(0), "{log}");
    assert!(!log.contains(PASSWORD), "{log}");
    assert!(state.join("settings.json").exists());
}

#[test]
fn the_end_of_input_or_control_c_at_a_question_leaves_nothing() {
    let home = tempfile::tempdir().unwrap();
    let state = home.path().join(".local/state/tether-hub");

    // The end of input, at a line that is shown.
    let mut init = Attended::start(home.path(), &["init"]);
    init.answer("Choose 1, 2 or 3 [1]: ", "\u{4}");
    let (status, log) = init.end();
    assert_eq!(status, Some(1), "{log}");
    assert!(log.contains("Nothing was changed."), "{log}");
    assert!(!state.exists());

    // Control-C while the password is typed, which the program reads itself.
    let mut init = Attended::start(home.path(), &["init"]);
    init.answer("Choose 1, 2 or 3 [1]: ", "\n");
    init.answer("at every login? [y/N] ", "n\n");
    init.answer("Email of the first administrator: ", "ana@example.com\n");
    init.answer("Password (at least 8 characters): ", "secr\u{3}");
    let (status, log) = init.end();
    assert_eq!(status, Some(1), "{log}");
    assert!(log.contains("Nothing was changed."), "{log}");
    assert!(!state.exists());

    // Control-C at any other question ends the program by its signal. This terminal is not the
    // program's controlling one, so the signal is sent as the terminal would send it.
    let mut init = Attended::start(home.path(), &["init"]);
    init.asked("Choose 1, 2 or 3 [1]: ");
    // SAFETY: the process is this test's own child, which it has not waited for.
    assert_eq!(
        unsafe { libc::kill(init.child.id() as i32, libc::SIGINT) },
        0
    );
    let (status, log) = init.end();
    assert_eq!(status, None, "{log}");
    assert!(!state.exists());
}

fn hub(home: &Path, words: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_tether-hub"))
        .args(words)
        .env_clear()
        .env("HOME", home)
        .stdin(Stdio::null())
        .output()
        .unwrap()
}

fn text(bytes: &[u8]) -> String {
    String::from_utf8(bytes.to_vec()).unwrap()
}

#[test]
fn it_needs_its_options_without_a_terminal_and_leaves_a_hub_that_passes_its_checks() {
    let home = tempfile::tempdir().unwrap();
    let state = home.path().join(".local/state/tether-hub");

    let ran = hub(home.path(), &["init"]);
    assert_eq!(ran.status.code(), Some(2));
    let error = text(&ran.stderr);
    for option in ["--admin-email", "--admin-password-file", "--yes"] {
        assert!(error.contains(option), "{error}");
    }
    assert!(!state.exists());

    // There is no option for the password itself.
    let ran = hub(home.path(), &["init", "--admin-password", PASSWORD]);
    assert_eq!(ran.status.code(), Some(2));
    assert!(!text(&ran.stderr).contains(PASSWORD));

    let file = home.path().join("password");
    std::fs::write(&file, format!("{PASSWORD}\n")).unwrap();
    std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o600)).unwrap();
    let words = [
        "init",
        "--admin-email",
        "ana@example.com",
        "--admin-password-file",
        file.to_str().unwrap(),
        "--public-origin",
        "https://fleet.example.com",
        "--listen",
        "127.0.0.1:0",
        "--yes",
    ];
    let ran = hub(home.path(), &words);
    let out = text(&ran.stdout);
    assert!(ran.status.success(), "{out}{}", text(&ran.stderr));
    // The default folder needs no option in what comes next.
    assert!(out.contains("tether-hub serve\n"), "{out}");
    assert!(out.contains("tether-hub host add <name>\n"), "{out}");
    assert!(!out.contains(PASSWORD));
    let mode = |path: &Path| std::fs::metadata(path).unwrap().permissions().mode() & 0o777;
    assert_eq!(mode(&state), 0o700);
    assert_eq!(mode(&state.join("settings.json")), 0o600);

    let checked = hub(home.path(), &["config", "check"]);
    assert!(checked.status.success(), "{}", text(&checked.stderr));
    let origin = hub(home.path(), &["config", "get", "public-origin"]);
    assert!(text(&origin.stdout).contains("https://fleet.example.com"));
    // The link of a new Mac names the address already, before the hub has run.
    let added = hub(home.path(), &["host", "add", "Studio"]);
    let added = text(&added.stdout);
    for program in ["tether", "tether-fleet"] {
        let command = format!("  {program} join 'https://fleet.example.com/join-mac#");
        assert!(added.contains(&command), "{added}");
    }

    let again = hub(home.path(), &words);
    assert_eq!(again.status.code(), Some(1));
    assert!(text(&again.stderr).contains("set up already"));
}
