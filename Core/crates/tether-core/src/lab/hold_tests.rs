//! The lab phone rules on a fake probe: enrollment and its refusals, holds, absence and the
//! cleanup after each hold, including a host that stops at each step.

use std::sync::atomic::{AtomicI64, Ordering};

use async_trait::async_trait;

use super::fake::{FakeProbe, android, iphone};
use super::*;
use crate::lab::Marks;
use crate::lab::enroll::{self, Refusal, Request};

const KEPT: &str = "com.example.kept";
const LEASE: &str = "client-1";

struct Lab {
    _dir: tempfile::TempDir,
    store: LabStore,
    probe: Arc<FakeProbe>,
    clock: Arc<AtomicI64>,
    events: Arc<Mutex<Vec<LabEvent>>>,
}

impl Lab {
    fn new(phones: Vec<Attached>) -> Self {
        let dir = tempfile::tempdir().unwrap();
        let store = LabStore::new(dir.path().join("state"));
        let probe = FakeProbe::with(phones);
        Self {
            _dir: dir,
            store,
            probe,
            clock: Arc::new(AtomicI64::new(1_000)),
            events: Arc::default(),
        }
    }

    /// A host on the same state folder, as after a restart.
    fn host(&self) -> LabHost {
        self.host_with(LabOptions::default())
    }

    fn host_with(&self, options: LabOptions) -> LabHost {
        let clock = self.clock.clone();
        let events = self.events.clone();
        LabHost::new(LabStore::new(self.store.dir()), self.probe.clone(), options)
            .with_clock(move || clock.load(Ordering::SeqCst))
            .with_events(move |event| events.lock().unwrap().push(event.clone()))
    }

    fn advance(&self, seconds: i64) {
        self.clock.fetch_add(seconds, Ordering::SeqCst);
    }

    fn apps(&self, id: &str, apps: &[&str]) {
        self.probe.state().apps.insert(
            id.into(),
            apps.iter().map(|app| (*app).to_owned()).collect(),
        );
    }

    fn marks(&self, id: &str, change: impl FnOnce(&mut Marks)) {
        change(self.probe.state().marks.entry(id.into()).or_default());
    }

    async fn enroll(&self, id: &str) -> Result<Phone, Refusal> {
        Ok(self.enroll_with(id, None).await?.phone)
    }

    async fn enroll_with(
        &self,
        id: &str,
        keep_new_apps: Option<bool>,
    ) -> Result<enroll::Enrolled, Refusal> {
        let request = Request {
            id,
            tags: None,
            allow_network: false,
            automatic: false,
            keep_new_apps,
        };
        let checked = enroll::check(&self.store, None, &*self.probe, &request).await?;
        let now = self.clock.load(Ordering::SeqCst);
        enroll::enroll(&self.store, None, &*self.probe, &request, &checked, now).await
    }

    /// The lab lock, as a running host holds it.
    fn running_host(&self) -> crate::lab::store::HostLock {
        crate::lab::store::HostLock::take(self.store.dir()).unwrap()
    }

    fn marker(&self, alias: &str) -> Option<Hold> {
        self.store.read().unwrap().holds.get(alias).cloned()
    }

    fn set(&self, id: &str, change: impl FnOnce(&mut Attached)) {
        let mut state = self.probe.state();
        let phone = state
            .attached
            .iter_mut()
            .find(|phone| phone.id == id)
            .unwrap();
        change(phone);
    }

    fn unplug(&self, id: &str) {
        self.probe.state().attached.retain(|phone| phone.id != id);
    }

    /// A state folder that takes no writes, as on a full disk.
    fn writable(&self, writable: bool) {
        use std::os::unix::fs::PermissionsExt;
        let mode = if writable { 0o700 } else { 0o500 };
        std::fs::set_permissions(self.store.dir(), std::fs::Permissions::from_mode(mode)).unwrap();
    }

    fn slow(&self, app: &str) -> Arc<tokio::sync::Notify> {
        let slow = Arc::new(tokio::sync::Notify::new());
        self.probe.state().slow.insert(app.into(), slow.clone());
        slow
    }

