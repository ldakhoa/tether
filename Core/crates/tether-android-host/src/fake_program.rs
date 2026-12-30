//! Writes the scripts that stand in for programs in tests.

use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::Path;
use std::process::Command;

/// Writes a script that a test can start at once.
///
/// Another process writes the program itself. If this one did, a test that forks during the write
/// would keep the file open until its child runs, and Linux starts no program that is still open
/// for writing ("executable file busy").
pub(crate) fn write(program: &Path, script: &str) {
    let draft = program.with_extension("draft");
    fs::write(&draft, script).unwrap();
    fs::set_permissions(&draft, fs::Permissions::from_mode(0o755)).unwrap();
    let copied = Command::new("cp")
        .arg(&draft)
        .arg(program)
        .status()
        .unwrap();
    assert!(copied.success());
    fs::remove_file(draft).unwrap();
}
