//! Whole updates in a temporary folder: `brew` and `npm` are small scripts there, launchd is
//! `tether_service`'s stand-in, and a program is a script that says its version.

use std::collections::HashMap;
use std::fs;
use std::io::{Read as _, Write as _};
use std::os::unix::fs::PermissionsExt;
use std::os::unix::net::UnixListener;
use std::panic::{AssertUnwindSafe, catch_unwind, resume_unwind};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering::SeqCst};
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime};

use tether_service::manager::fake::Fake;
use tether_service::manager::{Ran, System};
use tether_service::ops::{self, Context, Goal, Sign};
use tether_service::unit::{self, Installed, Unit};
use tether_service::{Home, Identity, Kind, Platform, Service, files, log};
use tether_update::package::{FORMULA, Method, Package};
use tether_update::state::{Folder, LinkNote, Lock, State, now};
use tether_update::worker::{Ask, Limits, Machine};
use tether_update::{Noted, Outcome, Reason, Request, Stage, Version, command, launch};

#[path = "updates/rollout.rs"]
mod rollout;
#[path = "../examples/rollout/runner.rs"]
mod rollout_runner;

const OLD: &str = "0.7.0";
const NEW: &str = "0.8.0";
const LAUNCHD: Platform = Platform::Launchd;

/// Puts version `$1` where the package manager keeps it.
const NPM: &str = r#"#!/bin/sh
prefix=$(cd "$(dirname "$0")/.." && pwd)
echo "$*" >> "$prefix/calls"
newest=$(cat "$prefix/newest")
case "$1" in
view)
  wanted=${2##*tether}
  if [ -z "$wanted" ] || [ "$wanted" = "@$newest" ]; then echo "\"$newest\""; else exit 1; fi ;;
install)
  echo "a line of the package manager from $prefix"
  [ -f "$prefix/fails" ] && exit 1
  for last; do :; done
  version=${last##*@}
  [ -f "$prefix/brings" ] && version=$(cat "$prefix/brings")
  bin="$prefix/lib/node_modules/@tether-cli/tether/bin"
  for name in tether tether-fleet; do
    printf '#!/bin/sh\necho tether %s\n' "$version" > "$bin/$name.new"
    if [ "$name" = tether-fleet ] && [ -f "$prefix/fixture-worker" ]; then
      cp "$prefix/fixture-worker" "$bin/$name.new" || exit 1
    fi
    chmod 755 "$bin/$name.new"
    mv "$bin/$name.new" "$bin/$name"
  done ;;
*) exit 2 ;;
esac
"#;

const BREW: &str = r#"#!/bin/sh
prefix=$(cd "$(dirname "$0")/.." && pwd)
echo "$*" >> "$prefix/calls"
version=$(cat "$prefix/newest")
case "$1" in
update) ;;
info) echo "{\"formulae\":[{\"versions\":{\"stable\":\"$version\"}}]}" ;;
upgrade)
  bin="$prefix/Cellar/tether/$version/libexec/bin"
  mkdir -p "$bin"
  echo '{"source":{"tap":"ldakhoa/tether"}}' > "$prefix/Cellar/tether/$version/INSTALL_RECEIPT.json"
  for name in tether tether-fleet; do
    printf '#!/bin/sh\necho tether %s\n' "$version" > "$bin/$name"
    chmod 755 "$bin/$name"
    ln -sf "../Cellar/tether/$version/libexec/bin/$name" "$prefix/bin/$name"
  done ;;
*) exit 2 ;;
esac
"#;

fn version(text: &str) -> Version {
    Version::parse(text).unwrap()
}

/// Writes a program that can be started at once. `cp` makes the file, because Linux refuses to run
/// one that is open for writing, and a program another test starts meanwhile would inherit it open
/// from this process.
fn script(path: &Path, text: &str) {
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    let mut draft = path.as_os_str().to_owned();
    draft.push(".draft");
    fs::write(&draft, text).unwrap();
    fs::set_permissions(&draft, fs::Permissions::from_mode(0o755)).unwrap();
    let copied = std::process::Command::new("cp")
        .arg("-p")
        .args([draft.as_os_str(), path.as_os_str()])
        .status()
        .unwrap();
    assert!(copied.success());
    fs::remove_file(draft).unwrap();
}

fn program(path: &Path, version: &str) {
    script(path, &format!("#!/bin/sh\necho tether {version}\n"));
}

/// The updater is killed: it unwinds without a word, and its locks open.
struct Killed;

/// A Mac with one installation of Tether and some services.
struct Rig {
    _place: tempfile::TempDir,
    root: PathBuf,
    method: Method,
    fake: Fake,
    /// Versions that end as soon as they start.
    dies: Mutex<Vec<&'static str>>,
    /// Versions that run and never answer, for one kind (`hub 0.8.0`) or for all.
    silent: Arc<Mutex<Vec<&'static str>>>,
    /// Versions the hub does not take.
    apart: Mutex<Vec<&'static str>>,
    /// The version each kind of service started with last.
    up: Arc<Mutex<HashMap<&'static str, String>>>,
    /// Whether the workers service has a supervisor with the targets `a@1` and `b@1`, whose
    /// workers have links of their own.
    supervised: AtomicBool,
    /// Targets no worker of a version connects for (`b@1 0.8.0`), and those of them the
    /// supervisor gave up on.
    short: Mutex<Vec<&'static str>>,
    stopped: Mutex<Vec<&'static str>>,
    /// What the Mac's hub link does: whether it is there, whether its hub keeps devices back,
    /// how many agents still hold, and whether they ever finish.
    linked: AtomicBool,
    pauses: AtomicBool,
    holds: AtomicU64,
    keep: AtomicBool,
    /// How many calls the updater made, and the one it does not survive.
    steps: AtomicU32,
    killed_at: AtomicU32,
    /// How many calls the last update made.
    took: AtomicU32,
}

impl System for Rig {
    fn run(&self, program: &str, arguments: &[String]) -> Ran {
        self.step();
        match program {
            "/bin/launchctl" if arguments[0] == "bootstrap" => self.load(arguments),
            "/bin/launchctl" | "/bin/ps" => self.fake.run(program, arguments),
            _ => {
                assert!(
                    program.starts_with(self.root.to_str().unwrap()),
                    "{program}"
                );
                assert_eq!(arguments, ["--version"]);
                let says = says(Path::new(program));
                Ran {
                    success: says.is_some(),
                    status: Some(says.is_none().into()),
                    stdout: says
                        .map(|says| format!("tether {says}\n"))
                        .unwrap_or_default(),
                    stderr: String::new(),
                }
            }
        }
    }

    fn sleep(&self, duration: Duration) {
        self.step();
        self.fake.sleep(duration);
        self.link();
    }

    fn uid(&self) -> u32 {
        self.fake.uid()
    }

    fn alive(&self, pid: u32) -> bool {
        self.fake.alive(pid)
    }
}

/// The version the script at `path` prints.
fn says(path: &Path) -> Option<String> {
    let text = fs::read_to_string(path).ok()?;
    Some(text.split_whitespace().last()?.to_owned())
}

