//! The hub's HTTP routes, called one by one and compared with `docs/fleet-api.md`.
//!
//! The test starts a real hub, makes every call in the table in `api_contract/routes.rs` and
//! fails when the guide and the hub differ in a route, a request or reply field, a type, or a
//! refusal. See that file for how to add a route.

mod support;

#[path = "library/archives.rs"]
mod archives;
#[path = "api_contract/fixtures.rs"]
mod fixtures;
#[path = "api_contract/guide.rs"]
mod guide;
#[path = "api_contract/mac.rs"]
mod mac;
#[path = "api_contract/proxy.rs"]
mod proxy;
#[path = "api_contract/routes.rs"]
mod routes;
#[path = "api_contract/world.rs"]
mod world;

use std::collections::{BTreeMap, BTreeSet};

use guide::{Checker, Guide, Reply, Row};
use routes::Who;
use serde_json::Value;
use tether_hub_link::refusal::Code;
use world::{Seen, World};

fn guide_text() -> String {
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../docs/fleet-api.md");
    std::fs::read_to_string(&path).unwrap_or_default()
}

#[tokio::test(flavor = "multi_thread")]
async fn the_guide_describes_every_route_the_hub_answers() {
    let table = routes::table();
    let mut world = World::start("api-contract").await;
    let mut seen = Vec::new();
    let mut problems = Vec::new();
    // Set when a hub answers 507 where the video needed room: this machine's disk is short.
    let mut full = false;
    for route in &table {
        if route.mac {
            world.connect_mac().await;
        }
        if route.mac_leaves {
            world.mac_leaves().await;
        }
        for call in &route.calls {
            let observation = world.run(route, call).await;
            full |= call.full == Some(507) && observation.status == 507;
            let expected = if full {
                call.full.unwrap_or(call.status)
            } else {
                call.status
            };
            if observation.status != expected {
                problems.push(format!(
                    "{} as {}: {} answered {} instead of {}: {}",
                    route.id,
                    call.who.name(),
                    observation.path,
                    observation.status,
                    expected,
                    observation.text.chars().take(200).collect::<String>()
                ));
            }
            seen.push(observation);
        }
    }
    // Ask every route with every kind of caller, for the Callers lines.
    let mut probes: BTreeMap<(String, Who), u16> = BTreeMap::new();
    let mut done = BTreeSet::new();
    let ends = |route: &&routes::Route| table.iter().any(|r| r.id == route.id && r.ends_session);
    let probed = table
        .iter()
        .filter(|route| !ends(route))
        .chain(table.iter().filter(ends));
    for route in probed {
        if !done.insert(route.id.clone()) {
            continue;
        }
        let own = table
            .iter()
            .find(|r| r.id == route.id && r.probe.is_some())
            .unwrap_or(route);
        for who in Who::ALL {
            let status = world.probe(own, who).await;
            probes.insert((route.id.clone(), who), status);
        }
    }
    world.stop().await;
    if let Some(file) = std::env::var_os("TETHER_API_CONTRACT_DUMP") {
        std::fs::write(file, dump(&table, &seen, &probes)).unwrap();
    }
    problems.extend(reached_by_administrator_tokens(&probes));
    let guide = Guide::parse(&guide_text());
    problems.extend(compare(&table, &seen, &probes, &guide, full));
    problems.extend(scan_sources(&guide));
    assert!(
        problems.is_empty(),
        "{} differences between docs/fleet-api.md and the hub:\n{}",
        problems.len(),
        problems.join("\n")
    );
}

/// A new route that hands the hub something needs a line in `tether_hub::unkept::ROUTES`: whether
/// it may take content of a device that was booked with retention `none`.
#[test]
fn every_route_that_could_store_something_has_a_decision_for_retention_none() {
    let action = |id: &str| id.split(" action=").next().unwrap().to_owned();
    let needed: BTreeSet<String> = routes::table()
        .iter()
        .filter(|route| {
            let socket = |call: &routes::Call| call.status == 101 || call.channel;
            !route.id.starts_with("GET ") || route.probe_upgrade || route.calls.iter().any(socket)
        })
        .map(|route| action(&route.id))
        .collect();
    let decided: Vec<String> = (tether_hub::unkept::ROUTES.iter())
        .map(|(route, _)| (*route).to_owned())
        .collect();
    let lines: BTreeSet<String> = decided.iter().cloned().collect();
    assert_eq!(lines.len(), decided.len(), "a route has two lines");
    let undecided: Vec<_> = needed.difference(&lines).collect();
    assert!(undecided.is_empty(), "no decision for {undecided:?}");
    let unknown: Vec<_> = lines.difference(&needed).collect();
    assert!(unknown.is_empty(), "the hub has no route {unknown:?}");
}

