//! `tether join` from end to end in a private folder: the files are real, and the service manager,
//! the hub's answer and the person are stand-ins.

use std::cell::{Cell, RefCell};
use std::ffi::OsString;
use std::os::unix::fs::PermissionsExt;
use std::os::unix::net::UnixListener;
use std::path::PathBuf;

use tether_service::manager::fake::Fake;

use super::devices::Device;
use super::*;

const LINK: &str = "https://fleet.example.com/join-mac#first-secret";
const HUB: &str = "https://fleet.example.com";

struct Bench {
    root: tempfile::TempDir,
    system: Fake,
    /// The secrets that were exchanged.
    exchanged: RefCell<Vec<String>>,
    /// What the hub refuses the next link with.
    refusal: Cell<Option<&'static str>>,
    joined: Cell<bool>,
    /// Whether a service with new options is refused.
    broken: Cell<bool>,
    /// What a person does with the menu; None when nobody is here.
    keys: RefCell<Option<Vec<u8>>>,
    /// The menu as it was shown.
    shown: RefCell<Vec<String>>,
    pasted: RefCell<Option<String>>,
    confirms: Cell<bool>,
    served: RefCell<Vec<String>>,
}

impl Person for Bench {
    fn here(&self) -> bool {
        self.keys.borrow().is_some()
    }

    fn link(&self) -> Option<String> {
        self.pasted.borrow().clone()
    }

    fn choose(&self, mut menu: Menu) -> Result<Option<Menu>, String> {
        let mut next = menu.clone();
        next.press(b"a\r");
        *self.shown.borrow_mut() = [menu.lines(40, 100), next.lines(40, 100)].concat();
        let step = menu.press(self.keys.borrow().as_ref().unwrap());
        assert_ne!(step, menu::Step::Stay, "the keys leave the menu open");
        Ok((step == menu::Step::Done).then_some(menu))
    }

    fn confirm(&self, _: &str, _: &str) -> Option<bool> {
        self.here().then(|| self.confirms.get())
    }
}

impl Bench {
    fn new() -> Self {
        let root = tempfile::tempdir().unwrap();
        let program = root.path().join("bin/tether");
        std::fs::create_dir_all(program.parent().unwrap()).unwrap();
        std::fs::create_dir_all(root.path().join("home")).unwrap();
        std::fs::write(&program, "#!/bin/sh\n").unwrap();
        std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o755)).unwrap();
        Self {
            root,
            system: Fake::new(),
            exchanged: RefCell::default(),
            refusal: Cell::new(None),
            joined: Cell::new(true),
            broken: Cell::default(),
            keys: RefCell::default(),
            shown: RefCell::default(),
            pasted: RefCell::default(),
            confirms: Cell::new(true),
            served: RefCell::default(),
        }
    }

    fn typing(keys: &str) -> Self {
        let bench = Self::new();
        bench.press(keys);
        bench
    }

    fn press(&self, keys: &str) {
        *self.keys.borrow_mut() = Some(keys.as_bytes().to_vec());
    }

    fn home(&self) -> Home {
        Home {
            home: self.root.path().join("home"),
            config_home: None,
            state_home: None,
        }
    }

    fn folder(&self) -> Folder {
        Folder::of(&self.home())
    }

    fn record(&self) -> Option<Record> {
        Record::load(&self.folder()).unwrap()
    }

    fn token(&self) -> String {
        std::fs::read_to_string(self.folder().token()).unwrap()
    }

    fn with<T>(&self, with: impl FnOnce(&World) -> T) -> T {
        let prepare = |_: Kind, options: &[String], _: &Situation| {
            if self.broken.get() {
                return Err(Problem::Failed("No.".into()));
            }
            let mut arguments = vec!["serve".to_owned()];
            arguments.extend(options.iter().cloned());
            Ok(Prepared {
                program: self.root.path().join("bin/tether"),
                arguments,
                what: "this Mac".into(),
                ready: Box::new(|| Ok(())),
                notes: Vec::new(),
                state: service::option(options, "--state-dir").map(PathBuf::from),
                default_state: Some(self.home().default_mac_state()),
                goal: None,
                started_by: None,
                occupied: Box::new(|| None),
            })
        };
        let find = || Found {
            devices: [
                ("A001", "Test iPhone", "iOS 27.1"),
                ("A002", "Test iPad", "iOS 27.1"),
                ("Test_Pixel", "Test Pixel", "Android"),
            ]
            .map(|(id, name, system)| Device {
                id: id.into(),
                name: name.into(),
                system: system.into(),
            })
            .into(),
            notes: Vec::new(),
        };
        let exchange = |link: &Link| {
            assert_eq!(link.origin, HUB);
            if let Some(refusal) = self.refusal.take() {
                return Err(refusal.to_owned());
            }
            let mut exchanged = self.exchanged.borrow_mut();
            exchanged.push(link.secret.clone());
            let number = exchanged.len();
            Ok(Joined {
                id: format!("mac-{number}"),
                name: format!("Mac {number}"),
                token: format!("thub_host_{number}"),
            })
        };
        let serve = |options: &[String]| {
            *self.served.borrow_mut() = options.to_vec();
            failed("served")
        };
        with(&World {
            folder: self.folder(),
            context: Context {
                platform: Platform::Launchd,
                home: self.home(),
                identity: Identity::release(),
                system: &self.system,
                user: "someone".into(),
                command: "tether service".into(),
            },
            prepare: &prepare,
            names: vec!["TETHER_SERVE_OFFER".into(), "TETHER_HUB_TOKEN".into()],
            variable: &|name| {
                ["TETHER_SERVE_OFFER", "TETHER_HUB_TOKEN"]
                    .contains(&name)
                    .then(|| "from-the-shell".into())
            },
            find: &find,
            exchange: &exchange,
            has_joined: &|_, _, _| self.joined.get(),
            person: self,
            serve: &serve,
            syncs_pasteboard: false,
        })
    }

    fn join(&self, request: Request) -> Result<i32, Failure> {
        self.with(|world| world.join(&request, false))
    }

    fn unit(&self) -> Option<String> {
        self.with(|world| std::fs::read_to_string(world.context.unit_path(&world.service())).ok())
    }

    fn runs(&self) -> bool {
        self.with(|world| world.state() == State::Running)
    }
}

