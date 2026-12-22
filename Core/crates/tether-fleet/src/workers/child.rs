//! Starting one worker process and reading what it says. The worker writes to a private log file,
//! never to a pipe, so it keeps running and finishes its lease if the supervisor goes away.
use std::fs::{File, OpenOptions};
use std::io::{Read, Seek, SeekFrom};
use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};

use rustix::process::{Pid, Signal, kill_process};

use super::config::WorkersFile;
use super::slots::SlotRecord;
use super::store;

pub const LOG_LIMIT: u64 = 10 << 20;
pub const LINE_LIMIT: usize = 64 << 10;
const READ_CHUNK: u64 = 1 << 20;
/// Variables a worker may need from the supervisor's environment. Everything else is left out.
pub const PASSED: &[&str] = &[
    "HOME",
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
];
/// A worker's process begins within this time after its record was written.
const SPAWN_WINDOW_MS: u64 = 60_000;
pub const TOKEN_VARIABLE: &str = "TETHER_HUB_TOKEN";
/// What happened to the slot while no worker had a link (see `SlotRecord::past_text`). A worker
/// from before it ignores it.
pub const PAST_VARIABLE: &str = "TETHER_FLEET_WORKER_PAST";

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
    if std::fs::symlink_metadata(&path).is_ok_and(|info| info.is_file() && info.len() > LOG_LIMIT) {
        let _ = OpenOptions::new()
            .write(true)
            .custom_flags(libc::O_NOFOLLOW)
            .open(&path)
            .and_then(|log| log.set_len(0));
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
    baseline: &str,
    warm: bool,
    idle_secs: u64,
) -> Vec<String> {
    let mut args = vec![
        "serve".to_owned(),
        "--json".into(),
        "--socket".into(),
        socket(file, slot).to_string_lossy().into_owned(),
        "--hub".into(),
        file.hub.clone(),
        "--fleet-agent-access".into(),
        "--fleet-agents-only".into(),
        "--detached".into(),
        // Several workers share this Mac, perhaps with someone's own Tether, and only one process
        // can have the usual browser port. The hub reaches a worker over the worker's own link.
        "--port".into(),
        "0".into(),
        "--state-dir".into(),
        file.daemon_state(slot).to_string_lossy().into_owned(),
        "--fleet-worker-pool".into(),
        file.pool.to_string_lossy().into_owned(),
        "--fleet-baseline".into(),
        baseline.to_owned(),
    ];
    if warm {
        args.extend([
            "--fleet-worker-warm".into(),
            "--fleet-worker-idle".into(),
            format!("{idle_secs}s"),
        ]);
    }
    if !file.limits.approve.is_empty() {
        args.extend(["--allow".into(), file.limits.approve.join(",")]);
    }
    args
}

