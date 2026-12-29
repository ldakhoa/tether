use std::cell::{Cell, RefCell};

use super::*;
use crate::workers::config::WorkersFile;

const LINK: &str = "https://fleet.example.com/join-mac#first-secret";
const SECOND: &str = "https://fleet.example.com/join-mac#second-secret";

/// A machine with two system images, in a folder of its own.
struct Bench {
    root: tempfile::TempDir,
    images: Vec<SystemImage>,
    memory_gb: f64,
    problem: Option<&'static str>,
    no_systemd: bool,
    no_update: bool,
    /// Why the service does not come up.
    broken: Cell<bool>,
    installed: RefCell<Option<PathBuf>>,
    installs: Cell<usize>,
    /// The state of every slot while the service runs.
    slots: Cell<&'static str>,
    exchanged: RefCell<Vec<String>>,
    /// What a person does with the menu; None when nobody is here.
    keys: Option<&'static [u8]>,
    says_yes: bool,
    /// Whether `worker empty` leaves a device behind.
    stuck: Cell<bool>,
    shown: RefCell<Vec<String>>,
}

fn image(platform: &str, api: u32, tag: &str) -> SystemImage {
    SystemImage {
        api,
        platform: platform.into(),
        tag: tag.into(),
        abi: "x86_64".into(),
        folder: PathBuf::new(),
        tag_display: None,
    }
}

impl Bench {
    fn new() -> Self {
        Self {
            root: tempfile::tempdir().unwrap(),
            images: vec![
                image("android-36", 36, "google_apis"),
                image("android-35", 35, "google_apis_playstore"),
            ],
            memory_gb: 15.5,
            problem: None,
            no_systemd: false,
            no_update: false,
            broken: Cell::default(),
            installed: RefCell::default(),
            installs: Cell::default(),
            slots: Cell::new("ready"),
            exchanged: RefCell::default(),
            keys: None,
            says_yes: false,
            stuck: Cell::default(),
            shown: RefCell::default(),
        }
    }

    fn folder(&self) -> Folder {
        Folder(self.root.path().join("tether-joined"))
    }

    fn run(&self, words: &[&str]) -> Result<i32, Failure> {
        let words: Vec<String> = words.iter().map(|word| (*word).to_owned()).collect();
        let request = Request::parse(&words).map_err(usage)?;
        self.with(|world| world.run(&request))
    }

    /// What `status --json` says.
    fn told(&self) -> Value {
        self.with(|world| world.told(&self.record(), &world.workers()))
    }

    fn with<T>(&self, act: impl FnOnce(&World) -> T) -> T {
        let checks = || {
            (self.problem.iter())
                .map(|problem| Check::new("serve_acceleration", Status::Fail, *problem))
                .collect()
        };
        let exchange = |link: &Link| {
            if link.secret == "used" {
                return Err("This link was used or is too old.".into());
            }
            let mut exchanged = self.exchanged.borrow_mut();
            exchanged.push(link.secret.clone());
            let number = exchanged.len();
            Ok(Joined {
                id: format!("pc-{number}"),
                name: format!("PC {number}"),
                token: format!("thub_host_{number}"),
            })
        };
        let worker = |words: &[&str]| {
            // Whatever is written has to be a file that the workers take.
            let file = WorkersFile::load(Path::new(words[1]))?;
            let running = self.installed.borrow().is_some();
            if words[0] == "empty" {
                std::fs::create_dir(file.pool.join(crate::workers::paths::POOL_DRAIN)).unwrap();
                let report = json!({"report": ["Slot 1 could not be recovered."]});
                return Ok((!self.stuck.get(), report));
            }
            if let ("check", Some(problem)) = (words[0], self.problem) {
                return Ok((false, json!({"problems": [problem], "warnings": []})));
            }
            let slot = json!({"state": self.slots.get(), "bookable": self.slots.get() == "ready"});
            Ok((
                true,
                json!({"running": running, "warnings": [],
                    "slots": vec![slot; if running { file.limits.total.into() } else { 0 }]}),
            ))
        };
        act(&World {
            folder: self.folder(),
            checks: &checks,
            images: self.images.clone(),
            memory_gb: Some(self.memory_gb),
            exchange: &exchange,
            person: self,
            service: self,
            check_updates: &|| {
                if self.no_update {
                    Err("No release here.".into())
                } else {
                    Ok(())
                }
            },
            worker: &worker,
            run_here: &|_| Ok(42),
            pause: &|_| {},
        })
    }

