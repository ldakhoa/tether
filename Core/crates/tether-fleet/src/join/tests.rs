use std::cell::{Cell, RefCell};

use super::*;
use crate::workers::config::WorkersFile;
use crate::workers::store::DirLock;
use crate::workers::{marker, paths, recover};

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
    // A running supervisor cannot adopt a change to limits.total from disk.
    installed_slots: Cell<u8>,
    /// The state of every slot while the service runs.
    slots: Cell<&'static str>,
    exchanged: RefCell<Vec<String>>,
    on_check: Cell<Option<fn(&Bench)>>,
    on_exchange: Cell<Option<fn(&Bench)>>,
    /// What a person does with the menu; None when nobody is here.
    keys: Option<&'static [u8]>,
    says_yes: bool,
    /// Whether `worker empty` leaves a device behind.
    stuck: Cell<bool>,
    on_stop: Cell<Option<fn(&Bench)>>,
    before_empty: Cell<Option<fn(&Bench)>>,
    on_empty: Cell<Option<fn(&Bench)>>,
    empty_reply: RefCell<Option<Value>>,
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
            installed_slots: Cell::default(),
            slots: Cell::new("ready"),
            exchanged: RefCell::default(),
            on_check: Cell::default(),
            on_exchange: Cell::default(),
            keys: None,
            says_yes: false,
            stuck: Cell::default(),
            on_stop: Cell::default(),
            before_empty: Cell::default(),
            on_empty: Cell::default(),
            empty_reply: RefCell::default(),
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
            if let Some(change) = self.on_check.take() {
                change(self);
            }
            (self.problem.iter())
                .map(|problem| Check::new("serve_acceleration", Status::Fail, *problem))
                .collect()
        };
        let exchange = |link: &Link| {
            if let Some(change) = self.on_exchange.take() {
                change(self);
            }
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
            if words[0] == "setup" {
                for slot in 1..=file.limits.total {
                    files::private_folder(&file.daemon_state(slot))?;
                }
            }
            if let ("check", Some(problem)) = (words[0], self.problem) {
                return Ok((false, json!({"problems": [problem], "warnings": []})));
            }
            let slot = json!({"state": self.slots.get(), "bookable": self.slots.get() == "ready"});
            Ok((
                true,
                json!({"running": running, "warnings": [],
                    "slots": vec![slot; if running { self.installed_slots.get().into() } else { 0 }]}),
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
            empty: &|joined| {
                if let Some(change) = self.before_empty.take() {
                    change(self);
                }
                let result = if let Some(reply) = self.empty_reply.borrow_mut().take() {
                    files::private_folder(&self.folder().pool().join(paths::POOL_DRAIN))?;
                    reply
                } else {
                    json!(joined.empty(&recover::System)?)
                };
                if let Some(change) = self.on_empty.take() {
                    change(self);
                }
                if self.stuck.get() {
                    return Ok(json!({"applied": true, "clean": false,
                        "report": ["Slot 1 could not be recovered."]}));
                }
                Ok(result)
            },
            run_here: &|_| {
                if self.broken.get() {
                    Err("The foreground worker could not start.".into())
                } else {
                    Ok(42)
                }
            },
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
        self.installed_slots
            .set(WorkersFile::load(workers)?.limits.total);
        self.installs.set(self.installs.get() + 1);
        *self.installed.borrow_mut() = Some(workers.into());
        Ok(vec!["Turn on lingering.".into()])
    }

    fn remove(&self) -> Result<(), String> {
        *self.installed.borrow_mut() = None;
        if let Some(change) = self.on_stop.take() {
            change(self);
        }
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
    assert_eq!(bench.run(&["status"]).unwrap(), exit::OK);
    assert!(!bench.folder().0.exists());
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
    assert!(!bench.folder().0.exists());

    // A link the hub refuses leaves nothing.
    let refused = bench.refused(&["https://fleet.example.com/join-mac#used", "--yes"]);
    assert!(refused.contains("was used"), "{refused}");
    assert!(!bench.folder().0.exists());
}

#[test]
fn first_join_excludes_another_exchange_until_the_device_is_saved() {
    let bench = Bench::new();
    bench.on_exchange.set(Some(|bench| {
        bench.refused(&[SECOND, "--yes"]);
        assert!(bench.exchanged.borrow().is_empty());
    }));
    assert_eq!(bench.run(&[LINK, "--yes"]).unwrap(), exit::OK);
    assert_eq!(&*bench.exchanged.borrow(), &["first-secret"]);
    still_joined(&bench);
    assert_eq!(bench.run(&[SECOND, "--yes"]).unwrap(), exit::OK);
    assert_eq!(bench.record().devices.len(), 2);
    for slot in [1, 2] {
        assert_eq!(
            std::fs::read_to_string(bench.folder().token(slot)).unwrap(),
            format!("thub_host_{slot}")
        );
    }
}

#[test]
fn first_join_rechecks_the_folder_after_another_join_finishes_during_setup() {
    let bench = Bench::new();
    bench.on_check.set(Some(|bench| {
        assert_eq!(bench.run(&[SECOND, "--yes"]).unwrap(), exit::OK);
    }));
    bench.refused(&[LINK, "--yes"]);
    assert_eq!(&*bench.exchanged.borrow(), &["second-secret"]);
    assert_eq!(bench.installs.get(), 1);
    still_joined(&bench);
    assert_eq!(
        std::fs::read_to_string(bench.folder().token(1)).unwrap(),
        "thub_host_1"
    );
}

#[test]
fn first_join_never_replaces_an_unrecorded_token_or_uses_a_loose_folder() {
    use std::os::unix::fs::PermissionsExt;

    let bench = Bench::new();
    let folder = bench.folder();
    files::private_folder(&folder.tokens()).unwrap();
    files::write_private(&folder.token(1), "saved").unwrap();
    bench.refused(&[LINK, "--yes"]);
    assert_eq!(std::fs::read_to_string(folder.token(1)).unwrap(), "saved");
    std::fs::remove_file(folder.token(1)).unwrap();
    std::fs::set_permissions(folder.tokens(), std::fs::Permissions::from_mode(0o755)).unwrap();
    bench.refused(&[LINK, "--yes"]);
    assert!(!folder.token(1).exists());
    assert!(bench.exchanged.borrow().is_empty());
    std::fs::set_permissions(folder.tokens(), std::fs::Permissions::from_mode(0o700)).unwrap();
    assert_eq!(bench.run(&[LINK, "--yes"]).unwrap(), exit::OK);
    still_joined(&bench);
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

fn joined() -> Bench {
    let bench = Bench::new();
    bench.run(&[LINK, "--yes"]).unwrap();
    bench
}

fn still_joined(bench: &Bench) {
    assert_eq!(bench.record().devices.len(), 1);
    assert!(bench.folder().workers().is_file());
    assert!(bench.folder().token(1).is_file());
}

#[test]
fn leaving_preserves_a_token_saved_before_its_join_record() {
    let bench = joined();
    let extra = bench.folder().token(2);
    files::write_private(&extra, "waiting").unwrap();
    bench.refused(&["leave", "--yes"]);
    assert!(bench.installed.borrow().is_some());
    assert!(!bench.folder().pool().join(paths::POOL_DRAIN).exists());
    still_joined(&bench);
    assert_eq!(std::fs::read_to_string(extra).unwrap(), "waiting");
}

#[test]
fn leaving_a_join_never_drains_another_workers_pool() {
    for field in ["pool", "state", "tokens", "hub"] {
        let bench = joined();
        let other = joined();
        let mut file = bench.file();
        file[field] = if field == "hub" {
            json!("https://other.example.com")
        } else {
            other.file()[field].clone()
        };
        files::write_private(&bench.folder().workers(), &file.to_string()).unwrap();
        bench.refused(&["leave", "--yes"]);
        assert!(bench.installed.borrow().is_some());
        assert!(!other.folder().pool().join(paths::POOL_DRAIN).exists());
        assert!(!bench.folder().pool().join(paths::POOL_DRAIN).exists());
        still_joined(&bench);
    }
}

#[test]
fn a_linked_workers_file_or_state_cannot_authorize_cleanup() {
    for name in ["workers.json", "pool", "tokens", "state", "state/slots"] {
        let bench = joined();
        let path = bench.folder().0.join(name);
        let original = bench.root.path().join("original");
        std::fs::rename(&path, &original).unwrap();
        std::os::unix::fs::symlink(&original, &path).unwrap();
        bench.refused(&["leave", "--yes"]);
        assert!(bench.installed.borrow().is_some(), "{name}");
        assert!(original.exists());
        assert!(!bench.folder().pool().join(paths::POOL_DRAIN).exists());
        still_joined(&bench);
    }
}

#[test]
fn a_missing_workers_file_cannot_authorize_discarding_the_last_device_record() {
    let bench = joined();
    let folder = bench.folder();
    std::fs::remove_file(folder.workers()).unwrap();
    bench.refused(&["leave", "--yes"]);
    assert!(bench.installed.borrow().is_some());
    assert_eq!(bench.record().devices.len(), 1);
    assert!(folder.token(1).is_file());
    assert!(!folder.pool().join(paths::POOL_DRAIN).exists());
}

#[test]
fn a_damaged_record_calls_for_restoring_the_existing_join() {
    let bench = joined();
    let folder = bench.folder();
    let original = bench.file();
    let token = std::fs::read(folder.token(1)).unwrap();
    files::write_private(&folder.0.join("join.json"), "{").unwrap();
    let message = bench.refused(&[SECOND, "--yes"]);
    assert!(message.contains("Restore the original join.json"));
    assert_eq!(bench.file(), original);
    assert_eq!(bench.exchanged.borrow().len(), 1);
    assert_eq!(std::fs::read(folder.token(1)).unwrap(), token);
}

#[test]
fn a_missing_join_record_cannot_authorize_overwriting_the_workers_file() {
    let bench = joined();
    let folder = bench.folder();
    let original = bench.file();
    let token = std::fs::read(folder.token(1)).unwrap();
    std::fs::remove_file(folder.0.join("join.json")).unwrap();
    bench.refused(&[SECOND, "--yes"]);
    assert_eq!(bench.file(), original);
    assert_eq!(bench.installs.get(), 1);
    assert_eq!(bench.exchanged.borrow().len(), 1);
    assert_eq!(std::fs::read(folder.token(1)).unwrap(), token);
}

#[test]
fn a_worker_stop_or_empty_is_not_an_approval_to_delete_changed_state() {
    fn change_file(bench: &Bench) {
        let mut file = bench.file();
        file["hub_updates"] = json!(true);
        files::write_private(&bench.folder().workers(), &file.to_string()).unwrap();
    }
    fn replace_state(bench: &Bench) {
        let state = bench.folder().state();
        std::fs::rename(&state, bench.root.path().join("original")).unwrap();
        files::private_folder(&state.join("slots/1/daemon")).unwrap();
    }
    fn restart(bench: &Bench) {
        *bench.installed.borrow_mut() = Some(bench.folder().workers());
    }
    for change in [change_file as fn(&Bench), replace_state, restart] {
        for before_empty in [true, false] {
            let bench = joined();
            if before_empty {
                bench.on_stop.set(Some(change));
            } else {
                bench.on_empty.set(Some(change));
            }
            bench.refused(&["leave", "--yes"]);
            if before_empty {
                assert!(!bench.folder().pool().join(paths::POOL_DRAIN).exists());
            }
            still_joined(&bench);
        }
    }
    for reply in [
        json!({"applied": true, "clean": false}),
        json!({"applied": false, "clean": true}),
        json!({}),
    ] {
        let bench = joined();
        *bench.empty_reply.borrow_mut() = Some(reply);
        bench.refused(&["leave", "--yes"]);
        still_joined(&bench);
    }
}

#[test]
fn leaving_cannot_be_redirected_when_cleanup_starts() {
    let bench = joined();
    let other = bench.root.path().join("other-pool");
    files::private_folder(&other.join("1")).unwrap();
    bench.before_empty.set(Some(|bench| {
        let mut changed = bench.file();
        changed["pool"] = json!(bench.root.path().join("other-pool"));
        files::write_private(&bench.folder().workers(), &changed.to_string()).unwrap();
    }));
    bench.refused(&["leave", "--yes"]);
    assert!(bench.before_empty.take().is_none());
    assert!(!other.join(paths::POOL_DRAIN).exists());
    still_joined(&bench);
}

#[test]
fn leaving_refuses_a_replaced_pool_state_or_supervisor_lock_before_draining() {
    fn replace(bench: &Bench, path: &Path) {
        std::fs::rename(path, bench.root.path().join("original")).unwrap();
        files::private_folder(path).unwrap();
    }
    let changes: [fn(&Bench); 3] = [
        |bench| replace(bench, &bench.folder().pool()),
        |bench| replace(bench, &bench.folder().state()),
        |bench| {
            let file = WorkersFile::load(&bench.folder().workers()).unwrap();
            replace(bench, &paths::supervisor_lock(&file));
        },
    ];
    for change in changes {
        let bench = joined();
        bench.before_empty.set(Some(change));
        bench.refused(&["leave", "--yes"]);
        let old = bench.root.path().join("original");
        assert!(old.exists());
        assert!(!old.join(paths::POOL_DRAIN).exists());
        assert!(!bench.folder().pool().join(paths::POOL_DRAIN).exists());
        still_joined(&bench);
    }
}

#[test]
fn leaving_excludes_a_new_supervisor_through_cleanup() {
    let bench = joined();
    let file = WorkersFile::load(&bench.folder().workers()).unwrap();
    files::private_folder(&paths::supervisor_lock(&file)).unwrap();
    fn competing_supervisor(bench: &Bench) {
        let file = WorkersFile::load(&bench.folder().workers()).unwrap();
        for path in [&paths::supervisor_lock(&file), &file.state] {
            assert!(DirLock::try_take(path).unwrap().is_none());
        }
        assert!(!paths::empty_request(&file).exists());
    }
    bench.before_empty.set(Some(competing_supervisor));
    bench.on_empty.set(Some(competing_supervisor));
    assert_eq!(bench.run(&["leave", "--yes"]).unwrap(), exit::OK);
    assert!(bench.before_empty.take().is_none());
    assert!(bench.on_empty.take().is_none());
    assert!(!bench.folder().0.exists());
}

#[test]
fn another_supervisor_using_this_pool_is_never_drained() {
    let bench = joined();
    let file = WorkersFile::load(&bench.folder().workers()).unwrap();
    let path = paths::supervisor_lock(&file);
    files::private_folder(&path).unwrap();
    let lock = DirLock::try_take(&path).unwrap().unwrap();
    bench.refused(&["leave", "--yes"]);
    assert!(!file.pool.join(paths::POOL_DRAIN).exists());
    still_joined(&bench);
    drop(lock);
    assert_eq!(bench.run(&["leave", "--yes"]).unwrap(), exit::OK);
}

#[test]
fn a_worker_using_the_pool_slot_keeps_its_files() {
    let bench = joined();
    let file = WorkersFile::load(&bench.folder().workers()).unwrap();
    let set = file.daemon_state(1).join(recover::SIMULATORS);
    files::private_folder(&set).unwrap();
    for path in [
        file.pool.join("1"),
        file.slot_dir(1),
        file.daemon_state(1),
        set,
    ] {
        let lock = DirLock::try_take(&path).unwrap().unwrap();
        bench.refused(&["leave", "--yes"]);
        still_joined(&bench);
        assert!(path.is_dir());
        drop(lock);
    }
    assert_eq!(bench.run(&["leave", "--yes"]).unwrap(), exit::OK);
    assert!(!bench.folder().0.exists());
}

#[test]
fn a_clean_worker_report_does_not_allow_deleting_an_unknown_occupant() {
    let bench = joined();
    let file = WorkersFile::load(&bench.folder().workers()).unwrap();
    for path in [
        file.pool.join("1").join(marker::OCCUPIED),
        file.pool
            .join("1")
            .join(format!("{}other", marker::PREPARING)),
        file.daemon_state(1).join(recover::EMULATORS),
    ] {
        files::private_folder(&path).unwrap();
        *bench.empty_reply.borrow_mut() = Some(json!({"applied": true, "clean": true}));
        bench.refused(&["leave", "--yes"]);
        still_joined(&bench);
        assert!(path.is_dir());
        std::fs::remove_dir(path).unwrap();
    }
    assert_eq!(bench.run(&["leave", "--yes"]).unwrap(), exit::OK);
}

#[test]
fn leaving_preserves_a_renamed_or_unexpected_pool_slot_and_its_occupant() {
    for name in ["old", "01", "17", ".tether-unrelated"] {
        let bench = joined();
        let pool = bench.folder().pool();
        let slot = pool.join("1");
        let moved = pool.join(name);
        let lock = DirLock::try_take(&slot).unwrap().unwrap();
        files::private_folder(&slot.join(marker::OCCUPIED)).unwrap();
        std::fs::rename(&slot, &moved).unwrap();
        files::private_folder(&slot).unwrap();
        bench.refused(&["leave", "--yes"]);
        still_joined(&bench);
        drop(lock);
        bench.refused(&["leave", "--yes"]);
        assert!(moved.join(marker::OCCUPIED).is_dir());
        assert!(!bench.folder().0.join(".leave.json").exists());
    }
}

#[test]
fn leaving_preserves_unrelated_private_folders_inside_the_joined_layout() {
    for path in [
        "pool/1/other",
        "pool/.tether-warm-boots/old",
        "state/old",
        "state/slots/1/daemon/other",
        "tokens/old",
    ] {
        let bench = joined();
        let unexpected = bench.folder().0.join(path);
        files::private_folder(&unexpected).unwrap();
        files::write_private(&unexpected.join("keep"), "mine").unwrap();
        bench.refused(&["leave", "--yes"]);
        still_joined(&bench);
        assert!(unexpected.join("keep").is_file());
    }
}

#[test]
fn leaving_accepts_the_supervisor_and_pool_metadata_after_boot_locks_are_released() {
    let bench = joined();
    let folder = bench.folder();
    for path in [
        "pool/1/.tether-on-demand",
        "pool/1/.tether-android-only",
        "pool/.tether-warm-boots/1",
        "pool/.tether-events",
        "pool/.tether-kinds",
        "pool/.tether-removals",
        "pool/.tether-images",
        "pool/.tether-preparations",
        "state/updates",
    ] {
        files::private_folder(&folder.0.join(path)).unwrap();
    }
    for path in [
        "pool/.tether-workers",
        "pool/.tether-reported",
        "state/slots/1/current.log",
        "state/slots/1/current.err",
        "state/status.json",
    ] {
        files::write_private(&folder.0.join(path), "worker data").unwrap();
    }
    let permit = DirLock::try_take(&folder.pool().join(".tether-warm-boots/1"))
        .unwrap()
        .unwrap();
    bench.refused(&["leave", "--yes"]);
    still_joined(&bench);
    drop(permit);
    assert_eq!(bench.run(&["leave", "--yes"]).unwrap(), exit::OK);
    assert!(!folder.0.exists());
}

fn queue_save(bench: &Bench) {
    use tether_hub_link::protocol::{HostEvent, HostEventKind, More};
    use tether_hub_link::spool::Spool;

    let end = HostEvent {
        reason: Some("interrupted".into()),
        more: Some(Box::new(More {
            slot: Some(1),
            save: Some("save-1".into()),
            baseline: Some("shop@1".into()),
            ..More::default()
        })),
        ..HostEvent::new(HostEventKind::BaselineSaveEnded, 1_700_000_001)
    };
    Spool::of_pool(&bench.folder().pool())
        .add(&[HostEvent::new(HostEventKind::Purged, 1_700_000_000), end])
        .unwrap();
}

#[test]
fn leaving_events_waits_for_a_save_in_the_pool_spool_or_an_interrupted_write() {
    for name in ["events.json", "events.new"] {
        let bench = joined();
        let folder = bench.folder();
        queue_save(&bench);
        let events = folder.pool().join(".tether-events/events.json");
        let path = events.with_file_name(name);
        let bytes = std::fs::read(&events).unwrap();
        let mut sent: Value = serde_json::from_slice(&bytes).unwrap();
        sent["events"] = json!([]);
        if path != events {
            std::fs::rename(&events, &path).unwrap();
            files::write_private(&events, &sent.to_string()).unwrap();
        }
        bench.refused(&["leave", "--yes"]);
        still_joined(&bench);
        assert!(bench.installed.borrow().is_some());
        assert_eq!(std::fs::read(&path).unwrap(), bytes);

        // The worker finished the write and acknowledged the batch.
        if path != events {
            std::fs::rename(&path, &events).unwrap();
        }
        files::write_private(&events, &sent.to_string()).unwrap();
        assert_eq!(bench.run(&["leave", "--yes"]).unwrap(), exit::OK);
        assert!(!folder.0.exists());
    }
}

#[test]
fn leaving_events_keeps_damaged_files_before_a_drain_can_replace_them() {
    for (name, body) in [
        ("events.json", "{"),
        ("events.new", ""),
        ("events.json", r#"{"version":2,"pool":"pool","events":[]}"#),
        (
            "events.new",
            r#"{"version":1,"pool":"pool","events":[{"event":"unknown","at":1}]}"#,
        ),
    ] {
        let bench = joined();
        let spool = bench.folder().pool().join(".tether-events");
        files::private_folder(&spool).unwrap();
        let path = spool.join(name);
        files::write_private(&path, body).unwrap();
        bench.refused(&["leave", "--yes"]);
        still_joined(&bench);
        assert!(bench.installed.borrow().is_some());
        assert_eq!(std::fs::read_to_string(&path).unwrap(), body);
    }
}

#[test]
fn leaving_events_rechecks_for_a_save_at_shutdown_and_during_the_drain() {
    for stopped in [true, false] {
        let bench = joined();
        if stopped {
            bench.on_stop.set(Some(queue_save));
            bench
                .before_empty
                .set(Some(|_| panic!("a save is waiting")));
        } else {
            bench.on_empty.set(Some(queue_save));
        }
        bench.refused(&["leave", "--yes"]);
        still_joined(&bench);
        assert!(
            bench
                .folder()
                .pool()
                .join(".tether-events/events.json")
                .is_file()
        );
        assert!(!bench.folder().0.join(".leave.json").exists());
    }
}

#[test]
fn leaving_events_accepts_ordinary_events_and_keeps_the_spool_locked_on_resume() {
    use rustix::fs::{FlockOperation, flock};
    use tether_hub_link::protocol::{HostEvent, HostEventKind};
    use tether_hub_link::spool::Spool;

    let bench = joined();
    let folder = bench.folder();
    Spool::of_pool(&folder.pool())
        .add(&[HostEvent::new(HostEventKind::Purged, 1_700_000_000)])
        .unwrap();
    STOP_AFTER.with(|stop| stop.replace(Some(folder.workers())));
    assert_eq!(
        bench.refused(&["leave", "--yes"]),
        "Interrupted test cleanup."
    );
    let pending = cleanup::Pending::load(&folder).unwrap().unwrap();
    pending
        .finish(&folder, true, || {
            let lock = std::fs::File::open(folder.pool().join(".tether-events/lock")).unwrap();
            assert!(flock(&lock, FlockOperation::NonBlockingLockExclusive).is_err());
            Ok(())
        })
        .unwrap();
    assert!(!folder.0.exists());
}

#[test]
fn leaving_preserves_pending_save_notifications_until_delivery() {
    let bench = joined();
    let pool = bench.folder().pool();
    let retry = pool.join(".tether-save-ends");
    files::private_folder(&retry).unwrap();
    for name in ["events.json", "events.new", "unexpected"] {
        let pending = retry.join(name);
        files::write_private(&pending, "undelivered").unwrap();
        bench.refused(&["leave", "--yes"]);
        still_joined(&bench);
        assert!(bench.installed.borrow().is_some());
        assert!(!pool.join(paths::POOL_DRAIN).exists());
        assert_eq!(std::fs::read_to_string(&pending).unwrap(), "undelivered");
        std::fs::remove_file(&pending).unwrap();
    }
    assert_eq!(bench.run(&["leave", "--yes"]).unwrap(), exit::OK);
    assert!(!retry.exists());
}

#[test]
fn leaving_preserves_the_service_when_the_save_retry_folder_is_unsafe_or_busy() {
    use std::os::unix::fs::{PermissionsExt, symlink};

    let bench = joined();
    let pool = bench.folder().pool();
    let retry = pool.join(".tether-save-ends");
    let refuse = || {
        bench.refused(&["leave", "--yes"]);
        still_joined(&bench);
        assert!(bench.installed.borrow().is_some());
        assert!(!pool.join(paths::POOL_DRAIN).exists());
    };
    let outside = bench.root.path().join("empty");
    files::private_folder(&outside).unwrap();
    symlink(&outside, &retry).unwrap();
    refuse();
    assert_eq!(std::fs::read_link(&retry).unwrap(), outside);
    std::fs::remove_file(&retry).unwrap();
    files::private_folder(&retry).unwrap();
    std::fs::set_permissions(&retry, std::fs::Permissions::from_mode(0o755)).unwrap();
    refuse();
    std::fs::set_permissions(&retry, std::fs::Permissions::from_mode(0o700)).unwrap();
    let lock = DirLock::try_take(&retry).unwrap().unwrap();
    refuse();
    drop(lock);
    assert_eq!(bench.run(&["leave", "--yes"]).unwrap(), exit::OK);
    assert!(outside.is_dir());
}

#[test]
fn leaving_rechecks_save_retries_after_service_shutdown_before_draining() {
    let bench = joined();
    bench.on_stop.set(Some(|bench| {
        let retry = bench.folder().pool().join(".tether-save-ends");
        files::private_folder(&retry).unwrap();
        files::write_private(&retry.join("events.json"), "undelivered").unwrap();
    }));
    bench
        .before_empty
        .set(Some(|_| panic!("a save retry is waiting")));
    bench.refused(&["leave", "--yes"]);
    still_joined(&bench);
    assert!(!bench.folder().pool().join(paths::POOL_DRAIN).exists());
}

#[test]
fn leaving_waits_until_the_private_lease_registry_stops() {
    use std::os::unix::fs::PermissionsExt;
    use tether_hub_link::lease::scope::{LeaseConfig, Registry};

    let bench = joined();
    let folder = bench.folder();
    let leases = folder.state().join("slots/1/daemon/Leases");
    let registry = Registry::open(&LeaseConfig {
        folder: leases.clone(),
        features: vec![],
        ports: None,
        keep_free: 0,
    })
    .unwrap();
    let session = registry.session_folder();
    let mode = |path: &Path| std::fs::metadata(path).unwrap().permissions().mode() & 0o777;
    assert_eq!(mode(&leases), 0o700);
    assert_eq!(mode(session), 0o700);
    let locks = [leases.join(".registry.lock"), session.join(".lock")];
    for path in &locks {
        assert_eq!(mode(path), 0o600);
    }
    bench.refused(&["leave", "--yes"]);
    still_joined(&bench);
    drop(registry);
    assert_eq!(bench.run(&["leave", "--yes"]).unwrap(), exit::OK);
    assert!(!folder.0.exists());
}

#[test]
fn leaving_accepts_empty_legacy_lease_locks_and_rechecks_them_on_retry() {
    use rustix::fs::{FlockOperation, flock};
    use std::os::unix::fs::PermissionsExt;

    let bench = joined();
    let folder = bench.folder();
    let leases = folder.state().join("slots/1/daemon/Leases");
    let session = leases.join("aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa");
    files::private_folder(&session).unwrap();
    let locks = [leases.join(".registry.lock"), session.join(".lock")];
    for path in &locks {
        files::write_private(path, "").unwrap();
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o644)).unwrap();
    }
    STOP_AFTER.with(|stop| stop.replace(Some(folder.workers())));
    assert_eq!(
        bench.refused(&["leave", "--yes"]),
        "Interrupted test cleanup."
    );
    for path in &locks {
        let held = std::fs::File::open(path).unwrap();
        flock(&held, FlockOperation::NonBlockingLockExclusive).unwrap();
        bench.refused(&["leave", "--yes"]);
        assert!(folder.pool().is_dir());
        assert!(path.is_file());
    }
    assert_eq!(bench.run(&["leave", "--yes"]).unwrap(), exit::OK);
    assert!(!folder.0.exists());
}

#[test]
fn leaving_keeps_nonempty_or_misplaced_lease_locks_and_unexpected_files() {
    for (path, text) in [
        ("Leases/.registry.lock", "keep"),
        ("Leases/.lock", ""),
        ("Leases/not-a-session/.lock", ""),
        ("Leases/.registry.lock.bak", ""),
        ("Leases/aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa/private", "keep"),
    ] {
        let bench = joined();
        let path = bench.folder().state().join("slots/1/daemon").join(path);
        files::private_folder(path.parent().unwrap()).unwrap();
        files::write_private(&path, text).unwrap();
        bench.refused(&["leave", "--yes"]);
        still_joined(&bench);
        assert!(path.is_file());
    }
}

#[test]
fn a_failed_restart_keeps_the_drain_until_a_successful_rejoin() {
    let bench = joined();
    let drain = bench.folder().pool().join(paths::POOL_DRAIN);
    bench.stuck.set(true);
    bench.refused(&["leave", "--yes"]);
    bench.broken.set(true);
    bench.refused(&["--yes"]);
    assert!(drain.is_dir());
    still_joined(&bench);
    bench.broken.set(false);
    assert_eq!(bench.run(&["--yes"]).unwrap(), exit::OK);
    assert!(!drain.exists());
    assert_eq!(bench.exchanged.borrow().len(), 1);
}

#[test]
fn a_failed_foreground_start_closes_the_original_pool_again() {
    let bench = joined();
    let drain = bench.folder().pool().join(paths::POOL_DRAIN);
    bench.stuck.set(true);
    bench.refused(&["leave", "--yes"]);
    bench.broken.set(true);
    bench.refused(&["--yes", "--foreground"]);
    assert!(drain.is_dir());
    still_joined(&bench);
}

#[test]
fn retry_an_added_device_when_its_first_restart_failed() {
    let bench = joined();
    bench.broken.set(true);
    bench.refused(&[SECOND, "--yes"]);
    assert_eq!(bench.file()["limits"]["total"], 1);
    assert_eq!(bench.record().devices.len(), 2);
    assert!(bench.folder().token(2).is_file());
    bench.broken.set(false);
    assert_eq!(bench.run(&["--yes"]).unwrap(), exit::OK);
    assert_eq!(bench.file()["limits"]["total"], 2);
    assert_eq!(bench.exchanged.borrow().len(), 2);
    assert_eq!(bench.installs.get(), 2);
    assert_eq!(bench.run(&["leave", "--yes"]).unwrap(), exit::OK);
}

#[test]
fn retry_an_interrupted_addition_after_writing_the_workers_file() {
    let bench = joined();
    bench.with(|world| {
        let before = bench.record();
        let choice = before.choice.clone();
        let link = Link::parse(SECOND).unwrap();
        let record = world.enroll(Some(&link), Some(before), choice).unwrap();
        world.prepare(&record, true).unwrap();
        // Interrupted before service.install, so neither a restart nor a rollback.
    });
    assert_eq!(bench.file()["limits"]["total"], 2);
    assert_eq!(bench.told()["ready"], 1);
    assert_eq!(bench.run(&["--yes"]).unwrap(), exit::OK);
    assert_eq!(bench.told()["ready"], 2);
    assert_eq!(bench.run(&["--yes"]).unwrap(), exit::OK);
    assert_eq!(bench.installs.get(), 2);
    assert_eq!(bench.exchanged.borrow().len(), 2);
}

#[test]
fn retry_an_interrupted_permission_change_before_or_after_writing_the_workers_file() {
    for prepared in [false, true] {
        let bench = joined();
        bench.with(|world| {
            let before = bench.record();
            let mut choice = before.choice.clone();
            choice.allowed.clear();
            let record = world.enroll(None, Some(before), choice).unwrap();
            if prepared {
                world.prepare(&record, false).unwrap();
            }
        });
        assert_eq!(bench.run(&["--yes"]).unwrap(), exit::OK);
        assert_eq!(bench.file()["limits"]["approve"], json!([]));
        assert_eq!(bench.run(&["--yes"]).unwrap(), exit::OK);
        assert_eq!(bench.installs.get(), 2);
        assert_eq!(bench.exchanged.borrow().len(), 1);
    }
}

#[test]
fn retry_an_older_join_when_the_disk_permissions_or_running_slot_count_disagree() {
    let bench = joined();
    let mut record = bench.record();
    record.choice.allowed.clear();
    record.save(&bench.folder()).unwrap();
    assert_eq!(bench.run(&["--yes"]).unwrap(), exit::OK);
    assert_eq!(bench.file()["limits"]["approve"], json!([]));
    assert_eq!(bench.run(&[SECOND, "--yes"]).unwrap(), exit::OK);
    bench.installed_slots.set(1);
    assert_eq!(bench.run(&["--yes"]).unwrap(), exit::OK);
    assert_eq!(bench.told()["ready"], 2);
    assert_eq!(bench.run(&["--yes"]).unwrap(), exit::OK);
    assert_eq!(bench.installs.get(), 4);
    assert_eq!(bench.exchanged.borrow().len(), 2);
}

#[test]
fn retry_an_older_join_after_only_the_android_choice_was_saved() {
    let mut bench = joined();
    // A join from before the restart flag could stop between join.json and workers.json.
    let mut record = bench.record();
    record.choice.android = vec![bench.images[1].package()];
    record.save(&bench.folder()).unwrap();
    let before = bench.file();
    let id = "android-35-google-apis-playstore@1";

    // Finding a difference must not make a recipe or disturb a held device.
    bench.slots.set("held");
    bench.keys = Some(b"\r\r");
    assert_eq!(bench.run(&[]).unwrap(), exit::OK);
    assert_eq!(bench.installs.get(), 1);
    assert_eq!(bench.file(), before);
    assert!(Baseline::load(&bench.folder().pool(), id).is_err());

    bench.slots.set("ready");
    assert_eq!(bench.run(&["--yes"]).unwrap(), exit::OK);
    let file = bench.file();
    let pin = file["targets"][0]["baseline"].as_str().unwrap();
    let recipe = Baseline::load(&bench.folder().pool(), pin).unwrap();
    assert_eq!(recipe.id(), id);
    assert_eq!(pin, recipe.pin());
    assert_eq!(bench.run(&["--yes"]).unwrap(), exit::OK);
    assert_eq!(bench.installs.get(), 2);
    assert_eq!(bench.exchanged.borrow().len(), 1);
}

#[test]
fn retry_an_older_join_drops_permissions_outside_the_saved_choice() {
    let bench = Bench::new();
    bench.run(&[LINK, "--allow", "none", "--yes"]).unwrap();
    let expected = bench.file();
    for (key, value) in [("remote_remove", json!(true)), ("save", json!(["qa-*"]))] {
        let mut file = expected.clone();
        file[key] = value;
        files::write_private(&bench.folder().workers(), &file.to_string()).unwrap();
        assert_eq!(bench.run(&["--yes"]).unwrap(), exit::OK);
        assert_eq!(bench.file(), expected);
        assert_eq!(bench.run(&["--yes"]).unwrap(), exit::OK);
    }
    assert_eq!(bench.installs.get(), 3);
    assert_eq!(bench.exchanged.borrow().len(), 1);
}

#[test]
fn retry_an_older_join_respects_the_saved_order_of_two_targets() {
    let bench = joined();
    bench.run(&[SECOND, "--yes", "--android", "36,35"]).unwrap();
    bench.run(&[SECOND, "--yes"]).unwrap();
    let before = bench.file();
    let mut record = bench.record();
    record.choice.android.reverse();
    record.save(&bench.folder()).unwrap();

    assert_eq!(bench.run(&["--yes"]).unwrap(), exit::OK);
    let file = bench.file();
    let targets = &file["targets"];
    assert_eq!(targets[0]["baseline"], before["targets"][1]["baseline"]);
    assert_eq!(targets[1]["baseline"], before["targets"][0]["baseline"]);
    assert_eq!(targets[0]["started"], 2);
    assert_eq!(targets[1]["started"], 1);
    assert_eq!(bench.run(&["--yes"]).unwrap(), exit::OK);
    assert_eq!(bench.installs.get(), 4);
    assert_eq!(bench.exchanged.borrow().len(), 3);
}

// Interrupt exactly after one successful deletion. No permissions or timing assumptions.
thread_local! {
    static STOP_AFTER: RefCell<Option<PathBuf>> = const { RefCell::new(None) };
}

pub(super) fn removed(path: &Path) -> Result<(), String> {
    STOP_AFTER.with(|stop| {
        if stop.borrow().as_deref() == Some(path) {
            stop.take();
            return Err("Interrupted test cleanup.".into());
        }
        Ok(())
    })
}

fn interrupted_leave(after: &str) -> Bench {
    let bench = joined();
    let folder = bench.folder();
    files::write_private(&folder.0.join("keep"), "unrelated").unwrap();
    STOP_AFTER.with(|stop| stop.replace(Some(folder.0.join(after))));
    let error = bench.refused(&["leave", "--yes"]);
    assert_eq!(error, "Interrupted test cleanup.");
    assert!(!folder.0.join(after).exists());
    assert!(bench.installed.borrow().is_none());
    bench
        .before_empty
        .set(Some(|_| panic!("the pool was already emptied")));
    bench
}

#[test]
fn a_committed_leave_can_finish_after_each_removal_without_draining_again() {
    for after in [
        "workers.json",
        "pool/1",
        "pool",
        "state/slots/1/daemon",
        "state",
        "tokens/1",
        "tokens",
        "join.json",
    ] {
        let bench = interrupted_leave(after);
        let folder = bench.folder();
        bench.refused(&["leave", "--json"]);
        bench.refused(&[SECOND, "--yes"]);
        assert_eq!(bench.exchanged.borrow().len(), 1);
        assert_eq!(bench.run(&["leave", "--yes"]).unwrap(), exit::OK);
        assert_eq!(std::fs::read_dir(&folder.0).unwrap().count(), 1);
        assert_eq!(
            std::fs::read_to_string(folder.0.join("keep")).unwrap(),
            "unrelated"
        );
        assert_eq!(bench.run(&["leave", "--yes"]).unwrap(), exit::OK);
    }
}

#[test]
fn a_cleanup_retry_refuses_changed_linked_new_or_missing_entries_before_removing_anything() {
    for change in [
        "state",
        "pool",
        "file",
        "link",
        "hardlink",
        "extra",
        "missing",
        "receipt",
        "copied receipt",
    ] {
        let bench = interrupted_leave("pool");
        let folder = bench.folder();
        let original = bench.root.path().join("original");
        let token = folder.token(1);
        match change {
            "state" => {
                std::fs::rename(folder.state(), &original).unwrap();
                files::private_folder(&folder.state().join("slots")).unwrap();
            }
            "pool" => files::private_folder(&folder.pool()).unwrap(),
            "file" => {
                std::fs::rename(&token, &original).unwrap();
                files::write_private(&token, "replacement").unwrap();
            }
            "link" => {
                std::fs::rename(&token, &original).unwrap();
                std::os::unix::fs::symlink(&original, &token).unwrap();
            }
            "hardlink" => std::fs::hard_link(&token, &original).unwrap(),
            "extra" => files::write_private(&folder.tokens().join("keep"), "mine").unwrap(),
            "missing" => std::fs::remove_file(&token).unwrap(),
            "receipt" => files::write_private(&folder.0.join(".leave.json"), "{}").unwrap(),
            "copied receipt" => {
                let path = folder.0.join(".leave.json");
                files::write_private(&path, &std::fs::read_to_string(&path).unwrap()).unwrap();
            }
            _ => unreachable!(),
        }
        assert!(bench.run(&["leave", "--yes"]).is_err(), "{change}");
        assert!(folder.state().join("slots").is_dir(), "{change}");
        assert!(folder.0.join("join.json").is_file(), "{change}");
        assert!(folder.tokens().is_dir(), "{change}");
        if change != "missing" {
            assert!(token.is_file(), "{change}");
        }
    }
}

#[test]
fn a_new_empty_pool_is_preserved_even_if_it_reuses_the_removed_inode() {
    use std::os::unix::fs::MetadataExt;

    let bench = interrupted_leave("pool");
    let folder = bench.folder();
    files::private_folder(&folder.pool()).unwrap();
    // Simulate immediate inode reuse even on a filesystem that allocated a
    // different number. Keep the cleanup record itself on its original inode.
    let path = folder.0.join(".leave.json");
    let mut receipt: Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
    let pool = receipt["entries"]
        .as_array_mut()
        .unwrap()
        .iter_mut()
        .find(|entry| entry["path"] == "pool")
        .unwrap();
    pool["id"][1] = json!(std::fs::metadata(folder.pool()).unwrap().ino());
    std::fs::write(&path, serde_json::to_vec(&receipt).unwrap()).unwrap();

    bench.refused(&["leave", "--yes"]);
    assert!(folder.pool().is_dir());
    assert!(folder.state().join("slots").is_dir());
    assert!(folder.token(1).is_file());
    assert!(path.is_file());
}

#[test]
fn a_cleanup_retry_requires_the_service_still_stopped_and_the_surviving_locks() {
    let bench = interrupted_leave("pool");
    let folder = bench.folder();
    *bench.installed.borrow_mut() = Some(folder.workers());
    bench.refused(&["leave", "--yes"]);
    assert!(bench.installed.borrow_mut().take().is_some());
    for path in [folder.state(), folder.state().join("slots/1/daemon")] {
        let _busy = DirLock::try_take(&path).unwrap().unwrap();
        bench.refused(&["leave", "--yes"]);
        assert!(folder.token(1).is_file());
    }
    assert_eq!(bench.run(&["leave", "--yes"]).unwrap(), exit::OK);
}

#[test]
fn a_replacement_during_the_service_check_preserves_both_folders() {
    let bench = interrupted_leave("pool");
    let folder = bench.folder();
    let original = bench.root.path().join("original");
    let pending = cleanup::Pending::load(&folder).unwrap().unwrap();
    let result = pending.finish(&folder, true, || {
        std::fs::rename(folder.state(), &original).unwrap();
        files::private_folder(&folder.state().join("slots"))?;
        Ok(())
    });
    assert!(result.is_err());
    assert!(original.join("slots/1/daemon").is_dir());
    assert!(folder.state().join("slots").is_dir());
    assert!(folder.token(1).is_file());
}

#[test]
fn leaving_waits_for_a_retried_save_even_after_it_reaches_the_pool_spool() {
    use tether_hub_link::protocol::{HostEvent, HostEventKind, More};
    use tether_hub_link::spool::{Spool, save_event_id};

    let bench = joined();
    let pool = bench.folder().pool();
    let spool = Spool::of_pool(&pool);
    spool
        .add(&[HostEvent::new(HostEventKind::Purged, 1_700_000_000)])
        .unwrap();
    let lock = std::fs::File::open(pool.join(".tether-events/lock")).unwrap();
    lock.try_lock().unwrap();
    let id = save_event_id("save-1");
    spool
        .save_ends(&[HostEvent {
            reason: Some("interrupted".into()),
            more: Some(Box::new(More {
                slot: Some(1),
                id: Some(id.clone()),
                save: Some("save-1".into()),
                baseline: Some("shop@1".into()),
                ..More::default()
            })),
            ..HostEvent::new(HostEventKind::BaselineSaveEnded, 1_700_000_001)
        }])
        .unwrap();
    let pending = pool.join(".tether-save-ends/events.json");
    assert!(pending.exists());
    drop(lock);
    bench.refused(&["leave", "--yes"]);
    still_joined(&bench);
    assert!(bench.installed.borrow().is_some());
    assert!(!pool.join(paths::POOL_DRAIN).exists());
    spool.save_ends(&[]).unwrap();
    assert!(!pending.exists());

    let path = pool.join(".tether-events/events.json");
    let bytes = std::fs::read(&path).unwrap();
    let mut batch: Value = serde_json::from_slice(&bytes).unwrap();
    let events: Vec<HostEvent> = serde_json::from_value(batch["events"].clone()).unwrap();
    assert_eq!(events.len(), 2);
    assert_eq!(events[1].event, HostEventKind::BaselineSaveEnded);
    assert_eq!(events[1].more.as_ref().unwrap().id.as_ref(), Some(&id));
    bench.refused(&["leave", "--yes"]);
    still_joined(&bench);
    assert!(bench.installed.borrow().is_some());
    assert!(!pool.join(paths::POOL_DRAIN).exists());
    assert_eq!(std::fs::read(&path).unwrap(), bytes);

    // Model the empty queue after the worker gets its receipt.
    batch["events"] = json!([]);
    files::write_private(&path, &batch.to_string()).unwrap();
    assert_eq!(bench.run(&["leave", "--yes"]).unwrap(), exit::OK);
    assert!(!pool.exists());
}
