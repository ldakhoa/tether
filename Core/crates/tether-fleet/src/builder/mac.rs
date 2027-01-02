//! Everything that can choose what runs on the Mac comes from its own terminal.
//! Each job has a fresh checkout, DerivedData and archive, all outside the user's repository.
use std::fs::File;
use std::io::{Read, Seek, SeekFrom};
use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt};
use std::os::unix::process::CommandExt;
use std::path::{Component, Path, PathBuf};
use std::process::{Command, Stdio};
use std::thread;
use std::time::{Duration, Instant};

use rustix::process::{Pid, Signal, kill_process_group};
use serde_json::json;
use tether_components::{
    Cancel,
    run::{Patience, query},
};
use tether_fleet_client::problem::Problem;
use tether_fleet_client::render::print_json;
use tether_fleet_client::session::exit;
use tether_fleet_client::spec::Parsed;
use tether_hub_link::builder::{self, Failure};

mod worker;
pub(super) use worker::serve;

struct Settings {
    repo: String,
    branch: String,
    task: Task,
}

enum Task {
    Make(String),
    Simulator {
        input: PathBuf,
        scheme: String,
        product: String,
    },
}

fn is_bundle(name: &str, suffix: &str) -> bool {
    name.ends_with(suffix)
        && name.len() > suffix.len()
        && !name.starts_with('-')
        && !name.chars().any(char::is_control)
        && Path::new(name)
            .components()
            .all(|part| matches!(part, Component::Normal(_)))
}

fn remote(repo: &str) -> bool {
    if repo.contains("::") || repo.contains(['?', '#']) {
        return false;
    }
    if Path::new(repo).is_absolute() {
        return true;
    }
    if repo.chars().any(char::is_whitespace) {
        return false;
    }
    if let Some(scp) = repo.strip_prefix("git@") {
        return scp.split_once(':').is_some_and(|(host, path)| {
            !host.is_empty() && !host.contains(['/', '@']) && !path.is_empty()
        });
    }
    let Some((protocol, rest)) = repo.split_once("://") else {
        return false;
    };
    let Some((address, path)) = rest.split_once('/') else {
        return false;
    };
    if path.is_empty() {
        return false;
    }
    let host = match (protocol, address.split_once('@')) {
        ("ssh" | "https", None) => address,
        ("ssh", Some((user, host))) if !user.is_empty() && !user.contains(':') => host,
        _ => return false,
    };
    !host.is_empty() && !host.contains('@') && !host.starts_with(['-', ':'])
}

impl Settings {
    fn read(parsed: &Parsed) -> Result<Self, Problem> {
        let value = |key| {
            parsed
                .value(key)
                .filter(|s| {
                    !s.trim().is_empty() && !s.starts_with('-') && !s.chars().any(char::is_control)
                })
                .ok_or_else(|| format!("Set --{key} on the Mac."))
        };
        let repo = value("repo")?;
        if !remote(repo) {
            return Err("Use a trusted HTTPS or SSH Git remote or an absolute path, without embedded credentials.".into());
        }
        let branch = value("branch")?;
        if !branch
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'/' | b'.'))
            || branch.split('/').any(|part| {
                part.is_empty()
                    || part.starts_with('.')
                    || part.ends_with('.')
                    || part.ends_with(".lock")
            })
            || branch.contains("..")
        {
            return Err("Use a single branch name, such as fleet-ios.".into());
        }
        if let Some(target) = parsed.value("make") {
            if !builder::valid_name(target)
                || ["workspace", "project", "scheme", "product", "output"]
                    .iter()
                    .any(|k| parsed.value(k).is_some())
            {
                return Err("Use one local make target without Xcode or output options.".into());
            }
            return Ok(Self {
                repo: repo.into(),
                branch: branch.into(),
                task: Task::Make(target.into()),
            });
        }
        let input = match (parsed.value("workspace"), parsed.value("project")) {
            (Some(path), None) if is_bundle(path, ".xcworkspace") => PathBuf::from(path),
            (None, Some(path)) if is_bundle(path, ".xcodeproj") => PathBuf::from(path),
            _ => return Err("Choose one relative --workspace App.xcworkspace or --project App.xcodeproj in the repository.".into()),
        };
        let scheme = value("scheme")?;
        if scheme.len() > 128 {
            return Err("Use a scheme name of at most 128 bytes.".into());
        }
        let product = parsed
            .value("product")
            .map_or_else(|| format!("{scheme}.app"), str::to_owned);
        if !is_bundle(&product, ".app") || product.contains('/') {
            return Err(
                "Give --product the file name of one simulator app, such as MyApp.app.".into(),
            );
        }
        Ok(Self {
            repo: repo.into(),
            branch: branch.into(),
            task: Task::Simulator {
                input,
                scheme: scheme.into(),
                product,
            },
        })
    }
}

