//! `scroll` with `until`: drags without momentum, sized to the viewport, toward a target the
//! tree already places or page by page with overlap, stopping at the end of the content.
mod common;

use common::Harness;
use serde_json::json;
use tether_core::model::{Point, Rect, TouchPhase, UiElement};
use tether_core::testing::FakeScroll;
use tether_core::tools::ToolFailure;

const ROW: f64 = 50.0;
/// The list's viewport: y 100 to 800.
const TOP: f64 = 100.0;
const HEIGHT: f64 = 700.0;

/// A list of `rows` rows of 50 points. `eager` lists put every row in the tree, as a stack that
/// is not lazy does; the others only the rows in or next to the viewport, as a table does.
fn list(rows: usize, eager: bool, extra: Vec<UiElement>) -> FakeScroll {
    let max = rows as f64 * ROW - HEIGHT;
    FakeScroll::new(max, move |offset| {
        let cells = (0..rows)
            .map(|n| (n, TOP + n as f64 * ROW - offset))
            .filter(|(_, y)| eager || (*y > TOP - 2.0 * ROW && *y < TOP + HEIGHT + ROW))
            .map(|(n, y)| {
                UiElement::new("Cell", Rect::new(0., y, 402., ROW)).label(format!("Row {n}"))
            })
            .collect();
        UiElement::new("Application", Rect::new(0., 0., 402., 874.)).children(
            std::iter::once(
                UiElement::new("Table", Rect::new(0., TOP, 402., HEIGHT))
                    .identifier("rows")
                    .children(cells),
            )
            .chain(extra.clone())
            .collect(),
        )
    })
}

/// Each drag as (start, end).
fn drags(h: &Harness) -> Vec<(Point, Point)> {
    let mut out = Vec::new();
    let mut start = None;
    for (phase, at) in h.phone().touches() {
        match phase {
            TouchPhase::Began => start = Some(at),
            TouchPhase::Ended => out.push((start.take().unwrap(), at)),
            _ => {}
        }
    }
    out
}

fn visible_row(h: &Harness, n: usize) -> bool {
    let offset = h.phone().scroll_offset().unwrap();
    let center = TOP + n as f64 * ROW - offset + ROW / 2.0;
    (TOP..TOP + HEIGHT).contains(&center)
}

#[tokio::test(start_paused = true)]
async fn pages_with_overlap_and_without_momentum_until_the_row_is_in_view() {
    let h = Harness::new(vec![]);
    h.phone().set_scroll(list(200, false, vec![]));
    let text = h
        .text(
            "scroll",
            json!({"direction":"down","until":"Row 60","max_passes":20}),
        )
        .await;
    assert!(
        text.contains("Row 60") && text.contains("visible after"),
        "{text}"
    );
    assert!(visible_row(&h, 60));
    let made = drags(&h);
    let travel: f64 = made.iter().map(|(from, to)| from.y - to.y).sum();
    // Every drag moved the content by exactly the finger's travel: no momentum.
    assert_eq!(h.phone().scroll_offset().unwrap(), travel);
    for (from, to) in &made {
        assert!(from.y - to.y <= HEIGHT * 0.75 + 0.01, "{from:?} → {to:?}");
        assert!(from.y <= 800.0 && to.y >= 100.0);
        assert_eq!(from.x, to.x);
    }
    // 60 rows of 50 points, less the viewport, in drags of at most 525 points.
    assert_eq!(made.len(), 5);
}

#[tokio::test(start_paused = true)]
async fn a_target_already_in_the_tree_below_is_brought_to_the_middle_in_one_drag() {
    let h = Harness::new(vec![]);
    h.phone().set_scroll(list(200, true, vec![]));
    let text = h
        .text("scroll", json!({"direction":"down","until":"Row 18"}))
        .await;
    assert!(text.contains("after 1 drag."), "{text}");
    let offset = h.phone().scroll_offset().unwrap();
    let center = TOP + 18.0 * ROW - offset + ROW / 2.0;
    assert!((center - (TOP + HEIGHT / 2.0)).abs() < 1.0, "{center}");
}

#[tokio::test(start_paused = true)]
async fn a_target_above_is_scrolled_back_to_whatever_direction_was_given() {
    let h = Harness::new(vec![]);
    let mut scroll = list(200, true, vec![]);
    scroll.offset = 2000.0;
    h.phone().set_scroll(scroll);
    let text = h
        .text("scroll", json!({"direction":"down","until":"Row 25"}))
        .await;
    assert!(text.contains("visible"), "{text}");
    assert!(visible_row(&h, 25));
    assert!(drags(&h).iter().all(|(from, to)| to.y > from.y));
}

