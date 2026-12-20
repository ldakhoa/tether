//! `tether simulator run`: a temporary simulator for one command.
//!
//! The command makes a simulator that belongs to this connection, boots it, runs the command with
//! `TETHER_DEVICE` set to its id, and deletes it when the command ends. The connection stays open
//! for the whole run, so Tether deletes the simulator by itself if this process dies. For CI jobs
//! and for several agents working at once, each with a simulator of its own.

use std::sync::atomic::{AtomicI32, Ordering};
use std::time::Duration;

use serde_json::{Map, Value, json};

use crate::render;
use crate::session::{Failure, Session, exit};

/// The environment variable a command's `tether` calls read the device from.
pub const DEVICE_ENVIRONMENT_KEY: &str = "TETHER_DEVICE";

/// The device a command acts on when it is given none: `TETHER_DEVICE`, if it names one.
pub fn device_from_environment() -> Option<String> {
    device_named(std::env::var(DEVICE_ENVIRONMENT_KEY).ok().as_deref())
}

/// `value` as a device, unless it is empty.
pub fn device_named(value: Option<&str>) -> Option<String> {
    value
        .map(str::trim)
        .filter(|name| !name.is_empty())
        .map(str::to_owned)
}

/// The device type used when `--model` is left out.
pub const DEFAULT_MODEL: &str = "iPhone 17 Pro";

/// What `tether simulator run` was asked.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Request {
    pub model: Option<String>,
    pub os: Option<String>,
    pub name: Option<String>,
    /// Leave the simulator after the command and print its id.
    pub keep: bool,
    /// The program and its arguments, as typed after `--`.
    pub command: Vec<String>,
}

/// What the run needs from the outside, so that tests can stand in for Tether and the command.
pub trait World {
    /// Calls a tool on the connection that stays open for the whole run. A tool that reports an
    /// error is an `Err`.
    fn call(&mut self, tool: &str, arguments: Map<String, Value>) -> Result<String, Failure>;

    /// Runs the command with `environment` added to this process's, until it ends, and returns
    /// its exit status. Interrupt and terminate signals reach it meanwhile.
    fn run_command(
        &mut self,
        program: &str,
        arguments: &[String],
        environment: &[(String, String)],
    ) -> Result<i32, String>;

    /// A line for stderr.
    fn say(&mut self, line: &str);

    /// A line for stdout.
    fn print(&mut self, line: &str);

    /// The name for a simulator made without `--name`.
    fn default_name(&self) -> String;
}

/// The simulator's id in `create_simulator`'s answer ("… id <id>. It is shut down …"). The last
/// ", id " is the one: the name may hold the same words.
pub fn simulator_id(answer: &str) -> Option<&str> {
    let after = &answer[answer.rfind(", id ")? + ", id ".len()..];
    let id = after.split_whitespace().next()?.trim_end_matches('.');
    (!id.is_empty()).then_some(id)
}

/// The arguments for `create_simulator`.
pub fn create_arguments(request: &Request, name: &str) -> Map<String, Value> {
    let mut arguments = Map::new();
    arguments.insert("name".into(), json!(name));
    arguments.insert(
        "model".into(),
        json!(request.model.as_deref().unwrap_or(DEFAULT_MODEL)),
    );
    if let Some(os) = &request.os {
        arguments.insert("os_version".into(), json!(os));
    }
    // Kept simulators are the person's to delete; only a temporary one goes with the connection.
    if !request.keep {
        arguments.insert("temporary".into(), json!(true));
    }
    arguments
}

fn with_device(device: &str) -> Map<String, Value> {
    let mut arguments = Map::new();
    arguments.insert("device".into(), json!(device));
    arguments
}

