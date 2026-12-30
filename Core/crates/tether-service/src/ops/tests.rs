use std::cell::Cell;
use std::os::unix::fs::{MetadataExt, PermissionsExt};

use super::*;
use crate::environment::Environment;
use crate::manager::fake::Fake;
use crate::wsl::{Machine, Wsl};

const AWKWARD: &str = "/Users/some one/it's \"quoted\" 100% $HOME & <x> \\back;";

struct Bench {
    folder: tempfile::TempDir,
    program: PathBuf,
}

impl Bench {
    fn new() -> Self {
        let folder = tempfile::tempdir().unwrap();
        let program = folder.path().join("bin/tether");
        std::fs::create_dir_all(program.parent().unwrap()).unwrap();
        std::fs::write(&program, "#!/bin/sh\n").unwrap();
        std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o755)).unwrap();
        Self { folder, program }
    }

    fn home(&self) -> Home {
        Home {
            home: self.folder.path().join("home"),
            config_home: None,
            state_home: None,
        }
    }

    fn context<'a>(&self, platform: Platform, system: &'a Fake) -> Context<'a> {
        Context {
            platform,
            home: self.home(),
            identity: Identity::release(),
            system,
            user: "someone".into(),
            command: "tether service".into(),
        }
    }
}

fn hub_install<'a>(
    bench: &Bench,
    suffix: Option<&str>,
    ready: &'a mut dyn FnMut() -> Result<(), String>,
) -> Install<'a> {
    Install {
        service: Service::new(Kind::Hub, suffix.map(str::to_owned)),
        program: bench.program.clone(),
        arguments: vec![
            "hub".into(),
            "serve".into(),
            "--web-root".into(),
            AWKWARD.into(),
        ],
        environment: Environment {
            kept: vec![("PATH".into(), "/usr/bin:/bin".into())],
            left_out: vec!["TETHER_SOMETHING".into()],
            dropped_path_entries: 0,
        },
        what: "the hub on http://127.0.0.1:48640".into(),
        ready,
        force: false,
        notes: vec!["Create the first administrator.".into()],
        goal: None,
        started_by: None,
        occupied: Box::leak(Box::new(|| None)),
    }
}

fn steady(_: &Installed) -> Result<Sign<'static>, String> {
    Ok(Sign::steady())
}

fn run<T>(action: impl FnOnce(&mut Vec<u8>) -> Result<T, String>) -> (Result<T, String>, String) {
    let mut out = Vec::new();
    let result = action(&mut out);
    (result, String::from_utf8(out).unwrap())
}

const PLATFORMS: [Platform; 2] = [Platform::Launchd, Platform::Systemd];

#[test]
fn a_fresh_install_writes_a_private_unit_starts_it_and_waits_for_an_answer() {
    for platform in PLATFORMS {
        let bench = Bench::new();
        let fake = Fake::new();
        let context = bench.context(platform, &fake);
        let asked = Cell::new(0);
        let mut ready = || {
            asked.set(asked.get() + 1);
            if asked.get() < 3 {
                Err("no answer yet".into())
            } else {
                Ok(())
            }
        };
        let (result, text) =
            run(|out| install(&context, hub_install(&bench, None, &mut ready), out));
        result.unwrap();
        assert_eq!(asked.get(), 3);
        let path = context.unit_path(&Service::new(Kind::Hub, None));
        let metadata = std::fs::metadata(&path).unwrap();
        assert_eq!(metadata.mode() & 0o777, 0o600);
        let written = std::fs::read_to_string(&path).unwrap();
        assert_eq!(unit::ownership(&written), Ownership::Own);
        let installed = unit::parse(platform, &written).unwrap();
        assert_eq!(installed.program, bench.program);
        assert_eq!(installed.option("--web-root"), Some(AWKWARD));
        assert!(
            text.starts_with("Installed the hub on http://127.0.0.1:48640 as a service (pid "),
            "{text}"
        );
        assert!(text.contains("Left out of its environment: TETHER_SOMETHING."));
        assert!(text.contains("Still yours to do:"));
        assert!(text.contains("Create the first administrator."));
        match platform {
            Platform::Launchd => {
                let log = installed.option(LOG_FILE_OPTION).unwrap();
                assert!(log.ends_with("Library/Logs/Tether/hub.log"));
                assert!(text.contains("automatic login"));
                assert!(text.contains("FileVault"));
                assert!(
                    fake.calls()
                        .iter()
                        .any(|call| call.starts_with("launchctl bootstrap gui/501 "))
                );
                let logs = std::path::Path::new(log).parent().unwrap();
                assert_eq!(std::fs::metadata(logs).unwrap().mode() & 0o777, 0o700);
            }
            Platform::Systemd => {
                assert_eq!(installed.option(LOG_FILE_OPTION), None);
                assert!(text.contains("loginctl enable-linger someone"));
                assert!(text.contains("the journal"));
                let calls = fake.calls();
                assert!(calls.contains(&"systemctl --user enable tether-hub.service".to_owned()));
                assert!(calls.contains(&"systemctl --user start tether-hub.service".to_owned()));
            }
        }
    }
}

#[test]
fn installing_again_updates_its_own_unit_and_restarts_it() {
    for platform in PLATFORMS {
        let bench = Bench::new();
        let fake = Fake::new();
        let context = bench.context(platform, &fake);
        let mut ready = || Ok(());
        run(|out| install(&context, hub_install(&bench, None, &mut ready), out))
            .0
            .unwrap();
        let id = context.id(&Service::new(Kind::Hub, None));
        let first = fake.job(&id).unwrap().pid;
        let mut changed = hub_install(&bench, None, &mut ready);
        changed.arguments.push("--load-limit".into());
        changed.arguments.push("70".into());
        let (result, text) = run(|out| install(&context, changed, out));
        result.unwrap();
        assert!(text.contains("\nUpdated and restarted the hub"), "{text}");
        assert_ne!(fake.job(&id).unwrap().pid, first);
        let written =
            std::fs::read_to_string(context.unit_path(&Service::new(Kind::Hub, None))).unwrap();
        assert_eq!(
            unit::parse(platform, &written)
                .unwrap()
                .option("--load-limit"),
            Some("70")
        );
    }
}

#[test]
fn a_start_that_fails_leaves_nothing_installed() {
    for platform in PLATFORMS {
        let bench = Bench::new();
        let fake = Fake::new().with_starter(|_| None);
        let context = bench.context(platform, &fake);
        let mut ready = || Ok(());
        let (result, _) = run(|out| install(&context, hub_install(&bench, None, &mut ready), out));
        let error = result.unwrap_err();
        assert!(
            error.contains("did not start: it stopped at once (exit 1)"),
            "{error}"
        );
        assert!(error.ends_with("Nothing was installed."));
        let path = context.unit_path(&Service::new(Kind::Hub, None));
        assert!(!path.exists());
        assert_eq!(
            std::fs::read_dir(path.parent().unwrap()).unwrap().count(),
            0
        );
        assert!(
            fake.job(&context.id(&Service::new(Kind::Hub, None)))
                .is_none_or(|job| job.pid.is_none())
        );
    }
}

