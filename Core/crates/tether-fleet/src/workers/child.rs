//! Starting one worker process and reading what it says. The worker writes to a private log file,
//! never to a pipe, so it keeps running and finishes its lease if the supervisor goes away.
use std::fs::File;
use std::io::{Read, Seek, SeekFrom};
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};

use rustix::process::{Pid, Signal, kill_process};

use tether_fleet_client::worker::Platform;
use tether_hub_link::lease::Feature;

use super::config::{Source, Target, WorkersFile};
use super::slots::SlotRecord;
use super::store;

pub const LOG_LIMIT: u64 = 10 << 20;
pub const LINE_LIMIT: usize = 64 << 10;
const READ_CHUNK: u64 = 1 << 20;
/// Variables a worker may need from the supervisor's environment. Everything else is left out.
pub const PASSED: &[&str] = &[
    "HOME",
    // Workers must find the supervisor's update state, for the same build.
    "XDG_STATE_HOME",
    tether_service::BUNDLE_IDENTIFIER_VARIABLE,
    "USER",
    "LOGNAME",
    "TMPDIR",
    "LANG",
    "DEVELOPER_DIR",
    "ANDROID_HOME",
    "ANDROID_SDK_ROOT",
    "ANDROID_SDK_HOME",
    "ANDROID_USER_HOME",
    "ANDROID_ADB_SERVER_PORT",
    "SSL_CERT_FILE",
    "SSL_CERT_DIR",
    // The path of a private file, for a hub behind an access proxy.
    "TETHER_HUB_HEADERS_FILE",
    // The path of the screen reader a worker without a Mac installs on its emulator.
    "TETHER_ANDROID_AGENT_DEX",
    // Read by debug builds alone, for checks beside other people's emulators.
    #[cfg(debug_assertions)]
    "TETHER_FLEET_TEST_NAMES",
];
/// A worker's process begins within this time after its record was written.
const SPAWN_WINDOW_MS: u64 = 60_000;
pub const TOKEN_VARIABLE: &str = "TETHER_HUB_TOKEN";
/// What happened to the slot while no worker had a link (see `SlotRecord::past_text`). A worker
/// from before it ignores it.
pub const PAST_VARIABLE: &str = "TETHER_FLEET_WORKER_PAST";

/// The names under which the holder of the worker's device may save it (`save` in the workers
/// file), with commas between them. A worker from before it ignores it and offers no saving.
pub const SAVE_VARIABLE: &str = "TETHER_FLEET_WORKER_SAVE";

/// The folder the worker shares with its supervisor for updates of the machine. A worker from
/// before it ignores it, and the hub counts it as too old.
pub use tether_update::supervised::VARIABLE as MACHINE_VARIABLE;

pub fn current_log(file: &WorkersFile, slot: u8) -> PathBuf {
    file.slot_dir(slot).join("current.log")
}

pub fn previous_log(file: &WorkersFile, slot: u8) -> PathBuf {
    file.slot_dir(slot).join("previous.log")
}

/// What the worker writes to standard error. A separate file, so a partial line there can never
/// run into an event on standard output.
pub fn current_errors(file: &WorkersFile, slot: u8) -> PathBuf {
    file.slot_dir(slot).join("current.err")
}

pub fn previous_errors(file: &WorkersFile, slot: u8) -> PathBuf {
    file.slot_dir(slot).join("previous.err")
}

/// Empties a worker's error file once it passes `LOG_LIMIT`. The worker appends, so it goes on
/// writing at the new end.
pub fn bound_errors(file: &WorkersFile, slot: u8) {
    let path = current_errors(file, slot);
    if let Ok(Some(log)) = store::WorkerFile::open(&path, true)
        && log.len() > LOG_LIMIT
    {
        let _ = log.clear();
    }
}

/// True when the slot has a token file that looks right: private, regular, one short line. The
/// token itself is read only when a worker starts.
pub fn token_present(file: &WorkersFile, slot: u8) -> bool {
    use std::os::unix::fs::MetadataExt;
    std::fs::symlink_metadata(file.token_file(slot)).is_ok_and(|info| {
        info.is_file()
            && info.uid() == rustix::process::geteuid().as_raw()
            && info.mode() & 0o077 == 0
            && (1..=4096).contains(&info.len())
    })
}

pub fn socket(file: &WorkersFile, slot: u8) -> PathBuf {
    file.slot_dir(slot).join("s")
}

/// Reads a slot's host token: one line, no spaces, from a private file.
pub fn token(file: &WorkersFile, slot: u8) -> Result<String, String> {
    let bytes = store::read_private(&file.token_file(slot), 4096)
        .map_err(|_| {
            format!("The token file for slot {slot} must be private to this account (0600).")
        })?
        .ok_or_else(|| format!("Add a host token file for slot {slot} to the tokens folder."))?;
    let text =
        String::from_utf8(bytes).map_err(|_| format!("The token for slot {slot} is not text."))?;
    let token = text.strip_suffix('\n').unwrap_or(&text);
    if token.is_empty()
        || token.len() > 2048
        || token.chars().any(|c| c.is_whitespace() || c.is_control())
    {
        return Err(format!(
            "The token file for slot {slot} must hold one token on one line."
        ));
    }
    Ok(token.to_owned())
}