/// What differs between the routes an administrator token reaches and the list of those it may.
/// A route that answers a caller with no sign-in at all is open to everyone and is left out.
fn reached_by_administrator_tokens(probes: &BTreeMap<(String, Who), u16>) -> Vec<String> {
    let allowed = BTreeSet::from(routes::FOR_ADMINISTRATOR_TOKENS);
    let refused = |id: &str, who| matches!(probes[&(id.to_owned(), who)], 401 | 403);
    let reached: BTreeSet<&str> = probes
        .keys()
        .filter(|(_, who)| *who == Who::AdminToken)
        .map(|(id, _)| id.as_str())
        .filter(|id| !refused(id, Who::AdminToken) && refused(id, Who::Nobody))
        .collect();
    let mut problems: Vec<String> = reached
        .difference(&allowed)
        .map(|id| format!("{id}: an administrator token reaches it and must not"))
        .collect();
    problems.extend(
        allowed
            .difference(&reached)
            .map(|id| format!("{id}: an administrator token should reach it and is refused")),
    );
    problems
}

// MARK: Comparing

/// The fields every JSON refusal has beside `error`. "Replies and errors" describes them once,
/// so the sections do not.
const REFUSAL: [&str; 4] = ["code", "retryable", "retryAfterSeconds", "outcome"];

/// A reply without the fields of [`REFUSAL`].
fn own_fields(reply: &Value) -> Value {
    let mut reply = reply.clone();
    if let Some(fields) = reply.as_object_mut() {
        fields.retain(|name, _| !REFUSAL.contains(&name.as_str()));
    }
    reply
}

/// What is wrong with the code of a refusal, if anything.
fn miscoded(reply: &Seen) -> Option<String> {
    let value = reply.reply.as_ref()?;
    if !value["error"].is_string() {
        return None;
    }
    let Some(code) = value["code"].as_str().and_then(Code::parse) else {
        return Some(format!("has the code {}", value["code"]));
    };
    let word = code.word();
    if !code.statuses().contains(&reply.status) {
        return Some(format!(
            "has the code {word}, which the table does not list for it"
        ));
    }
    if value["retryable"] != code.retryable() {
        return Some(format!("says retryable {} with {word}", value["retryable"]));
    }
    if value["retryAfterSeconds"].is_u64() != reply.retry_after {
        return Some("has only one of `retryAfterSeconds` and `retry-after`".into());
    }
    if (value["outcome"] == "unknown") != code.outcome_unknown() {
        return Some(format!("says outcome {} with {word}", value["outcome"]));
    }
    None
}

#[test]
fn the_guide_lists_every_code() {
    let rows: Vec<String> = Code::ALL
        .iter()
        .map(|code| {
            let statuses: Vec<String> = code.statuses().iter().map(u16::to_string).collect();
            format!(
                "| `{}` | {} | {} | {} |",
                code.word(),
                if statuses.is_empty() {
                    "none".into()
                } else {
                    statuses.join(", ")
                },
                if code.retryable() { "yes" } else { "no" },
                code.meaning()
            )
        })
        .collect();
    let guide = guide_text();
    let listed: Vec<&str> = guide
        .lines()
        .skip_while(|line| *line != "### Codes")
        .skip(1)
        .take_while(|line| !line.starts_with('#'))
        .filter(|line| line.starts_with("| `"))
        .collect();
    assert!(
        listed == rows,
        "the table under \"### Codes\" in docs/fleet-api.md must read:\n{}",
        rows.join("\n")
    );
}

