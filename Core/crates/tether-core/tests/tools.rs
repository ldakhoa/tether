//! The tool pipeline against fake devices: one tool per family, approvals, handoff, batch,
//! fill, strokes and orientation.

mod common;

use std::time::Duration;

use common::*;
use serde_json::{Value, json};
use tether_core::device::{STROKE_SPACING, stroke_samples, with_cancellation};
use tether_core::host::{ActivityOutcome, ApprovalDecision, HandoffOutcome};
use tether_core::model::*;
use tether_core::orientation::DeviceOrientation;
use tether_core::testing::FakeEvent;
use tether_core::tools::{Content, ToolFailure};
use tokio_util::sync::CancellationToken;

fn image_count(output: &tether_core::tools::ToolOutput) -> usize {
    output
        .content
        .iter()
        .filter(|c| matches!(c, Content::Image { .. }))
        .count()
}

fn distance(a: Point, b: Point) -> f64 {
    ((a.x - b.x).powi(2) + (a.y - b.y).powi(2)).sqrt()
}

// MARK: Launching and crash reports

#[tokio::test]
async fn launch_says_so_when_the_app_has_not_drawn_within_the_wait() {
    let h = Harness::new(vec![]);
    // Only the status bar: the app's first screen is not drawn.
    h.phone().set_ui_tree(
        UiElement::new("Application", Rect::new(0.0, 0.0, 402.0, 874.0)).children(vec![
            UiElement::new("StaticText", Rect::new(52.0, 21.7, 44.3, 21.7)).label("9:41"),
            UiElement::new("GenericElement", Rect::new(340.7, 25.3, 29.0, 13.7))
                .label("100% battery power"),
        ]),
    );
    let started = std::time::Instant::now();
    let text = h
        .text("launch_app", json!({"bundle_id": "com.example.Notes"}))
        .await;
    assert!(started.elapsed() >= Duration::from_secs(5));
    assert!(
        text.starts_with("Launched com.example.Notes (pid 4242). The app had not drawn"),
        "{text}"
    );
    assert!(text.contains("wait_for"), "{text}");
}

/// A screen with the app's own content below the status bar.
fn drawn_screen() -> UiElement {
    UiElement::new("Application", Rect::new(0.0, 0.0, 402.0, 874.0)).children(vec![
        UiElement::new("StaticText", Rect::new(52.0, 21.7, 44.3, 21.7)).label("9:41"),
        UiElement::new("Button", Rect::new(20.0, 120.0, 362.0, 44.0)).label("New Note"),
    ])
}

#[tokio::test]
async fn launch_trusts_the_process_a_tree_came_from_over_asking_for_the_front_app() {
    let h = Harness::new(vec![]);
    h.phone().set_ui_tree(drawn_screen());
    // The launch reports process 4242; the reads come from it. A session that has read the
    // screen before knows the device can say.
    h.phone().set_tree_process_ids(&[4242]);
    h.text("describe_ui", json!({})).await;
    let text = h
        .text("launch_app", json!({"bundle_id": "com.example.Notes"}))
        .await;
    assert_eq!(text, "Launched com.example.Notes (pid 4242).");
    assert_eq!(h.phone().foreground_reads(), 0);
}

#[tokio::test]
async fn launch_waits_while_the_tree_is_still_of_another_process() {
    let h = Harness::new(vec![]);
    h.phone().set_ui_tree(drawn_screen());
    // The first reads still describe the app that was in front before, and the device does not
    // name the launched app as the front one either.
    h.phone().set_tree_process_ids(&[77, 77, 77, 4242]);
    h.text("describe_ui", json!({})).await;
    h.phone().set_launches_stay_behind(true);
    let text = h
        .text(
            "launch_app",
            json!({"bundle_id": "com.example.Notes", "return_ui": true}),
        )
        .await;
    assert!(!text.contains("had not drawn"), "{text}");
    assert!(text.contains("New Note"), "{text}");
    // Asked once the tree showed another process, and once more with the read that followed.
    assert_eq!(h.phone().foreground_reads(), 2);
}

#[tokio::test]
async fn launch_asks_for_the_front_app_when_the_tree_is_of_another_process() {
    let h = Harness::new(vec![]);
    h.phone().set_ui_tree(drawn_screen());
    // A system alert over the launched app comes from the system's process.
    h.phone().set_tree_process_ids(&[77]);
    h.text("describe_ui", json!({})).await;
    let text = h
        .text("launch_app", json!({"bundle_id": "com.example.Notes"}))
        .await;
    assert_eq!(text, "Launched com.example.Notes (pid 4242).");
    assert_eq!(h.phone().foreground_reads(), 1);
}

#[tokio::test(start_paused = true)]
async fn launch_never_takes_another_process_tree_for_the_app() {
    let h = Harness::new(vec![]);
    h.phone().set_ui_tree(drawn_screen());
    h.phone().set_tree_process_ids(&[77]);
    h.text("describe_ui", json!({})).await;
    // The launched app does not come to the front: what is on screen is another app's.
    h.phone().set_launches_stay_behind(true);
    let text = h
        .text("launch_app", json!({"bundle_id": "com.example.Notes"}))
        .await;
    assert!(
        text.starts_with("Launched com.example.Notes (pid 4242). The app had not drawn"),
        "{text}"
    );
}

