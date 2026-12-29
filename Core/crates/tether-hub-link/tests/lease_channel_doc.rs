//! `docs/fleet-lease-channel.md` describes the lease channel for people who write their own
//! client. These tests hold its names and numbers to the code.

use std::collections::{BTreeMap, BTreeSet};
use std::time::Duration;

use serde_json::json;
use tether_hub_link::lease::commands::{self, Ending, Frame};
use tether_hub_link::lease::{self, Answer, Code, Feature, mux};
use tether_hub_link::protocol::{self, MAX_CIRCUIT_CHUNK};

const PAGE: &str = include_str!("../../../../docs/fleet-lease-channel.md");
const LEASE: &str = include_str!("../src/lease.rs");

/// The rows below the header line `header`, each cut into its cells.
fn table(header: &str) -> Vec<Vec<&'static str>> {
    PAGE.split_once(header)
        .unwrap_or_else(|| panic!("the page has the table {header}"))
        .1
        .lines()
        .skip(2)
        .take_while(|line| line.starts_with('|'))
        .map(|line| {
            let cells: Vec<&str> = line.split('|').map(str::trim).collect();
            cells[1..cells.len() - 1].to_vec()
        })
        .collect()
}

/// Names in backticks, in order.
fn code_spans(text: &str) -> Vec<&str> {
    text.split('`').skip(1).step_by(2).collect()
}

fn snake(name: &str) -> String {
    let mut snake = String::new();
    for (index, letter) in name.char_indices() {
        if letter.is_ascii_uppercase() && index > 0 {
            snake.push('_');
        }
        snake.push(letter.to_ascii_lowercase());
    }
    snake
}

/// The lines of `pub enum name` in lease.rs.
fn enumeration(name: &str) -> &'static str {
    LEASE
        .split_once(&format!("pub enum {name} {{\n"))
        .and_then(|(_, rest)| rest.split_once("\n}\n"))
        .unwrap_or_else(|| panic!("lease.rs has enum {name}"))
        .0
}

/// The variant a line of an enum starts, if it starts one.
fn variant(line: &str) -> Option<&str> {
    let line = line.strip_prefix("    ")?;
    line.starts_with(|first: char| first.is_ascii_uppercase())
        .then(|| {
            line.split(|c: char| !c.is_ascii_alphanumeric())
                .next()
                .expect("a split has a first part")
        })
}

#[test]
fn the_page_lists_every_code() {
    let coded: BTreeSet<String> = enumeration("Code")
        .lines()
        .filter_map(variant)
        .map(snake)
        .filter(|name| name != "unknown")
        .collect();
    let listed: BTreeSet<String> = table("| Code | When |")
        .iter()
        .map(|row| code_spans(row[0])[0].to_owned())
        .collect();
    assert_eq!(listed, coded);
    for name in listed {
        let code: Code = serde_json::from_value(json!(name)).unwrap();
        assert_ne!(code, Code::Unknown, "{name}");
    }
}

#[test]
fn the_page_lists_every_request_and_its_fields() {
    let mut coded = BTreeMap::<String, BTreeSet<String>>::new();
    let mut current = String::new();
    for line in enumeration("Head").lines() {
        if let Some(name) = variant(line) {
            current = snake(name);
            coded.entry(current.clone()).or_default();
            // A variant on one line: `List {},`.
        } else if let Some(field) = line.strip_prefix("        ")
            && field.starts_with(|first: char| first.is_ascii_lowercase())
            && let Some((field, _)) = field.split_once(':')
        {
            coded.get_mut(&current).unwrap().insert(field.to_owned());
        }
    }
    let listed: BTreeMap<String, BTreeSet<String>> = table("| `op` | Fields | What happens |")
        .iter()
        .map(|row| {
            let fields = code_spans(row[1]).into_iter().map(str::to_owned).collect();
            (code_spans(row[0])[0].to_owned(), fields)
        })
        .collect();
    assert_eq!(listed, coded);
}

fn bytes(count: u64) -> String {
    for (unit, size) in [("GiB", 1 << 30), ("MiB", 1 << 20), ("KiB", 1 << 10)] {
        if count.is_multiple_of(size) {
            return format!("{} {unit}", count / size);
        }
    }
    count.to_string()
}

/// A number as the page writes a large one.
fn grouped(count: u64) -> String {
    let digits = count.to_string();
    let mut grouped = String::new();
    for (index, digit) in digits.chars().enumerate() {
        if index > 0 && (digits.len() - index).is_multiple_of(3) {
            grouped.push(',');
        }
        grouped.push(digit);
    }
    grouped
}

fn seconds(time: Duration) -> String {
    format!("{} seconds", time.as_secs())
}

