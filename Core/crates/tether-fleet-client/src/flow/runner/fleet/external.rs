use std::os::unix::process::{CommandExt, ExitStatusExt};
use std::process::{Child, Command};
use std::time::{Duration, Instant};

use rustix::process::{Pid, Signal, WaitId, WaitIdOptions, kill_process_group, waitid};
use serde_json::json;
use tether_hub_link::agent::{Reply, VIDEO_START, local};
use tokio_util::sync::CancellationToken;

use tether_hub_link::refusal::Code;

use super::{Device, Fleet, LOST, Row, request, wait};
use crate::flow::{
    fleet::{ALL_BUSY, NO_MATCH, NO_TIER, Signals},
    record::{
        junit::{CommandResult, Preparation, publish_command},
        metadata,
    },
    video::{Capture, Clip},
};
use crate::{http_client::HttpClient, problem::Problem, session::exit, spec::Parsed};

const DEADLINE: &str = "External command exceeded its time limit.";
const PROOF_TIMEOUT: &str = "Device ownership check timed out.";
/// Longer than any hold lasts.
const NO_LIMIT: Duration = Duration::from_secs(2 * 86400);
const PROOF_WAIT: Duration = Duration::from_secs(5);

fn command_limit(value: Option<&str>) -> Result<Duration, &'static str> {
    value
        .map_or_else(
            || crate::defaults::COMMAND_SECONDS.to_string(),
            str::to_owned,
        )
        .parse::<u64>()
        .ok()
        .filter(|s| (1..=86400).contains(s))
        .map(Duration::from_secs)
        .ok_or("--command-timeout needs 1 to 86400 whole seconds")
}

const MISMATCH: &str = "No unique local device matches this lease. Run on the joined Mac as the same user, with an updated host.";

fn identify(
    candidates: &[(String, String)],
    nonce: &str,
    tag: &str,
) -> Result<(String, String), &'static str> {
    let mut matches = candidates
        .iter()
        .filter(|(id, _)| local::proof(id, nonce).as_deref() == Some(tag));
    let selected = matches.next().ok_or(MISMATCH)?;
    if matches.next().is_some() {
        return Err(MISMATCH);
    }
    Ok(selected.clone())
}

#[derive(Default)]
struct ProofTiming {
    sent: Option<Duration>,
    received: Option<Duration>,
    elapsed: Duration,
}

// The shortest supported idle limit is 30 seconds. A single inventory read
// after a cold boot can outlast it. Never retry the read or extend its budget.
fn refresh_inventory<T>(
    stop: &CancellationToken,
    now: impl Fn() -> Instant,
    mut verify: impl FnMut(Duration) -> Result<(), &'static str>,
    read: impl FnOnce(&mut dyn FnMut(Duration) -> bool) -> Result<T, String>,
) -> Result<T, Problem> {
    if stop.is_cancelled() {
        return Err(fault(super::CANCELLED));
    }
    let mut last = now();
    let mut status = Ok(());
    let result = read(&mut |remaining| {
        if status.is_ok() {
            if stop.is_cancelled() {
                status = Err(super::CANCELLED);
            } else if now().duration_since(last) >= Duration::from_secs(10) {
                status = verify(remaining);
                last = now();
            }
        }
        status.is_ok()
    });
    status.map_err(fault)?;
    if stop.is_cancelled() {
        return Err(fault(super::CANCELLED));
    }
    result.map_err(Into::into)
}

impl Device {
    fn matches_local(
        &mut self,
        id: &str,
        remaining: Duration,
        proof: &mut ProofTiming,
    ) -> Result<bool, &'static str> {
        let nonce = uuid::Uuid::new_v4().simple().to_string();
        let actual = self.local_tag(local::CHECK, &nonce, remaining, proof)?;
        Ok(local::proof(id, &nonce).as_ref() == Some(&actual))
    }

    fn local_tag(
        &mut self,
        check: &str,
        nonce: &str,
        limit: Duration,
        timing: &mut ProofTiming,
    ) -> Result<String, &'static str> {
        let check = request(check, json!({"nonce":nonce}));
        let connection = self.connection.as_mut().ok_or(LOST)?;
        let start = Instant::now();
        let result = wait(
            &self.runtime,
            &self.stop,
            limit.min(PROOF_WAIT),
            PROOF_TIMEOUT,
            async {
                let reply = connection
                    .request_observed(&check, || timing.sent = Some(start.elapsed()))
                    .await?;
                timing.received = Some(start.elapsed());
                Ok::<_, &'static str>(reply)
            },
        );
        timing.elapsed = start.elapsed();
        match result {
            Ok(Reply::Done { text }) => Ok(text),
            Ok(reply) => {
                if !Self::still_held(&check.tool, &reply) {
                    self.connection = None;
                }
                Err(MISMATCH)
            }
            Err(message) => {
                self.connection = None;
                Err(message)
            }
        }
    }

    fn record_command(&mut self) -> Result<(), &'static str> {
        let file = tempfile::tempfile().map_err(|_| "Cannot prepare the video file.")?;
        if !matches!(self.exchange(&request(VIDEO_START,json!({})))?, Reply::Done{text} if text=="video-started")
        {
            return Err("The Mac could not start video recording.");
        }
        self.video = Some(Capture::new(file));
        Ok(())
    }

    fn collect_command(&mut self) -> Option<Clip> {
        let (clip, bytes, limited) = self.stop_video(None)?;
        clip.stage(0, bytes, limited, |seq| self.video_chunk(seq))
    }
}

