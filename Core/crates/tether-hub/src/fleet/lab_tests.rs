//! Lab phones on the hub: which Mac may report them, which token's listing gets a claim
//! revision for them, and that a phone outside a token's device pool stays unclaimable.

use tether_hub_link::lab::LabSummary;

use super::*;
use crate::accounts::{self, Action, Client};

pub(crate) const PHONE: &str = "lab-ios-0123abcd";
pub(crate) const OTHER_PHONE: &str = "lab-android-89abcdef";

pub(crate) struct LabHub {
    pub(crate) _folder: tempfile::TempDir,
    pub(crate) shared: Arc<Shared>,
    /// The device control token's hash.
    pub(crate) hash: String,
    pub(crate) mac: String,
}

fn token(shared: &Shared, cookie: &str, name: &str, host: bool) -> String {
    let action = Action::Token {
        name: name.into(),
        days: None,
        host,
        write: false,
        devices: !host,
        operations: false,
    };
    let Ok(accounts::Reply::Changed(reply)) =
        accounts::apply(shared, action, Some(cookie), false, Client::Unknown)
    else {
        panic!("the token was refused");
    };
    reply["token"].as_str().unwrap().to_owned()
}

fn open(folder: &std::path::Path) -> Shared {
    Shared::new(
        StateDir::open(folder).unwrap(),
        History::open(folder, now()).unwrap(),
        OriginPolicy::new(None),
        HashSet::new(),
        None,
        FleetRules::default(),
    )
    .unwrap()
}

/// Builds the grant of a Mac from its token ID and the device token's ID.
pub(crate) type Grant<'a> = &'a dyn Fn(&str, &str) -> serde_json::Value;

/// A hub with a device control token and a Mac called `lab`. `pool` builds the grant of the
/// Mac from its token ID and the device token's ID; None writes no pool file.
pub(crate) fn lab_hub(pool: Option<Grant<'_>>) -> LabHub {
    let folder = tempfile::tempdir().unwrap();
    let state = StateDir::open(folder.path()).unwrap();
    let key = accounts::initialize(
        &state,
        "Test Admin",
        "admin@example.com",
        "correct horse battery staple",
    )
    .unwrap();
    drop(state);
    let (hash, mac_token) = {
        let shared = open(folder.path());
        let cookie = shared.open_session(key, accounts::LIFETIME, 4);
        let device = token(&shared, &cookie, "CI", false);
        let host = token(&shared, &cookie, "lab", true);
        (secrets::hash(&device), secrets::hash(&host))
    };
    if let Some(pool) = pool {
        let shared = open(folder.path());
        let fleet = shared.fleet();
        let device_id = fleet.team.device_token_id(&hash).unwrap().to_owned();
        let mac_id = fleet
            .team
            .mac_token_ids()
            .find(|(token, _)| *token == mac_token)
            .unwrap()
            .1
            .to_owned();
        std::fs::write(
            folder.path().join("device-pools.json"),
            serde_json::to_string(&pool(&mac_id, &device_id)).unwrap(),
        )
        .unwrap();
    }
    let shared = Arc::new(open(folder.path()));
    LabHub {
        _folder: folder,
        shared,
        hash,
        mac: "lab".into(),
    }
}

pub(crate) fn lab_features() -> HostFeatures {
    HostFeatures {
        sessions: true,
        admission: true,
        device_agent: true,
        agents_only: true,
        lab_devices: true,
        lab_builds: true,
        ..Default::default()
    }
}

pub(crate) fn row(id: &str, kind: &str, lab: Option<Vec<&str>>) -> DeviceSummary {
    DeviceSummary {
        id: id.into(),
        name: id.into(),
        kind: kind.into(),
        platform: if id.starts_with("lab-android") {
            "android"
        } else {
            "iOS"
        }
        .into(),
        os_version: Some("27.2".into()),
        worker_image: None,
        service_tier: None,
        capabilities: Default::default(),
        state: "booted".into(),
        session: None,
        start: None,
        model: Some("iPhone 18".into()),
        unavailable_reason: None,
        lab: lab.map(|tags| LabSummary {
            tags: tags.into_iter().map(str::to_owned).collect(),
            state: "ready".into(),
            reason: None,
            form: Some("phone".into()),
        }),
        tags: Vec::new(),
        traits: Default::default(),
    }
}

/// Connects the hub's Mac with `features` and reports `devices`.
pub(crate) fn connect(
    hub: &LabHub,
    features: HostFeatures,
    devices: Vec<DeviceSummary>,
) -> mpsc::Receiver<HubMessage> {
    connect_with_id(hub, features, devices).0
}

