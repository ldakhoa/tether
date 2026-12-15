use std::os::unix::process::{CommandExt, ExitStatusExt};
use std::process::{Child, Command};
use std::time::{Duration, Instant};

use rustix::process::{Pid, Signal, kill_process_group};
use serde_json::json;
use tether_hub_link::agent::{Reply, VIDEO_START, VIDEO_STOP, local};
use tokio_util::sync::CancellationToken;

use super::{Device, Fleet, LOST, Row, request, wait};
use crate::flow::{
    fleet::Signals,
    record::{
        junit::{CommandResult, begin, publish_command},
        metadata,
    },
    video::{Capture, Clip},
};
use crate::{http_client::HttpClient, spec::Parsed};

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

impl Device {
    fn local_tag(&mut self, check: &str, nonce: &str) -> Result<String, &'static str> {
        let check = request(check, json!({"nonce":nonce}));
        let connection = self.connection.as_mut().ok_or(LOST)?;
        match wait(&self.runtime, &self.stop, 5, connection.request(&check)) {
            Ok(Reply::Done { text }) => Ok(text),
            Ok(_) => Err(MISMATCH),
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
        let clip = self.video.take()?;
        let Reply::FlowVideo { bytes, limited } =
            self.exchange(&request(VIDEO_STOP, json!({}))).ok()?
        else {
            return None;
        };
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
    mut command: Command,
    stop: &CancellationToken,
    mut verify: impl FnMut() -> Result<(), &'static str>,
) -> Result<i32, &'static str> {
    if stop.is_cancelled() {
        return Err("Run cancelled.");
    }
    let child = command
        .process_group(0)
        .spawn()
        .map_err(|_| "Cannot start the test command.")?;
    let mut guard = Guard(Some(child));
    let mut last = Instant::now();
    loop {
        if stop.is_cancelled() {
            return Err("Run cancelled.");
        }
        if let Some(status) = guard
            .0
            .as_mut()
            .unwrap()
            .try_wait()
            .map_err(|_| "Cannot check the test command.")?
        {
            guard.0 = None;
            return Ok(status
                .code()
                .unwrap_or_else(|| 128 + status.signal().unwrap_or(1)));
        }
        if last.elapsed() >= Duration::from_secs(1) {
            verify()?;
            last = Instant::now();
        }
        std::thread::sleep(Duration::from_millis(50));
    }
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
    for name in [
        "TETHER_AUTH_TOKEN",
        "TETHER_HUB_API_TOKEN",
        "TETHER_HUB_RUN_TOKEN",
        "TETHER_HUB_TOKEN",
        "TETHER_DEVICE",
        "ANDROID_SERIAL",
        "ADB_SERVER_SOCKET",
        "ANDROID_ADB_SERVER_ADDRESS",
        "ANDROID_ADB_SERVER_PORT",
    ] {
        command.env_remove(name);
    }
    if row.is_emulator() {
        command.env("ANDROID_SERIAL", native);
    }
    command
}

