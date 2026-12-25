//! The service manager: `launchctl` in the user's `gui/<uid>` domain on macOS, `systemctl --user`
//! on Linux. Every call goes through a [`System`], which the programs make with [`Live`] and
//! tests replace with a stand-in ([`fake`]), so no test loads a unit where it runs.

use std::path::Path;
use std::time::Duration;

use crate::Platform;
use crate::wsl::Machine;

/// What a program printed and whether it succeeded.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Ran {
    pub success: bool,
    /// The exit status; `None` when the program did not run or a signal ended it.
    pub status: Option<i32>,
    pub stdout: String,
    pub stderr: String,
}

/// The machine: runs the service manager's programs, sleeps, and knows the user.
pub trait System: Sync {
    fn run(&self, program: &str, arguments: &[String]) -> Ran;
    fn sleep(&self, duration: Duration);
    fn uid(&self) -> u32;
    /// Whether a process with this id still exists.
    fn alive(&self, pid: u32) -> bool;
    /// Whether this is a distribution inside Windows, and whether systemd runs. Asked on Linux.
    fn machine(&self) -> Machine {
        Machine::read(Path::new("/"))
    }
}

/// The real machine.
pub struct Live;

impl System for Live {
    fn run(&self, program: &str, arguments: &[String]) -> Ran {
        match std::process::Command::new(program)
            .args(arguments)
            .stdin(std::process::Stdio::null())
            .output()
        {
            Ok(output) => Ran {
                success: output.status.success(),
                status: output.status.code(),
                stdout: String::from_utf8_lossy(&output.stdout).into_owned(),
                stderr: String::from_utf8_lossy(&output.stderr).into_owned(),
            },
            Err(error) => Ran {
                success: false,
                status: None,
                stdout: String::new(),
                stderr: format!("could not run {program}: {error}"),
            },
        }
    }

    fn sleep(&self, duration: Duration) {
        std::thread::sleep(duration);
    }

    fn uid(&self) -> u32 {
        crate::files::current_user()
    }

    fn alive(&self, pid: u32) -> bool {
        let Ok(pid) = libc::pid_t::try_from(pid) else {
            return false;
        };
        // SAFETY: signal 0 only asks whether the process exists.
        let found = unsafe { libc::kill(pid, 0) } == 0;
        found || std::io::Error::last_os_error().raw_os_error() == Some(libc::EPERM)
    }
}

/// Where a service stands with its manager.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Loaded {
    Running {
        pid: u32,
    },
    /// Known to the manager, not running.
    Stopped,
    /// Not known to the manager (stopped until the next login on macOS).
    NotLoaded,
    /// No user session to ask: nobody logged in, or no user bus.
    NoSession,
}

/// What the manager knows about a service.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Query {
    pub loaded: Loaded,
    /// The last exit: `exit 1`, `signal 9`; `None` before the first or after a clean one.
    pub last_exit: Option<String>,
    /// How often the manager started it since it was loaded.
    pub runs: u32,
}

impl Query {
    pub fn running(&self) -> Option<u32> {
        match self.loaded {
            Loaded::Running { pid } => Some(pid),
            _ => None,
        }
    }
}

/// The parent of a process, from `ps`.
pub fn parent_of(system: &dyn System, pid: u32) -> Option<u32> {
    let ran = system.run("/bin/ps", &words(&["-o", "ppid=", "-p", &pid.to_string()]));
    if !ran.success {
        return None;
    }
    ran.stdout.trim().parse().ok()
}

/// Whether the process `pid` is the service `service` or a child of it: the daemon that
/// `tether serve` or `tether hub serve --join` started, or `tether serve` itself after it
/// became the daemon.
pub fn belongs_to(system: &dyn System, pid: u32, service: u32) -> bool {
    pid == service || parent_of(system, pid) == Some(service)
}

/// The programs this crate runs, by absolute path where the system has a fixed one.
fn launchctl() -> &'static str {
    "/bin/launchctl"
}

fn on_path(names: &[&'static str]) -> &'static str {
    names
        .iter()
        .find(|name| Path::new(name).exists())
        .copied()
        .unwrap_or(names[0])
}

fn systemctl() -> &'static str {
    on_path(&["/usr/bin/systemctl", "/bin/systemctl"])
}

pub(crate) fn journalctl() -> &'static str {
    on_path(&["/usr/bin/journalctl", "/bin/journalctl"])
}

