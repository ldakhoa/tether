//! The hub as a service of the logged-in user: the checks `serve` makes before it binds, and how
//! `install` tells that the hub is up. `tether-hub service …` and `tether service … hub` both use
//! it; the rest comes from `tether_service`.

use std::path::{Path, PathBuf};

use tether_service::command::{Prepared, Problem, Situation};
use tether_service::environment::REQUIRE_DEVICE_POOLS;

use crate::command::{self, Settings};

/// Options of `serve` that hold a path, made absolute in the unit.
pub const PATH_OPTIONS: &[&str] = &["--state-dir", "--web-root", "--tunnel"];

/// Checks the settings the way `serve` does before it binds: the address, the public origin,
/// the certificate settings and the state folder (which it creates, private, when missing).
///
/// `print` creates and changes nothing, so it leaves the state folder alone. `print --system`
/// writes a unit for another user, maybe on another machine, so it checks only what the options
/// say by themselves: none of this person's files tell anything about that hub.
///
/// Returns the settings the hub will start with: the given ones and what `settings.json` in the
/// state folder adds to them.
pub fn check(
    settings: Settings,
    program: &Path,
    situation: &Situation,
) -> Result<Settings, String> {
    if situation.system {
        settings.listen_address()?;
        return Ok(settings);
    }
    let settings = settings.with_file()?;
    if !situation.print_only {
        check_health_port(&settings)?;
    }
    let program = situation.installed_program.as_deref().unwrap_or(program);
    let config = settings.hub_config(Some(program))?;
    let public = crate::check_setup(&config)?;
    // On restart the installed unit decides, even if the shell now says otherwise.
    let require_pools = situation
        .environment
        .as_ref()
        .map_or_else(crate::fleet::pools_required, |saved| {
            saved.iter().any(|(key, _)| key == REQUIRE_DEVICE_POOLS)
        });
    crate::check_saved_state_for(&config.state_dir, require_pools)?;
    crate::access::listener::ready(&settings, &config)?;
    crate::access::tunnel::check_files(&settings)?;
    check_mail(public.as_ref(), situation.environment.as_deref(), &|name| {
        std::env::var(name).ok()
    })?;
    if !situation.print_only {
        settings.open_state()?;
    }
    Ok(settings)
}

/// The installer must know where to ask for health before it starts the hub. A port
/// selected by the OS is fine for a foreground hub, which reports its actual address.
pub(crate) fn check_health_port(settings: &Settings) -> Result<(), String> {
    if settings.listen_address()?.port() == 0 {
        return Err("A hub service needs a fixed --listen port for its health check. Choose a port from 1 to 65535, or run the hub with serve instead.".into());
    }
    Ok(())
}

/// What a new hub service would keep, including paths resolved at installation.
pub(crate) fn new_environment(
    variable: &dyn Fn(&str) -> Option<String>,
) -> Result<tether_service::environment::Environment, String> {
    let current = std::env::current_dir().unwrap_or_else(|_| PathBuf::from("/"));
    tether_service::environment::for_unit(tether_service::Kind::Hub, &[], variable, &current)
}

/// Use the installed unit on restart. During setup and install check exactly the variables
/// that will survive in a new unit, with relative file paths resolved at installation.
pub(crate) fn check_mail(
    public: Option<&crate::Origin>,
    installed: Option<&[(String, String)]>,
    variable: &dyn Fn(&str) -> Option<String>,
) -> Result<(), String> {
    let unit;
    let kept = match installed {
        Some(saved) => saved,
        None => {
            unit = new_environment(variable)?;
            &unit.kept
        }
    };
    crate::mail::from_environment(public, |name| {
        kept.iter()
            .find(|(key, _)| key == name)
            .map(|(_, value)| value.clone())
    })?;
    Ok(())
}