fn with_link() -> Request {
    Request {
        link: Some(LINK.into()),
        ..Request::default()
    }
}

#[test]
fn a_link_and_a_tick_put_a_mac_in_a_fleet() {
    // Down to the iPad, tick it, go on.
    let bench = Bench::typing("j \r\r");
    assert_eq!(bench.join(with_link()).unwrap(), exit::OK);
    let shown = bench.shown.borrow().join("\n");
    for told in [
        "❯ [ ] Test iPhone",
        "[ ] Agents can control",
        "[x] Start by itself",
    ] {
        assert!(shown.contains(told), "{told}: {shown}");
    }
    let record = bench.record().unwrap();
    assert_eq!((&*record.hub, &*record.name), (HUB, "Mac 1"));
    assert_eq!(record.choice.devices, ["A002"]);
    assert_eq!(bench.token(), "thub_host_1");
    assert_eq!(files::inspect(&bench.folder().token(), false), None);
    assert!(bench.runs());

    let unit = bench.unit().unwrap();
    assert!(
        unit.contains("A002") && unit.contains("--no-real-devices"),
        "{unit}"
    );
    assert!(!unit.contains("--fleet-agent-access"), "{unit}");
    for secret in ["thub_host_1", "first-secret", "from-the-shell"] {
        assert!(!unit.contains(secret), "{secret}: {unit}");
    }
}

#[test]
fn joining_again_changes_the_same_mac() {
    let bench = Bench::typing(" \r\r");
    bench.join(with_link()).unwrap();
    // Also the iPad, and agents.
    bench.press("j \r \r");
    bench.join(Request::default()).unwrap();
    assert!(bench.shown.borrow().join("\n").contains("[x] Test iPhone"));
    let record = bench.record().unwrap();
    assert_eq!(record.choice.devices, ["A001", "A002"]);
    assert!(record.choice.allowed == ["agents"]);
    assert_eq!(
        (record.id.as_str(), bench.token().as_str()),
        ("mac-1", "thub_host_1")
    );
    assert!(bench.unit().unwrap().contains("--fleet-agent-access"));

    // Another link of the same fleet makes no second Mac while this one is joined.
    bench.press("\r\r");
    bench.join(with_link()).unwrap();
    assert_eq!(bench.exchanged.borrow().len(), 1);
    // Once the hub does not take it any more, the link gives it a new entry.
    bench.joined.set(false);
    bench.join(with_link()).unwrap();
    assert_eq!(bench.token(), "thub_host_2");
    assert_eq!(bench.record().unwrap().choice, record.choice);

    let other = Request {
        link: Some("https://other.example.com/join-mac#secret".into()),
        ..Request::default()
    };
    let refused = bench.join(other).unwrap_err();
    assert!(
        refused.message.contains("tether join leave"),
        "{}",
        refused.message
    );
}