/// [`connect`], with the connection to report further inventories on.
pub(crate) fn connect_with_id(
    hub: &LabHub,
    features: HostFeatures,
    devices: Vec<DeviceSummary>,
) -> (mpsc::Receiver<HubMessage>, u64) {
    let record = hub
        .shared
        .fleet()
        .hosts
        .iter()
        .find(|record| record.id == hub.mac)
        .unwrap()
        .clone();
    let (sender, receiver) = mpsc::channel(16);
    let connection = hub.shared.attach_host(
        &record,
        sender,
        "test".into(),
        features,
        CancellationToken::new(),
        Default::default(),
    );
    hub.shared.set_devices(&hub.mac, connection, devices);
    (receiver, connection)
}

/// The listing of the device control token: each device ID with whether it has a revision.
fn claimable(hub: &LabHub) -> Vec<(String, bool)> {
    let listing = hub.shared.agent_listing(&hub.hash);
    let host = listing
        .iter()
        .find(|host| host["id"] == hub.mac.as_str())
        .unwrap();
    host["devices"]
        .as_array()
        .unwrap()
        .iter()
        .map(|device| {
            (
                device["id"].as_str().unwrap().to_owned(),
                device["revision"].is_string(),
            )
        })
        .collect()
}

fn grant(phones: &[&str]) -> impl Fn(&str, &str) -> serde_json::Value {
    let phones: Vec<String> = phones.iter().map(|p| (*p).to_owned()).collect();
    move |mac: &str, token: &str| serde_json::json!([{"mac": mac, "mode": "agents_only", "tokens": [token], "lab_phones": phones}])
}

fn inventory() -> Vec<DeviceSummary> {
    vec![
        row("sim-1", "simulator", None),
        row(PHONE, "physical", Some(vec!["ci"])),
        row(OTHER_PHONE, "physical", Some(vec!["nightly"])),
    ]
}

#[tokio::test]
async fn a_lab_phone_is_claimable_only_by_a_token_whose_pool_names_it_or_its_tag() {
    let by_alias = grant(&[PHONE]);
    let hub = lab_hub(Some(&by_alias));
    let _mac = connect(&hub, lab_features(), inventory());
    let rows = claimable(&hub);
    assert!(rows.contains(&("sim-1".into(), true)));
    assert!(rows.contains(&(PHONE.into(), true)));
    assert!(rows.contains(&(OTHER_PHONE.into(), false)));

    let by_tag = grant(&["tag:nightly"]);
    let hub = lab_hub(Some(&by_tag));
    let _mac = connect(&hub, lab_features(), inventory());
    let rows = claimable(&hub);
    assert!(rows.contains(&(PHONE.into(), false)));
    assert!(rows.contains(&(OTHER_PHONE.into(), true)));

    let nothing = grant(&[]);
    let hub = lab_hub(Some(&nothing));
    let _mac = connect(&hub, lab_features(), inventory());
    let rows = claimable(&hub);
    assert!(rows.contains(&(PHONE.into(), false)));
    assert!(rows.contains(&(OTHER_PHONE.into(), false)));
}

#[tokio::test]
async fn without_a_pool_file_no_real_device_is_claimable() {
    let hub = lab_hub(None);
    assert!(!hub.shared.has_device_pools());
    let _mac = connect(&hub, lab_features(), inventory());
    let rows = claimable(&hub);
    assert!(rows.contains(&(PHONE.into(), false)));
    assert!(rows.contains(&(OTHER_PHONE.into(), false)));
    assert!(rows.contains(&("sim-1".into(), true)));
}

#[tokio::test]
async fn a_linux_host_cannot_claim_the_lab_features_of_an_older_mac() {
    use tether_hub_link::system::HostSystem;

    let all = grant(&[PHONE, OTHER_PHONE]);
    // Older Macs omit the system feature.
    let mac = HostSystem::from_features(|_| false);
    for system in [mac, HostSystem::LinuxX86, HostSystem::LinuxArm] {
        let hub = lab_hub(Some(&all));
        let features = HostFeatures {
            system,
            ..lab_features()
        };
        let _host = connect(&hub, features, inventory());
        let rows = claimable(&hub);
        if system == mac {
            assert!(rows.contains(&(PHONE.into(), true)));
            assert!(rows.contains(&(OTHER_PHONE.into(), true)));
        } else {
            assert!(rows.iter().all(|(id, _)| !id.starts_with("lab-")));
        }
    }
}

