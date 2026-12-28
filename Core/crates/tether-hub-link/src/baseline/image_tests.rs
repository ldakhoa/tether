use std::os::unix::fs::{MetadataExt, PermissionsExt, symlink};
use std::path::PathBuf;

use super::super::{Hardware, hold, remove};
use super::*;

const IOS: &str =
    "com.apple.CoreSimulator.SimDeviceType.iPhone-17@com.apple.CoreSimulator.SimRuntime.iOS-27-0";
const ANDROID: &str = "pixel-9@system-images/android-36/google_apis/arm64-v8a/";
const UDID: &str = "00000000-0000-0000-0000-00000000A001";

struct World {
    _temp: tempfile::TempDir,
    pool: PathBuf,
    device: PathBuf,
    out: PathBuf,
}

fn private(path: &Path) {
    std::fs::create_dir(path).unwrap();
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o700)).unwrap();
}

fn write(path: &Path, text: &str) {
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, text).unwrap();
}

fn world() -> World {
    let temp = tempfile::tempdir().unwrap();
    let pool = temp.path().join("pool");
    private(&pool);
    private(&pool.join("1"));
    let out = temp.path().join("out");
    private(&out);
    let device = temp.path().join(UDID);
    write(&device.join("device.plist"), "plist");
    write(&device.join("data/Library/settings"), "blue");
    write(&device.join("data/Documents/note"), "hello");
    symlink("Library/settings", device.join("data/link")).unwrap();
    World {
        _temp: temp,
        pool,
        device,
        out,
    }
}

fn recipe(platform: Platform) -> Baseline {
    let spec = if platform == Platform::Ios {
        IOS
    } else {
        ANDROID
    };
    Baseline::new("phone@1", platform, spec, Hardware::default())
}

fn facts() -> Facts {
    Facts {
        source: UDID.into(),
        build: "24A1".into(),
        tier: None,
        quiet: true,
        tether: "1.0.0".into(),
    }
}

fn save(w: &World) -> Result<Baseline, &'static str> {
    seal(
        &w.pool,
        "shop@1",
        &recipe(Platform::Ios),
        &w.device,
        facts(),
    )
}

/// Every file below a folder with what identifies its content and its place on the disk.
fn state(path: &Path) -> Vec<(PathBuf, u64, i64, u32, Vec<u8>)> {
    let mut found = Vec::new();
    let mut queue = vec![path.to_owned()];
    while let Some(next) = queue.pop() {
        let info = std::fs::symlink_metadata(&next).unwrap();
        let bytes = if info.is_file() {
            std::fs::read(&next).unwrap()
        } else {
            Vec::new()
        };
        found.push((
            next.clone(),
            info.ino(),
            info.mtime_nsec(),
            info.mode(),
            bytes,
        ));
        if info.is_dir() {
            queue.extend(std::fs::read_dir(&next).unwrap().map(|e| e.unwrap().path()));
        }
    }
    found.sort();
    found
}

fn sealed(w: &World) -> PathBuf {
    w.pool.join(STORE).join("shop@1")
}

fn left(w: &World) -> usize {
    std::fs::read_dir(w.pool.join(STORE)).map_or(0, |entries| entries.count())
}

#[test]
fn copies_of_one_version_are_separate_and_never_change_what_was_sealed() {
    let w = world();
    let saved = save(&w).unwrap();
    assert_eq!(saved.kind(), Kind::Image);
    let image = saved.image().unwrap();
    assert_eq!((image.files, image.bytes), (3, 14));
    let before = state(&sealed(&w));
    for clone in [true, false] {
        let held = hold(&w.pool, &saved.pin()).unwrap();
        let (a, b) = (
            w.out.join(format!("a{clone}")),
            w.out.join(format!("b{clone}")),
        );
        let copied = held.copy_with(&a, true, clone).unwrap();
        assert_eq!((copied.files, copied.bytes), (3, 14));
        assert!(!copied.cloned || clone);
        held.copy_with(&b, true, clone).unwrap();
        std::fs::write(a.join("data/Documents/note"), "other").unwrap();
        std::fs::write(a.join("data/link"), "red").unwrap();
        std::fs::remove_file(a.join("device.plist")).unwrap();
        assert_eq!(
            std::fs::read_to_string(b.join("data/Documents/note")).unwrap(),
            "hello"
        );
        assert_eq!(
            std::fs::read_to_string(b.join("data/Library/settings")).unwrap(),
            "blue"
        );
        // Files of their own: no path of a copy is another name of a sealed file.
        for (path, inode, ..) in state(&b) {
            assert!(before.iter().all(|sealed| sealed.1 != inode), "{path:?}");
        }
        held.verify().unwrap();
    }
    assert_eq!(state(&sealed(&w)), before);
}

