//! `tether lend` from end to end in private folders: the hub's files are real, the service
//! manager is a stand-in, and so are the answers of `tether-fleet worker` and of the running hub.

use std::cell::{Cell, RefCell};
use std::os::unix::fs::PermissionsExt;
use std::path::PathBuf;

use tether_service::Kind;
use tether_service::Service;
use tether_service::command::{Prepared, Problem, Situation};
use tether_service::manager::fake::Fake;

use super::*;

/// What a person has on their Mac already. Nothing here may touch it.
const OWN: [&str; 3] = [
    "Library/Developer/CoreSimulator/Devices/00000000-0000-0000-0000-00000000A001/device.plist",
    ".android/avd/Mine.avd/config.ini",
    ".android/adbkey",
];

struct Bench {
    root: tempfile::TempDir,
    system: Fake,
    port: u16,
    /// The verbs of `tether-fleet worker` that were run.
    worked: RefCell<Vec<String>>,
    /// What the workers wait for, and how many slots do not open.
    waiting_for: Cell<Option<&'static str>>,
    unopened: Cell<usize>,
    held: Cell<usize>,
    /// Whether a hub runs that no service started.
    hub_in_a_terminal: Cell<bool>,
    /// The tokens the catalog was asked with.
    asked_with: RefCell<Vec<String>>,
}