fn pause(stop: &Cancel, seconds: u64) {
    for _ in 0..seconds * 10 {
        if stop.is_set() {
            break;
        }
        thread::sleep(Duration::from_millis(100));
    }
}

fn tool(program: &str, directory: &Path) -> Command {
    let mut cmd = Command::new(program);
    cmd.current_dir(directory)
        .env_clear()
        .env("PATH", "/usr/bin:/bin:/usr/sbin:/sbin")
        .env("GIT_TERMINAL_PROMPT", "0")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    for key in ["HOME", "TMPDIR", "USER", "LOGNAME", "LANG", "DEVELOPER_DIR"] {
        if let Some(value) = std::env::var_os(key) {
            cmd.env(key, value);
        }
    }
    cmd
}

fn run(
    cmd: &mut Command,
    stop: &Cancel,
    deadline: Instant,
    failure: Failure,
) -> Result<(), Failure> {
    run_status(cmd, stop, deadline, failure)?
        .success()
        .then_some(())
        .ok_or(failure)
}

fn run_status(
    cmd: &mut Command,
    stop: &Cancel,
    deadline: Instant,
    failure: Failure,
) -> Result<std::process::ExitStatus, Failure> {
    if stop.is_set() {
        return Err(Failure::Cancelled);
    }
    if Instant::now() >= deadline {
        return Err(Failure::Timeout);
    }
    let mut child = cmd.process_group(0).spawn().map_err(|_| failure)?;
    loop {
        match child.try_wait() {
            Ok(Some(status)) => return Ok(status),
            Ok(None) if !stop.is_set() && Instant::now() < deadline => {
                thread::sleep(Duration::from_millis(100))
            }
            _ => {
                let group = Pid::from_child(&child);
                let _ = kill_process_group(group, Signal::TERM);
                thread::sleep(Duration::from_millis(500));
                let _ = kill_process_group(group, Signal::KILL);
                let _ = child.wait();
                return Err(if stop.is_set() {
                    Failure::Cancelled
                } else {
                    Failure::Timeout
                });
            }
        }
    }
}