fn loginctl() -> &'static str {
    on_path(&["/usr/bin/loginctl", "/bin/loginctl"])
}

/// `launchctl bootout`'s status while the job is still stopping: "Operation now in progress".
const STILL_STOPPING: i32 = 36;

/// Reads `launchctl print gui/<uid>/<label>`.
pub fn read_launchd(text: &str) -> Query {
    let field = |name: &str| {
        text.lines().find_map(|line| {
            let (key, value) = line.trim().split_once(" = ")?;
            (key == name).then(|| value.trim().to_owned())
        })
    };
    // A job with a process runs, whatever its state word says.
    let pid = field("pid").and_then(|pid| pid.parse::<u32>().ok());
    let code = field("last exit code").filter(|code| code != "0" && !code.starts_with('('));
    let last_exit = match (
        field("last terminating signal"),
        code,
        field("last exit reason"),
    ) {
        (Some(signal), _, _) => Some(format!("signal {signal}")),
        (None, Some(code), _) => Some(format!("exit {code}")),
        (None, None, Some(reason)) => Some(format!("ended by the system: {reason}")),
        _ => None,
    };
    Query {
        loaded: match pid {
            Some(pid) => Loaded::Running { pid },
            None => Loaded::Stopped,
        },
        last_exit,
        runs: field("runs")
            .and_then(|runs| runs.parse().ok())
            .unwrap_or(0),
    }
}

/// Reads `systemctl --user show <unit> --property=…`.
pub fn read_systemd(text: &str) -> Query {
    let field = |name: &str| {
        text.lines().find_map(|line| {
            let (key, value) = line.split_once('=')?;
            (key == name).then(|| value.trim().to_owned())
        })
    };
    let pid = field("MainPID")
        .and_then(|pid| pid.parse::<u32>().ok())
        .filter(|pid| *pid > 0);
    let active = field("ActiveState").unwrap_or_default();
    let loaded = if field("LoadState").as_deref() != Some("loaded") {
        Loaded::NotLoaded
    } else {
        match pid {
            Some(pid) if active != "inactive" && active != "failed" => Loaded::Running { pid },
            _ => Loaded::Stopped,
        }
    };
    // ExecMainCode: 0 never ran, 1 exited, 2 killed, 3 dumped.
    let code = field("ExecMainCode").unwrap_or_default();
    let status = field("ExecMainStatus").unwrap_or_default();
    let last_exit = match code.as_str() {
        "2" | "3" => Some(format!("signal {status}")),
        "1" if status != "0" => Some(format!("exit {status}")),
        _ => None,
    };
    let started = pid.is_some() || (code != "0" && !code.is_empty());
    // NRestarts counts the starts after the first.
    let restarts: u32 = field("NRestarts")
        .and_then(|runs| runs.parse().ok())
        .unwrap_or(0);
    Query {
        loaded,
        last_exit,
        runs: if started { restarts + 1 } else { restarts },
    }
}

fn words(list: &[&str]) -> Vec<String> {
    list.iter().map(|word| (*word).to_owned()).collect()
}

/// A service manager for one user.
pub struct Manager<'a> {
    pub platform: Platform,
    pub system: &'a dyn System,
}

