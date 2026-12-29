//! A preparation from its start to the saved version, with a script in place of `tether serve`.
use std::cell::{Cell, RefCell};
use std::os::unix::fs::PermissionsExt;

use super::*;
use crate::baseline::manage::{Stays, remove_unused, remove_with};
use crate::workers::recover::{Guests, SIMULATORS};
use crate::workers::{config::WorkersFile, named};
use tether_fleet_client::worker::{self, Kind};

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
if ($o{'fleet-baseline'} =~ /^(?:auto-)?pixel/) {
  $device = 'Fleet-CI-00000000-0000-0000-0000-00000000A001';
  mkdir "$state/FleetAVDs"; mkdir "$state/FleetAVDs/$device.avd";
  put("$state/FleetAVDs/$device.ini", 'x'); put("$state/FleetAVDs/$device.avd/userdata-qemu.img", 'disk');
  put("$state/FleetAVDs/$device.avd/config.ini", 'x');
} else {
  $device = '00000000-0000-0000-0000-00000000A001';
  $device = 'not-a-guest' if $b eq 'invalid';
  mkdir "$state/FleetDevices"; mkdir "$state/FleetDevices/$device"; mkdir "$state/FleetDevices/$device/data";
  put("$state/FleetDevices/$device/device.plist", 'plist'); put("$state/FleetDevices/$device/data/note", 'first');
}
my $other = '00000000-0000-0000-0000-00000000A002';
my $made = $b eq 'no-folder' ? $other : $device;
my $started = $b eq 'mismatch' ? $other : $made;
my $ready = $b eq 'bare' ? qq({"event":"started"}\n)
                         : qq({"event":"started","device":"$started","socket":"$o{socket}"}\n);
print $ready if $b eq 'early';
print qq({"event":"provisioned","device":"$made"}\n) unless $b eq 'missing';
exit 9 if $b eq 'dies';
print qq({"event":"warmed","device":"$made"}\n) unless $b eq 'missing';
print $ready unless $b eq 'early';
while (!$usr1 && !$term) { exit 9 if $b eq 'crashes' && -e "$state/../crash"; select(undef, undef, undef, 0.05); }
if ($usr1 && open(my $pending, '<', "$state/../pending")) {
  my $latest = <$pending>;
  put("$state/FleetAVDs/$device.avd/userdata-qemu.img", $latest);
  close $pending; unlink "$state/../pending";
}
if ($b eq 'unconfirmed') { print qq({"event":"kept","device":"$device"}\n); exit 0; }
if ($b eq 'off') { print qq({"event":"prepared","device":"$device"}\n); exit 0; }
if ($b eq 'another') { $device = 'other'; }
if ($usr1 && $b eq 'second') { print qq({"event":"provisioned","device":"$other"}\n); }
print $usr1 ? qq({"event":"prepared","device":"$device","quiet":"true"}\n) : qq({"event":"kept"}\n);
exit 0;
"#;

#[derive(Default)]
struct Fake {
    deleted: RefCell<Vec<String>>,
    runs: Cell<bool>,
    stubborn: bool,
    changed: Cell<bool>,
    installed: Installed,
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
    fn build_of(&self, baseline: &Baseline) -> Option<String> {
        if baseline.platform() == Platform::Android {
            return self.installed.build_of(baseline);
        }
        Some(
            if self.changed.get() {
                "24A435"
            } else {
                "24A434"
            }
            .into(),
        )
    }
    fn prepared_android_build(&self, baseline: &Baseline) -> Option<String> {
        self.installed.preparation_build(baseline)
    }
}

struct World {
    root: tempfile::TempDir,
    pool: PathBuf,
    program: PathBuf,
    installed: Installed,
}

fn android(tag: Option<&str>) -> Source<'_> {
    Source::Kind {
        platform: Platform::Android,
        model: "Pixel 9",
        os: "36",
        image_tag: tag,
    }
}