fn compare(
    table: &[routes::Route],
    seen: &[Seen],
    probes: &BTreeMap<(String, Who), u16>,
    guide: &Guide,
    full: bool,
) -> Vec<String> {
    let mut problems = Vec::new();
    let ids: BTreeSet<&str> = table.iter().map(|r| r.id.as_str()).collect();
    for id in &ids {
        if !guide.routes.contains_key(*id) {
            problems.push(format!(
                "{id}: the hub answers it but the guide has no section"
            ));
        }
    }
    for id in guide.routes.keys() {
        if !ids.contains(id.as_str()) {
            problems.push(format!(
                "{id}: the guide describes it but the test never calls it"
            ));
        }
    }
    let mut checker = Checker::new(guide);
    for id in &ids {
        let Some(section) = guide.routes.get(*id) else {
            continue;
        };
        let mine: Vec<&Seen> = seen.iter().filter(|s| s.route == *id).collect();
        // Who may call.
        match &section.callers {
            None => problems.push(format!(
                "{id}: the guide section needs a `**Callers:**` line"
            )),
            Some(names) => {
                let mut listed = BTreeSet::new();
                for name in names {
                    match Who::named(name) {
                        Some(who) => listed.extend(who),
                        None => problems.push(format!(
                            "{id}: `{name}` in Callers is not a caller (see \"How to call\")"
                        )),
                    }
                }
                let open = table
                    .iter()
                    .find_map(|r| (r.id == *id).then_some(r.open).flatten());
                // The column of the refusal table this route belongs to.
                let reads = [
                    "/api/fleet",
                    "/api/v1/fleet",
                    "/api/resources",
                    "/api/account/",
                    "/api/components",
                    "/api/hosts/",
                    "/api/v1/people/",
                ];
                let column = if id.contains(" /api/v1/admin/") {
                    6
                } else if id.starts_with("GET /api/operations/") {
                    5
                } else if reads
                    .iter()
                    .any(|path| id.starts_with(&format!("GET {path}")))
                {
                    3
                } else if id.starts_with("GET /api/v1/watch") || id.ends_with("/watch/:slot") {
                    4
                } else if [
                    " /api/account",
                    " /api/join",
                    " /api/leave",
                    " /api/watch",
                    " /api/grid",
                    " /api/components",
                    " /api/hosts/",
                    " /api/operations/",
                    " /api/v1/profile/",
                ]
                .iter()
                .any(|path| id.contains(path))
                {
                    1
                } else if [
                    "/api/v1/devices",
                    "/api/v1/sessions",
                    "/api/v1/bookings",
                    "/api/v1/lease",
                    "/api/v1/baselines",
                    "/api/v1/catalog",
                    "/api/v1/launch-defaults",
                    "/api/v1/token",
                    "/api/v1/status",
                ]
                .iter()
                .any(|family| id.contains(family))
                {
                    2
                } else {
                    0
                };
                for who in Who::ALL {
                    let status = probes[&(id.to_string(), who)];
                    let refused = (status == 401 || status == 403) && open != Some(status);
                    if listed.contains(&who) {
                        if refused {
                            problems.push(format!(
                                "{id}: the guide lets {} call, but the hub answered {status}",
                                who.name()
                            ));
                        }
                    } else if open != Some(status) {
                        let expected = guide
                            .refusals
                            .iter()
                            .find(|(row, _)| row == who.group())
                            .and_then(|(_, statuses)| statuses.get(column).copied());
                        let own = table.iter().find_map(|r| {
                            (r.id == *id && who.is_cookie())
                                .then_some(r.member_refusal)
                                .flatten()
                        });
                        if own.or(expected) != Some(status) {
                            problems.push(format!(
                                "{id}: the hub answered {} with {status}; the guide's refusal table says {expected:?} (or list the caller)",
                                who.name()
                            ));
                        }
                    }
                }
            }
        }
        let statuses: BTreeSet<u16> = mine.iter().map(|s| s.status).collect();
        let documented_statuses: BTreeSet<u16> = section.status.keys().copied().collect();
        for status in statuses.difference(&documented_statuses) {
            problems.push(format!(
                "{id}: the hub answers {status}, which the Status table does not say"
            ));
        }
        // With a short disk, what only stored video shows cannot be seen, and with room the
        // refusal for a full one.
        let disk = table.iter().any(|r| r.id == **id && r.disk);
        let unproven = full && disk;
        // What another test shows, because it takes a hub this one does not start.
        let elsewhere =
            |status: u16| (table.iter()).any(|r| r.id == **id && r.elsewhere == Some(status));
        let unseen = |status: u16| unproven || (disk && status == 507) || elsewhere(status);
        for status in documented_statuses
            .difference(&statuses)
            .filter(|status| !unseen(**status))
        {
            problems.push(format!(
                "{id}: the Status table says {status}, but no call shows it"
            ));
        }
        for (status, meaning) in &section.status {
            if meaning.is_empty() {
                problems.push(format!("{id}: status {status} has no meaning"));
            }
        }
        // Replies.
        for status in &statuses {
            let scope = format!("{id} reply {status}");
            let mut replies: Vec<&&Seen> = mine.iter().filter(|s| s.status == *status).collect();
            // A route that answers a file as well as JSON, when asked for one.
            for kind in section.also.get(status).into_iter().flatten() {
                let count = replies.len();
                replies.retain(|reply| {
                    !reply
                        .content_type
                        .as_deref()
                        .is_some_and(|c| c.starts_with(kind.as_str()))
                });
                if replies.len() == count {
                    problems.push(format!(
                        "{scope}: the guide names {kind:?}, which no call gets"
                    ));
                }
            }
            match section.replies.get(status) {
                Some(Reply::Json(rows)) => {
                    for reply in &replies {
                        match &reply.reply {
                            Some(value) if *status >= 400 => {
                                checker.object(&scope, rows, &own_fields(value), true)
                            }
                            Some(value) => checker.object(&scope, rows, value, true),
                            None => problems.push(format!(
                                "{scope}: expected JSON, got {:?}",
                                reply.content_type
                            )),
                        }
                    }
                    for row in checker
                        .unseen(&scope, rows)
                        .into_iter()
                        .filter(|_| !unproven)
                    {
                        problems.push(format!("{scope}: documented `{row}` but no reply had it"));
                    }
                    meanings(&scope, rows, &mut problems);
                }
                Some(Reply::Raw(kinds)) => {
                    let is = |reply: &Seen, kind: &String| {
                        reply
                            .content_type
                            .as_deref()
                            .is_some_and(|c| c.starts_with(kind.as_str()))
                    };
                    for reply in &replies {
                        if !kinds.iter().any(|kind| is(reply, kind)) {
                            problems.push(format!(
                                "{scope}: content type is {:?}, the guide says {kinds:?}",
                                reply.content_type
                            ));
                        }
                    }
                    for kind in kinds.iter().filter(|_| !unproven) {
                        if !replies.iter().any(|reply| is(reply, kind)) {
                            problems.push(format!(
                                "{scope}: the guide names {kind:?}, which no call gets"
                            ));
                        }
                    }
                }
                None => {
                    for reply in &replies {
                        match &reply.reply {
                            Some(value)
                                if *status >= 400
                                    && value["error"].is_string()
                                    && own_fields(value)
                                        .as_object()
                                        .is_some_and(|own| own.len() == 1) => {}
                            Some(Value::Object(fields)) if fields.is_empty() => {}
                            Some(_) => problems.push(format!(
                                "{scope}: the guide has no Reply table for {status}"
                            )),
                            None if reply.text.is_empty() => {}
                            None => problems.push(format!(
                                "{scope}: the guide has no Reply table for a {} body",
                                reply.content_type.clone().unwrap_or_default()
                            )),
                        }
                    }
                }
            }
        }
        for status in section.replies.keys() {
            if !statuses.contains(status) && !unseen(*status) {
                problems.push(format!(
                    "{id}: the guide has a Reply table for {status}, which no call gets"
                ));
            }
        }
        for reply in mine.iter().filter(|reply| reply.status >= 400) {
            if let Some(problem) = miscoded(reply) {
                problems.push(format!("{id}: a {} answer {problem}", reply.status));
            }
        }
        // `retry-after` comes with 429 for account changes and for command lines that want to be
        // signed in, with the booking of a device whose Mac is away, and with nothing else the
        // calls can provoke.
        for reply in &mine {
            let promised = (reply.status == 429
                && (id.starts_with("POST /api/account") || *id == "POST /api/v1/cli/logins"))
                || (reply.status == 503
                    && *id == "POST /api/v1/bookings/:id"
                    && reply
                        .reply
                        .as_ref()
                        .is_some_and(|body| body["code"] == "host_offline"));
            if matches!(reply.status, 429 | 503) && reply.retry_after != promised {
                problems.push(format!(
                    "{id}: a {} answer {} `retry-after`; fix \"Replies and errors\" in docs/fleet-api.md",
                    reply.status,
                    if reply.retry_after { "carries" } else { "lacks" }
                ));
            }
        }
        // Requests.
        let scope = format!("{id} request");
        for call in &mine {
            if let Some(body) = &call.request {
                if section.body.is_empty() {
                    problems.push(format!(
                        "{scope}: a call sends a body but the guide has no Body table"
                    ));
                } else {
                    checker.object(&format!("{scope} body"), &section.body, body, false);
                }
            }
        }
        for row in checker.unseen(&format!("{scope} body"), &section.body) {
            problems.push(format!(
                "{scope}: documented body field `{row}` was never sent"
            ));
        }
        meanings(&format!("{scope} body"), &section.body, &mut problems);
        names(
            &format!("{scope} query"),
            &section.query,
            mine.iter().flat_map(|s| s.query.iter().cloned()).collect(),
            &mut problems,
        );
        names(
            &format!("{scope} parts"),
            &section.parts,
            mine.iter().flat_map(|s| s.parts.iter().cloned()).collect(),
            &mut problems,
        );
    }
    for (name, shape) in &guide.shapes {
        let scope = format!("shape {name}");
        for row in checker.unseen(&scope, &shape.fields) {
            problems.push(format!("{scope}: documented `{row}` but no reply had it"));
        }
        meanings(&scope, &shape.fields, &mut problems);
    }
    problems.extend(checker.errors);
    problems.sort();
    problems.dedup();
    problems
}

