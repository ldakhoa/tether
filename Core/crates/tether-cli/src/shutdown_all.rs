//! `tether shutdown --all`: every running simulator and emulator that this Tether started.
//!
//! Lists them first and asks. What somebody uses is named and left alone unless `--include-held`
//! ends those sessions, and what something else started is only named: `simctl shutdown all`,
//! which cannot tell, is never used. The host checks each device again right before it stops it,
//! so one that was taken or started again since the list is refused and keeps running.

use std::collections::HashSet;

use serde_json::{Value, json};
use tether_core::device::RunningDevice;
use tether_core::server::{RUNNING_METHOD, STOP_METHOD, StopRequest};

use crate::render;
use crate::session::{Failure, Session, exit};
use crate::terminal;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Request {
    pub yes: bool,
    pub include_held: bool,
}

/// What the command needs from Tether and the person, so that tests can stand in for both.
trait World {
    fn running(&mut self) -> Result<Vec<RunningDevice>, Failure>;
    fn stop(&mut self, request: &StopRequest) -> Result<(), Failure>;
    /// A line for the person, while the command works.
    fn say(&mut self, line: &str);
    /// The person's answer; `None` when nobody is there to give one.
    fn confirm(&mut self, text: &str, question: &str) -> Option<bool>;
}

struct Live(Session);

impl World for Live {
    fn running(&mut self) -> Result<Vec<RunningDevice>, Failure> {
        let mut answer = self.0.local(RUNNING_METHOD, json!({}))?;
        let devices = answer.get_mut("devices").map(Value::take);
        serde_json::from_value(devices.unwrap_or_default()).map_err(|_| {
            Failure::new(
                exit::FAILED,
                "Tether answered with a list of devices this command cannot read.",
            )
        })
    }

    fn stop(&mut self, request: &StopRequest) -> Result<(), Failure> {
        let request = json!(request);
        self.0.local(STOP_METHOD, request).map(|_| ())
    }

    fn say(&mut self, line: &str) {
        eprintln!("{line}");
    }

    fn confirm(&mut self, text: &str, question: &str) -> Option<bool> {
        terminal::confirm(text, question)
    }
}

/// What happened to each running device.
#[derive(Debug, Default, PartialEq)]
struct Report {
    shut_down: Vec<RunningDevice>,
    /// In use, so left alone.
    skipped: Vec<RunningDevice>,
    /// Still running, with the reason.
    failed: Vec<(RunningDevice, String)>,
    /// Running, and started by something else.
    not_started_here: Vec<RunningDevice>,
}

pub fn run(request: Request, session: Session, as_json: bool) -> i32 {
    match execute(request, &mut Live(session)) {
        Ok(report) => {
            if as_json {
                render::print_json(&report.json());
            } else {
                println!("{}", report.text());
            }
            if report.failed.is_empty() {
                exit::OK
            } else {
                exit::FAILED
            }
        }
        Err(failure) => {
            eprintln!("tether: {}", failure.message);
            failure.code
        }
    }
}

fn execute(request: Request, world: &mut dyn World) -> Result<Report, Failure> {
    let (started, not_started_here): (Vec<_>, Vec<_>) = world
        .running()?
        .into_iter()
        .partition(|device| device.registration.is_some());
    let (skipped, chosen): (Vec<_>, Vec<_>) = started
        .into_iter()
        .partition(|device| device.used_by.is_some() && !request.include_held);
    let mut report = Report {
        skipped,
        not_started_here,
        ..Report::default()
    };
    if chosen.is_empty() {
        return Ok(report);
    }
    if !request.yes {
        let question = match chosen.len() {
            1 => "Shut it down? [y/N] ".to_owned(),
            count => format!("Shut these {count} down? [y/N] "),
        };
        match world.confirm(&list(&chosen, &report), &question) {
            Some(true) => {}
            Some(false) => {
                return Err(Failure::new(exit::DECLINED, "Nothing was shut down."));
            }
            None => {
                let instead = if request.include_held {
                    "--include-held ends other people's sessions, so run it in a terminal."
                } else {
                    "Run it in a terminal, or with --yes."
                };
                return Err(Failure::new(
                    exit::NOBODY_HERE,
                    format!("Nobody is here to ask, so nothing was shut down. {instead}"),
                ));
            }
        }
    }
    for device in chosen {
        world.say(&format!("Shutting down {}…", device.name));
        let stop = StopRequest {
            id: device.id.clone(),
            registration: device.registration.clone().unwrap_or_default(),
            // Only a session the person saw in the list is ended, never one that began since.
            use_id: device.use_id.clone(),
        };
        match world.stop(&stop) {
            Ok(()) => report.shut_down.push(device),
            // Tether is gone, so every other device would fail the same way.
            Err(failure) if failure.code == exit::UNREACHABLE => return Err(failure),
            Err(failure) => report.failed.push((device, failure.message)),
        }
    }
    Ok(report)
}

