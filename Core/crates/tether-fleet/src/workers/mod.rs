//! `tether-fleet worker`: one supervisor keeps a machine's disposable workers ready. Each device
//! runs in its own process with its own private state, token file and log: `tether serve` on a
//! Mac, `tether-fleet worker serve` (see [`serve`]) on a machine that is not one. The supervisor
//! only starts them, reads their events and decides what to start next.
pub(crate) mod child;
pub(crate) mod compare;
pub(crate) mod config;
mod foreign;
pub(crate) mod host;
mod kinds;
mod learn;
pub(crate) mod marker;
pub(crate) mod named;
mod plan;
pub(crate) mod recover;
mod removing;
mod run;
pub(crate) mod sandbox;
mod saving;
pub(crate) mod serve;
mod slots;
mod status;
pub(crate) mod store;
mod tell;
mod told;
mod updating;

pub use run::supervisor_running;

use std::path::Path;
use std::time::{SystemTime, UNIX_EPOCH};

use rustix::fs::{Mode, mkdirat};
use rustix::io::Errno;
use serde_json::json;
use tether_fleet_client::render::print_json;
use tether_fleet_client::session::exit;
use tether_fleet_client::worker::{Baseline, Platform};
use tether_hub_link::lease::Feature;
use tether_service::wsl::Machine;

use config::{Limits, Started, WorkersFile};
use learn::Learned;
use slots::State;

use crate::doctor::{Check, Status};
use crate::wsl;

const HELP: &str = "Usage: tether-fleet worker <command> <workers-file> [options]

  check <file>                     Validate the file, pool, tokens and baselines; start nothing
  setup <file>                     Create the private pool, slots and state folders (safe to repeat)
  run <file>                       Supervise workers in the foreground (for launchd or systemd);
                                   SIGTERM drains
  status <file>                    Show each slot, the limits and what fills next
  forget <file> [<baseline>]       Forget learned usage and learned kinds, for one baseline or all
  recover <file> <slot> [--apply [--expect <preview>]]
                                   Inspect a parked slot, then apply the checked cleanup
  empty <file> [--platform ios|android] [--apply]
                                   Stop this pool's workers, end their leases and recover the slots
  serve --hub <origin> --state-dir <path> --fleet-worker-pool <path> [options]
                                   Serve one disposable device for one lease.

For serve, choose --fleet-baseline <name@version> for Android or, experimentally,
--x86sim <path> --x86sim-model <model> [--x86sim-os <version>] --idle <duration>
for a single-use iPhone. Set --max-lease to limit a hold. See worker serve --help.

Add --json for machine-readable output. The workers file must be private (0600).
See docs/fleet-disposable-workers.md.";

/// Socket paths must fit macOS's 104-byte limit with the longest slot number. Linux allows a few
/// bytes more; the same limit there keeps one rule for a state folder.
pub(crate) const SOCKET_LIMIT: usize = 103;

pub fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_millis() as u64)
}

/// Where the supervisor keeps its files. Everything lives in the private state folder, apart
/// from the lock that keeps a second supervisor off the same pool.
pub mod paths {
    use std::path::PathBuf;

    use super::config::WorkersFile;

    pub const POOL_DRAIN: &str = ".tether-drain";

    pub fn supervisor_lock(file: &WorkersFile) -> PathBuf {
        file.pool.join(".tether-supervisor")
    }
    pub fn learned(file: &WorkersFile) -> PathBuf {
        file.state.join("learned.json")
    }
    /// The kinds kept because bookings asked for them.
    pub fn kinds(file: &WorkersFile) -> PathBuf {
        file.state.join("kinds.json")
    }
    pub fn status(file: &WorkersFile) -> PathBuf {
        file.state.join("status.json")
    }
    /// What the hub was told and is not over yet.
    pub fn told(file: &WorkersFile) -> PathBuf {
        file.state.join("told.json")
    }
    /// `worker empty --apply` leaves this for a running supervisor.
    pub fn empty_request(file: &WorkersFile) -> PathBuf {
        file.state.join("empty-request.json")
    }
    /// What the workers ask on behalf of the hub, and the machine's id.
    pub fn updates(file: &WorkersFile) -> PathBuf {
        file.state.join("updates")
    }
    pub fn slot_record(file: &WorkersFile, slot: u8) -> PathBuf {
        file.slot_dir(slot).join("slot.json")
    }
    pub fn pool_draining(file: &WorkersFile) -> bool {
        file.pool.join(POOL_DRAIN).exists()
    }
}