#[test]
fn a_program_that_never_answers_is_taken_out_after_twenty_seconds() {
    let bench = Bench::new();
    let fake = Fake::new();
    let context = bench.context(Platform::Launchd, &fake);
    let mut ready = || Err("No hub answers on 127.0.0.1:48640".to_owned());
    let (result, _) = run(|out| install(&context, hub_install(&bench, None, &mut ready), out));
    let error = result.unwrap_err();
    assert!(
        error.contains("within 20 seconds: No hub answers on 127.0.0.1:48640"),
        "{error}"
    );
    assert!(*fake.slept.lock().unwrap() >= READY_WITHIN);
    assert!(!context.unit_path(&Service::new(Kind::Hub, None)).exists());
    assert!(
        fake.job(&context.id(&Service::new(Kind::Hub, None)))
            .is_none()
    );
}

#[test]
fn refuses_foreign_and_edited_units_and_force_keeps_the_edited_one() {
    for platform in PLATFORMS {
        let bench = Bench::new();
        let fake = Fake::new();
        let context = bench.context(platform, &fake);
        let service = Service::new(Kind::Hub, None);
        let path = context.unit_path(&service);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, "someone else's unit\n").unwrap();
        let mut ready = || Ok(());
        let error = run(|out| install(&context, hub_install(&bench, None, &mut ready), out))
            .0
            .unwrap_err();
        assert!(error.contains("was not written by Tether"), "{error}");
        let error = run(|out| remove(&context, Some(service.clone()), Kind::Hub, true, false, out))
            .0
            .unwrap_err();
        assert!(error.contains("was not written by Tether"));
        assert_eq!(
            std::fs::read_to_string(&path).unwrap(),
            "someone else's unit\n"
        );
        assert!(
            fake.calls()
                .iter()
                .all(|call| !call.contains("bootstrap") && !call.contains("restart"))
        );

        std::fs::remove_file(&path).unwrap();
        run(|out| install(&context, hub_install(&bench, None, &mut ready), out))
            .0
            .unwrap();
        let edited = std::fs::read_to_string(&path)
            .unwrap()
            .replace("serve", "serve --x");
        std::fs::write(&path, &edited).unwrap();
        let error = run(|out| install(&context, hub_install(&bench, None, &mut ready), out))
            .0
            .unwrap_err();
        assert!(
            error.contains("was edited since Tether wrote it") && error.contains("--force"),
            "{error}"
        );
        let error = run(|out| {
            remove(
                &context,
                Some(service.clone()),
                Kind::Hub,
                false,
                false,
                out,
            )
        })
        .0
        .unwrap_err();
        assert!(error.contains("was edited since"));
        assert_eq!(std::fs::read_to_string(&path).unwrap(), edited);
        let mut forced = hub_install(&bench, None, &mut ready);
        forced.force = true;
        run(|out| install(&context, forced, out)).0.unwrap();
        assert_eq!(
            unit::ownership(&std::fs::read_to_string(&path).unwrap()),
            Ownership::Own
        );
        let kept = edited_copy(&path);
        assert_eq!(std::fs::read_to_string(&kept).unwrap(), edited);
        assert_eq!(std::fs::metadata(&kept).unwrap().mode() & 0o777, 0o600);
    }
}

#[test]
fn never_follows_a_linked_unit_or_unit_folder() {
    let bench = Bench::new();
    let fake = Fake::new();
    let context = bench.context(Platform::Launchd, &fake);
    let path = context.unit_path(&Service::new(Kind::Hub, None));
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    let target = bench.folder.path().join("target.plist");
    std::fs::write(&target, "keep").unwrap();
    std::os::unix::fs::symlink(&target, &path).unwrap();
    let mut ready = || Ok(());
    let error = run(|out| install(&context, hub_install(&bench, None, &mut ready), out))
        .0
        .unwrap_err();
    assert!(error.contains("is a link"), "{error}");
    assert_eq!(std::fs::read_to_string(&target).unwrap(), "keep");

    let bench = Bench::new();
    let context = bench.context(Platform::Launchd, &fake);
    let folder = context.home.unit_folder(Platform::Launchd);
    std::fs::create_dir_all(folder.parent().unwrap()).unwrap();
    let elsewhere = bench.folder.path().join("elsewhere");
    std::fs::create_dir(&elsewhere).unwrap();
    std::os::unix::fs::symlink(&elsewhere, &folder).unwrap();
    let error = run(|out| install(&context, hub_install(&bench, None, &mut ready), out))
        .0
        .unwrap_err();
    assert!(error.contains("is a link"), "{error}");
    assert_eq!(std::fs::read_dir(&elsewhere).unwrap().count(), 0);
}

#[test]
fn two_state_folders_install_two_hubs_side_by_side() {
    let bench = Bench::new();
    let fake = Fake::new();
    let context = bench.context(Platform::Launchd, &fake);
    let mut ready = || Ok(());
    run(|out| install(&context, hub_install(&bench, None, &mut ready), out))
        .0
        .unwrap();
    run(|out| {
        install(
            &context,
            hub_install(&bench, Some("1a2b3c4d"), &mut ready),
            out,
        )
    })
    .0
    .unwrap();
    assert_eq!(context.installed(Kind::Hub).len(), 2);
    assert!(
        context
            .find(Kind::Hub, None)
            .unwrap_err()
            .contains("Name one with --state-dir")
    );
    let second = context
        .find(Kind::Hub, Some(Some("1a2b3c4d".into())))
        .unwrap()
        .unwrap();
    let path = context.unit_path(&second);
    let installed =
        unit::parse(Platform::Launchd, &std::fs::read_to_string(path).unwrap()).unwrap();
    assert!(
        installed
            .option(LOG_FILE_OPTION)
            .unwrap()
            .ends_with("hub-1a2b3c4d.log")
    );
    let (ok, text) = run(|out| status(&context, &[Kind::Hub], false, out));
    assert!(ok.unwrap());
    assert!(
        text.contains("hub: running") && text.contains("hub (1a2b3c4d): running"),
        "{text}"
    );
}

#[test]
fn status_names_every_kind_and_fails_unless_every_installed_one_runs() {
    let bench = Bench::new();
    let fake = Fake::new();
    let context = bench.context(Platform::Launchd, &fake);
    let (ok, text) = run(|out| status(&context, &Kind::ALL, true, out));
    assert!(ok.unwrap());
    let value: Value = serde_json::from_str(text.trim()).unwrap();
    let states: Vec<&str> = value["services"]
        .as_array()
        .unwrap()
        .iter()
        .map(|s| s["state"].as_str().unwrap())
        .collect();
    assert_eq!(states, ["not_installed"; 3]);
    let mut ready = || Ok(());
    run(|out| install(&context, hub_install(&bench, None, &mut ready), out))
        .0
        .unwrap();
    let (ok, text) = run(|out| status(&context, &Kind::ALL, true, out));
    assert!(ok.unwrap());
    let value: Value = serde_json::from_str(text.trim()).unwrap();
    let hub = &value["services"][0];
    assert_eq!(hub["state"], "running");
    assert!(hub["pid"].as_u64().is_some());
    assert!(hub["since"].as_u64().is_some());
    let id = context.id(&Service::new(Kind::Hub, None));
    fake.crash(&id, 2);
    let (ok, text) = run(|out| status(&context, &[Kind::Hub], false, out));
    assert!(!ok.unwrap());
    assert!(
        text.contains("hub: stopped\n  It last ended with exit 2."),
        "{text}"
    );
}

