//! Saved reviews can outlive their devices. A fresh crop still needs the device's holder,
//! and a paired browser only sees the selected device's reviews and requests.

mod common;

use std::sync::Arc;
use std::time::{Duration, SystemTime};

use async_trait::async_trait;
use common::Harness;
use serde_json::{Value, json};
use tether_core::device_holds::{DeviceHolds, fake::FakeDeviceHolds};
use tether_core::host::AgentClient;
use tether_core::model::DeviceState;
use tether_core::review::{
    FixedReviewHost, NoteStatus, ReviewHost, ReviewHostOutcome, ReviewRequest, format_copy_prompt,
    format_json,
};
use tether_core::terminal::{CallerTerminal, Question, Reply};
use tether_core::testing::{FakeEvent, sample_devices};
use tether_core::tools::remote::RemoteTools;
use tether_core::tools::{Content, ToolFailure, ToolOutput};
use tokio::sync::Notify;
use tokio_util::sync::CancellationToken;

const PHONE: &str = "FAKE-IPHONE";
const TABLET: &str = "FAKE-IPAD";

#[derive(Default)]
struct ReviewGate {
    waiting: Notify,
    resume: Notify,
}

impl ReviewGate {
    async fn wait(&self) {
        self.waiting.notify_one();
        self.resume.notified().await;
    }
}

#[async_trait]
impl DeviceHolds for ReviewGate {
    async fn agent_call(&self, _: &str) -> Result<(), String> {
        self.wait().await;
        Ok(())
    }

    async fn claim_work(
        self: Arc<Self>,
        id: &str,
    ) -> Result<Arc<dyn tether_core::device_holds::WorkPermit>, String> {
        self.agent_call(id).await?;
        Ok(Arc::new(common::ScriptedHold(self, id.into())))
    }

    async fn release(&self, _: &str) -> bool {
        true
    }
}

#[async_trait]
impl ReviewHost for ReviewGate {
    async fn request_review(&self, _: ReviewRequest) -> ReviewHostOutcome {
        self.wait().await;
        ReviewHostOutcome::Approved
    }
}

#[async_trait]
impl CallerTerminal for ReviewGate {
    async fn ask(&self, _: Question) -> Option<Reply> {
        self.wait().await;
        Some(Reply::Yes)
    }
}

#[tokio::test]
async fn retirement_withdraws_only_the_selected_review_even_before_the_prompt_appears() {
    for stage in ["claim", "window", "terminal"] {
        for retired in [TABLET, PHONE] {
            let gate = Arc::new(ReviewGate::default());
            let h = Harness::with(vec![], |host| match stage {
                "claim" => {
                    host.holds = Some(gate.clone());
                    host.review_host = Some(Arc::new(FixedReviewHost(ReviewHostOutcome::Approved)));
                }
                "window" => host.review_host = Some(gate.clone()),
                _ => {}
            });
            if stage == "claim" {
                h.session.keep_to_device_holds();
            } else if stage == "terminal" {
                h.session.attach_terminal(gate.clone());
            }
            let ask = h.call(
                "request_review",
                json!({"device":PHONE,"message":"Check this screen"}),
            );
            tokio::pin!(ask);
            tokio::select! {
                _ = gate.waiting.notified() => {}
                _ = &mut ask => panic!("request finished before {stage}"),
                _ = tokio::time::sleep(Duration::from_secs(3)) => panic!("waiting at {stage}"),
            }
            let pending = h.host.reviews.pending(Some(PHONE));
            assert_eq!(pending.len(), usize::from(stage != "claim"));
            h.host.retire_device(retired);
            gate.resume.notify_one();
            let result = tokio::time::timeout(Duration::from_secs(3), ask)
                .await
                .unwrap();
            if retired == PHONE {
                assert!(
                    matches!(result, Err(ToolFailure::Failed(ref message)) if message.contains("withdrawn")),
                    "{stage} accepted a late reply"
                );
            } else {
                assert!(
                    result
                        .unwrap()
                        .joined_text()
                        .contains("approved the screen")
                );
            }
            assert!(h.host.reviews.pending(None).is_empty());
        }
    }
}

#[tokio::test]
async fn an_unanswered_terminal_review_returns_on_retirement_without_keyboard_input() {
    let h = Harness::new(vec![]);
    let gate = Arc::new(ReviewGate::default());
    h.session.attach_terminal(gate.clone());
    let ask = h.call(
        "request_review",
        json!({"device":PHONE,"message":"Check the screen"}),
    );
    tokio::pin!(ask);
    tokio::select! {
        _ = gate.waiting.notified() => {}
        _ = &mut ask => panic!("request ended before the terminal question"),
        _ = tokio::time::sleep(Duration::from_secs(3)) => panic!("terminal unavailable"),
    }
    let pending = h.host.reviews.pending(Some(PHONE));
    let mut events = h.host.reviews.subscribe();
    h.host.retire_device(PHONE);
    assert!(h.host.reviews.pending(Some(PHONE)).is_empty());
    assert!(
        !h.host
            .reviews
            .answer_pending(&pending[0].id, ReviewHostOutcome::Approved)
    );
    assert_eq!(
        events.try_recv().unwrap(),
        tether_core::review::ReviewEvent::PendingChanged
    );
    let result = tokio::time::timeout(Duration::from_secs(3), ask)
        .await
        .unwrap();
    assert!(
        matches!(result, Err(ToolFailure::Failed(ref message)) if message.contains("withdrawn"))
    );
}

fn devices() -> (Harness, Arc<FakeDeviceHolds>) {
    let holds = Arc::new(FakeDeviceHolds::default());
    let h = Harness::with(vec![], |host| host.holds = Some(holds.clone()));
    h.session.keep_to_device_holds();
    let mut devices = sample_devices("fake");
    devices[1].state = DeviceState::Booted;
    h.backend.set_devices(devices);
    (h, holds)
}

fn shots(h: &Harness, id: &str) -> usize {
    h.backend
        .fake_session(id)
        .unwrap()
        .events()
        .iter()
        .filter(|e| matches!(e, FakeEvent::Screenshot(_)))
        .count()
}