// Keep the child unreaped until after signalling its process group so its pid cannot be reused.
struct Guard(Option<Child>);
impl Drop for Guard {
    fn drop(&mut self) {
        if let Some(child) = &mut self.0 {
            let group = Pid::from_child(child);
            let _ = kill_process_group(group, Signal::TERM);
            std::thread::sleep(Duration::from_millis(250));
            let _ = kill_process_group(group, Signal::KILL);
            let _ = child.wait();
        }
    }
}

fn supervise(
    command: Command,
    stop: &CancellationToken,
    limit: Duration,
    launched: &mut bool,
    verify: impl FnMut(Duration) -> Result<(), &'static str>,
) -> Result<i32, &'static str> {
    supervise_at_interval(
        command,
        stop,
        limit,
        launched,
        Duration::from_secs(1),
        verify,
    )
}

pub(in crate::flow) fn supervise_at_interval(
    mut command: Command,
    stop: &CancellationToken,
    limit: Duration,
    launched: &mut bool,
    interval: Duration,
    mut verify: impl FnMut(Duration) -> Result<(), &'static str>,
) -> Result<i32, &'static str> {
    if stop.is_cancelled() {
        return Err("Run cancelled.");
    }
    let deadline = Instant::now() + limit;
    let child = command
        .process_group(0)
        .spawn()
        .map_err(|_| "Cannot start the test command.")?;
    *launched = true;
    let mut guard = Guard(Some(child));
    let mut last = Instant::now();
    loop {
        if stop.is_cancelled() {
            return Err("Run cancelled.");
        }
        if Instant::now() >= deadline {
            return Err(DEADLINE);
        }
        // try_wait reaps the leader, making a subsequent group signal unsafe.
        // Observe exit without releasing its PID until all remaining helpers
        // have been signalled, even when the suite itself succeeded.
        let group = Pid::from_child(guard.0.as_ref().unwrap());
        let options = WaitIdOptions::EXITED | WaitIdOptions::NOHANG | WaitIdOptions::NOWAIT;
        let exited = match rustix::io::retry_on_intr(|| waitid(WaitId::Pid(group), options)) {
            Ok(status) => status.is_some(),
            Err(rustix::io::Errno::CHILD) => {
                // No waitable child means we can no longer pin its PID.
                guard.0 = None;
                return Err("Lost the test command.");
            }
            Err(_) => return Err("Cannot check the test command."),
        };
        if exited {
            match kill_process_group(group, Signal::KILL) {
                Ok(()) | Err(rustix::io::Errno::SRCH) => {}
                // Darwin returns EPERM for a group containing only the zombie
                // leader. There are no remaining signalable processes in it.
                #[cfg(target_os = "macos")]
                Err(rustix::io::Errno::PERM) => {}
                Err(_) => return Err("Cannot stop background test processes."),
            }
            let status = guard
                .0
                .take()
                .unwrap()
                .wait()
                .map_err(|_| "Cannot reap the test command.")?;
            return Ok(status
                .code()
                .unwrap_or_else(|| 128 + status.signal().unwrap_or(1)));
        }
        if last.elapsed() >= interval {
            let result = verify(deadline.saturating_duration_since(Instant::now()));
            if Instant::now() >= deadline {
                return Err(DEADLINE);
            }
            result?;
            last = Instant::now();
        }
        std::thread::sleep(
            Duration::from_millis(50).min(deadline.saturating_duration_since(Instant::now())),
        );
    }
}

