//! Lab phones in this Mac's inventory for its hub (`tether serve --lab-devices`).
//!
//! The rows come from the enrollment file ([`LabHost`]), under each phone's alias: a phone
//! nobody enrolled is never listed, and a real device the Swift host reports reaches the hub
//! only inside an enrolled phone's row. The Swift host lists the enrolled phones only
//! ([`ffi_lab_enrolled`]) and holds each one in its device sessions as it holds a simulator, so a
//! row's session comes from there. A periodic task checks the phones, ends holds on phones gone
//! for a minute and cleans phones after each hold, once the device sessions let them go and no
//! operation of a hold may still change them; it runs the cleanup left by a host that stopped
//! before it lists anything as ready.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use async_trait::async_trait;
use tether_core::identity::AppIdentity;
use tether_core::lab::hold::{LabOptions, PhoneState};
use tether_core::lab::store::{Claims, HostLock, Phone, host_lock};
use tether_core::lab::{
    LabHost, LabPlatform, LabStore, Offered, PhoneProbe, SessionsGate, fixture, probe,
};
use tether_hub_link::DeviceSummary;
use tether_hub_link::device_traits::{DeviceTraits, ModelSource, RETENTION_KEPT, model_key};
use tether_hub_link::lab::LabSummary;
use tether_hub_link::lease::markers;
use tokio_util::sync::CancellationToken;

use super::{FfiHubLinkError, FfiHubLinkHost};

/// How often the phones are checked. Two checks in a row confirm an absence.
pub(super) const CHECK_INTERVAL: Duration = Duration::from_secs(10);

pub(super) struct Lab {
    pub(super) host: Arc<LabHost>,
    stop: CancellationToken,
    /// This process offers the folder's phones; no other host may while it runs.
    _lock: Option<Arc<HostLock>>,
}

impl Drop for Lab {
    fn drop(&mut self) {
        self.stop.cancel();
    }
}

/// What is asked before each cleanup: the Swift host's device sessions, and the markers of the
/// operations that holds left in the lease folder.
pub(super) struct SwiftSessions {
    pub(super) sessions: Arc<dyn FfiHubLinkHost>,
    pub(super) lease_folder: Option<PathBuf>,
}

#[async_trait]
impl SessionsGate for SwiftSessions {
    async fn settled(&self, device_id: &str) -> bool {
        self.sessions.device_settled(device_id.to_owned()).await
    }

    fn may_still_change(&self, phone: &Phone) -> bool {
        // The hub's holds name a phone by its alias, and so do their markers.
        self.lease_folder
            .as_deref()
            .is_some_and(|folder| markers::may_still_run(folder, &phone.alias, phone.checked_at))
    }
}

impl Lab {
    /// The lab of the state folder `state_dir`, with its periodic task on the current runtime.
    /// Refused while another process offers the same folder's phones.
    pub(super) fn start(
        state_dir: &str,
        auto_enroll: bool,
        sessions: Arc<dyn FfiHubLinkHost>,
        lease_folder: Option<PathBuf>,
        reports: Arc<super::reports::Reports>,
    ) -> Result<Arc<Self>, String> {
        let lock = host_lock(std::path::Path::new(state_dir)).map_err(|error| error.to_string())?;
        let probe: Arc<dyn PhoneProbe> = match fixture::from_environment() {
            Some(probe) => Arc::new(probe),
            None => Arc::new(probe::SystemProbe::new()),
        };
        let store = LabStore::new(state_dir);
        if !auto_enroll && store.read().is_ok_and(|file| file.phones.is_empty()) {
            eprintln!(
                "tether: lab: No phones are enrolled. Enroll one with tether lab enroll <id>; none is offered until then."
            );
        }
        let identity =
            AppIdentity::for_helper(&std::env::current_exe().unwrap_or_default(), |key| {
                std::env::var(key).ok()
            });
        let host = LabHost::new(store, probe, LabOptions { auto_enroll })
            .with_claims(Claims::default_location(&identity))
            .with_gate(Arc::new(SwiftSessions {
                sessions,
                lease_folder,
            }))
            .with_events(move |event| {
                // Typed names, aliases and counts only (LabEvent never carries an ID or app).
                eprintln!("tether: lab: {} {event:?}", event.name());
                reports.lab(event);
            });
        let mut lab = Self::run(Arc::new(host), CHECK_INTERVAL);
        if let Some(lab) = Arc::get_mut(&mut lab) {
            lab._lock = Some(lock);
        }
        Ok(lab)
    }