fn add_image(sdk: &Path, tag: &str) {
    for abi in ["arm64-v8a", "x86_64"] {
        let image = sdk.join("system-images/android-36").join(tag).join(abi);
        std::fs::create_dir_all(&image).unwrap();
        std::fs::write(image.join("source.properties"), "Pkg.Revision=24A434").unwrap();
        std::fs::write(image.join("system.img"), "fake").unwrap();
    }
}

impl World {
    fn new(behavior: &str) -> Self {
        // A short path: the socket of a preparation has to fit macOS's limit.
        let root = tempfile::Builder::new()
            .prefix("tp")
            .tempdir_in(if cfg!(target_os = "macos") {
                "/private/tmp"
            } else {
                "/tmp"
            })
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
        let (model, runtime) = SIMULATOR.split_once('@').unwrap();
        let catalog = serde_json::json!({"runtimes":[{
            "identifier":runtime,"isAvailable":true,"buildversion":"24A434","version":"27.0",
            "supportedDeviceTypes":[{"name":"iPhone 17","identifier":model}]
        }]});
        let sdk = base.join("sdk");
        private(&sdk.join("emulator"));
        std::fs::write(sdk.join("emulator/emulator"), "").unwrap();
        add_image(&sdk, "google_apis");
        Self {
            root,
            pool,
            program,
            installed: Installed::from_parts(Some(&catalog.to_string()), Some(sdk)),
        }
    }

    fn android_machine(&self) -> Fake {
        Fake {
            installed: self.installed.clone(),
            ..Fake::default()
        }
    }

    fn start(&self, id: &str, from: &str) -> Result<Preparation, String> {
        self.start_from(id, Source::Version(from))
    }

    fn start_from(&self, id: &str, from: Source<'_>) -> Result<Preparation, String> {
        Preparation::start(&Start {
            pool: &self.pool,
            id,
            from,
            installed: &self.installed,
            program: &self.program,
        })
    }

