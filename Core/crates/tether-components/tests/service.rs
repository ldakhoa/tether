use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use tether_components::testing::StandIns;
use tether_components::{
    Action, BOOKING, Component, Manager, Notice, Outcome, Phase, Platform, Policy, Reason, Request,
    Run, RunState, Service,
};

struct Mac {
    _root: tempfile::TempDir,
    tools: StandIns,
    service: Arc<Service>,
    notices: Arc<Mutex<Vec<Notice>>>,
}

fn mac(policy: Policy, licences: bool) -> Mac {
    let root = tempfile::tempdir().unwrap();
    let tools = StandIns::new(root.path());
    let notices = Arc::new(Mutex::new(Vec::new()));
    let seen = Arc::clone(&notices);
    let manager = Manager::new(tools.tools(), root.path().join("state"));
    let service = Service::new(manager, policy, licences, move |notice| {
        if notice != Notice::Changed {
            seen.lock().unwrap().push(notice);
        }
    });
    Mac {
        _root: root,
        tools,
        service,
        notices,
    }
}

fn request(id: &str, action: Action, version: &str) -> Request {
    Request {
        id: id.into(),
        action,
        platform: Some("ios".into()),
        version: Some(version.into()),
        tag: None,
        origin: "administrator".into(),
        seconds: None,
        dry_run: false,
    }
}

impl Mac {
    fn run(&self, id: &str) -> Run {
        let deadline = Instant::now() + Duration::from_secs(20);
        loop {
            let report = self.service.report();
            let run = report.runs.into_iter().find(|run| run.id == id).unwrap();
            if run.state != RunState::Running {
                return run;
            }
            assert!(
                Instant::now() < deadline,
                "{id} still runs: {:?}",
                self.service.report()
            );
            std::thread::sleep(Duration::from_millis(20));
        }
    }

    fn refused(&self, request: &Request) -> Reason {
        self.service.request(request);
        let run = self.run(&request.id);
        assert_eq!(run.state, RunState::Refused);
        run.refusal.unwrap().reason
    }
}

#[test]
fn the_macs_policy_decides_and_off_is_the_default() {
    assert_eq!(Policy::default(), Policy::Off);
    let off = mac(Policy::Off, false);
    let install = request("a", Action::Install, "26.0");
    assert_eq!(off.refused(&install), Reason::InstallsOff);
    let list = off.service.list(&request("b", Action::List, ""));
    assert_eq!(list.refusal.unwrap().reason, Reason::InstallsOff);
    assert!(off.tools.calls().is_empty(), "not even a list was run");

    for policy in [Policy::Administrators, Policy::Bookings] {
        let on = mac(policy, false);
        for origin in ["", "Booking", "Administrator", "root"] {
            let mut other = request(&format!("x{}", origin.len()), Action::Install, "26.0");
            other.origin = origin.into();
            assert_eq!(on.refused(&other), Reason::InstallsOff, "{origin}");
        }
        assert!(on.tools.calls().is_empty());
    }
}

#[test]
fn a_booking_installs_only_where_the_mac_allows_it_and_never_removes_or_lists() {
    let booking = |id: &str, action| Request {
        origin: BOOKING.into(),
        ..request(id, action, "26.0")
    };
    for policy in [Policy::Off, Policy::Administrators] {
        let mac = mac(policy, false);
        let refused = mac.refused(&booking("a", Action::Install));
        assert_eq!(refused, Reason::InstallsOff);
        assert!(mac.tools.calls().is_empty());
    }
    let mac = mac(Policy::Bookings, false);
    assert_eq!(
        mac.refused(&booking("r", Action::Remove)),
        Reason::InstallsOff
    );
    let list = mac.service.list(&booking("l", Action::List));
    assert_eq!(list.refusal.unwrap().reason, Reason::InstallsOff);
    assert!(mac.tools.calls().is_empty());

    mac.service.request(&booking("i", Action::Install));
    let run = mac.run("i");
    assert_eq!(run.outcome, Some(Outcome::Installed));
    assert!(run.ended_ago.is_some_and(|seconds| seconds < 60));
    // The person at the Mac sees whose wish it was, and a later look does not change that.
    let rows = mac
        .service
        .list(&request("l", Action::List, ""))
        .rows
        .into_iter()
        .filter(|row| row.version == "26.0");
    let rows: Vec<_> = rows.collect();
    assert!(rows.len() == 1 && rows[0].for_booking, "{rows:?}");
    assert!(rows[0].to_string().contains("by Tether for a booking on"));
}