fn meanings(scope: &str, rows: &[Row], problems: &mut Vec<String>) {
    for row in rows {
        if row.meaning.is_empty() || row.meaning == "TODO" {
            problems.push(format!(
                "{scope}: `{}` has no meaning in the guide",
                row.name
            ));
        }
    }
}

fn names(scope: &str, rows: &[Row], used: Vec<(String, String)>, problems: &mut Vec<String>) {
    for row in rows {
        if !guide::simple_type(&row.ty) {
            problems.push(format!(
                "{scope}: the type of `{}` must be string, integer, boolean, file or quoted words",
                row.name
            ));
        }
    }
    for (name, value) in &used {
        match rows.iter().find(|r| &r.name == name) {
            None => problems.push(format!(
                "{scope}: `{name}` is sent but the guide does not document it"
            )),
            Some(row) if !guide::fits(&row.ty, value) => problems.push(format!(
                "{scope}: `{name}` is sent as {value:?}, which is not a {}",
                row.ty
            )),
            Some(_) => {}
        }
    }
    for row in rows {
        if !used.iter().any(|(name, _)| name == &row.name) {
            problems.push(format!("{scope}: documented `{}` was never sent", row.name));
        }
    }
    meanings(scope, rows, problems);
}

// MARK: Routes in the code