#[tokio::test]
async fn a_mac_that_did_not_declare_lab_phones_cannot_report_them() {
    let all = grant(&[PHONE, OTHER_PHONE]);
    for features in [
        // An older Mac, or one without --lab-devices.
        HostFeatures {
            lab_devices: false,
            ..lab_features()
        },
        // A Mac that also lets people in, or runs a single-use guest.
        HostFeatures {
            agents_only: false,
            ..lab_features()
        },
        HostFeatures {
            single_use: true,
            ..lab_features()
        },
    ] {
        let hub = lab_hub(Some(&all));
        let _mac = connect(&hub, features, inventory());
        let rows = claimable(&hub);
        assert!(
            rows.iter().all(|(id, _)| !id.starts_with("lab-")),
            "{features:?}: {rows:?}"
        );
    }
}

#[tokio::test]
async fn an_older_mac_cannot_offer_a_phone_with_an_unsupported_or_missing_system() {
    for (id, old, supported, other) in [
        (PHONE, "16.7", "17.0", OTHER_PHONE),
        (OTHER_PHONE, "9", "10", PHONE),
    ] {
        let phones = [id, other];
        let all = grant(&phones);
        let hub = lab_hub(Some(&all));
        let phone = |os: Option<&str>| {
            let mut device = row(id, "physical", Some(vec![]));
            device.os_version = os.map(str::to_owned);
            device
        };
        let sibling = row(other, "physical", Some(vec![]));
        let (mut mac, connection) = connect_with_id(
            &hub,
            lab_features(),
            vec![phone(Some(supported)), sibling.clone()],
        );
        let revisions = || lock(&hub.shared.hosts)[&hub.mac].agent_revisions.clone();
        let original = revisions();
        let held = hub
            .shared
            .reserve_agent(&hub.mac, other, &original[other])
            .unwrap();
        for os in [None, Some(""), Some("unknown"), Some(old)] {
            hub.shared
                .set_devices(&hub.mac, connection, vec![phone(os), sibling.clone()]);
            assert!(!revisions().contains_key(id), "{id} {os:?}");
            assert!(
                hub.shared
                    .reserve_agent(&hub.mac, id, &original[id])
                    .is_err()
            );
            assert_eq!(revisions()[other], original[other]);
            assert!(!held.disconnected.is_cancelled());
        }
        drop(held);
        hub.shared.set_devices(
            &hub.mac,
            connection,
            vec![phone(Some(supported)), sibling.clone()],
        );
        let restored = revisions();
        assert_ne!(restored[id], original[id]);
        assert!(
            hub.shared
                .reserve_agent(&hub.mac, other, &original[other])
                .is_ok()
        );
        let returned = hub
            .shared
            .reserve_agent(&hub.mac, id, &restored[id])
            .unwrap();
        hub.shared.set_devices(&hub.mac, connection, vec![sibling]);
        assert!(returned.disconnected.is_cancelled());
        assert!(returned.open().await.is_err());
        assert!(mac.try_recv().is_err());
    }
}

#[tokio::test]
async fn rows_that_only_pretend_to_be_lab_phones_are_dropped() {
    let all = grant(&[PHONE, "tag:ci"]);
    let hub = lab_hub(Some(&all));
    let _mac = connect(
        &hub,
        lab_features(),
        vec![
            // A real ID, a virtual kind, a bad tag: none is a lab row.
            row(
                "00000000-0000-0000-0000-00000000A001",
                "physical",
                Some(vec!["ci"]),
            ),
            row(PHONE, "simulator", Some(vec!["ci"])),
            row("lab-ios-ffffffff", "physical", Some(vec!["Not A Tag"])),
            // A real device without lab data never gets a revision.
            row("00000000-0000-0000-0000-00000000A002", "physical", None),
        ],
    );
    let rows = claimable(&hub);
    assert_eq!(
        rows,
        vec![("00000000-0000-0000-0000-00000000A002".to_owned(), false)]
    );
}

#[test]
fn only_a_mac_that_serves_agents_alone_offers_lab_phones() {
    assert!(lab_devices(&lab_features()));
    assert!(!lab_devices(&HostFeatures {
        manage_devices: true,
        ..lab_features()
    }));
    assert!(!lab_devices(&HostFeatures {
        device_agent: false,
        ..lab_features()
    }));
    assert!(!lab_devices(&HostFeatures::default()));
}