/// The arguments of one worker. The token is never among them.
pub fn arguments(
    file: &WorkersFile,
    slot: u8,
    target: &Target,
    platform: Option<Platform>,
    warm: bool,
    idle_secs: u64,
) -> Vec<String> {
    let mut args = if file.own_worker() {
        vec!["worker".to_owned(), "serve".into()]
    } else {
        vec!["serve".to_owned()]
    };
    args.extend([
        "--json".into(),
        "--socket".into(),
        socket(file, slot).to_string_lossy().into_owned(),
        "--hub".into(),
        file.hub.clone(),
        "--fleet-agent-access".into(),
        "--fleet-agents-only".into(),
        "--detached".into(),
        // Several workers share this machine, perhaps with someone's own Tether, and only one process
        // can have the usual browser port. The hub reaches a worker over the worker's own link.
        "--port".into(),
        "0".into(),
        "--state-dir".into(),
        file.daemon_state(slot).to_string_lossy().into_owned(),
        "--fleet-worker-pool".into(),
        file.pool.to_string_lossy().into_owned(),
    ]);
    let (option, value) = match target.source() {
        Source::Baseline(id) => ("--fleet-baseline", id),
        Source::Create(rules) => ("--fleet-create", rules),
    };
    args.extend([option.to_owned(), value.to_owned()]);
    // A worker that does not know the option refuses to start, rather than run without it.
    if let Some(sandbox) = &target.sandbox {
        args.extend(sandbox.arguments());
    }
    if warm {
        args.extend([
            "--fleet-worker-warm".into(),
            "--fleet-worker-idle".into(),
            format!("{idle_secs}s"),
        ]);
        // What the file does not say is the worker's own default, as before these limits.
        if let Some(limit) = file.limits.pressure {
            args.extend(["--warm-pressure".into(), limit.word().into()]);
        }
        if let Some(share) = file.limits.free_memory {
            args.extend(["--warm-free-memory".into(), share.to_string()]);
        }
    }
    if !file.limits.approve.is_empty() {
        args.extend(["--allow".into(), file.limits.approve.join(",")]);
    }
    for feature in Feature::ALL {
        // A simulator has no adb, and its worker refuses the option. A worker that makes either
        // kind for a booking takes it for the emulators.
        let either = platform.is_none() && matches!(target.source(), Source::Create(_));
        let has = !feature.is_android_only() || platform == Some(Platform::Android) || either;
        if has && file.limits.offer.contains(&feature) {
            args.push(format!("--fleet-agent-{}", feature.name()));
        }
    }
    args
}

fn fresh(current: &Path, previous: &Path, slot: u8) -> Result<File, String> {
    store::fresh_log(current, previous)
        .map_err(|_| format!("Cannot rotate the private log of slot {slot}."))
}

/// Keeps one older log of each kind and starts fresh ones for the new worker: events on standard
/// output, anything else on standard error.
pub fn rotate(file: &WorkersFile, slot: u8) -> Result<(File, File), String> {
    let events = fresh(&current_log(file, slot), &previous_log(file, slot), slot)?;
    let errors = fresh(
        &current_errors(file, slot),
        &previous_errors(file, slot),
        slot,
    )?;
    Ok((events, errors))
}

/// What [`SAVE_VARIABLE`] says for one worker. A device made from rules has no baseline that says
/// what a version of it would be.
fn saves(file: &WorkersFile, source: Source<'_>) -> Option<String> {
    (matches!(source, Source::Baseline(_)) && !file.save.is_empty() && file.saves().is_ok())
        .then(|| file.save.join(","))
}

/// Starts the worker of `slot` with what [`arguments`] gave for it.
pub fn spawn(
    file: &WorkersFile,
    slot: u8,
    source: Source<'_>,
    arguments: &[String],
    token: &str,
    past: Option<&str>,
) -> Result<Child, String> {
    let (log, errors) = rotate(file, slot)?;
    let mut command = Command::new(file.daemon_program());
    command
        .args(arguments)
        .env_clear()
        .env("PATH", "/usr/bin:/bin:/usr/sbin:/sbin")
        .env(TOKEN_VARIABLE, token)
        .env(MACHINE_VARIABLE, super::paths::updates(file))
        .current_dir(file.slot_dir(slot))
        .stdin(Stdio::null())
        .stdout(log)
        .stderr(errors)
        // Its own process group: a signal to the supervisor's group never reaches the worker.
        .process_group(0);
    if let Some(past) = past {
        command.env(PAST_VARIABLE, past);
    }
    if let Some(names) = saves(file, source) {
        command.env(SAVE_VARIABLE, names);
    }
    if let Some(bytes) = file.limits.container_disk_bytes {
        command.env(
            tether_android_host::container::DISK_VARIABLE,
            bytes.to_string(),
        );
    }
    for name in PASSED {
        if let Some(value) = std::env::var_os(name) {
            command.env(name, value);
        }
    }
    command.spawn().map_err(|_| {
        format!(
            "Cannot start the worker for slot {slot}. Check daemon in the workers file, or the program next to tether-fleet."
        )
    })
}

pub fn signal(pid: i32, signal: Signal) -> bool {
    Pid::from_raw(pid).is_some_and(|pid| kill_process(pid, signal).is_ok())
}

/// When a running process began, in milliseconds since 1970. `None` when it is gone.
#[cfg(target_os = "macos")]
fn began_at(pid: i32) -> Option<u64> {
    let mut info = std::mem::MaybeUninit::<libc::proc_bsdinfo>::zeroed();
    let size = std::mem::size_of::<libc::proc_bsdinfo>() as libc::c_int;
    // SAFETY: the buffer is a zeroed `proc_bsdinfo` and `size` is its exact length.
    let read = unsafe {
        libc::proc_pidinfo(
            pid,
            libc::PROC_PIDTBSDINFO,
            0,
            info.as_mut_ptr().cast(),
            size,
        )
    };
    if read != size {
        return None;
    }
    // SAFETY: every field is a plain integer, and the call filled the whole structure.
    let info = unsafe { info.assume_init() };
    Some(
        info.pbi_start_tvsec
            .saturating_mul(1000)
            .saturating_add(info.pbi_start_tvusec / 1000),
    )
}

