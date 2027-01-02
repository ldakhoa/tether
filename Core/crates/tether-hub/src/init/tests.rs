//! `init` with scripted answers and an installer that only writes down what it was asked.

use std::cell::RefCell;
use std::os::unix::fs::PermissionsExt;

use super::*;
use crate::prompt::script::Script;
use crate::store::{HostRecord, fail_writes};

const EMAIL: &str = "ana@example.com";
const PASSWORD: &str = "a password of tests";

struct Bench {
    folder: tempfile::TempDir,
    installed: RefCell<Vec<Vec<String>>>,
    install_status: i32,
    joins: bool,
}

/// How one `init` ended.
struct Ran {
    result: Result<(), Problem>,
    out: String,
    shown: Vec<String>,
    unread: usize,
}

impl Ran {
    fn failure(&self) -> &str {
        match &self.result {
            Ok(()) => panic!("init went through: {}", self.out),
            Err(problem) => problem.message(),
        }
    }

    #[track_caller]
    fn done(&self) -> &str {
        if let Err(problem) = &self.result {
            panic!("{}\n{:?}", problem.message(), self.shown);
        }
        &self.out
    }
}

impl Bench {
    fn new() -> Self {
        Self {
            folder: tempfile::tempdir().unwrap(),
            installed: RefCell::default(),
            install_status: 0,
            joins: true,
        }
    }

    fn state(&self) -> PathBuf {
        self.folder.path().join("hub")
    }

    fn settings(&self) -> Settings {
        let folder = self.state().to_string_lossy().into_owned();
        Settings::default().with_option("state-dir", folder)
    }

    fn password_file(&self, text: &str, mode: u32) -> String {
        let path = self.folder.path().join("password");
        std::fs::write(&path, text).unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(mode)).unwrap();
        path.to_string_lossy().into_owned()
    }

    /// `init` with these words, settings, variables and answers; no answers at all means that
    /// nobody is at a terminal.
    fn run_with(
        &self,
        words: &[&str],
        settings: &Settings,
        variables: &[(&str, &str)],
        answers: Option<&[&str]>,
    ) -> Ran {
        let install = |words: &[String]| {
            self.installed.borrow_mut().push(words.to_vec());
            self.install_status
        };
        let front = Front {
            program: "tether hub",
            joins: self.joins,
            install: &install,
        };
        let variable = |name: &str| {
            variables
                .iter()
                .find(|(key, _)| *key == name)
                .map(|(_, value)| (*value).to_owned())
        };
        let mut script = answers.map(Script::new);
        let mut out = Vec::new();
        let result = run_with(
            &Init::parse(words).unwrap(),
            &settings.clone().with_environment(variable),
            &front,
            &variable,
            script.as_mut().map(|script| script as &mut dyn Ask),
            &mut out,
        );
        Ran {
            result,
            out: String::from_utf8(out).unwrap(),
            shown: script
                .as_ref()
                .map(|script| script.shown.clone())
                .unwrap_or_default(),
            unread: script.map_or(0, |script| script.left()),
        }
    }

    fn run(&self, words: &[&str], answers: &[&str]) -> Ran {
        self.run_with(words, &self.settings(), &[], Some(answers))
    }

    /// The options that answer every question.
    fn unattended(&self) -> Vec<String> {
        [
            "--admin-email",
            EMAIL,
            "--admin-password-file",
            &self.password_file(&format!("{PASSWORD}\n"), 0o600),
            "--yes",
        ]
        .map(str::to_owned)
        .to_vec()
    }

    fn fleet(&self) -> Fleet {
        StateDir::open_to_read(self.state())
            .unwrap()
            .load()
            .unwrap()
    }

    fn file(&self) -> BTreeMap<String, String> {
        settings::read(&self.state()).unwrap()
    }

    fn copies(&self) -> Vec<PathBuf> {
        std::fs::read_dir(self.state())
            .unwrap()
            .map(|entry| entry.unwrap().path())
            .filter(|path| {
                let name = path.file_name().unwrap().to_string_lossy();
                name.starts_with("settings.json.")
            })
            .collect()
    }

    fn unfinished(&self) -> bool {
        self.state().join(MARKER).exists()
    }
}

fn words(owned: &[String]) -> Vec<&str> {
    owned.iter().map(String::as_str).collect()
}

/// A service is never one of root, so its tests say nothing there (some containers).
fn root() -> bool {
    // SAFETY: geteuid has no preconditions.
    unsafe { libc::geteuid() == 0 }
}

/// A listen address nothing answers on.
fn free_address() -> String {
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    listener.local_addr().unwrap().to_string()
}