impl Manager<'_> {
    fn domain(&self) -> String {
        format!("gui/{}", self.system.uid())
    }

    fn launchctl(&self, arguments: &[&str]) -> Ran {
        self.system.run(launchctl(), &words(arguments))
    }

    fn systemctl(&self, arguments: &[&str]) -> Ran {
        let mut all = vec!["--user"];
        all.extend_from_slice(arguments);
        self.system.run(systemctl(), &words(&all))
    }

    /// `id` is the launchd label or the systemd unit's name.
    pub fn query(&self, id: &str) -> Query {
        let unknown = |loaded| Query {
            loaded,
            last_exit: None,
            runs: 0,
        };
        match self.platform {
            Platform::Launchd => {
                let ran = self.launchctl(&["print", &format!("{}/{id}", self.domain())]);
                if ran.success {
                    return read_launchd(&ran.stdout);
                }
                if self.launchctl(&["print", &self.domain()]).success {
                    unknown(Loaded::NotLoaded)
                } else {
                    unknown(Loaded::NoSession)
                }
            }
            Platform::Systemd => {
                let ran = self.systemctl(&[
                    "show",
                    id,
                    "--property=LoadState,ActiveState,MainPID,ExecMainCode,ExecMainStatus,NRestarts",
                ]);
                if ran.success {
                    read_systemd(&ran.stdout)
                } else {
                    unknown(Loaded::NoSession)
                }
            }
        }
    }

    fn checked(ran: Ran, what: &str) -> Result<(), String> {
        if ran.success {
            Ok(())
        } else {
            let reason = ran.stderr.trim();
            let reason = if reason.is_empty() {
                ran.stdout.trim()
            } else {
                reason
            };
            Err(format!("{what} failed: {reason}"))
        }
    }

    /// Loads the unit at `path` and starts it. The service must be out (see [`Self::stopped`]):
    /// launchd refuses to load a label that is still stopping.
    pub fn load(&self, id: &str, path: &Path) -> Result<(), String> {
        let path = crate::files::text(path)?;
        match self.platform {
            Platform::Launchd => {
                let target = format!("{}/{id}", self.domain());
                // A label someone disabled would not load.
                let _ = self.launchctl(&["enable", &target]);
                Self::checked(
                    self.launchctl(&["bootstrap", &self.domain(), path]),
                    "launchctl bootstrap",
                )
            }
            Platform::Systemd => {
                Self::checked(
                    self.systemctl(&["daemon-reload"]),
                    "systemctl daemon-reload",
                )?;
                Self::checked(self.systemctl(&["enable", id]), "systemctl enable")?;
                Self::checked(self.systemctl(&["start", id]), "systemctl start")
            }
        }
    }

    /// Starts a stopped service.
    pub fn start(&self, id: &str, path: &Path) -> Result<(), String> {
        match self.platform {
            Platform::Launchd => {
                let target = format!("{}/{id}", self.domain());
                if self.launchctl(&["print", &target]).success {
                    Self::checked(
                        self.launchctl(&["kickstart", &target]),
                        "launchctl kickstart",
                    )
                } else {
                    self.load(id, path)
                }
            }
            Platform::Systemd => {
                // The unit file may have changed since systemd read it.
                self.reload();
                Self::checked(self.systemctl(&["start", id]), "systemctl start")
            }
        }
    }

    /// systemd reads the unit files again; launchd reads them when it loads one.
    pub fn reload(&self) {
        if self.platform == Platform::Systemd {
            let _ = self.systemctl(&["daemon-reload"]);
        }
    }

    /// Asks the service to stop and returns without waiting for it: check [`Self::stopped`].
    /// On macOS it stays out until `start` or the next login.
    pub fn request_stop(&self, id: &str) -> Result<(), String> {
        match self.platform {
            Platform::Launchd => {
                let target = format!("{}/{id}", self.domain());
                if !self.launchctl(&["print", &target]).success {
                    return Ok(());
                }
                let ran = self.launchctl(&["bootout", &target]);
                if ran.success
                    || ran.status == Some(STILL_STOPPING)
                    || !self.launchctl(&["print", &target]).success
                {
                    Ok(())
                } else {
                    Self::checked(ran, "launchctl bootout")
                }
            }
            Platform::Systemd => Self::checked(
                self.systemctl(&["stop", "--no-block", id]),
                "systemctl stop",
            ),
        }
    }

    /// Whether the service is out: the manager no longer runs it (on macOS: no longer knows
    /// the label) and `pid`, its process from before the stop, is gone.
    pub fn stopped(&self, id: &str, pid: Option<u32>) -> bool {
        let query = self.query(id);
        let out = match self.platform {
            Platform::Launchd => matches!(query.loaded, Loaded::NotLoaded | Loaded::NoSession),
            Platform::Systemd => query.running().is_none(),
        };
        out && pid.is_none_or(|pid| !self.system.alive(pid))
    }

    /// Before the unit's file goes: the service no longer starts at login. systemd refuses this
    /// for a unit whose file is gone, and would keep a dangling link to it.
    pub fn disable(&self, id: &str) {
        if self.platform == Platform::Systemd {
            let _ = self.systemctl(&["disable", id]);
        }
    }

    /// After the unit's file is gone: the manager forgets it.
    pub fn forget(&self, id: &str) {
        if self.platform == Platform::Systemd {
            self.reload();
            let _ = self.systemctl(&["reset-failed", id]);
        }
    }

    /// Whether the user's services keep running without a login (Linux's linger). `None` when
    /// it cannot be told; macOS has no such switch.
    pub fn lingers(&self, user: &str) -> Option<bool> {
        match self.platform {
            Platform::Launchd => None,
            Platform::Systemd => {
                let ran = self.system.run(
                    loginctl(),
                    &words(&["show-user", user, "--property=Linger"]),
                );
                ran.success.then(|| ran.stdout.trim() == "Linger=yes")
            }
        }
    }

    /// How long a process has run, from `ps`.
    pub fn elapsed(&self, pid: u32) -> Option<Duration> {
        let ran = self
            .system
            .run("/bin/ps", &words(&["-o", "etime=", "-p", &pid.to_string()]));
        ran.success
            .then(|| parse_elapsed(ran.stdout.trim()))
            .flatten()
    }
}