#[tokio::test]
async fn a_browser_write_requires_a_registration_even_for_an_existing_device() {
    let (h, _) = devices();
    for registration in [None, Some(json!(null)), Some(json!(42)), Some(json!("  "))] {
        let mut args = json!({"notes":[note()]});
        if let Some(value) = registration {
            args["device_registration"] = value;
        }
        let result = RemoteTools::new(h.host.clone())
            .call(
                AgentClient::new("Test Browser"),
                PHONE,
                "save_review",
                &args.to_string(),
                Duration::from_secs(5),
                CancellationToken::new(),
            )
            .await;
        assert!(result.is_err());
    }
    assert!(h.backend.opened_sessions().is_empty());
    assert!(h.host.reviews.get("r1", None).is_none());
}

#[tokio::test(start_paused = true)]
async fn a_replacement_during_review_capture_retires_the_save_and_its_refs() {
    let (h, _) = devices();
    let phone = h.phone();
    phone.set_emulator_generation("first");
    let first = phone.review_registration();
    let mut pending = h.host.reviews.register_pending(&ReviewRequest {
        id: "waiting".into(),
        client: None,
        device_id: PHONE.into(),
        device_name: "Test".into(),
        message: "Review this".into(),
        created_at: SystemTime::now(),
    });
    let args = json!({"device_registration":first, "request_id":"waiting","notes":[note()]});
    phone.set_screenshot_delay(Duration::from_secs(1));
    let read_count = phone.tree_reads();
    let (result, ()) = tokio::join!(browser(&h, PHONE, "save_review", args.clone()), async {
        tokio::time::sleep(Duration::from_millis(10)).await;
        assert_eq!(shots(&h, PHONE), 1);
        phone.set_emulator_generation("second");
    });
    assert!(result.unwrap_err().to_string().contains("device changed"));
    assert!(pending.try_recv().is_err());
    assert_eq!(phone.tree_reads(), read_count);
    assert!(h.host.reviews.get("r1", None).is_none());
    assert!(browser(&h, PHONE, "save_review", args).await.is_err());
    assert_eq!(shots(&h, PHONE), 1);
    h.host.reviews.clear_pending("waiting");
    let output = browser(
        &h,
        PHONE,
        "save_review",
        json!({"format":"json","notes":[note()]}),
    )
    .await
    .unwrap();
    assert_eq!(shots(&h, PHONE), 2);
    let current = phone.review_registration();
    assert!(!output.joined_text().contains(&current));
    let token = edit_token(&h).await;
    for update in [
        json!({"remove":true}),
        json!({"note_status":{"note":1,"status":"accepted"}}),
        json!({"notes":[note()]}),
    ] {
        let mut args = update;
        args["review_id"] = json!("r1");
        args["edit_token"] = json!(token);
        args["device_registration"] = json!(first);
        assert!(browser(&h, PHONE, "save_review", args).await.is_err());
        assert_eq!(edit_token(&h).await, token);
    }
    let file = h.host.reviews.review_dir("r1").join("review.json");
    let data = std::fs::read_to_string(file).unwrap();
    assert!(!data.contains(&current) && !data.contains(&first));
}

async fn browser(
    h: &Harness,
    device: &str,
    name: &str,
    mut args: Value,
) -> Result<ToolOutput, ToolFailure> {
    if name == "save_review" && args.get("device_registration").is_none() {
        args["device_registration"] = json!(
            h.backend
                .fake_session(device)
                .map(|session| session.review_registration())
                .unwrap_or_else(|| "unknown".into())
        );
    }
    RemoteTools::new(h.host.clone())
        .call(
            AgentClient::new("Test Browser"),
            device,
            name,
            &args.to_string(),
            Duration::from_secs(5),
            CancellationToken::new(),
        )
        .await
}

async fn edit_token(h: &Harness) -> String {
    let args = json!({"id":"r1","include_images":false,"format":"json"});
    let output = browser(h, PHONE, "get_review", args).await.unwrap();
    let detail: Value = serde_json::from_str(&output.joined_text()).unwrap();
    let token = detail["editToken"].as_str().unwrap();
    assert!(!token.trim().is_empty());
    token.to_owned()
}

fn note() -> Value {
    json!({
        "text":"Move the button",
        "shapes":[{"kind":"rect","frame":{"x":20,"y":100,"width":120,"height":30}}]
    })
}

fn resolve() -> Value {
    json!({"review_id":"r1", "note":1, "summary":"Moved"})
}

#[tokio::test]
async fn inferred_after_crop_checks_the_saved_devices_holder() {
    let (h, holds) = devices();
    browser(&h, PHONE, "save_review", json!({"notes":[note()]}))
        .await
        .unwrap();
    let before = shots(&h, PHONE);
    holds.hold_for_person(PHONE);
    for explicit in [true, false] {
        let mut args = resolve();
        if explicit {
            args["device"] = json!(PHONE);
        }
        let err = h.call("resolve_note", args).await.unwrap_err();
        assert!(err.to_string().contains("in use"));
        assert_eq!(shots(&h, PHONE), before);
        let review = h.host.reviews.get("r1", None).unwrap();
        assert_eq!(review.notes[0].status, NoteStatus::Open);
    }
    assert_eq!(*holds.calls.lock().unwrap(), [PHONE, PHONE]);

    holds.held_by_person.lock().unwrap().clear();
    assert!(
        h.text("resolve_note", resolve())
            .await
            .contains("After-crop saved")
    );
    assert_eq!(shots(&h, PHONE), before + 1);
    assert_eq!(shots(&h, TABLET), 0);
    assert_eq!(
        h.feed.finished().last().unwrap().device_id.as_deref(),
        Some(PHONE)
    );
}

#[tokio::test]
async fn a_different_device_cannot_supply_an_after_crop_or_replace_a_missing_device() {
    let (h, _) = devices();
    browser(&h, PHONE, "save_review", json!({"notes":[note()]}))
        .await
        .unwrap();
    let mut args = resolve();
    args["device"] = json!(TABLET);
    assert!(h.call("resolve_note", args).await.is_err());

    let mut tablet = sample_devices("fake").remove(1);
    tablet.name = PHONE.into();
    tablet.state = DeviceState::Booted;
    h.backend.set_devices(vec![tablet]);
    assert!(h.call("resolve_note", resolve()).await.is_err());
    assert_eq!(shots(&h, TABLET), 0);
    assert_eq!(
        h.host.reviews.get("r1", None).unwrap().notes[0].status,
        NoteStatus::Open
    );
}