#[test]
fn a_link_is_not_used_up_before_the_devices_are_chosen() {
    let bench = Bench::typing(" q");
    assert_eq!(bench.join(with_link()).unwrap(), exit::OK);
    assert!(bench.exchanged.borrow().is_empty());
    assert!(!bench.folder().0.exists());

    bench.press(" \r\r");
    bench.refusal.set(Some("This link does not work any more."));
    let refused = bench.join(with_link()).unwrap_err();
    assert!(
        refused.message.contains("does not work"),
        "{}",
        refused.message
    );
    assert!(!bench.folder().0.exists());
    assert!(!bench.runs());
}

#[test]
fn a_refused_link_leaves_the_mac_as_it_was() {
    let bench = Bench::typing(" \r\r");
    bench.join(with_link()).unwrap();
    let before = bench.record();
    bench.joined.set(false);
    bench.refusal.set(Some("No."));
    bench.press("j \r\r");
    assert!(bench.join(with_link()).is_err());
    assert_eq!(
        (bench.record(), bench.token().as_str()),
        (before, "thub_host_1")
    );
}

#[test]
fn a_mac_that_stays_as_it_is_is_not_started_anew() {
    let bench = Bench::typing(" \r\r");
    bench.join(with_link()).unwrap();
    // A start would fail now.
    bench.broken.set(true);
    bench.press("\r\r");
    assert_eq!(bench.join(with_link()).unwrap(), exit::OK);
    bench.joined.set(false);
    assert!(bench.join(Request::default()).is_err());
}

#[test]
fn a_change_that_does_not_come_up_is_not_told_as_made() {
    let bench = Bench::typing(" \r\r");
    let allowing = Request {
        allow: Some("installs".into()),
        ..with_link()
    };
    bench.join(allowing).unwrap();
    bench.press("\r\r");
    bench.broken.set(true);
    let nothing = Request {
        allow: Some("none".into()),
        ..Request::default()
    };
    assert!(bench.join(nothing.clone()).is_err());
    assert_eq!(bench.record().unwrap().choice.allowed, ["installs"]);
    assert!(bench.unit().unwrap().contains("install_app"));

    bench.broken.set(false);
    bench.join(nothing).unwrap();
    assert!(bench.record().unwrap().choice.allowed.is_empty());
    assert!(!bench.unit().unwrap().contains("install_app"));
}

#[test]
fn the_whole_command_can_be_pasted() {
    let bench = Bench::typing(" \r\r");
    *bench.pasted.borrow_mut() = Some(format!("tether join '{LINK}'"));
    bench.join(Request::default()).unwrap();
    assert_eq!(*bench.exchanged.borrow(), ["first-secret"]);

    for (pasted, told) in [("", "Add Mac"), ("https://example.com", "whole command")] {
        let bench = Bench::typing(" \r\r");
        *bench.pasted.borrow_mut() = Some(pasted.into());
        let refused = bench.join(Request::default()).unwrap_err();
        assert_eq!(refused.code, exit::USAGE);
        assert!(refused.message.contains(told), "{}", refused.message);
    }
}

#[test]
fn a_script_says_everything_in_options() {
    let bench = Bench::new();
    let refused = bench.join(with_link()).unwrap_err();
    assert!(refused.message.contains("--yes"), "{}", refused.message);
    let request = Request {
        yes: true,
        ..with_link()
    };
    let refused = bench.join(request.clone()).unwrap_err();
    assert!(refused.message.contains("--devices"), "{}", refused.message);
    let named = |names: &str| Request {
        devices: Some(names.into()),
        ..request.clone()
    };
    assert!(bench.join(named("Test Fold")).is_err());
    assert!(bench.exchanged.borrow().is_empty());

    bench.join(named("test pixel")).unwrap();
    assert_eq!(bench.record().unwrap().choice.devices, ["Test_Pixel"]);
    let all = Request {
        link: None,
        allow: Some("agents".into()),
        ..named("all")
    };
    bench.join(all).unwrap();
    let choice = bench.record().unwrap().choice;
    assert!(choice.devices.is_empty() && choice.allowed == ["agents"] && choice.at_login);
    // A person who only looks at the list keeps "all".
    bench.press("\r\r");
    bench.join(Request::default()).unwrap();
    assert_eq!(bench.record().unwrap().choice, choice);
}