    fn refused(&self, words: &[&str]) -> String {
        match self.run(words) {
            Ok(status) => panic!("{words:?} ended with {status}"),
            Err(failure) => failure.message,
        }
    }

    fn file(&self) -> Value {
        serde_json::from_slice(&std::fs::read(self.folder().workers()).unwrap()).unwrap()
    }

    fn record(&self) -> Record {
        Record::load(&self.folder()).unwrap().unwrap()
    }
}

impl Person for Bench {
    fn here(&self) -> bool {
        self.keys.is_some()
    }

    fn link(&self) -> Option<String> {
        Some(format!("tether join '{LINK}'"))
    }

    fn choose(&self, mut menu: Menu) -> Result<Option<Menu>, String> {
        let mut next = menu.clone();
        next.press(b"\r");
        *self.shown.borrow_mut() = [menu.lines(40, 100), next.lines(40, 100)].concat();
        let step = menu.press(self.keys.unwrap());
        Ok((step == tether_fleet_client::menu::Step::Done).then_some(menu))
    }

    fn confirm(&self, _: &str) -> Option<bool> {
        Some(self.says_yes)
    }
}

impl Service for Bench {
    fn missing(&self) -> Option<String> {
        (self.no_systemd).then(|| "systemd does not run here.".into())
    }

    fn installed(&self) -> Option<(PathBuf, bool)> {
        self.installed.borrow().clone().map(|file| (file, true))
    }

    fn install(&self, workers: &Path) -> Result<Vec<String>, String> {
        if self.broken.get() {
            return Err("It did not start.".into());
        }
        self.installs.set(self.installs.get() + 1);
        *self.installed.borrow_mut() = Some(workers.into());
        Ok(vec!["Turn on lingering.".into()])
    }

    fn remove(&self) -> Result<(), String> {
        *self.installed.borrow_mut() = None;
        Ok(())
    }
}

#[test]
fn a_person_chooses_one_android_and_what_is_allowed() {
    let mut bench = Bench::new();
    // The second image, then installs off and screen on.
    bench.keys = Some(b"j \r j \r");
    assert_eq!(bench.run(&[]).unwrap(), exit::OK);
    let shown = bench.shown.borrow().join("\n");
    for line in [
        "❯ [x] Android 16   API 36, Google APIs",
        "  [ ] Android 15   API 35, Google Play",
        "❯ [x] Install apps   (deleted with the device after each use)",
        "  [ ] Agents can use adb   (the devices then have no network)",
        "  [ ] Let hub administrators update Tether   (restarts the workers service)",
        "  [x] Keep running in the background",
    ] {
        assert!(shown.contains(line), "{line}\n{shown}");
    }
    let file = bench.file();
    assert_eq!(file["hub"], "https://fleet.example.com");
    assert_eq!(file["limits"]["total"], 1);
    assert_eq!(file["limits"]["approve"], json!([]));
    assert_eq!(file["limits"]["offer"], json!(["screen"]));
    let baseline = file["targets"][0]["baseline"].as_str().unwrap();
    assert!(
        baseline.starts_with("android-35-google-apis-playstore@1#"),
        "{baseline}"
    );
    let recipe = Baseline::load(&bench.folder().pool(), baseline).unwrap();
    assert_eq!(
        recipe.spec(),
        "phone@system-images/android-35/google_apis_playstore/x86_64/"
    );
    let token = bench.folder().token(1);
    assert_eq!(std::fs::read_to_string(&token).unwrap(), "thub_host_1");
    assert_eq!(files::inspect(&token, false), None);
    assert_eq!(files::inspect(&bench.folder().0, true), None);
}