    fn ready(&self, id: &str, from: &str) -> Preparation {
        let mut prep = self.start(id, from).unwrap();
        let device = prep.wait_until_ready().unwrap();
        assert_eq!(prep.record.device.as_ref(), Some(&device));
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
    let machine = world.android_machine();
    let mut prep = world.ready("work@1", "pixel@1");
    assert_eq!(prep.record.device.as_deref(), Some(AVD));
    prep.save(&machine, &mut fine).unwrap();
    prep.remove(&machine).unwrap();

    let world = World::new("");
    let machine = world.android_machine();
    let mut prep = world.ready("work@1", "pixel@1");
    child::signal(prep.process().unwrap(), Signal::KILL);
    let error = prep.save(&machine, &mut fine).unwrap_err();
    assert!(error.contains("without shutting down"), "{error}");
    assert_eq!(world.versions(), ["phone@1", "pixel@1"]);
    prep.remove(&machine).unwrap();
}

#[test]
fn android_save_requires_the_same_installed_image_through_publication() {
    let world = World::new("");
    let machine = world.android_machine();
    let image = world
        .root
        .path()
        .join("sdk")
        .join(EMULATOR.split_once('@').unwrap().1);
    let disk = image.join("system.img");
    let properties = image.join("source.properties");
    // Revision 1 is also the inventory default for a package with no revision.
    std::fs::write(&properties, "Pkg.Revision=1").unwrap();
    drop(world.ready("work@1", "pixel@1"));
    let mut prep = Preparation::open(&world.pool, "work@1").unwrap();
    assert_eq!(prep.record.build.as_deref(), Some("1"));
    let source = Baseline::load(&world.pool, &prep.record.from).unwrap();

    std::fs::remove_file(&disk).unwrap();
    assert_eq!(world.installed.build_of(&source).as_deref(), Some("1"));
    assert!(
        prep.save(&machine, &mut fine)
            .is_err_and(|e| e.contains("system.img"))
    );
    assert_eq!(world.versions(), ["phone@1", "pixel@1"]);

    std::fs::write(&disk, "fake").unwrap();
    std::fs::write(&properties, "Pkg.Desc=x").unwrap();
    assert_eq!(world.installed.build_of(&source).as_deref(), Some("1"));
    assert!(
        world
            .start("other@1", "pixel@1")
            .is_err_and(|e| e.contains("Pkg.Revision"))
    );
    assert!(
        prep.save(&machine, &mut fine)
            .is_err_and(|e| e.contains("Pkg.Revision"))
    );
    std::fs::write(&properties, "Pkg.Revision=2").unwrap();
    assert!(
        prep.save(&machine, &mut fine)
            .is_err_and(|e| e.contains("changed"))
    );
    assert_eq!(world.versions(), ["phone@1", "pixel@1"]);

    std::fs::write(&properties, "Pkg.Revision=1").unwrap();
    let result = prep.save(&machine, &mut |stage| {
        if stage == Step::Publishing {
            std::fs::remove_file(&disk).unwrap();
        }
        Ok(())
    });
    assert!(result.is_err_and(|e| e.contains("system.img")));
    assert_eq!(world.versions(), ["phone@1", "pixel@1"]);
    assert_eq!(world.leftovers(), 0);

    std::fs::write(&disk, "fake").unwrap();
    let saved = prep.save(&machine, &mut fine).unwrap();
    assert_eq!(saved.image().unwrap().build, "1");
    prep.remove(&machine).unwrap();
}

#[test]
fn android_writes_flushed_at_save_reach_three_independent_guests() {
    let world = World::new("");
    let machine = world.android_machine();
    let source = android(None);
    let mut prep = world.start_from("work@1", source).unwrap();
    prep.wait_until_ready().unwrap();
    let pin = prep.record.from.clone();
    assert!(pin.starts_with("auto-pixel-9-36@1#"));
    let disk = "userdata-qemu.img";
    let path = device_files(&prep.state(), Platform::Android, AVD).join(disk);
    assert_eq!(std::fs::read_to_string(&path).unwrap(), "disk");
    // This write reaches the synthetic guest's disk only on its save signal.
    std::fs::write(prep.dir.join("pending"), "just signed in").unwrap();
    let saved = prep.save(&machine, &mut fine).unwrap();
    assert_eq!(
        saved.spec(),
        Baseline::load(&world.pool, &pin).unwrap().spec()
    );
    prep.remove(&machine).unwrap();
    let image = hold(&world.pool, &saved.pin()).unwrap();
    let copy = |name: &str| {
        let path = world.root.path().join(name);
        std::fs::create_dir(&path).unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o700)).unwrap();
        image.copy_to(&path, false).unwrap();
        let data = path.join(disk);
        assert_eq!(std::fs::read_to_string(&data).unwrap(), "just signed in");
        data
    };
    let first = copy("first.avd");
    let second = copy("second.avd");
    std::fs::write(first, "other user").unwrap();
    assert_eq!(std::fs::read_to_string(second).unwrap(), "just signed in");
    copy("next.avd");
    image.verify().unwrap();
    assert!(tether_fleet_client::worker::remove(&world.pool, "work@1", None, true).is_err());
    let mut again = world.start_from("work@2", source).unwrap();
    again.wait_until_ready().unwrap();
    assert_eq!(again.record.from, pin);
    again.remove(&machine).unwrap();
}

#[test]
fn ambiguous_android_images_need_a_tag_and_never_redirect_a_worker() {
    let world = World::new("");
    let machine = Fake::default();
    let worker = || {
        auto::recipe(
            &world.pool,
            Platform::Android,
            "Pixel 9",
            "36",
            &world.installed,
        )
        .unwrap()
        .unwrap()
    };
    let before = worker().pin();
    add_image(&world.root.path().join("sdk"), "default");
    let versions = world.versions();
    assert!(
        world
            .start_from("work@1", android(None))
            .is_err_and(|reason| reason.contains("--image-tag"))
    );
    for tag in ["google_atd", "unknown", "../default"] {
        assert!(world.start_from("work@1", android(Some(tag))).is_err());
    }
    assert_eq!(world.versions(), versions);
    assert!(list(&world.pool).unwrap().is_empty());
    let mut chosen = world
        .start_from("work@1", android(Some("default")))
        .unwrap();
    chosen.wait_until_ready().unwrap();
    let source = Baseline::load(&world.pool, &chosen.record.from).unwrap();
    assert!(
        source
            .spec()
            .starts_with("pixel-9@system-images/android-36/default/")
    );
    chosen.remove(&machine).unwrap();
    assert_eq!(worker().pin(), before);
}