impl Bench {
    fn new() -> Self {
        let root = tempfile::tempdir().unwrap();
        for own in OWN {
            let path = root.path().join("home").join(own);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, own).unwrap();
        }
        let program = root.path().join("bin/tether");
        std::fs::create_dir_all(program.parent().unwrap()).unwrap();
        std::fs::write(&program, "#!/bin/sh\n").unwrap();
        std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o755)).unwrap();
        let free = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        Self {
            root,
            system: Fake::new(),
            port: free.local_addr().unwrap().port(),
            worked: RefCell::default(),
            waiting_for: Cell::new(None),
            unopened: Cell::new(0),
            held: Cell::new(0),
            hub_in_a_terminal: Cell::new(false),
            asked_with: RefCell::default(),
        }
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

    fn hub(&self) -> PathBuf {
        self.home().default_hub_state()
    }

    fn saved(&self) -> Saved {
        Saved::at(self.home().home.join(".config/tether"))
    }

    fn origin(&self) -> String {
        format!("http://127.0.0.1:{}", self.port)
    }

    fn id(kind: Kind) -> String {
        Service::new(kind, None).label(&Identity::release())
    }

    fn runs(&self, kind: Kind) -> bool {
        (self.system.job(&Self::id(kind))).is_some_and(|job| job.pid.is_some())
    }

    fn unit(&self, kind: Kind) -> PathBuf {
        let service = Service::new(kind, None);
        (self.home()).unit_path(Platform::Launchd, &Identity::release(), &service)
    }

    fn prepare(&self, kind: Kind, options: &[String]) -> Prepared<'static> {
        let mut arguments: Vec<String> = match kind {
            Kind::Hub => vec!["hub".into(), "serve".into()],
            _ => vec!["worker".into(), "run".into()],
        };
        arguments.extend(options.iter().cloned());
        Prepared {
            program: self.root.path().join("bin/tether"),
            arguments,
            what: kind.spoken().into(),
            ready: Box::new(|| Ok(())),
            notes: Vec::new(),
            state: service::option(options, "--state-dir").map(PathBuf::from),
            default_state: Some(self.hub()),
            goal: None,
            started_by: None,
            occupied: Box::new(|| None),
        }
    }

    /// `tether-fleet worker <words> --json`.
    fn work(&self, words: &[&str]) -> Result<(bool, Value), String> {
        if words[0] != "status" {
            self.worked.borrow_mut().push(words[0].to_owned());
        }
        let file = std::fs::read_to_string(words[1]).map_err(|error| error.to_string())?;
        let file: Value = serde_json::from_str(&file).unwrap();
        let pool = file["pool"].as_str().unwrap();
        match words[0] {
            "setup" => std::fs::create_dir_all(pool).unwrap(),
            "empty" => assert!(!self.runs(Kind::Workers), "the workers still run"),
            _ => {}
        }
        let total = file["limits"]["total"].as_u64().unwrap() as usize;
        let running = self.runs(Kind::Workers);
        let open = if running {
            total - self.unopened.get()
        } else {
            0
        };
        let slots: Vec<Value> = (0..open)
            .map(|slot| {
                let held = slot < self.held.get();
                json!({"state": if held { "held" } else { "ready" }, "bookable": !held})
            })
            .collect();
        Ok((
            true,
            json!({
                "valid": true,
                "clean": true,
                "running": running,
                "limits": {"total": total},
                "fill": {"waiting_for": self.waiting_for.get()},
                "slots": slots,
            }),
        ))
    }

    /// Runs `with` in this bench's world.
    fn with<T>(&self, with: impl FnOnce(&World) -> T) -> T {
        let prepare =
            |kind: Kind,
             options: &[String],
             _: &Situation,
             _: &dyn Fn(&str) -> Option<String>|
             -> Result<Prepared<'static>, Problem> { Ok(self.prepare(kind, options)) };
        let variable = |name: &str| (name == "TETHER_HUB_LISTEN").then(|| "0.0.0.0:80".to_owned());
        let worker = |words: &[&str]| self.work(words);
        let catalog = |_: &str, token: &str| -> Result<Vec<Value>, String> {
            self.asked_with.borrow_mut().push(token.to_owned());
            Ok(vec![
                json!({"platform": "ios", "name": "iPad mini", "osVersion": "27.0"}),
                json!({"platform": "ios", "name": "iPhone 16", "osVersion": "26.10"}),
                json!({"platform": "ios", "name": "iPhone 16e", "osVersion": "26.3"}),
            ])
        };
        let status = |_: &Path| {
            (self.runs(Kind::Hub) || self.hub_in_a_terminal.get())
                .then(|| json!({"booking_states": {"waiting": 0}}))
        };
        with(&World {
            folder: self.folder(),
            hub_folder: self.hub(),
            saved: self.saved(),
            computer: "Test Mac".into(),
            context: Context {
                platform: Platform::Launchd,
                home: self.home(),
                identity: Identity::release(),
                system: &self.system,
                user: "someone".into(),
                command: "tether service".into(),
            },
            prepare: &prepare,
            names: vec!["TETHER_HUB_LISTEN".into()],
            variable: &variable,
            worker: &worker,
            catalog: &catalog,
            hub_status: &status,
            pause: &|_| {},
            say: &|_| {},
        })
    }

    fn lend_asking(
        &self,
        request: &Request,
        ask: &dyn Fn(&str) -> Option<bool>,
    ) -> Result<i32, Failure> {
        let request = Request {
            port: request.hub.is_none().then_some(self.port),
            ..request.clone()
        };
        let facts = plan::tests::facts();
        let program = Path::new("/usr/local/bin/tether-fleet");
        self.with(|world| lend(world, &request, &facts, ask, program, false))
    }

    fn lend(&self, devices: Option<u8>) -> Result<i32, Failure> {
        let request = Request {
            devices,
            yes: true,
            ..Request::default()
        };
        self.lend_asking(&request, &|_| panic!("it asked"))
    }

    fn record(&self) -> Record {
        Record::load(&self.folder()).unwrap().unwrap()
    }

    fn remove(&self) -> Vec<String> {
        let mut record = self.record();
        self.with(|world| world.take_down(&mut record)).unwrap()
    }

    /// The Macs the hub has.
    fn has(&self, macs: &[String]) -> Vec<bool> {
        hub::known(&self.hub(), macs, "").unwrap().0
    }

    fn assert_untouched(&self) {
        for own in OWN {
            let path = self.home().home.join(own);
            assert_eq!(std::fs::read_to_string(path).unwrap(), own);
        }
    }

    fn assert_nothing_is_left(&self) {
        assert!(!self.folder().0.exists());
        assert!(!self.hub().exists());
        for kind in [Kind::Hub, Kind::Workers] {
            assert!(!self.unit(kind).exists());
            assert!(!self.runs(kind));
        }
        assert_eq!(self.saved().origin(), Ok(None));
        assert_eq!(self.saved().token(&self.origin()), Ok(None));
        self.assert_untouched();
    }
}