/// Takes the lock of the updates. A program that another test starts at this moment has a copy of
/// its file open for an instant, and with it the lock.
fn lock(folder: &Folder) -> Lock {
    for _ in 0..500 {
        if let Some(lock) = folder.lock().unwrap() {
            return lock;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    panic!("somebody keeps the lock");
}

impl Rig {
    fn new(method: Method) -> Self {
        let place = tempfile::tempdir().unwrap();
        let root = place.path().canonicalize().unwrap();
        let rig = Self {
            _place: place,
            root,
            method,
            fake: Fake::new(),
            dies: Mutex::default(),
            silent: Arc::default(),
            apart: Mutex::default(),
            up: Arc::default(),
            supervised: AtomicBool::new(false),
            short: Mutex::default(),
            stopped: Mutex::default(),
            linked: AtomicBool::new(true),
            pauses: AtomicBool::new(true),
            holds: AtomicU64::new(0),
            keep: AtomicBool::new(false),
            steps: AtomicU32::new(0),
            killed_at: AtomicU32::new(0),
            took: AtomicU32::new(0),
        };
        fs::create_dir_all(rig.root.join("home")).unwrap();
        match method {
            Method::Linux => unreachable!("this fixture makes a Mac package"),
            Method::Npm => {
                script(&rig.prefix().join("bin/npm"), NPM);
                for name in ["tether", "tether-fleet"] {
                    program(&rig.program(name), OLD);
                }
            }
            Method::Homebrew => {
                script(&rig.prefix().join("bin/brew"), BREW);
                fs::write(rig.prefix().join("newest"), OLD).unwrap();
                let ran = std::process::Command::new(rig.prefix().join("bin/brew"))
                    .arg("upgrade")
                    .status();
                assert!(ran.unwrap().success());
                fs::remove_file(rig.prefix().join("calls")).unwrap();
            }
        }
        fs::write(rig.prefix().join("newest"), NEW).unwrap();
        rig
    }

    /// One with a Mac that joined a hub.
    fn with_mac() -> Self {
        let rig = Self::new(Method::Npm);
        rig.add(Kind::Mac);
        rig
    }

    /// One that only runs workers.
    fn with_workers() -> Self {
        let rig = Self::new(Method::Npm);
        rig.supervised.store(true, SeqCst);
        let file = serde_json::json!({"state": rig.root});
        files::write_private(&rig.workers_file(), &file.to_string()).unwrap();
        rig.add(Kind::Workers);
        rig
    }

    fn workers_file(&self) -> PathBuf {
        self.root.join("workers.json")
    }

    fn prefix(&self) -> PathBuf {
        self.root.join("prefix")
    }

    fn program(&self, name: &str) -> PathBuf {
        let bin = match self.method {
            Method::Npm => "lib/node_modules/@tether-cli/tether/bin",
            Method::Homebrew | Method::Linux => "bin",
        };
        self.prefix().join(bin).join(name)
    }

    fn home(&self) -> Home {
        Home {
            home: self.root.join("home"),
            config_home: None,
            state_home: None,
        }
    }

    /// Short, because a socket's path may have about a hundred bytes.
    fn hub_state(&self) -> PathBuf {
        self.root.join("h")
    }

    fn folder(&self) -> Folder {
        Folder::of(&self.home(), &Identity::release(), LAUNCHD)
    }

    fn context(&self) -> Context<'_> {
        Context {
            platform: LAUNCHD,
            home: self.home(),
            identity: Identity::release(),
            system: self,
            user: "someone".into(),
            command: "tether service".into(),
        }
    }

    fn with<T>(&self, act: impl FnOnce(&Machine) -> T) -> T {
        let context = self.context();
        let folder = self.folder();
        let variable =
            |name: &str| (name == "PATH").then(|| self.prefix().join("bin").display().to_string());
        let sign = |kind: Kind, _: &Installed| Ok(self.sign(kind));
        act(&Machine {
            context: &context,
            folder: &folder,
            variable: &variable,
            sign: &sign,
            in_container: false,
            limits: Limits {
                holds: Duration::from_secs(90),
                pause: Duration::from_secs(20),
                answer: Duration::from_secs(20),
                steady: Duration::from_millis(500),
                workers: Duration::from_secs(60),
            },
        })
    }

    fn sign(&self, kind: Kind) -> Sign<'static> {
        let (up, silent) = (self.up.clone(), self.silent.clone());
        Sign {
            ready: Box::new(move || {
                let up = up.lock().unwrap();
                let version = up.get(kind.word()).ok_or("not started yet")?;
                let of_kind = format!("{} {version}", kind.word());
                let silent = silent.lock().unwrap();
                if silent.iter().any(|it| *it == version || *it == of_kind) {
                    Err("no answer yet".into())
                } else {
                    Ok(())
                }
            }),
            started_by: None,
            goal: (kind == Kind::Mac).then(|| Goal {
                reached: "joined".into(),
                pending: "not joined yet".into(),
                reached_by: "Connected to the hub",
                refused_by: &["The hub refused"],
                lost_by: "Lost the hub",
                within: Duration::from_secs(20),
            }),
            occupied: Box::new(|| None),
        }
    }

    /// Installs a service and starts it.
    fn add(&self, kind: Kind) {
        let context = self.context();
        let service = Service::new(kind, None);
        let hub = self.hub_state();
        let workers = self.workers_file();
        let (name, mut words) = match kind {
            Kind::Mac => (
                "tether",
                vec!["serve", "--detached", "--hub", "https://fleet.example.com"],
            ),
            Kind::Hub => (
                "tether",
                vec!["hub", "serve", "--state-dir", hub.to_str().unwrap()],
            ),
            Kind::Workers => (
                "tether-fleet",
                vec!["worker", "run", workers.to_str().unwrap()],
            ),
        };
        let log = context
            .home
            .log_path(LAUNCHD, &context.identity, &service)
            .unwrap();
        words.extend(["--log-file", log.to_str().unwrap()]);
        let text = unit::render(
            LAUNCHD,
            &Unit {
                label: context.id(&service),
                kind,
                program: self.program(name),
                arguments: words.into_iter().map(str::to_owned).collect(),
                environment: Vec::new(),
                working_directory: context.home.home.clone(),
            },
        );
        let path = context.unit_path(&service);
        files::private_folder(path.parent().unwrap()).unwrap();
        files::write_private(&path, &text.unwrap()).unwrap();
        fs::create_dir_all(log.parent().unwrap()).unwrap();
        context
            .manager()
            .load(&context.id(&service), &path)
            .unwrap();
        self.link();
    }

    /// `launchctl bootstrap`: the program of the unit starts, or ends at once, and writes what
    /// Tether writes to its log.
    fn load(&self, arguments: &[String]) -> Ran {
        let path = Path::new(&arguments[2]);
        let installed = unit::parse(LAUNCHD, &fs::read_to_string(path).unwrap()).unwrap();
        let version = says(&installed.program);
        let lives = version
            .as_deref()
            .is_some_and(|version| !self.dies.lock().unwrap().contains(&version));
        *self.fake.starter.lock().unwrap() = Box::new(move |_| lives.then_some(0));
        let ran = self.fake.run("/bin/launchctl", arguments);
        let id = path.file_stem().unwrap().to_str().unwrap();
        let service = Service::from_file_name(
            path.file_name().unwrap().to_str().unwrap(),
            LAUNCHD,
            &Identity::release(),
        );
        if let (true, Some(version), Some(pid)) = (
            ran.success,
            version,
            self.fake.job(id).and_then(|job| job.pid),
        ) {
            let time = log::timestamp(SystemTime::now());
            let mut text = format!("{time} tether-service: started tether {version} pid {pid}\n");
            if !self.apart.lock().unwrap().contains(&version.as_str()) {
                text += &format!("{time} Connected to the hub.\n");
            }
            let mut log = fs::OpenOptions::new()
                .create(true)
                .append(true)
                .open(installed.option("--log-file").unwrap())
                .unwrap();
            log.write_all(text.as_bytes()).unwrap();
            let kind = service.unwrap().kind.word();
            self.up.lock().unwrap().insert(kind, version);
        }
        ran
    }

    fn step(&self) {
        let step = self.steps.fetch_add(1, SeqCst) + 1;
        if self.killed_at.load(SeqCst) == step {
            resume_unwind(Box::new(Killed));
        }
    }

    /// What the hub links do about every second, and the supervisor of the workers.
    fn link(&self) {
        let supervisor = self
            .pid(Kind::Workers)
            .filter(|_| self.supervised.load(SeqCst));
        if let Some(pid) = supervisor {
            self.report_targets(pid);
        }
        let mac = self.pid(Kind::Mac);
        // The one worker with a link has its supervisor's process id here.
        let Some(pid) = mac.or(supervisor).filter(|_| self.linked.load(SeqCst)) else {
            return;
        };
        let folder = self.folder();
        folder.open().unwrap();
        let running = folder
            .state()
            .unwrap()
            .filter(|state| !state.finished())
            .map(|state| state.progress.id);
        if running.is_some() && !self.keep.load(SeqCst) {
            let _ = self
                .holds
                .try_update(SeqCst, SeqCst, |holds| holds.checked_sub(1));
        }
        let pauses = self.pauses.load(SeqCst);
        let note = LinkNote {
            pid,
            connected: true,
            since: now(),
            pauses,
            noted: running.filter(|_| pauses).map(|id| Noted {
                id,
                holds: Some(self.holds.load(SeqCst)),
            }),
            worker: mac.is_none(),
        };
        folder.write_link(&note).unwrap();
    }

    /// The status a supervisor writes.
    fn report_targets(&self, pid: u32) {
        let version = self.up.lock().unwrap().get("workers").cloned().unwrap();
        let is_in = |list: &Mutex<Vec<&'static str>>, target: &str| {
            let list = list.lock().unwrap();
            list.iter().any(|it| *it == format!("{target} {version}"))
        };
        let targets = ["a@1", "b@1"];
        let status = serde_json::json!({
            "pid": pid,
            "targets": targets.map(|target| {
                serde_json::json!({"baseline": target, "stopped": is_in(&self.stopped, target)})
            }),
            "slots": targets.map(|target| {
                let hub = if is_in(&self.short, target) { "failed" } else { "connected" };
                serde_json::json!({"baseline": target, "state": "ready", "hub": hub})
            }),
        });
        files::write_private(&self.root.join("status.json"), &status.to_string()).unwrap();
    }

    fn id(kind: Kind) -> String {
        Service::new(kind, None).label(&Identity::release())
    }

    fn pid(&self, kind: Kind) -> Option<u32> {
        self.fake.job(&Self::id(kind))?.pid
    }

    fn unit_program(&self, kind: Kind) -> PathBuf {
        ops::unchanged(&self.context(), &Service::new(kind, None))
            .unwrap()
            .program
    }

    fn runs(&self, kind: Kind) -> Option<String> {
        self.pid(kind)?;
        self.up.lock().unwrap().get(kind.word()).cloned()
    }

    /// The package manager's command lines.
    fn calls(&self) -> Vec<String> {
        fs::read_to_string(self.prefix().join("calls"))
            .unwrap_or_default()
            .lines()
            .map(str::to_owned)
            .collect()
    }

    fn plan(&self, ask: &Ask) -> Result<State, Reason> {
        self.with(|machine| {
            machine
                .plan(&self.program("tether"), ask, "a1".into())
                .map_err(|(reason, _)| reason)
        })
    }

    /// The guardian and its workers, in this process. A killed worker is followed by the next.
    fn guard(&self, machine: &Machine) {
        let run = |program: &Path| {
            assert!(program.is_file(), "{}", program.display());
            let mut state = machine.folder.state().unwrap().unwrap();
            let ran = catch_unwind(AssertUnwindSafe(|| machine.run(&mut state)));
            if let Err(cause) = ran
                && !cause.is::<Killed>()
            {
                resume_unwind(cause);
            }
            Ok(())
        };
        launch::guard(machine.folder, &self.program("tether"), &run, &|state| {
            machine.last_resort(state)
        });
    }

    fn update(&self, ask: &Ask) -> Result<State, Reason> {
        self.with(|machine| {
            // Only what the updater does is killed, not the command that starts it.
            let killed_at = self.killed_at.swap(0, SeqCst);
            let own = self.program("tether");
            let free = lock(machine.folder);
            rustix::fs::flock(&free.0, rustix::fs::FlockOperation::Unlock).unwrap();
            let started =
                launch::start(machine, &own, ask, &|_, _| Ok(())).map_err(|(reason, _)| reason)?;
            let _lock = lock(machine.folder);
            self.steps.store(0, SeqCst);
            self.killed_at.store(killed_at, SeqCst);
            self.guard(machine);
            self.killed_at.store(0, SeqCst);
            self.took.store(self.steps.load(SeqCst), SeqCst);
            let state = machine.folder.state().unwrap().unwrap();
            assert_eq!(state.progress.id, started.id());
            assert!(state.finished());
            Ok(state)
        })
    }

    /// The update ended as `outcome`, every service runs the version that goes with it, and
    /// every unit names a program that is there.
    fn check(&self, state: &State, outcome: Outcome) {
        assert_eq!(state.progress.outcome, Some(outcome), "{state:?}");
        assert!(!state.progress.down, "{state:?}");
        let version = if outcome == Outcome::Updated {
            NEW
        } else {
            OLD
        };
        for service in &state.services {
            let kind = service.service().unwrap().kind;
            assert_eq!(self.runs(kind).as_deref(), Some(version), "{state:?}");
            assert!(self.unit_program(kind).is_file());
            assert_eq!(says(&self.unit_program(kind)).as_deref(), Some(version));
        }
    }
}