#[test]
fn an_automatic_preparation_cannot_inherit_custom_hardware() {
    use tether_fleet_client::worker::Hardware;
    let world = World::new("");
    let spec = world.installed.emulator_spec("Pixel 9", "36").unwrap();
    let recipe = Baseline::create_with(
        &world.pool,
        "auto-pixel-9-36@1",
        Platform::Android,
        &spec,
        Hardware {
            cores: Some(2),
            ..Hardware::default()
        },
    )
    .unwrap();
    assert!(
        world
            .start_from("work@1", android(None))
            .is_err_and(|reason| reason.contains("--from"))
    );
    assert!(list(&world.pool).unwrap().is_empty());
    let exact = world.ready("work@1", &recipe.pin());
    assert_eq!(exact.record.from, recipe.pin());
    exact.remove(&Fake::default()).unwrap();
}

#[test]
fn a_saved_device_with_a_retired_tier_cannot_be_prepared_as_stock() {
    use tether_fleet_client::worker::image::{self, Facts};
    let world = World::new("");
    let recipe = Baseline::load(&world.pool, "phone@1").unwrap();
    let files = world.root.path().join(UDID);
    std::fs::create_dir(&files).unwrap();
    std::fs::write(files.join("device.plist"), "plist").unwrap();
    let facts = Facts {
        source: UDID.into(),
        build: "24A434".into(),
        tier: Some("retired".into()),
        quiet: true,
        tether: "1.0.0".into(),
    };
    let saved = image::seal(&world.pool, "shop@1", &recipe, &files, facts).unwrap();
    assert!(
        world
            .start("shop@2", &saved.pin())
            .is_err_and(|error| error.contains("tier"))
    );
    assert!(list(&world.pool).unwrap().is_empty());
}

#[test]
fn a_container_an_unavailable_profile_and_a_stale_version_start_no_preparation() {
    let mut world = World::new("");
    let container = format!("phone@container/android@sha256:{}", "a".repeat(64));
    Baseline::create(&world.pool, "box@1", Platform::Android, &container).unwrap();
    assert!(
        world
            .start("work@1", "box@1")
            .is_err_and(|error| error.contains("native emulator"))
    );
    for model in ["phone-live", "unknown", "phone@image"] {
        let source = Source::Kind {
            platform: Platform::Android,
            model,
            os: "36",
            image_tag: None,
        };
        assert!(world.start_from("work@1", source).is_err());
    }
    let machine = Fake::default();
    let mut prep = world.ready("shop@1", "phone@1");
    let saved = prep.save(&machine, &mut fine).unwrap();
    prep.remove(&machine).unwrap();
    let runtime = SIMULATOR.split_once('@').unwrap().1;
    let catalog = serde_json::json!({"runtimes":[{
        "identifier":runtime,"isAvailable":true,"buildversion":"24A435","version":"27.0"
    }]});
    world.installed = Installed::from_parts(Some(&catalog.to_string()), None);
    assert!(
        world
            .start("work@1", &saved.pin())
            .is_err_and(|error| error.contains("another build"))
    );
    world.installed = Installed::default();
    assert!(
        world
            .start("work@1", &saved.pin())
            .is_err_and(|error| error.contains("Cannot confirm"))
    );
    assert!(list(&world.pool).unwrap().is_empty());
    assert_eq!(world.versions(), ["box@1", "phone@1", "pixel@1", "shop@1"]);
}

#[test]
fn a_kept_guest_or_an_acknowledgement_for_another_device_is_not_a_flushed_disk() {
    for behavior in ["unconfirmed", "another", "off"] {
        let world = World::new(behavior);
        let machine = world.android_machine();
        let mut prep = world.ready("work@1", "pixel@1");
        let error = prep.save(&machine, &mut fine).unwrap_err();
        assert!(error.contains("without shutting down"), "{error}");
        assert_eq!(world.versions(), ["phone@1", "pixel@1"]);
        prep.remove(&machine).unwrap();
    }
}