#[test]
fn it_can_run_in_a_terminal_instead() {
    let bench = Bench::typing(" \r\r");
    bench.join(with_link()).unwrap();
    bench.press("\r\r");
    let served = bench
        .join(Request {
            foreground: true,
            ..Request::default()
        })
        .unwrap_err();
    assert_eq!(served.message, "served");
    assert!(!bench.runs(), "both would use one socket");
    assert_eq!(bench.unit(), None);
    assert!(bench.served.borrow().contains(&"A001".to_owned()));

    // While it runs there, nothing changes under it.
    let _socket = UnixListener::bind(bench.folder().socket()).unwrap();
    let refused = bench.join(Request::default()).unwrap_err();
    assert!(refused.message.contains("Control-C"), "{}", refused.message);
    let refused = bench.with(|world| world.leave(true, false)).unwrap_err();
    assert!(refused.message.contains("Control-C"), "{}", refused.message);
}

#[test]
fn leaving_deletes_the_token_and_the_service() {
    let bench = Bench::typing(" \r\r");
    bench.join(with_link()).unwrap();
    assert_eq!(bench.with(|world| world.status(false)).unwrap(), exit::OK);
    bench.joined.set(false);
    assert_eq!(
        bench.with(|world| world.status(true)).unwrap(),
        exit::FAILED
    );

    bench.confirms.set(false);
    bench.with(|world| world.leave(false, false)).unwrap();
    assert!(bench.runs());
    bench.confirms.set(true);
    bench.with(|world| world.leave(false, false)).unwrap();
    assert!(!bench.runs());
    assert_eq!(bench.unit(), None);
    assert!(!bench.folder().0.exists());
    assert_eq!(
        bench.with(|world| world.leave(true, false)).unwrap(),
        exit::OK
    );
    assert_eq!(bench.with(|world| world.status(true)).unwrap(), exit::OK);
}

#[test]
fn the_hubs_answer_is_checked() {
    let good = json!({"host": {"id": "studio", "name": "Studio"}, "token": "thub_host_x"});
    assert_eq!(
        joined(200, &good, HUB).unwrap_or_else(|e| panic!("{e}")).id,
        "studio"
    );
    let mut bad = good.clone();
    bad["host"]["name"] = "a\x1b[2J".into();
    for (status, answer, told) in [
        (200, bad, "Update tether"),
        (200, json!({}), "Update tether"),
        (404, Value::Null, "--hub-token-file"),
        (403, json!({"error": "Used\x07 up."}), "Used up."),
        (502, Value::Null, "502"),
    ] {
        let Err(said) = joined(status, &answer, HUB) else {
            panic!("{told}: taken");
        };
        assert!(said.contains(told), "{said}");
    }
}

#[test]
fn a_mac_in_this_terminal_takes_no_settings_from_the_shell() {
    let names = [
        "PATH",
        "ANDROID_HOME",
        "TETHER_SERVE_DEVICE_SOUND",
        "TETHER_SERVE_COMPONENT_INSTALLS",
        "TETHER_HUB_TOKEN",
    ];
    let options = ["--offer".to_owned(), "A001".to_owned()];
    let names = names.into_iter().map(OsString::from);
    let command = serve_command(Path::new("/opt/tether"), &options, names);
    assert!(command.get_args().eq(["serve", "--offer", "A001"]));
    let removed: Vec<_> = command.get_envs().collect();
    for name in [
        "TETHER_SERVE_DEVICE_SOUND",
        "TETHER_SERVE_COMPONENT_INSTALLS",
        "TETHER_HUB_TOKEN",
    ] {
        assert!(removed.contains(&(name.as_ref(), None)), "{name}");
    }
    assert_eq!(removed.len(), 3, "{removed:?}");
}
