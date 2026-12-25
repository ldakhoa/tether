//! A preparation from its start to the saved version, with a script in place of `tether serve`.
use std::cell::{Cell, RefCell};
use std::os::unix::fs::PermissionsExt;

use super::*;
use crate::workers::recover::{Guests, SIMULATORS};
use tether_fleet_client::worker::Kind;

const SIMULATOR: &str =
    "com.apple.CoreSimulator.SimDeviceType.iPhone-17@com.apple.CoreSimulator.SimRuntime.iOS-27-0";
const EMULATOR: &str = "pixel-9@system-images/android-36/google_apis/arm64-v8a/";
const UDID: &str = "00000000-0000-0000-0000-00000000A001";
const OTHER: &str = "00000000-0000-0000-0000-00000000A002";
const AVD: &str = "Fleet-CI-00000000-0000-0000-0000-00000000A001";

/// Makes the guest the baseline names, says what the real process says and answers its signals.
const FAKE: &str = r#"#!/usr/bin/perl
use strict; use warnings; use Fcntl qw(:flock); use File::Basename qw(dirname);
$| = 1;
my %o; my @a = @ARGV;
while (@a) { my $w = shift @a; $o{$1} = shift @a if $w =~ /^--(state-dir|fleet-baseline|socket)$/; $o{prepare} = 1 if $w eq '--fleet-prepare'; }
exit 3 unless $o{prepare};
my $b = '';
if (open(my $f, '<', dirname($0) . '/behavior')) { $b = <$f> // ''; chomp $b; }
my $state = $o{'state-dir'};
open(my $lock, '<', $state) or die;
flock($lock, LOCK_EX | LOCK_NB) or exit 6;
my ($usr1, $term) = (0, 0);
$SIG{USR1} = sub { $usr1 = 1 }; $SIG{TERM} = sub { $term = 1 };
sub put { my ($path, $text) = @_; open(my $f, '>', $path) or die; print $f $text; close $f; }
if ($b eq 'refused') { print qq({"event":"error","message":"No space for a device."}\n); exit 1; }
umask 077;
put($o{socket} . '.lock', '');
put($o{socket} . '.state', 'off');
my $device;
if ($o{'fleet-baseline'} =~ /^pixel/) {
  $device = 'Fleet-CI-00000000-0000-0000-0000-00000000A001';
  mkdir "$state/FleetAVDs"; mkdir "$state/FleetAVDs/$device.avd";
  put("$state/FleetAVDs/$device.ini", 'x'); put("$state/FleetAVDs/$device.avd/userdata-qemu.img", 'disk');
  put("$state/FleetAVDs/$device.avd/config.ini", 'x');
} else {
  $device = '00000000-0000-0000-0000-00000000A001';
  mkdir "$state/FleetDevices"; mkdir "$state/FleetDevices/$device"; mkdir "$state/FleetDevices/$device/data";
  put("$state/FleetDevices/$device/device.plist", 'plist'); put("$state/FleetDevices/$device/data/note", 'first');
}
print qq({"event":"provisioned","device":"$device"}\n);
exit 9 if $b eq 'dies';
print qq({"event":"started"}\n);
while (!$usr1 && !$term) { exit 9 if $b eq 'crashes' && -e "$state/../crash"; select(undef, undef, undef, 0.05); }
print $usr1 ? qq({"event":"prepared","device":"$device","quiet":"true"}\n) : qq({"event":"kept"}\n);
exit 0;
"#;

#[derive(Default)]
struct Fake {
    deleted: RefCell<Vec<String>>,
    runs: Cell<bool>,
    stubborn: bool,
}

impl Guests for Fake {
    fn delete_simulator(&self, set: &Path, udid: &str) -> Result<(), String> {
        self.deleted.borrow_mut().push(udid.to_owned());
        std::fs::remove_dir_all(set.join(udid)).map_err(|_| "gone".into())
    }
    fn emulator_process(&self, _: &str) -> Result<Option<i32>, String> {
        Ok(None)
    }
}

impl Machine for Fake {
    fn simulator_runs(&self, _: &Path, _: &str) -> Result<bool, String> {
        Ok(self.runs.get())
    }
    fn shut_down_simulator(&self, _: &Path, _: &str) -> Result<(), String> {
        self.runs.set(self.stubborn);
        Ok(())
    }
    fn build_of(&self, _: &Baseline) -> Option<String> {
        Some("24A434".into())
    }
}

struct World {
    _root: tempfile::TempDir,
    pool: PathBuf,
    program: PathBuf,
}

impl World {
    fn new(behavior: &str) -> Self {
        // A short path: the socket of a preparation has to fit macOS's limit.
        let root = tempfile::Builder::new()
            .prefix("tp")
            .tempdir_in("/private/tmp")
            .unwrap();
        let base = root.path().to_owned();
        let private = |path: &Path| {
            std::fs::create_dir_all(path).unwrap();
            std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o700)).unwrap();
        };
        let pool = base.join("pool");
        private(&base);
        private(&pool);
        private(&pool.join("1"));
        let program = base.join("tether");
        std::fs::write(&program, FAKE).unwrap();
        std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o700)).unwrap();
        std::fs::write(base.join("behavior"), behavior).unwrap();
        Baseline::create(&pool, "phone@1", Platform::Ios, SIMULATOR).unwrap();
        Baseline::create(&pool, "pixel@1", Platform::Android, EMULATOR).unwrap();
        Self {
            _root: root,
            pool,
            program,
        }
    }

    fn start(&self, id: &str, from: &str) -> Result<Preparation, String> {
        Preparation::start(&Start {
            pool: &self.pool,
            id,
            from,
            program: &self.program,
        })
    }

    fn ready(&self, id: &str, from: &str) -> Preparation {
        let mut prep = self.start(id, from).unwrap();
        prep.wait_until_ready().unwrap();
        prep
    }

    fn versions(&self) -> Vec<String> {
        Baseline::list(&self.pool)
            .unwrap()
            .iter()
            .map(|one| one.id().to_owned())
            .collect()
    }

    /// What a save left in the store beside complete versions.
    fn leftovers(&self) -> usize {
        std::fs::read_dir(self.pool.join(".tether-images")).map_or(0, |names| {
            names
                .flatten()
                .filter(|name| name.file_name().to_string_lossy().starts_with('.'))
                .count()
        })
    }
}