#[test]
fn three_quick_crashes_show_with_the_last_exit_and_log_line() {
    let bench = Bench::new();
    let fake = Fake::new();
    let context = bench.context(Platform::Launchd, &fake);
    let mut ready = || Ok(());
    run(|out| install(&context, hub_install(&bench, None, &mut ready), out))
        .0
        .unwrap();
    let service = Service::new(Kind::Hub, None);
    let id = context.id(&service);
    let log = context
        .home
        .log_path(Platform::Launchd, &context.identity, &service)
        .unwrap();
    std::fs::write(
        &log,
        "2026-12-22T09:00:00Z The hub would listen on 192.0.2.4:48640\n",
    )
    .unwrap();
    {
        let mut jobs = fake.jobs.lock().unwrap();
        let job = jobs.get_mut(&id).unwrap();
        job.runs = 3;
        job.pid = None;
        job.last_exit = Some(1);
    }
    let entry = entry(&context, &service);
    assert!(entry.crashing);
    let text = entry_text(&context, &entry);
    assert!(
        text.contains("Crashing: started 3 times, last exit 1."),
        "{text}"
    );
    assert!(
        text.contains(
            "Last log line: 2026-12-22T09:00:00Z The hub would listen on 192.0.2.4:48640"
        )
    );
}

#[test]
fn a_moved_program_makes_the_service_broken() {
    let bench = Bench::new();
    let fake = Fake::new();
    let context = bench.context(Platform::Launchd, &fake);
    let mut ready = || Ok(());
    run(|out| install(&context, hub_install(&bench, None, &mut ready), out))
        .0
        .unwrap();
    std::fs::rename(&bench.program, bench.folder.path().join("moved")).unwrap();
    let (ok, text) = run(|out| status(&context, &[Kind::Hub], false, out));
    assert!(!ok.unwrap());
    assert!(
        text.contains("hub: broken: its program") && text.contains("is gone"),
        "{text}"
    );
    let error = run(|out| {
        start(
            &context,
            context.find(Kind::Hub, None).unwrap(),
            Kind::Hub,
            &steady,
            out,
        )
    })
    .0
    .unwrap_err();
    assert!(error.contains("is gone"));
}

#[test]
fn nobody_logged_in_is_not_loaded() {
    for platform in PLATFORMS {
        let bench = Bench::new();
        let fake = Fake::new();
        let context = bench.context(platform, &fake);
        let mut ready = || Ok(());
        run(|out| install(&context, hub_install(&bench, None, &mut ready), out))
            .0
            .unwrap();
        let away = Fake::new().without_session();
        let context = bench.context(platform, &away);
        let (ok, text) = run(|out| status(&context, &[Kind::Hub], true, out));
        assert!(!ok.unwrap());
        assert!(text.contains("\"state\":\"not_loaded\""), "{text}");
    }
}

#[test]
fn stop_waits_for_a_long_cleanup_and_says_so() {
    for platform in PLATFORMS {
        let bench = Bench::new();
        let fake = Fake::new();
        let context = bench.context(platform, &fake);
        let mut ready = || Ok(());
        let mut workers = hub_install(&bench, None, &mut ready);
        workers.service = Service::new(Kind::Workers, None);
        run(|out| install(&context, workers, out)).0.unwrap();
        // 25 seconds of cleanup at four polls a second.
        *fake.stop_sleeps.lock().unwrap() = 100;
        let service = context.find(Kind::Workers, None).unwrap();
        let (result, text) = run(|out| stop(&context, service, Kind::Workers, out));
        result.unwrap();
        assert!(
            text.contains("it may take up to 30 minutes to finish its cleanup"),
            "{text}"
        );
        assert!(
            text.contains(
                "Still stopping: 10 seconds so far.\nStill stopping: 20 seconds so far.\n"
            ),
            "{text}"
        );
        assert!(text.ends_with("Stopped. It starts again with tether service start workers or at your next login.\n") || text.ends_with("or at your next login or boot.\n"), "{text}");
        assert!(
            fake.job(&context.id(&Service::new(Kind::Workers, None)))
                .is_none_or(|job| job.pid.is_none())
        );
        *fake.stop_sleeps.lock().unwrap() = 0;
        let (result, text) = run(|out| {
            start(
                &context,
                context.find(Kind::Workers, None).unwrap(),
                Kind::Workers,
                &steady,
                out,
            )
        });
        result.unwrap();
        assert!(
            text.starts_with("Started this machine's workers (pid "),
            "{text}"
        );
        let (result, text) = run(|out| {
            restart(
                &context,
                context.find(Kind::Workers, None).unwrap(),
                Kind::Workers,
                &steady,
                out,
            )
        });
        result.unwrap();
        assert!(text.contains("Stopping this machine's workers"));
        assert!(text.contains("Started this machine's workers"));
    }
}

#[test]
fn remove_twice_lists_what_stays_and_never_deletes_state() {
    for platform in PLATFORMS {
        let bench = Bench::new();
        let fake = Fake::new();
        let context = bench.context(platform, &fake);
        let state = bench.folder.path().join("hub state");
        std::fs::create_dir(&state).unwrap();
        let mut ready = || Ok(());
        let mut hub = hub_install(&bench, None, &mut ready);
        hub.arguments
            .extend(["--state-dir".into(), state.to_string_lossy().into_owned()]);
        run(|out| install(&context, hub, out)).0.unwrap();
        let service = Service::new(Kind::Hub, None);
        let log = context.home.log_path(platform, &context.identity, &service);
        if let Some(log) = &log {
            std::fs::write(log, "a line\n").unwrap();
        }
        let (result, text) = run(|out| {
            remove(
                &context,
                context.find(Kind::Hub, None).unwrap(),
                Kind::Hub,
                false,
                false,
                out,
            )
        });
        result.unwrap();
        assert!(text.contains("Removed hub service:"), "{text}");
        assert!(text.contains(&format!("Its state: {}", state.display())));
        if let Some(log) = &log {
            assert!(text.contains(&format!(
                "Its log (remove it with --log): {}",
                log.display()
            )));
            assert!(log.exists());
        }
        assert!(state.exists());
        assert!(!context.unit_path(&service).exists());
        let (result, text) = run(|out| {
            remove(
                &context,
                context.find(Kind::Hub, None).unwrap(),
                Kind::Hub,
                false,
                false,
                out,
            )
        });
        result.unwrap();
        assert_eq!(text, "No hub service is installed; nothing to remove.\n");
    }
}

