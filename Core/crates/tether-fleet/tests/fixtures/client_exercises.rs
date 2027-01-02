//! Start the shared loopback exercises in a fresh home with only the requested program.
use std::path::Path;
use std::process::Command;

pub fn run(program: &str) {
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
        .arg(program)
        .status()
        .unwrap();
    assert!(
        status.success(),
        "The client exercises exited with {status}"
    );
}