/// The same on Linux, which keeps the time since the machine started: how long the process has
/// run, taken from now.
#[cfg(target_os = "linux")]
fn began_at(pid: i32) -> Option<u64> {
    let started = started_after_boot(&std::fs::read_to_string(format!("/proc/{pid}/stat")).ok()?)?;
    // SAFETY: takes a constant and returns a number.
    let ticks = u64::try_from(unsafe { libc::sysconf(libc::_SC_CLK_TCK) }).ok()?;
    let uptime = std::fs::read_to_string("/proc/uptime").ok()?;
    let uptime = uptime.split_whitespace().next()?.parse::<f64>().ok()?;
    let ran = ((uptime * 1000.0) as u64).saturating_sub(started * 1000 / ticks.max(1));
    super::now_ms().checked_sub(ran)
}

/// When a process started, in clock ticks after the machine did, from the text of its `stat`
/// file. `None` for a process that ended and waits to be collected. Its name, in brackets, can
/// hold spaces and brackets, so the fields count from the last one.
#[cfg(any(target_os = "linux", test))]
fn started_after_boot(stat: &str) -> Option<u64> {
    let mut fields = stat.rsplit_once(')')?.1.split_whitespace();
    if matches!(fields.next()?, "Z" | "X" | "x") {
        return None;
    }
    // The state is the third field and the start time the 22nd.
    fields.nth(18)?.parse().ok()
}

#[cfg(not(any(target_os = "macos", target_os = "linux")))]
fn began_at(_: i32) -> Option<u64> {
    None
}

/// The process of a slot's worker, while it runs. Systems reuse process numbers, so the number
/// alone names nobody. A different boot rules it out even if the start times happen to match.
pub fn worker(record: &SlotRecord) -> Option<i32> {
    if let Some(then) = record.boot.as_deref()
        && super::host::boot_session().is_some_and(|now| now != then)
    {
        return None;
    }
    process(record.pid, record.spawned_at)
}

/// The same for any process of ours, from its number and the time written before it started.
pub fn process(pid: Option<i32>, spawned_at: Option<u64>) -> Option<i32> {
    let pid = pid.filter(|pid| *pid > 1)?;
    let recorded = spawned_at?;
    let window = recorded.saturating_sub(1_000)..=recorded.saturating_add(SPAWN_WINDOW_MS);
    began_at(pid)
        .is_some_and(|began| window.contains(&began))
        .then_some(pid)
}

/// A stopped worker or a preparation can supply evidence only in one complete,
/// stable snapshot. This is read-only, including when the file is too large.
pub fn read_log(path: &Path) -> Result<Option<Vec<u8>>, String> {
    let Some(log) = store::WorkerFile::open(path, false)? else {
        return Ok(None);
    };
    log.snapshot(LOG_LIMIT).map(Some)
}

/// Reads complete lines after the offset. A line longer than the limit is dropped
/// and counted once. The skipping flag carries that across reads.
pub struct Reader {
    pub offset: u64,
    pub skipping: bool,
}

impl Reader {
    /// A reader at the top of a log.
    pub fn top() -> Self {
        Self {
            offset: 0,
            skipping: false,
        }
    }

    // Only the offset survives a supervisor restart. It may be in the middle of
    // a discarded line, so check its preceding byte in this same log before
    // accepting the first unread event. A shorter file starts a new log.
    fn resume(
        &mut self,
        length: u64,
        previous: impl FnOnce(u64) -> std::io::Result<u8>,
    ) -> Result<(), String> {
        if length < self.offset {
            *self = Self::top();
        } else if self.offset > 0 && self.offset < length {
            self.skipping =
                previous(self.offset - 1).map_err(|_| "Cannot read a worker log.")? != b'\n';
        }
        Ok(())
    }

    /// Poll only the bytes present at open. The next poll sees anything a live
    /// worker appends. An overfull log may discard data, never certify cleanup.
    /// The caller buffers events until success. Advance the cursor only then.
    pub fn read(&mut self, path: &Path, line: impl FnMut(Option<&[u8]>)) -> Result<(), String> {
        let mut next = Self {
            offset: self.offset,
            skipping: self.skipping,
        };
        next.poll(path, line)?;
        *self = next;
        Ok(())
    }

    fn poll(&mut self, path: &Path, mut line: impl FnMut(Option<&[u8]>)) -> Result<(), String> {
        let Some(mut log) = store::WorkerFile::open(path, true)? else {
            return Ok(());
        };
        let length = log.len();
        self.resume(length, |at| log.byte(at))?;
        let end = length.min(self.offset.saturating_add(LOG_LIMIT));
        while self.offset < end {
            let count = (end - self.offset).min(READ_CHUNK);
            let mut chunk = vec![0; count as usize];
            log.file
                .seek(SeekFrom::Start(self.offset))
                .and_then(|_| log.file.read_exact(&mut chunk))
                .map_err(|_| "Cannot read a worker log.")?;
            let last = self.offset + count == end;
            let start = self.offset;
            self.lines(&chunk, &mut line);
            if self.offset == start || last {
                break;
            }
        }
        if length > LOG_LIMIT {
            // The read budget may run out before the actual end of the file.
            let last = log
                .byte(length - 1)
                .map_err(|_| "Cannot read a worker log.")?;
            // Wait for a short partial line we reached, up to one extra line of storage.
            let can_wait =
                end == length && !self.skipping && length - LOG_LIMIT <= LINE_LIMIT as u64;
            if last == b'\n' {
                if log.clear()? {
                    *self = Self::top();
                }
            } else if !can_wait && log.discard_partial()? {
                self.offset = 1;
                self.skipping = true;
            }
        }
        Ok(())
    }