#[test]
fn remove_with_log_takes_the_log_and_its_older_file() {
    let bench = Bench::new();
    let fake = Fake::new();
    let context = bench.context(Platform::Launchd, &fake);
    let mut ready = || Ok(());
    run(|out| install(&context, hub_install(&bench, None, &mut ready), out))
        .0
        .unwrap();
    let service = Service::new(Kind::Hub, None);
    let log = context
        .home
        .log_path(Platform::Launchd, &context.identity, &service)
        .unwrap();
    std::fs::write(&log, "x\n").unwrap();
    std::fs::write(log::older(&log), "y\n").unwrap();
    let (result, text) = run(|out| remove(&context, Some(service), Kind::Hub, false, true, out));
    result.unwrap();
    assert!(text.contains("Removed its log"));
    assert!(!log.exists() && !log::older(&log).exists());
}

#[test]
fn logs_print_the_last_lines_of_the_log() {
    let bench = Bench::new();
    let fake = Fake::new();
    let context = bench.context(Platform::Launchd, &fake);
    let mut ready = || Ok(());
    run(|out| install(&context, hub_install(&bench, None, &mut ready), out))
        .0
        .unwrap();
    let service = Service::new(Kind::Hub, None);
    let log = context
        .home
        .log_path(Platform::Launchd, &context.identity, &service)
        .unwrap();
    std::fs::write(&log, "one\ntwo\nthree\n").unwrap();
    let (result, text) = run(|out| {
        logs(
            &context,
            Some(service.clone()),
            Kind::Hub,
            2,
            false,
            &|| false,
            out,
        )
    });
    result.unwrap();
    assert_eq!(text, "two\nthree\n");
    let systemd = bench.context(Platform::Systemd, &fake);
    fake.journal.lock().unwrap().push("journal line".into());
    run(|out| install(&systemd, hub_install(&bench, None, &mut ready), out))
        .0
        .unwrap();
    let (result, text) =
        run(|out| logs(&systemd, Some(service), Kind::Hub, 5, false, &|| false, out));
    result.unwrap();
    assert_eq!(text, "journal line");
    assert!(
        fake.calls()
            .iter()
            .any(|call| call.starts_with("journalctl --user --unit tether-hub.service --lines 5"))
    );
}

#[test]
fn commands_for_a_kind_that_is_not_installed_say_how_to_install_it() {
    let bench = Bench::new();
    let fake = Fake::new();
    let context = bench.context(Platform::Launchd, &fake);
    for result in [
        run(|out| start(&context, None, Kind::Mac, &steady, out)).0,
        run(|out| stop(&context, None, Kind::Mac, out)).0,
        run(|out| logs(&context, None, Kind::Mac, 10, false, &|| false, out)).0,
    ] {
        assert_eq!(
            result.unwrap_err(),
            "No mac service is installed. Install one with tether service install mac."
        );
    }
}

#[test]
fn planned_units_carry_the_log_option_only_on_macos() {
    let bench = Bench::new();
    let fake = Fake::new();
    let mut ready = || Ok(());
    let (path, text) = planned(
        &bench.context(Platform::Launchd, &fake),
        &hub_install(&bench, None, &mut ready),
    )
    .unwrap();
    assert!(path.ends_with("Library/LaunchAgents/dev.tether.Tether.service.hub.plist"));
    assert!(text.contains("<string>--log-file</string>"));
    let (path, text) = planned(
        &bench.context(Platform::Systemd, &fake),
        &hub_install(&bench, None, &mut ready),
    )
    .unwrap();
    assert!(path.ends_with(".config/systemd/user/tether-hub.service"));
    assert!(!text.contains("--log-file"));
    assert!(!bench.home().home.join("Library").exists());
}

#[test]
fn an_update_waits_for_a_long_cleanup_before_it_loads_the_new_unit() {
    for platform in PLATFORMS {
        let bench = Bench::new();
        let fake = Fake::new();
        let context = bench.context(platform, &fake);
        let mut ready = || Ok(());
        let mut workers = hub_install(&bench, None, &mut ready);
        workers.service = Service::new(Kind::Workers, None);
        run(|out| install(&context, workers, out)).0.unwrap();
        let id = context.id(&Service::new(Kind::Workers, None));
        let first = fake.job(&id).unwrap().pid.unwrap();
        // 25 seconds of cleanup at four polls a second.
        *fake.stop_sleeps.lock().unwrap() = 100;
        let mut workers = hub_install(&bench, None, &mut ready);
        workers.service = Service::new(Kind::Workers, None);
        workers.arguments.push("--again".into());
        let (result, text) = run(|out| install(&context, workers, out));
        result.unwrap();
        assert!(
            text.starts_with(&format!(
                "Stopping this machine's workers (pid {first}); it may take up to 30 minutes"
            )),
            "{text}"
        );
        assert!(
            text.contains(
                "Still stopping: 10 seconds so far.\nStill stopping: 20 seconds so far.\n"
            ),
            "{text}"
        );
        assert!(text.contains("Updated and restarted"), "{text}");
        let now = fake.job(&id).unwrap().pid.unwrap();
        assert_ne!(now, first);
        assert!(!fake.alive(first));
        if platform == Platform::Launchd {
            // launchd said 36 while the old process cleaned up; nothing bootstrapped before it was gone.
            let calls = fake.calls();
            let bootout = calls
                .iter()
                .rposition(|call| call.starts_with("launchctl bootout"))
                .unwrap();
            let bootstrap = calls
                .iter()
                .rposition(|call| call.starts_with("launchctl bootstrap"))
                .unwrap();
            assert!(bootout < bootstrap);
        }
    }
}

#[test]
fn a_failed_update_with_a_slow_stop_puts_the_old_unit_back_once_both_are_gone() {
    for platform in PLATFORMS {
        let bench = Bench::new();
        let fake = Fake::new();
        let context = bench.context(platform, &fake);
        let mut ready = || Ok(());
        let mut workers = hub_install(&bench, None, &mut ready);
        workers.service = Service::new(Kind::Workers, None);
        run(|out| install(&context, workers, out)).0.unwrap();
        let path = context.unit_path(&Service::new(Kind::Workers, None));
        let before = std::fs::read_to_string(&path).unwrap();
        *fake.stop_sleeps.lock().unwrap() = 100;
        // The new one runs but never answers, and its own stop is slow as well.
        let mut never = || Err("no answer".to_owned());
        let mut workers = hub_install(&bench, None, &mut never);
        workers.service = Service::new(Kind::Workers, None);
        workers.arguments.push("--broken".into());
        let (result, text) = run(|out| install(&context, workers, out));
        let error = result.unwrap_err();
        assert!(
            error.ends_with("The service as it was before is in place and started again."),
            "{error}"
        );
        assert_eq!(
            text.matches("Stopping this machine's workers").count(),
            2,
            "{text}"
        );
        assert_eq!(std::fs::read_to_string(&path).unwrap(), before);
        let id = context.id(&Service::new(Kind::Workers, None));
        assert!(fake.job(&id).unwrap().pid.is_some());
    }
}

#[test]
fn with_nobody_logged_in_install_writes_nothing() {
    for platform in PLATFORMS {
        let bench = Bench::new();
        let fake = Fake::new().without_session();
        let context = bench.context(platform, &fake);
        let mut ready = || Ok(());
        let error = run(|out| install(&context, hub_install(&bench, None, &mut ready), out))
            .0
            .unwrap_err();
        assert!(error.ends_with("Nothing was written."), "{error}");
        assert!(!bench.home().home.exists());
    }
}