#[tokio::test]
async fn local_metadata_and_history_work_without_a_live_device() {
    let (h, holds) = devices();
    browser(&h, PHONE, "save_review", json!({"notes":[note()]}))
        .await
        .unwrap();
    h.backend.set_devices(vec![]);
    for option in ["needs_user", "capture_after"] {
        let mut args = resolve();
        args[option] = json!(option == "needs_user");
        h.call("resolve_note", args).await.unwrap();
    }
    assert!(
        h.text("get_review", json!({"id":"r1"}))
            .await
            .contains("Moved")
    );
    assert!(holds.calls.lock().unwrap().is_empty());
}

#[tokio::test]
async fn an_offline_summary_still_requires_the_exact_saved_device_filter() {
    let (h, holds) = devices();
    save_marked_phone(&h).await;
    browser(&h, TABLET, "save_review", json!({"notes":[note()]}))
        .await
        .unwrap();
    h.backend.set_devices(vec![]);
    let mut args = resolve();
    args["capture_after"] = json!(false);
    for other in [TABLET, "Fake iPhone", "fake-iphone", "missing"] {
        args["device"] = json!(other);
        assert!(h.call("resolve_note", args.clone()).await.is_err());
    }
    args["device"] = json!(PHONE);
    assert!(
        browser(&h, PHONE, "resolve_note", args.clone())
            .await
            .is_err()
    );
    let mut capture = args.clone();
    capture["capture_after"] = json!(true);
    let error = h.call("resolve_note", capture).await.unwrap_err();
    assert!(error.to_string().contains("--no-after"), "{error}");
    assert_eq!(
        h.host.reviews.get("r1", None).unwrap().notes[0].status,
        NoteStatus::Open
    );
    args["review_id"] = json!("latest");
    h.call("resolve_note", args).await.unwrap();
    assert_eq!(
        h.host.reviews.get("r1", None).unwrap().notes[0].status,
        NoteStatus::Resolved
    );
    assert_eq!(
        h.host.reviews.get("r2", None).unwrap().notes[0].status,
        NoteStatus::Open
    );
    assert!(holds.calls.lock().unwrap().is_empty());
    assert!(after_crops(&h).is_empty());
}

#[tokio::test]
async fn a_live_display_name_cannot_shadow_the_id_of_an_offline_review() {
    for requested in ["r1", "latest"] {
        let (h, holds) = devices();
        save_marked_phone(&h).await;
        browser(&h, TABLET, "save_review", json!({"notes":[note()]}))
            .await
            .unwrap();
        let mut tablet = sample_devices("fake").remove(1);
        tablet.name = PHONE.into();
        tablet.state = DeviceState::Booted;
        h.backend.set_devices(vec![tablet]);
        let before = shots(&h, TABLET);

        let mut args = resolve();
        args["device"] = json!(PHONE);
        args["review_id"] = json!(requested);
        assert!(h.call("resolve_note", args.clone()).await.is_err());
        args["capture_after"] = json!(false);
        let mut wrong = args.clone();
        wrong["review_id"] = json!("r2");
        assert!(h.call("resolve_note", wrong).await.is_err());
        h.call("resolve_note", args).await.unwrap();
        assert_eq!(
            h.host.reviews.get("r1", None).unwrap().notes[0].status,
            NoteStatus::Resolved
        );
        assert_eq!(
            h.host.reviews.get("r2", None).unwrap().notes[0].status,
            NoteStatus::Open
        );
        assert_eq!(shots(&h, TABLET), before);
        assert!(holds.calls.lock().unwrap().is_empty());
        assert!(after_crops(&h).is_empty());
    }
}

#[tokio::test]
async fn two_matching_display_names_cannot_hide_an_offline_devices_history() {
    for needs_user in [false, true] {
        let (h, holds) = devices();
        save_marked_phone(&h).await;
        browser(&h, TABLET, "save_review", json!({"notes":[note()]}))
            .await
            .unwrap();
        let mut devices = sample_devices("fake");
        devices.truncate(2);
        devices[0].id = "OTHER-PHONE".into();
        for device in &mut devices {
            device.name = PHONE.into();
            device.state = DeviceState::Booted;
        }
        h.backend.set_devices(devices);
        let mut args = resolve();
        args["device"] = json!(PHONE);
        args["review_id"] = json!("latest");
        assert!(h.call("resolve_note", args.clone()).await.is_err());
        let expected = if needs_user {
            args["needs_user"] = json!(true);
            NoteStatus::NeedsUser
        } else {
            args["capture_after"] = json!(false);
            NoteStatus::Resolved
        };
        let mut wrong = args.clone();
        wrong["review_id"] = json!("r2");
        assert!(h.call("resolve_note", wrong).await.is_err());
        h.call("resolve_note", args).await.unwrap();
        assert_eq!(
            h.host.reviews.get("r1", None).unwrap().notes[0].status,
            expected
        );
        assert_eq!(
            h.host.reviews.get("r2", None).unwrap().notes[0].status,
            NoteStatus::Open
        );
        assert!(holds.calls.lock().unwrap().is_empty());
        assert!(after_crops(&h).is_empty());
    }
}

#[tokio::test]
async fn browser_reads_edits_and_deletions_stay_on_the_selected_device() {
    let (h, _) = devices();
    browser(&h, PHONE, "save_review", json!({"notes":[note()]}))
        .await
        .unwrap();
    let original = h.host.reviews.get("r1", None).unwrap();
    for target in [TABLET, " ", "Fake iPhone"] {
        for id in ["latest", "r1"] {
            assert!(
                browser(&h, target, "get_review", json!({"id":id}))
                    .await
                    .is_err()
            );
        }
    }
    assert!(h.host.reviews.get("r1", Some(TABLET)).is_none());
    let token = edit_token(&h).await;
    for mut args in [
        json!({"review_id":"r1","note_status":{"note":1,"status":"accepted"}}),
        json!({"review_id":"r1","notes":[{"text":"replaced"}]}),
        json!({"review_id":"r1","remove":true}),
    ] {
        args["edit_token"] = json!(token);
        assert!(browser(&h, TABLET, "save_review", args).await.is_err());
        assert_eq!(h.host.reviews.get("r1", None).unwrap(), original);
    }
    assert!(
        browser(&h, PHONE, "get_review", json!({"id":"r1"}))
            .await
            .unwrap()
            .joined_text()
            .contains("Move the button")
    );
}

