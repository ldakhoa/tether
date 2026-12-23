use serde_json::json;
use tether_core::host::ApprovalDecision;
use tether_core::testing::sample_settings;
use tether_core::tools::restore::Undo;
use tether_hub_link::agent::{Reply, Request};
use tokio_util::sync::CancellationToken;

use super::*;
use crate::guest::tests::{Mac, SIMULATOR};

fn mac() -> Mac {
    Mac::new(SIMULATOR, Some(ApprovalDecision::AllowOnce))
}

/// Holds the device, makes it dark and goes away as a Mac does that was killed.
async fn changed_and_killed(mac: &Mac) {
    let agent = mac.open(None);
    agent.claim().await.unwrap();
    let request = Request {
        tool: "set_device_setting".into(),
        arguments: json!({"setting": "appearance", "value": "dark"})
            .as_object()
            .unwrap()
            .clone(),
    };
    let reply = agent.call(request, CancellationToken::new()).await;
    assert!(matches!(reply, Reply::Done { .. }));
    assert_ne!(mac.session().settings_now(), sample_settings());
    mac.sessions.restores.lock().unwrap().clear();
}

fn left(mac: &Mac) -> Vec<(String, HoldRestore)> {
    let host: Arc<dyn AgentHost> = mac.sessions.clone();
    take_leftovers(&mac.lease(), &mac.tools, &host)
}

#[tokio::test]
async fn a_mac_that_was_killed_puts_the_device_back_when_it_starts_again() {
    let mac = mac();
    changed_and_killed(&mac).await;
    let next = mac.open(None);
    // Nobody gets the device meanwhile.
    let refused = next.claim().await.unwrap_err();
    assert_eq!(refused.to_string(), STILL_RESTORING);
    let mut left_now = left(&mac);
    let (device, restore) = left_now.pop().unwrap();
    assert_eq!(device, SIMULATOR);
    // Its list is in use now, so it is taken once.
    assert!(left(&mac).is_empty() && left_now.is_empty());
    assert!(next.claim().await.is_err());
    assert!(restore.run().await);
    assert_eq!(mac.session().settings_now(), sample_settings());
    next.claim().await.unwrap();
}

#[tokio::test]
async fn a_list_in_use_is_nobody_elses() {
    let mac = mac();
    let agent = mac.open(None);
    agent.claim().await.unwrap();
    let request = Request {
        tool: "clear_status_bar".into(),
        arguments: Map::new(),
    };
    agent.call(request, CancellationToken::new()).await;
    // Still held by this hold, whose list is locked.
    let file = path(&mac.lease(), SIMULATOR);
    assert!(file.exists());
    assert!(Record::left_behind(file).is_none());
}

#[test]
fn a_line_that_was_cut_off_never_happened() {
    let folder = tempfile::tempdir().unwrap();
    let lease = folder.path().join("Lease Files");
    let mut changes = Changes::new(SIMULATOR);
    assert!(changes.add(vec![Undo::StatusBar]));
    let mut record = Record::create(&lease, SIMULATOR).unwrap();
    record.write(&changes).unwrap();
    record.file.write_all(b"{\"device\":\"FAKE").unwrap();
    drop(record);
    let mut record = Record::left_behind(path(&lease, SIMULATOR)).unwrap();
    assert_eq!(record.written, Some(changes.clone()));
    // The next line replaces what was cut off.
    assert!(changes.add(vec![Undo::Location { before: None }]));
    record.write(&changes).unwrap();
    drop(record);
    let record = Record::left_behind(path(&lease, SIMULATOR)).unwrap();
    assert_eq!(record.written, Some(changes));
}

#[test]
fn a_list_without_a_whole_line_is_removed_and_one_nobody_can_read_stays() {
    let folder = tempfile::tempdir().unwrap();
    let lease = folder.path().join("Lease Files");
    drop(Record::create(&lease, SIMULATOR).unwrap());
    assert!(is_pending(&lease, SIMULATOR));
    assert!(Record::left_behind(path(&lease, SIMULATOR)).is_none());
    assert!(!is_pending(&lease, SIMULATOR));

    let mut record = Record::create(&lease, SIMULATOR).unwrap();
    record
        .file
        .write_all(b"{\"undo\":\"from a newer Tether\"}\n")
        .unwrap();
    drop(record);
    assert!(Record::left_behind(path(&lease, SIMULATOR)).is_none());
    assert!(is_pending(&lease, SIMULATOR));
}