    pub(super) fn run(host: Arc<LabHost>, interval: Duration) -> Arc<Self> {
        let stop = CancellationToken::new();
        let task_host = host.clone();
        let task_stop = stop.clone();
        tokio::spawn(async move {
            // Holds a stopped host left become cleanups before anything is offered.
            task_host.recover();
            loop {
                // Each cleanup on its own: a slow one must not hold up the checks of the
                // other phones.
                for alias in task_host.check().await {
                    let host = task_host.clone();
                    tokio::spawn(async move { host.clean_due(&alias).await });
                }
                tokio::select! {
                    () = task_stop.cancelled() => return,
                    () = tokio::time::sleep(interval) => {}
                }
            }
        });
        Arc::new(Self {
            host,
            stop,
            _lock: None,
        })
    }

    /// The lab rows, as the last check left them, each with the session the Swift host reports
    /// for the same phone (`swift`, by the ID the tools use).
    pub(super) fn rows(&self, swift: &[DeviceSummary]) -> Vec<DeviceSummary> {
        let ids: HashMap<String, String> = self
            .host
            .store()
            .read()
            .map(|file| {
                file.phones
                    .into_iter()
                    .map(|phone| (phone.alias, phone.id))
                    .collect()
            })
            .unwrap_or_default();
        self.host
            .snapshot()
            .iter()
            .map(|phone| {
                let listed = ids.get(&phone.alias).and_then(|id| {
                    swift
                        .iter()
                        .find(|row| row.kind == "physical" && &row.id == id)
                });
                row(phone, listed)
            })
            .collect()
    }
}

/// The phones the Swift host may list: the hardware UDIDs of enrolled iPhones and iPads, and
/// the `adb` serials of enrolled Android phones. Read at every listing, so `tether lab enroll`
/// and `unenroll` apply without a restart.
#[derive(Debug, Clone, Default, PartialEq, Eq, uniffi::Record)]
pub struct FfiLabEnrolled {
    pub ios_udids: Vec<String>,
    pub android_serials: Vec<String>,
    /// The IDs Tether's tools and device sessions know each enrolled phone by.
    pub device_ids: Vec<String>,
}

/// The enrolled phones of `state_dir` ([`FfiLabEnrolled`]); none when the file cannot be read.
#[uniffi::export]
pub fn ffi_lab_enrolled(state_dir: String) -> FfiLabEnrolled {
    let mut enrolled = FfiLabEnrolled::default();
    if let Ok(file) = LabStore::new(state_dir).read() {
        for phone in file.phones {
            enrolled.device_ids.push(phone.id.clone());
            match phone.platform {
                LabPlatform::Ios => enrolled.ios_udids.push(phone.hardware),
                LabPlatform::Android => enrolled.android_serials.push(phone.id),
            }
        }
    }
    enrolled
}