#[test]
fn it_asks_shows_the_plan_and_sets_the_hub_up() {
    let bench = Bench::new();
    let answers = [
        "4",                         // no such choice
        "3",                         // a public address
        "",                          // which has no default
        "fleet.example.com",         // not an origin
        "http://fleet.example.com",  // not over HTTPS
        "https://fleet.example.com", // the address
        "5",                         // no such way
        "",                          // through a proxy
        "127.0.0.1:48641",           // where the proxy reaches it
        "",                          // this Mac does not lend
        "n",                         // no service
        "ana",                       // not an email
        EMAIL,
        "short",
        PASSWORD,
        "another password",
        PASSWORD,
        PASSWORD,
        "yes",
    ];
    let ran = bench.run(&[], &answers);
    let out = ran.done();
    assert_eq!(ran.unread, 0);
    assert_eq!(
        bench.file(),
        BTreeMap::from([
            (
                "public-origin".to_owned(),
                "https://fleet.example.com".to_owned()
            ),
            ("listen".to_owned(), "127.0.0.1:48641".to_owned()),
        ])
    );
    let fleet = bench.fleet();
    assert!(fleet.has_accounts());
    assert_eq!(
        fleet.public_origin.as_deref(),
        Some("https://fleet.example.com")
    );
    assert!(!bench.unfinished());
    assert!(bench.installed.borrow().is_empty());
    for part in [
        "People open   https://fleet.example.com",
        "tether hub serve --state-dir",
        "tether hub service install --state-dir",
        "tether hub host add <name> --state-dir",
        "https://fleet.example.com/account",
        "tether-fleet doctor hub --listen 127.0.0.1:48641",
        "The same as one command:",
        "--listen 127.0.0.1:48641 --public-origin https://fleet.example.com --admin-email ana@example.com --admin-password-file <file> --yes",
    ] {
        assert!(out.contains(part), "{part}: {out}");
    }
    // The password is nowhere but in its digest.
    assert!(!out.contains(PASSWORD));
    assert!(!ran.shown.iter().any(|text| text.contains(PASSWORD)));
    for entry in std::fs::read_dir(bench.state()).unwrap() {
        let path = entry.unwrap().path();
        let text = std::fs::read(&path).unwrap();
        assert!(
            !text
                .windows(PASSWORD.len())
                .any(|part| part == PASSWORD.as_bytes()),
            "{}",
            path.display()
        );
    }
}

#[test]
fn stopping_at_any_question_leaves_nothing() {
    let answers = [
        "3",
        "https://fleet.example.com",
        "",
        "",
        "y",
        "n",
        EMAIL,
        PASSWORD,
        PASSWORD,
        "y",
    ];
    for count in 0..answers.len() {
        let bench = Bench::new();
        let ran = bench.run(&[], &answers[..count]);
        assert_eq!(
            ran.failure(),
            "Stopped. Nothing was changed.",
            "after {count}"
        );
        assert!(!bench.state().exists(), "after {count}");
    }
    let bench = Bench::new();
    let mut declined = answers;
    declined[9] = "n";
    assert_eq!(bench.run(&[], &declined).failure(), NOTHING);
    assert!(!bench.state().exists());
    bench.run(&[], &answers).done();
}

#[test]
fn without_a_terminal_it_names_every_option_it_misses() {
    let bench = Bench::new();
    let ran = bench.run_with(&[], &bench.settings(), &[], None);
    assert_eq!(ran.result.as_ref().unwrap_err().status(), 2);
    assert!(
        ran.failure()
            .contains("--admin-email, --admin-password-file, --yes")
    );
    let ran = bench.run_with(
        &["--admin-email", EMAIL, "--yes"],
        &bench.settings(),
        &[],
        None,
    );
    assert!(ran.failure().contains("give --admin-password-file as well"));
    assert!(!bench.state().exists());

    let options = bench.unattended();
    let ran = bench.run_with(&words(&options), &bench.settings(), &[], None);
    let out = ran.done();
    // What was left out took its default, and the plan says which.
    assert!(out.contains("127.0.0.1:48640, plain HTTP"), "{out}");
    assert!(out.contains("not installed"), "{out}");
    assert!(bench.file().is_empty());
    assert!(bench.fleet().has_accounts());
}

#[test]
fn options_and_the_address_variables_go_into_the_file_and_other_variables_do_not() {
    let bench = Bench::new();
    let options = bench.unattended();
    let page = tempfile::tempdir().unwrap();
    std::fs::write(page.path().join("index.html"), "device page").unwrap();
    let settings = bench
        .settings()
        .with_option("lease-max", "2h")
        .with_option("web-root", page.path().to_str().unwrap());
    // The folder option must keep working from another directory.
    let relative = given(&bench.settings().with_option("web-root", "web")).unwrap();
    assert!(Path::new(&relative["web-root"]).is_absolute());
    let variables = [
        ("TETHER_HUB_PUBLIC_ORIGIN", "https://fleet.example.com"),
        ("TETHER_HUB_USAGE_DAYS", "10"),
    ];
    bench
        .run_with(&words(&options), &settings, &variables, None)
        .done();
    let file = bench.file();
    assert_eq!(file.len(), 3, "{file:?}");
    assert_eq!(file["lease-max"], "2h");
    assert_eq!(file["public-origin"], "https://fleet.example.com");
    assert!(Path::new(&file["web-root"]).is_absolute());
}

#[test]
fn settings_the_hub_would_refuse_are_refused_before_anything_is_written() {
    let bench = Bench::new();
    let options = bench.unattended();
    let origin = "https://fleet.example.com";
    let cases: [(&[(&str, &str)], &str); 7] = [
        (&[("listen", "0.0.0.0:48640")], "--public-origin"),
        (
            &[("public-origin", "http://fleet.example.com")],
            "must use https://",
        ),
        (&[("lease-max", "13h")], "--lease-max"),
        (
            &[("lease-default", "3h"), ("lease-max", "2h")],
            "lease-default",
        ),
        (&[("https", "127.0.0.1")], "--public-origin"),
        (
            &[
                ("https", "127.0.0.1"),
                ("public-origin", origin),
                ("listen", "192.0.2.4:80"),
            ],
            "loopback",
        ),
        (
            &[
                ("tunnel", "/nowhere/tunnel.json"),
                ("public-origin", origin),
            ],
            "",
        ),
    ];
    for (given, reason) in cases {
        let settings = given
            .iter()
            .fold(bench.settings(), |settings, (key, value)| {
                settings.with_option(key, *value)
            });
        let ran = bench.run_with(&words(&options), &settings, &[], None);
        assert!(
            ran.failure().contains(reason),
            "{given:?}: {}",
            ran.failure()
        );
        assert!(!bench.state().exists(), "{given:?}");
    }
}