#[test]
fn one_command_sets_everything_up_and_a_second_changes_nothing() {
    let bench = Bench::new();
    assert_eq!(bench.lend(None).unwrap(), exit::OK);

    let record = bench.record();
    assert_eq!(record.hub, bench.origin());
    assert_eq!(record.made_hub, Some(bench.port));
    assert_eq!(bench.has(&record.slots), [true; 3]);
    for slot in 1..=3 {
        let token = bench.folder().token(slot);
        assert_eq!(files::inspect(&token, false), None, "private");
    }
    assert!(bench.runs(Kind::Hub) && bench.runs(Kind::Workers));
    // The person's shell must not open the hub to a network.
    let unit = std::fs::read_to_string(bench.unit(Kind::Hub)).unwrap();
    assert!(!unit.contains("0.0.0.0"), "{unit}");

    let token = bench.saved().token(&bench.origin()).unwrap().unwrap();
    assert!(token.starts_with("thub_api_"));
    assert_eq!(files::inspect(&bench.saved().token_file(), false), None);
    assert_eq!(bench.saved().origin(), Ok(Some(bench.origin())));
    assert_eq!(*bench.asked_with.borrow(), [token]);

    let (calls, worked) = (bench.system.calls().len(), bench.worked.borrow().clone());
    assert_eq!(worked, ["setup", "check"]);
    let again = Request::default();
    let status = bench.lend_asking(&again, &|_| panic!("it asked"));
    assert_eq!(status.unwrap(), exit::OK);
    assert_eq!(*bench.worked.borrow(), worked);
    let since = bench.system.calls().split_off(calls).join("\n");
    for change in ["bootstrap", "bootout", "kickstart"] {
        assert!(!since.contains(change), "it only looked: {since}");
    }
    assert_eq!(bench.record(), record);
    bench.assert_untouched();
}

#[test]
fn nothing_is_written_before_somebody_says_yes() {
    let bench = Bench::new();
    let shown = RefCell::new(String::new());
    let request = Request::default();
    let refused = bench.lend_asking(&request, &|text| {
        *shown.borrow_mut() = text.to_owned();
        Some(false)
    });
    assert_eq!(refused.unwrap(), exit::OK);
    bench.assert_nothing_is_left();
    let nobody = bench.lend_asking(&request, &|_| None).unwrap_err();
    assert_eq!(nobody.code, exit::USAGE);
    assert!(nobody.message.contains("--yes"), "{}", nobody.message);
    bench.assert_nothing_is_left();
    assert!(bench.worked.borrow().is_empty());

    let shown = shown.into_inner();
    for told in [
        "iOS 27.0: iPhone 17",
        "Android API 36",
        "Up to 3 devices at once",
        "200 GB of the disk are free",
        "Only programs on this Mac reach it",
        "~/.local/state/tether-lend",
        "are never listed, lent, changed or deleted",
        "cannot install apps",
        "opens what this Mac serves on localhost",
        "It starts when you log in",
    ] {
        assert!(shown.contains(told), "{told}: {shown}");
    }
}

#[test]
fn a_first_setup_that_does_not_come_up_is_taken_back() {
    for fails in [Kind::Hub, Kind::Workers] {
        let mut bench = Bench::new();
        let id = Bench::id(fails);
        bench.system = Fake::new().with_starter(move |started| (started != id).then_some(1));
        let error = bench.lend(None).unwrap_err().message;
        assert!(error.contains("did not start"), "{error}");
        assert!(error.contains("Nothing was left behind."), "{error}");
        bench.assert_nothing_is_left();
    }

    // The services run, and the slots never open.
    let bench = Bench::new();
    bench.unopened.set(3);
    let error = bench.lend(None).unwrap_err().message;
    assert!(error.contains("within 90 seconds"), "{error}");
    bench.assert_nothing_is_left();
}

#[test]
fn a_mac_that_is_short_of_memory_now_is_set_up_all_the_same() {
    let bench = Bench::new();
    bench.unopened.set(2);
    bench.waiting_for.set(Some("memory_pressure"));
    assert_eq!(bench.lend(None).unwrap(), exit::OK);
    assert!(bench.runs(Kind::Workers));
}

