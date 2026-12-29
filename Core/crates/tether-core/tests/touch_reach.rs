mod common;

use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use common::Harness;
use serde_json::{Value, json};
use tether_core::device::with_cancellation;
use tether_core::device_holds::fake::FakeDeviceHolds;
use tether_core::host::AgentClient;
use tether_core::model::{DeviceError, Point, Rect, TouchPhase, UiElement};
use tether_core::orientation::DeviceOrientation;
use tether_core::tools::{ToolFailure, ToolSession, reach};
use tokio_util::sync::CancellationToken;

fn screen(children: Vec<UiElement>) -> UiElement {
    UiElement::new("Application", Rect::new(0.0, 0.0, 402.0, 874.0)).children(children)
}

fn button() -> UiElement {
    UiElement::new("Button", Rect::new(10.0, 100.0, 100.0, 50.0))
        .label("Open")
        .identifier("open")
}

fn overlay() -> UiElement {
    UiElement::new("Button", Rect::new(0.0, 0.0, 402.0, 874.0)).label("Dismiss")
}

fn target() -> Value {
    json!({"role":"AXButton", "label":"Open", "identifier":"open", "frame":{"x":10,"y":100,"width":100,"height":50}})
}

async fn inspect(host: &Harness, targets: Value) -> Value {
    let text = host.text("describe_ui", json!({"reach":targets})).await;
    serde_json::from_str::<Value>(&text).unwrap()["results"].take()
}

async fn snapshot(host: &Harness) -> Value {
    let text = host
        .text("describe_ui", json!({"refs":true,"format":"json"}))
        .await;
    serde_json::from_str(&text).unwrap()
}

#[tokio::test]
async fn mixed_checks_keep_order_without_replacing_the_ref_baseline_or_touching() {
    let host = Harness::new(vec![]);
    let phone = host.phone();
    let mut outside = button();
    outside.frame.y = 900.0;
    phone.set_ui_tree(screen(vec![button(), outside]));
    phone.set_hit_test(|_| Ok(Some(button())));
    let refs = snapshot(&host).await;
    let mut moved = target();
    moved["frame"]["x"] = json!(20);
    let mut offscreen = target();
    offscreen["frame"]["y"] = json!(900);
    let mut renamed = target();
    renamed["label"] = json!("Replaced");
    let rows = inspect(&host, json!([moved, target(), offscreen, renamed])).await;
    assert_eq!(rows[0], json!({"state":"missing","candidates":2}));
    assert_eq!(rows[1]["state"], "reachable");
    assert_eq!(rows[1]["atCentre"], true);
    assert_eq!(rows[1]["point"], json!([60.0, 125.0]));
    assert_eq!(rows[2]["state"], "offscreen");
    assert_eq!(rows[3]["state"], "missing");
    assert!(phone.touches().is_empty());
    assert_eq!(snapshot(&host).await, refs);
    phone.set_ui_tree(screen(vec![button(), button()]));
    assert_eq!(
        inspect(&host, json!([target()])).await[0],
        json!({"state":"missing","candidates":2})
    );
}

#[tokio::test]
async fn a_centre_check_does_not_substitute_an_uncovered_corner_or_send_input() {
    let host = Harness::new(vec![]);
    let phone = host.phone();
    phone.set_ui_tree(screen(vec![button()]));
    let probes = Arc::new(AtomicUsize::new(0));
    let seen = probes.clone();
    phone.set_hit_test(move |point| {
        seen.fetch_add(1, Ordering::SeqCst);
        Ok(Some(if point == button().center() {
            overlay()
        } else {
            button()
        }))
    });
    let mut centre = target();
    centre["centreOnly"] = json!(true);
    let results = inspect(&host, json!([centre, target()])).await;
    assert_eq!(results[0]["state"], "occluded");
    assert_eq!(results[1]["atCentre"], false);
    assert_eq!(probes.load(Ordering::SeqCst), 3);
    assert!(phone.touches().is_empty());
    assert_eq!(snapshot(&host).await["scrollSearch"], true);
}