/// Runs the command on a new simulator and returns the exit status for this process: the
/// command's, or Tether's own when the simulator could not be made or booted.
pub fn run(request: &Request, world: &mut dyn World) -> i32 {
    let Some((program, arguments)) = request.command.split_first() else {
        world.say("tether: missing the command to run after --");
        return exit::USAGE;
    };
    let name = request.name.clone().unwrap_or_else(|| world.default_name());
    let answer = match world.call("create_simulator", create_arguments(request, &name)) {
        Ok(answer) => answer,
        Err(failure) => return fail(world, &failure),
    };
    let Some(id) = simulator_id(&answer).map(str::to_owned) else {
        world.say(&format!(
            "tether: Tether made a simulator but did not say its id: {answer}"
        ));
        return exit::FAILED;
    };
    world.say(&format!(
        "Created the simulator \"{name}\" ({id}); booting it…"
    ));
    if let Err(failure) = world.call("boot_device", with_device(&id)) {
        let code = fail(world, &failure);
        remove(request, world, &id);
        return code;
    }
    let environment = [(DEVICE_ENVIRONMENT_KEY.to_owned(), id.clone())];
    let status = match world.run_command(program, arguments, &environment) {
        Ok(status) => status,
        Err(message) => {
            world.say(&format!("tether: could not run {program}: {message}"));
            // As a shell says it: not found, or found but not runnable.
            if message.contains("No such file") || message.contains("not found") {
                127
            } else {
                126
            }
        }
    };
    remove(request, world, &id);
    if request.keep {
        world.print(&id);
    }
    status
}

/// Deletes the simulator, unless it is to be kept. A failure here is not the command's: Tether
/// deletes a temporary simulator when this connection closes anyway.
fn remove(request: &Request, world: &mut dyn World, id: &str) {
    if request.keep {
        world.say(&format!(
            "The simulator {id} stays; `tether sim-delete {id}` removes it."
        ));
        return;
    }
    if let Err(failure) = world.call("delete_simulator", with_device(id)) {
        world.say(&format!(
            "tether: could not delete the simulator {id} ({}); Tether deletes it when this command's connection closes.",
            failure.message
        ));
    }
}

fn fail(world: &mut dyn World, failure: &Failure) -> i32 {
    world.say(&format!("tether: {}", failure.message));
    failure.code
}

// MARK: The live world

/// Signals that reached this process during a run, to be passed to the command.
static PENDING_SIGNAL: AtomicI32 = AtomicI32::new(0);

extern "C" fn remember_signal(signal: libc::c_int) {
    PENDING_SIGNAL.store(signal, Ordering::SeqCst);
}

/// Whether to pass `signal` to the command. A terminal sends Control-C to everything in its
/// foreground group, so a command that shares this process's group already has it; passing it
/// again would be a second interrupt, which many programs treat as "stop now".
pub fn should_forward(signal: i32, command_got_it_from_the_terminal: bool) -> bool {
    !(signal == libc::SIGINT && command_got_it_from_the_terminal)
}

/// Whether this process is in its terminal's foreground group (so that a Control-C reached the
/// command too).
fn in_terminal_foreground() -> bool {
    // SAFETY: plain queries about this process.
    unsafe { libc::isatty(0) == 1 && libc::tcgetpgrp(0) == libc::getpgrp() }
}

/// Runs `program` and waits for it, passing on each signal `next_signal` reports. Returns its exit
/// status; a command ended by a signal gives 128 plus the signal, as a shell does.
pub fn run_child(
    program: &str,
    arguments: &[String],
    environment: &[(String, String)],
    mut next_signal: impl FnMut() -> Option<i32>,
    command_got_it_from_the_terminal: bool,
) -> Result<i32, String> {
    use std::os::unix::process::ExitStatusExt;
    let mut child = std::process::Command::new(program)
        .args(arguments)
        .envs(environment.iter().map(|(key, value)| (key, value)))
        .spawn()
        .map_err(|error| error.to_string())?;
    let pid = child.id() as libc::pid_t;
    loop {
        if let Some(status) = child.try_wait().map_err(|error| error.to_string())? {
            return Ok(status
                .code()
                .unwrap_or_else(|| 128 + status.signal().unwrap_or(0)));
        }
        if let Some(signal) = next_signal()
            && should_forward(signal, command_got_it_from_the_terminal)
        {
            // SAFETY: signalling the child this function started and has not yet reaped.
            unsafe {
                libc::kill(pid, signal);
            }
        }
        std::thread::sleep(Duration::from_millis(20));
    }
}

/// The world of a real run: one open session, real processes and the real terminal.
pub struct Live {
    pub session: Session,
}