/// A launch whose app never draws waits the default 30 s, or what the call asks for from 1 to
/// 120 s, and says so. One that has drawn answers at once, whatever it could wait.
#[tokio::test(start_paused = true)]
async fn a_launch_waits_up_to_thirty_seconds_or_what_it_asks_for_and_returns_when_drawn() {
    async fn waited(h: &Harness, args: Value) -> (String, Duration) {
        let started = tokio::time::Instant::now();
        let text = h.text("launch_app", args).await;
        (text, started.elapsed())
    }
    let h = Harness::new(vec![]);
    h.phone().set_ui_tree(drawn_screen());
    h.phone().set_tree_process_ids(&[77]);
    h.phone().set_launches_stay_behind(true);
    h.text("describe_ui", json!({})).await;
    let (text, elapsed) = waited(&h, json!({"bundle_id": "com.example.Notes"})).await;
    assert!(text.contains("after 30 s"), "{text}");
    assert!(
        elapsed >= Duration::from_secs(30) && elapsed < Duration::from_secs(32),
        "{elapsed:?}"
    );
    let (text, elapsed) = waited(
        &h,
        json!({"bundle_id": "com.example.Notes", "wait_seconds": 7}),
    )
    .await;
    assert!(text.contains("after 7 s"), "{text}");
    assert!(
        elapsed >= Duration::from_secs(7) && elapsed < Duration::from_secs(9),
        "{elapsed:?}"
    );
    for bad in [json!(0), json!(121), json!("soon"), json!(1.5)] {
        let failure = h
            .call(
                "launch_app",
                json!({"bundle_id": "com.example.Notes", "wait_seconds": bad}),
            )
            .await;
        assert!(failure.is_err(), "{bad}");
    }
    // An app that has drawn is not waited for.
    let h = Harness::new(vec![]);
    h.phone().set_ui_tree(drawn_screen());
    let (text, elapsed) = waited(
        &h,
        json!({"bundle_id": "com.example.Notes", "wait_seconds": 120}),
    )
    .await;
    assert_eq!(text, "Launched com.example.Notes (pid 4242).");
    assert!(elapsed < Duration::from_secs(1), "{elapsed:?}");
}

#[tokio::test(start_paused = true)]
async fn cancelling_a_long_launch_wait_ends_it_at_once() {
    let h = Harness::new(vec![]);
    h.phone().set_ui_tree(drawn_screen());
    h.phone().set_tree_process_ids(&[77]);
    h.phone().set_launches_stay_behind(true);
    h.text("describe_ui", json!({})).await;
    let cancel = CancellationToken::new();
    let started = tokio::time::Instant::now();
    let launch = with_cancellation(
        cancel.clone(),
        h.call(
            "launch_app",
            json!({"bundle_id": "com.example.Notes", "wait_seconds": 120}),
        ),
    );
    let stop = async {
        tokio::time::sleep(Duration::from_secs(2)).await;
        cancel.cancel();
    };
    let (result, ()) = tokio::join!(launch, stop);
    assert!(result.is_err(), "{result:?}");
    assert!(
        started.elapsed() < Duration::from_secs(5),
        "{:?}",
        started.elapsed()
    );
}

#[tokio::test]
async fn launch_asks_for_the_front_app_when_the_device_cannot_name_the_tree_process() {
    let h = Harness::new(vec![]);
    h.phone().set_ui_tree(drawn_screen());
    let text = h
        .text("launch_app", json!({"bundle_id": "com.example.Notes"}))
        .await;
    assert_eq!(text, "Launched com.example.Notes (pid 4242).");
    assert_eq!(h.phone().foreground_reads(), 1);
}

#[tokio::test]
async fn the_newest_crash_report_is_read_in_one_step() {
    let h = Harness::new(vec![]);
    let text = h.text("read_crash_report", json!({"latest": true})).await;
    assert!(
        text.starts_with(
            "Newest crash report: NotesDemo-2026-12-03-101500.ips (NotesDemo, 2026-12-03T"
        ),
        "{text}"
    );
    let of_app = h
        .text(
            "read_crash_report",
            json!({"latest": true, "app": "com.example.notes"}),
        )
        .await;
    assert!(
        of_app.starts_with("Newest crash report of com.example.notes: NotesDemo-"),
        "{of_app}"
    );
    let none = h
        .call(
            "read_crash_report",
            json!({"latest": true, "app": "Trailmix"}),
        )
        .await;
    assert!(
        matches!(&none, Err(ToolFailure::Failed(m)) if m.starts_with("No crash report of Trailmix on this device.")),
        "{none:?}"
    );
    let waited = h
        .text(
            "read_crash_report",
            json!({"latest": true, "wait_seconds": 1}),
        )
        .await;
    assert!(
        waited.starts_with("No new crash report appeared in 1 s; this one was already there."),
        "{waited}"
    );
    for bad in [
        json!({}),
        json!({"id": "a.ips", "latest": true}),
        json!({"id": "a.ips", "wait_seconds": 5}),
    ] {
        let result = h.call("read_crash_report", bad).await;
        assert!(matches!(result, Err(ToolFailure::Invalid(_))), "{result:?}");
    }
}

// MARK: One tool per family

/// A simulator's first touch after a pause waits for the input connection, so the tools say that
/// one is coming before they read the screen for its place. Reading alone must not say it: an
/// open connection gets in the way of other tools on the same simulator.
#[tokio::test(start_paused = true)]
async fn a_tool_that_touches_announces_it_first_and_one_that_reads_does_not() {
    let h = Harness::new(vec![]);
    h.text("describe_ui", json!({})).await;
    h.text("screenshot", json!({})).await;
    assert!(h.phone().prepared_for_input().is_empty());

    h.text("tap", json!({"label": "sign in"})).await;
    assert_eq!(h.phone().prepared_for_input(), [0]);
    let touches = h.phone().touches().len();
    assert!(touches > 0);
    h.text("scroll", json!({"direction": "down"})).await;
    assert_eq!(h.phone().prepared_for_input(), [0, touches]);
}

#[tokio::test]
async fn lists_devices() {
    let h = Harness::new(vec![]);
    let text = h.text("list_devices", json!({})).await;
    assert!(text.starts_with("id | name | kind | platform | os | state\n"));
    assert!(
        text.contains("FAKE-PHONE | Fake Phone | physical | iOS | 27.1 | unavailable (Locked)"),
        "{text}"
    );
    let booted = h.text("list_devices", json!({"state": "booted"})).await;
    assert_eq!(booted.lines().count(), 2);
}

#[tokio::test]
async fn taps_by_label_at_the_element_centre() {
    let h = Harness::new(vec![]);
    let text = h.text("tap", json!({"label": "sign in"})).await;
    assert_eq!(text, "Tapped \"Sign In\" at (201, 295).");
    let center = Point::new(201.0, 295.0);
    assert_eq!(
        h.phone().touches(),
        vec![(TouchPhase::Began, center), (TouchPhase::Ended, center)]
    );
    let disabled = h.text("tap", json!({"label": "Help"})).await;
    assert!(
        disabled.ends_with(" Note: the element is disabled."),
        "{disabled}"
    );
    let activity = h.feed.finished();
    assert_eq!(activity[0].summary, "Tap \"Sign In\" at (201, 295)");
    assert_eq!(activity[0].outcome, ActivityOutcome::Succeeded);
}