#[tokio::test]
async fn a_clipped_centre_is_not_probed_even_when_a_corner_is_visible() {
    let host = Harness::new(vec![]);
    let phone = host.phone();
    let viewport = Rect::new(75.0, 90.0, 80.0, 100.0);
    phone.set_ui_tree(screen(vec![
        UiElement::new("ScrollArea", viewport).children(vec![button()]),
    ]));
    phone.set_hit_test(|_| panic!("probed outside the scroll area"));
    let mut centre = target();
    centre["centreOnly"] = json!(true);
    assert_eq!(
        inspect(&host, json!([centre])).await[0]["state"],
        "offscreen"
    );
    let clip = Rect::new(55.0, 90.0, 40.0, 100.0);
    phone.set_ui_tree(screen(vec![
        UiElement::new("ScrollArea", clip).children(vec![button()]),
    ]));
    let tree = snapshot(&host).await;
    let row = tree["elements"]
        .as_array()
        .unwrap()
        .iter()
        .find(|row| row["identifier"] == "open")
        .unwrap();
    assert_eq!(
        row["visibleFrame"],
        json!({"x":55.0,"y":100.0,"width":40.0,"height":50.0})
    );
}

#[tokio::test]
async fn clip_to_scroll_view_and_never_probe_outside_it() {
    let host = Harness::new(vec![]);
    let viewport = Rect::new(75.0, 90.0, 80.0, 100.0);
    host.phone().set_ui_tree(screen(vec![
        UiElement::new("ScrollView", viewport).children(vec![button()]),
    ]));
    host.phone().set_hit_test(move |point| {
        assert!(viewport.contains(point));
        Ok(Some(button()))
    });
    let rows = inspect(&host, json!([target()])).await;
    assert_eq!(rows[0]["point"], json!([92.5, 125.0]));
    assert_eq!(rows[0]["atCentre"], false);
    assert_eq!(rows[0]["frame"]["width"], 35.0);
}

#[tokio::test]
async fn verified_taps_use_the_alternate_point_for_all_four_orientations() {
    for orientation in [
        DeviceOrientation::Portrait,
        DeviceOrientation::LandscapeLeft,
        DeviceOrientation::LandscapeRight,
        DeviceOrientation::PortraitUpsideDown,
    ] {
        let host = Harness::new(vec![]);
        let phone = host.phone();
        phone.set_orientation(orientation);
        phone.set_ui_tree(screen(vec![button()]));
        phone.set_hit_test(|point| {
            Ok(Some(if point == button().center() {
                overlay()
            } else {
                button()
            }))
        });
        let tree = snapshot(&host).await;
        let mut requested = target();
        requested["frame"] = tree["elements"][0]["frame"].clone();
        let rows = inspect(&host, json!([requested])).await;
        assert_eq!(rows[0]["atCentre"], false);
        let result = host
            .text("tap", json!({"ref":tree["elements"][0]["ref"]}))
            .await;
        let point = &reach::receipt(&result).unwrap()["point"];
        assert_eq!(*point, rows[0]["point"]);
        let native = orientation.native_point(
            Point::new(point[0].as_f64().unwrap(), point[1].as_f64().unwrap()),
            screen(vec![]).frame.size(),
        );
        assert_eq!(
            phone.touches(),
            [(TouchPhase::Began, native), (TouchPhase::Ended, native)]
        );
        assert_ne!(native, button().center());
    }
}

#[tokio::test]
async fn no_gesture_goes_to_a_blocker_even_if_the_role_and_frame_match() {
    let host = Harness::new(vec![]);
    let phone = host.phone();
    phone.set_ui_tree(screen(vec![button()]));
    phone.set_hit_test(|_| Ok(Some(button().identifier("different"))));
    snapshot(&host).await;
    let rows = inspect(&host, json!([target()])).await;
    assert_eq!(rows[0], json!({"state":"occluded","by":"Button"}));
    for (tool, args) in [
        ("tap", json!({"ref":"@e1"})),
        ("double_tap", json!({"label":"Open"})),
        ("long_press", json!({"identifier":"open"})),
        ("pinch", json!({"ref":"@e1","scale":2})),
    ] {
        assert_eq!(
            host.call(tool, args).await.unwrap_err().to_string(),
            reach::COVERED
        );
    }
    assert!(phone.touches().is_empty());
    assert!(
        !host
            .text("tap", json!({"x":42,"y":27}))
            .await
            .contains("verified")
    );
    assert_eq!(phone.touches().len(), 2);
}