    /// Read a fully validated snapshot. False means the log is missing, which
    /// cannot prove that a worker exited before taking a place.
    pub fn scan(
        &mut self,
        path: &Path,
        mut line: impl FnMut(Option<&[u8]>),
    ) -> Result<bool, String> {
        let Some(bytes) = read_log(path)? else {
            return Ok(false);
        };
        let length = bytes.len() as u64;
        self.resume(length, |at| Ok(bytes[at as usize]))?;
        self.lines(&bytes[self.offset as usize..], &mut line);
        Ok(true)
    }

    fn lines(&mut self, chunk: &[u8], line: &mut impl FnMut(Option<&[u8]>)) {
        let mut start = 0;
        while let Some(end) = chunk[start..].iter().position(|b| *b == b'\n') {
            let text = &chunk[start..start + end];
            if self.skipping {
                self.skipping = false;
            } else if text.len() > LINE_LIMIT || text.first() == Some(&0) {
                line(None);
            } else if !text.is_empty() {
                line(Some(text));
            }
            start += end + 1;
        }
        if chunk.len() - start > LINE_LIMIT {
            if !self.skipping {
                line(None);
            }
            self.skipping = true;
            start = chunk.len();
        }
        self.offset += start as u64;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs::OpenOptions;
    use std::io::Write;
    use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};

    #[test]
    fn a_linux_process_says_when_it_started_unless_it_has_ended() {
        let stat = |state: &str| {
            format!(
                "41 (a (b) c) {state} 1 41 41 0 -1 4194304 10 0 0 0 1 2 0 0 20 0 1 0 987654 1 2 3"
            )
        };
        assert_eq!(started_after_boot(&stat("S")), Some(987_654));
        assert_eq!(started_after_boot(&stat("Z")), None);
        assert_eq!(started_after_boot("41 (short) S 1"), None);
        assert_eq!(started_after_boot(""), None);
    }

    #[cfg(any(target_os = "macos", target_os = "linux"))]
    #[test]
    fn a_worker_is_known_by_when_it_began_and_not_by_its_number_alone() {
        let boot = crate::workers::host::boot_session().unwrap();
        let now = crate::workers::now_ms();
        let mut child = Command::new("/bin/sleep").arg("60").spawn().unwrap();
        let mut record = SlotRecord {
            pid: Some(child.id() as i32),
            spawned_at: Some(now),
            ..SlotRecord::default()
        };
        let legacy = worker(&record);
        record.boot = Some(boot);
        let mine = worker(&record);
        record.boot = Some("00000000-0000-4000-8000-00000000a001".into());
        let another_boot = worker(&record);
        record.boot = None;
        // The same number in a record from an hour ago belonged to another process.
        record.spawned_at = Some(now - 3_600_000);
        let reused = worker(&record);
        record.spawned_at = None;
        let undated = worker(&record);
        child.kill().unwrap();
        child.wait().unwrap();
        record.spawned_at = Some(now);
        assert_eq!(legacy, record.pid);
        assert_eq!(mine, record.pid);
        assert_eq!(another_boot, None);
        assert_eq!(reused, None);
        assert_eq!(undated, None);
        assert_eq!(worker(&record), None, "it is gone");
    }

    #[test]
    fn a_log_must_be_private_and_have_one_name() {
        let root = tempfile::tempdir().unwrap();
        std::fs::set_permissions(root.path(), std::fs::Permissions::from_mode(0o700)).unwrap();
        let current = root.path().join("current.log");
        let previous = root.path().join("previous.log");
        let other = root.path().join("other");
        store::write_private(&other, b"unrelated\n").unwrap();
        let refused = || {
            let mut count = 0;
            assert!(Reader::top().scan(&current, |_| count += 1).is_err());
            assert!(Reader::top().read(&current, |_| count += 1).is_err());
            assert_eq!(count, 0);
            assert!(fresh(&current, &previous, 1).is_err());
            assert!(!previous.exists());
        };
        std::os::unix::fs::symlink(&other, &current).unwrap();
        refused();
        std::fs::remove_file(&current).unwrap();
        std::fs::hard_link(&other, &current).unwrap();
        refused();
        std::fs::remove_file(&current).unwrap();
        store::write_private(&current, b"public\n").unwrap();
        std::fs::set_permissions(&current, std::fs::Permissions::from_mode(0o644)).unwrap();
        refused();
        std::fs::remove_file(&current).unwrap();
        std::os::unix::fs::symlink(&other, &previous).unwrap();
        store::write_private(&current, b"private\n").unwrap();
        assert!(fresh(&current, &previous, 1).is_err());
        assert!(previous.is_symlink());
        assert_eq!(std::fs::read(&other).unwrap(), b"unrelated\n");
        assert_eq!(std::fs::read(&current).unwrap(), b"private\n");
        std::fs::remove_file(&previous).unwrap();
        let mut log = fresh(&current, &previous, 1).unwrap();
        writeln!(log, "after").unwrap();
        assert_eq!(std::fs::read(&current).unwrap(), b"after\n");
        assert_eq!(std::fs::read(&previous).unwrap(), b"private\n");
    }