impl Drop for World {
    fn drop(&mut self) {
        for (record, _) in list(&self.pool).unwrap_or_default() {
            if let Some(pid) = child::process(record.pid, record.spawned_at) {
                child::signal(pid, Signal::KILL);
            }
        }
    }
}

fn fine(_: Step) -> Result<(), &'static str> {
    Ok(())
}

#[test]
fn a_prepared_device_becomes_one_version_and_leaves_nothing_else() {
    let world = World::new("");
    let mut prep = world.ready("shop@1", "phone@1");
    assert_eq!(prep.record.device.as_deref(), Some(UDID));
    assert_eq!(world.versions(), ["phone@1", "pixel@1"]);
    let running = list(&world.pool).unwrap();
    assert_eq!((running[0].0.id.as_str(), running[0].1), ("shop@1", true));
    assert!(
        world
            .start("shop@1", "phone@1")
            .is_err_and(|e| e.contains("already a preparation"))
    );
    let data = prep.state().join(SIMULATORS).join(UDID).join("data/note");
    std::fs::write(&data, "signed in").unwrap();

    let machine = Fake::default();
    let saved = prep.save(&machine, &mut fine).unwrap();
    assert_eq!((saved.id(), saved.kind()), ("shop@1", Kind::Image));
    let image = saved.image().unwrap();
    assert_eq!((image.source.as_str(), image.quiet), (UDID, true));
    assert_eq!(saved.spec(), SIMULATOR);
    assert!(machine.deleted.borrow().is_empty());
    prep.remove(&machine).unwrap();
    assert_eq!(*machine.deleted.borrow(), [UDID]);
    assert!(list(&world.pool).unwrap().is_empty());
    assert!(!folder(&world.pool, "shop@1").exists());
    hold(&world.pool, "shop@1").unwrap().verify().unwrap();
    // A version never changes: not even a new preparation may take its name.
    assert!(
        world
            .start("shop@1", "phone@1")
            .is_err_and(|e| e.contains("already exists"))
    );
    // The next version starts from the saved one.
    let next = world.ready("shop@2", &saved.pin());
    assert_eq!(next.record.from, saved.pin());
    next.remove(&machine).unwrap();
}

