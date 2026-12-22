//! The table of events in the hub's guide lists every event the hub can record, and no other.

use std::collections::BTreeSet;

const SOURCE: &str = include_str!("../src/journal.rs");
const GUIDE: &str = include_str!("../../../../docs/fleet-hub.md");

/// The names in the `rename` attributes of `enum Event`, without the catch-all for a newer hub.
fn recorded() -> BTreeSet<&'static str> {
    let body = SOURCE
        .split_once("pub(crate) enum Event {")
        .and_then(|(_, rest)| rest.split_once("\n}\n"))
        .expect("journal.rs has enum Event")
        .0;
    body.split("#[serde(rename = \"")
        .skip(1)
        .filter_map(|part| part.split_once('"').map(|(name, _)| name))
        .filter(|name| *name != "unknown")
        .collect()
}

/// The names in code spans of the first column of the table of events.
fn documented() -> BTreeSet<&'static str> {
    let table = GUIDE
        .split_once("| Events | What happened |")
        .expect("fleet-hub.md has the table of events")
        .1;
    table
        .lines()
        .skip(2)
        .take_while(|line| line.starts_with('|'))
        .filter_map(|line| line.split('|').nth(1))
        .flat_map(|cell| cell.split('`').skip(1).step_by(2))
        .collect()
}

#[test]
fn the_guide_lists_every_event_the_hub_records() {
    let recorded = recorded();
    assert!(recorded.contains("hub.started"), "{recorded:?}");
    assert_eq!(documented(), recorded);
}
