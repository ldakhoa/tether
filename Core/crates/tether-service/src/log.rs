//! A service's log on macOS. launchd never rotates the files it is given and keeps them open, so
//! a program started with `--log-file` writes its own: its standard output and error, and those
//! of every process it starts, go through one pipe to one writer that keeps the file under a
//! size limit with one older file beside it. Both are private to the user.
//!
//! Linux services write to the journal instead, which has its own limits.

use std::fs::{self, File, OpenOptions};
use std::io::{self, BufRead, BufReader, Read, Seek, SeekFrom, Write};
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

/// The most a log file holds before it becomes the older file.
pub const LIMIT: u64 = 10 * 1024 * 1024;
/// The longest line written as one; a longer one is split.
const LINE_LIMIT: usize = 16 * 1024;
/// What the first line of each start says, so `status` can tell which version runs.
pub const STARTED: &str = "tether-service: started ";

/// The older file beside `path`: `hub.log.1`.
pub fn older(path: &Path) -> PathBuf {
    let mut name = path.as_os_str().to_owned();
    name.push(".1");
    PathBuf::from(name)
}

/// A log file that stays under its limit.
pub struct RotatingLog {
    path: PathBuf,
    limit: u64,
    file: File,
    written: u64,
}

fn open_private(path: &Path) -> io::Result<File> {
    let file = OpenOptions::new()
        .create(true)
        .append(true)
        .mode(0o600)
        .custom_flags(libc::O_NOFOLLOW | libc::O_CLOEXEC)
        .open(path)?;
    if !file.metadata()?.is_file() {
        return Err(io::Error::other("the log is not a regular file"));
    }
    file.set_permissions(fs::Permissions::from_mode(0o600))?;
    Ok(file)
}

impl RotatingLog {
    /// Opens `path` to append, making its folder (0700) when missing.
    pub fn open(path: &Path, limit: u64) -> io::Result<Self> {
        if let Some(folder) = path.parent() {
            crate::files::private_folder(folder).map_err(io::Error::other)?;
        }
        let file = open_private(path)?;
        let written = file.metadata()?.len();
        Ok(Self {
            path: path.to_path_buf(),
            limit,
            file,
            written,
        })
    }

    /// Writes `bytes`, first moving the file aside when they would take it over the limit.
    pub fn write(&mut self, bytes: &[u8]) -> io::Result<()> {
        let bytes = if bytes.len() as u64 > self.limit {
            &bytes[bytes.len() - self.limit as usize..]
        } else {
            bytes
        };
        if self.written + bytes.len() as u64 > self.limit {
            self.rotate()?;
        }
        self.file.write_all(bytes)?;
        self.written += bytes.len() as u64;
        Ok(())
    }

    fn rotate(&mut self) -> io::Result<()> {
        fs::rename(&self.path, older(&self.path))?;
        self.file = open_private(&self.path)?;
        self.written = 0;
        Ok(())
    }

    /// Writes one line with the time in front of it.
    pub fn line(&mut self, text: &[u8]) -> io::Result<()> {
        let mut line = timestamp(SystemTime::now()).into_bytes();
        line.push(b' ');
        line.extend_from_slice(text);
        if line.last() != Some(&b'\n') {
            line.push(b'\n');
        }
        self.write(&line)
    }
}

/// `2026-12-22T09:30:00Z`, without a time library.
pub fn timestamp(time: SystemTime) -> String {
    let seconds = time
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs();
    let (days, rest) = (seconds / 86_400, seconds % 86_400);
    // Howard Hinnant's days-to-civil.
    let z = days as i64 + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = yoe + era * 400 + i64::from(month <= 2);
    format!(
        "{year:04}-{month:02}-{day:02}T{:02}:{:02}:{:02}Z",
        rest / 3600,
        rest % 3600 / 60,
        rest % 60
    )
}

/// Copies what `reader` gives into `log` line by line until every writer of it is gone.
pub fn pump(reader: impl Read, log: &mut RotatingLog) {
    let mut reader = BufReader::with_capacity(64 * 1024, reader);
    let mut line = Vec::with_capacity(1024);
    loop {
        line.clear();
        match reader
            .by_ref()
            .take(LINE_LIMIT as u64)
            .read_until(b'\n', &mut line)
        {
            Ok(0) => return,
            Ok(_) => {
                // A full disk must not stop the program: the line is lost, the next may fit.
                let _ = log.line(&line);
            }
            Err(error) if error.kind() == io::ErrorKind::Interrupted => {}
            Err(_) => return,
        }
    }
}