#[tokio::test]
async fn a_control_can_receive_hits_on_its_caption_but_not_a_nested_button() {
    let host = Harness::new(vec![]);
    let child = UiElement::new("StaticText", button().frame).label("Caption");
    let inner = button().identifier("nested");
    host.phone().set_ui_tree(screen(vec![
        button().children(vec![child.clone(), inner.clone()]),
    ]));
    host.phone().set_hit_test(move |_| Ok(Some(child.clone())));
    assert_eq!(
        inspect(&host, json!([target()])).await[0]["state"],
        "reachable"
    );
    host.phone().set_hit_test(move |_| Ok(Some(inner.clone())));
    assert_eq!(
        inspect(&host, json!([target()])).await[0]["state"],
        "occluded"
    );
}

#[tokio::test]
async fn guarded_taps_require_the_exact_state_even_during_the_final_hit_test() {
    let host = Harness::new(vec![]);
    let phone = host.phone();
    let switch = |state| {
        UiElement::new("Switch", Rect::new(10., 100., 100., 50.))
            .identifier("quiet")
            .value(if state { "1" } else { "0" })
    };
    phone.set_ui_tree(screen(vec![switch(false)]));
    let ui = snapshot(&host).await;
    assert_eq!(ui["checkedTap"], true);
    let reference = &ui["elements"][0]["ref"];
    for args in [
        json!({"ref":reference, "if_checked":null}),
        json!({"ref":"@e0", "if_checked":false}),
        json!({"ref":"@e01", "if_checked":false}),
        json!({"ref":reference, "if_checked":"false"}),
        json!({"ref":reference, "if_checked":false, "at":[0.5,0.5]}),
        json!({"x":20, "y":105, "if_checked":false}),
        json!({"identifier":"quiet", "if_checked":false}),
    ] {
        assert!(host.call("tap", args).await.is_err());
    }
    let tap = || host.call("tap", json!({"ref":reference, "if_checked":false}));
    // An ordinary by-ref tap has a fallback on hosts without hit tests. A switch does not.
    assert_eq!(tap().await.unwrap_err().to_string(), reach::STATE_CHANGED);
    phone.set_hit_test(|_| Ok(Some(overlay())));
    assert_eq!(tap().await.unwrap_err().to_string(), reach::COVERED);
    phone.set_ui_tree(screen(vec![switch(true)]));
    assert_eq!(tap().await.unwrap_err().to_string(), reach::STATE_CHANGED);
    phone.set_ui_tree(screen(vec![switch(false)]));
    let updating = phone.clone();
    phone.set_hit_test(move |_| {
        updating.set_ui_tree(screen(vec![switch(true)]));
        Ok(Some(switch(false)))
    });
    assert_eq!(tap().await.unwrap_err().to_string(), reach::STATE_CHANGED);
    // Both snapshots still say off, but the hit itself can already report on.
    for changed_at in [0, 1] {
        phone.set_ui_tree(screen(vec![switch(false)]));
        let calls = AtomicUsize::new(0);
        phone.set_hit_test(move |_| {
            Ok(Some(switch(
                calls.fetch_add(1, Ordering::SeqCst) == changed_at,
            )))
        });
        assert_eq!(tap().await.unwrap_err().to_string(), reach::STATE_CHANGED);
    }
    assert!(phone.touches().is_empty());
    phone.set_hit_test(move |_| Ok(Some(switch(false))));
    tap().await.unwrap();
    assert_eq!(phone.touches().len(), 2);
}

#[tokio::test]
async fn refs_that_became_disabled_are_not_touched_even_without_hit_testing() {
    let host = Harness::new(vec![]);
    let phone = host.phone();
    phone.set_ui_tree(screen(vec![button()]));
    let refs = snapshot(&host).await;
    phone.set_ui_tree(screen(vec![button().disabled()]));
    let error = host
        .call("tap", json!({"ref":refs["elements"][0]["ref"]}))
        .await
        .unwrap_err();
    assert_eq!(error.to_string(), reach::DISABLED);
    assert!(phone.touches().is_empty());
}