/// A settings list with "General" at `y`, as the screen looks before and after the list gains a
/// row above it.
fn list_with_general_at(y: f64) -> UiElement {
    UiElement::new("Application", Rect::new(0.0, 0.0, 402.0, 874.0)).children(vec![
        UiElement::new("Button", Rect::new(16.0, y, 370.0, 54.0)).label("General"),
        UiElement::new("Button", Rect::new(16.0, y + 54.0, 370.0, 54.0)).label("Accessibility"),
    ])
}

#[tokio::test]
async fn taps_where_the_element_comes_to_rest_on_a_screen_that_is_still_moving() {
    let h = Harness::new(vec![]);
    // The list is read once before its extra row arrives; every later read has the row.
    h.phone()
        .show_ui_trees_first(vec![list_with_general_at(299.0)]);
    h.phone().set_ui_tree(list_with_general_at(388.0));
    let text = h.text("tap", json!({"label": "General"})).await;
    assert_eq!(text, "Tapped \"General\" at (201, 415).");
    let rest = Point::new(201.0, 415.0);
    assert_eq!(
        h.phone().touches(),
        vec![(TouchPhase::Began, rest), (TouchPhase::Ended, rest)]
    );
}

#[tokio::test]
async fn says_so_when_the_element_never_comes_to_rest() {
    let h = Harness::new(vec![]);
    h.phone().show_ui_trees_first(vec![
        list_with_general_at(100.0),
        list_with_general_at(200.0),
        list_with_general_at(300.0),
    ]);
    h.phone().set_ui_tree(list_with_general_at(400.0));
    let text = h.text("tap", json!({"label": "General"})).await;
    assert_eq!(
        text,
        "Tapped \"General\" at (201, 427). Note: the element was still moving; check the screen before the next step."
    );
}

#[tokio::test]
async fn an_element_that_leaves_while_it_is_awaited_is_not_tapped() {
    let h = Harness::new(vec![]);
    h.phone()
        .show_ui_trees_first(vec![list_with_general_at(299.0)]);
    h.phone().set_ui_tree(UiElement::new(
        "Application",
        Rect::new(0.0, 0.0, 402.0, 874.0),
    ));
    let failure = h
        .call("tap", json!({"label": "General"}))
        .await
        .unwrap_err();
    assert!(
        matches!(&failure, ToolFailure::Failed(message) if message.starts_with("No element with label \"General\" is on screen.")),
        "{failure:?}"
    );
    assert_eq!(h.phone().touches(), vec![]);
}

#[tokio::test]
async fn waits_for_an_element_that_is_not_drawn_yet() {
    let h = Harness::new(vec![]);
    let empty = || UiElement::new("Application", Rect::new(0.0, 0.0, 402.0, 874.0));
    // The app has just launched: the first reads show nothing, then the screen is there.
    h.phone().show_ui_trees_first(vec![empty(), empty()]);
    h.phone().set_ui_tree(list_with_general_at(299.0));
    let text = h.text("tap", json!({"label": "General"})).await;
    assert_eq!(text, "Tapped \"General\" at (201, 326).");
    // The initial lookup and final position check can narrow their probes.
    // Both intervening searches for the missing element need full coverage.
    assert_eq!(h.phone().target_reads(), 2);
}

#[tokio::test(start_paused = true)]
async fn a_transition_allows_one_extra_wait_for_late_web_content() {
    let h = Harness::new(vec![]);
    let phone = h.phone();
    let blank = UiElement::new("Application", Rect::new(0.0, 0.0, 402.0, 874.0));
    // Fourteen misses at 250 ms intervals span the normal three-second deadline.
    phone.show_ui_trees_first(vec![blank.clone(); 14]);
    phone.set_ui_tree(list_with_general_at(299.0));
    phone.set_display_change_tokens(&[1, 2]);
    h.text("tap", json!({"label": "General"})).await;
    assert_eq!(phone.touches().len(), 2);

    // Even continuous redraws cannot keep a missing label alive indefinitely.
    phone.set_ui_tree(blank);
    phone.set_display_change_tokens(&[3, 4, 5, 6]);
    let start = tokio::time::Instant::now();
    h.call("tap", json!({"label":"Absent"})).await.unwrap_err();
    assert_eq!(start.elapsed(), Duration::from_secs(5));
    assert_eq!(phone.touches().len(), 2);
}

#[tokio::test]
async fn gives_up_on_an_element_that_never_appears_after_a_few_seconds() {
    let h = Harness::new(vec![]);
    let started = std::time::Instant::now();
    let failure = h
        .call("tap", json!({"label": "Nowhere"}))
        .await
        .unwrap_err();
    assert_eq!(
        failure,
        ToolFailure::Failed(
            "No element with label \"Nowhere\" is on screen. Call describe_ui to see what is available."
                .into()
        )
    );
    let waited = started.elapsed();
    assert!(
        waited >= Duration::from_millis(2500) && waited < Duration::from_secs(10),
        "{waited:?}"
    );
}

#[tokio::test]
async fn a_text_field_is_found_by_its_placeholder_when_it_has_no_label() {
    let h = Harness::new(vec![]);
    h.phone().set_ui_tree(
        UiElement::new("Application", Rect::new(0.0, 0.0, 402.0, 874.0)).children(vec![
            UiElement::new("TextField", Rect::new(20.0, 100.0, 300.0, 40.0)).value("Full name"),
            UiElement::new("SecureTextField", Rect::new(20.0, 160.0, 300.0, 40.0))
                .value("Password"),
        ]),
    );
    let text = h
        .text(
            "fill",
            json!({"fields": [{"label": "Full name", "text": "Ada"}, {"label": "password", "text": "x"}]}),
        )
        .await;
    assert_eq!(
        text,
        "Filled TextField \"Full name\" with \"Ada\".\nFilled SecureTextField \"password\" with \"x\"."
    );
    let waited = h
        .text("wait_for", json!({"label": "Full name", "timeout_ms": 500}))
        .await;
    assert!(
        waited.starts_with("Element with label \"Full name\" appeared"),
        "{waited}"
    );
}