    #[test]
    fn a_fifo_is_never_a_worker_log_even_with_a_writer() {
        use std::os::unix::ffi::OsStrExt;

        let root = tempfile::tempdir().unwrap();
        std::fs::set_permissions(root.path(), std::fs::Permissions::from_mode(0o700)).unwrap();
        let path = root.path().join("current.log");
        let name = std::ffi::CString::new(path.as_os_str().as_bytes()).unwrap();
        // SAFETY: name is a live, nul-terminated path inside the temporary folder.
        assert_eq!(unsafe { libc::mkfifo(name.as_ptr(), 0o600) }, 0);
        // Pair both ends so a regression to a blocking open cannot hang the test.
        let _reader = OpenOptions::new()
            .read(true)
            .custom_flags(libc::O_NONBLOCK)
            .open(&path)
            .unwrap();
        let _writer = OpenOptions::new()
            .write(true)
            .custom_flags(libc::O_NONBLOCK)
            .open(&path)
            .unwrap();
        assert!(store::WorkerFile::open(&path, false).is_err());
        assert!(store::WorkerFile::open(&path, true).is_err());
        assert!(fresh(&path, &root.path().join("previous.log"), 1).is_err());
    }

    #[test]
    fn a_scan_with_too_much_data_never_offers_even_the_first_line() {
        let root = tempfile::tempdir().unwrap();
        std::fs::set_permissions(root.path(), std::fs::Permissions::from_mode(0o700)).unwrap();
        let path = root.path().join("log");
        store::write_private(&path, b"first\nunfinished").unwrap();
        let mut seen = Vec::new();
        Reader::top()
            .scan(&path, |line| seen.push(line.unwrap().to_vec()))
            .unwrap();
        assert_eq!(seen, [b"first".to_vec()]);
        let log = OpenOptions::new().write(true).open(&path).unwrap();
        log.set_len(LOG_LIMIT + 1).unwrap();
        let mut offered = false;
        assert!(Reader::top().scan(&path, |_| offered = true).is_err());
        assert!(!offered);
        assert_eq!(log.metadata().unwrap().len(), LOG_LIMIT + 1);
    }

    #[test]
    fn a_poll_stops_at_the_original_end_even_while_the_worker_writes() {
        let root = tempfile::tempdir().unwrap();
        std::fs::set_permissions(root.path(), std::fs::Permissions::from_mode(0o700)).unwrap();
        let path = root.path().join("current.log");
        let mut log = fresh(&path, &root.path().join("previous.log"), 1).unwrap();
        log.write_all(b"a\n").unwrap();
        log.write_all(&vec![b'x'; READ_CHUNK as usize - 3]).unwrap();
        writeln!(log).unwrap();
        let mut seen = Vec::new();
        let mut reader = Reader::top();
        reader
            .read(&path, |line| {
                if line == Some(b"a") {
                    writeln!(log, "b").unwrap();
                }
                seen.push(line.map(<[u8]>::to_vec));
            })
            .unwrap();
        assert_eq!(seen, [Some(b"a".to_vec()), None]);
        assert_eq!(reader.offset, READ_CHUNK);
        seen.clear();
        reader
            .read(&path, |line| seen.push(line.map(<[u8]>::to_vec)))
            .unwrap();
        assert_eq!(seen, [Some(b"b".to_vec())]);
    }

    #[test]
    fn a_failed_poll_cannot_advance_past_the_discarded_events() {
        let root = tempfile::tempdir().unwrap();
        std::fs::set_permissions(root.path(), std::fs::Permissions::from_mode(0o700)).unwrap();
        let path = root.path().join("current.log");
        let mut log = fresh(&path, &root.path().join("previous.log"), 1).unwrap();
        writeln!(log, "reserved").unwrap();
        log.set_len(READ_CHUNK + 1).unwrap();
        let mut reader = Reader::top();
        // The first chunk has already been read. Make the next one fail.
        let result = reader.read(&path, |line| {
            if line == Some(b"reserved") {
                log.set_len(0).unwrap();
            }
        });
        assert!(result.is_err());
        assert_eq!(reader.offset, 0);
        assert!(!reader.skipping);

        writeln!(log, "reserved").unwrap();
        let mut events = Vec::new();
        reader
            .read(&path, |line| events.extend(line.map(<[u8]>::to_vec)))
            .unwrap();
        assert_eq!(events, [b"reserved".to_vec()]);
    }

    #[test]
    fn bounding_a_log_does_not_empty_a_replacement_or_an_in_place_edit() {
        for replace in [true, false] {
            let root = tempfile::tempdir().unwrap();
            std::fs::set_permissions(root.path(), std::fs::Permissions::from_mode(0o700)).unwrap();
            let path = root.path().join("current.log");
            let other = root.path().join("other");
            store::write_private(&path, b"start\n").unwrap();
            let mut log = OpenOptions::new().write(true).open(&path).unwrap();
            log.set_len(LOG_LIMIT + 1).unwrap();
            let mut changed = false;
            let _ = Reader::top().read(&path, |line| {
                if line == Some(b"start") {
                    changed = true;
                    if replace {
                        std::fs::rename(&path, &other).unwrap();
                        store::write_private(&path, b"replacement\n").unwrap();
                    } else {
                        log.write_all(b"other\n").unwrap();
                        log.set_modified(std::time::SystemTime::UNIX_EPOCH).unwrap();
                    }
                }
            });
            assert!(changed);
            if replace {
                assert_eq!(std::fs::read(&path).unwrap(), b"replacement\n");
            }
            assert_eq!(log.metadata().unwrap().len(), LOG_LIMIT + 1);
        }
    }