#[tokio::test]
async fn unsupported_can_fall_back_but_inconclusive_failed_and_disabled_cannot() {
    let host = Harness::new(vec![]);
    let phone = host.phone();
    phone.set_ui_tree(screen(vec![button()]));
    snapshot(&host).await;
    let args = json!({"ref":"@e1"});
    assert_eq!(
        inspect(&host, json!([target()])).await[0]["state"],
        "unknown"
    );
    assert!(reach::receipt(&host.text("tap", args.clone()).await).is_none());
    assert_eq!(phone.touches().len(), 2);
    phone.clear_events();
    phone.set_hit_test(|_| Ok(None));
    assert_eq!(
        inspect(&host, json!([target()])).await[0]["state"],
        "unknown"
    );
    assert_eq!(
        host.call("tap", args.clone())
            .await
            .unwrap_err()
            .to_string(),
        reach::UNSTABLE
    );
    phone.set_hit_test(|_| Err(DeviceError::OperationFailed("read failed".into())));
    assert!(host.call("tap", args.clone()).await.is_err());
    phone.set_hit_test(|_| Ok(Some(button().disabled())));
    phone.set_ui_tree(screen(vec![button().disabled()]));
    assert_eq!(
        host.call("tap", args).await.unwrap_err().to_string(),
        reach::DISABLED
    );
    assert!(phone.touches().is_empty());
}

#[tokio::test]
async fn a_different_landing_point_on_the_second_read_prevents_every_element_gesture() {
    for (tool, args) in [
        ("tap", json!({"ref":"@e1"})),
        ("double_tap", json!({"ref":"@e1"})),
        ("long_press", json!({"ref":"@e1"})),
        ("pinch", json!({"ref":"@e1","scale":2})),
    ] {
        let host = Harness::new(vec![]);
        let phone = host.phone();
        phone.set_ui_tree(screen(vec![button()]));
        snapshot(&host).await;
        let probes = Arc::new(AtomicUsize::new(0));
        let counter = probes.clone();
        phone.set_hit_test(move |point| {
            let first = counter.fetch_add(1, Ordering::SeqCst) == 0;
            Ok(Some(if first || point != button().center() {
                button()
            } else {
                overlay()
            }))
        });
        assert_eq!(
            host.call(tool, args).await.unwrap_err().to_string(),
            reach::UNSTABLE
        );
        assert_eq!(probes.load(Ordering::SeqCst), 3);
        assert!(phone.touches().is_empty());
    }
}

#[tokio::test]
async fn a_replacement_or_ambiguous_second_tree_is_not_the_original_button() {
    for (children, expected) in [
        (vec![], reach::UNSTABLE),
        (vec![button().label("Cancel")], reach::UNSTABLE),
        (vec![button(), button()], reach::UNSTABLE),
        (vec![button().disabled()], reach::DISABLED),
    ] {
        let host = Harness::new(vec![]);
        let phone = host.phone();
        phone.set_ui_tree(screen(vec![button()]));
        snapshot(&host).await;
        phone.show_ui_trees_first(vec![screen(vec![button()])]);
        phone.set_ui_tree(screen(children));
        phone.set_hit_test(|_| Ok(Some(button())));
        let result = host.call("tap", json!({"ref":"@e1"})).await;
        assert_eq!(result.unwrap_err().to_string(), expected);
        assert!(phone.touches().is_empty());
    }
}

#[tokio::test]
async fn a_lost_hit_channel_after_the_first_confirmation_cannot_downgrade_to_unchecked() {
    for covered in [true, false] {
        let host = Harness::new(vec![]);
        let phone = host.phone();
        phone.set_ui_tree(screen(vec![button()]));
        snapshot(&host).await;
        let probes = AtomicUsize::new(0);
        phone.set_hit_test(move |_| {
            if probes.fetch_add(1, Ordering::SeqCst) == 0 {
                Ok(Some(button()))
            } else if covered {
                Ok(Some(overlay()))
            } else {
                Err(DeviceError::Unsupported("touch checks".into()))
            }
        });
        let result = host.call("tap", json!({"ref":"@e1"})).await;
        assert_eq!(
            result.unwrap_err().to_string(),
            if covered {
                reach::COVERED
            } else {
                reach::UNSTABLE
            }
        );
        assert!(phone.touches().is_empty());
    }
}

