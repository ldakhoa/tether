//! Exercise the public command against private fixtures. Only serve needs a Mac.
use super::*;

const AGENT: &str = "0123456789abcdefghijKL";
const PROJECT: &str = "notes@ABCDEFGHIJKLMNOPQRSTUV";
const SHA: &str = "0123456789012345678901234567890123456789";
const ID: &str = "123456789abcdef0123456789abcdef0";

#[test]
fn checking_before_a_push_reads_only_the_token_and_refuses_an_old_hub_or_wrong_scope() {
    let home = tempdir().unwrap();
    for (kind, features, refusal) in [
        ("device", json!(["ios-builder"]), None),
        ("device", json!(["booking-create"]), Some("hub_too_old")),
        ("library", json!(["ios-builder"]), Some("wrong_scope")),
    ] {
        let scope = if kind == "device" {
            "devices"
        } else {
            "library changes"
        };
        let status = json!({"id":AGENT,"kind":kind,"scope":scope,"hub":{"features":features}});
        let (origin, handle) = hub("200 OK", &status.to_string());
        let (out, err) = invoke_streams(
            cli(home.path()).args(["builder", "check", "--json", "--hub", &origin]),
            if refusal.is_some() { 10 } else { 0 },
        );
        if let Some(code) = refusal {
            assert!(out.is_empty());
            assert_eq!(serde_json::from_str::<Value>(&err).unwrap()["code"], code);
        } else {
            assert_eq!(
                serde_json::from_str::<Value>(&out).unwrap(),
                json!({"canRequest": true,"agentId":AGENT})
            );
        }
        let request = handle.join().unwrap();
        assert!(request.headers.starts_with("GET /api/v1/token HTTP/1.1"));
        assert!(request.body.is_empty());
    }
}

#[test]
fn setup_returns_only_a_project_and_public_client_instructions_before_the_worker_starts() {
    let home = tempdir().unwrap();
    let status = json!({"id":"ABCDEFGHIJKLMNOPQRSTUV","kind":"library","scope":"library changes","hub":{"features":["ios-builder"]}});
    let (origin, handle) = hub("200 OK", &status.to_string());
    let (out, err) = invoke_streams(
        cli(home.path()).args(["builder", "setup", "notes", "--json", "--hub", &origin]),
        0,
    );
    assert!(err.is_empty());
    assert_eq!(
        serde_json::from_str::<Value>(&out).unwrap(),
        json!({
            "project":PROJECT,"mcp":{"command":"tether-fleet","args":["mcp","--build-project",PROJECT]},
            "requires":["TETHER_HUB_URL","TETHER_HUB_API_TOKEN"]
        })
    );
    assert!(
        handle
            .join()
            .unwrap()
            .headers
            .starts_with("GET /api/v1/token ")
    );
    let access = json!({"project":PROJECT,"agentId":AGENT,"availability":"otherRevision"});
    let (origin, handle) = hub("200 OK", &access.to_string());
    let (out, _) = invoke_streams(
        cli(home.path()).args([
            "builder", "check", PROJECT, "--commit", SHA, "--json", "--hub", &origin,
        ]),
        0,
    );
    assert_eq!(
        serde_json::from_str::<Value>(&out).unwrap()["availability"],
        "otherRevision"
    );
    let request = handle.join().unwrap();
    assert!(request.headers.starts_with("POST /api/v1/builders "));
    assert_eq!(
        serde_json::from_slice::<Value>(&request.body).unwrap(),
        json!({"action":"check","project":PROJECT,"commit":SHA})
    );
}

#[test]
fn submitting_and_resuming_a_build_never_guesses_from_the_library() {
    let home = tempdir().unwrap();
    let queued = json!({"job":{"id":ID,"project":PROJECT,"commit":SHA,"state":"queued"}});
    let (origin, handle) = hub("200 OK", &queued.to_string());
    let out = invoke(
        cli(home.path()).args([
            "builder", "request", PROJECT, "--id", ID, "--commit", SHA, "--hub", &origin, "--wait",
            "0", "--json",
        ]),
        0,
    );
    assert_eq!(serde_json::from_str::<Value>(&out).unwrap(), queued["job"]);
    let request = handle.join().unwrap();
    assert!(
        request
            .headers
            .starts_with("POST /api/v1/builders HTTP/1.1")
    );
    assert_eq!(
        serde_json::from_slice::<Value>(&request.body).unwrap(),
        json!({"action":"request","id":ID,"project":PROJECT,"commit":SHA})
    );

    let ready = json!({"job":{"id":ID,"project":PROJECT,"commit":SHA,"state":"ready","build":23,"bundle":"com.example.notes","scheme":"Notes","xcode":"Xcode 27","sha256":"a".repeat(64)}});
    let (origin, handle) = hub("200 OK", &ready.to_string());
    let out = invoke(
        cli(home.path()).args(["builder", "status", ID, "--hub", &origin]),
        0,
    );
    assert_eq!(out, "23\n");
    let status = handle.join().unwrap();
    assert_eq!(
        serde_json::from_slice::<Value>(&status.body).unwrap(),
        json!({"action":"status","id":ID})
    );
}

