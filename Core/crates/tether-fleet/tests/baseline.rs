use serde_json::Value;
use std::fs;
use std::os::unix::fs::{PermissionsExt, symlink};
use std::path::Path;
use std::process::Command;

const EMULATOR: &str = "phone@system-images/android-35/google_apis/arm64-v8a/";
const SIMULATOR: &str =
    "com.apple.CoreSimulator.SimDeviceType.iPhone-17@com.apple.CoreSimulator.SimRuntime.iOS-26-3";

fn pool() -> tempfile::TempDir {
    let pool = tempfile::tempdir().unwrap();
    fs::create_dir(pool.path().join("1")).unwrap();
    for path in [pool.path().to_owned(), pool.path().join("1")] {
        fs::set_permissions(path, fs::Permissions::from_mode(0o700)).unwrap();
    }
    pool
}

fn run(root: &Path, action: &str, args: &[&str], success: bool) -> Value {
    let result = Command::new(env!("CARGO_BIN_EXE_tether-fleet"))
        .env_clear()
        .env("HOME", root)
        .env("TETHER_HUB_URL", "https://example.invalid")
        .env("TETHER_HUB_API_TOKEN", "private-example")
        .args(["baseline", action])
        .arg(root)
        .args(args)
        .arg("--json")
        .output()
        .unwrap();
    let error = String::from_utf8(result.stderr).unwrap();
    let out = String::from_utf8(result.stdout).unwrap();
    for value in [&error, &out] {
        assert!(!value.contains("private-example"));
        assert!(!value.contains(&root.to_string_lossy().to_string()));
    }
    assert_eq!(
        result.status.code(),
        Some(if success { 0 } else { 2 }),
        "{error} {out}"
    );
    if success {
        serde_json::from_str(&out).unwrap()
    } else {
        assert!(out.is_empty());
        assert!(!error.is_empty());
        Value::Null
    }
}

#[test]
fn numbered_baselines_are_explicit_private_and_immutable() {
    let dir = pool();
    let root = dir.path();
    assert_eq!(
        run(root, "list", &[], true),
        serde_json::json!({"items":[]})
    );
    assert!(!root.join(".tether-baselines").exists());
    let first = run(root, "create", &["phone@1", "--android", EMULATOR], true);
    assert_eq!(first["id"], "phone@1");
    assert_eq!(first["platform"], "android");
    assert_eq!(first["spec"], EMULATOR);
    let pin = first["pin"].as_str().unwrap();
    assert_eq!(pin.strip_prefix("phone@1#").unwrap().len(), 64);
    run(root, "create", &["phone@1", "--ios", SIMULATOR], false);
    run(root, "create", &["phone@1", "--android", EMULATOR], false);
    let second = run(root, "create", &["phone@2", "--ios", SIMULATOR], true);
    assert_eq!(second["platform"], "ios");
    assert_eq!(run(root, "show", &[pin], true), first);
    assert_eq!(run(root, "show", &["phone@2"], true), second);
    let wrong = format!("phone@2#{}", &pin["phone@1#".len()..]);
    run(root, "show", &[&wrong], false);
    assert_eq!(
        run(root, "list", &[], true)["items"],
        serde_json::json!([first, second])
    );
    assert!(fs::read_dir(root.join("1")).unwrap().next().is_none());
}

#[test]
fn only_a_linux_worker_can_make_a_live_emulator_recipe() {
    let dir = pool();
    let root = dir.path();
    let spec = "phone-live@system-images/android-35/google_apis/x86_64/";
    let create = |name: &str, image: &str, ok| run(root, "create", &[name, "--android", image], ok);
    create("demo@1", "phone-live@image", false);
    let recipe = create("demo@1", spec, cfg!(target_os = "linux"));
    if cfg!(target_os = "linux") {
        assert_eq!(recipe["spec"], spec);
        let pin = recipe["pin"].as_str().unwrap();
        assert_eq!(run(root, "show", &[pin], true), recipe);
        create("demo@1", EMULATOR, false);
    } else {
        assert_eq!(run(root, "list", &[], true)["items"], serde_json::json!([]));
    }
}

#[test]
fn baseline_input_never_reads_guest_storage_or_accepts_shell_commands() {
    let dir = pool();
    let root = dir.path();
    for id in [
        "@1",
        ".",
        "../private-example@1",
        "phone",
        "Phone@1",
        "phone@01",
        "phone@0",
        "phone@1@2",
        "phone@latest",
        "phone@1#raw",
    ] {
        run(root, "create", &[id, "--android", EMULATOR], false);
    }
    for spec in [
        "phone@image",
        "phone@/private-example",
        "phone@system-images/android-35/private-example/arm64-v8a/",
        "phone@system-images/android-35/default/arm64-v8a/../",
        "tablet@system-images/android-35/google_apis/arm64-v8a/;echo",
        SIMULATOR,
    ] {
        run(root, "create", &["phone@1", "--android", spec], false);
    }
    for spec in [
        EMULATOR,
        "com.apple.CoreSimulator.SimDeviceType.iPhone-17@file:///private-example",
        "phone@runtime",
    ] {
        run(root, "create", &["phone@1", "--ios", spec], false);
    }
    run(
        root,
        "create",
        &["phone@1", "--ios", SIMULATOR, "--android", EMULATOR],
        false,
    );
    run(
        root,
        "create",
        &[
            "phone@1",
            "--android",
            EMULATOR,
            "--hub",
            "http://127.0.0.1",
        ],
        false,
    );
    assert!(!root.join(".tether-baselines").exists());
    symlink(root.join("1"), root.join(".tether-baselines")).unwrap();
    run(root, "create", &["phone@1", "--android", EMULATOR], false);
    run(root, "list", &[], false);
    assert!(fs::read_dir(root.join("1")).unwrap().next().is_none());
}