/// `ps`'s `[[dd-]hh:]mm:ss`.
pub fn parse_elapsed(text: &str) -> Option<Duration> {
    let (days, rest) = match text.split_once('-') {
        Some((days, rest)) => (days.parse::<u64>().ok()?, rest),
        None => (0, text),
    };
    let parts = rest
        .split(':')
        .map(|part| part.parse::<u64>().ok())
        .collect::<Option<Vec<_>>>()?;
    let seconds = match parts.as_slice() {
        [minutes, seconds] => minutes * 60 + seconds,
        [hours, minutes, seconds] => hours * 3600 + minutes * 60 + seconds,
        _ => return None,
    };
    Some(Duration::from_secs(days * 86_400 + seconds))
}

/// A stand-in for `launchctl`, `systemctl`, `journalctl`, `loginctl` and `ps` that keeps the
/// services it is told about in memory and behaves like them where it matters: a stop with a
/// long cleanup leaves the process and the job in place for `stop_sleeps` sleeps, `bootout`
/// says 36 meanwhile and `bootstrap` of the same label fails with 5. A test's starter decides
/// whether a loaded service comes up.
#[cfg(any(test, feature = "testing"))]
pub mod fake {
    use std::collections::HashMap;
    use std::sync::Mutex;
    use std::time::Duration;

    use super::{Ran, System};
    use crate::wsl::Machine;

    #[derive(Clone, Debug, Default)]
    pub struct Job {
        pub path: String,
        pub pid: Option<u32>,
        pub last_exit: Option<i32>,
        pub runs: u32,
        pub enabled: bool,
    }

    /// What happens when a job starts: `Some(pid)` runs, `None` exits at once with status 1.
    pub type Starter = Box<dyn Fn(&str) -> Option<u32> + Send>;

    /// A stop in progress: sleeps left, and whether launchd forgets the job at the end.
    struct Stopping {
        left: u32,
        forget: bool,
    }

    pub struct Fake {
        pub jobs: Mutex<HashMap<String, Job>>,
        pub calls: Mutex<Vec<String>>,
        /// No user session: every call fails as it does with nobody logged in.
        pub no_session: bool,
        /// A Linux machine that systemd runs, unless a test says otherwise.
        pub machine: Machine,
        pub starter: Mutex<Starter>,
        /// How many sleeps a stop takes before the process is gone: a long cleanup.
        pub stop_sleeps: Mutex<u32>,
        pub slept: Mutex<Duration>,
        pub journal: Mutex<Vec<String>>,
        /// What `launchctl print` says for a label, instead of the job's own text.
        pub printed: Mutex<HashMap<String, String>>,
        /// The parent of each process `ps` is asked about.
        pub parents: Mutex<HashMap<u32, u32>>,
        /// Where the systemd units are: with it, `disable` refuses a unit whose file is gone.
        pub unit_folder: Mutex<Option<std::path::PathBuf>>,
        next_pid: Mutex<u32>,
        stopping: Mutex<HashMap<String, Stopping>>,
    }