/// Addresses the hub answers that are not for scripts: the fleet page's buttons, a Mac's browser
/// page, how Macs connect, the health check and the pages themselves. The guide's
/// "Other addresses" names them.
const NOT_FOR_SCRIPTS: [&str; 8] = [
    "/api/hosts/",
    "/hub/v1/",
    "/h/",
    "/healthz",
    "/setup",
    "/accept",
    "/reset",
    "/confirm-email",
];

/// How `http.rs` ends the fleet page's button paths, all below `/api/hosts/:id`, and what stands
/// between the Mac and the device in the address of a preview.
const HOST_BUTTONS: [&str; 6] = [
    "/devices/",
    "/rescan",
    "/pairing",
    "/capture",
    "/end-session",
    "/take-over",
];

fn source(path: &str) -> String {
    let file = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("src")
        .join(path);
    let text = std::fs::read_to_string(&file).unwrap_or_else(|e| panic!("{}: {e}", file.display()));
    // The tests at the end of a file are not routes.
    text.split("#[cfg(test)]").next().unwrap().to_owned()
}

fn rust_files(folder: &str) -> Vec<String> {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    let mut out = Vec::new();
    let mut folders = vec![root.join(folder)];
    while let Some(folder) = folders.pop() {
        for entry in std::fs::read_dir(folder).unwrap().flatten() {
            let path = entry.path();
            if path.is_dir() {
                folders.push(path);
            } else if path.extension().is_some_and(|e| e == "rs") {
                out.push(
                    path.strip_prefix(&root)
                        .unwrap()
                        .to_string_lossy()
                        .into_owned(),
                );
            }
        }
    }
    out.sort();
    out
}

fn quoted(text: &str) -> Vec<&str> {
    text.split('"').skip(1).step_by(2).collect()
}

fn snake(name: &str) -> String {
    let mut out = String::new();
    for (i, c) in name.chars().enumerate() {
        if c.is_ascii_uppercase() && i > 0 {
            out.push('_');
        }
        out.push(c.to_ascii_lowercase());
    }
    out
}