#[test]
fn discarding_a_preparation_removes_only_the_daemons_files() {
    let world = World::new("");
    let machine = Fake::default();
    let prep = world.ready("shop@1", "phone@1");
    let dir = folder(&world.pool, "shop@1");
    let other = dir.join("other.state");
    std::fs::write(&other, "keep").unwrap();
    drop(prep);
    let error = discard(&world.pool, "shop@1", &machine).unwrap_err();
    assert!(error.contains("holds something else"), "{error}");
    assert_eq!(std::fs::read_to_string(other).unwrap(), "keep");
    assert!(!dir.join("s.state").exists());
    assert!(!dir.join("s.lock").exists());
    assert_eq!(*machine.deleted.borrow(), [UDID]);
}

#[test]
fn an_android_device_is_saved_only_after_an_orderly_shutdown() {
    let world = World::new("");
    let machine = Fake::default();
    let mut prep = world.ready("work@1", "pixel@1");
    assert_eq!(prep.record.device.as_deref(), Some(AVD));
    prep.save(&machine, &mut fine).unwrap();
    prep.remove(&machine).unwrap();

    let world = World::new("");
    let mut prep = world.ready("work@1", "pixel@1");
    child::signal(prep.process().unwrap(), Signal::KILL);
    let error = prep.save(&machine, &mut fine).unwrap_err();
    assert!(error.contains("without shutting down"), "{error}");
    assert_eq!(world.versions(), ["phone@1", "pixel@1"]);
    prep.remove(&machine).unwrap();
}

#[test]
fn a_save_that_fails_at_any_step_leaves_no_version_and_can_be_repeated() {
    let world = World::new("");
    let machine = Fake::default();
    let mut prep = world.ready("shop@1", "phone@1");
    for at in [Step::Copied, Step::Written, Step::Publishing] {
        let error = prep
            .save(&machine, &mut |step| {
                if step == at {
                    Err("There is no space left.")
                } else {
                    Ok(())
                }
            })
            .unwrap_err();
        assert!(kept(&error).ends_with(KEPT));
        assert_eq!(world.versions(), ["phone@1", "pixel@1"], "{at:?}");
        assert_eq!(world.leftovers(), 0, "{at:?}");
        assert!(prep.state().join(SIMULATORS).join(UDID).is_dir());
    }
    assert!(machine.deleted.borrow().is_empty());
    prep.save(&machine, &mut fine).unwrap();
    assert!(
        prep.save(&machine, &mut fine)
            .is_err_and(|e| e.contains("already exists"))
    );
}

#[test]
fn only_the_device_the_preparation_created_is_saved_or_removed() {
    let machine = Fake::default();
    let failed = |prep: &mut Preparation, needle: &str| {
        let error = prep.save(&machine, &mut fine).unwrap_err();
        assert!(error.contains(needle), "{error}");
    };
    // The device is gone.
    let world = World::new("");
    let mut prep = world.ready("shop@1", "phone@1");
    let set = prep.state().join(SIMULATORS);
    std::fs::rename(set.join(UDID), world.pool.join("moved")).unwrap();
    failed(&mut prep, "no longer has its device");
    // Another folder stands in its place.
    std::fs::create_dir(set.join(UDID)).unwrap();
    failed(&mut prep, "replaced");
    assert!(prep.remove(&machine).is_err_and(|e| e.contains("replaced")));

    // A second device appeared, or another one instead.
    let world = World::new("");
    let mut prep = world.ready("shop@1", "phone@1");
    let set = prep.state().join(SIMULATORS);
    std::fs::create_dir(set.join(OTHER)).unwrap();
    failed(&mut prep, "more than one");
    std::fs::rename(set.join(UDID), world.pool.join("moved")).unwrap();
    failed(&mut prep, "not the one");
    drop(prep);
    assert!(discard(&world.pool, "shop@1", &machine).is_err());
    assert!(set.join(OTHER).is_dir());
    assert!(machine.deleted.borrow().is_empty());
    assert_eq!(world.versions(), ["phone@1", "pixel@1"]);
}

