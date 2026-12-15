mod android;
mod doctor;
mod external;
mod inputs;
mod ios;
mod network;
mod probe;
mod profile;
mod setup;

use std::path::Path;

use serde_json::{Map, Value, json};
use tether_fleet_client::http_client::HttpClient;
use tether_fleet_client::render::print_json;
use tether_fleet_client::session::exit;
use tether_fleet_client::spec::{self, FleetDeviceAccess, Opt, Parsed};
use tether_fleet_client::{Globals, fleet_mcp, flow, library};

const HELP: &str = "tether-fleet — control a remote fleet without a local Mac or daemon

Usage: tether-fleet [--hub <origin>] <command> [options] [--json]

  login [origin]           Verify TETHER_HUB_API_TOKEN and save only the hub origin
  logout                   Forget the saved origin, without revoking any tokens
  devices list             [--platform ios|android] [--kind simulator|emulator] [--model MODEL]
                           [--min-os VERSION] [--max-os VERSION] [--capabilities LIST] (device control token)
  builds list              [--limit 1..100] [--page 0..] [--app-id ID] [--platform ios|android]
  builds latest            --app-id ID --platform ios|android [--label exact-label]
  builds upload <file>     .apk, .app.zip, .tar.gz or .tgz (write token)
  run [--platform ios|android] [--mac NAME] [--junit FILE] -- <command> [args…]
                           Run a local suite on a held Fleet device, booting if needed
  runs import <report.xml> Publish JUnit test names and outcomes [--build ID] [--share-messages]
  runs list                [--limit 1..100] [--build ID] [--status STATUS] [--flow NAME]
  flow check <paths>…      Validate files or directories offline
  flow run <paths>…        Use --device NAME, --session ID, or --parallel N with --build ID or --platform ios|android
  flow import <paths>…     Convert YAML or review code offline with --from maestro|xcuitest|espresso|appium
  mcp [origin]             Serve Fleet MCP on stdio (read-only by default)

Local host tools, without --hub:
  doctor [ios|android]     Check local host tools without starting devices (--json)
  doctor hub               Check the local hub port (--listen <address>, --json)
  doctor net-filter        Require Tether Network approval and a matching version (Mac, --json)
  setup [ios|android]      Guide Xcode or Android SDK setup in a local terminal
  migrate net-filter       Upgrade the network filter from that app

Hub: --hub overrides TETHER_HUB_URL and the saved origin. HTTPS only except loopback.
Use TETHER_HUB_API_TOKEN for API access. For flow run, set a separate write token
in TETHER_HUB_RUN_TOKEN to record results. Tokens are never accepted as arguments.
Use tether-fleet <command> --help for options.";

const COMMON: &[Opt] = &[
    Opt::value("hub", "origin", "Trusted Fleet origin."),
    Opt::flag("json", "Print machine-readable output."),
    Opt::flag("help", "Show command help.").short('h'),
];
const SELECT: &[Opt] = &[
    Opt::value("device", "name", "Exact fleet device name.").short('d'),
    Opt::value("timeout", "seconds", "Alias for --within."),
];
const DEVICES: &[Opt] = &[
    Opt::value("platform", "platform", "ios or android."),
    Opt::value("kind", "kind", "simulator or emulator."),
    Opt::value("model", "model", "Exact reported model."),
    Opt::value("min-os", "version", "Inclusive numeric minimum OS version."),
    Opt::value("max-os", "version", "Inclusive numeric maximum OS version."),
    Opt::value(
        "capabilities",
        "names",
        "Comma-separated required Mac features.",
    ),
];
const BUILDS: &[Opt] = &[
    Opt::value("limit", "count", "Page size, 1–100 (default 10)."),
    Opt::value("page", "number", "Zero-based page number."),
    Opt::value("platform", "platform", "ios or android."),
    Opt::value(
        "app-id",
        "id",
        "Filter by app, or assign an upload to an app.",
    ),
    Opt::value("status", "status", "Initial review status for an upload."),
    Opt::value("version-name", "name", "Display version for an upload."),
    Opt::value(
        "build-number",
        "number",
        "Display build number for an upload.",
    ),
    Opt::value(
        "label",
        "label",
        "Label for an upload or exact match for latest.",
    ),
    Opt::value("comment", "text", "First comment on the uploaded build."),
];
const RUNS: &[Opt] = &[
    Opt::flag(
        "share-messages",
        "Import only. Share failure and error message attributes with the team.",
    ),
    Opt::value("limit", "count", "Page size, 1–100 (default 10)."),
    Opt::value("build", "id", "Build ID."),
    Opt::value("before", "cursor", "Next page cursor."),
    Opt::value("after", "cursor", "Previous page cursor."),
    Opt::value("flow", "name", "Flow name."),
    Opt::value("context", "text", "Branch, commit, app, author or run ID."),
    Opt::value("status", "state", "running, passed, failed or aborted."),
    Opt::value("failure-kind", "kind", "Run cause, product or environment."),
    Opt::value(
        "flow-failure-kind",
        "kind",
        "Failed flow cause, product or environment.",
    ),
    Opt::value("ci", "boolean", "true for CI or false for manual runs."),
    Opt::value(
        "has-selector-patch",
        "boolean",
        "Whether a matching failed flow has a selector patch to review.",
    ),
    Opt::value(
        "flaky",
        "boolean",
        "Whether any matching flow passed on retry.",
    ),
];

