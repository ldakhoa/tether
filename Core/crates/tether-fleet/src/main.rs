mod admin;
mod android;
mod baseline;
mod bookings;
mod builder;
mod component;
mod doctor;
mod external;
mod inputs;
mod ios;
mod join;
mod login;
mod network;
mod pool;
mod probe;
mod service;
mod setup;
mod workers;
mod wsl;

use std::path::Path;

use serde_json::{Map, Value, json};
use tether_fleet_client::caller::{self, Caller};
use tether_fleet_client::http_client::HttpClient;
use tether_fleet_client::problem::{Problem, wants_json};
use tether_fleet_client::render::print_json;
use tether_fleet_client::session::exit;
use tether_fleet_client::spec::{self, FleetDeviceAccess, Opt, Parsed};
use tether_fleet_client::token::{self, Given};
use tether_fleet_client::{Globals, choosing, fleet_mcp, flow, library, profile};
use tether_hub_link::reader_gone;
use tether_hub_link::refusal::Code;

const HELP: &str = "tether-fleet — control a remote fleet without a local Mac or daemon

Usage: tether-fleet [--hub <origin>] [--token-file <path>] <command> [options] [--json]

  --version                Print the installed Fleet client version
  login [origin]           Verify TETHER_HUB_API_TOKEN and save only the hub origin
  login [origin] --browser Get a token by agreeing on the hub's page, into --token-file <path>
                           (private) or printed once with --print [--name TEXT]
  borrow [DEVICE]          Get a device of your own by its name, such as \"iPhone 17 Pro\" --os 27.1;
                           with -- COMMAND for as long as the command runs (see borrow --help)
  return [NAME]            Give a borrowed device back [--all]
  device connect NAME      Hold one device in the background; then device tap, screenshot, flow …
                           (see tether-fleet device --help)
  whoami                   What the token may do: kind, pools, limits, expiry and the hub's version
  token status             The same as whoami
  logout                   Forget the saved origin, without revoking any tokens
  devices list             [--platform ios|android] [--kind simulator|emulator] [--model MODEL]
                           [--min-os VERSION] [--max-os VERSION] [--capabilities LIST] [--tag LIST]
                           [--form FORM] [--image-tag TAG] [--service-tier TIER] [--pool NAME]
                           [--baseline NAME[@VERSION]] [--physical] (device control token)
  devices explain          [list filters] [--session ID [--revision REV]] [--require KEY=VALUE,...]
                           [--build ID] Check availability, exact traits and whether a build runs
                           there, without claiming
  devices catalog          [list filters but --baseline] [--require KEY=VALUE,...] List devices a Mac could make
  baselines                List what the disposable workers you may use start from (device control token)
  bookings list            [--run ID] List this token’s unfinished bookings and direct holds
  bookings stats           Show this token’s recent booking outcomes and timings by revision
                           [--since 24h|7d] From the hub's history instead, across restarts
  bookings new-id          Generate an ID locally before requesting a device
                           [--from-ci] The run ID made from this CI run's own IDs
  bookings create ID       What the device must be ([list filters] [--kind device] [--os-version VERSION]
                           [--image NAME] [--baseline NAME[@VERSION]]
                           [--create [--allow-download]]), or
                           --candidates ID:REV,... or --session ID --revision REV
                           [--service-tier TIER [--keep LIST | --except LIST]] [--label TEXT]
                           [--lease-seconds N] [--max-lease-seconds N] [--wait-seconds N] [--run ID]
                           [--require KEY=VALUE,...] [--meta KEY=VALUE] [--no-run]
                           [--agent-label TEXT] [--booking-meta KEY=VALUE]
  bookings renew ID        --lease-seconds N (total from attachment)
  bookings status ID       [--wait-seconds 1..5] Look up the original reservation
  bookings wait ID         [--wait-seconds N] Wait until it has its device or is over (300 seconds,
                           or as long as making the device may take);
                           with --any-change until anything about it changes
  bookings handover ID     [--allow files,ports,adb,commands] Make a secret with which somebody
                           else can finish this booking, and only this one (shown once)
  bookings revoke-handover ID  End that secret; a device it holds is free again
  bookings cancel ID       Stop waiting or end the connection
  bookings close-run ID    Cancel this token’s bookings for a run and stop new ones
  builder setup PROJECT    Print a project address for an agent from the Mac’s write token
  builder local            Build a reviewed revision here with --commit SHA --repo URL --branch NAME
                           and --make TARGET or --project FILE --scheme NAME --output NEW_DIR
  builder check [PROJECT@ID]  Check the hub, agent ID and recent Mac availability [--commit SHA]
  builder serve PROJECT    Build for --allow-agent ID with --commit SHA or --trust-branch
                           --repo URL --branch NAME --project FILE --scheme NAME
  builder request NAME@ID  --commit SHA  Ask for an iOS simulator build and print its ID
  builder status ID        Follow a build request with the same device token [--wait SECONDS]
  builder cancel ID        Cancel an unfinished request; no device is held by the builder
  builds list              [--limit 1..100] [--page 0..] [--app-id ID] [--platform ios|android]
                           [--target simulator|device]
  builds latest            --app-id ID --platform ios|android [--label exact-label]
                           [--target simulator|device]
  builds upload <file>     .apk, .zip, .tar.gz, .tgz or a signed .ipa (write token)
  apps list                The apps of the build library
  apps create              --name NAME --bundle-id ID --platform ios|android|both (write token)
                           Add an app before its first build; an upload of that ID goes to it
  run [--platform ios|android] [--mac NAME] [--timings] [--command-timeout SECONDS] [--junit FILE] -- <command> [args…]
                           Run a local suite on a held Fleet device, booting if needed
  runs import <report.xml> Publish JUnit test names and outcomes [--build ID] [--share-messages]
  runs list                [--limit 1..100] [--build ID] [--status STATUS] [--flow NAME]
  flow check <paths>…      Validate files or directories offline
  flow run <paths>…        Use --device NAME, --session ID, or --parallel N with --build ID or --platform ios|android
  flow import <paths>…     Convert YAML or review code offline with --from maestro|xcuitest|espresso|appium
                           Add --finish-with AGENT --build ID to have your own agent write the missing steps
  mcp [origin]             Serve Fleet MCP on stdio (read-only by default)
  admin <command>          Look after the hub itself with an administrator token: status, holds,
                           release, hosts, drain, resume, pools, tokens, events, usage, settings
                           (see tether-fleet admin --help)