#[test]
fn a_simulator_whose_process_died_is_shut_down_before_it_is_saved() {
    let world = World::new("crashes");
    let mut prep = world.ready("shop@1", "phone@1");
    std::fs::write(folder(&world.pool, "shop@1").join("crash"), "").unwrap();
    assert!(recover::wait_until(Duration::from_secs(10), || !prep.running()));
    let stubborn = Fake {
        stubborn: true,
        ..Fake::default()
    };
    stubborn.runs.set(true);
    assert!(
        prep.save(&stubborn, &mut fine)
            .is_err_and(|e| e.contains("did not shut down"))
    );
    let machine = Fake::default();
    machine.runs.set(true);
    let saved = prep.save(&machine, &mut fine).unwrap();
    // Nobody waited for it to become quiet, and the version says so.
    assert!(!saved.image().unwrap().quiet);
}

#[test]
fn a_device_that_never_started_is_not_saved_and_goes_without_a_trace() {
    let machine = Fake::default();
    let world = World::new("dies");
    let mut prep = world.start("shop@1", "phone@1").unwrap();
    assert!(prep.wait_until_ready().is_err());
    assert!(
        prep.save(&machine, &mut fine)
            .is_err_and(|e| e.contains("never finished"))
    );
    drop(prep);
    discard(&world.pool, "shop@1", &machine).unwrap();
    assert_eq!(*machine.deleted.borrow(), [UDID]);
    assert!(!folder(&world.pool, "shop@1").exists());

    let world = World::new("refused");
    let mut prep = world.start("shop@1", "phone@1").unwrap();
    assert_eq!(
        prep.wait_until_ready().unwrap_err(),
        "No space for a device."
    );
    prep.remove(&machine).unwrap();
    assert!(!folder(&world.pool, "shop@1").exists());
}

#[test]
fn a_preparation_that_was_interrupted_goes_on_and_a_half_made_one_can_be_discarded() {
    let world = World::new("");
    // The command ended before it saw the device; its process went on.
    drop(world.start("shop@1", "phone@1").unwrap());
    let mut prep = Preparation::open(&world.pool, "shop@1").unwrap();
    assert!(Preparation::open(&world.pool, "shop@1").is_err_and(|e| e.contains("Another command")));
    prep.save(&Fake::default(), &mut fine).unwrap();
    // Killed between its folder and its record.
    let half = folder(&world.pool, "half@1");
    for path in [half.clone(), half.join(STATE)] {
        std::fs::create_dir(&path).unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o700)).unwrap();
    }
    assert!(Preparation::open(&world.pool, "half@1").is_err());
    discard(&world.pool, "half@1", &Fake::default()).unwrap();
    assert!(!half.exists());
    assert!(discard(&world.pool, "none@1", &Fake::default()).is_err());
}

#[test]
fn a_drained_pool_and_a_missing_program_start_nothing() {
    let world = World::new("");
    let missing = Start {
        pool: &world.pool,
        id: "shop@1",
        from: "phone@1",
        program: &world.pool.join("tether"),
    };
    assert!(Preparation::start(&missing).is_err_and(|e| e.contains("not found")));
    // A program that cannot run fails after the folder exists, and the folder goes again.
    std::fs::set_permissions(&world.program, std::fs::Permissions::from_mode(0o600)).unwrap();
    assert!(world.start("shop@1", "phone@1").is_err());
    assert!(!folder(&world.pool, "shop@1").exists());
    std::fs::set_permissions(&world.program, std::fs::Permissions::from_mode(0o700)).unwrap();
    std::fs::create_dir(world.pool.join(DRAIN)).unwrap();
    assert!(
        world
            .start("shop@1", "phone@1")
            .is_err_and(|e| e.contains("drained"))
    );
    assert!(list(&world.pool).unwrap().is_empty());
}