    impl Default for Fake {
        fn default() -> Self {
            Self {
                jobs: Mutex::default(),
                calls: Mutex::default(),
                no_session: false,
                machine: Machine {
                    wsl: None,
                    systemd: true,
                },
                starter: Mutex::new(Box::new(|_| Some(0))),
                stop_sleeps: Mutex::new(0),
                slept: Mutex::default(),
                journal: Mutex::default(),
                printed: Mutex::default(),
                parents: Mutex::default(),
                unit_folder: Mutex::default(),
                next_pid: Mutex::new(4000),
                stopping: Mutex::default(),
            }
        }
    }

    fn ok(stdout: impl Into<String>) -> Ran {
        Ran {
            success: true,
            status: Some(0),
            stdout: stdout.into(),
            stderr: String::new(),
        }
    }

    fn failed(status: i32, stderr: &str) -> Ran {
        Ran {
            success: false,
            status: Some(status),
            stdout: String::new(),
            stderr: stderr.to_owned(),
        }
    }

    impl Fake {
        pub fn new() -> Self {
            Self::default()
        }

        pub fn with_starter(self, starter: impl Fn(&str) -> Option<u32> + Send + 'static) -> Self {
            *self.starter.lock().unwrap() = Box::new(starter);
            self
        }

        /// A system where nobody is logged in: no launchd session, no user manager.
        pub fn without_session(mut self) -> Self {
            self.no_session = true;
            self
        }

        /// The calls made, as one line each (`launchctl bootstrap gui/501 …`).
        pub fn calls(&self) -> Vec<String> {
            self.calls.lock().unwrap().clone()
        }

        pub fn job(&self, id: &str) -> Option<Job> {
            self.jobs.lock().unwrap().get(id).cloned()
        }

        /// The process of a job ends, as in a crash.
        pub fn crash(&self, id: &str, status: i32) {
            if let Some(job) = self.jobs.lock().unwrap().get_mut(id) {
                job.pid = None;
                job.last_exit = Some(status);
            }
        }

        fn launch(&self, id: &str, job: &mut Job) {
            job.runs += 1;
            let started = (self.starter.lock().unwrap())(id);
            match started {
                Some(_) => {
                    let mut next = self.next_pid.lock().unwrap();
                    *next += 1;
                    job.pid = Some(*next);
                    job.last_exit = None;
                }
                None => {
                    job.pid = None;
                    job.last_exit = Some(1);
                }
            }
        }

        fn id_of(target: &str) -> String {
            target.rsplit('/').next().unwrap_or(target).to_owned()
        }

        /// Begins a stop: at once without a cleanup, else after `stop_sleeps` sleeps. Says
        /// whether the process is still there.
        fn begin_stop(&self, id: &str, forget: bool) -> bool {
            let running = self.job(id).is_some_and(|job| job.pid.is_some());
            let sleeps = *self.stop_sleeps.lock().unwrap();
            if running && sleeps > 0 {
                self.stopping
                    .lock()
                    .unwrap()
                    .entry(id.to_owned())
                    .or_insert(Stopping {
                        left: sleeps,
                        forget,
                    });
                true
            } else {
                self.end_stop(id, forget);
                false
            }
        }

        fn end_stop(&self, id: &str, forget: bool) {
            let mut jobs = self.jobs.lock().unwrap();
            if forget {
                jobs.remove(id);
            } else if let Some(job) = jobs.get_mut(id) {
                job.pid = None;
                job.last_exit = None;
            }
        }

        fn is_stopping(&self, id: &str) -> bool {
            self.stopping.lock().unwrap().contains_key(id)
        }