/// "Test iPhone (iOS 26.3), held by an agent", with the id when its name is in `twice`.
fn line(device: &RunningDevice, twice: &HashSet<String>) -> String {
    let mut line = format!("  {} ({})", device.name, device.os);
    if twice.contains(&device.name) {
        line.push_str(&format!(" {}", device.id));
    }
    if let Some(used_by) = &device.used_by {
        line.push_str(&format!(", {used_by}"));
    }
    line
}

fn names_twice<'a>(devices: impl Iterator<Item = &'a RunningDevice>) -> HashSet<String> {
    let mut seen = HashSet::new();
    devices
        .filter(|device| !seen.insert(device.name.as_str()))
        .map(|device| device.name.clone())
        .collect()
}

fn section(title: &str, devices: &[RunningDevice], twice: &HashSet<String>) -> Option<String> {
    let lines: Vec<String> = devices.iter().map(|device| line(device, twice)).collect();
    (!lines.is_empty()).then(|| format!("{title}\n{}", lines.join("\n")))
}

const SKIPPED: &str = "In use, so left running (--include-held ends their sessions):";
const NOT_STARTED_HERE: &str = "Not started by this Tether, so left running:";

/// What the person is shown before the question.
fn list(chosen: &[RunningDevice], report: &Report) -> String {
    let twice = names_twice(
        chosen
            .iter()
            .chain(&report.skipped)
            .chain(&report.not_started_here),
    );
    [
        section("To shut down:", chosen, &twice),
        section(SKIPPED, &report.skipped, &twice),
        section(NOT_STARTED_HERE, &report.not_started_here, &twice),
    ]
    .into_iter()
    .flatten()
    .collect::<Vec<_>>()
    .join("\n")
}

impl Report {
    fn text(&self) -> String {
        let twice = names_twice(
            self.shut_down
                .iter()
                .chain(&self.skipped)
                .chain(self.failed.iter().map(|(device, _)| device))
                .chain(&self.not_started_here),
        );
        let failed: Vec<String> = self
            .failed
            .iter()
            .map(|(device, reason)| format!("{}: {reason}", line(device, &twice)))
            .collect();
        let parts: Vec<String> = [
            section("Shut down:", &self.shut_down, &twice),
            (!failed.is_empty()).then(|| format!("Still running:\n{}", failed.join("\n"))),
            section(SKIPPED, &self.skipped, &twice),
            section(NOT_STARTED_HERE, &self.not_started_here, &twice),
        ]
        .into_iter()
        .flatten()
        .collect();
        if self.shut_down.is_empty() && self.failed.is_empty() {
            let nothing = "No running device to shut down.".to_owned();
            return [vec![nothing], parts].concat().join("\n");
        }
        parts.join("\n")
    }