#[test]
fn another_link_adds_a_device_and_no_link_changes_the_settings() {
    let bench = Bench::new();
    assert_eq!(bench.run(&[LINK, "--yes"]).unwrap(), exit::OK);
    assert_eq!(bench.file()["limits"]["approve"], json!(["install_app"]));
    // Nothing to change: whoever uses the device is not interrupted.
    bench.run(&["--yes"]).unwrap();
    assert_eq!(bench.installs.get(), 1);

    let both = ["--android", "36,35", "--allow=none"];
    let refused = bench.refused(&["--yes", both[0], both[1]]);
    assert!(refused.contains("Another link adds a device"), "{refused}");
    bench
        .run(&[&[SECOND, "--yes"][..], &both].concat())
        .unwrap();
    assert_eq!(bench.record().names(), "“PC 1” and “PC 2”");
    let file = bench.file();
    assert_eq!(file["limits"]["android"], 2);
    assert_eq!(file["limits"]["approve"], json!([]));
    assert_eq!(file["targets"].as_array().unwrap().len(), 2);
    assert_eq!(file["targets"][1]["ready"], 1);
    assert!(bench.folder().token(2).is_file());

    // One version for both devices.
    bench.run(&["--yes", "--android=35"]).unwrap();
    assert_eq!(bench.file()["targets"][0]["started"], 2);
    assert_eq!(bench.run(&["status"]).unwrap(), exit::OK);

    // 15.5 GB carry three, not four.
    bench.run(&[SECOND, "--yes"]).unwrap();
    let refused = bench.refused(&[SECOND, "--yes"]);
    assert!(refused.contains("enough for 3"), "{refused}");
    assert_eq!(bench.exchanged.borrow().len(), 3);

    let refused = bench.refused(&["https://other.example.com/join-mac#x", "--yes"]);
    assert!(refused.contains("join leave"), "{refused}");
    assert_eq!(bench.run(&["leave", "--yes"]).unwrap(), exit::OK);
    assert!(!bench.folder().0.exists());
    assert!(bench.installed.borrow().is_none());
    assert_eq!(bench.run(&["status"]).unwrap(), exit::OK);
}

#[test]
fn the_link_is_not_used_before_the_machine_can_lend() {
    let mut bench = Bench::new();
    bench.problem = Some("/dev/kvm is missing.");
    let refused = bench.refused(&[LINK, "--yes"]);
    assert!(refused.contains("  - /dev/kvm is missing."), "{refused}");
    bench.problem = None;
    let images = std::mem::take(&mut bench.images);
    assert!(bench.refused(&[LINK, "--yes"]).contains("sdkmanager"));
    bench.images = images;
    bench.memory_gb = 3.9;
    assert!(bench.refused(&[LINK, "--yes"]).contains("not 1"));
    bench.memory_gb = 7.7;
    let refused = bench.refused(&[LINK, "--yes", "--android", "34"]);
    assert!(refused.contains("Installed: 36, 35."), "{refused}");
    assert!(bench.refused(&[LINK]).contains("--yes"));
    // Workers that somebody set up by hand stay as they are.
    *bench.installed.borrow_mut() = Some("/srv/workers.json".into());
    let refused = bench.refused(&[LINK, "--yes"]);
    assert!(refused.contains("/srv/workers.json"), "{refused}");
    *bench.installed.borrow_mut() = None;
    bench.keys = Some(b"q");
    assert_eq!(bench.run(&[LINK]).unwrap(), exit::OK);
    assert!(bench.exchanged.borrow().is_empty());

    // A link the hub refuses leaves nothing.
    let refused = bench.refused(&["https://fleet.example.com/join-mac#used", "--yes"]);
    assert!(refused.contains("was used"), "{refused}");
    assert!(!bench.folder().0.exists());
}

#[test]
fn a_change_that_does_not_come_up_leaves_what_ran() {
    let bench = Bench::new();
    bench.broken.set(true);
    let refused = bench.refused(&[LINK, "--yes"]);
    assert!(refused.contains("again without the link"), "{refused}");
    bench.broken.set(false);
    bench.run(&["--yes"]).unwrap();
    let before = bench.file();
    bench.broken.set(true);
    bench.refused(&["--yes", "--allow", "adb,screen"]);
    assert_eq!(bench.file(), before);
    assert_eq!(bench.record().choice.allowed, ["installs"]);
}

#[test]
fn a_device_in_use_is_not_taken_without_asking() {
    let mut bench = Bench::new();
    bench.run(&[LINK, "--yes"]).unwrap();
    bench.slots.set("held");
    bench.keys = Some(b"\r \r");
    bench.run(&[]).unwrap();
    assert_eq!(bench.installs.get(), 1);
    bench.says_yes = true;
    bench.run(&[]).unwrap();
    assert_eq!(bench.installs.get(), 2);
}