#[test]
fn a_save_that_fails_anywhere_leaves_no_version_and_the_device_as_it_was() {
    for at in [Step::Copied, Step::Written, Step::Publishing] {
        let w = world();
        let before = state(&w.device);
        let mut fail = |step| if step == at { Err("No space.") } else { Ok(()) };
        let result = seal_with(
            &w.pool,
            "shop@1",
            &recipe(Platform::Ios),
            &w.device,
            facts(),
            true,
            &mut fail,
        );
        assert_eq!(result.err(), Some("No space."));
        assert_eq!(Baseline::load(&w.pool, "shop@1").err(), Some(MISSING));
        assert!(Baseline::list(&w.pool).unwrap().is_empty());
        assert_eq!(left(&w), 0, "{at:?}");
        assert_eq!(state(&w.device), before);
        // The device is still there for another try.
        save(&w).unwrap();
    }
}

#[test]
fn a_killed_save_is_never_a_version_and_the_next_one_clears_it() {
    let w = world();
    save(&w).unwrap();
    let store = w.pool.join(STORE);
    let half = store.join(".sealing-0123");
    private(&half);
    write(&half.join("data/x"), "x");
    let busy = store.join(".sealing-4567");
    private(&busy);
    let owner = open_dir(CWD, busy.to_str().unwrap()).unwrap();
    flock(&owner, FlockOperation::NonBlockingLockExclusive).unwrap();
    assert_eq!(Baseline::list(&w.pool).unwrap().len(), 1);
    seal(
        &w.pool,
        "shop@2",
        &recipe(Platform::Ios),
        &w.device,
        facts(),
    )
    .unwrap();
    assert!(!half.exists());
    // Another save that still runs keeps its folder.
    assert!(busy.exists());
}

#[test]
fn one_name_is_saved_once_whether_as_a_recipe_or_a_device() {
    let w = world();
    save(&w).unwrap();
    assert_eq!(save(&w).err(), Some(EXISTS));
    assert_eq!(
        Baseline::create(&w.pool, "shop@1", Platform::Ios, IOS).err(),
        Some(EXISTS)
    );
    Baseline::create(&w.pool, "phone@1", Platform::Ios, IOS).unwrap();
    let again = seal(
        &w.pool,
        "phone@1",
        &recipe(Platform::Ios),
        &w.device,
        facts(),
    );
    assert_eq!(again.err(), Some(EXISTS));
    // Two saves that reach the last step together: one is published, the other says so.
    let mut other = |step| {
        if step == Step::Written {
            seal(
                &w.pool,
                "twin@1",
                &recipe(Platform::Ios),
                &w.device,
                facts(),
            )?;
        }
        Ok(())
    };
    let second = seal_with(
        &w.pool,
        "twin@1",
        &recipe(Platform::Ios),
        &w.device,
        facts(),
        true,
        &mut other,
    );
    assert_eq!(second.err(), Some(EXISTS));
    let ids = Baseline::list(&w.pool).unwrap();
    let ids = ids.iter().map(Baseline::id).collect::<Vec<_>>();
    assert_eq!(ids, ["phone@1", "shop@1", "twin@1"]);
}

#[test]
fn a_changed_loosened_or_extended_version_is_never_copied() {
    type Change = fn(&Path);
    let changes: [(&str, Change); 9] = [
        ("content", |s| {
            write(&s.join("data/data/Documents/note"), "HELLO")
        }),
        ("size", |s| {
            write(&s.join("data/data/Documents/note"), "hello!")
        }),
        ("extra file", |s| write(&s.join("data/data/extra"), "x")),
        ("missing file", |s| {
            std::fs::remove_file(s.join("data/device.plist")).unwrap()
        }),
        ("link inside", |s| {
            std::fs::remove_file(s.join("data/device.plist")).unwrap();
            symlink("/etc/hosts", s.join("data/device.plist")).unwrap();
        }),
        ("second name", |s| {
            std::fs::hard_link(s.join("data/device.plist"), s.join("../../twin")).unwrap()
        }),
        ("mode", |s| {
            let mode = std::fs::Permissions::from_mode(0o777);
            std::fs::set_permissions(s.join("data/device.plist"), mode).unwrap()
        }),
        ("loosened folder", |s| {
            std::fs::set_permissions(s, std::fs::Permissions::from_mode(0o755)).unwrap()
        }),
        ("list", |s| write(&s.join("files.json"), "[]")),
    ];
    for (what, change) in changes {
        let w = world();
        let pin = save(&w).unwrap().pin();
        let held = hold(&w.pool, &pin).unwrap();
        std::thread::sleep(std::time::Duration::from_millis(5));
        change(&sealed(&w));
        assert!(held.verify().is_err(), "{what}");
        let copy = w.out.join("copy");
        assert!(held.copy_to(&copy, true).is_err(), "{what}");
        assert!(!copy.exists(), "{what}");
    }
}