pub fn run(args: &[String]) -> Result<i32, String> {
    // It has options of its own, and it reads its token before anything else happens.
    if let [_, command, rest @ ..] = args
        && command == "serve"
    {
        return serve::run(rest);
    }
    let json = args.iter().any(|arg| arg == "--json");
    let apply = args.iter().any(|arg| arg == "--apply");
    let mut platform = None;
    let mut expected = None;
    let mut words = Vec::new();
    let mut iter = args.iter().map(String::as_str);
    while let Some(word) = iter.next() {
        match word {
            "--json" | "--apply" => {}
            "--expect" => {
                let value = iter.next().unwrap_or_default();
                if expected.is_some()
                    || value.len() != 16
                    || !value
                        .bytes()
                        .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase())
                {
                    return Err(
                        "Give --expect once with the 16 lowercase hex digits from the recovery preview.".into(),
                    );
                }
                expected = Some(value);
            }
            "--platform" => {
                platform = Some(match iter.next() {
                    Some("ios") => Platform::Ios,
                    Some("android") => Platform::Android,
                    _ => return Err("--platform takes ios or android.".into()),
                })
            }
            "--help" | "-h" => {
                println!("{HELP}");
                return Ok(exit::OK);
            }
            flag if flag.starts_with("--") => {
                return Err(format!("Unknown option {flag}.\n\n{HELP}"));
            }
            word => words.push(word),
        }
    }
    let ["worker", command, file, rest @ ..] = words.as_slice() else {
        return Err(HELP.into());
    };
    let usage = |ok: bool| if ok { Ok(()) } else { Err(HELP.to_string()) };
    if expected.is_some() && (*command != "recover" || !apply) {
        return Err("Use --expect only with worker recover --apply.".into());
    }
    let path = Path::new(file);
    match *command {
        "check" => {
            usage(rest.is_empty() && !apply && platform.is_none())?;
            check(path, json)
        }
        "setup" => {
            usage(rest.is_empty() && !apply && platform.is_none())?;
            setup(path, json)
        }
        "run" => {
            usage(rest.is_empty() && !apply && platform.is_none())?;
            run::Supervisor::start(path, json)?.run()
        }
        "status" => {
            usage(rest.is_empty() && !apply && platform.is_none())?;
            show_status(path, json)
        }
        "forget" => {
            usage(rest.len() <= 1 && !apply && platform.is_none())?;
            forget(path, rest.first().copied(), json)
        }
        "recover" => {
            usage(rest.len() == 1 && platform.is_none())?;
            let slot = rest[0]
                .parse::<u8>()
                .map_err(|_| "Give the slot as a number.".to_string())?;
            let file = WorkersFile::load(path)?;
            let result = recover::review(&file, slot, apply, expected, &recover::System)?;
            if json {
                print_json(&json!(result));
            } else {
                println!("{}", result.lines.join("\n"));
            }
            Ok(exit::OK)
        }
        "empty" => {
            usage(rest.is_empty())?;
            let file = WorkersFile::load(path)?;
            let (lines, clean) = recover::empty(&file, platform, apply, &recover::System)?;
            report(&lines, json, clean, apply);
            Ok(if clean { exit::OK } else { exit::FAILED })
        }
        _ => Err(HELP.into()),
    }
}

fn report(lines: &[String], json: bool, clean: bool, applied: bool) {
    if json {
        print_json(&json!({"applied": applied, "clean": clean, "report": lines}));
    } else {
        println!("{}", lines.join("\n"));
    }
}

/// How many boots at once the pool already allows: its numbered `.tether-warm-boots` folders.
fn warm_boot_slots(pool: &Path) -> Option<usize> {
    let entries = std::fs::read_dir(pool.join(".tether-warm-boots")).ok()?;
    Some(
        entries
            .take(64)
            .filter_map(Result::ok)
            .filter(|entry| {
                entry
                    .file_name()
                    .to_str()
                    .and_then(|name| name.parse::<u8>().ok())
                    .is_some_and(|n| (1..=16).contains(&n))
            })
            .count(),
    )
}

/// The end of a target's line, for a target whose simulators run in a sandbox.
fn sandbox_words(sandbox: &serde_json::Value) -> String {
    match sandbox::read(sandbox.clone()) {
        Ok(Some(sandbox)) => format!(
            ", each simulator in a sandbox (ports of this Mac it reaches: {})",
            sandbox.ports
        ),
        _ => String::new(),
    }
}