fn in_state(mut row: DeviceSummary, state: &str) -> DeviceSummary {
    if let Some(lab) = row.lab.as_mut() {
        lab.state = state.into();
    }
    row
}

/// Each device ID of the listing with whether it is reserved (taken) for every token.
fn reserved(hub: &LabHub) -> Vec<(String, bool)> {
    let listing = hub.shared.agent_listing(&hub.hash);
    let host = listing
        .iter()
        .find(|host| host["id"] == hub.mac.as_str())
        .unwrap();
    host["devices"]
        .as_array()
        .unwrap()
        .iter()
        .map(|device| {
            (
                device["id"].as_str().unwrap().to_owned(),
                device["reserved"] == true,
            )
        })
        .collect()
}

#[tokio::test]
async fn a_phone_that_is_not_ready_is_listed_and_refuses_every_claim_until_it_is() {
    let all = grant(&[PHONE, OTHER_PHONE]);
    let hub = lab_hub(Some(&all));
    let phone = |state: &str| in_state(row(PHONE, "physical", Some(vec!["ci"])), state);
    let (_mac, connection) = connect_with_id(
        &hub,
        lab_features(),
        vec![
            phone("held"),
            in_state(row(OTHER_PHONE, "physical", Some(vec!["ci"])), "cleaning"),
            row("lab-ios-ffffffff", "physical", Some(vec!["ci"])),
        ],
    );
    let rows = claimable(&hub);
    assert!(rows.contains(&(PHONE.into(), true)));
    assert!(rows.contains(&(OTHER_PHONE.into(), true)));
    let taken = reserved(&hub);
    assert!(taken.contains(&(PHONE.into(), true)));
    assert!(taken.contains(&(OTHER_PHONE.into(), true)));
    // The third phone is not in the pool of the token at all.
    assert!(rows.contains(&("lab-ios-ffffffff".into(), false)));

    let revision = lock(&hub.shared.hosts)[&hub.mac].agent_revisions[PHONE].clone();
    let blockers = || hub.shared.blockers(&hub.mac, PHONE, &revision, None, None);
    let why = |state: &str, reason: Option<&str>| {
        let mut row = phone(state);
        row.lab.as_mut().unwrap().reason = reason.map(str::to_owned);
        row
    };
    for (state, reason, code) in [
        ("held", None, Code::DeviceBusy),
        ("cleaning", None, Code::DeviceCleaning),
        ("absent", Some("locked"), Code::DeviceLocked),
        ("absent", Some("unplugged"), Code::DeviceAbsent),
        ("absent", Some("unsupported_os"), Code::DeviceAbsent),
        ("absent", None, Code::DeviceAbsent),
        ("blocked", None, Code::DeviceBlocked),
        ("something newer", None, Code::DeviceBusy),
    ] {
        hub.shared
            .set_devices(&hub.mac, connection, vec![why(state, reason)]);
        // This Mac has not reported its load, which is said beside the reason.
        assert_eq!(blockers(), [code, Code::LoadUnknown], "{state}");
        assert!(matches!(
            hub.shared.reserve_agent(&hub.mac, PHONE, &revision),
            Err(CircuitError::Busy)
        ));
    }
    // Someone who waited gets it, under the revision they waited with.
    hub.shared
        .set_devices(&hub.mac, connection, vec![phone("ready")]);
    assert_eq!(blockers(), [Code::LoadUnknown]);
    assert!(hub.shared.reserve_agent(&hub.mac, PHONE, &revision).is_ok());
}

#[tokio::test]
async fn a_held_phone_keeps_its_pool_until_the_mac_reports_new_tags() {
    let by_tag = grant(&["tag:ci"]);
    let hub = lab_hub(Some(&by_tag));
    let (receiver, connection) = connect_with_id(
        &hub,
        lab_features(),
        vec![row(PHONE, "physical", Some(vec!["ci"]))],
    );
    assert!(claimable(&hub).contains(&(PHONE.into(), true)));
    // Retagged while held: the Mac reports the tags of the hold until it ends.
    let report = |devices| hub.shared.set_devices(&hub.mac, connection, devices);
    report(vec![in_state(
        row(PHONE, "physical", Some(vec!["ci"])),
        "held",
    )]);
    assert!(claimable(&hub).contains(&(PHONE.into(), true)));
    // The hold ends and the new tags arrive: the ci pool no longer reaches the phone.
    report(vec![row(PHONE, "physical", Some(vec!["nightly"]))]);
    assert!(claimable(&hub).contains(&(PHONE.into(), false)));
    drop(receiver);
}