fn to(text: &str) -> Ask {
    Ask {
        version: Some(version(text)),
        ..Ask::default()
    }
}

#[test]
fn npm_brings_the_version_asked_for_and_the_service_runs_it() {
    let rig = Rig::with_mac();
    let state = rig.update(&to(NEW)).unwrap();
    rig.check(&state, Outcome::Updated);
    assert_eq!(rig.unit_program(Kind::Mac), rig.program("tether"));
    assert_eq!(
        rig.calls(),
        [
            "view @tether-cli/tether@0.8.0 version --json".to_owned(),
            format!(
                "install --global --prefix {} --ignore-scripts --no-audit --no-fund \
                 @tether-cli/tether@0.8.0",
                rig.prefix().display()
            ),
        ]
    );
    // One copy of the old version is kept for the way back.
    let copy = state.copy.clone().unwrap();
    assert_eq!(says(&copy.join("bin/tether")).as_deref(), Some(OLD));
    // The next one replaces it.
    fs::write(rig.prefix().join("newest"), "0.9.0").unwrap();
    let state = rig.update(&Ask::default()).unwrap();
    assert_eq!(state.progress.outcome, Some(Outcome::Updated));
    assert_eq!(rig.runs(Kind::Mac).as_deref(), Some("0.9.0"));
    assert_eq!(fs::read_dir(rig.folder().previous()).unwrap().count(), 1);
    assert_eq!(rig.folder().newest(), Some(version("0.9.0")));
}