#[test]
fn the_password_file_must_be_private_and_hold_a_password() {
    let bench = Bench::new();
    let run = |file: &str| {
        let words = [
            "--admin-email",
            EMAIL,
            "--yes",
            "--admin-password-file",
            file,
        ];
        let ran = bench.run_with(&words, &bench.settings(), &[], None);
        assert!(!bench.state().exists());
        ran.failure().to_owned()
    };
    assert!(run(&bench.password_file(PASSWORD, 0o644)).contains("chmod 600"));
    assert!(run(&bench.password_file("short\n", 0o600)).contains("at least 8"));
    assert!(run(&bench.password_file("first line\nsecond line\n", 0o600)).contains("one line"));
    let real = bench.password_file(PASSWORD, 0o600);
    let link = bench.folder.path().join("link");
    std::os::unix::fs::symlink(&real, &link).unwrap();
    assert!(run(link.to_str().unwrap()).contains("not a regular file"));
    assert!(run("/nowhere/password").contains("/nowhere/password"));
}

#[test]
fn a_hub_that_is_set_up_is_refused_and_force_replaces_its_settings_alone() {
    let bench = Bench::new();
    let options = bench.unattended();
    let first = bench.settings().with_option("lease-max", "2h");
    bench.run_with(&words(&options), &first, &[], None).done();
    let before = bench.fleet();
    let second = bench
        .settings()
        .with_option("public-origin", "https://fleet.example.com");

    let ran = bench.run_with(&words(&options), &second, &[], None);
    assert!(
        ran.failure().contains("set up already"),
        "{}",
        ran.failure()
    );
    assert!(ran.failure().contains("--force"));
    assert_eq!(bench.file()["lease-max"], "2h");
    assert_eq!(bench.fleet(), before);

    // With --force it needs no administrator, and leaves the one there is.
    let ran = bench.run_with(&["--force", "--yes"], &second, &[], None);
    let out = ran.done();
    assert!(out.contains("exists already and stays as it is"), "{out}");
    assert!(out.contains("tether hub service restart"), "{out}");
    let file = bench.file();
    assert_eq!(file.len(), 1);
    assert_eq!(file["public-origin"], "https://fleet.example.com");
    let after = bench.fleet();
    assert_eq!(after.team, before.team);
    let copies = bench.copies();
    assert_eq!(copies.len(), 1);
    assert!(out.contains(&*copies[0].to_string_lossy()), "{out}");
    let copy = std::fs::read_to_string(&copies[0]).unwrap();
    assert!(copy.contains("\"2h\""), "{copy}");
    let mode = std::fs::metadata(&copies[0]).unwrap().permissions().mode();
    assert_eq!(mode & 0o777, 0o600);
}

#[test]
fn force_replaces_a_damaged_settings_file_and_keeps_it() {
    let bench = Bench::new();
    let state = StateDir::open(bench.state()).unwrap();
    std::fs::write(settings::path(state.path()), "{ not json").unwrap();
    let options = bench.unattended();
    let ran = bench.run_with(&words(&options), &bench.settings(), &[], None);
    assert!(ran.failure().contains("set up already"));
    // There was no administrator, so --force still needs one.
    let ran = bench.run_with(&["--force", "--yes"], &bench.settings(), &[], None);
    assert!(ran.failure().contains("--admin-email"));

    let mut forced = words(&options);
    forced.push("--force");
    let settings = bench.settings().with_option("lease-max", "2h");
    bench.run_with(&forced, &settings, &[], None).done();
    assert_eq!(bench.file()["lease-max"], "2h");
    assert!(bench.fleet().has_accounts());
    let copies = bench.copies();
    assert_eq!(copies.len(), 1);
    assert_eq!(std::fs::read_to_string(&copies[0]).unwrap(), "{ not json");
}

#[test]
fn a_settings_file_that_is_a_link_is_left_alone() {
    let bench = Bench::new();
    let state = StateDir::open(bench.state()).unwrap();
    let elsewhere = bench.folder.path().join("elsewhere.json");
    std::fs::write(&elsewhere, "{}").unwrap();
    std::os::unix::fs::symlink(&elsewhere, settings::path(state.path())).unwrap();
    let options = bench.unattended();
    let mut forced = words(&options);
    forced.push("--force");
    let ran = bench.run_with(&forced, &bench.settings(), &[], None);
    assert!(
        ran.failure().contains("not a regular file"),
        "{}",
        ran.failure()
    );
    assert_eq!(std::fs::read_to_string(&elsewhere).unwrap(), "{}");
    assert_eq!(
        std::fs::read_link(settings::path(state.path())).unwrap(),
        elsewhere
    );
    assert!(!state.path().join("hub.json").exists());
    assert!(!bench.unfinished());
    assert!(bench.copies().is_empty());
}

#[test]
fn macs_or_links_without_an_administrator_are_not_taken_over() {
    let bench = Bench::new();
    let state = StateDir::open(bench.state()).unwrap();
    state
        .update(|fleet| {
            fleet.hosts.push(HostRecord {
                device_tags: Default::default(),
                drain_agents: false,
                id: "studio".into(),
                name: "Studio".into(),
                token_hash: String::new(),
                created_at: 0,
            });
            Ok::<_, std::io::Error>(())
        })
        .unwrap();
    let options = bench.unattended();
    let ran = bench.run_with(&words(&options), &bench.settings(), &[], None);
    assert!(ran.failure().contains("set up already"));
    let mut forced = words(&options);
    forced.push("--force");
    let ran = bench.run_with(&forced, &bench.settings(), &[], None);
    assert!(
        ran.failure().contains("tether hub admin init --state-dir"),
        "{}",
        ran.failure()
    );
    assert!(!bench.fleet().has_accounts());
    assert!(bench.file().is_empty());
}