Local host tools, without --hub:
  join ['<link>']          Lend Android emulators of this Linux machine or Windows PC to a fleet
                           (join status, join leave; see join --help)
  doctor [ios|android]     Check local host tools without starting devices (--json)
  doctor hub               Check a local port (--listen) or Fleet health (--hub <origin>, --json)
  baseline list|show|create|check|remove <pool>  Manage versioned device recipes (--json)
  baseline prepare|save <pool> <name@version>  Set up one device and save it for every worker
  pool status|drain|resume <absolute-path>  Manage local worker admission (--json)
  worker check|setup|run|status|forget|recover|empty <file>  Keep disposable workers ready
  worker serve             Serve one disposable Android device or an opt-in iOS simulator for one lease
  service install|status|start|stop|restart|logs|print|remove <workers-file>
                           Run the workers of this machine as a service
  update [--check]         Update a Linux workers service from a release (see update --help)
  doctor worker            Inspect worker cleanup markers (--state-dir <path>, --pool-slot <path>, --json)
  doctor workers <file>    Compare a pool's devices with its records and name what to recover (--json)
  doctor net-filter        Require Tether Network approval and a matching version (Mac, --json)
  instructions [testing|flows|migration|ci|cloud]
                           Print what an agent should know, as the MCP server's guide gives it
  instructions cloud --export-skill DIR
                           Create DIR/tether-cloud with the complete skill and check script
  setup [ios|android]      Guide Xcode or Android SDK setup in a local terminal
  setup agent <client>     Connect a coding agent to the hub: shows the change, --write makes it
  component list|install|remove  The iOS runtimes and Android images of this Mac (--json)
  migrate net-filter       Upgrade the network filter from that app