fn checkout(
    settings: &Settings,
    source: &Path,
    commit: &str,
    stop: &Cancel,
    deadline: Instant,
) -> Result<(), Failure> {
    if !builder::valid_commit(commit) {
        return Err(Failure::Revision);
    }
    std::fs::create_dir(source).map_err(|_| Failure::Checkout)?;
    let git = || tool("/usr/bin/git", source);
    let format = if commit.len() == 64 { "sha256" } else { "sha1" };
    run(
        git().args(["init", "--quiet", &format!("--object-format={format}")]),
        stop,
        deadline,
        Failure::Checkout,
    )?;
    let mut fetch = git();
    fetch.env("GIT_SSH_COMMAND", "/usr/bin/ssh -o BatchMode=yes");
    if let Some(socket) = std::env::var_os("SSH_AUTH_SOCK") {
        fetch.env("SSH_AUTH_SOCK", socket);
    }
    let branch = format!("refs/heads/{}", settings.branch);
    run(
        fetch.args([
            "fetch",
            "--quiet",
            "--no-tags",
            "--no-recurse-submodules",
            "--depth=1",
            "--",
            &settings.repo,
            &branch,
        ]),
        stop,
        deadline,
        Failure::Fetch,
    )?;
    let mut head = git();
    head.args(["rev-parse", "--verify", "FETCH_HEAD^{commit}"]);
    let fetched =
        query(Some(head), 128, &Patience::new(stop, Duration::ZERO)).ok_or(Failure::Fetch)?;
    if fetched != format!("{commit}\n").as_bytes() {
        return Err(Failure::Revision);
    }
    // Use the verified object itself, even if the remote branch advances now.
    run(
        git().args([
            // Leave any LFS pointers as data so the check below can name
            // the missing dependency, even with a required global filter.
            "-c",
            "filter.lfs.required=false",
            "-c",
            "filter.lfs.process=",
            "-c",
            "filter.lfs.smudge=",
            "checkout",
            "--quiet",
            "--detach",
            "--no-recurse-submodules",
            commit,
        ]),
        stop,
        deadline,
        Failure::Checkout,
    )?;
    // Submodules are not fetched. A checkout that looks clean but still
    // contains pointer files must not be presented as a verified app.
    let mut list = git();
    list.args(["ls-files", "--stage", "-z"]);
    let files = query(
        Some(list),
        16 * 1024 * 1024,
        &Patience::new(stop, Duration::ZERO),
    )
    .ok_or(Failure::Checkout)?;
    if files
        .split(|b| *b == 0)
        .any(|entry| entry.starts_with(b"160000 "))
    {
        return Err(Failure::Dependencies);
    }
    let mut pointers = git();
    pointers.args([
        "grep",
        "--threads=2",
        "-Il",
        "--full-name",
        "-e",
        r"^version https://git-lfs\.github\.com/spec/v1$",
        "--",
    ]);
    // git grep returns 1 when nothing matches.
    let result = run_status(&mut pointers, stop, deadline, Failure::Checkout)?;
    match result.code() {
        Some(1) => Ok(()),
        Some(0) => Err(Failure::Dependencies),
        _ => Err(Failure::Checkout),
    }
}

fn inside(dir: &Path, child: &Path) -> Option<PathBuf> {
    if !dir.symlink_metadata().ok()?.is_dir() {
        return None;
    }
    let path = dir.join(child).canonicalize().ok()?;
    (path.is_dir() && path.starts_with(dir.canonicalize().ok()?)).then_some(path)
}