#[test]
fn without_systemd_it_runs_in_the_terminal() {
    let mut bench = Bench::new();
    bench.no_systemd = true;
    assert!(bench.refused(&[LINK, "--yes"]).contains("--foreground"));
    assert_eq!(bench.run(&[LINK, "--yes", "--foreground"]).unwrap(), 42);
    assert!(!bench.record().choice.at_login);
    bench.keys = Some(b"\r\r");
    assert_eq!(bench.run(&[]).unwrap(), 42);
    assert!(!bench.shown.borrow().join("\n").contains(AT_LOGIN));
}

#[test]
fn words_that_do_not_go_together_are_refused() {
    let bench = Bench::new();
    for (words, told) in [
        (&["https://fleet.example.com"][..], "not a link"),
        (
            &["--allow", "files"],
            "installs, screen, adb, updates or none",
        ),
        (&["--allow"], "needs a value"),
        (&["--yes=1"], "no option --yes=1"),
        (&["--devices", "all"], "no option --devices"),
        (&["status", "--yes"], "Usage:"),
        (&["leave", LINK], "Usage:"),
        (&["leave", "--allow", "none"], "Usage:"),
    ] {
        let said = bench.refused(words);
        assert!(said.contains(told), "{words:?}: {said}");
    }
}

#[test]
fn what_was_allowed_can_be_withdrawn_on_a_machine_that_is_short_of_something() {
    let mut bench = Bench::new();
    bench.run(&[LINK, "--yes", "--allow", "adb"]).unwrap();
    bench.problem = Some("3 GB of disk are free.");
    bench.memory_gb = 3.9;
    bench.run(&["--yes", "--allow", "none"]).unwrap();
    assert_eq!(bench.file()["limits"]["offer"], json!([]));
    assert_eq!(bench.installs.get(), 2);
    // One more device still needs a machine that can carry it.
    assert!(bench.refused(&[SECOND, "--yes"]).contains("3 GB of disk"));
    bench.images.clear();
    let refused = bench.refused(&["--yes", "--allow", "screen"]);
    assert!(refused.contains("sdkmanager"), "{refused}");
    assert!(!refused.contains("The link was not used"), "{refused}");
}

#[test]
fn a_machine_that_could_not_leave_lends_again() {
    let bench = Bench::new();
    bench.run(&[LINK, "--yes"]).unwrap();
    bench.stuck.set(true);
    let refused = bench.refused(&["leave", "--yes"]);
    assert!(refused.contains("could not be recovered"), "{refused}");
    let drain = bench
        .folder()
        .pool()
        .join(crate::workers::paths::POOL_DRAIN);
    assert!(drain.is_dir());
    bench.run(&["--yes"]).unwrap();
    assert!(!drain.exists());
    assert_eq!(bench.installs.get(), 2);
}

#[test]
fn a_machine_is_joined_before_its_first_device_is_ready() {
    let bench = Bench::new();
    bench.slots.set("starting");
    assert_eq!(bench.run(&[LINK, "--yes", "--json"]).unwrap(), exit::OK);
    let told = bench.told();
    assert_eq!((&told["joined"], &told["ready"]), (&json!(true), &json!(0)));
    bench.slots.set("ready");
    assert_eq!(bench.told()["ready"], 1);
}

#[test]
fn joining_only_allows_updates_by_choice_and_can_withdraw_them() {
    let bench = Bench::new();
    bench.run(&[LINK, "--yes"]).unwrap();
    assert_eq!(bench.file()["hub_updates"], false);
    bench.run(&["--allow", "updates", "--yes"]).unwrap();
    assert_eq!(bench.file()["hub_updates"], true);
    assert_eq!(bench.file()["limits"]["offer"], json!([]));
    assert_eq!(bench.file()["limits"]["approve"], json!([]));
    bench.run(&["--yes"]).unwrap();
    assert_eq!(bench.told()["allowed"], json!(["updates"]));
    bench.run(&["--allow", "none", "--yes"]).unwrap();
    assert_eq!(bench.file()["hub_updates"], false);
    assert_eq!(bench.exchanged.borrow().len(), 1);
}