/// The lab lock of a state folder, held by `tether serve --lab-devices` from before it serves
/// anything until it stops. The hub link shares it.
#[derive(uniffi::Object)]
pub struct FfiLabLock(#[allow(dead_code)] Arc<HostLock>);

/// Takes the lab of `state_dir` for this process, or says which process has it.
#[uniffi::export]
pub fn ffi_lab_lock(state_dir: String) -> Result<Arc<FfiLabLock>, FfiHubLinkError> {
    host_lock(std::path::Path::new(&state_dir))
        .map(|lock| Arc::new(FfiLabLock(lock)))
        .map_err(|error| FfiHubLinkError::Refused {
            message: error.to_string(),
        })
}

/// Whatever the Swift host listed, with the real devices taken out: with lab phones on, a real
/// device reaches the hub only as an enrolled phone's lab row.
pub(super) fn without_real_devices(rows: Vec<DeviceSummary>) -> Vec<DeviceSummary> {
    rows.into_iter()
        .filter(|row| row.kind != "physical" && row.lab.is_none())
        .collect()
}

/// One phone as the hub sees it: alias, model, system, form, tags and state, with the session
/// the Swift host reports for it (`listed`). Never its serial, UDID, name or address, and no
/// capabilities: the lab refuses some of what a real device can do. A phone the Swift host does
/// not list is not usable.
pub(super) fn row(phone: &Offered, listed: Option<&DeviceSummary>) -> DeviceSummary {
    let usable = matches!(phone.state, PhoneState::Ready | PhoneState::Held)
        && listed.is_some_and(|listed| listed.state == "booted");
    DeviceSummary {
        id: phone.alias.clone(),
        name: phone.alias.clone(),
        kind: "physical".into(),
        platform: phone.platform.summary_name(phone.form).into(),
        os_version: Some(phone.os.clone()),
        service_tier: None,
        worker_image: None,
        capabilities: Default::default(),
        state: if usable { "booted" } else { "unavailable" }.into(),
        session: listed.and_then(|listed| listed.session.clone()),
        start: None,
        model: Some(phone.model.clone()),
        unavailable_reason: (!usable).then(|| {
            if matches!(phone.state, PhoneState::Ready | PhoneState::Held) {
                "Tether's tools do not see the phone yet.".into()
            } else {
                sentence(phone.state).into()
            }
        }),
        lab: Some(LabSummary {
            tags: phone.tags.clone(),
            state: phone.state.as_str().into(),
            reason: phone.state.reason().map(str::to_owned),
            form: Some(phone.form.as_str().into()),
        }),
        tags: listed.map(|listed| listed.tags.clone()).unwrap_or_default(),
        traits: DeviceTraits {
            abi: phone.abis.clone(),
            form: Some(phone.form.as_str().into()),
            model_key: model_key(match phone.platform {
                LabPlatform::Ios => ModelSource::AppleName(&phone.model),
                LabPlatform::Android => ModelSource::AndroidLabel(&phone.model),
            }),
            retention: Some(RETENTION_KEPT.into()),
            ..Default::default()
        },
    }
}

fn sentence(state: PhoneState) -> &'static str {
    use tether_core::lab::hold::AbsentReason;
    match state {
        PhoneState::Ready | PhoneState::Held => "",
        PhoneState::Cleaning => "Tether is cleaning the phone after a hold.",
        PhoneState::Blocked => {
            "The cleanup after a hold failed or could not start. Tether tries again a few times. After that the operator must check the phone."
        }
        PhoneState::Absent(AbsentReason::Unplugged) => "The phone is not connected to the Mac.",
        PhoneState::Absent(AbsentReason::Locked) => "The phone is locked.",
        PhoneState::Absent(AbsentReason::Untrusted) => "The phone does not trust the Mac.",
        PhoneState::Absent(AbsentReason::DifferentPhone) => {
            "Another phone answers under this phone's ID."
        }
        PhoneState::Absent(AbsentReason::UnsupportedOs) => {
            "Check the phone's system version. Lab phones need iOS or iPadOS 17 or later, or Android 10 or later."
        }
        PhoneState::Absent(AbsentReason::DeveloperModeOff) => "Developer Mode is off.",
        PhoneState::Absent(AbsentReason::Unknown) => {
            "Tether cannot tell whether the phone is ready."
        }
    }
}