/// Takes `--log-file <path>` (or `--log-file=<path>`) out of `arguments`: the option a service's
/// program gets on macOS, where launchd keeps no log. The path must be absolute.
pub fn take_log_file(arguments: &mut Vec<String>) -> Result<Option<PathBuf>, String> {
    const OPTION: &str = "--log-file";
    let mut found = None;
    let mut index = 0;
    while index < arguments.len() {
        if arguments[index] == "--" {
            break;
        }
        let value = if arguments[index] == OPTION {
            if index + 1 >= arguments.len() {
                return Err(format!("{OPTION} needs a value."));
            }
            let value = arguments.remove(index + 1);
            arguments.remove(index);
            value
        } else if let Some(value) = arguments[index].strip_prefix("--log-file=") {
            let value = value.to_owned();
            arguments.remove(index);
            value
        } else {
            index += 1;
            continue;
        };
        if !value.starts_with('/') {
            return Err(format!("{OPTION} takes an absolute path, not “{value}”."));
        }
        found = Some(PathBuf::from(value));
    }
    Ok(found)
}

/// This process's standard output and error, sent to a log.
pub struct Capture {
    thread: Option<std::thread::JoinHandle<()>>,
}

/// Sends this process's standard output and error, and so those of every process it starts
/// afterwards, to `path` through one bounded writer. The first line names the program and its
/// version.
pub fn capture(path: &Path, program: &str, version: &str) -> io::Result<Capture> {
    let mut log = RotatingLog::open(path, LIMIT)?;
    log.line(format!("{STARTED}{program} {version} pid {}", std::process::id()).as_bytes())?;
    let mut ends = [0; 2];
    // SAFETY: `ends` has room for the two descriptors pipe writes.
    if unsafe { libc::pipe(ends.as_mut_ptr()) } != 0 {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: pipe just made both; each is owned once.
    let (read, write) = unsafe { (OwnedFd::from_raw_fd(ends[0]), OwnedFd::from_raw_fd(ends[1])) };
    // SAFETY: setting the close-on-exec flag of a descriptor this process owns.
    unsafe { libc::fcntl(read.as_raw_fd(), libc::F_SETFD, libc::FD_CLOEXEC) };
    let _ = io::stdout().flush();
    let _ = io::stderr().flush();
    for target in [libc::STDOUT_FILENO, libc::STDERR_FILENO] {
        // SAFETY: both descriptors are valid; dup2 replaces the target atomically.
        if unsafe { libc::dup2(write.as_raw_fd(), target) } < 0 {
            return Err(io::Error::last_os_error());
        }
    }
    // Once the reader is gone (this process killed), a write to the pipe fails instead of
    // ending the writer with SIGPIPE: the daemon keeps running its cleanup. The flag belongs to
    // the open pipe, so every process that inherits it has it.
    #[cfg(target_os = "macos")]
    // SAFETY: setting a flag on a descriptor this process owns.
    unsafe {
        libc::fcntl(write.as_raw_fd(), libc::F_SETNOSIGPIPE, 1);
    }
    drop(write);
    let thread = std::thread::Builder::new()
        .name("service-log".into())
        .spawn(move || pump(File::from(read), &mut log))?;
    Ok(Capture {
        thread: Some(thread),
    })
}

impl Capture {
    /// Closes this process's ends and waits a little for the last lines, from it and from any
    /// process it started that is still writing. Dropping the capture does the same, so an
    /// early return or a panic's message reaches the log too.
    pub fn finish(self) {
        drop(self);
    }

    fn close(&mut self) {
        let _ = io::stdout().flush();
        let _ = io::stderr().flush();
        if let Ok(null) = OpenOptions::new().write(true).open("/dev/null") {
            for target in [libc::STDOUT_FILENO, libc::STDERR_FILENO] {
                // SAFETY: both descriptors are valid.
                unsafe { libc::dup2(null.as_raw_fd(), target) };
            }
        }
        if let Some(thread) = self.thread.take() {
            let deadline = std::time::Instant::now() + Duration::from_secs(5);
            while !thread.is_finished() && std::time::Instant::now() < deadline {
                std::thread::sleep(Duration::from_millis(20));
            }
            if thread.is_finished() {
                let _ = thread.join();
            }
        }
    }
}

impl Drop for Capture {
    fn drop(&mut self) {
        self.close();
    }
}

/// The last `count` lines of the log and its older file, reading at most the last MiB of each.
pub fn tail(path: &Path, count: usize) -> io::Result<Vec<String>> {
    let mut lines = Vec::new();
    for file in [older(path), path.to_path_buf()] {
        match read_end(&file, 1024 * 1024) {
            Ok(text) => lines.extend(text.lines().map(str::to_owned)),
            Err(error) if error.kind() == io::ErrorKind::NotFound && file != path => {}
            Err(error) => return Err(error),
        }
    }
    let skip = lines.len().saturating_sub(count);
    Ok(lines.split_off(skip))
}

fn read_end(path: &Path, most: u64) -> io::Result<String> {
    let mut file = OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW)
        .open(path)?;
    let length = file.metadata()?.len();
    let start = length.saturating_sub(most);
    file.seek(SeekFrom::Start(start))?;
    let mut bytes = Vec::new();
    file.read_to_end(&mut bytes)?;
    let mut text = String::from_utf8_lossy(&bytes).into_owned();
    if start > 0 {
        // The first line was cut; leave it out.
        text = text
            .split_once('\n')
            .map(|(_, rest)| rest.to_owned())
            .unwrap_or_default();
    }
    Ok(text)
}