#[test]
fn without_systemd_install_says_so_and_how_a_distribution_in_windows_gets_it() {
    let bench = Bench::new();
    for (wsl, repair) in [
        (None, "service manager this machine has"),
        (Some(Wsl::One), "wsl --set-version"),
        (Some(Wsl::Two), "systemd=true to /etc/wsl.conf"),
    ] {
        let mut fake = Fake::new().without_session();
        fake.machine = Machine {
            wsl,
            systemd: false,
        };
        let context = bench.context(Platform::Systemd, &fake);
        let mut ready = || Ok(());
        let error = run(|out| install(&context, hub_install(&bench, None, &mut ready), out))
            .0
            .unwrap_err();
        assert!(error.contains(repair), "{error}");
        assert!(error.ends_with("Nothing was written."), "{error}");
        assert!(!error.contains("enable-linger"), "{error}");
    }
}

#[test]
fn install_says_what_keeps_a_distribution_in_windows_running() {
    let bench = Bench::new();
    let mut fake = Fake::new();
    fake.machine.wsl = Some(Wsl::Two);
    let context = bench.context(Platform::Systemd, &fake);
    let mut ready = || Ok(());
    let (result, text) = run(|out| install(&context, hub_install(&bench, None, &mut ready), out));
    result.unwrap();
    assert!(text.contains("A scheduled task in Windows"), "{text}");
}

#[test]
fn a_failed_start_shows_only_what_this_start_wrote() {
    let bench = Bench::new();
    let service = Service::new(Kind::Hub, None);
    let log = bench
        .home()
        .log_path(Platform::Launchd, &Identity::release(), &service)
        .unwrap();
    std::fs::create_dir_all(log.parent().unwrap()).unwrap();
    std::fs::write(&log, "2026-12-01T09:00:00Z last week's complaint\n").unwrap();
    let fake = Fake::new().with_starter(|_| None);
    let context = bench.context(Platform::Launchd, &fake);
    let mut ready = || Ok(());
    let error = run(|out| install(&context, hub_install(&bench, None, &mut ready), out))
        .0
        .unwrap_err();
    assert!(!error.contains("last week"), "{error}");
    assert!(!error.contains("Its last lines"), "{error}");
    let written = log.clone();
    let fake = Fake::new().with_starter(move |_| {
        let line = format!(
            "{} Could not bind 192.0.2.4:48640\n",
            log::timestamp(SystemTime::now())
        );
        let mut text = std::fs::read_to_string(&written).unwrap();
        text.push_str(&line);
        std::fs::write(&written, text).unwrap();
        None
    });
    let context = bench.context(Platform::Launchd, &fake);
    let error = run(|out| install(&context, hub_install(&bench, None, &mut ready), out))
        .0
        .unwrap_err();
    assert!(
        error.contains("Its last lines:\n  ") && error.contains("Could not bind 192.0.2.4:48640"),
        "{error}"
    );
    assert!(!error.contains("last week"), "{error}");
}

#[test]
fn the_journal_is_asked_for_this_start_only() {
    let bench = Bench::new();
    let fake = Fake::new().with_starter(|_| None);
    let context = bench.context(Platform::Systemd, &fake);
    let mut ready = || Ok(());
    run(|out| install(&context, hub_install(&bench, None, &mut ready), out))
        .0
        .unwrap_err();
    assert!(
        fake.calls()
            .iter()
            .any(|call| call.starts_with("journalctl --user --unit tether-hub.service --since @"))
    );
}

/// A hub with `--join` stops this Mac's daemon too, which may take up to two minutes, and then
/// itself: `stop` waits for both, and does not give up after the hub's minute.
#[test]
fn stopping_a_joined_hub_waits_for_its_mac_and_itself() {
    for platform in PLATFORMS {
        let bench = Bench::new();
        let fake = Fake::new();
        let context = bench.context(platform, &fake);
        let mut ready = || Ok(());
        let mut joined = hub_install(&bench, None, &mut ready);
        joined.arguments.push("--join".into());
        run(|out| install(&context, joined, out)).0.unwrap();
        // 100 seconds of cleanup at four polls a second: past the hub's 60 + 15 seconds.
        *fake.stop_sleeps.lock().unwrap() = 400;
        let service = context.find(Kind::Hub, None).unwrap();
        let (result, text) = run(|out| stop(&context, service, Kind::Hub, out));
        result.unwrap();
        assert!(text.contains("it may take up to 3 minutes"), "{text}");
        assert!(
            text.contains("Still stopping: 90 seconds so far."),
            "{text}"
        );
        assert!(text.contains("Stopped."), "{text}");
    }
}

fn joined_goal() -> Goal {
    Goal {
        reached: "joined to https://fleet.example.com".into(),
        pending: "not joined to https://fleet.example.com yet".into(),
        reached_by: "Joined the fleet hub at",
        refused_by: &["refused this Mac:", "Cannot join the fleet hub"],
        lost_by: "Lost the fleet hub at",
        within: Duration::from_secs(10),
    }
}

/// Installs a Mac service whose program prints `line` when it starts: into its log on macOS (a
/// time in front, as `--log-file` writes it), into the journal on Linux.
fn install_mac_saying(
    bench: &Bench,
    platform: Platform,
    line: &str,
) -> (Fake, Result<(), String>, String) {
    install_mac_printing(bench, platform, &[line], None, &mut || Ok(()))
}

/// Installs a Mac service whose program prints `lines` when it starts, with the sign of life
/// `started_by` and `ready`.
fn install_mac_printing(
    bench: &Bench,
    platform: Platform,
    lines: &[&str],
    started_by: Option<&'static str>,
    ready: &mut dyn FnMut() -> Result<(), String>,
) -> (Fake, Result<(), String>, String) {
    let log = bench.home().log_path(
        platform,
        &Identity::release(),
        &Service::new(Kind::Mac, None),
    );
    let said: Vec<String> = lines.iter().map(|line| (*line).to_owned()).collect();
    let fake = Fake::new().with_starter(move |_| {
        if let Some(log) = &log {
            let mut file = std::fs::OpenOptions::new()
                .create(true)
                .append(true)
                .open(log)
                .unwrap();
            use std::io::Write as _;
            let now = log::timestamp(SystemTime::now());
            // The first process of a fresh stand-in.
            writeln!(file, "{now} {}tether 0.7.0 pid 4001", log::STARTED).unwrap();
            for line in &said {
                writeln!(file, "{now} {line}").unwrap();
            }
        }
        Some(0)
    });
    if platform == Platform::Systemd {
        let mut journal = fake.journal.lock().unwrap();
        journal.extend(lines.iter().map(|line| (*line).to_owned()));
    }
    let (result, text) = {
        let context = bench.context(platform, &fake);
        let mut mac = hub_install(bench, None, ready);
        mac.service = Service::new(Kind::Mac, None);
        mac.what = "this Mac".into();
        mac.goal = Some(joined_goal());
        mac.started_by = started_by;
        run(|out| install(&context, mac, out))
    };
    (fake, result, text)
}