#[test]
fn homebrew_upgrades_the_formula_and_offers_only_its_newest_version() {
    let rig = Rig::new(Method::Homebrew);
    rig.add(Kind::Mac);
    let state = rig.update(&to("0.7.5")).unwrap();
    assert_eq!(state.progress.reason, Some(Reason::VersionUnavailable));
    assert_eq!(state.progress.failed_at, Some(Stage::Checking));
    fs::remove_file(rig.prefix().join("calls")).unwrap();

    let state = rig.update(&to(NEW)).unwrap();
    rig.check(&state, Outcome::Updated);
    // The unit keeps the link, which the next upgrade moves too.
    assert_eq!(rig.unit_program(Kind::Mac), rig.program("tether"));
    assert_eq!(
        rig.calls(),
        [
            "update --quiet".to_owned(),
            format!("info --json=v2 --formula {FORMULA}"),
            format!("upgrade --formula {FORMULA}"),
        ]
    );
}

#[test]
fn a_version_that_runs_already_changes_nothing() {
    let rig = Rig::with_mac();
    let pid = rig.pid(Kind::Mac);
    let state = rig.update(&to(OLD)).unwrap();
    rig.check(&state, Outcome::Current);
    fs::write(rig.prefix().join("newest"), OLD).unwrap();
    let state = rig.update(&Ask::default()).unwrap();
    rig.check(&state, Outcome::Current);
    assert_eq!(rig.pid(Kind::Mac), pid);
    assert!(!rig.folder().previous().exists());
}