#[test]
fn a_full_disk_leaves_nothing_that_the_next_init_cannot_continue() {
    let bench = Bench::new();
    let options = bench.unattended();
    let settings = bench
        .settings()
        .with_option("public-origin", "https://fleet.example.com");
    {
        let _full = fail_writes(libc::ENOSPC);
        let ran = bench.run_with(&words(&options), &settings, &[], None);
        assert!(ran.failure().contains("disk"), "{}", ran.failure());
        assert!(ran.failure().contains("again and it continues"));
    }
    assert!(!bench.fleet().has_accounts());
    assert!(bench.file().is_empty());
    bench
        .run_with(&words(&options), &settings, &[], None)
        .done();
    assert!(bench.fleet().has_accounts());
}

#[test]
fn a_setup_that_was_stopped_after_the_administrator_continues_without_a_new_one() {
    let bench = Bench::new();
    let state = StateDir::open(bench.state()).unwrap();
    write_json(&state.path().join(MARKER), &"begun").unwrap();
    accounts::initialize(&state, "Administrator", EMAIL, PASSWORD).unwrap();
    let team = bench.fleet().team;
    // The settings that open the hub to others come after the administrator, so there are none.
    assert!(bench.file().is_empty());

    let settings = bench
        .settings()
        .with_option("public-origin", "https://fleet.example.com");
    let ran = bench.run_with(&["--yes"], &settings, &[], None);
    let out = ran.done();
    assert!(out.contains("did not finish"), "{out}");
    assert_eq!(bench.fleet().team, team);
    assert_eq!(bench.file().len(), 1);
    assert!(!bench.unfinished());
    // Once finished it is a hub like any other.
    let ran = bench.run_with(&["--yes"], &settings, &[], None);
    assert!(ran.failure().contains("set up already"));
}

#[test]
fn an_interrupted_lent_conversion_keeps_the_original_settings() {
    let bench = Bench::new();
    crate::lend::make(&bench.state(), 48_699).unwrap();
    let file = bench.file();
    let state = StateDir::open(bench.state()).unwrap();
    write_json(&state.path().join(MARKER), &"begun").unwrap();
    open_owner::set_up(&state, EMAIL, PASSWORD).unwrap();
    let team = bench.fleet().team;
    bench
        .run_with(&["--yes"], &bench.settings(), &[], None)
        .done();
    assert_eq!(bench.fleet().team, team);
    assert_eq!(bench.file(), file);
    assert_eq!(file["listen"], "127.0.0.1:48699");
    assert_eq!(file["lease-idle"], "15m");
    assert!(!bench.unfinished());
    assert!(bench.copies().is_empty());
}

#[test]
fn init_refuses_a_newer_database_before_creating_the_administrator() {
    let bench = Bench::new();
    let state = StateDir::open(bench.state()).unwrap();
    let path = state.path().join(crate::history::DATABASE_FILE);
    rusqlite::Connection::open(&path)
        .unwrap()
        .execute_batch("PRAGMA user_version=9999")
        .unwrap();
    let saved = std::fs::read(&path).unwrap();
    let ran = bench.run_with(&words(&bench.unattended()), &bench.settings(), &[], None);
    assert!(ran.failure().contains("newer version"), "{}", ran.failure());
    assert!(std::fs::read(&path).unwrap() == saved);
    assert!(!bench.unfinished());
    assert!(!state.path().join("hub.json").exists());
    assert!(!settings::path(state.path()).exists());
    assert!(bench.installed.borrow().is_empty());
}

#[test]
fn restore_preflight_checks_saved_files_before_setup() {
    for name in [
        "hub.json",
        "sessions.json",
        "launch-defaults.json",
        "sign-in-proxy.json",
        "device-pools.json",
        "review-hooks.json",
    ] {
        let bench = Bench::new();
        let state = StateDir::open(bench.state()).unwrap();
        let path = state.path().join(name);
        std::fs::write(&path, b"invalid").unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600)).unwrap();
        let ran = bench.run_with(&words(&bench.unattended()), &bench.settings(), &[], None);
        assert!(ran.failure().contains(name), "{}", ran.failure());
        assert_eq!(std::fs::read(&path).unwrap(), b"invalid");
        assert!(!bench.unfinished());
        assert!(!settings::path(state.path()).exists());
        if name != "hub.json" {
            assert!(!state.path().join("hub.json").exists());
        }
    }
}

#[test]
fn pool_preflight_before_setup_or_service_installation() {
    for service in [false, true] {
        if service && root() {
            continue;
        }
        let bench = Bench::new();
        let options = bench.unattended();
        let mut args = words(&options);
        if service {
            args.push("--service");
        }
        let settings = bench.settings().with_option("listen", free_address());
        let required = [("TETHER_HUB_REQUIRE_DEVICE_POOLS", "")];
        let ran = bench.run_with(&args, &settings, &required, None);
        assert!(
            ran.failure().contains("device-pools.json"),
            "{}",
            ran.failure()
        );
        assert!(!bench.state().exists());
        assert!(bench.installed.borrow().is_empty());

        let state = StateDir::open(bench.state()).unwrap();
        std::fs::write(state.path().join("device-pools.json"), "[]").unwrap();
        bench.run_with(&args, &settings, &required, None).done();
        assert!(state.path().join("hub.json").is_file());
        assert_eq!(bench.installed.borrow().len(), usize::from(service));
    }
}