/// Where a reader of the log stands: which file, and how far into it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Position {
    inode: u64,
    offset: u64,
}

/// The end of the log now: take it before printing the last lines, so that nothing written
/// meanwhile is missed.
pub fn position(path: &Path) -> Position {
    use std::os::unix::fs::MetadataExt;
    fs::symlink_metadata(path)
        .map(|metadata| Position {
            inode: metadata.ino(),
            offset: metadata.len(),
        })
        .unwrap_or(Position {
            inode: 0,
            offset: 0,
        })
}

/// Copies `path` from `offset` to `length` into `out`.
fn copy_range(path: &Path, offset: u64, length: u64, out: &mut dyn Write) -> io::Result<()> {
    let mut file = OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW)
        .open(path)?;
    file.seek(SeekFrom::Start(offset))?;
    let mut bytes = Vec::new();
    file.take(length.saturating_sub(offset))
        .read_to_end(&mut bytes)?;
    out.write_all(&bytes)?;
    out.flush()
}

/// Prints what is added to the log after `from` until `keep_going` says stop. When the log
/// rotates, it first prints what was left in the older file, then follows the new one.
pub fn follow(
    path: &Path,
    from: Position,
    out: &mut dyn Write,
    sleep: &dyn Fn(Duration),
    keep_going: &dyn Fn() -> bool,
) -> io::Result<()> {
    let mut at = from;
    while keep_going() {
        let now = position(path);
        if now.inode != at.inode {
            // Rotated: the file we read is now the older one.
            let older = older(path);
            let moved = position(&older);
            if at.inode != 0 && moved.inode == at.inode && moved.offset > at.offset {
                copy_range(&older, at.offset, moved.offset, out)?;
            }
            at = Position {
                inode: now.inode,
                offset: 0,
            };
        } else if now.offset < at.offset {
            // Cut short: read it from its start.
            at.offset = 0;
        }
        if now.offset > at.offset {
            copy_range(path, at.offset, now.offset, out)?;
            at.offset = now.offset;
        }
        sleep(Duration::from_millis(500));
    }
    Ok(())
}

/// Whether `line` is what the program with this process id writes first.
pub fn is_start(line: &str, pid: u32) -> bool {
    line.find(STARTED)
        .is_some_and(|start| line[start..].ends_with(&format!(" pid {pid}")))
}

/// The version `pid` started with, looked up in all of the log and its older file: a service
/// that runs for weeks said it long ago.
pub fn version_started(path: &Path, pid: u32) -> Option<String> {
    [path.to_path_buf(), older(path)].iter().find_map(|file| {
        let file = OpenOptions::new()
            .read(true)
            .custom_flags(libc::O_NOFOLLOW)
            .open(file)
            .ok()?;
        let mut found = None;
        let mut reader = BufReader::new(file.take(2 * LIMIT));
        let mut line = Vec::new();
        while reader.read_until(b'\n', &mut line).ok()? > 0 {
            let text = String::from_utf8_lossy(&line).trim_end().to_owned();
            found = started_version(&[text], pid).or(found);
            line.clear();
        }
        found
    })
}