/// A Compose text field that holds text lists its label as an element inside it. Filling by that
/// label fills the field: it touches the field and empties it first, instead of typing into the
/// middle of what it holds.
#[tokio::test]
async fn filling_by_a_label_drawn_inside_a_field_fills_and_clears_the_field() {
    let h = Harness::new(vec![]);
    h.phone().set_ui_tree(
        UiElement::new("Application", Rect::new(0.0, 0.0, 402.0, 874.0)).children(vec![
            UiElement::new("TextField", Rect::new(60.0, 374.0, 272.0, 56.0))
                .value("hello0")
                .children(vec![
                    UiElement::new("StaticText", Rect::new(76.0, 382.0, 28.0, 16.0)).label("Note"),
                ]),
        ]),
    );
    let text = h
        .text(
            "fill",
            json!({"fields": [{"label": "Note", "text": "hello1"}]}),
        )
        .await;
    assert_eq!(text, "Filled TextField \"Note\" with \"hello1\".");
    let events = h.phone().events();
    assert!(
        events.contains(&FakeEvent::Touch(
            TouchPhase::Began,
            Point::new(196.0, 402.0)
        )),
        "{events:?}"
    );
    assert!(
        events.contains(&FakeEvent::Key(HidKey::DELETE_BACKWARD, KeyPhase::Down)),
        "{events:?}"
    );
}

#[tokio::test]
async fn describes_the_ui_and_takes_screenshots() {
    let h = Harness::new(vec![]);
    let tree = h.text("describe_ui", json!({})).await;
    assert!(tree.contains("\"Sign In\""), "{tree}");
    let shot = h.call("screenshot", json!({})).await.unwrap();
    assert!(matches!(
        &shot.content[0],
        Content::Image {
            mime_type: "image/png",
            ..
        }
    ));
    assert_eq!(
        shot.joined_text(),
        "Screen is 402×874 points at 3x. The image is 402×874 pixels, one per point, so image coordinates are point coordinates."
    );
    let native = h
        .call(
            "screenshot",
            json!({"resolution": "native", "format": "jpeg"}),
        )
        .await
        .unwrap();
    assert!(matches!(
        &native.content[0],
        Content::Image {
            mime_type: "image/jpeg",
            ..
        }
    ));
    assert!(
        native
            .joined_text()
            .contains("1206×2622 native pixels; divide image coordinates by 3")
    );
}

#[tokio::test]
async fn double_taps_pinches_and_presses() {
    let h = Harness::new(vec![]);
    h.text("double_tap", json!({"x": 100, "y": 200})).await;
    let began = h
        .phone()
        .touches()
        .iter()
        .filter(|(p, _)| *p == TouchPhase::Began)
        .count();
    assert_eq!(began, 2);

    h.phone().clear_events();
    let text = h
        .text("pinch", json!({"scale": 2, "duration_ms": 100}))
        .await;
    assert!(
        text.starts_with("Pinched at (201, 437) to zoom in ×2"),
        "{text}"
    );
    let events = h.phone().events();
    assert!(
        events
            .iter()
            .any(|e| matches!(e, FakeEvent::ExtraTouch(t) if t.finger == 1))
    );
    assert!(
        matches!(events.last(), Some(FakeEvent::ExtraTouch(t)) if t.phase == TouchPhase::Ended)
    );

    assert_eq!(
        h.text("press_button", json!({"button": "home"})).await,
        "Pressed the home button."
    );
    assert_eq!(
        h.text("system_action", json!({"action": "shake"})).await,
        "Shook the device."
    );
    assert_eq!(
        h.text("press_key", json!({"key": "a", "modifiers": ["command"]}))
            .await,
        "Pressed command+a."
    );
}

#[tokio::test]
async fn apps_crashes_and_logs() {
    let h = Harness::new(vec![]);
    let apps = h.text("list_apps", json!({})).await;
    assert_eq!(apps, "Notes Demo (com.example.Notes) 1.2");
    assert_eq!(
        h.text("launch_app", json!({"bundle_id": "com.example.Notes"}))
            .await,
        "Launched com.example.Notes (pid 4242)."
    );
    assert_eq!(
        h.text("get_foreground_app", json!({})).await,
        "Foreground app: Notes Demo (com.example.Notes)."
    );

    let reports = h.text("list_crash_reports", json!({"kind": "crash"})).await;
    assert_eq!(reports.lines().count(), 3, "{reports}");
    assert!(reports.contains(
        "NotesDemo-2026-12-03-101500.ips | crash | NotesDemo | com.example.Notes | 2026-12-03T"
    ));
    let summary = h
        .text(
            "read_crash_report",
            json!({"id": "NotesDemo-2026-12-03-101500.ips"}),
        )
        .await;
    assert!(summary.contains("NotesDemo"), "{summary}");
    assert!(!summary.contains("Raw report:"));
    let raw = h
        .text(
            "read_crash_report",
            json!({"id": "NotesDemo-2026-12-03-101500.ips", "raw": true}),
        )
        .await;
    assert!(raw.contains("Raw report:"));

    let logs = h.text("read_logs", json!({"level": "error"})).await;
    assert!(
        logs.ends_with(
            "error NotesDemo[4242] (com.example.Notes/sync) Sync failed: the server returned 503"
        ),
        "{logs}"
    );
}

#[tokio::test]
async fn saves_screenshots_and_downloads_app_data() {
    let h = Harness::new(vec![Some(ApprovalDecision::AllowOnce)]);
    let first = h.text("save_screenshot", json!({})).await;
    let second = h.text("save_screenshot", json!({})).await;
    assert!(
        first.starts_with("Saved a 1206×2622 PNG screenshot of Fake iPhone to "),
        "{first}"
    );
    assert_ne!(first, second);
    let folder = h.home.join("Pictures/Tether");
    assert_eq!(std::fs::read_dir(&folder).unwrap().count(), 2);

    let explicit = h.home.join("shots/one.jpg");
    let text = h.text("save_screenshot", json!({"path": explicit})).await;
    assert!(text.contains("JPEG"), "{text}");
    assert!(explicit.exists());

    let text = h
        .text(
            "download_app_data",
            json!({"bundle_id": "com.example.Notes"}),
        )
        .await;
    assert!(
        text.starts_with("Downloaded the data of com.example.Notes to "),
        "{text}"
    );
    assert_eq!(
        h.approvals.asked_titles(),
        vec!["Download the data of com.example.Notes from Fake iPhone?"]
    );
}