#[test]
fn what_an_administrator_installed_is_not_a_bookings() {
    let mac = mac(Policy::Bookings, false);
    mac.service.request(&request("i", Action::Install, "26.0"));
    assert_eq!(mac.run("i").outcome, Some(Outcome::Installed));
    let answer = mac.service.list(&request("l", Action::List, ""));
    let row = answer.rows.iter().find(|row| row.version == "26.0");
    assert!(row.is_some_and(|row| row.installed_at.is_some() && !row.for_booking));
}

#[test]
fn a_repeated_request_runs_once_and_ends_with_events() {
    let mac = mac(Policy::Administrators, false);
    let install = request("one", Action::Install, "26");
    mac.service.request(&install);
    mac.service.request(&install);
    assert_eq!(mac.run("one").outcome, Some(Outcome::Installed));
    mac.service.request(&install);
    mac.service.request(&request("two", Action::Remove, "26.0"));
    assert_eq!(mac.run("two").outcome, Some(Outcome::Removed));
    let component = Component::parse(Platform::Ios, "26.0", None).unwrap();
    assert_eq!(
        *mac.notices.lock().unwrap(),
        [
            Notice::Started(component.clone()),
            Notice::Installed(component.clone()),
            Notice::Removed(component)
        ]
    );
    assert_eq!(mac.service.report().runs.len(), 2);
    assert_eq!(mac.tools.changes().len(), 2);
}

#[test]
fn hostile_words_from_a_hub_never_reach_a_tool() {
    let mac = mac(Policy::Administrators, true);
    for (n, (platform, version, tag)) in [
        ("ios", "26.0;reboot", None),
        ("ios", "--help", None),
        ("ios", "../../x", None),
        ("ios", "26.0 -exportPath /x", None),
        ("watchos", "11.0", None),
        ("android", "35;x", None),
        ("android", "35", Some("google_apis;arm64-v8a emulator")),
        ("android", "35", Some("--channel=3")),
    ]
    .into_iter()
    .enumerate()
    {
        let mut hostile = request(&format!("h{n}"), Action::Install, version);
        hostile.platform = Some(platform.into());
        hostile.tag = tag.map(str::to_owned);
        assert_eq!(mac.refused(&hostile), Reason::ComponentUnknown);
    }
    let mut nameless = request("n", Action::Install, "26.0");
    nameless.version = None;
    assert_eq!(mac.refused(&nameless), Reason::ComponentUnknown);
    // An id that is not one is dropped, not echoed.
    mac.service
        .request(&request("a b", Action::Install, "26.0"));
    mac.service
        .request(&request(&"x".repeat(65), Action::Install, "26.0"));
    assert!(!mac.service.report().runs.iter().any(|run| run.id.len() > 2));
    assert!(mac.tools.calls().is_empty());
}

