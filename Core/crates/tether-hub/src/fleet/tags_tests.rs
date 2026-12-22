//! Tags from the hub beside those of a Mac: where they show, what a pool makes of them, and what
//! a change of them leaves alone.

use serde_json::json;

use super::lab_tests::{LabHub, PHONE, connect, connect_with_id, lab_features, lab_hub, row};
use super::*;
use crate::device_tags::HubTags;

const SIMULATOR: &str = "00000000-0000-0000-0000-00000000A001";
const OTHER: &str = "00000000-0000-0000-0000-00000000A002";

fn simulator(id: &str, tags: &[&str]) -> DeviceSummary {
    DeviceSummary {
        tags: tags.iter().map(|tag| (*tag).to_owned()).collect(),
        ..row(id, "simulator", None)
    }
}

fn change(hub: &LabHub, change: impl FnOnce(&mut Fleet)) {
    hub.shared
        .state
        .update(|fleet| {
            change(fleet);
            Ok::<_, std::io::Error>(())
        })
        .unwrap();
    hub.shared.refresh();
}

/// Gives `device` these tags from the hub, as the command does.
fn give(hub: &LabHub, device: &DeviceSummary, tags: &[&str]) {
    let tags = tags.iter().map(|tag| (*tag).to_owned()).collect();
    let given = HubTags::new(tags, Some(device));
    change(hub, |fleet| {
        let record = fleet.hosts.iter_mut().find(|host| host.id == hub.mac);
        let tags = &mut record.unwrap().device_tags;
        tags.insert(device.id.clone(), given);
    });
}

fn devices(hub: &LabHub) -> Vec<serde_json::Value> {
    let listing = hub.shared.agent_listing(&hub.hash);
    listing[0]["devices"].as_array().unwrap().clone()
}

fn claimable(hub: &LabHub) -> Vec<String> {
    (devices(hub).iter())
        .filter(|device| device["revision"].is_string())
        .map(|device| device["id"].as_str().unwrap().to_owned())
        .collect()
}

#[tokio::test]
async fn a_listing_joins_both_sides_and_keeps_the_revision() {
    let hub = lab_hub(None);
    let device = simulator(SIMULATOR, &["ci", "fast"]);
    let _mac = connect(
        &hub,
        lab_features(),
        vec![device.clone(), simulator(OTHER, &["ci"])],
    );
    let before = devices(&hub);
    assert!(before[0].get("tag_sources").is_none());
    let mut changes = hub.shared.tags_changed();

    give(&hub, &device, &["gpu", "ci"]);
    assert!(changes.has_changed().unwrap());
    changes.mark_unchanged();
    let after = devices(&hub);
    assert_eq!(after[0]["tags"], json!(["ci", "fast", "gpu"]));
    assert_eq!(
        after[0]["tag_sources"],
        json!({"ci": ["mac", "hub"], "fast": ["mac"], "gpu": ["hub"]})
    );
    assert_eq!(after[0]["revision"], before[0]["revision"]);
    assert_eq!(after[1], before[1]);
    assert_eq!(
        hub.shared.tags_of(&hub.mac, SIMULATOR).unwrap(),
        ["ci", "fast", "gpu"]
    );
    // Another change of the file is no change of tags.
    change(&hub, |fleet| fleet.hosts[0].name = "Renamed".into());
    assert!(!changes.has_changed().unwrap());

    // The hub's go, and the Mac's word stands.
    change(&hub, |fleet| fleet.hosts[0].device_tags.clear());
    assert!(changes.has_changed().unwrap());
    assert_eq!(devices(&hub)[0]["tags"], json!(["ci", "fast"]));
    assert!(devices(&hub)[0].get("tag_sources").is_none());
}

#[tokio::test]
async fn another_device_under_the_same_id_does_not_inherit_the_tags() {
    let hub = lab_hub(None);
    let device = simulator(SIMULATOR, &[]);
    let _mac = connect(&hub, lab_features(), vec![device.clone()]);
    give(&hub, &device, &["gpu"]);
    let other = DeviceSummary {
        model: Some("iPad Pro".into()),
        ..device.clone()
    };
    let _mac = connect(&hub, lab_features(), vec![other]);
    assert!(devices(&hub)[0].get("tags").is_none());
    let known = hub.shared.known_devices();
    assert!(!known[0].applies && known[0].hub_tags == ["gpu"]);
    // The first one is back.
    let _mac = connect(&hub, lab_features(), vec![device]);
    assert_eq!(devices(&hub)[0]["tags"], json!(["gpu"]));
}

#[tokio::test]
async fn a_device_that_is_away_or_was_never_seen_keeps_its_tags_and_a_removed_mac_takes_them() {
    let hub = lab_hub(None);
    let device = simulator(SIMULATOR, &["ci"]);
    let (_mac, connection) = connect_with_id(&hub, lab_features(), vec![device.clone()]);
    give(&hub, &device, &["gpu"]);
    change(&hub, |fleet| {
        let given = HubTags::new(vec!["later".into()], None);
        fleet.hosts[0].device_tags.insert(OTHER.into(), given);
    });
    hub.shared.set_devices(&hub.mac, connection, Vec::new());
    assert_eq!(hub.shared.tags_of(&hub.mac, SIMULATOR), None);
    let known = hub.shared.known_devices();
    let states: Vec<_> = known
        .iter()
        .map(|known| (known.device.as_str(), known.state, known.hub_tags.join(",")))
        .collect();
    assert_eq!(
        states,
        [
            (SIMULATOR, "away", "gpu".to_owned()),
            (OTHER, "unseen", "later".to_owned())
        ]
    );
    assert_eq!(known[0].mac_tags, Some(vec!["ci".to_owned()]));
    assert_eq!(known[1].mac_tags, None);

    // A Mac added again under the same id starts without tags.
    let record = hub.shared.fleet().hosts[0].clone();
    change(&hub, |fleet| fleet.hosts.clear());
    assert!(hub.shared.known_devices().is_empty());
    change(&hub, |fleet| {
        fleet.hosts.push(HostRecord {
            device_tags: Default::default(),
            ..record
        });
    });
    let _mac = connect(&hub, lab_features(), vec![device]);
    assert_eq!(devices(&hub)[0]["tags"], json!(["ci"]));
}

#[tokio::test]
async fn a_pool_reads_the_hubs_tags_but_they_open_no_lab_phone() {
    let policy = |mac: &str, token: &str| {
        json!([{"mac": mac, "mode": "agents_only", "tokens": [token],
            "lab_phones": ["tag:bench"], "tags": ["gpu"]}])
    };
    let hub = lab_hub(Some(&policy));
    let device = simulator(SIMULATOR, &[]);
    let phone = row(PHONE, "physical", Some(vec!["ci"]));
    let _mac = connect(&hub, lab_features(), vec![device.clone(), phone.clone()]);
    assert!(claimable(&hub).is_empty());
    give(&hub, &device, &["gpu"]);
    assert_eq!(claimable(&hub), [SIMULATOR]);
    // The tag that enrols a phone for a token is given on the Mac alone.
    give(&hub, &phone, &["gpu", "bench"]);
    assert_eq!(claimable(&hub), [SIMULATOR]);
    give(&hub, &device, &["other"]);
    assert!(claimable(&hub).is_empty());
}