/// What a command never gets from the caller's environment: its tokens, and the variables that
/// lead to a device other than the held one.
const WITHHELD: [&str; 12] = [
    "TETHER_AUTH_TOKEN",
    crate::token::VARIABLE,
    crate::token::FILE_VARIABLE,
    "TETHER_HUB_RUN_TOKEN",
    tether_hub_link::administration::TOKEN_VARIABLE,
    tether_hub_link::administration::TOKEN_FILE_VARIABLE,
    "TETHER_HUB_TOKEN",
    "TETHER_DEVICE",
    "ANDROID_SERIAL",
    "ADB_SERVER_SOCKET",
    "ANDROID_ADB_SERVER_ADDRESS",
    "ANDROID_ADB_SERVER_PORT",
];

/// Runs `args` on this machine for as long as `held` says that its device is held, with
/// `variables` set, and answers with the command's own exit status. When the hold ends first the
/// command is stopped and its result does not count, as for [`external`].
pub fn while_held(
    args: &[String],
    variables: &[(&str, String)],
    held: impl Fn() -> bool,
) -> Result<i32, Problem> {
    let mut command = Command::new(&args[0]);
    command.args(&args[1..]);
    for name in WITHHELD {
        command.env_remove(name);
    }
    command.envs(variables.iter().map(|(name, value)| (name, value)));
    let stop = CancellationToken::new();
    let signals =
        Signals::for_command(stop.clone()).map_err(|_| "Cannot listen for termination.")?;
    let still = || held().then_some(()).ok_or(LOST);
    let mut launched = false;
    // The hold has an end of its own, which comes first.
    let result = supervise(command, &stop, NO_LIMIT, &mut launched, |_| still());
    if let Some(code) = signals.code() {
        return Ok(code);
    }
    let result = match result {
        // A success without the device proves nothing. A failure stays the command's own.
        Ok(0) => still().map(|()| 0),
        ended => ended,
    };
    result.map_err(|message| stopped(message, launched))
}

fn driver(args: &[String], native: &str, row: &Row) -> Command {
    let mut command = Command::new(&args[0]);
    command
        .args(&args[1..])
        .env("TETHER_DEVICE_ID", native)
        .env(
            "TETHER_PLATFORM",
            if row.is_emulator() { "android" } else { "ios" },
        )
        .env("TETHER_FLEET_SESSION", &row.id);
    for name in WITHHELD {
        command.env_remove(name);
    }
    if row.is_emulator() {
        command.env("ANDROID_SERIAL", native);
    }
    command
}

/// The code of a fixed sentence that kept the command from running, or stopped it. Where that is
/// neither a refusal nor a missing device the status stays 2: a 1 would look like the command's
/// own.
pub(super) fn fault(message: &str) -> Problem {
    let code = match message {
        NO_MATCH => Code::NoSuchDevice,
        ALL_BUSY => Code::DeviceBusy,
        NO_TIER => Code::ServiceTierUnavailable,
        super::EXPIRED => Code::QueueExpired,
        super::QUEUE_FULL => Code::QueueFull,
        super::TAKEN => Code::DeviceBusy,
        super::UNREACHED => Code::HubUnreachable,
        super::REFUSED => Code::Conflict,
        super::INSTALL_DECLINED => Code::Declined,
        super::INSTALL_NEEDS_APPROVAL | tether_hub_link::agent::INSTALL_NOT_ALLOWED => {
            Code::NobodyHere
        }
        super::INSTALL_NO_ROOM => Code::InsufficientDisk,
        LOST | super::BOOT_UNKNOWN => Code::OutcomeUnknown,
        super::CANCELLED => Code::Cancelled,
        _ => Code::ActionFailed,
    };
    let problem = Problem::new(code, message);
    match code {
        Code::ActionFailed => problem.with_exit(exit::USAGE),
        _ => problem,
    }
}

/// Why a command that was started did not end by itself, or why its success does not count.
fn stopped(message: &'static str, launched: bool) -> Problem {
    if launched && matches!(message, LOST | MISMATCH | PROOF_TIMEOUT) {
        let message = format!("The hold ended while the command was running. {message}");
        Problem::new(Code::HoldEnded, message).with_exit(exit::HOLD_LOST)
    } else {
        fault(message)
    }
}

/// Run user-supplied argv on this machine only. The hub never receives or chooses the command.
pub fn external(
    parsed: &Parsed,
    token: Option<&str>,
    writer: Option<&str>,
    inventory: impl Fn(bool, bool) -> Result<Vec<(String, String)>, String>,
) -> Result<i32, Problem> {
    external_with_progress(parsed, token, writer, |android, stopped, _| {
        inventory(android, stopped)
    })
}

