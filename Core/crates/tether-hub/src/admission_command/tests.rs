//! The runner against real programs: shell and Perl scripts in a folder of their own.
use super::*;
use std::net::TcpListener;
use std::os::fd::AsRawFd;
use std::os::unix::fs::PermissionsExt;
use std::sync::Arc;

const LIMIT: Duration = Duration::from_secs(20);

struct Script {
    folder: tempfile::TempDir,
    program: Program,
}

fn chmod(path: &Path, mode: u32) {
    std::fs::set_permissions(path, PermissionsExt::from_mode(mode)).unwrap();
}

/// `text` as a file its interpreter runs. The interpreter is the program: a file that a test
/// just wrote cannot always be run itself while other tests start programs too.
fn script(interpreter: &str, text: &str) -> Script {
    let folder = tempfile::tempdir().unwrap();
    chmod(folder.path(), 0o700);
    let file = folder.path().join("rule");
    std::fs::write(&file, text).unwrap();
    chmod(&file, 0o600);
    let words = serde_json::json!([interpreter, file, folder.path()]).to_string();
    let program = Program::parse(&words, "--admission-command").unwrap();
    Script { folder, program }
}

fn shell(text: &str) -> Script {
    script("/bin/sh", text)
}

impl Script {
    fn at(&self, name: &str) -> PathBuf {
        self.folder.path().join(name)
    }

    fn text(&self, name: &str) -> String {
        std::fs::read_to_string(self.at(name)).unwrap_or_default()
    }

    async fn run(&self, limit: Duration) -> Outcome {
        run(&self.program, b"{}\n", limit).await
    }