fn check(path: &Path, json: bool) -> Result<i32, String> {
    let mut file = WorkersFile::load(path)?;
    let mut problems = Vec::new();
    let mut warnings = Vec::new();
    if let Err(error) = file.resolve(host::installed, false) {
        problems.push(error);
    }
    let installed = host::installed();
    let (max_age, now) = (file.baseline_max_age()?, now_ms() / 1000);
    let longest = file.slot_dir(16).join("s");
    if longest.as_os_str().len() > SOCKET_LIMIT {
        problems.push(
            "The state folder path is too long for worker sockets. Choose a shorter one."
                .to_owned(),
        );
    }
    let program = if file.own_worker() {
        "tether-fleet"
    } else {
        "tether"
    };
    if !file.daemon_program().is_file() {
        problems.push(format!(
            "The {program} command was not found. Set \"daemon\" to its absolute path."
        ));
    }
    if file.own_worker() {
        own_worker_checks(&file, &mut problems, &mut warnings);
    }
    if let Err(refusal) = file.saves() {
        problems.push(refusal.into());
    }
    if let Err(refusal) = file.learns() {
        problems.push(refusal.into());
    }
    if let Err(refusal) = file.sandboxes() {
        problems.push(refusal.into());
    } else if file.targets.iter().any(|target| target.sandbox.is_some())
        && let Some(reason) = sandbox::missing(&file.daemon_program())
    {
        problems.push(sandbox::sentence(reason).into());
    }
    let learn_kinds = (file.learn_kinds.iter())
        .map(|platform| match platform {
            Platform::Ios => "ios",
            Platform::Android => "android",
        })
        .collect::<Vec<_>>();
    for (platform, name) in file.learn_kinds.iter().zip(&learn_kinds) {
        if file.limit(*platform) == 0 {
            problems.push(format!(
                "learn_kinds names {name}, but limits allow no {name} devices."
            ));
        }
    }
    if file.hub_updates && cfg!(target_os = "linux") {
        if file.daemon.is_some() {
            warnings.push("For updates from the hub, remove daemon so the workers use the supervisor's program.".into());
        }
        if let Err(why) = crate::service::check_updates() {
            warnings.push(why);
        }
    } else if file.hub_updates && updating::program().is_none() {
        warnings.push(
            "hub_updates is on, but no tether command is beside this program, so Tether cannot \
             update this machine. Update it by hand."
                .into(),
        );
    }
    let mut targets = Vec::new();
    for target in &file.targets {
        if let Some(create) = &target.create {
            if let Err(refusal) = file.creates() {
                problems.push(format!("{} {refusal}", target.id()));
            }
            let platform = create.rules.platform.as_str();
            if installed.could_make(&create.rules) == Some(false) {
                warnings.push(format!(
                    "Nothing installed fits the rules of {}, so its workers have nothing to make. \
                     Nothing is downloaded for a target.",
                    target.id()
                ));
            }
            problems.extend(not_allowed(&file, target.id(), platform));
            targets.push(json!({"baseline": target.id(), "platform": platform,
                "create": create.rules, "slots": target.slots, "sandbox": target.sandbox}));
            continue;
        }
        if let Some(name) = target.automatic() {
            // Its own problem is named above, and a recipe that is not made yet is none.
            let made =
                !target.baseline.is_empty() && Baseline::load(&file.pool, &target.baseline).is_ok();
            if !made {
                if !target.baseline.is_empty() {
                    warnings.push(format!(
                        "The recipe {name} does not exist yet. setup and run make it."
                    ));
                }
                continue;
            }
        }
        match Baseline::load(&file.pool, &target.baseline) {
            Ok(baseline) => {
                if let Err(refusal) = file.serves(baseline.platform()) {
                    problems.push(format!("{} {refusal}", target.id()));
                }
                if let Err(refusal) = target.sandboxes(baseline.platform()) {
                    problems.push(format!("{} {refusal}", target.id()));
                }
                let stale = installed.stale(&baseline, max_age, now);
                if let Some(stale) = stale {
                    let says = format!("{} is stale. {}", target.id(), stale.sentence());
                    if stale.blocks() {
                        problems.push(says);
                    } else {
                        warnings.push(says);
                    }
                }
                if !target.baseline.contains('#') {
                    warnings.push(format!(
                        "Pin {} as {} so a changed recipe cannot start.",
                        target.id(),
                        baseline.pin()
                    ));
                }
                if let Some(memory) = baseline.hardware().memory_mb
                    && f64::from(memory) > file.limits.android_gb * 1024.0
                {
                    warnings.push(format!(
                        "{} gives its emulator {memory} MB, more than limits.android_gb counts. \
                         Raise android_gb.",
                        target.id()
                    ));
                }
                let platform = match baseline.platform() {
                    Platform::Ios => "ios",
                    Platform::Android => "android",
                };
                problems.extend(not_allowed(&file, target.id(), platform));
                let started = match target.started() {
                    Started::Count(n) => json!(n),
                    Started::Learn { most } => json!({"learn": true, "most": most}),
                };
                targets.push(json!({"baseline": target.id(), "platform": platform, "ready": target.ready, "started": started,
                    "sandbox": target.sandbox,
                    "kind": baseline.kind().as_str(), "stale": stale.map(|stale| stale.as_str())}));
            }
            Err(error) => problems.push(format!("Baseline {}: {error}", target.id())),
        }
    }
    let mut tokens = 0;
    for slot in 1..=file.limits.total {
        match child::token(&file, slot) {
            Ok(_) => tokens += 1,
            Err(message) => problems.push(message),
        }
    }
    if let Some(existing) = warm_boot_slots(&file.pool)
        && existing != usize::from(file.limits.boots)
    {
        warnings.push(format!(
            "The pool allows {existing} boot(s) at once, but limits.boots is {}. Workers follow \
             the pool; setup does not change it.",
            file.limits.boots
        ));
    }
    warnings.extend(slot_marker_warnings(&file));
    warnings.extend(offline_for_adb(&file).map(Into::into));
    let beyond = run::slots_beyond_total(&file);
    if !beyond.is_empty() {
        warnings.push(run::beyond_total_sentence(&beyond));
    }
    let wants = |platform: &str| targets.iter().any(|t| t["platform"] == platform);
    if wants("android") {
        if file.limits.total == 1 && wants("ios") {
            warnings.push(
                "limits.total is 1 but the targets name both platforms. Once a slot has held a \
                 simulator it cannot hold an Android device, so allow at least 2."
                    .into(),
            );
        } else if (1..=file.limits.total).all(|slot| recover::simulator_storage(&file, slot)) {
            warnings.push(
                "Every slot has held a simulator, so no Android device can start. Raise \
                 limits.total, or stop the supervisor and remove the FleetDevices folder of a \
                 free slot's worker state."
                    .into(),
            );
        }
    }
    let pool_ready = (1..=file.limits.total).all(|slot| file.pool.join(slot.to_string()).is_dir());
    if !pool_ready {
        problems
            .push("The pool is not set up. Run tether-fleet worker setup with this file.".into());
    }
    // A recipe that is not made yet says nothing. Only Android baselines use the standalone worker.
    let platform = match &file.targets[0].create {
        Some(create) => create.platform(),
        None => Some(
            Baseline::load(&file.pool, &file.targets[0].baseline)
                .map_or(Platform::Android, |baseline| baseline.platform()),
        ),
    };
    let arguments = child::arguments(
        &file,
        1,
        &file.targets[0],
        platform,
        file.targets[0].create.is_none(),
        file.timing()?.idle.as_secs(),
    );
    // The worker would refuse them too, but only once it starts.
    if file.own_worker()
        && let Err(refusal) = serve::accepts(&arguments)
    {
        problems.push(refusal);
    }
    if json {
        print_json(&json!({
            "valid": problems.is_empty(), "problems": problems, "warnings": warnings,
            "targets": targets, "learn_kinds": learn_kinds, "hub_updates": file.hub_updates,
            "slots": file.limits.total, "tokens": tokens,
            "memory": {
                "pressure": file.limits.pressure_limit(), "free_memory": file.limits.free_memory,
            },
            "worker": {"program": program, "arguments": arguments, "token_variable": child::TOKEN_VARIABLE},
        }));
    } else {
        for warning in &warnings {
            println!("Warning: {warning}");
        }
        for problem in &problems {
            println!("Problem: {problem}");
        }
        for target in &targets {
            let sandbox = sandbox_words(&target["sandbox"]);
            if target["create"].is_object() {
                println!(
                    "{} ({}): keep {} slot(s) open to make a device for a booking{sandbox}.",
                    target["baseline"].as_str().unwrap_or(""),
                    target["platform"].as_str().unwrap_or(""),
                    target["slots"]
                );
                continue;
            }
            println!(
                "{} ({}): keep {} ready, started {}{sandbox}.",
                target["baseline"].as_str().unwrap_or(""),
                target["platform"].as_str().unwrap_or(""),
                target["ready"],
                target["started"]
            );
        }
        if !learn_kinds.is_empty() {
            println!(
                "Learned kinds ({}): keep one started device of each kind that bookings asked for \
                 often, after everything above.",
                learn_kinds.join(", ")
            );
        }
        println!(
            "Updates from the hub: {}.",
            if file.hub_updates {
                "on. Its administrators may have the Tether this supervisor runs from updated, \
                 with every service of that installation"
            } else {
                "off"
            }
        );
        println!(
            "{} slots, {tokens} with a private token file.",
            file.limits.total
        );
        println!("{}", memory_rules(&file.limits));
        println!("Each worker runs: {program} {}", arguments.join(" "));
        println!(
            "with the slot's token in {} and nothing else from this environment but HOME, USER, LANG, the developer tool folders and the paths of certificate and header files.",
            child::TOKEN_VARIABLE
        );
        println!(
            "{}",
            if problems.is_empty() {
                "The file is ready. Nothing was started."
            } else {
                "Fix the problems above. Nothing was started."
            }
        );
    }
    Ok(if problems.is_empty() {
        exit::OK
    } else {
        exit::FAILED
    })
}