fn fresh(current: &Path, previous: &Path, slot: u8) -> Result<File, String> {
    match std::fs::rename(current, previous) {
        Ok(()) => {}
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
        Err(_) => return Err(format!("Cannot keep the older log of slot {slot}.")),
    }
    let log = OpenOptions::new()
        .append(true)
        .create_new(true)
        .mode(0o600)
        .custom_flags(libc::O_NOFOLLOW | libc::O_CLOEXEC)
        .open(current)
        .map_err(|_| format!("Cannot create the log of slot {slot}."))?;
    log.set_permissions(std::fs::Permissions::from_mode(0o600))
        .map_err(|_| format!("Cannot protect the log of slot {slot}."))?;
    Ok(log)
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

pub fn spawn(
    file: &WorkersFile,
    slot: u8,
    baseline: &str,
    warm: bool,
    idle_secs: u64,
    token: &str,
    past: Option<&str>,
) -> Result<Child, String> {
    let (log, errors) = rotate(file, slot)?;
    let mut command = Command::new(file.daemon_program());
    command
        .args(arguments(file, slot, baseline, warm, idle_secs))
        .env_clear()
        .env("PATH", "/usr/bin:/bin:/usr/sbin:/sbin")
        .env(TOKEN_VARIABLE, token)
        .current_dir(file.slot_dir(slot))
        .stdin(Stdio::null())
        .stdout(log)
        .stderr(errors)
        // Its own process group: a signal to the supervisor's group never reaches the worker.
        .process_group(0);
    if let Some(past) = past {
        command.env(PAST_VARIABLE, past);
    }
    for name in PASSED {
        if let Some(value) = std::env::var_os(name) {
            command.env(name, value);
        }
    }
    command.spawn().map_err(|_| {
        format!(
            "Cannot start the worker for slot {slot}. Check daemon in the workers file, or the tether command."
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

#[cfg(not(target_os = "macos"))]
fn began_at(_: i32) -> Option<u64> {
    None
}

/// The process of a slot's worker, while it runs. macOS reuses process numbers, so the number
/// alone names nobody: it is the worker only if that process began right after its record was
/// written. Anything else at that number is a stranger and is never waited for or signalled.
pub fn worker(record: &SlotRecord) -> Option<i32> {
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

/// Reads complete lines after `offset`. A line longer than `LINE_LIMIT` is dropped and counted
/// once; `skipping` carries that across reads. A log over `LOG_LIMIT` is emptied after reading,
/// which can lose a line written at that moment: the slot then parks, never frees by mistake.
pub struct Reader {
    pub offset: u64,
    pub skipping: bool,
    pub truncated: bool,
}

impl Reader {
    /// A reader at the top of a log.
    pub fn top() -> Self {
        Self {
            offset: 0,
            skipping: false,
            truncated: false,
        }
    }

    pub fn read(&mut self, path: &Path, line: impl FnMut(Option<&[u8]>)) -> Result<(), String> {
        if self.scan(path, line)? > LOG_LIMIT {
            OpenOptions::new()
                .write(true)
                .open(path)
                .and_then(|log| log.set_len(0))
                .map_err(|_| "Cannot bound a worker log.")?;
            self.offset = 0;
            self.truncated = true;
        }
        Ok(())
    }

    /// Reads the lines and changes nothing on disk. Returns how long the log was.
    pub fn scan(
        &mut self,
        path: &Path,
        mut line: impl FnMut(Option<&[u8]>),
    ) -> Result<u64, String> {
        let mut file = match File::open(path) {
            Ok(file) => file,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(0),
            Err(_) => return Err("Cannot read a worker log.".into()),
        };
        let length = file
            .metadata()
            .map_err(|_| "Cannot read a worker log.")?
            .len();
        if length < self.offset {
            // Emptied by someone else: start again from the top.
            self.offset = 0;
        }
        loop {
            file.seek(SeekFrom::Start(self.offset))
                .map_err(|_| "Cannot read a worker log.")?;
            let mut chunk = Vec::new();
            (&mut file)
                .take(READ_CHUNK)
                .read_to_end(&mut chunk)
                .map_err(|_| "Cannot read a worker log.")?;
            if chunk.is_empty() {
                break;
            }
            let mut start = 0;
            while let Some(end) = chunk[start..].iter().position(|b| *b == b'\n') {
                let text = &chunk[start..start + end];
                if self.skipping {
                    self.skipping = false;
                } else if text.len() > LINE_LIMIT {
                    line(None);
                } else if !text.is_empty() {
                    line(Some(text));
                }
                start += end + 1;
            }
            let rest = chunk.len() - start;
            if rest > LINE_LIMIT {
                if !self.skipping {
                    line(None);
                }
                self.skipping = true;
                start = chunk.len();
            }
            self.offset += start as u64;
            if start == 0 || (chunk.len() as u64) < READ_CHUNK {
                break;
            }
        }
        Ok(length)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    #[cfg(target_os = "macos")]
    #[test]
    fn a_worker_is_known_by_when_it_began_and_not_by_its_number_alone() {
        let now = crate::workers::now_ms();
        let mut child = Command::new("/bin/sleep").arg("60").spawn().unwrap();
        let mut record = SlotRecord {
            pid: Some(child.id() as i32),
            spawned_at: Some(now),
            ..SlotRecord::default()
        };
        let mine = worker(&record);
        // The same number in a record from an hour ago belonged to another process.
        record.spawned_at = Some(now - 3_600_000);
        let reused = worker(&record);
        record.spawned_at = None;
        let undated = worker(&record);
        child.kill().unwrap();
        child.wait().unwrap();
        record.spawned_at = Some(now);
        assert_eq!(mine, record.pid);
        assert_eq!(reused, None);
        assert_eq!(undated, None);
        assert_eq!(worker(&record), None, "it is gone");
    }

    #[test]
    fn huge_lines_are_dropped_partial_lines_wait_and_big_logs_are_emptied() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("current.log");
        let mut log = OpenOptions::new()
            .append(true)
            .create(true)
            .open(&path)
            .unwrap();
        writeln!(log, "{{\"event\":\"a\"}}").unwrap();
        log.write_all(&vec![b'x'; LINE_LIMIT + 10]).unwrap();
        write!(log, "{{\"event\":\"par").unwrap();
        let mut reader = Reader {
            offset: 0,
            skipping: false,
            truncated: false,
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
        assert!(reader.truncated);
        assert_eq!(std::fs::metadata(&path).unwrap().len(), 0);
    }

    #[test]
    fn the_token_travels_in_the_environment_never_in_arguments() {
        let file: WorkersFile = serde_json::from_value(serde_json::json!({"version":1,
            "hub":"https://hub.example.com","pool":"/Users/someone/pool","state":"/Users/someone/state",
            "tokens":"/Users/someone/tokens","limits":{"approve":["tap"]},
            "targets":[{"baseline":"phone@1","ready":1}]})).unwrap();
        let args = arguments(&file, 2, "phone@1#abc", true, 900);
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
    }

    #[test]
    fn every_worker_takes_a_free_port_so_that_several_can_run_on_one_mac() {
        let file: WorkersFile = serde_json::from_value(serde_json::json!({"version":1,
            "hub":"https://hub.example.com","pool":"/Users/someone/pool","state":"/Users/someone/state",
            "tokens":"/Users/someone/tokens","limits":{},
            "targets":[{"baseline":"phone@1","ready":2}]})).unwrap();
        for (slot, warm) in [(1, true), (2, false)] {
            let args = arguments(&file, slot, "phone@1", warm, 900);
            assert!(args.windows(2).any(|w| w == ["--port", "0"]), "{args:?}");
        }
    }
}