        fn launchctl(&self, arguments: &[String]) -> Ran {
            if self.no_session {
                return failed(113, "Could not find domain for user gui: 501");
            }
            match arguments
                .iter()
                .map(String::as_str)
                .collect::<Vec<_>>()
                .as_slice()
            {
                ["print", target] if target.matches('/').count() == 1 => ok("gui/501 = {\n}\n"),
                ["print", target] => {
                    let id = Self::id_of(target);
                    let Some(job) = self.job(&id) else {
                        return failed(113, "Could not find service in domain for user gui: 501");
                    };
                    if let Some(text) = self.printed.lock().unwrap().get(&id) {
                        return ok(text.clone());
                    }
                    let mut text = format!("{target} = {{\n\tpath = {}\n", job.path);
                    match job.pid {
                        Some(pid) => text += &format!("\tstate = running\n\tpid = {pid}\n"),
                        None => text += "\tstate = not running\n",
                    }
                    text += &format!("\truns = {}\n", job.runs);
                    match job.last_exit {
                        Some(code) => text += &format!("\tlast exit code = {code}\n"),
                        None => text += "\tlast exit code = (never exited)\n",
                    }
                    ok(text + "}\n")
                }
                ["enable", _] => ok(""),
                ["bootstrap", _, path] => {
                    let id = std::path::Path::new(path)
                        .file_stem()
                        .unwrap()
                        .to_string_lossy()
                        .into_owned();
                    if self.job(&id).is_some() {
                        return failed(5, "Bootstrap failed: 5: Input/output error");
                    }
                    let mut job = Job {
                        path: (*path).to_owned(),
                        enabled: true,
                        ..Job::default()
                    };
                    self.launch(&id, &mut job);
                    self.jobs.lock().unwrap().insert(id, job);
                    ok("")
                }
                ["bootout", target] => {
                    let id = Self::id_of(target);
                    if self.job(&id).is_none() {
                        return failed(3, "Boot-out failed: 3: No such process");
                    }
                    if self.is_stopping(&id) || self.begin_stop(&id, true) {
                        failed(36, "Boot-out failed: 36: Operation now in progress")
                    } else {
                        ok("")
                    }
                }
                ["kickstart", flags @ .., target] => {
                    let id = Self::id_of(target);
                    let Some(mut job) = self.job(&id) else {
                        return failed(113, "Could not find service");
                    };
                    if job.pid.is_none() || flags.contains(&"-k") {
                        self.launch(&id, &mut job);
                    }
                    self.jobs.lock().unwrap().insert(id, job);
                    ok("")
                }
                _ => failed(64, "unexpected launchctl call"),
            }
        }

        fn systemctl(&self, arguments: &[String]) -> Ran {
            if self.no_session {
                return failed(1, "Failed to connect to bus: No medium found");
            }
            let words: Vec<&str> = arguments.iter().map(String::as_str).collect();
            match words.as_slice() {
                ["--user", "daemon-reload"] => ok(""),
                ["--user", "enable", id] => {
                    self.jobs
                        .lock()
                        .unwrap()
                        .entry((*id).to_owned())
                        .or_default()
                        .enabled = true;
                    ok("")
                }
                ["--user", "disable", id] => {
                    let folder = self.unit_folder.lock().unwrap().clone();
                    if folder.is_some_and(|folder| !folder.join(id).exists()) {
                        return failed(1, "Failed to disable unit: Unit file does not exist.");
                    }
                    if let Some(job) = self.jobs.lock().unwrap().get_mut(*id) {
                        job.enabled = false;
                    }
                    ok("")
                }
                ["--user", "reset-failed", id] => {
                    let mut jobs = self.jobs.lock().unwrap();
                    if jobs
                        .get(*id)
                        .is_some_and(|job| !job.enabled && job.pid.is_none())
                    {
                        jobs.remove(*id);
                    }
                    ok("")
                }
                ["--user", verb @ ("start" | "restart"), id] => {
                    if self.is_stopping(id) {
                        return failed(1, "Job canceled: the unit is still stopping");
                    }
                    let mut job = self.job(id).unwrap_or_default();
                    if job.pid.is_none() || *verb == "restart" {
                        self.launch(id, &mut job);
                    }
                    self.jobs.lock().unwrap().insert((*id).to_owned(), job);
                    ok("")
                }
                ["--user", "stop", "--no-block", id] => {
                    if !self.is_stopping(id) {
                        self.begin_stop(id, false);
                    }
                    ok("")
                }
                ["--user", "show", id, _] => match self.job(id) {
                    None => ok(
                        "LoadState=not-found\nActiveState=inactive\nMainPID=0\nExecMainCode=0\nNRestarts=0\n",
                    ),
                    Some(job) => {
                        let (code, status) = match job.last_exit {
                            Some(status) => (1, status),
                            None if job.runs > 0 => (1, 0),
                            None => (0, 0),
                        };
                        let active = if self.is_stopping(id) {
                            "deactivating"
                        } else if job.pid.is_some() {
                            "active"
                        } else {
                            "failed"
                        };
                        ok(format!(
                            "LoadState=loaded\nActiveState={active}\nMainPID={}\nExecMainCode={code}\nExecMainStatus={status}\nNRestarts={}\n",
                            job.pid.unwrap_or(0),
                            job.runs.saturating_sub(1),
                        ))
                    }
                },
                _ => failed(1, "unexpected systemctl call"),
            }
        }
    }