#[tokio::test]
async fn records_through_the_recording_service() {
    let h = Harness::new(vec![]);
    let started = h
        .text("start_recording", json!({"path": "/tmp/clip.mov"}))
        .await;
    assert_eq!(
        started,
        "Recording Fake iPhone to /tmp/clip.mov. Call stop_recording to finish the movie."
    );
    let again = h.call("start_recording", json!({})).await.unwrap_err();
    assert_eq!(
        again,
        ToolFailure::Failed("A recording is already running.".into())
    );
    assert_eq!(
        h.text("stop_recording", json!({})).await,
        "Saved the recording of Fake iPhone to /tmp/clip.mov."
    );

    let bare = Harness::with(vec![], |host| host.recording = None);
    assert!(matches!(
        bare.call("start_recording", json!({})).await,
        Err(ToolFailure::Failed(_))
    ));
}

#[tokio::test]
async fn rejects_bad_calls() {
    let h = Harness::new(vec![]);
    assert_eq!(
        h.call("fly", json!({})).await.unwrap_err(),
        ToolFailure::Invalid("Unknown tool \"fly\".".into())
    );
    assert!(matches!(
        h.call("tap", json!({"x": 1})).await,
        Err(ToolFailure::Invalid(_))
    ));
    let missing = h
        .call("tap", json!({"label": "Nowhere"}))
        .await
        .unwrap_err();
    assert!(
        matches!(missing, ToolFailure::Failed(ref m) if m.contains("Nowhere")),
        "{missing:?}"
    );
    let invalid = h.feed.finished();
    assert_eq!(invalid[0].summary, "Unknown tool fly");
    assert_eq!(invalid[1].summary, "tap (invalid arguments)");
}

// MARK: Approvals

#[tokio::test]
async fn approval_decisions() {
    let folder = tether_scratch::folder("apps");
    let app = folder.join("Notes.app");
    std::fs::create_dir_all(&app).unwrap();
    let app = app.to_string_lossy().into_owned();
    let h = Harness::new(vec![
        Some(ApprovalDecision::Deny),
        Some(ApprovalDecision::AllowOnce),
        Some(ApprovalDecision::AllowForSession),
    ]);

    let denied = h
        .call("install_app", json!({"path": app}))
        .await
        .unwrap_err();
    assert_eq!(
        denied,
        ToolFailure::Denied("The user declined to install Notes.app.".into())
    );
    assert!(
        !h.phone()
            .events()
            .iter()
            .any(|e| matches!(e, FakeEvent::Install(_)))
    );
    assert_eq!(
        h.feed.finished().last().unwrap().outcome,
        ActivityOutcome::Denied
    );

    assert_eq!(
        h.text("install_app", json!({"path": app})).await,
        "Installed Notes.app on Fake iPhone."
    );
    // Allowed once: asked again, and allowed for the session this time.
    h.text("install_app", json!({"path": app})).await;
    // Not asked any more.
    h.text("install_app", json!({"path": app})).await;
    let asked = h.approvals.asked.lock().unwrap().clone();
    assert_eq!(asked.len(), 3);
    assert_eq!(asked[0].title, "Install Notes.app on Fake iPhone?");
    assert_eq!(
        asked[0].detail.as_deref(),
        Some(format!("Test Agent wants to install {app}.").as_str())
    );
    assert_eq!(asked[0].device_id.as_deref(), Some("FAKE-IPHONE"));

    // Other tools still ask.
    let url = h
        .call("open_url", json!({"url": "https://example.com"}))
        .await
        .unwrap_err();
    assert_eq!(
        url,
        ToolFailure::Denied("The user declined to open https://example.com.".into())
    );

    // A missing bundle fails before anyone is asked.
    let missing = h
        .call("install_app", json!({"path": "/nonexistent/Nope.app"}))
        .await
        .unwrap_err();
    assert_eq!(
        missing,
        ToolFailure::Failed("There is no file or folder at /nonexistent/Nope.app.".into())
    );
}

#[tokio::test]
async fn an_unanswered_approval_times_out_without_running() {
    let h = Harness::with(vec![None], |host| {
        host.approval_timeout = Duration::from_millis(150)
    });
    let failure = h
        .call("uninstall_app", json!({"bundle_id": "com.example.Notes"}))
        .await
        .unwrap_err();
    assert_eq!(
        failure,
        ToolFailure::Failed("Nobody answered the request to uninstall com.example.Notes within 150 ms, so it did not run.".into())
    );
    assert_eq!(
        h.approvals
            .withdrawn
            .load(std::sync::atomic::Ordering::SeqCst),
        1
    );
    assert!(
        !h.phone()
            .events()
            .iter()
            .any(|e| matches!(e, FakeEvent::Uninstall(_)))
    );
    assert!(matches!(
        h.feed.finished().last().unwrap().outcome,
        ActivityOutcome::Failed(_)
    ));
}

#[tokio::test]
async fn cancelling_withdraws_a_pending_approval() {
    let h = Harness::new(vec![None]);
    let token = CancellationToken::new();
    let call = with_cancellation(token.clone(), h.call("open_url", json!({"url": "maps://"})));
    let cancel = async {
        eventually(|| !h.approvals.asked.lock().unwrap().is_empty()).await;
        token.cancel();
    };
    let (result, ()) = tokio::join!(call, cancel);
    assert_eq!(result.unwrap_err(), ToolFailure::Cancelled);
    assert_eq!(
        h.approvals
            .withdrawn
            .load(std::sync::atomic::Ordering::SeqCst),
        1
    );
    assert_eq!(
        h.feed.finished().last().unwrap().outcome,
        ActivityOutcome::Failed("Cancelled".into())
    );
}

// MARK: Handoff