/// The version named in the last start line of the log that is for `pid`.
pub fn started_version(lines: &[String], pid: u32) -> Option<String> {
    let suffix = format!(" pid {pid}");
    lines.iter().rev().find_map(|line| {
        let start = line.find(STARTED)?;
        let rest = line[start + STARTED.len()..].strip_suffix(&suffix)?;
        rest.split_whitespace().nth(1).map(str::to_owned)
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::MetadataExt;
    use std::process::{Command, Stdio};

    fn total(path: &Path) -> u64 {
        [path.to_path_buf(), older(path)]
            .iter()
            .filter_map(|file| fs::metadata(file).ok())
            .map(|metadata| metadata.len())
            .sum()
    }

    #[test]
    fn a_very_chatty_child_never_takes_the_log_over_its_limit() {
        let folder = tempfile::tempdir().unwrap();
        let path = folder.path().join("logs/hub.log");
        let mut log = RotatingLog::open(&path, 64 * 1024).unwrap();
        let mut child = Command::new("/bin/sh")
            .args(["-c", "i=0; while [ $i -lt 20000 ]; do echo \"line $i of a very chatty child\"; i=$((i+1)); done"])
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        pump(child.stdout.take().unwrap(), &mut log);
        child.wait().unwrap();
        assert!(fs::metadata(&path).unwrap().len() <= 64 * 1024);
        assert!(total(&path) <= 2 * 64 * 1024);
        let last = tail(&path, 1).unwrap();
        assert!(
            last[0].ends_with("line 19999 of a very chatty child"),
            "{last:?}"
        );
        for file in [&path, &older(&path)] {
            assert_eq!(fs::metadata(file).unwrap().mode() & 0o777, 0o600);
        }
        assert_eq!(
            fs::metadata(path.parent().unwrap()).unwrap().mode() & 0o777,
            0o700
        );
        // No third file.
        assert_eq!(fs::read_dir(path.parent().unwrap()).unwrap().count(), 2);
    }

    #[test]
    fn a_slow_child_and_one_that_outlives_its_parent_are_both_kept() {
        let folder = tempfile::tempdir().unwrap();
        let path = folder.path().join("mac.log");
        let mut log = RotatingLog::open(&path, 1024 * 1024).unwrap();
        // The parent writes a line and ends; the grandchild it started keeps the pipe open and
        // writes later, slowly. The pump reads until the last writer is gone.
        let mut parent = Command::new("/bin/sh")
            .args([
                "-c",
                "echo parent; (sleep 0.2; echo late one; sleep 0.2; echo late two) & exit 0",
            ])
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        let output = parent.stdout.take().unwrap();
        parent.wait().unwrap();
        pump(output, &mut log);
        let lines = tail(&path, 10).unwrap();
        let texts: Vec<&str> = lines
            .iter()
            .map(|line| line.split_once(' ').unwrap().1)
            .collect();
        assert_eq!(texts, ["parent", "late one", "late two"]);
    }

    #[test]
    fn takes_the_log_option_out_of_the_arguments() {
        let mut arguments: Vec<String> = [
            "serve",
            "--log-file",
            "/Users/someone/a b.log",
            "--listen",
            "1",
        ]
        .map(str::to_owned)
        .to_vec();
        assert_eq!(
            take_log_file(&mut arguments).unwrap(),
            Some(PathBuf::from("/Users/someone/a b.log"))
        );
        assert_eq!(arguments, ["serve", "--listen", "1"]);
        let mut arguments = vec!["serve".to_owned(), "--log-file=/x.log".to_owned()];
        assert_eq!(
            take_log_file(&mut arguments).unwrap(),
            Some(PathBuf::from("/x.log"))
        );
        assert_eq!(arguments, ["serve"]);
        assert!(take_log_file(&mut vec!["--log-file".to_owned()]).is_err());
        assert!(take_log_file(&mut vec!["--log-file=relative.log".to_owned()]).is_err());
        assert_eq!(take_log_file(&mut vec!["serve".to_owned()]).unwrap(), None);
    }

    #[test]
    fn long_lines_are_split_and_lines_get_times() {
        let folder = tempfile::tempdir().unwrap();
        let path = folder.path().join("x.log");
        let mut log = RotatingLog::open(&path, 1024 * 1024).unwrap();
        let long = vec![b'a'; LINE_LIMIT * 2 + 5];
        pump(&long[..], &mut log);
        let lines = tail(&path, 10).unwrap();
        assert_eq!(lines.len(), 3);
        assert!(lines[0].len() < LINE_LIMIT + 30);
        assert_eq!(
            timestamp(UNIX_EPOCH + Duration::from_secs(1_798_000_000)),
            "2026-12-23T04:26:40Z"
        );
        assert_eq!(timestamp(UNIX_EPOCH), "1970-01-01T00:00:00Z");
    }

    #[test]
    fn finds_the_version_of_the_running_process() {
        let lines = vec![
            "2026-12-22T09:00:00Z tether-service: started tether 0.6.0 pid 10".to_owned(),
            "2026-12-22T09:00:01Z ready".to_owned(),
            "2026-12-22T10:00:00Z tether-service: started tether 0.7.0 pid 11".to_owned(),
        ];
        assert_eq!(started_version(&lines, 10).as_deref(), Some("0.6.0"));
        assert_eq!(started_version(&lines, 11).as_deref(), Some("0.7.0"));
        assert_eq!(started_version(&lines, 12), None);
    }

    #[test]
    fn follow_picks_up_after_a_rotation() {
        let folder = tempfile::tempdir().unwrap();
        let path = folder.path().join("f.log");
        let mut log = RotatingLog::open(&path, 60).unwrap();
        log.write(b"0123456789012345678901234567890123456789\n")
            .unwrap();
        // The position is taken before the last lines are printed.
        let from = position(&path);
        let rounds = std::cell::Cell::new(0);
        let mut out = Vec::new();
        let log = std::cell::RefCell::new(log);
        follow(
            &path,
            from,
            &mut out,
            &|_| {
                if rounds.get() == 0 {
                    // Written to the old file, which then rotates.
                    log.borrow_mut().write(b"tail of old\n").unwrap();
                    log.borrow_mut()
                        .write(b"after rotation, a longer line\n")
                        .unwrap();
                    log.borrow_mut().write(b"x\n").unwrap();
                }
                rounds.set(rounds.get() + 1);
            },
            &|| rounds.get() < 2,
        )
        .unwrap();
        assert!(older(&path).exists());
        assert_eq!(
            String::from_utf8(out).unwrap(),
            "tail of old\nafter rotation, a longer line\nx\n"
        );
    }

    #[test]
    fn a_dropped_capture_still_writes_its_last_lines() {
        // In a child process: capture moves this process's standard output.
        let folder = tempfile::tempdir().unwrap();
        let path = folder.path().join("drop.log");
        let status = Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "log::tests::capture_child",
                "--nocapture",
                "--include-ignored",
            ])
            .env("TETHER_SERVICE_CAPTURE_TEST", &path)
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .unwrap();
        assert!(status.success());
        let text = fs::read_to_string(&path).unwrap();
        assert!(text.contains("tether-service: started test 1.0"), "{text}");
        assert!(text.contains("before an early return"), "{text}");
    }

    #[test]
    #[ignore = "run by a_dropped_capture_still_writes_its_last_lines"]
    fn capture_child() {
        let Some(path) = std::env::var_os("TETHER_SERVICE_CAPTURE_TEST") else {
            return;
        };
        let capture = capture(Path::new(&path), "test", "1.0").unwrap();
        println!("before an early return");
        drop(capture);
    }

    /// The reader can die first: a process that keeps writing after `tether` was killed gets
    /// an error, not SIGPIPE, so a daemon finishes its cleanup.
    #[cfg(target_os = "macos")]
    #[test]
    fn a_writer_outliving_the_reader_is_not_killed() {
        let folder = tempfile::tempdir().unwrap();
        let path = folder.path().join("orphan.log");
        let marker = folder.path().join("marker");
        let status = Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "log::tests::capture_orphan",
                "--nocapture",
                "--include-ignored",
            ])
            .env("TETHER_SERVICE_CAPTURE_TEST", &path)
            .env("TETHER_SERVICE_CAPTURE_MARKER", &marker)
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .unwrap();
        assert!(status.success());
        for _ in 0..100 {
            if fs::read_to_string(&marker).is_ok_and(|text| text.contains("done")) {
                break;
            }
            std::thread::sleep(Duration::from_millis(50));
        }
        // The failed write returned an error (status 1) and the shell went on.
        assert_eq!(fs::read_to_string(&marker).unwrap().trim(), "done 1");
    }

    #[test]
    #[ignore = "run by a_writer_outliving_the_reader_is_not_killed"]
    fn capture_orphan() {
        let (Some(path), Some(marker)) = (
            std::env::var_os("TETHER_SERVICE_CAPTURE_TEST"),
            std::env::var_os("TETHER_SERVICE_CAPTURE_MARKER"),
        ) else {
            return;
        };
        let capture = capture(Path::new(&path), "test", "1.0").unwrap();
        Command::new("/bin/sh")
            .args([
                "-c",
                "while kill -0 \"$READER\" 2>/dev/null; do sleep 0.02; done; \
                 /bin/echo late; echo \"done $?\" > \"$MARKER\"",
            ])
            .env("MARKER", marker)
            .env("READER", std::process::id().to_string())
            .spawn()
            .unwrap();
        // Killed, in effect: the reader goes without closing anything.
        std::mem::forget(capture);
        std::process::exit(0);
    }
}