/// Run user-supplied argv on this machine only. The hub never receives or chooses the command.
pub fn external(
    parsed: &Parsed,
    token: Option<&str>,
    writer: Option<&str>,
    inventory: impl Fn(bool, bool) -> Result<Vec<(String, String)>, String>,
) -> Result<i32, String> {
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
    let origin = parsed.value("hub").ok_or("Missing Fleet origin.")?;
    let writer = writer
        .filter(|v| !v.is_empty())
        .ok_or("Set TETHER_HUB_RUN_TOKEN to record the command.")?;
    let client = HttpClient::hub(origin, "--hub", Some(writer))
        .map_err(|e| e.replace("TETHER_HUB_API_TOKEN", "TETHER_HUB_RUN_TOKEN"))?;
    let body = metadata(parsed)?;
    let fleet =
        Fleet::prepare(parsed, token, Some(writer))?.ok_or("Missing Fleet configuration.")?;
    let signals = Signals::listen(&fleet).map_err(|_| "Cannot listen for termination.")?;
    let execute = || -> Result<i32, String> {
        let selection = fleet.devices(1)?.remove(0);
        let row = &selection.row;
        let candidates = inventory(row.is_emulator(), row.is_shut_down())?;
        if candidates.is_empty() {
            return Err(MISMATCH.into());
        }
        let drained = CancellationToken::new();
        let mut boot_id = None;
        let mut device = Device::hold(&fleet, &selection, "External suite", &drained, |device| {
            let nonce = uuid::Uuid::new_v4().simple().to_string();
            let proof = device.local_tag(local::CHECK_SHUTDOWN, &nonce)?;
            let (id, _) = identify(&candidates, &nonce, &proof)?;
            if boot_id.get_or_insert(id.clone()) != &id {
                return Err(MISMATCH);
            }
            Ok(())
        })?
        .ok_or(LOST)?;
        let nonce = uuid::Uuid::new_v4().simple().to_string();
        let tag = device.local_tag(local::CHECK, &nonce)?;
        let (held, _) = identify(&candidates, &nonce, &tag)?;
        if boot_id.is_some_and(|id| id != held) {
            return Err(MISMATCH.into());
        }
        device.prepare(&fleet, &drained)?;
        // Installation and admission can take minutes. Resolve the current serial again.
        let current = inventory(row.is_emulator(), false)?;
        let (id, native) = identify(&current, &nonce, &tag)?;
        if native.is_empty() {
            return Err(MISMATCH.into());
        }
        if fleet.live {
            let url = device.share(&fleet)?;
            if parsed.value("ci-provider").is_none() {
                diagnostic!("Watch the device: {url}");
            }
        }
        let verify = |device: &mut Device| {
            let nonce = uuid::Uuid::new_v4().simple().to_string();
            let actual = device.local_tag(local::CHECK, &nonce)?;
            if local::proof(&id, &nonce).as_ref() != Some(&actual) {
                return Err(MISMATCH);
            }
            Ok(())
        };
        let run = begin(
            client,
            body,
            parsed.value("junit").is_some(),
            row,
            device.watch_id.as_deref(),
        )?;
        let start = Instant::now();
        let status = (|| {
            verify(&mut device)?;
            if parsed.has("share-video") {
                device.record_command()?;
            }
            supervise(driver(&parsed.rest, &native, row), &fleet.stop, || {
                verify(&mut device)
            })
        })();
        let duration = start.elapsed().as_millis() as u64;
        if let Err(error) = status {
            diagnostic!("{error}");
        }
        let code = signals.code().unwrap_or(status.unwrap_or(2));
        let video = device.collect_command();
        if parsed.has("share-video") && video.is_none() {
            diagnostic!("No complete video was available.");
        }
        let release = device.release();
        drop(device);
        if let Err(message) = release {
            diagnostic!("{message}");
        }
        let report = publish_command(
            run,
            parsed,
            CommandResult {
                row,
                code,
                duration,
                aborted: status.is_err() || release.is_err(),
                video,
            },
        );
        match report {
            Ok(value) => {
                diagnostic!(
                    "Fleet run {} · {}",
                    value["id"].as_str().unwrap_or_default(),
                    value["status"].as_str().unwrap_or_default()
                );
                Ok(if code == 0 && value["status"] == "aborted" {
                    2
                } else {
                    code
                })
            }
            Err(message) if code != 0 => {
                diagnostic!("Report failed: {message}");
                Ok(code)
            }
            Err(message) => Err(message),
        }
    };
    let result = execute();
    signals.code().map(Ok).unwrap_or(result)
}

#[cfg(test)]
mod tests {
    use super::*;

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
        assert!(supervise(launch(), &stop, || Ok(())).is_err());
        assert!(!root.path().join("began").exists());
        assert_eq!(
            supervise(launch(), &CancellationToken::new(), || Err(LOST)),
            Err(LOST)
        );
        assert!(root.path().join("began").exists());
        std::thread::sleep(Duration::from_millis(1100));
        assert!(!root.path().join("leaked").exists());
    }
}