fn main() {
    let token = std::env::var("TETHER_HUB_API_TOKEN").ok();
    let writer = std::env::var("TETHER_HUB_RUN_TOKEN").ok();
    unsafe {
        std::env::remove_var("TETHER_HUB_API_TOKEN");
        std::env::remove_var("TETHER_HUB_RUN_TOKEN");
    }
    let Some(args) = std::env::args_os()
        .skip(1)
        .map(|arg| arg.into_string().ok())
        .collect::<Option<Vec<_>>>()
    else {
        eprintln!("tether-fleet: arguments must be UTF-8");
        std::process::exit(exit::USAGE);
    };
    let code = run(&args, token.as_deref(), writer.as_deref()).unwrap_or_else(|error| {
        eprintln!("tether-fleet: {error}");
        exit::USAGE
    });
    std::process::exit(code);
}

fn command(args: &[String]) -> Result<&str, String> {
    let mut words = args.iter();
    while let Some(word) = words.next() {
        match word.as_str() {
            "--hub" => {
                words.next().ok_or("--hub needs an origin")?;
            }
            "--json" => (),
            flag if flag.starts_with("--hub=") => (),
            other => return Ok(other),
        }
    }
    Err("missing command; try tether-fleet --help".into())
}

fn run(args: &[String], token: Option<&str>, writer: Option<&str>) -> Result<i32, String> {
    let name = command(args)?;
    let mut options = COMMON.iter().collect::<Vec<_>>();
    match name {
        "doctor" => return doctor::run(args),
        "setup" => return setup::run(args),
        "migrate" => return network::run(args),
        "-V" | "--version" => {
            println!("tether-fleet {}", env!("CARGO_PKG_VERSION"));
            return Ok(exit::OK);
        }
        "-h" | "--help" | "help" => {
            println!("{HELP}");
            return Ok(exit::OK);
        }
        "login" | "logout" => (),
        "devices" => options.extend(DEVICES),
        "builds" => options.extend(BUILDS),
        "runs" => options.extend(RUNS),
        "run" => {
            options.extend(external::OPTIONS);
            options.extend(flow::OPTIONS.iter().filter(|opt| {
                matches!(
                    opt.long,
                    "session"
                        | "build"
                        | "no-install"
                        | "admission-timeout"
                        | "share-video"
                        | "share-live"
                        | "ci-provider"
                        | "ci-branch"
                        | "ci-commit"
                        | "ci-job-url"
                )
            }));
        }
        "mcp" => options.extend(fleet_mcp::OPTIONS),
        "flow" => {
            options.extend(SELECT);
            options.extend(
                flow::OPTIONS
                    .iter()
                    .filter(|option| !matches!(option.long, "hub" | "record-hub" | "build-id")),
            );
        }
        _ => return Err("unknown command; try tether-fleet --help".into()),
    }
    let mut parsed = spec::parse(args, &options)?;
    if parsed.has("help") {
        println!("{HELP}\n\n{name} options:");
        for option in options {
            let value = option
                .value
                .map(|value| format!(" <{value}>"))
                .unwrap_or_default();
            println!("  --{}{value}\n      {}", option.long, option.help);
        }
        return Ok(exit::OK);
    }
    if (name != "run" && !parsed.rest.is_empty())
        || parsed.positionals.first().map(String::as_str) != Some(name)
    {
        return Err("unexpected arguments; try tether-fleet --help".into());
    }
    if name != "run" {
        parsed.positionals.remove(0);
    }
    for option in options {
        if !matches!(
            option.long,
            "var" | "secret" | "include-tags" | "exclude-tags" | "env"
        ) && parsed.values(option.long).len() > 1
        {
            return Err(format!("pass --{} only once", option.long));
        }
    }
    let json = parsed.has("json");
    let hub = parsed.value("hub");
    let words = parsed
        .positionals
        .iter()
        .map(String::as_str)
        .collect::<Vec<_>>();
    if name == "run" {
        if words != ["run"] || parsed.rest.is_empty() || json {
            return Err(
                "use tether-fleet run [options] -- <command> [args…] without --json".into(),
            );
        }
        parsed.set_default_hub(profile::origin(hub)?);
        return flow::external(&parsed, token, writer, external::devices);
    }
    if name == "runs" {
        if let ["import", path] = words.as_slice() {
            for option in RUNS {
                if option.long != "build" && parsed.value(option.long).is_some() {
                    return Err(format!("--{} only applies to runs list", option.long));
                }
            }
            let origin = profile::origin(hub)?;
            let writer = writer
                .filter(|v| !v.trim().is_empty())
                .ok_or("Set TETHER_HUB_RUN_TOKEN for runs import")?;
            let client = HttpClient::hub(&origin, "--hub", Some(writer))
                .map_err(|error| error.replace("TETHER_HUB_API_TOKEN", "TETHER_HUB_RUN_TOKEN"))?;
            let report = flow::import_junit(client, &parsed, path)?;
            if json {
                print_json(&report);
            } else {
                println!(
                    "Run {} · {} tests, {} failed, {} skipped",
                    report["id"].as_str().unwrap_or_default(),
                    report["total"],
                    report["failed"],
                    report["skipped"]
                );
            }
            return Ok(match report["status"].as_str() {
                Some("passed") => exit::OK,
                Some("failed") => exit::FAILED,
                _ => exit::USAGE,
            });
        }
        if parsed.has("share-messages") {
            return Err("--share-messages requires runs import".into());
        }
    }
    if name == "flow" {
        flow::validate(&parsed)?;
        if words[0] == "run" {
            let origin = profile::origin(hub)?;
            parsed.set_default_hub(origin);
        } else if hub.is_some()
            || parsed.value("device").is_some()
            || parsed.value("timeout").is_some()
        {
            return Err("--hub, --device and --timeout require flow run".into());
        }
        if parsed.positionals[0] != "import" {
            let paths = inputs::expand(&parsed.positionals[1..])?;
            parsed.positionals.truncate(1);
            parsed.positionals.extend(paths);
        }
        return Ok(flow::run(
            &parsed,
            &Globals {
                json,
                ..Globals::default()
            },
            token,
            writer,
        ));
    }
    if name == "logout" && words.is_empty() && hub.is_none() {
        profile::forget()?;
        if json {
            print_json(&json!({"ok":true}));
        } else {
            println!("Forgot the saved fleet origin.");
        }
        return Ok(exit::OK);
    }
    let explicit = match (name, words.as_slice()) {
        ("login" | "mcp", [origin]) if hub.is_none() => Some(*origin),
        ("login" | "mcp", [])
        | ("devices" | "builds" | "runs", ["list"])
        | ("builds", ["latest"])
        | ("builds", ["upload", _]) => hub,
        _ => return Err(format!("invalid arguments; try tether-fleet {name} --help")),
    };
    let origin = profile::origin(explicit)?;
    if name == "mcp" {
        if json {
            return Err("mcp uses JSON-RPC on stdio; omit --json".into());
        }
        let access = FleetDeviceAccess::parse(&parsed)?;
        return Ok(fleet_mcp::run(
            &origin,
            token,
            parsed.has("allow-screenshots"),
            access,
        ));
    }
    let client = HttpClient::hub(&origin, "--hub", token)?;
    if name == "login" {
        library::list(
            &client,
            "builds",
            &Map::from_iter([("limit".into(), json!(1))]),
        )?;
        let origin = client.hub_origin();
        profile::save(&origin)?;
        if json {
            print_json(&json!({"origin":origin}));
        } else {
            println!("Verified {origin}. Saved the origin only.");
        }
    } else if words == ["latest"] {
        let build = latest(&client, &parsed)?;
        if json {
            print_json(&build);
        } else {
            println!("{}", build["id"]);
        }
    } else if let ["upload", path] = words.as_slice() {
        if ["limit", "page", "platform"]
            .iter()
            .any(|key| parsed.value(key).is_some())
        {
            return Err("--limit, --page and --platform require builds list".into());
        }
        let fields = [
            ("app-id", "app_id"),
            ("version-name", "version_name"),
            ("build-number", "build_number"),
            ("label", "label"),
            ("comment", "comment"),
            ("status", "status"),
        ]
        .into_iter()
        .filter_map(|(flag, key)| parsed.value(flag).map(|value| (key, value)))
        .collect::<Vec<_>>();
        let build = library::upload(&client, Path::new(path), &fields)?;
        if json {
            print_json(&build);
        } else {
            println!("Uploaded build {} (app {}).", build["id"], build["app_id"]);
        }
    } else {
        let page = library::list(&client, name, &filters(name, &parsed)?)?;
        if json {
            print_json(&page);
        } else {
            print_rows(name, page["items"].as_array().unwrap());
        }
    }
    Ok(exit::OK)
}