#[test]
fn a_refused_commit_or_an_unrelated_answer_never_prints_a_build_number() {
    let home = tempdir().unwrap();
    let failure = json!({"job":{"id":ID,"project":PROJECT,"commit":SHA,"state":"failed","reason":"revision"}});
    let (origin, handle) = hub("200 OK", &failure.to_string());
    let (out, err) = invoke_streams(
        cli(home.path()).args(["builder", "status", ID, "--hub", &origin]),
        2,
    );
    assert!(out.is_empty() && err.contains("tip of the Mac"));
    handle.join().unwrap();

    let (origin, handle) = hub("200 OK", &failure.to_string());
    let (out, err) = invoke_streams(
        cli(home.path()).args(["builder", "status", ID, "--hub", &origin, "--json"]),
        2,
    );
    assert!(out.is_empty());
    let refusal: Value = serde_json::from_str(&err).unwrap();
    assert_eq!(refusal["job"], failure["job"]);
    assert_eq!(refusal["exitStatus"], 2);
    handle.join().unwrap();

    let ready = json!({"id":ID,"project":PROJECT,"commit":SHA,"state":"ready","build":23,"bundle":"com.example.notes","scheme":"Notes","xcode":"Xcode 27","sha256":"a".repeat(64)});
    let mut swapped = ready.clone();
    swapped["id"] = json!("b".repeat(32));
    let mut unverified = ready.clone();
    unverified["sha256"] = json!("unverified");
    let mut unknown = ready;
    unknown["job"] = json!("hidden");
    for job in [
        swapped,
        unverified,
        unknown,
        json!({"id":"0".repeat(32),"commit":SHA,"state":"ready","build":23}),
        json!({"id":ID,"project":PROJECT,"commit":SHA,"state":"ready","build":0}),
        json!({"id":ID,"commit":"private-response","state":"ready","build":23}),
    ] {
        let (origin, handle) = hub("200 OK", &json!({"job":job}).to_string());
        let output = cli(home.path())
            .args(["builder", "status", ID, "--hub", &origin])
            .output()
            .unwrap();
        assert!(!output.status.success());
        assert!(output.stdout.is_empty());
        let message = String::from_utf8(output.stderr).unwrap();
        assert!(
            message.contains("Invalid answer") && !message.contains("private-response"),
            "{message}"
        );
        handle.join().unwrap();
    }
}

#[test]
fn mac_settings_and_git_references_cannot_be_sent_in_a_request() {
    let home = tempdir().unwrap();
    for args in [
        vec!["check", "--commit", SHA],
        vec!["check", PROJECT, "--commit", SHA, "--commit", SHA],
        vec!["local", "--branch", "main", "--branch", "other"],
        vec!["request", PROJECT, "--commit", SHA, "--id", ID, "--id", ID],
        vec!["status", ID, "--wait", "1", "--wait", "0"],
        vec!["check", "--allow-my-agents"],
        vec!["request", "notes", "--commit", SHA],
        vec!["request", PROJECT, "--id", "abc", "--commit", SHA],
        vec!["local", "--allow-agent", AGENT],
        vec![
            "serve",
            "notes",
            "--allow-agent",
            AGENT,
            "--make",
            "test",
            "--commit",
            SHA,
        ],
        vec![
            "serve",
            "notes",
            "--allow-agent",
            AGENT,
            "--trust-branch",
            "--commit",
            SHA,
        ],
        vec!["request", PROJECT, "--commit", "HEAD"],
        vec!["request", PROJECT, "--commit", "abc123"],
        vec!["request", "../notes", "--commit", SHA],
        vec!["request", PROJECT, "--commit", SHA, "--branch", "other"],
        vec!["request", PROJECT, "--commit", SHA, "--repo", "/tmp"],
        vec!["request", PROJECT, "--commit", SHA, "--wait", "0"],
        vec!["request", PROJECT, "--commit", SHA, "--allow-my-agents"],
        vec!["status", ID, "--commit", SHA],
        vec!["serve", "notes", "--repo", "/tmp"],
        vec![
            "serve",
            "notes",
            "--allow-agent",
            AGENT,
            "--commit",
            SHA,
            "--repo",
            "/tmp",
            "--branch",
            "*",
            "--project",
            "X.xcodeproj",
            "--scheme",
            "X",
        ],
        vec![
            "serve",
            "notes",
            "--allow-agent",
            AGENT,
            "--commit",
            SHA,
            "--repo",
            "/tmp",
            "--branch",
            "main",
            "--project",
            "../X.xcodeproj",
            "--scheme",
            "X",
        ],
    ] {
        let result = invoke(cli(home.path()).arg("builder").args(&args), 2);
        assert!(!result.contains("hub origin"), "{args:?}: {result}");
    }
}