/// When the supervisor starts nothing for lack of memory, in a sentence.
fn memory_rules(limits: &Limits) -> String {
    let pressure = limits.pressure_limit();
    let mut text = if pressure == config::PressureLimit::Off {
        "Memory pressure keeps nothing from starting ahead".to_owned()
    } else {
        format!(
            "Nothing starts ahead from memory pressure \"{}\" on",
            pressure.word()
        )
    };
    if let Some(share) = limits.free_memory {
        text.push_str(&format!(
            ", nor while less than {share}% of the memory is free"
        ));
    }
    text.push('.');
    text
}

fn not_allowed(file: &WorkersFile, id: &str, platform: &str) -> Option<String> {
    let most = match platform {
        "ios" => file.limits.ios,
        "android" => file.limits.android,
        // A file with too little of either is refused when it is read.
        _ => return None,
    };
    (most == 0).then(|| format!("{id} is {platform}, but limits allow no {platform} devices."))
}

/// What a machine must have to serve Android without a Mac: the lines of `doctor android --serve`,
/// with the disk of the state folder, and a state folder short enough for the adb socket in it.
fn own_worker_checks(file: &WorkersFile, problems: &mut Vec<String>, warnings: &mut Vec<String>) {
    problems.extend(too_deep_for_adb(file));
    for line in machine_checks(file) {
        match line.status {
            Status::Ok => {}
            Status::Warning => warnings.push(line.message),
            Status::Fail => problems.push(line.message),
        }
    }
}