    fn json(&self) -> Value {
        let failed: Vec<Value> = self
            .failed
            .iter()
            .map(|(device, reason)| {
                json!({"id": device.id, "name": device.name, "os": device.os, "reason": reason})
            })
            .collect();
        let plain = |devices: &[RunningDevice]| -> Vec<Value> {
            devices
                .iter()
                .map(|d| json!({"id": d.id, "name": d.name, "os": d.os}))
                .collect()
        };
        let skipped: Vec<Value> = self
            .skipped
            .iter()
            .map(|d| json!({"id": d.id, "name": d.name, "os": d.os, "used_by": d.used_by}))
            .collect();
        json!({
            "shut_down": plain(&self.shut_down),
            "failed": failed,
            "skipped": skipped,
            "not_started_here": plain(&self.not_started_here),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[derive(Default)]
    struct FakeWorld {
        running: Vec<RunningDevice>,
        answer: Option<bool>,
        asked: Vec<String>,
        stopped: Vec<StopRequest>,
        refuses: Vec<(&'static str, i32)>,
    }

    impl World for FakeWorld {
        fn running(&mut self) -> Result<Vec<RunningDevice>, Failure> {
            Ok(self.running.clone())
        }
        fn stop(&mut self, request: &StopRequest) -> Result<(), Failure> {
            self.stopped.push(request.clone());
            match self.refuses.iter().find(|(id, _)| *id == request.id) {
                Some((_, code)) => Err(Failure::new(*code, "somebody uses it.")),
                None => Ok(()),
            }
        }
        fn say(&mut self, _: &str) {}
        fn confirm(&mut self, text: &str, question: &str) -> Option<bool> {
            self.asked.push(format!("{text}\n{question}"));
            self.answer
        }
    }

    fn device(id: &str, started: bool, used_by: Option<&str>) -> RunningDevice {
        RunningDevice {
            id: id.into(),
            name: format!("Test {id}"),
            os: "iOS 26.3".into(),
            registration: started.then(|| format!("start of {id}")),
            used_by: used_by.map(str::to_owned),
            use_id: used_by.map(|_| format!("use of {id}")),
        }
    }

    fn world(answer: Option<bool>) -> FakeWorld {
        FakeWorld {
            running: vec![
                device("A", true, None),
                device("B", true, Some("held by Ana")),
                device("C", false, None),
                device("D", true, None),
            ],
            answer,
            ..FakeWorld::default()
        }
    }

    fn stopped(world: &FakeWorld) -> Vec<(&str, &str, Option<&str>)> {
        world
            .stopped
            .iter()
            .map(|s| (s.id.as_str(), s.registration.as_str(), s.use_id.as_deref()))
            .collect()
    }

    #[test]
    fn it_asks_and_stops_only_what_this_tether_started_and_nobody_uses() {
        let mut world = world(Some(true));
        let report = execute(Request::default(), &mut world).unwrap();
        assert_eq!(
            stopped(&world),
            [("A", "start of A", None), ("D", "start of D", None)]
        );
        assert_eq!(
            world.asked,
            ["To shut down:\n  Test A (iOS 26.3)\n  Test D (iOS 26.3)\n\
              In use, so left running (--include-held ends their sessions):\n  \
              Test B (iOS 26.3), held by Ana\n\
              Not started by this Tether, so left running:\n  Test C (iOS 26.3)\n\
              Shut these 2 down? [y/N] "]
        );
        assert_eq!(
            report.text(),
            "Shut down:\n  Test A (iOS 26.3)\n  Test D (iOS 26.3)\n\
             In use, so left running (--include-held ends their sessions):\n  \
             Test B (iOS 26.3), held by Ana\n\
             Not started by this Tether, so left running:\n  Test C (iOS 26.3)"
        );
        assert_eq!(report.json()["skipped"][0]["used_by"], "held by Ana");
        assert_eq!(report.json()["not_started_here"][0]["id"], "C");
    }

    #[test]
    fn including_the_held_ones_ends_only_the_sessions_that_were_listed() {
        let mut world = world(Some(true));
        let request = Request {
            include_held: true,
            ..Request::default()
        };
        let report = execute(request, &mut world).unwrap();
        assert_eq!(
            stopped(&world),
            [
                ("A", "start of A", None),
                ("B", "start of B", Some("use of B")),
                ("D", "start of D", None)
            ]
        );
        assert!(report.skipped.is_empty());
    }

    #[test]
    fn without_a_yes_nothing_stops() {
        for (answer, code) in [(Some(false), exit::DECLINED), (None, exit::NOBODY_HERE)] {
            let mut world = world(answer);
            let failure = execute(Request::default(), &mut world).unwrap_err();
            assert_eq!(failure.code, code);
            assert!(world.stopped.is_empty());
        }
        let mut world = world(None);
        let request = Request {
            yes: true,
            ..Request::default()
        };
        execute(request, &mut world).unwrap();
        assert!(world.asked.is_empty());
        assert_eq!(world.stopped.len(), 2);
    }

    #[test]
    fn nothing_to_stop_is_said_without_a_question() {
        let mut world = world(None);
        world.running.retain(|d| d.id == "C");
        let report = execute(Request::default(), &mut world).unwrap();
        assert!(world.asked.is_empty());
        assert_eq!(
            report.text(),
            "No running device to shut down.\n\
             Not started by this Tether, so left running:\n  Test C (iOS 26.3)"
        );
        world.running.clear();
        let report = execute(Request::default(), &mut world).unwrap();
        assert_eq!(report.text(), "No running device to shut down.");
    }

    #[test]
    fn a_device_that_stays_on_does_not_keep_the_others_running() {
        let mut world = world(Some(true));
        world.refuses = vec![("A", exit::FAILED)];
        let report = execute(Request::default(), &mut world).unwrap();
        assert_eq!(world.stopped.len(), 2);
        assert_eq!(report.shut_down.len(), 1);
        assert!(
            report
                .text()
                .contains("Still running:\n  Test A (iOS 26.3): somebody uses it.")
        );
        // Without Tether there is nobody left to ask.
        world.stopped.clear();
        world.refuses = vec![("A", exit::UNREACHABLE)];
        let failure = execute(Request::default(), &mut world).unwrap_err();
        assert_eq!(failure.code, exit::UNREACHABLE);
        assert_eq!(world.stopped.len(), 1);
    }

    /// The Mac refuses a device whose holder changed while the person read the list.
    #[test]
    fn a_device_somebody_else_took_since_is_named_and_the_others_still_stop() {
        let mut world = world(Some(true));
        world.refuses = vec![("B", exit::FAILED)];
        let request = Request {
            include_held: true,
            ..Request::default()
        };
        let report = execute(request, &mut world).unwrap();
        assert_eq!(world.stopped.len(), 3);
        assert_eq!(report.shut_down.len(), 2);
        assert_eq!(report.json()["failed"][0]["id"], "B");
        assert!(
            report
                .text()
                .contains("Still running:\n  Test B (iOS 26.3), held by Ana: somebody uses it.")
        );
    }

    #[test]
    fn devices_with_one_name_are_told_apart_by_id() {
        let mut world = world(Some(true));
        for device in &mut world.running {
            device.name = "Test iPhone".into();
        }
        execute(Request::default(), &mut world).unwrap();
        assert!(world.asked[0].contains("  Test iPhone (iOS 26.3) A\n"));
    }
}