    async fn appears(&self, name: &str) {
        for _ in 0..400 {
            if self.at(name).exists() {
                return;
            }
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
        panic!("{name} never appeared");
    }

    /// Fails when something still writes to `beat`.
    async fn quiet(&self) {
        tokio::time::sleep(Duration::from_millis(300)).await;
        let before = self.text("beat").len();
        tokio::time::sleep(Duration::from_millis(500)).await;
        assert_eq!(self.text("beat").len(), before, "a process is still alive");
    }
}

/// Writes to `beat` ten times a second for as long as it lives.
const BEATS: &str = "while :; do echo . >> \"$1/beat\"; sleep 0.1; done";

const ADMITTED: Result<Decision, Reason> = Ok(Decision::Admit { priority: 0 });

#[test]
fn the_setting_is_a_path_or_a_list_and_never_a_shell_line() {
    let parse = |text: &str| Program::parse(text, "--admission-command");
    let one = parse("/opt/my rules/admit --strict").unwrap();
    assert_eq!(one.path, Path::new("/opt/my rules/admit --strict"));
    assert!(one.arguments.is_empty());
    let list = parse(r#"["/opt/admit", "--pool", "a b; rm"]"#).unwrap();
    assert_eq!(list.arguments, ["--pool", "a b; rm"]);
    let many = serde_json::json!(vec!["/a"; MAX_ARGUMENTS + 2]).to_string();
    for bad in [
        "",
        "admit",
        "/",
        "[]",
        "[\"admit\"]",
        "[1]",
        "[\"/a\"",
        "/a\0b",
        &many,
    ] {
        assert!(parse(bad).is_err(), "{bad:?}");
    }
}

#[test]
fn a_program_that_someone_else_can_change_is_not_trusted() {
    let rule = shell("echo '{}'");
    let file = rule.at("rule");
    assert!(rule.program.trusted().is_ok());
    chmod(&file, 0o620);
    assert_eq!(rule.program.trusted(), Err(Untrusted::Writable));
    chmod(&file, 0o602);
    assert_eq!(rule.program.trusted(), Err(Untrusted::Writable));

    let direct = Program::parse(file.to_str().unwrap(), "x").unwrap();
    assert_eq!(direct.trusted(), Err(Untrusted::Writable));
    chmod(&file, 0o600);
    assert_eq!(direct.trusted(), Err(Untrusted::NotAProgram));
    chmod(&file, 0o700);
    assert!(direct.trusted().is_ok());
    // The sticky bit does not make the program's own folder safe.
    for mode in [0o720, 0o702, 0o1777] {
        chmod(rule.folder.path(), mode);
        assert_eq!(direct.trusted(), Err(Untrusted::Folder), "{mode:o}");
    }
    chmod(rule.folder.path(), 0o700);

    // A link is followed, and the folder it is in counts too.
    let links = rule.at("links");
    std::fs::create_dir(&links).unwrap();
    std::os::unix::fs::symlink(&file, links.join("admit")).unwrap();
    let linked = Program::parse(links.join("admit").to_str().unwrap(), "x").unwrap();
    chmod(&links, 0o700);
    assert_eq!(linked.trusted(), Ok(file.canonicalize().unwrap()));
    chmod(&links, 0o777);
    assert_eq!(linked.trusted(), Err(Untrusted::Folder));

    std::fs::remove_file(&file).unwrap();
    assert_eq!(direct.trusted(), Err(Untrusted::Missing));
    let folder = Program::parse(rule.folder.path().to_str().unwrap(), "x").unwrap();
    assert_eq!(folder.trusted(), Err(Untrusted::NotAProgram));
    // Another user cannot be made here without being root.
    assert!(owned(0, 501) && owned(501, 501) && !owned(502, 501));
}

#[test]
fn an_answer_is_one_object_with_known_fields_of_the_right_type() {
    let admit = |priority| Ok(Decision::Admit { priority });
    let deny = |text: &str| Ok(Decision::Deny(text.into()));
    let longest = "é".repeat(500);
    let bad = Err(Reason::InvalidAnswer);
    for (answer, expected) in [
        ("{}".to_owned(), admit(0)),
        (" {\"note\": [1]}\n".into(), admit(0)),
        ("{\"priority\": -1000}".into(), admit(-1000)),
        ("{\"priority\": 1000}".into(), admit(1000)),
        ("{\"priority\": 5, \"deny\": \"No.\"}".into(), deny("No.")),
        (
            r#"{"deny": "One\n\u001b[31mtwo\u0007"}"#.into(),
            deny("One[31mtwo"),
        ),
        (format!("{{\"deny\": \"{longest}\"}}"), deny(&longest)),
        (format!("{{\"deny\": \"{longest}x\"}}"), bad.clone()),
        ("{\"priority\": 1001}".into(), bad.clone()),
        ("{\"priority\": 1.5}".into(), bad.clone()),
        ("{\"priority\": \"5\"}".into(), bad.clone()),
        ("{\"priority\": null}".into(), bad.clone()),
        ("{\"deny\": \"\"}".into(), bad.clone()),
        ("{\"deny\": \" \\n \"}".into(), bad.clone()),
        ("{\"deny\": true}".into(), bad.clone()),
        ("{\"deny\": null}".into(), bad.clone()),
        (
            "{\"deny\": \"No.\", \"priority\": \"x\"}".into(),
            bad.clone(),
        ),
        (String::new(), bad.clone()),
        ("[]".into(), bad.clone()),
        ("ok".into(), bad.clone()),
        ("{} {}".into(), bad.clone()),
        ("{".into(), bad),
    ] {
        assert_eq!(decision(answer.as_bytes()), expected, "{answer}");
    }
}

#[tokio::test]
async fn a_program_reads_one_line_and_its_answer_counts_only_with_status_0() {
    let echo = shell("cat > \"$1/input\"; echo '{\"priority\": 7}'");
    let input = b"{\"version\":1}\n";
    let outcome = run(&echo.program, input, LIMIT).await;
    assert_eq!(outcome.decision, Ok(Decision::Admit { priority: 7 }));
    assert_eq!(std::fs::read(echo.at("input")).unwrap(), input);

    for (text, reason) in [
        ("echo '{}'; exit 3", Reason::ExitStatus),
        ("echo '{}'; kill -9 $$", Reason::Signal),
        ("echo sure", Reason::InvalidAnswer),
        ("true", Reason::InvalidAnswer),
    ] {
        assert_eq!(shell(text).run(LIMIT).await.decision, Err(reason), "{text}");
    }
    // A program that does not read what it is given still answers.
    let deaf = shell("echo '{}'");
    let long = vec![b' '; 1024 * 1024];
    assert_eq!(run(&deaf.program, &long, LIMIT).await.decision, ADMITTED);
    // A script whose interpreter is missing.
    let folder = tempfile::tempdir().unwrap();
    chmod(folder.path(), 0o700);
    let file = folder.path().join("rule");
    std::fs::write(&file, "#!/nonexistent/interpreter\n").unwrap();
    chmod(&file, 0o700);
    let broken = Program::parse(file.to_str().unwrap(), "x").unwrap();
    assert_eq!(
        run(&broken, b"{}\n", LIMIT).await.decision,
        Err(Reason::NotStarted)
    );
}

#[tokio::test]
async fn an_answer_may_be_64_kib_and_not_one_byte_more() {
    for (spaces, expected) in [
        (MAX_ANSWER - 2, ADMITTED),
        (MAX_ANSWER - 1, Err(Reason::OutputTooLarge)),
    ] {
        let rule = script("/usr/bin/perl", &format!("print '{{}}', ' ' x {spaces};"));
        assert_eq!(rule.run(LIMIT).await.decision, expected, "{spaces}");
    }
    // One that never stops writing is ended, not read forever.
    let endless = shell(&format!("({BEATS}) & while :; do echo '{{}}'; done"));
    let started = Instant::now();
    assert_eq!(
        endless.run(LIMIT).await.decision,
        Err(Reason::OutputTooLarge)
    );
    assert!(started.elapsed() < LIMIT / 2);
    endless.quiet().await;
}

#[tokio::test]
async fn a_program_that_ignores_the_end_signal_is_ended_with_all_it_started() {
    let rule = shell(&format!("trap '' TERM; ({BEATS}) & {BEATS}"));
    let started = Instant::now();
    let outcome = rule.run(Duration::from_secs(1)).await;
    assert_eq!(outcome.decision, Err(Reason::TimedOut));
    assert!(started.elapsed() < Duration::from_secs(5));
    assert!(!rule.text("beat").is_empty());
    rule.quiet().await;
}

#[tokio::test]
async fn a_child_that_keeps_the_pipe_open_does_not_hold_the_answer_back() {
    // In the group of the program: it is ended with it.
    let rule = shell(&format!(
        "({BEATS}) & while [ ! -e \"$1/beat\" ]; do sleep 0.05; done; echo '{{}}'"
    ));
    let started = Instant::now();
    assert_eq!(rule.run(LIMIT).await.decision, ADMITTED);
    assert!(started.elapsed() < LIMIT / 2);
    rule.quiet().await;
    // In a session of its own: the hub cannot end it, and does not wait for it either.
    let rule = script(
        "/usr/bin/perl",
        r#"use POSIX; if (!fork) { POSIX::setsid(); open(my $f, '>', "$ARGV[0]/apart"); close $f; sleep 15; exit 0 } select(undef, undef, undef, 0.02) until -e "$ARGV[0]/apart"; print '{}';"#,
    );
    let started = Instant::now();
    assert_eq!(rule.run(LIMIT).await.decision, ADMITTED);
    assert!(started.elapsed() < Duration::from_secs(10));
}

#[tokio::test]
async fn a_program_changed_between_two_runs_does_not_run_again() {
    let rule = shell("echo . >> \"$1/runs\"; echo '{}'");
    assert_eq!(rule.run(LIMIT).await.decision, ADMITTED);
    chmod(&rule.at("rule"), 0o666);
    assert_eq!(rule.run(LIMIT).await.decision, Err(Reason::NotTrusted));
    chmod(&rule.at("rule"), 0o600);
    chmod(rule.folder.path(), 0o770);
    assert_eq!(rule.run(LIMIT).await.decision, Err(Reason::NotTrusted));
    chmod(rule.folder.path(), 0o700);
    assert_eq!(rule.run(LIMIT).await.decision, ADMITTED);
    std::fs::remove_file(rule.at("rule")).unwrap();
    // The interpreter is still there and the file it is given is not.
    assert!(rule.run(LIMIT).await.decision.is_err());
    assert_eq!(rule.text("runs"), ".\n.\n");
}

#[tokio::test]
async fn a_run_that_is_given_up_ends_the_program_and_its_children() {
    let rule = Arc::new(shell(&format!("({BEATS}) & {BEATS}")));
    let task = tokio::spawn({
        let rule = rule.clone();
        async move { rule.run(LIMIT).await }
    });
    rule.appears("beat").await;
    task.abort();
    assert!(task.await.unwrap_err().is_cancelled());
    rule.quiet().await;
}

#[tokio::test]
async fn a_program_gets_no_variable_file_or_socket_of_the_hub() {
    let rule = shell(
        "pwd > \"$1/folder\"; ps -o pgid= -p $$ > \"$1/group\"; echo $$ >> \"$1/group\"; env > \"$1/env\"; echo '{}'",
    );
    assert_eq!(rule.run(LIMIT).await.decision, ADMITTED);
    assert_eq!(rule.text("folder"), "/\n");
    // The shell adds these itself.
    let own = ["PWD", "OLDPWD", "SHLVL", "_"];
    let mut names: Vec<String> = rule
        .text("env")
        .lines()
        .filter_map(|line| line.split_once('='))
        .map(|(name, _)| name.to_owned())
        .filter(|name| !own.contains(&name.as_str()))
        .collect();
    names.sort();
    let mut expected = vec!["TETHER_ADMISSION".to_owned()];
    expected.extend(
        ["HOME", "PATH"]
            .into_iter()
            .filter(|name| std::env::var_os(name).is_some())
            .map(str::to_owned),
    );
    expected.sort();
    assert_eq!(names, expected);
    let group: Vec<String> = rule
        .text("group")
        .split_whitespace()
        .map(str::to_owned)
        .collect();
    if let [group, process] = &group[..] {
        assert_eq!(group, process, "the program leads its own group");
    }

    // A file and a listening socket that this process left open for what it starts.
    let secret = std::fs::File::create(rule.at("hub.sqlite3")).unwrap();
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    for descriptor in [secret.as_raw_fd(), listener.as_raw_fd()] {
        // SAFETY: F_SETFD takes numbers only.
        assert_eq!(unsafe { libc::fcntl(descriptor, libc::F_SETFD, 0) }, 0);
    }
    let count = script(
        "/usr/bin/perl",
        "use POSIX; my @open;
         for (3..1024) { my $d = POSIX::dup($_); next unless defined $d; POSIX::close($d); push @open, $_ }
         open(my $f, '>', \"$ARGV[0]/open\"); print $f \"@open\"; print '{}';\n__END__\n",
    );
    // The same script without the hub's care sees both.
    let careless = std::process::Command::new("/usr/bin/perl")
        .args(&count.program.arguments)
        .output()
        .unwrap();
    assert!(careless.status.success());
    let seen = |count: &Script| -> Vec<i32> {
        count
            .text("open")
            .split_whitespace()
            .map(|n| n.parse().unwrap())
            .collect()
    };
    let before = seen(&count);
    assert!(before.contains(&secret.as_raw_fd()) && before.contains(&listener.as_raw_fd()));
    assert_eq!(count.run(LIMIT).await.decision, ADMITTED);
    // Perl keeps the script itself open, as the first free number.
    assert!(seen(&count).iter().all(|n| *n == 3), "{:?}", seen(&count));
}

#[tokio::test]
async fn only_the_end_of_what_a_program_says_is_kept() {
    let rule = script(
        "/usr/bin/perl",
        "print STDERR 'x' x 100000, \"\\nlast \\e[31mword\\n\"; print '{}';",
    );
    let outcome = rule.run(LIMIT).await;
    assert_eq!(outcome.decision, ADMITTED);
    assert!(outcome.said.len() <= MAX_SAID);
    assert!(
        outcome.said.ends_with("x\nlast [31mword"),
        "{}",
        outcome.said
    );
}

#[tokio::test]
async fn eight_programs_run_at_once_and_64_requests_wait() {
    let rule = Arc::new(shell(
        "echo . >> \"$1/started\"; while [ ! -e \"$1/go\" ]; do sleep 0.1; done; echo '{}'",
    ));
    let runs = Arc::new(Runs::default());
    let stop = CancellationToken::new();
    let ask = |account: usize| {
        let (rule, runs, stop) = (rule.clone(), runs.clone(), stop.clone());
        async move {
            let account = format!("account {account}");
            runs.decide(&account, &rule.program, b"{}\n", LIMIT, &stop)
                .await
        }
    };
    let mut tasks: Vec<_> = (0..RUNNING + WAITING)
        .map(|n| tokio::spawn(ask(n / ACCOUNT_PLACES)))
        .collect();
    for _ in 0..400 {
        if runs.places.available_permits() == 0 && rule.text("started").lines().count() == RUNNING {
            break;
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert_eq!(rule.text("started").lines().count(), RUNNING);
    assert_eq!(ask(99).await, Err(Stopped::Busy));
    // One that gives up its place in line makes room for another.
    let last = tasks.pop().unwrap();
    last.abort();
    let _ = last.await;
    tasks.push(tokio::spawn(ask(99)));
    std::fs::write(rule.at("go"), "").unwrap();
    for task in tasks {
        assert_eq!(task.await.unwrap(), Ok(Decision::Admit { priority: 0 }));
    }
    assert_eq!(runs.places.available_permits(), RUNNING + WAITING);
    assert!(runs.accounts().is_empty(), "no account is kept");
    assert!(runs.said().is_none(), "nothing failed and nothing was said");
}

#[tokio::test]
async fn an_account_that_fills_its_share_leaves_turns_for_the_others() {
    let slow = Arc::new(shell(
        "echo . >> \"$1/started\"; while [ ! -e \"$1/go\" ]; do sleep 0.1; done; echo '{}'",
    ));
    let quick = shell("echo '{\"priority\": 7}'");
    let runs = Arc::new(Runs::default());
    let stop = CancellationToken::new();
    let tasks: Vec<_> = (0..ACCOUNT_PLACES)
        .map(|_| {
            let (slow, runs, stop) = (slow.clone(), runs.clone(), stop.clone());
            tokio::spawn(async move {
                runs.decide("greedy", &slow.program, b"{}\n", LIMIT, &stop)
                    .await
            })
        })
        .collect();
    for _ in 0..400 {
        if runs.places.available_permits() == RUNNING + WAITING - ACCOUNT_PLACES
            && slow.text("started").lines().count() == ACCOUNT_RUNNING
        {
            break;
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert_eq!(slow.text("started").lines().count(), ACCOUNT_RUNNING);
    assert_eq!(
        runs.decide("greedy", &quick.program, b"{}\n", LIMIT, &stop)
            .await,
        Err(Stopped::Busy)
    );
    // The first account's programs still run, and none of them ends before `go`.
    assert_eq!(
        runs.decide("other", &quick.program, b"{}\n", LIMIT, &stop)
            .await,
        Ok(Decision::Admit { priority: 7 })
    );
    std::fs::write(slow.at("go"), "").unwrap();
    for task in tasks {
        assert_eq!(task.await.unwrap(), Ok(Decision::Admit { priority: 0 }));
    }
    assert!(runs.accounts().is_empty(), "no account is kept");
}

#[tokio::test]
async fn a_hub_that_stops_ends_the_program_and_a_failure_is_remembered_with_its_reason() {
    let rule = shell(BEATS);
    let (runs, stop) = (Runs::default(), CancellationToken::new());
    let (decided, ()) = tokio::join!(
        runs.decide("one", &rule.program, b"{}\n", LIMIT, &stop),
        async {
            rule.appears("beat").await;
            stop.cancel();
        }
    );
    assert_eq!(decided, Err(Stopped::Stopping));
    rule.quiet().await;

    let rule = shell("echo 'no rule for this' >&2; exit 1");
    let decided = runs
        .decide(
            "one",
            &rule.program,
            b"{}\n",
            LIMIT,
            &CancellationToken::new(),
        )
        .await;
    assert_eq!(decided, Err(Stopped::Failed(Reason::ExitStatus)));
    let said = runs.said().unwrap();
    assert_eq!(said.reason, Some("exit-status"));
    assert_eq!(said.text, "no rule for this");
}