#[test]
fn restore_preflight_keeps_a_dangling_review_hooks_link_for_repair() {
    let bench = Bench::new();
    let state = StateDir::open(bench.state()).unwrap();
    let hooks = state.path().join("review-hooks.json");
    std::os::unix::fs::symlink("unavailable", &hooks).unwrap();
    let ran = bench.run_with(&words(&bench.unattended()), &bench.settings(), &[], None);
    assert!(
        ran.failure().contains("review-hooks.json"),
        "{}",
        ran.failure()
    );
    assert_eq!(
        std::fs::read_link(&hooks).unwrap(),
        Path::new("unavailable")
    );
    assert!(!bench.unfinished());
    assert!(!state.path().join("hub.json").exists());
    assert!(!settings::path(state.path()).exists());
}

#[test]
fn restore_preflight_never_claims_a_hub_with_a_dangling_roster_link() {
    let bench = Bench::new();
    let state = StateDir::open(bench.state()).unwrap();
    let roster = state.path().join("hub.json");
    std::os::unix::fs::symlink("unavailable", &roster).unwrap();
    let ran = bench.run_with(&words(&bench.unattended()), &bench.settings(), &[], None);
    assert!(ran.failure().contains("hub.json"), "{}", ran.failure());
    assert_eq!(
        std::fs::read_link(&roster).unwrap(),
        Path::new("unavailable")
    );
    assert!(!bench.unfinished());
    assert!(!settings::path(state.path()).exists());
}

#[test]
fn setup_preflight_checks_saved_limits_without_the_current_shell() {
    for service in [false, true] {
        if service && root() {
            continue;
        }
        let bench = Bench::new();
        let options = bench.unattended();
        let mut args = words(&options);
        if service {
            args.push("--service");
        }
        let settings = bench
            .settings()
            .with_option("listen", free_address())
            .with_option("lease-default", "2h");
        let variables = [("TETHER_HUB_LEASE_MAX", "3h")];
        let ran = bench.run_with(&args, &settings, &variables, None);
        assert!(ran.failure().contains("lease-default"), "{}", ran.failure());
        assert!(!bench.state().exists());
        assert!(bench.installed.borrow().is_empty());

        let saved = settings.with_option("lease-max", "3h");
        bench.run_with(&args, &saved, &variables, None).done();
        assert_eq!(bench.file()["lease-default"], "2h");
        assert_eq!(bench.file()["lease-max"], "3h");
        assert!(bench.fleet().has_accounts());
        assert_eq!(bench.installed.borrow().len(), usize::from(service));
    }
}

#[test]
fn setup_preflight_checks_the_browser_page_before_assigning_the_owner() {
    for service in [false, true] {
        if service && root() {
            continue;
        }
        let bench = Bench::new();
        let options = bench.unattended();
        let mut args = words(&options);
        if service {
            args.push("--service");
        }
        let page = bench.folder.path().join("web");
        let settings = bench
            .settings()
            .with_option("listen", free_address())
            .with_option("web-root", page.to_str().unwrap());
        for reason in ["page folder", "index.html"] {
            let ran = bench.run_with(&args, &settings, &[], None);
            assert!(ran.failure().contains(reason), "{}", ran.failure());
            assert!(!bench.state().exists());
            assert!(bench.installed.borrow().is_empty());
            std::fs::create_dir_all(&page).unwrap();
        }
        std::fs::write(page.join("index.html"), "device page").unwrap();
        bench.run_with(&args, &settings, &[], None).done();
        assert!(bench.fleet().has_accounts());
        assert_eq!(bench.installed.borrow().len(), usize::from(service));
    }
}

#[test]
fn init_checks_the_mail_settings_before_creating_a_folder_or_service() {
    for service in [false, true] {
        if service && root() {
            continue;
        }
        let bench = Bench::new();
        let options = bench.unattended();
        let mut args = words(&options);
        if service {
            args.push("--service");
        }
        let settings = bench
            .settings()
            .with_option("listen", free_address())
            .with_option("public-origin", "https://fleet.example.com");
        let invalid = [("TETHER_HUB_SMTP_HOST", "relay.example.test")];
        let ran = bench.run_with(&args, &settings, &invalid, None);
        assert!(ran.failure().contains("SMTP"), "{}", ran.failure());
        assert!(!bench.state().exists());
        assert!(bench.installed.borrow().is_empty());
    }
}

#[test]
fn a_service_variable_cannot_override_the_setup_plan() {
    if root() {
        return;
    }
    let bench = Bench::new();
    let options = bench.unattended();
    let mut args = words(&options);
    args.push("--service");
    let public = "https://fleet.example.test";
    let page = tempfile::tempdir().unwrap();
    std::fs::write(page.path().join("index.html"), "device page").unwrap();
    let web = page.path().to_str().unwrap();
    let settings = bench
        .settings()
        .with_option("listen", free_address())
        .with_option("public-origin", public)
        .with_option("lease-max", "2h")
        .with_option("web-root", web);
    for (name, value) in [
        ("TETHER_HUB_PUBLIC_ORIGIN", "invalid-origin-test-marker"),
        ("TETHER_HUB_PUBLIC_ORIGIN", "https://other.example.test"),
        ("TETHER_HUB_LEASE_MAX", "3h"),
    ] {
        let ran = bench.run_with(&args, &settings, &[(name, value)], None);
        let why = ran.failure();
        assert!(why.contains(name) && why.contains(NOTHING), "{why}");
        assert!(!why.contains(value));
        assert!(!bench.state().exists());
        assert!(bench.installed.borrow().is_empty());
    }

    let same = [
        ("TETHER_HUB_PUBLIC_ORIGIN", public),
        ("TETHER_HUB_LEASE_MAX", "2h"),
        ("TETHER_HUB_WEB_ROOT", web),
        ("TETHER_HUB_USAGE_DAYS", "10"),
    ];
    bench.run_with(&args, &settings, &same, None).done();
    assert_eq!(bench.installed.borrow().len(), 1);
    assert_eq!(bench.file()["public-origin"], public);
    assert!(!bench.file().contains_key("usage-days"));
}