#[tokio::test(start_paused = true)]
async fn a_target_above_that_is_not_in_the_tree_is_paged_back_to() {
    let h = Harness::new(vec![]);
    let mut scroll = list(200, false, vec![]);
    scroll.offset = 3000.0;
    h.phone().set_scroll(scroll);
    h.text("scroll", json!({"direction":"up","until":"Row 30"}))
        .await;
    assert!(visible_row(&h, 30));
}

#[tokio::test(start_paused = true)]
async fn the_end_of_the_content_stops_the_search_and_says_which_end() {
    let h = Harness::new(vec![]);
    h.phone().set_scroll(list(40, false, vec![]));
    let error = h
        .call(
            "scroll",
            json!({"direction":"down","until":"Row 99","max_passes":20}),
        )
        .await
        .unwrap_err();
    let ToolFailure::Failed(message) = error else {
        panic!()
    };
    assert!(message.contains("reached its bottom"), "{message}");
    // 1300 points of content beyond the viewport: three drags, then one that moved nothing and a
    // shorter one to make sure.
    assert_eq!(drags(&h).len(), 5);

    let h = Harness::new(vec![]);
    h.phone().set_scroll(list(40, false, vec![]));
    let message = h
        .call("scroll", json!({"direction":"up","until":"Row 99"}))
        .await
        .unwrap_err()
        .to_string();
    assert!(
        message.contains("did not move when dragged from 3 places") && message.contains("top"),
        "{message}"
    );
}

#[tokio::test(start_paused = true)]
async fn a_drag_that_lands_on_something_that_does_not_scroll_is_retried_in_another_lane() {
    let h = Harness::new(vec![]);
    let mut scroll = list(200, false, vec![]);
    scroll.dead_zone = Some(Rect::new(150., 0., 100., 874.));
    h.phone().set_scroll(scroll);
    h.text("scroll", json!({"direction":"down","until":"Row 30"}))
        .await;
    assert!(visible_row(&h, 30));
    let made = drags(&h);
    // The first drag, and a shorter one in the same lane, then another lane.
    assert!((150.0..250.0).contains(&made[0].0.x));
    assert!((150.0..250.0).contains(&made[1].0.x));
    assert!(made[2..].iter().all(|(from, _)| from.x < 150.0));
}

#[tokio::test(start_paused = true)]
async fn a_lane_over_a_control_that_takes_drags_is_avoided() {
    let h = Harness::new(vec![]);
    let slider = UiElement::new("Slider", Rect::new(150., 700., 102., 120.)).label("Volume");
    h.phone().set_scroll(list(200, false, vec![slider]));
    h.text("scroll", json!({"direction":"down","until":"Row 20"}))
        .await;
    assert!(visible_row(&h, 20));
    let made = drags(&h);
    let covered = Rect::new(150., 700., 102., 120.);
    assert!(
        made.iter().all(|(from, _)| !covered.contains(*from)),
        "{made:?}"
    );
}

#[tokio::test(start_paused = true)]
async fn a_container_that_overshoots_is_brought_back_and_the_right_row_is_found() {
    let h = Harness::new(vec![]);
    let mut scroll = list(200, false, vec![]);
    scroll.gain = 1.6;
    h.phone().set_scroll(scroll);
    h.text(
        "scroll",
        json!({"direction":"down","until":"Row 70","max_passes":30}),
    )
    .await;
    assert!(visible_row(&h, 70));
    // A drag that moved the content more than a viewport was followed by one back.
    let made = drags(&h);
    assert!(made.iter().any(|(from, to)| to.y > from.y), "{made:?}");
}

#[tokio::test(start_paused = true)]
async fn a_covered_container_and_max_passes_stop_the_search() {
    let h = Harness::new(vec![]);
    let alert = UiElement::new("Alert", Rect::new(50., 300., 300., 200.)).label("Update");
    h.phone().set_scroll(list(200, false, vec![alert]));
    let message = h
        .call("scroll", json!({"direction":"down","until":"Row 60"}))
        .await
        .unwrap_err()
        .to_string();
    assert!(message.contains("covered"), "{message}");
    assert!(h.phone().touches().is_empty());

    let h = Harness::new(vec![]);
    h.phone().set_scroll(list(200, false, vec![]));
    let message = h
        .call(
            "scroll",
            json!({"direction":"down","until":"Row 150","max_passes":2}),
        )
        .await
        .unwrap_err()
        .to_string();
    assert!(message.contains("after 2 drags (max_passes)"), "{message}");
    assert_eq!(drags(&h).len(), 2);
}