fn latest(client: &HttpClient, parsed: &Parsed) -> Result<Value, String> {
    for option in BUILDS {
        if !matches!(option.long, "app-id" | "platform" | "label")
            && parsed.value(option.long).is_some()
        {
            return Err(format!("--{} does not apply to builds latest", option.long));
        }
    }
    let app = parsed
        .value("app-id")
        .and_then(|raw| raw.parse::<i64>().ok())
        .filter(|id| *id > 0)
        .ok_or("builds latest requires a positive --app-id")?;
    let platform = parsed
        .value("platform")
        .filter(|value| matches!(*value, "ios" | "android"))
        .ok_or("builds latest requires --platform ios or android")?;
    let label = parsed.value("label");
    if label.is_some_and(|text| {
        text.is_empty()
            || text.trim() != text
            || text.chars().count() > 100
            || text.chars().any(char::is_control)
    }) {
        return Err("use an exact, nonblank --label of at most 100 characters".into());
    }
    let limit = if label.is_some() { 100 } else { 1 };
    for page in 0..100 {
        let filters = Map::from_iter([
            ("appId".into(), json!(app)),
            ("platform".into(), json!(platform)),
            ("limit".into(), json!(limit)),
            ("page".into(), json!(page)),
        ]);
        let response = library::list(client, "builds", &filters)?;
        let items = response["items"].as_array().ok_or("Invalid build list")?;
        for build in items {
            if build["app_id"] != app
                || build["platform"] != platform
                || !build["id"].as_i64().is_some_and(|id| id > 0)
            {
                return Err("The hub returned a build outside the requested selection.".into());
            }
            if label.is_none_or(|value| build["version_label"] == value) {
                return Ok(build.clone());
            }
        }
        if items.len() < limit
            || response["total"]
                .as_u64()
                .is_some_and(|total| total <= ((page + 1) * limit) as u64)
        {
            return Err("No build matches this app, platform and label selection.".into());
        }
    }
    Err("No match in the newest 10,000 builds. Choose a build ID explicitly.".into())
}