#[test]
fn the_service_switch_goes_with_updates_and_a_bad_install_spends_no_link() {
    let mut bench = Bench::new();
    let refused = bench.refused(&[LINK, "--yes", "--foreground", "--allow", "updates"]);
    assert!(refused.contains("workers service"), "{refused}");
    bench.no_update = true;
    assert_eq!(
        bench.refused(&[LINK, "--yes", "--allow", "updates"]),
        "No release here."
    );
    assert!(bench.exchanged.borrow().is_empty());
    bench.no_update = false;
    bench.keys = Some(b"\rjjj \r");
    bench.run(&[]).unwrap();
    assert_eq!(bench.file()["hub_updates"], true);
    bench.keys = Some(b"\rjjjj \r");
    assert_eq!(bench.run(&[]).unwrap(), 42);
    assert_eq!(bench.file()["hub_updates"], false);
}

#[test]
fn unattended_reruns_keep_each_saved_image_until_a_replacement_is_chosen() {
    for partial in [false, true] {
        let mut bench = Bench::new();
        bench
            .run(&[LINK, "--yes", "--android", "35", "--allow", "adb"])
            .unwrap();
        if partial {
            bench.run(&[SECOND, "--yes", "--android", "35,36"]).unwrap();
        }
        let saved = bench.record();
        let workers = bench.file();
        let devices = saved.devices.len();
        bench.images.retain(|image| image.api != 35);
        let tokens = || {
            (1..=devices)
                .map(|slot| std::fs::read(bench.folder().token(slot)).unwrap())
                .collect::<Vec<_>>()
        };
        let before = tokens();
        assert!(
            bench
                .refused(&["--yes", "--android", "35"])
                .contains("Installed: 36.")
        );
        for args in [
            &["--yes"][..],
            &["--yes", "--allow", "none", "--json"],
            &["--yes", "https://fleet.example.com/join-mac#another-secret"],
        ] {
            let refused = bench.refused(args);
            assert!(
                refused.contains("android-35") && refused.contains("--android"),
                "{refused}"
            );
            assert!(
                refused.contains("still running") && refused.contains("join leave"),
                "{refused}"
            );
            assert_eq!(refused.contains("link was not used"), args.len() == 2);
            assert!(!refused.contains("another-secret"));
            assert_eq!(bench.file(), workers);
            assert_eq!(bench.record(), saved);
            assert_eq!(bench.installs.get(), devices);
            assert_eq!(bench.exchanged.borrow().len(), devices);
            assert_eq!(tokens(), before);
            assert!(!bench.folder().token(devices + 1).exists());
        }
        bench
            .run(&["--yes", "--android", "36", "--allow", "none"])
            .unwrap();
        assert_eq!(bench.record().choice.android, [bench.images[0].package()]);
        assert!(bench.record().choice.allowed.is_empty());
        assert_eq!(bench.installs.get(), devices + 1);
        assert_eq!(bench.exchanged.borrow().len(), devices);
    }
}

#[test]
fn a_saved_image_can_be_changed_interactively_or_withdrawn_by_leaving() {
    let mut bench = Bench::new();
    bench.run(&[LINK, "--yes", "--android", "35"]).unwrap();
    bench.images.retain(|image| image.api != 35);
    bench.keys = Some(b"\r\r");
    bench.run(&[]).unwrap();
    assert_eq!(bench.record().choice.android, [bench.images[0].package()]);
    assert_eq!(bench.exchanged.borrow().len(), 1);
    bench.images.clear();
    assert!(bench.refused(&["--yes"]).contains("sdkmanager"));
    assert_eq!(bench.run(&["leave", "--yes"]).unwrap(), exit::OK);
    assert!(bench.installed.borrow().is_none() && !bench.folder().0.exists());
}

#[test]
fn an_interrupted_join_waits_for_its_saved_package_and_reuses_the_link_result() {
    let mut bench = Bench::new();
    bench.broken.set(true);
    let first = bench.refused(&[LINK, "--yes", "--android", "35"]);
    assert!(first.contains("without the link"), "{first}");
    bench.broken.set(false);
    let missing = bench.images.pop().unwrap();
    let saved = bench.record();
    let refused = bench.refused(&["--yes"]);
    assert!(refused.contains("No service was started"), "{refused}");
    assert_eq!(bench.record(), saved);
    assert!(bench.installed.borrow().is_none());
    bench.images.push(missing);
    assert_eq!(bench.run(&["--yes"]).unwrap(), exit::OK);
    assert_eq!(bench.record(), saved);
    assert_eq!(bench.installs.get(), 1);
    assert_eq!(bench.exchanged.borrow().len(), 1);
}