    #[test]
    fn bounding_a_log_requires_the_same_private_parent() {
        let root = tempfile::tempdir().unwrap();
        let slot = root.path().join("slot");
        let moved = root.path().join("moved");
        store::ensure_dir(&slot).unwrap();
        let path = slot.join("current.log");
        store::write_private(&path, b"start\n").unwrap();
        let log = OpenOptions::new().write(true).open(&path).unwrap();
        log.set_len(LOG_LIMIT + 1).unwrap();
        Reader::top()
            .read(&path, |line| {
                if line == Some(b"start") {
                    std::fs::rename(&slot, &moved).unwrap();
                    store::ensure_dir(&slot).unwrap();
                    store::write_private(&path, b"new\n").unwrap();
                }
            })
            .unwrap();
        assert_eq!(std::fs::read(&path).unwrap(), b"new\n");
        assert_eq!(log.metadata().unwrap().len(), LOG_LIMIT + 1);
    }

    #[test]
    fn huge_lines_are_dropped_partial_lines_wait_and_big_logs_are_emptied() {
        let root = tempfile::tempdir().unwrap();
        std::fs::set_permissions(root.path(), std::fs::Permissions::from_mode(0o700)).unwrap();
        let path = root.path().join("current.log");
        let mut log = OpenOptions::new()
            .append(true)
            .create(true)
            .mode(0o600)
            .open(&path)
            .unwrap();
        writeln!(log, "{{\"event\":\"a\"}}").unwrap();
        log.write_all(&vec![b'x'; LINE_LIMIT + 10]).unwrap();
        write!(log, "{{\"event\":\"par").unwrap();
        let mut reader = Reader {
            offset: 0,
            skipping: false,
        };
        let mut seen = Vec::new();
        reader
            .read(&path, |line| {
                seen.push(line.map(|l| String::from_utf8_lossy(l).into_owned()))
            })
            .unwrap();
        assert_eq!(seen, vec![Some("{\"event\":\"a\"}".to_owned()), None]);
        writeln!(log, "tial\"}}").unwrap();
        writeln!(log, "{{\"event\":\"b\"}}").unwrap();
        seen.clear();
        reader
            .read(&path, |line| {
                seen.push(line.map(|l| String::from_utf8_lossy(l).into_owned()))
            })
            .unwrap();
        // The tail of the huge line is skipped up to its newline, then reading goes on.
        assert_eq!(seen, vec![Some("{\"event\":\"b\"}".to_owned())]);
        let filler = vec![b'y'; 1 << 20];
        for _ in 0..11 {
            log.write_all(&filler).unwrap();
            log.write_all(b"\n").unwrap();
        }
        reader.read(&path, |_| {}).unwrap();
        assert_eq!(std::fs::metadata(&path).unwrap().len(), 0);
        writeln!(log, "next").unwrap();
        reader
            .read(&path, |line| {
                seen.push(line.map(|l| String::from_utf8_lossy(l).into_owned()))
            })
            .unwrap();
        assert_eq!(seen.last(), Some(&Some("next".to_owned())));
    }

    #[test]
    fn a_short_tail_can_finish_but_a_growing_one_cannot_keep_the_log() {
        let root = tempfile::tempdir().unwrap();
        std::fs::set_permissions(root.path(), std::fs::Permissions::from_mode(0o700)).unwrap();
        let path = root.path().join("current.log");
        let mut log = fresh(&path, &root.path().join("previous.log"), 1).unwrap();
        let mut reader = Reader {
            offset: LOG_LIMIT,
            ..Reader::top()
        };
        log.write_all(b"{\"event\":\"supervision\"}\n").unwrap();
        log.set_len(LOG_LIMIT - 1).unwrap();
        log.write_all(b"\npart").unwrap();
        reader.read(&path, |_| panic!()).unwrap();
        assert_eq!(log.metadata().unwrap().len(), LOG_LIMIT + 4);
        log.write_all(b"ial\n").unwrap();
        let mut seen = Vec::new();
        reader
            .read(&path, |line| seen.push(line.unwrap().to_vec()))
            .unwrap();
        assert_eq!(seen, [b"partial".to_vec()]);
        assert_eq!(log.metadata().unwrap().len(), 0);

        // A writer appending during inspection prevents both marking and trimming.
        log.write_all(b"{\"event\":\"supervision\"}\n").unwrap();
        log.set_len(LOG_LIMIT + LINE_LIMIT as u64 + 1).unwrap();
        reader
            .read(&path, |line| {
                if line.is_some() {
                    log.write_all(b"x").unwrap();
                }
            })
            .unwrap();
        let mut kept = File::open(&path).unwrap();
        let mut first = [0];
        kept.read_exact(&mut first).unwrap();
        assert_eq!(first, [b'{']);
        assert_eq!(
            kept.metadata().unwrap().len(),
            LOG_LIMIT + LINE_LIMIT as u64 + 2
        );
        reader.read(&path, |_| {}).unwrap();
        assert_eq!(std::fs::read(&path).unwrap(), [0]);
        // Keeping just the original opening brace would have made this suffix valid.
        log.write_all(b"\"event\":\"retired\"}\nnext\n").unwrap();
        let mut lines = Vec::new();
        Reader::top()
            .scan(&path, |line| lines.extend(line.map(<[u8]>::to_vec)))
            .unwrap();
        assert_eq!(lines, [b"next".to_vec()]);
    }