#[tokio::test]
async fn a_browser_can_only_answer_a_pending_request_for_its_device() {
    let (h, _) = devices();
    let mut reply = h.host.reviews.register_pending(&ReviewRequest {
        id: "pending".into(),
        client: None,
        device_id: PHONE.into(),
        device_name: "Phone".into(),
        message: "Check the screen".into(),
        created_at: SystemTime::now(),
    });
    for args in [
        json!({"request_id":"pending","outcome":"approved"}),
        json!({"request_id":"pending","outcome":"declined"}),
        json!({"request_id":"pending","notes":[note()]}),
    ] {
        assert!(browser(&h, TABLET, "save_review", args).await.is_err());
        assert_eq!(h.host.reviews.pending(Some(PHONE)).len(), 1);
        assert!(reply.try_recv().is_err());
    }
    assert_eq!(shots(&h, TABLET), 0);
    assert!(h.host.reviews.list(None, false, 10).is_empty());
    let approval = json!({"request_id":"pending","outcome":"approved"});
    let approved = browser(&h, PHONE, "save_review", approval.clone())
        .await
        .unwrap();
    assert_eq!(approved.joined_text(), "Approved the screen with no notes.");
    assert_eq!(reply.await.unwrap(), ReviewHostOutcome::Approved);
    assert!(browser(&h, PHONE, "save_review", approval).await.is_err());

    let mut next = h.host.reviews.register_pending(&ReviewRequest {
        id: "next".into(),
        client: None,
        device_id: PHONE.into(),
        device_name: "Phone".into(),
        message: "Check again".into(),
        created_at: SystemTime::now(),
    });
    let stale = json!({"request_id":"pending","notes":[note()]});
    let error = browser(&h, PHONE, "save_review", stale).await.unwrap_err();
    assert!(
        error
            .to_string()
            .contains("No matching pending review request.")
    );
    assert_eq!(shots(&h, PHONE), 0);
    assert!(h.host.reviews.list(None, false, 10).is_empty());
    browser(&h, PHONE, "save_review", json!({"notes":[note()]}))
        .await
        .unwrap();
    assert_eq!(h.host.reviews.list(Some(PHONE), false, 10).len(), 1);
    assert!(next.try_recv().is_err());
    let decline = json!({"request_id":"next","outcome":"declined"});
    let declined = browser(&h, PHONE, "save_review", decline).await.unwrap();
    assert_eq!(declined.joined_text(), "Declined the review request.");
    assert_eq!(next.await.unwrap(), ReviewHostOutcome::Declined);
}

#[tokio::test]
async fn excluded_context_stays_local_across_reads_edits_and_resolutions() {
    let (h, holds) = devices();
    let mut annotated = note();
    annotated["network"] = json!([{"url":"https://example.com/private"}]);
    let saved = browser(
        &h,
        PHONE,
        "save_review",
        json!({
            "context":{"includeScreenshot":false,"includeCrops":false,"includeElements":false},
            "notes":[annotated], "format":"json"
        }),
    )
    .await
    .unwrap();
    let check = |text: &str| {
        for hidden in ["screen-1", "note-1", "example.com/private", "inlineImages"] {
            assert!(!text.contains(hidden), "{text}");
        }
    };
    check(&saved.joined_text());
    check(&h.text("list_reviews", json!({"format":"json"})).await);
    let local = h.host.reviews.get("r1", None).unwrap();
    let folder = h.host.reviews.review_dir("r1");
    assert!(folder.join(&local.screens[0].image_file).is_file());
    check(&format_copy_prompt(&local, &folder));
    for format in ["text", "json"] {
        for flag in ["raw_screens", "screens_only", "include_images"] {
            let args = json!({"id":"r1", "format":format, (flag):true});
            for output in [
                browser(&h, PHONE, "get_review", args.clone())
                    .await
                    .unwrap(),
                h.call("get_review", args).await.unwrap(),
            ] {
                assert_eq!(output.content.len(), 1);
                check(&output.joined_text());
            }
        }
    }
    for context in [
        None,
        Some(json!({"includeScreenshot":true,"includeCrops":true})),
    ] {
        let mut args = json!({"review_id":"r1","edit_token":edit_token(&h).await,"notes":[note()],"format":"json"});
        if let Some(context) = context {
            args["context"] = context;
        }
        check(
            &browser(&h, PHONE, "save_review", args)
                .await
                .unwrap()
                .joined_text(),
        );
        let updated = h.host.reviews.get("r1", None).unwrap();
        assert_eq!(updated.context, local.context);
    }
    let before = shots(&h, PHONE);
    holds.hold_for_person(PHONE);
    check(&h.text("resolve_note", resolve()).await);
    assert_eq!(shots(&h, PHONE), before);
    assert!(holds.calls.lock().unwrap().is_empty());
}

#[tokio::test]
async fn a_submitted_review_must_belong_to_the_requested_device() {
    let h = Harness::with(vec![], |host| {
        host.review_host = Some(Arc::new(FixedReviewHost(ReviewHostOutcome::Submitted {
            review_id: "r1".to_owned(),
        })));
    });
    browser(&h, PHONE, "save_review", json!({"notes":[note()]}))
        .await
        .unwrap();
    let request = |device| json!({"device":device,"message":"Check the button"});
    assert!(h.call("request_review", request(TABLET)).await.is_err());
    assert!(
        h.text("request_review", request(PHONE))
            .await
            .contains("Move the button")
    );
}

#[tokio::test]
async fn sharing_a_crop_keeps_the_rest_of_the_saved_screen_private() {
    let (h, _) = devices();
    let args = json!({"context":{"includeScreenshot":false},"notes":[note()]});
    browser(&h, PHONE, "save_review", args).await.unwrap();
    let detail = h
        .call("get_review", json!({"id":"r1","format":"json"}))
        .await
        .unwrap();
    let parsed: Value = serde_json::from_str(&detail.joined_text()).unwrap();
    assert_eq!(parsed["inlineImages"], json!(["note-1.png"]));
    assert!(!detail.joined_text().contains("screen-1"));
    for flag in ["raw_screens", "screens_only"] {
        let args = json!({"id":"r1", (flag):true});
        let reply = browser(&h, PHONE, "get_review", args).await.unwrap();
        assert_eq!(reply.content.len(), 1);
    }
    let mut edit = json!({"review_id":"r1","notes":[note()]});
    edit["notes"][0]["text"] = json!("Move it up");
    let mut browser_edit = edit.clone();
    browser_edit["edit_token"] = json!(edit_token(&h).await);
    browser(&h, PHONE, "save_review", browser_edit)
        .await
        .unwrap();
    edit["notes"][0]["shapes"][0]["frame"]["width"] = json!(400);
    assert!(h.call("save_review", edit).await.is_err());
}

