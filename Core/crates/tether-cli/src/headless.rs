//! `tether headless`: Tether runs in this terminal with no window, Dock icon or menu bar item.
//!
//! The command checks what it can before anything starts (another Tether on the socket, the
//! `--allow` names, where the app is), then replaces itself with the app's own executable,
//! started with `--headless`. The app then owns the terminal: it prints one line per event on
//! stdout, reads the person's answers on stdin, and Control-C (SIGINT) quits it the way Quit
//! does. Exec rather than a child process keeps one process to stop and one pid in the state
//! file, and leaves nothing in between to forward signals or lines.
//!
//! A port option makes no sense here: Tether listens on a Unix socket, so `--socket <path>` is
//! what puts a second copy beside the first.

use std::path::{Path, PathBuf};

use tether_core::tools::catalog::{AllowList, Tool, parse_allow};
use tether_mcp::{HEADLESS_ARGUMENT, SOCKET_ENVIRONMENT_KEY};

use crate::app::{Machine, Outcome, already_running, app_bundle};
use crate::session::exit;

/// The app's arguments for what the command line asked. The app reads them in
/// `HeadlessOptions` (App/Sources/Composition/LaunchOptions.swift).
pub const JSON_ARGUMENT: &str = "--headless-json";
pub const VERBOSE_ARGUMENT: &str = "--headless-verbose";
pub const ALLOW_ARGUMENT: &str = "--headless-allow";
pub const NO_NOTIFICATIONS_ARGUMENT: &str = "--headless-no-notifications";

/// What `tether headless` was asked, besides the common options.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Request {
    /// `--allow`, as typed.
    pub allow: Option<String>,
    /// `--no-notifications`: answers come only from this terminal.
    pub notifications: bool,
}

/// The common options that matter here.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Output {
    pub json: bool,
    pub verbose: bool,
}

/// The process the command becomes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Launch {
    pub program: PathBuf,
    pub arguments: Vec<String>,
    /// Set in the app's environment.
    pub environment: Vec<(String, String)>,
    /// Said on stderr before the app starts (a named tool that still asks).
    pub notes: Vec<String>,
}

/// The app's executable inside the bundle around the `tether` command:
/// `Tether.app/Contents/MacOS/Tether`, or the one executable there that is not the helper.
pub fn app_executable(tether: &Path) -> Option<PathBuf> {
    let bundle = app_bundle(tether)?;
    let folder = bundle.join("Contents/MacOS");
    if let Some(stem) = bundle.file_stem() {
        let named = folder.join(stem);
        if named.is_file() {
            return Some(named);
        }
    }
    let mut others: Vec<PathBuf> = std::fs::read_dir(&folder)
        .ok()?
        .filter_map(|entry| entry.ok().map(|e| e.path()))
        .filter(|path| {
            path.is_file()
                && path
                    .file_name()
                    .is_some_and(|n| n != crate::app::HELPER_NAME)
        })
        .collect();
    others.sort();
    (others.len() == 1).then(|| others.remove(0))
}

