//! The worker talks to a real loopback HTTP connection here. Each expected
//! request is consumed once, including a deliberately lost upload response.
use super::*;
use serde_json::Value;
use std::io::{BufRead, BufReader, Write};
use std::net::TcpListener;

enum Answer {
    Pulse(State),
    Missed,
    Upload,
    Busy,
    Proxy,
    Lost,
    Cancel,
    Denied,
}

fn exercise(answers: Vec<Answer>) -> Result<i64, Failure> {
    let job = Job {
        id: "1".repeat(32),
        project: format!("notes@{}", "M".repeat(22)),
        commit: "a".repeat(40),
        state: State::Building,
    };
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    listener.set_nonblocking(true).unwrap();
    let client = HttpClient::hub(
        &format!("http://{}", listener.local_addr().unwrap()),
        "--hub",
        Some("test"),
    )
    .unwrap();
    let template = job.clone();
    let abort = CancellationToken::new();
    let stop = abort.clone();
    let server = thread::spawn(move || {
        for answer in answers {
            let until = Instant::now() + Duration::from_secs(8);
            let mut stream = loop {
                if let Ok((conn, _)) = listener.accept() {
                    break BufReader::new(conn);
                }
                assert!(Instant::now() < until, "expected another worker request");
                thread::sleep(Duration::from_millis(10));
            };
            // Accepted sockets inherit nonblocking mode on Darwin. Wait for
            // actual EOF instead of treating an empty receive queue as one.
            stream.get_ref().set_nonblocking(false).unwrap();
            stream
                .get_ref()
                .set_read_timeout(Some(Duration::from_secs(5)))
                .unwrap();
            let mut url = String::new();
            stream.read_line(&mut url).unwrap();
            let mut size = None;
            loop {
                let mut line = String::new();
                assert!(stream.read_line(&mut line).unwrap() > 0);
                if line == "\r\n" {
                    break;
                }
                if let Some(n) = line.to_ascii_lowercase().strip_prefix("content-length: ") {
                    size = Some(n.trim().parse::<usize>().unwrap());
                }
            }
            let mut bytes = vec![0; size.unwrap()];
            stream.read_exact(&mut bytes).unwrap();
            if matches!(answer, Answer::Pulse(_) | Answer::Missed | Answer::Denied) {
                assert!(url.starts_with("POST /api/v1/builders "), "{url}");
                assert_eq!(
                    serde_json::from_slice::<Value>(&bytes).unwrap()["action"],
                    "pulse"
                );
            } else {
                assert!(url.starts_with("POST /api/v1/builds "), "{url}");
                let data = String::from_utf8(bytes).unwrap();
                assert!(data.contains("archive contents") && data.contains("name=\"builder\""));
            }
            let (status, headers, body) = match answer {
                Answer::Pulse(state) => {
                    ("200 OK", "", json!({"job":Job{state,..template.clone()}}))
                }
                Answer::Missed => ("502 Bad Gateway", "", Value::Null),
                Answer::Denied => ("403 Forbidden", "", Value::Null),
                Answer::Busy => (
                    "503 Service Unavailable",
                    "x-tether-hub: busy\r\nRetry-After: 0\r\n",
                    Value::Null,
                ),
                Answer::Proxy => (
                    "503 Service Unavailable",
                    "Retry-After: 0\r\n",
                    json!({"code":"hub_busy","retryable":true,"retryAfterSeconds":0}),
                ),
                Answer::Upload => (
                    "201 Created",
                    "",
                    json!({"id":7,"app_id":1,"bundle_id":"org.example.demo","target":"simulator"}),
                ),
                Answer::Lost => continue,
                Answer::Cancel => {
                    stop.cancel();
                    let mut byte = [0];
                    assert_eq!(
                        stream.read(&mut byte).unwrap(),
                        0,
                        "the cancelled upload must close"
                    );
                    continue;
                }
            };
            let body = body.to_string();
            write!(stream.get_mut(),"HTTP/1.1 {status}\r\n{headers}Content-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",body.len()).unwrap();
        }
    });
    let dir = tempfile::tempdir().unwrap();
    let archive = dir.path().join("Demo.app.zip");
    std::fs::write(&archive, "archive contents").unwrap();
    let settings = Settings {
        repo: "/tmp/repo".into(),
        branch: "demo".into(),
        task: Task::Simulator {
            input: "Demo.xcodeproj".into(),
            scheme: "Demo".into(),
            product: "Demo.app".into(),
        },
    };
    let proof = Upload {
        id: job.id.clone(),
        commit: job.commit.clone(),
        claim: "b".repeat(32),
        scheme: "Demo".into(),
        xcode: "Xcode 27".into(),
    };
    let work = Work {
        client: &client,
        job,
        claim: proof.claim.clone(),
        settings: &settings,
        share_errors: false,
    };
    let outcome = work.upload(&proof, &archive, &Cancel::default(), &abort);
    server.join().unwrap();
    outcome
}

fn ready() -> State {
    State::Ready {
        build: 7,
        bundle: "org.example.demo".into(),
        scheme: "Demo".into(),
        xcode: "Xcode 27".into(),
        sha256: "d".repeat(64),
    }
}

#[test]
fn a_missed_heartbeat_and_an_explicit_busy_response_can_recover() {
    use Answer::*;
    assert_eq!(
        exercise(vec![
            Missed,
            Pulse(State::Building),
            Busy,
            Pulse(State::Building),
            Upload,
            Pulse(ready())
        ]),
        Ok(7)
    );
}

#[test]
fn upload_recovery_reads_the_receipt_without_repeating_an_uncertain_stream() {
    use Answer::*;
    assert_eq!(
        exercise(vec![Pulse(State::Building), Lost, Pulse(ready())]),
        Ok(7)
    );
    assert_eq!(
        exercise(vec![Pulse(State::Building), Proxy, Pulse(State::Building)]),
        Err(Failure::Upload)
    );
    assert_eq!(
        exercise(vec![
            Pulse(State::Building),
            Lost,
            Pulse(State::failed(Failure::Cancelled))
        ]),
        Err(Failure::Cancelled)
    );
}

#[test]
fn aborting_the_upload_closes_the_stream_and_checks_the_original_claim() {
    use Answer::*;
    assert_eq!(
        exercise(vec![Pulse(State::Building), Cancel, Pulse(ready())]),
        Ok(7)
    );
    assert_eq!(exercise(vec![Denied]), Err(Failure::Revoked));
}