#[test]
fn loss_of_a_submission_reply_preserves_the_generated_request_id() {
    let home = tempdir().unwrap();
    let (origin, handle) = hub("502 Bad Gateway", "private-response");
    let output = cli(home.path())
        .args([
            "builder", "request", PROJECT, "--commit", SHA, "--hub", &origin, "--json",
        ])
        .output()
        .unwrap();
    assert!(!output.status.success() && output.stdout.is_empty());
    let request: Value = serde_json::from_slice(&handle.join().unwrap().body).unwrap();
    let error: Value = serde_json::from_slice(&output.stderr).unwrap();
    assert_eq!(request["id"].as_str().unwrap().len(), 32);
    assert_eq!(error["requestId"], request["id"]);
    assert!(!error.to_string().contains("private-response"));
}

#[test]
fn local_checks_use_the_reviewed_commit_in_a_fresh_checkout_without_fleet_secrets() {
    let home = tempdir().unwrap();
    let repo = home.path().join("local project");
    fs::create_dir(&repo).unwrap();
    let git = |args: &[&str]| {
        let mut cmd = Command::new("/usr/bin/git");
        cmd.env_clear()
            .env("PATH", "/usr/bin:/bin")
            .env("HOME", home.path())
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .current_dir(&repo)
            .args(args);
        invoke(&mut cmd, 0).trim().to_owned()
    };
    git(&["init", "--quiet", "-b", "approved"]);
    let bin = home.path().join("toolchain");
    fs::create_dir(&bin).unwrap();
    std::os::unix::fs::symlink("/usr/bin/true", bin.join("project-check")).unwrap();
    fs::write(repo.join("Makefile"),concat!(
        "check:\n",
        "\t@test -z \"$$TETHER_HUB_API_TOKEN$$TETHER_HUB_RUN_TOKEN$$TETHER_AUTH_TOKEN$$SSH_AUTH_SOCK\"\n",
        "\t@test ! -e local-only\n",
        "\t@grep -q approved proof\n",
        "\t@project-check\n",
        "broken:\n\t@for i in 1 2 3 4 5 6; do echo starting $$i; done\n\t@echo 'check failed'\n\t@exit 1\n"
    )).unwrap();
    fs::write(repo.join("proof"), "approved").unwrap();
    git(&["add", "Makefile", "proof"]);
    git(&[
        "-c",
        "user.name=Test",
        "-c",
        "user.email=test@example.com",
        "commit",
        "-qm",
        "Test",
    ]);
    let revision = git(&["rev-parse", "HEAD"]);
    fs::write(repo.join("proof"), "changed").unwrap();
    fs::write(repo.join("local-only"), "file").unwrap();
    let check = |target: &str, rev: &str, status: i32| {
        let (out, err) = invoke_streams(
            cli(home.path())
                .env("TMPDIR", home.path())
                .env("SSH_AUTH_SOCK", "not-for-builds")
                .env("PATH", &bin)
                .args([
                    "builder",
                    "local",
                    "--repo",
                    repo.to_str().unwrap(),
                    "--branch",
                    "approved",
                    "--commit",
                    rev,
                    "--make",
                    target,
                    "--json",
                ]),
            status,
        );
        if status == 0 {
            assert!(err.is_empty());
            serde_json::from_str::<Value>(&out).unwrap()
        } else {
            assert!(out.is_empty());
            serde_json::from_str::<Value>(&err).unwrap()
        }
    };
    assert_eq!(
        check("check", &revision, 0),
        json!({"state":"passed","commit":revision,"make":"check"})
    );
    assert_eq!(check("check", SHA, 2)["code"], "conflict");
    assert!(
        check("broken", &revision, 1)["message"]
            .as_str()
            .unwrap()
            .contains("check failed")
    );
    // A moving branch cannot substitute its new tree for the approved one.
    let commit = || {
        git(&[
            "-c",
            "user.name=Test",
            "-c",
            "user.email=test@example.com",
            "commit",
            "-qm",
            "Another tip",
        ]);
        git(&["rev-parse", "HEAD"])
    };
    fs::write(
        repo.join("art.asset"),
        format!(
            "version https://git-lfs.github.com/spec/v1\noid sha256:{}\nsize 32\n",
            "d".repeat(64)
        ),
    )
    .unwrap();
    fs::write(repo.join(".gitattributes"), "*.asset filter=lfs\n").unwrap();
    git(&["add", ".gitattributes", "art.asset"]);
    let pointer = commit();
    fs::write(
        home.path().join(".gitconfig"),
        "[filter \"lfs\"]\nrequired = true\nsmudge = missing-lfs-tool\n",
    )
    .unwrap();
    assert!(
        check("check", &pointer, 2)["message"]
            .as_str()
            .unwrap()
            .contains("Git LFS")
    );
    assert_eq!(check("check", &revision, 2)["code"], "conflict");
    fs::remove_file(home.path().join(".gitconfig")).unwrap();
    fs::write(repo.join("art.asset"), "resolved bytes").unwrap();
    git(&["add", "art.asset"]);
    git(&[
        "update-index",
        "--add",
        "--cacheinfo",
        "160000",
        &revision,
        "Subproject",
    ]);
    let submodule = commit();
    assert!(
        check("check", &submodule, 2)["message"]
            .as_str()
            .unwrap()
            .contains("submodules")
    );
    assert_eq!(fs::read_to_string(repo.join("proof")).unwrap(), "changed");
    assert!(!fs::read_dir(home.path()).unwrap().flatten().any(|e| {
        e.path().is_dir()
            && e.file_name()
                .to_string_lossy()
                .starts_with("tether-builder-")
    }));
}