/// The path with every `:name` made `:`, so parameter names do not matter.
fn shape_of(path: &str) -> String {
    path.split('/')
        .map(|s| if s.starts_with(':') { ":" } else { s })
        .collect::<Vec<_>>()
        .join("/")
}

/// Routes and actions the code answers that no section of the guide covers. It reads the
/// literal paths of `src/http.rs` and `src/http/`, the arms of the library router, the words
/// the run, video, booking, device and watch routers match on, and the variants of the account
/// action enum. Nothing here runs the hub: the table of calls does that.
fn scan_sources(guide: &Guide) -> Vec<String> {
    let mut problems = Vec::new();
    let mut fix = |what: String| {
        problems.push(format!(
            "{what}; add a section to docs/fleet-api.md and a Route to tests/api_contract/routes.rs"
        ));
    };
    let ids: Vec<(&str, String, Option<&str>)> = guide
        .routes
        .keys()
        .map(|id| {
            let (route, action) = match id.split_once(" action=") {
                Some((route, action)) => (route, Some(action)),
                None => (id.as_str(), None),
            };
            let (method, path) = route.split_once(' ').unwrap();
            (method, shape_of(path), action)
        })
        .collect();
    let paths: Vec<&str> = guide
        .routes
        .keys()
        .map(|id| id.split(' ').nth(1).unwrap())
        .collect();
    let words: BTreeSet<&str> = paths
        .iter()
        .flat_map(|p| p.split('/'))
        .filter(|s| !s.starts_with(':'))
        .collect();

    // Paths written out in the code.
    let mut files = vec!["http.rs".to_owned()];
    files.extend(rust_files("http"));
    for file in &files {
        let text = source(file);
        for literal in quoted(&text) {
            let literal = literal.split(['?', '{']).next().unwrap();
            if NOT_FOR_SCRIPTS
                .iter()
                .any(|other| literal.starts_with(other))
                || (file == "http.rs" && HOST_BUTTONS.contains(&literal))
            {
                continue;
            }
            let known = literal.starts_with("/api/")
                || literal.starts_with("/hub/v1/")
                || literal.starts_with("/h/");
            if known && literal.len() > 5 && !paths.iter().any(|d| d.starts_with(literal)) {
                fix(format!("{file}: the code names the path `{literal}`"));
            }
            let word = literal.strip_prefix('/').unwrap_or("");
            if word.len() > 3
                && word.chars().all(|c| c.is_ascii_lowercase() || c == '-')
                && !words.contains(word)
            {
                fix(format!("{file}: the code names the route part `/{word}`"));
            }
        }
    }

    // The library router's arms: ("GET", ["builds", _, "preview"]).
    for line in source("http/library.rs").lines() {
        let line = line.trim();
        if !line.starts_with("(\"") {
            continue;
        }
        let Some((methods, rest)) = line[1..].split_once(", [") else {
            continue;
        };
        let methods: Vec<&str> = quoted(methods);
        if methods.is_empty()
            || !methods
                .iter()
                .all(|m| m.chars().all(|c| c.is_ascii_uppercase()))
        {
            continue;
        }
        let head = format!("[{rest}");
        let mut groups = Vec::new();
        for group in head.split(" | [") {
            let group = group.trim_start_matches('[');
            let Some(end) = group.find(']') else { break };
            groups.push(&group[..end]);
        }
        for group in groups {
            if group.contains("..") {
                continue;
            }
            let parts: Vec<String> = group
                .split(',')
                .map(str::trim)
                .filter(|p| !p.is_empty())
                .map(|p| match p.strip_prefix('"') {
                    Some(text) => text.trim_end_matches('"').to_owned(),
                    None => ":".to_owned(),
                })
                .collect();
            let path = format!("/api/v1/{}", parts.join("/"));
            for method in &methods {
                if !ids
                    .iter()
                    .any(|(m, p, a)| m == method && *p == path && a.is_none())
                {
                    fix(format!("http/library.rs: the code routes {method} {path}"));
                }
            }
        }
    }

    // Words the other routers match on: slice arms, `Method::X, "word"` and `action == "word"`.
    let runs = source("runs.rs");
    let update = runs
        .split("pub fn update(")
        .nth(1)
        .and_then(|t| t.split("const SELECT").next())
        .unwrap()
        .to_owned();
    let mut regions = vec![("runs.rs (update)".to_owned(), update)];
    for file in [
        "http/library/video.rs",
        "http/devices/booking.rs",
        "http/devices/inspect.rs",
        "http/devices.rs",
        "http/watch.rs",
    ] {
        regions.push((file.to_owned(), source(file)));
    }
    for (file, text) in regions {
        let mut found: BTreeSet<String> = BTreeSet::new();
        for line in text.lines() {
            let line = line.trim();
            if line.starts_with('[') && line.contains("=>") {
                let pattern = line.split("=>").next().unwrap();
                found.extend(quoted(pattern).into_iter().map(str::to_owned));
            }
        }
        for piece in text.split("Method::").skip(1) {
            if let Some((_, after)) = piece.split_once(", \"")
                && piece.find(", \"").is_some_and(|at| at < 12)
                && let Some((word, _)) = after.split_once('"')
            {
                found.insert(word.to_owned());
            }
        }
        for key in ["action == \"", "rest == \""] {
            for piece in text.split(key).skip(1) {
                found.insert(piece.split('"').next().unwrap().to_owned());
            }
        }
        for word in found {
            if word.len() > 2
                && word.chars().all(|c| c.is_ascii_lowercase() || c == '-')
                && !words.contains(word.as_str())
            {
                fix(format!("{file}: the code matches the route part `{word}`"));
            }
        }
    }

    // Actions: the variants of the enum the account route takes.
    let accounts = source("accounts.rs");
    let Some(body) = accounts
        .split("enum Action {")
        .nth(1)
        .and_then(|t| t.split("\n}").next())
    else {
        fix("accounts.rs: the test cannot find `enum Action`".to_owned());
        return problems;
    };
    let mut skip = false;
    for line in body.lines() {
        let trimmed = line.trim();
        if trimmed.starts_with("#[serde(skip)]") {
            skip = true;
        } else if line.starts_with("    ")
            && !line.starts_with("     ")
            && trimmed
                .chars()
                .next()
                .is_some_and(|c| c.is_ascii_uppercase())
        {
            let name: String = trimmed
                .chars()
                .take_while(|c| c.is_ascii_alphanumeric())
                .collect();
            let id = format!("POST /api/account action={}", snake(&name));
            if !std::mem::take(&mut skip) && !guide.routes.contains_key(&id) {
                fix(format!(
                    "accounts.rs: the action `{}` has no section `{id}`",
                    snake(&name)
                ));
            }
        }
    }
    problems
}