#[cfg(test)]
mod tests {
    use tether_core::lab::hold::fake::{FakeProbe, android, iphone};
    use tether_core::lab::{Condition, enroll};

    use super::*;

    async fn enrolled(store: &LabStore, probe: &FakeProbe, id: &str) {
        let request = enroll::Request {
            id,
            tags: Some(vec!["ci".into()]),
            allow_network: false,
            automatic: false,
            keep_new_apps: None,
        };
        let checked = enroll::check(store, None, probe, &request).await.unwrap();
        enroll::enroll(store, None, probe, &request, &checked, 1)
            .await
            .unwrap();
    }

    fn swift_row(id: &str, kind: &str) -> DeviceSummary {
        DeviceSummary {
            id: id.into(),
            name: "Test iPhone".into(),
            kind: kind.into(),
            platform: "iOS".into(),
            os_version: None,
            service_tier: None,
            worker_image: None,
            capabilities: vec!["touch".to_owned()].into(),
            state: "booted".into(),
            session: None,
            start: None,
            model: None,
            unavailable_reason: None,
            lab: None,
            tags: Vec::new(),
            traits: Default::default(),
        }
    }

    #[test]
    fn only_a_supported_lab_system_can_cross_the_link_as_ready() {
        use tether_core::lab::{Form, hold::AbsentReason, supported_os};
        use tether_hub_link::lab::valid_row;

        for (platform, form, alias) in [
            (LabPlatform::Ios, Form::Phone, "lab-ios-0123abcd"),
            (LabPlatform::Ios, Form::Tablet, "lab-ios-0123abcd"),
            (LabPlatform::Android, Form::Phone, "lab-android-0123abcd"),
        ] {
            let listed = swift_row("local-id", "physical");
            let mut phone = Offered {
                alias: alias.into(),
                platform,
                model: "Lab device".into(),
                os: String::new(),
                abis: vec![],
                form,
                tags: vec![],
                state: PhoneState::Ready,
            };
            for os in ["", "unknown", "9.1", "10", "16.7", "17.0", "27.2.1"] {
                phone.os = os.into();
                let summary = row(&phone, Some(&listed));
                let lab = summary.lab.as_ref().unwrap();
                assert_eq!(
                    valid_row(&summary, lab),
                    supported_os(platform, os),
                    "{platform:?} {os}"
                );
            }
            phone.os.clear();
            phone.state = PhoneState::Absent(AbsentReason::UnsupportedOs);
            let summary = row(&phone, Some(&listed));
            let lab = summary.lab.as_ref().unwrap();
            assert!(valid_row(&summary, lab));
            assert_eq!(summary.state, "unavailable");
            assert_eq!(lab.state, "absent");
            assert_eq!(lab.reason.as_deref(), Some("unsupported_os"));
            assert!(
                summary
                    .unavailable_reason
                    .unwrap()
                    .contains("system version")
            );
        }
    }