#[test]
fn operations_and_the_report_are_bounded() {
    let mac = mac(Policy::Administrators, false);
    mac.tools.mode("slow");
    for n in 0..8 {
        let version = format!("{}.0", 18 + n);
        mac.service
            .request(&request(&format!("r{n}"), Action::Install, &version));
    }
    for n in 0..60 {
        let extra = request(&format!("e{n}"), Action::Install, "26.0");
        assert_eq!(mac.refused(&extra), Reason::ComponentBusy);
    }
    let runs = mac.service.report().runs;
    assert_eq!(runs.len(), 32);
    let running = runs.iter().filter(|r| r.state == RunState::Running);
    assert_eq!(running.count(), 8, "a running operation is never forgotten");
    // Stopping ends the installer and the waiting ones, and nothing starts after it.
    mac.tools.wait_for_call("xcodebuild");
    mac.service.stop();
    let runs = mac.service.report().runs;
    assert!(runs.iter().all(|run| run.state != RunState::Running));
    let late = request("late", Action::Install, "26.0");
    assert_eq!(mac.refused(&late), Reason::Stopped);
    assert_eq!(mac.tools.changes().len(), 1);
}

#[test]
fn a_list_names_what_is_there_and_which_tools_are_missing() {
    let root = tempfile::tempdir().unwrap();
    let tools = StandIns::new(root.path());
    tools.add_runtime("00000000-0000-4000-8000-0000000000B1", "18.5", "Ready");
    let mut without_android = tools.tools();
    without_android.sdk_root = None;
    let manager = Manager::new(without_android, root.path().join("state"));
    let service = Service::new(manager, Policy::Administrators, false, |_| ());
    let mut all = request("l", Action::List, "");
    all.platform = None;
    let answer = service.list(&all);
    assert_eq!(answer.rows.len(), 1);
    assert_eq!(answer.unavailable, [Platform::Android]);
    assert_eq!(answer.refusal, None);
    let text = serde_json::to_string(&answer).unwrap();
    assert!(!text.contains(root.path().to_str().unwrap()));
}

#[test]
fn only_the_request_that_did_the_work_reports_its_failure() {
    let mac = mac(Policy::Administrators, false);
    mac.tools.mode("slow-fail");
    mac.service
        .request(&request("one", Action::Install, "26.0"));
    mac.tools.wait_for_call("xcodebuild");
    mac.service
        .request(&request("two", Action::Install, "26.0"));
    let deadline = Instant::now() + Duration::from_secs(20);
    while !mac
        .service
        .report()
        .runs
        .iter()
        .any(|run| run.id == "two" && run.phase == Some(Phase::Joined))
    {
        assert!(Instant::now() < deadline);
        std::thread::sleep(Duration::from_millis(20));
    }
    mac.tools.go();
    for id in ["one", "two"] {
        let run = mac.run(id);
        assert_eq!(run.state, RunState::Failed, "{id}");
        assert_eq!(run.refusal.unwrap().reason, Reason::InstallFailed);
    }
    let component = Component::parse(Platform::Ios, "26.0", None).unwrap();
    assert_eq!(
        *mac.notices.lock().unwrap(),
        [
            Notice::Started(component.clone()),
            Notice::Failed(component, Reason::InstallFailed)
        ]
    );
    assert_eq!(mac.tools.changes().len(), 1);
}

#[test]
fn a_stop_does_not_wait_for_a_tool_that_hangs() {
    let mac = mac(Policy::Administrators, false);
    mac.tools.simctl("list-hangs");
    std::thread::scope(|scope| {
        let list = scope.spawn(|| mac.service.list(&request("list", Action::List, "")));
        mac.service
            .request(&request("remove", Action::Remove, "26.0"));
        let deadline = Instant::now() + Duration::from_secs(20);
        while mac.tools.calls().len() < 2 {
            assert!(Instant::now() < deadline);
            std::thread::sleep(Duration::from_millis(20));
        }
        let stopped = Instant::now();
        mac.service.stop();
        let answer = list.join().unwrap();
        assert!(stopped.elapsed() < Duration::from_secs(10));
        assert_eq!(answer.refusal.unwrap().reason, Reason::Stopped);
    });
    let run = mac.run("remove");
    assert_eq!(run.state, RunState::Refused);
    assert_eq!(run.refusal.unwrap().reason, Reason::Stopped);
    assert!(mac.tools.changes().is_empty());
}