Hub: --hub overrides TETHER_HUB_URL and the saved origin. HTTPS only except loopback.
Use TETHER_HUB_API_TOKEN for API access, or name a private file that holds the token with
--token-file or TETHER_HUB_API_TOKEN_FILE. For flow run, set a separate write token
in TETHER_HUB_RUN_TOKEN to record results. Tokens are never accepted as arguments.
TETHER_FLEET_AGENT names your agent to the hub (--agent-label). Bookings take the run of
TETHER_FLEET_RUN, or in CI one made from the service's IDs, unless --run or --no-run says.
TETHER_FLEET_BASELINE names what a disposable device starts from where --baseline does not.
Exit status: 0 done, 1 failed, 2 usage or setup, 3 no hub, 10 refused, 11 no device was free,
12 the hold ended during run. With --json a failure is one object on standard error.
Use tether-fleet <command> --help for options.";

const COMMON: &[Opt] = &[
    Opt::value("hub", "origin", "Trusted Fleet origin."),
    token::OPTION,
    Opt::flag("json", "Print machine-readable output."),
    Opt::flag("help", "Show command help.").short('h'),
];
const SELECT: &[Opt] = &[
    Opt::value("device", "name", "Exact fleet device name.").short('d'),
    Opt::value("timeout", "seconds", "Alias for --within."),
];
const REQUIRE: Opt = Opt::value(
    "require",
    "key=value,...",
    "Check form, abi, image, gpu, modelKey, retention, network, adb, metro, play_services, isolation or tags (tag=ci,tag=gpu). device_location=eu or us is the operator's declaration. egress=system_proxy checks Android proxy support only.",
);
const PIN: &[Opt] = &[
    Opt::value("session", "id", "Explain only this session ID."),
    Opt::value(
        "revision",
        "revision",
        "Check the discovery revision with --session.",
    ),
];
/// For `devices` alone: which kind of device, a build it should run and what it starts from.
const ABOUT: &[Opt] = &[
    Opt::flag(
        "physical",
        "The lab phones your token's pool names, never a virtual device. With explain, also the ones it does not name.",
    ),
    Opt::value(
        "build",
        "id",
        "Explain also whether this library build runs on each device.",
    ),
    choosing::BASELINE,
];
const DEVICES: &[Opt] = &[
    Opt::value("platform", "platform", "ios or android."),
    flow::KIND,
    flow::MODEL,
    flow::MIN_OS,
    flow::MAX_OS,
    flow::CAPABILITIES,
    flow::TAG,
    flow::POOL,
    choosing::FORM,
    choosing::IMAGE_TAG,
    Opt::value(
        "service-tier",
        "stock|lean|slim",
        "Only devices whose Mac takes a start with this service tier.",
    ),
];
const BUILDS: &[Opt] = &[
    Opt::value("limit", "count", "Page size, 1–100 (default 20)."),
    Opt::value("page", "number", "Zero-based page number."),
    Opt::value("platform", "platform", "ios or android."),
    Opt::value(
        "target",
        "target",
        "iOS builds for a simulator or a real device; every APK is listed with both.",
    ),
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
const APPS: &[Opt] = &[
    Opt::value("name", "name", "The new app's name."),
    Opt::value("bundle-id", "id", "Its bundle ID or Android package name."),
    Opt::value("platform", "platform", "ios, android or both."),
];
const RUNS: &[Opt] = &[
    Opt::flag(
        "share-messages",
        "Import only. Share failure and error message attributes with the team.",
    ),
    Opt::value("limit", "count", "Page size, 1–100 (default 50)."),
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

const EXPORT_SKILL: Opt = Opt::value(
    "export-skill",
    "directory",
    "Cloud only. Create a new tether-cloud folder in this agent skills directory.",
);

fn main() {
    let given = Given::from_environment();
    let admin = admin::given();
    let writer = std::env::var("TETHER_HUB_RUN_TOKEN").ok();
    unsafe {
        std::env::remove_var(token::VARIABLE);
        std::env::remove_var(token::FILE_VARIABLE);
        std::env::remove_var("TETHER_HUB_RUN_TOKEN");
        std::env::remove_var(tether_hub_link::administration::TOKEN_VARIABLE);
        std::env::remove_var(tether_hub_link::administration::TOKEN_FILE_VARIABLE);
    }
    let Some(args) = std::env::args_os()
        .skip(1)
        .map(|arg| arg.into_string().ok())
        .collect::<Option<Vec<_>>>()
    else {
        eprintln!("tether-fleet: arguments must be UTF-8");
        std::process::exit(exit::USAGE);
    };
    let code = reader_gone::run(|| {
        run(&args, &given, &admin, writer.as_deref())
            .unwrap_or_else(|problem| problem.report("tether-fleet", wants_json(&args)))
    });
    std::process::exit(code.unwrap_or(reader_gone::STATUS.into()));
}

fn command(args: &[String]) -> Result<&str, String> {
    let mut words = args.iter();
    while let Some(word) = words.next() {
        match word.as_str() {
            "--hub" => {
                words.next().ok_or("--hub needs an origin")?;
            }
            token::FILE_OPTION => {
                words.next().ok_or("--token-file needs a path")?;
            }
            "--json" => (),
            flag if flag.starts_with("--hub=") || flag.starts_with("--token-file=") => (),
            other => return Ok(other),
        }
    }
    Err("missing command; try tether-fleet --help".into())
}

fn run(
    args: &[String],
    given: &Given,
    admin: &Given,
    writer: Option<&str>,
) -> Result<i32, Problem> {
    let name = command(args)?;
    let mut options = COMMON.iter().collect::<Vec<_>>();
    match name {
        "doctor" => return Ok(doctor::run(args)?),
        "pool" => return Ok(pool::run(args)?),
        "baseline" => return Ok(baseline::run(args)?),
        "worker" => return Ok(workers::run(args)?),
        // Its words are read in order, so it comes first.
        "service" if args.first().is_some_and(|word| word == name) => {
            return Ok(service::run(&args[1..]));
        }
        "service" => return Err("Put service first: tether-fleet service status --json.".into()),
        "update" if args.first().is_some_and(|word| word == name) => {
            return Ok(service::update(&args[1..]));
        }
        "update" => return Err("Put update first: tether-fleet update --check.".into()),
        // As for service: a link and its options are read in order.
        "join" if args.first().is_some_and(|word| word == name) => {
            return Ok(join::run(&args[1..]));
        }
        "join" => return Err("Put join first: tether-fleet join status --json.".into()),
        "setup"
            if args
                .iter()
                .skip_while(|word| *word != name)
                .nth(1)
                .is_some_and(|word| word == "agent") =>
        {
            return Ok(setup::agent::run(args, COMMON, given)?);
        }
        "setup" => return Ok(setup::run(args)?),
        "component" => return Ok(component::run(args)?),
        "admin" => return admin::run(args, admin),
        "migrate" => return Ok(network::run(args)?),
        "device" => {
            return Ok(tether_fleet_client::hold::run(
                args,
                given,
                &profile::origin,
            ));
        }
        "borrow" => {
            return Ok(tether_fleet_client::hold::borrow(
                args,
                given,
                &profile::origin,
            ));
        }
        "return" => return Ok(tether_fleet_client::hold::give_back(args)),
        "lend" => {
            return Err(if cfg!(target_os = "macos") {
                "The devices of a Mac are lent with tether lend."
            } else {
                "Only a Mac makes devices on demand: tether lend is for Macs. This machine lends Android emulators with tether-fleet join (docs/fleet-disposable-workers.md)."
            }
            .into());
        }
        "-V" | "--version" => {
            println!("tether-fleet {}", env!("CARGO_PKG_VERSION"));
            return Ok(exit::OK);
        }
        "-h" | "--help" | "help" => {
            println!("{HELP}");
            return Ok(exit::OK);
        }
        "logout" | "whoami" | "token" | "baselines" => (),
        "instructions" => options.push(&EXPORT_SKILL),
        "login" => options.extend(login::OPTIONS),
        "devices" => options.extend(DEVICES.iter().chain(PIN).chain(ABOUT).chain([&REQUIRE])),
        "bookings" => options.extend(bookings::options(PIN)),
        "builder" => options.extend(builder::OPTIONS),
        "apps" => options.extend(APPS),
        "builds" => options.extend(BUILDS),
        "runs" => options.extend(RUNS),
        "run" => {
            options.extend(external::OPTIONS);
            options.extend(DEVICES.iter().filter(|option| option.long != "platform"));
            options.extend(flow::OPTIONS.iter().filter(|opt| {
                matches!(
                    opt.long,
                    "session"
                        | "keep"
                        | "except"
                        | "strict-tier"
                        | "baseline"
                        | "retention"
                        | "build"
                        | "no-install"
                        | "admission-timeout"
                        | "meta"
                        | "agent-label"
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
            options.extend(flow::OPTIONS.iter().filter(|option| {
                !matches!(
                    option.long,
                    "hub" | "record-hub" | "build-id" | "token-file"
                )
            }));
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
            "var" | "secret" | "include-tags" | "exclude-tags" | "env" | "meta" | "booking-meta"
        ) && parsed.values(option.long).len() > 1
        {
            return Err(format!("pass --{} only once", option.long).into());
        }
    }
    let json = parsed.has("json");
    let hub = parsed.value("hub");
    // Read only by a command that sends it: a wrong file stops no other command.
    let read_token = |origin: &str| given.resolve_for(parsed.value("token-file"), Some(origin));
    let words = parsed
        .positionals
        .iter()
        .map(String::as_str)
        .collect::<Vec<_>>();
    let connect = |hub| -> Result<HttpClient, Problem> {
        let origin = profile::origin(hub)?;
        let token = read_token(&origin)?;
        Ok(HttpClient::hub(&origin, "--hub", token.as_deref())?)
    };
    if name == "instructions" {
        if let Some(path) = parsed.value("export-skill") {
            if words != ["cloud"] {
                return Err("Use instructions cloud --export-skill DIR.".into());
            }
            let folder = tether_fleet_client::skill::cloud::export(Path::new(path))?;
            if json {
                print_json(
                    &json!({"topic":"cloud","folder":folder,"script":folder.join("scripts/check.py")}),
                );
            } else {
                println!(
                    "Created {}. Your connections and permissions are unchanged.",
                    folder.display()
                );
            }
            return Ok(exit::OK);
        }
        let topic = match words.as_slice() {
            [] => Some(fleet_mcp::TOPICS[0]),
            [topic] => Some(*topic),
            _ => None,
        };
        let text = topic
            .and_then(fleet_mcp::guide_for_cli)
            .ok_or_else(|| format!("name one topic: {}", fleet_mcp::TOPICS.join(", ")))?;
        if json {
            println!("{}", serde_json::json!({"topic": topic, "text": text}));
        } else {
            print!("{text}");
        }
        return Ok(exit::OK);
    }
    if name == "bookings" {
        return bookings::run(&parsed, &words, PIN, json, || {
            Ok(connect(hub)?.with_agent_label(caller::agent(&parsed)?))
        });
    }
    if name == "builder" {
        return builder::run(&parsed, &words, || connect(hub));
    }
    if name == "run" {
        if words != ["run"] || parsed.rest.is_empty() || json {
            return Err(
                "use tether-fleet run [options] -- <command> [args…] without --json".into(),
            );
        }
        let origin = profile::origin(hub)?;
        let token = read_token(&origin)?;
        parsed.set_default_hub(origin);
        return flow::external_with_progress(&parsed, token.as_deref(), writer, external::devices);
    }
    if name == "runs" {
        if let ["import", path] = words.as_slice() {
            for option in RUNS {
                if option.long != "build" && parsed.value(option.long).is_some() {
                    return Err(format!("--{} only applies to runs list", option.long).into());
                }
            }
            let origin = profile::origin(hub)?;
            let writer = writer
                .filter(|v| !v.trim().is_empty())
                .ok_or("Set TETHER_HUB_RUN_TOKEN for runs import")?;
            let client = HttpClient::hub(&origin, "--hub", Some(writer))
                .map_err(|error| error.replace(token::VARIABLE, "TETHER_HUB_RUN_TOKEN"))?;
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
        let mut token = None;
        let finishing = words[0] == "import" && parsed.value("finish-with").is_some();
        if words[0] == "run" || finishing {
            let origin = profile::origin(hub)?;
            token = read_token(&origin)?;
            parsed.set_default_hub(origin);
        } else if hub.is_some()
            || parsed.value("device").is_some()
            || parsed.value("timeout").is_some()
            || parsed.value("token-file").is_some()
        {
            return Err("--hub, --token-file, --device and --timeout require flow run or flow import --finish-with".into());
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
            token.as_deref(),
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
        | ("whoami", [])
        | ("token", ["status"])
        | ("devices", ["explain" | "catalog"])
        | ("baselines", [])
        | ("devices" | "builds" | "runs", ["list"])
        | ("builds", ["latest"])
        | ("builds", ["upload", _])
        | ("apps", ["list" | "create"]) => hub,
        _ => return Err(format!("invalid arguments; try tether-fleet {name} --help").into()),
    };
    if name == "mcp" {
        let origin = profile::origin(explicit)?;
        if json {
            return Err("mcp uses JSON-RPC on stdio; omit --json".into());
        }
        let access = FleetDeviceAccess::parse(&parsed)?;
        let caller = Caller::of(&parsed)?;
        return Ok(fleet_mcp::run(
            &origin,
            read_token(&origin)?.as_deref(),
            parsed.has("allow-screenshots"),
            access,
            fleet_mcp::build_project(&parsed)?,
            caller,
        ));
    }
    if name == "login" {
        if parsed.has("browser") {
            return login::run(&parsed, &profile::origin(explicit)?, json);
        }
        if parsed.has("print") || parsed.value("name").is_some() {
            return Err("--print and --name need login --browser".into());
        }
    }
    let physical = name == "devices" && parsed.has("physical");
    let mut client = connect(explicit)?;
    if physical {
        client = client.with_real_devices();
    }
    if matches!(name, "whoami" | "token") {
        let status = library::token_status(&client)?;
        if json {
            print_json(&status);
        } else {
            print!("{}", library::describe_token(&client.hub_origin(), &status));
        }
    } else if name == "login" {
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
    } else if name == "baselines" {
        let list = library::baselines(&client)?;
        if json {
            print_json(&list);
        } else {
            print_rows(
                "baselines",
                list["items"].as_array().map_or(&[], Vec::as_slice),
            );
        }
    } else if name == "apps" {
        if words == ["list"] {
            if let Some(opt) = APPS.iter().find(|opt| parsed.value(opt.long).is_some()) {
                return Err(format!("--{} requires apps create", opt.long).into());
            }
            let apps = library::apps(&client)?;
            if json {
                print_json(&apps);
            } else {
                print_rows("apps", apps.as_array().map_or(&[], Vec::as_slice));
            }
        } else {
            let value = |key: &str| parsed.value(key).unwrap_or_default();
            let app = library::add_app(
                &client,
                value("name"),
                value("bundle-id"),
                value("platform"),
            )?;
            if json {
                print_json(&app);
            } else {
                println!("Added app {}.", app["id"]);
            }
        }
    } else if words == ["latest"] {
        let build = latest(&client, &parsed)?;
        if json {
            print_json(&build);
        } else {
            println!("{}", build["id"]);
        }
    } else if let ["upload", path] = words.as_slice() {
        if ["limit", "page", "platform", "target"]
            .iter()
            .any(|key| parsed.value(key).is_some())
        {
            return Err("--limit, --page, --platform and --target require builds list".into());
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
    } else if words == ["catalog"] {
        if let Some(opt) = PIN
            .iter()
            .chain(ABOUT)
            .find(|opt| parsed.value(opt.long).is_some())
        {
            return Err(format!("--{} does not apply to devices catalog.", opt.long).into());
        }
        let mut filters = filters(name, &parsed)?;
        if let Some(value) = parsed.value("require") {
            filters.insert("require".into(), json!(value));
        }
        let catalog = library::catalog(&client, &filters)?;
        if json {
            print_json(&catalog);
        } else {
            print_rows(
                "catalog",
                catalog["items"].as_array().map_or(&[], Vec::as_slice),
            );
            if catalog["cut"] == true {
                println!("More than one answer holds. Narrow it with --platform or --model.");
            }
        }
    } else {
        let mut filters = filters(name, &parsed)?;
        if name == "devices" {
            if let Some(value) = parsed.value("require") {
                if words != ["explain"] {
                    return Err("--require needs devices explain or devices catalog.".into());
                }
                filters.insert("require".into(), json!(value));
            }
            if let Some(value) = parsed.value("build") {
                if words != ["explain"] {
                    return Err("--build needs devices explain.".into());
                }
                filters.insert("buildId".into(), json!(value));
            }
            let mut baseline = parsed.value(choosing::BASELINE.long).map(str::to_owned);
            // A device that is named, and a phone, is what it is.
            if !physical && parsed.value("session").is_none() {
                baseline = choosing::baseline_or_default(baseline)?;
            }
            if let Some(baseline) = baseline {
                filters.insert(choosing::BASELINE.long.into(), json!(baseline));
            }
            for opt in PIN {
                if let Some(value) = parsed.value(opt.long) {
                    filters.insert(
                        if opt.long == "session" {
                            "sessionId"
                        } else {
                            "revision"
                        }
                        .into(),
                        json!(value),
                    );
                }
            }
        }
        let explain = words == ["explain"];
        let page = if explain {
            library::explain(&client, &filters)?
        } else {
            library::list(&client, name, &filters)?
        };
        if json {
            print_json(&page);
        } else {
            if explain {
                let advice: String = page["advice"]
                    .as_str()
                    .unwrap()
                    .chars()
                    .filter(|ch| !ch.is_control())
                    .collect();
                println!("{}  {advice}", page["status"].as_str().unwrap());
            }
            print_rows(
                if explain { "explain" } else { name },
                page["items"].as_array().unwrap(),
            );
            if explain {
                print!("{}", library::describe_explanation(&page));
            }
        }
    }
    Ok(exit::OK)
}

fn latest(client: &HttpClient, parsed: &Parsed) -> Result<Value, Problem> {
    for option in BUILDS {
        if !matches!(option.long, "app-id" | "platform" | "label" | "target")
            && parsed.value(option.long).is_some()
        {
            return Err(format!("--{} does not apply to builds latest", option.long).into());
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
    // An older job that asks for the newest iOS build means one for its simulator.
    let target = match parsed.value("target") {
        None => "simulator",
        Some(value @ ("simulator" | "device")) => value,
        Some(_) => return Err("use --target simulator or device".into()),
    };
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
            ("target".into(), json!(target)),
            ("limit".into(), json!(limit)),
            ("page".into(), json!(page)),
        ]);
        let response = library::list(client, "builds", &filters)?;
        let items = response["items"].as_array().ok_or("Invalid build list")?;
        for build in items {
            if build["app_id"] != app
                || build["platform"] != platform
                || build["target"]
                    .as_str()
                    .is_some_and(|value| value != target)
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
            return Err(Problem::new(
                Code::NotFound,
                "No build matches this app, platform and label selection.",
            ));
        }
    }
    Err(Problem::new(
        Code::NotFound,
        "No match in the newest 10,000 builds. Choose a build ID explicitly.",
    ))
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
            "service-tier" => "serviceTier",
            "image-tag" => "imageTag",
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
        "explain" => &[
            "sessionId",
            "host",
            "name",
            "status",
            "blockers",
            "missing",
            "unknown",
            "requirements",
            "revision",
        ],
        "devices" => &[
            "sessionId",
            "name",
            "platform",
            "osVersion",
            "state",
            "busy",
            "host",
        ],
        "catalog" => &[
            "modelKey",
            "name",
            "platform",
            "osVersion",
            "form",
            "imageTag",
            "workers",
            "open",
            "image",
            "deviceLocation",
        ],
        "baselines" => &["name", "version", "kind", "platform", "workers", "stale"],
        "apps" => &["id", "name", "bundle_ids", "version_name", "build_number"],
        "builds" => &[
            "id",
            "name",
            "platform",
            "target",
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
                Value::Object(ids) if *key == "bundle_ids" => ids
                    .iter()
                    .filter_map(|(platform, id)| {
                        let id: String =
                            id.as_str()?.chars().filter(|ch| !ch.is_control()).collect();
                        Some(format!("{platform}={id}"))
                    })
                    .collect::<Vec<_>>()
                    .join(", "),
                Value::Object(fields) if *key == "requirements" => fields
                    .iter()
                    .filter_map(|(name, field)| {
                        let source = field["source"].as_str()?;
                        let actual = match &field["actual"] {
                            Value::String(value) => value.clone(),
                            Value::Array(tags) => tags
                                .iter()
                                .filter_map(Value::as_str)
                                .collect::<Vec<_>>()
                                .join(","),
                            Value::Null => "unknown".into(),
                            _ => return None,
                        };
                        let note = if field["stale"] == true {
                            ", stale"
                        } else if field["supported"] == false {
                            ", unsupported request"
                        } else {
                            ""
                        };
                        // What the operator declared otherwise, which the device then never meets.
                        Some(match field["declared"].as_str() {
                            Some(declared) => {
                                format!("{name}={actual} ({source}, declared {declared}{note})")
                            }
                            None => format!("{name}={actual} ({source}{note})"),
                        })
                    })
                    .collect::<Vec<_>>()
                    .join(", ")
                    .chars()
                    .filter(|ch| !ch.is_control())
                    .collect(),
                Value::Array(blockers) if *key == "blockers" && !blockers.is_empty() => blockers
                    .iter()
                    .filter_map(|blocker| blocker["code"].as_str())
                    .collect::<Vec<_>>()
                    .join(",")
                    .chars()
                    .filter(|ch| !ch.is_control())
                    .collect(),
                // An older hub names one reason, and a ready device has no blocker.
                _ if *key == "blockers" => row["reason"]
                    .as_str()
                    .unwrap_or("-")
                    .chars()
                    .filter(|ch| !ch.is_control())
                    .collect(),
                Value::Array(names) if matches!(*key, "missing" | "unknown") => names
                    .iter()
                    .filter_map(Value::as_str)
                    .collect::<Vec<_>>()
                    .join(",")
                    .chars()
                    .filter(|ch| !ch.is_control())
                    .collect(),
                scalar @ (Value::Bool(_) | Value::Number(_)) => scalar.to_string(),
                _ => "-".into(),
            })
            .collect::<Vec<_>>();
        println!("{}", cells.join("\t"));
    }
}