/// The lines of `doctor android --serve` for this file, and on a Windows PC whether its folders and
/// its devices have the place they need.
fn machine_checks(file: &WorkersFile) -> Vec<Check> {
    // Disk space is read where the folder will be, also before `setup` has made it.
    let folder = file
        .state
        .ancestors()
        .find(|folder| folder.is_dir())
        .unwrap_or(Path::new("/"));
    let root = Path::new("/");
    let mut lines = crate::android::Sdk::locate().serve_checks(folder);
    let (images, emulators) = android_sources(file);
    if !emulators {
        // A container needs no SDK, no system image and no KVM.
        lines.retain(|line| matches!(line.id, "serve_disk" | "serve_memory"));
    }
    if !images.is_empty() {
        let mut problems = if cfg!(target_os = "linux") {
            tether_android_host::container::problems_with_reserve(
                &images,
                file.limits.container_disk_bytes,
            )
        } else {
            vec!["Android in a container needs a Linux machine.".into()]
        };
        if file.limits.offer.contains(&Feature::Adb) {
            problems.push(serve::NO_ADB.into());
        }
        let line = |problem| Check::new("serve_container", Status::Fail, problem);
        lines.extend(problems.into_iter().map(line));
    }
    lines.extend(
        wsl::folder_problem(root, file)
            .map(|problem| Check::new("serve_wsl", Status::Fail, problem)),
    );
    if wsl::distribution(root).is_some() {
        lines.extend(wsl::memory(&file.limits, host::read(folder).memory_gb));
    }
    lines
}

/// What `doctor workers` adds on a Windows PC: whatever of the machine keeps this pool from
/// working. Nothing elsewhere, and nothing for a file that cannot be read, which has its own line.
pub(crate) fn wsl_checks(path: &Path) -> Vec<Check> {
    if Machine::read(Path::new("/")).wsl.is_none() {
        return Vec::new();
    }
    let Ok(file) = WorkersFile::load(path) else {
        return Vec::new();
    };
    machine_checks(&file)
        .into_iter()
        .filter(|line| line.id == "serve_wsl" || line.status != Status::Ok)
        .collect()
}

/// The container images the targets start Android from, and whether some target is an emulator. A
/// baseline that is not there yet counts as an emulator.
fn android_sources(file: &WorkersFile) -> (Vec<String>, bool) {
    let mut images = Vec::new();
    let mut emulators = file.targets.is_empty();
    for target in &file.targets {
        let baseline = Baseline::load(&file.pool, &target.baseline).ok();
        match baseline.as_ref().and_then(Baseline::container) {
            Some(image) => images.push(image.to_owned()),
            None => emulators = true,
        }
    }
    images.sort();
    images.dedup();
    (images, emulators)
}

/// What offering adb costs on a machine that cannot close an emulator's way to the machine from
/// outside of Android.
fn offline_for_adb(file: &WorkersFile) -> Option<&'static str> {
    use tether_android_host::Isolation;
    let guest = Isolation::of(false) == Isolation::Guest && android_sources(file).1;
    (guest && file.limits.offer.contains(&Feature::Adb)).then_some(
        "limits.offer has adb, so the emulators here start without a network: a shell could remove \
         the rules that otherwise keep an app away from this machine. Apps that need a server do \
         not work in them. Leave adb out, or offer it on a Mac.",
    )
}

/// What to say when the longest path of an adb socket under the state folder is no socket path.
fn too_deep_for_adb(file: &WorkersFile) -> Option<String> {
    use tether_android_host::world::{ADB_SOCKET, SOCKET_PATH_LIMIT};
    let socket = file.daemon_state(16).join(serve::WORLD).join(ADB_SOCKET);
    let length = socket.as_os_str().len();
    (length >= SOCKET_PATH_LIMIT).then(|| {
        format!(
            "The state folder path is {} characters too long for adb's socket. Choose a shorter \
             one.",
            length + 1 - SOCKET_PATH_LIMIT
        )
    })
}

/// The restrictions of a slot that `setup` creates: the top slots are on demand, those for
/// either platform first, then iOS, then Android. With `either`, for workers that become what
/// they are asked for, the first slots are kept for one platform, so that the other one never has
/// more devices than its limit.
fn slot_markers(limits: &Limits, either: bool, slot: u8) -> Vec<&'static str> {
    let first = u32::from(limits.total) - limits.on_demand_total() + 1;
    let place = u32::from(slot).checked_sub(first);
    let on_demand = u32::from(limits.on_demand);
    let mut markers = Vec::new();
    if place.is_some() {
        markers.push(marker::ON_DEMAND);
    }
    if let Some(place) = place.filter(|place| *place >= on_demand) {
        markers.push(if place < on_demand + u32::from(limits.on_demand_ios) {
            marker::IOS_ONLY
        } else {
            marker::ANDROID_ONLY
        });
    } else if either {
        let above = |limit: u8, kept: u8| (limits.total.saturating_sub(limit)).saturating_sub(kept);
        let ios = above(limits.android, limits.on_demand_ios);
        let android = above(limits.ios, limits.on_demand_android);
        if slot <= ios {
            markers.push(marker::IOS_ONLY);
        } else if slot <= ios + android {
            markers.push(marker::ANDROID_ONLY);
        }
    }
    markers
}