#[test]
fn a_new_runtime_build_does_not_inherit_a_preparations_old_guest() {
    let world = World::new("");
    let source = Source::Kind {
        platform: Platform::Ios,
        model: "iPhone 17",
        os: "27",
        image_tag: None,
    };
    let mut prep = world.start_from("shop@1", source).unwrap();
    prep.wait_until_ready().unwrap();
    assert!(prep.record.from.starts_with("auto-iphone-17-27@1#"));
    let machine = Fake {
        changed: Cell::new(true),
        ..Fake::default()
    };
    let error = prep.save(&machine, &mut fine).unwrap_err();
    assert!(error.contains("changed"), "{error}");
    assert!(Baseline::load(&world.pool, "shop@1").is_err());
    prep.remove(&machine).unwrap();
}

#[test]
fn even_an_explicit_recipe_needs_a_confirmed_simulator_runtime_build() {
    let mut world = World::new("");
    let (_, runtime) = SIMULATOR.split_once('@').unwrap();
    let catalog = |available, build: &str| {
        let json = serde_json::json!({"runtimes":[{
            "identifier":runtime,"version":"27.0","isAvailable":available,"buildversion":build
        }]});
        Installed::from_parts(Some(&json.to_string()), None)
    };
    let pin = Baseline::load(&world.pool, "phone@1").unwrap().pin();
    let installed = world.installed.clone();
    for absent in [
        Installed::default(),
        catalog(false, "24A434"),
        catalog(true, ""),
        catalog(true, "   "),
    ] {
        world.installed = absent;
        assert!(
            world
                .start("shop@1", &pin)
                .is_err_and(|error| error.contains("runtime"))
        );
        assert!(!folder(&world.pool, "shop@1").exists());
        assert!(list(&world.pool).unwrap().is_empty());
        assert_eq!(world.versions(), ["phone@1", "pixel@1"]);
    }
    world.installed = installed;
    let prep = world.ready("shop@1", &pin);
    assert_eq!(prep.record.build.as_deref(), Some("24A434"));
    prep.remove(&Fake::default()).unwrap();
}

#[test]
fn a_simulator_runtime_change_during_copy_keeps_the_preparation_for_retry() {
    for legacy in [false, true] {
        let world = World::new("");
        let machine = Fake::default();
        let mut prep = world.ready("shop@1", "phone@1");
        if legacy {
            // A preparation from before the installed build was recorded.
            prep.record.build = None;
            prep.write().unwrap();
        }
        drop(prep);
        let mut prep = Preparation::open(&world.pool, "shop@1").unwrap();
        assert_eq!(prep.record.build.is_none(), legacy);
        let failed = prep.save(&machine, &mut |step| {
            if step == Step::Written {
                machine.changed.set(true);
            }
            Ok(())
        });
        assert!(failed.is_err_and(|error| error.contains("changed")));
        assert!(machine.changed.get());
        assert!(!prep.running());
        assert!(prep.state().join(SIMULATORS).join(UDID).is_dir());
        assert_eq!(world.leftovers(), 0);
        assert_eq!(world.versions(), ["phone@1", "pixel@1"]);
        drop(prep);
        machine.changed.set(false);
        let mut retry = Preparation::open(&world.pool, "shop@1").unwrap();
        let saved = retry.save(&machine, &mut fine).unwrap();
        assert_eq!(saved.image().unwrap().build, "24A434");
        retry.remove(&machine).unwrap();
        assert!(list(&world.pool).unwrap().is_empty());
    }
}

fn refuses_incomplete_scan(world: &World) {
    assert!(list(&world.pool).is_err());
    for apply in [false, true] {
        assert!(matches!(
            remove_unused(&world.pool, "phone@1", None, apply),
            Err(Stays::Other(_))
        ));
        assert!(Baseline::load(&world.pool, "phone@1").is_ok());
    }
}