/// Like [`external`], with a progress callback for a slow native inventory.
/// Call it with the time remaining on the original read and abort on false.
pub fn external_with_progress(
    parsed: &Parsed,
    token: Option<&str>,
    writer: Option<&str>,
    inventory: impl Fn(
        bool,
        bool,
        &mut dyn FnMut(Duration) -> bool,
    ) -> Result<Vec<(String, String)>, String>,
) -> Result<i32, Problem> {
    if parsed.rest.first().is_none_or(String::is_empty) || parsed.positionals != ["run"] {
        return Err("Provide a command after --.".into());
    }
    if parsed.has("share-messages") && parsed.value("junit").is_none() {
        return Err("--share-messages requires --junit".into());
    }
    if let Some(path) = parsed.value("junit")
        && (path.is_empty()
            || !matches!(std::fs::symlink_metadata(path),Err(e) if e.kind()==std::io::ErrorKind::NotFound))
    {
        return Err("Use a new --junit output path to avoid reporting stale results.".into());
    }
    let limit = command_limit(parsed.value("command-timeout"))?;
    let origin = parsed.value("hub").ok_or("Missing Fleet origin.")?;
    let unkept = crate::choosing::keeps_nothing(parsed)?;
    if unkept && parsed.value("junit").is_some() {
        return Err("--junit sends results to the hub, which --retention none rules out.".into());
    }
    // Nothing of a command with retention none reaches the hub, so it needs no write token.
    let writer = writer.filter(|v| !v.is_empty() && !unkept);
    let mut report = match writer {
        None if unkept => Preparation::unrecorded(),
        None => return Err("Set TETHER_HUB_RUN_TOKEN to record the command.".into()),
        Some(writer) => {
            let client = HttpClient::hub(origin, "--hub", Some(writer))
                .map_err(|e| e.replace(crate::token::VARIABLE, "TETHER_HUB_RUN_TOKEN"))?;
            Preparation::new(client, metadata(parsed)?, parsed.value("junit").is_some())
        }
    };
    let fleet = Fleet::prepare(parsed, token, writer)?.ok_or("Missing Fleet configuration.")?;
    let signals = Signals::listen(&fleet).map_err(|_| "Cannot listen for termination.")?;
    // Keep raw provider, local tool and HTTP errors out of shared run reports.
    let mut reason = "Device admission interrupted.";
    let mut execute = || -> Result<i32, Problem> {
        let mut selection = fleet.devices(1)?.remove(0);
        let row = &selection.row;
        let candidates = inventory(row.is_emulator(), row.is_shut_down(), &mut |_| {
            !fleet.stop.is_cancelled()
        })?;
        if candidates.is_empty() {
            return Err(MISMATCH.into());
        }
        let drained = CancellationToken::new();
        let mut boot_id = None;
        let mut unknown_boot = false;
        let mut device = Device::hold(
            &fleet,
            &mut selection,
            None,
            "External suite",
            &drained,
            |device| {
                let nonce = uuid::Uuid::new_v4().simple().to_string();
                let proof = device.local_tag(
                    local::CHECK_SHUTDOWN,
                    &nonce,
                    PROOF_WAIT,
                    &mut ProofTiming::default(),
                )?;
                let (id, _) = identify(&candidates, &nonce, &proof)?;
                if boot_id.get_or_insert(id.clone()) != &id {
                    return Err(MISMATCH);
                }
                report.reserve()
            },
            || unknown_boot = true,
        )
        .inspect_err(|error| {
            reason = match *error {
                _ if unknown_boot => super::BOOT_UNKNOWN,
                super::BOOT_FAILED => "Device boot failed or was refused.",
                tether_hub_link::agent::START_STORAGE_FAILURE => {
                    tether_hub_link::agent::START_STORAGE_FAILURE
                }
                tether_hub_link::agent::SERVICE_TIER_UNAVAILABLE => {
                    tether_hub_link::agent::SERVICE_TIER_UNAVAILABLE
                }
                super::EXPIRED => "Fleet admission timed out.",
                super::CANCELLED => "Device preparation cancelled.",
                MISMATCH => MISMATCH,
                PROOF_TIMEOUT => PROOF_TIMEOUT,
                _ => "Device admission interrupted.",
            };
        })
        .map_err(fault)?
        .ok_or_else(|| fault(LOST))?;
        reason = "Device ownership verification failed.";
        let row = &selection.row;
        let nonce = uuid::Uuid::new_v4().simple().to_string();
        let tag = device
            .local_tag(
                local::CHECK,
                &nonce,
                PROOF_WAIT,
                &mut ProofTiming::default(),
            )
            .map_err(fault)?;
        let (held, _) = identify(&candidates, &nonce, &tag)?;
        if boot_id.is_some_and(|id| id != held) {
            return Err(MISMATCH.into());
        }
        report.reserve()?;
        reason = "Device readiness or build preparation failed.";
        device.prepare(&fleet, &drained).map_err(fault)?;
        reason = "Local device identification failed.";
        // Installation and admission can take minutes. Resolve the current serial again.
        let started = Instant::now();
        let mut proof_attempts = 0_u64;
        let current = refresh_inventory(
            &fleet.stop,
            Instant::now,
            |remaining| {
                proof_attempts += 1;
                device
                    .matches_local(&held, remaining, &mut ProofTiming::default())?
                    .then_some(())
                    .ok_or(MISMATCH)
            },
            |active| inventory(row.is_emulator(), false, active),
        );
        // Admission timings require a successful match. Report the read
        // separately even when it times out before the driver can start.
        if parsed.has("timings") && !row.is_emulator() {
            diagnostic!(
                "Inventory {}",
                json!({
                    "elapsedUs": started.elapsed().as_micros(),
                    "proofAttempts": proof_attempts,
                })
            );
        }
        let current = current?;
        let (id, native) = identify(&current, &nonce, &tag)?;
        if native.is_empty() {
            return Err(MISMATCH.into());
        }
        if parsed.has("timings") {
            // Local monotonic durations only. A retry includes all prior
            // admission waits in time to the final successful grant.
            let timing = &device.timing;
            diagnostic!(
                "Admission {}",
                json!({
                    "grants": timing.grants,
                    "requestToGrantUs": timing.to_grant.as_micros(),
                    "bootRequestUs": timing.boot.map(|time| time.as_micros()),
                })
            );
        }
        if fleet.live {
            reason = "Live sharing setup failed.";
            let url = device.share(&fleet).map_err(fault)?;
            if parsed.value("ci-provider").is_none() {
                diagnostic!("Watch the device: {url}");
            }
        }
        let mut proof = ProofTiming::default();
        let mut checks = 0_u64;
        let mut slowest = Duration::ZERO;
        let mut verify = |device: &mut Device, remaining: Duration| {
            checks += 1;
            proof = ProofTiming::default();
            let matches = device.matches_local(&id, remaining, &mut proof)?;
            slowest = slowest.max(proof.elapsed);
            matches.then_some(()).ok_or(MISMATCH)
        };
        reason = "Fleet did not confirm the run setup.";
        let run = report.begin(row, device.watch_id.as_deref())?;
        let start = Instant::now();
        // Starting the report is distinct from starting the driver. Ownership
        // proof and optional video setup can still prevent dispatch.
        let mut launched = false;
        let status = (|| {
            verify(&mut device, PROOF_WAIT)?;
            if parsed.has("share-video") {
                device.record_command()?;
                // Starting capture may block while the lease changes hands.
                // Its acknowledgement cannot authorize a native process.
                verify(&mut device, PROOF_WAIT)?;
            }
            supervise(
                driver(&parsed.rest, &native, row),
                &fleet.stop,
                limit,
                &mut launched,
                |remaining| verify(&mut device, remaining),
            )
        })();
        let duration = start.elapsed().as_millis() as u64;
        // Release acknowledges teardown, even if another owner took over
        // between the last heartbeat and child exit. Require a fresh proof
        // before trusting results or reading video, also for short commands.
        let interruption = match status {
            Ok(_) => verify(&mut device, PROOF_WAIT).err(),
            Err(error) => Some(error),
        };
        // The command's own failure outlives the hold; its success does not.
        let mut problem = match status {
            Ok(0) | Err(_) => interruption.map(|error| stopped(error, launched)),
            Ok(_) => None,
        };
        if let Some(error) = interruption {
            diagnostic!("{error}");
        }
        let video = if interruption.is_none() {
            device.collect_command()
        } else {
            None
        };
        if parsed.has("share-video") && video.is_none() {
            diagnostic!("No complete video was available.");
        }
        // Losing the channel during a proof or final video fetch leaves no way to
        // confirm release. A successful child alone must not make that a green run.
        let release = if device.connection.is_some() {
            device.release()
        } else {
            Err("Device connection lost. Release was not confirmed.")
        };
        // The staged clip has not been offered to the hub. An unconfirmed release
        // must not advertise a pending recording or start an upload.
        let video = video.filter(|_| release.is_ok());
        drop(device);
        // Never block child termination or release on timing output. A completed
        // send is a local observation, not evidence that the Mac received it.
        if parsed.has("timings") {
            diagnostic!(
                "Ownership {}",
                json!({
                    "checks": checks,
                    "maxReplyUs": slowest.as_micros(),
                    "lastSentUs": proof.sent.map(|v| v.as_micros()),
                    "lastReplyUs": proof.received.map(|v| v.as_micros()),
                    "lastElapsedUs": proof.elapsed.as_micros(),
                })
            );
        }
        if let Err(message) = release {
            diagnostic!("{message}");
            if problem.is_none() && status == Ok(0) {
                problem = Some(Problem::new(Code::OutcomeUnknown, message).with_exit(exit::USAGE));
            }
        }
        // Preserve both the reason for stopping and the uncertainty about
        // ownership. Only fixed, client-safe diagnostics enter the report.
        let interruption = match (interruption, release.err()) {
            (Some(reason), Some(_)) => Some(format!("{reason} Device release was not confirmed.")),
            (reason, release) => reason.or(release).map(str::to_owned),
        }
        .map(|mut message| {
            if !launched {
                message.push_str(" The command did not start.");
            }
            message
        });
        let code = signals.code().unwrap_or_else(|| match (&problem, status) {
            (Some(problem), _) => problem.exit_status(),
            (None, Ok(code)) => code,
            (None, Err(_)) => exit::USAGE,
        });
        let report = run.map(|run| {
            publish_command(
                run,
                parsed,
                CommandResult {
                    signals: &signals,
                    row,
                    code,
                    duration,
                    interruption,
                    video,
                },
            )
        });
        match report.transpose() {
            Ok(None) => {}
            Ok(Some(value)) => {
                diagnostic!(
                    "Fleet run {} · {}",
                    value["id"].as_str().unwrap_or_default(),
                    value["status"].as_str().unwrap_or_default()
                );
                if code == 0 && value["status"] == "aborted" {
                    let message = "The Fleet run was recorded as aborted.";
                    problem = Some(Problem::new(Code::Conflict, message).with_exit(exit::USAGE));
                }
            }
            Err(message) if code != 0 => diagnostic!("Report failed: {message}"),
            Err(message) => return Err(message.into()),
        }
        match problem {
            // Without --json the reason is already printed.
            Some(problem) if parsed.has("json") => Err(problem),
            Some(problem) => Ok(problem.exit_status()),
            None => Ok(code),
        }
    };
    let result = execute();
    let code = signals.code().unwrap_or_else(|| {
        result
            .as_ref()
            .map_or_else(Problem::exit_status, |code| *code)
    });
    report.abort_pending(code, reason);
    // The acknowledgement can arrive after a signal, even before dispatch.
    signals.code().map(Ok).unwrap_or(result)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn slow_inventory_checks_the_held_device_within_the_original_budget() {
        let time = std::cell::Cell::new(Instant::now());
        let second = Duration::from_secs(1);
        let mut proofs = Vec::new();
        let result = refresh_inventory(
            &CancellationToken::new(),
            || time.get(),
            |remaining| {
                proofs.push(remaining);
                Ok(())
            },
            |active| {
                for elapsed in 1..=31 {
                    time.set(time.get() + second);
                    assert!(active((32 - elapsed) * second));
                }
                Ok("one read")
            },
        );
        assert_eq!(result.unwrap(), "one read");
        assert_eq!(proofs, [22 * second, 12 * second, 2 * second]);
    }

    #[test]
    fn cancellation_at_either_edge_of_an_inventory_read_stops_setup() {
        for before in [true, false] {
            let stop = CancellationToken::new();
            if before {
                stop.cancel();
            }
            let result = refresh_inventory(
                &stop,
                Instant::now,
                |_| panic!("fast read"),
                |_| {
                    assert!(!before);
                    stop.cancel();
                    Ok("late")
                },
            );
            assert!(result.unwrap_err().is(Code::Cancelled));
        }
    }

    #[test]
    fn interrupted_inventory_never_accepts_late_results_or_retries_a_lost_proof() {
        for failure in [super::super::CANCELLED, MISMATCH, LOST, PROOF_TIMEOUT] {
            let stop = CancellationToken::new();
            let time = std::cell::Cell::new(Instant::now());
            let mut attempts = 0;
            let result = refresh_inventory(
                &stop,
                || time.get(),
                |_| {
                    attempts += 1;
                    Err(failure)
                },
                |active| {
                    assert!(active(Duration::from_secs(30)));
                    if failure == super::super::CANCELLED {
                        stop.cancel();
                    }
                    time.set(time.get() + Duration::from_secs(10));
                    assert!(!active(Duration::from_secs(20)));
                    assert!(!active(Duration::from_secs(19)));
                    Ok("late")
                },
            );
            assert_eq!(attempts, usize::from(failure != super::super::CANCELLED));
            assert_eq!(result.unwrap_err().message(), failure);
        }
    }

    #[test]
    fn a_device_nobody_has_or_lends_keeps_its_exit_status_as_a_sentence() {
        assert_eq!(fault(NO_MATCH).exit_status(), exit::REFUSED);
        assert_eq!(fault(NO_TIER).exit_status(), exit::REFUSED);
        assert_eq!(fault(ALL_BUSY).exit_status(), exit::NO_DEVICE);
        assert_eq!(fault("Something else.").exit_status(), exit::USAGE);
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn identical_avds_and_unrelated_proofs_fail_closed() {
        let nonce = "0".repeat(32);
        let tag = local::proof("Test", &nonce).unwrap();
        let mut entries = vec![("Test".into(), "emulator-5554".into())];
        assert_eq!(identify(&entries, &nonce, &tag).unwrap().1, "emulator-5554");
        assert!(identify(&entries, &nonce, "other").is_err());
        entries.push(("Test".into(), "emulator-5556".into()));
        assert!(identify(&entries, &nonce, &tag).is_err());
    }

    #[test]
    fn late_ready_proofs_cannot_authorize_dispatch() {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_time()
            .build()
            .unwrap();
        let stop = CancellationToken::new();
        let late = wait(
            &runtime,
            &stop,
            Duration::from_millis(5),
            PROOF_TIMEOUT,
            async {
                // Model the thread being descheduled mid-poll and resuming
                // with the reply already buffered.
                std::thread::sleep(Duration::from_millis(20));
                Ok::<_, ()>("proof")
            },
        );
        assert_eq!(late, Err(PROOF_TIMEOUT));
        let mut polled = false;
        let expired = wait(&runtime, &stop, Duration::ZERO, PROOF_TIMEOUT, async {
            polled = true;
            Ok::<_, ()>("proof")
        });
        assert!(!polled);
        assert_eq!(expired, Err(PROOF_TIMEOUT));
        let cancelled = wait(&runtime, &stop, PROOF_WAIT, PROOF_TIMEOUT, async {
            stop.cancel();
            Ok::<_, ()>("proof")
        });
        assert_eq!(cancelled, Err(super::super::CANCELLED));
    }

    #[test]
    fn proof_timeout_is_distinct_from_transport_loss_and_cancellation() {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_time()
            .build()
            .unwrap();
        let stop = CancellationToken::new();
        let check = || {
            wait(
                &runtime,
                &stop,
                Duration::from_millis(2),
                PROOF_TIMEOUT,
                std::future::pending::<Result<(), ()>>(),
            )
        };
        assert_eq!(check(), Err(PROOF_TIMEOUT));
        assert_eq!(
            wait(&runtime, &stop, PROOF_WAIT, PROOF_TIMEOUT, async {
                Err::<(), _>("private")
            }),
            Err(LOST)
        );
        stop.cancel();
        assert_eq!(check(), Err(super::super::CANCELLED));
    }

    #[test]
    fn deadline_is_finite_and_stops_a_stubborn_command() {
        assert_eq!(command_limit(None), Ok(Duration::from_secs(3600)));
        for bad in ["", "NaN", "-1", "0", "0.5", "86401", "18446744073709551616"] {
            assert!(command_limit(Some(bad)).is_err());
        }
        assert_eq!(command_limit(Some("86400")), Ok(Duration::from_secs(86400)));
        let mut command = Command::new("/bin/sh");
        command.args(["-c", "trap '' TERM; sleep 5"]);
        let started = Instant::now();
        assert_eq!(
            supervise(
                command,
                &CancellationToken::new(),
                Duration::from_millis(100),
                &mut false,
                |_| Ok(())
            ),
            Err(DEADLINE)
        );
        assert!(started.elapsed() < Duration::from_secs(4));
    }

    #[test]
    fn heartbeat_cannot_extend_the_deadline_or_turn_timeout_into_success() {
        let mut command = Command::new("/bin/sh");
        command.args(["-c", "sleep 5"]);
        let limit = Duration::from_millis(300);
        let result = supervise_at_interval(
            command,
            &CancellationToken::new(),
            limit,
            &mut false,
            Duration::from_millis(100),
            |remaining| {
                assert!(remaining <= Duration::from_millis(200));
                std::thread::sleep(remaining);
                Err(LOST)
            },
        );
        assert_eq!(result, Err(DEADLINE));
    }

    #[test]
    fn completed_leaders_do_not_leave_background_input_running() {
        let root = tempfile::tempdir().unwrap();
        for code in [0, 7] {
            let mut command = Command::new("/bin/sh");
            command.current_dir(root.path()).args([
                "-c",
                "(trap '' TERM; touch started-$1; sleep 0.5; touch leaked-$1) & \
                 while [ ! -f started-$1 ]; do sleep 0.01; done; exit $1",
                "suite",
                &code.to_string(),
            ]);
            assert_eq!(
                supervise(
                    command,
                    &CancellationToken::new(),
                    PROOF_WAIT,
                    &mut false,
                    |_| Ok(())
                ),
                Ok(code)
            );
        }
        std::thread::sleep(Duration::from_millis(700));
        for code in [0, 7] {
            assert!(root.path().join(format!("started-{code}")).exists());
            assert!(!root.path().join(format!("leaked-{code}")).exists());
        }
    }

    #[test]
    fn signalled_leader_preserves_signal_exit_code() {
        let mut command = Command::new("/bin/sh");
        command.args(["-c", "kill -TERM $$"]);
        assert_eq!(
            supervise(
                command,
                &CancellationToken::new(),
                PROOF_WAIT,
                &mut false,
                |_| Ok(())
            ),
            Ok(143)
        );
    }

    #[test]
    fn a_completed_child_keeps_its_exit_code() {
        let mut command = Command::new("/bin/sh");
        command.args(["-c", "exit 7"]);
        assert_eq!(
            supervise(
                command,
                &CancellationToken::new(),
                PROOF_WAIT,
                &mut false,
                |_| Ok(())
            ),
            Ok(7)
        );
    }

    #[test]
    fn missing_executable_never_counts_as_launched() {
        let root = tempfile::tempdir().unwrap();
        let command = Command::new(root.path().join("missing"));
        let mut launched = false;
        assert_eq!(
            supervise(
                command,
                &CancellationToken::new(),
                PROOF_WAIT,
                &mut launched,
                |_| Ok(())
            ),
            Err("Cannot start the test command.")
        );
        assert!(!launched);
    }

    #[test]
    fn stopping_one_waiting_command_allows_the_other_to_finish() {
        use std::io::{Read, Write};
        use std::os::fd::OwnedFd;
        use std::os::unix::net::UnixStream;

        let folder = tempfile::tempdir().unwrap();
        let limit = Duration::from_secs(20);
        let waiting = || {
            let (us, child) = UnixStream::pair().unwrap();
            us.set_read_timeout(Some(limit)).unwrap();
            let mut command = Command::new("/bin/sh");
            command
                .current_dir(folder.path())
                .env_clear()
                .stdin(OwnedFd::from(child.try_clone().unwrap()))
                .stdout(OwnedFd::from(child))
                .args(["-c", "echo ready; read -r action && echo done"]);
            (us, command)
        };
        std::thread::scope(|scope| {
            let stop = CancellationToken::new();
            let (mut first, cancelled) = waiting();
            let (mut second, kept) = waiting();
            let run = |command, cancel: CancellationToken| {
                scope.spawn(move || {
                    let mut launched = false;
                    let result = supervise(command, &cancel, limit, &mut launched, |_| Ok(()));
                    assert!(launched);
                    result
                })
            };
            let cancelled = run(cancelled, stop.clone());
            let kept = run(kept, CancellationToken::new());
            for socket in [&mut first, &mut second] {
                let mut ready = [0; 6];
                socket.read_exact(&mut ready).unwrap();
                assert_eq!(&ready, b"ready\n");
            }
            stop.cancel();
            assert_eq!(cancelled.join().unwrap(), Err("Run cancelled."));
            assert_eq!(first.read(&mut [0]).unwrap(), 0);
            second.write_all(b"finish\n").unwrap();
            let mut result = String::new();
            second.read_to_string(&mut result).unwrap();
            assert_eq!(result, "done\n");
            assert_eq!(kept.join().unwrap(), Ok(0));
        });
    }

    #[test]
    fn cancellation_before_start_and_loss_while_running_stop_the_process_group() {
        let root = tempfile::tempdir().unwrap();
        let launch = || {
            let mut command = Command::new("/bin/sh");
            command
                .current_dir(root.path())
                .args(["-c", "touch began; (sleep 2; touch leaked) & wait"]);
            command
        };
        let stop = CancellationToken::new();
        stop.cancel();
        let mut launched = false;
        assert!(supervise(launch(), &stop, PROOF_WAIT, &mut launched, |_| Ok(())).is_err());
        assert!(!launched);
        assert!(!root.path().join("began").exists());
        assert_eq!(
            supervise(
                launch(),
                &CancellationToken::new(),
                PROOF_WAIT,
                &mut launched,
                |_| Err(LOST)
            ),
            Err(LOST)
        );
        assert!(launched);
        assert!(root.path().join("began").exists());
        std::thread::sleep(Duration::from_millis(1100));
        assert!(!root.path().join("leaked").exists());
    }
}