#[test]
fn service_variables_are_checked_again_before_writing() {
    if root() {
        return;
    }
    let bench = Bench::new();
    let mut options = bench.unattended();
    options.push("--service".into());
    let settings = bench
        .settings()
        .with_option("listen", free_address())
        .with_option("lease-max", "2h");
    let front = Front {
        program: "tether hub",
        joins: false,
        install: &|_| panic!("no service"),
    };
    let displayed = std::cell::Cell::new(false);
    struct Show<'a>(&'a std::cell::Cell<bool>);
    impl Write for Show<'_> {
        fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
            Ok(bytes.len())
        }
        fn flush(&mut self) -> std::io::Result<()> {
            self.0.set(true);
            Ok(())
        }
    }
    for (name, value) in [
        ("TETHER_HUB_LEASE_MAX", "3h"),
        ("TETHER_HUB_REQUIRE_DEVICE_POOLS", ""),
    ] {
        displayed.set(false);
        let variable = |key: &str| (displayed.get() && key == name).then(|| value.into());
        let refusal = run_with(
            &Init::parse(&options).unwrap(),
            &settings,
            &front,
            &variable,
            None,
            &mut Show(&displayed),
        )
        .unwrap_err();
        assert!(refusal.message().contains(name));
        assert!(!bench.state().exists());
    }
}

#[test]
fn ordinary_init_keeps_its_option_over_a_shell_variable() {
    let bench = Bench::new();
    let settings = bench.settings().with_option("lease-max", "2h");
    let variables = [("TETHER_HUB_LEASE_MAX", "3h")];
    bench
        .run_with(&words(&bench.unattended()), &settings, &variables, None)
        .done();
    assert_eq!(bench.file()["lease-max"], "2h");
    assert!(bench.installed.borrow().is_empty());
}

#[test]
fn force_does_not_overwrite_settings_replaced_during_confirmation() {
    let bench = Bench::new();
    let state = StateDir::open(bench.state()).unwrap();
    let save = |limit: &str| {
        settings::update(&state, |values| {
            values.insert("lease-max".into(), limit.into());
            Ok(())
        })
        .unwrap();
    };
    save("2h");
    let mut options = bench.unattended();
    options.push("--force".into());
    let front = Front {
        program: "tether hub",
        joins: false,
        install: &|_| panic!("no service"),
    };
    let plan = decide(
        &Init::parse(&options).unwrap(),
        &bench.settings(),
        &front,
        &|_| None,
        false,
        &mut Nobody,
        "",
    )
    .unwrap();
    save("3h");
    let refusal = plan.apply(&mut Vec::new()).unwrap_err();
    assert!(refusal.contains("changed"), "{refusal}");
    assert_eq!(bench.file()["lease-max"], "3h");
    assert!(!bench.unfinished());
    assert!(!bench.state().join("hub.json").exists());
    assert!(bench.copies().is_empty());
}

#[test]
fn a_setup_that_was_stopped_after_the_settings_keeps_no_second_copy() {
    let bench = Bench::new();
    let options = bench.unattended();
    let settings = bench.settings().with_option("lease-max", "2h");
    bench
        .run_with(&words(&options), &settings, &[], None)
        .done();
    write_json(&bench.state().join(MARKER), &"begun").unwrap();
    bench.run_with(&["--yes"], &settings, &[], None).done();
    assert!(bench.copies().is_empty());
    assert!(!bench.unfinished());
}

#[test]
fn the_service_is_installed_last_and_its_failure_does_not_undo_the_setup() {
    if root() {
        return;
    }
    let mut bench = Bench::new();
    let options = bench.unattended();
    let mut with_service = words(&options);
    with_service.extend(["--service", "--join"]);
    let address = free_address();
    let settings = bench.settings().with_option("listen", &*address);
    let folder = bench.state().to_string_lossy().into_owned();
    bench.install_status = 1;
    let ran = bench.run_with(&with_service, &settings, &[], None);
    assert!(
        ran.failure().contains(&format!(
            "tether hub service install --join --state-dir {}",
            quoted(&folder)
        )),
        "{}",
        ran.failure()
    );
    assert_eq!(
        *bench.installed.borrow(),
        [["install", "--join", "--state-dir", folder.as_str()].map(str::to_owned)]
    );
    assert!(bench.fleet().has_accounts() && !bench.unfinished());
    assert_eq!(bench.file()["listen"], address);
}