    impl System for Fake {
        fn run(&self, program: &str, arguments: &[String]) -> Ran {
            let name = program.rsplit('/').next().unwrap_or(program);
            self.calls
                .lock()
                .unwrap()
                .push(format!("{name} {}", arguments.join(" ")));
            match name {
                "launchctl" => self.launchctl(arguments),
                "systemctl" => self.systemctl(arguments),
                "loginctl" => ok("Linger=no\n"),
                "ps" if arguments.iter().any(|word| word == "ppid=") => {
                    let pid = arguments.last().and_then(|pid| pid.parse::<u32>().ok());
                    match pid.and_then(|pid| self.parents.lock().unwrap().get(&pid).copied()) {
                        Some(parent) => ok(format!("{parent}\n")),
                        None => failed(1, ""),
                    }
                }
                "ps" => ok("01:02:03\n"),
                "journalctl" => ok(self.journal.lock().unwrap().join("\n")),
                _ => failed(127, "unexpected program"),
            }
        }

        /// Time passes: every stop in progress comes one sleep closer to its end.
        fn sleep(&self, duration: Duration) {
            *self.slept.lock().unwrap() += duration;
            let mut ended = Vec::new();
            self.stopping.lock().unwrap().retain(|id, stopping| {
                stopping.left = stopping.left.saturating_sub(1);
                if stopping.left == 0 {
                    ended.push((id.clone(), stopping.forget));
                }
                stopping.left > 0
            });
            for (id, forget) in ended {
                self.end_stop(&id, forget);
            }
        }

        fn uid(&self) -> u32 {
            501
        }

        fn machine(&self) -> Machine {
            self.machine
        }