#[test]
fn the_page_states_the_limits_of_the_code() {
    let expected = [
        ("Message of the WebSocket", bytes(MAX_CIRCUIT_CHUNK as u64)),
        (
            "Window of one stream at the start",
            bytes(mux::STREAM_WINDOW as u64),
        ),
        (
            "Streams of the channel at once",
            mux::ALL_STREAMS.to_string(),
        ),
        ("File transfers at once", lease::MAX_STREAMS.to_string()),
        (
            "Connections of all port rules",
            lease::MAX_CONNECTIONS.to_string(),
        ),
        ("Port rules of a hold", lease::MAX_RULES.to_string()),
        ("adb services at once", lease::MAX_ADB_SERVICES.to_string()),
        (
            "Name of an adb service",
            bytes(lease::MAX_ADB_SERVICE as u64),
        ),
        ("Lowest device port", lease::MIN_DEVICE_PORT.to_string()),
        ("Request or answer", bytes(lease::MAX_HEAD as u64)),
        ("Data chunk", bytes(lease::MAX_CHUNK as u64)),
        ("Silence that ends a transfer", seconds(lease::STALL)),
        (
            "`working` answers",
            format!("every {}", seconds(lease::WORKING_INTERVAL)),
        ),
        (
            "Longest wait for a device operation",
            format!("{} minutes", lease::OPERATION_LIMIT.as_secs() / 60),
        ),
        ("One entry", bytes(lease::MAX_ENTRY_BYTES)),
        ("All entries of a hold", bytes(lease::MAX_LEASE_BYTES)),
        ("Entries of a hold", lease::MAX_ENTRIES.to_string()),
        ("Members of one folder", grouped(lease::MAX_MEMBERS as u64)),
        (
            "Copied to the device in one hold",
            bytes(lease::MAX_COPIED_BYTES),
        ),
        ("Installed `.apk`", bytes(lease::MAX_APK_BYTES)),
        ("Command words", commands::MAX_WORDS.to_string()),
        (
            "Bytes of all command words",
            bytes(commands::MAX_COMMAND_BYTES as u64),
        ),
        ("Input of a command", bytes(commands::MAX_INPUT_BYTES)),
        (
            "Longest command",
            format!("{} seconds", commands::MAX_SECONDS),
        ),
    ];
    let listed: Vec<(&str, String)> = table("| Limit | Value |")
        .iter()
        .map(|row| (row[0], row[1].to_owned()))
        .collect();
    assert_eq!(listed, expected);
    // The numbers the text repeats in bytes.
    for count in [MAX_CIRCUIT_CHUNK, mux::STREAM_WINDOW, lease::MAX_CHUNK] {
        assert!(PAGE.contains(&grouped(count as u64)), "{count}");
    }
    assert!(PAGE.contains(&format!("past {} ends", mux::ALL_STREAMS)));
}

#[test]
fn the_page_names_the_route_and_what_a_mac_says_it_offers() {
    for name in [lease::TOOL, lease::CHANNEL_PATH, lease::KEY_HEADER] {
        assert!(PAGE.contains(name), "{name}");
    }
    for word in Feature::ALL.map(Feature::name).into_iter().chain([
        protocol::FEATURE_LEASE_FILES,
        protocol::FEATURE_LEASE_PORTS,
        protocol::FEATURE_LEASE_PORT_LIST,
        protocol::FEATURE_LEASE_METRO,
        protocol::FEATURE_LEASE_ADB,
        protocol::FEATURE_LEASE_COMMANDS,
        protocol::FEATURE_LEASE_EGRESS,
    ]) {
        assert!(PAGE.contains(&format!("`{word}`")), "{word}");
    }
}

#[test]
fn the_answer_shown_on_the_page_is_one_the_code_reads() {
    let shown = PAGE
        .split_once("The Mac answers the same way:\n\n```json\n")
        .and_then(|(_, rest)| rest.split_once("\n```"))
        .expect("the page shows an answer")
        .0;
    let answer: Answer = serde_json::from_str(shown).unwrap();
    assert_eq!(answer.code, Code::Ok);
    assert_eq!(answer.message, Code::Ok.sentence());
}

#[tokio::test]
async fn the_page_numbers_the_frames_of_a_command_as_they_are_sent() {
    let listed: Vec<(String, &str)> = table("| Kind | Frame | Bytes |")
        .iter()
        .map(|row| (row[0].to_owned(), row[1]))
        .collect();
    let frames = [
        ("alive", Frame::Alive),
        ("output", Frame::Stdout(vec![1])),
        ("error output", Frame::Stderr(vec![2])),
        ("ended", Frame::Ended(Ending::from(Ok(0)))),
    ];
    let mut sent = Vec::new();
    for (name, frame) in frames {
        let mut written = Vec::new();
        frame.write(&mut written).await.unwrap();
        sent.push((written[0].to_string(), name));
    }
    assert_eq!(listed, sent);
}