#[tokio::test]
async fn only_an_exact_refusal_for_the_requested_ref_is_safe_to_retry() {
    let host = Harness::new(vec![]);
    let phone = host.phone();
    phone.set_ui_tree(screen(vec![button()]));
    snapshot(&host).await;
    phone.set_ui_tree(screen(vec![]));
    let message = host
        .call("tap", json!({"ref":"@e1"}))
        .await
        .unwrap_err()
        .to_string();
    assert_eq!(
        reach::target_refusal(&message, Some("@e1")),
        Some(reach::UNSTABLE)
    );
    assert_eq!(reach::target_refusal(&message, Some("@e2")), None);
    assert_eq!(reach::target_refusal(&message, None), None);
    assert_eq!(
        reach::target_refusal(&format!("{message} extra"), Some("@e1")),
        None
    );
    assert!(phone.touches().is_empty());
}

#[tokio::test]
async fn moved_refs_are_touched_where_they_rest_and_cancellation_prevents_dispatch() {
    let host = Harness::new(vec![]);
    let phone = host.phone();
    phone.set_ui_tree(screen(vec![button()]));
    snapshot(&host).await;
    let mut moved = button();
    moved.frame.x += 10.0;
    phone.set_ui_tree(screen(vec![moved.clone()]));
    phone.set_hit_test(move |_| Ok(Some(moved.clone())));
    let text = host.text("tap", json!({"ref":"@e1"})).await;
    assert_eq!(
        reach::receipt(&text).unwrap()["point"],
        json!([70.0, 125.0])
    );
    assert_eq!(phone.touches().len(), 2);
    phone.clear_events();
    phone.set_ui_tree(screen(vec![button()]));
    snapshot(&host).await;
    let cancel = CancellationToken::new();
    let stop = cancel.clone();
    phone.set_hit_test(move |_| {
        stop.cancel();
        Ok(Some(button()))
    });
    let outcome = with_cancellation(cancel, host.call("tap", json!({"ref":"@e1"}))).await;
    assert_eq!(outcome.unwrap_err(), ToolFailure::Cancelled);
    assert!(phone.touches().is_empty());
}

#[tokio::test]
async fn a_new_holder_during_verification_prevents_touch_dispatch() {
    let host = Harness::new(vec![]);
    let lease = Arc::new(FakeDeviceHolds::default());
    let device = "FAKE-IPHONE";
    let session = ToolSession::new(host.host.clone(), AgentClient::new("Fleet agent"))
        .pin_virtual_device(device.into(), lease.clone());
    host.phone().set_ui_tree(screen(vec![button()]));
    host.phone().set_hit_test(move |_| {
        lease.hold_for_person(device);
        Ok(Some(button()))
    });
    let args = json!({"device":device,"label":"Open"});
    assert!(matches!(
        session.call("tap", args.as_object().unwrap()).await,
        Err(ToolFailure::Denied(_))
    ));
    assert!(host.phone().touches().is_empty());
}

#[tokio::test]
async fn invalid_and_oversized_queries_are_rejected_before_a_probe() {
    let host = Harness::new(vec![]);
    host.phone().set_ui_tree(screen(vec![button()]));
    let probes = Arc::new(AtomicUsize::default());
    let counter = probes.clone();
    host.phone().set_hit_test(move |_| {
        counter.fetch_add(1, Ordering::Relaxed);
        Ok(Some(button()))
    });
    let mut zero = target();
    zero["frame"]["width"] = json!(0);
    let mut giant = target();
    giant["frame"]["x"] = json!(1e100);
    let mut anonymous = target();
    anonymous["label"] = json!(" ");
    anonymous["identifier"] = Value::Null;
    for args in [
        json!({"reach":[]}),
        json!({"reach":vec![target();65]}),
        json!({"reach":[target()],"refs":true}),
        json!({"reach":[zero]}),
        json!({"reach":[giant]}),
        json!({"reach":[anonymous]}),
        json!({"reach":[{"role":"Button"}]}),
    ] {
        assert!(matches!(
            host.call("describe_ui", args).await,
            Err(ToolFailure::Invalid(_))
        ));
    }
    assert!(
        host.call("pinch", json!({"ref":"@e1","x":1,"y":2,"scale":2}))
            .await
            .is_err()
    );
    assert_eq!(probes.load(Ordering::Relaxed), 0);
    assert_eq!(
        inspect(&host, json!(vec![target(); 64]))
            .await
            .as_array()
            .unwrap()
            .len(),
        64
    );
    assert_eq!(probes.load(Ordering::Relaxed), 64);
}