#[test]
fn another_number_changes_only_the_workers() {
    let bench = Bench::new();
    bench.lend(None).unwrap();
    let before = bench.record();
    let first = std::fs::read_to_string(bench.folder().token(1)).unwrap();
    bench.worked.borrow_mut().clear();

    let asked = Cell::new(false);
    let two = Request {
        devices: Some(2),
        ..Request::default()
    };
    let status = bench.lend_asking(&two, &|text| {
        assert!(text.contains("up to 10 minutes"), "{text}");
        asked.set(true);
        Some(true)
    });
    assert_eq!(status.unwrap(), exit::OK);
    assert!(asked.get());
    assert_eq!(*bench.worked.borrow(), ["empty", "setup", "check"]);
    let after = bench.record();
    assert_eq!(after.slots, before.slots[..2]);
    assert_eq!(after.access, before.access);
    assert_eq!(bench.has(&before.slots), [true, true, false]);
    assert_eq!(
        std::fs::read_to_string(bench.folder().token(1)).unwrap(),
        first
    );
    assert!(!bench.folder().token(3).exists());
    assert!(bench.runs(Kind::Hub) && bench.runs(Kind::Workers));

    bench.lend(Some(4)).unwrap();
    assert_eq!(bench.has(&bench.record().slots), [true; 4]);
}

#[test]
fn what_somebody_took_away_at_the_hub_is_made_again() {
    let bench = Bench::new();
    bench.lend(None).unwrap();
    let before = bench.record();
    let token = bench.saved().token(&bench.origin()).unwrap();

    let access = Vec::from_iter(before.access.clone());
    hub::take_back(&bench.hub(), &[], &access).unwrap();
    bench.worked.borrow_mut().clear();
    bench.lend(None).unwrap();
    let after = bench.record();
    assert_ne!(after.access, before.access);
    assert_ne!(bench.saved().token(&bench.origin()).unwrap(), token);
    assert_eq!(after.slots, before.slots);
    assert!(!bench.worked.borrow().contains(&"empty".to_owned()));

    // Its Mac is made again under the same name, with a token of its own.
    let token = |slot: usize| std::fs::read_to_string(bench.folder().token(slot)).unwrap();
    let tokens = [1, 2, 3].map(token);
    hub::take_back(&bench.hub(), &before.slots[1..2], &[]).unwrap();
    assert_eq!(bench.has(&before.slots), [true, false, true]);
    bench.lend(None).unwrap();
    assert_eq!(bench.has(&bench.record().slots), [true; 3]);
    assert_eq!(token(1), tokens[0]);
    assert_ne!(token(2), tokens[1]);
    assert_eq!(token(3), tokens[2]);
}

#[test]
fn stopping_keeps_the_hub_and_lending_starts_again() {
    let bench = Bench::new();
    let stopped = bench.with(|world| stop(world, false));
    assert_eq!(stopped.unwrap(), exit::OK, "there is nothing to stop");
    bench.lend(None).unwrap();
    let record = bench.record();
    assert_eq!(bench.with(|world| status(world, false)).unwrap(), exit::OK);

    bench.with(|world| stop(world, false)).unwrap();
    assert!(!bench.runs(Kind::Workers) && !bench.unit(Kind::Workers).exists());
    assert!(bench.runs(Kind::Hub));
    assert_eq!(bench.record(), record);
    assert_eq!(bench.with(|world| status(world, true)).unwrap(), exit::OK);

    bench.lend(None).unwrap();
    assert!(bench.runs(Kind::Workers));
    assert_eq!(bench.record(), record);

    // Ended by itself, not by `stop`.
    bench.system.crash(&Bench::id(Kind::Workers), 1);
    let status = bench.with(|world| status(world, false));
    assert_eq!(status.unwrap(), exit::FAILED);
}

#[test]
fn removing_deletes_what_it_made_and_nothing_else() {
    let bench = Bench::new();
    bench.lend(None).unwrap();
    std::fs::create_dir_all(bench.folder().state()).unwrap();
    assert_eq!(bench.remove(), [""; 0]);
    bench.assert_nothing_is_left();
    let nothing = bench.with(|world| remove(world, true, false));
    assert_eq!(nothing.unwrap(), exit::OK);

    // A file of somebody else's in the folder keeps the folder.
    bench.lend(None).unwrap();
    let theirs = bench.folder().0.join("notes.txt");
    std::fs::write(&theirs, "mine").unwrap();
    bench.remove();
    assert_eq!(std::fs::read_to_string(theirs).unwrap(), "mine");
}

#[test]
fn removing_asks_first() {
    let bench = Bench::new();
    bench.lend(None).unwrap();
    // `--json` never asks.
    let refused = bench.with(|world| remove(world, false, true)).unwrap_err();
    assert_eq!(refused.code, exit::USAGE);
    assert!(bench.runs(Kind::Workers));
}