impl World for Live {
    fn call(&mut self, tool: &str, arguments: Map<String, Value>) -> Result<String, Failure> {
        self.session.require(tool)?;
        let result = self.session.call(tool, arguments)?;
        let text = render::use_commands(&render::texts(&result).join("\n"));
        if result.get("isError").and_then(Value::as_bool) == Some(true) {
            let code = if text.starts_with(render::DECLINED_PREFIX) {
                exit::DECLINED
            } else if text.starts_with(render::NOBODY_HERE_PREFIX) {
                exit::NOBODY_HERE
            } else {
                exit::FAILED
            };
            return Err(Failure::new(code, text));
        }
        Ok(text)
    }

    fn run_command(
        &mut self,
        program: &str,
        arguments: &[String],
        environment: &[(String, String)],
    ) -> Result<i32, String> {
        PENDING_SIGNAL.store(0, Ordering::SeqCst);
        // SAFETY: the handler only stores into an atomic.
        let (previous_interrupt, previous_terminate) = unsafe {
            (
                libc::signal(
                    libc::SIGINT,
                    remember_signal as *const () as libc::sighandler_t,
                ),
                libc::signal(
                    libc::SIGTERM,
                    remember_signal as *const () as libc::sighandler_t,
                ),
            )
        };
        let from_terminal = in_terminal_foreground();
        let status = run_child(
            program,
            arguments,
            environment,
            || Some(PENDING_SIGNAL.swap(0, Ordering::SeqCst)).filter(|signal| *signal != 0),
            from_terminal,
        );
        // SAFETY: putting back what was there.
        unsafe {
            libc::signal(libc::SIGINT, previous_interrupt);
            libc::signal(libc::SIGTERM, previous_terminate);
        }
        status
    }

    fn say(&mut self, line: &str) {
        eprintln!("{line}");
    }

    fn print(&mut self, line: &str) {
        println!("{line}");
    }

    fn default_name(&self) -> String {
        format!("tether-run-{}", std::process::id())
    }
}

#[cfg(test)]
mod tests {
    use std::cell::Cell;

    use super::*;

    /// A command that ran: the program, its arguments and the environment it was given.
    type Ran = (String, Vec<String>, Vec<(String, String)>);

    /// Records what the run did, and answers as Tether would.
    #[derive(Default)]
    struct Fake {
        calls: Vec<(String, Map<String, Value>)>,
        /// What the commands ran with.
        ran: Vec<Ran>,
        said: Vec<String>,
        printed: Vec<String>,
        /// The tool that fails, and how.
        failing: Option<(&'static str, Failure)>,
        command_status: i32,
        command_missing: bool,
    }

    impl World for Fake {
        fn call(&mut self, tool: &str, arguments: Map<String, Value>) -> Result<String, Failure> {
            self.calls.push((tool.to_owned(), arguments));
            if let Some((failing, failure)) = &self.failing
                && *failing == tool
            {
                return Err(Failure::new(failure.code, failure.message.clone()));
            }
            Ok(match tool {
                "create_simulator" => "Created the simulator \"x\" (iPhone 17 Pro on iOS 26.3), id AAAA-1111. It is shut down; boot_device starts it. It is temporary: Tether deletes it, without asking, when this connection closes or Tether quits.".into(),
                other => format!("{other} done"),
            })
        }

        fn run_command(
            &mut self,
            program: &str,
            arguments: &[String],
            environment: &[(String, String)],
        ) -> Result<i32, String> {
            self.ran
                .push((program.to_owned(), arguments.to_vec(), environment.to_vec()));
            if self.command_missing {
                return Err("No such file or directory (os error 2)".into());
            }
            Ok(self.command_status)
        }

        fn say(&mut self, line: &str) {
            self.said.push(line.to_owned());
        }

        fn print(&mut self, line: &str) {
            self.printed.push(line.to_owned());
        }

        fn default_name(&self) -> String {
            "tether-run-1".into()
        }
    }

    fn request(keep: bool) -> Request {
        Request {
            command: vec!["xcodebuild".into(), "test".into()],
            keep,
            ..Request::default()
        }
    }

    fn tools(fake: &Fake) -> Vec<&str> {
        fake.calls.iter().map(|(tool, _)| tool.as_str()).collect()
    }