#[tokio::test]
async fn excluding_crops_hides_existing_before_and_after_files_but_keeps_shared_screens() {
    let (h, _) = devices();
    browser(&h, PHONE, "save_review", json!({"notes":[note()]}))
        .await
        .unwrap();
    h.call("resolve_note", resolve()).await.unwrap();
    let edit = json!({"review_id":"r1","edit_token":edit_token(&h).await,"context":{"includeCrops":false},"notes":[note()]});
    browser(&h, PHONE, "save_review", edit).await.unwrap();
    let output = browser(&h, PHONE, "get_review", json!({"id":"r1","format":"json"}))
        .await
        .unwrap();
    assert_eq!(output.content.len(), 2);
    assert!(!output.joined_text().contains("note-1"));
    let mut local = h.host.reviews.get("r1", None).unwrap();
    assert!(
        local.notes[0]
            .resolution
            .as_ref()
            .unwrap()
            .after_crop_file
            .is_some()
    );
    local.logs_summary = Some("private logs".into());
    local.network_summary = Some("private traffic".into());
    let folder = h.host.reviews.review_dir("r1");
    for shared in [false, true] {
        local.context.include_logs = shared;
        local.context.include_network = shared;
        for text in [
            format_copy_prompt(&local, &folder),
            format_json(&local, &folder).to_string(),
        ] {
            assert!(!text.contains("note-1"));
            assert_eq!(text.contains("private logs"), shared);
            assert_eq!(text.contains("private traffic"), shared);
        }
    }
}

/// Resolves note 1 of a review while the phone takes `delay` to answer a screenshot.
/// A person takes the device `take_after` into the wait, if given. Returns what the agent got,
/// how many times the holder was asked and the folder's files.
async fn resolve_during_slow_screenshot(
    delay: Duration,
    take_after: Option<Duration>,
) -> (Harness, Result<ToolOutput, ToolFailure>, usize) {
    resolve_during_delay(Duration::ZERO, delay, take_after).await
}

/// The same, with `open` of that time spent before the screenshot, opening the session.
async fn resolve_during_delay(
    open: Duration,
    delay: Duration,
    take_after: Option<Duration>,
) -> (Harness, Result<ToolOutput, ToolFailure>, usize) {
    let (h, holds) = devices();
    browser(&h, PHONE, "save_review", json!({"notes":[note()]}))
        .await
        .unwrap();
    h.backend.set_open_session_delay(open);
    h.backend
        .fake_session(PHONE)
        .unwrap()
        .set_screenshot_delay(delay);
    let asked = holds.calls.lock().unwrap().len();
    let (reply, ()) = tokio::join!(h.call("resolve_note", resolve()), async {
        if let Some(after) = take_after {
            tokio::time::sleep(after).await;
            holds.hold_for_person(PHONE);
        }
    });
    let asks = holds.calls.lock().unwrap().len() - asked;
    (h, reply, asks)
}

fn after_crops(h: &Harness) -> Vec<String> {
    std::fs::read_dir(h.host.reviews.review_dir("r1"))
        .unwrap()
        .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
        .filter(|name| name.contains("after"))
        .collect()
}

#[tokio::test(start_paused = true)]
async fn a_slow_after_crop_is_dropped_when_a_person_took_the_device_meanwhile() {
    let (h, reply, asks) =
        resolve_during_slow_screenshot(Duration::from_secs(2), Some(Duration::from_millis(200)))
            .await;
    let output = reply.unwrap();
    assert!(output.is_error, "{}", output.joined_text());
    assert!(output.joined_text().contains("in use"), "{output:?}");
    assert!(!output.joined_text().contains("After-crop saved"));
    // The claim before the capture, and one more once the slow capture is back.
    assert_eq!(asks, 2);
    assert!(after_crops(&h).is_empty(), "{:?}", after_crops(&h));
    let review = h.host.reviews.get("r1", None).unwrap();
    assert_eq!(review.notes[0].status, NoteStatus::Open);
    assert!(review.notes[0].resolution.is_none());
    // A later read finds the screen and its marked copy, and no after-crop image.
    assert_eq!(images_of_review(&h).await, 2);
}

#[tokio::test(start_paused = true)]
async fn a_slow_session_before_a_quick_capture_still_counts_for_the_after_crop() {
    // The screenshot itself is instant; the wait is in opening the session.
    let (h, reply, asks) = resolve_during_delay(
        Duration::from_secs(2),
        Duration::ZERO,
        Some(Duration::from_millis(200)),
    )
    .await;
    let output = reply.unwrap();
    assert!(output.is_error, "{}", output.joined_text());
    assert!(output.joined_text().contains("in use"), "{output:?}");
    assert_eq!(asks, 2);
    assert!(after_crops(&h).is_empty(), "{:?}", after_crops(&h));
    assert_eq!(
        h.host.reviews.get("r1", None).unwrap().notes[0].status,
        NoteStatus::Open
    );

    // Unchanged holder: saved after the second question.
    let (h, reply, asks) = resolve_during_delay(Duration::from_secs(2), Duration::ZERO, None).await;
    assert!(reply.unwrap().joined_text().contains("After-crop saved"));
    assert_eq!(asks, 2);
    assert_eq!(after_crops(&h).len(), 1);
}

async fn images_of_review(h: &Harness) -> usize {
    h.call("get_review", json!({"id":"r1","include_images":true}))
        .await
        .unwrap()
        .content
        .iter()
        .filter(|c| matches!(c, Content::Image { .. }))
        .count()
}

#[tokio::test(start_paused = true)]
async fn a_slow_after_crop_is_saved_when_the_holder_is_unchanged() {
    let (h, reply, asks) = resolve_during_slow_screenshot(Duration::from_secs(2), None).await;
    assert!(reply.unwrap().joined_text().contains("After-crop saved"),);
    // The same holder check as for a late review capture, after the claim.
    assert_eq!(asks, 2);
    assert_eq!(after_crops(&h).len(), 1);
    assert_eq!(images_of_review(&h).await, 3);
    assert_eq!(
        h.host.reviews.get("r1", None).unwrap().notes[0].status,
        NoteStatus::Resolved
    );

    // A quick capture needs no second question.
    let (_, reply, asks) = resolve_during_slow_screenshot(Duration::ZERO, None).await;
    assert!(reply.unwrap().joined_text().contains("After-crop saved"));
    assert_eq!(asks, 1);
}