/// What the service runs and how `install` tells it is up: the hub's own health check, on a
/// thread of its own so it works inside and outside an async runtime.
pub fn prepared(
    program: PathBuf,
    arguments: Vec<String>,
    settings: Settings,
    notes: Vec<String>,
) -> Prepared<'static> {
    let address = settings
        .listen_address()
        .map(|address| address.to_string())
        .unwrap_or_default();
    let what = match settings.get("public-origin") {
        Some(origin) => format!("the hub at {origin} (listening on {address})"),
        None => format!("the hub on {address}"),
    };
    let state = settings.state_dir.clone();
    let occupied = {
        let settings = settings.clone();
        move || occupied(&settings)
    };
    let ready = move || health(&settings);
    Prepared {
        program,
        arguments,
        what,
        ready: Box::new(ready),
        notes,
        state,
        default_state: tether_service::Home::from_environment(|name| std::env::var(name).ok())
            .map(|home| home.default_hub_state()),
        goal: None,
        started_by: None,
        occupied: Box::new(occupied),
    }
}

/// The hub's own health check, on a thread of its own so it works inside and outside an async
/// runtime.
fn health(settings: &Settings) -> Result<(), String> {
    std::thread::scope(|scope| {
        scope
            .spawn(|| {
                tokio::runtime::Builder::new_current_thread()
                    .enable_all()
                    .build()
                    .map_err(|error| error.to_string())?
                    .block_on(command::health(settings))
            })
            .join()
            .unwrap_or_else(|_| Err("the health check failed".into()))
    })
}

/// A new installation may replace an older hub that used just the status socket.
/// Keep the folder claim through first setup so another hub cannot take it meanwhile.
pub(crate) fn claim_folder(state: &Path) -> Result<std::fs::File, String> {
    let claim = crate::status::claim(state).map_err(|error| error.to_string())?;
    let path = crate::status::socket_path(state);
    if let Err(error) = crate::status::stale_socket(&path) {
        if error.kind() != std::io::ErrorKind::AddrInUse {
            return Err(error.to_string());
        }
        return Err(format!(
            "another hub is running with the state folder {}. Stop it first (a hub in a terminal stops with Control-C), or give this one a folder of its own.",
            state.display()
        ));
    }
    Ok(claim)
}

/// What already answers where the hub will, asked before its unit loads: a hub on the same
/// state folder (which would refuse the new one), or anything at the listen address (whose
/// answers would pass for the new hub's).
pub fn occupied(settings: &Settings) -> Option<String> {
    if let Some(state) = &settings.state_dir
        && state.exists()
        && let Err(why) = claim_folder(state)
    {
        return Some(why);
    }
    let address = command::local_address(settings.listen_address().ok()?);
    std::net::TcpStream::connect_timeout(&address, std::time::Duration::from_secs(1))
        .ok()
        .map(|_| {
            format!(
                "something answers on {address} already, likely a hub started in a terminal. Stop it, or choose another --listen."
            )
        })
}