// MARK: Drafting the guide

fn dump(table: &[routes::Route], seen: &[Seen], probes: &BTreeMap<(String, Who), u16>) -> String {
    let mut out = String::new();
    let mut order: Vec<&str> = Vec::new();
    for route in table {
        if !order.contains(&route.id.as_str()) {
            order.push(&route.id);
        }
    }
    for id in order {
        let mine: Vec<&Seen> = seen.iter().filter(|s| s.route == id).collect();
        let heading = match id.split_once(" action=") {
            Some((id, action)) => format!("`{id}` action `{action}`"),
            None => format!("`{id}`"),
        };
        let callers: Vec<&str> = Who::ALL
            .iter()
            .filter(|who| !matches!(probes[&(id.to_string(), **who)], 401 | 403))
            .map(|who| who.name())
            .collect();
        out += &format!(
            "### {heading}\n\nTODO.\n\n**Callers:** {}.\n\n",
            callers.join(", ")
        );
        let answers: Vec<String> = Who::ALL
            .iter()
            .map(|who| format!("{} {}", who.name(), probes[&(id.to_string(), *who)]))
            .collect();
        out += &format!("<!-- probes: {} -->\n\n", answers.join(", "));
        let mut access: BTreeMap<u16, Vec<&str>> = BTreeMap::new();
        for s in &mine {
            let who = access.entry(s.status).or_default();
            if !who.contains(&s.who.name()) {
                who.push(s.who.name());
            }
        }
        out += "**Status**\n\n| Status | Meaning |\n| --- | --- |\n";
        for status in access.keys() {
            out += &format!("| {status} | TODO |\n");
        }
        let mut query: BTreeMap<String, String> = BTreeMap::new();
        let mut parts: BTreeMap<String, String> = BTreeMap::new();
        let mut bodies: Vec<&Value> = Vec::new();
        for s in &mine {
            query.extend(s.query.iter().cloned());
            parts.extend(s.parts.iter().cloned());
            bodies.extend(s.request.iter());
        }
        if !query.is_empty() {
            out += "\n**Query**\n\n| Name | Type | Meaning |\n| --- | --- | --- |\n";
            for (name, value) in query {
                out += &format!("| {name} | {} | TODO |\n", simple(&value));
            }
        }
        if !bodies.is_empty() {
            out += "\n**Body**\n\n| Field | Type | Meaning |\n| --- | --- | --- |\n";
            out += &rows(&bodies);
        }
        if !parts.is_empty() {
            out += "\n**Parts**\n\n| Name | Type | Meaning |\n| --- | --- | --- |\n";
            for (name, value) in parts {
                out += &format!(
                    "| {name} | {} | TODO |\n",
                    if name == "file" {
                        "file"
                    } else {
                        simple(&value)
                    }
                );
            }
        }
        for status in access.keys() {
            let replies: Vec<&&Seen> = mine.iter().filter(|s| s.status == *status).collect();
            let json: Vec<&Value> = replies.iter().filter_map(|s| s.reply.as_ref()).collect();
            if !json.is_empty() {
                if *status >= 400
                    && json.iter().all(|v| {
                        own_fields(v)
                            .as_object()
                            .is_some_and(|o| o.len() == 1 && o.contains_key("error"))
                    })
                {
                    continue;
                }
                out += &format!(
                    "\n**Reply `{status}`**\n\n| Field | Type | Meaning |\n| --- | --- | --- |\n"
                );
                out += &rows(&json);
            } else if let Some(kind) = replies
                .iter()
                .find_map(|s| s.content_type.clone())
                .filter(|_| replies.iter().any(|s| !s.text.is_empty()))
            {
                out += &format!(
                    "\n**Reply `{status}` (`{}`)**\n",
                    kind.split(';').next().unwrap()
                );
            }
        }
        out += "\n";
    }
    out
}