#[test]
fn removal_needs_a_private_preparations_folder_and_private_named_children() {
    use std::os::unix::fs::symlink;

    let world = World::new("");
    let root = world.pool.join(STORE);
    let missing = world.root.path().join("missing");
    assert!(list(&world.pool).unwrap().is_empty());
    symlink(&missing, &root).unwrap();
    refuses_incomplete_scan(&world);
    std::fs::remove_file(&root).unwrap();
    std::fs::write(&root, []).unwrap();
    refuses_incomplete_scan(&world);
    std::fs::remove_file(&root).unwrap();
    store::ensure_dir(&root).unwrap();

    let child = folder(&world.pool, "shop@1");
    for target in [&missing, &world.pool.join("1")] {
        symlink(target, &child).unwrap();
        refuses_incomplete_scan(&world);
        std::fs::remove_file(&child).unwrap();
    }
    std::fs::write(&child, []).unwrap();
    refuses_incomplete_scan(&world);
    std::fs::remove_file(&child).unwrap();
    store::ensure_dir(&child).unwrap();
    std::fs::set_permissions(&child, std::fs::Permissions::from_mode(0o755)).unwrap();
    refuses_incomplete_scan(&world);
    std::fs::set_permissions(&child, std::fs::Permissions::from_mode(0o700)).unwrap();
    // Interrupted before writing prep.json. No guest has been made yet.
    assert!(list(&world.pool).unwrap().is_empty());
    discard(&world.pool, "shop@1", &Fake::default()).unwrap();
    assert!(remove_unused(&world.pool, "phone@1", None, false).is_ok());
}

#[test]
fn removal_never_uses_a_truncated_list_of_preparations() {
    let world = World::new("");
    store::ensure_dir(&world.pool.join(STORE)).unwrap();
    for number in 1..=256 {
        store::ensure_dir(&folder(&world.pool, &format!("shop@{number}"))).unwrap();
    }
    assert!(list(&world.pool).unwrap().is_empty());
    assert_eq!(
        remove_unused(&world.pool, "phone@1", None, false),
        Ok(Kind::Recipe)
    );
    store::ensure_dir(&folder(&world.pool, "shop@257")).unwrap();
    refuses_incomplete_scan(&world);
    // Discarding one preparation by name must still be possible.
    discard(&world.pool, "shop@257", &Fake::default()).unwrap();
    assert_eq!(
        remove_unused(&world.pool, "phone@1", None, true),
        Ok(Kind::Recipe)
    );
    assert_eq!(world.versions(), ["pixel@1"]);
}

fn name_target(world: &World, id: &str) {
    let workers = world.root.path().join("workers.json");
    let config = serde_json::json!({"version":1,"hub":"https://hub.example.com","pool":world.pool,
        "state":world.root.path().join("state"),"tokens":world.root.path().join("tokens"),
        "targets":[{"baseline":id,"ready":1}]});
    store::write_private(&workers, config.to_string().as_bytes()).unwrap();
    named::note(&workers, &WorkersFile::load(&workers).unwrap()).unwrap();
}

fn name_collision(world: &World) {
    name_target(world, "shop@1");
    // An older client added a recipe with the same name as the saved device.
    let old = World::new("");
    Baseline::create(&old.pool, "shop@1", Platform::Ios, SIMULATOR).unwrap();
    let recipe = ".tether-baselines/shop@1.json";
    std::fs::copy(old.pool.join(recipe), world.pool.join(recipe)).unwrap();
    assert!(Baseline::load(&world.pool, "shop@1").is_err());
}

#[test]
fn a_removal_preview_does_not_create_the_recipe_store() {
    let world = World::new("");
    let empty = world.root.path().join("empty");
    store::ensure_dir(&empty).unwrap();
    store::ensure_dir(&empty.join("1")).unwrap();
    assert_eq!(
        remove_unused(&empty, "phone@1", None, false),
        Err(Stays::Missing)
    );
    assert!(!empty.join(".tether-baselines").exists());
}