#[tokio::test]
async fn a_review_whose_device_is_gone_says_how_to_resolve_it_without_a_crop() {
    let (h, _) = devices();
    browser(&h, PHONE, "save_review", json!({"notes":[note()]}))
        .await
        .unwrap();
    h.backend.set_devices(vec![]);
    let error = h.call("resolve_note", resolve()).await.unwrap_err();
    let message = error.to_string();
    assert!(message.contains("device is gone"), "{message}");
    assert!(message.contains("capture_after: false"), "{message}");
    assert!(!message.contains("  "), "no run of spaces in {message:?}");
    assert_eq!(
        h.host.reviews.get("r1", None).unwrap().notes[0].status,
        NoteStatus::Open
    );
    let mut args = resolve();
    args["capture_after"] = json!(false);
    h.call("resolve_note", args).await.unwrap();
    assert_eq!(
        h.host.reviews.get("r1", None).unwrap().notes[0].status,
        NoteStatus::Resolved
    );
}

async fn save_marked_phone(h: &Harness) {
    browser(h, PHONE, "save_review", json!({"notes":[note()]}))
        .await
        .unwrap();
}

async fn verify_retry_without_capture(h: &Harness) {
    let saved = || h.host.reviews.get("r1", None).unwrap();
    assert_eq!(saved().notes[0].status, NoteStatus::Open);
    assert!(after_crops(h).is_empty());
    let mut args = resolve();
    args["capture_after"] = json!(false);
    h.call("resolve_note", args).await.unwrap();
    assert_eq!(saved().notes[0].status, NoteStatus::Resolved);
    assert!(after_crops(h).is_empty());
}

#[tokio::test(start_paused = true)]
async fn losing_the_device_while_opening_it_keeps_the_note_open() {
    let (h, _) = devices();
    save_marked_phone(&h).await;
    h.backend.set_open_session_delay(Duration::from_secs(2));
    let (reply, ()) = tokio::join!(h.call("resolve_note", resolve()), async {
        tokio::time::sleep(Duration::from_millis(200)).await;
        h.backend.set_devices(Vec::new());
    });
    let message = reply.unwrap_err().to_string();
    assert!(
        message.contains("device is gone") && message.contains("capture_after: false"),
        "{message}"
    );
    verify_retry_without_capture(&h).await;
}

#[tokio::test(start_paused = true)]
async fn takeover_during_a_failed_capture_keeps_the_note_open() {
    let (h, holds) = devices();
    save_marked_phone(&h).await;
    let phone = h.phone();
    phone.set_screenshot_delay(Duration::from_secs(2));
    phone.fail_screenshots(Some("Unreadable test screen"));
    let (reply, ()) = tokio::join!(h.call("resolve_note", resolve()), async {
        tokio::time::sleep(Duration::from_millis(200)).await;
        holds.hold_for_person(PHONE);
    });
    let output = reply.unwrap();
    assert!(
        output.is_error && output.joined_text().contains("in use"),
        "{output:?}"
    );
    assert!(!output.joined_text().contains("Unreadable test screen"));
    assert_eq!(*holds.calls.lock().unwrap(), [PHONE, PHONE]);
    verify_retry_without_capture(&h).await;
}

#[tokio::test]
async fn latest_resolves_on_the_selected_device_with_and_without_a_crop() {
    for capture in [false, true] {
        let (h, _) = devices();
        save_marked_phone(&h).await;
        browser(&h, TABLET, "save_review", json!({"notes":[note()]}))
            .await
            .unwrap();
        assert_eq!(
            h.host.reviews.get("latest", None).unwrap().device_id,
            TABLET
        );
        let before = (shots(&h, PHONE), shots(&h, TABLET));
        let args = json!({"device":PHONE,"review_id":"latest","note":1,"summary":"Moved","capture_after":capture});
        let answer = h.call("resolve_note", args).await.unwrap();
        assert!(!answer.is_error, "{answer:?}");
        assert_eq!(
            h.host.reviews.get("r1", None).unwrap().notes[0].status,
            NoteStatus::Resolved
        );
        assert_eq!(
            h.host.reviews.get("r2", None).unwrap().notes[0].status,
            NoteStatus::Open
        );
        assert_eq!(shots(&h, PHONE), before.0 + usize::from(capture));
        assert_eq!(shots(&h, TABLET), before.1);
    }
}

#[tokio::test]
async fn a_different_kind_of_device_reusing_an_id_cannot_supply_the_crop() {
    let (h, _) = devices();
    save_marked_phone(&h).await;
    let before = shots(&h, PHONE);
    let mut replacement = sample_devices("fake").remove(0);
    assert_eq!(replacement.id, PHONE);
    replacement.kind = tether_core::model::DeviceKind::Emulator;
    h.backend.set_devices(vec![replacement]);
    assert!(h.call("resolve_note", resolve()).await.is_err());
    assert_eq!(shots(&h, PHONE), before);
    verify_retry_without_capture(&h).await;
}

#[tokio::test(start_paused = true)]
async fn the_review_cannot_change_while_the_agent_waits_for_the_device() {
    struct SlowClaim;

    #[async_trait::async_trait]
    impl tether_core::device_holds::DeviceHolds for SlowClaim {
        async fn agent_call(&self, _: &str) -> Result<(), String> {
            tokio::time::sleep(Duration::from_secs(2)).await;
            Ok(())
        }

        async fn claim_work(
            self: Arc<Self>,
            id: &str,
        ) -> Result<Arc<dyn tether_core::device_holds::WorkPermit>, String> {
            self.agent_call(id).await?;
            Ok(Arc::new(common::ScriptedHold(self, id.into())))
        }

        async fn release(&self, _: &str) -> bool {
            false
        }
    }
    let h = Harness::with(vec![], |host| host.holds = Some(Arc::new(SlowClaim)));
    h.session.keep_to_device_holds();
    save_marked_phone(&h).await;
    let before = shots(&h, PHONE);
    let (reply, ()) = tokio::join!(h.call("resolve_note", resolve()), async {
        tokio::time::sleep(Duration::from_millis(200)).await;
        let mut changed = note();
        changed["text"] = json!("Different request");
        browser(
            &h,
            PHONE,
            "save_review",
            json!({"review_id":"r1","edit_token":edit_token(&h).await,"notes":[changed]}),
        )
        .await
        .unwrap();
    });
    assert!(reply.unwrap_err().to_string().contains("changed"));
    assert_eq!(shots(&h, PHONE), before);
    let current = h.host.reviews.get("r1", None).unwrap();
    assert_eq!(current.notes[0].text, "Different request");
    assert_eq!(current.notes[0].status, NoteStatus::Open);
    assert!(after_crops(&h).is_empty());
}