/// Whether a Mac is joined now is what it said last: a lost hub counts until it is back.
#[test]
fn a_mac_that_lost_the_hub_is_not_joined_until_it_is_back() {
    const JOINED: &str = "Joined the fleet hub at https://fleet.example.com as Test Mac.";
    const LOST: &str = "Lost the fleet hub at https://fleet.example.com: timed out. Trying again.";
    const BACK: &str = "Joined the fleet hub at https://fleet.example.com again, as Test Mac.";
    for platform in PLATFORMS {
        for (lines, joined) in [
            (&[JOINED] as &[&str], true),
            (&[JOINED, LOST], false),
            (&[JOINED, LOST, BACK], true),
        ] {
            let bench = Bench::new();
            let (fake, result, text) =
                install_mac_printing(&bench, platform, lines, None, &mut || Ok(()));
            result.unwrap_or_else(|error| panic!("{error}\n{text}"));
            let context = bench.context(platform, &fake);
            let mac = Service::new(Kind::Mac, None);
            assert_eq!(
                has_reached(&context, &mac, &joined_goal()),
                joined,
                "{platform:?} {lines:?}"
            );
        }
    }
}

/// A Mac for agents only opens no socket: it comes up by the line the daemon prints, and
/// `ready` (which could never succeed) is not asked.
#[test]
fn a_mac_for_agents_only_comes_up_by_what_it_prints() {
    const STARTED: &str = "Fleet automation only. Pairing and local MCP are disabled.";
    for platform in PLATFORMS {
        let bench = Bench::new();
        let mut asked = 0;
        let mut no_socket = || {
            asked += 1;
            Err("its socket does not answer yet".to_owned())
        };
        let (_, result, text) = install_mac_printing(
            &bench,
            platform,
            &[
                "Fleet automation only. Pairing and local MCP are disabled. Device data is retained.",
                "Joined the fleet hub at https://fleet.example.com as Agent Mac.",
            ],
            Some(STARTED),
            &mut no_socket,
        );
        result.unwrap();
        assert!(
            text.contains("Link:  joined to https://fleet.example.com"),
            "{text}"
        );
        assert_eq!(asked, 0);

        // Without the line it never counts as started.
        let bench = Bench::new();
        let (_, result, _) = install_mac_printing(
            &bench,
            platform,
            &["Joining the fleet hub at https://fleet.example.com…"],
            Some(STARTED),
            &mut || Ok(()),
        );
        let message = result.unwrap_err();
        assert!(
            message.contains("it has not said that it started"),
            "{message}"
        );
        assert!(message.contains("Nothing was installed."), "{message}");
    }
}

/// Something that already answers where the service will (a hub started in a terminal) is
/// not the new service: a first install writes nothing, an update loads the previous unit again.
#[test]
fn something_already_answering_is_not_the_new_service() {
    for platform in PLATFORMS {
        let bench = Bench::new();
        let fake = Fake::new();
        let context = bench.context(platform, &fake);
        let id = context.id(&Service::new(Kind::Hub, None));
        let path = context.unit_path(&Service::new(Kind::Hub, None));
        let taken = || {
            Some(
                "a hub answers on 127.0.0.1:48640 already. Stop it, or choose another --listen."
                    .to_owned(),
            )
        };
        let mut ready = || Ok(());
        let mut first = hub_install(&bench, None, &mut ready);
        let mut occupied = taken;
        first.occupied = &mut occupied;
        let message = run(|out| install(&context, first, out)).0.unwrap_err();
        assert!(
            message.contains("cannot start: a hub answers on 127.0.0.1:48640 already"),
            "{message}"
        );
        assert!(message.ends_with("Nothing was installed."), "{message}");
        assert!(!path.exists());
        assert!(fake.job(&id).is_none_or(|job| job.pid.is_none()));

        let mut ready = || Ok(());
        run(|out| install(&context, hub_install(&bench, None, &mut ready), out))
            .0
            .unwrap();
        let before = std::fs::read_to_string(&path).unwrap();
        let mut ready = || Ok(());
        let mut update = hub_install(&bench, None, &mut ready);
        update.arguments.push("--listen".into());
        update.arguments.push("127.0.0.1:48641".into());
        let mut occupied = taken;
        update.occupied = &mut occupied;
        let message = run(|out| install(&context, update, out)).0.unwrap_err();
        assert!(
            message.ends_with("The service as it was before is in place and started again."),
            "{message}"
        );
        assert_eq!(std::fs::read_to_string(&path).unwrap(), before);
        assert!(fake.job(&id).unwrap().pid.is_some());
    }
}

/// The process that answered must still run when `install` reports: one that ends while it
/// waits for its hub, or right after it answered, did not start.
#[test]
fn a_service_that_ends_after_it_answered_did_not_start() {
    for platform in PLATFORMS {
        for goal in [Some(joined_goal()), None] {
            let bench = Bench::new();
            let fake = Fake::new();
            let context = bench.context(platform, &fake);
            let id = context.id(&Service::new(Kind::Mac, None));
            let mut answers_then_ends = || {
                fake.crash(&id, 0);
                Ok(())
            };
            let mut mac = hub_install(&bench, None, &mut answers_then_ends);
            mac.service = Service::new(Kind::Mac, None);
            mac.what = "this Mac".into();
            let expected = if goal.is_some() {
                "it ended while it waited for its hub"
            } else {
                "it ended right after it started"
            };
            mac.goal = goal;
            let message = run(|out| install(&context, mac, out)).0.unwrap_err();
            assert!(message.contains(expected), "{message}");
            assert!(message.contains("Nothing was installed."), "{message}");
        }
    }
}

/// `start` waits for the same sign of life as `install`: a program that ends at once is not
/// reported as started, and the command fails.
#[test]
fn start_does_not_report_a_program_that_ends_at_once() {
    for platform in PLATFORMS {
        let bench = Bench::new();
        let fake = Fake::new();
        let context = bench.context(platform, &fake);
        let mut ready = || Ok(());
        run(|out| install(&context, hub_install(&bench, None, &mut ready), out))
            .0
            .unwrap();
        run(|out| {
            stop(
                &context,
                Some(Service::new(Kind::Hub, None)),
                Kind::Hub,
                out,
            )
        })
        .0
        .unwrap();
        let id = context.id(&Service::new(Kind::Hub, None));
        let fake = &fake;
        let ends = |installed: &Installed| {
            assert!(installed.arguments.iter().any(|word| word == "--web-root"));
            let id = id.clone();
            Ok::<_, String>(Sign {
                ready: Box::new(move || {
                    fake.crash(&id, 0);
                    Ok(())
                }),
                started_by: None,
                goal: None,
                occupied: Box::new(|| None),
            })
        };
        let (result, text) = run(|out| {
            start(
                &context,
                Some(Service::new(Kind::Hub, None)),
                Kind::Hub,
                &ends,
                out,
            )
        });
        let message = result.unwrap_err();
        assert!(!text.contains("Started"), "{text}");
        assert!(
            message.contains("did not start: it ended right after it started"),
            "{message}"
        );
        assert!(
            message.ends_with("See tether service logs hub."),
            "{message}"
        );
    }
}