#[test]
fn a_damaged_or_linked_recipe_cannot_be_selected() {
    let dir = pool();
    let root = dir.path();
    run(root, "create", &["phone@1", "--android", EMULATOR], true);
    let file = root.join(".tether-baselines/phone@1.json");
    let original = fs::read_to_string(&file).unwrap();
    assert_eq!(fs::metadata(&file).unwrap().permissions().mode() & 0o077, 0);
    fs::write(
        &file,
        original.replacen('{', r#"{"command":"private-example","#, 1),
    )
    .unwrap();
    run(root, "show", &["phone@1"], false);
    run(root, "list", &[], false);
    fs::write(&file, original.replace("phone@1", "phone@2")).unwrap();
    run(root, "show", &["phone@1"], false);
    fs::write(&file, &original).unwrap();
    fs::set_permissions(&file, fs::Permissions::from_mode(0o644)).unwrap();
    run(root, "show", &["phone@1"], false);
    fs::set_permissions(&file, fs::Permissions::from_mode(0o600)).unwrap();
    let saved = root.join("saved");
    fs::rename(&file, &saved).unwrap();
    symlink(&saved, &file).unwrap();
    run(root, "show", &["phone@1"], false);
    run(root, "create", &["phone@1", "--android", EMULATOR], false);
    assert_eq!(fs::read_to_string(&saved).unwrap(), original);
}

#[test]
fn only_one_creator_wins_and_an_old_pin_rejects_a_different_valid_recipe() {
    use std::sync::Barrier;
    use tether_fleet_client::worker::{Baseline, Platform};
    let dir = pool();
    let root = dir.path();
    let gate = Barrier::new(2);
    let create = |platform, spec| {
        gate.wait();
        Baseline::create(root, "tablet@1", platform, spec)
    };
    let (one, two) = std::thread::scope(|scope| {
        let other = scope.spawn(|| create(Platform::Android, EMULATOR));
        let this = create(Platform::Ios, SIMULATOR);
        (other.join().unwrap(), this)
    });
    let first = match (one, two) {
        (Ok(recipe), Err(_)) | (Err(_), Ok(recipe)) => recipe,
        _ => panic!("expected one complete version"),
    };
    let pin = first.pin();
    assert_eq!(Baseline::load(root, &pin).unwrap().spec(), first.spec());
    let path = root.join(".tether-baselines/tablet@1.json");
    let alias = root.join("alias");
    fs::hard_link(&path, &alias).unwrap();
    run(root, "show", &[&pin], false);
    fs::remove_file(&alias).unwrap();
    let other = pool();
    match first.platform() {
        Platform::Ios => Baseline::create(other.path(), "tablet@1", Platform::Android, EMULATOR),
        Platform::Android => Baseline::create(other.path(), "tablet@1", Platform::Ios, SIMULATOR),
    }
    .unwrap();
    fs::copy(other.path().join(".tether-baselines/tablet@1.json"), &path).unwrap();
    assert_ne!(
        Baseline::load(root, "tablet@1").unwrap().spec(),
        first.spec()
    );
    run(root, "show", &[&pin], false);
    fs::set_permissions(root.join("1"), fs::Permissions::from_mode(0o755)).unwrap();
    run(root, "show", &["tablet@1"], false);
    run(root, "create", &["tablet@2", "--ios", SIMULATOR], false);
}

#[test]
fn a_device_is_saved_or_removed_only_when_asked_in_full() {
    let dir = pool();
    let root = dir.path();
    run(root, "create", &["phone@1", "--android", EMULATOR], true);
    // There is nothing to save or discard, and an unknown option is never ignored.
    for (action, args) in [
        ("save", &["shop@1", "--yes"][..]),
        ("save", &["shop@1", "--force"]),
        ("prepare", &["shop@1"]),
        ("prepare", &["shop@1", "--discard"]),
        ("prepare", &["shop@1", "--discard", "--from", "phone@1"]),
        (
            "prepare",
            &[
                "shop@1",
                "--platform",
                "android",
                "--model",
                "phone",
                "--os",
                "36",
                "--from",
                "phone@1",
            ],
        ),
        (
            "prepare",
            &[
                "shop@1",
                "--platform",
                "ios",
                "--model",
                "iPhone 17",
                "--os",
                "27",
                "--image-tag",
                "default",
            ],
        ),
        (
            "prepare",
            &[
                "shop@1",
                "--platform",
                "android",
                "--model",
                "phone",
                "--os",
                "36",
                "--discard",
            ],
        ),
        (
            "prepare",
            &[
                "shop@1",
                "--platform",
                "android",
                "--model",
                "phone",
                "--os",
                "36",
                "--service-tier",
                "slim",
            ],
        ),
        ("prepare", &["../shop@1", "--discard"]),
        ("prepare", &["shop@1", "--from", "phone@9"]),
        ("prepare", &["phone@1", "--from", "phone@1"]),
        ("remove", &["shop@1", "--apply"]),
        ("remove", &["phone@1", "--image", "--apply"]),
        ("remove", &["phone@1", "--image", "--recipe"]),
        ("check", &["--max-age", "soon"]),
    ] {
        run(root, action, args, false);
    }
    assert!(!root.join(".tether-preparations").exists());
    let kept = run(root, "remove", &["phone@1"], true);
    assert_eq!(kept["removed"], false);
    let gone = run(root, "remove", &["phone@1", "--recipe", "--apply"], true);
    assert_eq!(
        (&gone["removed"], &gone["kind"]),
        (&true.into(), &"recipe".into())
    );
    assert_eq!(
        run(root, "list", &[], true),
        serde_json::json!({"items":[]})
    );
}