#[tokio::test]
async fn turning_off_elements_preserves_the_shared_crop_on_a_private_screen() {
    for remove_anchors in [false, true] {
        let (h, _) = devices();
        let mut marked = note();
        marked["shapes"][0]["frame"] = json!({"x":100, "y":180, "width":10, "height":10});
        marked["elements"] = json!([{"label":"Private control","role":"Button","frame":{"x":100,"y":180,"width":30,"height":20}}]);
        let args = json!({"context":{"includeScreenshot":false, "includeCrops":true, "includeElements":true},"notes":[marked.clone()]});
        browser(&h, PHONE, "save_review", args).await.unwrap();
        let stored = || h.host.reviews.get("r1", None).unwrap();
        let before = stored();
        let original = before.notes[0].crop_rect.unwrap();
        assert_eq!(before.notes[0].elements.len(), 1);
        assert!(!before.context.include_screenshot);
        if remove_anchors {
            marked["elements"] = json!([]);
        }
        let edit = json!({"review_id":"r1","edit_token":edit_token(&h).await,"context":{"includeScreenshot":false,"includeCrops":true,"includeElements":false},"notes":[marked]});
        browser(&h, PHONE, "save_review", edit).await.unwrap();
        let after = stored();
        assert!(after.notes[0].elements.is_empty());
        assert_eq!(after.notes[0].crop_rect, Some(original));
        assert!(!after.context.include_elements);
        let output = browser(&h, PHONE, "get_review", json!({"id":"r1","format":"json"}))
            .await
            .unwrap();
        assert!(!output.joined_text().contains("Private control"));
        assert!(!output.joined_text().contains("screen-1"));
    }
}

#[tokio::test]
async fn stale_mac_edits_cannot_replace_a_new_review_with_the_same_id() {
    for replacement in [PHONE, TABLET] {
        let (h, _) = devices();
        save_marked_phone(&h).await;
        let store = &h.host.reviews;
        let first = serde_json::to_value(store.get("r1", None).unwrap()).unwrap();
        let old = json!({
            "deviceId":PHONE, "deviceName":"Phone", "deviceKind":"simulator",
            "expectedRevision":first["revision"],
            "notes":[{"text":"Edit to the original draft"}]
        });
        store.delete_on("r1", None, None).unwrap();
        browser(&h, replacement, "save_review", json!({"notes":[note()]}))
            .await
            .unwrap();
        let new = store.get("r1", None).unwrap();
        let screen = store.review_dir("r1").join("screen-1.png");
        let before = std::fs::read(&screen).unwrap();
        assert!(
            store
                .update_review_json("r1", &old.to_string(), vec![])
                .is_err()
        );
        assert_eq!(store.get("r1", None).unwrap(), new);
        assert_eq!(std::fs::read(screen).unwrap(), before);
    }
}

#[tokio::test]
async fn an_android_review_without_proof_of_the_original_emulator_needs_a_summary_only_retry() {
    let (h, _) = devices();
    let mut emulator = sample_devices("fake").remove(0);
    emulator.kind = tether_core::model::DeviceKind::Emulator;
    emulator.platform = tether_core::model::DevicePlatform::Android;
    h.backend.set_devices(vec![emulator]);
    save_marked_phone(&h).await;
    let before = shots(&h, PHONE);
    let error = h.call("resolve_note", resolve()).await.unwrap_err();
    assert!(
        error.to_string().contains("capture_after: false"),
        "{error}"
    );
    assert_eq!(shots(&h, PHONE), before);
    verify_retry_without_capture(&h).await;
}

#[tokio::test]
async fn a_failure_to_render_or_save_the_requested_crop_leaves_the_note_open() {
    for invalid_image in [true, false] {
        let (h, _) = devices();
        save_marked_phone(&h).await;
        let store = &h.host.reviews;
        let result = if invalid_image {
            store
                .resolve_note("r1", 1, "Moved".into(), false, None, Some(b"invalid image"))
                .map(|_| ())
        } else {
            let path = store.review_dir("r1").join("note-1-after.png");
            std::fs::create_dir(&path).unwrap();
            let answer = h.call("resolve_note", resolve()).await;
            std::fs::remove_dir(path).unwrap();
            answer.map(|_| ()).map_err(|e| e.to_string())
        };
        let reason = result.unwrap_err();
        assert!(reason.contains("capture_after: false"), "{reason}");
        verify_retry_without_capture(&h).await;
    }
}

#[tokio::test]
async fn a_device_alias_selects_only_that_devices_latest_review() {
    let (h, _) = devices();
    save_marked_phone(&h).await;
    browser(&h, TABLET, "save_review", json!({"notes":[note()]}))
        .await
        .unwrap();
    let before = shots(&h, TABLET);
    let mut args = resolve();
    args["device"] = json!("Fake iPhone");
    args["review_id"] = json!("latest");
    assert!(!h.call("resolve_note", args).await.unwrap().is_error);
    assert_eq!(
        h.host.reviews.get("r1", None).unwrap().notes[0].status,
        NoteStatus::Resolved
    );
    assert_eq!(
        h.host.reviews.get("r2", None).unwrap().notes[0].status,
        NoteStatus::Open
    );
    assert_eq!(shots(&h, TABLET), before);
}

#[tokio::test]
async fn interrupted_capture_can_be_retried_without_a_screenshot() {
    let (h, _) = devices();
    save_marked_phone(&h).await;
    h.phone().fail_screenshots(Some("Unreadable test screen"));
    let message = h
        .call("resolve_note", resolve())
        .await
        .unwrap_err()
        .to_string();
    assert!(message.contains("capture_after: false"), "{message}");
    assert!(!message.contains("Unreadable test screen"));
    verify_retry_without_capture(&h).await;
}

