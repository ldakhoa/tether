//! The hub as a service of the logged-in user: the checks `serve` makes before it binds, and how
//! `install` tells that the hub is up. `tether-hub service …` and `tether service … hub` both use
//! it; the rest comes from `tether_service`.

use std::path::{Path, PathBuf};

use tether_service::command::{Prepared, Problem, Situation};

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
    let config = settings.hub_config(Some(program))?;
    crate::check_config(&config).map_err(|error| error.to_string())?;
    if !situation.print_only {
        settings.open_state()?;
    }
    Ok(settings)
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

/// What already answers where the hub will, asked before its unit loads: a hub on the same
/// state folder (which would refuse the new one), or anything at the listen address (whose
/// answers would pass for the new hub's).
pub fn occupied(settings: &Settings) -> Option<String> {
    if let Some(state) = &settings.state_dir
        && std::os::unix::net::UnixStream::connect(crate::status::socket_path(state)).is_ok()
    {
        return Some(format!(
            "another hub is running with the state folder {}. Stop it first (a hub in a terminal stops with Control-C), or give this one a folder of its own.",
            state.display()
        ));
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