#[test]
fn a_hub_that_was_there_before_is_used_and_stays() {
    let bench = Bench::new();
    hub::make(&bench.hub(), bench.port).unwrap();
    let (theirs, _) = hub::add_slot(&bench.hub(), "Studio", 1).unwrap();
    let refused = bench.lend(None).unwrap_err().message;
    assert!(
        refused.contains("tether service install hub, then"),
        "{refused}"
    );
    assert!(!bench.folder().0.exists());

    bench.hub_in_a_terminal.set(true);
    bench.lend(None).unwrap();
    let record = bench.record();
    assert_eq!(record.made_hub, None);
    assert!(!bench.unit(Kind::Hub).exists(), "it gets no service");
    let kept = bench.remove();
    assert!(kept[0].contains("it was there before"), "{kept:?}");
    assert_eq!(bench.has(&record.slots), [false; 3]);
    assert_eq!(bench.has(&[theirs]), [true]);
    assert!(!bench.folder().0.exists());
}

#[test]
fn a_hub_that_others_use_by_now_keeps_running() {
    let bench = Bench::new();
    bench.lend(None).unwrap();
    let (theirs, _) = hub::add_slot(&bench.hub(), "Studio", 1).unwrap();
    let started = bench.system.job(&Bench::id(Kind::Hub)).unwrap().pid;
    let kept = bench.remove();
    assert!(kept[0].contains("other Macs use it"), "{kept:?}");
    assert_eq!(bench.has(&[theirs]), [true]);
    let now = bench.system.job(&Bench::id(Kind::Hub)).unwrap().pid;
    assert_eq!(now, started, "it was not even restarted");
}

#[test]
fn a_hub_without_an_owner_and_workers_of_the_operator_are_left_alone() {
    let bench = Bench::new();
    hub::add_slot(&bench.hub(), "Studio", 1).unwrap();
    let refused = bench.lend(None).unwrap_err().message;
    assert!(refused.contains("tether hub admin init"), "{refused}");

    let bench = Bench::new();
    let own = bench.home().home.join("workers.json");
    std::fs::write(&own, "{}").unwrap();
    bench.with(|world| {
        let words = ["install", "workers", own.to_str().unwrap()].map(str::to_owned);
        let request = service::parse(&words, None).unwrap();
        let prepare =
            |kind: Kind, options: &[String], _: &Situation| -> Result<Prepared<'static>, Problem> {
                Ok(bench.prepare(kind, options))
            };
        let (mut out, mut err) = (Vec::new(), Vec::new());
        let status = service::run_in(
            &world.context,
            &request,
            &prepare,
            &[],
            &|_| None,
            &mut out,
            &mut err,
        );
        assert_eq!(status, 0, "{}", String::from_utf8_lossy(&err));
    });
    let refused = bench.lend(None).unwrap_err().message;
    assert!(refused.contains("a workers file of its own"), "{refused}");
    for ends in [stop, status] {
        assert_eq!(bench.with(|world| ends(world, false)).unwrap(), exit::OK);
    }
    assert!(bench.runs(Kind::Workers), "nobody stopped them");
    assert!(!bench.folder().0.exists() && !bench.hub().exists());
}

#[test]
fn an_address_the_person_saved_stays() {
    let bench = Bench::new();
    let theirs = "https://fleet.example.com";
    bench.saved().save_origin(theirs).unwrap();
    bench.lend(None).unwrap();
    assert_eq!(bench.saved().origin(), Ok(Some(theirs.into())));
    let record = bench.record();
    assert!(!record.saved_origin);
    assert!(!bench.with(|world| world.is_usual_hub(&record)));
    bench.remove();
    assert_eq!(bench.saved().origin(), Ok(Some(theirs.into())));
}