/// What to say about existing pool slots when they keep fewer or other slots for unstarted
/// devices than the file asks, or for one platform. Only for a file that asks for a platform's
/// slots: restrictions made by hand are the owner's business otherwise.
fn slot_marker_warnings(file: &WorkersFile) -> Vec<String> {
    let limits = &file.limits;
    let either = file.serves_either();
    if limits.on_demand_ios == 0 && limits.on_demand_android == 0 && !either {
        return Vec::new();
    }
    let names = [marker::ON_DEMAND, marker::IOS_ONLY, marker::ANDROID_ONLY];
    let slots = (1..=limits.total)
        .map(|slot| {
            let dir = file.pool.join(slot.to_string());
            let has = names
                .iter()
                .copied()
                .filter(|name| dir.join(name).is_dir())
                .collect::<Vec<_>>();
            (slot, has, slot_markers(limits, either, slot))
        })
        .collect::<Vec<_>>();
    // Which slots carry the restrictions does not matter, only how many of each.
    let restricted = |all: Vec<&[&str]>| {
        let mut kinds = all
            .into_iter()
            .filter(|markers| {
                markers.contains(&marker::ON_DEMAND) || (either && !markers.is_empty())
            })
            .map(|markers| markers.join(" "))
            .collect::<Vec<_>>();
        kinds.sort();
        kinds
    };
    if restricted(slots.iter().map(|(_, has, _)| has.as_slice()).collect())
        == restricted(slots.iter().map(|(_, _, wants)| wants.as_slice()).collect())
    {
        return Vec::new();
    }
    let list = |markers: &[&str]| {
        if markers.is_empty() {
            "none".to_owned()
        } else {
            markers.join(" and ")
        }
    };
    slots
        .iter()
        .filter(|(_, has, wants)| has != wants)
        .map(|(slot, has, wants)| {
            format!(
                "Pool slot {slot} has the markers {}, but the file asks for {}. setup does not \
                 change a slot that exists.",
                list(has),
                list(wants)
            )
        })
        .collect()
}

fn setup(path: &Path, json: bool) -> Result<i32, String> {
    let mut file = WorkersFile::load(path)?;
    if let Some(refusal) = wsl::refusal(Path::new("/"), &file) {
        return Err(refusal);
    }
    let mut created = Vec::new();
    let mut note = |what: String, made: bool| {
        if made {
            created.push(what);
        }
    };
    let pool_new = store::ensure_dir(&file.pool)?;
    note("pool".into(), pool_new);
    let total = file.limits.total;
    let pool =
        marker::dir(None, &file.pool).map_err(|_| "Cannot open the worker pool.".to_string())?;
    // Slots that exist keep their restrictions. Only new top slots are marked.
    for slot in 1..=total {
        let made = store::ensure_dir(&file.pool.join(slot.to_string()))?;
        let markers = slot_markers(&file.limits, file.serves_either(), slot);
        if made && !markers.is_empty() {
            let fd = marker::dir(Some(&pool), slot.to_string())
                .map_err(|_| "Cannot open a pool slot.".to_string())?;
            for name in markers {
                match mkdirat(&fd, name, Mode::RWXU) {
                    Ok(()) | Err(Errno::EXIST) => {}
                    Err(_) => return Err(format!("Cannot mark what pool slot {slot} is for.")),
                }
            }
        }
        note(format!("pool slot {slot}"), made);
    }
    let boots = file.pool.join(".tether-warm-boots");
    if !boots.exists() {
        store::ensure_dir(&boots)?;
        for number in 1..=file.limits.boots {
            store::ensure_dir(&boots.join(number.to_string()))?;
        }
        note(
            format!("a limit of {} warm boot(s)", file.limits.boots),
            true,
        );
    }
    for dir in [&file.state, &file.state.join("slots"), &file.tokens] {
        let made = store::ensure_dir(dir)?;
        note(store::describe(dir), made);
    }
    for slot in 1..=total {
        let made = store::ensure_dir(&file.slot_dir(slot))?;
        store::ensure_dir(&file.daemon_state(slot))?;
        note(format!("state for slot {slot}"), made);
    }
    named::note(path, &file)?;
    if file
        .targets
        .iter()
        .any(|target| target.automatic().is_some())
    {
        let before = Baseline::list(&file.pool)?;
        file.resolve(host::installed, true)?;
        for target in file.targets.iter().filter(|t| t.automatic().is_some()) {
            let made = !before.iter().any(|one| one.id() == target.id());
            note(format!("the recipe {}", target.id()), made);
        }
    }
    let missing = (1..=total)
        .filter(|&slot| child::token(&file, slot).is_err())
        .collect::<Vec<_>>();
    if json {
        print_json(&json!({"created": created, "missing_tokens": missing}));
    } else {
        if created.is_empty() {
            println!("Everything was already in place. Nothing changed.");
        } else {
            println!("Created {}.", created.join(", "));
        }
        if !missing.is_empty() {
            let list = missing
                .iter()
                .map(u8::to_string)
                .collect::<Vec<_>>()
                .join(", ");
            println!(
                "Add a private host token file (0600) to the tokens folder for slot(s) {list}."
            );
        }
    }
    Ok(exit::OK)
}