#[tokio::test(start_paused = true)]
async fn distance_caps_each_drag() {
    let h = Harness::new(vec![]);
    h.phone().set_scroll(list(200, false, vec![]));
    h.text(
        "scroll",
        json!({"direction":"down","until":"Row 30","distance":0.3,"max_passes":20}),
    )
    .await;
    assert!(visible_row(&h, 30));
    assert!(
        drags(&h)
            .iter()
            .all(|(from, to)| from.y - to.y <= HEIGHT * 0.3 + 0.01)
    );
}

#[tokio::test(start_paused = true)]
async fn a_ref_target_is_paged_to_and_a_ref_that_left_the_tree_is_refused() {
    let h = Harness::new(vec![]);
    h.phone().set_scroll(list(200, true, vec![]));
    let listing = h.text("describe_ui", json!({"refs":true})).await;
    let line = listing
        .lines()
        .find(|line| line.contains("\"Row 1\""))
        .unwrap_or_else(|| panic!("{listing}"));
    let reference = line
        .split_whitespace()
        .find(|word| word.starts_with("@e"))
        .unwrap()
        .trim_end_matches(':')
        .to_string();
    h.text(
        "scroll",
        json!({"direction":"down","until":"Row 40","max_passes":20}),
    )
    .await;
    assert!(!visible_row(&h, 1));
    h.text("scroll", json!({"direction":"up","until":reference}))
        .await;
    assert!(visible_row(&h, 1));

    // In a list that drops rows outside the viewport, a row that left the tree may come back as
    // another element, so its ref is not trusted.
    let h = Harness::new(vec![]);
    h.phone().set_scroll(list(200, false, vec![]));
    h.text("describe_ui", json!({"refs":true})).await;
    h.text(
        "scroll",
        json!({"direction":"down","until":"Row 40","max_passes":20}),
    )
    .await;
    let message = h
        .call("scroll", json!({"direction":"up","until":"@e3"}))
        .await
        .unwrap_err()
        .to_string();
    assert!(message.contains("stale_ref"), "{message}");
}

#[tokio::test(start_paused = true)]
async fn a_list_that_does_not_say_it_scrolls_is_measured_by_the_first_drag() {
    let h = Harness::new(vec![]);
    // As UIKit tables often appear: a plain group, under a title that stays put.
    let table = list(200, false, vec![]);
    let render = table.render.clone();
    let mut scroll = FakeScroll::new(table.max, move |offset| {
        let mut tree = render(offset);
        tree.children[0].role = "Group".into();
        tree.children
            .push(UiElement::new("StaticText", Rect::new(0., 60., 402., 40.)).label("Rows"));
        tree
    });
    scroll.momentum = table.momentum;
    h.phone().set_scroll(scroll);
    h.text(
        "scroll",
        json!({"direction":"down","until":"Row 80","max_passes":20}),
    )
    .await;
    assert!(visible_row(&h, 80));
    let made = drags(&h);
    let lengths: Vec<f64> = made.iter().map(|(from, to)| from.y - to.y).collect();
    // The first drag goes half the screen's height; the next ones three quarters of the part
    // that moved, the list's 700 points.
    assert_eq!(lengths[0], 874.0 * 0.5);
    assert!(
        lengths[1..lengths.len() - 1]
            .iter()
            .all(|length| (length - 525.0).abs() < 1.0),
        "{lengths:?}"
    );
}

#[tokio::test(start_paused = true)]
async fn a_drag_that_starts_on_a_bar_at_the_lists_edge_is_shortened_and_kept_short() {
    let h = Harness::new(vec![]);
    let mut scroll = list(200, false, vec![]);
    scroll.offset = 4000.0;
    // A header over the top of the list that does not scroll it.
    scroll.dead_zone = Some(Rect::new(0., 0., 402., 200.));
    h.phone().set_scroll(scroll);
    h.text(
        "scroll",
        json!({"direction":"up","until":"Row 30","max_passes":30}),
    )
    .await;
    assert!(visible_row(&h, 30));
    let made = drags(&h);
    assert!(made[0].0.y < 200.0);
    assert!(
        made[1..].iter().all(|(from, _)| from.y >= 200.0),
        "{made:?}"
    );
}