    #[test]
    fn makes_boots_runs_with_the_device_and_deletes() {
        let mut fake = Fake::default();
        let code = run(
            &Request {
                model: Some("iPad (A16)".into()),
                os: Some("26.3".into()),
                name: Some("CI".into()),
                ..request(false)
            },
            &mut fake,
        );
        assert_eq!(code, 0);
        assert_eq!(
            tools(&fake),
            ["create_simulator", "boot_device", "delete_simulator"]
        );
        assert_eq!(
            fake.calls[0].1,
            json!({"name": "CI", "model": "iPad (A16)", "os_version": "26.3", "temporary": true})
                .as_object()
                .unwrap()
                .clone()
        );
        assert_eq!(fake.calls[1].1["device"], "AAAA-1111");
        assert_eq!(fake.calls[2].1["device"], "AAAA-1111");
        assert_eq!(
            fake.ran,
            [(
                "xcodebuild".to_owned(),
                vec!["test".to_owned()],
                vec![("TETHER_DEVICE".to_owned(), "AAAA-1111".to_owned())]
            )]
        );
        assert!(fake.printed.is_empty());
    }

    #[test]
    fn leaves_out_what_was_not_asked_for() {
        let mut fake = Fake::default();
        run(&request(false), &mut fake);
        let create = &fake.calls[0].1;
        assert_eq!(create["model"], DEFAULT_MODEL);
        assert_eq!(create["name"], "tether-run-1");
        assert!(!create.contains_key("os_version"));
    }

    #[test]
    fn exits_with_the_commands_status() {
        let mut fake = Fake {
            command_status: 7,
            ..Fake::default()
        };
        assert_eq!(run(&request(false), &mut fake), 7);
    }

    #[test]
    fn deletes_the_simulator_after_a_failing_command() {
        let mut fake = Fake {
            command_status: 65,
            ..Fake::default()
        };
        assert_eq!(run(&request(false), &mut fake), 65);
        assert_eq!(tools(&fake).last(), Some(&"delete_simulator"));
    }

    #[test]
    fn a_command_that_cannot_start_ends_the_run_like_a_shell_and_still_deletes() {
        let mut fake = Fake {
            command_missing: true,
            ..Fake::default()
        };
        assert_eq!(run(&request(false), &mut fake), 127);
        assert_eq!(tools(&fake).last(), Some(&"delete_simulator"));
        assert!(
            fake.said
                .iter()
                .any(|line| line.contains("could not run xcodebuild"))
        );
    }

    #[test]
    fn keep_makes_a_simulator_that_stays_and_prints_its_id() {
        let mut fake = Fake {
            command_status: 3,
            ..Fake::default()
        };
        assert_eq!(run(&request(true), &mut fake), 3);
        assert_eq!(tools(&fake), ["create_simulator", "boot_device"]);
        // Not temporary: nothing deletes it but the person.
        assert!(!fake.calls[0].1.contains_key("temporary"));
        assert_eq!(fake.printed, ["AAAA-1111"]);
    }

    #[test]
    fn a_simulator_that_will_not_boot_is_deleted_and_the_failure_is_tethers() {
        let mut fake = Fake {
            failing: Some(("boot_device", Failure::new(exit::FAILED, "Out of memory."))),
            ..Fake::default()
        };
        assert_eq!(run(&request(false), &mut fake), exit::FAILED);
        assert_eq!(
            tools(&fake),
            ["create_simulator", "boot_device", "delete_simulator"]
        );
        assert!(fake.ran.is_empty());
        assert!(fake.said.iter().any(|line| line.contains("Out of memory.")));
    }

    #[test]
    fn a_simulator_that_cannot_be_made_runs_nothing() {
        let mut fake = Fake {
            failing: Some((
                "create_simulator",
                Failure::new(exit::FAILED, "No device type is called \"Nokia\"."),
            )),
            ..Fake::default()
        };
        assert_eq!(run(&request(false), &mut fake), exit::FAILED);
        assert_eq!(tools(&fake), ["create_simulator"]);
        assert!(fake.ran.is_empty());
    }