/// The reason a person or agent elsewhere on the network gets for a failed call.
async fn remote_reason(host: &Harness, tool: &str, arguments: Value) -> (String, Option<String>) {
    let message = host
        .call(tool, arguments.clone())
        .await
        .unwrap_err()
        .to_string();
    let reason = reach::remote_reason(&message, arguments.as_object().unwrap());
    (message, reason)
}

#[tokio::test]
async fn a_remote_failure_names_the_cause_and_only_the_requested_target() {
    let host = Harness::new(vec![]);
    let phone = host.phone();
    let mut other = button().label("Open private note").identifier("note");
    other.frame.y = 300.0;
    let mut below = button().label("Later").identifier("later");
    below.frame.y = 900.0;
    phone.set_ui_tree(screen(vec![
        button().label("Open public note"),
        other,
        below,
    ]));

    let (_, reason) = remote_reason(&host, "tap", json!({"label":"Send"})).await;
    let reason = reason.unwrap();
    assert!(reason.starts_with("No element with label \"Send\" is on screen."));

    let (message, reason) = remote_reason(&host, "tap", json!({"label":"Open"})).await;
    let reason = reason.unwrap();
    assert!(message.contains("private") && !reason.contains("private"));
    assert!(reason.starts_with("More than one element has label \"Open\"."));

    let (_, reason) = remote_reason(&host, "tap", json!({"identifier":"later"})).await;
    assert!(reason.unwrap().contains("is off screen. Scroll"));

    let (_, reason) = remote_reason(&host, "tap", json!({"ref":"@e9"})).await;
    assert!(reason.unwrap().starts_with("unknown_ref: "));
    assert!(phone.touches().is_empty());
}

#[test]
fn a_remote_failure_never_repeats_what_the_mac_reported() {
    let none = serde_json::Map::new();
    for (error, start) in [
        (
            DeviceError::TimedOut("/Users/someone/secret".into()),
            "The device did not answer in time.",
        ),
        (
            DeviceError::NotBooted("Someone's phone".into()),
            "The device is not running.",
        ),
        (
            DeviceError::Unsupported("reading /Users/someone".into()),
            "This device does not support that operation.",
        ),
    ] {
        let reason = reach::remote_reason(&error.to_string(), &none).unwrap();
        assert!(reason.starts_with(start));
        assert!(!reason.to_lowercase().contains("someone"));
    }
    for (operation, path) in [
        ("touch input", "touch"),
        ("touch input (choose Set Up Control… in Tether)", "touch"),
        ("multi-touch input on this Xcode", "multi-touch"),
        ("keyboard input", "keyboard"),
    ] {
        let message = DeviceError::Unsupported(operation.into()).to_string();
        let input = reach::missing_input(&message).unwrap();
        assert_eq!(input.path, path);
        assert!(input.sentence.ends_with("Nothing was sent."));
        assert_eq!(
            reach::remote_reason(&message, &none).as_deref(),
            Some(input.sentence)
        );
        // Words around it mean that the call had done something already.
        assert_eq!(reach::missing_input(&format!("Tapped. {message}")), None);
    }
    for other in ["touch inputs", "folding", "the keyboard action"] {
        let message = DeviceError::Unsupported(other.into()).to_string();
        assert_eq!(reach::missing_input(&message), None);
    }
    for private in [
        "Could not write /Users/someone/file.",
        "No element with label \"Balance 100\" is on screen.",
        "stderr: Timed out waiting for something.",
    ] {
        assert_eq!(reach::remote_reason(private, &none), None);
    }
}