        fn alive(&self, pid: u32) -> bool {
            self.jobs
                .lock()
                .unwrap()
                .values()
                .any(|job| job.pid == Some(pid))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_elapsed_times() {
        assert_eq!(parse_elapsed("05:09"), Some(Duration::from_secs(309)));
        assert_eq!(parse_elapsed("01:02:03"), Some(Duration::from_secs(3723)));
        assert_eq!(
            parse_elapsed("2-00:00:01"),
            Some(Duration::from_secs(172_801))
        );
        assert_eq!(parse_elapsed("x"), None);
    }

    #[test]
    fn reads_what_launchctl_and_systemctl_say() {
        let fake = fake::Fake::new();
        for platform in [Platform::Launchd, Platform::Systemd] {
            let manager = Manager {
                platform,
                system: &fake,
            };
            let id = "dev.tether.Tether.service.hub";
            assert_eq!(manager.query(id).loaded, Loaded::NotLoaded);
            manager
                .load(id, Path::new("/x/dev.tether.Tether.service.hub.plist"))
                .unwrap();
            assert!(manager.query(id).running().is_some());
            fake.crash(id, 3);
            let query = manager.query(id);
            assert_eq!(query.loaded, Loaded::Stopped);
            assert_eq!(query.last_exit.as_deref(), Some("exit 3"));
            manager.request_stop(id).unwrap();
            assert!(manager.stopped(id, None));
            fake.jobs.lock().unwrap().clear();
        }
        let none = fake::Fake::new().without_session();
        for platform in [Platform::Launchd, Platform::Systemd] {
            let manager = Manager {
                platform,
                system: &none,
            };
            assert_eq!(manager.query("x").loaded, Loaded::NoSession);
        }
    }

    #[test]
    fn reads_how_launchd_says_a_job_ended() {
        // From `launchctl print` on macOS 27: a program that cannot start.
        let spawn_failed = "gui/501/x = {\n\tstate = spawn scheduled\n\truns = 4\n\tlast exit code = 78: EX_CONFIG\n\tjob state = spawn failed\n}\n";
        let query = read_launchd(spawn_failed);
        assert_eq!(query.loaded, Loaded::Stopped);
        assert_eq!(query.last_exit.as_deref(), Some("exit 78: EX_CONFIG"));
        assert_eq!(query.runs, 4);
        // An abort: a signal and no exit code.
        let abort = "gui/501/x = {\n\tstate = not running\n\truns = 1\n\tlast terminating signal = Abort trap: 6\n}\n";
        assert_eq!(
            read_launchd(abort).last_exit.as_deref(),
            Some("signal Abort trap: 6")
        );
        // Ended for memory: neither, only a reason.
        let jetsam = "gui/501/x = {\n\tstate = not running\n\tlast exit reason = JETSAM_REASON_MEMORY_IDLE_EXIT\n}\n";
        assert_eq!(
            read_launchd(jetsam).last_exit.as_deref(),
            Some("ended by the system: JETSAM_REASON_MEMORY_IDLE_EXIT")
        );
        // A job with a process runs, whatever its state word.
        let stopping =
            "gui/501/x = {\n\tstate = exiting\n\tpid = 812\n\tlast exit code = (never exited)\n}\n";
        assert_eq!(read_launchd(stopping).loaded, Loaded::Running { pid: 812 });
        assert_eq!(read_launchd(stopping).last_exit, None);
    }

    #[test]
    fn counts_systemd_starts_from_its_restarts() {
        let text = "LoadState=loaded\nActiveState=active\nMainPID=90\nExecMainCode=0\nExecMainStatus=0\nNRestarts=2\n";
        let query = read_systemd(text);
        assert_eq!(query.loaded, Loaded::Running { pid: 90 });
        assert_eq!(query.runs, 3);
        let never = "LoadState=loaded\nActiveState=inactive\nMainPID=0\nExecMainCode=0\nExecMainStatus=0\nNRestarts=0\n";
        assert_eq!(read_systemd(never).runs, 0);
        assert_eq!(read_systemd(never).loaded, Loaded::Stopped);
        let killed = "LoadState=loaded\nActiveState=failed\nMainPID=0\nExecMainCode=2\nExecMainStatus=9\nNRestarts=0\n";
        assert_eq!(read_systemd(killed).last_exit.as_deref(), Some("signal 9"));
        let stopping =
            "LoadState=loaded\nActiveState=deactivating\nMainPID=91\nExecMainCode=0\nNRestarts=0\n";
        assert_eq!(read_systemd(stopping).loaded, Loaded::Running { pid: 91 });
    }

    #[test]
    fn a_slow_stop_is_still_stopping_not_a_failure() {
        for platform in [Platform::Launchd, Platform::Systemd] {
            let fake = fake::Fake::new();
            let manager = Manager {
                platform,
                system: &fake,
            };
            let id = "dev.tether.Tether.service.workers";
            let path = Path::new("/x/dev.tether.Tether.service.workers.plist");
            manager.load(id, path).unwrap();
            let pid = manager.query(id).running().unwrap();
            *fake.stop_sleeps.lock().unwrap() = 3;
            manager.request_stop(id).unwrap();
            assert!(!manager.stopped(id, Some(pid)));
            assert!(fake.alive(pid));
            if platform == Platform::Launchd {
                // launchd still lists the label and will not load it again yet.
                assert!(
                    manager
                        .load(id, path)
                        .unwrap_err()
                        .contains("5: Input/output error")
                );
                assert!(
                    fake.calls()
                        .iter()
                        .any(|call| call.starts_with("launchctl bootout"))
                );
            }
            for _ in 0..3 {
                fake.sleep(Duration::from_millis(250));
            }
            assert!(manager.stopped(id, Some(pid)));
            assert!(!fake.alive(pid));
            manager.load(id, path).unwrap();
            assert_ne!(manager.query(id).running(), Some(pid));
        }
    }
}