#[test]
fn setup_carries_one_project_without_device_control_or_token_material() {
    let root = tempdir().unwrap();
    let args = [
        "setup",
        "agent",
        "json",
        "--hub",
        "https://hub.example.com",
        "--build-project",
        PROJECT,
        "--json",
    ];
    let report = invoke(cli(root.path()).args(args), 0);
    let result: Value = serde_json::from_str(&report).unwrap();
    assert!(
        result.to_string().contains(PROJECT) && !report.contains("--allow-devices"),
        "{report}"
    );
    // The generic configuration and all the built-in editors pass the
    // same opt-ins through. A preview must not change any client files.
    for client in [
        "json",
        "claude-code",
        "codex",
        "cursor",
        "vscode",
        "antigravity",
    ] {
        let mut connection = args;
        connection[2] = client;
        let report = invoke(
            cli(root.path()).args(connection).args([
                "--allow-devices",
                "--allow-installs",
                "--watch-private",
            ]),
            0,
        );
        let preview: Value = serde_json::from_str(&report).unwrap();
        let text = preview.to_string();
        for option in [
            PROJECT,
            "--build-project",
            "--allow-devices",
            "--allow-installs",
            "--watch-private",
        ] {
            assert!(text.contains(option), "{client} needs {option}");
        }
        assert!(!text.contains("--share-live") && !text.contains("--live-grid"));
    }
    assert_eq!(fs::read_dir(root.path()).unwrap().count(), 0);
    for more in [
        vec!["--build-project", PROJECT],
        vec!["--physical", "--allow-devices"],
    ] {
        let refusal = invoke(cli(root.path()).args(args).args(more), 2);
        assert!(!refusal.contains("unrecognized"), "{refusal}");
    }
}