    #[test]
    fn trimming_a_log_cannot_make_a_partial_line_into_a_retirement_event() {
        let root = tempfile::tempdir().unwrap();
        std::fs::set_permissions(root.path(), std::fs::Permissions::from_mode(0o700)).unwrap();
        let path = root.path().join("current.log");
        let mut log = fresh(&path, &root.path().join("previous.log"), 1).unwrap();
        log.set_len(LOG_LIMIT - 1).unwrap();
        log.write_all(b"\nx").unwrap();
        let mut live = Reader::top();
        live.read(&path, |line| assert!(line.is_none())).unwrap();
        let retained = log.metadata().unwrap().len();
        let resumed = Reader {
            offset: live.offset,
            ..Reader::top()
        };
        log.write_all(b"{\"event\":\"retired\"}\n{\"event\":\"supervision\"}\n")
            .unwrap();
        // The supervisor can resume with just the offset, or lose the saved position.
        for mut reader in [live, resumed, Reader::top()] {
            let mut record = SlotRecord::default();
            reader
                .read(&path, |line| {
                    if let Some(line) = line {
                        record.apply(line, 1);
                    }
                })
                .unwrap();
            assert!(!record.seen.retired);
            assert!(record.seen.supervision);
        }
        let mut record = SlotRecord::default();
        Reader::top()
            .scan(&path, |line| {
                if let Some(line) = line {
                    record.apply(line, 1);
                }
            })
            .unwrap();
        assert!(!record.seen.retired);
        assert!(record.seen.supervision);
        assert!(retained <= 1);
    }

    #[test]
    fn resuming_a_worker_log_skips_only_the_tail_of_a_long_line() {
        let root = tempfile::tempdir().unwrap();
        std::fs::set_permissions(root.path(), std::fs::Permissions::from_mode(0o700)).unwrap();
        let path = root.path().join("current.log");
        let previous = root.path().join("previous.log");
        let mut log = fresh(&path, &previous, 1).unwrap();
        let poll = |reader: &mut Reader| {
            let mut seen = Vec::new();
            reader
                .read(&path, |line| seen.push(line.map(<[u8]>::to_vec)))
                .unwrap();
            seen
        };
        let mut live = Reader::top();
        log.write_all(&vec![b'x'; LINE_LIMIT + 1]).unwrap();
        assert_eq!(poll(&mut live), [None]);
        assert!(live.skipping);
        // The supervisor persists the offset alone.
        let mut resumed = Reader {
            offset: live.offset,
            ..Reader::top()
        };
        log.write_all(b"{\"event\":\"retired\"}\nnext\npar")
            .unwrap();
        let next = poll(&mut live);
        assert_eq!(next, [Some(b"next".to_vec())]);
        assert_eq!(poll(&mut resumed), next);

        // An ordinary partial line starts at a valid boundary. Keep its beginning.
        let mut boundary = Reader {
            offset: resumed.offset,
            ..Reader::top()
        };
        assert!(poll(&mut boundary).is_empty());
        writeln!(log, "tial").unwrap();
        assert_eq!(poll(&mut boundary), [Some(b"partial".to_vec())]);
        drop(log);

        // Rotation starts a shorter file at zero.
        let mut log = fresh(&path, &previous, 1).unwrap();
        writeln!(log, "fresh").unwrap();
        assert_eq!(poll(&mut boundary), [Some(b"fresh".to_vec())]);
        assert!(previous.exists());

        // An old in-memory skip cannot hide a complete event at a verified boundary.
        let mut stale = Reader {
            offset: boundary.offset,
            skipping: true,
        };
        writeln!(log, "next").unwrap();
        assert_eq!(poll(&mut stale), [Some(b"next".to_vec())]);
    }

    #[test]
    fn worker_links_follow_the_supervisors_build_and_update_folder() {
        assert!(PASSED.contains(&tether_service::BUNDLE_IDENTIFIER_VARIABLE));
        assert!(PASSED.contains(&"XDG_STATE_HOME"));
        assert!(!PASSED.contains(&"TETHER_HUB_API_TOKEN"));
        assert!(!PASSED.contains(&tether_android_host::container::DISK_VARIABLE));
    }

    #[test]
    fn the_token_travels_in_the_environment_never_in_arguments() {
        let file: WorkersFile = serde_json::from_value(serde_json::json!({"version":1,
            "hub":"https://hub.example.com","pool":"/Users/someone/pool","state":"/Users/someone/state",
            "tokens":"/Users/someone/tokens","limits":{"approve":["tap"]},
            "targets":[{"baseline":"phone@1#abc","ready":1}]})).unwrap();
        let args = arguments(&file, 2, &file.targets[0], Some(Platform::Ios), true, 900);
        assert!(
            args.windows(2)
                .any(|w| w == ["--fleet-worker-idle", "900s"])
        );
        assert!(
            args.windows(2)
                .any(|w| w == ["--state-dir", "/Users/someone/state/slots/2/daemon"])
        );
        assert!(args.windows(2).any(|w| w == ["--allow", "tap"]));
        assert!(!args.iter().any(|a| a.contains("token")));
        assert!(!args.iter().any(|a| a.contains("sandbox")));
        let mut target = file.targets[0].clone();
        target.sandbox = Some(Default::default());
        let args = arguments(&file, 2, &target, Some(Platform::Ios), true, 900);
        assert!(args.contains(&"--fleet-simulator-sandbox".to_owned()));
        assert!(!args.contains(&"--fleet-simulator-sandbox-ports".to_owned()));
        target.sandbox.as_mut().unwrap().ports =
            tether_hub_link::lease::port_list::PortList::parse("8081,3000-3010").unwrap();
        let args = arguments(&file, 2, &target, Some(Platform::Ios), true, 900);
        assert!(
            args.windows(2)
                .any(|w| w == ["--fleet-simulator-sandbox-ports", "8081,3000-3010"])
        );
    }