#[test]
fn service_activation_refuses_port_zero_before_assigning_an_administrator() {
    if root() {
        return;
    }
    for from_shell in [false, true] {
        let bench = Bench::new();
        let mut options = bench.unattended();
        options.push("--service".into());
        let mut settings = bench.settings();
        let mut variables = Vec::new();
        if from_shell {
            variables.push(("TETHER_HUB_LISTEN", "0"));
        } else {
            settings = settings.with_option("listen", "127.0.0.1:0");
        }
        let ran = bench.run_with(&words(&options), &settings, &variables, None);
        assert!(ran.failure().contains("--listen"), "{}", ran.failure());
        assert!(ran.failure().contains(NOTHING));
        assert!(!bench.state().exists());
        assert!(bench.installed.borrow().is_empty());
    }
}

#[test]
fn service_setup_respects_the_folder_claim_even_without_a_status_socket() {
    if root() {
        return;
    }
    let bench = Bench::new();
    let folder = bench.folder.path().join("long".repeat(30));
    let state = StateDir::open(&folder).unwrap();
    let settings = bench
        .settings()
        .with_option("state-dir", folder.to_string_lossy())
        .with_option("listen", free_address());
    let mut options = bench.unattended();
    options.push("--service".into());
    let run = || bench.run_with(&words(&options), &settings, &[], None);
    let front = Front {
        program: "tether hub",
        joins: false,
        install: &|_| panic!("no service"),
    };
    let plan = decide(
        &Init::parse(&options).unwrap(),
        &settings,
        &front,
        &|_| None,
        false,
        &mut Nobody,
        "",
    )
    .unwrap();
    let claim = crate::status::claim(state.path()).unwrap();
    // A hub may also take the folder while the operator confirms the plan.
    assert!(plan.apply(&mut Vec::new()).is_err());
    let refused = run();
    assert!(
        refused.failure().contains("state folder"),
        "{}",
        refused.failure()
    );
    for name in ["hub.json", FILE, MARKER] {
        assert!(!folder.join(name).exists());
    }
    assert!(bench.installed.borrow().is_empty());
    drop(claim);
    run().done();
    assert!(state.load().unwrap().has_accounts());
    assert_eq!(bench.installed.borrow().len(), 1);
}

#[test]
fn a_service_that_could_not_start_is_refused_before_anything_is_written() {
    if root() {
        return;
    }
    let bench = Bench::new();
    let options = bench.unattended();
    let mut with_service = words(&options);
    with_service.push("--service");

    let taken = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let settings = bench
        .settings()
        .with_option("listen", taken.local_addr().unwrap().to_string());
    let ran = bench.run_with(&with_service, &settings, &[], None);
    assert!(ran.failure().contains("answers on"), "{}", ran.failure());

    let settings = bench.settings().with_option("listen", free_address());
    let secret = [("TETHER_HUB_ADMIN_PASSWORD", PASSWORD)];
    let ran = bench.run_with(&with_service, &settings, &secret, None);
    assert!(ran.failure().contains("TETHER_HUB_ADMIN_PASSWORD"));
    assert!(!ran.failure().contains(PASSWORD));

    let settings = settings
        .with_option("https", "127.0.0.1")
        .with_option("public-origin", "https://fleet.example.com");
    let ran = bench.run_with(&with_service, &settings, &[], None);
    // Not the import itself: it needs the state folder, which is not there yet.
    assert!(
        ran.failure().contains("without --service"),
        "{}",
        ran.failure()
    );
    assert!(!bench.state().exists());
    assert!(bench.installed.borrow().is_empty());
}

#[test]
fn https_of_its_own_asks_for_its_certificate_first_in_the_next_steps() {
    let bench = Bench::new();
    // A public address, a certificate of one's own, an IP that is not private, the IP, no
    // lending, the administrator; a service is not offered yet.
    let answers = [
        "3",
        "https://fleet.example.com",
        "2",
        "192.0.2.4",
        "127.0.0.1",
        "n",
        EMAIL,
        PASSWORD,
        PASSWORD,
        "y",
    ];
    let ran = bench.run(&[], &answers);
    let out = ran.done();
    assert_eq!(ran.unread, 0);
    assert!(
        ran.shown
            .iter()
            .any(|text| text.contains("once it has its certificate"))
    );
    let import = out
        .find("tether hub access import <chain.pem> <key.pem> --public-origin https://fleet.example.com")
        .unwrap();
    assert!(import < out.find("tether hub serve").unwrap(), "{out}");
    assert_eq!(bench.file()["https"], "127.0.0.1");
}

#[test]
fn this_network_is_served_over_https_with_the_address_offered_in_brackets() {
    let bench = Bench::new();
    let answers = [
        "2",
        "127.0.0.1",
        "", // the address offered
        "n",
        EMAIL,
        PASSWORD,
        PASSWORD,
        "y",
    ];
    let ran = bench.run(&[], &answers);
    ran.done();
    assert_eq!(ran.unread, 0);
    assert!(
        ran.shown
            .iter()
            .any(|text| text.ends_with("on this network [https://127.0.0.1:8443]: ")),
        "{:?}",
        ran.shown
    );
    assert_eq!(bench.file()["https"], "127.0.0.1");
    assert_eq!(bench.file()["public-origin"], "https://127.0.0.1:8443");
}

