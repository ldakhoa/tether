//! Exercise the real CLI, stdio transport and a synthetic device with the Node fixture.
use std::path::Path;
use std::process::Command;

#[test]
fn device_commands_and_stdio_profiles_use_only_the_authorized_operations() {
    let Some(node) = std::env::var_os("TETHER_TEST_NODE") else {
        println!("TETHER_TEST_NODE is not set. The Node exercises were not run.");
        return;
    };
    let fixture = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../../Scripts/fixtures/fleet-client-exercises.mjs");
    let home = tempfile::tempdir().unwrap();
    let status = Command::new(node)
        .env_clear()
        .env("HOME", home.path())
        .current_dir(home.path())
        .arg(fixture)
        .arg(env!("CARGO_BIN_EXE_tether-fleet"))
        .status()
        .unwrap();
    assert!(status.success());
}