fn filters(name: &str, parsed: &Parsed) -> Result<Map<String, Value>, String> {
    let mut filters = Map::new();
    for flag in match name {
        "builds" => BUILDS,
        "devices" => DEVICES,
        "runs" => RUNS,
        _ => &[],
    } {
        let Some(value) = parsed.value(flag.long) else {
            continue;
        };
        let key = match flag.long {
            "app-id" => "appId",
            "min-os" => "minOs",
            "max-os" => "maxOs",
            "build" => "buildId",
            "failure-kind" => "failureKind",
            "flow-failure-kind" => "flowFailureKind",
            "has-selector-patch" => "hasSelectorPatch",
            "status" | "version-name" | "build-number" | "label" | "comment"
                if name == "builds" =>
            {
                return Err(format!("--{} requires builds upload", flag.long));
            }
            other => other,
        };
        let field = match key {
            "limit" | "page" | "appId" | "buildId" | "before" | "after" => json!(
                value
                    .parse::<i64>()
                    .map_err(|_| format!("--{} requires an integer", flag.long))?
            ),
            "ci" | "flaky" | "hasSelectorPatch" => json!(
                value
                    .parse::<bool>()
                    .map_err(|_| format!("--{} requires true or false", flag.long))?
            ),
            _ => json!(value),
        };
        filters.insert(key.into(), field);
    }
    Ok(filters)
}

fn print_rows(name: &str, rows: &[Value]) {
    let columns: &[&str] = match name {
        "devices" => &[
            "sessionId",
            "name",
            "platform",
            "osVersion",
            "state",
            "busy",
            "host",
        ],
        "builds" => &[
            "id",
            "name",
            "platform",
            "version_name",
            "build_number",
            "status_label",
        ],
        _ => &["id", "status", "passed", "failed", "skipped", "failureKind"],
    };
    println!("{}", columns.join("\t"));
    for row in rows {
        let cells = columns
            .iter()
            .map(|key| match &row[key] {
                Value::String(text) => text.chars().filter(|ch| !ch.is_control()).collect(),
                scalar @ (Value::Bool(_) | Value::Number(_)) => scalar.to_string(),
                _ => "-".into(),
            })
            .collect::<Vec<_>>();
        println!("{}", cells.join("\t"));
    }
}
