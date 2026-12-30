mod common;

use common::Harness;
use serde_json::json;
use tether_core::model::{Point, Rect, TouchPhase, UiElement};

fn screen(children: Vec<UiElement>) -> UiElement {
    UiElement::new("Application", Rect::new(0.0, 0.0, 402.0, 874.0)).children(children)
}

fn slider() -> UiElement {
    UiElement::new("Slider", Rect::new(20.0, 100.0, 200.0, 40.0))
        .label("Volume")
        .identifier("volume")
}

fn begins(host: &Harness) -> Vec<Point> {
    host.phone()
        .touches()
        .into_iter()
        .filter_map(|(phase, point)| (phase == TouchPhase::Began).then_some(point))
        .collect()
}

fn close(a: Point, b: Point) -> bool {
    (a.x - b.x).abs() < 1.0 && (a.y - b.y).abs() < 1.0
}

#[tokio::test(start_paused = true)]
async fn a_selector_with_a_place_touches_that_place_and_not_the_centre() {
    for tool in ["tap", "double_tap", "long_press"] {
        let host = Harness::new(vec![]);
        let phone = host.phone();
        phone.set_ui_tree(screen(vec![slider()]));
        host.text(tool, json!({"label": "Volume", "at": [0.9, 0.5]}))
            .await;
        let touched = begins(&host);
        assert!(!touched.is_empty(), "{tool}");
        for point in touched {
            assert!(close(point, Point::new(200.0, 120.0)), "{tool}: {point:?}");
        }
    }
}

#[tokio::test]
async fn one_is_a_place_inside_the_element_at_all_four_corners() {
    for (at, expected) in [
        ([0.0, 0.0], Point::new(20.0, 100.0)),
        ([1.0, 0.0], Point::new(220.0, 100.0)),
        ([0.0, 1.0], Point::new(20.0, 140.0)),
        ([1.0, 1.0], Point::new(220.0, 140.0)),
    ] {
        let host = Harness::new(vec![]);
        host.phone().set_ui_tree(screen(vec![slider()]));
        host.text("tap", json!({"identifier": "volume", "at": at}))
            .await;
        let touched = begins(&host);
        assert_eq!(touched.len(), 1, "{at:?}");
        assert!(close(touched[0], expected), "{at:?}: {:?}", touched[0]);
        assert!(slider().frame.contains(touched[0]), "{at:?}");
    }
}

#[tokio::test]
async fn a_place_in_the_part_cut_off_by_a_list_is_refused_without_a_touch() {
    let host = Harness::new(vec![]);
    let phone = host.phone();
    let list = Rect::new(0.0, 0.0, 120.0, 874.0);
    phone.set_ui_tree(screen(vec![
        UiElement::new("ScrollArea", list).children(vec![slider()]),
    ]));
    let failure = host
        .call("tap", json!({"label": "Volume", "at": [0.9, 0.5]}))
        .await
        .map(|output| output.joined_text())
        .unwrap_err()
        .to_string();
    assert!(failure.contains("outside the visible part"), "{failure}");
    assert!(phone.touches().is_empty());
    host.text("tap", json!({"label": "Volume", "at": [0.1, 0.5]}))
        .await;
    assert_eq!(begins(&host).len(), 1);
}

#[tokio::test]
async fn clipped_right_and_bottom_edges_are_outside_the_touch_area() {
    let host = Harness::new(vec![]);
    host.phone().set_ui_tree(screen(vec![
        UiElement::new("ScrollArea", Rect::new(0.0, 0.0, 120.0, 120.0)).children(vec![slider()]),
    ]));
    for at in [[0.5, 0.25], [0.25, 0.5]] {
        let result = host
            .call("tap", json!({"identifier":"volume","at":at}))
            .await;
        assert!(
            result
                .unwrap_err()
                .to_string()
                .contains("outside the visible part")
        );
    }
    assert!(begins(&host).is_empty());
    host.text("tap", json!({"identifier":"volume","at":[0.49,0.49]}))
        .await;
    let points = begins(&host);
    assert_eq!(points.len(), 1);
    assert!(close(points[0], Point::new(118.0, 119.6)));
}

#[tokio::test]
async fn a_covered_place_is_refused_as_a_covered_centre_is() {
    let host = Harness::new(vec![]);
    let phone = host.phone();
    phone.set_ui_tree(screen(vec![slider()]));
    phone.set_hit_test(|point| {
        Ok(Some(if point.x > 150.0 {
            UiElement::new("Button", Rect::new(150.0, 0.0, 252.0, 874.0)).label("Cover")
        } else {
            slider()
        }))
    });
    let failure = host
        .call("tap", json!({"label": "Volume", "at": [0.9, 0.5]}))
        .await
        .map(|output| output.joined_text())
        .unwrap_err()
        .to_string();
    assert!(
        failure.contains("covered") || failure.contains("Covered"),
        "{failure}"
    );
    assert!(phone.touches().is_empty());
    host.text("tap", json!({"label": "Volume", "at": [0.2, 0.5]}))
        .await;
    assert_eq!(begins(&host).len(), 1);
}

#[tokio::test]
async fn a_place_needs_an_element_and_stays_between_zero_and_one() {
    let host = Harness::new(vec![]);
    host.phone().set_ui_tree(screen(vec![slider()]));
    for arguments in [
        json!({"x": 10, "y": 10, "at": [0.5, 0.5]}),
        json!({"label": "Volume", "at": [1.5, 0.5]}),
        json!({"label": "Volume", "at": [0.5]}),
        json!({"label": "Volume", "at": "middle"}),
    ] {
        let result: Result<_, _> = host.call("tap", arguments.clone()).await;
        let text = match result {
            Ok(output) => output.joined_text(),
            Err(failure) => failure.to_string(),
        };
        assert!(text.contains("at"), "{arguments}: {text}");
        assert!(host.phone().touches().is_empty(), "{arguments}");
    }
    // Other tools that name an element take no place in it, and say so instead of using it.
    for (tool, arguments) in [
        (
            "pinch",
            json!({"label": "Volume", "at": [0.9, 0.5], "scale": 2}),
        ),
        (
            "set_slider",
            json!({"label": "Volume", "at": [0.9, 0.5], "value": 50}),
        ),
        (
            "tap",
            json!({"intent": "raise the volume", "at": [0.9, 0.5]}),
        ),
    ] {
        let failure = host.call(tool, arguments).await.expect_err(tool);
        assert!(
            failure.to_string().contains("at") || failure.to_string().contains("target"),
            "{failure}"
        );
        assert!(host.phone().touches().is_empty(), "{tool}");
    }
}