/// Runs the supervisor of the workers file at `path` in this process, until it is stopped.
pub fn run_here(path: &Path) -> Result<i32, String> {
    run::Supervisor::start(path, false)?.run()
}

/// The memory of the machine as the supervisor counts it.
pub fn memory_gb(folder: &Path) -> Option<f64> {
    host::read(folder).memory_gb
}

fn show_status(path: &Path, json: bool) -> Result<i32, String> {
    let mut file = WorkersFile::load(path)?;
    let now = now_ms();
    // The supervisor's lock, not the age of a file, says whether it runs.
    let running = supervisor_running(&file);
    let live = if running {
        store::read_private(&paths::status(&file), 1 << 20)?
            .and_then(|bytes| serde_json::from_slice::<serde_json::Value>(&bytes).ok())
    } else {
        None
    };
    let status = match live {
        Some(status) => status,
        None => {
            // A kind that nothing installed fits is shown by the name of its recipe.
            if file.resolve(host::installed, false).is_err() {
                for target in &mut file.targets {
                    if let Some(name) = target.automatic().filter(|_| target.baseline.is_empty()) {
                        target.baseline = name;
                    }
                }
            }
            let baselines = file
                .targets
                .iter()
                .filter_map(|target| Baseline::load(&file.pool, &target.baseline).ok())
                .collect::<Vec<_>>();
            let stale = run::stale(&file, &baselines, &host::installed());
            let platforms = run::platforms(&file).unwrap_or_default();
            let slots = (1..=file.limits.total)
                .map(|slot| run::load_slot(&file, slot))
                .collect::<Vec<_>>();
            let learned = Learned::load(&paths::learned(&file));
            let kinds = if file.learn_kinds.is_empty() {
                json!([])
            } else {
                kinds::Learning::load(paths::kinds(&file), &file).status()
            };
            status::build(status::Input {
                file: &file,
                platforms: &platforms,
                slots: &slots,
                targets: &Default::default(),
                learned: &learned,
                kinds,
                stale: &stale,
                readings: None,
                running,
                draining: false,
                decision: None,
                pid: None,
                now,
            })
        }
    };
    if json {
        print_json(&status);
    } else {
        println!("{}", status::render(&status, now));
        let parked = status["slots"]
            .as_array()
            .into_iter()
            .flatten()
            .filter(|slot| slot["state"] == json!(State::Parked))
            .count();
        if parked > 0 {
            println!("Inspect a parked slot with: tether-fleet worker recover <file> <slot>");
        }
    }
    Ok(exit::OK)
}