#[test]
fn a_record_that_is_not_what_was_pinned_is_refused() {
    let w = world();
    let saved = save(&w).unwrap();
    let other = saved.pin().replace("shop@1#", "shop@1#0");
    assert!(Baseline::load(&w.pool, &other[..other.len() - 1]).is_err());
    let record = sealed(&w).join(RECORD);
    let text = std::fs::read_to_string(&record).unwrap();
    std::fs::write(&record, text.replace("24A1", "24A2")).unwrap();
    assert!(hold(&w.pool, &saved.pin()).is_err());
    // Not the record of this name, and not a recipe.
    std::fs::write(&record, text.replace("shop@1", "shop@2")).unwrap();
    assert_eq!(Baseline::load(&w.pool, "shop@1").err(), Some(INVALID));
    std::fs::write(&record, r#"{"format":1,"id":"shop@1"}"#).unwrap();
    assert_eq!(Baseline::load(&w.pool, "shop@1").err(), Some(INVALID));
}

/// The recipe type as the last version without saved devices read it.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
#[allow(dead_code)]
struct OlderRecipe {
    format: u8,
    id: String,
    platform: Platform,
    spec: String,
    cores: Option<u8>,
    memory_mb: Option<u32>,
    gpu: Option<String>,
}

#[test]
fn a_version_without_saved_devices_refuses_the_record_instead_of_reading_a_recipe() {
    let w = world();
    let saved = save(&w).unwrap();
    assert!(serde_json::from_slice::<OlderRecipe>(&saved.bytes()).is_err());
    let plain = recipe(Platform::Ios);
    assert_eq!(
        serde_json::from_slice::<OlderRecipe>(&plain.bytes())
            .unwrap()
            .format,
        1
    );
    // It looks for recipes only where recipes are, so it does not find the name at all.
    assert!(
        !w.pool
            .join(super::super::STORE)
            .join("shop@1.json")
            .exists()
    );
}

/// Copies of the descriptors this process has open on the folder at `path`, as a program that
/// another thread starts has them until it runs.
fn copies(path: &Path) -> Vec<OwnedFd> {
    let wanted = std::fs::metadata(path).unwrap();
    // Only the ones asked for are copied: a copy would hold what a test beside this one locked.
    (0..1024)
        .filter_map(|fd| {
            // SAFETY: a number that is not open only fails. One that is open on this test's own
            // folder stays open while the save waits for this.
            let open = unsafe { std::os::fd::BorrowedFd::borrow_raw(fd) };
            let info = fstat(open).ok()?;
            let same = info.st_dev as u64 == wanted.dev() && info.st_ino == wanted.ino();
            same.then(|| open.try_clone_to_owned().unwrap())
        })
        .collect()
}

#[test]
fn a_saved_device_can_be_used_and_removed_at_once() {
    let w = world();
    let images = w.pool.join(STORE);
    let mut kept = Vec::new();
    seal_with(
        &w.pool,
        "shop@1",
        &recipe(Platform::Ios),
        &w.device,
        facts(),
        true,
        &mut |step| {
            if step == Step::Publishing {
                for entry in std::fs::read_dir(&images).unwrap() {
                    kept.extend(copies(&entry.unwrap().path()));
                }
            }
            Ok(())
        },
    )
    .unwrap();
    assert!(!kept.is_empty());
    drop(hold(&w.pool, "shop@1").unwrap());
    assert_eq!(remove(&w.pool, "shop@1", None, true), Ok(Kind::Image));
}

#[test]
fn nothing_is_removed_while_it_is_in_use_and_then_only_that_version() {
    let w = world();
    save(&w).unwrap();
    seal(
        &w.pool,
        "shop@2",
        &recipe(Platform::Ios),
        &w.device,
        facts(),
    )
    .unwrap();
    Baseline::create(&w.pool, "phone@1", Platform::Ios, IOS).unwrap();
    for (id, kind) in [("shop@1", Kind::Image), ("phone@1", Kind::Recipe)] {
        let held = hold(&w.pool, id).unwrap();
        assert!(remove(&w.pool, id, None, true).is_err());
        // A program that another thread starts has a copy of the lock's file until it runs.
        let _copy = held.lock.0.try_clone().unwrap();
        drop(held);
        // Without `apply` it only says what it would do.
        assert_eq!(remove(&w.pool, id, None, false), Ok(kind));
        assert!(Baseline::load(&w.pool, id).is_ok());
        assert_eq!(remove(&w.pool, id, None, true), Ok(kind));
        assert_eq!(Baseline::load(&w.pool, id).err(), Some(MISSING));
        assert_eq!(remove(&w.pool, id, None, true), Err(MISSING));
    }
    let rest = Baseline::list(&w.pool).unwrap();
    assert_eq!(rest.len(), 1);
    assert_eq!(rest[0].id(), "shop@2");
    hold(&w.pool, "shop@2").unwrap().verify().unwrap();
    assert_eq!(
        remove(&w.pool, "../1", None, true).err(),
        version("../1").err()
    );
}

#[test]
fn links_stay_inside_the_device_or_are_refused() {
    let own = ["/Users/someone/set/A".to_owned()];
    let link = |within: &str, target: &str| sealed_link(within, target, &own);
    assert_eq!(link("data", "Library/x").unwrap(), "Library/x");
    assert_eq!(link("data/a", "../b").unwrap(), "../b");
    assert_eq!(
        link("data/a", "/Users/someone/set/A/data/b").unwrap(),
        "../../data/b"
    );
    assert_eq!(link("", "/Users/someone/set/A").unwrap(), ".");
    assert!(link("", "/System/Library/x").is_ok());
    for bad in [
        "../x",
        "a/../../x",
        "/Users/someone/set/AB/data",
        "/etc/hosts",
        "/System/../Users/someone",
        "/Users/someone/set/A/../B",
    ] {
        assert!(link("", bad).is_err(), "{bad}");
    }
    // An absolute link to the prepared device leads into the copy afterwards.
    let w = world();
    symlink(w.device.join("data/Documents"), w.device.join("data/own")).unwrap();
    save(&w).unwrap();
    let copy = w.out.join("copy");
    hold(&w.pool, "shop@1")
        .unwrap()
        .copy_to(&copy, true)
        .unwrap();
    assert_eq!(
        std::fs::read_link(copy.join("data/own")).unwrap(),
        Path::new("../data/Documents")
    );
    symlink("/etc/hosts", w.device.join("data/out")).unwrap();
    let again = seal(
        &w.pool,
        "shop@2",
        &recipe(Platform::Ios),
        &w.device,
        facts(),
    );
    assert_eq!(again.err(), Some(LINK));
}

#[test]
fn a_simulator_copy_leaves_the_original_host_logs_behind() {
    let w = world();
    let logs = w.device.join("data/Library/Logs");
    let host = w.out.join("Library/Logs/CoreSimulator");
    let original = host.join(UDID);
    write(&original.join("old.log"), "host log");
    symlink(&original, &logs).unwrap();
    let saved = save(&w).unwrap();
    let copy = w.out.join("copy");
    hold(&w.pool, &saved.pin())
        .unwrap()
        .copy_to(&copy, true)
        .unwrap();
    assert_eq!(
        std::fs::symlink_metadata(copy.join("data/Library/Logs"))
            .unwrap_err()
            .kind(),
        std::io::ErrorKind::NotFound
    );
    assert_eq!(std::fs::read_link(&logs).unwrap(), original);
    assert_eq!(
        std::fs::read_to_string(original.join("old.log")).unwrap(),
        "host log"
    );

    // Only the link CoreSimulator made for this particular simulator is transient.
    std::fs::remove_file(&logs).unwrap();
    symlink(host.join("other"), &logs).unwrap();
    let again = seal(
        &w.pool,
        "shop@2",
        &recipe(Platform::Ios),
        &w.device,
        facts(),
    );
    assert_eq!(again.err(), Some(LINK));
}

#[cfg(target_os = "macos")]
#[test]
fn a_saved_device_keeps_extended_attributes_on_folders_and_files() {
    use rustix::fs::{XattrFlags, getxattr, setxattr};

    let w = world();
    let name = "com.example.test";
    let value = b"data\0with\0zeros";
    let paths = ["data/Library", "data/Library/settings"];
    for path in paths {
        setxattr(w.device.join(path), name, value, XattrFlags::empty()).unwrap();
    }
    let saved = seal_with(
        &w.pool,
        "shop@1",
        &recipe(Platform::Ios),
        &w.device,
        facts(),
        false,
        &mut |_| Ok(()),
    )
    .unwrap();
    let held = hold(&w.pool, &saved.pin()).unwrap();
    for clone in [true, false] {
        let copy = w.out.join(format!("copy{clone}"));
        held.copy_with(&copy, true, clone).unwrap();
        for path in paths {
            let mut buffer = [0u8; 64];
            let size = getxattr(copy.join(path), name, &mut buffer[..]).unwrap();
            assert_eq!(&buffer[..size], value);
        }
    }
}

#[test]
fn an_android_device_is_saved_without_what_belongs_to_one_run_or_one_name() {
    let w = world();
    let avd = w.out.join("a.avd");
    for name in [
        "config.ini",
        "hardware-qemu.ini",
        "multiinstance.lock",
        "snapshots/default/ram.bin",
        "userdata-qemu.img",
    ] {
        write(&avd.join(name), name);
    }
    let overlay = |backing: &str| {
        let mut bytes = b"QFI\xfb\0\0\0\x03".to_vec();
        bytes.extend(20u64.to_be_bytes());
        bytes.extend((backing.len() as u32).to_be_bytes());
        bytes.extend(backing.as_bytes());
        std::fs::write(avd.join("userdata-qemu.img.qcow2"), bytes).unwrap();
    };
    overlay("/Users/someone/a.avd/userdata-qemu.img");
    let like = recipe(Platform::Android);
    let mut facts = facts();
    facts.source = format!("Fleet-CI-{UDID}");
    let shared = seal(&w.pool, "shop@1", &like, &avd, facts.clone());
    assert_eq!(shared.err(), Some(BACKING));
    overlay("userdata-qemu.img");
    seal(&w.pool, "shop@1", &like, &avd, facts).unwrap();
    // Into a folder that already has the new device's own configuration.
    let copy = w.out.join("b.avd");
    write(&copy.join("config.ini"), "mine");
    let held = hold(&w.pool, "shop@1").unwrap();
    let copied = held.copy_to(&copy, false).unwrap();
    assert_eq!(
        copied.names,
        ["userdata-qemu.img", "userdata-qemu.img.qcow2"]
    );
    assert_eq!(
        std::fs::read_to_string(copy.join("config.ini")).unwrap(),
        "mine"
    );
    // A file already there is neither replaced nor removed.
    std::fs::write(copy.join("userdata-qemu.img"), "newer").unwrap();
    std::fs::remove_file(copy.join("userdata-qemu.img.qcow2")).unwrap();
    assert_eq!(held.copy_to(&copy, false).err(), Some(TAKEN));
    assert_eq!(
        std::fs::read_to_string(copy.join("userdata-qemu.img")).unwrap(),
        "newer"
    );
}

#[test]
fn a_copy_that_would_fill_the_disk_is_refused() {
    let w = world();
    let to = open_dir(CWD, w.out.to_str().unwrap()).unwrap();
    let mut copier = Copier {
        expected: None,
        platform: Platform::Ios,
        roots: Vec::new(),
        clone: false,
        needs: u64::MAX / 2,
        entries: Vec::new(),
        top: Vec::new(),
    };
    assert_eq!(copier.has_room(&to, 1), Err(NO_ROOM));
    // What the whole copy needs is asked once; after that each file asks for itself.
    assert_eq!(copier.needs, 0);
}

/// What a hub gives for a booking by name is a device whose files are those of that version.
#[test]
fn the_device_a_booking_finds_by_name_is_a_copy_of_the_newest_version() {
    use super::super::{installed::Installed, report};

    let w = world();
    save(&w).unwrap();
    write(&w.device.join("data/Documents/note"), "signed in");
    seal(
        &w.pool,
        "shop@2",
        &recipe(Platform::Ios),
        &w.device,
        facts(),
    )
    .unwrap();
    // One worker for each version, and what each tells the hub about its device.
    let mut devices = Vec::new();
    for id in ["shop@1", "shop@2"] {
        let held = hold(&w.pool, id).unwrap();
        let files = w.out.join(id);
        held.copy_to(&files, true).unwrap();
        let mut worker = report::Reporter::new(w.pool.clone(), Some(held.baseline.clone()), None);
        let said = worker.read_with(&Installed::default(), 0).0.bounded();
        devices.push((files, serde_json::to_value(said.device).unwrap()));
    }
    let found = |wanted: &str| {
        let mut rows = devices.clone();
        rows.retain(|(_, baseline)| report::answers(baseline, wanted));
        report::keep_newest(&mut rows, wanted, |(_, baseline)| baseline);
        rows.iter()
            .map(|(files, _)| std::fs::read_to_string(files.join("data/Documents/note")).unwrap())
            .collect::<Vec<_>>()
    };
    assert_eq!(found("shop"), ["signed in"]);
    assert_eq!(found("shop@1"), ["hello"]);
    assert!(found("shop@3").is_empty());
    assert!(found("phone").is_empty());
}
