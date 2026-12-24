//! What a Mac says of itself and its devices, on the hub: the tags, the service tiers it takes and
//! live views it turned off.

use tether_hub_link::mac::Tiers;
use tether_hub_link::protocol::RuntimeInventory;

use super::lab_tests::{PHONE, connect, connect_with_id, lab_features, lab_hub, row};
use super::*;

const SIMULATOR: &str = "00000000-0000-0000-0000-00000000A001";
const OTHER: &str = "00000000-0000-0000-0000-00000000A002";

fn tagged(id: &str, tags: &[&str]) -> DeviceSummary {
    DeviceSummary {
        tags: tags.iter().map(|tag| (*tag).to_owned()).collect(),
        ..row(id, "simulator", None)
    }
}

/// How many `worker.tags-changed` events there are, each with its number of devices.
fn changes(shared: &Shared) -> Vec<Option<i64>> {
    shared
        .notices
        .events
        .kept()
        .into_iter()
        .filter(|(event, ..)| *event == Event::TagsChanged)
        .map(|(_, _, detail)| {
            assert_eq!(detail.device, None);
            assert_eq!(detail.reason, None);
            detail.number
        })
        .collect()
}

#[tokio::test]
async fn a_mac_that_comes_back_with_other_tags_is_one_event_with_a_count() {
    let hub = lab_hub(None);
    let before = || vec![tagged(SIMULATOR, &["ci"]), tagged(OTHER, &["ci"])];
    let _first = connect(&hub, lab_features(), before());
    assert!(changes(&hub.shared).is_empty(), "the first tags are news");
    // The same tags again: nothing changed.
    let _same = connect(&hub, lab_features(), before());
    assert!(changes(&hub.shared).is_empty());
    // An empty list says nothing yet, and a device the hub did not know did not change.
    let (_other, connection) = connect_with_id(&hub, lab_features(), Vec::new());
    assert!(changes(&hub.shared).is_empty());
    let after = vec![
        tagged(SIMULATOR, &["nightly"]),
        tagged(OTHER, &[]),
        tagged("00000000-0000-0000-0000-00000000A003", &["new"]),
    ];
    hub.shared.set_devices(&hub.mac, connection, after.clone());
    assert_eq!(changes(&hub.shared), [Some(2)]);
    let kept = hub.shared.notices.events.kept();
    let (.., detail) = (kept.iter())
        .find(|(event, ..)| *event == Event::TagsChanged)
        .unwrap();
    assert_eq!(detail.more.added, ["nightly"]);
    assert_eq!(detail.more.removed, ["ci"]);
    // Later lists of the same connection are not compared again.
    hub.shared.set_devices(&hub.mac, connection, after);
    assert_eq!(changes(&hub.shared), [Some(2)]);
}

#[tokio::test]
async fn an_enrolled_phones_tags_are_not_the_macs_statement() {
    let hub = lab_hub(None);
    let _first = connect(
        &hub,
        lab_features(),
        vec![row(PHONE, "physical", Some(vec!["ci"]))],
    );
    let _second = connect(
        &hub,
        lab_features(),
        vec![row(PHONE, "physical", Some(vec!["nightly"]))],
    );
    assert!(changes(&hub.shared).is_empty());
}