    /// Waits until the uninstall of `app` was asked for.
    async fn until_uninstalling(&self, app: &str) {
        for _ in 0..500 {
            if self.uninstalled().iter().any(|asked| asked == app) {
                return;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        panic!("{app} was never uninstalled");
    }

    fn uninstalled(&self) -> Vec<String> {
        self.probe
            .state()
            .uninstalled
            .iter()
            .map(|(_, app)| app.clone())
            .collect()
    }

    fn events(&self) -> Vec<LabEvent> {
        self.events.lock().unwrap().clone()
    }
}

/// What a host does when it starts.
async fn start(host: &LabHost) {
    host.recover();
    host.tick().await;
}

/// One check of the phones, then the states as the hub would see them.
async fn offered(host: &LabHost) -> Vec<Offered> {
    host.observe().await;
    host.snapshot()
}

/// A hold released as the fleet circuit releases it: the marker first, then the cleanup.
async fn release(host: &LabHost, alias: &str, lease: &str) {
    if host.end_hold(alias, lease) {
        host.clean_after_release(alias).await;
    }
}

fn state_of(offered: &[Offered], alias: &str) -> PhoneState {
    offered
        .iter()
        .find(|phone| phone.alias == alias)
        .unwrap()
        .state
}

#[tokio::test]
async fn a_phone_nobody_enrolled_is_never_offered_held_or_changed() {
    let lab = Lab::new(vec![iphone("PHONE-A", "HW-A"), android("SERIAL-B")]);
    lab.apps("PHONE-A", &[KEPT]);
    lab.apps("SERIAL-B", &["com.example.other"]);
    let enrolled = lab.enroll("PHONE-A").await.unwrap();
    // Nothing asks the other phone anything, enrolling this one included.
    let host = lab.host();
    start(&host).await;
    let offered = offered(&host).await;
    assert_eq!(offered.len(), 1);
    assert_eq!(offered[0].alias, enrolled.alias);
    // No guess reaches the other phone: its ID, its serial, an alias shape, or another lease.
    for guess in ["SERIAL-B", "lab-android-00000000", "PHONE-A", "", "HW-A"] {
        assert!(host.begin_hold(guess, LEASE).await.is_err(), "{guess}");
        assert!(!host.holds(guess, LEASE), "{guess}");
        assert!(
            host.installing(guess, LEASE, "com.example.new").is_err(),
            "{guess}"
        );
        assert!(!host.end_hold(guess, LEASE));
    }
    host.tick().await;
    host.tick().await;
    assert!(lab.uninstalled().is_empty());
    assert!(host.resolve("SERIAL-B").is_none());
    // The hub's view carries the alias only.
    let text = format!("{offered:?}");
    assert!(!text.contains("PHONE-A") && !text.contains("HW-A"));
    // The host asked about its enrolled phone only, and ran no command for the other one.
    let state = lab.probe.state();
    assert!(!state.asked.iter().any(|id| id == "SERIAL-B"));
    assert!(!state.looks.is_empty());
    assert!(
        state
            .looks
            .iter()
            .all(|look| look.as_deref() == Some(&["PHONE-A".to_owned()][..]))
    );
}

#[tokio::test]
async fn a_phone_must_still_match_after_confirmation_and_after_reading_apps() {
    let lab = Lab::new(vec![iphone("PHONE-A", "HW-A")]);
    let request = Request {
        id: "PHONE-A",
        tags: None,
        allow_network: false,
        automatic: false,
        keep_new_apps: None,
    };
    let checked = enroll::check(&lab.store, None, &*lab.probe, &request)
        .await
        .unwrap();
    // A different phone arrived while the operator was confirming. Do not even ask for its apps.
    lab.set("PHONE-A", |seen| seen.hardware = Some("HW-B".into()));
    lab.probe.state().unreadable.insert("PHONE-A".into());
    assert_eq!(
        enroll::enroll(&lab.store, None, &*lab.probe, &request, &checked, 1).await,
        Err(Refusal::StateUnknown)
    );
    assert!(lab.store.read().unwrap().phones.is_empty());

    lab.set("PHONE-A", |seen| *seen = checked);
    lab.probe.state().unreadable.clear();
    lab.apps("PHONE-A", &[KEPT]);
    let phone = lab.enroll("PHONE-A").await.unwrap();
    let host = lab.host();
    host.begin_hold(&phone.alias, LEASE).await.unwrap();
    assert!(host.end_hold(&phone.alias, LEASE));
    let marker = lab.marker(&phone.alias).unwrap();
    // A swap during re-enrollment cannot change the kept list or cancel cleanup.
    let probe = lab.probe.clone();
    lab.probe.state().during_apps = Some(Box::new(move || {
        let mut state = probe.state();
        state.attached[0] = iphone("PHONE-A", "HW-B");
        state.apps.clear();
    }));
    assert_eq!(
        lab.enroll_with("PHONE-A", Some(true)).await,
        Err(Refusal::StateUnknown)
    );
    assert_eq!(lab.marker(&phone.alias), Some(marker));
    assert_eq!(lab.store.read().unwrap().phones, [phone]);
    assert!(lab.uninstalled().is_empty());
}

#[tokio::test]
async fn a_duplicate_id_cannot_be_enrolled_held_or_cleaned() {
    let lab = Lab::new(vec![iphone("PHONE-A", "HW-A")]);
    let phone = lab.enroll("PHONE-A").await.unwrap();
    let host = lab.host();
    host.begin_hold(&phone.alias, LEASE).await.unwrap();
    lab.apps("PHONE-A", &["com.example.job"]);
    lab.probe.state().attached.push(iphone("PHONE-A", "HW-B"));
    assert_eq!(lab.enroll("PHONE-A").await, Err(Refusal::StateUnknown));
    host.tick().await;
    assert!(!host.holds("PHONE-A", LEASE));
    assert!(host.begin_hold(&phone.alias, LEASE).await.is_err());
    assert!(lab.uninstalled().is_empty());
    lab.probe.state().attached.pop();
    host.tick().await;
    assert_eq!(lab.uninstalled(), ["com.example.job"]);
}

#[tokio::test]
async fn a_mixed_lab_probes_only_the_enrolled_platform_for_each_id() {
    let lab = Lab::new(vec![iphone("PHONE-A", "HW-A"), android("SERIAL-B")]);
    lab.enroll("PHONE-A").await.unwrap();
    lab.enroll("SERIAL-B").await.unwrap();
    // A personal Android phone happens to have the same serial as a CoreDevice ID.
    lab.probe.state().attached.push(android("PHONE-A"));
    lab.probe.state().asked.clear();
    let rows = offered(&lab.host()).await;
    assert_eq!(rows.len(), 2);
    assert!(rows.iter().all(|row| row.state == PhoneState::Ready));
    assert_eq!(lab.probe.state().asked, ["PHONE-A", "SERIAL-B"]);
    assert_eq!(lab.enroll("PHONE-A").await, Err(Refusal::StateUnknown));
}

#[tokio::test]
async fn enrollment_refuses_each_phone_it_cannot_keep_apart_and_writes_nothing() {
    let mut locked = iphone("LOCKED", "HW-L");
    locked.condition = Condition::Locked;
    let mut untrusted = iphone("UNTRUSTED", "HW-U");
    untrusted.condition = Condition::Untrusted;
    let mut developer = iphone("DEV-OFF", "HW-D");
    developer.condition = Condition::DeveloperModeOff;
    let mut debugging = android("NO-DEBUG");
    debugging.condition = Condition::DebuggingNotAllowed;
    let mut simulated = iphone("SIMULATED", "HW-S");
    simulated.virtual_device = true;
    let mut old = iphone("OLD", "HW-O");
    old.os = "16.7".into();
    let mut network = iphone("NETWORK", "HW-N");
    network.connection = Connection::Network;
    let mut nameless = android("NAMELESS");
    nameless.hardware = None;
    let mut unnamed = android("UNNAMED");
    unnamed.hardware = Some("0123456789abcdef".into());
    // The same hardware as PHONE-A under another ID, as over the network.
    let twin = iphone("TWIN", "HW-A");
    let lab = Lab::new(vec![
        iphone("PHONE-A", "HW-A"),
        locked,
        untrusted,
        developer,
        debugging,
        simulated,
        old,
        network,
        nameless,
        unnamed,
        android("SHARED"),
        android("UNUSUAL"),
        twin,
    ]);
    lab.marks("SHARED", |marks| marks.other_users = true);
    lab.probe.state().unreadable.insert("UNUSUAL".into());
    lab.enroll("PHONE-A").await.unwrap();
    let before = std::fs::read(lab.store.path()).unwrap();
    for (id, code) in [
        ("MISSING", "not_found"),
        ("LOCKED", "locked"),
        ("UNTRUSTED", "not_trusted"),
        ("DEV-OFF", "developer_mode_off"),
        ("NO-DEBUG", "usb_debugging_not_allowed"),
        ("SIMULATED", "virtual_device"),
        ("OLD", "unsupported_os"),
        ("NETWORK", "network_needs_allow_network"),
        ("NAMELESS", "no_hardware_id"),
        ("UNNAMED", "shared_serial"),
        ("SHARED", "other_users"),
        ("UNUSUAL", "apps_unreadable"),
        ("TWIN", "same_phone_other_id"),
    ] {
        let refusal = lab.enroll(id).await.unwrap_err();
        assert_eq!(refusal.code(), code, "{id}");
        assert!(!refusal.to_string().is_empty());
    }
    assert_eq!(std::fs::read(lab.store.path()).unwrap(), before);
}

#[tokio::test]
async fn a_network_phone_needs_its_own_opt_in_and_is_never_enrolled_automatically() {
    let mut network = iphone("NETWORK", "HW-N");
    network.connection = Connection::Network;
    let lab = Lab::new(vec![network]);
    let request = Request {
        id: "NETWORK",
        tags: None,
        allow_network: true,
        automatic: true,
        keep_new_apps: None,
    };
    let refusal = enroll::check(&lab.store, None, &*lab.probe, &request)
        .await
        .unwrap_err();
    assert_eq!(refusal.code(), "network_needs_allow_network");
    let request = Request {
        automatic: false,
        ..request
    };
    let checked = enroll::check(&lab.store, None, &*lab.probe, &request)
        .await
        .unwrap();
    let phone = enroll::enroll(&lab.store, None, &*lab.probe, &request, &checked, 1)
        .await
        .unwrap()
        .phone;
    assert!(phone.network);
    let host = lab.host();
    assert!(host.begin_hold(&phone.alias, LEASE).await.is_ok());
}

#[tokio::test]
async fn enrolling_again_refreshes_the_phone_and_keeps_alias_and_tags() {
    let lab = Lab::new(vec![iphone("PHONE-A", "HW-A")]);
    lab.apps("PHONE-A", &[KEPT]);
    let first = lab.enroll("PHONE-A").await.unwrap();
    enroll::tag(&lab.store, &first.alias, vec!["ci".into()]).unwrap();
    lab.set("PHONE-A", |phone| phone.os = "27.3".into());
    lab.apps("PHONE-A", &[KEPT]);
    let second = lab.enroll("PHONE-A").await.unwrap();
    assert_eq!(second.alias, first.alias);
    assert_eq!(second.tags, ["ci"]);
    assert_eq!(second.os, "27.3");
    assert_eq!(second.apps, [KEPT]);
    assert_eq!(lab.store.read().unwrap().phones.len(), 1);
}

#[tokio::test]
async fn two_state_folders_never_enroll_the_same_phone() {
    let lab = Lab::new(vec![iphone("PHONE-A", "HW-A")]);
    let claims = crate::lab::store::Claims::new(lab._dir.path().join("claims"));
    let other = LabStore::new(lab._dir.path().join("other"));
    let request = Request {
        id: "PHONE-A",
        tags: None,
        allow_network: false,
        automatic: false,
        keep_new_apps: None,
    };
    let checked = enroll::check(&lab.store, Some(&claims), &*lab.probe, &request)
        .await
        .unwrap();
    enroll::enroll(
        &lab.store,
        Some(&claims),
        &*lab.probe,
        &request,
        &checked,
        1,
    )
    .await
    .unwrap();
    let refusal = enroll::check(&other, Some(&claims), &*lab.probe, &request)
        .await
        .unwrap_err();
    assert_eq!(refusal.code(), "enrolled_elsewhere");
    // Once the first folder lets it go, the second may take it.
    enroll::unenroll(&lab.store, Some(&claims), "PHONE-A").unwrap();
    assert!(
        enroll::check(&other, Some(&claims), &*lab.probe, &request)
            .await
            .is_ok()
    );
}

#[tokio::test]
async fn a_hold_writes_its_marker_first_and_only_its_lease_passes_the_check() {
    let lab = Lab::new(vec![iphone("PHONE-A", "HW-A")]);
    let phone = lab.enroll("PHONE-A").await.unwrap();
    let host = lab.host();
    let held = host.begin_hold(&phone.alias, LEASE).await.unwrap();
    assert_eq!(held.id, "PHONE-A");
    let marker = lab.marker(&phone.alias).unwrap();
    assert_eq!(marker.phase, Phase::Held);
    assert_eq!(marker.lease, LEASE);
    assert!(host.holds("PHONE-A", LEASE));
    assert!(!host.holds("PHONE-A", "client-2"));
    assert!(!host.holds("PHONE-A", ""));
    assert!(host.begin_hold(&phone.alias, "client-2").await.is_err());
    assert_eq!(
        state_of(&offered(&host).await, &phone.alias),
        PhoneState::Held
    );
    // While its host runs, neither unenrolling nor enrolling again can drop the marker of a
    // running hold, and the refusal has its own code.
    let _running = lab.running_host();
    assert_eq!(
        enroll::unenroll(&lab.store, None, "PHONE-A")
            .unwrap_err()
            .code(),
        "busy"
    );
    assert_eq!(lab.enroll("PHONE-A").await.unwrap_err().code(), "busy");
    assert!(lab.marker(&phone.alias).is_some());
}

#[tokio::test]
async fn a_hold_is_refused_for_a_locked_phone_or_another_phone_under_its_id() {
    let lab = Lab::new(vec![iphone("PHONE-A", "HW-A")]);
    let phone = lab.enroll("PHONE-A").await.unwrap();
    let host = lab.host();
    lab.set("PHONE-A", |seen| seen.condition = Condition::Locked);
    assert!(host.begin_hold(&phone.alias, LEASE).await.is_err());
    // Another phone answers at the same ID or address.
    lab.set("PHONE-A", |seen| {
        seen.condition = Condition::Ready;
        seen.hardware = Some("HW-OTHER".into());
    });
    assert!(host.begin_hold(&phone.alias, LEASE).await.is_err());
    assert!(lab.marker(&phone.alias).is_none());
    offered(&host).await;
    let offered = offered(&host).await;
    assert_eq!(
        state_of(&offered, &phone.alias),
        PhoneState::Absent(AbsentReason::DifferentPhone)
    );
    // The other phone is never cleaned in this phone's name.
    host.tick().await;
    assert!(lab.uninstalled().is_empty());
}

#[tokio::test]
async fn a_lab_phone_must_still_run_a_supported_system_when_offered_and_held() {
    for (phone, old, supported) in [
        (iphone("PHONE-A", "HW-A"), "16.7", "17.0"),
        (android("SERIAL-A"), "9", "10"),
    ] {
        let id = phone.id.clone();
        let lab = Lab::new(vec![phone, android("UNENROLLED")]);
        lab.apps(&id, &[KEPT]);
        let alias = lab.enroll(&id).await.unwrap().alias;
        let host = lab.host();
        start(&host).await;
        assert_eq!(host.snapshot().len(), 1);
        assert_eq!(state_of(&host.snapshot(), &alias), PhoneState::Ready);

        for version in [old, "", "unknown"] {
            // The listing can be stale by the time a holder asks.
            lab.set(&id, |seen| seen.os = version.into());
            assert!(host.begin_hold(&alias, LEASE).await.is_err(), "{version:?}");
            assert!(lab.marker(&alias).is_none());
            let rows = offered(&host).await;
            assert_eq!(rows.len(), 1);
            assert_eq!(state_of(&rows, &alias).reason(), Some("unsupported_os"));
            assert_eq!(lab.marker(&alias).unwrap().phase, Phase::Cleaning);
            assert!(lab.uninstalled().is_empty());

            lab.set(&id, |seen| seen.os = supported.into());
            host.tick().await;
            assert!(lab.marker(&alias).is_none());
            assert_eq!(state_of(&host.snapshot(), &alias), PhoneState::Ready);
            assert_eq!(host.snapshot()[0].os, supported);
        }

        host.begin_hold(&alias, LEASE).await.unwrap();
        host.installing(&id, LEASE, "com.example.job").unwrap();
        lab.apps(&id, &[KEPT, "com.example.job"]);
        // A changed system ends the hold. Cleanup waits for a usable phone.
        lab.set(&id, |seen| seen.os = old.into());
        host.tick().await;
        assert!(!host.holds(&id, LEASE));
        assert_eq!(lab.marker(&alias).unwrap().phase, Phase::Cleaning);
        assert!(lab.uninstalled().is_empty());
        lab.set(&id, |seen| seen.os = supported.into());
        host.tick().await;
        assert_eq!(lab.uninstalled(), ["com.example.job"]);
        assert_eq!(lab.probe.state().apps[&id], [KEPT]);
        assert_eq!(state_of(&host.snapshot(), &alias), PhoneState::Ready);
    }
}

#[tokio::test]
async fn a_phone_counts_as_absent_only_after_two_checks() {
    let lab = Lab::new(vec![iphone("PHONE-A", "HW-A")]);
    let phone = lab.enroll("PHONE-A").await.unwrap();
    let host = lab.host();
    lab.set("PHONE-A", |seen| seen.condition = Condition::Locked);
    assert_eq!(
        state_of(&offered(&host).await, &phone.alias),
        PhoneState::Ready
    );
    assert_eq!(
        state_of(&offered(&host).await, &phone.alias),
        PhoneState::Absent(AbsentReason::Locked)
    );
    // A confirmed absence means anyone may have used it: it is cleaned when it is back.
    assert_eq!(lab.marker(&phone.alias).unwrap().phase, Phase::Cleaning);
    lab.set("PHONE-A", |seen| seen.condition = Condition::Ready);
    host.tick().await;
    assert!(lab.marker(&phone.alias).is_none());
    assert_eq!(
        state_of(&offered(&host).await, &phone.alias),
        PhoneState::Ready
    );
    let names: Vec<&str> = lab.events().iter().map(LabEvent::name).collect();
    assert!(names.contains(&"lab_phone_absent"));
    assert!(names.contains(&"lab_phone_returned"));
    assert!(names.contains(&"lab_phone_cleaned"));
}

#[tokio::test]
async fn a_hold_ends_when_its_phone_is_locked_for_a_minute_and_is_cleaned_on_return() {
    let lab = Lab::new(vec![iphone("PHONE-A", "HW-A")]);
    lab.apps("PHONE-A", &[KEPT]);
    let phone = lab.enroll("PHONE-A").await.unwrap();
    let host = lab.host();
    host.begin_hold(&phone.alias, LEASE).await.unwrap();
    lab.apps("PHONE-A", &[KEPT, "com.example.job"]);
    lab.set("PHONE-A", |seen| seen.condition = Condition::Locked);
    host.tick().await;
    lab.advance(30);
    host.tick().await;
    // Absent, but not yet for a minute.
    assert!(host.holds("PHONE-A", LEASE));
    lab.advance(31);
    host.tick().await;
    assert!(!host.holds("PHONE-A", LEASE));
    assert_eq!(lab.marker(&phone.alias).unwrap().phase, Phase::Cleaning);
    assert!(
        lab.uninstalled().is_empty(),
        "nothing is changed on a locked phone"
    );
    lab.set("PHONE-A", |seen| seen.condition = Condition::Ready);
    host.tick().await;
    assert_eq!(lab.uninstalled(), ["com.example.job"]);
    assert!(lab.marker(&phone.alias).is_none());
}

#[tokio::test]
async fn a_phone_is_offered_with_the_system_and_abis_it_says_now() {
    let lab = Lab::new(vec![android("SERIAL-A")]);
    lab.enroll("SERIAL-A").await.unwrap();
    let host = lab.host();
    // Before it was seen: the version from its enrollment, and no ABI.
    assert_eq!(host.snapshot()[0].os, "15");
    assert!(host.snapshot()[0].abis.is_empty());
    lab.set("SERIAL-A", |seen| seen.os = "16".into());
    host.check().await;
    let phone = &host.snapshot()[0];
    assert_eq!(phone.os, "16");
    assert_eq!(phone.abis, ["arm64-v8a"]);
    // A locked phone keeps what it last said.
    lab.set("SERIAL-A", |seen| {
        seen.condition = Condition::Locked;
        seen.os = String::new();
        seen.abis.clear();
    });
    host.check().await;
    assert_eq!(host.snapshot()[0].os, "16");
}

#[tokio::test]
async fn the_cleanup_removes_what_the_hold_added_and_reports_what_went_missing() {
    let lab = Lab::new(vec![android("SERIAL-A")]);
    lab.apps("SERIAL-A", &[KEPT, "com.example.kept2"]);
    let phone = lab.enroll("SERIAL-A").await.unwrap();
    let host = lab.host();
    host.begin_hold(&phone.alias, LEASE).await.unwrap();
    // An app under a kept ID is refused before it is installed, and is not uninstalled.
    assert_eq!(
        host.installing("SERIAL-A", LEASE, KEPT),
        Err(AppRefusal::Kept)
    );
    assert_eq!(
        host.uninstalling("SERIAL-A", LEASE, KEPT),
        Err(AppRefusal::Kept)
    );
    assert_eq!(
        host.installing("SERIAL-A", LEASE, "--all"),
        Err(AppRefusal::InvalidId)
    );
    assert_eq!(
        host.uninstalling("SERIAL-A", LEASE, "com.example.job"),
        Ok(())
    );
    assert_eq!(
        host.uninstalling("SERIAL-A", "client-2", "com.example.job"),
        Err(AppRefusal::Ended)
    );
    host.installing("SERIAL-A", LEASE, "com.example.job")
        .unwrap();
    assert!(
        host.installing("SERIAL-A", "client-2", "com.example.x")
            .is_err()
    );
    lab.apps("SERIAL-A", &[KEPT, "com.example.job", "com.example.side"]);
    release(&host, &phone.alias, LEASE).await;
    let mut removed = lab.uninstalled();
    removed.sort();
    assert_eq!(removed, ["com.example.job", "com.example.side"]);
    assert!(lab.marker(&phone.alias).is_none());
    let cleaned = lab
        .events()
        .into_iter()
        .find(|event| event.name() == "lab_phone_cleaned")
        .unwrap();
    assert_eq!(
        cleaned,
        LabEvent::Cleaned {
            alias: phone.alias.clone(),
            removed: 2,
            missing: 1,
        }
    );
    // Events name the alias and counts, never an app or the phone's ID.
    let text = format!("{:?}", lab.events());
    assert!(!text.contains("com.example") && !text.contains("SERIAL-A"));
}

#[tokio::test]
async fn the_record_of_an_install_survives_a_host_that_stops() {
    let lab = Lab::new(vec![android("SERIAL-A")]);
    let phone = lab.enroll("SERIAL-A").await.unwrap();
    let host = lab.host();
    host.begin_hold(&phone.alias, LEASE).await.unwrap();
    host.installing("SERIAL-A", LEASE, "com.example.job")
        .unwrap();
    // The host stops while the install runs; the phone is unplugged meanwhile.
    drop(host);
    let returning = lab.probe.state().attached[0].clone();
    lab.unplug("SERIAL-A");
    let host = lab.host();
    start(&host).await;
    assert_eq!(
        lab.marker(&phone.alias).unwrap().installed,
        ["com.example.job"]
    );
    lab.probe.state().attached.push(returning);
    lab.apps("SERIAL-A", &["com.example.job"]);
    host.tick().await;
    assert_eq!(lab.uninstalled(), ["com.example.job"]);
    assert!(lab.marker(&phone.alias).is_none());
}

#[tokio::test]
async fn a_host_that_stops_during_a_hold_cleans_the_phone_before_offering_it() {
    let lab = Lab::new(vec![iphone("PHONE-A", "HW-A")]);
    lab.apps("PHONE-A", &[KEPT]);
    let phone = lab.enroll("PHONE-A").await.unwrap();
    {
        let host = lab.host();
        host.begin_hold(&phone.alias, LEASE).await.unwrap();
        lab.apps("PHONE-A", &[KEPT, "com.example.job"]);
        // The host stops here: dropped without end_hold.
    }
    let host = lab.host();
    start(&host).await;
    assert_eq!(lab.uninstalled(), ["com.example.job"]);
    assert!(!host.holds("PHONE-A", LEASE));
    assert_eq!(
        state_of(&offered(&host).await, &phone.alias),
        PhoneState::Ready
    );
}

#[tokio::test]
async fn a_host_that_stops_during_the_cleanup_finishes_it_on_start() {
    let lab = Lab::new(vec![iphone("PHONE-A", "HW-A")]);
    lab.apps("PHONE-A", &[KEPT]);
    let phone = lab.enroll("PHONE-A").await.unwrap();
    let host = lab.host();
    host.begin_hold(&phone.alias, LEASE).await.unwrap();
    lab.apps("PHONE-A", &[KEPT, "com.example.one", "com.example.two"]);
    // The phone vanishes in the middle of the cleanup: the marker stays.
    lab.probe.state().broken = true;
    release(&host, &phone.alias, LEASE).await;
    assert_eq!(lab.marker(&phone.alias).unwrap().phase, Phase::Cleaning);
    drop(host);
    lab.probe.state().broken = false;
    let host = lab.host();
    // Before recover ran, a new host offers it as cleaning, never ready.
    assert_eq!(
        state_of(&offered(&host).await, &phone.alias),
        PhoneState::Cleaning
    );
    start(&host).await;
    assert!(lab.marker(&phone.alias).is_none());
    assert_eq!(lab.probe.state().apps["PHONE-A"], [KEPT]);
}

#[tokio::test]
async fn a_phone_unplugged_during_an_install_is_cleaned_when_it_returns() {
    let lab = Lab::new(vec![android("SERIAL-A")]);
    let phone = lab.enroll("SERIAL-A").await.unwrap();
    let host = lab.host();
    host.begin_hold(&phone.alias, LEASE).await.unwrap();
    host.installing("SERIAL-A", LEASE, "com.example.job")
        .unwrap();
    let returning = lab.probe.state().attached[0].clone();
    lab.unplug("SERIAL-A");
    host.tick().await;
    host.tick().await;
    lab.advance(61);
    host.tick().await;
    assert_eq!(lab.marker(&phone.alias).unwrap().phase, Phase::Cleaning);
    assert_eq!(
        state_of(&offered(&host).await, &phone.alias),
        PhoneState::Absent(AbsentReason::Unplugged)
    );
    lab.probe.state().attached.push(returning);
    lab.apps("SERIAL-A", &["com.example.job"]);
    host.tick().await;
    assert_eq!(lab.uninstalled(), ["com.example.job"]);
    assert_eq!(
        state_of(&offered(&host).await, &phone.alias),
        PhoneState::Ready
    );
}

#[tokio::test]
async fn failed_cleanups_retry_later_and_then_wait_for_the_operator() {
    let lab = Lab::new(vec![android("SERIAL-A")]);
    let phone = lab.enroll("SERIAL-A").await.unwrap();
    let host = lab.host();
    host.begin_hold(&phone.alias, LEASE).await.unwrap();
    lab.apps("SERIAL-A", &["com.example.stuck"]);
    lab.probe.state().failing.insert("com.example.stuck".into());
    release(&host, &phone.alias, LEASE).await;
    for attempt in 1..=MAX_ATTEMPTS {
        let marker = lab.marker(&phone.alias).unwrap();
        assert_eq!(marker.phase, Phase::Blocked);
        assert_eq!(marker.attempts, attempt);
        assert_eq!(
            state_of(&offered(&host).await, &phone.alias),
            PhoneState::Blocked
        );
        if attempt == MAX_ATTEMPTS {
            assert_eq!(marker.next_try, i64::MAX);
            break;
        }
        // Not before its time.
        host.tick().await;
        assert_eq!(lab.marker(&phone.alias).unwrap().attempts, attempt);
        lab.advance(retry_delay(attempt).as_secs() as i64);
        host.tick().await;
    }
    lab.advance(1_000_000);
    host.tick().await;
    assert_eq!(lab.marker(&phone.alias).unwrap().attempts, MAX_ATTEMPTS);
    assert!(host.begin_hold(&phone.alias, LEASE).await.is_err());
    // The operator looks at the phone and enrolls it again.
    lab.probe.state().failing.clear();
    lab.apps("SERIAL-A", &[]);
    lab.enroll("SERIAL-A").await.unwrap();
    assert!(lab.marker(&phone.alias).is_none());
    assert!(host.begin_hold(&phone.alias, LEASE).await.is_ok());
}

#[tokio::test]
async fn an_app_that_will_not_go_keeps_the_phone_blocked() {
    let lab = Lab::new(vec![android("SERIAL-A")]);
    let phone = lab.enroll("SERIAL-A").await.unwrap();
    let host = lab.host();
    host.begin_hold(&phone.alias, LEASE).await.unwrap();
    lab.apps("SERIAL-A", &["com.example.stubborn"]);
    lab.probe
        .state()
        .stubborn
        .insert("com.example.stubborn".into());
    release(&host, &phone.alias, LEASE).await;
    let marker = lab.marker(&phone.alias).unwrap();
    assert_eq!(marker.phase, Phase::Blocked);
    assert_eq!(marker.reason.as_deref(), Some("apps_remain"));
}

#[tokio::test]
async fn automatic_enrollment_is_off_by_default_and_leaves_phones_unenrolled_by_hand() {
    let mut network = android("NETWORK");
    network.connection = Connection::Network;
    let lab = Lab::new(vec![android("SERIAL-A"), android("SERIAL-B"), network]);
    lab.host().tick().await;
    assert!(lab.store.read().unwrap().phones.is_empty());
    lab.enroll("SERIAL-B").await.unwrap();
    enroll::unenroll(&lab.store, None, "SERIAL-B").unwrap();
    let host = lab.host_with(LabOptions { auto_enroll: true });
    host.tick().await;
    let file = lab.store.read().unwrap();
    let ids: Vec<&str> = file.phones.iter().map(|phone| phone.id.as_str()).collect();
    assert_eq!(ids, ["SERIAL-A"]);
    assert!(file.phones[0].automatic);
    assert!(
        lab.events()
            .iter()
            .any(|event| event.name() == "lab_phone_enrolled")
    );
}

#[test]
fn retries_wait_longer_each_time() {
    assert_eq!(retry_delay(1), Duration::from_secs(30));
    assert_eq!(retry_delay(2), Duration::from_secs(60));
    assert_eq!(retry_delay(5), Duration::from_secs(480));
    assert!(retry_delay(u32::MAX) >= retry_delay(5));
}

#[test]
fn enrollment_says_what_happens_and_wants_the_end_of_the_id() {
    assert!(enroll::promise(LabPlatform::Ios).contains("App Store"));
    for platform in [LabPlatform::Ios, LabPlatform::Android] {
        assert!(enroll::promise(platform).contains("unplugged, locked or away"));
    }
    assert!(enroll::confirms("00008140-0001ABCD", "abcd"));
    assert!(!enroll::confirms("00008140-0001ABCD", "0001"));
    assert!(!enroll::confirms("00008140-0001ABCD", ""));
}

/// The device sessions of a fake host: unsettled until the test says so.
#[derive(Default)]
struct Gate {
    settled: std::sync::atomic::AtomicBool,
    asked: Mutex<Vec<String>>,
}

#[async_trait]
impl SessionsGate for Gate {
    async fn settled(&self, device_id: &str) -> bool {
        self.asked.lock().unwrap().push(device_id.to_owned());
        self.settled.load(Ordering::SeqCst)
    }
}

#[tokio::test(start_paused = true)]
async fn a_cleanup_waits_until_the_device_sessions_let_the_phone_go() {
    let lab = Lab::new(vec![android("SERIAL-A")]);
    let phone = lab.enroll("SERIAL-A").await.unwrap();
    let gate = Arc::new(Gate::default());
    let host = Arc::new(lab.host().with_gate(gate.clone()));
    gate.settled.store(true, Ordering::SeqCst);
    start(&host).await;
    gate.settled.store(false, Ordering::SeqCst);
    host.begin_hold(&phone.alias, LEASE).await.unwrap();
    lab.apps("SERIAL-A", &["com.example.job"]);
    // The release only writes the marker and returns.
    assert!(host.end_hold(&phone.alias, LEASE));
    assert_eq!(lab.marker(&phone.alias).unwrap().phase, Phase::Cleaning);
    assert_eq!(
        state_of(&host.snapshot(), &phone.alias),
        PhoneState::Cleaning
    );
    let cleaning = tokio::spawn({
        let host = host.clone();
        let alias = phone.alias.clone();
        async move { host.clean_after_release(&alias).await }
    });
    // A late call still runs on the phone: neither the release nor the periodic check cleans.
    tokio::time::sleep(Duration::from_millis(600)).await;
    host.tick().await;
    assert!(lab.uninstalled().is_empty());
    assert!(lab.marker(&phone.alias).is_some());
    gate.settled.store(true, Ordering::SeqCst);
    cleaning.await.unwrap();
    assert_eq!(lab.uninstalled(), ["com.example.job"]);
    assert!(lab.marker(&phone.alias).is_none());
    assert!(gate.asked.lock().unwrap().iter().all(|id| id == "SERIAL-A"));
}

/// Device sessions that let every phone go at once, and an operation of the last hold that the
/// phone may still finish until the test or an enrollment after `since` says that it is over.
#[derive(Default)]
struct Operation {
    left: std::sync::atomic::AtomicBool,
    since: AtomicI64,
}

#[async_trait]
impl SessionsGate for Operation {
    async fn settled(&self, _: &str) -> bool {
        true
    }

    fn may_still_change(&self, phone: &Phone) -> bool {
        self.left.load(Ordering::SeqCst) && phone.checked_at <= self.since.load(Ordering::SeqCst)
    }
}

impl Operation {
    fn on(lab: &Lab) -> Arc<Self> {
        let since = lab.clock.load(Ordering::SeqCst).into();
        let left = true.into();
        Arc::new(Self { left, since })
    }

    fn over(&self) {
        self.left.store(false, Ordering::SeqCst);
    }
}

const LATE: &str = "com.example.late";

#[tokio::test(start_paused = true)]
async fn an_app_whose_install_ends_after_its_hold_is_removed_before_the_phone_is_offered() {
    let lab = Lab::new(vec![android("SERIAL-A")]);
    let phone = lab.enroll("SERIAL-A").await.unwrap();
    let operation = Operation::on(&lab);
    operation.over();
    let host = Arc::new(lab.host().with_gate(operation.clone()));
    start(&host).await;
    host.begin_hold(&phone.alias, LEASE).await.unwrap();
    host.installing("SERIAL-A", LEASE, LATE).unwrap();
    // The hold ends during the install.
    operation.left.store(true, Ordering::SeqCst);
    assert!(host.end_hold(&phone.alias, LEASE));
    let cleaning = tokio::spawn({
        let (host, alias) = (host.clone(), phone.alias.clone());
        async move { host.clean_after_release(&alias).await }
    });
    tokio::time::sleep(Duration::from_millis(600)).await;
    host.tick().await;
    let marker = lab.marker(&phone.alias).unwrap();
    assert_eq!(marker.phase, Phase::Cleaning);
    assert_eq!(marker.waiting_since, Some(1_000));
    assert_eq!(
        state_of(&host.snapshot(), &phone.alias),
        PhoneState::Cleaning
    );
    assert!(host.begin_hold(&phone.alias, "client-2").await.is_err());
    {
        // Enrolling now would keep the app that is still to come.
        let _running = lab.running_host();
        let refused = enroll::unenroll(&lab.store, None, "SERIAL-A").unwrap_err();
        assert_eq!(refused.code(), "busy");
        assert_eq!(lab.enroll("SERIAL-A").await.unwrap_err().code(), "busy");
    }
    // The phone finishes the install by itself.
    lab.apps("SERIAL-A", &[LATE]);
    operation.over();
    cleaning.await.unwrap();
    assert_eq!(lab.uninstalled(), [LATE]);
    assert!(lab.marker(&phone.alias).is_none());
    assert!(host.begin_hold(&phone.alias, "client-2").await.is_ok());
}

#[tokio::test]
async fn a_host_that_starts_again_waits_for_what_the_last_one_left_running() {
    let lab = Lab::new(vec![android("SERIAL-A")]);
    let phone = lab.enroll("SERIAL-A").await.unwrap();
    let stopped = lab.host();
    stopped.begin_hold(&phone.alias, LEASE).await.unwrap();
    stopped.installing("SERIAL-A", LEASE, LATE).unwrap();
    drop(stopped);
    let operation = Operation::on(&lab);
    let host = lab.host().with_gate(operation.clone());
    start(&host).await;
    host.tick().await;
    assert_eq!(
        state_of(&host.snapshot(), &phone.alias),
        PhoneState::Cleaning
    );
    assert!(host.begin_hold(&phone.alias, LEASE).await.is_err());
    lab.apps("SERIAL-A", &[LATE]);
    operation.over();
    host.tick().await;
    assert_eq!(lab.uninstalled(), [LATE]);
    assert_eq!(state_of(&host.snapshot(), &phone.alias), PhoneState::Ready);
}

#[tokio::test]
async fn a_phone_whose_operation_never_ends_is_closed_until_the_operator_enrolls_it_again() {
    let limit = OPERATION_LIMIT.as_secs() as i64;
    let lab = Lab::new(vec![android("SERIAL-A")]);
    let phone = lab.enroll("SERIAL-A").await.unwrap();
    let operation = Operation::on(&lab);
    let host = lab.host().with_gate(operation.clone());
    host.begin_hold(&phone.alias, LEASE).await.unwrap();
    assert!(host.end_hold(&phone.alias, LEASE));
    host.tick().await;
    lab.advance(limit - 1);
    // A restart does not begin the wait again.
    drop(host);
    let host = lab.host().with_gate(operation.clone());
    start(&host).await;
    let marker = lab.marker(&phone.alias).unwrap();
    assert_eq!(marker.phase, Phase::Cleaning);
    assert_eq!(marker.waiting_since, Some(1_000));
    lab.advance(1);
    host.tick().await;
    let marker = lab.marker(&phone.alias).unwrap();
    assert_eq!(marker.phase, Phase::Blocked);
    assert_eq!(marker.reason.as_deref(), Some(OPERATION_UNFINISHED));
    assert_eq!((marker.next_try, marker.waiting_since), (i64::MAX, None));
    assert_eq!(
        lab.events().last(),
        Some(&LabEvent::CleanupFailed {
            alias: phone.alias.clone(),
            reason: OPERATION_UNFINISHED,
            attempts: 0,
            stopped: true,
        })
    );
    // Neither time nor a restart opens it, nor an operation that ends after all.
    operation.over();
    lab.advance(1_000_000);
    start(&host).await;
    assert_eq!(
        state_of(&host.snapshot(), &phone.alias),
        PhoneState::Blocked
    );
    assert!(host.begin_hold(&phone.alias, LEASE).await.is_err());
    assert!(lab.uninstalled().is_empty());
    // The operator looks at the phone: nothing before that counts.
    operation.left.store(true, Ordering::SeqCst);
    lab.enroll("SERIAL-A").await.unwrap();
    host.tick().await;
    assert_eq!(state_of(&host.snapshot(), &phone.alias), PhoneState::Ready);
}

#[tokio::test]
async fn the_wait_for_an_operation_goes_on_without_the_phone_and_without_its_marker() {
    let lab = Lab::new(vec![android("SERIAL-A")]);
    let phone = lab.enroll("SERIAL-A").await.unwrap();
    let operation = Operation::on(&lab);
    let host = lab.host().with_gate(operation.clone());
    // Nobody holds the phone and it has no marker, as when it was enrolled again meanwhile.
    host.tick().await;
    let waiting = || lab.marker(&phone.alias).unwrap().waiting_since;
    assert_eq!(waiting(), Some(1_000));
    assert!(host.begin_hold(&phone.alias, LEASE).await.is_err());
    // The clock was set back.
    lab.advance(-500);
    host.tick().await;
    assert_eq!(waiting(), Some(500));
    // Without this an absent phone could not be unenrolled while the host runs.
    lab.unplug("SERIAL-A");
    host.tick().await;
    host.tick().await;
    lab.advance(OPERATION_LIMIT.as_secs() as i64);
    host.tick().await;
    assert_eq!(lab.marker(&phone.alias).unwrap().phase, Phase::Blocked);
    let _running = lab.running_host();
    assert!(enroll::unenroll(&lab.store, None, "SERIAL-A").is_ok());
}

#[tokio::test]
async fn a_hold_the_device_sessions_refuse_takes_its_marker_back() {
    let lab = Lab::new(vec![android("SERIAL-A")]);
    let phone = lab.enroll("SERIAL-A").await.unwrap();
    let host = lab.host();
    host.begin_hold(&phone.alias, LEASE).await.unwrap();
    // Another lease cannot take it back.
    host.abort_hold(&phone.alias, "client-2");
    assert!(lab.marker(&phone.alias).is_some());
    host.abort_hold(&phone.alias, LEASE);
    assert!(lab.marker(&phone.alias).is_none());
    assert_eq!(
        state_of(&offered(&host).await, &phone.alias),
        PhoneState::Ready
    );
    assert!(lab.uninstalled().is_empty());
    // The start in the log has its end.
    assert_eq!(
        lab.events().last(),
        Some(&LabEvent::HoldEnded {
            alias: phone.alias.clone(),
            reason: "refused",
        })
    );
}

#[tokio::test]
async fn holds_and_cleanups_ask_only_their_own_phone() {
    let lab = Lab::new(vec![android("SERIAL-A"), android("SERIAL-B")]);
    let phone = lab.enroll("SERIAL-A").await.unwrap();
    lab.enroll("SERIAL-B").await.unwrap();
    lab.probe.state().looks.clear();
    let host = lab.host();
    host.begin_hold(&phone.alias, LEASE).await.unwrap();
    lab.apps("SERIAL-A", &["com.example.one", "com.example.two"]);
    release(&host, &phone.alias, LEASE).await;
    assert_eq!(lab.uninstalled().len(), 2);
    let only_a = Some(vec!["SERIAL-A".to_owned()]);
    let looks = lab.probe.state().looks.clone();
    // One look to grant the hold, one to start the cleanup, one before each removal and
    // one on either side of the last inventory.
    assert_eq!(looks.len(), 6);
    assert!(looks.iter().all(|look| *look == only_a));
    // The periodic check asks about the enrolled phones only, unless --auto-enroll is on.
    lab.probe.state().looks.clear();
    host.tick().await;
    let both = vec!["SERIAL-A".to_owned(), "SERIAL-B".to_owned()];
    assert_eq!(lab.probe.state().looks, [Some(both)]);
    lab.probe.state().looks.clear();
    lab.host_with(LabOptions { auto_enroll: true }).tick().await;
    assert_eq!(lab.probe.state().looks, [None]);
}

#[tokio::test]
async fn a_host_with_no_enrolled_phone_asks_nothing() {
    let lab = Lab::new(vec![iphone("PHONE-A", "HW-A")]);
    let host = lab.host();
    start(&host).await;
    host.tick().await;
    assert!(lab.probe.state().looks.is_empty());
    assert!(lab.probe.state().asked.is_empty());
}

#[tokio::test]
async fn a_tool_that_does_not_answer_changes_nothing_once_and_makes_the_state_unknown_twice() {
    let lab = Lab::new(vec![iphone("PHONE-A", "HW-A"), android("SERIAL-B")]);
    let ios = lab.enroll("PHONE-A").await.unwrap();
    let android = lab.enroll("SERIAL-B").await.unwrap();
    let host = lab.host();
    assert_eq!(
        state_of(&offered(&host).await, &ios.alias),
        PhoneState::Ready
    );
    // adb stops answering; devicectl still works.
    lab.probe.state().broken_platform = Some(LabPlatform::Android);
    let once = offered(&host).await;
    assert_eq!(state_of(&once, &android.alias), PhoneState::Ready);
    assert_eq!(state_of(&once, &ios.alias), PhoneState::Ready);
    let twice = offered(&host).await;
    assert_eq!(
        state_of(&twice, &android.alias),
        PhoneState::Absent(AbsentReason::Unknown)
    );
    assert_eq!(state_of(&twice, &ios.alias), PhoneState::Ready);
    // Out of sight, so it waits for a cleanup; the other phone does not.
    let marker = lab.marker(&android.alias).unwrap();
    assert_eq!(marker.phase, Phase::Cleaning);
    assert_eq!(marker.reason.as_deref(), Some("state_unknown"));
    assert!(lab.marker(&ios.alias).is_none());
    // Someone used the phone meanwhile. Its tool is back: cleaned first, then ready.
    lab.apps("SERIAL-B", &["com.example.side"]);
    lab.probe.state().broken_platform = None;
    assert_eq!(
        state_of(&offered(&host).await, &android.alias),
        PhoneState::Cleaning
    );
    assert!(host.begin_hold(&android.alias, LEASE).await.is_err());
    host.tick().await;
    assert_eq!(lab.uninstalled(), ["com.example.side"]);
    assert_eq!(
        state_of(&host.snapshot(), &android.alias),
        PhoneState::Ready
    );
    // Both tools fail once: the states stay.
    lab.probe.state().broken = true;
    let once = offered(&host).await;
    assert!(once.iter().all(|phone| phone.state == PhoneState::Ready));
    let twice = offered(&host).await;
    assert!(
        twice
            .iter()
            .all(|phone| phone.state == PhoneState::Absent(AbsentReason::Unknown))
    );
}

#[tokio::test]
async fn phones_nobody_watched_for_minutes_are_cleaned_before_they_are_offered() {
    let lab = Lab::new(vec![android("SERIAL-A")]);
    let phone = lab.enroll("SERIAL-A").await.unwrap();
    let host = lab.host();
    host.tick().await;
    // A slow check is not a gap.
    lab.advance(60);
    host.tick().await;
    assert_eq!(state_of(&host.snapshot(), &phone.alias), PhoneState::Ready);
    assert!(
        !lab.events()
            .iter()
            .any(|event| event.name() == "lab_phone_cleaned")
    );
    // The Mac sleeps for ten minutes. A claim that comes before the first check is refused.
    lab.advance(600);
    lab.apps("SERIAL-A", &["com.example.side"]);
    assert!(host.begin_hold(&phone.alias, LEASE).await.is_err());
    assert_eq!(
        state_of(&offered(&host).await, &phone.alias),
        PhoneState::Cleaning
    );
    host.tick().await;
    assert_eq!(lab.uninstalled(), ["com.example.side"]);
    assert!(host.begin_hold(&phone.alias, LEASE).await.is_ok());
    release(&host, &phone.alias, LEASE).await;
    // No host runs for a while.
    drop(host);
    lab.apps("SERIAL-A", &["com.example.later"]);
    let host = lab.host();
    start(&host).await;
    assert_eq!(lab.uninstalled(), ["com.example.side", "com.example.later"]);
    assert!(host.begin_hold(&phone.alias, LEASE).await.is_ok());
}

#[tokio::test]
async fn a_held_phone_whose_tool_stops_answering_stays_held_for_its_minute() {
    let lab = Lab::new(vec![android("SERIAL-A")]);
    let phone = lab.enroll("SERIAL-A").await.unwrap();
    let host = lab.host();
    host.tick().await;
    host.begin_hold(&phone.alias, LEASE).await.unwrap();
    lab.probe.state().broken_platform = Some(LabPlatform::Android);
    host.tick().await;
    lab.advance(30);
    host.tick().await;
    assert!(host.holds("SERIAL-A", LEASE));
    assert_eq!(state_of(&host.snapshot(), &phone.alias), PhoneState::Held);
    lab.advance(31);
    host.tick().await;
    assert!(!host.holds("SERIAL-A", LEASE));
    assert_eq!(
        lab.marker(&phone.alias).unwrap().reason.as_deref(),
        Some("state_unknown")
    );
    // Nothing is cleaned while the tool cannot see the phone.
    assert!(lab.probe.state().uninstalled.is_empty());
}

#[tokio::test]
async fn an_absent_or_blocked_phone_can_be_unenrolled_with_a_warning() {
    let lab = Lab::new(vec![android("SERIAL-A"), android("SERIAL-B")]);
    let absent = lab.enroll("SERIAL-A").await.unwrap();
    let blocked = lab.enroll("SERIAL-B").await.unwrap();
    let _running = lab.running_host();
    let host = lab.host();
    lab.unplug("SERIAL-A");
    host.tick().await;
    host.tick().await;
    assert_eq!(lab.marker(&absent.alias).unwrap().phase, Phase::Cleaning);
    host.begin_hold(&blocked.alias, LEASE).await.unwrap();
    lab.apps("SERIAL-B", &["com.example.stuck"]);
    lab.probe.state().failing.insert("com.example.stuck".into());
    release(&host, &blocked.alias, LEASE).await;
    assert_eq!(lab.marker(&blocked.alias).unwrap().phase, Phase::Blocked);
    for id in ["SERIAL-A", "SERIAL-B"] {
        let gone = enroll::unenroll(&lab.store, None, id).unwrap();
        assert!(gone.unfinished, "{id}");
    }
    assert!(lab.store.read().unwrap().holds.is_empty());
}

#[tokio::test]
async fn a_cleanup_that_runs_now_cannot_lose_its_marker_but_one_left_by_a_stopped_host_can() {
    let lab = Lab::new(vec![android("SERIAL-A")]);
    let phone = lab.enroll("SERIAL-A").await.unwrap();
    lab.store
        .update(|file| {
            let mut marker = crate::lab::store::Hold::new(Phase::Cleaning, "", 1);
            marker.running = true;
            file.holds.insert(phone.alias.clone(), marker);
            Ok::<_, std::io::Error>(())
        })
        .unwrap();
    {
        let _running = lab.running_host();
        assert_eq!(
            enroll::unenroll(&lab.store, None, "SERIAL-A")
                .unwrap_err()
                .code(),
            "busy"
        );
    }
    // The host stopped: its cleanup is not running any more.
    let gone = enroll::unenroll(&lab.store, None, "SERIAL-A").unwrap();
    assert!(gone.unfinished);
}

#[tokio::test]
async fn a_host_that_starts_clears_running_cleanups_it_inherited() {
    let lab = Lab::new(vec![android("SERIAL-A")]);
    let phone = lab.enroll("SERIAL-A").await.unwrap();
    lab.unplug("SERIAL-A");
    lab.store
        .update(|file| {
            let mut marker = crate::lab::store::Hold::new(Phase::Cleaning, "", 1);
            marker.running = true;
            file.holds.insert(phone.alias.clone(), marker);
            Ok::<_, std::io::Error>(())
        })
        .unwrap();
    start(&lab.host()).await;
    let marker = lab.marker(&phone.alias).unwrap();
    assert!(!marker.running);
    assert_eq!(marker.phase, Phase::Cleaning);
}

#[tokio::test]
async fn enrolling_again_asks_about_apps_the_earlier_list_did_not_have() {
    let lab = Lab::new(vec![android("SERIAL-A")]);
    lab.apps("SERIAL-A", &[KEPT]);
    let first = lab.enroll("SERIAL-A").await.unwrap();
    // A failed cleanup left an app behind.
    lab.apps("SERIAL-A", &[KEPT, "com.example.left"]);
    match lab.enroll("SERIAL-A").await.unwrap_err() {
        Refusal::NewApps(apps) => assert_eq!(apps, ["com.example.left"]),
        other => panic!("{other:?}"),
    }
    assert_eq!(lab.store.read().unwrap().phones[0].apps, [KEPT]);
    // Remove them: the earlier list stays and the cleanup runs before the phone is offered.
    let again = lab.enroll_with("SERIAL-A", Some(false)).await.unwrap();
    assert_eq!(again.new_apps, ["com.example.left"]);
    assert_eq!(again.phone.apps, [KEPT]);
    assert_eq!(lab.marker(&first.alias).unwrap().phase, Phase::Cleaning);
    lab.host().tick().await;
    assert_eq!(lab.uninstalled(), ["com.example.left"]);
    // Keep them: they stay between holds from now on.
    lab.apps("SERIAL-A", &[KEPT, "com.example.wanted"]);
    let kept = lab.enroll_with("SERIAL-A", Some(true)).await.unwrap();
    assert_eq!(kept.phone.apps, [KEPT, "com.example.wanted"]);
    assert!(lab.marker(&first.alias).is_none());
}

#[tokio::test]
async fn a_phone_with_more_apps_than_a_lab_keeps_is_refused() {
    let lab = Lab::new(vec![android("SERIAL-A")]);
    let many: Vec<String> = (0..=crate::lab::store::MAX_APPS)
        .map(|n| format!("com.example.a{n}"))
        .collect();
    lab.probe.state().apps.insert("SERIAL-A".into(), many);
    assert_eq!(
        lab.enroll("SERIAL-A").await.unwrap_err().code(),
        "too_many_apps"
    );
    assert!(lab.store.read().unwrap().phones.is_empty());
}

#[tokio::test]
async fn tethers_own_test_runner_always_stays_on_the_phone() {
    const RUNNER: &str = "com.example.team.TetherDriverUITests.xctrunner";
    const OTHER: &str = "com.example.other.TetherDriverUITests.xctrunner";
    let lab = Lab::new(vec![iphone("PHONE-A", "HW-A")]);
    lab.apps("PHONE-A", &[KEPT]);
    std::fs::create_dir(lab.store.dir()).unwrap();
    std::fs::write(
        lab.store.dir().join("DeviceControl.json"),
        r#"{"devices":{},"teamID":"AB12","bundlePrefix":"com.example.team"}"#,
    )
    .unwrap();
    let phone = lab.enroll("PHONE-A").await.unwrap();
    let host = lab.host();
    host.begin_hold(&phone.alias, LEASE).await.unwrap();
    for app in [RUNNER, "COM.example.Kept"] {
        assert_eq!(
            host.installing("PHONE-A", LEASE, app),
            Err(AppRefusal::Kept)
        );
        assert_eq!(
            host.uninstalling("PHONE-A", LEASE, app),
            Err(AppRefusal::Kept)
        );
    }
    // `tether control on` installed it after enrollment.
    lab.apps("PHONE-A", &[KEPT, RUNNER, OTHER]);
    release(&host, &phone.alias, LEASE).await;
    // Only this state folder's own runner stays, not an app with such a name.
    assert_eq!(lab.uninstalled(), [OTHER]);
    assert!(lab.marker(&phone.alias).is_none());
    // Enrolling again does not ask about it either, but shows the other one.
    lab.enroll("PHONE-A").await.unwrap();
    lab.apps("PHONE-A", &[KEPT, RUNNER, OTHER]);
    match lab.enroll("PHONE-A").await.unwrap_err() {
        Refusal::NewApps(apps) => assert_eq!(apps, [OTHER]),
        other => panic!("{other:?}"),
    }
}

#[tokio::test]
async fn a_change_of_case_keeps_the_ios_app_and_runner_through_cleanup_and_reenrollment() {
    const VARIANT: &str = "COM.example.Kept";
    const EXTRA: &str = "com.example.extra";
    let lab = Lab::new(vec![iphone("PHONE-A", "HW-A")]);
    lab.apps("PHONE-A", &[KEPT]);
    let phone = lab.enroll("PHONE-A").await.unwrap();
    std::fs::write(
        lab.store.dir().join("DeviceControl.json"),
        r#"{"bundlePrefix":"com.example.team"}"#,
    )
    .unwrap();
    let runner = "COM.example.team.TetherDriverUITests.xctrunner";
    let host = lab.host();
    host.begin_hold(&phone.alias, LEASE).await.unwrap();
    for app in [VARIANT, runner] {
        assert_eq!(
            host.installing("PHONE-A", LEASE, app),
            Err(AppRefusal::Kept)
        );
        assert_eq!(
            host.uninstalling("PHONE-A", LEASE, app),
            Err(AppRefusal::Kept)
        );
    }
    lab.apps("PHONE-A", &[VARIANT, runner, EXTRA]);
    release(&host, &phone.alias, LEASE).await;
    assert_eq!(lab.uninstalled(), [EXTRA]);
    assert!(lab.events().contains(&LabEvent::Cleaned {
        alias: phone.alias,
        removed: 1,
        missing: 0,
    }));
    // Removing new apps on re-enrollment must not drop the earlier app or adopt the runner.
    lab.apps("PHONE-A", &[VARIANT, runner, EXTRA]);
    let again = lab.enroll_with("PHONE-A", Some(false)).await.unwrap();
    assert_eq!(again.new_apps, [EXTRA]);
    assert_eq!(again.phone.apps, [VARIANT]);
    lab.apps("PHONE-A", &[KEPT, runner, EXTRA]);
    host.tick().await;
    assert_eq!(lab.uninstalled(), [EXTRA, EXTRA]);
    assert!(lab.marker(&again.phone.alias).is_none());
}

#[tokio::test]
async fn android_packages_that_differ_only_in_case_are_distinct() {
    const OTHER: &str = "com.example.Kept";
    let lab = Lab::new(vec![android("SERIAL-A")]);
    lab.apps("SERIAL-A", &[KEPT]);
    let phone = lab.enroll("SERIAL-A").await.unwrap();
    let host = lab.host();
    host.begin_hold(&phone.alias, LEASE).await.unwrap();
    host.installing("SERIAL-A", LEASE, OTHER).unwrap();
    lab.apps("SERIAL-A", &[KEPT, OTHER]);
    release(&host, &phone.alias, LEASE).await;
    assert_eq!(lab.uninstalled(), [OTHER]);
    lab.apps("SERIAL-A", &[KEPT, OTHER]);
    let again = lab.enroll_with("SERIAL-A", Some(false)).await.unwrap();
    assert_eq!(again.new_apps, [OTHER]);
    assert_eq!(again.phone.apps, [KEPT]);
}

#[tokio::test]
async fn an_android_app_named_like_the_test_runner_is_an_app_like_any_other() {
    const NAMED: &str = "com.example.TetherDriverUITests.xctrunner";
    let lab = Lab::new(vec![android("SERIAL-A")]);
    let phone = lab.enroll("SERIAL-A").await.unwrap();
    let host = lab.host();
    host.begin_hold(&phone.alias, LEASE).await.unwrap();
    lab.apps("SERIAL-A", &[NAMED]);
    match lab.enroll("SERIAL-A").await.unwrap_err() {
        Refusal::NewApps(apps) => assert_eq!(apps, [NAMED]),
        other => panic!("{other:?}"),
    }
    release(&host, &phone.alias, LEASE).await;
    assert_eq!(lab.uninstalled(), [NAMED]);
    assert!(lab.marker(&phone.alias).is_none());
}

#[tokio::test]
async fn a_phone_whose_kept_app_was_replaced_is_blocked_until_the_operator_decides() {
    let lab = Lab::new(vec![android("SERIAL-A")]);
    lab.apps("SERIAL-A", &[KEPT, "com.example.gone"]);
    lab.marks("SERIAL-A", |marks| {
        marks.installed_at.insert(KEPT.into(), 1_700_000_000_001);
    });
    let phone = lab.enroll("SERIAL-A").await.unwrap();
    assert_eq!(phone.installed_at[KEPT], 1_700_000_000_001);
    let host = lab.host();
    // An ordinary hold, with a kept app missing at its end: nothing to block.
    host.begin_hold(&phone.alias, LEASE).await.unwrap();
    lab.apps("SERIAL-A", &[KEPT]);
    release(&host, &phone.alias, LEASE).await;
    assert!(lab.marker(&phone.alias).is_none());
    // The holder uninstalls the kept app and installs another one under its name.
    host.begin_hold(&phone.alias, LEASE).await.unwrap();
    lab.marks("SERIAL-A", |marks| {
        marks.installed_at.insert(KEPT.into(), 1_700_000_600_000);
    });
    release(&host, &phone.alias, LEASE).await;
    let marker = lab.marker(&phone.alias).unwrap();
    assert_eq!(marker.phase, Phase::Blocked);
    assert_eq!(marker.reason.as_deref(), Some("kept_app_replaced"));
    assert!(host.begin_hold(&phone.alias, LEASE).await.is_err());
    assert!(lab.uninstalled().is_empty());
    // Enrolling again shows it like a new app, and the operator says what happens to it.
    match lab.enroll("SERIAL-A").await.unwrap_err() {
        Refusal::NewApps(apps) => assert_eq!(apps, [KEPT]),
        other => panic!("{other:?}"),
    }
    let again = lab.enroll_with("SERIAL-A", Some(false)).await.unwrap();
    assert!(again.phone.apps.is_empty() && again.phone.installed_at.is_empty());
    host.tick().await;
    assert_eq!(lab.uninstalled(), [KEPT]);
    assert!(lab.marker(&phone.alias).is_none());
}

#[tokio::test]
async fn a_new_android_profile_stops_cleanup_before_the_next_removal() {
    let lab = Lab::new(vec![android("SERIAL-A")]);
    let phone = lab.enroll("SERIAL-A").await.unwrap();
    let host = Arc::new(lab.host());
    host.begin_hold(&phone.alias, LEASE).await.unwrap();
    let apps = ["com.example.one", "com.example.two"];
    lab.apps("SERIAL-A", &apps);
    let slow = lab.slow(apps[0]);
    let cleaning = tokio::spawn({
        let (host, alias) = (host.clone(), phone.alias.clone());
        async move { release(&host, &alias, LEASE).await }
    });
    lab.until_uninstalling(apps[0]).await;
    lab.marks("SERIAL-A", |marks| marks.other_users = true);
    slow.notify_one();
    cleaning.await.unwrap();
    assert_eq!(lab.uninstalled(), [apps[0]]);
    let marker = lab.marker(&phone.alias).unwrap();
    assert_eq!(marker.phase, Phase::Blocked);
    assert_eq!(marker.reason.as_deref(), Some("other_users"));

    lab.advance(30);
    host.tick().await;
    assert_eq!(lab.uninstalled(), [apps[0]]);
    lab.marks("SERIAL-A", |marks| marks.other_users = false);
    lab.advance(300);
    host.tick().await;
    assert!(lab.marker(&phone.alias).is_none());
    assert_eq!(lab.uninstalled(), apps);
}

#[tokio::test]
async fn a_phone_a_holder_opened_to_others_is_blocked_until_it_is_closed_again() {
    type Open = fn(&mut Marks, bool);
    let doors: [(&str, Open); 2] = [
        ("wireless_debugging_on", |marks, on| {
            marks.wireless_debugging = on
        }),
        ("other_users", |marks, on| marks.other_users = on),
    ];
    for (reason, open) in doors {
        let lab = Lab::new(vec![android("SERIAL-A")]);
        let phone = lab.enroll("SERIAL-A").await.unwrap();
        let host = lab.host();
        host.begin_hold(&phone.alias, LEASE).await.unwrap();
        lab.marks("SERIAL-A", |marks| open(marks, true));
        release(&host, &phone.alias, LEASE).await;
        let marker = lab.marker(&phone.alias).unwrap();
        assert_eq!(marker.phase, Phase::Blocked);
        assert_eq!(marker.reason.as_deref(), Some(reason));
        // The operator turns it off: the next cleanup passes.
        lab.marks("SERIAL-A", |marks| open(marks, false));
        lab.advance(30);
        host.tick().await;
        assert!(lab.marker(&phone.alias).is_none(), "{reason}");
    }
    // A phone enrolled with wireless debugging on keeps it, on or off.
    let lab = Lab::new(vec![android("SERIAL-A")]);
    lab.marks("SERIAL-A", |marks| marks.wireless_debugging = true);
    let phone = lab.enroll("SERIAL-A").await.unwrap();
    let host = lab.host();
    for on in [true, false] {
        host.begin_hold(&phone.alias, LEASE).await.unwrap();
        lab.marks("SERIAL-A", |marks| marks.wireless_debugging = on);
        release(&host, &phone.alias, LEASE).await;
        assert!(lab.marker(&phone.alias).is_none());
    }
}

#[tokio::test]
async fn a_phone_whose_apps_cannot_all_be_read_is_blocked() {
    let lab = Lab::new(vec![iphone("PHONE-A", "HW-A")]);
    let phone = lab.enroll("PHONE-A").await.unwrap();
    let host = lab.host();
    host.begin_hold(&phone.alias, LEASE).await.unwrap();
    lab.probe.state().unreadable.insert("PHONE-A".into());
    release(&host, &phone.alias, LEASE).await;
    let marker = lab.marker(&phone.alias).unwrap();
    assert_eq!(marker.phase, Phase::Blocked);
    assert_eq!(marker.reason.as_deref(), Some("apps_unreadable"));
}

#[tokio::test]
async fn automatic_enrollment_gives_way_to_what_the_operator_did_meanwhile() {
    for unenroll in [true, false] {
        let lab = Lab::new(vec![android("SERIAL-A")]);
        let store = LabStore::new(lab.store.dir());
        // While the host reads the phone's apps, the operator enrolls it by hand, and in the
        // first round changes their mind.
        lab.probe.state().during_apps = Some(Box::new(move || {
            store
                .update(|file| {
                    let mut phone = by_hand();
                    phone.network = true;
                    file.phones.push(phone);
                    Ok::<_, std::io::Error>(())
                })
                .unwrap();
            if unenroll {
                enroll::unenroll(&store, None, "SERIAL-A").unwrap();
            }
        }));
        lab.host_with(LabOptions { auto_enroll: true }).tick().await;
        let file = lab.store.read().unwrap();
        if unenroll {
            assert!(file.phones.is_empty());
            assert_eq!(file.unenrolled, ["SERIAL-A"]);
        } else {
            let mut phone = by_hand();
            phone.network = true;
            assert_eq!(file.phones, [phone]);
        }
    }
}

fn by_hand() -> Phone {
    Phone {
        id: "SERIAL-A".into(),
        alias: "lab-android-00000001".into(),
        platform: LabPlatform::Android,
        hardware: "SERIAL-A".into(),
        address: None,
        model: "Example Test Phone".into(),
        os: "15".into(),
        form: Form::Phone,
        tags: vec![],
        network: false,
        apps: vec![],
        installed_at: Default::default(),
        wireless_debugging: false,
        automatic: false,
        enrolled_at: 1,
        checked_at: 1,
    }
}

#[tokio::test]
async fn another_phone_under_a_known_id_takes_the_old_marker_with_it() {
    let lab = Lab::new(vec![android("SERIAL-A")]);
    let old = lab.enroll("SERIAL-A").await.unwrap();
    lab.unplug("SERIAL-A");
    let host = lab.host();
    host.tick().await;
    host.tick().await;
    assert!(lab.marker(&old.alias).is_some());
    let mut other = android("SERIAL-A");
    other.hardware = Some("HW-OTHER".into());
    lab.probe.state().attached.push(other);
    let new = lab.enroll_with("SERIAL-A", None).await.unwrap();
    assert_ne!(new.phone.alias, old.alias);
    assert!(new.replaced_unfinished);
    let file = lab.store.read().unwrap();
    assert!(file.holds.is_empty());
    assert_eq!(file.phones.len(), 1);
}

#[tokio::test]
async fn a_held_phone_keeps_its_tags_until_the_hold_ends() {
    let lab = Lab::new(vec![android("SERIAL-A")]);
    let phone = lab.enroll("SERIAL-A").await.unwrap();
    enroll::tag(&lab.store, "SERIAL-A", vec!["ci".into()]).unwrap();
    let host = lab.host();
    host.tick().await;
    host.begin_hold(&phone.alias, LEASE).await.unwrap();
    let (_, held) = enroll::tag(&lab.store, "SERIAL-A", vec!["nightly".into()]).unwrap();
    assert!(held);
    let row = host.snapshot().into_iter().next().unwrap();
    assert_eq!(row.tags, ["ci"]);
    release(&host, &phone.alias, LEASE).await;
    let row = host.snapshot().into_iter().next().unwrap();
    assert_eq!(row.tags, ["nightly"]);
    let (_, held) = enroll::tag(&lab.store, "SERIAL-A", vec![]).unwrap();
    assert!(!held);
}

#[tokio::test]
async fn a_hold_whose_end_cannot_be_written_is_over_at_once_and_cleaned_later() {
    let lab = Lab::new(vec![android("SERIAL-A")]);
    let phone = lab.enroll("SERIAL-A").await.unwrap();
    let host = lab.host();
    host.tick().await;
    host.begin_hold(&phone.alias, LEASE).await.unwrap();
    lab.apps("SERIAL-A", &["com.example.job"]);
    lab.writable(false);
    // Another lease cannot end it, written or not.
    assert!(!host.end_hold(&phone.alias, "client-2"));
    assert!(host.holds("SERIAL-A", LEASE));
    assert!(host.end_hold(&phone.alias, LEASE));
    assert!(!host.end_hold(&phone.alias, LEASE));
    assert_eq!(lab.marker(&phone.alias).unwrap().phase, Phase::Held);
    assert!(!host.holds("SERIAL-A", LEASE));
    assert!(host.installing("SERIAL-A", LEASE, "com.example.x").is_err());
    assert_eq!(
        state_of(&host.snapshot(), &phone.alias),
        PhoneState::Cleaning
    );
    host.tick().await;
    assert!(host.begin_hold(&phone.alias, LEASE).await.is_err());
    assert!(lab.uninstalled().is_empty());
    lab.writable(true);
    host.tick().await;
    assert_eq!(lab.uninstalled(), ["com.example.job"]);
    assert!(lab.marker(&phone.alias).is_none());
    assert!(host.begin_hold(&phone.alias, LEASE).await.is_ok());
    let ended = |event: &&LabEvent| event.name() == "lab_hold_ended";
    assert_eq!(lab.events().iter().filter(ended).count(), 1);
}

#[tokio::test]
async fn a_refused_hold_whose_marker_stays_is_taken_back_later() {
    let lab = Lab::new(vec![android("SERIAL-A")]);
    let phone = lab.enroll("SERIAL-A").await.unwrap();
    let host = lab.host();
    host.begin_hold(&phone.alias, LEASE).await.unwrap();
    lab.writable(false);
    host.abort_hold(&phone.alias, LEASE);
    assert!(!host.holds("SERIAL-A", LEASE));
    lab.writable(true);
    // The next claim writes it first; no check has to run in between.
    assert!(host.begin_hold(&phone.alias, "client-2").await.is_ok());
    assert!(host.holds("SERIAL-A", "client-2"));
}

#[tokio::test]
async fn an_absence_that_cannot_be_written_still_means_a_cleanup() {
    let lab = Lab::new(vec![android("SERIAL-A")]);
    let phone = lab.enroll("SERIAL-A").await.unwrap();
    let host = lab.host();
    host.tick().await;
    let returning = lab.probe.state().attached[0].clone();
    lab.unplug("SERIAL-A");
    lab.writable(false);
    host.tick().await;
    host.tick().await;
    assert!(lab.marker(&phone.alias).is_none());
    // Someone used it meanwhile, and it is back before the folder takes writes again.
    lab.probe.state().attached.push(returning);
    lab.apps("SERIAL-A", &["com.example.side"]);
    host.tick().await;
    assert_eq!(
        state_of(&host.snapshot(), &phone.alias),
        PhoneState::Cleaning
    );
    assert!(host.begin_hold(&phone.alias, LEASE).await.is_err());
    lab.writable(true);
    host.tick().await;
    assert_eq!(lab.uninstalled(), ["com.example.side"]);
    assert_eq!(state_of(&host.snapshot(), &phone.alias), PhoneState::Ready);
}

#[tokio::test]
async fn a_host_that_cannot_write_when_it_starts_ends_the_inherited_holds_later() {
    let lab = Lab::new(vec![android("SERIAL-A")]);
    let phone = lab.enroll("SERIAL-A").await.unwrap();
    lab.host().begin_hold(&phone.alias, LEASE).await.unwrap();
    lab.apps("SERIAL-A", &["com.example.job"]);
    lab.writable(false);
    let host = lab.host();
    start(&host).await;
    assert_eq!(lab.marker(&phone.alias).unwrap().phase, Phase::Held);
    lab.writable(true);
    host.tick().await;
    assert_eq!(lab.uninstalled(), ["com.example.job"]);
    assert!(lab.marker(&phone.alias).is_none());
    // A hold this host granted is not one it inherited.
    host.begin_hold(&phone.alias, LEASE).await.unwrap();
    host.recover();
    assert!(host.holds("SERIAL-A", LEASE));
}

#[tokio::test]
async fn a_hold_ends_at_the_first_sight_of_another_phone_under_its_id() {
    let mut seen = android("192.0.2.4:5555");
    seen.connection = Connection::Network;
    seen.hardware = Some("HW-A".into());
    let lab = Lab::new(vec![seen]);
    let request = Request {
        id: "192.0.2.4:5555",
        tags: None,
        allow_network: true,
        automatic: false,
        keep_new_apps: None,
    };
    let checked = enroll::check(&lab.store, None, &*lab.probe, &request)
        .await
        .unwrap();
    let phone = enroll::enroll(&lab.store, None, &*lab.probe, &request, &checked, 1)
        .await
        .unwrap()
        .phone;
    let host = lab.host();
    host.begin_hold(&phone.alias, LEASE).await.unwrap();
    lab.apps("192.0.2.4:5555", &["com.example.theirs"]);
    lab.set("192.0.2.4:5555", |seen| {
        seen.hardware = Some("HW-OTHER".into());
    });
    host.tick().await;
    assert!(!host.holds("192.0.2.4:5555", LEASE));
    assert_eq!(
        state_of(&host.snapshot(), &phone.alias),
        PhoneState::Absent(AbsentReason::DifferentPhone)
    );
    host.tick().await;
    assert!(
        lab.uninstalled().is_empty(),
        "the other phone is left alone"
    );
}

#[tokio::test]
async fn a_phone_that_does_not_name_its_hardware_is_not_called_another_phone() {
    let lab = Lab::new(vec![android("SERIAL-A")]);
    let phone = lab.enroll("SERIAL-A").await.unwrap();
    for (condition, reason) in [
        (Condition::DebuggingNotAllowed, AbsentReason::Untrusted),
        (Condition::Unknown, AbsentReason::Unknown),
        (Condition::Ready, AbsentReason::Unknown),
    ] {
        lab.set("SERIAL-A", |seen| {
            seen.hardware = None;
            seen.condition = condition;
        });
        let host = lab.host();
        offered(&host).await;
        assert_eq!(
            state_of(&offered(&host).await, &phone.alias),
            PhoneState::Absent(reason)
        );
    }
}

#[tokio::test]
async fn a_slow_cleanup_holds_up_neither_the_checks_nor_another_phone() {
    let lab = Lab::new(vec![android("SERIAL-A"), android("SERIAL-B")]);
    let a = lab.enroll("SERIAL-A").await.unwrap();
    let b = lab.enroll("SERIAL-B").await.unwrap();
    let host = Arc::new(lab.host());
    for phone in [&a, &b] {
        host.begin_hold(&phone.alias, LEASE).await.unwrap();
    }
    lab.apps("SERIAL-A", &["com.example.slow"]);
    lab.apps("SERIAL-B", &["com.example.quick"]);
    let slow = lab.slow("com.example.slow");
    assert!(host.end_hold(&a.alias, LEASE) && host.end_hold(&b.alias, LEASE));
    let cleaning = tokio::spawn({
        let (host, alias) = (host.clone(), a.alias.clone());
        async move { host.clean_due(&alias).await }
    });
    lab.until_uninstalling("com.example.slow").await;
    // The periodic work goes on, and does not wait for the cleanup that runs.
    tokio::time::timeout(Duration::from_secs(5), host.tick())
        .await
        .unwrap();
    assert!(lab.marker(&b.alias).is_none());
    // Nor does a host that takes over (the hub link started again) clean beside it, or let the
    // phone be unenrolled under it.
    let next = lab.host();
    tokio::time::timeout(Duration::from_secs(5), start(&next))
        .await
        .unwrap();
    assert!(lab.marker(&a.alias).unwrap().running);
    assert_eq!(lab.uninstalled().len(), 2);
    slow.notify_one();
    cleaning.await.unwrap();
    assert!(lab.marker(&a.alias).is_none());
}

#[tokio::test]
async fn a_phone_swapped_at_the_end_of_its_cleanup_proves_nothing() {
    let lab = Lab::new(vec![android("SERIAL-A")]);
    let phone = lab.enroll("SERIAL-A").await.unwrap();
    let host = Arc::new(lab.host());
    host.begin_hold(&phone.alias, LEASE).await.unwrap();
    lab.apps("SERIAL-A", &["com.example.job"]);
    let slow = lab.slow("com.example.job");
    let cleaning = tokio::spawn({
        let (host, alias) = (host.clone(), phone.alias.clone());
        async move { release(&host, &alias, LEASE).await }
    });
    lab.until_uninstalling("com.example.job").await;
    lab.set("SERIAL-A", |seen| seen.hardware = Some("HW-OTHER".into()));
    slow.notify_one();
    cleaning.await.unwrap();
    assert_eq!(lab.marker(&phone.alias).unwrap().phase, Phase::Cleaning);
}

#[tokio::test]
async fn a_swap_during_the_final_inventory_keeps_the_cleanup_marker() {
    for original in [android("SERIAL-A"), iphone("PHONE-A", "HW-A")] {
        let lab = Lab::new(vec![original.clone()]);
        let phone = lab.enroll(&original.id).await.unwrap();
        let host = lab.host();
        host.begin_hold(&phone.alias, LEASE).await.unwrap();
        // The first listing arms a swap during the second one. The replacement also
        // reports an empty app list, but that proves nothing about the held phone.
        let probe = lab.probe.clone();
        lab.probe.state().during_apps = Some(Box::new(move || {
            let next = probe.clone();
            probe.state().during_apps = Some(Box::new(move || {
                next.state().attached[0].hardware = Some("HW-OTHER".into());
            }));
        }));
        release(&host, &phone.alias, LEASE).await;
        let marker = lab.marker(&phone.alias).expect("cleanup is still required");
        assert_eq!(marker.phase, Phase::Cleaning);
        assert_eq!(marker.attempts, 0);
        assert!(!marker.running);
        assert!(
            !lab.events()
                .iter()
                .any(|event| matches!(event, LabEvent::Cleaned { .. }))
        );

        // Once the same phone returns, a fresh inventory can finish the cleanup.
        lab.set(&phone.id, |seen| *seen = original);
        host.clean_after_release(&phone.alias).await;
        assert!(lab.marker(&phone.alias).is_none());
        assert!(lab.events().contains(&LabEvent::Cleaned {
            alias: phone.alias,
            removed: 0,
            missing: 0,
        }));
        assert!(lab.uninstalled().is_empty());
    }
}

#[tokio::test]
async fn a_cleanup_stops_when_the_phone_leaves_the_lab() {
    let lab = Lab::new(vec![android("SERIAL-A")]);
    let phone = lab.enroll("SERIAL-A").await.unwrap();
    let host = Arc::new(lab.host());
    host.begin_hold(&phone.alias, LEASE).await.unwrap();
    lab.apps("SERIAL-A", &["com.example.one", "com.example.two"]);
    let slow = lab.slow("com.example.one");
    let cleaning = tokio::spawn({
        let (host, alias) = (host.clone(), phone.alias.clone());
        async move { release(&host, &alias, LEASE).await }
    });
    lab.until_uninstalling("com.example.one").await;
    // No host lock is held here, so the operator's command goes through.
    enroll::unenroll(&lab.store, None, "SERIAL-A").unwrap();
    slow.notify_one();
    cleaning.await.unwrap();
    assert_eq!(lab.uninstalled(), ["com.example.one"]);
}

#[tokio::test]
async fn a_platform_with_no_enrolled_phone_is_not_asked_and_not_missed() {
    let lab = Lab::new(vec![iphone("PHONE-A", "HW-A")]);
    let phone = lab.enroll("PHONE-A").await.unwrap();
    let only = [(phone.platform, phone.id.clone())];
    let scope = Scope::Only(&only);
    assert!(scope.asks(LabPlatform::Ios) && !scope.asks(LabPlatform::Android));
    assert!(Scope::All.asks(LabPlatform::Android) && Scope::Id("X").asks(LabPlatform::Android));
    let host = lab.host();
    for _ in 0..3 {
        host.tick().await;
    }
    // An Android phone enrolled now is of unknown state until its tool was asked once.
    lab.probe.state().attached.push(android("SERIAL-B"));
    let late = lab.enroll("SERIAL-B").await.unwrap();
    assert_eq!(
        state_of(&host.snapshot(), &late.alias),
        PhoneState::Absent(AbsentReason::Unknown)
    );
    host.tick().await;
    assert_eq!(state_of(&host.snapshot(), &late.alias), PhoneState::Ready);
}