/// A Mac's socket answers before the hub has taken it: only a Mac the hub took is reported as
/// joined. One that cannot reach the hub yet stays installed and says so; one the hub refused
/// is not installed at all, and the hub's sentence is shown.
#[test]
fn a_mac_is_reported_joined_only_when_the_hub_took_it() {
    for platform in PLATFORMS {
        let bench = Bench::new();
        let (_, result, text) = install_mac_saying(
            &bench,
            platform,
            "Joined the fleet hub at https://fleet.example.com as Studio Mac.",
        );
        result.unwrap();
        assert!(
            text.contains("\n  Link:  joined to https://fleet.example.com\n"),
            "{text}"
        );

        let bench = Bench::new();
        let (fake, result, text) = install_mac_saying(
            &bench,
            platform,
            "Cannot reach the fleet hub at https://fleet.example.com: connection refused Trying again.",
        );
        result.unwrap();
        assert!(!text.contains("Link:  joined"), "{text}");
        assert!(
            text.contains("Link:  not joined to https://fleet.example.com yet; its last line: “Cannot reach the fleet hub"),
            "{text}"
        );
        assert!(text.contains("tether service logs mac --follow"), "{text}");
        // It waited for the hub, not just for the socket.
        assert!(*fake.slept.lock().unwrap() >= Duration::from_secs(10));

        let bench = Bench::new();
        let (_, result, text) = install_mac_saying(
            &bench,
            platform,
            "The fleet hub at https://fleet.example.com refused this Mac: this token is not valid.",
        );
        let message = result.unwrap_err();
        assert!(!text.contains("Link:  joined"), "{text}");
        assert!(
            message.contains("refused this Mac: this token is not valid."),
            "{message}"
        );
        assert!(message.contains("Nothing was installed."), "{message}");
        let context_fake = Fake::new();
        let context = bench.context(platform, &context_fake);
        assert!(context.installed(Kind::Mac).is_empty());
    }
}

fn installed_hub(context: &Context, bench: &Bench) -> (Service, String) {
    let mut ready = || Ok(());
    run(|out| install(context, hub_install(bench, None, &mut ready), out))
        .0
        .unwrap();
    let service = Service::new(Kind::Hub, None);
    let id = context.id(&service);
    (service, id)
}

/// `start` and `restart` ask, as `install` does, whether something else answers where the
/// service will: its answer would pass for the service's.
#[test]
fn start_and_restart_do_not_take_another_programs_answer() {
    for platform in PLATFORMS {
        let bench = Bench::new();
        let fake = Fake::new();
        let context = bench.context(platform, &fake);
        let (_, id) = installed_hub(&context, &bench);
        let taken = |_: &Installed| {
            Ok::<_, String>(Sign {
                ready: Box::new(|| Ok(())),
                started_by: None,
                goal: None,
                occupied: Box::new(|| Some("a hub answers there already.".into())),
            })
        };
        let service = || Some(Service::new(Kind::Hub, None));
        let (result, _) = run(|out| restart(&context, service(), Kind::Hub, &taken, out));
        let message = result.unwrap_err();
        assert!(
            message.contains("cannot start: a hub answers there already."),
            "{message}"
        );
        assert!(message.ends_with("It stays stopped."), "{message}");
        let (result, text) = run(|out| start(&context, service(), Kind::Hub, &taken, out));
        assert!(result.is_err() && !text.contains("Started"), "{text}");
        assert!(fake.job(&id).is_none_or(|job| job.pid.is_none()));
    }
}

/// A service whose options no longer check (a token file open to others, say) keeps running
/// when someone restarts it.
#[test]
fn a_restart_that_could_not_start_stops_nothing() {
    for platform in PLATFORMS {
        let bench = Bench::new();
        let fake = Fake::new();
        let context = bench.context(platform, &fake);
        let (service, id) = installed_hub(&context, &bench);
        let pid = fake.job(&id).unwrap().pid;
        let refuses = |_: &Installed| -> Result<Sign<'static>, String> {
            Err("The token file is open to others.".into())
        };
        let message = run(|out| restart(&context, Some(service.clone()), Kind::Hub, &refuses, out))
            .0
            .unwrap_err();
        assert!(message.contains("left as it is"), "{message}");
        assert_eq!(fake.job(&id).unwrap().pid, pid);

        std::fs::remove_file(&bench.program).unwrap();
        let message = run(|out| restart(&context, Some(service), Kind::Hub, &steady, out))
            .0
            .unwrap_err();
        assert!(message.contains("is gone"), "{message}");
        assert_eq!(fake.job(&id).unwrap().pid, pid);
    }
}

/// An update that does not come up puts back a service the person had stopped, and leaves it
/// stopped.
#[test]
fn a_failed_update_does_not_start_a_stopped_service() {
    for platform in PLATFORMS {
        for occupied_already in [false, true] {
            let bench = Bench::new();
            let fake = Fake::new();
            let context = bench.context(platform, &fake);
            let (service, id) = installed_hub(&context, &bench);
            let path = context.unit_path(&service);
            let before = std::fs::read_to_string(&path).unwrap();
            run(|out| stop(&context, Some(service), Kind::Hub, out))
                .0
                .unwrap();
            let mut never = || Err("no answer".to_owned());
            let mut update = hub_install(&bench, None, &mut never);
            update.arguments.push("--x".into());
            let mut occupied = || occupied_already.then(|| "a hub answers already.".to_owned());
            update.occupied = &mut occupied;
            let message = run(|out| install(&context, update, out)).0.unwrap_err();
            assert!(message.ends_with("stopped as it was."), "{message}");
            assert_eq!(std::fs::read_to_string(&path).unwrap(), before);
            assert!(fake.job(&id).is_none_or(|job| job.pid.is_none()));
        }
    }
}

/// When the new unit cannot be written, the service that was stopped for it runs again.
#[test]
fn a_unit_that_cannot_be_written_leaves_the_service_running() {
    let _obeying = tether_scratch::obey_permissions();
    for platform in PLATFORMS {
        let bench = Bench::new();
        let fake = Fake::new();
        let context = bench.context(platform, &fake);
        let (service, id) = installed_hub(&context, &bench);
        let folder = context.unit_path(&service).parent().unwrap().to_path_buf();
        let mode = |mode| {
            std::fs::set_permissions(&folder, std::fs::Permissions::from_mode(mode)).unwrap();
        };
        let mut ready = || Ok(());
        let mut update = hub_install(&bench, None, &mut ready);
        // Between the stop and the write.
        let mut occupied = || {
            mode(0o500);
            None
        };
        update.occupied = &mut occupied;
        let result = run(|out| install(&context, update, out)).0;
        mode(0o700);
        let message = result.unwrap_err();
        assert!(message.ends_with("started again."), "{message}");
        assert!(fake.job(&id).unwrap().pid.is_some());
    }
}