/// Works out the launch, or the outcome that ends the command instead. Reads only the state
/// file: a running Tether is never contacted.
pub fn plan(request: &Request, output: Output, machine: &Machine) -> Result<Launch, Outcome> {
    if let Some(state) = (machine.state)() {
        return Err(failed(exit::ALREADY_RUNNING, already_running(state.pid)));
    }
    let allowed = match &request.allow {
        Some(text) => parse_allow(text).map_err(|message| failed(exit::USAGE, message))?,
        None => AllowList::default(),
    };
    let Some(program) = app_executable(&machine.executable) else {
        return Err(failed(
            exit::FAILED,
            "could not find Tether's app around this command; run the tether command inside Tether.app (Settings ▸ Agents ▸ Command-Line Tool installs it).",
        ));
    };
    let mut arguments = vec![HEADLESS_ARGUMENT.to_owned()];
    if output.json {
        arguments.push(JSON_ARGUMENT.to_owned());
    }
    if output.verbose {
        arguments.push(VERBOSE_ARGUMENT.to_owned());
    }
    if !request.notifications {
        arguments.push(NO_NOTIFICATIONS_ARGUMENT.to_owned());
    }
    if !allowed.tools.is_empty() {
        arguments.extend([ALLOW_ARGUMENT.to_owned(), allowed.names()]);
    }
    let mut notes: Vec<String> = allowed
        .still_ask
        .iter()
        .map(|tool| {
            let why = if *tool == Tool::UnpairDevice {
                "cannot be undone from this Mac"
            } else {
                "erases data"
            };
            format!(
                "{} {why}, so Tether still asks before it runs.",
                tool.name()
            )
        })
        .collect();
    // `all` leaves out what is asked every time unless the person stopped the question.
    if !allowed.left_out.is_empty() {
        let left_out: Vec<String> = allowed
            .left_out
            .iter()
            .map(|tool| {
                if tool.action_key(true) == tool.name() {
                    tool.name().to_owned()
                } else {
                    format!("{} with source", tool.name())
                }
            })
            .collect();
        notes.push(format!(
            "--allow all leaves out {}: asked every time unless you name the tool in --allow or choose Don't ask again.",
            left_out.join(" and ")
        ));
    }
    Ok(Launch {
        program,
        arguments,
        environment: vec![(
            SOCKET_ENVIRONMENT_KEY.to_owned(),
            machine.socket.to_string_lossy().into_owned(),
        )],
        notes,
    })
}

fn failed(code: i32, message: impl Into<String>) -> Outcome {
    Outcome {
        code,
        stdout: Vec::new(),
        stderr: vec![format!("tether: {}", message.into())],
    }
}