#[test]
fn removal_cannot_miss_a_new_stopped_preparation_after_the_scan() {
    let world = World::new("");
    let pool = &world.pool;
    let locked = || DirLock::held_by_writer(&pool.join(".tether-baselines")).unwrap();
    remove_with(pool, "phone@1", None, false, |root, id, kind, apply| {
        assert!(!locked());
        worker::remove(root, id, kind, apply)
    })
    .unwrap();
    // Run the competing action in the gap if it can publish, without scheduling two threads.
    remove_with(pool, "phone@1", None, true, |root, id, kind, apply| {
        if !locked() {
            let prep = world.ready("shop@1", id);
            prep.stop(Signal::USR1, STOP_WAIT).unwrap();
        }
        worker::remove(root, id, kind, apply)
    })
    .unwrap();
    assert!(
        list(pool).unwrap().is_empty(),
        "a stopped preparation lost its source"
    );
    assert!(world.start("shop@1", "phone@1").is_err());
    assert!(!folder(pool, "shop@1").exists());
}

#[test]
fn a_held_source_refuses_removal_and_can_be_prepared() {
    let world = World::new("");
    let held = hold(&world.pool, "phone@1").unwrap();
    assert!(matches!(
        remove_unused(&world.pool, "phone@1", None, true),
        Err(Stays::InUse(_))
    ));
    let prep = world.ready("shop@1", &held.baseline.pin());
    drop(held);
    prep.stop(Signal::USR1, STOP_WAIT).unwrap();
    assert!(matches!(
        remove_unused(&world.pool, "phone@1", None, true),
        Err(Stays::InUse(_))
    ));
    prep.remove(&Fake::default()).unwrap();
    assert_eq!(
        remove_unused(&world.pool, "phone@1", None, true),
        Ok(Kind::Recipe)
    );
}

#[test]
fn the_first_record_needs_its_exact_source_pin() {
    let world = World::new("");
    let mut prep = world.ready("shop@1", "phone@1");
    prep.stop(Signal::USR1, STOP_WAIT).unwrap();
    let saved = prep.record.from.clone();
    prep.record.from = format!("phone@1#{}", "0".repeat(64));
    assert!(prep.publish_record().is_err());
    assert_eq!(read(&prep.dir, "shop@1").unwrap().unwrap().from, saved);
    prep.record.from = saved;
    prep.publish_record().unwrap();
    prep.remove(&Fake::default()).unwrap();
}

#[test]
fn opposite_repairs_cannot_both_remove_a_named_version() {
    for (first, second) in [(Kind::Recipe, Kind::Image), (Kind::Image, Kind::Recipe)] {
        let world = World::new("");
        let machine = Fake::default();
        let mut prep = world.ready("shop@1", "phone@1");
        prep.save(&machine, &mut fine).unwrap();
        prep.remove(&machine).unwrap();
        name_collision(&world);
        let pool = &world.pool;
        let id = "shop@1";
        assert_eq!(remove_unused(pool, id, Some(second), false), Ok(second));
        remove_with(pool, id, Some(first), true, |root, id, kind, apply| {
            // Both checks passed while the collision was visible. If the pool is free
            // the other removal can still take its own independent version lock.
            if !DirLock::held_by_writer(&pool.join(".tether-baselines")).unwrap() {
                worker::remove(root, id, Some(second), true).unwrap();
            }
            worker::remove(root, id, kind, apply)
        })
        .unwrap();
        assert_eq!(Baseline::load(pool, id).unwrap().kind(), second);
        for apply in [false, true] {
            assert!(matches!(
                remove_unused(pool, id, Some(second), apply),
                Err(Stays::InUse(_))
            ));
        }
    }
}

#[test]
fn a_named_version_stays_when_the_pool_has_another_spelling() {
    let world = World::new("");
    name_target(&world, "phone@1");
    let alias = world.pool.join("1/..");
    for apply in [false, true] {
        assert!(matches!(
            remove_unused(&alias, "phone@1", None, apply),
            Err(Stays::InUse(_))
        ));
    }
    assert!(Baseline::load(&world.pool, "phone@1").is_ok());
    assert_eq!(
        remove_unused(&alias, "pixel@1", None, true),
        Ok(Kind::Recipe)
    );
}