/// `tether-hub service …`: `serve_options` turns the options into settings with the same
/// parser `tether-hub serve` uses.
pub fn run(words: &[String], serve_options: &dyn Fn(&[String]) -> Result<Settings, String>) -> i32 {
    use tether_service::Kind;
    use tether_service::command::{self as service, exit};
    let program = "tether-hub service";
    if words.is_empty()
        || words
            .iter()
            .any(|word| word == "--help" || word == "-h" || word == "help")
    {
        print!("{}", service::usage(program, Some(Kind::Hub)));
        return exit::OK;
    }
    let request = match service::parse(words, Some(Kind::Hub)) {
        Ok(request) => request,
        Err(message) => {
            eprintln!("{message}\n\n{}", service::usage(program, Some(Kind::Hub)));
            return exit::USAGE;
        }
    };
    let current = std::env::current_exe().ok();
    let prepare = |_: Kind,
                   options: &[String],
                   situation: &Situation|
     -> Result<Prepared<'static>, Problem> {
        let home = std::env::var_os("HOME").map_or_else(|| PathBuf::from("/"), PathBuf::from);
        let options = service::absolute_options(options, PATH_OPTIONS, &home);
        let settings = serve_options(&options)
            .map_err(Problem::Usage)?
            .with_environment(|name| situation.variable(name, &|name| std::env::var(name).ok()));
        let current = current
            .clone()
            .ok_or_else(|| "Could not find this program.".to_owned())?;
        let program = service::stable_program(&current, std::env::var("PATH").ok().as_deref());
        let settings = check(settings, &program, situation)?;
        let mut arguments = vec!["serve".to_owned()];
        arguments.extend(options);
        Ok(prepared(program, arguments, settings, Vec::new()))
    };
    // The build this program belongs to, by the rule `tether` uses: the variable, else the app
    // bundle around it.
    let identity = current.as_deref().map(|executable| {
        tether_service::Identity::for_program(executable, |name| std::env::var(name).ok())
    });
    service::run(
        &request,
        &prepare,
        identity,
        program,
        &mut std::io::stdout(),
        &mut std::io::stderr(),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{Read, Write};

    fn settings(state: &Path, listen: &str) -> Settings {
        Settings::for_folder(state).with_option("listen", listen)
    }

    #[test]
    fn setup_preflight_checks_the_local_service_page_but_prints_foreign_paths() {
        let folder = tempfile::tempdir().unwrap();
        let state = folder.path().join("hub");
        let options = settings(&state, "127.0.0.1:48640")
            .with_option("web-root", folder.path().to_str().unwrap());
        let program = Path::new("tether-hub");
        let system = Situation {
            print_only: true,
            system: true,
            ..Situation::default()
        };
        check(options.clone(), program, &system).unwrap();
        let error = check(options.clone(), program, &Situation::default())
            .err()
            .unwrap();
        assert!(error.contains("index.html"), "{error}");
        assert!(!state.exists());
        std::fs::write(folder.path().join("index.html"), "device page").unwrap();
        check(options, program, &Situation::default()).unwrap();
        assert!(state.is_dir());
    }

    #[test]
    fn service_activation_needs_a_fixed_health_port_before_creating_state() {
        let folder = tempfile::tempdir().unwrap();
        let state = folder.path().join("hub");
        let program = Path::new("/usr/local/bin/tether-hub");
        for listen in ["0", "localhost:0", "127.0.0.1:0", "[::1]:0"] {
            let options = settings(&state, listen);
            // Direct serve can bind an ephemeral port. Printing a unit starts no service.
            assert_eq!(options.hub_config(None).unwrap().listen.port(), 0);
            for system in [false, true] {
                let print = Situation {
                    print_only: true,
                    system,
                    ..Situation::default()
                };
                check(options.clone(), program, &print).unwrap();
            }
            for environment in [None, Some(Vec::new())] {
                let local = Situation {
                    environment,
                    ..Situation::default()
                };
                let why = check(options.clone(), program, &local).err().unwrap();
                assert!(why.contains("--listen") && why.contains("port"), "{why}");
                assert!(!state.exists());
            }
        }
    }

    #[test]
    fn service_activation_checks_the_effective_port_and_preserves_saved_settings() {
        let folder = tempfile::tempdir().unwrap();
        let state = folder.path().join("hub");
        let program = Path::new("/usr/local/bin/tether-hub");
        let directory = crate::store::StateDir::open(&state).unwrap();
        crate::settings::update(&directory, |file| {
            file.insert("listen".into(), "127.0.0.1:0".into());
            Ok(())
        })
        .unwrap();
        let file = crate::settings::path(&state);
        let before = std::fs::read(&file).unwrap();
        let local = Situation {
            environment: Some(Vec::new()),
            ..Situation::default()
        };
        let saved = Settings::for_folder(&state);
        let why = check(saved.clone(), program, &local).err().unwrap();
        assert!(why.contains("--listen"), "{why}");
        check(
            saved.with_option("listen", "127.0.0.1:48641"),
            program,
            &local,
        )
        .unwrap();
        assert_eq!(std::fs::read(file).unwrap(), before);
    }

    /// `print` creates and changes nothing: the state folder `install` would make stays absent.
    #[test]
    fn print_creates_no_state_folder() {
        let folder = tempfile::tempdir().unwrap();
        let state = folder.path().join("hub");
        let program = Path::new("/usr/local/bin/tether-hub");
        let print = Situation {
            print_only: true,
            ..Situation::default()
        };
        check(settings(&state, "127.0.0.1:48640"), program, &print).unwrap();
        assert!(!state.exists());
        check(
            settings(&state, "127.0.0.1:48640"),
            program,
            &Situation::default(),
        )
        .unwrap();
        assert!(state.is_dir());
    }

    /// `print --system` writes a unit for another machine: a public origin this person's files
    /// cannot back is no reason to refuse, and nothing local is opened.
    #[test]
    fn a_system_unit_is_checked_by_its_options_alone() {
        let folder = tempfile::tempdir().unwrap();
        let state = folder.path().join("hub");
        let settings = settings(&state, "127.0.0.1:48640").with_option("https", "192.0.2.4");
        let program = Path::new("/usr/local/bin/tether-hub");
        let system = Situation {
            print_only: true,
            system: true,
            ..Situation::default()
        };
        check(settings.clone(), program, &system).unwrap();
        assert!(!state.exists());
        let wrong = settings.with_option("listen", "not an address");
        assert!(check(wrong, program, &system).is_err());
    }

    #[test]
    fn pool_preflight_uses_the_installed_requirement_on_restart() {
        let root = tempfile::tempdir().unwrap();
        let state = root.path().join("hub");
        let options = settings(&state, "127.0.0.1:48640");
        let program = Path::new("tether-hub");
        let mut local = Situation {
            environment: Some(vec![(
                "TETHER_HUB_REQUIRE_DEVICE_POOLS".into(),
                String::new(),
            )]),
            ..Situation::default()
        };
        for print_only in [true, false] {
            local.print_only = print_only;
            let error = check(options.clone(), program, &local).unwrap_err();
            assert!(error.contains("device-pools.json"), "{error}");
            assert!(!state.exists());
        }
        local.environment = Some(Vec::new());
        check(options.clone(), program, &local).unwrap();
        let file = state.join("device-pools.json");
        std::fs::write(&file, b"invalid").unwrap();
        let error = check(options.clone(), program, &local).unwrap_err();
        assert!(error.contains("device-pools.json"), "{error}");
        std::fs::write(&file, b"[]").unwrap();
        check(options, program, &local).unwrap();
    }

    #[test]
    fn restore_preflight_refuses_to_replace_a_service_with_unreadable_sessions() {
        let state = tempfile::tempdir().unwrap();
        let program = Path::new("tether-hub");
        let settings = settings(state.path(), "127.0.0.1:48640");
        let sessions = state.path().join("sessions.json");
        std::fs::write(&sessions, b"invalid").unwrap();
        for print_only in [false, true] {
            let local = Situation {
                print_only,
                environment: Some(Vec::new()),
                ..Situation::default()
            };
            let error = check(settings.clone(), program, &local).err().unwrap();
            assert!(error.contains("sessions.json"), "{error}");
        }
        let system = Situation {
            print_only: true,
            system: true,
            ..Situation::default()
        };
        check(settings, program, &system).unwrap();
        assert_eq!(std::fs::read(&sessions).unwrap(), b"invalid");
        assert_eq!(std::fs::read_dir(state.path()).unwrap().count(), 1);
    }

    #[test]
    fn local_service_preflight_checks_https_and_tunnel_files_without_binding() {
        let folder = tempfile::tempdir().unwrap();
        let state = folder.path().join("hub");
        let program = Path::new("/usr/local/bin/tether-hub");
        let plain =
            Settings::for_folder(&state).with_option("public-origin", "https://fleet.example.test");
        let system = Situation {
            print_only: true,
            system: true,
            ..Situation::default()
        };
        let local = Situation {
            print_only: true,
            environment: Some(Vec::new()),
            ..Situation::default()
        };
        check(plain.clone(), program, &local).unwrap();
        for invalid in [
            plain.clone().with_option("https", "127.0.0.1"),
            plain.with_option(
                "tunnel",
                folder.path().join("missing.json").to_string_lossy(),
            ),
        ] {
            check(invalid.clone(), program, &system).unwrap();
            assert!(check(invalid.clone(), program, &local).is_err());
            assert!(
                check(
                    invalid,
                    program,
                    &Situation {
                        print_only: false,
                        ..local.clone()
                    }
                )
                .is_err()
            );
            assert!(!state.exists());
        }
    }

    #[test]
    fn a_new_service_checks_only_the_mail_variables_the_unit_keeps() {
        let shell = |name: &str| (name == "TETHER_HUB_SMTP_HOST").then(String::new);
        assert!(crate::mail::from_environment(None, shell).is_err());
        check_mail(None, None, &shell).unwrap();
        let incomplete =
            |name: &str| (name == "TETHER_HUB_SMTP_HOST").then(|| "relay.example.test".to_owned());
        assert!(check_mail(None, None, &incomplete).is_err());
        check_mail(None, Some(&[]), &incomplete).unwrap();
    }

    #[test]
    fn restore_preflight_service_print_reads_the_wal_without_changing_the_copy() {
        use crate::history::{DATABASE_FILE, MIGRATIONS};

        let source = tempfile::tempdir().unwrap();
        let db = rusqlite::Connection::open(source.path().join(DATABASE_FILE)).unwrap();
        db.execute_batch("PRAGMA journal_mode=WAL; PRAGMA wal_autocheckpoint=0;")
            .unwrap();
        db.execute_batch(MIGRATIONS[0]).unwrap();
        db.pragma_update(None, "user_version", 1).unwrap();
        let print = Situation {
            print_only: true,
            environment: Some(Vec::new()),
            ..Situation::default()
        };
        for version in [9999, 1] {
            // Each main file has the opposite answer. Only its WAL has the current version.
            db.execute_batch("PRAGMA wal_checkpoint(TRUNCATE);")
                .unwrap();
            db.pragma_update(None, "user_version", version).unwrap();
            for shared_memory in [false, true] {
                let state = tempfile::tempdir().unwrap();
                let mut files = Vec::new();
                for suffix in ["", "-wal", "-shm"] {
                    if suffix == "-shm" && !shared_memory {
                        continue;
                    }
                    let name = format!("{DATABASE_FILE}{suffix}");
                    let copied = state.path().join(&name);
                    let bytes = std::fs::read(source.path().join(&name)).unwrap();
                    std::fs::write(&copied, &bytes).unwrap();
                    files.push((copied, bytes));
                }
                let options = settings(state.path(), "127.0.0.1:48640");
                let result = check(options, Path::new("tether-hub"), &print);
                if version == 9999 {
                    let why = result.err().unwrap();
                    assert!(why.contains("newer version"), "{why}");
                } else {
                    result.unwrap();
                }
                assert_eq!(
                    std::fs::read_dir(state.path()).unwrap().count(),
                    files.len()
                );
                for (name, bytes) in files {
                    assert!(
                        std::fs::read(&name).unwrap() == bytes,
                        "{} changed",
                        name.display()
                    );
                }
            }
        }
    }

    #[test]
    fn service_checks_the_installed_mail_environment_and_current_schema_offline() {
        let folder = tempfile::tempdir().unwrap();
        let state = folder.path().join("hub");
        let program = Path::new("/usr/local/bin/tether-hub");
        let settings =
            Settings::for_folder(&state).with_option("public-origin", "https://fleet.example.com");
        let mut unit = Situation {
            print_only: true,
            environment: Some(vec![(
                "TETHER_HUB_SMTP_HOST".into(),
                "relay.example.test".into(),
            )]),
            ..Situation::default()
        };
        let refusal = check(settings.clone(), program, &unit).err().unwrap();
        assert!(refusal.contains("SMTP"), "{refusal}");
        unit.environment
            .as_mut()
            .unwrap()
            .push(("TETHER_HUB_SMTP_FROM".into(), "hub@example.test".into()));
        check(settings.clone(), program, &unit).unwrap();
        assert!(!state.exists());

        std::fs::create_dir(&state).unwrap();
        crate::store::StateDir::open(&state).unwrap();
        let path = state.join(crate::history::DATABASE_FILE);
        let db = rusqlite::Connection::open(&path).unwrap();
        // The newer schema is still only in the WAL. Reading just the main file misses it.
        db.execute_batch("PRAGMA journal_mode=WAL; PRAGMA user_version=9999")
            .unwrap();
        for print_only in [true, false] {
            unit.print_only = print_only;
            let refusal = check(settings.clone(), program, &unit).err().unwrap();
            assert!(refusal.contains("newer version"), "{refusal}");
        }
        drop(db);
        let saved = std::fs::read(&path).unwrap();
        unit.print_only = true;
        assert!(check(settings.clone(), program, &unit).is_err());
        assert!(std::fs::read(&path).unwrap() == saved);
        assert_eq!(std::fs::read_dir(&state).unwrap().count(), 1);
        unit.system = true;
        unit.environment.as_mut().unwrap().pop();
        check(settings, program, &unit).unwrap();
    }

    /// The address in `settings.json` is the one `install` asks and names, and a file the hub
    /// would refuse is refused before the unit loads.
    #[test]
    fn the_settings_file_counts_for_the_service_too() {
        let folder = tempfile::tempdir().unwrap();
        let state = folder.path().join("hub");
        let program = Path::new("/usr/local/bin/tether-hub");
        check(Settings::for_folder(&state), program, &Situation::default()).unwrap();
        let file = state.join(crate::settings::FILE);
        let write = |text: &str| {
            std::fs::write(&file, text).unwrap();
            std::fs::set_permissions(&file, std::os::unix::fs::PermissionsExt::from_mode(0o600))
                .unwrap();
        };
        write(r#"{"version":1,"settings":{"listen":"127.0.0.1:48699"}}"#);
        let settings = check(Settings::for_folder(&state), program, &Situation::default()).unwrap();
        let prepared = prepared(program.into(), vec!["serve".into()], settings, Vec::new());
        assert_eq!(prepared.what, "the hub on 127.0.0.1:48699");
        write(r#"{"version":1,"settings":{"listen":"nowhere"}}"#);
        assert!(check(Settings::for_folder(&state), program, &Situation::default()).is_err());
    }

    #[test]
    fn a_folder_claim_blocks_installation_without_a_status_socket() {
        let folder = tempfile::tempdir().unwrap();
        let state = folder.path().join("long".repeat(30));
        std::fs::create_dir(&state).unwrap();
        let settings = settings(&state, "127.0.0.1:0");
        let claim = crate::status::claim(&state).unwrap();
        assert!(occupied(&settings).unwrap().contains("state folder"));
        drop(claim);
        assert_eq!(occupied(&settings), None);
        assert_eq!(std::fs::read_dir(&state).unwrap().count(), 0);
    }

    /// A hub started in a terminal answers at the address, or holds the state folder: either
    /// is named before the unit loads, so its answers never pass for the new hub's.
    #[test]
    fn a_hub_already_running_is_found_before_the_unit_loads() {
        let folder = tempfile::tempdir().unwrap();
        let state = folder.path().join("hub");
        std::fs::create_dir(&state).unwrap();
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap().to_string();
        let found = occupied(&settings(&state, &address)).unwrap();
        assert!(
            found.contains(&format!("something answers on {address} already")),
            "{found}"
        );
        drop(listener);
        assert_eq!(occupied(&settings(&state, &address)), None);
        let socket =
            std::os::unix::net::UnixListener::bind(crate::status::socket_path(&state)).unwrap();
        let found = occupied(&settings(&state, &address)).unwrap();
        assert!(
            found.contains("another hub is running with the state folder"),
            "{found}"
        );
        drop(socket);
    }

    /// With the HTTPS listener the hub still answers its health check on the plain loopback
    /// address, and `install` asks there.
    #[test]
    fn install_asks_the_plain_listener_when_the_hub_serves_https() {
        let folder = tempfile::tempdir().unwrap();
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap().to_string();
        let answer = std::thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            let mut request = [0_u8; 512];
            let read = stream.read(&mut request).unwrap();
            stream
                .write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\n\r\nok")
                .unwrap();
            String::from_utf8_lossy(&request[..read]).into_owned()
        });
        let settings = settings(folder.path(), &address)
            .with_option("https", "192.0.2.4")
            .with_option("public-origin", "https://fleet.example.com");
        let mut prepared = prepared(
            "/usr/local/bin/tether-hub".into(),
            vec!["serve".into()],
            settings,
            Vec::new(),
        );
        assert!(
            prepared.what.contains("https://fleet.example.com"),
            "{}",
            prepared.what
        );
        (prepared.ready)().unwrap();
        assert!(answer.join().unwrap().starts_with("GET /healthz "));
    }
}