#[tokio::test]
async fn a_saved_emulator_review_requires_the_same_avd_and_keeps_its_identity_local() {
    for replaced in [true, false] {
        let (h, _) = devices();
        let mut emulator = sample_devices("fake").remove(0);
        emulator.kind = tether_core::model::DeviceKind::Emulator;
        emulator.platform = tether_core::model::DevicePlatform::Android;
        h.backend.set_devices(vec![emulator]);
        h.phone().set_emulator_generation("first-avd");
        save_marked_phone(&h).await;
        let saved = h.host.reviews.get("r1", None).unwrap();
        assert_eq!(saved.device_generation.as_deref(), Some("first-avd"));
        for (name, args) in [
            ("get_review", json!({"id":"r1","format":"json"})),
            ("list_reviews", json!({"format":"json"})),
        ] {
            let text = browser(&h, PHONE, name, args).await.unwrap().joined_text();
            assert!(!text.contains("first-avd"));
            assert!(!text.contains(saved.revision.as_ref().unwrap()));
        }
        let before = shots(&h, PHONE);
        let opened = h.backend.opened_sessions();
        if replaced {
            h.phone().set_emulator_generation("second-avd");
            let error = h.call("resolve_note", resolve()).await.unwrap_err();
            assert!(
                error.to_string().contains("capture_after: false"),
                "{error}"
            );
            assert_eq!(shots(&h, PHONE), before);
            assert_eq!(h.backend.opened_sessions(), opened);
            verify_retry_without_capture(&h).await;
        } else {
            assert!(
                h.text("resolve_note", resolve())
                    .await
                    .contains("After-crop saved")
            );
            assert_eq!(shots(&h, PHONE), before + 1);
            assert_eq!(&h.backend.opened_sessions()[opened.len()..], [PHONE]);
        }
    }
}

#[tokio::test]
async fn editing_a_legacy_record_assigns_a_revision_and_rejects_a_second_stale_editor() {
    let (h, _) = devices();
    save_marked_phone(&h).await;
    let store = &h.host.reviews;
    let path = store.review_dir("r1").join("review.json");
    let mut legacy: Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
    legacy.as_object_mut().unwrap().remove("revision");
    std::fs::write(&path, legacy.to_string()).unwrap();
    assert!(store.get("r1", None).unwrap().revision.is_none());
    let edit = json!({
        "deviceId": PHONE, "deviceName":"Phone", "deviceKind":"simulator",
        "notes":[{"text":"An updated note"}]
    })
    .to_string();
    let updated = store.update_review_json("r1", &edit, vec![]).unwrap();
    assert!(updated.revision.is_some());
    assert!(store.update_review_json("r1", &edit, vec![]).is_err());
    assert_eq!(store.get("r1", None).unwrap(), updated);
}

#[tokio::test]
async fn stale_browser_changes_leave_a_reused_or_edited_review_intact() {
    let mut accepted = Vec::new();
    for replace in [true, false] {
        for (kind, mut change) in [
            (
                "edit",
                json!({"review_id":"r1","notes":[{"text":"Old tab"}]}),
            ),
            ("delete", json!({"review_id":"r1","remove":true})),
            (
                "accept",
                json!({"review_id":"r1","note_status":{"note":1,"status":"accepted"}}),
            ),
        ] {
            let (h, _) = devices();
            save_marked_phone(&h).await;
            change["edit_token"] = json!(edit_token(&h).await);
            let store = &h.host.reviews;
            if replace {
                store.delete_on("r1", None, None).unwrap();
                save_marked_phone(&h).await;
            } else {
                store
                    .set_note_status_on(
                        "r1",
                        None,
                        None,
                        1,
                        NoteStatus::Open,
                        Some("New comment".into()),
                    )
                    .unwrap();
            }
            let current = store.get("r1", None).unwrap();
            let path = store.review_dir("r1").join("screen-1.png");
            let before = std::fs::read(&path).unwrap();
            let captures = shots(&h, PHONE);
            let result = browser(&h, PHONE, "save_review", change).await;
            if result.is_ok() {
                accepted.push((kind, replace));
                continue;
            }
            assert!(result.unwrap_err().to_string().contains("changed"));
            assert_eq!(store.get("r1", None).unwrap(), current);
            assert_eq!(std::fs::read(path).unwrap(), before);
            assert_eq!(shots(&h, PHONE), captures);
        }
    }
    assert!(
        accepted.is_empty(),
        "accepted stale browser changes: {accepted:?}"
    );
}

#[tokio::test]
async fn a_browser_must_echo_the_saved_version_even_for_a_legacy_review() {
    let (h, _) = devices();
    save_marked_phone(&h).await;
    let store = &h.host.reviews;
    let path = store.review_dir("r1").join("review.json");
    let mut legacy: Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
    legacy.as_object_mut().unwrap().remove("revision");
    std::fs::write(&path, legacy.to_string()).unwrap();
    let before = store.get("r1", None).unwrap();
    let captures = shots(&h, PHONE);
    let output = browser(&h, PHONE, "list_reviews", json!({"format":"json"}))
        .await
        .unwrap();
    let list: Value = serde_json::from_str(&output.joined_text()).unwrap();
    let token = &list["reviews"][0]["editToken"];
    assert_eq!(token, &edit_token(&h).await);
    for mut args in [
        json!({"review_id":"r1","notes":[note()]}),
        json!({"review_id":"r1","remove":true}),
        json!({"review_id":"r1","note_status":{"note":1,"status":"accepted"}}),
    ] {
        assert!(
            browser(&h, PHONE, "save_review", args.clone())
                .await
                .is_err()
        );
        for bad in [json!(null), json!(1), json!(""), json!("  "), json!("old")] {
            args["edit_token"] = bad;
            assert!(
                browser(&h, PHONE, "save_review", args.clone())
                    .await
                    .is_err()
            );
        }
    }
    assert_eq!(store.get("r1", None).unwrap(), before);
    assert_eq!(shots(&h, PHONE), captures);
    let edit = json!({"review_id":"r1","edit_token":token,"notes":[note()],"format":"json"});
    let output = browser(&h, PHONE, "save_review", edit.clone())
        .await
        .unwrap();
    let updated: Value = serde_json::from_str(&output.joined_text()).unwrap();
    assert_eq!(updated["editToken"], edit_token(&h).await);
    assert_ne!(&updated["editToken"], token);
    assert!(
        h.call("save_review", edit)
            .await
            .unwrap_err()
            .to_string()
            .contains("changed")
    );
    h.call("save_review", json!({"review_id":"r1","notes":[note()]}))
        .await
        .unwrap();
}