/// Becomes the app. Returns only when that failed.
pub fn run(request: &Request, output: Output, machine: &Machine) -> i32 {
    let launch = match plan(request, output, machine) {
        Ok(launch) => launch,
        Err(outcome) => return outcome.print(),
    };
    for note in &launch.notes {
        eprintln!("tether: {note}");
    }
    use std::os::unix::process::CommandExt;
    let error = std::process::Command::new(&launch.program)
        .args(&launch.arguments)
        .envs(launch.environment.iter().map(|(k, v)| (k, v)))
        .exec();
    eprintln!(
        "tether: could not start {}: {error}",
        launch.program.display()
    );
    exit::FAILED
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use tether_core::statefile::{ServerState, ServerSwitch};

    use super::*;
    use crate::app::Ran;

    static COUNTER: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

    /// A folder laid out like an installed Tether, removed when dropped.
    struct Bundle {
        root: PathBuf,
    }

    impl Bundle {
        fn new(app_name: &str) -> Self {
            let root = std::env::temp_dir().join(format!(
                "tether-cli-headless-test-{}-{}",
                std::process::id(),
                COUNTER.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
            ));
            let contents = root.join(format!("{app_name}.app/Contents"));
            std::fs::create_dir_all(contents.join("Helpers")).unwrap();
            std::fs::create_dir_all(contents.join("MacOS")).unwrap();
            std::fs::write(contents.join("Helpers/tether"), "").unwrap();
            std::fs::write(contents.join("MacOS/tether-mcp"), "").unwrap();
            Self { root }
        }

        fn cli(&self, app_name: &str) -> PathBuf {
            self.root
                .join(format!("{app_name}.app/Contents/Helpers/tether"))
        }

        fn macos(&self, app_name: &str) -> PathBuf {
            std::fs::canonicalize(self.root.join(format!("{app_name}.app/Contents/MacOS"))).unwrap()
        }
    }

    impl Drop for Bundle {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.root);
        }
    }

    /// A Mac whose state file says `state` and that runs nothing.
    fn machine(executable: &Path, state: Option<ServerState>) -> Machine {
        Machine {
            identity: tether_mcp::AppIdentity::release(),
            socket: PathBuf::from("/scratch/headless.sock"),
            executable: executable.to_path_buf(),
            state: Box::new(move || state.clone()),
            run: Box::new(|program, _| -> Result<Ran, String> {
                panic!("headless runs nothing before it starts, not {program}")
            }),
            post_quit: Box::new(|pid| panic!("headless never asks Tether (pid {pid}) to quit")),
            open_command: "/test/open".into(),
            home: PathBuf::from("/test/home"),
            wait: Duration::from_millis(10),
            poll: Duration::from_millis(1),
        }
    }

    fn with_app() -> (Bundle, PathBuf, PathBuf) {
        let bundle = Bundle::new("Tether");
        let app = bundle.macos("Tether").join("Tether");
        std::fs::write(&app, "").unwrap();
        let cli = bundle.cli("Tether");
        (bundle, cli, app)
    }

    #[test]
    fn refuses_with_its_own_exit_code_when_the_state_file_names_a_live_tether() {
        let (_bundle, cli, _) = with_app();
        let running = ServerState {
            pid: 4242,
            process_started: None,
            server: ServerSwitch::On,
        };
        let outcome = plan(
            &Request::default(),
            Output::default(),
            &machine(&cli, Some(running)),
        )
        .unwrap_err();
        assert_eq!(outcome.code, exit::ALREADY_RUNNING);
        assert_eq!(outcome.code, 6);
        assert_eq!(
            outcome.stderr,
            [
                "tether: Tether is already running (pid 4242); quit it with `tether app quit` first, or pass --socket to run another copy beside it."
            ]
        );
        assert!(outcome.stdout.is_empty());
    }

    #[test]
    fn the_refusal_reads_a_real_state_file_beside_the_socket_without_connecting() {
        // A state file written for this test process: alive, so headless refuses. No socket
        // exists at all, so nothing could have been contacted.
        let folder = std::env::temp_dir().join(format!(
            "tether-headless-state-{}-{}",
            std::process::id(),
            COUNTER.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
        ));
        let socket = folder.join("mcp.sock");
        tether_core::statefile::write_state(&socket, &ServerState::current(ServerSwitch::Off))
            .unwrap();
        let (_bundle, cli, _) = with_app();
        let mut m = machine(&cli, None);
        let state_socket = socket.clone();
        m.state = Box::new(move || {
            tether_core::statefile::read_state(&state_socket).filter(ServerState::process_is_alive)
        });
        m.socket = socket.clone();
        let outcome = plan(&Request::default(), Output::default(), &m).unwrap_err();
        assert_eq!(outcome.code, exit::ALREADY_RUNNING);
        assert!(outcome.stderr[0].contains(&format!("pid {}", std::process::id())));
        assert!(!socket.exists());
        std::fs::remove_dir_all(folder).unwrap();
    }

    #[test]
    fn becomes_the_app_with_the_options_and_the_socket() {
        let (_bundle, cli, app) = with_app();
        let launch = plan(
            &Request {
                allow: Some("open_url,install_app".into()),
                notifications: true,
            },
            Output {
                json: true,
                verbose: true,
            },
            &machine(&cli, None),
        )
        .unwrap();
        assert_eq!(launch.program, app);
        assert_eq!(
            launch.arguments,
            [
                "--headless",
                "--headless-json",
                "--headless-verbose",
                "--headless-allow",
                "open_url,install_app"
            ]
        );
        assert_eq!(
            launch.environment,
            [(
                "TETHER_MCP_SOCKET".to_owned(),
                "/scratch/headless.sock".to_owned()
            )]
        );
        assert!(launch.notes.is_empty());

        let plain = plan(
            &Request {
                allow: None,
                notifications: false,
            },
            Output::default(),
            &machine(&cli, None),
        )
        .unwrap();
        assert_eq!(
            plain.arguments,
            ["--headless", "--headless-no-notifications"]
        );
    }

    #[test]
    fn allow_is_checked_before_anything_starts_and_erasing_tools_still_ask() {
        let (_bundle, cli, _) = with_app();
        let bad = plan(
            &Request {
                allow: Some("open_url,teleport".into()),
                notifications: true,
            },
            Output::default(),
            &machine(&cli, None),
        )
        .unwrap_err();
        assert_eq!(bad.code, exit::USAGE);
        assert!(
            bad.stderr[0].contains("unknown tool \"teleport\""),
            "{bad:?}"
        );
        assert!(bad.stderr[0].contains("open_url"), "{bad:?}");

        let erasing = plan(
            &Request {
                allow: Some("delete_simulator,open_url".into()),
                notifications: true,
            },
            Output::default(),
            &machine(&cli, None),
        )
        .unwrap();
        assert_eq!(
            erasing.arguments,
            ["--headless", "--headless-allow", "open_url"]
        );
        assert_eq!(
            erasing.notes,
            ["delete_simulator erases data, so Tether still asks before it runs."]
        );

        // Unpairing is named the same way and still asks, with its own reason.
        let unpair = plan(
            &Request {
                allow: Some("unpair_device,open_url".into()),
                notifications: true,
            },
            Output::default(),
            &machine(&cli, None),
        )
        .unwrap();
        assert_eq!(
            unpair.arguments,
            ["--headless", "--headless-allow", "open_url"]
        );
        assert_eq!(
            unpair.notes,
            ["unpair_device cannot be undone from this Mac, so Tether still asks before it runs."]
        );

        let all = plan(
            &Request {
                allow: Some("all".into()),
                notifications: true,
            },
            Output::default(),
            &machine(&cli, None),
        )
        .unwrap();
        let names = all.arguments.last().unwrap();
        assert!(names.contains("install_app") && names.contains("open_url"));
        for erasing in [
            "uninstall_app",
            "reset_keychain",
            "delete_simulator",
            "unpair_device",
        ] {
            assert!(!names.split(',').any(|n| n == erasing), "{names}");
        }
        // `all` leaves out what is asked every time unless stopped, and says so.
        assert!(
            !names.split(',').any(|n| n == "evaluate_webview_js"),
            "{names}"
        );
        assert!(
            !names.split(',').any(|n| n == "write_app_file:source"),
            "{names}"
        );
        assert!(names.split(',').any(|n| n == "write_app_file"), "{names}");
        assert_eq!(
            all.notes,
            [
                "--allow all leaves out evaluate_webview_js and write_app_file with source: asked every time unless you name the tool in --allow or choose Don't ask again."
            ]
        );
    }

    #[test]
    fn naming_a_tool_asked_every_time_allows_it_for_the_run() {
        let (_bundle, cli, _) = with_app();
        let named = plan(
            &Request {
                allow: Some("evaluate_webview_js,write_app_file,uninstall_app".into()),
                notifications: true,
            },
            Output::default(),
            &machine(&cli, None),
        )
        .unwrap();
        // Named, so allowed for the run; `write_app_file` covers `source` too. The erasing tool
        // is still dropped, and nothing says `all` left anything out.
        assert_eq!(
            named.arguments,
            [
                "--headless",
                "--headless-allow",
                "evaluate_webview_js,write_app_file,write_app_file:source"
            ]
        );
        assert_eq!(
            named.notes,
            ["uninstall_app erases data, so Tether still asks before it runs."]
        );
    }

    #[test]
    fn finds_the_app_executable_by_bundle_name_or_as_the_only_other_one() {
        let (_bundle, cli, app) = with_app();
        assert_eq!(app_executable(&cli), Some(app));

        let other = Bundle::new("Tether Dev");
        let only = other.macos("Tether Dev").join("TetherDebug");
        std::fs::write(&only, "").unwrap();
        assert_eq!(app_executable(&other.cli("Tether Dev")), Some(only));

        let empty = Bundle::new("Empty");
        assert_eq!(app_executable(&empty.cli("Empty")), None);
        let outcome = plan(
            &Request::default(),
            Output::default(),
            &machine(&empty.cli("Empty"), None),
        )
        .unwrap_err();
        assert_eq!(outcome.code, exit::FAILED);
        assert_eq!(app_executable(Path::new("/usr/local/bin/tether")), None);
    }
}