/// Keep one compiler per account. No daemon, shared checkout or compiler
/// cache is required. Another project can poll once this turn is released.
fn slot() -> Result<Option<File>, Problem> {
    let dir = std::env::temp_dir();
    let name = format!("tether-builder-{}.lock", rustix::process::getuid().as_raw());
    let lock = File::options()
        .create(true)
        .truncate(false)
        .write(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .mode(0o600)
        .open(dir.join(name))
        .map_err(|_| "Cannot open the build lock in the temporary folder.")?;
    if !lock.metadata().is_ok_and(|m| m.is_file()) {
        return Err("Choose a private temporary folder for builds.".into());
    }
    match lock.try_lock() {
        Ok(()) => Ok(Some(lock)),
        Err(std::fs::TryLockError::WouldBlock) => Ok(None),
        Err(_) => Err("Cannot lock the build slot.".into()),
    }
}

// A poll briefly takes the lock even when there is no work. Give it a
// chance to return before reporting that Xcode is busy.
fn wait_for_slot(stop: &Cancel, limit: Duration) -> Result<Option<File>, Problem> {
    let deadline = Instant::now() + limit;
    loop {
        if stop.is_set() {
            return Err("Build stopped while waiting for the compiler.".into());
        }
        let turn = slot()?;
        if turn.is_some() || Instant::now() >= deadline {
            return Ok(turn);
        }
        thread::sleep(Duration::from_millis(100));
    }
}

fn capacity() -> bool {
    let host = crate::workers::host::read(&std::env::temp_dir());
    host.pressure != Some(4) && host.free_disk_gb.is_some_and(|gb| gb >= 2.0)
}

fn approved(parsed: &Parsed) -> Result<&str, Problem> {
    parsed
        .value("commit")
        .filter(|c| builder::valid_commit(c))
        .ok_or_else(|| "Approve a full lowercase Git commit with --commit.".into())
}

fn compiler_error(line: &str) -> bool {
    line.starts_with("error:") || line.contains(": error:")
}

/// The end of a failing Make job or Xcode script is more useful than its
/// setup banner. Only compiler errors may leave the Mac, with consent.
fn diagnostics(mut file: File, source: &Path, make: bool) -> Vec<String> {
    const LIMIT: u64 = 2 * 1024 * 1024;
    let Ok(info) = file.metadata() else {
        return vec![];
    };
    let start = info.len().saturating_sub(LIMIT);
    let mut bytes = Vec::new();
    if file.seek(SeekFrom::Start(start)).is_err()
        || file.take(LIMIT).read_to_end(&mut bytes).is_err()
    {
        return vec![];
    }
    let path = source
        .canonicalize()
        .unwrap_or_else(|_| source.to_path_buf());
    let prefix = format!("{}/", path.display());
    let other = format!("{}/", source.display());
    let mut tail = std::collections::VecDeque::with_capacity(5);
    let mut errors = vec![];
    let mut summaries = vec![];
    for line in String::from_utf8_lossy(&bytes)
        .lines()
        .skip(usize::from(start != 0))
    {
        let clean = line.trim().replace(&prefix, "").replace(&other, "");
        if clean.is_empty()
            || clean.chars().any(char::is_control)
            || clean.contains("://")
            || clean
                .split_whitespace()
                .any(|part| part.trim_start_matches(['\'', '"', '(']).starts_with('/'))
        {
            continue;
        }
        let line = clean[..clean.floor_char_boundary(320)].to_owned();
        if !make && compiler_error(&line) {
            // Xcode can report several failed tasks before printing the
            // actual file and line. Keep the task summaries as a fallback.
            let messages = if line.starts_with("error:") {
                &mut summaries
            } else {
                &mut errors
            };
            if messages.len() < 5 && !messages.contains(&line) {
                messages.push(line.clone());
            }
        }
        if tail.len() == 5 {
            tail.pop_front();
        }
        tail.push_back(line);
    }
    if !errors.is_empty() {
        errors
    } else if !summaries.is_empty() {
        summaries
    } else {
        tail.into()
    }
}

struct Product {
    app: PathBuf,
    name: String,
    scheme: String,
    archive: PathBuf,
    xcode: String,
}

fn compile(
    settings: &Settings,
    root: &Path,
    commit: &str,
    stop: &Cancel,
    errors: &mut Vec<String>,
    limit: Duration,
    verify: impl FnOnce() -> Result<(), Failure>,
) -> Result<Option<Product>, Failure> {
    if !capacity() {
        return Err(Failure::Capacity);
    }
    let source = root.join("source");
    let derived = root.join("Derived");
    let archive = root.join("Simulator.app.zip");
    let deadline = Instant::now() + limit;
    checkout(settings, &source, commit, stop, deadline)?;
    verify()?;
    let mut cmd = match &settings.task {
        Task::Make(target) => {
            let mut make = tool("/usr/bin/make", &source);
            make.arg(target);
            make
        }
        Task::Simulator { input, scheme, .. } => {
            let kind = if input.extension().is_some_and(|e| e == "xcworkspace") {
                "-workspace"
            } else {
                "-project"
            };
            let project = inside(&source, input).ok_or(Failure::Checkout)?;
            let mut xcode = tool("/usr/bin/xcodebuild", &source);
            xcode
                .arg(kind)
                .arg(project)
                .args([
                    "-scheme",
                    scheme,
                    "-configuration",
                    "Debug",
                    "-jobs",
                    "4",
                    "-quiet",
                    "-onlyUsePackageVersionsFromResolvedFile",
                    "-destination",
                    "generic/platform=iOS Simulator",
                    "-derivedDataPath",
                ])
                .arg(&derived)
                .arg("build");
            xcode
        }
    };
    // Keep the owner's toolchain search path for the reviewed command only.
    // Git, packaging and signing helpers use the fixed system tools above.
    if let Some(path) = std::env::var_os("PATH") {
        let system = std::env::split_paths(std::ffi::OsStr::new("/usr/bin:/bin:/usr/sbin:/sbin"));
        if let Ok(path) = std::env::join_paths(
            system.chain(std::env::split_paths(&path).filter(|p| p.is_absolute())),
        ) {
            cmd.env("PATH", path);
        }
    }
    let log = tempfile::tempfile_in(root).map_err(|_| Failure::Capacity)?;
    cmd.stdout(log.try_clone().map_err(|_| Failure::Capacity)?)
        .stderr(log.try_clone().map_err(|_| Failure::Capacity)?);
    if let Err(reason) = run(&mut cmd, stop, deadline, Failure::Compile) {
        *errors = diagnostics(log, &source, matches!(settings.task, Task::Make(_)));
        return Err(reason);
    }
    let Task::Simulator {
        scheme, product, ..
    } = &settings.task
    else {
        return Ok(None);
    };
    let mut version = tool("/usr/bin/xcodebuild", &source);
    version.arg("-version");
    let version =
        query(Some(version), 256, &Patience::new(stop, Duration::ZERO)).ok_or(Failure::Package)?;
    let xcode = String::from_utf8_lossy(&version)
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ");
    let app = inside(
        &derived,
        &Path::new("Build/Products/Debug-iphonesimulator").join(product),
    )
    .ok_or(Failure::Package)?;
    run(
        tool("/usr/bin/ditto", root)
            .args(["-c", "-k", "--keepParent"])
            .arg(&app)
            .arg(&archive),
        stop,
        deadline,
        Failure::Package,
    )?;
    Ok(Some(Product {
        app,
        name: product.clone(),
        scheme: scheme.clone(),
        archive,
        xcode,
    }))
}

fn folder() -> Result<tempfile::TempDir, Problem> {
    tempfile::Builder::new()
        .prefix("tether-builder-")
        .tempdir()
        .map_err(|_| "Cannot create a private build folder.".into())
}

fn failure(reason: Failure, errors: &[String]) -> Problem {
    let mut text = reason.message().to_string();
    for error in errors {
        text.push('\n');
        text.push_str(error);
    }
    super::problem(reason, text)
}

/// On a connected Mac or in trusted CI, use exactly the same checkout and
/// compiler without a Fleet account. A local Make target needs no simulator.
pub(super) fn local(parsed: &Parsed) -> Result<i32, Problem> {
    let commit = approved(parsed)?;
    let settings = Settings::read(parsed)?;
    let output = parsed.value("output").map(PathBuf::from);
    if matches!(settings.task, Task::Simulator { .. }) {
        if !cfg!(target_os = "macos") {
            return Err("An iOS build needs a Mac with Xcode.".into());
        }
        if output
            .as_ref()
            .is_none_or(|dir| dir.as_os_str().is_empty() || dir.symlink_metadata().is_ok())
        {
            return Err(
                "Set --output to a new directory. Existing files are never replaced.".into(),
            );
        }
    }
    let stop = crate::component::cancel_on_signals();
    let _slot = wait_for_slot(stop, Duration::from_secs(11))?
        .ok_or("Another local build is running. Try again when it finishes.")?;
    let root = folder()?;
    let mut errors = vec![];
    let product = compile(
        &settings,
        root.path(),
        commit,
        stop,
        &mut errors,
        Duration::from_secs(3600),
        || Ok(()),
    )
    .map_err(|reason| {
        if reason == Failure::Timeout {
            return super::problem(
                reason,
                "Local check exceeded its one-hour time limit.".into(),
            );
        }
        if reason == Failure::Cancelled {
            return super::problem(reason, "Local check stopped.".into());
        }
        if reason == Failure::Compile
            && let Task::Make(target) = &settings.task
        {
            return super::problem(
                reason,
                format!("make {target} failed at {commit}.\n{}", errors.join("\n")),
            );
        }
        failure(reason, &errors)
    })?;
    let result = if let Some(product) = product {
        let out = output.ok_or("Choose a new --output directory.")?;
        std::fs::DirBuilder::new()
            .mode(0o700)
            .create(&out)
            .map_err(|_| "Cannot create --output.")?;
        let out = out.canonicalize().map_err(|_| "Cannot locate --output.")?;
        let app = out.join(&product.name);
        let archive = out.join("Simulator.app.zip");
        let deadline = Instant::now() + Duration::from_secs(120);
        run(
            tool("/usr/bin/ditto", root.path())
                .arg(&product.app)
                .arg(&app),
            stop,
            deadline,
            Failure::Package,
        )
        .map_err(|reason| failure(reason, &[]))?;
        std::fs::copy(&product.archive, &archive)
            .map_err(|_| "Could not copy the simulator archive.")?;
        let mut hash = tool("/usr/bin/shasum", &out);
        hash.args(["-a", "256", "Simulator.app.zip"]);
        let data = query(Some(hash), 256, &Patience::new(stop, Duration::ZERO))
            .ok_or("Cannot hash the simulator archive.")?;
        let sha = std::str::from_utf8(&data)
            .ok()
            .and_then(|s| s.split_whitespace().next())
            .filter(|s| s.len() == 64 && builder::valid_commit(s))
            .ok_or("Cannot read the simulator archive digest.")?;
        let record = json!({"commit":commit,"state":"built","scheme":product.scheme,"xcode":product.xcode,
            "sha256":sha,"archive":"Simulator.app.zip","app":product.name});
        std::fs::write(out.join("build.json"), record.to_string())
            .map_err(|_| "Cannot save the build receipt.")?;
        let mut reply = record;
        reply["output"] = json!(out);
        reply
    } else {
        let Task::Make(target) = &settings.task else {
            return Err("Missing simulator product.".into());
        };
        json!({"commit":commit,"state":"passed","make":target})
    };
    if parsed.has("json") {
        print_json(&result)
    } else if let Some(path) = result["output"].as_str() {
        println!("Built {commit}. App, archive and receipt in {path}");
    } else {
        println!(
            "Passed: make {} at {commit}",
            result["make"].as_str().unwrap_or_default()
        );
    }
    Ok(exit::OK)
}
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_local_paths_or_known_git_transports_without_passwords_are_accepted() {
        for repo in [
            "git@git.example.com:me/app.git",
            "ssh://git@example.com:2222/app",
            "https://example.com/app.git",
            "/tmp/Local project.git",
        ] {
            assert!(remote(repo), "{repo}");
        }
        for repo in [
            "../repo",
            "https://example.com",
            "git@",
            "git@host",
            "ssh://git:pw@example.com/app",
            "https://token@example.com/app",
            "https://example.com/app?key=test",
            "ext::helper",
            "git://example.com/repo",
            "http://example.com/repo",
        ] {
            assert!(!remote(repo), "{repo}");
        }
    }

    #[test]
    fn prefer_source_diagnostics_over_xcode_task_summaries() {
        use std::io::Write;

        let temp = tempfile::tempdir().unwrap();
        let source = temp.path();
        let mut log = tempfile::tempfile().unwrap();
        for task in 1..=6 {
            writeln!(log, "error: task {task} failed with no further output").unwrap();
        }
        let detail = "Views/Trip.swift:33:4: error: expected expression";
        for _ in 0..2 {
            writeln!(log, "{}/{detail}", source.display()).unwrap();
        }
        writeln!(log, "/private/example/Library.swift:2:1: error: outside").unwrap();
        writeln!(log, "Trip.swift:2:1: error: see https://example.com").unwrap();
        assert_eq!(diagnostics(log, source, false), [detail]);

        let mut log = tempfile::tempfile().unwrap();
        writeln!(log, "error: unable to load build configuration").unwrap();
        assert_eq!(
            diagnostics(log, source, false),
            ["error: unable to load build configuration"]
        );
    }

    #[test]
    fn workspace_and_product_must_stay_in_their_own_directory() {
        use std::os::unix::fs::symlink;
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().join("source");
        let other = temp.path().join("elsewhere");
        for dir in [&root, &other] {
            std::fs::create_dir_all(dir.join("App.xcworkspace")).unwrap();
        }
        symlink(&other, root.join("linked")).unwrap();
        assert!(inside(&root, Path::new("App.xcworkspace")).is_some());
        assert!(inside(&root, Path::new("linked/App.xcworkspace")).is_none());
        assert!(inside(&root.join("linked"), Path::new("App.xcworkspace")).is_none());
    }
}