/// systemd keeps the unit it read until it is told to read again, and refuses to disable one
/// whose file is gone.
#[test]
fn systemd_reads_a_changed_unit_and_forgets_a_removed_one() {
    let bench = Bench::new();
    let fake = Fake::new();
    let context = bench.context(Platform::Systemd, &fake);
    *fake.unit_folder.lock().unwrap() = Some(context.home.unit_folder(Platform::Systemd));
    let (service, id) = installed_hub(&context, &bench);
    let already = fake.calls().len();
    run(|out| restart(&context, Some(service.clone()), Kind::Hub, &steady, out))
        .0
        .unwrap();
    let calls = fake.calls().split_off(already);
    let at = |call: &str| calls.iter().position(|made| made.contains(call)).unwrap();
    assert!(at("daemon-reload") < at("--user start"), "{calls:?}");
    run(|out| remove(&context, Some(service), Kind::Hub, false, false, out))
        .0
        .unwrap();
    assert!(
        fake.job(&id).is_none(),
        "still enabled: {:?}",
        fake.job(&id)
    );

    // A first install that fails leaves no link either.
    *fake.starter.lock().unwrap() = Box::new(|_| None);
    let mut ready = || Ok(());
    run(|out| install(&context, hub_install(&bench, None, &mut ready), out))
        .0
        .unwrap_err();
    assert!(
        fake.job(&id).is_none(),
        "still enabled: {:?}",
        fake.job(&id)
    );
}

/// The version that runs is the one its start line names, however long ago it was written; a
/// program that changed since is never reported as the one that runs.
#[test]
fn status_does_not_claim_a_version_it_does_not_know() {
    let bench = Bench::new();
    let fake = Fake::new();
    let context = bench.context(Platform::Launchd, &fake);
    let (service, id) = installed_hub(&context, &bench);
    let pid = fake.job(&id).unwrap().pid.unwrap();
    let log = context
        .home
        .log_path(Platform::Launchd, &context.identity, &service)
        .unwrap();
    let mut text = format!(
        "2026-12-22T09:00:00Z {}tether 0.6.0 pid {pid}\n",
        log::STARTED
    );
    for _ in 0..500 {
        text += "2026-12-22T09:00:01Z A Mac joined.\n";
    }
    std::fs::write(&log, text).unwrap();
    assert_eq!(
        entry(&context, &service).running_version.as_deref(),
        Some("0.6.0")
    );

    // Put here a moment ago, with the old time a package keeps.
    std::fs::write(&log, "").unwrap();
    std::fs::File::options()
        .write(true)
        .open(&bench.program)
        .unwrap()
        .set_modified(SystemTime::UNIX_EPOCH)
        .unwrap();
    let recent = changed(&bench.program).unwrap();
    assert!(recent.elapsed().unwrap() < Duration::from_secs(3600));
}

/// The times in the log count whole seconds: what the run before said in the second this one
/// starts is not this one's answer.
#[test]
fn the_last_words_of_the_run_before_do_not_count() {
    let bench = Bench::new();
    let fake = Fake::new();
    let context = bench.context(Platform::Launchd, &fake);
    let (service, _) = installed_hub(&context, &bench);
    let log = context
        .home
        .log_path(Platform::Launchd, &context.identity, &service)
        .unwrap();
    let since = SystemTime::now();
    let now = log::timestamp(since);
    let started = log::STARTED;
    let old = format!("{now} {started}tether 0.7.0 pid 1\n{now} Joined the fleet hub at x.\n");
    std::fs::write(&log, &old).unwrap();
    let text = std::fs::read_to_string(context.unit_path(&service)).unwrap();
    let installed = unit::parse(Platform::Launchd, &text);
    let words = || said(&context, &service, installed.as_ref(), since, 2);
    assert!(words().is_empty());
    std::fs::write(
        &log,
        format!("{old}{now} {started}tether 0.7.0 pid 2\n{now} Joining.\n"),
    )
    .unwrap();
    assert_eq!(words(), [format!("{now} Joining.")]);
}

#[test]
fn removing_a_joined_hub_names_the_macs_state_too() {
    let bench = Bench::new();
    let fake = Fake::new();
    let context = bench.context(Platform::Launchd, &fake);
    let mut ready = || Ok(());
    let mut joined = hub_install(&bench, None, &mut ready);
    joined.arguments.push("--join".into());
    run(|out| install(&context, joined, out)).0.unwrap();
    let service = Some(Service::new(Kind::Hub, None));
    let (result, text) = run(|out| remove(&context, service, Kind::Hub, false, false, out));
    result.unwrap();
    let state = context.home.default_mac_state();
    assert!(
        text.contains(&format!("This Mac's state: {}", state.display())),
        "{text}"
    );
}

#[test]
fn a_repointed_unit_keeps_everything_but_its_program_and_leaves_the_service_running() {
    for platform in PLATFORMS {
        let bench = Bench::new();
        let fake = Fake::new();
        let context = bench.context(platform, &fake);
        let (service, _) = installed_hub(&context, &bench);
        let before = unchanged(&context, &service).unwrap();
        let pid = fake.job(&context.id(&service)).unwrap().pid;
        let copy = bench.folder.path().join("copy/tether");
        std::fs::create_dir_all(copy.parent().unwrap()).unwrap();
        std::fs::write(&copy, "").unwrap();
        repoint(&context, &service, &copy).unwrap();
        let after = unchanged(&context, &service).unwrap();
        assert_eq!(after.program, copy);
        assert_eq!(after.arguments, before.arguments);
        assert_eq!(after.environment, before.environment);
        assert_eq!(fake.job(&context.id(&service)).unwrap().pid, pid);
        // And back again, byte for byte what install wrote.
        let path = context.unit_path(&service);
        repoint(&context, &service, &before.program).unwrap();
        let text = std::fs::read_to_string(&path).unwrap();
        repoint(&context, &service, &before.program).unwrap();
        assert_eq!(std::fs::read_to_string(&path).unwrap(), text);
        assert_eq!(unit::ownership(&text), Ownership::Own);

        std::fs::write(&path, text.replace("hub", "bub")).unwrap();
        assert!(repoint(&context, &service, &copy).is_err());
        assert!(!std::fs::read_to_string(&path).unwrap().contains("copy"));
    }
}

#[test]
fn a_service_brought_back_must_keep_running() {
    for platform in PLATFORMS {
        let bench = Bench::new();
        let fake = Fake::new();
        let context = bench.context(platform, &fake);
        let (service, _) = installed_hub(&context, &bench);
        let within = Duration::from_secs(120);
        let bring = || bring_back(&context, &service, Sign::steady(), within, READY_WITHIN);
        run(|out| take_out(&context, &service, out)).0.unwrap();
        let came = bring().unwrap();
        assert_eq!(came.reached, None);
        assert_eq!(fake.job(&context.id(&service)).unwrap().pid, Some(came.pid));

        run(|out| take_out(&context, &service, out)).0.unwrap();
        *fake.starter.lock().unwrap() = Box::new(|_| None);
        assert!(bring().unwrap_err().contains("stopped at once"));

        run(|out| take_out(&context, &service, out)).0.unwrap();
        *fake.starter.lock().unwrap() = Box::new(|_| Some(0));
        let never = Sign {
            ready: Box::new(|| Err("no answer yet".into())),
            ..Sign::steady()
        };
        let said = bring_back(&context, &service, never, within, Duration::ZERO).unwrap_err();
        assert!(said.contains("within 120 seconds: no answer yet"), "{said}");
    }
}