#[test]
fn an_installation_tether_cannot_update_says_why() {
    let place = tempfile::tempdir().unwrap();
    let root = place.path().canonicalize().unwrap();
    let find = |path: &str| {
        let path = root.join(path);
        if !path.exists() {
            program(&path, OLD);
        }
        Package::find(&path, None).unwrap_err()
    };
    let npm = "node_modules/@tether-cli/tether/bin/tether";
    let app = find("Tether.app/Contents/Resources/bin/tether");
    assert_eq!(app, Reason::App);
    assert_eq!(find(&format!("cache/_npx/1f/{npm}")), Reason::Npx);
    assert_eq!(find(&format!("project/{npm}")), Reason::ProjectPackage);
    assert_eq!(find(&format!("global/lib/{npm}")), Reason::ManagerMissing);
    assert_eq!(find("opt/tether/bin/tether"), Reason::UnknownInstall);
    assert_eq!(find("downloads/tether"), Reason::UnknownInstall);
    let checkout = root.join("checkout/Core/Cargo.toml");
    fs::create_dir_all(checkout.parent().unwrap()).unwrap();
    fs::write(checkout, "").unwrap();
    assert_eq!(find("checkout/Core/build/bin/tether"), Reason::Checkout);
    // A keg of another tap, or one that does not say where it is from.
    let keg = root.join("brew/Cellar/tether/0.7.0");
    assert_eq!(
        find("brew/Cellar/tether/0.7.0/libexec/bin/tether"),
        Reason::OtherTap
    );
    let receipt = keg.join("INSTALL_RECEIPT.json");
    fs::write(&receipt, r#"{"source":{"tap":"someone/tether"}}"#).unwrap();
    assert_eq!(
        find("brew/Cellar/tether/0.7.0/libexec/bin/tether"),
        Reason::OtherTap
    );
    fs::write(&receipt, r#"{"source":{"tap":"ldakhoa/tether"}}"#).unwrap();
    assert_eq!(
        find("brew/Cellar/tether/0.7.0/libexec/bin/tether"),
        Reason::ManagerMissing
    );
}

#[test]
fn an_installation_or_a_package_manager_others_may_change_is_left_alone() {
    let rig = Rig::with_mac();
    let find = || Package::find(&rig.program("tether"), None).map(|package| package.method);
    assert_eq!(find(), Ok(Method::Npm));
    let package = rig.program("tether").parent().unwrap().join("..");
    for path in [package, rig.prefix().join("bin/npm")] {
        fs::set_permissions(&path, fs::Permissions::from_mode(0o777)).unwrap();
        assert_eq!(find(), Err(Reason::NotOwned), "{}", path.display());
        fs::set_permissions(&path, fs::Permissions::from_mode(0o755)).unwrap();
    }
}

/// The groups of the user who runs the tests, the primary one first.
fn my_groups() -> Vec<u32> {
    let ran = std::process::Command::new("id").arg("-G").output().unwrap();
    let text = String::from_utf8(ran.stdout).unwrap();
    text.split_whitespace()
        .map(|id| id.parse().unwrap())
        .collect()
}

#[test]
fn a_group_that_may_write_is_others_too_except_the_admins_of_a_mac() {
    const ADMIN: u32 = 80;
    let is_mac = cfg!(target_os = "macos");
    let is_root = files::current_user() == 0;
    // One that is not the user's private group, which Linux may give them.
    let stranger = if is_mac {
        my_groups().into_iter().find(|id| *id != ADMIN)
    } else if is_root {
        Some(12_345)
    } else {
        my_groups().into_iter().nth(1)
    };
    let Some(stranger) = stranger else {
        eprintln!("This user has one group only, so there is none to try.");
        return;
    };
    let rig = Rig::with_mac();
    // npm is often a link to where it is installed.
    let npm = rig.prefix().join("bin/npm");
    let elsewhere = rig.root.join("node/bin");
    fs::create_dir_all(&elsewhere).unwrap();
    fs::rename(&npm, elsewhere.join("npm")).unwrap();
    std::os::unix::fs::symlink(elsewhere.join("npm"), &npm).unwrap();
    let find = || Package::find(&rig.program("tether"), None).map(|package| package.method);
    assert_eq!(find(), Ok(Method::Npm));

    let open_to = |path: &Path, group: u32| {
        std::os::unix::fs::chown(path, None, Some(group)).unwrap();
        fs::set_permissions(path, fs::Permissions::from_mode(0o775)).unwrap();
    };
    let package = rig.program("tether").parent().unwrap().join("..");
    let mut places = vec![package, npm.clone()];
    if !is_root {
        // Folders of the system may be open to a group, as they were.
        places.extend([rig.prefix().join("bin"), elsewhere]);
    }
    for path in places {
        open_to(&path, stranger);
        assert_eq!(find(), Err(Reason::NotOwned), "{}", path.display());
        // Homebrew's folders look like this.
        if is_mac && my_groups().contains(&ADMIN) {
            open_to(&path, ADMIN);
            assert_eq!(find(), Ok(Method::Npm), "{}", path.display());
        }
        fs::set_permissions(&path, fs::Permissions::from_mode(0o755)).unwrap();
        assert_eq!(find(), Ok(Method::Npm), "{}", path.display());
    }
}

#[test]
fn what_cannot_be_updated_is_refused_before_anything_is_written() {
    let refused = |rig: &Rig, ask: &Ask| rig.plan(ask).map(drop).unwrap_err();
    let rig = Rig::new(Method::Npm);
    assert_eq!(refused(&rig, &to(NEW)), Reason::NoService);
    rig.add(Kind::Mac);
    assert_eq!(refused(&rig, &to("0.6.9")), Reason::OlderVersion);

    // A hub needs a backup, and somebody at its machine.
    let hub = Rig::new(Method::Npm);
    hub.add(Kind::Hub);
    assert_eq!(refused(&hub, &to(NEW)), Reason::BackupNeeded);
    let asked = Ask {
        by_hub: Some("a1".into()),
        ..to(NEW)
    };
    assert_eq!(refused(&hub, &asked), Reason::HubHere);

    // Someone installed another version by hand and did not restart the service.
    program(&rig.program("tether"), "0.7.1");
    assert_eq!(refused(&rig, &to(NEW)), Reason::RestartDue);
    program(&rig.program("tether"), OLD);

    rig.fake.crash(&Rig::id(Kind::Mac), 1);
    assert_eq!(refused(&rig, &to(NEW)), Reason::ServiceDown);

    let rig = Rig::with_mac();
    let path = rig.context().unit_path(&Service::new(Kind::Mac, None));
    let text = fs::read_to_string(&path).unwrap();
    fs::write(&path, text.replace("fleet.example.com", "example.com")).unwrap();
    assert_eq!(refused(&rig, &to(NEW)), Reason::UnitEdited);
    assert!(rig.folder().state().unwrap().is_none());
    assert!(rig.calls().is_empty());
}

#[test]
fn it_waits_until_agents_have_finished() {
    let rig = Rig::with_mac();
    rig.holds.store(12, SeqCst);
    let state = rig.update(&to(NEW)).unwrap();
    rig.check(&state, Outcome::Updated);
    assert_eq!(rig.holds.load(SeqCst), 0);
}

#[test]
fn holds_that_stay_end_the_update_and_now_does_not_wait_for_them() {
    let rig = Rig::with_mac();
    rig.holds.store(1, SeqCst);
    rig.keep.store(true, SeqCst);
    let pid = rig.pid(Kind::Mac);
    let state = rig.update(&to(NEW)).unwrap();
    rig.check(&state, Outcome::Failed);
    assert_eq!(state.progress.reason, Some(Reason::HoldsRemain));
    assert_eq!(state.progress.failed_at, Some(Stage::Waiting));
    // The service never noticed, and nothing was installed.
    assert_eq!(rig.pid(Kind::Mac), pid);
    assert_eq!(rig.unit_program(Kind::Mac), rig.program("tether"));
    assert!(!rig.calls().iter().any(|call| call.starts_with("install")));

    let ask = Ask {
        now: true,
        ..to(NEW)
    };
    let state = rig.update(&ask).unwrap();
    rig.check(&state, Outcome::Updated);
    assert_eq!(rig.holds.load(SeqCst), 1);
}

#[test]
fn a_hub_or_a_mac_that_cannot_hold_devices_back_needs_now() {
    for (linked, pauses) in [(true, false), (false, true)] {
        let rig = Rig::with_mac();
        rig.linked.store(linked, SeqCst);
        rig.pauses.store(pauses, SeqCst);
        if !linked {
            rig.folder().remove_link(rig.pid(Kind::Mac).unwrap());
        }
        let state = rig.update(&to(NEW)).unwrap();
        rig.check(&state, Outcome::Failed);
        assert_eq!(state.progress.reason, Some(Reason::CannotPause));
        let ask = Ask {
            now: true,
            ..to(NEW)
        };
        rig.check(&rig.update(&ask).unwrap(), Outcome::Updated);
    }
}

#[test]
fn a_package_manager_that_fails_leaves_the_service_running() {
    let rig = Rig::with_mac();
    let pid = rig.pid(Kind::Mac);
    fs::write(rig.prefix().join("fails"), "").unwrap();
    let state = rig.update(&to(NEW)).unwrap();
    rig.check(&state, Outcome::Failed);
    assert_eq!(state.progress.reason, Some(Reason::InstallFailed));
    assert_eq!(rig.pid(Kind::Mac), pid);
    // What it printed stays here; what the hub hears has no path and no output.
    let printed = fs::read_to_string(rig.folder().output()).unwrap();
    assert!(printed.contains("a line of the package manager"));
    let told = serde_json::to_string(&rig.folder().progress().unwrap()).unwrap();
    assert!(!told.contains('/') && !told.contains("line of"), "{told}");
    // The update can be repeated.
    fs::remove_file(rig.prefix().join("fails")).unwrap();
    rig.check(&rig.update(&to(NEW)).unwrap(), Outcome::Updated);
}

#[test]
fn another_version_than_the_one_asked_for_is_not_started() {
    let rig = Rig::with_mac();
    fs::write(rig.prefix().join("brings"), "0.8.1").unwrap();
    let state = rig.update(&to(NEW)).unwrap();
    rig.check(&state, Outcome::Failed);
    assert_eq!(state.progress.reason, Some(Reason::WrongVersion));
}

/// The new version ends at once, never answers, or never reaches the hub.
#[test]
fn a_new_version_that_does_not_come_up_gives_way_to_the_old_one() {
    type Fault = fn(&Rig);
    let causes: [(Fault, Reason); 3] = [
        (|rig| rig.dies.lock().unwrap().push(NEW), Reason::NotStarted),
        (
            |rig| rig.silent.lock().unwrap().push(NEW),
            Reason::NotStarted,
        ),
        (|rig| rig.apart.lock().unwrap().push(NEW), Reason::NotJoined),
    ];
    for (fails, reason) in causes {
        let rig = Rig::with_mac();
        fails(&rig);
        let state = rig.update(&to(NEW)).unwrap();
        rig.check(&state, Outcome::Failed);
        assert_eq!(state.progress.reason, Some(reason));
        assert_eq!(state.progress.failed_at, Some(Stage::Restarting));
        // It runs from the copy, because the package on disk is the new version.
        let copy = state.copy.clone().unwrap();
        assert_eq!(rig.unit_program(Kind::Mac), copy.join("bin/tether"));
        assert!(rig.folder().concerns(&copy.join("bin/tether")));

        // A later version is installed from there, and the unit names the package again.
        fs::write(rig.prefix().join("newest"), "0.8.1").unwrap();
        let state = rig.update(&Ask::default()).unwrap();
        assert_eq!(state.progress.from, version(OLD));
        assert_eq!(state.progress.outcome, Some(Outcome::Updated), "{state:?}");
        assert_eq!(rig.runs(Kind::Mac).as_deref(), Some("0.8.1"));
        assert_eq!(rig.unit_program(Kind::Mac), rig.program("tether"));
    }
}

#[test]
fn when_neither_version_starts_it_says_so() {
    let rig = Rig::with_mac();
    rig.dies.lock().unwrap().extend([NEW, OLD]);
    let state = rig.update(&to(NEW)).unwrap();
    assert_eq!(state.progress.outcome, Some(Outcome::Failed));
    assert!(state.progress.down);
    // The unit names the old version for whoever starts it, or the next login.
    assert_eq!(says(&rig.unit_program(Kind::Mac)).as_deref(), Some(OLD));
    let text = command::ended(&state, &rig.home());
    assert!(text.contains("could not be started again either"), "{text}");
}

#[test]
fn a_service_a_person_stopped_stays_stopped_and_gets_the_new_program() {
    let rig = Rig::with_mac();
    let context = rig.context();
    let mac = Service::new(Kind::Mac, None);
    ops::take_out(&context, &mac, &mut std::io::sink()).unwrap();
    let state = rig.update(&to(NEW)).unwrap();
    assert_eq!(state.progress.outcome, Some(Outcome::Updated));
    assert_eq!(rig.pid(Kind::Mac), None);
    assert_eq!(rig.unit_program(Kind::Mac), rig.program("tether"));
}

#[test]
fn a_container_is_replaced_and_not_updated() {
    let rig = Rig::with_mac();
    rig.with(|machine| {
        let machine = Machine {
            in_container: true,
            ..*machine
        };
        let found = machine.package(&rig.program("tether"));
        assert_eq!(found, Err(Reason::Container));
    });
}

/// Answers `GET /v1/status` on the hub's private socket with one Mac whose agents finish.
fn hub_socket(state: &Path, mut holds: u64) {
    fs::create_dir_all(state).unwrap();
    let listener = UnixListener::bind(state.join("hub.sock")).unwrap();
    std::thread::spawn(move || {
        for stream in listener.incoming() {
            let mut stream = stream.unwrap();
            let _ = stream.read(&mut [0; 1024]);
            let body = format!(r#"{{"hosts":[{{"agent_slots":{holds}}},{{"agent_slots":0}}]}}"#);
            holds = holds.saturating_sub(1);
            let length = body.len();
            let head = format!("HTTP/1.1 200 OK\r\ncontent-length: {length}\r\n\r\n");
            let _ = stream.write_all((head + &body).as_bytes());
        }
    });
}

/// A Mac, its hub and its workers from one package, with a folder for the backup.
fn whole_machine() -> (Rig, Ask) {
    let rig = Rig::new(Method::Npm);
    let state = rig.hub_state();
    hub_socket(&state, 3);
    fs::write(state.join("hub.json"), "{}").unwrap();
    for kind in [Kind::Mac, Kind::Hub, Kind::Workers] {
        rig.add(kind);
    }
    let backup = rig.root.join("backup");
    fs::create_dir(&backup).unwrap();
    let ask = Ask {
        backup: Some(backup),
        ..to(NEW)
    };
    (rig, ask)
}

/// The labels of launchctl's `verb` calls, in order.
fn order(rig: &Rig, verb: &str) -> Vec<String> {
    rig.fake
        .calls()
        .iter()
        .filter_map(|call| call.strip_prefix(&format!("launchctl {verb} ")))
        .map(|rest| {
            let label = rest.rsplit(['/', ' ']).next().unwrap();
            let label = label.trim_end_matches(".plist");
            label.rsplit('.').next().unwrap().to_owned()
        })
        .collect()
}

#[test]
fn one_package_updates_the_mac_then_the_hub_with_a_backup_then_the_workers() {
    let (rig, ask) = whole_machine();
    rig.fake.calls.lock().unwrap().clear();
    let state = rig.update(&ask).unwrap();
    rig.check(&state, Outcome::Updated);
    // The workers finish before the package under them changes, and start after their hub.
    assert_eq!(order(&rig, "bootout"), ["workers", "mac", "hub"]);
    assert_eq!(order(&rig, "bootstrap"), ["mac", "hub", "workers"]);
    let backup = state.backed_up.clone().unwrap();
    assert_eq!(fs::read_to_string(backup.join("hub.json")).unwrap(), "{}");
    assert!(command::ended(&state, &rig.home()).contains(backup.to_str().unwrap()));
}

#[test]
fn a_new_hub_that_does_not_answer_takes_every_service_back() {
    let (rig, ask) = whole_machine();
    // The Mac came up with the new version before it.
    rig.silent.lock().unwrap().push("hub 0.8.0");
    let state = rig.update(&ask).unwrap();
    rig.check(&state, Outcome::Failed);
    assert_eq!(state.progress.reason, Some(Reason::NotStarted));
    assert!(state.backed_up.is_some());

    let (rig, ask) = whole_machine();
    // A backup that can no longer be made once the hub has stopped keeps the new one from
    // starting.
    let state = waiting(&rig, &ask);
    fs::remove_dir(ask.backup.unwrap()).unwrap();
    let state = rig.with(|machine| {
        machine.folder.write_state(&state).unwrap();
        rig.guard(machine);
        machine.folder.state().unwrap().unwrap()
    });
    rig.check(&state, Outcome::Failed);
    assert_eq!(state.progress.reason, Some(Reason::BackupFailed));
    assert_eq!(state.progress.failed_at, Some(Stage::Restarting));
}

#[test]
fn a_backup_without_room_ends_the_update_while_the_hub_still_runs() {
    let (rig, ask) = whole_machine();
    // Sparse: it takes no room here, and more than any disk has as a copy.
    let large = fs::File::create(rig.hub_state().join("recording")).unwrap();
    large.set_len(8 << 40).unwrap();
    let pids = || [Kind::Mac, Kind::Hub, Kind::Workers].map(|kind| rig.pid(kind));
    let before = pids();
    rig.fake.calls.lock().unwrap().clear();
    let state = rig.update(&ask).unwrap();
    rig.check(&state, Outcome::Failed);
    assert_eq!(state.progress.failed_at, Some(Stage::Checking));
    assert_eq!(state.progress.reason, Some(Reason::BackupFailed));
    assert!(order(&rig, "bootout").is_empty());
    assert_eq!(pids(), before);
    assert!(!rig.calls().iter().any(|call| call.starts_with("install")));
    assert_eq!(fs::read_dir(ask.backup.unwrap()).unwrap().count(), 0);
    let text = command::ended(&state, &rig.home());
    assert!(text.contains("name another folder with --backup"), "{text}");
    assert!(
        text.contains("Nothing was installed; 0.7.0 runs."),
        "{text}"
    );
}

#[test]
fn a_backup_folder_is_not_looked_at_when_there_is_nothing_to_install() {
    let (rig, mut ask) = whole_machine();
    fs::write(rig.prefix().join("newest"), OLD).unwrap();
    ask.version = None;
    ask.backup = Some(rig.root.join("missing"));
    let state = rig.update(&ask).unwrap();
    rig.check(&state, Outcome::Current);
}

#[test]
fn an_updater_killed_at_any_step_leaves_one_of_the_two_versions_running() {
    for at in 1.. {
        let rig = Rig::with_mac();
        rig.killed_at.store(at, SeqCst);
        let state = rig.update(&to(NEW)).unwrap();
        let outcome = state.progress.outcome.unwrap();
        rig.check(&state, outcome);
        if rig.took.load(SeqCst) < at {
            // It was over before that step.
            assert_eq!(outcome, Outcome::Updated);
            assert!(at > 20, "{at}");
            return;
        }
    }
}

#[test]
fn an_updater_killed_on_its_way_back_still_gets_there() {
    for at in (1..).step_by(3) {
        let rig = Rig::with_mac();
        rig.dies.lock().unwrap().push(NEW);
        rig.killed_at.store(at, SeqCst);
        let state = rig.update(&to(NEW)).unwrap();
        rig.check(&state, Outcome::Failed);
        if rig.took.load(SeqCst) < at {
            return;
        }
    }
}

#[test]
fn a_whole_machine_survives_a_killed_updater() {
    for at in (1..).step_by(9) {
        let (rig, ask) = whole_machine();
        rig.killed_at.store(at, SeqCst);
        let state = rig.update(&ask).unwrap();
        rig.check(&state, state.progress.outcome.unwrap());
        if rig.took.load(SeqCst) < at {
            return;
        }
    }
}

/// An update that has checked and copied, and has not yet waited for the holds.
fn waiting(rig: &Rig, ask: &Ask) -> State {
    let mut state = rig.plan(ask).unwrap();
    rig.with(|machine| {
        machine.folder.open().unwrap();
        machine.run(&mut state);
    });
    assert_eq!(state.progress.stage, Stage::Waiting, "{state:?}");
    state
}

/// Stops an update right before it runs the package manager, as if it was killed while that ran.
fn killed_while_installing(rig: &Rig) -> State {
    let mut state = waiting(rig, &to(NEW));
    state.progress.stage = Stage::Installing;
    state.installer = true;
    state
}

#[test]
fn a_package_manager_that_was_running_is_not_run_a_second_time() {
    for finished in [true, false] {
        let rig = Rig::with_mac();
        let state = killed_while_installing(&rig);
        let calls = rig.calls().len();
        if finished {
            for name in ["tether", "tether-fleet"] {
                program(&rig.program(name), NEW);
            }
        }
        let state = rig.with(|machine| {
            machine.folder.write_state(&state).unwrap();
            rig.guard(machine);
            machine.folder.state().unwrap().unwrap()
        });
        assert_eq!(rig.calls().len(), calls);
        if finished {
            rig.check(&state, Outcome::Updated);
        } else {
            rig.check(&state, Outcome::Failed);
            assert_eq!(state.progress.reason, Some(Reason::Interrupted));
        }
    }
}

#[test]
fn one_update_runs_at_a_time_and_an_interrupted_one_ends_first() {
    let rig = Rig::with_mac();
    rig.with(|machine| {
        let own = rig.program("tether");
        let held = Mutex::new(None);
        let first = launch::start(machine, &own, &to(NEW), &|_, lock| {
            *held.lock().unwrap() = Some(lock.try_clone()?);
            Ok(())
        });
        let id = first.unwrap().id().to_owned();
        // The guardian has the lock.
        let second = launch::start(machine, &own, &to(NEW), &|_, _| panic!("started twice"));
        assert_eq!(second.unwrap_err().0, Reason::Busy);
        assert_eq!(machine.folder.progress().unwrap().outcome, None);

        // The machine lost power.
        drop(held.into_inner().unwrap());
        // A program that a test beside this one starts right now holds a copy of the lock for an
        // instant.
        for _ in 0..2_000 {
            if !machine.folder.is_locked() {
                break;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        let progress = machine.folder.progress().unwrap();
        assert_eq!(progress.outcome, Some(Outcome::Failed));
        assert_eq!(progress.reason, Some(Reason::Interrupted));
        let resumed = launch::start(machine, &own, &to("0.9.0"), &|_, _| Ok(())).unwrap();
        assert_eq!(resumed, launch::Started::Resumed(id));
        rig.guard(machine);
        rig.check(&machine.folder.state().unwrap().unwrap(), Outcome::Updated);
    });
}

#[test]
fn an_updater_that_cannot_start_is_not_taken_for_an_interrupted_one() {
    let rig = Rig::with_mac();
    rig.with(|machine| {
        let failed = launch::start(machine, &rig.program("tether"), &to(NEW), &|_, _| {
            Err(std::io::Error::other("no more processes"))
        });
        assert_eq!(failed.unwrap_err().0, Reason::StateUnusable);
        assert!(machine.folder.state().unwrap().unwrap().finished());
    });
    rig.check(&rig.update(&to(NEW)).unwrap(), Outcome::Updated);
}

#[test]
fn the_command_answers_a_person_a_program_and_the_hub() {
    let rig = Rig::with_mac();
    let run = |ask: Ask, json: bool| {
        let mut out = Vec::new();
        let code = rig.with(|machine| {
            let own = rig.program("tether");
            let spawn = |_: &Path, _: &fs::File| {
                rig.guard(machine);
                Ok(())
            };
            command::update(machine, &own, ask, json, &spawn, &mut out)
        });
        (code, String::from_utf8(out).unwrap())
    };
    let asked = |version| Ask {
        by_hub: Some("a1".into()),
        ..to(version)
    };
    assert_eq!(
        run(asked("0.6.0"), false),
        (0, "{\"refused\":\"older_version\"}\n".into())
    );
    assert_eq!(run(asked(NEW), false), (0, "{\"started\":\"a1\"}\n".into()));
    assert!(rig.folder().progress().unwrap().by_hub);
    let (code, text) = run(to(NEW), false);
    assert_eq!(
        (code, text.as_str()),
        (0, "0.8.0 is installed and runs already.\n")
    );
    fs::write(rig.prefix().join("fails"), "").unwrap();
    fs::write(rig.prefix().join("newest"), "0.9.0").unwrap();
    let (code, text) = run(Ask::default(), true);
    assert_eq!(code, 1);
    let value: serde_json::Value = serde_json::from_str(&text).unwrap();
    assert_eq!(value["outcome"], "failed");
    assert_eq!(value["failed_at"], "installing");
    assert_eq!(value["reason"], "install_failed");
    assert_eq!(value["from"], "0.8.0");
    assert_eq!(value["to"], "0.9.0");
}

#[test]
fn a_hub_s_request_reaches_the_command_as_a_version_and_an_id() {
    let place = tempfile::tempdir().unwrap();
    let tether = place.path().join("tether");
    let mut request = Request {
        id: "a1".into(),
        version: version(NEW),
        now: false,
    };
    let ask = |request: &Request, answer: &str| {
        script(
            &tether,
            &format!("#!/bin/sh\necho \"$*\" > \"$(dirname \"$0\")/words\"\n{answer}\n"),
        );
        let answered = launch::pass_on(&tether, request);
        let words = fs::read_to_string(place.path().join("words")).unwrap();
        (answered, words.trim().to_owned())
    };
    assert_eq!(
        ask(&request, r#"echo '{"started":"a1"}'"#),
        (Ok(()), "update --version 0.8.0 --asked-by-hub a1".into())
    );
    request.now = true;
    assert_eq!(
        ask(&request, r#"echo '{"refused":"update_busy"}'"#),
        (
            Err(Reason::Busy),
            "update --version 0.8.0 --asked-by-hub a1 --now".into()
        )
    );
    // A program that says nothing Tether knows started nothing it can vouch for.
    for answer in ["exit 2", "echo no", r#"echo '{"started":"b2"}'"#] {
        assert_eq!(ask(&request, answer).0, Err(Reason::StateUnusable));
    }
}

#[test]
fn the_folder_keeps_the_notes_of_links_that_live_and_only_its_owner_reads_it() {
    let rig = Rig::with_mac();
    let folder = rig.folder();
    let alive = |pid: u32| rig.alive(pid);
    assert_eq!(folder.links(&alive).len(), 1);
    let gone = LinkNote {
        pid: 1,
        ..folder.links(&alive)[0].clone()
    };
    folder.write_link(&gone).unwrap();
    assert_eq!(folder.links(&alive).len(), 1);
    assert_eq!(folder.links(&|_| true).len(), 1);
    let mode = fs::metadata(folder.path()).unwrap().permissions().mode();
    assert_eq!(mode & 0o777, 0o700);

    rig.update(&to(NEW)).unwrap();
    let id = folder.progress().unwrap().id;
    assert!(!folder.progress().unwrap().noted);
    folder.note(&id).unwrap();
    assert!(folder.progress().unwrap().noted);
    // Another installation on the same Mac is none of its business.
    assert!(folder.concerns(&rig.program("tether-daemon")));
    assert!(!folder.concerns(Path::new("/opt/other/bin/tether")));

    // A state no program wrote stops nothing and names nothing.
    fs::write(folder.path().join("state.json"), "{").unwrap();
    assert_eq!(folder.progress(), None);
}

#[test]
fn what_a_package_manager_prints_is_kept_up_to_a_limit() {
    let rig = Rig::with_mac();
    let mut output = rig.folder().fresh_output();
    for _ in 0..40 {
        output.add(&"x".repeat(100 << 10));
    }
    assert_eq!(fs::metadata(rig.folder().output()).unwrap().len(), 1 << 20);
}

#[test]
fn a_machine_that_only_runs_workers_is_updated_for_its_hub() {
    let rig = Rig::with_workers();
    // An agent has one of its devices and finishes.
    rig.holds.store(12, SeqCst);
    let ask = Ask {
        by_hub: Some("a1".into()),
        ..to(NEW)
    };
    let state = rig.update(&ask).unwrap();
    rig.check(&state, Outcome::Updated);
    assert_eq!(rig.holds.load(SeqCst), 0);
    assert_eq!(state.services[0].answering, ["a@1", "b@1"]);
    assert_eq!(rig.unit_program(Kind::Workers), rig.program("tether-fleet"));
}

#[test]
fn a_worker_somebody_keeps_ends_the_update_unless_it_does_not_wait() {
    let rig = Rig::with_workers();
    rig.holds.store(1, SeqCst);
    rig.keep.store(true, SeqCst);
    let pid = rig.pid(Kind::Workers);
    let state = rig.update(&to(NEW)).unwrap();
    rig.check(&state, Outcome::Failed);
    assert_eq!(state.progress.reason, Some(Reason::HoldsRemain));
    assert_eq!(rig.pid(Kind::Workers), pid, "it goes on");
    let ask = Ask {
        now: true,
        ..to(NEW)
    };
    rig.check(&rig.update(&ask).unwrap(), Outcome::Updated);
}

#[test]
fn a_hub_that_says_nothing_about_a_worker_leaves_it_to_the_supervisor() {
    for (linked, pauses) in [(true, false), (false, true)] {
        let rig = Rig::with_workers();
        rig.linked.store(linked, SeqCst);
        rig.pauses.store(pauses, SeqCst);
        rig.check(&rig.update(&to(NEW)).unwrap(), Outcome::Updated);
    }
}

#[test]
fn an_installation_that_fails_starts_the_old_workers_again() {
    let rig = Rig::with_workers();
    fs::write(rig.prefix().join("fails"), "").unwrap();
    let state = rig.update(&to(NEW)).unwrap();
    rig.check(&state, Outcome::Failed);
    assert_eq!(state.progress.reason, Some(Reason::InstallFailed));
}

#[test]
fn each_target_that_had_a_worker_at_the_hub_has_to_have_one_again() {
    for gives_up in [false, true] {
        let rig = Rig::with_workers();
        rig.short.lock().unwrap().push("b@1 0.8.0");
        if gives_up {
            rig.stopped.lock().unwrap().push("b@1 0.8.0");
        }
        let state = rig.update(&to(NEW)).unwrap();
        rig.check(&state, Outcome::Failed);
        assert_eq!(state.progress.reason, Some(Reason::NotJoined));
        assert_eq!(state.progress.failed_at, Some(Stage::Restarting));
        let detail = state.detail.unwrap();
        assert!(detail.contains("no worker of b@1"), "{detail}");
    }
    // One that had none before is no reason to go back.
    let rig = Rig::with_workers();
    (rig.short.lock().unwrap()).extend(["b@1 0.7.0", "b@1 0.8.0"]);
    rig.link();
    let state = rig.update(&to(NEW)).unwrap();
    rig.check(&state, Outcome::Updated);
    assert_eq!(state.services[0].answering, ["a@1"]);
}

#[test]
fn a_machine_with_workers_survives_a_killed_updater() {
    for at in 1.. {
        let rig = Rig::with_workers();
        rig.killed_at.store(at, SeqCst);
        let state = rig.update(&to(NEW)).unwrap();
        let outcome = state.progress.outcome.unwrap();
        rig.check(&state, outcome);
        if outcome == Outcome::Updated {
            // Nobody forgot which targets have to answer again.
            assert_eq!(state.services[0].answering, ["a@1", "b@1"], "{at}");
        }
        if rig.took.load(SeqCst) < at {
            assert_eq!(outcome, Outcome::Updated);
            return;
        }
    }
}