/// A certificate that is renewed by itself is no setting: the next steps name its commands, in
/// the order from the check that contacts nobody to the real request, and the daily renewal.
#[test]
fn a_renewed_certificate_names_its_commands_and_writes_no_setting_of_its_own() {
    for answers in [
        &["3", "https://fleet.example.com", "3", "127.0.0.1"][..],
        &["2", "127.0.0.1", "https://fleet.example.com", "2"],
    ] {
        let bench = Bench::new();
        let mut answers = answers.to_vec();
        answers.extend(["n", EMAIL, PASSWORD, PASSWORD, "y"]);
        let ran = bench.run(&[], &answers);
        let out = ran.done();
        assert_eq!(ran.unread, 0);
        let mut from = 0;
        for step in [
            "access dns-check <dns.json> --public-origin https://fleet.example.com --state-dir",
            "access issue --staging <dns.json>",
            "access issue <dns.json>",
            "tether hub serve",
            "access renew <dns.json>",
            "host add <name>",
        ] {
            let at = out[from..].find(step);
            from += at.unwrap_or_else(|| panic!("{step}: {out}"));
        }
        assert!(!out.contains("access import"), "{out}");
        assert_eq!(
            bench.file().into_keys().collect::<Vec<_>>(),
            ["https", "public-origin"]
        );
    }
}

#[test]
fn an_ip_address_is_offered_no_certificate_that_is_renewed_by_itself() {
    let bench = Bench::new();
    let answers = [
        "3",
        "https://192.0.2.4",
        "3", // needs a name
        "2",
        "127.0.0.1",
        "n",
        EMAIL,
        PASSWORD,
        PASSWORD,
        "y",
    ];
    let ran = bench.run(&[], &answers);
    assert!(ran.done().contains("access import"));
    assert_eq!(ran.unread, 0);
    assert!(ran.shown.iter().any(|text| text.contains("is for a name")));
}

#[test]
fn a_tunnel_without_its_file_is_left_to_the_next_steps() {
    let bench = Bench::new();
    let answers = [
        "3",
        "https://fleet.example.com",
        "4",
        "/nowhere/tunnel.json", // the hub would refuse it
        "",
        "n",
        "n",
        EMAIL,
        PASSWORD,
        PASSWORD,
        "y",
    ];
    let ran = bench.run(&[], &answers);
    let out = ran.done();
    assert_eq!(ran.unread, 0);
    let check = out
        .find("access tunnel-check <tunnel.json> --public-origin https://fleet.example.com")
        .unwrap();
    let set = out.find("config set tunnel <tunnel.json>").unwrap();
    assert!(check < set && set < out.find("tether hub serve").unwrap());
    assert_eq!(
        bench.file().into_keys().collect::<Vec<_>>(),
        ["public-origin"]
    );
}

#[test]
fn a_tunnel_file_the_hub_can_read_becomes_its_setting() {
    let bench = Bench::new();
    let private = |name: &str, text: &str| {
        let path = bench.folder.path().canonicalize().unwrap().join(name);
        std::fs::write(&path, text).unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600)).unwrap();
        path.to_string_lossy().into_owned()
    };
    let file = private(
        "tunnel.json",
        &serde_json::json!({
            "host": "edge.example.com",
            "user": "tether-tunnel",
            "identity_file": private("key", "made up"),
            "known_hosts_file": private("known", "edge.example.com ssh-ed25519 AAAA\n"),
            "remote_port": 39002
        })
        .to_string(),
    );
    let answers = [
        "3",
        "https://fleet.example.com",
        "4",
        &file,
        "n",
        "n",
        EMAIL,
        PASSWORD,
        PASSWORD,
        "y",
    ];
    let ran = bench.run(&[], &answers);
    let out = ran.done();
    assert_eq!(ran.unread, 0);
    assert_eq!(bench.file()["tunnel"], file);
    assert!(out.contains("access tunnel-check /"), "{out}");
    assert!(!out.contains("config set tunnel"), "{out}");
}

#[test]
fn only_a_program_that_can_join_this_mac_offers_it() {
    let mut bench = Bench::new();
    bench.joins = false;
    let ran = bench.run(&["--join"], &[]);
    assert!(ran.failure().contains("tether hub init --join"));
    let ran = bench.run(&[], &["", "n", EMAIL, PASSWORD, PASSWORD, "y"]);
    let out = ran.done();
    assert!(!out.contains("This Mac"), "{out}");
    assert!(
        !ran.shown
            .iter()
            .any(|text| text.contains("lend its devices"))
    );
}

/// `tether lend` makes a hub with an owner nobody can sign in as. `init` is how that owner gets an
/// address and a password, and how the hub is opened to others.
#[test]
fn the_hub_that_lending_made_is_completed_without_force_and_goes_on() {
    let bench = Bench::new();
    crate::lend::make(&bench.state(), 48_699).unwrap();
    let (mac, _) = crate::lend::add_slot(&bench.state(), "Test Mac", 1).unwrap();
    let (token, _) = crate::lend::add_access(&bench.state(), "tether lend")
        .unwrap()
        .unwrap();

    // Without a terminal it still asks for the administrator it needs.
    let ran = bench.run_with(&["--yes"], &bench.settings(), &[], None);
    assert!(ran.failure().contains("--admin-email"), "{}", ran.failure());

    let options = bench.unattended();
    let settings = bench
        .settings()
        .with_option("public-origin", "https://fleet.example.com");
    let ran = bench.run_with(&words(&options), &settings, &[], None);
    let out = ran.done();
    assert!(out.contains("service restart"), "{out}");
    let fleet = bench.fleet();
    assert!(!open_owner::awaits_administrator(&fleet));
    assert_eq!(fleet.hosts[0].id, mac);
    assert_eq!(fleet.team.listed_tokens()[0].id, token);
    let file = bench.file();
    assert_eq!(file["public-origin"], "https://fleet.example.com");
    assert_eq!(file["listen"], "127.0.0.1:48699");
    assert_eq!(file["lease-idle"], "15m");
    // From now on it is a hub like any other.
    let ran = bench.run_with(&["--yes"], &settings, &[], None);
    assert!(ran.failure().contains("set up already"));
}