    #[tokio::test]
    async fn only_enrolled_phones_are_listed_and_only_under_their_alias() {
        let dir = tempfile::tempdir().unwrap();
        let store = LabStore::new(dir.path());
        let probe = FakeProbe::with(vec![
            iphone("00000000-0000-0000-0000-00000000A001", "HW-A"),
            android("SERIAL-B"),
        ]);
        enrolled(&store, &probe, "00000000-0000-0000-0000-00000000A001").await;
        let host = Arc::new(LabHost::new(
            LabStore::new(dir.path()),
            probe.clone(),
            LabOptions::default(),
        ));
        // Before any check, nothing is ready.
        let lab = Lab::run(host.clone(), Duration::from_secs(3600));
        let mut swift = vec![swift_row(
            "00000000-0000-0000-0000-00000000A001",
            "physical",
        )];
        let before = lab.rows(&swift);
        assert_eq!(before.len(), 1);
        assert_eq!(before[0].state, "unavailable");
        // A host that starts cleans each phone once before it offers it.
        for _ in 0..500 {
            if lab.rows(&swift)[0].state == "booted" {
                break;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        // The device sessions' hold of the phone is the row's session, so the hub sees it.
        swift[0].session = Some(tether_hub_link::protocol::SessionSummary {
            installation: None,
            installation_event: None,
            id: None,
            state: "held".into(),
            holder: "agent".into(),
            member: None,
            since: 1,
            until: None,
        });
        let rows = lab.rows(&swift);
        assert_eq!(rows.len(), 1);
        let row = &rows[0];
        assert!(tether_hub_link::lab::valid_alias(&row.id));
        assert!(tether_hub_link::lab::valid_row(
            row,
            row.lab.as_ref().unwrap()
        ));
        assert_eq!(row.state, "booted");
        assert_eq!(row.lab.as_ref().unwrap().tags, ["ci"]);
        assert_eq!(row.session.as_ref().unwrap().holder, "agent");
        // Whatever the Swift host lists for it, a lab phone promises no capability.
        assert_eq!(row.capabilities, Default::default());
        assert_eq!(row.traits.model_key.as_deref(), Some("apple/iphone-18"));
        assert_eq!(row.traits.form.as_deref(), Some("phone"));
        assert!(row.traits.abi.is_empty() && row.traits.gpu.is_none());
        // A ready phone Tether's tools do not list cannot be granted.
        let unlisted = lab.rows(&[]);
        assert_eq!(unlisted[0].state, "unavailable");
        assert!(unlisted[0].session.is_none());
        let text = serde_json::to_string(&rows).unwrap();
        for private in ["00000000-0000-0000-0000-00000000A001", "HW-A", "SERIAL-B"] {
            assert!(!text.contains(private), "{private} in {text}");
        }
        // A locked phone shows as absent with its reason after two checks.
        probe.state().attached[0].condition = Condition::Locked;
        host.tick().await;
        host.tick().await;
        let row = &lab.rows(&swift)[0];
        assert_eq!(row.state, "unavailable");
        assert_eq!(row.lab.as_ref().unwrap().reason.as_deref(), Some("locked"));
    }

    #[test]
    fn real_devices_from_the_swift_host_never_pass() {
        let rows = without_real_devices(vec![
            swift_row("00000000-0000-0000-0000-00000000A001", "physical"),
            swift_row("00000000-0000-0000-0000-00000000A002", "simulator"),
        ]);
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].kind, "simulator");
    }

    #[test]
    fn a_second_host_on_the_same_state_folder_is_refused() {
        let dir = tempfile::tempdir().unwrap();
        let state = dir.path().to_str().unwrap().to_owned();
        let first = ffi_lab_lock(state.clone()).unwrap();
        // The same process shares its lock; the hub link takes it again without a refusal.
        assert!(ffi_lab_lock(state.clone()).is_ok());
        drop(first);
        assert!(ffi_lab_lock(state).is_ok());
    }

    #[tokio::test]
    async fn the_swift_host_lists_only_enrolled_hardware() {
        let dir = tempfile::tempdir().unwrap();
        let store = LabStore::new(dir.path());
        let probe = FakeProbe::with(vec![
            iphone("00000000-0000-0000-0000-00000000A001", "HW-A"),
            android("SERIAL-B"),
            android("SERIAL-C"),
        ]);
        let state = dir.path().to_str().unwrap().to_owned();
        assert_eq!(ffi_lab_enrolled(state.clone()), FfiLabEnrolled::default());
        enrolled(&store, &probe, "00000000-0000-0000-0000-00000000A001").await;
        enrolled(&store, &probe, "SERIAL-B").await;
        let listed = ffi_lab_enrolled(state);
        assert_eq!(listed.ios_udids, ["HW-A"]);
        assert_eq!(listed.android_serials, ["SERIAL-B"]);
        assert_eq!(
            listed.device_ids,
            ["00000000-0000-0000-0000-00000000A001", "SERIAL-B"]
        );
    }
}