#[test]
fn collision_repair_must_keep_the_pin_of_every_stopped_preparation() {
    let world = World::new("");
    let machine = Fake::default();
    let mut prep = world.ready("shop@1", "phone@1");
    let saved = prep.save(&machine, &mut fine).unwrap();
    prep.remove(&machine).unwrap();
    for id in ["next@1", "next@2"] {
        let one = world.ready(id, &saved.pin());
        one.stop(Signal::USR1, STOP_WAIT).unwrap();
    }
    name_collision(&world);
    let remove = |kind, apply| remove_unused(&world.pool, "shop@1", Some(kind), apply);
    for apply in [false, true] {
        assert!(matches!(remove(Kind::Image, apply), Err(Stays::InUse(_))));
    }
    // One exact pin cannot justify deleting a source another preparation might need.
    let mut uncertain = Preparation::open(&world.pool, "next@2").unwrap();
    for source in ["shop@1".to_owned(), format!("shop@1#{}", "0".repeat(64))] {
        uncertain.record.from = source;
        uncertain.write().unwrap();
        for apply in [false, true] {
            assert!(matches!(remove(Kind::Recipe, apply), Err(Stays::InUse(_))));
        }
    }
    drop(uncertain);
    discard(&world.pool, "next@2", &machine).unwrap();
    for apply in [false, true] {
        assert_eq!(remove(Kind::Recipe, apply), Ok(Kind::Recipe));
    }
    assert_eq!(
        Baseline::load(&world.pool, "shop@1").unwrap().pin(),
        saved.pin()
    );
    let mut next = Preparation::open(&world.pool, "next@1").unwrap();
    next.save(&machine, &mut fine).unwrap();
    next.remove(&machine).unwrap();
    assert!(matches!(remove(Kind::Image, true), Err(Stays::InUse(_))));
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
fn startup_and_resumed_save_require_the_same_provisioned_guest() {
    for behavior in [
        "missing",
        "early",
        "bare",
        "mismatch",
        "invalid",
        "no-folder",
    ] {
        let world = World::new(behavior);
        let machine = Fake::default();
        let mut prep = world.start("shop@1", "phone@1").unwrap();
        assert_eq!(
            prep.wait_until_ready().unwrap_err(),
            UNCONFIRMED_DEVICE,
            "{behavior}"
        );
        assert!(!prep.record.ready);

        // Reopen a record an older client could have marked ready on started alone.
        prep.record.ready = true;
        prep.write().unwrap();
        drop(prep);
        let mut prep = Preparation::open(&world.pool, "shop@1").unwrap();
        assert_eq!(
            prep.save(&machine, &mut fine).unwrap_err(),
            UNCONFIRMED_DEVICE,
            "{behavior}"
        );
        assert!(prep.running());
        assert_eq!(world.versions(), ["phone@1", "pixel@1"]);
        let removed = prep.remove(&machine);
        if matches!(behavior, "bare" | "mismatch") {
            // The creation event still proves which single guest may be discarded.
            removed.unwrap();
            assert_eq!(*machine.deleted.borrow(), [UDID]);
        } else {
            assert!(removed.is_err());
            assert!(machine.deleted.borrow().is_empty());
        }
    }
}

#[test]
fn a_second_guest_report_during_shutdown_cannot_replace_the_first() {
    let world = World::new("second");
    let machine = Fake::default();
    let mut prep = world.ready("shop@1", "phone@1");
    assert_eq!(
        prep.save(&machine, &mut fine).unwrap_err(),
        UNCONFIRMED_DEVICE
    );
    assert_eq!(world.versions(), ["phone@1", "pixel@1"]);
    assert_eq!(prep.told().device.as_deref(), Some(UDID));
    prep.remove(&machine).unwrap();
    assert_eq!(*machine.deleted.borrow(), [UDID]);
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
        from: Source::Version("phone@1"),
        installed: &world.installed,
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
            .start_from("work@1", android(None))
            .is_err_and(|error| error.contains("drained"))
    );
    assert_eq!(world.versions(), ["phone@1", "pixel@1"]);
    assert!(
        world
            .start("shop@1", "phone@1")
            .is_err_and(|e| e.contains("drained"))
    );
    assert!(list(&world.pool).unwrap().is_empty());
}