#[tokio::test]
async fn unlock_handoff_targets_only_the_named_device_and_respects_decline() {
    use tether_core::host::{HandoffProvider, HandoffReason, HandoffRequest};
    struct Decline;
    #[async_trait::async_trait]
    impl HandoffProvider for Decline {
        async fn request_user(&self, request: HandoffRequest) -> HandoffOutcome {
            assert_eq!(request.device_id.as_deref(), Some("FAKE-IPAD"));
            assert_eq!(request.reason, HandoffReason::DeviceLocked);
            HandoffOutcome::Declined
        }
    }
    let h = Harness::with(vec![], |host| {
        host.handoff = Some(std::sync::Arc::new(Decline));
    });
    let args = json!({"device":"FAKE-IPAD", "reason":"device_locked", "message":"Unlock"});
    assert!(matches!(
        h.call("request_user", args).await,
        Err(ToolFailure::Denied(_))
    ));
}

#[tokio::test]
async fn hands_over_to_the_user() {
    let h = Harness::new(vec![]);
    let done = h
        .text(
            "request_user",
            json!({"message": "Approve with Face ID", "reason": "authentication"}),
        )
        .await;
    assert!(done.starts_with("The user says it is done."));

    let declined = Harness::with(vec![], |host| {
        host.handoff = Some(std::sync::Arc::new(tether_core::host::FixedHandoff(
            HandoffOutcome::Declined,
        )))
    });
    assert!(matches!(
        declined
            .call("request_user", json!({"message": "Sign in"}))
            .await,
        Err(ToolFailure::Denied(_))
    ));
    assert_eq!(
        declined.feed.finished().last().unwrap().outcome,
        ActivityOutcome::Denied
    );

    let nobody = Harness::with(vec![], |host| host.handoff = None);
    assert!(matches!(
        nobody
            .call("request_user", json!({"message": "Sign in"}))
            .await,
        Err(ToolFailure::Failed(_))
    ));
}

// MARK: Strokes

fn assert_one_stroke(touches: &[(TouchPhase, Point)], path: &[Point]) {
    assert_eq!(touches.first().map(|t| t.0), Some(TouchPhase::Began));
    assert_eq!(touches.last().map(|t| t.0), Some(TouchPhase::Ended));
    assert_eq!(
        touches.iter().filter(|t| t.0 == TouchPhase::Began).count(),
        1
    );
    assert_eq!(
        touches.iter().filter(|t| t.0 == TouchPhase::Ended).count(),
        1
    );
    assert_eq!(touches.first().unwrap().1, path[0]);
    assert_eq!(touches.last().unwrap().1, *path.last().unwrap());
    for pair in touches.windows(2) {
        let gap = distance(pair[0].1, pair[1].1);
        assert!(
            gap <= STROKE_SPACING + 1e-9,
            "touches {gap} points apart: {pair:?}"
        );
    }
    for vertex in path {
        assert!(
            touches.iter().any(|t| distance(t.1, *vertex) < 1e-9),
            "vertex {vertex:?} skipped"
        );
    }
}

#[tokio::test]
async fn swipes_along_a_path_as_one_evenly_spaced_stroke() {
    let h = Harness::new(vec![]);
    let path = [
        Point::new(50.0, 100.0),
        Point::new(300.0, 100.0),
        Point::new(300.0, 500.0),
        Point::new(60.0, 520.0),
    ];
    let points: Vec<_> = path.iter().map(|p| json!({"x": p.x, "y": p.y})).collect();
    let started = tokio::time::Instant::now();
    let text = h
        .text("swipe", json!({"path": points, "duration_ms": 2000}))
        .await;
    assert_eq!(
        text,
        "Swiped along a 4-point path from (50, 100) to (60, 520) in 2000 ms."
    );
    assert!(started.elapsed() >= Duration::from_millis(1900));
    let touches = h.phone().touches();
    assert_one_stroke(&touches, &path);
    // Steady speed: sample times grow with arc length.
    let samples = stroke_samples(&path, Duration::from_millis(2000));
    // Began, one update per sample, Ended.
    assert_eq!(samples.len() + 2, touches.len());
    for pair in samples.windows(2) {
        assert!(pair[1].0 >= pair[0].0);
    }
    // Asked to go faster than its corners allow, the stroke takes the time it needs and says so.
    let text = h
        .text("swipe", json!({"path": points, "duration_ms": 300}))
        .await;
    assert_eq!(
        text,
        "Swiped along a 4-point path from (50, 100) to (60, 520) in 1456 ms."
    );
}

#[tokio::test]
async fn back_to_back_strokes_stay_separate_and_complete() {
    let h = Harness::new(vec![]);
    let strokes: Vec<Vec<Point>> = (0..5)
        .map(|i| {
            let y = 100.0 + 60.0 * i as f64;
            vec![
                Point::new(40.0, y),
                Point::new(200.0, y + 30.0),
                Point::new(360.0, y),
            ]
        })
        .collect();
    let steps: Vec<_> = strokes
        .iter()
        .map(|s| json!({"tool": "swipe", "arguments": {"path": s.iter().map(|p| json!({"x": p.x, "y": p.y})).collect::<Vec<_>>(), "duration_ms": 50}}))
        .collect();
    let output = h.call("batch", json!({"steps": steps})).await.unwrap();
    assert!(!output.is_error, "{}", output.joined_text());
    let touches = h.phone().touches();
    let mut start = 0;
    for stroke in &strokes {
        let end = start
            + touches[start..]
                .iter()
                .position(|t| t.0 == TouchPhase::Ended)
                .unwrap()
            + 1;
        assert_one_stroke(&touches[start..end], stroke);
        assert_eq!(
            end - start,
            stroke_samples(stroke, Duration::from_millis(50)).len() + 2
        );
        start = end;
    }
    assert_eq!(start, touches.len());
}

#[tokio::test]
async fn drags_with_a_hold_along_a_path() {
    let h = Harness::new(vec![]);
    let text = h.text("drag", json!({"from_x": 100, "from_y": 300, "to_x": 100, "to_y": 600, "hold_ms": 50, "duration_ms": 100})).await;
    assert_eq!(
        text,
        "Dragged from (100, 300) to (100, 600) in 100 ms after holding 50 ms."
    );
    assert_one_stroke(
        &h.phone().touches(),
        &[Point::new(100.0, 300.0), Point::new(100.0, 600.0)],
    );

    h.phone().clear_events();
    let path = [
        Point::new(10.0, 10.0),
        Point::new(10.0, 90.0),
        Point::new(90.0, 90.0),
    ];
    let text = h
        .text("drag", json!({"path": path.iter().map(|p| json!({"x": p.x, "y": p.y})).collect::<Vec<_>>(), "hold_ms": 0, "duration_ms": 80}))
        .await;
    assert_eq!(
        text,
        "Dragged along a 3-point path from (10, 10) to (90, 90) in 80 ms."
    );
    assert_one_stroke(&h.phone().touches(), &path);
}