    #[test]
    fn a_worker_that_makes_its_device_later_gets_the_rules_and_no_baseline() {
        let file: WorkersFile = serde_json::from_value(serde_json::json!({"version":1,
            "hub":"https://hub.example.com","pool":"/Users/someone/pool","state":"/Users/someone/state",
            "tokens":"/Users/someone/tokens","daemon":"/usr/local/bin/tether",
            "targets":[{"create":{"platform":"ios","models":["*"],"os":["26.*"]},"slots":1}]}))
        .unwrap();
        let args = arguments(&file, 1, &file.targets[0], Some(Platform::Ios), false, 900);
        let rules = r#"{"platform":"ios","models":["*"],"os":["26.*"]}"#;
        assert!(args.windows(2).any(|w| w == ["--fleet-create", rules]));
        for other in [
            "--fleet-baseline",
            "--fleet-worker-warm",
            "--fleet-worker-idle",
        ] {
            assert!(!args.iter().any(|arg| arg == other), "{other}");
        }
    }

    #[test]
    fn a_worker_without_a_mac_gets_the_same_arguments_and_reads_them_all() {
        let file: WorkersFile = serde_json::from_value(serde_json::json!({"version":1,
            "hub":"https://hub.example.com","pool":"/srv/pool","state":"/srv/state",
            "tokens":"/srv/tokens","daemon":"/usr/local/bin/tether-fleet",
            "limits":{"approve":["install_app","launch_app"],"offer":["screen","adb"]},
            "targets":[{"baseline":"pixel@1","ready":1}]}))
        .unwrap();
        for warm in [true, false] {
            let args = arguments(
                &file,
                2,
                &file.targets[0],
                Some(Platform::Android),
                warm,
                900,
            );
            assert_eq!(args[..2], ["worker", "serve"]);
            for offered in ["--fleet-agent-screen", "--fleet-agent-adb"] {
                assert!(args.iter().any(|arg| arg == offered), "{offered}");
            }
            assert_eq!(crate::workers::serve::accepts(&args), Ok(()));
        }
        let mut ruled = file.clone();
        ruled.limits.pressure = Some(crate::workers::config::PressureLimit::Warn);
        ruled.limits.free_memory = Some(20);
        for warm in [true, false] {
            let args = arguments(
                &ruled,
                2,
                &ruled.targets[0],
                Some(Platform::Android),
                warm,
                900,
            );
            let has = |pair: [&str; 2]| args.windows(2).any(|words| words == pair);
            assert_eq!(has(["--warm-pressure", "warn"]), warm);
            assert_eq!(has(["--warm-free-memory", "20"]), warm);
            assert_eq!(crate::workers::serve::accepts(&args), Ok(()));
        }
        let plain = arguments(
            &file,
            2,
            &file.targets[0],
            Some(Platform::Android),
            true,
            900,
        );
        assert!(!plain.iter().any(|arg| arg.starts_with("--warm-")));
        let mut refused = file.clone();
        refused.limits.approve = vec!["install.app".into()];
        assert!(
            crate::workers::serve::accepts(&arguments(
                &refused,
                2,
                &refused.targets[0],
                Some(Platform::Android),
                true,
                900
            ))
            .is_err()
        );
    }

    #[test]
    fn a_worker_is_told_what_to_offer_and_a_simulators_never_adb() {
        let file: WorkersFile = serde_json::from_value(serde_json::json!({"version":1,
            "hub":"https://hub.example.com","pool":"/Users/someone/pool","state":"/Users/someone/state",
            "tokens":"/Users/someone/tokens","limits":{"offer":["adb","ports"]},
            "targets":[{"baseline":"phone@1","ready":2}]})).unwrap();
        let offered = |target: &Target, platform| {
            let args = arguments(&file, 1, target, platform, false, 900);
            let offer =
                |arg: &String| arg.starts_with("--fleet-agent-") && !arg.ends_with("access");
            args.into_iter().filter(offer).collect::<Vec<_>>()
        };
        let phone = &file.targets[0];
        let either: Target = serde_json::from_value(serde_json::json!({
            "create":{"platform":"any","models":["*"],"os":["*"]},"slots":1
        }))
        .unwrap();
        let both = ["--fleet-agent-ports", "--fleet-agent-adb"];
        assert_eq!(offered(phone, Some(Platform::Ios)), both[..1]);
        assert_eq!(offered(phone, Some(Platform::Android)), both);
        assert_eq!(offered(&either, None), both);
        assert_eq!(offered(phone, None), both[..1]);
        let mut silent = file.clone();
        silent.limits.offer.clear();
        let args = arguments(&silent, 1, phone, Some(Platform::Android), false, 900);
        assert!(!args.iter().any(|arg| arg == "--fleet-agent-adb"));
    }

    #[test]
    fn every_worker_takes_a_free_port_so_that_several_can_run_on_one_mac() {
        let file: WorkersFile = serde_json::from_value(serde_json::json!({"version":1,
            "hub":"https://hub.example.com","pool":"/Users/someone/pool","state":"/Users/someone/state",
            "tokens":"/Users/someone/tokens","limits":{},
            "targets":[{"baseline":"phone@1","ready":2}]})).unwrap();
        for (slot, warm) in [(1, true), (2, false)] {
            let args = arguments(
                &file,
                slot,
                &file.targets[0],
                Some(Platform::Ios),
                warm,
                900,
            );
            assert!(args.windows(2).any(|w| w == ["--port", "0"]), "{args:?}");
        }
    }
}