#[test]
fn a_mac_lends_to_a_hub_elsewhere_with_a_token_for_each_device() {
    let bench = Bench::new();
    let tokens = bench.root.path().join("tokens");
    files::write_private(&tokens, "first\n\nsecond\n").unwrap();
    let request = |devices| Request {
        yes: true,
        devices,
        hub: Some("https://fleet.example.com/".into()),
        hub_token_file: Some(tokens.to_str().unwrap().into()),
        ..Request::default()
    };
    let lend = |request: &Request| bench.lend_asking(request, &|_| panic!("it asked"));
    let refused = lend(&request(Some(3))).unwrap_err();
    assert_eq!(refused.code, exit::USAGE);
    assert!(refused.message.contains("2 tokens"), "{}", refused.message);

    assert_eq!(lend(&request(None)).unwrap(), exit::OK);
    let record = bench.record();
    assert_eq!(record.hub, "https://fleet.example.com");
    assert_eq!((record.hub_folder.clone(), &*record.slots), (None, &[][..]));
    let kept = |slot| std::fs::read_to_string(bench.folder().token(slot)).unwrap();
    assert_eq!((kept(1), kept(2)), ("first".into(), "second".into()));
    assert!(!bench.hub().exists() && !bench.unit(Kind::Hub).exists());
    assert!(bench.asked_with.borrow().is_empty(), "it has no token");

    // Without the options it keeps to the hub it lends to.
    let again = Request {
        yes: true,
        ..Request::default()
    };
    let facts = plan::tests::facts();
    let program = Path::new("/usr/local/bin/tether-fleet");
    let status = bench.with(|world| lend_to(world, &again, &facts, program));
    assert_eq!(status.unwrap(), exit::OK);
    assert_eq!(bench.record(), record);

    // Another hub is a different lending.
    let other = Request {
        hub: Some("https://other.example.com".into()),
        ..request(None)
    };
    let refused = lend(&other).unwrap_err().message;
    assert!(refused.contains("tether lend remove first"), "{refused}");

    files::write_private(&tokens, "third\nsecond\n").unwrap();
    lend(&request(None)).unwrap();
    assert_eq!((kept(1), kept(2)), ("third".into(), "second".into()));
    assert_eq!(bench.remove(), [""; 0]);
    bench.assert_nothing_is_left();
}

/// `lend` with the request as it is.
fn lend_to(
    world: &World,
    request: &Request,
    facts: &Facts,
    program: &Path,
) -> Result<i32, Failure> {
    lend(
        world,
        request,
        facts,
        &|_| panic!("it asked"),
        program,
        false,
    )
}

#[test]
fn a_token_file_that_others_can_read_is_refused() {
    let bench = Bench::new();
    let tokens = bench.root.path().join("tokens");
    std::fs::write(&tokens, "first\n").unwrap();
    std::fs::set_permissions(&tokens, std::fs::Permissions::from_mode(0o644)).unwrap();
    let request = Request {
        yes: true,
        hub: Some("https://fleet.example.com".into()),
        hub_token_file: Some(tokens.to_str().unwrap().into()),
        ..Request::default()
    };
    let refused = bench.lend_asking(&request, &|_| None).unwrap_err();
    assert_eq!(refused.code, exit::USAGE);
    assert!(refused.message.contains("chmod 600"), "{}", refused.message);
    bench.assert_nothing_is_left();
}

#[test]
fn the_borrow_line_names_a_device_this_mac_has() {
    let facts = plan::tests::facts();
    let plan = plan::plan(&facts, None, false).unwrap();
    let rows = [
        json!({"name": "iPad mini", "osVersion": "27.0"}),
        json!({"name": "iPhone 16", "osVersion": "26.10"}),
        json!({"name": "iPhone 16e", "osVersion": "26.3"}),
    ];
    assert_eq!(example(Some(&rows), &facts, &plan), "iPhone 16");
    assert_eq!(example(Some(&rows[..1]), &facts, &plan), "iPad mini");
    assert_eq!(example(None, &facts, &plan), "iPhone 17");

    let record = Record::new("http://127.0.0.1:48640".into(), Some("/x".into()));
    let checked = Checked {
        open: 3,
        short: None,
        catalog: Some(rows.to_vec()),
    };
    let said = |usual| Said {
        facts: &facts,
        plan: &plan,
        record: &record,
        checked: &checked,
        usual,
        opened: None,
    };
    let text = said(true).text();
    assert!(text.contains("tether borrow \"iPhone 16\"\n"), "{text}");
    assert!(
        text.contains("tether-fleet setup agent claude-code"),
        "{text}"
    );
    assert!(text.contains("tether hub init"), "{text}");
    let elsewhere = said(false).json();
    assert_eq!(
        elsewhere["borrowCommand"],
        "tether borrow \"iPhone 16\" --hub http://127.0.0.1:48640"
    );
    assert_eq!(elsewhere["platforms"], json!(["ios", "android"]));
}