#[tokio::test]
async fn a_cancelled_gesture_lifts_its_finger() {
    let h = Harness::new(vec![]);
    let token = CancellationToken::new();
    let call = with_cancellation(
        token.clone(),
        h.call(
            "swipe",
            json!({"from_x": 0, "from_y": 0, "to_x": 300, "to_y": 0, "duration_ms": 2000}),
        ),
    );
    let cancel = async {
        tokio::time::sleep(Duration::from_millis(100)).await;
        token.cancel();
    };
    let (result, ()) = tokio::join!(call, cancel);
    assert_eq!(result.unwrap_err(), ToolFailure::Cancelled);
    let touches = h.phone().touches();
    assert_eq!(touches.last().unwrap().0, TouchPhase::Cancelled);
}

// MARK: Fill and batch

#[tokio::test]
async fn fill_replaces_redacted_secure_values_unless_asked_to_append() {
    for (role, traits, clear, deletes) in [
        ("TextField", vec!["secureTextField", "secure"], true, 1),
        ("SecureTextField", vec![], true, 1),
        ("TextField", vec!["secure"], false, 0),
        ("TextField", vec!["nonSecure"], true, 0),
    ] {
        let harness = Harness::new(vec![]);
        harness.phone().set_ui_tree(
            UiElement::new("Application", Rect::new(0.0, 0.0, 402.0, 874.0)).children(vec![
                UiElement::new(role, Rect::new(20.0, 100.0, 300.0, 40.0))
                    .label("Field")
                    .traits(&traits),
            ]),
        );
        harness
            .text(
                "fill",
                json!({"fields": [{"label": "Field", "text": "c", "clear": clear}]}),
            )
            .await;
        let events = harness.phone().events();
        for key in [HidKey::LEFT_COMMAND, HidKey(0x04), HidKey::DELETE_BACKWARD] {
            assert_eq!(
                events
                    .iter()
                    .filter(|event| matches!(event, FakeEvent::Key(pressed, KeyPhase::Down) if *pressed == key))
                    .count(),
                deletes,
                "{role} {traits:?} clear={clear}"
            );
        }
    }
}

/// Command-A opens the assistant over the app on Android 15, and selects nothing.
#[tokio::test]
async fn fill_selects_the_old_text_with_control_on_android() {
    let harness = Harness::new(vec![]);
    let mut device = tether_core::testing::sample_devices("fake")[0].clone();
    device.platform = DevicePlatform::Android;
    device.kind = DeviceKind::Emulator;
    harness.backend.set_devices(vec![device]);
    harness.phone().set_ui_tree(
        UiElement::new("Application", Rect::new(0.0, 0.0, 402.0, 874.0)).children(vec![
            UiElement::new("TextField", Rect::new(20.0, 100.0, 300.0, 40.0))
                .label("Field")
                .value("old"),
        ]),
    );
    harness
        .text("fill", json!({"fields": [{"label": "Field", "text": "c"}]}))
        .await;
    let downs: Vec<HidKey> = harness
        .phone()
        .events()
        .iter()
        .filter_map(|event| match event {
            FakeEvent::Key(key, KeyPhase::Down) => Some(*key),
            _ => None,
        })
        .collect();
    assert_eq!(
        downs,
        vec![
            HidKey::LEFT_CONTROL,
            HidKey(0x04),
            HidKey::DELETE_BACKWARD,
            HidKey(0x06)
        ]
    );
}

#[tokio::test]
async fn fills_fields_in_order() {
    let h = Harness::new(vec![]);
    let size = Size::new(402.0, 874.0);
    h.phone().set_ui_tree(
        UiElement::new("Application", Rect::new(0.0, 0.0, size.width, size.height)).children(vec![
            UiElement::new("TextField", Rect::new(20.0, 100.0, 300.0, 40.0))
                .label("Email")
                .value("old@example.com"),
            UiElement::new("SecureTextField", Rect::new(20.0, 160.0, 300.0, 40.0))
                .label("Password")
                .value(""),
        ]),
    );
    let text = h
        .text(
            "fill",
            json!({"fields": [{"label": "Email", "text": "ab"}, {"label": "Password", "text": "c"}], "submit": true}),
        )
        .await;
    assert_eq!(
        text,
        "Filled \"Email\" with \"ab\".\nFilled \"Password\" with \"c\".\nPressed Return."
    );
    let events = h.phone().events();
    let taps: Vec<Point> = events
        .iter()
        .filter_map(|e| {
            if let FakeEvent::Touch(TouchPhase::Began, p) = e {
                Some(*p)
            } else {
                None
            }
        })
        .collect();
    assert_eq!(
        taps,
        vec![Point::new(170.0, 120.0), Point::new(170.0, 180.0)]
    );
    let downs: Vec<HidKey> = events
        .iter()
        .filter_map(|e| {
            if let FakeEvent::Key(k, KeyPhase::Down) = e {
                Some(*k)
            } else {
                None
            }
        })
        .collect();
    // Email had text: select all (command, a) and delete, then "ab"; Password was empty: "c"; then Return.
    assert_eq!(
        downs,
        vec![
            HidKey::LEFT_COMMAND,
            HidKey(0x04),
            HidKey::DELETE_BACKWARD,
            HidKey(0x04),
            HidKey(0x05),
            HidKey(0x06),
            HidKey::RETURN
        ]
    );

    let failure = h
        .call(
            "fill",
            json!({"fields": [{"label": "Password", "text": "x"}, {"label": "Name", "text": "y"}]}),
        )
        .await
        .unwrap_err();
    assert!(
        matches!(failure, ToolFailure::Failed(ref m) if m.starts_with("Could not fill field 2") && m.contains("Filled \"Password\"")),
        "{failure:?}"
    );
}