    #[test]
    fn a_failed_delete_does_not_change_the_commands_status() {
        let mut fake = Fake {
            command_status: 0,
            failing: Some(("delete_simulator", Failure::new(exit::FAILED, "busy"))),
            ..Fake::default()
        };
        assert_eq!(run(&request(false), &mut fake), 0);
        assert!(
            fake.said
                .iter()
                .any(|line| line.contains("could not delete"))
        );
    }

    #[test]
    fn without_a_command_nothing_is_made() {
        let mut fake = Fake::default();
        assert_eq!(run(&Request::default(), &mut fake), exit::USAGE);
        assert!(fake.calls.is_empty());
    }

    #[test]
    fn reads_the_id_from_the_answer() {
        assert_eq!(
            simulator_id(
                "Created the simulator \"A, id B\" (iPhone 17 on iOS 26.3), id 8F2A-11. It is shut down; boot_device starts it."
            ),
            Some("8F2A-11")
        );
        assert_eq!(simulator_id("Created the simulator, id X-1."), Some("X-1"));
        assert_eq!(simulator_id("nothing here"), None);
    }

    #[test]
    fn control_c_from_the_terminal_is_not_passed_on_twice() {
        assert!(!should_forward(libc::SIGINT, true));
        assert!(should_forward(libc::SIGINT, false));
        assert!(should_forward(libc::SIGTERM, true));
        assert!(should_forward(libc::SIGTERM, false));
    }

    fn sh(script: &str) -> (String, Vec<String>) {
        (
            "/bin/sh".to_owned(),
            vec!["-c".to_owned(), script.to_owned()],
        )
    }

    /// A command that waits for `signal`, then exits with `code`. It gives up after about 30
    /// seconds with status 1, so that a signal that never comes fails the test instead of keeping
    /// it, and the shared build lock it may run under, waiting for ever. Tests started with SIGINT
    /// ignored, as a job started with `&` by a script is, pass that on to the command, and a shell
    /// cannot trap a signal it was started without.
    fn waits_for(signal: &str, code: i32) -> (String, Vec<String>) {
        sh(&format!(
            "trap 'exit {code}' {signal}; i=0; while [ $i -lt 600 ]; do sleep 0.05; i=$((i + 1)); done; exit 1"
        ))
    }

    #[test]
    fn a_real_command_gives_its_status_and_sees_the_environment() {
        let (program, arguments) = sh("test \"$TETHER_DEVICE\" = abc && exit 9; exit 1");
        let status = run_child(
            &program,
            &arguments,
            &[("TETHER_DEVICE".into(), "abc".into())],
            || None,
            false,
        );
        assert_eq!(status, Ok(9));
    }

    #[test]
    fn a_command_ended_by_a_signal_gives_128_plus_it() {
        let (program, arguments) = sh("kill -KILL $$");
        assert_eq!(
            run_child(&program, &arguments, &[], || None, false),
            Ok(128 + libc::SIGKILL)
        );
    }

    #[test]
    fn a_missing_command_is_an_error() {
        let message = run_child("/no/such/program", &[], &[], || None, false).unwrap_err();
        assert!(message.contains("No such file"), "{message}");
    }

    #[test]
    fn terminate_reaches_the_command() {
        // The command waits until it is told to stop, then says so with its status.
        let (program, arguments) = waits_for("TERM", 42);
        let sent = Cell::new(false);
        let status = run_child(
            &program,
            &arguments,
            &[],
            || {
                if sent.replace(true) {
                    None
                } else {
                    // Give the shell time to set its trap.
                    std::thread::sleep(Duration::from_millis(300));
                    Some(libc::SIGTERM)
                }
            },
            false,
        );
        assert_eq!(status, Ok(42), "1 means the command never got SIGTERM");
    }

    #[test]
    fn interrupt_reaches_a_command_that_did_not_get_it_from_the_terminal() {
        let (program, arguments) = waits_for("INT", 43);
        let sent = Cell::new(false);
        let status = run_child(
            &program,
            &arguments,
            &[],
            || {
                if sent.replace(true) {
                    None
                } else {
                    std::thread::sleep(Duration::from_millis(300));
                    Some(libc::SIGINT)
                }
            },
            false,
        );
        assert_eq!(
            status,
            Ok(43),
            "1 means the command never got SIGINT: were the tests started with SIGINT ignored?"
        );
    }
}
