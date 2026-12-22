//! The request and the example programs of `docs/fleet-admission.md` do what the guide says, run
//! by the real `tether-hub admission test`.

use std::os::unix::fs::PermissionsExt;
use std::path::Path;
use std::process::{Command, Output};

use serde_json::{Value, json};

/// The text of each code block of the guide marked `language`.
fn blocks(guide: &str, language: &str) -> Vec<String> {
    guide
        .split(&format!("```{language}\n"))
        .skip(1)
        .map(|rest| rest.split("```").next().unwrap().to_owned())
        .collect()
}

fn tether_hub(state: &Path, words: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_tether-hub"))
        .env_clear()
        .env("PATH", std::env::var_os("PATH").unwrap())
        .arg("--state-dir")
        .arg(state)
        .args(words)
        .output()
        .unwrap()
}

#[test]
fn the_examples_of_the_guide_decide_as_it_says() {
    let guide = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../docs/fleet-admission.md");
    let guide = std::fs::read_to_string(guide).unwrap();
    let request: Value = serde_json::from_str(&blocks(&guide, "json")[0]).unwrap();
    let examples = blocks(&guide, "python");
    assert_eq!(examples.len(), 2);

    let folder = tempfile::tempdir().unwrap();
    std::fs::set_permissions(folder.path(), PermissionsExt::from_mode(0o700)).unwrap();
    let state = folder.path().join("state");
    std::fs::create_dir(&state).unwrap();
    std::fs::set_permissions(&state, PermissionsExt::from_mode(0o700)).unwrap();
    let file = folder.path().join("request.json");
    let decide = |example: usize, change: &dyn Fn(&mut Value)| {
        let program = folder.path().join(format!("admission-{example}"));
        if !program.exists() {
            std::fs::write(&program, &examples[example]).unwrap();
            std::fs::set_permissions(&program, PermissionsExt::from_mode(0o700)).unwrap();
        }
        let set = [
            "config",
            "set",
            "admission-command",
            program.to_str().unwrap(),
        ];
        let set = tether_hub(&state, &set);
        assert!(set.status.success(), "{set:?}");
        // Starting Python for the first time can take a while on a busy machine.
        let set = tether_hub(&state, &["config", "set", "admission-timeout", "60s"]);
        assert!(set.status.success(), "{set:?}");
        let mut request = request.clone();
        change(&mut request);
        std::fs::write(&file, request.to_string()).unwrap();
        let words = ["admission", "test", "--request", file.to_str().unwrap()];
        let answer = tether_hub(&state, &words);
        assert!(answer.status.success(), "{answer:?}");
        String::from_utf8(answer.stdout).unwrap()
    };

    let job =
        |name: &'static str| move |request: &mut Value| request["metadata"]["job"] = name.into();
    assert_eq!(decide(0, &job("release")), "Admitted with priority 300.\n");
    assert_eq!(decide(0, &job("other")), "Admitted with priority 0.\n");
    // The answer for a nightly job depends on the time of day.
    let nightly = decide(0, &job("nightly"));
    assert!(
        nightly == "Admitted with priority -300.\n"
            || nightly == "Refused: Nightly jobs run between 18:00 and 09:00.\n",
        "{nightly}"
    );

    let holder = |label: Value, token: u32, member: u32| {
        move |request: &mut Value| {
            request["token"]["label"] = label.clone();
            request["holding"] = json!({"token": token, "member": member});
        }
    };
    assert_eq!(
        decide(1, &holder("Trial one".into(), 1, 1)),
        "Refused: A trial token holds one device at a time.\n"
    );
    assert_eq!(
        decide(1, &holder("CI".into(), 1, 3)),
        "Admitted with priority -100.\n"
    );
    assert_eq!(
        decide(1, &holder(Value::Null, 0, 0)),
        "Admitted with priority 0.\n"
    );
}