fn forget(path: &Path, baseline: Option<&str>, json: bool) -> Result<i32, String> {
    let file = WorkersFile::load(path)?;
    let Some(_locks) = run::take_locks(&file)? else {
        return Err("A supervisor runs for this pool. Stop it first, or its next save keeps the old counts.".into());
    };
    let id = baseline.map(|b| b.split_once('#').map_or(b, |(id, _)| id));
    let mut learned = Learned::load(&paths::learned(&file));
    let removed = learned.forget(id);
    learned.save(&paths::learned(&file))?;
    let kinds = kinds::forget(&paths::kinds(&file), id, now_ms())?;
    if json {
        print_json(&json!({"forgotten": removed, "kinds": kinds}));
    } else {
        println!("Forgot {removed} learned entries and {kinds} learned kind(s) of device.");
    }
    Ok(exit::OK)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn serve_is_a_command_of_its_own_with_its_own_options() {
        let args = ["worker", "serve", "--help"].map(String::from);
        assert_eq!(run(&args), Ok(exit::OK));
        let args = ["worker", "serve", "--apply"].map(String::from);
        assert_eq!(run(&args), Ok(exit::USAGE));
        // Every other command wants the workers file first.
        let args = ["worker", "status"].map(String::from);
        assert!(
            run(&args)
                .unwrap_err()
                .starts_with("Usage: tether-fleet worker")
        );
    }

    #[test]
    fn only_an_apply_to_one_parked_slot_takes_a_single_preview_id() {
        let id = "a0123456789bcdef";
        let invalid = |args: &[&str]| {
            let args = args.iter().map(|word| word.to_string()).collect::<Vec<_>>();
            let error = run(&args).unwrap_err();
            assert!(error.contains("--expect"), "{error}");
        };
        for value in [
            "",
            "short",
            "0123456789abcdef0",
            "a123456789abcdef-",
            "0123456789abcdeZ",
        ] {
            invalid(&[
                "worker", "recover", "file", "1", "--apply", "--expect", value,
            ]);
        }
        invalid(&["worker", "recover", "file", "1", "--apply", "--expect"]);
        invalid(&[
            "worker", "recover", "file", "1", "--apply", "--expect", id, "--expect", id,
        ]);
        invalid(&["worker", "recover", "file", "1", "--expect", id]);
        invalid(&["worker", "empty", "file", "--apply", "--expect", id]);
    }

    #[test]
    fn the_supervisor_reads_a_workers_file_on_every_system() {
        let missing = tempfile::tempdir().unwrap().path().join("workers.json");
        let args = ["worker", "status", missing.to_str().unwrap()].map(String::from);
        let error = run(&args).unwrap_err();
        assert!(
            error.starts_with("Cannot open the workers file."),
            "{error}"
        );
    }

    #[test]
    fn slots_for_either_platform_leave_each_its_limit_and_no_more() {
        let limits = |value| serde_json::from_value::<Limits>(value).unwrap();
        let of = |limits: &Limits, either| -> Vec<Vec<&str>> {
            (1..=limits.total)
                .map(|slot| slot_markers(limits, either, slot))
                .collect()
        };
        let usual = limits(json!({"total": 3, "ios": 3, "android": 2}));
        assert_eq!(of(&usual, true), [vec![marker::IOS_ONLY], vec![], vec![]]);
        assert_eq!(of(&usual, false), [vec![], vec![], Vec::<&str>::new()]);
        let both = limits(json!({"total": 4, "ios": 3, "android": 2}));
        assert_eq!(
            of(&both, true),
            [
                vec![marker::IOS_ONLY],
                vec![marker::IOS_ONLY],
                vec![marker::ANDROID_ONLY],
                vec![]
            ]
        );
        // What is kept for unstarted devices of a platform counts for it.
        let kept = limits(json!({"total": 3, "ios": 3, "android": 2, "on_demand_ios": 1}));
        assert_eq!(
            of(&kept, true),
            [vec![], vec![], vec![marker::ON_DEMAND, marker::IOS_ONLY]]
        );
    }

    #[test]
    fn a_state_folder_too_deep_for_adb_is_a_problem_before_anything_starts() {
        let file = |state: &str| -> WorkersFile {
            serde_json::from_value(json!({"version": 1, "hub": "https://hub.example.com",
                "pool": "/srv/pool", "state": state, "tokens": "/srv/tokens",
                "daemon": "/usr/local/bin/tether-fleet",
                "targets": [{"baseline": "pixel@1", "ready": 1}]}))
            .unwrap()
        };
        assert_eq!(too_deep_for_adb(&file("/srv/tether")), None);
        let said = too_deep_for_adb(&file(&format!("/srv/{}", "x".repeat(90)))).unwrap();
        assert!(said.contains("too long for adb's socket"), "{said}");
    }

    #[test]
    fn a_target_is_an_emulator_or_a_container() {
        use std::os::unix::fs::PermissionsExt;
        let pool = tempfile::tempdir().unwrap();
        let private = std::fs::Permissions::from_mode(0o700);
        std::fs::set_permissions(pool.path(), private.clone()).unwrap();
        std::fs::create_dir(pool.path().join("1")).unwrap();
        std::fs::set_permissions(pool.path().join("1"), private).unwrap();
        let image = format!("android@sha256:{}", "0".repeat(64));
        let system = "phone@system-images/android-35/google_apis/x86_64/";
        let container = format!("phone@container/{image}");
        for (id, spec) in [
            ("pixel@1", system),
            ("box@1", &container),
            ("box@2", &container),
        ] {
            Baseline::create(pool.path(), id, Platform::Android, spec).unwrap();
        }
        let sources = |names: &[&str]| {
            let targets = names
                .iter()
                .map(|name| json!({"baseline": name, "ready": 1}));
            let file: WorkersFile = serde_json::from_value(json!({
                "version": 1, "hub": "https://hub.example.com", "pool": pool.path(),
                "state": "/srv/state", "tokens": "/srv/tokens",
                "targets": targets.collect::<Vec<_>>(),
            }))
            .unwrap();
            android_sources(&file)
        };
        assert_eq!(sources(&["box@1", "box@2"]), (vec![image.clone()], false));
        assert_eq!(sources(&["box@1", "pixel@1"]), (vec![image], true));
        assert_eq!(sources(&["not-made-yet@1"]), (Vec::new(), true));
    }

    #[test]
    fn a_check_says_that_adb_costs_the_network_where_only_rules_in_android_keep_an_app_in() {
        let mut file: WorkersFile = serde_json::from_value(json!({
            "version": 1, "hub": "https://hub.example.com", "pool": "/srv/pool",
            "state": "/srv/state", "tokens": "/srv/tokens", "limits": {"offer": ["adb"]},
            "targets": [{"baseline": "pixel@1", "ready": 1}]
        }))
        .unwrap();
        let said = offline_for_adb(&file);
        assert_eq!(said.is_none(), cfg!(target_os = "macos"), "{said:?}");
        file.limits.offer.clear();
        assert_eq!(offline_for_adb(&file), None);
    }
}