#[tokio::test]
async fn a_batch_stops_at_the_first_failure() {
    let h = Harness::new(vec![]);
    let output = h
        .call(
            "batch",
            json!({"steps": [
                {"tool": "tap", "arguments": {"label": "Sign In"}},
                {"tool": "tap", "arguments": {"label": "Nope"}},
                {"tool": "press_button", "arguments": {"button": "home"}},
            ]}),
        )
        .await
        .unwrap();
    assert!(output.is_error);
    let text = output.joined_text();
    assert!(
        text.starts_with(
            "Step 1 (tap): Tapped \"Sign In\" at (201, 295).\nStopped at step 2 of 3 (tap): "
        ),
        "{text}"
    );
    assert!(
        !h.phone()
            .events()
            .iter()
            .any(|e| matches!(e, FakeEvent::Button(_)))
    );
    let feed = h.feed.finished();
    let tools: Vec<&str> = feed.iter().map(|a| a.tool.as_str()).collect();
    assert_eq!(tools, vec!["batch", "tap", "tap"]);
    assert!(matches!(feed[0].outcome, ActivityOutcome::Failed(_)));
    assert_eq!(feed[0].summary, "Batch stopped at step 2 of 3");
    assert_eq!(feed[1].outcome, ActivityOutcome::Succeeded);
}

#[tokio::test]
async fn a_batch_returns_only_the_images_asked_for() {
    let h = Harness::new(vec![]);
    let output = h
        .call(
            "batch",
            json!({"steps": [
                {"tool": "screenshot"},
                {"tool": "tap", "arguments": {"x": 10, "y": 10}},
                {"tool": "screenshot"},
            ]}),
        )
        .await
        .unwrap();
    assert_eq!(image_count(&output), 1);
    assert!(matches!(output.content.last(), Some(Content::Image { .. })));
    assert!(
        output
            .joined_text()
            .starts_with("Ran all 3 steps.\nStep 1 (screenshot): Screen is")
    );

    let both = h
        .call("batch", json!({"steps": [{"tool": "screenshot", "include_image": true}, {"tool": "screenshot"}]}))
        .await
        .unwrap();
    assert_eq!(image_count(&both), 2);
}

#[tokio::test]
async fn a_batch_step_asks_for_approval() {
    let h = Harness::new(vec![Some(ApprovalDecision::Deny)]);
    let output = h
        .call(
            "batch",
            json!({"steps": [
                {"tool": "open_url", "arguments": {"url": "https://example.com"}},
                {"tool": "tap", "arguments": {"x": 1, "y": 1}},
            ]}),
        )
        .await
        .unwrap();
    assert!(output.is_error);
    assert_eq!(
        output.joined_text(),
        "Stopped at step 1 of 2 (open_url): The user declined to open https://example.com."
    );
    assert_eq!(h.feed.finished()[1].outcome, ActivityOutcome::Denied);
    assert!(h.phone().touches().is_empty());
}

#[tokio::test]
async fn a_batch_rejects_bad_steps_before_running_any() {
    let h = Harness::new(vec![]);
    for (steps, message) in [
        (
            json!([{"tool": "tap", "arguments": {"x": 1, "y": 1}}, {"tool": "warp"}]),
            "batch: step 2: unknown tool \"warp\".",
        ),
        (
            json!([{"tool": "batch", "arguments": {}}]),
            "batch: step 1: batch cannot run inside a batch.",
        ),
        (
            json!([{"tool": "tap", "arguments": {"x": 1, "y": 1, "device": "FAKE-IPHONE"}}]),
            "batch: step 1: give device once, for the whole batch, not in a step.",
        ),
    ] {
        assert_eq!(
            h.call("batch", json!({"steps": steps})).await.unwrap_err(),
            ToolFailure::Invalid(message.into())
        );
    }
    assert!(h.phone().touches().is_empty());
}

// MARK: Orientation

#[tokio::test]
async fn turned_devices_work_in_upright_coordinates() {
    let native = Size::new(402.0, 874.0);
    for orientation in DeviceOrientation::ALL {
        let h = Harness::new(vec![]);
        h.phone().set_orientation(orientation);
        let upright = orientation.upright_size(native);

        // tap: the agent's point maps back to native.
        let at = Point::new(30.0, 50.0);
        h.text("tap", json!({"x": at.x, "y": at.y})).await;
        let expected = orientation.native_point(at, native);
        assert_eq!(h.phone().touches()[0].1, expected, "{orientation:?}");

        // tap by label: the element's upright centre maps back to its native centre.
        h.phone().clear_events();
        h.text("tap", json!({"label": "Sign In"})).await;
        assert_eq!(
            h.phone().touches()[0].1,
            Point::new(201.0, 295.0),
            "{orientation:?}"
        );

        // describe_ui: frames are upright.
        let tree = h.text("describe_ui", json!({})).await;
        let sign_in = orientation.upright_rect(Rect::new(24.0, 270.0, 354.0, 50.0), native);
        let frame = tether_core::ui::format::frame(sign_in);
        assert!(
            tree.contains(&frame),
            "{orientation:?}: {frame} not in\n{tree}"
        );

        // screenshot: turned upright, sizes upright.
        let shot = h.call("screenshot", json!({})).await.unwrap();
        let requested = h.phone().events().into_iter().rev().find_map(|e| {
            if let FakeEvent::Screenshot(r) = e {
                Some(r)
            } else {
                None
            }
        });
        assert_eq!(
            requested.unwrap().quarter_turns,
            orientation.quarter_turns_to_upright()
        );
        let size = tether_core::ui::format::size(upright);
        assert!(
            shot.joined_text()
                .starts_with(&format!("Screen is {size} points")),
            "{orientation:?}: {}",
            shot.joined_text()
        );

        // A swipe path maps every point.
        h.phone().clear_events();
        h.text(
            "swipe",
            json!({"path": [{"x": 10, "y": 10}, {"x": 20, "y": 10}], "duration_ms": 20}),
        )
        .await;
        let touches = h.phone().touches();
        assert_eq!(
            touches.first().unwrap().1,
            orientation.native_point(Point::new(10.0, 10.0), native)
        );
        assert_eq!(
            touches.last().unwrap().1,
            orientation.native_point(Point::new(20.0, 10.0), native)
        );
    }
}