#[tokio::test]
async fn a_pool_can_ask_for_tags_and_they_never_open_what_it_does_not_grant() {
    let grant = |tags: &'static [&'static str], phones: &'static [&'static str]| {
        move |mac: &str, token: &str| {
            serde_json::json!([{"mac": mac, "mode": "agents_only", "tokens": [token],
                "lab_phones": phones, "tags": tags}])
        }
    };
    let claimable = |hub: &super::lab_tests::LabHub| -> Vec<String> {
        hub.shared.agent_listing(&hub.hash)[0]["devices"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|device| device["revision"].is_string())
            .map(|device| device["id"].as_str().unwrap().to_owned())
            .collect()
    };
    let mut phone = row(PHONE, "physical", Some(vec!["ci"]));
    let devices = |phone: &DeviceSummary| {
        vec![
            tagged(SIMULATOR, &["ci", "fast"]),
            tagged(OTHER, &["ci"]),
            phone.clone(),
        ]
    };
    let policy = grant(&["ci", "fast"], &[]);
    let hub = lab_hub(Some(&policy));
    let _mac = connect(&hub, lab_features(), devices(&phone));
    assert_eq!(claimable(&hub), [SIMULATOR]);

    // An enrolled phone's own tag is not the Mac's, and the Mac's tag does not enrol a phone.
    let policy = grant(&["ci"], &["tag:ci"]);
    let hub = lab_hub(Some(&policy));
    let _mac = connect(&hub, lab_features(), devices(&phone));
    assert_eq!(claimable(&hub), [SIMULATOR, OTHER]);
    phone.tags = vec!["ci".into()];
    let _mac = connect(&hub, lab_features(), devices(&phone));
    assert_eq!(claimable(&hub), [SIMULATOR, OTHER, PHONE]);
    let policy = grant(&["ci"], &[]);
    let hub = lab_hub(Some(&policy));
    let _mac = connect(&hub, lab_features(), devices(&phone));
    assert_eq!(claimable(&hub), [SIMULATOR, OTHER]);
}

#[tokio::test]
async fn the_listing_says_what_a_mac_refuses_and_nothing_of_one_that_refuses_nothing() {
    let hub = lab_hub(None);
    let host = |hub: &super::lab_tests::LabHub| hub.shared.agent_listing(&hub.hash)[0].clone();
    // An older Mac says nothing of tiers or watching.
    let _old = connect(&hub, lab_features(), vec![tagged(SIMULATOR, &[])]);
    let old = host(&hub);
    assert!(old.get("service_tiers").is_none() && old.get("watching").is_none());
    assert!(old.get("emulator_tiers").is_none());
    assert!(old["devices"][0].get("tags").is_none());
    let _new = connect(
        &hub,
        HostFeatures {
            tiers: Tiers::parse("stock,lean", "--service-tiers").unwrap(),
            android_tiers: true,
            watching_off: true,
            ..lab_features()
        },
        vec![tagged(SIMULATOR, &["ci"])],
    );
    let new = host(&hub);
    assert_eq!(new["service_tiers"], serde_json::json!(["stock", "lean"]));
    assert_eq!(new["emulator_tiers"], new["service_tiers"]);
    assert_eq!(new["watching"], false);
    assert_eq!(new["devices"][0]["tags"], serde_json::json!(["ci"]));
}

#[tokio::test]
async fn a_platform_that_goes_and_comes_back_is_one_event_each_way() {
    let hub = lab_hub(None);
    let features = HostFeatures {
        runtimes: true,
        ..lab_features()
    };
    let report = |names: &[&str]| {
        Some(RuntimeInventory {
            available: names.iter().map(|name| (*name).to_owned()).collect(),
            missing: Vec::new(),
        })
    };
    let said = || -> Vec<(Event, Option<String>)> {
        (hub.shared.notices.events.kept().into_iter())
            .filter(|(event, ..)| {
                matches!(event, Event::PlatformAvailable | Event::PlatformUnavailable)
            })
            .map(|(event, _, detail)| (event, detail.reason))
            .collect()
    };
    let (_mac, connection) = connect_with_id(&hub, features, Vec::new());
    // The first word about a platform is no change.
    hub.shared
        .set_runtimes(&hub.mac, connection, report(&["iOS 27.2"]));
    assert!(said().is_empty());
    hub.shared.set_runtimes(&hub.mac, connection, report(&[]));
    hub.shared.set_runtimes(&hub.mac, connection, report(&[]));
    let gone = (Event::PlatformUnavailable, Some("ios".to_owned()));
    assert_eq!(said(), std::slice::from_ref(&gone));
    // A report that cannot say takes nothing back.
    hub.shared.set_runtimes(&hub.mac, connection, None);
    assert_eq!(said().len(), 1);
    // Nor does one of a connection that is over.
    hub.shared
        .set_runtimes(&hub.mac, connection + 1, report(&["iOS 27.2"]));
    assert_eq!(said().len(), 1);
    hub.shared
        .set_runtimes(&hub.mac, connection, report(&["iOS 27.2"]));
    let back = (Event::PlatformAvailable, Some("ios".to_owned()));
    assert_eq!(said(), [gone, back]);
}
