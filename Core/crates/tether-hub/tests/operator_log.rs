//! What an operator reads with `tether-hub logs` and `tether-hub events`: how many entries a
//! `--lines` count returns, which ones, and that a request the hub could not answer is written
//! down while it keeps serving everyone else.

mod support;

use http::StatusCode;
use serde_json::{Value, json};
use support::{Fleet, PageServer, StandIn, eventually};

const PASSWORD: &str = "correct horse passing";

/// Runs the real `tether-hub` program against the state folder of a running hub.
async fn operator(folder: &std::path::Path, args: &[&str]) -> std::process::Output {
    let mut child = std::process::Command::new(env!("CARGO_BIN_EXE_tether-hub"));
    child.env_clear().arg("--state-dir").arg(folder).args(args);
    tokio::task::spawn_blocking(move || child.output().unwrap())
        .await
        .unwrap()
}

async fn entries(folder: &std::path::Path, lines: &str) -> Vec<Value> {
    let answer = operator(folder, &["logs", "--json", "--lines", lines]).await;
    assert!(
        answer.status.success(),
        "{}",
        String::from_utf8_lossy(&answer.stderr)
    );
    let page: Value = serde_json::from_slice(&answer.stdout).unwrap();
    page["entries"].as_array().unwrap().clone()
}

#[tokio::test]
async fn lines_count_the_newest_entries_in_the_order_they_happened() {
    let fleet = Fleet::start("operator-lines").await;
    let page = PageServer::start("lines-worker").await;
    // Three Macs: the same Mac connecting again within a minute is one entry with a count.
    for number in 1..=3 {
        let token = fleet.add_mac(&format!("Lines Mac {number}"));
        let connector = fleet
            .connect(&token, &page, StandIn::new("Test iPhone"))
            .await;
        connector.stop().await;
    }
    let folder = fleet.state_dir.clone();
    eventually("every connection is written down", async || {
        entries(&folder, "512")
            .await
            .iter()
            .filter(|entry| entry["event"] == "worker.disconnected")
            .count()
            == 3
    })
    .await;

    let everything = entries(&folder, "512").await;
    assert_eq!(everything[0]["event"], "hub.started", "{everything:?}");
    assert!(everything.len() >= 7, "{everything:?}");
    // The default is not the whole journal either: a count below it still shows the newest.
    for wanted in [1, 2, 5, everything.len()] {
        let newest = entries(&folder, &wanted.to_string()).await;
        assert_eq!(newest.len(), wanted);
        assert_eq!(
            newest,
            everything[everything.len() - wanted..],
            "--lines {wanted} did not show the newest entries in order"
        );
    }
    // A count larger than the journal shows all of it, not an error.
    assert_eq!(entries(&folder, "512").await.len(), everything.len());
    fleet_stop(fleet).await;
}

#[tokio::test]
async fn a_count_that_is_not_one_to_512_is_refused_with_its_range_and_reads_nothing() {
    let fleet = Fleet::start("operator-bad-lines").await;
    let folder = fleet.state_dir.clone();
    for bad in ["0", "513", "-1", "abc", "1.5", "", "99999999999999999999"] {
        for command in ["logs", "events"] {
            let answer = operator(&folder, &[command, "--lines", bad]).await;
            assert_eq!(answer.status.code(), Some(2), "{command} --lines {bad:?}");
            assert!(answer.stdout.is_empty(), "{command} --lines {bad:?}");
            let message = String::from_utf8_lossy(&answer.stderr).into_owned();
            assert!(
                message.contains("--lines must be an integer from 1 through 512."),
                "{command} --lines {bad:?}: {message}"
            );
        }
    }
    // The refusals did not disturb the hub: it still answers and the log still reads.
    assert_eq!(
        fleet.get("/api/fleet", "").await.status,
        StatusCode::UNAUTHORIZED
    );
    assert!(!entries(&folder, "1").await.is_empty());
    fleet_stop(fleet).await;
}

#[tokio::test]
async fn a_request_the_hub_could_not_answer_is_logged_and_the_next_one_is_served() {
    let fleet = Fleet::start("op-fail").await;
    let admin = cookie(action(&fleet, "", setup()).await);
    let other = cookie(
        action(
            &fleet,
            "",
            json!({"action":"sign_in", "email":"admin@example.com", "password":PASSWORD}),
        )
        .await,
    );
    let folder = fleet.state_dir.clone();
    assert!(
        !entries(&folder, "512")
            .await
            .iter()
            .any(|entry| entry["event"] == "request.failed")
    );
    // The folder where the hub keeps sign-ins cannot be written now: the answer is a 500.
    let file = folder.join("sessions.json");
    std::fs::remove_file(&file).unwrap();
    std::fs::create_dir(&file).unwrap();
    let end = json!({"action":"sign_out_others", "current":PASSWORD});
    let failed = action(&fleet, &admin, end).await;
    assert_eq!(failed.status, StatusCode::INTERNAL_SERVER_ERROR);
    let text = failed.text();
    assert!(!text.contains(folder.to_str().unwrap()), "{text}");
    eventually("the failed answer is written down", async || {
        entries(&folder, "512")
            .await
            .iter()
            .any(|entry| entry["event"] == "request.failed")
    })
    .await;
    let logged = operator(&folder, &["logs", "--json", "--lines", "512"]).await;
    let logged = String::from_utf8(logged.stdout).unwrap();
    // The operator sees that a request failed, not the sign-in cookie or the person's address.
    assert!(
        !logged.contains(&admin)
            && !logged.contains(&other)
            && !logged.contains("admin@example.com")
            && !logged.contains(PASSWORD),
        "{logged}"
    );
    // Everyone else keeps being served.
    assert_eq!(fleet.get("/api/fleet", &other).await.status, StatusCode::OK);
    fleet_stop(fleet).await;
}

async fn fleet_stop(mut fleet: Fleet) {
    fleet.stop().await;
}

async fn action(fleet: &Fleet, cookie: &str, body: Value) -> support::Answer {
    fleet
        .send(
            "POST",
            "/api/account",
            &[
                ("origin", &fleet.origin()),
                ("cookie", cookie),
                ("content-type", "application/json"),
            ],
            body.to_string(),
        )
        .await
}

fn cookie(answer: support::Answer) -> String {
    assert_eq!(answer.status, StatusCode::OK, "{}", answer.text());
    let header = answer.header("set-cookie").unwrap();
    header.split(';').next().unwrap().to_string()
}

fn setup() -> Value {
    json!({"action":"setup", "name":"Admin", "email":"admin@example.com", "password":PASSWORD})
}