#[cfg(target_os = "macos")]
#[test]
fn a_standing_mac_recovers_a_lost_pickup_then_moves_on_after_cancellation() {
    use std::process::Stdio;

    let home = tempdir().unwrap();
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    listener.set_nonblocking(true).unwrap();
    let origin = format!("http://{}", listener.local_addr().unwrap());
    let server = thread::spawn(move || {
        let answer = |status: &str, body: Value| {
            let body = body.to_string();
            let reply = format!(
                "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            );
            exchange(&listener, &reply)
        };
        let token = answer(
            "200 OK",
            json!({"id":"ABCDEFGHIJKLMNOPQRSTUV","kind":"library",
            "scope":"library changes","hub":{"features":["ios-builder"]}}),
        );
        assert!(token.headers.starts_with("GET /api/v1/token "));
        let request = |r: Request| {
            assert!(r.headers.starts_with("POST /api/v1/builders "));
            serde_json::from_slice::<Value>(&r.body).unwrap()
        };
        // Close without a response. The same claim can recover the existing
        // job, but it is too late to use it once the owner has cancelled.
        let mut first = request(exchange(&listener, ""));
        assert_eq!(first["action"], "next");
        assert!(first.get("recover").is_none());
        first["recover"] = json!(true);
        assert_eq!(request(answer("409 Conflict", json!({}))), first);
        let mut job = json!({"id":ID,"project":PROJECT,"commit":SHA,"state":"building"});
        let next = request(answer("200 OK", json!({"job":job})));
        assert_eq!(next["action"], "next");
        assert_ne!(first["claim"], next["claim"]);
        assert!(next.get("recover").is_none());
        // The next job ends before its checkout. No Xcode invocation is needed.
        job["state"] = json!("failed");
        job["reason"] = json!("cancelled");
        let pulse = request(answer("200 OK", json!({"job":job})));
        assert_eq!(
            pulse,
            json!({"action":"pulse","id":ID,"claim":next["claim"]})
        );
        let fail = request(answer("200 OK", json!({"job":job})));
        assert_eq!(
            fail,
            json!({"action":"fail","id":ID,"reason":"cancelled","claim":next["claim"]})
        );
        let last = request(answer("403 Forbidden", json!({})));
        assert_eq!(last["action"], "next");
        assert_ne!(last["claim"], next["claim"]);
    });
    let mut child = cli(home.path())
        .env("TMPDIR", home.path())
        .args([
            "builder",
            "serve",
            "notes",
            "--hub",
            &origin,
            "--allow-agent",
            AGENT,
            "--trust-branch",
            "--repo",
            home.path().to_str().unwrap(),
            "--branch",
            "main",
            "--project",
            "Notes.xcodeproj",
            "--scheme",
            "Notes",
        ])
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let until = Instant::now() + Duration::from_secs(25);
    while child.try_wait().unwrap().is_none() {
        if Instant::now() >= until {
            child.kill().unwrap();
            break;
        }
        thread::sleep(Duration::from_millis(50));
    }
    let output = child.wait_with_output().unwrap();
    server.join().unwrap();
    let log = String::from_utf8(output.stderr).unwrap();
    assert!(
        output.status.code().is_some() && !output.status.success(),
        "{log}"
    );
    assert!(
        log.contains("previous pickup has ended") && log.contains(ID),
        "{log}"
    );
}

#[test]
fn export_writes_only_a_new_portable_skill_and_never_needs_a_token() {
    let home = tempdir().unwrap();
    let export = |topic: &str, expected| {
        invoke(
            cli(home.path()).env_remove("TETHER_HUB_API_TOKEN").args([
                "instructions",
                topic,
                "--export-skill",
                "my skills",
                "--json",
            ]),
            expected,
        )
    };
    export("ci", 2);
    let skills = home.path().join("my skills");
    assert!(!skills.exists());
    let receipt: Value = serde_json::from_str(&export("cloud", 0)).unwrap();
    assert_eq!(receipt["folder"], "my skills/tether-cloud");
    assert_eq!(receipt["script"], "my skills/tether-cloud/scripts/check.py");
    let installed = skills.join("tether-cloud");
    let source = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../../Tools/tether-cloud/skills/tether-cloud");
    for path in [
        "SKILL.md",
        "references/check.md",
        "references/connect.md",
        "agents/openai.yaml",
        "scripts/check.py",
    ] {
        assert_eq!(
            fs::read(installed.join(path)).unwrap(),
            fs::read(source.join(path)).unwrap()
        );
    }
    let entry = installed.join("SKILL.md");
    fs::write(&entry, "local edits").unwrap();
    export("cloud", 2);
    assert_eq!(fs::read_to_string(&entry).unwrap(), "local edits");
    fs::rename(&installed, home.path().join("other")).unwrap();
    symlink(home.path().join("other"), &installed).unwrap();
    export("cloud", 2);
    assert_eq!(fs::read_to_string(&entry).unwrap(), "local edits");
    assert_eq!(fs::read_dir(skills).unwrap().count(), 1);
}