fn simple(value: &str) -> &'static str {
    if value.parse::<i64>().is_ok() {
        "integer"
    } else if value == "true" || value == "false" {
        "boolean"
    } else {
        "string"
    }
}

#[derive(Default)]
struct Column {
    kinds: Vec<String>,
    present: usize,
}

fn rows(values: &[&Value]) -> String {
    let mut columns: BTreeMap<String, Column> = BTreeMap::new();
    let mut parents: BTreeMap<String, usize> = BTreeMap::new();
    fn walk(
        value: &Value,
        path: &str,
        columns: &mut BTreeMap<String, Column>,
        parents: &mut BTreeMap<String, usize>,
    ) {
        match value {
            Value::Object(members) => {
                *parents.entry(path.to_owned()).or_default() += 1;
                for (key, member) in members {
                    let at = if path.is_empty() {
                        key.clone()
                    } else {
                        format!("{path}.{key}")
                    };
                    let column = columns.entry(at.clone()).or_default();
                    column.present += 1;
                    let kind = guide::infer(&[member]);
                    if !column.kinds.contains(&kind) {
                        column.kinds.push(kind);
                    }
                    walk(member, &at, columns, parents);
                }
            }
            Value::Array(items) => {
                let at = format!("{path}[]");
                for item in items {
                    if item.is_object() {
                        walk(item, &at, columns, parents);
                    }
                }
            }
            _ => {}
        }
    }
    for value in values {
        if let Value::Array(items) = value {
            for item in items {
                walk(item, "[]", &mut columns, &mut parents);
            }
        } else {
            walk(value, "", &mut columns, &mut parents);
        }
    }
    let mut out = String::new();
    for (path, column) in &columns {
        let parent = path.rsplit_once('.').map_or("", |(p, _)| p);
        let total = if parent.is_empty() && !path.starts_with("[]") {
            values.len()
        } else {
            *parents.get(parent).unwrap_or(&column.present)
        };
        let optional = if column.present < total { "?" } else { "" };
        let mut kinds: Vec<String> = column
            .kinds
            .iter()
            .flat_map(|k| k.split('|'))
            .map(str::to_owned)
            .collect::<BTreeSet<_>>()
            .into_iter()
            .collect();
        if kinds.iter().any(|k| k == "number") {
            kinds.retain(|k| k != "integer");
        }
        out += &format!("| {path} | {}{optional} | TODO |\n", kinds.join("\\|"));
    }
    out
}
