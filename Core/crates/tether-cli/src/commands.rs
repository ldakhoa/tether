//! The commands: each one names the tool it calls and works out that tool's arguments from the
//! words on the command line. The catalog of tools lives in the app; a command here only
//! spells out the common cases, and `tether call` reaches the rest.

use std::path::Path;

use serde_json::{Map, Value, json};
use tether_core::keyboard;
pub use tether_fleet_client::steps::number_value;
use tether_fleet_client::steps::{
    self, at_most, bundle, number, only, opt_number, opt_whole, positional, read_source, set,
    set_flag, set_text, snake, whole,
};

use crate::app::{AppVerb, McpVerb, SetupAgent};
use crate::skill::{Agent, Request, Verb};
use crate::spec::{Action, Cmd, Group, Opt, Parsed, Plan};

type Built = Result<Plan, String>;

pub fn find(name: &str) -> Option<&'static Cmd> {
    let name = if name == "permission" {
        "permissions"
    } else {
        name
    };
    COMMANDS.iter().find(|c| c.name == name)
}

// MARK: Tools and their commands

const SETTLE_FLAG: Opt = Opt::flag(
    "settle",
    "Wait for a quiet UI after the gesture and show what changed.",
);
const SETTLE_TIMEOUT: Opt = Opt::value(
    "timeout",
    "ms",
    "Maximum wait for a quiet UI in milliseconds. Default 3000, maximum 30000.",
);
const GESTURE_TIMEOUT: Opt = Opt::value(
    "timeout",
    "ms",
    "With --settle, maximum wait for a quiet UI in milliseconds. Default 3000, maximum 30000. Otherwise, connection deadline in seconds.",
);

/// Tools that deliberately have no command of their own, each with why. Every other tool in the
/// catalog has an entry in [`TOOL_COMMANDS`]; a test holds the two to that.
#[cfg(test)]
const NO_COMMAND: &[(&str, &str)] = &[
    (
        "get_clipboard",
        "Use clipboard get for the cross-platform pasteboard.",
    ),
    (
        "set_clipboard",
        "Use clipboard set for the cross-platform pasteboard.",
    ),
];

/// The command that calls each tool; the words are what to type after `tether`. A tool left out
/// is reached with `tether call <tool>`.
const TOOL_COMMANDS: &[(&str, &str)] = &[
    ("set_app_permission", "permissions grant|revoke|reset"),
    ("list_app_permissions", "permissions list"),
    ("set_camera_feed", "camera"),
    ("get_camera_feed", "camera status"),
    ("list_cameras", "camera list"),
    ("set_ca_debug", "ca-debug"),
    ("simulate_memory_warning", "memory-warning"),
    ("add_media", "add-media"),
    ("paste_text", "paste"),
    ("copy_selection", "copy"),
    ("get_pasteboard", "clipboard"),
    ("list_devices", "devices"),
    ("select_device", "devices select"),
    ("remove_device_from_list", "devices remove"),
    ("unpair_device", "devices unpair"),
    ("set_up_device_control", "control on"),
    ("remove_device_control", "control off"),
    ("get_tether_settings", "settings"),
    ("set_tether_setting", "settings set"),
    ("export_diagnostics", "diagnostics"),
    ("boot_device", "boot"),
    ("shutdown_device", "shutdown"),
    ("restart_device", "restart"),
    ("erase_device", "erase"),
    ("release_device", "release"),
    ("create_simulator", "sim-create"),
    ("rename_simulator", "sim-rename"),
    ("clone_simulator", "sim-clone"),
    ("erase_simulator", "sim-erase"),
    ("delete_simulator", "sim-delete"),
    ("list_simulator_models", "sim-models"),
    ("list_simulator_runtimes", "sim-cache"),
    ("build_shared_cache", "sim-cache build"),
    ("describe_simulator", "sim-info"),
    ("start_mirroring", "mirror start"),
    ("stop_mirroring", "mirror stop"),
    ("reconnect_mirroring", "mirror reconnect"),
    ("describe_ui", "elements"),
    ("settle", "settle"),
    ("start_recording", "record start"),
    ("stop_recording", "record stop"),
    ("recording_status", "record status"),
    ("buffer_start", "buffer start"),
    ("buffer_stop", "buffer stop"),
    ("buffer_status", "buffer status"),
    ("buffer_list", "buffer list"),
    ("buffer_frame", "buffer frame"),
    ("buffer_dump", "buffer dump"),
    ("list_webviews", "webviews"),
    ("open_web_inspector", "webviews open"),
    ("inspect_webview_element", "web-element"),
    ("get_webview_html", "web-html"),
    ("get_webview_console", "web-console"),
    ("evaluate_webview_js", "web-eval"),
    ("get_alert", "alert"),
    ("handle_alert", "alert"),
    ("press_button", "press"),
    ("go_back", "back"),
    ("hide_keyboard", "hide-keyboard"),
    ("toggle_keyboard", "toggle-keyboard"),
    ("rotate_crown", "crown"),
    ("system_action", "system"),
    ("press_key", "key"),
    ("assert_ui", "assert"),
    ("set_slider", "slider"),
    ("set_picker_value", "picker"),
    ("wait_for", "wait-for"),
    ("set_device_language", "language"),
    ("list_apps", "apps"),
    ("launch_app", "launch"),
    ("terminate_app", "terminate"),
    ("install_app", "install"),
    ("uninstall_app", "uninstall"),
    ("clear_app_data", "clear-app-data"),
    ("open_url", "open-url"),
    ("get_foreground_app", "foreground"),
    ("list_crash_reports", "crashes"),
    ("read_crash_report", "crash"),
    ("read_logs", "logs"),
    ("download_app_data", "app-data"),
    ("list_app_files", "app-files"),
    ("read_app_file", "app-file-read"),
    ("write_app_file", "app-file-write"),
    ("network_start", "network start"),
    ("network_stop", "network stop"),
    ("network_status", "network status"),
    ("network_requests", "network requests"),
    ("network_request", "network request"),
    ("network_clear", "network clear"),
    ("network_export_har", "network har"),
    ("network_set_conditions", "network conditions"),
    ("list_schemes", "schemes"),
    ("build_and_run", "build-run"),
    ("build_history", "builds"),
    ("screenshot", "screenshot"),
    ("save_screenshot", "save-screenshot"),
    ("watch_frame", "watch"),
    ("tap", "tap"),
    ("double_tap", "double-tap"),
    ("long_press", "long-press"),
    ("swipe", "swipe"),
    ("drag", "drag"),
    ("pinch", "pinch"),
    ("gesture", "gesture"),
    ("fold_timeline", "fold --keyframes"),
    ("scroll", "scroll"),
    ("type_text", "type"),
    ("fill", "fill"),
    ("rotate", "rotate"),
    ("batch", "batch"),
    ("run_steps", "steps"),
    ("run_on_devices", "steps"),
    ("run_goal", "goal"),
    ("request_user", "ask"),
    ("unlock_device", "unlock"),
    ("request_review", "review request"),
    ("list_reviews", "review list"),
    ("get_review", "review show"),
    ("resolve_note", "review resolve"),
    ("save_review", "review save"),
    ("start_browser_pairing", "remote browser"),
    ("manage_browser_clients", "remote clients"),
    ("get_device_settings", "device-settings"),
    ("set_device_setting", "device-settings set"),
    ("set_location", "location set"),
    ("clear_location", "location clear"),
    ("play_route", "location route"),
    ("send_push_notification", "push"),
    ("set_status_bar", "status-bar set"),
    ("clear_status_bar", "status-bar clear"),
    ("reset_keychain", "keychain reset"),
    ("simulate_biometric", "biometric"),
    ("set_radio", "radio"),
    ("set_time_zone", "timezone"),
    ("list_contacts", "contacts list"),
    ("import_contacts", "contacts import"),
    ("clear_contacts", "contacts clear"),
    ("clear_photos", "photos clear"),
    ("list_notifications", "notifications list"),
    ("clear_notifications", "notifications clear"),
    ("simulate_media", "media-feed"),
    ("split_view", "split-view"),
    ("incoming_call", "incoming-call"),
    ("incoming_sms", "sms"),
    ("edit_emulator", "emulator edit"),
    ("duplicate_emulator", "emulator duplicate"),
    ("wipe_emulator_data", "emulator wipe"),
    ("list_emulator_snapshots", "snapshots"),
    ("save_emulator_snapshot", "snapshots save"),
    ("load_emulator_snapshot", "snapshots load"),
    ("delete_emulator_snapshot", "snapshots delete"),
    ("get_user_defaults", "defaults"),
    ("set_user_default", "defaults <bundle-id> set"),
    ("delete_user_default", "defaults <bundle-id> delete"),
    ("accessibility_audit", "audit"),
    ("lookin_status", "views status"),
    ("lookin_hierarchy", "views tree"),
    ("lookin_view_attributes", "views attributes"),
    ("lookin_view_image", "views image"),
    ("lookin_find_views", "views find"),
    ("lookin_modify_view", "views modify"),
];

/// How to run `tool` from the command line: its own command in backticks, or `tether call` for
/// a tool without one.
pub fn command_for_tool(tool: &str) -> String {
    match TOOL_COMMANDS.iter().find(|(name, _)| *name == tool) {
        Some((_, command)) => format!("`tether {command}`"),
        None => format!("`tether call {tool}`"),
    }
}

/// What to say about a word that is no command: agents often type a tool's name, or part of it
/// (`handle-alert`, `describe`), so the commands of the tools it could mean are named.
pub fn unknown_command(word: &str) -> String {
    let wanted = word.to_lowercase().replace('-', "_");
    let parts: Vec<&str> = wanted.split('_').filter(|part| part.len() > 1).collect();
    let named = |matches: &dyn Fn(&str) -> bool| -> Vec<String> {
        let mut found = Vec::new();
        for (tool, command) in TOOL_COMMANDS.iter().filter(|(tool, _)| matches(tool)) {
            let hint = format!("`tether {command}` ({tool})");
            if !found.contains(&hint) {
                found.push(hint);
            }
        }
        found
    };
    let mut hints = named(&|tool| tool == wanted);
    if hints.is_empty() && !parts.is_empty() {
        hints = named(&|tool| parts.iter().all(|part| tool.split('_').any(|w| w == *part)));
    }
    // A word as common as "get" matches too much to say what was meant.
    if hints.is_empty() || hints.len() > 4 {
        return format!("unknown command \"{word}\"");
    }
    format!(
        "unknown command \"{word}\"; did you mean {}?",
        hints.join(" or ")
    )
}

// MARK: Reading arguments

/// A path as the tool wants it: absolute. `~` is left for the app to expand.
pub fn absolute(path: &str) -> String {
    if path.starts_with('/') || path.starts_with('~') {
        return path.to_owned();
    }
    match std::env::current_dir() {
        Ok(folder) => folder.join(path).to_string_lossy().into_owned(),
        Err(_) => path.to_owned(),
    }
}

fn plan(tool: &'static str, args: Map<String, Value>) -> Built {
    Ok(Plan::of(Action::Tool { tool, args }))
}

/// A command that `tether-fleet device` has too, with the same words.
fn shared(built: steps::Built) -> Built {
    let (tool, args) = built?;
    plan(tool, args)
}

/// As [`shared`]. With `--json`, a command that only reads asks the tool for JSON as well.
fn shared_json(p: &Parsed, built: steps::Built, reads: &str) -> Built {
    let (tool, mut args) = built?;
    if tool == reads {
        json_format(p, &mut args);
    }
    plan(tool, args)
}

fn device_settings(p: &Parsed) -> Built {
    shared_json(p, steps::device_settings(p), "get_device_settings")
}

fn defaults(p: &Parsed) -> Built {
    shared_json(p, steps::defaults(p), "get_user_defaults")
}

fn logs(p: &Parsed) -> Built {
    // Reading the log is no reason to start Tether.
    Ok(shared(steps::logs(p))?.without_launch())
}

/// `x,y` as a point.
fn point(text: &str, what: &str) -> Result<Value, String> {
    let (x, y) = text
        .split_once(',')
        .ok_or_else(|| format!("{what} must be x,y, for example 200,600"))?;
    Ok(json!({"x": number_value(number(x, what)?), "y": number_value(number(y, what)?)}))
}

/// The words after `--path`: points as `x,y`, separated by spaces or semicolons.
fn path_points(text: &str) -> Result<Value, String> {
    let points: Result<Vec<Value>, String> = text
        .split(|c: char| c.is_whitespace() || c == ';')
        .filter(|part| !part.is_empty())
        .map(|part| point(part, "--path"))
        .collect();
    Ok(Value::Array(points?))
}

/// What to touch: a label, identifier, ref, or point.
fn target(p: &Parsed) -> Result<Map<String, Value>, String> {
    let label = p.positionals.first();
    let identifier = p.value("id");
    let (x, y) = (p.value("x"), p.value("y"));
    let reference = label.is_some_and(|s| tether_core::ax_refs::is_element_ref(s));
    let filter = p.value("role").is_some() || p.value("state").is_some() || identifier.is_some();
    let kinds = usize::from(reference)
        + usize::from((label.is_some() && !reference) || filter)
        + usize::from(x.is_some() || y.is_some());
    if kinds == 0 {
        return Err("say what to touch: a label, @eN, --id <identifier>, or --x and --y".into());
    }
    if kinds > 1 {
        return Err("give only one of a label, @eN, --id <identifier>, or --x and --y".into());
    }
    if x.is_some() != y.is_some() {
        return Err("--x and --y go together".into());
    }
    let mut args = Map::new();
    if let Some(label) = label {
        let key = if tether_core::ax_refs::is_element_ref(label) {
            "ref"
        } else {
            "label"
        };
        args.insert(key.into(), json!(label));
    }
    set_text(&mut args, "identifier", identifier);
    set_text(&mut args, "role", p.value("role"));
    set_text(&mut args, "state", p.value("state"));
    set(&mut args, "x", opt_number(p, "x")?);
    set(&mut args, "y", opt_number(p, "y")?);
    Ok(args)
}

// MARK: Agent setup

fn lab(p: &Parsed) -> Built {
    let new_apps = match (p.has("keep-new-apps"), p.has("remove-new-apps")) {
        (true, true) => {
            return Err("give either --keep-new-apps or --remove-new-apps, not both".into());
        }
        (true, false) => Some(true),
        (false, true) => Some(false),
        (false, false) => None,
    };
    Ok(Plan::of(Action::Lab(crate::lab::request(
        &p.positionals,
        p.value("tags"),
        p.has("allow-network"),
        p.has("yes"),
        new_apps,
        p.value("state-dir").map(absolute),
    )?)))
}

fn join(p: &Parsed) -> Built {
    use crate::join::{Request, Verb};
    let (verb, link) = match p.positionals.first().map(String::as_str) {
        None => (Verb::Join, None),
        Some("status") => (Verb::Status, None),
        Some("leave") => (Verb::Leave, None),
        Some(link) => (Verb::Join, Some(link.to_owned())),
    };
    let request = Request {
        verb,
        link,
        devices: p.value("devices").map(str::to_owned),
        allow: p.value("allow").map(str::to_owned),
        foreground: p.has("foreground"),
        yes: p.has("yes"),
    };
    Ok(Plan::of(Action::Join(request.checked()?)))
}

fn lend(p: &Parsed) -> Built {
    use crate::lend::{Request, Verb};
    let verb = match p.positionals.first().map(String::as_str) {
        None => Verb::Lend,
        Some("status") => Verb::Status,
        Some("stop") => Verb::Stop,
        Some("remove") => Verb::Remove,
        Some(word) => {
            return Err(format!(
                "unknown word \"{word}\"; use status, stop or remove, or none to lend"
            ));
        }
    };
    let devices = p
        .value("devices")
        .map(|raw| {
            raw.parse::<u8>()
                .ok()
                .filter(|devices| (1..=16).contains(devices))
                .ok_or("--devices must be an integer from 1 through 16")
        })
        .transpose()?;
    let port = p
        .value("port")
        .map(|raw| {
            raw.parse::<u16>()
                .ok()
                .filter(|port| *port > 0)
                .ok_or("--port must be an integer from 1 through 65535")
        })
        .transpose()?;
    let request = Request {
        verb,
        yes: p.has("yes"),
        devices,
        hub: p.value("hub").map(str::to_owned),
        hub_token_file: p.value("hub-token-file").map(str::to_owned),
        port,
        allow_installs: p.has("allow-installs"),
        foreground: p.has("foreground"),
        state_dir: p.value("state-dir").map(str::to_owned),
    };
    Ok(Plan::of(Action::Lend(request.checked()?)))
}

fn skill(p: &Parsed) -> Built {
    let word = positional(p, 0, "action: install, uninstall, show or path")?;
    let verb = Verb::parse(word).ok_or_else(|| {
        format!("unknown action \"{word}\"; use install, uninstall, show or path")
    })?;
    if p.has("force") && verb != Verb::Install {
        return Err("--force only applies to install".into());
    }
    let mut agents = Vec::new();
    if p.has("claude") {
        agents.push(Agent::Claude);
    }
    if p.has("codex") {
        agents.push(Agent::Codex);
    }
    Ok(Plan::of(Action::Skill(Request {
        verb,
        agents,
        project: p.value("project").map(str::to_owned),
        force: p.has("force"),
    })))
}

// MARK: Control

fn status(_: &Parsed) -> Built {
    Ok(Plan::of(Action::Status))
}

fn app(p: &Parsed) -> Built {
    let verb = match positional(p, 0, "action: open or quit")? {
        "open" => AppVerb::Open {
            hidden: p.has("hidden"),
            headless: p.has("headless"),
        },
        "quit" => AppVerb::Quit,
        other => return Err(format!("unknown action \"{other}\"; use open or quit")),
    };
    if p.has("hidden") && verb == AppVerb::Quit {
        return Err("--hidden only applies to open".into());
    }
    if p.has("headless") && verb == AppVerb::Quit {
        return Err("--headless only applies to open".into());
    }
    if p.has("headless") && p.has("hidden") {
        return Err("use --hidden or --headless, not both".into());
    }
    if p.has("no-launch") && matches!(verb, AppVerb::Open { .. }) {
        return Err("--no-launch cannot be used with open".into());
    }
    Ok(Plan::of(Action::App(verb)).without_launch())
}

fn mcp(p: &Parsed) -> Built {
    let access = crate::spec::FleetDeviceAccess::parse(p)?;
    let verb = p
        .positionals
        .first()
        .map(String::as_str)
        .unwrap_or("status");
    if !p.values("watch-hub").is_empty() && (verb != "replay" || p.values("watch-hub").len() != 1) {
        return Err("pass --watch-hub once with mcp replay only".into());
    }
    if verb == "fleet" {
        if p.has("headless")
            || !p.values("device").is_empty()
            || p.has("print")
            || p.value("auth-token").is_some()
            || p.connection_url.is_some()
        {
            return Err(
                "use mcp fleet <origin> with TETHER_HUB_API_TOKEN, not local host options".into(),
            );
        }
        return Ok(Plan::of(Action::FleetMcp {
            origin: positional(p, 1, "hub origin")?.to_owned(),
            screenshots: p.has("allow-screenshots"),
            devices: access,
            build_project: tether_fleet_client::fleet_mcp::build_project(p)?,
        })
        .without_launch());
    }
    if p.value("build-project").is_some() {
        return Err("--build-project only applies to mcp fleet".into());
    }
    if p.has("allow-screenshots") {
        return Err("--allow-screenshots only applies to mcp fleet".into());
    }
    if p.has("allow-devices") {
        return Err("--allow-devices only applies to mcp fleet".into());
    }
    if verb == "replay" {
        let [device] = p.values("device") else {
            return Err("mcp replay requires one explicit --device <id>".into());
        };
        if p.positionals.len() != 1
            || device.trim().is_empty()
            || p.has("headless")
            || p.has("print")
            || p.value("auth-token").is_some()
            || p.connection_url.is_some()
        {
            return Err("use mcp replay --device <id> with a local device socket".into());
        }
        return Ok(Plan::of(Action::ReplayMcp(device.clone())).without_launch());
    }
    let verb = match verb {
        "status" => McpVerb::Status,
        "on" => McpVerb::On,
        "off" => McpVerb::Off,
        "config" => McpVerb::Config,
        "setup" => {
            let word = positional(p, 1, "agent: claude or codex")?;
            let agent = SetupAgent::parse(word)
                .ok_or_else(|| format!("unknown agent \"{word}\"; use claude or codex"))?;
            McpVerb::Setup {
                agent,
                print: p.has("print"),
                headless: p.has("headless"),
            }
        }
        other => {
            return Err(format!(
                "unknown action \"{other}\"; use status, on, off, setup, config, fleet or replay"
            ));
        }
    };
    let extra = if matches!(verb, McpVerb::Setup { .. }) {
        2
    } else {
        1
    };
    if let Some(word) = p.positionals.get(extra) {
        return Err(format!("unexpected argument \"{word}\""));
    }
    if p.has("print") && !matches!(verb, McpVerb::Setup { .. }) {
        return Err("--print only applies to setup".into());
    }
    if p.has("headless") && !matches!(verb, McpVerb::Setup { .. }) {
        return Err("--headless only applies to setup".into());
    }
    Ok(Plan::of(Action::Mcp(verb)).without_launch())
}

fn device_set_path(path: &str) -> Result<String, String> {
    if path.trim().is_empty() {
        return Err("--device-set needs a directory path".into());
    }
    let expanded = if path == "~" || path.starts_with("~/") {
        let home =
            std::env::var("HOME").map_err(|_| "could not expand --device-set without HOME")?;
        format!("{home}{}", &path[1..])
    } else {
        path.into()
    };
    std::path::absolute(expanded)
        .map(|path| path.to_string_lossy().into_owned())
        .map_err(|error| format!("could not resolve --device-set: {error}"))
}

fn camera(p: &Parsed) -> Built {
    let verb = p.positionals.first().map_or("status", String::as_str);
    let value = p.positionals.get(1).map(String::as_str);
    let mut args = Map::new();
    let mirror = p.value("mirror");
    let bundle = p.value("bundle-id");
    if matches!(verb, "list" | "status") {
        if value.is_some() || mirror.is_some() || bundle.is_some() {
            return Err(format!("camera {verb} takes no camera options"));
        }
        return plan(
            if verb == "list" {
                "list_cameras"
            } else {
                "get_camera_feed"
            },
            args,
        );
    }

    set_text(&mut args, "bundle_id", bundle);
    set_text(&mut args, "mirror", mirror);
    match verb {
        "mirror" => {
            if mirror.is_some() {
                return Err("give the mirror mode once".into());
            }
            set_text(&mut args, "mirror", Some(positional(p, 1, "mirror mode")?));
        }
        "image" | "video" => {
            args.insert(
                "path".into(),
                json!(absolute(positional(p, 1, "file path")?)),
            );
            set_text(&mut args, "source", Some(verb));
        }
        "mac-camera" | "mac_camera" => {
            set_text(&mut args, "source", Some("mac_camera"));
            set_text(&mut args, "mac_camera", value);
        }
        "placeholder" | "off" if value.is_none() => set_text(&mut args, "source", Some(verb)),
        _ => {
            return Err(
                "use camera image, video, mac-camera, placeholder, off, mirror, list or status"
                    .into(),
            );
        }
    }
    if let Some(mode) = args.get("mirror").and_then(Value::as_str)
        && !matches!(mode, "auto" | "on" | "off")
    {
        return Err("camera mirroring must be auto, on or off".into());
    }
    plan("set_camera_feed", args)
}

fn ca_debug(p: &Parsed) -> Built {
    let option = positional(p, 0, "debug option")?.replace('-', "_");
    if !matches!(
        option.as_str(),
        "color_blended"
            | "color_copies"
            | "color_misaligned"
            | "color_offscreen"
            | "slow_animations"
    ) {
        return Err(format!("unknown Core Animation debug option {option}"));
    }
    let enabled = match positional(p, 1, "on or off")? {
        "on" => true,
        "off" => false,
        _ => return Err("use on or off".into()),
    };
    plan(
        "set_ca_debug",
        Map::from_iter([
            ("option".into(), json!(option)),
            ("enabled".into(), json!(enabled)),
        ]),
    )
}

fn add_media(p: &Parsed) -> Built {
    if p.positionals.is_empty() || p.positionals.iter().any(|path| path.trim().is_empty()) {
        return Err("give at least one image or video path".into());
    }
    let paths: Vec<_> = p.positionals.iter().map(|path| absolute(path)).collect();
    plan(
        "add_media",
        Map::from_iter([("paths".into(), json!(paths))]),
    )
}

fn paste(p: &Parsed) -> Built {
    let text = match (p.positionals.first(), p.has("stdin"), p.value("file")) {
        (Some(text), false, None) => text.clone(),
        (None, true, None) => {
            let mut text = String::new();
            std::io::Read::read_to_string(&mut std::io::stdin(), &mut text)
                .map_err(|e| format!("could not read UTF-8 text from stdin: {e}"))?;
            text
        }
        (None, false, Some(path)) => std::fs::read_to_string(path)
            .map_err(|e| format!("could not read UTF-8 text from {path}: {e}"))?,
        _ => return Err("give exactly one of text, --stdin or --file".into()),
    };
    plan(
        "paste_text",
        Map::from_iter([
            ("text".into(), json!(text)),
            ("insert".into(), json!(!p.has("no-insert"))),
        ]),
    )
}

fn copy(p: &Parsed) -> Built {
    let mut args = Map::new();
    if p.has("cut") {
        args.insert("cut".into(), json!(true));
    }
    plan("copy_selection", args)
}

/// `tether clipboard`: reads the device's pasteboard, or puts text on it without pasting.
fn clipboard(p: &Parsed) -> Built {
    let verb = p.positionals.first().map_or("get", String::as_str);
    let text_options = p.has("stdin") || p.value("file").is_some();
    match verb {
        "get" => {
            if p.positionals.len() > 1 || text_options {
                return Err("clipboard get takes no text".into());
            }
            plan("get_pasteboard", Map::new())
        }
        "set" => {
            let text = match (p.positionals.get(1), p.has("stdin"), p.value("file")) {
                (Some(text), false, None) => text.clone(),
                (None, true, None) => {
                    let mut text = String::new();
                    std::io::Read::read_to_string(&mut std::io::stdin(), &mut text)
                        .map_err(|e| format!("could not read UTF-8 text from stdin: {e}"))?;
                    text
                }
                (None, false, Some(path)) => std::fs::read_to_string(path)
                    .map_err(|e| format!("could not read UTF-8 text from {path}: {e}"))?,
                _ => return Err("give exactly one of text, --stdin or --file".into()),
            };
            plan(
                "paste_text",
                Map::from_iter([
                    ("text".into(), json!(text)),
                    ("insert".into(), json!(false)),
                ]),
            )
        }
        "send" => {
            if p.positionals.len() > 1 || text_options {
                return Err("clipboard send takes its text from this Mac's clipboard".into());
            }
            let text = mac_clipboard_text()?;
            plan(
                "paste_text",
                Map::from_iter([
                    ("text".into(), json!(text)),
                    ("insert".into(), json!(false)),
                ]),
            )
        }
        other => Err(format!(
            "unknown clipboard action \"{other}\": use get, set or send"
        )),
    }
}

/// The text on this Mac's clipboard, read with `pbpaste`.
fn mac_clipboard_text() -> Result<String, String> {
    let output = std::process::Command::new("/usr/bin/pbpaste")
        .output()
        .map_err(|e| format!("could not read this Mac's clipboard: {e}"))?;
    if !output.status.success() {
        return Err("could not read this Mac's clipboard".into());
    }
    let text = String::from_utf8(output.stdout)
        .map_err(|_| "this Mac's clipboard does not hold UTF-8 text".to_owned())?;
    if text.is_empty() {
        return Err("this Mac's clipboard holds no text".into());
    }
    Ok(text)
}

fn headless(p: &Parsed) -> Built {
    if let Some(word) = p.positionals.first() {
        return Err(format!("unexpected argument \"{word}\""));
    }
    if p.has("no-launch") {
        return Err("--no-launch makes no sense here: headless starts Tether itself".into());
    }
    if p.value("device").is_some() {
        return Err("--device makes no sense here: headless serves every device".into());
    }
    if p.value("timeout").is_some() {
        return Err("--timeout makes no sense here: headless runs until you quit it".into());
    }
    let remote_browser = if p.has("remote-browser") {
        Some(
            crate::remote_browser::Request::new(p.has("network"), p.values("allow-host"))?
                .with_tailscale(p.has("tailscale")),
        )
    } else if p.has("network") || p.has("tailscale") || !p.values("allow-host").is_empty() {
        return Err(
            "--network, --tailscale and --allow-host only apply with --remote-browser".into(),
        );
    } else {
        None
    };
    Ok(Plan::of(Action::Headless(crate::headless::Request {
        allow: p.value("allow").map(str::to_owned),
        notifications: !p.has("no-notifications"),
        device_set: p.value("device-set").map(device_set_path).transpose()?,
        remote_browser,
    }))
    .without_launch())
}

fn remote(p: &Parsed) -> Built {
    let verb = positional(p, 0, "action: browser, clients, disconnect or rotate")?;
    if verb != "browser" {
        if [
            "network",
            "tailscale",
            "tunnel",
            "allow-host",
            "public-origin",
            "device",
        ]
        .iter()
        .any(|key| p.has(key) || p.value(key).is_some())
        {
            return Err("browser access options apply only to remote browser".into());
        }
        let mut args = Map::new();
        let action = match (verb, p.positionals.get(1), p.has("all")) {
            ("clients" | "rotate", None, false) => verb,
            ("disconnect", Some(id), false) if !id.trim().is_empty() => {
                args.insert("id".into(), json!(id));
                "disconnect"
            }
            ("disconnect", None, true) => "disconnect_all",
            ("disconnect", _, _) => {
                return Err("use remote disconnect <id> or remote disconnect --all".into());
            }
            ("clients" | "rotate", _, _) => {
                return Err(format!("remote {verb} takes no id or --all"));
            }
            _ => {
                return Err(format!(
                    "unknown action \"{verb}\"; use browser, clients, disconnect or rotate"
                ));
            }
        };
        args.insert("action".into(), json!(action));
        return Ok(plan("manage_browser_clients", args)?.without_launch());
    }
    if p.has("all") || p.positionals.len() != 1 {
        return Err("remote browser takes no id or --all".into());
    }
    if p.value("device").is_some() {
        return Err("--device makes no sense here: the page shows every device".into());
    }
    let request = crate::remote_browser::Request::for_command(
        p.has("network"),
        p.values("allow-host"),
        p.has("tunnel"),
        p.value("public-origin"),
    )?
    .with_tailscale(p.has("tailscale"));
    Ok(Plan::of(Action::RemoteBrowser(request)).without_launch())
}

fn connect(p: &Parsed) -> Built {
    Ok(Plan::of(Action::Connect(p.positionals.first().cloned())).without_launch())
}

fn disconnect(_: &Parsed) -> Built {
    Ok(Plan::of(Action::Disconnect).without_launch())
}

fn tunnel(p: &Parsed) -> Built {
    let port = p.value("port").map_or(Ok(0), |raw| {
        raw.parse()
            .map_err(|_| "--port must be an integer from 0 through 65535")
    })?;
    let public_origin = p
        .value("public-origin")
        .map(crate::remote_connect::RemoteUrl::public_origin)
        .transpose()?;
    Ok(Plan::of(Action::Tunnel(crate::tunnel::Request {
        port,
        public_origin,
    }))
    .without_launch())
}

#[derive(Default)]
struct FleetWorker {
    simulator: Option<String>,
    emulator: Option<String>,
    emulator_hardware: Option<String>,
    /// The exact baseline, as `name@version#digest`: the daemon opens it itself, to keep it from
    /// being removed and, for a saved device, to copy it.
    baseline_pin: Option<String>,
    /// The rules for a device that is made once a booking asks for one.
    create: Option<String>,
    /// The ports of `--fleet-simulator-sandbox`, empty for none; `None` without a sandbox.
    sandbox: Option<String>,
}

/// What a Mac offers for a device an agent holds means nothing while agents are kept out, and
/// adb is for an emulator of `worker` alone: nothing undoes what a shell did to a device.
fn check_hold_extras(p: &Parsed, worker: &FleetWorker) -> Result<(), String> {
    for flag in [
        "fleet-agent-files",
        "fleet-agent-ports",
        "fleet-agent-screen",
        "fleet-agent-adb",
    ] {
        if p.has(flag) && !p.has("fleet-agent-access") {
            return Err(format!("--{flag} needs --fleet-agent-access"));
        }
    }
    if let Some(list) = p.value("fleet-agent-port-list") {
        if !p.has("fleet-agent-ports") {
            return Err("--fleet-agent-port-list needs --fleet-agent-ports".into());
        }
        tether_hub_link::lease::port_list::PortList::parse(list)
            .map_err(|problem| format!("--fleet-agent-port-list: {problem}"))?;
    }
    let makes_emulator = worker.emulator.is_some()
        || worker.create.as_deref().is_some_and(|rules| {
            tether_hub_link::creation::Rules::parse(rules).is_ok_and(|rules| rules.android())
        });
    if p.has("fleet-agent-adb") && !makes_emulator {
        return Err(
            "--fleet-agent-adb needs a disposable Android worker, which deletes its device after \
             one hold: --fleet-emulator, --fleet-baseline with an Android baseline, or \
             --fleet-create with rules for Android"
                .into(),
        );
    }
    Ok(())
}

/// `--fleet-simulator-sandbox` with its ports, checked: an empty text for none.
fn simulator_sandbox(p: &Parsed) -> Result<Option<String>, String> {
    let ports = p.value("fleet-simulator-sandbox-ports");
    if !p.has("fleet-simulator-sandbox") {
        return match ports {
            Some(_) => {
                Err("--fleet-simulator-sandbox-ports needs --fleet-simulator-sandbox".into())
            }
            None => Ok(None),
        };
    }
    // A baseline's platform is known once it is read.
    let creates = (p.value("fleet-create"))
        .and_then(|rules| tether_hub_link::creation::Rules::parse(rules).ok())
        .is_some_and(|rules| rules.ios());
    if p.has("fleet-prepare")
        || !(creates || p.value("fleet-simulator").is_some() || p.value("fleet-baseline").is_some())
    {
        return Err("--fleet-simulator-sandbox needs a worker that makes a simulator: --fleet-simulator, --fleet-baseline or a --fleet-create that allows iOS, without --fleet-prepare".into());
    }
    if let Some(list) = ports {
        tether_hub_link::lease::port_list::PortList::parse(list)
            .map_err(|problem| format!("--fleet-simulator-sandbox-ports: {problem}"))?;
    }
    Ok(Some(ports.unwrap_or_default().to_owned()))
}

fn check_agents_only(p: &Parsed) -> Result<FleetWorker, String> {
    use tether_fleet_client::worker::{Baseline, Platform};

    let options = [
        "fleet-simulator",
        "fleet-emulator",
        "fleet-baseline",
        "fleet-create",
    ];
    if p.has("auto-enroll") && !p.has("lab-devices") {
        return Err("--auto-enroll needs --lab-devices".into());
    }
    if p.has("lab-devices")
        && (!p.has("fleet-agents-only")
            || p.has("demo")
            || options.iter().any(|option| p.value(option).is_some()))
    {
        return Err(
            "--lab-devices needs --fleet-agent-access --fleet-agents-only and no private worker"
                .into(),
        );
    }
    let count = options.iter().map(|key| p.values(key).len()).sum::<usize>();
    if count > 1 {
        return Err("Specify only one Fleet device or baseline per worker.".into());
    }
    let baseline = p.value("fleet-baseline");
    if baseline.is_some() && p.value("fleet-worker-pool").is_none() {
        return Err("--fleet-baseline requires --fleet-worker-pool".into());
    }
    let create = p.value("fleet-create");
    if let Some(rules) = create {
        let rules = tether_hub_link::creation::Rules::parse(rules)
            .map_err(|problem| format!("--fleet-create: {problem}"))?;
        if p.value("fleet-worker-pool").is_none() {
            return Err("--fleet-create requires --fleet-worker-pool".into());
        }
        if rules.ios() && p.has("android-only") {
            return Err("Rules for iOS devices cannot be used with --android-only.".into());
        }
        if p.has("fleet-prepare")
            || p.has("fleet-worker-warm")
            || p.value("fleet-worker-idle").is_some()
        {
            return Err("--fleet-create starts without a device: omit --fleet-prepare, --fleet-worker-warm and --fleet-worker-idle".into());
        }
    }
    let sandbox = simulator_sandbox(p)?;
    if let Some(path) = p.value("fleet-worker-pool") {
        if count == 0 {
            return Err(
                "--fleet-worker-pool requires --fleet-simulator, --fleet-emulator, --fleet-baseline or --fleet-create".into(),
            );
        }
        if !path.starts_with('/') || p.values("fleet-worker-pool").len() != 1 {
            return Err("Specify --fleet-worker-pool once with an absolute path.".into());
        }
    }
    if let Some(raw) = p.value("fleet-worker-limit") {
        if !p.has("detached") || !p.has("fleet-worker-warm") {
            return Err("--fleet-worker-limit requires --detached and --fleet-worker-warm".into());
        }
        if !raw
            .parse::<u8>()
            .is_ok_and(|n| (1..=16).contains(&n) && n.to_string() == raw)
        {
            return Err("--fleet-worker-limit must be a count from 1 to 16".into());
        }
    }
    if p.has("fleet-worker-warm") && p.value("fleet-worker-idle").is_none() {
        return Err("--fleet-worker-warm requires --fleet-worker-idle".into());
    }
    if let Some(idle) = p.value("fleet-worker-idle") {
        if count == 0 {
            return Err(
                "--fleet-worker-idle requires --fleet-simulator, --fleet-emulator or --fleet-baseline".into(),
            );
        }
        tether_hub_link::sessions::parse_grace(idle, "--fleet-worker-idle")?;
    }
    // A preparation is one private device for the person at this Mac: no hub, no lease.
    let preparing = p.has("fleet-prepare");
    if preparing {
        let hosted = [
            "hub",
            "fleet-agent-access",
            "fleet-agents-only",
            "fleet-worker-warm",
            "fleet-worker-idle",
            "fleet-worker-limit",
            "network",
            "tailscale",
            "tunnel",
            "public-origin",
            "http-port",
        ];
        if baseline.is_none() || !p.has("detached") || p.value("state-dir").is_none() {
            return Err(
                "--fleet-prepare needs --fleet-baseline, --fleet-worker-pool, --detached and --state-dir. Use tether-fleet baseline prepare, which sets them.".into(),
            );
        }
        if let Some(option) = hosted
            .iter()
            .find(|option| p.has(option) || p.value(option).is_some())
        {
            return Err(format!(
                "--fleet-prepare keeps its device on this Mac and cannot be combined with --{option}"
            ));
        }
    }
    for option in options {
        let Some(spec) = p.value(option) else {
            continue;
        };
        if !(p.has("fleet-agents-only") || preparing)
            || p.has("demo")
            || (option == "fleet-simulator" && p.has("android-only"))
            || p.value("device-set").is_some()
            || !p.values("boot-avd").is_empty()
        {
            return Err(format!(
                "--{option} requires a dedicated --fleet-agents-only host with its own device storage"
            ));
        }
        if !matches!(option, "fleet-baseline" | "fleet-create")
            && !spec.split_once('@').is_some_and(|(model, runtime)| {
                !model.is_empty() && !runtime.is_empty() && !runtime.contains('@')
            })
        {
            return Err(format!(
                "--{option} needs a device type ID and runtime ID separated by @"
            ));
        }
    }
    if p.has("fleet-avd-idle-exit")
        && (!p.has("fleet-agents-only")
            || !p.has("android-only")
            || p.has("demo")
            || !p.values("boot-avd").is_empty()
            || count != 0)
    {
        return Err("--fleet-avd-idle-exit requires --fleet-agents-only --android-only. Omit --boot-avd and private workers.".into());
    }
    if !p.has("fleet-agents-only") && !preparing {
        return Ok(FleetWorker::default());
    }
    if !p.has("fleet-agent-access") && !preparing {
        return Err("--fleet-agents-only needs --fleet-agent-access".into());
    }
    for flag in [
        "http-port",
        "tunnel",
        "network",
        "tailscale",
        "allow-host",
        "browser-microphone",
        "browser-network-capture",
    ] {
        if p.has(flag) || !p.values(flag).is_empty() {
            return Err(format!(
                "--fleet-agents-only cannot be combined with --{flag}"
            ));
        }
    }
    // Resolve once. Every generation receives this exact provider spec,
    // even if the operator adds a different recipe while the worker runs.
    let mut worker = FleetWorker {
        simulator: p.value("fleet-simulator").map(str::to_owned),
        emulator: p.value("fleet-emulator").map(str::to_owned),
        emulator_hardware: None,
        baseline_pin: None,
        create: create.map(str::to_owned),
        sandbox,
    };
    if let (Some(id), Some(pool)) = (baseline, p.value("fleet-worker-pool")) {
        let selected = Baseline::load(Path::new(pool), id)?;
        match selected.platform() {
            Platform::Ios if p.has("android-only") => {
                return Err("An iOS baseline cannot be used with --android-only.".into());
            }
            Platform::Ios => worker.simulator = Some(selected.spec().to_owned()),
            Platform::Android if worker.sandbox.is_some() => {
                return Err("--fleet-simulator-sandbox is for iOS simulators, and this is an Android baseline.".into());
            }
            Platform::Android => {
                worker.emulator = Some(selected.spec().to_owned());
                worker.emulator_hardware = selected.hardware().argument();
            }
        }
        worker.baseline_pin = Some(selected.pin());
    }
    Ok(worker)
}

/// The options that say what this Mac offers and what it keeps free, checked; the settings file fills the rest at start.
fn mac_offer(p: &Parsed) -> Result<std::collections::BTreeMap<&'static str, String>, String> {
    use crate::mac_settings::{OFFER_KEYS, PROTECT_KEYS, SETTINGS};
    let mut given = std::collections::BTreeMap::new();
    for key in OFFER_KEYS.iter().chain(PROTECT_KEYS) {
        if let Some(text) = p.value(key) {
            if let Some(setting) = SETTINGS.find(key) {
                (setting.check)(text, &setting.option())?;
            }
            given.insert(*key, text.to_owned());
        }
    }
    // The one setting whose option is a flag.
    if p.has("simulator-window") {
        given.insert("simulator-window", "on".to_owned());
    }
    if p.has("android-only") && given.get("platforms").is_some_and(|text| text != "android") {
        return Err("--android-only means --platforms android; give one of them".into());
    }
    let worker = [
        "fleet-simulator",
        "fleet-emulator",
        "fleet-baseline",
        "fleet-create",
        "fleet-worker-pool",
    ]
    .iter()
    .any(|option| p.value(option).is_some());
    if worker && let Some(key) = given.keys().find(|key| OFFER_KEYS.contains(key)) {
        return Err(format!(
            "--{key} is for a Mac that serves its own devices. A disposable worker offers the one device it makes"
        ));
    }
    Ok(given)
}

/// `tether serve config …`: the options beside it say which file, and what would win over it.
fn serve_config(p: &Parsed) -> Built {
    let words: Vec<&str> = p.positionals.iter().map(String::as_str).collect();
    let config = match words.as_slice() {
        ["config", rest @ ..] => tether_hub_link::settings::Config::parse(rest),
        _ => {
            return Err(format!(
                "tether serve takes options only, and “{}” is not one (tether serve config … shows and changes this Mac's settings)",
                words.first().unwrap_or(&"")
            ));
        }
    }
    .ok_or("say what to do: tether serve config list, get <key>, set <key> <value>, unset <key>, check or path")?;
    Ok(Plan::of(Action::ServeConfig(
        config,
        Box::new(crate::serve::Request {
            state_dir: p.value("state-dir").map(absolute),
            demo: p.has("demo"),
            android_only: p.has("android-only"),
            settings: mac_offer(p)?,
            ..Default::default()
        }),
    ))
    .without_launch())
}

fn serve(p: &Parsed) -> Built {
    if !p.positionals.is_empty() {
        return serve_config(p);
    }
    if p.has("no-launch") {
        return Err("--no-launch makes no sense here: serve starts tether-daemon itself".into());
    }
    if p.value("device").is_some() {
        return Err("--device makes no sense here: serve serves every device".into());
    }
    if p.value("timeout").is_some() {
        return Err("--timeout makes no sense here: serve runs until you stop it".into());
    }
    let http_port = p
        .value("http-port")
        .map(|raw| {
            raw.parse::<u16>()
                .map_err(|_| "--http-port must be an integer from 0 through 65535")
        })
        .transpose()?;
    let web = !p.has("no-web");
    if !web && p.has("browser-microphone") {
        return Err("--browser-microphone cannot be used with --no-web".into());
    }
    let web_root = p.value("web-root").map(absolute);
    let web_api_only = p.has("web-api-only");
    let web_port = p
        .value("port")
        .map(|raw| {
            raw.parse::<u16>()
                .map_err(|_| "--port must be an integer from 0 through 65535")
        })
        .transpose()?;
    let has_web_flags = web_port.is_some()
        || web_root.is_some()
        || web_api_only
        || p.has("network")
        || p.has("tailscale")
        || !p.values("allow-host").is_empty()
        || p.has("tunnel")
        || p.value("public-origin").is_some();
    if !web && has_web_flags {
        return Err(
            "browser options (--port, --web-root, --web-api-only, --network, --tailscale, --allow-host, --tunnel and --public-origin) cannot be used with --no-web"
                .into(),
        );
    }
    if web_api_only && web_root.is_some() {
        return Err("--web-root and --web-api-only cannot be used together".into());
    }
    if web_api_only && p.has("tunnel") {
        return Err(
            "--web-api-only needs a separate web server; use --public-origin for its HTTPS proxy"
                .into(),
        );
    }
    let hub = p.value("hub").map(str::to_owned);
    let hub_token_file = p.value("hub-token-file").map(absolute);
    let hub_headers_file = p.value("hub-headers").map(absolute);
    if hub.is_some() && !web {
        return Err("--hub needs the browser endpoints the hub reaches; leave out --no-web".into());
    }
    if hub.is_some() && (p.has("tunnel") || p.value("public-origin").is_some()) {
        return Err(
            "--hub serves the page from the hub; --tunnel and --public-origin cannot be used with it"
                .into(),
        );
    }
    if hub.is_some() && p.has("browser-saved-passcodes") {
        return Err(
            "--browser-saved-passcodes does not work with --hub: devices of a fleet have no unlock."
                .into(),
        );
    }
    if hub.is_none() && hub_token_file.is_some() {
        return Err("--hub-token-file needs --hub with the hub's address".into());
    }
    if hub.is_none() && hub_headers_file.is_some() {
        return Err("--hub-headers needs --hub with the hub's address".into());
    }
    if hub.is_none() && p.has("allow-display-sleep") {
        return Err("--allow-display-sleep applies while joined to a hub and needs --hub".into());
    }
    let real_devices = real_devices(p)?;
    let worker = check_agents_only(p)?;
    check_hold_extras(p, &worker)?;
    if p.has("fleet-agent-access") && (hub.is_none() || real_devices == Some(true)) {
        return Err(
            "--fleet-agent-access needs --hub and cannot be combined with --real-devices".into(),
        );
    }
    let components = components(p, crate::serve::ComponentInstalls::INSTALLS, hub.is_some())?;
    if p.has("screen-previews") && hub.is_none() {
        return Err("--screen-previews needs --hub with the hub's address".into());
    }
    check_screen_previews(p)?;
    if p.has("hub-updates") && (hub.is_none() || is_single_use(p)) {
        return Err("--hub-updates needs --hub and is not for a single-use worker".into());
    }
    let session_grace = p
        .value("session-grace")
        .map(|text| tether_hub_link::sessions::parse_grace(text, "--session-grace"))
        .transpose()?
        .map(|grace| grace.as_secs());
    let load_limit = p
        .value("load-limit")
        .map(|text| tether_hub_link::admission::parse_load_limit(text, "--load-limit"))
        .transpose()?
        .map(|limit| limit.map_or_else(|| "off".to_owned(), |percent| percent.to_string()));
    let agent_devices = p
        .value("agent-devices")
        .map(|text| tether_hub_link::admission::parse_agent_devices(text, "--agent-devices"))
        .transpose()?
        .flatten();
    if p.has("run-goal") && p.has("demo") {
        return Err(
            "--run-goal cannot be used with --demo: the demo's devices are pictures, so a model has nothing to drive".into(),
        );
    }
    let android_only = p.has("android-only");
    if android_only && p.value("device-set").is_some() {
        return Err(
            "--device-set applies to iOS simulators and cannot be used with --android-only".into(),
        );
    }
    let browser = if web {
        crate::remote_browser::Request::for_command(
            p.has("network"),
            p.values("allow-host"),
            p.has("tunnel"),
            p.value("public-origin"),
        )?
        .with_tailscale(p.has("tailscale"))
    } else {
        crate::remote_browser::Request::default()
    };
    Ok(Plan::of(Action::Serve(Box::new(crate::serve::Request {
        allow: p.value("allow").map(str::to_owned),
        device_set: p.value("device-set").map(absolute),
        state_dir: p.value("state-dir").map(absolute),
        http_port,
        web,
        web_port,
        web_root,
        web_api_only,
        android_only,
        boot_avds: p.values("boot-avd").to_vec(),
        network: browser.network,
        tailscale: browser.tailscale,
        allow_hosts: browser.allow_hosts,
        tunnel: browser.tunnel,
        public_origin: browser.public_origin,
        demo: p.has("demo"),
        detached: p.has("detached"),
        browser_network_capture: p.has("browser-network-capture"),
        browser_saved_passcodes: p.has("browser-saved-passcodes"),
        hub,
        hub_token_file,
        hub_headers_file,
        fleet_agent_access: p.has("fleet-agent-access"),
        fleet_agent_files: p.has("fleet-agent-files"),
        fleet_agent_ports: p.has("fleet-agent-ports"),
        fleet_agent_port_list: p.value("fleet-agent-port-list").map(str::to_owned),
        fleet_agent_screen: p.has("fleet-agent-screen"),
        fleet_agent_adb: p.has("fleet-agent-adb"),
        screen_previews: p.has("screen-previews"),
        hub_updates: p.has("hub-updates"),
        fleet_agents_only: p.has("fleet-agents-only"),
        lab_devices: p.has("lab-devices"),
        components,
        auto_enroll: p.has("auto-enroll"),
        fleet_avd_idle_exit: p.has("fleet-avd-idle-exit"),
        fleet_simulator: worker.simulator,
        fleet_emulator: worker.emulator,
        fleet_emulator_hardware: worker.emulator_hardware,
        fleet_baseline_pin: worker.baseline_pin,
        fleet_create: worker.create,
        fleet_simulator_sandbox: worker.sandbox,
        fleet_worker_pool: p.value("fleet-worker-pool").map(str::to_owned),
        fleet_worker_limit: p.value("fleet-worker-limit").map(str::to_owned),
        fleet_prepare: p.has("fleet-prepare"),
        fleet_worker_warm: p.has("fleet-worker-warm"),
        fleet_worker_idle: p.value("fleet-worker-idle").map(str::to_owned),
        recover_simulators: p.has("recover-simulators"),
        allow_display_sleep: p.has("allow-display-sleep"),
        real_devices,
        device_sessions: p.has("device-sessions"),
        session_grace,
        load_limit,
        agent_devices,
        device_sound: device_sound(p)?,
        browser_microphone: p.has("browser-microphone"),
        run_goal: p.has("run-goal"),
        settings: mac_offer(p)?,
    })))
    .without_launch())
}

/// The options of `serve` and `hub serve --join` about iOS runtimes and Android images.
/// `installs` is the name of the first one: `tether hub` has a setting of the plain name.
fn components(
    p: &Parsed,
    installs: &str,
    joined: bool,
) -> Result<crate::serve::ComponentInstalls, String> {
    use crate::serve::ComponentInstalls;
    ComponentInstalls::read(
        p.value(installs),
        p.has(ComponentInstalls::ACCEPT),
        !joined || p.has("demo") || is_single_use(p),
    )
}

/// Whether the options start a worker that makes one device of its own.
fn is_single_use(p: &Parsed) -> bool {
    [
        "fleet-simulator",
        "fleet-emulator",
        "fleet-baseline",
        "fleet-create",
        "fleet-worker-pool",
    ]
    .iter()
    .any(|option| p.value(option).is_some())
}

/// `--real-devices` or `--no-real-devices`, if either was given; the daemon chooses otherwise
/// (served, except by a Mac joined to a hub).
fn real_devices(p: &Parsed) -> Result<Option<bool>, String> {
    match (p.has("real-devices"), p.has("no-real-devices")) {
        (true, true) => Err("--real-devices and --no-real-devices cannot be used together".into()),
        (true, false) => Ok(Some(true)),
        (false, true) => Ok(Some(false)),
        (false, false) => Ok(None),
    }
}

/// `--device-sound` or `--no-device-sound`, if either was given; the daemon has it off otherwise.
fn device_sound(p: &Parsed) -> Result<Option<bool>, String> {
    match (p.has("device-sound"), p.has("no-device-sound")) {
        (true, true) => Err("--device-sound and --no-device-sound cannot be used together".into()),
        (true, false) => Ok(Some(true)),
        (false, true) => Ok(Some(false)),
        (false, false) => Ok(None),
    }
}

fn hub(p: &Parsed) -> Built {
    use tether_hub::command::{
        ACCESS_OPTIONS, COMPONENT_OPTIONS, Command, ComponentCommand, INIT_OPTIONS, Init, Settings,
        UPDATE_OPTIONS, UpdateCommand,
    };
    let mut words = p.positionals.clone();
    let update = words.len() > 1 && words[0] == "host" && words[1] == "update";
    for (name, takes_value) in UPDATE_OPTIONS {
        if !p.has(name) && p.value(name).is_none() {
            continue;
        }
        if !update {
            if *name == "all" {
                // An option of release as well.
                continue;
            }
            return Err(format!("--{name} goes with host update"));
        }
        for value in p.values(name).iter().filter(|_| *takes_value) {
            words.extend([format!("--{name}"), value.clone()]);
        }
        if !takes_value {
            words.push(format!("--{name}"));
        }
    }
    if update {
        let operation: Vec<&str> = words[2..].iter().map(String::as_str).collect();
        UpdateCommand::parse(&operation)?;
    }
    let init = words.first().is_some_and(|word| word == "init");
    for (name, takes_value) in INIT_OPTIONS {
        if !p.has(name) && p.value(name).is_none() {
            continue;
        }
        if init {
            words.push(format!("--{name}"));
            if *takes_value {
                let text = p.value(name).unwrap_or_default();
                words.push(if *name == "admin-password-file" {
                    absolute(text)
                } else {
                    text.to_owned()
                });
            }
        } else if !["join", "yes"].contains(name) {
            // Those two are options of other commands as well.
            return Err(format!("--{name} goes with init"));
        }
    }
    if init {
        Init::parse(&words[1..])?;
    }
    let access = words.first().is_some_and(|word| word == "access");
    let component = words.first().is_some_and(|word| word == "component");
    for (name, takes_value) in COMPONENT_OPTIONS {
        let given = p.has(name) || p.value(name).is_some();
        if component && *takes_value {
            for value in p.values(name) {
                words.extend([format!("--{name}"), value.clone()]);
            }
        } else if component && given {
            words.push(format!("--{name}"));
        } else if given && ["all-hosts", "platform", "tag"].contains(name) {
            return Err(format!("--{name} goes with component"));
        }
    }
    let administration = tether_hub::administration::command::begins(&words);
    for (name, takes_value) in tether_hub_link::administration::OPTIONS {
        let given = p.has(name) || p.value(name).is_some();
        if administration && *takes_value {
            for value in p.values(name) {
                words.extend([format!("--{name}"), value.clone()]);
            }
        } else if administration && given {
            words.push(format!("--{name}"));
        } else if given && *name == "all" && !update {
            return Err("--all goes with release or host update".into());
        } else if given && HUB_ADMINISTRATION_OPTIONS.contains(name) {
            return Err(format!("--{name} goes with release, token or device"));
        }
    }
    if administration {
        if !p.rest.is_empty() {
            words.push("--".into());
            words.extend(p.rest.iter().cloned());
        }
        tether_hub::administration::command::parse(&words)?;
    }
    if component {
        // Its own sentence says more than the list of commands below.
        let operation: Vec<&str> = words[1..].iter().map(String::as_str).collect();
        ComponentCommand::parse(&operation)?;
    }
    for (name, takes_value) in ACCESS_OPTIONS {
        let taken = |options: &[(&str, bool)]| options.iter().any(|(option, _)| option == name);
        if component && taken(COMPONENT_OPTIONS)
            || init && taken(INIT_OPTIONS)
            || administration && *name == "yes"
        {
            continue;
        }
        if p.has(name) || p.value(name).is_some() {
            if !access {
                return Err(format!("--{name} goes with access"));
            }
            words.push(format!("--{name}"));
            if *takes_value {
                words.push(p.value(name).unwrap_or_default().to_owned());
            }
        }
    }
    if let Some(file) = p.value("request") {
        words.extend(["--request".to_owned(), file.to_owned()]);
    }
    let command = Command::parse(&words).ok_or(
        "say what to do: serve, health, status, config, admission test --request <file>, access, logs, events, usage, holds, release, settings, token list|revoke|create, account email, device list|tag, component list|install|remove, launch-defaults check|list, alerts list|check, alerts test <destination>, init, admin init, host add|list|update|remove|drain-agents|resume-agents or invite add|list|remove (see `tether hub --help`)",
    )?.with_log_options(p.value("lines"), p.value("since"), p.value("after"), p.has("follow"))?
    .with_operations_options(p.value("event"), p.value("host").filter(|_| !component && !administration), p.has("csv"), p.value("by"))?;
    let join = p.has("join") && !init;
    if join && command != Command::Serve {
        return Err("--join goes with serve: tether hub serve --join".into());
    }
    // The Mac's side of --join takes tether serve's options of the same names.
    let mac_option = HUB_MAC_OPTIONS
        .iter()
        .find(|name| p.has(name) || p.value(name).is_some())
        .filter(|name| !administration || **name != "name");
    if !join && let Some(name) = mac_option {
        return Err(format!(
            "--{name} is for this Mac's side of --join: tether hub serve --join --{name} …"
        ));
    }
    if p.has("android-only") && p.value("device-set").is_some() {
        return Err(
            "--device-set applies to iOS simulators and cannot be used with --android-only".into(),
        );
    }
    let port = p
        .value("port")
        .map(|raw| {
            raw.parse::<u16>()
                .map_err(|_| "--port must be an integer from 0 through 65535")
        })
        .transpose()?;
    let real_devices = real_devices(p)?;
    let device_sound = device_sound(p)?;
    let worker = check_agents_only(p)?;
    if p.has("fleet-agent-access") && real_devices == Some(true) {
        return Err("--fleet-agent-access cannot be combined with --real-devices".into());
    }
    check_hold_extras(p, &worker)?;
    let offer = mac_offer(p)?;
    let components = components(p, "mac-component-installs", join)?;
    check_screen_previews(p)?;
    let mac = join.then(|| {
        Box::new(crate::serve::Request {
            web: true,
            web_port: port,
            allow: p.value("allow").map(str::to_owned),
            device_set: p.value("device-set").map(absolute),
            state_dir: p.value("mac-state-dir").map(absolute),
            android_only: p.has("android-only"),
            boot_avds: p.values("boot-avd").to_vec(),
            demo: p.has("demo"),
            detached: p.has("detached"),
            browser_network_capture: p.has("browser-network-capture"),
            allow_display_sleep: p.has("allow-display-sleep"),
            hub_headers_file: p.value("hub-headers").map(absolute),
            fleet_agent_access: p.has("fleet-agent-access"),
            fleet_agent_files: p.has("fleet-agent-files"),
            fleet_agent_ports: p.has("fleet-agent-ports"),
            fleet_agent_port_list: p.value("fleet-agent-port-list").map(str::to_owned),
            fleet_agent_screen: p.has("fleet-agent-screen"),
            fleet_agent_adb: p.has("fleet-agent-adb"),
            screen_previews: p.has("screen-previews"),
            fleet_agents_only: p.has("fleet-agents-only"),
            lab_devices: p.has("lab-devices"),
            components,
            auto_enroll: p.has("auto-enroll"),
            fleet_avd_idle_exit: p.has("fleet-avd-idle-exit"),
            fleet_simulator: worker.simulator,
            fleet_emulator: worker.emulator,
            fleet_emulator_hardware: worker.emulator_hardware,
            fleet_baseline_pin: worker.baseline_pin,
            fleet_create: worker.create,
            fleet_simulator_sandbox: worker.sandbox,
            fleet_worker_pool: p.value("fleet-worker-pool").map(str::to_owned),
            fleet_worker_limit: p.value("fleet-worker-limit").map(str::to_owned),
            fleet_worker_warm: p.has("fleet-worker-warm"),
            fleet_worker_idle: p.value("fleet-worker-idle").map(str::to_owned),
            recover_simulators: p.has("recover-simulators"),
            real_devices,
            device_sound,
            browser_microphone: p.has("browser-microphone"),
            settings: offer,
            ..Default::default()
        })
    });
    // Every setting of the hub's table is an option of the same name; a new one needs an `Opt`
    // below (a test checks that) and nothing here.
    let mut settings = Settings::default();
    for setting in tether_hub::settings::TABLE {
        if let Some(text) = p.value(setting.key) {
            // One that may also be a list or `off` says itself what an absolute path is.
            let text = if setting.path && !setting.list {
                absolute(text)
            } else {
                text.to_owned()
            };
            settings.set_option(setting.key, text);
        }
    }
    Ok(Plan::of(Action::Hub(crate::hub::Request {
        command,
        settings,
        mac,
        name: p.value("name").filter(|_| join).map(str::to_owned),
    }))
    .without_launch())
}

/// People see the stills on the fleet page, so a Mac that takes agents alone offers none.
fn check_screen_previews(p: &Parsed) -> Result<(), String> {
    if p.has("screen-previews") && p.has("fleet-agents-only") {
        return Err("--screen-previews cannot be combined with --fleet-agents-only".into());
    }
    Ok(())
}

/// The options only `tether hub release`, `tether hub token` and `tether hub device` take.
const HUB_ADMINISTRATION_OPTIONS: &[&str] = &[
    "token",
    "run",
    "reason",
    "unused-for",
    "person",
    "admin",
    "days",
    "set",
    "clear",
];

/// The options of `tether hub serve --join` that go to this Mac's side, as `tether serve`'s.
const HUB_MAC_OPTIONS: &[&str] = &[
    "name",
    "port",
    "allow",
    "device-set",
    "mac-state-dir",
    "android-only",
    "boot-avd",
    "demo",
    "detached",
    "browser-network-capture",
    "allow-display-sleep",
    "hub-headers",
    "fleet-agent-access",
    "fleet-agent-files",
    "fleet-agent-ports",
    "fleet-agent-port-list",
    "fleet-agent-screen",
    "fleet-agent-adb",
    "screen-previews",
    "fleet-agents-only",
    "lab-devices",
    "auto-enroll",
    "mac-component-installs",
    "accept-android-licenses",
    "fleet-avd-idle-exit",
    "fleet-worker-pool",
    "fleet-worker-limit",
    "fleet-worker-warm",
    "fleet-simulator",
    "fleet-emulator",
    "fleet-baseline",
    "fleet-create",
    "fleet-simulator-sandbox",
    "fleet-simulator-sandbox-ports",
    "fleet-worker-idle",
    "recover-simulators",
    "real-devices",
    "no-real-devices",
    "device-sound",
    "no-device-sound",
    "browser-microphone",
    "platforms",
    "offer",
    "virtual-devices",
    "tags",
    "ios-tags",
    "android-tags",
    "service-tiers",
    "service-tier",
    "android-service-tier",
    "slim-keep",
    "slim-disable",
    "watching",
    "simulator-window",
    "ios-devices",
    "android-devices",
    "running-devices",
    "device-weight",
    "device-memory",
    "reserve-memory",
    "existing-simulators",
    "existing-emulators",
    "starts-at-once",
    "ios-start-timeout",
    "slim-start-timeout",
    "android-start-timeout",
    "create-timeout",
    "command-timeout",
    "ios-fps",
    "ios-max-size",
    "android-fps",
    "android-max-size",
    "adb",
    "android-dns",
    "android-grpc-port",
    "idle-shutdown",
    "idle-delete",
    "free-disk",
    "pressure",
    "warm-pressure",
    "warm-free-memory",
];

fn tools(p: &Parsed) -> Built {
    Ok(Plan::of(Action::Tools(p.positionals.first().cloned())))
}

fn call(p: &Parsed) -> Built {
    let tool = positional(p, 0, "tool name (see `tether tools`)")?.to_owned();
    let mut args = Map::new();
    if let Some(json_text) = p.value("args") {
        let text = if json_text == "-" {
            let mut text = String::new();
            std::io::Read::read_to_string(&mut std::io::stdin(), &mut text)
                .map_err(|e| format!("could not read the arguments from stdin: {e}"))?;
            text
        } else {
            json_text.to_owned()
        };
        match serde_json::from_str::<Value>(&text) {
            Ok(Value::Object(object)) => args = object,
            Ok(_) => {
                return Err(
                    "--args must be a JSON object, for example '{\"label\":\"Sign In\"}'".into(),
                );
            }
            Err(e) => return Err(format!("--args is not valid JSON: {e}")),
        }
    }
    let mut pairs = Vec::new();
    for word in &p.positionals[1..] {
        let (key, value) = word
            .split_once('=')
            .filter(|(key, _)| !key.is_empty())
            .ok_or_else(|| format!("\"{word}\" is not key=value"))?;
        pairs.push((key.to_owned(), value.to_owned()));
    }
    Ok(Plan {
        action: Action::Call { tool, args, pairs },
        save_to: p.value("output").map(str::to_owned),
        path_only: false,
        never_launches: false,
    })
}

// MARK: Devices

fn devices(p: &Parsed) -> Built {
    let verb = p.positionals.first().map(String::as_str).unwrap_or("list");
    if p.has("booted") && verb != "list" {
        return Err("--booted only applies to the list".into());
    }
    match verb {
        "list" => {
            if p.positionals.len() > 1 {
                return Err(format!("unexpected argument \"{}\"", p.positionals[1]));
            }
            let mut args = Map::new();
            if p.has("booted") {
                args.insert("state".into(), json!("booted"));
            }
            json_format(p, &mut args);
            plan("list_devices", args)
        }
        // Optional: left out, the one booted device.
        "select" => plan("select_device", optional_device(p, 1)),
        "remove" => {
            let args = optional_device(p, 1);
            if args.is_empty() {
                return Err("missing device to remove (a name or id from `tether devices`)".into());
            }
            plan("remove_device_from_list", args)
        }
        // Always asks the person (the tool erases nothing but cannot be undone from this Mac).
        "unpair" => {
            let args = optional_device(p, 1);
            if args.is_empty() {
                return Err("missing device to unpair (a name or id from `tether devices`)".into());
            }
            plan("unpair_device", args)
        }
        other => Err(format!(
            "unknown action \"{other}\"; use list, select, remove or unpair"
        )),
    }
}

/// The device named at `index`, or by `--device`; empty when neither names one.
fn optional_device(p: &Parsed, index: usize) -> Map<String, Value> {
    let mut args = Map::new();
    let name = p
        .positionals
        .get(index)
        .map(String::as_str)
        .or_else(|| p.value("device"));
    set_text(&mut args, "device", name);
    args
}

/// `control on <device>` and `control off <device>`: the consent (and, where needed, the test
/// runner) that lets Tether control a real iPhone or iPad. The device must be named, so no phone
/// is controlled, and nothing installed on one, by chance.
fn control(p: &Parsed) -> Built {
    let verb = positional(p, 0, "action: on or off")?;
    let mut args = optional_device(p, 1);
    if args.is_empty() {
        return Err(format!(
            "missing device to turn control {verb} for (a name or id from `tether devices`)"
        ));
    }
    match verb {
        "on" => {
            set_text(&mut args, "team", p.value("team"));
            set_text(&mut args, "bundle_prefix", p.value("bundle-prefix"));
            plan("set_up_device_control", args)
        }
        "off" => {
            if p.value("team").is_some() || p.value("bundle-prefix").is_some() {
                return Err("--team and --bundle-prefix only apply to `control on`".into());
            }
            plan("remove_device_control", args)
        }
        other => Err(format!("unknown action \"{other}\"; use on or off")),
    }
}

fn mirror(p: &Parsed) -> Built {
    let verb = positional(p, 0, "action: start, stop or reconnect")?;
    let tool = match verb {
        "start" => "start_mirroring",
        "stop" => "stop_mirroring",
        "reconnect" => "reconnect_mirroring",
        other => {
            return Err(format!(
                "unknown action \"{other}\"; use start, stop or reconnect"
            ));
        }
    };
    plan(tool, optional_device(p, 1))
}

// MARK: Settings and diagnostics

fn settings(p: &Parsed) -> Built {
    let verb = p.positionals.first().map(String::as_str).unwrap_or("list");
    match verb {
        "list" => {
            if p.positionals.len() > 1 {
                return Err(format!("unexpected argument \"{}\"", p.positionals[1]));
            }
            plan("get_tether_settings", Map::new())
        }
        "set" => {
            let key = positional(p, 1, "setting key (see `tether settings`)")?;
            let value = positional(p, 2, "value")?;
            if p.positionals.len() > 3 {
                return Err(format!("unexpected argument \"{}\"", p.positionals[3]));
            }
            let mut args = Map::new();
            args.insert("key".into(), json!(key));
            args.insert("value".into(), json!(value));
            plan("set_tether_setting", args)
        }
        other => Err(format!("unknown action \"{other}\"; use list or set")),
    }
}

fn diagnostics(p: &Parsed) -> Built {
    let mut args = Map::new();
    set_text(
        &mut args,
        "folder",
        p.value("output").map(absolute).as_deref(),
    );
    plan("export_diagnostics", args)
}

fn device_argument(p: &Parsed) -> Result<Map<String, Value>, String> {
    device_argument_in(p, crate::simulator_run::device_from_environment())
}

/// The device a command names, or else `environment`: `TETHER_DEVICE`.
fn device_argument_in(
    p: &Parsed,
    environment: Option<String>,
) -> Result<Map<String, Value>, String> {
    let name = p
        .positionals
        .first()
        .map(String::as_str)
        .or_else(|| p.value("device"))
        .or(environment.as_deref());
    let name = name.ok_or("missing device (a name or id from `tether devices`)")?;
    let mut args = Map::new();
    args.insert("device".into(), json!(name));
    Ok(args)
}

fn boot(p: &Parsed) -> Built {
    let mut args = device_argument(p)?;
    if p.has("cold") {
        args.insert("cold_boot".into(), json!(true));
    }
    plan("boot_device", args)
}

fn shutdown(p: &Parsed) -> Built {
    let request = crate::shutdown_all::Request {
        yes: p.has("yes"),
        include_held: p.has("include-held"),
    };
    if !p.has("all") {
        if request != crate::shutdown_all::Request::default() {
            return Err("--yes and --include-held go with --all".into());
        }
        return plan("shutdown_device", device_argument(p)?);
    }
    if !p.positionals.is_empty() || p.value("device").is_some() {
        return Err("give a device or --all, not both".into());
    }
    if request.yes && request.include_held {
        return Err(
            "--include-held ends other people's sessions, so it always asks: leave out --yes"
                .into(),
        );
    }
    Ok(Plan::of(Action::ShutdownAll(request)).without_launch())
}

fn restart(p: &Parsed) -> Built {
    let mut args = device_argument(p)?;
    match (p.has("slim"), p.has("full")) {
        (true, true) => return Err("--slim and --full cannot both be given".into()),
        (true, false) => {
            args.insert("slim".into(), json!(true));
        }
        (false, true) => {
            args.insert("slim".into(), json!(false));
        }
        (false, false) => {}
    }
    plan("restart_device", args)
}

fn erase(p: &Parsed) -> Built {
    plan("erase_device", device_argument(p)?)
}

fn release(p: &Parsed) -> Built {
    plan("release_device", device_argument(p)?)
}

fn create_simulator(p: &Parsed) -> Built {
    let name = positional(p, 0, "name for the new simulator")?;
    let model = p
        .value("model")
        .ok_or("missing --model, a device type such as \"iPhone 17 Pro\"")?;
    let mut args = Map::new();
    args.insert("name".into(), json!(name));
    args.insert("model".into(), json!(model));
    set_text(&mut args, "os_version", p.value("os"));
    plan("create_simulator", args)
}

/// `sim-rename` and `sim-clone` take a device and a name, or just the name with
/// `--device` or `TETHER_DEVICE`.
fn simulator_with_name(p: &Parsed, tool: &'static str) -> Built {
    let (device, name) = if p.positionals.len() > 1 {
        (p.positionals.first(), positional(p, 1, "new name")?)
    } else {
        (None, positional(p, 0, "new name")?)
    };
    let mut args = named_device(p, device)?;
    args.insert("name".into(), json!(name));
    plan(tool, args)
}

fn erase_simulator(p: &Parsed) -> Built {
    plan("erase_simulator", device_argument(p)?)
}

fn delete_simulator(p: &Parsed) -> Built {
    plan("delete_simulator", device_argument(p)?)
}

fn simulator_info(p: &Parsed) -> Built {
    let mut args = optional_device(p, 0);
    json_format(p, &mut args);
    plan("describe_simulator", args)
}

fn simulator_models(p: &Parsed) -> Built {
    let mut args = Map::new();
    if p.has("json") {
        args.insert("format".into(), json!("json"));
    }
    plan("list_simulator_models", args)
}

/// `tether sim-cache [list]` and `tether sim-cache build <runtime|device>`.
fn simulator_cache(p: &Parsed) -> Built {
    let verb = p.positionals.first().map(String::as_str).unwrap_or("list");
    match verb {
        "list" => {
            if p.positionals.len() > 1 {
                return Err(format!("unexpected argument \"{}\"", p.positionals[1]));
            }
            let mut args = Map::new();
            json_format(p, &mut args);
            plan("list_simulator_runtimes", args)
        }
        "build" => {
            let mut args = Map::new();
            match (p.positionals.get(1), p.value("device")) {
                (Some(_), Some(_)) => {
                    return Err("give a runtime or a device, not both".into());
                }
                (Some(word), None) if names_a_runtime(word) => {
                    args.insert("runtime".into(), json!(word));
                }
                (Some(word), None) => {
                    args.insert("device".into(), json!(word));
                }
                (None, Some(device)) => {
                    args.insert("device".into(), json!(device));
                }
                (None, None) => {
                    return Err("missing runtime or device: a runtime from `tether sim-cache`, such as \"iOS 26.3\", or a simulator from `tether devices`".into());
                }
            }
            plan("build_shared_cache", args)
        }
        other => Err(format!("unknown action \"{other}\"; use list or build")),
    }
}

/// Whether `word` names a simulator runtime rather than a device: a runtime id, a version such
/// as "26.3", or a platform and version such as "iOS 26.3".
fn names_a_runtime(word: &str) -> bool {
    let is_version = |text: &str| {
        !text.is_empty()
            && text.chars().all(|c| c.is_ascii_digit() || c == '.')
            && text.chars().next().is_some_and(|c| c.is_ascii_digit())
    };
    if word.starts_with("com.apple.CoreSimulator.SimRuntime.") || is_version(word) {
        return true;
    }
    let Some((platform, version)) = word.split_once(' ') else {
        return false;
    };
    ["ios", "ipados", "watchos", "tvos", "visionos", "xros"]
        .contains(&platform.to_ascii_lowercase().as_str())
        && is_version(version.trim())
}

/// How long a command waits for its answer when `--timeout` is not given, where the usual five
/// minutes is too short: building a shared cache takes several.
pub fn default_timeout_seconds(command: &Cmd, p: &Parsed) -> Option<f64> {
    (command.name == "sim-cache" && p.positionals.first().map(String::as_str) == Some("build"))
        .then_some(30.0 * 60.0)
}

fn simulator(p: &Parsed) -> Built {
    let verb = positional(p, 0, "action (run)")?;
    if verb != "run" {
        return Err(format!("unknown action \"{verb}\"; use run"));
    }
    if p.value("device").is_some() {
        return Err("--device makes no sense here: run makes a simulator of its own".into());
    }
    if p.rest.is_empty() {
        return Err("missing the command to run after --".into());
    }
    Ok(Plan::of(Action::SimulatorRun(
        crate::simulator_run::Request {
            model: p.value("model").map(str::to_owned),
            os: p.value("os").map(str::to_owned),
            name: p.value("name").map(str::to_owned),
            keep: p.has("keep"),
            command: p.rest.clone(),
        },
    )))
}

// MARK: Screen

fn screenshot(p: &Parsed) -> Built {
    let mut args = Map::new();
    if p.has("native") {
        args.insert("resolution".into(), json!("native"));
    }
    let output = p.value("output");
    let format = match p.value("format") {
        Some(format) => Some(format.to_lowercase()),
        None => output.and_then(|path| {
            match Path::new(path)
                .extension()?
                .to_string_lossy()
                .to_lowercase()
                .as_str()
            {
                "jpg" | "jpeg" => Some("jpeg".to_owned()),
                _ => None,
            }
        }),
    };
    set_text(&mut args, "format", format.as_deref());
    Ok(Plan {
        action: Action::Tool {
            tool: "screenshot",
            args,
        },
        save_to: output.map(str::to_owned),
        path_only: true,
        never_launches: false,
    })
}

fn watch(p: &Parsed) -> Built {
    if p.has("json") {
        return Err("--json makes no sense here: watch draws on the terminal".into());
    }
    let fps = match p.value("fps") {
        Some(text) => text
            .parse::<u32>()
            .ok()
            .filter(|fps| (1..=crate::watch::MAXIMUM_FPS).contains(fps))
            .ok_or_else(|| {
                format!(
                    "--fps must be a whole number from 1 to {}, not \"{text}\"",
                    crate::watch::MAXIMUM_FPS
                )
            })?,
        None => crate::watch::DEFAULT_FPS,
    };
    Ok(Plan::of(Action::Watch(crate::watch::Request {
        fps,
        native: p.has("native"),
        force: p.has("force"),
        view_only: p.has("view-only"),
    })))
}

fn elements(p: &Parsed) -> Built {
    let mut args = Map::new();
    set_flag(&mut args, "interactive_only", p.has("interactive"));
    if p.has("all") && !p.has("refs") {
        return Err("--all needs --refs".into());
    }
    if p.has("refs") {
        args.insert("refs".into(), json!(true));
        set_flag(&mut args, "include_offscreen", p.has("all"));
    }
    if p.has("reading-order") {
        if p.has("refs") || p.has("interactive") {
            return Err("--reading-order takes neither --refs nor --interactive".into());
        }
        args.insert("reading_order".into(), json!(true));
    }
    if p.has("json") && (p.has("refs") || p.has("reading-order")) {
        args.insert("format".into(), json!("json"));
    }
    plan("describe_ui", args)
}

fn settle(p: &Parsed) -> Built {
    let mut args = Map::new();
    settle_args(p, &mut args)?;
    plan("settle", args)
}

fn record(p: &Parsed) -> Built {
    match positional(p, 0, "action: start, stop, status, frame, diff or changes")? {
        "start" => {
            let mut args = Map::new();
            set_text(&mut args, "path", p.value("path").map(absolute).as_deref());
            set_flag(&mut args, "write_index", p.has("index"));
            plan("start_recording", args)
        }
        "stop" => plan("stop_recording", Map::new()),
        "status" => plan("recording_status", Map::new()),
        other => Err(format!(
            "record takes start, stop, status, frame, diff or changes, not \"{other}\""
        )),
    }
}

fn buffer(p: &Parsed) -> Built {
    let action = positional(p, 0, "action: start, stop, status, list, frame or dump")?;
    let (tool, allowed): (&'static str, &[&str]) = match action {
        "start" => (
            "buffer_start",
            &["seconds", "fps", "max-long-edge", "quality", "max-bytes"],
        ),
        "stop" => ("buffer_stop", &[]),
        "status" => ("buffer_status", &[]),
        "list" => ("buffer_list", &["from", "to", "changed-only"]),
        "frame" => ("buffer_frame", &["index", "at", "output"]),
        "dump" => ("buffer_dump", &["dir", "from", "to"]),
        _ => return Err(format!("Unknown buffer action \"{action}\".")),
    };
    for flag in [
        "seconds",
        "fps",
        "max-long-edge",
        "quality",
        "max-bytes",
        "from",
        "to",
        "changed-only",
        "index",
        "at",
        "output",
        "dir",
    ] {
        if p.has(flag) && !allowed.contains(&flag) {
            return Err(format!("--{flag} is unavailable for buffer {action}."));
        }
    }
    let mut args = Map::new();
    for (flag, key) in [
        ("seconds", "seconds"),
        ("quality", "jpeg_quality"),
        ("at", "at_ms"),
        ("from", "from_ms"),
        ("to", "to_ms"),
    ] {
        if let Some(value) = p.value(flag) {
            args.insert(key.into(), number_value(number(value, flag)?));
        }
    }
    for (flag, key) in [
        ("fps", "fps"),
        ("max-long-edge", "max_long_edge"),
        ("max-bytes", "max_bytes"),
        ("index", "index"),
    ] {
        if let Some(value) = p.value(flag) {
            args.insert(key.into(), json!(whole(value, flag)?));
        }
    }
    set_flag(&mut args, "changed_only", p.has("changed-only"));
    set_text(
        &mut args,
        "output",
        p.value("output").map(absolute).as_deref(),
    );
    set_text(
        &mut args,
        "directory",
        p.value("dir").map(absolute).as_deref(),
    );
    plan(tool, args)
}

// MARK: Touch and keys

/// Whether this invocation reads `--timeout` itself (a quiet-UI deadline, or the time limit of an
/// installation) instead of as the connection deadline.
pub fn uses_settle_timeout(command: &Cmd, p: &Parsed) -> bool {
    command.name == "settle"
        || (matches!(command.name, "tap" | "double-tap" | "long-press") && p.has("settle"))
        || (command.name == "hub" && p.positionals.first().map(String::as_str) == Some("component"))
}

fn settle_args(p: &Parsed, args: &mut Map<String, Value>) -> Result<(), String> {
    if let Some(timeout) = p.value("timeout") {
        let ms = whole(timeout, "--timeout")?;
        if !(1..=30_000).contains(&ms) {
            return Err("--timeout for settle must be between 1 and 30000 milliseconds".into());
        }
        args.insert("timeout_ms".into(), json!(ms));
    }
    args.insert(
        "format".into(),
        json!(if p.has("json") { "json" } else { "text" }),
    );
    Ok(())
}

fn gesture_args(p: &Parsed) -> Result<Map<String, Value>, String> {
    let mut args = target(p)?;
    if p.has("settle") {
        args.insert("settle".into(), json!(true));
        settle_args(p, &mut args)?;
    }
    Ok(args)
}

fn tap(p: &Parsed) -> Built {
    plan("tap", gesture_args(p)?)
}

fn double_tap(p: &Parsed) -> Built {
    plan("double_tap", gesture_args(p)?)
}

fn long_press(p: &Parsed) -> Built {
    let mut args = gesture_args(p)?;
    set(&mut args, "duration_ms", opt_whole(p, "duration")?);
    plan("long_press", args)
}

/// The endpoints of a swipe or drag: `--from` and `--to`, or `--path`.
fn stroke(p: &Parsed) -> Result<Map<String, Value>, String> {
    let mut args = Map::new();
    match (p.value("from"), p.value("to"), p.value("path")) {
        (Some(from), Some(to), None) => {
            let from = point(from, "--from")?;
            let to = point(to, "--to")?;
            args.insert("from_x".into(), from["x"].clone());
            args.insert("from_y".into(), from["y"].clone());
            args.insert("to_x".into(), to["x"].clone());
            args.insert("to_y".into(), to["y"].clone());
        }
        (None, None, Some(path)) => {
            args.insert("path".into(), path_points(path)?);
        }
        _ => return Err("give --from x,y and --to x,y, or --path \"x,y x,y …\"".into()),
    }
    Ok(args)
}

fn swipe(p: &Parsed) -> Built {
    let mut args = stroke(p)?;
    set(&mut args, "duration_ms", opt_whole(p, "duration")?);
    plan("swipe", args)
}

fn element_argument(raw: &str) -> Result<Value, String> {
    if raw.trim_start().starts_with('{') {
        serde_json::from_str(raw).map_err(|e| format!("invalid selector: {e}"))
    } else if raw.trim().is_empty() {
        Err("give an element selector".into())
    } else {
        Ok(json!(raw))
    }
}

fn drag(p: &Parsed) -> Built {
    let mut args = match p.positionals.as_slice() {
        [] => stroke(p)?,
        [from, to]
            if ["from", "to", "path"]
                .iter()
                .all(|key| p.value(key).is_none()) =>
        {
            Map::from_iter([
                ("from".into(), element_argument(from)?),
                ("to".into(), element_argument(to)?),
            ])
        }
        _ => return Err("give two elements, --from and --to, or --path".into()),
    };
    set(&mut args, "hold_ms", opt_whole(p, "hold")?);
    set(&mut args, "duration_ms", opt_whole(p, "duration")?);
    plan("drag", args)
}

fn scroll(p: &Parsed) -> Built {
    let direction = positional(p, 0, "direction: up, down, left or right")?;
    let mut args = Map::new();
    args.insert("direction".into(), json!(direction.to_lowercase()));
    set(&mut args, "distance", opt_number(p, "distance")?);
    if p.has("stop-before-lift") {
        args.insert("stop_before_lift".into(), json!(true));
    }
    for key in ["inside", "until"] {
        if let Some(raw) = p.value(key) {
            args.insert(key.into(), element_argument(raw)?);
        }
    }
    if let Some(max) = opt_whole(p, "max-passes")? {
        if p.value("until").is_none() || !matches!(max.as_u64(), Some(1..=50)) {
            return Err("--max-passes requires --until and a count from 1 to 50".into());
        }
        args.insert("max_passes".into(), max);
    }
    plan("scroll", args)
}

fn pinch(p: &Parsed) -> Built {
    let scale = match positional(p, 0, "scale (2 zooms in, 0.5 zooms out) or in/out")? {
        "in" => 2.0,
        "out" => 0.5,
        other => number(other, "scale")?,
    };
    let mut args = Map::new();
    args.insert("scale".into(), number_value(scale));
    if p.value("x").is_some() != p.value("y").is_some() {
        return Err("--x and --y go together".into());
    }
    set(&mut args, "x", opt_number(p, "x")?);
    set(&mut args, "y", opt_number(p, "y")?);
    set(&mut args, "duration_ms", opt_whole(p, "duration")?);
    plan("pinch", args)
}

/// Accept the MCP array as JSON or a short list of time:value pairs.
fn timed_entries(text: &str, name: &str) -> Result<Value, String> {
    if text.trim_start().starts_with('[') {
        return serde_json::from_str(text).map_err(|e| format!("invalid --{name} JSON: {e}"));
    }
    let mut entries = Vec::new();
    for item in text.split_whitespace() {
        let (ms, value) = item
            .split_once(':')
            .ok_or_else(|| format!("--{name} needs a time in ms followed by ':' in {item}"))?;
        let at = whole(ms, "sample time")?;
        entries.push(if name == "keyframes" {
            json!({"at_ms": at, "angle": number_value(number(value, "hinge angle")?)})
        } else {
            let points = value
                .split(':')
                .map(|pair| point(pair, "--samples"))
                .collect::<Result<Vec<_>, _>>()?;
            json!({"at_ms": at, "points": points})
        });
    }
    Ok(Value::Array(entries))
}

/// Check the same combinations and timeline limits locally as the server does.
fn timed_plan(tool: tether_core::tools::Tool, args: Map<String, Value>) -> Built {
    tether_core::tools::call::ParsedCall::parse(tool, &args, Path::new(""))
        .map_err(|error| error.to_string())?;
    plan(tool.name(), args)
}

fn gesture(p: &Parsed) -> Built {
    let kind = positional(
        p,
        0,
        "gesture kind (rotate, pan, transform, tap, swipe or path)",
    )?;
    let mut args = Map::from_iter([("kind".into(), json!(kind))]);
    for key in ["x", "y", "dx", "dy", "degrees", "scale", "radius"] {
        set(&mut args, key, opt_number(p, key)?);
    }
    for key in ["from", "to"] {
        if let Some(value) = p.value(key) {
            let xy = point(value, &format!("--{key}"))?;
            args.insert(format!("{key}_x"), xy["x"].clone());
            args.insert(format!("{key}_y"), xy["y"].clone());
        }
    }
    set(&mut args, "duration_ms", opt_whole(p, "duration")?);
    if let Some(samples) = p.value("samples") {
        args.insert("samples".into(), timed_entries(samples, "samples")?);
    }
    timed_plan(tether_core::tools::Tool::Gesture, args)
}

fn type_text(p: &Parsed) -> Built {
    let words: Vec<_> = p
        .positionals
        .iter()
        .chain(&p.rest)
        .map(String::as_str)
        .collect();
    if words.is_empty() {
        return Err("missing text to type".into());
    }
    let text = words.join(" ");
    let mut args = Map::new();
    if let Some(layout) = p.value("layout") {
        keyboard::KeyboardLayout::parse(layout)?.prepare(&text)?;
        args.insert("layout".into(), json!(layout.to_ascii_lowercase()));
    }
    args.insert("text".into(), Value::String(text));
    set_flag(&mut args, "clear", p.has("clear"));
    set_flag(&mut args, "submit", p.has("submit"));
    plan("type_text", args)
}

/// No words read the alert on screen; words answer it (accept, dismiss, a role or a label).
fn alert(p: &Parsed) -> Built {
    // Words after `--` count too, so a label that starts with a dash can be named.
    let words: Vec<&str> = p
        .positionals
        .iter()
        .chain(&p.rest)
        .map(String::as_str)
        .collect();
    if words.is_empty() {
        return plan("get_alert", Map::new());
    }
    let mut args = Map::new();
    args.insert("action".into(), json!(words.join(" ")));
    plan("handle_alert", args)
}

// MARK: Web views

const PAGE: Opt = Opt::value(
    "page",
    "id",
    "The web view: an id from `tether webviews`, an app's bundle id, or part of the page's URL or title. Left out, the simulator's only web view.",
);

/// The words of a selector or an expression: several are one, with spaces between them.
fn words(p: &Parsed) -> String {
    p.positionals
        .iter()
        .chain(&p.rest)
        .map(String::as_str)
        .collect::<Vec<_>>()
        .join(" ")
}

fn webviews(p: &Parsed) -> Built {
    match p.positionals.first().map(String::as_str) {
        None => plan("list_webviews", Map::new()),
        Some("open") => {
            let mut args = Map::new();
            let page = p.positionals.get(1).map(String::as_str).or(p.value("page"));
            set_text(&mut args, "page", page);
            plan("open_web_inspector", args)
        }
        Some(other) => Err(format!("webviews takes open or nothing, not \"{other}\"")),
    }
}

fn web_element(p: &Parsed) -> Built {
    let selector = words(p);
    let mut args = Map::new();
    match (
        selector.trim().is_empty(),
        opt_number(p, "x")?,
        opt_number(p, "y")?,
    ) {
        (false, None, None) => {
            args.insert("selector".into(), json!(selector));
        }
        (true, Some(x), Some(y)) => {
            args.insert("x".into(), x);
            args.insert("y".into(), y);
        }
        (true, None, None) => {
            return Err(
                "missing CSS selector, for example \"#checkout\" (or a point with --x and --y)"
                    .into(),
            );
        }
        _ => return Err("give a CSS selector, or a point with both --x and --y".into()),
    }
    set_text(&mut args, "page", p.value("page"));
    plan("inspect_webview_element", args)
}

fn web_html(p: &Parsed) -> Built {
    let selector = words(p);
    let mut args = Map::new();
    if !selector.trim().is_empty() {
        args.insert("selector".into(), json!(selector));
    }
    set_text(&mut args, "page", p.value("page"));
    set(&mut args, "max_length", opt_whole(p, "max")?);
    plan("get_webview_html", args)
}

fn web_console(p: &Parsed) -> Built {
    let mut args = Map::new();
    set_text(&mut args, "page", p.value("page"));
    set(&mut args, "limit", opt_whole(p, "limit")?);
    plan("get_webview_console", args)
}

fn web_eval(p: &Parsed) -> Built {
    let expression = words(p);
    if expression.trim().is_empty() {
        return Err("missing JavaScript expression, for example \"document.title\"".into());
    }
    let mut args = Map::new();
    args.insert("expression".into(), json!(expression));
    set_text(&mut args, "page", p.value("page"));
    plan("evaluate_webview_js", args)
}

fn press(p: &Parsed) -> Built {
    if p.positionals.is_empty() {
        return Err(
            "missing button: home, lock, volume-up, volume-down, siri, app-switcher, side or action"
                .into(),
        );
    }
    let mut args = Map::new();
    args.insert("button".into(), json!(snake(&p.positionals)));
    set(&mut args, "hold_ms", opt_whole(p, "hold")?);
    plan("press_button", args)
}

fn rotate(p: &Parsed) -> Built {
    if p.positionals.is_empty() {
        return Err(
            "missing orientation: portrait, landscape-left, landscape-right, portrait-upside-down, left or right"
                .into(),
        );
    }
    let mut args = Map::new();
    args.insert("orientation".into(), json!(snake(&p.positionals)));
    plan("rotate", args)
}

/// `closed`, `half-open` or `open`, or a hinge angle in degrees.
fn fold(p: &Parsed) -> Built {
    if let Some(keyframes) = p.value("keyframes") {
        at_most(p, 0)?;
        let frames = timed_entries(keyframes, "keyframes")?;
        return timed_plan(
            tether_core::tools::Tool::FoldTimeline,
            Map::from_iter([("keyframes".into(), frames)]),
        );
    }
    let word = positional(
        p,
        0,
        "posture or hinge angle: closed, half-open, open, or degrees from 0 to 180",
    )?;
    if p.positionals.len() > 1 {
        return Err(format!("unexpected argument \"{}\"", p.positionals[1]));
    }
    let mut args = Map::new();
    if let Ok(degrees) = number(word.trim_end_matches('°'), "hinge angle") {
        if !(0.0..=180.0).contains(&degrees) {
            return Err(format!(
                "the hinge angle must be from 0 (closed) to 180 (flat), not {word}"
            ));
        }
        args.insert("setting".into(), json!("hinge_angle"));
        args.insert("value".into(), number_value(degrees));
    } else {
        let posture = snake(std::slice::from_ref(&word.to_owned()));
        if !matches!(
            posture.as_str(),
            "closed" | "half_open" | "partially_open" | "open"
        ) {
            return Err(format!(
                "unknown posture \"{word}\"; use closed, half-open, open or an angle from 0 to 180"
            ));
        }
        args.insert("setting".into(), json!("posture"));
        args.insert("value".into(), json!(posture));
    }
    plan("set_device_setting", args)
}

fn back(_: &Parsed) -> Built {
    plan("go_back", Map::new())
}

fn hide_keyboard(_: &Parsed) -> Built {
    plan("hide_keyboard", Map::new())
}

fn toggle_keyboard(_: &Parsed) -> Built {
    plan("toggle_keyboard", Map::new())
}

fn crown(p: &Parsed) -> Built {
    let amount = number(
        positional(p, 0, "amount in crown units (100 scrolls about three rows)")?,
        "amount",
    )?;
    let mut args = Map::new();
    args.insert("amount".into(), number_value(amount));
    set(&mut args, "duration_ms", opt_whole(p, "ms")?);
    plan("rotate_crown", args)
}

fn system(p: &Parsed) -> Built {
    if p.positionals.is_empty() {
        return Err(
            "missing action: control-center, notification-center, spotlight, shake, toggle-mute or touch-fingerprint"
                .into(),
        );
    }
    let mut args = Map::new();
    args.insert("action".into(), json!(snake(&p.positionals)));
    set(&mut args, "finger", opt_whole(p, "finger")?);
    plan("system_action", args)
}

fn key(p: &Parsed) -> Built {
    let given = positional(p, 0, "key (return, escape, tab, an arrow, a letter, …)")?;
    let mut modifiers: Vec<String> = p
        .values("modifiers")
        .iter()
        .flat_map(|v| v.split(','))
        .filter(|m| !m.is_empty())
        .map(keyboard::modifier_name)
        .collect();
    let (name, chord_modifiers) = keyboard::split_chord(given);
    modifiers.extend(chord_modifiers);
    let mut args = Map::new();
    args.insert("key".into(), json!(name));
    if !modifiers.is_empty() {
        args.insert("modifiers".into(), json!(modifiers));
    }
    plan("press_key", args)
}

fn key_sequence(p: &Parsed) -> Built {
    let sequence: Vec<_> = p.positionals.iter().chain(&p.rest).cloned().collect();
    keyboard::key_sequence(&sequence)?;
    plan(
        "press_key",
        Map::from_iter([("sequence".into(), json!(sequence))]),
    )
}

fn assert_ui(p: &Parsed) -> Built {
    let mut args = Map::new();
    let predicate = positional(p, 0, "predicate")?;
    if !matches!(
        predicate,
        "visible"
            | "hidden"
            | "exists"
            | "absent"
            | "enabled"
            | "disabled"
            | "selected"
            | "focused"
            | "checked"
            | "unchecked"
    ) {
        return Err("unknown assertion predicate".into());
    }
    set_text(&mut args, "label", p.positionals.get(1).map(String::as_str));
    for key in ["role", "state", "value"] {
        set_text(&mut args, key, p.value(key));
    }
    set_text(&mut args, "identifier", p.value("id"));
    if args.is_empty() {
        return Err("give a label, --id, --role, --state or --value".into());
    }
    args.insert("predicate".into(), json!(predicate));
    plan("assert_ui", args)
}

fn picker(p: &Parsed) -> Built {
    let mut args = target(p)?;
    let value = p
        .value("value")
        .filter(|v| !v.trim().is_empty())
        .ok_or("--value is required")?;
    args.insert("value".into(), json!(value));
    set_text(&mut args, "direction", p.value("direction"));
    if let Some(limit) = opt_number(p, "max-steps")? {
        args.insert("max_steps".into(), limit);
    }
    if p.has("return-ui") {
        args.insert("return_ui".into(), json!(true));
    }
    json_format(p, &mut args);
    plan("set_picker_value", args)
}

fn slider(p: &Parsed) -> Built {
    let mut args = target(p)?;
    let value = opt_number(p, "value")?.ok_or("--value is required")?;
    if !value.as_f64().is_some_and(|v| (0.0..=100.0).contains(&v)) {
        return Err("--value must be a percentage from 0 to 100".into());
    }
    args.insert("value".into(), value);
    plan("set_slider", args)
}

fn wait_for(p: &Parsed) -> Built {
    let mut args = Map::new();
    set_text(
        &mut args,
        "label",
        p.positionals.first().map(String::as_str),
    );
    set_text(&mut args, "identifier", p.value("id"));
    set_text(&mut args, "value", p.value("value"));
    set_text(&mut args, "role", p.value("role"));
    set_text(&mut args, "state", p.value("state"));
    if args.is_empty() {
        return Err("say what to wait for: a label, --id, --value or --role".into());
    }
    if let Some(seconds) = p.value("within") {
        let seconds = number(seconds, "--within")?;
        if seconds < 0.0 {
            return Err("--within must not be negative".into());
        }
        args.insert(
            "timeout_ms".into(),
            json!((seconds * 1000.0).round() as u64),
        );
    }
    set_flag(&mut args, "gone", p.has("gone"));
    set_flag(&mut args, "return_ui", p.has("return-ui"));
    set_flag(&mut args, "interactive_only", p.has("interactive-only"));
    json_format(p, &mut args);
    plan("wait_for", args)
}

fn fill(p: &Parsed) -> Built {
    if p.positionals.is_empty() {
        return Err("missing fields: label=text, #identifier=text or @eN=text".into());
    }
    let mut fields = Vec::new();
    for word in &p.positionals {
        let (name, text) = word
            .split_once('=')
            .filter(|(name, _)| !name.is_empty() && *name != "#")
            .ok_or_else(|| format!("\"{word}\" is not label=text, #identifier=text or @eN=text"))?;
        let mut field = Map::new();
        match name.strip_prefix('#') {
            Some(identifier) => field.insert("identifier".into(), json!(identifier)),
            None if tether_core::ax_refs::is_element_ref(name) => {
                field.insert("ref".into(), json!(name))
            }
            None => field.insert("label".into(), json!(name)),
        };
        field.insert("text".into(), json!(text));
        if p.has("no-clear") {
            field.insert("clear".into(), json!(false));
        }
        fields.push(Value::Object(field));
    }
    let mut args = Map::new();
    args.insert("fields".into(), Value::Array(fields));
    set_flag(&mut args, "submit", p.has("submit"));
    plan("fill", args)
}

// MARK: Apps

fn launch(p: &Parsed) -> Built {
    let mut args = Map::new();
    match (p.positionals.first(), p.value("name")) {
        (Some(bundle_id), None) => {
            args.insert("bundle_id".into(), json!(bundle_id));
        }
        (None, Some(name)) => {
            args.insert("name".into(), json!(name));
        }
        (None, None) => return Err("missing app: a bundle id, or --name <app name>".into()),
        (Some(_), Some(_)) => return Err("give a bundle id or --name, not both".into()),
    }
    let mut environment = Map::new();
    for pair in p.values("env") {
        let (name, value) = pair
            .split_once('=')
            .filter(|(name, _)| !name.is_empty())
            .ok_or_else(|| format!("--env must be NAME=VALUE, not \"{pair}\""))?;
        environment.insert(name.into(), json!(value));
    }
    if !environment.is_empty() {
        args.insert("environment".into(), Value::Object(environment));
    }
    if !p.rest.is_empty() {
        args.insert("arguments".into(), json!(p.rest));
    }
    set_flag(&mut args, "terminate_running", p.has("restart"));
    plan("launch_app", args)
}

fn terminate(p: &Parsed) -> Built {
    plan("terminate_app", bundle(p)?)
}

fn install(p: &Parsed) -> Built {
    let mut args = Map::new();
    args.insert(
        "path".into(),
        json!(absolute(positional(p, 0, "path to a .app, .ipa or .apk")?)),
    );
    plan("install_app", args)
}

fn open_url(p: &Parsed) -> Built {
    let mut args = Map::new();
    args.insert("url".into(), json!(positional(p, 0, "URL")?));
    plan("open_url", args)
}

fn app_data(p: &Parsed) -> Built {
    let mut args = bundle(p)?;
    set_text(
        &mut args,
        "destination",
        p.value("to").map(absolute).as_deref(),
    );
    plan("download_app_data", args)
}

/// The app and the optional app group every file command takes.
fn app_container(p: &Parsed) -> Result<Map<String, Value>, String> {
    let mut args = bundle(p)?;
    set_text(&mut args, "group", p.value("group"));
    Ok(args)
}

fn app_files(p: &Parsed) -> Built {
    let mut args = app_container(p)?;
    set_text(&mut args, "path", p.positionals.get(1).map(String::as_str));
    set(&mut args, "limit", opt_whole(p, "limit")?);
    set_text(&mut args, "sort", p.value("sort"));
    plan("list_app_files", args)
}

fn app_file_read(p: &Parsed) -> Built {
    let mut args = app_container(p)?;
    args.insert(
        "path".into(),
        json!(positional(p, 1, "path of the file in the app's container")?),
    );
    set(&mut args, "max_chars", opt_whole(p, "max-chars")?);
    set_text(
        &mut args,
        "destination",
        p.value("to").map(absolute).as_deref(),
    );
    plan("read_app_file", args)
}

fn app_file_write(p: &Parsed) -> Built {
    let mut args = app_container(p)?;
    args.insert(
        "path".into(),
        json!(positional(p, 1, "path of the file in the app's container")?),
    );
    match (p.value("text"), p.value("from")) {
        (Some(text), None) => {
            args.insert("content".into(), json!(text));
        }
        (None, Some(file)) => {
            args.insert("source".into(), json!(absolute(file)));
        }
        (None, None) => return Err("give --text <content> or --from <file on this Mac>".into()),
        (Some(_), Some(_)) => return Err("give --text or --from, not both".into()),
    }
    plan("write_app_file", args)
}

// MARK: Network

/// `tether network <action>`: the network capture tools, one action each.
fn network(p: &Parsed) -> Built {
    let action = positional(
        p,
        0,
        "action: start, stop, status, requests, request, clear, har or conditions",
    )?;
    let extra = |used: usize| match p.positionals.get(used) {
        Some(word) => Err(format!("unexpected argument \"{word}\"")),
        None => Ok(()),
    };
    // Each action takes some of the options; one it does not take is a mistake, not ignored.
    let only = |allowed: &[&str]| -> Result<(), String> {
        for option in NETWORK_OPTIONS {
            let given = p.value(option.long).is_some() || p.has(option.long);
            if given && !allowed.contains(&option.long) {
                return Err(format!(
                    "--{} does not apply to network {action}",
                    option.long
                ));
            }
        }
        Ok(())
    };
    let mut args = Map::new();
    match action {
        "start" | "stop" | "status" | "clear" => {
            extra(1)?;
            only(&[])?;
            let tool = match action {
                "start" => "network_start",
                "stop" => "network_stop",
                "status" => "network_status",
                _ => "network_clear",
            };
            plan(tool, args)
        }
        "requests" => {
            extra(1)?;
            only(&["url", "method", "status", "after", "limit"])?;
            set_text(&mut args, "url_contains", p.value("url"));
            set_text(&mut args, "method", p.value("method"));
            set_text(&mut args, "status", p.value("status"));
            set(&mut args, "after_id", opt_whole(p, "after")?);
            set(&mut args, "limit", opt_whole(p, "limit")?);
            plan("network_requests", args)
        }
        "request" => {
            extra(2)?;
            only(&["body", "max-bytes", "curl"])?;
            let id = positional(p, 1, "request id (see `tether network requests`)")?;
            args.insert("id".into(), json!(id));
            set_text(&mut args, "body", p.value("body"));
            set(&mut args, "max_body_bytes", opt_whole(p, "max-bytes")?);
            set_flag(&mut args, "curl", p.has("curl"));
            plan("network_request", args)
        }
        "har" => {
            extra(1)?;
            only(&["path"])?;
            set_text(&mut args, "path", p.value("path").map(absolute).as_deref());
            plan("network_export_har", args)
        }
        "conditions" => {
            extra(2)?;
            only(&["latency", "down", "up", "failure", "offline", "hosts"])?;
            set_text(
                &mut args,
                "preset",
                p.positionals.get(1).map(String::as_str),
            );
            set(&mut args, "latency_ms", opt_whole(p, "latency")?);
            set(&mut args, "download_kbps", opt_whole(p, "down")?);
            set(&mut args, "upload_kbps", opt_whole(p, "up")?);
            set(&mut args, "failure_percent", opt_whole(p, "failure")?);
            set_flag(&mut args, "offline", p.has("offline"));
            set_text(&mut args, "hosts", p.value("hosts"));
            if args.is_empty() {
                return Err("say which conditions: a preset (wifi, lte, 3g, edge, very-bad, offline, or off to lift them) or --latency, --down, --up, --failure, --offline".into());
            }
            plan("network_set_conditions", args)
        }
        other => Err(format!(
            "unknown action \"{other}\"; use start, stop, status, requests, request, clear, har or conditions"
        )),
    }
}

// MARK: Build

fn schemes(p: &Parsed) -> Built {
    let mut args = Map::new();
    args.insert(
        "project".into(),
        json!(absolute(positional(
            p,
            0,
            "project (.xcodeproj, .xcworkspace or a folder)"
        )?)),
    );
    plan("list_schemes", args)
}

fn build_run(p: &Parsed) -> Built {
    let mut args = Map::new();
    args.insert(
        "project".into(),
        json!(absolute(positional(
            p,
            0,
            "project (.xcodeproj, .xcworkspace or a folder)"
        )?)),
    );
    set_text(&mut args, "scheme", p.value("scheme"));
    set_text(&mut args, "configuration", p.value("configuration"));
    plan("build_and_run", args)
}

// MARK: Reading arguments for commands with actions

/// With `--json`, ask the tool for its answer as JSON too.
fn json_format(p: &Parsed, args: &mut Map<String, Value>) {
    if p.has("json") {
        args.insert("format".into(), json!("json"));
    }
}

/// The device a command names as `word`, or by `--device` or `TETHER_DEVICE`.
fn named_device(p: &Parsed, word: Option<&String>) -> Result<Map<String, Value>, String> {
    let name = word
        .map(String::as_str)
        .or_else(|| p.value("device"))
        .map(str::to_owned)
        .or_else(crate::simulator_run::device_from_environment)
        .ok_or("missing device (a name or id from `tether devices`)")?;
    Ok(Map::from_iter([("device".into(), json!(name))]))
}

// MARK: Device settings and simulated hardware

fn radio(p: &Parsed) -> Built {
    let name = positional(p, 0, "radio")?.replace('-', "_");
    if !matches!(
        name.as_str(),
        "wifi" | "bluetooth" | "airplane" | "mobile_data"
    ) {
        return Err("use wifi, bluetooth, airplane or mobile-data".into());
    }
    let enabled = match positional(p, 1, "on or off")? {
        "on" => true,
        "off" => false,
        _ => return Err("use on or off".into()),
    };
    plan(
        "set_radio",
        Map::from_iter([
            ("radio".into(), json!(name)),
            ("enabled".into(), json!(enabled)),
        ]),
    )
}

fn contacts(p: &Parsed) -> Built {
    match positional(p, 0, "contacts action")? {
        "list" if p.positionals.len() == 1 => plan("list_contacts", Map::new()),
        "clear" if p.positionals.len() == 1 => plan("clear_contacts", Map::new()),
        "import" => plan(
            "import_contacts",
            Map::from_iter([("path".into(), json!(absolute(positional(p, 1, "file")?)))]),
        ),
        _ => Err("use contacts list, import <file> or clear".into()),
    }
}

fn notifications(p: &Parsed) -> Built {
    let tool = match positional(p, 0, "action")? {
        "list" => "list_notifications",
        "clear" => "clear_notifications",
        _ => return Err("use list or clear".into()),
    };
    plan(
        tool,
        Map::from_iter([("bundle_id".into(), json!(positional(p, 1, "bundle id")?))]),
    )
}

fn media_feed(p: &Parsed) -> Built {
    let mut args = Map::new();
    for key in ["back", "front", "audio"] {
        if let Some(value) = p.value(key) {
            if value.is_empty() {
                return Err(format!("--{key} needs a file"));
            }
            args.insert(key.into(), json!(absolute(value)));
        }
    }
    let stop = p.has("stop");
    if [
        stop,
        p.value("front").is_some() || p.value("back").is_some(),
        p.value("audio").is_some(),
    ]
    .into_iter()
    .filter(|v| *v)
    .count()
        != 1
        || (stop && p.value("bundle-id").is_some())
    {
        return Err("give --back and/or --front, --audio or --stop alone".into());
    }
    set_text(&mut args, "bundle_id", p.value("bundle-id"));
    set_flag(&mut args, "stop", stop);
    plan("simulate_media", args)
}

fn emulator(p: &Parsed) -> Built {
    let action = positional(p, 0, "action: edit, duplicate or wipe")?;
    match action {
        "edit" => {
            at_most(p, 2)?;
            let mut args = named_device(p, p.positionals.get(1))?;
            set_text(&mut args, "name", p.value("name"));
            set(&mut args, "memory_mb", opt_whole(p, "memory")?);
            set(&mut args, "cores", opt_whole(p, "cores")?);
            set_text(&mut args, "boot", p.value("boot"));
            json_format(p, &mut args);
            plan("edit_emulator", args)
        }
        "duplicate" => {
            only(p, EMULATOR_OPTIONS, "emulator duplicate", &[])?;
            at_most(p, 3)?;
            // `duplicate <device> <name>`, or the name alone with --device.
            let (device, name) = if p.positionals.len() > 2 {
                (p.positionals.get(1), positional(p, 2, "name for the copy")?)
            } else {
                (None, positional(p, 1, "name for the copy")?)
            };
            let mut args = named_device(p, device)?;
            args.insert("name".into(), json!(name));
            plan("duplicate_emulator", args)
        }
        "wipe" => {
            only(p, EMULATOR_OPTIONS, "emulator wipe", &[])?;
            at_most(p, 2)?;
            plan("wipe_emulator_data", named_device(p, p.positionals.get(1))?)
        }
        other => Err(format!(
            "unknown action \"{other}\"; use edit, duplicate or wipe"
        )),
    }
}

/// `snapshots [list]`, `snapshots save|load|delete <name>`: a running emulator's snapshots. The
/// name is the words after the action, so it needs no quotes.
fn snapshots(p: &Parsed) -> Built {
    let action = p.positionals.first().map_or("list", String::as_str);
    let name = || -> Result<Map<String, Value>, String> {
        let name = p.positionals[1..].join(" ");
        if name.trim().is_empty() {
            return Err("missing snapshot name".into());
        }
        Ok(Map::from_iter([("name".into(), json!(name))]))
    };
    match action {
        "list" => {
            at_most(p, 1)?;
            let mut args = Map::new();
            json_format(p, &mut args);
            plan("list_emulator_snapshots", args)
        }
        "save" => plan("save_emulator_snapshot", name()?),
        "load" => plan("load_emulator_snapshot", name()?),
        "delete" => plan("delete_emulator_snapshot", name()?),
        other => Err(format!(
            "unknown action \"{other}\"; use list, save, load or delete"
        )),
    }
}

// MARK: App preferences

// MARK: Inspecting

fn audit(p: &Parsed) -> Built {
    let mut args = Map::new();
    set_text(
        &mut args,
        "label",
        p.positionals.first().map(String::as_str),
    );
    set_text(&mut args, "identifier", p.value("id"));
    if let Some(area) = p.value("area") {
        let parts: Vec<&str> = area.split(',').collect();
        let [x, y, width, height] = parts.as_slice() else {
            return Err("--area must be x,y,width,height in points".into());
        };
        args.insert(
            "area".into(),
            json!({
                "x": number_value(number(x, "--area")?),
                "y": number_value(number(y, "--area")?),
                "width": number_value(number(width, "--area")?),
                "height": number_value(number(height, "--area")?),
            }),
        );
    }
    if p.has("no-contrast") {
        args.insert("contrast".into(), json!(false));
    }
    set_flag(&mut args, "largest_text", p.has("largest-text"));
    json_format(p, &mut args);
    plan("accessibility_audit", args)
}

fn views(p: &Parsed) -> Built {
    let action = p.positionals.first().map_or("status", String::as_str);
    let mut args = Map::new();
    set_text(&mut args, "bundle_id", p.value("bundle-id"));
    let check = |allowed: &[&str]| only(p, VIEWS_OPTIONS, &format!("views {action}"), allowed);
    match action {
        "status" => {
            check(&[])?;
            at_most(p, 1)?;
            json_format(p, &mut args);
            plan("lookin_status", args)
        }
        "tree" => {
            check(&["bundle-id", "root", "depth", "hidden", "no-text", "limit"])?;
            at_most(p, 1)?;
            set_text(&mut args, "root", p.value("root"));
            set(&mut args, "max_depth", opt_whole(p, "depth")?);
            set_flag(&mut args, "include_hidden", p.has("hidden"));
            if p.has("no-text") {
                args.insert("include_text".into(), json!(false));
            }
            set(&mut args, "limit", opt_whole(p, "limit")?);
            json_format(p, &mut args);
            plan("lookin_hierarchy", args)
        }
        "attributes" => {
            check(&["bundle-id"])?;
            at_most(p, 2)?;
            let id = positional(p, 1, "view id (see `tether views tree`)")?;
            args.insert("id".into(), json!(id));
            json_format(p, &mut args);
            plan("lookin_view_attributes", args)
        }
        "image" => {
            check(&["bundle-id", "no-subviews", "output"])?;
            match &p.positionals[1..] {
                [] => {}
                [id] => {
                    args.insert("id".into(), json!(id));
                }
                ids => {
                    args.insert("ids".into(), json!(ids));
                }
            }
            if p.has("no-subviews") {
                args.insert("include_subviews".into(), json!(false));
            }
            json_format(p, &mut args);
            let mut built = plan("lookin_view_image", args)?;
            built.save_to = p.value("output").map(str::to_owned);
            Ok(built)
        }
        "find" => {
            check(&[
                "bundle-id",
                "class",
                "text",
                "accessibility",
                "view-controller",
                "hidden",
                "visible",
                "zero-size",
                "limit",
            ])?;
            at_most(p, 1)?;
            set_text(&mut args, "class", p.value("class"));
            set_text(&mut args, "text", p.value("text"));
            set_text(&mut args, "accessibility", p.value("accessibility"));
            set_text(&mut args, "view_controller", p.value("view-controller"));
            if p.has("hidden") && p.has("visible") {
                return Err("use --hidden or --visible, not both".into());
            }
            if p.has("hidden") || p.has("visible") {
                args.insert("hidden".into(), json!(p.has("hidden")));
            }
            set_flag(&mut args, "zero_size", p.has("zero-size"));
            set(&mut args, "limit", opt_whole(p, "limit")?);
            plan("lookin_find_views", args)
        }
        "modify" => {
            check(&["bundle-id"])?;
            let id = positional(p, 1, "view id (see `tether views tree`)")?;
            let attribute = positional(p, 2, "attribute (see `tether views attributes`)")?;
            let raw = positional(p, 3, "value")?;
            at_most(p, 4)?;
            // The tool reads words itself; only a rectangle or a point needs to be JSON.
            let value = if raw.starts_with(['{', '[']) {
                serde_json::from_str(raw)
                    .map_err(|e| format!("the value is not valid JSON: {e}"))?
            } else {
                json!(raw)
            };
            args.insert("id".into(), json!(id));
            args.insert("attribute".into(), json!(attribute));
            args.insert("value".into(), value);
            json_format(p, &mut args);
            plan("lookin_modify_view", args)
        }
        other => Err(format!(
            "unknown action \"{other}\"; use status, tree, attributes, image, find or modify"
        )),
    }
}

fn builds(p: &Parsed) -> Built {
    let mut args = Map::new();
    for key in ["scheme", "project", "since", "kind", "result", "action"] {
        set_text(&mut args, key, p.value(key));
    }
    set(&mut args, "limit", opt_whole(p, "limit")?);
    plan("build_history", args)
}

/// `tether unlock`'s options, with the arguments of `unlock_device` each stands for.
const UNLOCK_ACTIONS: [(&str, &str, Option<&str>); 5] = [
    ("enter", "enter", None),
    ("remember", "enter", Some("touch_id")),
    (
        "remember-without-touch-id",
        "enter",
        Some("without_touch_id"),
    ),
    ("status", "status", None),
    ("forget", "forget", None),
];

fn unlock(p: &Parsed) -> Built {
    let device = p
        .value("device")
        .filter(|s| !s.trim().is_empty())
        .map(str::to_owned)
        .or_else(crate::simulator_run::device_from_environment)
        .ok_or("missing device (use --device with a name or id from `tether devices`)")?;
    let mut args = Map::new();
    args.insert("device".into(), json!(device));
    let mut given = UNLOCK_ACTIONS.iter().filter(|(option, ..)| p.has(option));
    if let Some((option, action, remember)) = given.next() {
        if let Some((other, ..)) = given.next() {
            return Err(format!("--{option} and --{other} cannot be used together"));
        }
        args.insert("action".into(), json!(action));
        set_text(&mut args, "remember", *remember);
    }
    plan("unlock_device", args)
}

fn ask(p: &Parsed) -> Built {
    positional(p, 0, "message for the person")?;
    let mut args = Map::new();
    args.insert("message".into(), json!(p.positionals.join(" ")));
    if let Some(reason) = p.value("reason") {
        args.insert(
            "reason".into(),
            json!(snake(std::slice::from_ref(&reason.to_owned()))),
        );
    }
    plan("request_user", args)
}

fn review(p: &Parsed) -> Built {
    let action = p.positionals.first().map(String::as_str).unwrap_or("list");
    let mut args = Map::new();
    match action {
        "list" => {
            if p.positionals.len() > 1 {
                return Err("review list takes no arguments".into());
            }
            set_flag(&mut args, "open_only", p.has("open"));
            set(&mut args, "limit", opt_whole(p, "limit")?);
            if p.has("json") {
                args.insert("format".into(), json!("json"));
            }
            plan("list_reviews", args)
        }
        "show" => {
            let id = p.positionals.get(1).map(String::as_str).unwrap_or("latest");
            args.insert("id".into(), json!(id));
            if p.has("no-images") {
                args.insert("include_images".into(), json!(false));
            }
            if p.has("json") {
                args.insert("format".into(), json!("json"));
            }
            plan("get_review", args)
        }
        "request" => {
            if p.positionals.len() < 2 {
                return Err("missing message for the reviewer".into());
            }
            args.insert("message".into(), json!(p.positionals[1..].join(" ")));
            if p.has("json") {
                args.insert("format".into(), json!("json"));
            }
            plan("request_review", args)
        }
        "resolve" => {
            let review_id = p
                .positionals
                .get(1)
                .ok_or_else(|| "missing review id (e.g. r1)".to_owned())?;
            let note_raw = p
                .positionals
                .get(2)
                .ok_or_else(|| "missing note number (e.g. 1)".to_owned())?;
            let note = note_raw
                .parse::<u64>()
                .ok()
                .filter(|&n| n >= 1)
                .ok_or_else(|| format!("note must be a positive integer, not \"{note_raw}\""))?;
            if p.positionals.len() < 4 {
                return Err("missing resolution summary".into());
            }
            args.insert("review_id".into(), json!(review_id));
            args.insert("note".into(), json!(note));
            args.insert("summary".into(), json!(p.positionals[3..].join(" ")));
            set_flag(&mut args, "needs_user", p.has("needs-user"));
            if p.has("no-after") {
                args.insert("capture_after".into(), json!(false));
            }
            plan("resolve_note", args)
        }
        "save" => {
            set_text(&mut args, "request_id", p.value("request"));
            set_text(&mut args, "title", p.value("title"));
            set_text(&mut args, "prompt", p.value("prompt"));
            if p.has("approved") {
                args.insert("outcome".into(), json!("approved"));
            } else if p.has("declined") {
                args.insert("outcome".into(), json!("declined"));
            }
            if let Some(text) = p.value("note") {
                let kind = p.value("kind").unwrap_or("change");
                args.insert(
                    "notes".into(),
                    json!([{"number": 1, "kind": kind, "text": text}]),
                );
            }
            if p.has("json") {
                args.insert("format".into(), json!("json"));
            }
            plan("save_review", args)
        }
        other => Err(format!(
            "review takes request, list, show, resolve or save, not \"{other}\""
        )),
    }
}

/// The steps of a batch from a file or stdin: the list itself, or an object holding `steps`.
fn batch(p: &Parsed) -> Built {
    let source = positional(p, 0, "file of steps (JSON), or - for stdin")?;
    let mut args = match serde_json::from_str::<Value>(&read_source(source)?) {
        Ok(Value::Array(steps)) => Map::from_iter([("steps".into(), Value::Array(steps))]),
        Ok(Value::Object(args)) if args.contains_key("steps") => args,
        Ok(_) => {
            return Err("the file must hold a list of steps, or an object with \"steps\"".into());
        }
        Err(e) => return Err(format!("{source} is not valid JSON: {e}")),
    };
    if p.has("json") {
        json_screens(&mut args);
    }
    plan("batch", args)
}

/// With `--json`, ask for the screens a batch returns as JSON too. They are answers of its steps,
/// so each such step has to say so; a step that names a format keeps it.
fn json_screens(args: &mut Map<String, Value>) {
    let returns_screen = args.get("return_ui") == Some(&Value::Bool(true));
    let Some(steps) = args.get_mut("steps").and_then(Value::as_array_mut) else {
        return;
    };
    let count = steps.len();
    for (index, step) in steps.iter_mut().enumerate() {
        let Some(step) = step.as_object_mut() else {
            continue;
        };
        let given = |key: &str| {
            step.get(key).or_else(|| {
                step.get("arguments")
                    .and_then(|arguments| arguments.get(key))
            })
        };
        let screen = (returns_screen && index + 1 == count)
            || given("return_ui") == Some(&Value::Bool(true));
        if screen
            && given("format").is_none()
            && let Some(arguments) = step
                .entry("arguments")
                .or_insert_with(|| json!({}))
                .as_object_mut()
        {
            arguments.insert("format".into(), json!("json"));
        }
    }
}

/// Text commands for `run_steps`: from a file, from stdin with `-`, or given with `--text`. With
/// `--device` more than once, for `run_on_devices`.
fn run_steps(p: &Parsed) -> Built {
    let text = match (p.value("text"), p.positionals.first()) {
        (Some(_), Some(_)) => return Err("give a file of commands or --text, not both".into()),
        (Some(text), None) => text.to_owned(),
        (None, Some(source)) => read_source(source)?,
        (None, None) => {
            return Err("missing commands: a file of them, - for stdin, or --text".into());
        }
    };
    let mut args = Map::from_iter([("commands".into(), Value::String(text))]);
    let devices = p.values("device");
    if devices.len() < 2 {
        return plan("run_steps", args);
    }
    let devices = devices.iter().map(|device| json!({"device": device}));
    args.insert("devices".into(), devices.collect());
    plan("run_on_devices", args)
}

/// A goal in words for `run_goal`; `--agent` is read when the connection is made (see
/// `session::agent`), so here it is only checked.
fn run_goal(p: &Parsed) -> Built {
    positional(p, 0, "goal, in words")?;
    if let Some(agent) = p.value("agent")
        && tether_core::goal::ModelSource::named(agent).is_none()
    {
        return Err(format!(
            "--agent must be claude-code, codex or antigravity, not \"{agent}\""
        ));
    }
    let mut args = Map::new();
    args.insert("goal".into(), json!(p.positionals.join(" ")));
    set_text(&mut args, "app", p.value("app"));
    if let Some(steps) = p.value("max-steps") {
        let steps = whole(steps, "--max-steps")?;
        if !(1..=tether_core::goal::MOST_STEPS as u64).contains(&steps) {
            return Err(format!(
                "--max-steps must be between 1 and {}",
                tether_core::goal::MOST_STEPS
            ));
        }
        args.insert("max_steps".into(), json!(steps));
    }
    let save = p.value("save").map(absolute);
    set_text(&mut args, "save", save.as_deref());
    plan("run_goal", args)
}

fn save_screenshot(p: &Parsed) -> Built {
    let mut args = Map::new();
    let path = p.positionals.first().map(|path| absolute(path));
    set_text(&mut args, "path", path.as_deref());
    plan("save_screenshot", args)
}

// MARK: The table

const ELEMENT_ROLE: Opt = Opt::value(
    "role",
    "role",
    "Match the accessibility role, such as Button.",
);
const ELEMENT_STATE: Opt = Opt::value(
    "state",
    "state",
    "Require enabled, disabled, selected, focused, checked or unchecked.",
);
const ID: Opt = Opt::value(
    "id",
    "identifier",
    "Touch the element with this accessibility identifier.",
);
const X: Opt = Opt::value(
    "x",
    "x",
    "X in display points, from the left edge. With --y.",
);
const Y: Opt = Opt::value(
    "y",
    "y",
    "Y in display points, from the top edge. With --x.",
);
const DURATION_MS: Opt = Opt::value("duration", "ms", "How long it takes, in milliseconds.");
const FROM: Opt = Opt::value("from", "x,y", "Where the finger starts, in display points.");
const TO: Opt = Opt::value("to", "x,y", "Where the finger ends, in display points.");
const PATH: Opt = Opt::value(
    "path",
    "\"x,y x,y …\"",
    "Points to pass through as one unbroken stroke (2 to 500), instead of --from and --to.",
);
/// Every option `tether network` takes; each action takes some of them.
const NETWORK_OPTIONS: &[Opt] = &[
    Opt::value(
        "url",
        "text",
        "requests: only URLs containing this text, ignoring case.",
    ),
    Opt::value(
        "method",
        "method",
        "requests: only this HTTP method, such as POST.",
    ),
    Opt::value(
        "status",
        "status",
        "requests: only this status: 404, a class such as 4xx, or error.",
    ),
    Opt::value(
        "after",
        "id",
        "requests: only requests after this id, to see what is new since the last look.",
    ),
    Opt::value(
        "limit",
        "n",
        "requests: at most this many of the newest, 1 to 200. Default 50.",
    ),
    Opt::value(
        "body",
        "none|request|response|both",
        "request: which bodies to show. Default both.",
    ),
    Opt::value(
        "max-bytes",
        "n",
        "request: at most this many bytes of each body, 1 to 262144. Default 16384.",
    ),
    Opt::flag(
        "curl",
        "request: also print a cURL command that repeats it.",
    ),
    Opt::value(
        "path",
        "file",
        "har: where to write the .har file, or a folder. Default: ~/Downloads.",
    ),
    Opt::value(
        "latency",
        "ms",
        "conditions: milliseconds added to each request, 0 to 60000.",
    ),
    Opt::value(
        "down",
        "kbps",
        "conditions: download limit in kbit/s; 0 for none.",
    ),
    Opt::value(
        "up",
        "kbps",
        "conditions: upload limit in kbit/s; 0 for none.",
    ),
    Opt::value(
        "failure",
        "percent",
        "conditions: percent of new connections that fail, 0 to 100.",
    ),
    Opt::flag("offline", "conditions: every new connection fails."),
    Opt::value(
        "hosts",
        "a.com,b.com",
        "conditions: only these hosts (example.com covers its subdomains too).",
    ),
];

const SUBMIT: Opt = Opt::flag("submit", "Press Return afterwards.");

const EMULATOR_OPTIONS: &[Opt] = &[
    Opt::value("name", "name", "edit: the emulator's new name."),
    Opt::value("memory", "MB", "edit: memory in megabytes, 512 to 65536."),
    Opt::value("cores", "count", "edit: processor cores, 1 to 64."),
    Opt::value(
        "boot",
        "quick|cold",
        "edit: resume the saved state at start, or boot from cold every time.",
    ),
];

/// Every option `tether views` takes; each action takes some of them.
const VIEWS_OPTIONS: &[Opt] = &[
    Opt::value(
        "bundle-id",
        "bundle-id",
        "The app to look at. Optional when one app embeds the inspection server.",
    ),
    Opt::value("root", "id", "tree: start at this view."),
    Opt::value("depth", "levels", "tree: how many levels to show."),
    Opt::flag(
        "hidden",
        "tree: include hidden views. find: only hidden ones.",
    ),
    Opt::flag("visible", "find: only views that are not hidden."),
    Opt::flag("no-text", "tree: leave out the text views show."),
    Opt::value("limit", "count", "tree, find: how many views at most."),
    Opt::flag("no-subviews", "image: the view without what it holds."),
    OUTPUT,
    Opt::value("class", "name", "find: class name containing this."),
    Opt::value("text", "text", "find: shown text containing this."),
    Opt::value(
        "accessibility",
        "text",
        "find: accessibility label or identifier containing this.",
    ),
    Opt::value(
        "view-controller",
        "name",
        "find: views of view controllers whose class contains this.",
    ),
    Opt::flag("zero-size", "find: only views with no width or height."),
];
const OUTPUT: Opt = Opt::value(
    "output",
    "file",
    "Save image content here (a file, or a folder).",
)
.short('o');

pub static COMMANDS: &[Cmd] = &[
    // Control
    Cmd {
        name: "connect",
        group: Group::Control,
        summary: "Check and save a remote MCP URL, or show the saved URL.",
        usage: "[<url>] [--auth-token <token>] [--json]",
        options: &[],
        max_positionals: 1,
        notes: "With a URL, checks the remote server using --auth-token or TETHER_AUTH_TOKEN, then saves only the URL. Without a URL, shows the saved profile. --json prints an object with the URL (null when none is saved).",
        example: "tether connect https://example.com",
        build: connect,
    },
    Cmd {
        name: "disconnect",
        group: Group::Control,
        summary: "Clear the saved remote MCP URL.",
        usage: "[--json]",
        options: &[],
        max_positionals: 0,
        notes: "Clears the saved profile. Commands still honor --url and TETHER_URL.",
        example: "tether disconnect",
        build: disconnect,
    },
    Cmd {
        name: "tunnel",
        group: Group::Control,
        summary: "Serve the local MCP socket through an authenticated HTTP tunnel.",
        usage: "[--port <port>] [--auth-token <token>] [--public-origin <url>] [--json]",
        options: &[
            Opt::value(
                "port",
                "port",
                "Loopback HTTP port. Omit it or use 0 to pick a free port.",
            ),
            Opt::value(
                "public-origin",
                "url",
                "Use an existing reverse proxy at this origin.",
            ),
        ],
        max_positionals: 0,
        notes: "Requires Tether's local MCP server to be running. Starts cloudflared unless --public-origin is supplied. With a reverse proxy, forward /mcp and /health to the printed loopback URL and preserve Authorization and MCP headers. Generates a token unless --auth-token or TETHER_AUTH_TOKEN supplies one. --json prints local_url, public_url and token. Control-C stops the tunnel.",
        example: "tether tunnel",
        build: tunnel,
    },
    Cmd {
        name: "status",
        group: Group::Control,
        summary: "Is Tether running, is its MCP server on, how many devices.",
        usage: "",
        options: &[],
        max_positionals: 0,
        notes: "Never starts Tether. Exits 0 when the server answers, 3 when it does not.",
        example: "tether status --json",
        build: status,
    },
    Cmd {
        name: "app",
        group: Group::Control,
        summary: "Open Tether in the background, or quit it.",
        usage: "open [--hidden | --headless] | quit",
        options: &[
            Opt::flag(
                "hidden",
                "Open without a window, as Tether starts for agents when its MCP server is on.",
            ),
            Opt::flag(
                "headless",
                "Open headless in the background: no window, Dock icon or menu bar item, the MCP server on, events in ~/Library/Logs/Tether/Headless.log.",
            ),
        ],
        max_positionals: 1,
        notes: "open waits until Tether is running. quit asks Tether to quit as Tether ▸ Quit Tether does, and waits until it has. Neither uses the MCP server. open --headless refuses (exit 6) while another Tether serves the socket; approvals and requests then come as Mac notifications.",
        example: "tether app open --hidden",
        build: app,
    },
    Cmd {
        name: "mcp",
        group: Group::Control,
        summary: "Show or switch Tether's MCP server, and connect agents to it.",
        usage: "[status] | on | off | setup claude|codex [--print] [--headless] | config | fleet <origin> [--token-file <path>] [--build-project <name@id>] [--allow-devices [--physical] [--allow-flow-files] [--allow-save-flows] [--allow-installs] [--allow-private-downloads] [--allow-clear-state] [--allow-recordings] [--allow-files <folder>] [--allow-ports [--allow-hosts <host[:port],…>] [--allow-egress]] [--allow-adb] [--allow-device-changes] [--allow-logs] [--allow-guest-commands] [--allow-save-baseline] [--watch-private | --share-live [--live-grid] [--share-verified-flows]]] [--allow-screenshots] | replay --device <id> [--watch-hub <origin>]",
        options: &[
            tether_fleet_client::fleet_mcp::BUILD_PROJECT,
            tether_fleet_client::fleet_mcp::ALLOW_DEVICES,
            tether_fleet_client::fleet_mcp::PHYSICAL,
            tether_fleet_client::fleet_mcp::ALLOW_INSTALLS,
            tether_fleet_client::fleet_mcp::ALLOW_PRIVATE_DOWNLOADS,
            tether_fleet_client::fleet_mcp::ALLOW_CLEAR_STATE,
            tether_fleet_client::fleet_mcp::WATCH_PRIVATE,
            tether_fleet_client::fleet_mcp::SHARE_LIVE,
            tether_fleet_client::fleet_mcp::LIVE_GRID,
            tether_fleet_client::fleet_mcp::SHARE_VERIFIED_FLOWS,
            tether_fleet_client::fleet_mcp::ALLOW_FLOW_FILES,
            tether_fleet_client::fleet_mcp::ALLOW_SAVE_FLOWS,
            tether_fleet_client::fleet_mcp::ALLOW_RECORDINGS,
            tether_fleet_client::fleet_mcp::ALLOW_FILES,
            tether_fleet_client::fleet_mcp::ALLOW_PORTS,
            tether_fleet_client::fleet_mcp::ALLOW_HOSTS,
            tether_fleet_client::fleet_mcp::ALLOW_EGRESS,
            tether_fleet_client::fleet_mcp::ALLOW_DEVICE_CHANGES,
            tether_fleet_client::fleet_mcp::ALLOW_LOGS,
            tether_fleet_client::fleet_mcp::ALLOW_GUEST_COMMANDS,
            tether_fleet_client::fleet_mcp::ALLOW_SAVE_BASELINE,
            tether_fleet_client::fleet_mcp::ALLOW_ADB,
            tether_fleet_client::fleet_mcp::ALLOW_SCREENSHOTS,
            tether_fleet_client::token::OPTION,
            Opt::value("watch-hub", "origin", "With replay: permit one-use live links for the unredacted test screen on a trusted hub. Requires TETHER_HUB_API_TOKEN."),
            Opt::flag(
                "print",
                "With setup: print the commands instead of running them.",
            ),
            Opt::flag(
                "headless",
                "With setup: the agent starts Tether headless when it is not running.",
            ),
        ],
        max_positionals: 2,
        notes: "status says whether the server is on and where it listens, without starting Tether; it exits 0 when the server is on and 3 when it is not. on and off switch it as Settings ▸ MCP does, also while it is off; when Tether is not running, the choice applies when it opens. setup runs what Settings ▸ Agents runs for Claude Code or Codex, and config prints the JSON entry other MCP clients take. fleet starts a separate stdio server for builds and runs (read-only unless --allow-devices), using TETHER_HUB_API_TOKEN and a trusted HTTPS origin (HTTP only on loopback).",
        example: "tether mcp\n  tether mcp on\n  tether mcp setup claude --print\n  tether mcp config\n  tether mcp fleet https://hub.example.com\n  tether mcp replay --device <id>  # allow flow actions on one local simulator or emulator",
        build: mcp,
    },
    Cmd {
        name: "permissions",
        group: Group::Control,
        summary: "Manage simulator app permissions.",
        usage: "grant|revoke|reset <service> [<bundle-id>] | list [<bundle-id>]",
        options: steps::PERMISSION_OPTIONS,
        max_positionals: 3,
        notes: "Set or list recorded permissions. Reset can omit the app.",
        example: "tether permissions list",
        build: |p| shared(steps::permissions(p)),
    },
    Cmd {
        name: "camera",
        group: Group::Control,
        summary: "Manage the simulator camera feed.",
        usage: "image|video <path> | mac-camera [<name>] | placeholder | off | mirror auto|on|off | list | status",
        options: &[
            Opt::value("mirror", "mode", "Preview mirroring: auto, on or off."),
            Opt::value("bundle-id", "id", "Launch this app with the camera feed."),
        ],
        max_positionals: 2,
        notes: "Selecting a Mac camera asks for approval.",
        example: "tether camera placeholder",
        build: camera,
    },
    Cmd {
        name: "ca-debug",
        group: Group::Control,
        summary: "Toggle a simulator Core Animation debug option.",
        usage: "<option> on|off",
        options: &[],
        max_positionals: 2,
        notes: "Options are color-blended, color-copies, color-misaligned, color-offscreen and slow-animations. Underscores also work.",
        example: "tether ca-debug color-blended on",
        build: ca_debug,
    },
    Cmd {
        name: "memory-warning",
        group: Group::Control,
        summary: "Send a memory warning to simulator apps.",
        usage: "",
        options: &[],
        max_positionals: 0,
        notes: "",
        example: "tether memory-warning",
        build: |p| shared(steps::memory_warning(p)),
    },
    Cmd {
        name: "add-media",
        group: Group::Control,
        summary: "Import images and videos into the device's photo library.",
        usage: "<path>...",
        options: &[],
        max_positionals: 10000,
        notes: "",
        example: "tether add-media photo.png",
        build: add_media,
    },
    Cmd {
        name: "paste",
        group: Group::Control,
        summary: "Write Unicode text to the device's pasteboard with approval.",
        usage: "[<text>] [--stdin | --file <path>] [--no-insert]",
        options: &[
            Opt::flag("stdin", "Read UTF-8 text from stdin."),
            Opt::value("file", "path", "Read UTF-8 text from a file."),
            Opt::flag("no-insert", "Copy without pressing Cmd+V."),
        ],
        max_positionals: 1,
        notes: "Xcode pasteboard sync may copy the text to the Mac clipboard.",
        example: "tether paste --file message.txt",
        build: paste,
    },
    Cmd {
        name: "copy",
        group: Group::Control,
        summary: "Copy the selection on the device and print the text.",
        usage: "[--cut]",
        options: &[Opt::flag("cut", "Cut the selection rather than copying it.")],
        max_positionals: 0,
        notes: "Prints only what this copy put on the device's clipboard. Select the text first.",
        example: "tether copy",
        build: copy,
    },
    Cmd {
        name: "clipboard",
        group: Group::Control,
        summary: "Read the device's pasteboard, or put text on it without pasting.",
        usage: "[get] | set [<text>] [--stdin | --file <path>] | send",
        options: &[
            Opt::flag("stdin", "With set, read UTF-8 text from stdin."),
            Opt::value("file", "path", "With set, read UTF-8 text from a file."),
        ],
        max_positionals: 2,
        notes: "get prints the text as it is (pipe it to pbcopy for this Mac's clipboard) and asks for approval once. set and send ask every time; send takes this Mac's clipboard text.",
        example: "tether clipboard get | pbcopy",
        build: clipboard,
    },
    Cmd {
        name: "headless",
        group: Group::Control,
        summary: "Run Tether in this terminal, with no window, Dock icon or menu bar item.",
        usage: "[--allow all|<tool,tool…>] [--no-notifications] [--remote-browser [--network] [--tailscale] [--allow-host <name>]…] [--json] [--verbose] [--socket <path>] [--device-set <path>]",
        options: &[
            Opt::value(
                "device-set",
                "path",
                "Use this CoreSimulator device set for the run.",
            ),
            Opt::value(
                "allow",
                "all|tools",
                "Let these tools run without asking, for this run only (all: every tool that asks, except evaluate_webview_js, write_app_file with source, unlock_device, start_browser_pairing, manage_browser_clients and run_in_guest, the shell commands of a fleet hold: name those to allow them). Tools that erase data still ask.",
            ),
            Opt::flag(
                "no-notifications",
                "Answer only here: post no Mac notifications for approvals and requests.",
            ),
            Opt::flag(
                "remote-browser",
                "Turn on remote control in a web browser for this run (Settings do not change), and print the page's address when it starts.",
            ),
            Opt::flag(
                "network",
                "With --remote-browser: also serve the page over HTTPS on this Mac's local network.",
            ),
            Opt::flag(
                "tailscale",
                "With --remote-browser: also let machines on this Mac's Tailscale tailnet open the page over HTTPS and connect the iPhone app.",
            ),
            Opt::value(
                "allow-host",
                "name",
                "With --remote-browser: let a proxy on this Mac reach the page under this name (repeat or separate with commas).",
            ),
        ],
        max_positionals: 0,
        notes: "Prints one line per event: devices as they come and go, each agent tool call, approvals, requests for you, start and stop (--json: one JSON object per line; --verbose adds the app's log). The MCP server is on for the whole run, whatever Settings ▸ MCP says, and that setting does not change. Type an answer when asked: y allows once, a allows that tool for the rest of the run, n denies (or declines a request); evaluate_webview_js and write_app_file with source are asked every time, so they take y, d (don't ask again for that agent, saved) and n, with no a; start_browser_pairing takes only y and n, since nothing is ever saved for it; done says you finished on the device, status shows the server and devices, quit quits. With several open requests, add the number shown: y 2. Approvals and requests also come as Mac notifications; whichever you answer first wins. Control-C quits as Quit Tether does. It refuses (exit 6) while another Tether serves the socket: quit that one with `tether app quit`, or pass --socket to run beside it. Tether listens on a Unix socket, so there is no port. `tether app open --headless` runs it in the background instead, with its events in a log file. --remote-browser turns on remote control in a web browser until the run ends and prints the page's address and an SSH forward when it is up (a remote event); it prints no pairing code, since a code has a time limit: run `tether remote browser` (with the same --socket, which the remote event includes) when someone needs to pair, and add start_browser_pairing to --allow when nobody is at this Mac to approve it.",
        example: "tether headless
  tether headless --allow install_app,open_url --json
  tether headless --remote-browser --allow start_browser_pairing
  tether headless --socket /tmp/tether-ci/mcp.sock",
        build: headless,
    },
    Cmd {
        name: "serve",
        group: Group::Control,
        summary: "Run Tether's standalone CLI and browser web daemon without Tether.app.",
        usage: "[config list|get|set|unset|check|path] [--port <port>] [--no-web | --web-root <path> | --web-api-only] [--network] [--tailscale] [--browser-network-capture] [--browser-saved-passcodes] [--allow-host <name>]… [--tunnel | --public-origin <url>] [--hub <address> [--hub-token-file <path>] [--hub-headers <path>] [--allow-display-sleep]] [--no-real-devices | --real-devices] [--device-sessions] [--session-grace <duration>] [--load-limit <percent|off>] [--agent-devices <count|auto>] [--device-sound | --no-device-sound] [--browser-microphone] [--run-goal] [--http-port <port>] [--platforms <all|ios|android>] [--offer <names>] [--virtual-devices <all|ios|android|none>] [--tags <tags>] [--service-tiers <tiers>] [--watching <on|off>] [--simulator-window] [--ios-devices <count|off>] [--android-devices <count|off>] [--running-devices <count|off>] [--reserve-memory <size|off>] [--android-only | --device-set <path>] [--boot-avd <name>]… [--allow all|<tool,tool…>] [--state-dir <path>] [--demo] [--detached] [--log-file <absolute-path>] [--json] [--socket <path>]",
        options: &[
            Opt::value(
                "port",
                "port",
                "Port for the browser page (default 48632; 0 picks a free port).",
            ),
            Opt::flag(
                "no-web",
                "Serve the MCP socket only, without starting the browser page.",
            ),
            Opt::value(
                "web-root",
                "path",
                "Serve browser assets from this directory (the standalone build finds its adjacent web/ by default).",
            ),
            Opt::flag(
                "web-api-only",
                "Serve /config.json and /ws for a separately hosted browser page.",
            ),
            Opt::flag(
                "network",
                "Also serve the browser page over HTTPS on this Mac's local network.",
            ),
            Opt::flag(
                "tailscale",
                "Also serve the browser page over HTTPS to machines on this Mac's Tailscale tailnet, under its MagicDNS name and tailnet address; fails when the Mac is on no tailnet.",
            ),
            Opt::flag(
                "browser-network-capture",
                "Let paired browsers capture network traffic; it shows the credentials apps send.",
            ),
            Opt::flag(
                "browser-saved-passcodes",
                "Let every paired browser that may control a device unlock it with a passcode saved without Touch ID, unasked. Otherwise only a browser where it was entered to be remembered may. The passcode stays on this Mac. Not with --hub.",
            ),
            Opt::value(
                "allow-host",
                "name",
                "Let a reverse proxy reach the browser page under this host name (repeat or separate with commas).",
            ),
            Opt::flag(
                "tunnel",
                "Expose the browser page through a cloudflared quick tunnel until Control-C.",
            ),
            Opt::value(
                "public-origin",
                "url",
                "Use an existing HTTPS reverse proxy at this origin (adds its host to --allow-host and prints its pairing link).",
            ),
            Opt::value(
                "hub",
                "address",
                "Join this fleet hub (https://…, or http:// on this Mac) until the run ends. Every member of the hub can pair a browser with this Mac without anyone at the Mac approving.",
            ),
            Opt::value(
                "hub-token-file",
                "path",
                "Read this Mac's host token for --hub from a file only you can read (chmod 600); without it, from TETHER_HUB_TOKEN.",
            ),
            Opt::value(
                "hub-headers",
                "path",
                "With --hub: send the headers in this file (a JSON object, chmod 600) to the hub, for an access proxy in front of it; without it, from the file TETHER_HUB_HEADERS_FILE names.",
            ),
            Opt::value(
                "fleet-worker-pool",
                "path",
                "Reserve a numbered local slot before provisioning a disposable worker. Use an absolute directory path.",
            ),
            Opt::value(
                "fleet-worker-limit",
                "count",
                "Supply 1 to 16 fresh devices in sequence. Requires --detached and --fleet-worker-warm.",
            ),
            Opt::flag(
                "fleet-worker-warm",
                "Boot the disposable device before joining the hub. Requires --fleet-worker-idle.",
            ),
            Opt::value(
                "fleet-worker-idle",
                "duration",
                "Retire an unclaimed disposable worker after 10s to 24h. Omit to wait indefinitely.",
            ),
            Opt::flag(
                "recover-simulators",
                "End Xcode's simulator service when it is broken, ending it can help, and no simulator, Xcode build, Simulator or Device Hub is in use. At most once in ten minutes.",
            ),
            Opt::value(
                "fleet-create",
                "rules",
                "Start without a device and make one these rules allow when a booking asks for it. tether-fleet passes the rules of a create target. Requires --fleet-worker-pool and --fleet-agents-only.",
            ),
            Opt::flag(
                "fleet-simulator-sandbox",
                "Run the simulator this worker makes in a sandbox of macOS, which keeps its apps from this account's files and other programs; it is not offered when it is not inside. tether-fleet passes it for a target with a sandbox.",
            ),
            Opt::value(
                "fleet-simulator-sandbox-ports",
                "list",
                "The ports of this Mac's localhost that apps in the sandbox reach, such as 8081,3000-3010. None without it.",
            ),
            Opt::value(
                "fleet-baseline",
                "name@version[#digest]",
                "Create a fresh device from a numbered local recipe, or a copy of a saved device. Requires --fleet-worker-pool and --fleet-agents-only.",
            ),
            Opt::flag(
                "fleet-prepare",
                "Used by tether-fleet baseline prepare: start one private device for setting up, and keep it when this process ends.",
            ),
            Opt::value(
                "fleet-emulator",
                "profile@system-image",
                "With --fleet-agents-only, create a private Android emulator, retire it after the first lease and exit.",
            ),
            Opt::value(
                "fleet-simulator",
                "type-id@runtime-id",
                "With --fleet-agents-only, create a private simulator, retire it after the first lease and exit.",
            ),
            Opt::flag(
                "fleet-avd-idle-exit",
                "With --fleet-agents-only --android-only, set a 120s SDK gRPC idle timer on new AVD launches. Exit may take longer. Data is retained.",
            ),
            Opt::flag(
                "fleet-agents-only",
                "With --fleet-agent-access: reserve the Mac for Fleet device tokens. No browser pairing or local MCP server. Existing device data is retained.",
            ),
            Opt::flag(
                "lab-devices",
                "With --fleet-agents-only: offer the phones enrolled with tether lab enroll to agents whose device pool names them, and clean each phone after a hold.",
            ),
            Opt::flag(
                "auto-enroll",
                "With --lab-devices: enroll ready phones plugged in by cable. Never a phone unenrolled by hand or reached over the network.",
            ),
            Opt::value(
                "component-installs",
                "off|administrators|bookings",
                "With --hub: who may have the hub install and remove iOS runtimes and Android images on this Mac (default off). administrators is the hub's administrators; bookings is them too, today. Or TETHER_SERVE_COMPONENT_INSTALLS; also a setting.",
            ),
            Opt::flag(
                "accept-android-licenses",
                "With --component-installs: accept, in your name, the Android licenses an image asks for. Or TETHER_SERVE_ACCEPT_ANDROID_LICENSES=on; also a setting.",
            ),
            Opt::flag(
                "fleet-agent-access",
                "With --hub: let device tokens read screens, control virtual devices and request library installs. Incompatible with --real-devices.",
            ),
            Opt::flag(
                "fleet-agent-files",
                "With --fleet-agent-access: keep files for each held virtual device on this Mac, deleted when the hold ends. Off by default.",
            ),
            Opt::flag(
                "fleet-agent-ports",
                "With --fleet-agent-access: let an agent connect ports of the virtual device it holds with its own machine, until the hold ends. Off by default.",
            ),
            Opt::value(
                "fleet-agent-port-list",
                "list",
                "With --fleet-agent-ports: allow port rules only for these ports of the device, such as 8081,3000-3999. At most 32 ports or ranges from 1024 to 65535 (default any).",
            ),
            Opt::flag(
                "fleet-agent-screen",
                "With --fleet-agent-access: let an agent's own program watch the virtual device it holds live and touch it, until the hold ends. Off by default.",
            ),
            Opt::flag(
                "fleet-agent-adb",
                "With --fleet-agent-access and a disposable Android worker: let the agent that holds the emulator use adb on it. adb includes a shell that runs any command there without being asked. Off by default.",
            ),
            Opt::flag(
                "screen-previews",
                "With --hub: let the hub's members see small stills of running simulators and emulators that no person holds. Off by default. Not with --fleet-agents-only.",
            ),
            Opt::flag(
                "hub-updates",
                "With --hub: let the hub's administrators update Tether on this Mac, to a version they name and nothing else (tether hub host update). Off by default. The Mac installs it with the package manager that installed this one.",
            ),
            Opt::flag(
                "allow-display-sleep",
                "With --hub: keep this Mac awake while it is joined but let its display sleep (by default both stay awake).",
            ),
            Opt::flag(
                "no-real-devices",
                "Leave out the real iPhones, iPads and Android devices connected to this Mac: agents and browsers get only simulators and emulators.",
            ),
            Opt::flag(
                "real-devices",
                "With --hub: offer this Mac's real devices to the hub's members too. A Mac joined to a hub leaves them out unless this is given.",
            ),
            Opt::flag(
                "device-sessions",
                "Keep each device for one person at a time, as a Mac joined to a hub always does: others see who has it, and a device waits for its person after they leave.",
            ),
            Opt::value(
                "session-grace",
                "duration",
                "How long a device waits for its person after they leave, such as 90s or 5m (default 5m, 10s to 24h). A Mac joined to a hub uses the hub's setting once it has one.",
            ),
            Opt::flag(
                "device-sound",
                "Let a browser hear the device it shows (off by default). A simulator is then captured with macOS's System Audio Recording permission and is silent on this Mac while captured; under --device-sessions only the person who holds a device hears it.",
            ),
            Opt::flag(
                "no-device-sound",
                "Send no device sound: nothing is captured and macOS asks for nothing.",
            ),
            Opt::flag(
                "browser-microphone",
                "Let a paired browser send microphone audio to a supported virtual device it controls (off by default).",
            ),
            Opt::flag(
                "run-goal",
                "Offer run_goal (`tether goal`) to Claude Code, Codex and Gemini in Antigravity: Tether drives the device toward a goal with a small model of the agent, through the agent's own command-line program and subscription, so screen text goes to that vendor (off by default; not with --demo).",
            ),
            Opt::value(
                "load-limit",
                "percent|off",
                "With device sessions: above this share of processor or memory use, hand out no free device (default 80, 1 to 99, or off). A Mac joined to a hub uses the hub's setting.",
            ),
            Opt::value(
                "agent-devices",
                "count|auto",
                "With device sessions: how many devices agents may keep started on this Mac, an Android emulator counting as two (default auto: half the Mac's memory in GB, 1 to 8). Wins over the hub's setting.",
            ),
            Opt::value(
                "platforms",
                "all|ios|android",
                "Serve this platform's devices only; the other one's tools are not started (--android-only is the same as android). Or TETHER_SERVE_PLATFORMS; also a setting.",
            ),
            Opt::value(
                "offer",
                "names|all",
                "Serve only these devices, by name or ID, separated by commas. Every other device is left out as if this Mac did not have it. Or TETHER_SERVE_OFFER; also a setting.",
            ),
            Opt::value(
                "virtual-devices",
                "all|ios|android|none",
                "Serve only simulators (ios), only emulators (android), or no virtual device. Or TETHER_SERVE_VIRTUAL_DEVICES; also a setting.",
            ),
            Opt::value(
                "tags",
                "tags|none",
                "Tags a hub shows on every device of this Mac and that --require tag=<name> matches, at most 16, separated by commas. Or TETHER_SERVE_TAGS; also a setting.",
            ),
            Opt::value(
                "ios-tags",
                "tags|none",
                "More tags for this Mac's simulators. Or TETHER_SERVE_IOS_TAGS; also a setting.",
            ),
            Opt::value(
                "android-tags",
                "tags|none",
                "More tags for this Mac's Android emulators. Or TETHER_SERVE_ANDROID_TAGS; also a setting.",
            ),
            Opt::value(
                "service-tiers",
                "tiers|all",
                "The service tiers a start may ask for: stock, lean and slim, separated by commas. Or TETHER_SERVE_SERVICE_TIERS; also a setting.",
            ),
            Opt::value(
                "service-tier",
                "tier",
                "The service tier of a simulator start that names none (default stock). Or TETHER_SERVE_SERVICE_TIER; also a setting.",
            ),
            Opt::value(
                "android-service-tier",
                "tier|off",
                "The service tier of an Android emulator's start that names none (default off: emulators keep their apps, and no request may choose a tier for one). Or TETHER_SERVE_ANDROID_SERVICE_TIER; also a setting.",
            ),
            Opt::value(
                "slim-keep",
                "features|none",
                "Features that stay on in every lean or slim start, named as --keep does. Or TETHER_SERVE_SLIM_KEEP; also a setting.",
            ),
            Opt::value(
                "slim-disable",
                "services|none",
                "Services also left off in slim starts, from a fixed list. Or TETHER_SERVE_SLIM_DISABLE; also a setting.",
            ),
            Opt::value(
                "watching",
                "on|off",
                "Off: nobody can open a live view of this Mac's devices, which can still be held and used. Or TETHER_SERVE_WATCHING; also a setting.",
            ),
            Opt::flag(
                "simulator-window",
                "Open Simulator.app, behind other windows, for each simulator Tether starts. Closing its window can shut the simulator down. Not with --device-set or a disposable worker. Or TETHER_SERVE_SIMULATOR_WINDOW=on; also a setting.",
            ),
            Opt::value(
                "ios-devices",
                "count|off",
                "How many simulators may run on this Mac, whoever started them, 1 to 64 (default off). Nothing that runs is stopped. Or TETHER_SERVE_IOS_DEVICES; also a setting.",
            ),
            Opt::value(
                "android-devices",
                "count|off",
                "How many Android emulators may run on this Mac, whoever started them, 1 to 64 (default off). Or TETHER_SERVE_ANDROID_DEVICES; also a setting.",
            ),
            Opt::value(
                "running-devices",
                "count|off",
                "How many simulators and emulators may run on this Mac together, 1 to 64 (default off). Or TETHER_SERVE_RUNNING_DEVICES; also a setting.",
            ),
            Opt::value(
                "device-weight",
                "kind=weight,…",
                "What each kind of device counts in --agent-devices, 0.25 to 16 in steps of 0.25 (default ios=1,slim=1,android=2). Or TETHER_SERVE_DEVICE_WEIGHT; also a setting.",
            ),
            Opt::value(
                "device-memory",
                "kind=size,…",
                "The memory a running device of each kind is counted with (default ios=1.5G,slim=1G,android=4G). It matters with --reserve-memory. Or TETHER_SERVE_DEVICE_MEMORY; also a setting.",
            ),
            Opt::value(
                "reserve-memory",
                "size|off",
                "Memory the devices leave free, such as 8G: no device starts when the estimate of what runs would exceed the rest (default off). Or TETHER_SERVE_RESERVE_MEMORY; also a setting.",
            ),
            Opt::value(
                "existing-simulators",
                "count|off",
                "Tether creates no further simulator when this Mac has so many, 1 to 256 (default off). Or TETHER_SERVE_EXISTING_SIMULATORS; also a setting.",
            ),
            Opt::value(
                "existing-emulators",
                "count|off",
                "Tether creates no further Android emulator when this Mac has so many, 1 to 256 (default off). Or TETHER_SERVE_EXISTING_EMULATORS; also a setting.",
            ),
            Opt::value(
                "starts-at-once",
                "count",
                "With device sessions: how many devices may start at the same time, 1 to 4 (default 1). Or TETHER_SERVE_STARTS_AT_ONCE; also a setting.",
            ),
            Opt::value(
                "ios-start-timeout",
                "duration|auto",
                "How long a simulator's start may take, 30s to 15m (default auto: a time for each stage). A start that runs out of time is shut down. Or TETHER_SERVE_IOS_START_TIMEOUT; also a setting.",
            ),
            Opt::value(
                "slim-start-timeout",
                "duration|auto",
                "How long a simulator's lean or slim start may take, 30s to 15m (default auto). Or TETHER_SERVE_SLIM_START_TIMEOUT; also a setting.",
            ),
            Opt::value(
                "android-start-timeout",
                "duration|auto",
                "How long an Android emulator's start may take, 30s to 15m (default auto). Or TETHER_SERVE_ANDROID_START_TIMEOUT; also a setting.",
            ),
            Opt::value(
                "create-timeout",
                "duration",
                "How long creating or copying a simulator may take, 30s to 15m (default 2m). Or TETHER_SERVE_CREATE_TIMEOUT; also a setting.",
            ),
            Opt::value(
                "command-timeout",
                "duration|off",
                "The longest one command on a device may take, 10s to 30m, or off (default off). It is stopped then, and may have taken effect. A tool's own shorter limit stays; waiting for an answer, starting, creating, building and stopping are not counted. Or TETHER_SERVE_COMMAND_TIMEOUT; also a setting.",
            ),
            Opt::value(
                "ios-fps",
                "count|auto",
                "The most frames per second a browser gets of iPhones and iPads, 1 to 60 (default auto: what the browser asks for). Or TETHER_IOS_FPS; also a setting.",
            ),
            Opt::value(
                "ios-max-size",
                "pixels|off|auto",
                "The longest side in pixels a browser gets of iPhones and iPads, 160 to 16384; off for no limit (default auto: TETHER_MAX_SIZE where it is set). Or TETHER_IOS_MAX_SIZE; also a setting.",
            ),
            Opt::value(
                "android-fps",
                "count|auto",
                "The most frames per second a browser gets of Android devices, 1 to 60 (default auto: 30 through a hub, else what the browser asks for). Or TETHER_ANDROID_FPS; also a setting.",
            ),
            Opt::value(
                "android-max-size",
                "pixels|off|auto",
                "The longest side in pixels a browser gets of Android devices, 160 to 16384; off for no limit (default auto: TETHER_MAX_SIZE where it is set). Or TETHER_ANDROID_MAX_SIZE; also a setting.",
            ),
            Opt::value(
                "adb",
                "path|auto",
                "The adb to use for real Android devices, as an absolute path (default auto: the SDK's, then Homebrew's, then PATH). No other is tried when it cannot run. Or TETHER_SERVE_ADB; also a setting.",
            ),
            Opt::value(
                "android-dns",
                "addresses|auto",
                "Up to 4 DNS servers, by address and separated by commas, for the Android emulators Tether starts (default auto: what the emulator chooses). Or TETHER_SERVE_ANDROID_DNS; also a setting.",
            ),
            Opt::value(
                "android-grpc-port",
                "port|auto",
                "The first gRPC port for the Android emulators Tether starts, 1024 to 65535 (default auto: a free one). Each further emulator gets the next free port two higher, up to 30 above the first. Or TETHER_SERVE_ANDROID_GRPC_PORT; also a setting.",
            ),
            Opt::value(
                "idle-shutdown",
                "duration|off",
                "Shut down a virtual device that Tether started once nobody has held, shown or waited for it this long, 1m to 24h (default off). Or TETHER_SERVE_IDLE_SHUTDOWN; also a setting.",
            ),
            Opt::value(
                "idle-delete",
                "duration|off",
                "Delete a virtual device that Tether itself made on this Mac once it has been shut down and unused this long, 10m to 30d (default off). With less than --free-disk left, an hour unused is enough. Every other device stays. Or TETHER_SERVE_IDLE_DELETE; also a setting.",
            ),
            Opt::value(
                "free-disk",
                "size",
                "Disk space to keep free, 1G to 500G (default 4G). Below it no device is created, no app installed, no recording started and no file copied to a device; what already runs goes on. A disposable worker takes this option too. Or TETHER_SERVE_FREE_DISK; also a setting.",
            ),
            Opt::value(
                "pressure",
                "off|warn|critical",
                "The macOS memory pressure at which a start waits, as it does for a full Mac (default critical). Nothing that runs is stopped. Needs --device-sessions or a hub; a disposable worker takes this option too and refuses its start. Or TETHER_SERVE_PRESSURE; also a setting.",
            ),
            Opt::value(
                "warm-pressure",
                "off|warn|critical",
                "With --fleet-worker-warm: the memory pressure at which no device is started ahead and one that nobody took yet is given back (default critical). Or TETHER_SERVE_WARM_PRESSURE; also a setting.",
            ),
            Opt::value(
                "warm-free-memory",
                "percent|off",
                "With --fleet-worker-warm: start a device ahead only while this share of the memory is free, 1 to 90 percent (default off). Or TETHER_SERVE_WARM_FREE_MEMORY; also a setting.",
            ),
            Opt::value(
                "device-set",
                "path",
                "Use this CoreSimulator device set for the run.",
            ),
            Opt::flag(
                "android-only",
                "Serve Android emulators and connected Android devices.",
            ),
            Opt::value(
                "boot-avd",
                "name",
                "On Linux, boot a private emulator with slot=profile@image (left=phone@android-35). On Mac, name an installed emulator. Repeat for several.",
            ),
            Opt::value(
                "allow",
                "all|tools",
                "Let these tools run without asking anyone, for this run only (all: every tool that asks, except evaluate_webview_js, write_app_file with source, unlock_device, start_browser_pairing, manage_browser_clients and run_in_guest, the shell commands of a fleet hold: name those to allow them). Tools that erase data are never pre-approved: each call asks here, or in the terminal of the tether command that made it.",
            ),
            Opt::value(
                "http-port",
                "port",
                "Also serve the authenticated loopback HTTP MCP bridge on this port (0 picks a free port).",
            ),
            Opt::value(
                "state-dir",
                "path",
                "Store daemon state and recordings in this directory.",
            ),
            Opt::flag("demo", "Serve fake demo devices instead of real devices."),
            Opt::flag(
                "detached",
                "Read no answers from stdin: what --allow does not cover is asked in the terminal of the tether command that made the call, or refused.",
            ),
            Opt::value(
                "log-file",
                "absolute-path",
                "Write everything the command and its daemon print to this file, with a time on each line, keeping 10 MiB and one older file. tether service install sets it for a Mac service on macOS.",
            ),
        ],
        max_positionals: 32,
        notes: "Starts standalone tether-daemon directly without requiring Tether.app (install it with `make install-cli` or set TETHER_DAEMON). Listens on the MCP Unix socket. When the browser assets are installed, it prints a private link reusable until the server stops or five pairing attempts fail. Browser pairings last for this run only. For a separately hosted page, use --web-api-only and forward /config.json and /ws from the page's origin. Pass --tunnel to expose a page served by Tether via cloudflared, --public-origin for an existing HTTPS reverse proxy, or --http-port to run the authenticated loopback HTTP MCP bridge beside the daemon. --hub joins a fleet hub (docs/fleet-macs.md): the hub lists this Mac's devices and serves the page, so this Mac serves only the browser endpoints and opens no pairing code of its own at startup. Joining is consent: every member of the hub can pair a browser with this Mac without anyone at the Mac approving, and the terminal names who did (never the code). What a paired browser may do is unchanged: tool approvals still come here or from --allow. The token never goes on the command line, where other users see it in ps. While joined (and while it retries a lost link), the Mac does not go to sleep when idle, and neither does its display unless --allow-display-sleep is given; closing a laptop's lid still sleeps it. A Mac joined to a hub leaves out the real iPhones, iPads and Android devices connected to it, so a phone plugged in to charge is not shown to the team; --real-devices offers them, and --no-real-devices leaves them out of any run. tether serve config shows and changes this Mac's own settings, kept in serve-settings.json in its state folder: an option wins over its variable, the variable over the file, and a change counts from the next start. A disposable worker uses neither the file nor the variables. Control-C stops the daemon and any tunnel cleanly, and the hub shows the Mac as not connected at once. On x86-64 Linux it runs tether-linux-daemon. Use --android-only --boot-avd left=phone@android-35 with KVM. Add --port 48632 for the packaged Android page on localhost, or --no-web for CLI and MCP. Without --android-only, x86Sim is optional (on the PATH or named in TETHER_X86SIM). See docs/standalone.md.",
        example: "tether serve
  tether serve --hub https://fleet.example.com --hub-token-file ~/.tether-hub-token
  tether serve --android-only --boot-avd Pixel_9_Pro_Fold
  tether serve config set offer 'Test iPhone,Test Pixel'
  tether serve --tunnel
  tether serve --no-web --allow all --demo
  tether serve --port 48635 --http-port 48630",
        build: serve,
    },
    Cmd {
        name: "service",
        group: Group::Control,
        summary: "Run the fleet hub, this Mac or its workers as a service that starts at login.",
        usage: "install|status|start|stop|restart|logs|print|remove hub|mac|workers [--force] [--json] [--lines <n>] [--follow] [--system] [--log] [<options of the service>]",
        options: &[],
        max_positionals: 0,
        notes: "A LaunchAgent on macOS, a systemd user unit on Linux, never as root. install checks the options as tether serve, tether hub serve or tether-fleet worker run would, writes the unit, starts it and waits up to 20 seconds for a real answer; when the service does not come up nothing stays installed, and run again it updates and restarts. status exits 0 only when every installed service runs. print shows the unit and changes nothing (--system: a hardened system unit for the hub or the workers of a Linux machine). remove never deletes state. tether hub service is the same for the hub alone, tether-fleet service for the workers alone. See docs/fleet-operations.md.",
        example: "tether service install hub --listen 0.0.0.0:48640 --state-dir ~/fleet-hub
  tether service install mac --hub https://fleet.example.com --hub-token-file ~/.tether-hub-token
  tether service status --json",
        build: |_| Err("tether service is handled before the command table; run tether service --help.".into()),
    },
    Cmd {
        name: "join",
        group: Group::Control,
        summary: "Put this Mac's own simulators and emulators in a fleet: choose them from a list.",
        usage: "[<link>] [--devices <names>|all] [--allow <words>|none] [--foreground] [--yes] | status | leave [--yes] [--json]",
        options: &[
            Opt::value(
                "devices",
                "names",
                "Offer these, by name or ID, separated by commas, or all, later ones included.",
            ),
            Opt::value(
                "allow",
                "words",
                "What else the fleet may do, separated by commas, instead of what was allowed before: agents, files, ports, screen, installs, screenshots, sound, updates; or none, as for a new Mac.",
            ),
            Opt::flag(
                "foreground",
                "Run it in this terminal until Control-C instead of as a service.",
            ),
            Opt::flag("yes", "Show no list and do not ask. Needed without a terminal."),
        ],
        max_positionals: 1,
        notes: "\
Takes the link that Add computer on the fleet page shows, or tether hub host add on the hub's computer. It
works once, within an hour. Then it lists this Mac's simulators and emulators: tick the ones the
fleet gets. Everyone in the fleet can use those without asking you. Real devices are never offered.
The token and the settings are kept for you, and it runs beside the Tether app.

Switches on the next screen allow more. All are off for a new Mac, and --allow names them in a script:

  agents       Agents with a device token control the devices.
  files        They keep files for a device on this Mac until they are done. Needs agents.
  ports        They connect localhost ports of a device with their machine. Needs agents.
  screen       Their own programs watch and touch a device live. Needs agents.
  installs     People and agents install apps. One in an iOS simulator runs as you and can read
               your files.
  screenshots  The fleet page shows small stills of devices nobody has taken.
  sound        Whoever has a device hears it. For simulators, macOS has to allow recording it.
  updates      The hub's administrators update Tether on this Mac.

Run it again without a link to change the list. It stays the same Mac in the fleet.

  status   What this Mac offers, and whether it is joined now.
  leave    Stop, and forget the token. An administrator then removes the Mac from the hub.

tether lend is the other way: it makes a new device for each borrower and never touches yours.
See docs/fleet-macs.md.",
        example: "tether join 'https://fleet.example.com/join-mac#SECRET'
  tether join
  tether join --devices 'Test iPhone,Test Pixel' --allow agents --yes
  tether join leave",
        build: join,
    },
    Cmd {
        name: "lend",
        group: Group::Control,
        summary: "Lend this Mac's simulators and emulators to your agents and your team.",
        usage: "[--devices <n>] [--allow-installs] [--hub <origin> --hub-token-file <path> | --port <port> --state-dir <path>] [--foreground] [--yes] | status | stop | remove [--yes] [--json]",
        options: &[
            Opt::value(
                "devices",
                "n",
                "How many devices at once, 1 to 16 (default: what this Mac's memory and processor carry).",
            ),
            Opt::flag(
                "allow-installs",
                "Let borrowers install apps. An app in an iOS simulator runs as you and can read your files.",
            ),
            Opt::value(
                "hub",
                "origin",
                "Lend to a hub that runs elsewhere (default: one on this Mac, made when there is none).",
            ),
            Opt::value(
                "hub-token-file",
                "path",
                "With --hub: a private file with a Mac's token of that hub on each line, one for each device.",
            ),
            Opt::value(
                "port",
                "port",
                "The loopback port of a hub made here (default 48640).",
            ),
            Opt::value(
                "state-dir",
                "path",
                "The state folder of this Mac's hub, as tether hub --state-dir (default: the usual one).",
            ),
            Opt::flag(
                "foreground",
                "Run it in this terminal until Control-C instead of as a service.",
            ),
            Opt::flag("yes", "Do not ask. Needed without a terminal."),
        ],
        max_positionals: 1,
        notes: "\
Looks at what is installed here, shows what it would lend and asks once. Then it sets up a hub that
only this Mac reaches, unless there is one, and workers that make a device when somebody asks for it
and delete it when it comes back. Both start at login. Your own simulators, emulators and phones are
never listed, lent, changed or deleted. tether borrow gets a device.

Run it again after a change, such as another --devices: it asks again, and changes only that. An
option left out goes back to its default.

  status   What is lent, held and open, who waits, and why no device can be made now.
  stop     Let held devices finish, then lend nothing until tether lend runs again.
  remove   Do the same, then delete the devices, workers and tokens it made, and the hub it made
           unless anybody else uses it.

See docs/fleet-lend-and-borrow.md.",
        example: "tether lend
  tether lend --devices 2 --yes
  tether lend status
  tether lend remove",
        build: lend,
    },
    Cmd {
        name: "borrow",
        group: Group::Control,
        summary: "Get a device of your own from the fleet by its name, for as long as you use it.",
        usage: "[<device>] [--os <version>] [--platform ios|android] [--name <name>] [--wait <time> | --no-wait] [--keep-for <time>] [--allow-download] [--json | --shell sh|fish|powershell|json] [-- <command> [<argument>…]]",
        options: &[],
        max_positionals: 0,
        notes: "The same command as tether-fleet borrow; put borrow first, and run tether borrow --help for all its options. A free device comes at once, a Mac makes one when none is free, and while every Mac is full you wait in line. tether-fleet device then acts on it. It goes back with tether return, or 15 minutes after its last command; with -- <command> it is yours while the command runs. See docs/fleet-lend-and-borrow.md.",
        example: "tether borrow \"iPhone 17 Pro\" --os 27.1
  tether borrow \"Pixel 9\" -- npm run e2e
  tether borrow --platform ios --wait 10m --json",
        build: |_| Err("tether borrow is handled before the command table; put borrow first, as in tether borrow --help.".into()),
    },
    Cmd {
        name: "return",
        group: Group::Control,
        summary: "Give a borrowed fleet device back.",
        usage: "[<name>] [--all] [--json]",
        options: &[],
        max_positionals: 0,
        notes: "The same command as tether-fleet return. A device that was made for you is deleted with everything on it. Without a name it is the device TETHER_FLEET_DEVICE names, or the only one held here. See docs/fleet-lend-and-borrow.md.",
        example: "tether return
  tether return iphone-17-pro
  tether return --all",
        build: |_| Err("tether return is handled before the command table; put return first, as in tether return --help.".into()),
    },
    Cmd {
        name: "update",
        group: Group::Control,
        summary: "Update a Tether that Homebrew or npm installed and that runs as a service.",
        usage: "[--version <x.y.z>] [--now] [--backup <folder>] [--check] [--json]",
        options: &[],
        max_positionals: 0,
        notes: "Runs the package manager this copy came from, restarts its services with the new version and goes back to the version before when the new one does not answer within two minutes. Agents get no device of this Mac meanwhile, and the update waits up to an hour for them to finish with theirs; --now does not wait, and the restart ends their holds. A machine that runs the hub needs --backup <folder>. --check changes nothing. The Mac app, a checkout and a container are updated their own way, and the command says how. An administrator updates Macs from the hub with tether hub host update when they run tether serve --hub-updates. See docs/fleet-operations.md.",
        example: "tether update --check
  tether update
  tether update --version 0.7.1 --now",
        build: |_| Err("tether update is handled before the command table; run tether update --help.".into()),
    },
    Cmd {
        name: "lab",
        group: Group::Control,
        summary: "Enroll the test phones plugged into this Mac that a fleet may hold.",
        usage: "attached | enroll <id> [--tags <a,b>] [--allow-network] [--yes] [--keep-new-apps | --remove-new-apps] | list | tag <id> [<a,b>] | unenroll <id> [--state-dir <path>] [--json]",
        options: &[
            Opt::value(
                "tags",
                "a,b",
                "With enroll: tags a fleet's device pools can name (lowercase words, at most 16).",
            ),
            Opt::flag(
                "allow-network",
                "With enroll: the phone may also be held while it is reached over the network. Only for a test phone nobody else uses: over the network another phone at the same address could answer.",
            ),
            Opt::flag(
                "yes",
                "With enroll: do not ask for the last four characters of the ID; the ID given is the confirmation.",
            ),
            Opt::flag(
                "keep-new-apps",
                "With enroll of a phone enrolled before: keep apps that were not on it then between holds.",
            ),
            Opt::flag(
                "remove-new-apps",
                "With enroll of a phone enrolled before: have the next cleanup remove apps that were not on it then.",
            ),
            Opt::value(
                "state-dir",
                "path",
                "The host's state folder, as tether serve --state-dir (default: the standalone host's).",
            ),
        ],
        max_positionals: 3,
        notes: "\
A fleet sees a real phone only after it is enrolled here, and only through tether serve --hub
with --lab-devices (docs/fleet-lab-phones.md). No tool, hub or browser can enroll a phone.

  attached   The phones plugged into this Mac that are not enrolled: platform and ID only.
  enroll     Check the phone (trusted, unlocked, Developer Mode or USB debugging on, a supported
             system) and add it. Tether says what it changes after each hold and asks for the
             last four characters of the ID, and whether control is set up (without
             tether control on, agents get the phone's picture only). Enrolling again
             refreshes model and system, keeps the tags and releases a blocked phone; apps
             that are new since then are shown, and kept or removed as you choose
             (--keep-new-apps or --remove-new-apps, required with --yes).
  list       The enrolled phones, their aliases, tags and state.
  tag        Replace a phone's tags; no tags clears them. A held phone keeps its old tags
             in the fleet until the hold ends.
  unenroll   Remove the phone. It is never enrolled automatically again. Refused while the
             phone is held or cleaned; otherwise it warns when the last cleanup had not
             finished.

The list is a private file (LabPhones.json, mode 0600) in the state folder. These commands work
whether or not tether serve runs; a running host picks up the change on its next check.",
        example: "tether lab attached
  tether lab enroll 00000000-0000-0000-0000-00000000A001 --tags ci,iphone
  tether lab list --json
  tether lab unenroll 00000000-0000-0000-0000-00000000A001",
        build: lab,
    },
    Cmd {
        name: "hub",
        group: Group::Control,
        summary: "Run a fleet hub, alone or with this Mac joined, and manage its Macs and invites.",
        usage: "serve [--join [--name <name>] [--port <port>] [--mac-state-dir <path>] [<tether serve options>]] [--listen <address>] [--public-origin <url>] [--https <ip>] [--trusted-proxies <ips>] [--web-root <path>] [--tunnel <settings.json>] [--lease-max <duration> …] | health | status | logs | events [--event <name>] [--host <mac>] [--csv] | usage [--since 7d] [--by mac|member|token|model|pool|platform|outcome] [--csv] | holds | release <hold>…|--token <id>|--run <run>|--host <mac>|--all [--reason <text>] [--yes] | settings | token list | token revoke <id>…|--unused-for <90d>|--person <id> [--yes] | token create --admin --name <name> --days <count> [--person <id>] | token create --kind view|build|device --name <name> --for <id> [--days <count>] [--pool <name>] | account email <address> <new address> | device list | device tag <device> [--set <tag,tag> | --clear] | launch-defaults check|list | alerts list|check | alerts test <destination> | config list|get|set|unset|check|path | component list|install|remove [ios <version> | android <level>] [--host <mac>]… [--all-hosts] | access import|replace <chain> <key> [<ca>] | access status|rollback|resume | access dns-check|issue|renew|tunnel-check <settings.json> | access issue --staging <settings.json> | access publish-address <settings.json> [--address <ip>] [--dry-run] [--yes] [--allow-shared-range] [--public] [--remove] | init [--admin-email <email>] [--admin-password-file <file>] [--public-origin <url>] [--listen <address> | --https <ip>] [--join] [--service] [--yes] [--force] | admin init | host add|list|remove|drain-agents|resume-agents [<name>] | host update <name>…|--all [--version <x.y.z>] [--now] [--detach] | invite add|list|remove [<name>] [--state-dir <path>] [--json]",
        options: &[
            Opt::flag(
                "join",
                "With serve: also join this Mac to the hub, as tether serve --hub does, until Control-C. Every member of the hub can pair a browser with this Mac without anyone at the Mac approving. With init: the service it installs, or the command it prints, joins this Mac.",
            ),
            Opt::value(
                "admin-email",
                "email",
                "With init: the email of the first administrator.",
            ),
            Opt::value(
                "admin-password-file",
                "file",
                "With init: a file with the first administrator's password on its one line, readable by you alone (chmod 600). There is no option or variable for the password itself.",
            ),
            Opt::flag(
                "service",
                "With init: also install the hub's service, as tether hub service install does.",
            ),
            Opt::flag(
                "force",
                "With init: replace the settings of a hub that is set up already. The old file stays beside the new one; accounts, Macs and data are left alone.",
            ),
            Opt::value(
                "name",
                "name",
                "With --join: the name this Mac gets in the hub when it is added (default: its computer name). With token create: the token's name.",
            ),
            Opt::value(
                "port",
                "port",
                "With --join: this Mac's port for the browser endpoints the hub reaches (default 48632; 0 picks a free port).",
            ),
            Opt::value(
                "mac-state-dir",
                "path",
                "With --join: this Mac's daemon state, as tether serve --state-dir (the hub's own is --state-dir).",
            ),
            Opt::value(
                "allow",
                "all|tools",
                "With --join: as tether serve --allow, for this run only.",
            ),
            Opt::value(
                "platforms",
                "all|ios|android",
                "With --join: serve this platform's devices only; the other one's tools are not started (--android-only is the same as android). Or TETHER_SERVE_PLATFORMS; also a setting.",
            ),
            Opt::value(
                "offer",
                "names|all",
                "With --join: serve only these devices, by name or ID, separated by commas. Every other device is left out as if this Mac did not have it. Or TETHER_SERVE_OFFER; also a setting.",
            ),
            Opt::value(
                "virtual-devices",
                "all|ios|android|none",
                "With --join: serve only simulators (ios), only emulators (android), or no virtual device. Or TETHER_SERVE_VIRTUAL_DEVICES; also a setting.",
            ),
            Opt::value(
                "tags",
                "tags|none",
                "With --join: tags a hub shows on every device of this Mac and that --require tag=<name> matches, at most 16, separated by commas. Or TETHER_SERVE_TAGS; also a setting.",
            ),
            Opt::value(
                "ios-tags",
                "tags|none",
                "With --join: more tags for this Mac's simulators. Or TETHER_SERVE_IOS_TAGS; also a setting.",
            ),
            Opt::value(
                "android-tags",
                "tags|none",
                "With --join: more tags for this Mac's Android emulators. Or TETHER_SERVE_ANDROID_TAGS; also a setting.",
            ),
            Opt::value(
                "service-tiers",
                "tiers|all",
                "With --join: the service tiers a start may ask for: stock, lean and slim, separated by commas. Or TETHER_SERVE_SERVICE_TIERS; also a setting.",
            ),
            Opt::value(
                "service-tier",
                "tier",
                "With --join: the service tier of a simulator start that names none (default stock). Or TETHER_SERVE_SERVICE_TIER; also a setting.",
            ),
            Opt::value(
                "android-service-tier",
                "tier|off",
                "With --join: the service tier of an Android emulator's start that names none (default off: emulators keep their apps, and no request may choose a tier for one). Or TETHER_SERVE_ANDROID_SERVICE_TIER; also a setting.",
            ),
            Opt::value(
                "slim-keep",
                "features|none",
                "With --join: features that stay on in every lean or slim start, named as --keep does. Or TETHER_SERVE_SLIM_KEEP; also a setting.",
            ),
            Opt::value(
                "slim-disable",
                "services|none",
                "With --join: services also left off in slim starts, from a fixed list. Or TETHER_SERVE_SLIM_DISABLE; also a setting.",
            ),
            Opt::value(
                "watching",
                "on|off",
                "With --join: off: nobody can open a live view of this Mac's devices, which can still be held and used. Or TETHER_SERVE_WATCHING; also a setting.",
            ),
            Opt::flag(
                "simulator-window",
                "With --join: open Simulator.app, behind other windows, for each simulator Tether starts. Closing its window can shut the simulator down. Or TETHER_SERVE_SIMULATOR_WINDOW=on; also a setting.",
            ),
            Opt::value(
                "ios-devices",
                "count|off",
                "With --join: how many simulators may run on this Mac, whoever started them, 1 to 64 (default off). Nothing that runs is stopped. Or TETHER_SERVE_IOS_DEVICES; also a setting.",
            ),
            Opt::value(
                "android-devices",
                "count|off",
                "With --join: how many Android emulators may run on this Mac, whoever started them, 1 to 64 (default off). Or TETHER_SERVE_ANDROID_DEVICES; also a setting.",
            ),
            Opt::value(
                "running-devices",
                "count|off",
                "With --join: how many simulators and emulators may run on this Mac together, 1 to 64 (default off). Or TETHER_SERVE_RUNNING_DEVICES; also a setting.",
            ),
            Opt::value(
                "device-weight",
                "kind=weight,…",
                "With --join: what each kind of device counts in --agent-devices, 0.25 to 16 in steps of 0.25 (default ios=1,slim=1,android=2). Or TETHER_SERVE_DEVICE_WEIGHT; also a setting.",
            ),
            Opt::value(
                "device-memory",
                "kind=size,…",
                "With --join: the memory a running device of each kind is counted with (default ios=1.5G,slim=1G,android=4G). It matters with --reserve-memory. Or TETHER_SERVE_DEVICE_MEMORY; also a setting.",
            ),
            Opt::value(
                "reserve-memory",
                "size|off",
                "With --join: memory the devices leave free, such as 8G: no device starts when the estimate of what runs would exceed the rest (default off). Or TETHER_SERVE_RESERVE_MEMORY; also a setting.",
            ),
            Opt::value(
                "existing-simulators",
                "count|off",
                "With --join: Tether creates no further simulator when this Mac has so many, 1 to 256 (default off). Or TETHER_SERVE_EXISTING_SIMULATORS; also a setting.",
            ),
            Opt::value(
                "existing-emulators",
                "count|off",
                "With --join: Tether creates no further Android emulator when this Mac has so many, 1 to 256 (default off). Or TETHER_SERVE_EXISTING_EMULATORS; also a setting.",
            ),
            Opt::value(
                "starts-at-once",
                "count",
                "With --join: how many devices may start at the same time, 1 to 4 (default 1). Or TETHER_SERVE_STARTS_AT_ONCE; also a setting.",
            ),
            Opt::value(
                "ios-start-timeout",
                "duration|auto",
                "With --join: how long a simulator's start may take, 30s to 15m (default auto: a time for each stage). A start that runs out of time is shut down. Or TETHER_SERVE_IOS_START_TIMEOUT; also a setting.",
            ),
            Opt::value(
                "slim-start-timeout",
                "duration|auto",
                "With --join: how long a simulator's lean or slim start may take, 30s to 15m (default auto). Or TETHER_SERVE_SLIM_START_TIMEOUT; also a setting.",
            ),
            Opt::value(
                "android-start-timeout",
                "duration|auto",
                "With --join: how long an Android emulator's start may take, 30s to 15m (default auto). Or TETHER_SERVE_ANDROID_START_TIMEOUT; also a setting.",
            ),
            Opt::value(
                "create-timeout",
                "duration",
                "With --join: how long creating or copying a simulator may take, 30s to 15m (default 2m). Or TETHER_SERVE_CREATE_TIMEOUT; also a setting.",
            ),
            Opt::value(
                "command-timeout",
                "duration|off",
                "With --join: the longest one command on a device may take, 10s to 30m, or off (default off). It is stopped then, and may have taken effect. A tool's own shorter limit stays; waiting for an answer, starting, creating, building and stopping are not counted. Or TETHER_SERVE_COMMAND_TIMEOUT; also a setting.",
            ),
            Opt::value(
                "ios-fps",
                "count|auto",
                "With --join: the most frames per second a browser gets of iPhones and iPads, 1 to 60 (default auto: what the browser asks for). Or TETHER_IOS_FPS; also a setting.",
            ),
            Opt::value(
                "ios-max-size",
                "pixels|off|auto",
                "With --join: the longest side in pixels a browser gets of iPhones and iPads, 160 to 16384; off for no limit (default auto: TETHER_MAX_SIZE where it is set). Or TETHER_IOS_MAX_SIZE; also a setting.",
            ),
            Opt::value(
                "android-fps",
                "count|auto",
                "With --join: the most frames per second a browser gets of Android devices, 1 to 60 (default auto: 30 through a hub, else what the browser asks for). Or TETHER_ANDROID_FPS; also a setting.",
            ),
            Opt::value(
                "android-max-size",
                "pixels|off|auto",
                "With --join: the longest side in pixels a browser gets of Android devices, 160 to 16384; off for no limit (default auto: TETHER_MAX_SIZE where it is set). Or TETHER_ANDROID_MAX_SIZE; also a setting.",
            ),
            Opt::value(
                "adb",
                "path|auto",
                "With --join: the adb to use for real Android devices, as an absolute path (default auto: the SDK's, then Homebrew's, then PATH). No other is tried when it cannot run. Or TETHER_SERVE_ADB; also a setting.",
            ),
            Opt::value(
                "android-dns",
                "addresses|auto",
                "With --join: up to 4 DNS servers, by address and separated by commas, for the Android emulators Tether starts (default auto: what the emulator chooses). Or TETHER_SERVE_ANDROID_DNS; also a setting.",
            ),
            Opt::value(
                "android-grpc-port",
                "port|auto",
                "With --join: the first gRPC port for the Android emulators Tether starts, 1024 to 65535 (default auto: a free one). Each further emulator gets the next free port two higher, up to 30 above the first. Or TETHER_SERVE_ANDROID_GRPC_PORT; also a setting.",
            ),
            Opt::value(
                "idle-shutdown",
                "duration|off",
                "With --join: shut down a virtual device that Tether started once nobody has held, shown or waited for it this long, 1m to 24h (default off). Or TETHER_SERVE_IDLE_SHUTDOWN; also a setting.",
            ),
            Opt::value(
                "idle-delete",
                "duration|off",
                "With --join: delete a virtual device that Tether itself made on this Mac once it has been shut down and unused this long, 10m to 30d (default off). With less than --free-disk left, an hour unused is enough. Every other device stays. Or TETHER_SERVE_IDLE_DELETE; also a setting.",
            ),
            Opt::value(
                "free-disk",
                "size",
                "With --join: disk space to keep free, 1G to 500G (default 4G). Below it no device is created, no app installed, no recording started and no file copied to a device; what already runs goes on. A disposable worker takes this option too. Or TETHER_SERVE_FREE_DISK; also a setting.",
            ),
            Opt::value(
                "pressure",
                "off|warn|critical",
                "With --join: the macOS memory pressure at which a start waits, as it does for a full Mac (default critical). Nothing that runs is stopped. Needs --device-sessions or a hub; a disposable worker takes this option too and refuses its start. Or TETHER_SERVE_PRESSURE; also a setting.",
            ),
            Opt::value(
                "warm-pressure",
                "off|warn|critical",
                "With --join and --fleet-worker-warm: the memory pressure at which no device is started ahead and one that nobody took yet is given back (default critical). Or TETHER_SERVE_WARM_PRESSURE; also a setting.",
            ),
            Opt::value(
                "warm-free-memory",
                "percent|off",
                "With --join and --fleet-worker-warm: start a device ahead only while this share of the memory is free, 1 to 90 percent (default off). Or TETHER_SERVE_WARM_FREE_MEMORY; also a setting.",
            ),
            Opt::value(
                "device-set",
                "path",
                "With --join: use this CoreSimulator device set for the run.",
            ),
            Opt::flag(
                "android-only",
                "With --join: serve Android emulators and connected Android devices.",
            ),
            Opt::value(
                "boot-avd",
                "name",
                "With --join: boot an installed Android emulator on startup (repeat for several).",
            ),
            Opt::flag(
                "browser-network-capture",
                "With --join: let paired browsers capture network traffic; it shows the credentials apps send.",
            ),
            Opt::flag("demo", "With --join: serve fake demo devices instead of real devices."),
            Opt::flag(
                "detached",
                "With --join: read no answers from stdin, as tether serve --detached.",
            ),
            Opt::flag(
                "allow-display-sleep",
                "With --join: keep this Mac awake while it is joined but let its display sleep (by default both stay awake).",
            ),
            Opt::value(
                "hub-headers",
                "path",
                "With --join: send the headers in this file (a JSON object, chmod 600) to the hub, as tether serve --hub-headers.",
            ),
            Opt::value(
                "fleet-worker-pool",
                "path",
                "Reserve a numbered local slot before provisioning a disposable worker. Use an absolute directory path.",
            ),
            Opt::value(
                "fleet-worker-limit",
                "count",
                "Supply 1 to 16 fresh devices in sequence. Requires --detached and --fleet-worker-warm.",
            ),
            Opt::flag(
                "fleet-worker-warm",
                "Boot the disposable device before joining the hub. Requires --fleet-worker-idle.",
            ),
            Opt::value(
                "fleet-worker-idle",
                "duration",
                "Retire an unclaimed disposable worker after 10s to 24h. Omit to wait indefinitely.",
            ),
            Opt::flag(
                "recover-simulators",
                "End Xcode's simulator service when it is broken, ending it can help, and no simulator, Xcode build, Simulator or Device Hub is in use. At most once in ten minutes.",
            ),
            Opt::value(
                "fleet-create",
                "rules",
                "Start without a device and make one these rules allow when a booking asks for it. tether-fleet passes the rules of a create target. Requires --fleet-worker-pool and --fleet-agents-only.",
            ),
            Opt::flag(
                "fleet-simulator-sandbox",
                "Run the simulator this worker makes in a sandbox of macOS, which keeps its apps from this account's files and other programs; it is not offered when it is not inside. tether-fleet passes it for a target with a sandbox.",
            ),
            Opt::value(
                "fleet-simulator-sandbox-ports",
                "list",
                "The ports of this Mac's localhost that apps in the sandbox reach, such as 8081,3000-3010. None without it.",
            ),
            Opt::value(
                "fleet-baseline",
                "name@version[#digest]",
                "Create a fresh device from a numbered local recipe, or a copy of a saved device. Requires --fleet-worker-pool and --fleet-agents-only.",
            ),
            Opt::value(
                "fleet-emulator",
                "profile@system-image",
                "With --fleet-agents-only, create a private Android emulator, retire it after the first lease and exit.",
            ),
            Opt::value(
                "fleet-simulator",
                "type-id@runtime-id",
                "With --fleet-agents-only, create a private simulator, retire it after the first lease and exit.",
            ),
            Opt::flag(
                "fleet-avd-idle-exit",
                "With --fleet-agents-only --android-only, set a 120s SDK gRPC idle timer on new AVD launches. Exit may take longer. Data is retained.",
            ),
            Opt::flag(
                "fleet-agents-only",
                "With --fleet-agent-access: reserve the Mac for Fleet device tokens. No browser pairing or local MCP server. Existing device data is retained.",
            ),
            Opt::flag(
                "lab-devices",
                "With --fleet-agents-only: offer the phones enrolled with tether lab enroll to agents whose device pool names them, and clean each phone after a hold.",
            ),
            Opt::flag(
                "auto-enroll",
                "With --lab-devices: enroll ready phones plugged in by cable. Never a phone unenrolled by hand or reached over the network.",
            ),
            Opt::value(
                "mac-component-installs",
                "off|administrators|bookings",
                "With --join, as tether serve --component-installs: who may have the hub install and remove iOS runtimes and Android images on this Mac (default off). administrators is the hub's administrators; bookings is them too, today. Or TETHER_SERVE_COMPONENT_INSTALLS; also a setting.",
            ),
            Opt::flag(
                "accept-android-licenses",
                "With --mac-component-installs: accept, in your name, the Android licenses an image asks for. Or TETHER_SERVE_ACCEPT_ANDROID_LICENSES=on; also a setting.",
            ),
            Opt::flag(
                "fleet-agent-access",
                "With --join: let device tokens read screens, control virtual devices and request library installs. Incompatible with --real-devices.",
            ),
            Opt::flag(
                "fleet-agent-files",
                "With --fleet-agent-access: keep files for each held virtual device on this Mac, deleted when the hold ends. Off by default.",
            ),
            Opt::flag(
                "fleet-agent-ports",
                "With --fleet-agent-access: let an agent connect ports of the virtual device it holds with its own machine, until the hold ends. Off by default.",
            ),
            Opt::value(
                "fleet-agent-port-list",
                "list",
                "With --fleet-agent-ports: allow port rules only for these ports of the device, such as 8081,3000-3999. At most 32 ports or ranges from 1024 to 65535 (default any).",
            ),
            Opt::flag(
                "fleet-agent-screen",
                "With --fleet-agent-access: let an agent's own program watch the virtual device it holds live and touch it, until the hold ends. Off by default.",
            ),
            Opt::flag(
                "fleet-agent-adb",
                "With --fleet-agent-access and a disposable Android worker: let the agent that holds the emulator use adb on it. adb includes a shell that runs any command there without being asked. Off by default.",
            ),
            Opt::flag(
                "screen-previews",
                "With --join: let the hub's members see small stills of running simulators and emulators that no person holds. Off by default. Not with --fleet-agents-only.",
            ),
            Opt::flag(
                "real-devices",
                "With --join: offer this Mac's real iPhones, iPads and Android devices to the hub's members (left out by default).",
            ),
            Opt::flag(
                "no-real-devices",
                "With --join: leave this Mac's real devices out, as they are by default.",
            ),
            Opt::flag("device-sound", "With --join: let the holder hear the device in the browser."),
            Opt::flag("no-device-sound", "With --join: leave device sound off (the default)."),
            Opt::flag("browser-microphone", "With --join: let the holder send browser microphone audio to a supported virtual device."),
            Opt::value(
                "listen",
                "address",
                "The address the hub listens on (default 127.0.0.1:48640; a port alone means 127.0.0.1). Or TETHER_HUB_LISTEN.",
            ),
            Opt::value(
                "public-origin",
                "url",
                "The https:// address people open. Or TETHER_HUB_PUBLIC_ORIGIN.",
            ),
            Opt::value(
                "https",
                "ip",
                "Serve the imported certificate on a loopback or private IP at the public origin port. Keep --listen on loopback. Or TETHER_HUB_HTTPS.",
            ),
            Opt::value(
                "trusted-proxies",
                "ips",
                "Comma-separated proxy IPs trusted to set X-Forwarded-For and X-Forwarded-Host (default none). Or TETHER_HUB_TRUSTED_PROXIES.",
            ),
            Opt::value(
                "tunnel",
                "settings.json",
                "Keep an SSH reverse forward to a server you control, whose HTTPS proxy serves --public-origin (docs/fleet-access.md). Or TETHER_HUB_TUNNEL.",
            ),
            Opt::value(
                "web-root",
                "path",
                "The built browser page the hub serves (default: web/ beside the bin/ folder tether is in). Or TETHER_HUB_WEB_ROOT.",
            ),
            Opt::value(
                "session-grace",
                "duration",
                "How long a device stays held for a member who went away before anyone else can use it, such as 90s or 10m (default 5m, from 10s to 24h); one value for every Mac of the fleet. Or TETHER_HUB_SESSION_GRACE.",
            ),
            Opt::value(
                "load-limit",
                "percent|off",
                "Above this share of processor or memory use a Mac of the fleet hands out no free device (default 80, 1 to 99, or off); one value for the fleet. Or TETHER_HUB_LOAD_LIMIT.",
            ),
            Opt::value(
                "agent-devices",
                "count|auto",
                "How many devices agents may keep started on one Mac, an Android emulator counting as two (default auto: each Mac takes half its memory in GB, 1 to 8). Or TETHER_HUB_AGENT_DEVICES.",
            ),
            Opt::value(
                "lease-default",
                "duration",
                "How long an agent's booking lasts when its client names no length, 30s to lease-max (default: the client must say). Or TETHER_HUB_LEASE_DEFAULT; also a setting.",
            ),
            Opt::value(
                "lease-max",
                "duration",
                "The longest an agent may book a device and renew it, 1m to 12h (default 1h). A Mac's own cap still lowers it. Or TETHER_HUB_LEASE_MAX; also a setting.",
            ),
            Opt::value(
                "lease-idle",
                "duration",
                "How long an agent's hold may sit without a request before the device is let go, 30s to 1h (default 5m). Or TETHER_HUB_LEASE_IDLE; also a setting.",
            ),
            Opt::value(
                "queue-per-mac",
                "count",
                "How many requests wait for devices of one Mac, 1 to 256 (default 32). Or TETHER_HUB_QUEUE_PER_MAC; also a setting.",
            ),
            Opt::value(
                "queue-per-account",
                "count",
                "How many requests one account has waiting on one Mac, 1 to 64 (default 4). Or TETHER_HUB_QUEUE_PER_ACCOUNT; also a setting.",
            ),
            Opt::value(
                "devices-per-account",
                "count|off",
                "How many devices one account's tokens hold at once over all Macs, 1 to 256 or off (default off). Or TETHER_HUB_DEVICES_PER_ACCOUNT; also a setting.",
            ),
            Opt::value(
                "ios-devices-per-account",
                "count|off",
                "How many iOS and iPadOS devices one account may hold at once across all Macs, 1 to 256 or off (default off). Or TETHER_HUB_IOS_DEVICES_PER_ACCOUNT; also a setting.",
            ),
            Opt::value(
                "android-devices-per-account",
                "count|off",
                "How many Android devices one account may hold at once across all Macs, 1 to 256 or off (default off). Or TETHER_HUB_ANDROID_DEVICES_PER_ACCOUNT; also a setting.",
            ),
            Opt::value(
                "booking-records",
                "duration",
                "How long an ended booking and its id are remembered, 1h to 24h (default 1h). Or TETHER_HUB_BOOKING_RECORDS; also a setting.",
            ),
            Opt::value(
                "booking-records-max",
                "count",
                "The ended bookings remembered at once, and the booking records of one hour beside which a run can still be closed, 1000 to 100000 (default 16384). Or TETHER_HUB_BOOKING_RECORDS_MAX; also a setting.",
            ),
            Opt::value(
                "inspection-release-wait",
                "duration",
                "How long the hub waits for a Mac to say it has let an inspected device go, 1s to 1m (default 10s). Or TETHER_HUB_INSPECTION_RELEASE_WAIT; also a setting.",
            ),
            Opt::value(
                "removed-devices",
                "duration|off",
                "How long a device that left stays listed as recently removed, 1m to 24h or off (default 1h). Or TETHER_HUB_REMOVED_DEVICES; also a setting.",
            ),
            Opt::value(
                "component-installs",
                "off|administrators|bookings",
                "Who may have this hub ask its Macs to install or remove iOS runtimes and Android images (default off). Each Mac also decides for itself. Or TETHER_HUB_COMPONENT_INSTALLS; also a setting.",
            ),
            Opt::value(
                "component-ios",
                "any|none|list",
                "The iOS versions Macs may be asked to install, such as 18,26.0 (default any). Or TETHER_HUB_COMPONENT_IOS; also a setting.",
            ),
            Opt::value(
                "component-android",
                "any|none|list",
                "The Android API levels Macs may be asked to install, such as 34,35:google_apis (default any). Or TETHER_HUB_COMPONENT_ANDROID; also a setting.",
            ),
            Opt::value(
                "recording-limit",
                "MiB",
                "The size at which the page is told to save a browser recording, 64 to 2048 (default 512). Or TETHER_HUB_RECORDING_LIMIT; also a setting.",
            ),
            Opt::value(
                "host-reply-wait",
                "duration",
                "How long a request passed on to a Mac's page may take, 5s to 2m (default 30s). Or TETHER_HUB_HOST_REPLY_WAIT; also a setting.",
            ),
            Opt::value(
                "queue-wait",
                "duration|off",
                "How long a booking or connection that names no wait waits for a busy device, 1s to 1h or off (default off). Or TETHER_HUB_QUEUE_WAIT; also a setting.",
            ),
            Opt::value(
                "queue-wait-max",
                "duration",
                "The longest wait a caller may ask for, 1s to 1h (default 5m). Or TETHER_HUB_QUEUE_WAIT_MAX; also a setting.",
            ),
            Opt::value(
                "routing",
                "list|warm",
                "Which of several devices a request gets when it does not say (default list). Or TETHER_HUB_ROUTING; also a setting.",
            ),
            Opt::value(
                "load-history",
                "days",
                "Days of each Mac's load samples to keep, 1 to 365 (default 30). Or TETHER_HUB_LOAD_HISTORY; also a setting.",
            ),
            Opt::value(
                "host-retention",
                "days",
                "Days after which a Mac nobody saw leaves the list and has to join again, 1d to 400d, or off (default off). Or TETHER_HUB_HOST_RETENTION; also a setting.",
            ),
            Opt::value(
                "build-unpacked-max",
                "size",
                "What an uploaded archive may unpack to, 1MiB to 20GiB (default the build size limit). Or TETHER_HUB_BUILD_UNPACKED_MAX; also a setting.",
            ),
            Opt::value(
                "min-free-disk",
                "size",
                "What an upload must leave free on the hub's disk, 0 to 1TiB (default 64MiB). Or TETHER_HUB_MIN_FREE_DISK; also a setting.",
            ),
            Opt::value(
                "admission-command",
                "path|list|off",
                "Your own program that decides on each new claim: its absolute path, or a JSON list of the path and its arguments (docs/fleet-admission.md). Default off. Also a setting; no variable.",
            ),
            Opt::value(
                "admission-timeout",
                "duration",
                "How long that program may take, 1s to 1m (default 5s). Or TETHER_HUB_ADMISSION_TIMEOUT; also a setting.",
            ),
            Opt::value(
                "agents-only-macs",
                "on|off",
                "Give agents devices only on Macs that serve agents alone (default off). Or TETHER_HUB_AGENTS_ONLY_MACS; also a setting.",
            ),
            Opt::value(
                "admin-tokens",
                "on|off",
                "Let administrators make tokens that see and end holds, pause Macs and revoke tokens from another computer (default off). Or TETHER_HUB_ADMIN_TOKENS; also a setting.",
            ),
            Opt::value(
                "cli-logins",
                "on|off",
                "Let members sign in a command line on the fleet page, for tether-fleet login --browser (default on). Or TETHER_HUB_CLI_LOGINS; also a setting.",
            ),
            Opt::value(
                "web-administration",
                "on|off",
                "Let administrators change this hub's settings, alerts, launch defaults, pools and sign-in links on the fleet page, and add and update Macs there (default on). Or TETHER_HUB_WEB_ADMINISTRATION; also a setting.",
            ),
            Opt::value("request", "file.json", "With admission test: the request to run the program with."),
            Opt::value(
                "state-dir",
                "path",
                "The hub's state folder (default $XDG_STATE_HOME/tether-hub, else ~/.local/state/tether-hub). Or TETHER_HUB_STATE_DIR.",
            ),
            Opt::value(
                "lines",
                "n",
                "For logs or events, show 1 to 512 recent events (default 100).",
            ),
            Opt::value(
                "since",
                "when",
                "For logs or events, start this long ago, such as 10m, 2h or 3d, or at a time in whole seconds since 1970. For usage, how long ago (default 7d).",
            ),
            Opt::value(
                "after",
                "cursor",
                "For logs or events, continue after a cursor from --json on the same running hub.",
            ),
            Opt::flag(
                "follow",
                "For logs or events, keep reading until interrupted or the hub stops.",
            ),
            Opt::flag(
                "staging",
                "With access issue: try the whole request with the authority's test server. Nothing is kept or selected.",
            ),
            Opt::value(
                "config",
                "path",
                "With access issue, renew or publish-address: the DNS settings file, instead of naming it without an option.",
            ),
            Opt::value(
                "address",
                "ip",
                "With access publish-address: the address to publish when --https names none.",
            ),
            Opt::flag(
                "allow-shared-range",
                "With access publish-address: also publish an address in 100.64.0.0/10, which some overlay networks use.",
            ),
            Opt::flag(
                "public",
                "With access publish-address: also publish a public address.",
            ),
            Opt::flag(
                "dry-run",
                "With access publish-address: read the DNS records and say what would change. With component remove: say what each Mac would do.",
            ),
            Opt::flag(
                "remove",
                "With access publish-address: delete the record this hub wrote.",
            ),
            Opt::flag(
                "yes",
                "With access publish-address: publish without asking. With component remove: remove it. With release or token revoke: go on with more than one. With init: ask nothing that has a default, and go ahead.",
            ),
            Opt::value("event", "name", "For logs or events, show only this event (hub.started, booking.granted, ...)."),
            Opt::value("host", "mac", "For logs or events, show only the events of this Mac, by name or ID. With component: a Mac to ask (repeat for several). With release: end the holds on this Mac."),
            Opt::flag("all-hosts", "With component: ask every Mac of the fleet."),
            Opt::flag("all", "With release: end every hold. With host update: every machine of the fleet, one after the other."),
            Opt::value("version", "x.y.z", "With host update: the version (default: the hub's own). Never newer than the hub."),
            Opt::flag("now", "With host update: do not wait for agents. The restart ends their holds."),
            Opt::flag("detach", "With host update: start it and return. tether hub status says how far it is."),
            Opt::value("token", "id", "With release: end the holds of this token, by its ID from token list."),
            Opt::value("run", "run", "With release: end the holds of this run."),
            Opt::value("reason", "text", "With release: why, for the holders and the event history (up to 200 characters)."),
            Opt::value("unused-for", "duration", "With token revoke: the tokens nobody used for this long, such as 90d."),
            Opt::value("person", "id", "With token revoke: this person's tokens. With token create: whose token it is, if there are several administrators."),
            Opt::flag("admin", "With token create: a token for tether-fleet admin. Needs the setting admin-tokens."),
            Opt::value("days", "count", "With token create: how many days the token works: 1 to 90 with --admin, 1 to 365 with --kind. A --kind token made without it does not expire."),
            Opt::value("kind", "view|build|device", "With token create: a token that views the fleet, writes builds or controls virtual devices. On the hub's own computer only."),
            Opt::value("for", "id or address", "With token create --kind: the person the token belongs to, whose role limits what it may do."),
            Opt::value("pool", "name", "With token create --kind device: say which Macs of this name in device-pools.json need the token's ID. This does not change that file."),
            Opt::value("set", "tag,tag", "With device tag: the tags the device has from the hub, beside those of its Mac (up to 16, or none)."),
            Opt::flag("clear", "With device tag: take the hub's tags off the device."),
            Opt::value("platform", "ios|android", "With component list: only this platform."),
            Opt::value("tag", "tag", "With component: the kind of Android image: default, google_apis, google_apis_playstore, aosp_atd or google_atd."),
            Opt::value("timeout", "duration", "With component install: how long each Mac may take, waiting included, 5m to 6h (default 20m). Otherwise seconds to wait for Tether's answer."),
            Opt::flag("csv", "For logs, events or usage, print comma-separated values instead of text."),
            Opt::value("by", "mac|member|token|model|pool|platform|outcome", "For usage, group the figures this way (default mac)."),
            Opt::value("event-days", "days", "Days of hub events to keep, 1 to 365 (default 30). Or TETHER_HUB_EVENT_DAYS."),
            Opt::value("usage-days", "days", "Days of usage figures to keep, 1 to 400 (default 90). Or TETHER_HUB_USAGE_DAYS."),
            Opt::value("log-level", "error|warn|info|debug", "How much the hub writes to standard error (default info). Or TETHER_HUB_LOG_LEVEL."),
        ],
        max_positionals: 32,
        notes: "\
The same commands as the tether-hub server program, with the same options and environment
variables (docs/fleet-hub.md lists them):

  serve           Run the hub until Control-C.
  init            Set up a hub: ask for the address people open, how the hub is reached there
                  and the first administrator, show the plan, then write the settings and
                  create the administrator. --service installs the service as well. Every
                  setting is an option here too. Without a terminal it needs --admin-email,
                  --admin-password-file and --yes. Stopped halfway, it continues when run again.
  admin init      Create the first administrator and switch from shared links to accounts.
  health          Exit 0 if the hub on --listen answers, 1 if not.
  config          The hub's settings file in the state folder: list [--json], get <key>,
                  set <key> <value>, unset <key>, check, path. The booking limits (lease-max,
                  lease-idle, queue-per-mac …) apply to a running hub within a second; the
                  rest after it restarts. Every setting is also an option and a TETHER_HUB_
                  variable, which win over the file.
  admission test  Run the admission-command once with --request <file.json> and print its
                  decision, without booking anything (docs/fleet-admission.md).
  status          The Macs: connected or not, processor and memory use, free devices, when
                  last seen, and each connected Mac's devices. Asks the hub running with
                  --state-dir, on this machine only; with none running, says so and prints
                  what the folder knows. --json prints the same as one JSON object.
  logs            Recent operational events on this machine (also: events). Reads up to 512
                  entries from the hub's history, kept across restarts. Use --json and pass
                  its cursor to --after to resume in order. --follow prints new pages until
                  interrupted. --event and --host filter, --csv prints a spreadsheet.
  usage           Bookings, device time, refusals and queue and connect times since --since
                  (default 7d), grouped --by mac, member, token, model, pool, platform or outcome.
  component list|install|remove   iOS runtimes and Android images on the Macs of the running
                  hub: install ios <version> or android <level> with --host <mac> (repeat) or
                  --all-hosts, and --timeout from 5m to 6h (20m without it). Waits for every Mac
                  and exits 0 only when each one has it. The hub's component-installs setting
                  and each Mac's own option must both allow it (docs/fleet-macs.md).
  launch-defaults check|list   Whether launch-defaults.json in the state folder is valid, or
                  what a launch of each app on a held device gets from it, without the values.
  alerts list     The destinations in alerts.json: name, type, host and alerts, never the URL.
  alerts check    Check alerts.json and its secret files, without sending anything.
  alerts test <destination>   Send a test alert there now.
  access import <chain.pem> <key.pem> [<ca.pem>]   Check a certificate for --public-origin.
                  Use absolute paths. Use replace to rotate, status to inspect the
                  current certificate or rollback to restore the last working one.
                  Rollback pauses DNS renewals until access resume.
  access dns-check <settings.json>    Validate local DNS-01 settings offline for --public-origin.
  access issue|renew <settings.json>  Request or renew with lego 5 and the chosen DNS provider.
  access issue --staging <settings.json>   Try the whole request with a test authority. Nothing
                  is kept, and the certificate can never be selected.
  access publish-address <settings.json>   Point the public origin's name at the hub's --https
                  address, or at --address, in public DNS. It changes only a record this hub
                  wrote. --dry-run shows the change; --remove takes the record away.
  access tunnel-check <settings.json> Check the SSH tunnel's settings offline for --public-origin.
  host add <name>     Add a Mac and print its token, once. host list, host remove <name>.
  host drain-agents <name>   Pause new agent and inspection grants. Use host resume-agents to resume.
  host update <name>… or --all   Update one machine at a time, up to the hub's version. On a Mac
                  with a Homebrew or npm installation, allow it with tether serve --hub-updates.
                  For workers, including Linux and WSL 2 user services, set hub_updates to true in
                  the workers file. Name any worker to update its whole machine. Each machine
                  pauses new holds, waits for agents and goes back to its previous version if the
                  new one does not answer. The hub stops at the first failed update.
  invite add <name>   Add an invite and print its join link, once. invite list, invite remove.

serve --join runs the hub and joins this Mac to it in one command. The first time, it adds this
Mac to the hub and keeps its token in the state folder, in a file only you can read; the next
run uses the same one. It prints the hub's address and, while the hub has no invites, makes one
and prints its join link once. Other Macs join with tether serve --hub. Control-C stops this
Mac's link first and the hub last, so members see the Mac leave first. --json prints the same as
JSON lines (hub_serving, hub_this_mac, hub_invite, then tether serve's events, and hub_closed).
With --join, --port, --allow, --device-set, --android-only, --boot-avd, --browser-network-capture,
--browser-microphone, --allow-display-sleep, --real-devices, --demo and --detached mean what they mean for tether
serve, and --mac-state-dir is tether serve's --state-dir: --state-dir is the hub's. While it is
joined, this Mac does not sleep when idle, and neither does its display unless
--allow-display-sleep is given. Real iPhones, iPads and Android devices connected to this Mac
are left out unless --real-devices is given.",
        example: "tether hub init --join --service
  tether hub serve --join
  tether hub logs --lines 20
  tether hub usage --since 7d --by member
  tether hub invite add \"Design team\"
  tether hub host add \"Studio Mac\"
  tether hub component install ios 26.0 --all-hosts
  tether hub status
  tether hub serve --listen 127.0.0.1:48640 --public-origin https://fleet.example.com",
        build: hub,
    },
    Cmd {
        name: "remote",
        group: Group::Control,
        summary: "Open browser pairing or manage browsers connected to tether serve.",
        usage: "browser [--network] [--tailscale] [--allow-host <name>]… [--tunnel | --public-origin <url>] | clients | disconnect <id> | disconnect --all | rotate [--json]",
        options: &[
            Opt::flag("all", "With disconnect, revoke all browser pairings, including offline browsers."),
            Opt::flag(
                "network",
                "Also serve the page over HTTPS on this Mac's local network, until Tether quits.",
            ),
            Opt::flag(
                "tailscale",
                "Also let machines on this Mac's Tailscale tailnet open the page over HTTPS and connect the iPhone app, until Tether quits.",
            ),
            Opt::value(
                "allow-host",
                "name",
                "Let a proxy on this Mac (a tailnet name, a reverse proxy) reach the page under this name until Tether quits (repeat or separate with commas).",
            ),
            Opt::flag(
                "tunnel",
                "Expose the browser page through a cloudflared quick tunnel until Control-C.",
            ),
            Opt::value(
                "public-origin",
                "url",
                "Use an existing HTTPS reverse proxy at this origin (adds its host to --allow-host and prints its pairing link).",
            ),
        ],
        max_positionals: 2,
        notes: "On tether serve, clients lists connected browsers. Disconnect revokes saved access and closes every tab for the selected browser. Rotate replaces the link and keeps existing pairings. To block a browser that still has the link, rotate first and then disconnect it. For unattended changes pass --allow manage_browser_clients to tether serve. Remote browser turns remote control and browser access on until Tether quits when they are off (Settings ▸ Remote does not change), opens a pairing code and prints the link on this Mac with the code in it, an SSH forward to open it from another machine, the HTTPS links and certificate fingerprint with --network, the tailnet links (the MagicDNS name first) with --tailscale, or why there are none, the code and when it expires. --tunnel starts cloudflared on this Mac, allows its temporary trycloudflare.com host for this run, prints the public pairing link and holds the tunnel open until Control-C. --public-origin allows an existing HTTPS reverse proxy's host and prints its pairing link without starting cloudflared. With tether serve the link is reusable until the server stops or five attempts fail. Mac app codes last 60 minutes by default and pair one browser. In the app, running the command again while it has time left prints the same code, and it is refused (exit 1) while another pairing code, such as one for the iPhone app, is open. The person at the Mac approves every time, unless `tether headless` runs with --allow start_browser_pairing; the command waits and exits 4 if they decline. --json prints the same data as one object (code, expires_at, expires_in_seconds, attempts_left, links.local, links.network, links.tailnet, public_url, port, ssh_forward, certificate_fingerprint, network_problem, tailnet_problem, allowed_hosts). Never starts Tether: it exits 3 when Tether is not running, and 1 when the page cannot be served, for example when another program has its port.",
        example: "tether remote clients
  tether remote disconnect <id>
  tether remote disconnect --all
  tether remote rotate
  tether remote browser
  tether remote browser --network --json
  tether remote browser --tailscale
  tether remote browser --tunnel
  tether remote browser --public-origin https://sim.example.com
  tether remote browser --allow-host mac.example.ts.net",
        build: remote,
    },
    Cmd {
        name: "tools",
        group: Group::Control,
        summary: "List the tools this Tether offers, or show one with its arguments.",
        usage: "[<tool>]",
        options: &[],
        max_positionals: 1,
        notes: "With a tool name it prints that tool's full description and every argument: its type, whether it is required, what it means and the values it allows; these are the keys for `tether call`. With --json, the full tool list (or the one tool) with every argument schema.",
        example: "tether tools\n  tether tools list_apps",
        build: tools,
    },
    Cmd {
        name: "call",
        group: Group::Control,
        summary: "Call any tool by name, with key=value arguments or JSON.",
        usage: "<tool> [key=value …] [--args '<json>']",
        options: &[
            Opt::value(
                "args",
                "json",
                "Arguments as a JSON object; \"-\" reads it from stdin. key=value words override it.",
            ),
            OUTPUT,
        ],
        max_positionals: usize::MAX,
        notes: "Values are typed by the tool's schema: label=123 stays text for a text argument, x=12 is a number. Images in the result are saved to files.",
        example: "tether call tap label=\"Sign In\"\n  tether call batch --args '{\"steps\":[{\"tool\":\"tap\",\"arguments\":{\"label\":\"Sign In\"}}]}'",
        build: call,
    },
    Cmd {
        name: "settings",
        group: Group::Control,
        summary: "List the Tether settings an agent may read, or change one.",
        usage: "[list] | set <key> <value>",
        options: &[],
        max_positionals: 3,
        notes: "list shows each setting this Tether has (key, title, Settings pane, value, accepted values and a line about it), and names the settings only the person changes. set asks the person at the Mac to approve, naming the setting, the old value and the new one; the command waits for the answer and exits 4 if they decline. Only harmless settings can be changed, and the change reaches the running app at once. Safety, Automation, remote access, the MCP switch, login item, command-line tool and updates are refused, with the pane where the person changes them. The standalone host (tether serve) has only slim_simulators and recording_format, kept in its state folder, and asks in its terminal.",
        example: "tether settings\n  tether settings set appearance dark\n  tether settings set slim_simulators off",
        build: settings,
    },
    Cmd {
        name: "diagnostics",
        group: Group::Control,
        summary: "Write Tether's scrubbed diagnostics zip to a folder; print its path.",
        usage: "[--output <folder>]",
        options: &[Opt::value(
            "output",
            "folder",
            "The folder to write into (created when missing). Default: the Downloads folder.",
        )
        .short('o')],
        max_positionals: 0,
        notes: "The same file as Help ▸ Export Diagnostics…: names, the user name, the home folder, serial numbers and device identifiers are removed. It needs no approval, opens no window or Finder, and sends nothing anywhere; the person attaches it to a bug report themselves. It needs Tether.app: the standalone host does not offer it.",
        example: "tether diagnostics\n  tether diagnostics --output ./reports",
        build: diagnostics,
    },
    Cmd {
        name: "unlock",
        group: Group::Control,
        summary: "Unlock an iPhone or iPad with its passcode, saved on this Mac or typed here.",
        usage: "--device <device> [--enter | --remember | --remember-without-touch-id | --status | --forget]",
        options: &[
            Opt::flag(
                "enter",
                "Type the passcode in this terminal, hidden, instead of using a saved one.",
            ),
            Opt::flag(
                "remember",
                "Type it here and, once it unlocked the device, save it on this Mac behind Touch ID.",
            ),
            Opt::flag(
                "remember-without-touch-id",
                "Type it here and, once it unlocked the device, save it on this Mac without Touch ID.",
            ),
            Opt::flag(
                "status",
                "Say whether the device is locked and how its passcode is saved.",
            ),
            Opt::flag("forget", "Remove the saved passcode from this Mac."),
        ],
        max_positionals: 0,
        notes: "Without an option it uses the saved passcode: one saved with Touch ID after a fingerprint at this Mac, one saved without it after a yes each time, unless Settings let agents use it. With none saved, it asks the person at the Mac to unlock the device, or for the passcode in this terminal when nobody is there. The passcode can have any length up to 128 and contain letters, is sent once and is never an argument: there is no option that takes one. It is typed only at a terminal on this Mac, never through a URL or a hub.",
        example: "tether unlock --device 'Test iPhone'\n  tether unlock --device 'Test iPhone' --remember",
        build: unlock,
    },
    Cmd {
        name: "ask",
        group: Group::Control,
        summary: "Hand over to the person for something only they can do, and wait.",
        usage: "<message> [--reason <why>]",
        options: &[Opt::value(
            "reason",
            "why",
            "authentication, device-locked or other. Default other.",
        )],
        max_positionals: usize::MAX,
        notes: "For Face ID, a passcode, signing in, a purchase or a captcha. Tether shows the message beside the device and the command waits until the person says they are done; raise --timeout if that may take more than five minutes. It needs Tether's window: the standalone host has no one watching and refuses.",
        example: "tether ask \"Sign in with the test account, then press Done\" --reason authentication",
        build: ask,
    },
    Cmd {
        name: "review",
        group: Group::Control,
        summary: "Request a visual screen review, read saved reviews, or resolve notes.",
        usage: "request <message> | list [--open] [--limit <n>] | show [<id>|latest] [--no-images] | resolve <id> <note> <summary> [--needs-user] [--no-after] | save [--note <text>] [--kind <bug|change|question>]",
        options: &[
            Opt::flag("open", "Only reviews with open or needs-user notes (list)."),
            Opt::value("limit", "count", "Maximum reviews to list. Default 20."),
            Opt::flag("no-images", "Omit inline screenshots and crops (show)."),
            Opt::flag("needs-user", "Mark the note as waiting for the user (resolve)."),
            Opt::flag("no-after", "Do not capture an after-screenshot crop (resolve)."),
            Opt::value("note", "text", "Note text to save on the current screen (save)."),
            Opt::value("kind", "kind", "bug, change or question. Default change (save)."),
            Opt::value("title", "title", "Screen title (save)."),
            Opt::value("prompt", "text", "Prompt context (save)."),
            Opt::value("request", "id", "Pending request_review id to answer (save)."),
            Opt::flag("approved", "Approve the screen with no notes (save)."),
            Opt::flag("declined", "Decline a pending review request (save)."),
        ],
        max_positionals: usize::MAX,
        notes: "request opens Tether's review mode on the device and waits until the person approves or sends annotated notes. list and show inspect saved reviews (with @e… refs, marked screenshots and per-note crops). resolve checks the original device's holder before capturing a shared region again. Use --no-after to update only the note.",
        example: "tether review request \"Check the booking screen\"\n  tether review list --open\n  tether review show latest\n  tether review resolve r1 1 \"Added price to Reserve button\"",
        build: review,
    },
    // Devices
    Cmd {
        name: "devices",
        group: Group::Devices,
        summary: "List devices, select one in Tether's window, remove one from the list, or unpair a real one.",
        usage: "[list [--booted] | select [<device>] | remove <device> | unpair <device>]",
        options: &[Opt::flag("booted", "Only devices that are running.")],
        max_positionals: 2,
        notes: "select shows the device in Tether's sidebar; every other command works whether or not the window shows it. remove takes a simulator or emulator off the list without deleting it (Settings ▸ Simulators ▸ Removed Devices puts it back); real devices cannot be removed. unpair makes this Mac stop trusting a real iPhone or iPad (using it again needs a cable and Trust on the device); it always asks the person in Tether's window, even with --allow all, so use it only when they ask. It needs the device named, and refuses simulators, emulators and devices that are not paired.",
        example: "tether devices --booted\n  tether devices select \"iPhone 17\"\n  tether devices remove \"iPad Air (old)\"\n  tether devices unpair \"Work iPhone\"",
        build: devices,
    },
    Cmd {
        name: "control",
        group: Group::Devices,
        summary: "Let Tether control a real iPhone or iPad, or stop it.",
        usage: "on <device> [--team <id>] [--bundle-prefix <prefix>] | off <device>",
        options: &[
            Opt::value(
                "team",
                "id",
                "The Apple developer team ID to sign the test runner with; optional when the device takes live input. Default: the one used last, else TETHER_DEVELOPMENT_TEAM.",
            ),
            Opt::value(
                "bundle-prefix",
                "prefix",
                "The start of the test runner's bundle identifier, when the team cannot use Tether's own (such as com.example).",
            ),
        ],
        max_positionals: 2,
        notes: "A real device mirrors with nothing installed; touches, typing, buttons and reading the screen need control set up. on lets Tether control the named device only: touches, keys and buttons go to it live over its own input service, which installs nothing and needs no team. Supported devices also provide describe_ui over live accessibility. With a team, on then builds Tether's test runner, signs it with the team and installs it on the device in the background, for a fallback UI tree, the foreground app and arbitrary text input. You can add it later with --team. Where the input service cannot be reached, on builds the runner, installs it and starts it before it returns, and needs a team (the first build takes a few minutes; raise --timeout if it needs more than five). The device must be connected, unlocked and in Developer Mode. It asks the person every time, even with --allow all. off forgets the choice and uninstalls the runner if it is there; the mirror keeps working. For the standalone host (tether serve), which remembers the choice in its state folder; in Tether.app, choose Set Up Control… on the device instead.",
        example: "tether control on \"Test iPhone\" --team ABCDE12345\n  tether control off \"Test iPhone\"",
        build: control,
    },
    Cmd {
        name: "boot",
        group: Group::Devices,
        summary: "Boot a device and wait until it is ready.",
        usage: "<device> [--cold]",
        options: &[Opt::flag(
            "cold",
            "Android emulators: start without the state saved when it last shut down.",
        )],
        max_positionals: 1,
        notes: "",
        example: "tether boot \"iPhone 17\"",
        build: boot,
    },
    Cmd {
        name: "shutdown",
        group: Group::Devices,
        summary: "Shut a device down, or every simulator and emulator that Tether started.",
        usage: "<device> | --all [--yes | --include-held]",
        options: &[
            Opt::flag("all", "List the running simulators and emulators that this Tether started, ask, and shut them down."),
            Opt::flag("yes", "With --all: do not ask."),
            Opt::flag("include-held", "With --all: end the sessions on devices in use and shut those down too. Always asks."),
        ],
        max_positionals: 1,
        notes: "--all leaves alone what somebody uses and what something else started, such as Xcode or a Tether that has quit since, and names both. It works on the Mac itself, not over --url.",
        example: "tether shutdown \"iPhone 17\"",
        build: shutdown,
    },
    Cmd {
        name: "restart",
        group: Group::Devices,
        summary: "Restart a running simulator or emulator and wait until it is ready.",
        usage: "<device> [--slim | --full]",
        options: &[
            Opt::flag("slim", "Apple simulators: start it slim, without the background services testing rarely needs."),
            Opt::flag("full", "Apple simulators: start it with every service."),
        ],
        max_positionals: 1,
        notes: "Everything running on the device closes; installed apps and their data stay. A simulator starts again the way it ran (slim or full) unless --slim or --full says otherwise; `tether sim-info` says whether a slim start is offered. An Android emulator starts without its saved state. Real devices cannot be restarted.",
        example: "tether restart \"iPhone 17\"",
        build: restart,
    },
    Cmd {
        name: "erase",
        group: Group::Devices,
        summary: "Erase all content and settings of a simulator or emulator.",
        usage: "<device>",
        options: &[],
        max_positionals: 1,
        notes: "Every app and all the data on the device are removed, which cannot be undone, so Tether asks its person every time, even with --allow all. A running device is shut down, erased and started again; a shut-down one stays shut down. Real devices are refused.",
        example: "tether erase \"Scratch iPhone\"",
        build: erase,
    },
    Cmd {
        name: "release",
        group: Group::Devices,
        summary: "End the agents' session on a device and start cleanup.",
        usage: "<device>",
        options: &[],
        max_positionals: 1,
        notes: "Only where Tether keeps one person per device: on a Mac joined to a fleet hub, or `tether serve --device-sessions`. There a command on a free device keeps it for the agents (every agent and `tether` command counts as one) until you release it or none uses it for the grace period, and a command on a device a person holds is refused. A simulator the agents' commands started is shut down; one that was already running is left running. A recording, network capture or rolling frame buffer the agents left running on the device stops when it is released, taken over or left alone for the grace period (the movie stays on the Mac). That includes one whose start was cancelled, and a network capture that `tether network start` found already on.",
        example: "tether release \"iPhone 17\"",
        build: release,
    },
    Cmd {
        name: "sim-create",
        group: Group::Devices,
        summary: "Create a simulator without booting it; print its id.",
        usage: "<name> --model <device type> [--os <version>]",
        options: &[
            Opt::value(
                "model",
                "device type",
                "A device type name such as \"iPhone 17 Pro\", or its identifier.",
            ),
            Opt::value(
                "os",
                "version",
                "The runtime, for example 26.3. Default: the newest that supports the model.",
            ),
        ],
        max_positionals: 1,
        notes: "`tether boot` starts the new simulator; `tether sim-models` lists the device types and OS versions there are.",
        example: "tether sim-create \"Checkout flow\" --model \"iPhone 17 Pro\" --os 26.3",
        build: create_simulator,
    },
    Cmd {
        name: "sim-rename",
        group: Group::Devices,
        summary: "Change the name a simulator or an Android emulator is listed under.",
        usage: "<device> <new name>",
        options: &[],
        max_positionals: 2,
        notes: "Its id stays, so commands that name it by id keep working; it may be running or shut down. With --device or TETHER_DEVICE, give only the new name. A real device is refused: its name is set on the device.",
        example: "tether sim-rename \"iPhone 17\" \"Checkout flow\"",
        build: |p| simulator_with_name(p, "rename_simulator"),
    },
    Cmd {
        name: "sim-clone",
        group: Group::Devices,
        summary: "Copy a shut-down Apple simulator with its apps, data and settings.",
        usage: "<device> <name>",
        options: &[],
        max_positionals: 2,
        notes: "The copy gets a new id in the same device set and stays shut down until you start it with `tether boot`. With --device or TETHER_DEVICE, give only the copy's name. For Android, use `tether emulator duplicate`.",
        example: "tether sim-clone \"iPhone 17\" \"Checkout flow\"",
        build: |p| simulator_with_name(p, "clone_simulator"),
    },
    Cmd {
        name: "sim-erase",
        group: Group::Devices,
        summary: "Erase all content and settings on a shut-down Apple simulator.",
        usage: "<device>",
        options: &[],
        max_positionals: 1,
        notes: "The simulator keeps its name and id. Erasing cannot be undone. Tether asks for approval every time and exits 4 if you decline. For Android, use `tether emulator wipe`.",
        example: "tether sim-erase \"Checkout flow\"",
        build: erase_simulator,
    },
    Cmd {
        name: "sim-delete",
        group: Group::Devices,
        summary: "Delete a simulator or an Android emulator and everything in it (asks you in Tether first).",
        usage: "<device>",
        options: &[],
        max_positionals: 1,
        notes: "Tether asks the person at the Mac to approve and names the simulator or emulator; the command waits for the answer. Exits 4 if they decline. A real device is refused, and a running simulator or emulator is shut down first. A temporary simulator that this connection made (`tether simulator run`, or create_simulator with temporary) is deleted without asking.",
        example: "tether sim-delete \"Checkout flow\"",
        build: delete_simulator,
    },
    Cmd {
        name: "sim-models",
        group: Group::Devices,
        summary: "List the simulator device types sim-create can make, with the OS versions that run each.",
        usage: "",
        options: &[],
        max_positionals: 0,
        notes: "Grouped by platform, newest OS first. A device type no installed runtime runs is left out. --json gives the ids, which sim-create takes as --model and --os too.",
        example: "tether sim-models\n  tether sim-models --json",
        build: simulator_models,
    },
    Cmd {
        name: "sim-cache",
        group: Group::Devices,
        summary: "List the simulator runtimes and whether each has a shared cache, or build one.",
        usage: "[list] [--json] | build <runtime | device>",
        options: &[],
        max_positionals: 2,
        notes: "Without a shared cache, every process in a simulator loads its own copy of the system libraries, so the simulator uses several times the memory and starts more slowly. build builds it for a runtime (a runtime id, a version such as 26.3, or a name such as \"iOS 26.3\"), or for the runtime of a simulator you name: once per runtime for this macOS version, a few minutes and about 4 GB. Tether asks the person first. It waits up to 30 minutes unless --timeout says otherwise; a second build of the same runtime waits for the first. Running simulators use the cache after `tether restart`.",
        example: "tether sim-cache\n  tether sim-cache build \"iOS 26.3\"\n  tether sim-cache build \"iPhone 17\"",
        build: simulator_cache,
    },
    Cmd {
        name: "sim-info",
        group: Group::Devices,
        summary: "Show how a simulator runs: slim or full, its runtime and that runtime's shared cache.",
        usage: "[<device>] [--json]",
        options: &[],
        max_positionals: 1,
        notes: "shared cache is present, missing (`tether sim-cache build` builds it) or restart needed (built after the simulator started; `tether restart` makes it use it).",
        example: "tether sim-info \"iPhone 17\"\n  tether sim-info --json",
        build: simulator_info,
    },
    Cmd {
        name: "simulator",
        group: Group::Devices,
        summary: "Run a command on a temporary simulator that is deleted afterwards.",
        usage: "run [--model <device type>] [--os <version>] [--name <name>] [--keep] -- <command> [arguments…]",
        options: &[
            Opt::value(
                "model",
                "device type",
                "A device type name such as \"iPad (A16)\", or its identifier. Default: iPhone 17 Pro.",
            ),
            Opt::value(
                "os",
                "version",
                "The runtime, for example 26.3. Default: the newest that supports the model.",
            ),
            Opt::value(
                "name",
                "name",
                "The simulator's name, as `tether devices` shows it. Default: tether-run-<process id>.",
            ),
            Opt::flag(
                "keep",
                "Keep the simulator after the command: it is not temporary, and its id is printed last.",
            ),
        ],
        max_positionals: 1,
        notes: "run makes a simulator, boots it, runs the command with TETHER_DEVICE set to its id, deletes the simulator when the command ends and exits with the command's status. The `tether` commands the command runs read TETHER_DEVICE when no device is given, so they reach this simulator. Control-C and SIGTERM reach the command, and the simulator is still deleted. This command keeps its connection to Tether open for the whole run, and Tether deletes a temporary simulator when that connection closes, so a killed command does not leave one behind, and neither does a Tether that quits. Several runs at once each get a simulator of their own. If Tether itself fails before the command starts (the simulator cannot be made or booted), the exit code is Tether's (see `tether --help`). The command is what follows `--`.",
        example: "tether simulator run -- xcodebuild test -scheme App -destination \"id=$TETHER_DEVICE\"\n  tether simulator run --model \"iPad (A16)\" --os 26.3 -- ./ui-tests.sh",
        build: simulator,
    },
    Cmd {
        name: "language",
        group: Group::Devices,
        summary: "Change the device's language and region (a simulator or an Android emulator).",
        usage: "<language | locale> [--region <code>]",
        options: steps::LANGUAGE_OPTIONS,
        max_positionals: 1,
        notes: "A language (fr, de, zh-Hans) or a locale (fr_FR, pt-BR); a part you leave out stays as it is. The whole device changes: the home screen restarts and apps launched afterwards use it, while an app already running keeps its language until `tether launch --restart`. `tether call get_device_settings` shows the current language and region; set the old ones again when you are done. To try one language for one launch of one app, use the launch tool's language option through `tether call launch_app` instead. Real iPhones and iPads cannot be changed.",
        example: "tether language fr_FR\n  tether language de --region AT\n  tether language --region JP",
        build: |p| shared(steps::language(p)),
    },
    // Screen
    Cmd {
        name: "mirror",
        group: Group::Screen,
        summary: "Start, stop or reconnect a device's mirror in Tether's window.",
        usage: "start|stop|reconnect [<device>]",
        options: &[],
        max_positionals: 2,
        notes: "The mirror is for watching; screenshots, taps and every other command work without it. stop leaves the device running. reconnect opens a fresh connection for a mirror that froze, as Reconnect in Tether's toolbar does.",
        example: "tether mirror reconnect \"iPhone 17\"",
        build: mirror,
    },
    Cmd {
        name: "device-settings",
        group: Group::Devices,
        summary: "Read a device's appearance, accessibility, battery and network settings, or change one.",
        usage: "[get] | set <setting> <value>",
        options: &[],
        max_positionals: 3,
        notes: "get lists every setting the device has, with the value to give set. set takes appearance, text-size, increase-contrast, reduce-motion, reduce-transparency, show-borders, voice-over, slow-animations, color-filter, liquid-glass, volume, posture, hinge-angle, on an Android device airplane-mode (on takes it off the network, and stays on through a restart), and on an Android emulator battery-level, charger, battery-status, battery-health, network-speed, network-latency, cellular-data, cellular-voice and signal-strength. `tether tools set_device_setting` lists the values each accepts; a device without a setting refuses it.",
        example: "tether device-settings\n  tether device-settings set appearance dark\n  tether device-settings set text-size accessibility-large",
        build: device_settings,
    },
    Cmd {
        name: "location",
        group: Group::Devices,
        summary: "Set the location a device reports, play a route, or go back to the real one.",
        usage: "set <latitude> <longitude> | clear | route <lat,lon> <lat,lon>…",
        options: steps::LOCATION_OPTIONS,
        max_positionals: usize::MAX,
        notes: "Simulators and Android emulators. set also takes the two numbers as one word, 51.5,-0.12. route moves from point to point and returns at once; clear stops it.",
        example: "tether location set 51.5007 -0.1246\n  tether location route 37.3349,-122.009 37.3317,-122.0301 --speed 1.4\n  tether location clear",
        build: |p| shared(steps::location(p)),
    },
    Cmd {
        name: "status-bar",
        group: Group::Devices,
        summary: "Override what the status bar shows, for screenshots, or show the real one again.",
        usage: "clean | set <options> | clear",
        options: steps::STATUS_BAR_OPTIONS,
        max_positionals: 1,
        notes: "clean shows 9:41 with full signal and battery, and any option replaces that part of it. set shows exactly the options given and the real value for the rest. clear removes every override. Simulators and Android devices.",
        example: "tether status-bar clean\n  tether status-bar set --time 12:00 --battery-level 40\n  tether status-bar clear",
        build: |p| shared(steps::status_bar(p)),
    },
    Cmd {
        name: "keychain",
        group: Group::Devices,
        summary: "Empty a simulator's keychain (asks you in Tether first).",
        usage: "reset",
        options: &[],
        max_positionals: 1,
        notes: "Every app on the simulator loses the passwords and tokens it saved. It cannot be undone, so it is asked about every time.",
        example: "tether keychain reset",
        build: |p| shared(steps::keychain(p)),
    },
    Cmd {
        name: "biometric",
        group: Group::Devices,
        summary: "Simulate Face ID or Touch ID on an iOS simulator.",
        usage: "<face-id|touch-id> <enroll|unenroll|match|nonmatch>",
        options: &[],
        max_positionals: 2,
        notes: "",
        example: "tether biometric face-id match",
        build: |p| shared(steps::biometric(p)),
    },
    Cmd {
        name: "radio",
        group: Group::Devices,
        summary: "Change Android connectivity. A wireless device may disconnect.",
        usage: "<wifi|bluetooth|airplane|mobile-data> <on|off>",
        options: &[],
        max_positionals: 2,
        notes: "",
        example: "tether radio wifi on",
        build: radio,
    },
    Cmd {
        name: "timezone",
        group: Group::Devices,
        summary: "Set the time zone on an iOS simulator or Android.",
        usage: "<IANA zone|reset>",
        options: &[],
        max_positionals: 1,
        notes: "",
        example: "tether timezone Asia/Singapore",
        build: |p| shared(steps::timezone(p)),
    },
    Cmd {
        name: "contacts",
        group: Group::Devices,
        summary: "Read, import or erase simulator contacts.",
        usage: "list | import <file> | clear",
        options: &[],
        max_positionals: 2,
        notes: "",
        example: "tether contacts list",
        build: contacts,
    },
    Cmd {
        name: "photos",
        group: Group::Devices,
        summary: "Clear a simulator’s photo library after confirmation.",
        usage: "clear",
        options: &[],
        max_positionals: 1,
        notes: "",
        example: "tether photos clear",
        build: |p| {
            if positional(p, 0, "clear")? != "clear" {
                return Err("use photos clear".into());
            }
            plan("clear_photos", Map::new())
        },
    },
    Cmd {
        name: "notifications",
        group: Group::Devices,
        summary: "List or clear one app’s delivered notifications on a simulator.",
        usage: "<list|clear> <bundle id>",
        options: &[],
        max_positionals: 2,
        notes: "",
        example: "tether notifications list com.example.app",
        build: notifications,
    },
    Cmd {
        name: "media-feed",
        group: Group::Devices,
        summary: "Feed an iOS simulator app separate cameras or a microphone recording.",
        usage: "([--back file] [--front file] | --audio file) [--bundle-id id] | --stop",
        options: &[
            Opt::value("front", "file", "Front camera image or video."),
            Opt::value("back", "file", "Back camera image or video."),
            Opt::value("audio", "file", "PCM WAV file for microphone input."),
            Opt::value("bundle-id", "id", "Launch this app with the feed."),
            Opt::flag("stop", "Stop all simulated inputs."),
        ],
        max_positionals: 0,
        notes: "",
        example: "tether media-feed --back street.mp4 --front portrait.mp4",
        build: media_feed,
    },
    Cmd {
        name: "split-view",
        group: Group::Devices,
        summary: "Read or arrange tiled apps on supported iPads and iPhone Duo.",
        usage: "<status|left|right|swap|full-left|full-right|home-left|home-right|pin|unpin>",
        options: &[],
        max_positionals: 1,
        notes: "",
        example: "tether split-view left",
        build: |p| {
            let action = positional(p, 0, "action")?.replace('-', "_");
            plan("split_view", Map::from_iter([("action".into(), json!(action))]))
        },
    },
    Cmd {
        name: "incoming-call",
        group: Group::Devices,
        summary: "Ring an Android emulator with a phone call, or end it.",
        usage: "[ring] <number> | end <number>",
        options: &[],
        max_positionals: 2,
        notes: "Android emulators only. The number is the caller: digits, with an optional + in front.",
        example: "tether incoming-call +15555550100\n  tether incoming-call end +15555550100",
        build: |p| shared(steps::incoming_call(p)),
    },
    Cmd {
        name: "sms",
        group: Group::Devices,
        summary: "Send an SMS to an Android emulator.",
        usage: "<number> <text>",
        options: &[],
        max_positionals: usize::MAX,
        notes: "Android emulators only. The number is the sender.",
        example: "tether sms +15555550100 \"Your code is 123456\"",
        build: |p| shared(steps::sms(p)),
    },
    Cmd {
        name: "emulator",
        group: Group::Devices,
        summary: "Change, copy or wipe a stopped Android emulator.",
        usage: "edit [<device>] | duplicate [<device>] <name> | wipe [<device>]",
        options: EMULATOR_OPTIONS,
        max_positionals: 3,
        notes: "  edit       Change the name, memory, cores or how it boots, for its next start. With no
             option it prints the current values.
  duplicate  Copy it, with its data, under a new name.
  wipe       Erase everything on it (asks you in Tether first, every time).

The emulator must be stopped. Without <device>, --device or $TETHER_DEVICE names it.",
        example: "tether emulator edit \"Pixel 9\" --memory 4096 --boot cold\n  tether emulator duplicate \"Pixel 9\" \"Pixel 9 clean\"\n  tether emulator wipe \"Pixel 9 clean\"",
        build: emulator,
    },
    Cmd {
        name: "snapshots",
        group: Group::Devices,
        summary: "List, save, load or delete a running Android emulator's snapshots.",
        usage: "[list] | save <name> | load <name> | delete <name>",
        options: &[],
        max_positionals: usize::MAX,
        notes: "  list    The snapshots, newest first (the default).
  save    Save the emulator's whole state under a new name.
  load    Put the emulator back in a snapshot's state (asks you first, every time).
  delete  Delete a snapshot for good (asks you first, every time).

A name is 1 to 64 letters, digits, spaces and - _ . , ( ) ' +; load and delete also take an id.",
        example: "tether snapshots save Logged in\n  tether snapshots --device \"Pixel 9\"\n  tether snapshots load Logged in",
        build: snapshots,
    },
    Cmd {
        name: "screenshot",
        group: Group::Screen,
        summary: "Save a screenshot; print the file's path.",
        usage: "[-o file.png]",
        options: &[
            OUTPUT,
            Opt::flag("native", "Every device pixel, not one pixel per point."),
            Opt::value(
                "format",
                "png|jpeg",
                "Image format. Default png, or jpeg for a .jpg name.",
            ),
        ],
        max_positionals: 0,
        notes: "Without -o the file is tether-screenshot-<date>-<time>.png in the current folder.",
        example: "tether screenshot -o home.png",
        build: screenshot,
    },
    Cmd {
        name: "watch",
        group: Group::Screen,
        summary: "Show and control the device's live screen in this terminal.",
        usage: "[--fps <count>] [--native] [--view-only]",
        options: &[
            Opt::value(
                "fps",
                "count",
                "Ask for at most this many frames a second, 1 to 30. Default 10.",
            ),
            Opt::flag(
                "native",
                "Start from every device pixel, not one per point; no frame is larger than the terminal shows it.",
            ),
            Opt::flag(
                "force",
                "Do not ask the terminal whether it shows Kitty graphics.",
            ),
            Opt::flag(
                "view-only",
                "Only show the screen: no toolbar, no device list, and no clicks or keys reach the device.",
            ),
        ],
        max_positionals: 0,
        notes: "The screen is drawn inside its device, under a toolbar of the device's buttons, each with a key (? lists them). A click taps, a held click long-presses, a dragged click swipes (or drags, when held first), the right button long-presses and the wheel scrolls where the pointer is; Control-wheel pinches, and dragging up from just below the screen goes Home. The Keyboard button (k) types into the device until Control-] gives the keys back. Record (r) records the screen; z and Z zoom, 0 fits, and the arrows or an Option-drag move a zoomed screen. Devices (d) opens the device list: Return watches the selected device (offering to start a shut-down one), / filters, Space starts, shuts down, renames or deletes it. Inspector (I) opens the inspector on the right: 1 to 9 or [ and ] choose a tab, and the last row lists the tab's keys; Info says what the device is and how the view runs, and c there copies the identifier through the terminal (OSC 52). Apps lists the installed apps: Return launches one, Space offers Terminate, Download, Uninstall and Install, and a dragged .app, .ipa or .apk installs it. Reports follows the system log (Space pauses, v sets the level, p the process, / finds) and lists crash, hang and diagnostic reports, Return opening one at its exception and crashed thread. Network records requests through the capture proxy, or reads the App Metrics a Debug app logs: s starts and stops, / finds, Return opens a request, y copies it as cURL, x saves a HAR file and n sets Network Conditions. Build & Run takes a project's path (p, or a paste): m chooses the scheme, b builds, installs and launches, s stops, and Build History is below. Accessibility audits the screen (r), lists what it finds, and in its VoiceOver section (< and >) steps through the elements with the arrows, Return tapping the one outlined. Tab moves the keys between the list, the screen and the inspector. Without --device it shows the one booted device, or opens on the list. These are ordinary tool calls, approvals included; a question from Tether is asked in the last row. q, Esc or Control-C quits. It needs a person at a terminal with the Kitty graphics protocol, such as Ghostty, kitty or WezTerm.",
        example: "tether watch --fps 15",
        build: watch,
    },
    Cmd {
        name: "elements",
        group: Group::Screen,
        summary: "Describe the UI on screen, with optional element refs.",
        usage: "[--interactive] [--refs [--all]] [--reading-order]",
        options: &[
            Opt::flag(
                "interactive",
                "Only elements you can act on, as a flat list.",
            ),
            Opt::flag("refs", "Give elements short refs such as @e2 for gestures."),
            Opt::flag(
                "all",
                "With --refs, include elements outside the visible area.",
            ),
            Opt::flag(
                "reading-order",
                "List what VoiceOver or TalkBack would read, in order, with where its double tap lands.",
            ),
        ],
        max_positionals: 0,
        notes: "Refs belong to the device. Use them before the screen changes. --reading-order takes neither --refs nor --interactive.",
        example: "tether elements --refs",
        build: elements,
    },
    Cmd {
        name: "settle",
        group: Group::Screen,
        summary: "Wait for a quiet UI and show changes since the last ref snapshot or settle.",
        usage: "[--timeout <ms>] [--json]",
        options: &[SETTLE_TIMEOUT],
        max_positionals: 0,
        notes: "Added elements carry refs for gestures. If the wait times out, the result shows changes through the last read.",
        example: "tether settle --timeout 1500",
        build: settle,
    },
    Cmd {
        name: "record",
        group: Group::Screen,
        summary: "Start or stop recording the screen to a movie.",
        usage: "start [--path movie.mov] [--index] | stop | status | frame | diff | changes",
        options: &[
            Opt::value(
                "path",
                "file",
                "Where to write the movie (.mov or .mp4). Default: Tether's recordings folder.",
            ),
            Opt::flag("index", "Save a frame and input index beside the movie."),
        ],
        max_positionals: 1,
        notes: "stop prints where the movie is. frame, diff and changes inspect saved movies offline. Run tether record <action> --help for their flags.",
        example: "tether record start && tether tap \"Play\" && tether record stop",
        build: record,
    },
    Cmd {
        name: "buffer",
        group: Group::Screen,
        summary: "Capture and inspect recent device frames on demand.",
        usage: "start | stop | status | list | frame | dump",
        options: &[
            Opt::value("seconds", "seconds", "Retention window (start)."),
            Opt::value("fps", "frames", "Samples per second (start)."),
            Opt::value("max-long-edge", "pixels", "Maximum JPEG edge (start)."),
            Opt::value("quality", "quality", "JPEG quality, 0.1 to 0.95 (start)."),
            Opt::value("max-bytes", "bytes", "JPEG byte budget (start)."),
            Opt::value(
                "from",
                "ms",
                "Older boundary in milliseconds ago (list, dump).",
            ),
            Opt::value(
                "to",
                "ms",
                "Newer boundary in milliseconds ago (list, dump).",
            ),
            Opt::flag("changed-only", "Only include changed samples (list)."),
            Opt::value("index", "id", "JPEG frame ID from list (frame)."),
            Opt::value("at", "ms", "Milliseconds ago, defaults to 0 (frame)."),
            Opt::value("output", "path", "Write the JPEG to this file (frame)."),
            Opt::value("dir", "path", "Write the export in this directory (dump)."),
        ],
        max_positionals: 1,
        notes: "Sampling begins with start and stop releases the retained history.",
        example: "tether buffer start --seconds 15\n  tether buffer list --changed-only\n  tether buffer frame --at 500 --output frame.jpg",
        build: buffer,
    },
    Cmd {
        name: "webviews",
        group: Group::Screen,
        summary: "List the web views a simulator can inspect, or open one in the Web Inspector.",
        usage: "[open [<id>]]",
        options: &[PAGE],
        max_positionals: 2,
        notes: "Alone, prints each page's id, kind, title and URL, grouped by app. The id goes to --page of the other web commands. An empty list says why: an app's web view is inspectable only when the app sets isInspectable = true. open <id> shows the person that page in Tether's Web Inspector window (Elements, Console, Network…), or brings the window forward, and prints its title; it needs Tether's window, so not with a headless Tether. Simulators only.",
        example: "tether webviews\n  tether webviews open PID:7/1",
        build: webviews,
    },
    Cmd {
        name: "web-element",
        group: Group::Screen,
        summary: "Find an element in a web view by CSS selector or point and print where to tap it.",
        usage: "(<selector> | --x <x> --y <y>) [--page <id>]",
        options: &[PAGE, X, Y],
        max_positionals: usize::MAX,
        notes: "Prints the element's tag, attributes, text, its rectangle in the page, how many elements match and the point to tap in the device's points; pass that point to `tether tap --x --y`. An element out of view says so; scroll first. With --x and --y (device points) it reports the element drawn there and a selector that finds it again. Simulators only.",
        example: "tether web-element \"#checkout\"\n  tether web-element --x 200 --y 400 --page com.example.app",
        build: web_element,
    },
    Cmd {
        name: "web-html",
        group: Group::Screen,
        summary: "Print the HTML of an element in a web view, or of the whole page.",
        usage: "[<selector>] [--page <id>] [--max <characters>]",
        options: &[
            PAGE,
            Opt::value(
                "max",
                "characters",
                "Cut the HTML to this many characters. Default 20000; a note says when it was cut.",
            ),
        ],
        max_positionals: usize::MAX,
        notes: "Without a selector it prints the document. Simulators only.",
        example: "tether web-html \"form#login\"\n  tether web-html --page Safari --max 5000",
        build: web_html,
    },
    Cmd {
        name: "web-console",
        group: Group::Screen,
        summary: "Print the messages a web view's page logged to its console.",
        usage: "[--page <id>] [--limit <n>]",
        options: &[
            PAGE,
            Opt::value(
                "limit",
                "n",
                "Show at most this many of the newest messages. Default 100.",
            ),
        ],
        max_positionals: 0,
        notes: "Oldest first. The page replays what it logged before Tether attached, up to its own limit. Simulators only.",
        example: "tether web-console --limit 20",
        build: web_console,
    },
    Cmd {
        name: "web-eval",
        group: Group::Screen,
        summary: "Run JavaScript in a web view and print the result (asks you in Tether first).",
        usage: "<expression> [--page <id>]",
        options: &[PAGE],
        max_positionals: usize::MAX,
        notes: "Tether asks first, in its window: script in a page runs as whoever is signed in there and can read its cookies and storage. Prints the value as JSON, or the error the script threw. Simulators only.",
        example: "tether web-eval \"document.title\"\n  tether web-eval \"JSON.stringify(localStorage)\" --page Safari",
        build: web_eval,
    },
    // Touch and keys
    Cmd {
        name: "save-screenshot",
        group: Group::Screen,
        summary: "Keep a full-resolution screenshot on the Mac running Tether; print its path.",
        usage: "[<file.png|folder>]",
        options: &[],
        max_positionals: 1,
        notes: "Without a path the file goes to Pictures/Tether. To get the image where this command runs, use `tether screenshot -o`.",
        example: "tether save-screenshot\n  tether save-screenshot ~/Desktop/home.png",
        build: save_screenshot,
    },
    Cmd {
        name: "audit",
        group: Group::Screen,
        summary: "Check the screen for accessibility problems.",
        usage: "[<label> | --id <identifier>] [--area x,y,w,h]",
        options: &[
            Opt::value("id", "identifier", "Only the element with this identifier."),
            Opt::value(
                "area",
                "x,y,w,h",
                "Only this part of the screen, in points.",
            ),
            Opt::flag("no-contrast", "Skip the contrast check."),
            Opt::flag(
                "largest-text",
                "Also look at the screen at the largest text size, then put the size back.",
            ),
        ],
        max_positionals: 1,
        notes: "It reports missing or code-like labels, small touch targets, low contrast and, with --largest-text, layout that breaks.",
        example: "tether audit\n  tether audit --largest-text",
        build: audit,
    },
    Cmd {
        name: "views",
        group: Group::Screen,
        summary: "See and change an app's UIKit view hierarchy.",
        usage: "[status] | tree | attributes <id> | image [<id>…] | find | modify <id> <attribute> <value>",
        options: VIEWS_OPTIONS,
        max_positionals: usize::MAX,
        notes: "  status      Which running apps can be inspected (they embed LookinServer in Debug builds).
  tree        The views as indented text, each with its id, class and frame.
  attributes  Everything about one view, and which attributes modify can change.
  image       A picture of the screen or of views (-o saves it).
  find        Views by class, text, accessibility name or view controller.
  modify      Change one attribute while the app runs (asks you in Tether first). A rectangle
              or point is JSON, such as '{\"x\":0,\"y\":0,\"width\":100,\"height\":44}'.

Ids are the numbers tree prints; leave out the # in a shell, where it starts a comment.",
        example: "tether views tree --depth 4\n  tether views attributes 42\n  tether views modify 42 hidden true",
        build: views,
    },
    Cmd {
        name: "tap",
        group: Group::Touch,
        summary: "Tap an element or a point.",
        usage: "(@eN | <label> | --id <id> | --x <x> --y <y>) [--settle [--timeout <ms>]]",
        options: &[ID, ELEMENT_ROLE, ELEMENT_STATE, X, Y, SETTLE_FLAG, GESTURE_TIMEOUT],
        max_positionals: 1,
        notes: "Prefer a label or identifier to coordinates. A label matches ignoring case, then as a part of the name.",
        example: "tether tap @e2 --settle\n  tether tap \"Sign In\"",
        build: tap,
    },
    Cmd {
        name: "double-tap",
        group: Group::Touch,
        summary: "Double-tap an element or a point.",
        usage: "(@eN | <label> | --id <id> | --x <x> --y <y>) [--settle [--timeout <ms>]]",
        options: &[ID, ELEMENT_ROLE, ELEMENT_STATE, X, Y, SETTLE_FLAG, GESTURE_TIMEOUT],
        max_positionals: 1,
        notes: "",
        example: "tether double-tap --x 200 --y 400",
        build: double_tap,
    },
    Cmd {
        name: "long-press",
        group: Group::Touch,
        summary: "Press and hold an element or a point.",
        usage: "(@eN | <label> | --id <id> | --x <x> --y <y>) [--duration <ms>] [--settle [--timeout <ms>]]",
        options: &[
            ID, ELEMENT_ROLE, ELEMENT_STATE,
            X,
            Y,
            Opt::value("duration", "ms", "How long to hold. Default 800."),
            SETTLE_FLAG,
            GESTURE_TIMEOUT,
        ],
        max_positionals: 1,
        notes: "",
        example: "tether long-press \"Photos\" --duration 1200",
        build: long_press,
    },
    Cmd {
        name: "swipe",
        group: Group::Touch,
        summary: "Drag one finger from one point to another, or along a path.",
        usage: "--from <x,y> --to <x,y> | --path \"x,y x,y …\"",
        options: &[
            FROM,
            TO,
            PATH,
            Opt::value("duration", "ms", "How long the swipe takes. Default 300."),
        ],
        max_positionals: 0,
        notes: "",
        example: "tether swipe --from 200,600 --to 200,200",
        build: swipe,
    },
    Cmd {
        name: "drag",
        group: Group::Touch,
        summary: "Press, hold, move and release: drag and drop, reordering.",
        usage: "<from> <to> | --from <x,y> --to <x,y> | --path \"x,y x,y …\"",
        options: &[
            FROM,
            TO,
            PATH,
            Opt::value(
                "hold",
                "ms",
                "How long to hold before moving. Default 600; 0 moves at once.",
            ),
            DURATION_MS,
        ],
        max_positionals: 2,
        notes: "An element can be a label, @eN, a quoted #identifier, or a JSON selector.",
        example: "tether drag @e1 @e2\n  tether drag --from 60,300 --to 60,500",
        build: drag,
    },
    Cmd {
        name: "scroll",
        group: Group::Touch,
        summary: "Scroll so more content comes into view.",
        usage: "<up|down|left|right> [--stop-before-lift] [--distance <0-1>] [--inside <container>] [--until <target> [--max-passes <n>]]",
        options: &[
            Opt::value("inside", "container", "Scroll inside a label, @eN, quoted #identifier or JSON selector."),
            Opt::value("until", "target", "Stop when this element is visible. Accepts the same selectors as --inside."),
            Opt::value("max-passes", "n", "Bound the number of drags from 1 to 50. Default 10."),
            Opt::value(
                "distance",
                "fraction",
                "Fraction of the screen or container to scroll, 0 to 1. Default 0.5.",
            ),
            Opt::flag("stop-before-lift", "Pause at the end to reduce gliding when supported."),
        ],
        max_positionals: 1,
        notes: "The direction is where the content moves into view: down reveals content further down.",
        example: "tether scroll down --inside '#inbox' --until Archive",
        build: scroll,
    },
    Cmd {
        name: "pinch",
        group: Group::Touch,
        summary: "Pinch to zoom: scale above 1 zooms in, below 1 zooms out.",
        usage: "<scale | in | out> [--x <x> --y <y>]",
        options: &[X, Y, DURATION_MS],
        max_positionals: 1,
        notes: "`in` is 2, `out` is 0.5. The centre defaults to the middle of the screen.",
        example: "tether pinch 2 --x 200 --y 400",
        build: pinch,
    },
    Cmd {
        name: "gesture",
        group: Group::Touch,
        summary: "Move two fingers together or play a timed path with one or two fingers.",
        usage: "<rotate|pan|transform|tap|swipe|path> [options]",
        options: &[
            X,
            Y,
            Opt::value("radius", "points", "Initial distance from the centre to each finger. Defaults to at most 40."),
            Opt::value("degrees", "degrees", "Rotation for rotate or transform. Positive turns clockwise."),
            Opt::value("scale", "factor", "Scale for transform, from 0.1 to 10."),
            Opt::value("dx", "points", "Horizontal travel for pan or transform. Positive moves right."),
            Opt::value("dy", "points", "Vertical travel for pan or transform. Positive moves down."),
            Opt::value("from", "x,y", "Starting centre for swipe."),
            Opt::value("to", "x,y", "Ending centre for swipe."),
            DURATION_MS,
            Opt::value("samples", "samples", "For path, space-separated ms:x,y or ms:x,y:x,y entries, or a JSON array of {at_ms,points} objects."),
        ],
        max_positionals: 1,
        notes: "Use upright display points. The centre defaults to the middle of the screen. Duration is 1 to 60000 ms. Paths take 2 to 1024 samples starting at 0 ms, with increasing times and the same finger order throughout.",
        example: "tether gesture rotate --degrees 90\n  tether gesture pan --dy -100\n  tether gesture transform --degrees -45 --scale 1.5 --dx 20\n  tether gesture tap --x 125 --y 300\n  tether gesture swipe --from 200,600 --to 200,200\n  tether gesture path --samples '0:100,200:200,200 150:90,220:210,180 400:80,230:220,170'",
        build: gesture,
    },
    Cmd {
        name: "type",
        group: Group::Touch,
        summary: "Type text into the field that has keyboard focus.",
        usage: "<text> [--layout <us|fr|de|gb>] [--clear] [--submit]",
        options: &[
            Opt::value(
                "layout",
                "name",
                "Send hardware keystrokes for the device's active Apple keyboard layout (us, French, German or British). This does not switch layouts.",
            ),
            Opt::flag(
                "clear",
                "Empty the focused field first (select all, then delete).",
            ),
            SUBMIT,
        ],
        max_positionals: usize::MAX,
        notes: "Several words are typed with spaces between them. Put -- before text that starts with a dash. To empty the focused field without typing, pass an empty text: tether type --clear \"\".",
        example: "tether type \"hello@example.com\" --submit\n  tether type --clear \"new name\"\n  tether type --layout fr \"Café à Paris\"",
        build: type_text,
    },
    Cmd {
        name: "alert",
        group: Group::Touch,
        summary: "Show the permission prompt or alert on screen, or answer it.",
        usage: "[<accept|dismiss|role|label>]",
        options: &[],
        max_positionals: usize::MAX,
        notes: "Without an action it prints the prompt: its kind, buttons and whether only the person holding the device can answer it. With one it taps that button: accept, dismiss, a button role such as allowOnce, or a button's label (several words are one label). A prompt for the person (Face ID, passcode, Apple Account, purchase) is never answered.",
        example: "tether alert\n  tether alert accept\n  tether alert \"Don't Save\"",
        build: alert,
    },
    Cmd {
        name: "press",
        group: Group::Touch,
        summary: "Press a hardware button, or hold it.",
        usage: "<home|lock|volume-up|volume-down|siri|app-switcher|side|action> [--hold <ms>]",
        options: &[Opt::value(
            "hold",
            "ms",
            "Hold the button this long before releasing it (1 to 10000).",
        )],
        max_positionals: 3,
        notes: "On Apple Watch, home presses the Digital Crown, side opens Control Center (hold about 2000 ms for the power-off sheet) and action is the Ultra's Action button. On an iPhone or iPad simulator a volume button moves the simulator's own volume by one sixteenth; `tether call set_device_setting setting=volume value=0` mutes it in one step, leaving the Mac's volume alone.",
        example: "tether press home\n  tether press side --hold 2000",
        build: press,
    },
    Cmd {
        name: "rotate",
        group: Group::Touch,
        summary: "Turn a simulator or an Android emulator.",
        usage: "<portrait|landscape-left|landscape-right|portrait-upside-down|left|right>",
        options: &[],
        max_positionals: 2,
        notes: "left and right turn a quarter from where the device is. It prints the orientation the device ended in. Real devices cannot be turned from here.",
        example: "tether rotate landscape-left\n  tether rotate right",
        build: rotate,
    },
    Cmd {
        name: "fold",
        group: Group::Touch,
        summary: "Set a posture, a hinge angle or a sequence of timed hinge angles.",
        usage: "<closed|half-open|open|degrees> | --keyframes 'ms:degrees …'",
        options: &[Opt::value(
            "keyframes",
            "targets",
            "2 to 32 space-separated ms:degrees targets or a JSON array of {at_ms,angle} objects. Start at 0 ms and increase up to 60000 ms. Each fold waits for the previous one to finish.",
        )],
        max_positionals: 1,
        notes: "closed lights the cover display, half-open and open (180°) the inner one; a number sets the hinge from 0 (closed) to 180 (flat). It waits for the display to change and prints the posture, the hinge angle and the display in use; coordinates for touches are on that display. `tether device-settings` reads them without changing anything. Works on foldable Android emulators (dual-display and sub-region) and iPhone Duo simulators (Xcode 27+); non-foldable devices refuse it.",
        example: "tether fold open\n  tether fold 90\n  tether fold --keyframes '0:0 1000:90 2000:180'",
        build: fold,
    },
    Cmd {
        name: "back",
        group: Group::Touch,
        summary: "Go back one screen.",
        usage: "",
        options: &[],
        max_positionals: 0,
        notes: "Android: the Back key. Apple TV: the Menu button. iPhone and iPad: the navigation bar's back button when the accessibility tree shows one, otherwise a swipe in from the left edge. It says which it did.",
        example: "tether back",
        build: back,
    },
    Cmd {
        name: "hide-keyboard",
        group: Group::Touch,
        summary: "Dismiss the on-screen keyboard.",
        usage: "",
        options: &[],
        max_positionals: 0,
        notes: "It says whether a keyboard was showing. On an iPhone or iPad it taps the keyboard's Hide keyboard, Done or return key, and leaves a keyboard whose only key is Go, Search, Send or Next up, because those submit.",
        example: "tether hide-keyboard",
        build: hide_keyboard,
    },
    Cmd {
        name: "toggle-keyboard",
        group: Group::Touch,
        summary: "Show or hide a simulator's on-screen keyboard.",
        usage: "",
        options: &[],
        max_positionals: 0,
        notes: "For iPhone and iPad simulators, which may treat the Mac's keyboard as attached and keep the on-screen one away. A keyboard appears only while a text field has the focus, and the result says whether one is showing.",
        example: "tether toggle-keyboard",
        build: toggle_keyboard,
    },
    Cmd {
        name: "crown",
        group: Group::Touch,
        summary: "Turn an Apple Watch's Digital Crown.",
        usage: "<amount> [--ms <ms>]",
        options: &[Opt::value(
            "ms",
            "ms",
            "How long the turn takes, in milliseconds. Default 300.",
        )],
        max_positionals: 1,
        notes: "Positive moves a list toward its end, negative back. 100 units scroll watchOS Settings about three rows.",
        example: "tether crown 100\n  tether crown -50 --ms 600",
        build: crown,
    },
    Cmd {
        name: "system",
        group: Group::Touch,
        summary: "Open Control Center, Notification Center or Spotlight; shake; ring/silent; fingerprint.",
        usage: "<control-center|notification-center|spotlight|shake|toggle-mute|touch-fingerprint> [--finger <n>]",
        options: &[Opt::value(
            "finger",
            "n",
            "touch-fingerprint: which finger, 1 to 10. Default 1.",
        )],
        max_positionals: 3,
        notes: "",
        example: "tether system control-center",
        build: system,
    },
    Cmd {
        name: "key",
        group: Group::Touch,
        summary: "Press a keyboard key, with modifiers held.",
        usage: "<key> [--modifiers <list>]",
        options: &[Opt::value(
            "modifiers",
            "list",
            "Modifiers to hold, comma-separated: shift, control, option, command.",
        )
        .short('m')],
        max_positionals: 1,
        notes: "Keys: return, escape, tab, space, delete, up, down, left, right, home, end, pageup, pagedown or one character. `command+a` is the same as `a --modifiers command`.",
        example: "tether key return\n  tether key command+a",
        build: key,
    },
    Cmd {
        name: "key-sequence",
        group: Group::Touch,
        summary: "Press a sequence of keys and shortcuts in order.",
        usage: "<key> [<key> ...]",
        options: &[],
        max_positionals: keyboard::MAX_SEQUENCE,
        notes: "Give 1 to 200 keys as separate arguments. Use the same key names and shortcuts as tether key. Each key releases its modifiers before the next.",
        example: "tether key-sequence cmd+a delete tab shift+tab return",
        build: key_sequence,
    },
    Cmd {
        name: "assert",
        group: Group::Touch,
        summary: "Check a UI condition immediately and fail if it is false.",
        usage: "<predicate> [<label>] [--id <id>] [--role <role>] [--state <state>] [--value <text>]",
        options: &[ID, ELEMENT_ROLE, ELEMENT_STATE, Opt::value("value", "text", "Match an exact accessibility value.")],
        max_positionals: 2,
        notes: "Use visible, hidden, exists, absent, enabled, disabled, selected, focused, checked or unchecked. All filters must match the same element. Hidden includes absent elements.",
        example: "tether assert enabled Save --role Button",
        build: assert_ui,
    },
    Cmd {
        name: "picker",
        group: Group::Touch,
        summary: "Set and verify an iOS Simulator wheel by its accessible value.",
        usage: "(@eN | <label> | --id <id>) --value <row> [--direction <next|previous>] [--max-steps <n>] [--return-ui]",
        options: &[ID, ELEMENT_ROLE, ELEMENT_STATE, Opt::value("value", "row", "Exact row text or leading integer."), Opt::value("direction", "next|previous", "Search direction for a text row."), Opt::value("max-steps", "n", "Maximum row changes, 1–60. Default 12."), Opt::flag("return-ui", "Return the verified screen with refs.")],
        max_positionals: 1,
        notes: "Pick each wheel separately. Check hour, minute and AM/PM together before saving.",
        example: "tether picker @e2 --value 9 --return-ui",
        build: picker,
    },
    Cmd {
        name: "slider",
        group: Group::Touch,
        summary: "Set and verify a horizontal slider by percentage.",
        usage: "(@eN | <label> | --id <id>) --value <0-100>",
        options: &[ID, ELEMENT_ROLE, ELEMENT_STATE, Opt::value("value", "percent", "Target percentage from 0 to 100.")],
        max_positionals: 1,
        notes: "Requires a readable slider value. Verification allows one percentage point of rounding.",
        example: "tether slider Volume --value 75",
        build: slider,
    },
    Cmd {
        name: "wait-for",
        group: Group::Touch,
        summary: "Wait until an element appears (or disappears), or fail.",
        usage: "[<label>] [--id <id>] [--role <role>] [--state <state>] [--value <text>] [--gone] [--within <seconds>] [--return-ui [--interactive-only]]",
        options: &[
            ID, ELEMENT_STATE,
            Opt::value("value", "text", "Wait for an element holding this value."),
            Opt::value(
                "role",
                "role",
                "Wait for this kind of element, such as Button.",
            ),
            Opt::flag("gone", "Wait for it to disappear instead."),
            Opt::value("within", "seconds", "Give up after this long. Default 5."),
            Opt::flag(
                "return-ui",
                "Also show the screen with refs: the one that met the condition, or the latest when time runs out.",
            ),
            Opt::flag("interactive-only", "With --return-ui, list only controls."),
        ],
        max_positionals: 1,
        notes: "Exits 1 when the element does not show up in time; with --return-ui the output is still the latest screen.",
        example: "tether wait-for \"Welcome\" --within 20",
        build: wait_for,
    },
    Cmd {
        name: "fill",
        group: Group::Touch,
        summary: "Fill several text fields in one go.",
        usage: "<label=text …> [--submit]",
        options: &[
            SUBMIT,
            Opt::flag("no-clear", "Keep what the fields hold; type after it."),
        ],
        max_positionals: usize::MAX,
        notes: "Each field is a label and its text; #identifier=text finds the field by accessibility identifier, and @eN=text by a ref from tether elements --refs.",
        example: "tether fill Email=me@example.com Password=hunter2 --submit",
        build: fill,
    },
    crate::flow::COMMAND,
    // Apps
    Cmd {
        name: "batch",
        group: Group::Touch,
        summary: "Run many tool steps in one call, from a JSON file.",
        usage: "<file.json|->",
        options: &[],
        max_positionals: 1,
        notes: "The file holds a list of steps, each {\"tool\": <name>, \"arguments\": {…}}, or an object with that list as \"steps\". Steps run in order with normal approvals. Use wait_for per action and return_ui on the batch to get the last action’s snapshot. A failed step stops the batch.",
        example: "tether batch steps.json",
        build: batch,
    },
    Cmd {
        name: "steps",
        group: Group::Touch,
        summary: "Run short text commands, one per line, on the screen you see.",
        usage: "<file|-> | --text <commands>",
        options: &[Opt::value(
            "text",
            "commands",
            "The commands themselves, one per line, instead of a file.",
        )],
        max_positionals: 1,
        notes: "Commands: tap <target>, fill <target> \"<text>\", type \"<text>\", back, hide_keyboard, scroll <down|up|left|right> [until <target>], wait <target> [value \"<text>\"] [gone], alert <accept|dismiss|\"label\">, launch \"<app>\". A target is #identifier, @eN or a \"label\". Every line is read before any runs. The run stops when a command leaves the page, or the next tap or fill finds its element missing or disabled; a failed command stops it. Prints a line per command, what any page the run came to and left showed, and the screen it ends on with refs. Repeat --device to run the same commands on 2 to 8 devices at the same time.",
        example: "tether steps --text 'fill #email \"someone@example.com\"\ntap \"Sign In\"'\n  tether steps login.txt\n  tether steps login.txt --device 'Test iPhone' --device 'Test Pixel'",
        build: run_steps,
    },
    Cmd {
        name: "goal",
        group: Group::Touch,
        summary: "Hand a goal in words to a small model that drives the device toward it.",
        usage: "<goal> [--app <app>] [--max-steps <n>] [--save <file>] [--agent <agent>]",
        options: &[
            Opt::value("app", "app", "Launch this app (bundle id or name) first."),
            Opt::value(
                "max-steps",
                "n",
                "The most replies the model may write, 1 to 40. Default 15.",
            ),
            Opt::value(
                "save",
                "file",
                "Write the commands that reached the goal to this .steps file, for tether steps to run again without the model. Only you can read it; an existing file must be a private regular file of yours (mode 0600).",
            ),
            Opt::value(
                "agent",
                "agent",
                "Whose model to use: claude-code, codex or antigravity. Default TETHER_AGENT, or Claude Code when the command runs inside it.",
            ),
        ],
        max_positionals: usize::MAX,
        notes: "Only when run_goal is turned on in Tether's settings, on the browser page of `tether serve`, or with `tether serve --run-goal`. The model writes the commands of `tether steps` plus done \"<answer>\" and handoff \"<why>\", through the agent's own command-line program and the subscription it is signed in with, so the text of each screen goes to that agent's vendor. Prints the outcome (done, handoff, step_limit, failed, declined, taken or model_error), the answer, the commands that ran and the screen. For actions you already know, `tether steps` is quicker. Raise --timeout for a goal that may take more than five minutes.",
        example: "tether goal \"Sign in as sam@example.com, password lakeside42, and open Trips\" --app com.example.LakesideDemo",
        build: run_goal,
    },
    crate::script::REPLAY,
    Cmd {
        name: "apps",
        group: Group::Apps,
        summary: "List the installed apps with their bundle ids.",
        usage: "[--system] [--running]",
        options: steps::APPS_OPTIONS,
        max_positionals: 0,
        notes: "",
        example: "tether apps\n  tether apps --running",
        build: |p| shared(steps::apps_with_running(p)),
    },
    Cmd {
        name: "launch",
        group: Group::Apps,
        summary: "Launch an app, optionally with launch arguments.",
        usage: "<bundle id> | --name <app name> [--env NAME=VALUE]… [--restart] [-- arguments…]",
        options: &[
            Opt::flag(
                "restart",
                "Quit a running copy first, so the app starts fresh.",
            ),
            Opt::value(
                "name",
                "app name",
                "Launch the app called this on the home screen (case does not matter) instead of giving a bundle id.",
            ),
            Opt::value(
                "env",
                "NAME=VALUE",
                "An environment variable for the app; repeat for several. Simulators only.",
            ),
        ],
        max_positionals: 1,
        notes: "Everything after -- goes to the app as launch arguments.",
        example: "tether launch com.example.Notes --restart -- -ResetData YES\n  tether launch --name Settings\n  tether launch com.example.Notes --env API_URL=http://localhost:8080",
        build: launch,
    },
    Cmd {
        name: "terminate",
        group: Group::Apps,
        summary: "Quit a running app.",
        usage: "<bundle id>",
        options: &[],
        max_positionals: 1,
        notes: "",
        example: "tether terminate com.example.Notes",
        build: terminate,
    },
    Cmd {
        name: "install-pair",
        group: Group::Apps,
        summary: "Check and install an iPhone simulator app and an Android APK on two exact local targets.",
        usage: "<app> <apk> --ios-device <id> --ios-id <bundle> --android-device <id> --android-id <package>",
        options: &[
            Opt::value("ios-device","id","Exact booted iPhone simulator ID."),
            Opt::value("ios-id","bundle","Expected iOS bundle identifier."),
            Opt::value("android-device","id","Exact booted Android emulator ID."),
            Opt::value("android-id","package","Expected Android application ID."),
        ],
        max_positionals: 2,
        notes: "Both builds are checked before either install. Each install uses the host's approval policy. A refusal stops the operation and leaves earlier installs in place.",
        example: "tether install-pair Notes.app notes.apk --ios-device SIM --ios-id com.example.Notes --android-device EMU --android-id com.example.notes",
        build: |_| Ok(Plan::of(Action::InstallPair)),
    },
    Cmd {
        name: "install",
        group: Group::Apps,
        summary: "Install a .app, .ipa or .apk from this Mac (asks you in Tether first).",
        usage: "<path>",
        options: &[],
        max_positionals: 1,
        notes: "Tether asks the person at the Mac to approve; the command waits for the answer. Exits 4 if they decline.",
        example: "tether install build/Notes.app",
        build: install,
    },
    Cmd {
        name: "uninstall",
        group: Group::Apps,
        summary: "Remove an app and its data (asks you in Tether first).",
        usage: "<bundle id>",
        options: &[],
        max_positionals: 1,
        notes: "Tether asks the person at the Mac to approve; the command waits for the answer. Exits 4 if they decline.",
        example: "tether uninstall com.example.Notes",
        build: |p| shared(steps::uninstall(p)),
    },
    Cmd {
        name: "clear-app-data",
        group: Group::Apps,
        summary: "Stop one test app and permanently clear its data without uninstalling it.",
        usage: "<bundle id> --device <id>",
        options: &[],
        max_positionals: 1,
        notes: "Use the exact ID of a booted simulator or emulator. Tether asks for approval every time. Simulator Keychain and shared containers remain intact.",
        example: "tether clear-app-data com.example.Notes --device 00000000-0000-0000-0000-00000000A001",
        build: |parsed| plan("clear_app_data", bundle(parsed)?),
    },
    Cmd {
        name: "open-url",
        group: Group::Apps,
        summary: "Open a URL or deep link on the device (asks you in Tether first).",
        usage: "<url>",
        options: &[],
        max_positionals: 1,
        notes: "Tether asks the person at the Mac to approve; the command waits for the answer. Exits 4 if they decline.",
        example: "tether open-url https://example.com",
        build: open_url,
    },
    Cmd {
        name: "foreground",
        group: Group::Apps,
        summary: "Say which app is in the foreground.",
        usage: "",
        options: &[],
        max_positionals: 0,
        notes: "",
        example: "tether foreground",
        build: |p| shared(steps::foreground(p)),
    },
    Cmd {
        name: "crashes",
        group: Group::Apps,
        summary: "List crash reports, hangs and diagnostics, newest first.",
        usage: "[--kind <kind>] [--app <name>] [--limit <n>] [--wait <seconds>]",
        options: steps::CRASHES_OPTIONS,
        max_positionals: 0,
        notes: "A report can take up to a minute to be written after a crash: right after one, pass --wait.",
        example: "tether crashes --app com.example.Notes\n  tether crashes --app Trailmix --wait 60",
        build: |p| shared(steps::crashes(p)),
    },
    Cmd {
        name: "crash",
        group: Group::Apps,
        summary: "Read one crash report: exception, reason, crashed thread.",
        usage: "<id> | --latest [--app <name>] [--wait <seconds>] [--raw]",
        options: steps::CRASH_OPTIONS,
        max_positionals: 1,
        notes: "Ids come from `tether crashes`. Right after a crash, `tether crash --latest --app <name> --wait 60` reads the report as soon as it is written.",
        example: "tether crash NotesDemo-2026-12-03-101500.ips\n  tether crash --latest --app Trailmix --wait 60",
        build: |p| shared(steps::crash(p)),
    },
    Cmd {
        name: "logs",
        group: Group::Apps,
        summary: "Read recent lines of the device's system log.",
        usage: "[--process <name>] [--subsystem <id>] [--text <text>] [--level <level>] [--last <seconds>] [--limit <n>]",
        options: steps::LOGS_OPTIONS,
        max_positionals: 0,
        notes: "",
        example: "tether logs --process Notes --level error --last 60",
        build: logs,
    },
    Cmd {
        name: "app-data",
        group: Group::Apps,
        summary: "Copy an app's data container to this Mac (asks you in Tether first).",
        usage: "<bundle id> [--to <folder>]",
        options: &[Opt::value(
            "to",
            "folder",
            "Where to put the .xcappdata package. Default ~/Downloads.",
        )],
        max_positionals: 1,
        notes: "Tether asks the person at the Mac to approve; the command waits for the answer. Exits 4 if they decline.",
        example: "tether app-data com.example.Notes --to ./dump",
        build: app_data,
    },
    Cmd {
        name: "app-files",
        group: Group::Apps,
        summary: "List the files and folders in an app's data container.",
        usage: "<bundle id> [folder] [--group <app group>] [--limit <n>] [--sort name|size|modified]",
        options: &[
            Opt::value(
                "group",
                "app group",
                "List this app group's shared container, such as group.com.example.app, instead of the app's own.",
            ),
            Opt::value(
                "limit",
                "n",
                "At most this many entries, 1 to 1000. Default 200.",
            ),
            Opt::value(
                "sort",
                "name|size|modified",
                "name (folders first; the default), size (largest first) or modified (newest first).",
            ),
        ],
        max_positionals: 2,
        notes: "Simulators and Android emulators; on an emulator the app must be debuggable. The folder is relative to the container and cannot leave it.",
        example: "tether app-files com.example.Notes Documents --sort modified",
        build: app_files,
    },
    Cmd {
        name: "app-file-read",
        group: Group::Apps,
        summary: "Read a file from an app's container: text is printed, other files are saved on this Mac.",
        usage: "<bundle id> <path> [--to <path>] [--max-chars <n>] [--group <app group>]",
        options: &[
            Opt::value(
                "to",
                "path",
                "Save the whole file at this path on this Mac (a folder keeps the file's name) instead of reading it.",
            ),
            Opt::value(
                "max-chars",
                "n",
                "At most this many characters of a text file, 1 to 100000. Default 20000.",
            ),
            Opt::value(
                "group",
                "app group",
                "Read from this app group's container instead of the app's own.",
            ),
        ],
        max_positionals: 2,
        notes: "A file that is not text is saved in a folder Tether owns and the result names its path and size.",
        example: "tether app-file-read com.example.Notes Documents/notes.txt\n  tether app-file-read com.example.Notes Library/app.db --to ./app.db",
        build: app_file_read,
    },
    Cmd {
        name: "app-file-write",
        group: Group::Apps,
        summary: "Write a file into an app's container (asks you in Tether first).",
        usage: "<bundle id> <path> (--text <content> | --from <file>) [--group <app group>]",
        options: &[
            Opt::value("text", "content", "The text to write."),
            Opt::value(
                "from",
                "file",
                "A file on this Mac to copy in instead of giving text.",
            ),
            Opt::value(
                "group",
                "app group",
                "Write into this app group's container instead of the app's own.",
            ),
        ],
        max_positionals: 2,
        notes: "Tether asks the person at the Mac to approve; the command waits for the answer. Exits 4 if they decline. A file that is replaced is first copied to a folder on this Mac and the result says where, so it can be put back with --from.",
        example: "tether app-file-write com.example.Notes Documents/seed.json --from ./seed.json\n  tether app-file-write com.example.Notes tmp/flag.txt --text on",
        build: app_file_write,
    },
    Cmd {
        name: "network",
        group: Group::Apps,
        summary: "Record the device's HTTP(S) traffic, read it, and slow the network down.",
        usage: "start | stop | status | requests | request <id> | clear | har | conditions [<preset>]",
        options: NETWORK_OPTIONS,
        max_positionals: 2,
        notes: "\
  start       Start recording through a proxy on this Mac (asks you in Tether first).
              A simulator or Android emulator is routed automatically; a phone needs its
              Wi-Fi proxy set and a certificate trusted, which status explains.
  stop        Stop recording; what was recorded stays until clear.
  status      Whether capture is on, how many requests, the conditions, what is still missing.
  requests    List the recorded requests, oldest first: id, method, status, URL, size, time.
              --url, --method, --status filter; --after <id> shows only what is new.
  request <id>  One request in full: headers and bodies (--body, --max-bytes), and --curl.
  clear       Forget the recorded requests; capture keeps running.
  har         Write the requests to a .har file and print its path (--path).
  conditions  Simulate a network: a preset (wifi, lte, 3g, edge, very-bad, offline; off lifts
              them) or --latency, --down, --up, --failure, --offline, --hosts. Capture must be on,
              and only captured requests are affected: the device itself stays online.

Recorded traffic is shown as the app sent it, credentials included. Each action takes only the
options marked with its name.",
        example: "tether network start\n  tether network requests --status error\n  tether network request 12 --curl\n  tether network conditions 3g",
        build: network,
    },
    Cmd {
        name: "push",
        group: Group::Apps,
        summary: "Deliver a push notification to an app on a simulator.",
        usage: "<bundle-id> (<payload.json|JSON|-> | --title <t> --body <b>)",
        options: steps::PUSH_OPTIONS,
        max_positionals: 2,
        notes: "The payload is what a push server would send, with an \"aps\" object. A payload that names its app under \"Simulator Target Bundle\" needs no bundle id.",
        example: "tether push com.example.notes --title \"Hello\" --body \"World\"\n  tether push com.example.notes notification.apns",
        build: |p| shared(steps::push(p)),
    },
    Cmd {
        name: "defaults",
        group: Group::Apps,
        summary: "Read, set or delete what an app saved in its preferences (UserDefaults).",
        usage: "<bundle-id> [get [<key>] | set <key> <value> | delete <key>]",
        options: steps::DEFAULTS_OPTIONS,
        max_positionals: 4,
        notes: "Simulators. set reads true, 3, 1.5 and JSON lists and objects as those types and anything else as text; --type says otherwise. An app that read a preference at launch keeps the old value until `tether launch --restart` starts it again.",
        example: "tether defaults com.example.notes\n  tether defaults com.example.notes set onboardingDone false\n  tether defaults com.example.notes delete lastSync",
        build: defaults,
    },
    // Build
    Cmd {
        name: "schemes",
        group: Group::Build,
        summary: "List the schemes of an Xcode project or the modules of an Android Gradle project.",
        usage: "<project>",
        options: &[],
        max_positionals: 1,
        notes: "The project is an .xcodeproj, an .xcworkspace, a Gradle Android folder, or a folder holding one.",
        example: "tether schemes ~/code/Notes",
        build: schemes,
    },
    Cmd {
        name: "build-run",
        group: Group::Build,
        summary: "Build with xcodebuild or Gradle, install and launch (asks you in Tether first).",
        usage: "<project> [--scheme <name>] [--configuration <name>]",
        options: &[
            Opt::value(
                "scheme",
                "name",
                "Xcode scheme or Gradle module to build. Optional when there is one.",
            ),
            Opt::value(
                "configuration",
                "name",
                "Build configuration. Default Debug.",
            ),
        ],
        max_positionals: 1,
        notes: "Tether asks the person at the Mac to approve; the command waits for the answer (and for the build). On failure the compiler errors are printed and the exit status is 1.",
        example: "tether build-run ~/code/Notes --scheme Notes",
        build: build_run,
    },
    Cmd {
        name: "builds",
        group: Group::Build,
        summary: "Show how long past builds on this Mac took and whether they succeeded.",
        usage: "[--scheme <name>] [--since <when>]",
        options: &[
            Opt::value("scheme", "name", "Only this scheme."),
            Opt::value("project", "name", "Only this project."),
            Opt::value("since", "when", "today, 7d, 12h or a date."),
            Opt::value("kind", "kind", "clean, incremental or unknown."),
            Opt::value("result", "result", "succeeded or failed."),
            Opt::value(
                "action",
                "action",
                "build, test, archive, analyze, clean or other.",
            ),
            Opt::value("limit", "count", "How many builds to list."),
        ],
        max_positionals: 0,
        notes: "",
        example: "tether builds --since 7d\n  tether builds --scheme Notes --result failed",
        build: builds,
    },
    // Agent setup
    Cmd {
        name: "skill",
        group: Group::Agents,
        summary: "Install the Tether agent skill for Claude Code and Codex.",
        usage: "install|uninstall|show|path [--claude] [--codex] [--project <dir>] [--force]",
        options: &[
            Opt::flag("claude", "Claude Code only."),
            Opt::flag("codex", "Codex only."),
            Opt::value(
                "project",
                "dir",
                "Use that project's folders instead of the home folder.",
            ),
            Opt::flag(
                "force",
                "install: write into a folder that holds files Tether did not write.",
            ),
        ],
        max_positionals: 1,
        notes: "\
The skill teaches an agent to use Tether's tools well: look before acting, act by label, check
each result, wait instead of sleeping, hand over to you for Face ID and sign-ins.

  install    Write the skill where the agent reads it: Claude Code in .claude/skills/tether,
             Codex in .agents/skills/tether, under your home folder (or --project's folder).
             With no agent option: each agent whose folder (~/.claude, ~/.codex) exists.
             Files are written atomically. A skill folder that holds files Tether did not
             write is left alone unless you pass --force, which replaces only the files of
             the skill's own names.
  uninstall  Remove what install wrote, and nothing else. With no agent option: both.
  show       Print SKILL.md.
  path       Print where each agent reads the skill, and whether it is installed.

This command reads and writes files only; it does not need Tether to be running.",
        example: "tether skill install --claude --project .",
        build: skill,
    },
];

#[cfg(test)]
mod tests {
    use super::*;
    use crate::spec::{COMMON, parse};

    /// Every option in the example of a command's help is one that command takes.
    #[test]
    fn the_examples_name_options_that_exist() {
        let mut unknown = Vec::new();
        // Some commands list none, as another program or `tether serve` reads their words.
        let listing = |command: &&Cmd| !command.options.is_empty() && command.name != "service";
        for command in COMMANDS.iter().filter(listing) {
            let start = format!("tether {} ", command.name);
            for line in command.example.lines().map(str::trim) {
                let Some(words) = line.strip_prefix(&start) else {
                    continue;
                };
                // What follows is another program's.
                for word in words.split_whitespace().take_while(|word| *word != "--") {
                    let Some(name) = word.strip_prefix("--") else {
                        continue;
                    };
                    let name = name.split('=').next().unwrap();
                    let mut known = command.options.iter().chain(COMMON.iter());
                    if !known.any(|option| option.long == name) {
                        unknown.push(line);
                    }
                }
            }
        }
        assert!(unknown.is_empty(), "{unknown:#?}");
    }

    fn plan_for(command: &str, args: &[&str]) -> Result<(String, Value), String> {
        let cmd = find(command).unwrap();
        let args: Vec<String> = args.iter().map(|a| (*a).to_owned()).collect();
        let options: Vec<&Opt> = cmd.options.iter().chain(COMMON.iter()).collect();
        let parsed = parse(&args, &options)?;
        if parsed.positionals.len() > cmd.max_positionals {
            return Err("too many arguments".into());
        }
        match (cmd.build)(&parsed)?.action {
            Action::Tool { tool, args } => Ok((tool.to_owned(), Value::Object(args))),
            Action::Call { tool, args, pairs } => Ok((tool, json!({"args": args, "pairs": pairs}))),
            other => Ok((format!("{other:?}"), Value::Null)),
        }
    }

    fn tool_and_args(command: &str, args: &[&str]) -> (String, Value) {
        plan_for(command, args).unwrap()
    }

    fn built(command: &str, args: &[&str]) -> Result<Plan, String> {
        let cmd = find(command).unwrap();
        let args: Vec<String> = args.iter().map(|a| (*a).to_owned()).collect();
        let options: Vec<&Opt> = cmd.options.iter().chain(COMMON.iter()).collect();
        (cmd.build)(&parse(&args, &options)?)
    }

    #[test]
    fn tether_serve_takes_everything_tether_join_can_allow() {
        use crate::join::allowed;
        let words: Vec<String> = allowed::ALL.map(|allowed| allowed.word.to_owned()).into();
        let help = find("join").unwrap();
        for word in &words {
            assert!(help.notes.contains(&format!("  {word} ")), "{word}");
        }
        let options: Vec<String> = allowed::options(&words).collect();
        let mut args = vec!["--hub", "https://fleet.example.com"];
        args.extend(options.iter().map(String::as_str));
        built("serve", &args).unwrap();
    }

    /// Every option whose help states a default, held to the value the code applies. An option
    /// that gains a default has no row here and fails until it gets one. Rows written as plain
    /// text are defaults that are no number, such as a folder.
    #[test]
    fn every_default_the_help_states_is_the_one_the_code_uses() {
        use tether_core::tools::{app_files, call, defaults, network, settings, webview};
        use tether_fleet_client::defaults as fleet;
        use tether_hub_link::{health, protocol, sessions};

        let limits = tether_hub::settings::Limits::default();
        let operations = tether_hub::operations::Settings::default();
        assert_eq!(limits.lease_default, None);
        assert_eq!(limits.devices_per_account, None);
        assert_eq!(limits.android_devices_per_account, None);
        assert_eq!(limits.ios_devices_per_account, None);
        assert_eq!(operations.log_level, tether_hub::operations::LogLevel::Info);
        let grace = "default 5m".to_owned();
        assert_eq!(sessions::DEFAULT_GRACE.as_secs(), 5 * 60);
        // The page's port is the Mac app's and the standalone host's, written in Swift.
        let port = "default 48632";
        assert!(
            include_str!("../../../../Packages/TetherCore/Sources/TetherCore/Tether.swift")
                .contains("return 48632")
        );
        let load = format!("default {}", protocol::DEFAULT_LOAD_LIMIT_PERCENT);
        assert_eq!((limits.lease_max, limits.booking_records), (3600, 3600));
        assert_eq!(limits.removed_devices, Some(3600));
        assert_eq!(limits.lease_idle, 5 * 60);
        assert!(!limits.agents_only_macs);
        assert_eq!(defaults::LOG_LEVEL.as_str(), "notice");

        let mut rows: Vec<(&str, &str, String)> = vec![
            (
                "",
                "timeout",
                format!("Default {}.", crate::DEFAULT_TIMEOUT_SECONDS),
            ),
            (
                "network",
                "limit",
                format!("Default {}.", network::DEFAULT_LIMIT),
            ),
            ("network", "body", "Default both.".into()),
            (
                "network",
                "max-bytes",
                format!("Default {}.", network::DEFAULT_BODY_BYTES),
            ),
            ("network", "path", "Default: ~/Downloads.".into()),
            (
                "location",
                "speed",
                format!("Default {};", settings::DEFAULT_SPEED),
            ),
            ("defaults", "type", "Default: from the value.".into()),
            ("serve", "port", port.into()),
            ("serve", "web-root", "by default".into()),
            ("serve", "session-grace", grace.clone()),
            ("serve", "load-limit", load.clone()),
            ("serve", "agent-devices", "default auto".into()),
            ("serve", "service-tier", "default stock".into()),
            ("serve", "fleet-agent-port-list", "default any".into()),
            ("hub", "fleet-agent-port-list", "default any".into()),
            ("lab", "state-dir", "default: the standalone host's".into()),
            ("lend", "devices", "default: what this Mac's memory".into()),
            ("lend", "hub", "default: one on this Mac".into()),
            (
                "lend",
                "port",
                format!("default {}", tether_hub::DEFAULT_PORT),
            ),
            ("lend", "state-dir", "default: the usual one".into()),
            ("hub", "name", "default: its computer name".into()),
            ("hub", "port", port.into()),
            (
                "hub",
                "listen",
                format!("default 127.0.0.1:{}", health::DEFAULT_PORT),
            ),
            ("hub", "trusted-proxies", "default none".into()),
            ("hub", "web-root", "default: web/".into()),
            ("hub", "session-grace", grace),
            ("hub", "load-limit", load),
            ("hub", "agent-devices", "default auto".into()),
            ("hub", "service-tier", "default stock".into()),
            (
                "hub",
                "lease-default",
                "default: the client must say".into(),
            ),
            ("hub", "lease-max", "default 1h".into()),
            ("hub", "lease-idle", "default 5m".into()),
            (
                "hub",
                "queue-per-mac",
                format!("default {}", limits.queue_per_mac),
            ),
            (
                "hub",
                "queue-per-account",
                format!("default {}", limits.queue_per_account),
            ),
            ("hub", "devices-per-account", "default off".into()),
            ("hub", "android-devices-per-account", "default off".into()),
            ("hub", "ios-devices-per-account", "default off".into()),
            ("hub", "booking-records", "default 1h".into()),
            (
                "hub",
                "booking-records-max",
                format!("default {}", limits.booking_records_max),
            ),
            (
                "hub",
                "inspection-release-wait",
                format!("default {}s", limits.inspection_release_wait),
            ),
            ("hub", "removed-devices", "default 1h".into()),
            ("serve", "component-installs", "default off".into()),
            ("hub", "component-installs", "default off".into()),
            ("hub", "mac-component-installs", "default off".into()),
            ("hub", "timeout", "default 20m".into()),
            ("hub", "component-ios", "default any".into()),
            ("hub", "component-android", "default any".into()),
            ("hub", "admission-command", "Default off.".into()),
            (
                "hub",
                "admission-timeout",
                format!("default {}s", limits.admission_timeout),
            ),
            ("hub", "agents-only-macs", "default off".into()),
            (
                "hub",
                "recording-limit",
                format!("default {}", limits.recording_limit),
            ),
            ("hub", "host-reply-wait", "default 30s".into()),
            ("hub", "queue-wait", "default off".into()),
            ("hub", "queue-wait-max", "default 5m".into()),
            ("hub", "routing", "default list".into()),
            (
                "hub",
                "load-history",
                format!("default {}", limits.load_history),
            ),
            ("hub", "host-retention", "default off".into()),
            (
                "hub",
                "build-unpacked-max",
                "default the build size limit".into(),
            ),
            (
                "hub",
                "min-free-disk",
                format!(
                    "default {}",
                    tether_hub::settings::size_text(limits.min_free_disk)
                ),
            ),
            (
                "hub",
                "state-dir",
                "default $XDG_STATE_HOME/tether-hub".into(),
            ),
            (
                "hub",
                "lines",
                format!("default {}", tether_hub::EVENT_LINES),
            ),
            (
                "hub",
                "by",
                format!("default {}", tether_hub::usage_group()),
            ),
            (
                "hub",
                "event-days",
                format!("default {}", operations.event_days),
            ),
            (
                "hub",
                "usage-days",
                format!("default {}", operations.usage_days),
            ),
            ("hub", "log-level", "default info".into()),
            ("mcp", "allow-files", "Off by default.".into()),
            ("mcp", "allow-hosts", "Off by default.".into()),
            (
                "diagnostics",
                "output",
                "Default: the Downloads folder.".into(),
            ),
            ("ask", "reason", "Default other.".into()),
            (
                "review",
                "limit",
                format!("Default {}.", defaults::REVIEW_LIMIT),
            ),
            ("review", "kind", "Default change".into()),
            ("control", "team", "Default: the one used last".into()),
            ("sim-create", "os", "Default: the newest".into()),
            (
                "simulator",
                "model",
                format!("Default: {}.", crate::simulator_run::DEFAULT_MODEL),
            ),
            ("simulator", "os", "Default: the newest".into()),
            ("simulator", "name", "Default: tether-run-".into()),
            ("screenshot", "format", "Default png".into()),
            (
                "watch",
                "fps",
                format!("Default {}.", crate::watch::DEFAULT_FPS),
            ),
            (
                "record",
                "path",
                "Default: Tether's recordings folder.".into(),
            ),
            ("buffer", "at", "defaults to 0".into()),
            (
                "web-html",
                "max",
                format!("Default {};", webview::DEFAULT_HTML_LENGTH),
            ),
            (
                "web-console",
                "limit",
                format!("Default {}.", webview::DEFAULT_CONSOLE_LIMIT),
            ),
            (
                "long-press",
                "duration",
                format!("Default {}.", defaults::LONG_PRESS_MS),
            ),
            (
                "swipe",
                "duration",
                format!("Default {}.", defaults::SWIPE_MS),
            ),
            (
                "drag",
                "hold",
                format!("Default {};", defaults::DRAG_HOLD_MS),
            ),
            (
                "scroll",
                "max-passes",
                format!("Default {}.", defaults::SCROLL_PASSES),
            ),
            (
                "scroll",
                "distance",
                format!("Default {}.", defaults::SCROLL_DISTANCE),
            ),
            (
                "gesture",
                "radius",
                format!("at most {}.", defaults::PINCH_RADIUS),
            ),
            (
                "crown",
                "ms",
                format!("Default {}.", call::DEFAULT_CROWN_DURATION_MS),
            ),
            ("system", "finger", format!("Default {}.", defaults::FINGER)),
            (
                "wait-for",
                "within",
                format!("Default {}.", defaults::WAIT_MS / 1000),
            ),
            (
                "goal",
                "max-steps",
                format!("Default {}.", tether_core::goal::DEFAULT_STEPS),
            ),
            ("goal", "agent", "Default TETHER_AGENT".into()),
            ("crashes", "kind", "Default all.".into()),
            (
                "crashes",
                "limit",
                format!("Default {}.", defaults::REPORT_LIMIT),
            ),
            ("crashes", "wait", "Default: look once.".into()),
            ("logs", "level", "Default notice.".into()),
            (
                "logs",
                "last",
                format!("Default {}.", defaults::LOG_SECONDS),
            ),
            ("logs", "limit", format!("Default {}.", defaults::LOG_LINES)),
            ("app-data", "to", "Default ~/Downloads.".into()),
            (
                "app-files",
                "limit",
                format!("Default {}.", app_files::DEFAULT_LIST_LIMIT),
            ),
            ("app-files", "sort", "the default".into()),
            (
                "app-file-read",
                "max-chars",
                format!("Default {}.", app_files::DEFAULT_TEXT_CHARS),
            ),
            ("push", "sound", "default plays".into()),
            (
                "picker",
                "max-steps",
                format!("Default {}.", defaults::PICKER_STEPS),
            ),
            ("flow", "out", format!("default {}", fleet::FLOWS_FOLDER)),
            (
                "flow",
                "agent-timeout",
                format!("default {}", fleet::AGENT_SECONDS),
            ),
            (
                "flow",
                "minutes",
                format!("default {}", fleet::FINISH_MINUTES),
            ),
            (
                "flow",
                "launch-defaults",
                "Default: launch-defaults.yaml beside the flows.".into(),
            ),
            (
                "flow",
                "within",
                format!(
                    "Default selector deadline, {} seconds",
                    fleet::WITHIN_SECONDS
                ),
            ),
            ("flow", "retries", format!("Default {}.", fleet::RETRIES)),
            ("flow", "typing", "Default auto.".into()),
            (
                "flow",
                "artifacts",
                format!("Default {}.", fleet::ARTIFACTS_FOLDER),
            ),
            (
                "flow",
                "admission-timeout",
                format!("default {};", fleet::ADMISSION_SECONDS),
            ),
            ("build-run", "configuration", "Default Debug.".into()),
            // The name of a kind of image.
            ("hub", "tag", "default, google_apis,".into()),
            ("hub", "admin-tokens", "default off".into()),
            ("hub", "cli-logins", "default on".into()),
            ("hub", "web-administration", "default on".into()),
            (
                "hub",
                "since",
                match tether_hub::command::Command::parse(&["usage"]) {
                    Some(tether_hub::command::Command::Usage { since, .. }) => {
                        format!("(default {}d)", since / 86_400)
                    }
                    _ => unreachable!("usage takes no other word"),
                },
            ),
            ("hub", "version", "default: the hub's own".into()),
        ];
        // What a Mac runs at once: `serve` and a hub with `--join` take the same options.
        for key in [
            "ios-devices",
            "android-devices",
            "running-devices",
            "device-weight",
            "device-memory",
            "reserve-memory",
            "existing-simulators",
            "existing-emulators",
            "starts-at-once",
            "ios-start-timeout",
            "slim-start-timeout",
            "android-start-timeout",
            "create-timeout",
            "idle-shutdown",
            "idle-delete",
            "free-disk",
            "pressure",
            "warm-pressure",
            "warm-free-memory",
            "android-service-tier",
            "command-timeout",
            "ios-fps",
            "ios-max-size",
            "android-fps",
            "android-max-size",
            "adb",
            "android-dns",
            "android-grpc-port",
        ] {
            let setting = crate::mac_settings::TABLE
                .iter()
                .find(|setting| setting.key == key)
                .unwrap();
            for command in ["serve", "hub"] {
                rows.push((command, key, format!("(default {}", setting.default)));
            }
        }
        // The gestures share one option for waiting on a quiet screen.
        let settle = format!(
            "Default {}, maximum {}.",
            defaults::SETTLE_TIMEOUT_MS,
            defaults::SETTLE_MAX_TIMEOUT_MS
        );
        assert!(
            SETTLE_TIMEOUT.help.contains(&settle),
            "{}",
            SETTLE_TIMEOUT.help
        );
        assert!(
            GESTURE_TIMEOUT.help.contains(&settle),
            "{}",
            GESTURE_TIMEOUT.help
        );

        let options = COMMON
            .iter()
            .map(|option| ("", option))
            .chain(COMMANDS.iter().flat_map(|command| {
                command
                    .options
                    .iter()
                    .map(move |option| (command.name, option))
            }));
        let mut wrong = Vec::new();
        let mut used = std::collections::BTreeSet::new();
        for (command, option) in options {
            // A flag is off unless given.
            if option.value.is_none()
                || !option.help.to_ascii_lowercase().contains("default")
                || option.help == SETTLE_TIMEOUT.help
                || option.help == GESTURE_TIMEOUT.help
            {
                continue;
            }
            match rows
                .iter()
                .position(|(c, o, _)| *c == command && *o == option.long)
            {
                Some(row) if option.help.contains(&rows[row].2) => {
                    used.insert(row);
                }
                Some(row) => {
                    used.insert(row);
                    wrong.push(format!(
                        "{command} --{}: help says {:?}, the code uses {:?}",
                        option.long, option.help, rows[row].2
                    ));
                }
                None => wrong.push(format!(
                    "{command} --{} states an unchecked default: {:?}",
                    option.long, option.help
                )),
            }
        }
        for (index, (command, option, _)) in rows.iter().enumerate() {
            if !used.contains(&index) {
                wrong.push(format!("no option {command} --{option} states a default"));
            }
        }
        assert!(wrong.is_empty(), "{}", wrong.join("\n"));
    }

    #[test]
    fn fleet_baseline_resolves_once_before_serve_or_join() {
        use std::os::unix::fs::DirBuilderExt;
        use tether_fleet_client::worker::{Baseline, Platform};
        let dir = std::env::temp_dir().join(format!("tether-baseline-{}", std::process::id()));
        let mut builder = std::fs::DirBuilder::new();
        builder.mode(0o700);
        builder.create(&dir).unwrap();
        builder.create(dir.join("1")).unwrap();
        let ios = "com.apple.CoreSimulator.SimDeviceType.iPhone-17@com.apple.CoreSimulator.SimRuntime.iOS-26-3";
        let android = "phone@system-images/android-35/google_apis/arm64-v8a/";
        let phone = Baseline::create(&dir, "test@1", Platform::Android, android).unwrap();
        let second = Baseline::create(&dir, "test@2", Platform::Ios, ios).unwrap();
        let scope = [
            "--fleet-agent-access",
            "--fleet-agents-only",
            "--fleet-worker-pool",
            dir.to_str().unwrap(),
        ];
        let pin = phone.pin();
        let flags = [&scope[..], &["--fleet-baseline", &pin]].concat();
        let standalone = [&["--hub", "https://fleet.example.com"][..], &flags].concat();
        let Action::Serve(host) = built("serve", &standalone).unwrap().action else {
            panic!()
        };
        assert_eq!(host.fleet_emulator.as_deref(), Some(android));
        assert_eq!(host.fleet_emulator_hardware, None);
        assert_eq!(host.fleet_baseline_pin.as_deref(), Some(&*pin));
        assert!(host.fleet_simulator.is_none() && !host.fleet_prepare);
        // A recipe's Android hardware reaches the daemon with the device it belongs to.
        let sized = tether_fleet_client::worker::Hardware {
            cores: Some(2),
            memory_mb: Some(2048),
            gpu: Some("host".into()),
        };
        let large =
            Baseline::create_with(&dir, "test@4", Platform::Android, android, sized).unwrap();
        let large_pin = large.pin();
        let sized_flags = [&scope[..], &["--fleet-baseline", &large_pin]].concat();
        let standalone_sized = [&["--hub", "https://fleet.example.com"][..], &sized_flags].concat();
        let Action::Serve(host) = built("serve", &standalone_sized).unwrap().action else {
            panic!()
        };
        assert_eq!(
            host.fleet_emulator_hardware.as_deref(),
            Some("cores=2,memory=2048,gpu=host")
        );
        let join = [
            &["serve", "--join"][..],
            &scope,
            &["--fleet-baseline", second.id()],
        ]
        .concat();
        let Action::Hub(hub) = built("hub", &join).unwrap().action else {
            panic!()
        };
        let host = hub.mac.unwrap();
        assert_eq!(host.fleet_simulator.as_deref(), Some(ios));
        assert_eq!(host.fleet_baseline_pin, Some(second.pin()));
        assert!(host.fleet_emulator.is_none());
        // A preparation starts the same device for the person at this Mac, and joins nothing.
        let prepare = [
            "--no-web",
            "--fleet-prepare",
            "--detached",
            "--state-dir",
            "/tmp/prepared",
            "--fleet-worker-pool",
            dir.to_str().unwrap(),
            "--fleet-baseline",
            second.id(),
        ];
        let Action::Serve(host) = built("serve", &prepare).unwrap().action else {
            panic!()
        };
        assert!(host.fleet_prepare && host.hub.is_none() && !host.fleet_agents_only);
        assert_eq!(host.fleet_simulator.as_deref(), Some(ios));
        for extra in [
            &["--hub", "https://fleet.example.com"][..],
            &["--fleet-agents-only"],
            &["--fleet-worker-idle", "1m"],
            &["--http-port", "0"],
            &["--demo"],
        ] {
            assert!(built("serve", &[&prepare[..], extra].concat()).is_err());
        }
        assert!(built("serve", &["--fleet-prepare", "--detached"]).is_err());
        // A worker that makes its device later gets the rules as they are, and no device.
        let rules = r#"{"platform":"ios","models":["apple/iphone-17*"],"os":["26.*"]}"#;
        let waiting = [
            &["--hub", "https://fleet.example.com"][..],
            &scope,
            &["--fleet-create", rules],
        ]
        .concat();
        let Action::Serve(host) = built("serve", &waiting).unwrap().action else {
            panic!()
        };
        assert_eq!(host.fleet_create.as_deref(), Some(rules));
        assert!(host.fleet_simulator.is_none() && host.fleet_baseline_pin.is_none());
        assert_eq!(host.fleet_simulator_sandbox, None);
        let (sandbox, ports) = (
            "--fleet-simulator-sandbox",
            "--fleet-simulator-sandbox-ports",
        );
        for (extra, wanted) in [(&[sandbox][..], ""), (&[sandbox, ports, "8081"], "8081")] {
            let args = [&waiting[..], extra].concat();
            let Action::Serve(host) = built("serve", &args).unwrap().action else {
                panic!()
            };
            assert_eq!(host.fleet_simulator_sandbox.as_deref(), Some(wanted));
        }
        let pixels = r#"{"platform":"android","models":["*"],"os":["*"]}"#;
        let pixels = [&waiting[..waiting.len() - 1], &[pixels, sandbox]].concat();
        assert!(built("serve", &pixels).is_err());
        assert!(built("serve", &[sandbox]).is_err());
        for extra in [
            &[ports, "8081"][..],
            &[sandbox, ports, "80"],
            &["--fleet-baseline", "test@1"],
            &["--fleet-worker-warm", "--fleet-worker-idle", "1m"],
            &["--fleet-worker-idle", "1m"],
            &["--android-only"],
            &["--tags", "ci"],
            &["--demo"],
        ] {
            assert!(
                built("serve", &[&waiting[..], extra].concat()).is_err(),
                "{extra:?}"
            );
        }
        for bad in [
            "",
            "{}",
            r#"{"platform":"ios","models":["iPhone 17"],"os":["*"]}"#,
        ] {
            let args = [&waiting[..waiting.len() - 1], &[bad]].concat();
            assert!(built("serve", &args).is_err(), "{bad}");
        }
        assert!(built("serve", &["--fleet-create", rules]).is_err());
        assert!(built("hub", &[&join[..], &["--android-only"]].concat()).is_err());
        assert!(built("hub", &[&["serve"][..], &flags].concat()).is_err());
        assert!(built("serve", &["--fleet-baseline", "test@1"]).is_err());
        for extra in [
            &["--fleet-emulator", android][..],
            &["--fleet-simulator", ios],
            &["--fleet-baseline", "test@2"],
            &["--boot-avd", "Other"],
            &["--real-devices"],
            &["--demo"],
        ] {
            assert!(built("serve", &[&standalone[..], extra].concat()).is_err());
        }
        for bad in ["test@3", "test@1#wrong", "test@latest"] {
            assert!(
                built(
                    "hub",
                    &[&["serve", "--join"][..], &scope, &["--fleet-baseline", bad]].concat()
                )
                .is_err()
            );
        }
        assert!(std::fs::read_dir(dir.join("1")).unwrap().next().is_none());
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn hub_https_binds_only_the_hub_and_keeps_access_off_the_mac_daemon() {
        use tether_hub::command::Command;
        let Action::Hub(request) = built(
            "hub",
            &[
                "serve",
                "--https",
                "127.0.0.1",
                "--public-origin",
                "https://team.example.test:8443",
            ],
        )
        .unwrap()
        .action
        else {
            panic!("expected a hub request")
        };
        assert_eq!(request.settings.get("https"), Some("127.0.0.1"));
        assert!(request.mac.is_none());
        for words in [
            &["access", "status"][..],
            &["access", "rollback"],
            &["access", "resume"],
            &["access", "dns-check", "/settings.json"],
            &["access", "issue", "/settings.json"],
            &["access", "renew", "/settings.json"],
            &["access", "tunnel-check", "/settings.json"],
            &["access", "import", "/chain", "/key", "/ca"],
            &["access", "replace", "/chain", "/key"],
        ] {
            let Action::Hub(request) = built("hub", words).unwrap().action else {
                panic!("expected a hub request")
            };
            assert_eq!(request.command, Command::parse(words).unwrap());
            assert!(request.mac.is_none());
        }
        assert!(built("hub", &["access", "import", "/chain"]).is_err());
        assert!(built("hub", &["access", "tunnel-check"]).is_err());
        assert!(built("hub", &["access", "rollback", "--join"]).is_err());
        // The tunnel is the hub's, with or without this Mac joined.
        for join in [&[][..], &["--join"]] {
            let words = [
                &["serve", "--tunnel", "/etc/tether-hub/tunnel.json"][..],
                join,
            ]
            .concat();
            let Action::Hub(request) = built("hub", &words).unwrap().action else {
                panic!("expected a hub request")
            };
            assert_eq!(
                request.settings.get("tunnel"),
                Some("/etc/tether-hub/tunnel.json")
            );
        }
        assert!(built("hub", &["access", "status", "--follow"]).is_err());
    }

    #[test]
    fn hub_init_takes_its_own_options_and_the_settings() {
        use tether_hub::command::{Command, Init};
        let Action::Hub(request) = built(
            "hub",
            &[
                "init",
                "--join",
                "--service",
                "--yes",
                "--admin-email",
                "ana@example.com",
                "--admin-password-file",
                "/Users/someone/password",
                "--public-origin",
                "https://fleet.example.com",
            ],
        )
        .unwrap()
        .action
        else {
            panic!("expected a hub request")
        };
        assert_eq!(
            request.command,
            Command::Init(Init {
                admin_email: Some("ana@example.com".into()),
                admin_password_file: Some("/Users/someone/password".into()),
                join: true,
                service: true,
                yes: true,
                force: false,
            })
        );
        // The Mac joins when the hub serves, not while it is set up.
        assert!(request.mac.is_none());
        assert_eq!(
            request.settings.get("public-origin"),
            Some("https://fleet.example.com")
        );
        for words in [
            &["init", "here"][..],
            &["init", "--name", "Studio"],
            &["init", "--dry-run"],
            &["serve", "--service"],
            &["serve", "--force"],
            &["admin", "init", "--admin-email", "ana@example.com"],
            &["access", "status", "--admin-password-file", "/password"],
        ] {
            assert!(built("hub", words).is_err(), "{words:?}");
        }
    }

    #[test]
    fn hub_log_filters_only_apply_to_the_read_only_event_commands() {
        use tether_hub::command::Command;
        for alias in ["logs", "events"] {
            let Action::Hub(request) = built(
                "hub",
                &[alias, "--lines", "8", "--since", "100", "--follow"],
            )
            .unwrap()
            .action
            else {
                panic!("expected hub action");
            };
            assert_eq!(
                request.command,
                Command::parse(&["logs"])
                    .unwrap()
                    .with_log_options(Some("8"), Some("100"), None, true)
                    .unwrap()
            );
            assert!(request.mac.is_none());
            assert!(built("hub", &[alias, "--lines", "513"]).is_err());
            assert!(
                built(
                    "hub",
                    &[alias, "--after", "abcdefghijklmnop:1", "--since", "1"]
                )
                .is_err()
            );
            assert!(built("hub", &[alias, "--join"]).is_err());
        }
        assert!(built("hub", &["serve", "--follow"]).is_err());
        assert!(built("hub", &["status", "--lines", "5"]).is_err());
        assert!(
            built(
                "hub",
                &["host", "remove", "Studio", "--after", "abcdefghijklmnop:1"]
            )
            .is_err()
        );
    }

    #[test]
    fn every_setting_of_the_hubs_table_is_an_option_of_tether_hub() {
        let hub = COMMANDS.iter().find(|cmd| cmd.name == "hub").unwrap();
        for setting in tether_hub::settings::TABLE {
            let option = hub
                .options
                .iter()
                .find(|option| option.long == setting.key)
                .unwrap_or_else(|| panic!("tether hub has no --{}", setting.key));
            let Some(variable) = setting.variable else {
                // What runs as the hub's user is named only in its file or on its command line.
                assert_eq!(setting.key, "admission-command");
                assert!(option.help.contains("no variable"));
                continue;
            };
            assert!(
                option.help.contains(variable),
                "--{} should name {variable}",
                setting.key
            );
        }
    }

    #[test]
    fn component_installs_are_the_macs_own_choice() {
        let read = |command: &str, words: &[&str]| match built(command, words).map(|p| p.action) {
            Ok(Action::Serve(request)) => Ok(request.components),
            Ok(Action::Hub(request)) => Ok(request.mac.expect("a Mac joins").components),
            Ok(_) => panic!("{command} plans something else"),
            Err(message) => Err(message),
        };
        let hub = ["--hub", "https://fleet.example.com"];
        let with = |more: &[&str]| read("serve", &[&hub[..], more].concat());
        assert_eq!(with(&[]).unwrap(), Default::default());
        assert_eq!(
            with(&["--component-installs", "off"]).unwrap().installs,
            Some("off".into())
        );
        let given = with(&[
            "--component-installs",
            "administrators",
            "--accept-android-licenses",
        ])
        .unwrap();
        assert_eq!(given.installs.as_deref(), Some("administrators"));
        assert!(given.accept_licenses);
        for refused in [
            &["--component-installs", "everyone"][..],
            &[
                "--component-installs",
                "administrators",
                "--fleet-worker-pool",
                "pool",
            ],
            &["--component-installs", "administrators", "--demo"],
        ] {
            assert!(with(refused).is_err(), "{refused:?}");
        }
        assert!(read("serve", &["--component-installs", "administrators"]).is_err());

        // On `tether hub` the plain name is the hub's setting and the Mac's has its own.
        let joined = ["serve", "--join", "--component-installs", "administrators"];
        assert_eq!(read("hub", &joined).unwrap(), Default::default());
        let both = [&joined[..], &["--mac-component-installs", "administrators"]].concat();
        let mac = read("hub", &both).unwrap();
        assert_eq!(mac.installs.as_deref(), Some("administrators"));
        assert!(
            built(
                "hub",
                &["serve", "--mac-component-installs", "administrators"]
            )
            .is_err()
        );
    }

    #[test]
    fn hub_component_keeps_every_mac_and_its_own_time_limit() {
        use tether_hub::command::{Command, ComponentCommand};
        let words = [
            "component",
            "install",
            "ios",
            "26.0",
            "--host",
            "Studio Mac",
            "--host",
            "Desk Mac",
            "--timeout",
            "2h",
        ];
        let Action::Hub(request) = built("hub", &words).unwrap().action else {
            panic!("hub plans a Hub action");
        };
        assert_eq!(
            request.command,
            Command::Component {
                operation: ComponentCommand::parse(&[
                    "install",
                    "ios",
                    "26.0",
                    "--host",
                    "Studio Mac",
                    "--host",
                    "Desk Mac",
                    "--timeout",
                    "2h",
                ])
                .unwrap(),
                json: false,
            }
        );
        for refused in [
            &["component", "install", "ios", "26.0"][..],
            &["component", "list", "--staging"],
            &["host", "list", "--all-hosts"],
        ] {
            assert!(built("hub", refused).is_err(), "{refused:?}");
        }
    }

    #[test]
    fn hub_host_update_takes_macs_and_a_version_and_its_options_go_nowhere_else() {
        use tether_hub::command::{Command, UpdateCommand};
        let words = [
            "host",
            "update",
            "Studio Mac",
            "Desk Mac",
            "--version",
            "0.8.0",
            "--now",
            "--detach",
        ];
        let Action::Hub(request) = built("hub", &words).unwrap().action else {
            panic!("hub plans a Hub action");
        };
        assert_eq!(
            request.command,
            Command::HostUpdate {
                operation: UpdateCommand::parse(&words[2..]).unwrap(),
                json: false,
            }
        );
        assert!(built("hub", &["host", "update", "--all"]).is_ok());
        for refused in [
            &["host", "update"][..],
            &["host", "update", "--all", "--host", "Desk Mac"],
            &["host", "list", "--all"],
            &["status", "--now"],
            &["serve", "--version", "0.8.0"],
            &["component", "list", "--detach"],
        ] {
            assert!(built("hub", refused).is_err(), "{refused:?}");
        }
    }

    #[test]
    fn hub_passes_the_admission_command_on_as_it_was_typed() {
        for text in [
            "/etc/tether/admission",
            r#"["/etc/tether/admission", "--strict"]"#,
            "off",
            // Refused by the hub, whose rule is an absolute path.
            "admission",
        ] {
            let Action::Hub(request) = built("hub", &["serve", "--admission-command", text])
                .unwrap()
                .action
            else {
                panic!("hub plans a Hub action");
            };
            assert_eq!(request.settings.get("admission-command"), Some(text));
        }
        let Action::Hub(request) = built("hub", &["serve", "--state-dir", "hub"])
            .unwrap()
            .action
        else {
            panic!("hub plans a Hub action");
        };
        let folder = request.settings.get("state-dir").unwrap();
        assert!(std::path::Path::new(folder).is_absolute(), "{folder}");
    }

    #[test]
    fn hub_takes_the_same_words_and_settings_as_tether_hub() {
        use tether_hub::command::{Command, Settings};
        let Action::Hub(request) = built("hub", &["host", "add", "Studio", "Mac"])
            .unwrap()
            .action
        else {
            panic!("hub plans a Hub action");
        };
        assert_eq!(request.command, Command::HostAdd("Studio Mac".into()));
        for (action, drain) in [("drain-agents", true), ("resume-agents", false)] {
            let Action::Hub(host) = built("hub", &["host", action, "Studio", "Mac"])
                .unwrap()
                .action
            else {
                panic!("expected hub action")
            };
            assert_eq!(
                host.command,
                Command::HostDrain {
                    name: "Studio Mac".into(),
                    drain
                }
            );
            assert!(built("hub", &["host", action]).is_err());
        }
        assert_eq!(request.settings, Settings::default());
        assert_eq!(request.mac, None);

        let plan = built(
            "hub",
            &[
                "serve",
                "--join",
                "--name",
                "Test Mac",
                "--listen",
                "0.0.0.0:48640",
                "--public-origin",
                "https://fleet.example.com",
                "--trusted-proxies",
                "192.0.2.1,2001:db8::1",
                "--state-dir",
                "/Users/someone/hub",
                "--web-root",
                "/Users/someone/web",
            ],
        )
        .unwrap();
        assert!(plan.never_launches);
        let Action::Hub(request) = plan.action else {
            panic!("hub plans a Hub action");
        };
        assert_eq!(request.command, Command::Serve);
        assert_eq!(
            request.mac,
            Some(Box::new(crate::serve::Request {
                web: true,
                ..Default::default()
            }))
        );
        assert_eq!(request.name.as_deref(), Some("Test Mac"));
        assert_eq!(
            request.settings,
            Settings::default()
                .with_option("state-dir", "/Users/someone/hub")
                .with_option("listen", "0.0.0.0:48640")
                .with_option("public-origin", "https://fleet.example.com")
                .with_option("trusted-proxies", "192.0.2.1,2001:db8::1")
                .with_option("web-root", "/Users/someone/web")
        );

        let Action::Hub(usage) = built(
            "hub",
            &["usage", "--since", "24h", "--by", "member", "--csv"],
        )
        .unwrap()
        .action
        else {
            panic!("hub usage plans a Hub action");
        };
        assert!(matches!(
            usage.command,
            Command::Usage {
                csv: true,
                since: 86_400,
                ..
            }
        ));
        for words in [
            &["holds"][..],
            &["release", "h1", "--reason", "Needed for a release"],
            &["release", "--host", "Studio Mac", "--yes"],
            &["settings"],
            &["token", "list"],
            &["token", "revoke", "--unused-for", "90d", "--yes"],
            &["device", "list"],
            &["device", "tag", "studio-mac/Pixel_9"],
            &["device", "tag", "studio-mac/Pixel_9", "--set", "ci,gpu"],
            &["device", "tag", "Test iPhone", "--clear"],
            &["account", "email", "a@example.com", "b@example.com"],
            &[
                "token",
                "create",
                "--admin",
                "--name",
                "Night shift",
                "--days",
                "30",
            ],
        ] {
            let Action::Hub(near) = built("hub", words).unwrap().action else {
                panic!("{words:?} plans a Hub action");
            };
            let command = tether_hub::administration::command::parse(words).unwrap();
            let expected = Command::Administration {
                command,
                json: false,
            };
            assert_eq!(near.command, expected, "{words:?}");
            assert_eq!(near.settings, Settings::default(), "{words:?}");
            assert_eq!(near.name, None, "{words:?}");
        }
        for words in [
            &["release"][..],
            &["release", "h1", "--all"],
            &["holds", "--yes"],
            &["holds", "--clear"],
            &["device", "tag", "d1", "--set", "ci", "--clear"],
            &["token", "create", "--name", "Night shift"],
        ] {
            assert!(built("hub", words).is_err(), "{words:?}");
        }
        assert!(built("hub", &["usage", "--event", "hub.started"]).is_err());
        assert!(built("hub", &["logs", "--by", "mac"]).is_err());
        assert!(
            built(
                "hub",
                &["logs", "--event", "hub.started", "--host", "Studio"]
            )
            .is_ok()
        );

        assert!(built("hub", &[]).unwrap_err().starts_with("say what to do"));
        assert!(built("hub", &["host", "add"]).is_err());
        assert_eq!(
            built("hub", &["invite", "add", "Team", "--join"]).unwrap_err(),
            "--join goes with serve: tether hub serve --join"
        );
        assert_eq!(
            built("hub", &["serve", "--name", "Test Mac"]).unwrap_err(),
            "--name is for this Mac's side of --join: tether hub serve --join --name …"
        );
        assert_eq!(
            built("hub", &["serve", "--demo"]).unwrap_err(),
            "--demo is for this Mac's side of --join: tether hub serve --join --demo …"
        );
    }

    #[test]
    fn fleet_mcp_takes_a_folder_for_lease_files_only_with_device_access() {
        let folder = std::env::temp_dir();
        let folder_text = folder.to_str().unwrap();
        let Action::FleetMcp { devices, .. } = built(
            "mcp",
            &[
                "fleet",
                "https://fleet.example.com",
                "--allow-devices",
                "--allow-files",
                folder_text,
            ],
        )
        .unwrap()
        .action
        else {
            panic!("mcp fleet plans a FleetMcp action");
        };
        let devices = devices.unwrap();
        assert_eq!(devices.files, Some(folder.canonicalize().unwrap()));
        assert!(!devices.ports);
        assert!(
            built(
                "mcp",
                &[
                    "fleet",
                    "https://fleet.example.com",
                    "--allow-files",
                    folder_text
                ]
            )
            .unwrap_err()
            .contains("--allow-files requires --allow-devices")
        );
        let ports = |flags: &[&str]| {
            built(
                "mcp",
                &[&["fleet", "https://fleet.example.com"], flags].concat(),
            )
        };
        let Action::FleetMcp { devices, .. } =
            ports(&["--allow-devices", "--allow-ports"]).unwrap().action
        else {
            panic!("mcp fleet plans a FleetMcp action");
        };
        assert!(
            devices.is_some_and(|access| access.ports && !access.adb && access.files.is_none())
        );
        let Action::FleetMcp { devices, .. } =
            ports(&["--allow-devices", "--allow-adb"]).unwrap().action
        else {
            panic!("mcp fleet plans a FleetMcp action");
        };
        assert!(devices.is_some_and(|access| access.adb && !access.ports));
        assert!(
            ports(&["--allow-adb"])
                .unwrap_err()
                .contains("--allow-adb requires --allow-devices")
        );
        assert!(
            ports(&["--allow-ports"])
                .unwrap_err()
                .contains("--allow-ports requires --allow-devices")
        );
        let hosts = "api.internal:443,*.example.com";
        let Action::FleetMcp { devices, .. } =
            ports(&["--allow-devices", "--allow-ports", "--allow-hosts", hosts])
                .unwrap()
                .action
        else {
            panic!("mcp fleet plans a FleetMcp action");
        };
        let hosts = devices.unwrap().hosts.unwrap().to_string();
        assert_eq!(hosts, "api.internal:443,*.example.com");
        let Action::FleetMcp { devices, .. } =
            ports(&["--allow-devices", "--allow-ports", "--allow-egress"])
                .unwrap()
                .action
        else {
            panic!("mcp fleet plans a FleetMcp action");
        };
        assert!(devices.is_some_and(|access| access.egress && access.hosts.is_none()));
        for (flags, why) in [
            (
                ["--allow-ports", "--allow-hosts", "api.internal"].as_slice(),
                "requires --allow-devices",
            ),
            (
                ["--allow-devices", "--allow-hosts", "api.internal"].as_slice(),
                "--allow-hosts requires --allow-ports",
            ),
            (
                ["--allow-devices", "--allow-ports", "--allow-hosts", "*"].as_slice(),
                "only wildcard is a leading *.",
            ),
            (
                ["--allow-devices", "--allow-egress"].as_slice(),
                "--allow-egress requires --allow-ports",
            ),
        ] {
            assert!(ports(flags).unwrap_err().contains(why), "{flags:?}");
        }
        let inside = [
            "--allow-device-changes",
            "--allow-logs",
            "--allow-guest-commands",
            "--allow-save-baseline",
        ];
        for flag in inside {
            assert!(
                ports(&[flag])
                    .unwrap_err()
                    .contains(&format!("{flag} requires --allow-devices"))
            );
        }
        let Action::FleetMcp { devices, .. } = ports(&["--allow-devices", inside[0], inside[2]])
            .unwrap()
            .action
        else {
            panic!("mcp fleet plans a FleetMcp action");
        };
        assert!(devices.is_some_and(|access| {
            access.device_changes && access.guest_commands && !access.logs
        }));
    }

    #[test]
    fn the_hub_updates_a_mac_only_when_its_owner_says_so() {
        let allowed = |more: &[&str]| {
            let words = [&["--hub", "https://fleet.example.com"][..], more].concat();
            built("serve", &words).map(|plan| match plan.action {
                Action::Serve(request) => request.hub_updates,
                _ => panic!("serve plans something else"),
            })
        };
        assert_eq!(allowed(&[]), Ok(false));
        assert_eq!(allowed(&["--hub-updates"]), Ok(true));
        assert!(built("serve", &["--hub-updates"]).is_err());
        assert!(allowed(&["--hub-updates", "--fleet-worker-pool", "pool"]).is_err());
        // On the hub's own machine the hub goes with it, so the hub never asks.
        assert!(built("hub", &["serve", "--join", "--hub-updates"]).is_err());
    }

    #[test]
    fn screen_previews_are_asked_for_and_need_a_hub_people_use() {
        let hub = ["--hub", "https://fleet.example.com"];
        let serve = |extra: &[&str]| built("serve", &[hub.as_slice(), extra].concat());
        let asked = |plan: Plan| match plan.action {
            Action::Serve(request) => request.screen_previews,
            Action::Hub(request) => request.mac.expect("--join serves this Mac").screen_previews,
            _ => panic!("serve or hub serve"),
        };
        assert!(!asked(serve(&[]).unwrap()));
        assert!(asked(serve(&["--screen-previews"]).unwrap()));
        assert_eq!(
            built("serve", &["--screen-previews"]).unwrap_err(),
            "--screen-previews needs --hub with the hub's address"
        );
        let agents = [
            "--fleet-agent-access",
            "--fleet-agents-only",
            "--screen-previews",
        ];
        let refusal = "--screen-previews cannot be combined with --fleet-agents-only";
        assert_eq!(serve(&agents).unwrap_err(), refusal);
        let join = ["serve", "--join"];
        assert!(asked(
            built("hub", &[&join[..], &["--screen-previews"]].concat()).unwrap()
        ));
        assert_eq!(
            built("hub", &[&join[..], &agents].concat()).unwrap_err(),
            refusal
        );
        assert!(built("hub", &["serve", "--screen-previews"]).is_err());
    }

    #[test]
    fn what_a_held_device_offers_is_passed_on_only_with_agent_access() {
        let hub = ["--hub", "https://fleet.example.com"];
        for flag in [
            "--fleet-agent-files",
            "--fleet-agent-ports",
            "--fleet-agent-screen",
            "--fleet-agent-adb",
        ] {
            let refusal = format!("{flag} needs --fleet-agent-access");
            assert_eq!(
                built("serve", &[hub.as_slice(), &[flag]].concat()).unwrap_err(),
                refusal
            );
            assert_eq!(
                built("hub", &["serve", "--join", flag]).unwrap_err(),
                refusal
            );
            let offered = |request: &crate::serve::Request| {
                assert!(request.fleet_agent_access);
                assert_eq!(request.fleet_agent_files, flag == "--fleet-agent-files");
                assert_eq!(request.fleet_agent_ports, flag == "--fleet-agent-ports");
                assert_eq!(request.fleet_agent_screen, flag == "--fleet-agent-screen");
                assert_eq!(request.fleet_agent_adb, flag == "--fleet-agent-adb");
            };
            let worker = [
                "--fleet-agents-only",
                "--fleet-emulator",
                "pixel_9@system-images;android-36;google_apis;arm64-v8a",
            ];
            let agents = if flag == "--fleet-agent-adb" {
                [&["--fleet-agent-access", flag][..], &worker].concat()
            } else {
                vec!["--fleet-agent-access", flag]
            };
            let arguments = [hub.as_slice(), &agents].concat();
            let Action::Serve(request) = built("serve", &arguments).unwrap().action else {
                panic!("serve plans a Serve action");
            };
            offered(&request);
            let arguments = [&["serve", "--join"][..], &agents].concat();
            let Action::Hub(request) = built("hub", &arguments).unwrap().action else {
                panic!("hub plans a Hub action");
            };
            offered(&request.mac.expect("--join serves this Mac"));
        }
    }

    #[test]
    fn adb_is_for_the_emulator_of_a_disposable_worker() {
        let agents = [
            "--hub",
            "https://fleet.example.com",
            "--fleet-agent-access",
            "--fleet-agent-adb",
        ];
        let simulator = [
            "--fleet-agents-only",
            "--fleet-simulator",
            "com.apple.CoreSimulator.SimDeviceType.iPhone-17@com.apple.CoreSimulator.SimRuntime.iOS-26-0",
        ];
        for worker in [&[][..], &["--fleet-agents-only"], &simulator] {
            let refused = built("serve", &[&agents[..], worker].concat()).unwrap_err();
            assert!(
                refused.contains("needs a disposable Android worker"),
                "{refused}"
            );
        }
        // A worker that makes its device for a booking has one of what its rules allow.
        for (platform, offered) in [("android", true), ("ios", false)] {
            let rules = format!(r#"{{"platform":"{platform}","models":["*"],"os":["26.*"]}}"#);
            let worker = [
                "--fleet-agents-only",
                "--fleet-worker-pool",
                "/tmp/worker-pool",
                "--fleet-create",
                &rules,
            ];
            let answer = built("serve", &[&agents[..], &worker].concat());
            assert_eq!(answer.is_ok(), offered, "{platform}");
        }
    }

    #[test]
    fn a_port_list_narrows_the_agents_ports_and_needs_them() {
        let ports = [
            "--fleet-agent-access",
            "--fleet-agent-ports",
            "--fleet-agent-port-list",
        ];
        for command in [vec!["--hub", "https://fleet.example.com"], vec![]] {
            let (name, before) = match command.is_empty() {
                true => ("hub", vec!["serve", "--join"]),
                false => ("serve", command),
            };
            let with = |list: &[&'static str]| [before.as_slice(), &ports, list].concat();
            assert!(built(name, &with(&["8081,3000-3999"])).is_ok());
            assert_eq!(
                built(name, &with(&["80"])).unwrap_err(),
                format!(
                    "--fleet-agent-port-list: {}",
                    tether_hub_link::lease::port_list::PORT_LIST_FORM
                )
            );
            let without = [
                before.as_slice(),
                &["--fleet-agent-access", "--fleet-agent-port-list", "8081"],
            ]
            .concat();
            assert_eq!(
                built(name, &without).unwrap_err(),
                "--fleet-agent-port-list needs --fleet-agent-ports"
            );
        }
    }

    #[test]
    fn hub_serve_join_passes_tether_serve_options_to_this_mac() {
        assert!(built("hub", &["serve", "--fleet-agent-access"]).is_err());
        assert!(
            built(
                "hub",
                &["serve", "--join", "--fleet-agent-access", "--real-devices"]
            )
            .is_err()
        );
        let Action::Hub(request) = built(
            "hub",
            &[
                "serve",
                "--join",
                "--port",
                "0",
                "--mac-state-dir",
                "/Users/someone/mac",
                "--state-dir",
                "/Users/someone/hub",
                "--allow",
                "all",
                "--demo",
                "--detached",
                "--android-only",
                "--boot-avd",
                "Test_AVD",
                "--browser-network-capture",
                "--allow-display-sleep",
                "--fleet-agent-access",
            ],
        )
        .unwrap()
        .action
        else {
            panic!("hub plans a Hub action");
        };
        assert_eq!(
            request.mac,
            Some(Box::new(crate::serve::Request {
                web: true,
                web_port: Some(0),
                allow: Some("all".into()),
                state_dir: Some("/Users/someone/mac".into()),
                android_only: true,
                boot_avds: vec!["Test_AVD".into()],
                demo: true,
                detached: true,
                browser_network_capture: true,
                allow_display_sleep: true,
                fleet_agent_access: true,
                fleet_agents_only: false,
                lab_devices: false,
                components: Default::default(),
                auto_enroll: false,
                fleet_avd_idle_exit: false,
                fleet_simulator: None,
                fleet_emulator: None,
                fleet_emulator_hardware: None,
                fleet_baseline_pin: None,
                fleet_create: None,
                fleet_simulator_sandbox: None,
                fleet_prepare: false,
                fleet_worker_pool: None,
                fleet_worker_limit: None,
                fleet_worker_warm: false,
                fleet_worker_idle: None,
                recover_simulators: false,
                ..Default::default()
            }))
        );
        assert_eq!(
            request.settings.state_dir,
            Some("/Users/someone/hub".into())
        );
        assert_eq!(
            built("hub", &["serve", "--join", "--port", "x"]).unwrap_err(),
            "--port must be an integer from 0 through 65535"
        );
        assert!(
            built(
                "hub",
                &[
                    "serve",
                    "--join",
                    "--android-only",
                    "--device-set",
                    "/Users/someone/set"
                ]
            )
            .is_err()
        );
    }

    #[test]
    fn clipboard_reads_or_sets_without_pasting() {
        assert_eq!(
            tool_and_args("clipboard", &[]),
            ("get_pasteboard".into(), json!({}))
        );
        assert_eq!(
            tool_and_args("clipboard", &["get"]),
            ("get_pasteboard".into(), json!({}))
        );
        assert_eq!(
            tool_and_args("clipboard", &["set", "Xin chào"]),
            (
                "paste_text".into(),
                json!({"text": "Xin chào", "insert": false})
            )
        );
        assert!(built("clipboard", &["get", "extra"]).is_err());
        assert!(built("clipboard", &["set"]).is_err());
        assert!(built("clipboard", &["send", "text"]).is_err());
        assert!(built("clipboard", &["copy"]).is_err());
    }

    #[test]
    fn devices_lists_selects_and_removes() {
        assert_eq!(
            tool_and_args("devices", &[]),
            ("list_devices".into(), json!({}))
        );
        assert_eq!(
            tool_and_args("devices", &["list", "--booted"]),
            ("list_devices".into(), json!({"state": "booted"}))
        );
        assert_eq!(
            tool_and_args("devices", &["select", "iPhone 17"]),
            ("select_device".into(), json!({"device": "iPhone 17"}))
        );
        // Left out, the server picks the one booted device.
        assert_eq!(
            tool_and_args("devices", &["select"]),
            ("select_device".into(), json!({}))
        );
        assert_eq!(
            tool_and_args("devices", &["remove", "Old iPad"]),
            (
                "remove_device_from_list".into(),
                json!({"device": "Old iPad"})
            )
        );
        assert_eq!(
            tool_and_args("devices", &["remove", "-d", "Old iPad"]),
            (
                "remove_device_from_list".into(),
                json!({"device": "Old iPad"})
            )
        );
        assert!(
            plan_for("devices", &["remove"])
                .unwrap_err()
                .contains("missing device")
        );
        assert_eq!(
            tool_and_args("devices", &["unpair", "Test Phone"]),
            ("unpair_device".into(), json!({"device": "Test Phone"}))
        );
        assert_eq!(
            tool_and_args("devices", &["unpair", "-d", "Test Phone"]),
            ("unpair_device".into(), json!({"device": "Test Phone"}))
        );
        // Never the one booted device: a device must be named.
        assert!(
            plan_for("devices", &["unpair"])
                .unwrap_err()
                .contains("missing device to unpair")
        );
        assert!(plan_for("devices", &["unpair", "--booted"]).is_err());
        assert!(plan_for("devices", &["select", "--booted"]).is_err());
        assert!(
            plan_for("devices", &["hide", "x"])
                .unwrap_err()
                .contains("unknown action")
        );
        assert!(plan_for("devices", &["list", "x"]).is_err());
    }

    #[test]
    fn mirror_starts_stops_and_reconnects() {
        for (verb, tool) in [
            ("start", "start_mirroring"),
            ("stop", "stop_mirroring"),
            ("reconnect", "reconnect_mirroring"),
        ] {
            assert_eq!(tool_and_args("mirror", &[verb]), (tool.into(), json!({})));
            assert_eq!(
                tool_and_args("mirror", &[verb, "Pixel 9"]),
                (tool.into(), json!({"device": "Pixel 9"}))
            );
        }
        assert!(plan_for("mirror", &[]).is_err());
        assert!(plan_for("mirror", &["pause"]).is_err());
    }

    #[test]
    fn control_turns_on_and_off_for_a_named_device() {
        assert_eq!(
            tool_and_args("control", &["on", "Test iPhone"]),
            (
                "set_up_device_control".into(),
                json!({"device": "Test iPhone"})
            )
        );
        assert_eq!(
            tool_and_args(
                "control",
                &[
                    "on",
                    "Test iPhone",
                    "--team",
                    "ABCDE12345",
                    "--bundle-prefix",
                    "com.example"
                ]
            ),
            (
                "set_up_device_control".into(),
                json!({"device": "Test iPhone", "team": "ABCDE12345", "bundle_prefix": "com.example"})
            )
        );
        assert_eq!(
            tool_and_args("control", &["off", "-d", "Test iPhone"]),
            (
                "remove_device_control".into(),
                json!({"device": "Test iPhone"})
            )
        );
        // Never whichever device happens to be booted.
        assert!(
            plan_for("control", &["on"])
                .unwrap_err()
                .contains("missing device")
        );
        assert!(plan_for("control", &[]).is_err());
        assert!(
            plan_for("control", &["off", "Test iPhone", "--team", "ABCDE12345"])
                .unwrap_err()
                .contains("only apply to `control on`")
        );
        assert!(
            plan_for("control", &["toggle", "Test iPhone"])
                .unwrap_err()
                .contains("use on or off")
        );
    }

    #[test]
    fn settings_lists_and_sets() {
        assert_eq!(
            tool_and_args("settings", &[]),
            ("get_tether_settings".into(), json!({}))
        );
        assert_eq!(
            tool_and_args("settings", &["list"]),
            ("get_tether_settings".into(), json!({}))
        );
        assert_eq!(
            tool_and_args("settings", &["set", "appearance", "dark"]),
            (
                "set_tether_setting".into(),
                json!({"key": "appearance", "value": "dark"})
            )
        );
        assert!(plan_for("settings", &["set"]).is_err());
        assert!(plan_for("settings", &["set", "appearance"]).is_err());
        assert!(plan_for("settings", &["set", "a", "b", "c"]).is_err());
        assert!(plan_for("settings", &["list", "x"]).is_err());
        assert!(
            plan_for("settings", &["reset", "x"])
                .unwrap_err()
                .contains("use list or set")
        );
    }

    #[test]
    fn diagnostics_writes_to_the_default_or_a_given_folder() {
        assert_eq!(
            tool_and_args("diagnostics", &[]),
            ("export_diagnostics".into(), json!({}))
        );
        assert_eq!(
            tool_and_args("diagnostics", &["--output", "/tmp/reports"]),
            (
                "export_diagnostics".into(),
                json!({"folder": "/tmp/reports"})
            )
        );
        let (_, args) = tool_and_args("diagnostics", &["-o", "reports"]);
        assert!(args["folder"].as_str().unwrap().starts_with('/'));
        assert!(plan_for("diagnostics", &["extra"]).is_err());
    }

    #[test]
    fn app_and_mcp_never_go_through_the_socket() {
        assert_eq!(
            built("app", &["open", "--hidden"]).unwrap().action,
            Action::App(AppVerb::Open {
                hidden: true,
                headless: false
            })
        );
        assert_eq!(
            built("app", &["quit"]).unwrap().action,
            Action::App(AppVerb::Quit)
        );
        assert!(built("app", &["quit", "--hidden"]).is_err());
        assert!(built("app", &["open", "--no-launch"]).is_err());
        assert!(built("app", &[]).is_err());
        assert!(built("app", &["restart"]).is_err());

        assert_eq!(
            built("mcp", &[]).unwrap().action,
            Action::Mcp(McpVerb::Status)
        );
        assert_eq!(
            built("mcp", &["status"]).unwrap().action,
            Action::Mcp(McpVerb::Status)
        );
        assert_eq!(
            built("mcp", &["on"]).unwrap().action,
            Action::Mcp(McpVerb::On)
        );
        assert_eq!(
            built("mcp", &["off"]).unwrap().action,
            Action::Mcp(McpVerb::Off)
        );
        assert_eq!(
            built("mcp", &["config"]).unwrap().action,
            Action::Mcp(McpVerb::Config)
        );
        assert_eq!(
            built("mcp", &["setup", "claude", "--print"])
                .unwrap()
                .action,
            Action::Mcp(McpVerb::Setup {
                agent: SetupAgent::Claude,
                print: true,
                headless: false
            })
        );
        assert_eq!(
            built("mcp", &["setup", "codex"]).unwrap().action,
            Action::Mcp(McpVerb::Setup {
                agent: SetupAgent::Codex,
                print: false,
                headless: false
            })
        );
        assert_eq!(
            built("mcp", &["setup", "codex", "--headless", "--print"])
                .unwrap()
                .action,
            Action::Mcp(McpVerb::Setup {
                agent: SetupAgent::Codex,
                print: true,
                headless: true
            })
        );
        assert!(built("mcp", &["on", "--headless"]).is_err());
        assert_eq!(
            built("app", &["open", "--headless"]).unwrap().action,
            Action::App(AppVerb::Open {
                hidden: false,
                headless: true
            })
        );
        assert!(built("app", &["quit", "--headless"]).is_err());
        assert!(built("app", &["open", "--headless", "--hidden"]).is_err());
        assert!(built("mcp", &["setup"]).is_err());
        assert!(built("mcp", &["setup", "cursor"]).is_err());
        assert!(built("mcp", &["on", "--print"]).is_err());
        assert!(built("mcp", &["on", "now"]).is_err());
        assert!(built("mcp", &["toggle"]).is_err());
    }

    #[test]
    fn help_for_headless_says_which_actions_are_asked_every_time() {
        let command = COMMANDS.iter().find(|c| c.name == "headless").unwrap();
        let help = crate::help::command(command);
        assert!(
            help.contains(
                "evaluate_webview_js and write_app_file with source are asked every time"
            ),
            "{help}"
        );
        assert!(
            help.contains("start_browser_pairing takes only y and n"),
            "{help}"
        );
        assert!(
            help.contains("d (don't ask again for that agent, saved)"),
            "{help}"
        );
        assert!(help.contains("with no a"), "{help}");
        assert!(help.contains("name those to allow them"), "{help}");
    }

    #[test]
    fn remote_management_requires_an_explicit_scope() {
        for (words, expected) in [
            (vec!["clients"], json!({"action":"clients"})),
            (vec!["rotate"], json!({"action":"rotate"})),
            (
                vec!["disconnect", "abcd"],
                json!({"action":"disconnect","id":"abcd"}),
            ),
            (
                vec!["disconnect", "--all"],
                json!({"action":"disconnect_all"}),
            ),
        ] {
            assert!(built("remote", &words).unwrap().never_launches);
            assert_eq!(
                tool_and_args("remote", &words),
                ("manage_browser_clients".into(), expected)
            );
        }
        for words in [
            vec!["disconnect"],
            vec!["disconnect", "abc", "--all"],
            vec!["clients", "--all"],
            vec!["rotate", "--network"],
            vec!["clients", "--allow-host", "example.org"],
            vec!["browser", "abc"],
        ] {
            assert!(built("remote", &words).is_err());
        }
    }

    #[test]
    fn remote_browser_reads_its_options_and_never_starts_tether() {
        let plan = built("remote", &["browser"]).unwrap();
        assert_eq!(
            plan.action,
            Action::RemoteBrowser(crate::remote_browser::Request::default())
        );
        assert!(plan.never_launches);
        assert_eq!(
            built(
                "remote",
                &[
                    "browser",
                    "--network",
                    "--allow-host",
                    "mac.example.ts.net",
                    "--allow-host=proxy.example.com:8443",
                    "--json"
                ]
            )
            .unwrap()
            .action,
            Action::RemoteBrowser(crate::remote_browser::Request {
                network: true,
                tailscale: false,
                allow_hosts: vec!["mac.example.ts.net".into(), "proxy.example.com:8443".into()],
                tunnel: false,
                public_origin: None,
            })
        );
        assert_eq!(
            built("remote", &["browser", "--tunnel"]).unwrap().action,
            Action::RemoteBrowser(crate::remote_browser::Request {
                network: false,
                tailscale: false,
                allow_hosts: Vec::new(),
                tunnel: true,
                public_origin: None,
            })
        );
        assert_eq!(
            built(
                "remote",
                &["browser", "--public-origin", "https://sim.example.com"]
            )
            .unwrap()
            .action,
            Action::RemoteBrowser(crate::remote_browser::Request {
                network: false,
                tailscale: false,
                allow_hosts: vec!["sim.example.com".into()],
                tunnel: false,
                public_origin: Some(
                    crate::remote_connect::RemoteUrl::public_origin("https://sim.example.com")
                        .unwrap()
                ),
            })
        );
        assert!(
            built(
                "remote",
                &[
                    "browser",
                    "--tunnel",
                    "--public-origin",
                    "https://sim.example.com"
                ]
            )
            .unwrap_err()
            .contains("not both")
        );
        assert!(built("remote", &[]).unwrap_err().contains("missing action"));
        assert!(
            built("remote", &["iphone"])
                .unwrap_err()
                .contains("unknown action \"iphone\"")
        );
        assert!(
            built("remote", &["browser", "-d", "iPhone"])
                .unwrap_err()
                .contains("--device makes no sense")
        );
        assert!(
            built("remote", &["browser", "--allow-host", "a b"])
                .unwrap_err()
                .contains("is not a host name")
        );
        let help = crate::help::command(find("remote").unwrap());
        assert!(
            help.contains("ssh") || help.contains("SSH forward"),
            "{help}"
        );
        assert!(help.contains("--allow start_browser_pairing"), "{help}");
    }

    #[test]
    fn headless_reads_its_options_and_refuses_the_ones_that_make_no_sense() {
        assert_eq!(
            built("headless", &[]).unwrap().action,
            Action::Headless(crate::headless::Request {
                allow: None,
                notifications: true,
                device_set: None,
                remote_browser: None
            })
        );
        let plan = built(
            "headless",
            &[
                "--allow",
                "open_url,install_app",
                "--no-notifications",
                "--json",
                "--verbose",
                "--socket",
                "/tmp/x.sock",
            ],
        )
        .unwrap();
        assert_eq!(
            plan.action,
            Action::Headless(crate::headless::Request {
                allow: Some("open_url,install_app".into()),
                notifications: false,
                device_set: None,
                remote_browser: None
            })
        );
        assert!(plan.never_launches);
        assert_eq!(
            built("headless", &["--allow=all"]).unwrap().action,
            Action::Headless(crate::headless::Request {
                allow: Some("all".into()),
                notifications: true,
                device_set: None,
                remote_browser: None
            })
        );
        assert!(
            built("headless", &["--allow"])
                .unwrap_err()
                .contains("needs a value")
        );
    }

    #[test]
    fn serve_reads_its_options_and_validates_ports() {
        let plan = built(
            "serve",
            &[
                "--allow",
                "open_url",
                "--http-port",
                "48630",
                "--demo",
                "--detached",
                "--device-set",
                "/tmp/sims",
                "--state-dir",
                "/tmp/state",
            ],
        )
        .unwrap();
        assert!(plan.never_launches);
        assert_eq!(
            plan.action,
            Action::Serve(Box::new(crate::serve::Request {
                settings: Default::default(),
                allow: Some("open_url".into()),
                device_set: Some("/tmp/sims".into()),
                state_dir: Some("/tmp/state".into()),
                http_port: Some(48630),
                web: true,
                web_port: None,
                web_root: None,
                web_api_only: false,
                android_only: false,
                boot_avds: Vec::new(),
                network: false,
                tailscale: false,
                allow_hosts: Vec::new(),
                tunnel: false,
                public_origin: None,
                demo: true,
                detached: true,
                browser_network_capture: false,
                browser_saved_passcodes: false,
                hub: None,
                hub_token_file: None,
                hub_headers_file: None,
                fleet_agent_access: false,
                fleet_agent_files: false,
                fleet_agent_ports: false,
                fleet_agent_port_list: None,
                fleet_agent_screen: false,
                fleet_agent_adb: false,
                screen_previews: false,
                hub_updates: false,
                fleet_agents_only: false,
                lab_devices: false,
                components: Default::default(),
                auto_enroll: false,
                fleet_avd_idle_exit: false,
                fleet_simulator: None,
                fleet_emulator: None,
                fleet_emulator_hardware: None,
                fleet_baseline_pin: None,
                fleet_create: None,
                fleet_simulator_sandbox: None,
                fleet_prepare: false,
                fleet_worker_pool: None,
                fleet_worker_limit: None,
                fleet_worker_warm: false,
                fleet_worker_idle: None,
                recover_simulators: false,
                allow_display_sleep: false,
                real_devices: None,
                device_sessions: false,
                session_grace: None,
                load_limit: None,
                agent_devices: None,
                device_sound: None,
                browser_microphone: false,
                run_goal: false,
            }))
        );
        assert_eq!(
            built(
                "serve",
                &[
                    "--port",
                    "48635",
                    "--network",
                    "--browser-network-capture",
                    "--browser-saved-passcodes",
                    "--public-origin",
                    "https://sim.example.com"
                ]
            )
            .unwrap()
            .action,
            Action::Serve(Box::new(crate::serve::Request {
                settings: Default::default(),
                allow: None,
                device_set: None,
                state_dir: None,
                http_port: None,
                web: true,
                web_port: Some(48635),
                web_root: None,
                web_api_only: false,
                android_only: false,
                boot_avds: Vec::new(),
                network: true,
                tailscale: false,
                allow_hosts: vec!["sim.example.com".into()],
                tunnel: false,
                public_origin: Some(
                    crate::remote_connect::RemoteUrl::public_origin("https://sim.example.com")
                        .unwrap()
                ),
                demo: false,
                detached: false,
                browser_network_capture: true,
                browser_saved_passcodes: true,
                hub: None,
                hub_token_file: None,
                hub_headers_file: None,
                fleet_agent_access: false,
                fleet_agent_files: false,
                fleet_agent_ports: false,
                fleet_agent_port_list: None,
                fleet_agent_screen: false,
                fleet_agent_adb: false,
                screen_previews: false,
                hub_updates: false,
                fleet_agents_only: false,
                lab_devices: false,
                components: Default::default(),
                auto_enroll: false,
                fleet_avd_idle_exit: false,
                fleet_simulator: None,
                fleet_emulator: None,
                fleet_emulator_hardware: None,
                fleet_baseline_pin: None,
                fleet_create: None,
                fleet_simulator_sandbox: None,
                fleet_prepare: false,
                fleet_worker_pool: None,
                fleet_worker_limit: None,
                fleet_worker_warm: false,
                fleet_worker_idle: None,
                recover_simulators: false,
                allow_display_sleep: false,
                real_devices: None,
                device_sessions: false,
                session_grace: None,
                load_limit: None,
                agent_devices: None,
                device_sound: None,
                browser_microphone: false,
                run_goal: false,
            }))
        );
        assert!(
            built("serve", &["--no-web", "--tunnel"])
                .unwrap_err()
                .contains("--no-web")
        );
        let Action::Serve(joined) = built(
            "serve",
            &[
                "--hub",
                "https://fleet.example.com",
                "--hub-token-file",
                "/tmp/hub-token",
                "--allow-display-sleep",
            ],
        )
        .unwrap()
        .action
        else {
            panic!("serve plans a Serve action");
        };
        assert_eq!(joined.hub.as_deref(), Some("https://fleet.example.com"));
        assert_eq!(joined.hub_token_file.as_deref(), Some("/tmp/hub-token"));
        assert!(joined.allow_display_sleep);
        assert!(!joined.fleet_agent_access && !joined.fleet_agents_only);
        let dedicated = ["--hub", "https://fleet.example.com", "--fleet-agents-only"];
        assert!(built("serve", &dedicated).is_err());
        assert!(built("hub", &["serve", "--join", "--fleet-agents-only"]).is_err());
        let dedicated = [dedicated.as_slice(), &["--fleet-agent-access"]].concat();
        let idle = [&dedicated[..], &["--fleet-avd-idle-exit"]].concat();
        assert!(built("serve", &idle).is_err());
        let managed = [&idle[..], &["--android-only"]].concat();
        assert!(
            matches!(built("serve", &managed).unwrap().action, Action::Serve(request) if request.fleet_avd_idle_exit)
        );
        for extra in [
            vec!["--demo"],
            vec!["--boot-avd", "Phone"],
            vec!["--fleet-emulator", "phone@runtime"],
        ] {
            assert!(built("serve", &[&managed[..], &extra].concat()).is_err());
        }
        assert!(
            matches!(built("serve", &dedicated).unwrap().action, Action::Serve(request) if request.fleet_agents_only)
        );
        assert!(
            built(
                "serve",
                &[&dedicated[..], &["--http-port", "1234"]].concat()
            )
            .is_err()
        );
        for value in ["phone", "@runtime", "phone@", "a@b@c"] {
            assert!(
                built(
                    "serve",
                    &[&dedicated[..], &["--fleet-simulator", value]].concat()
                )
                .is_err()
            );
        }
        let emulator = [&dedicated[..], &["--fleet-emulator", "phone@image"]].concat();
        assert!(matches!(built("serve", &emulator).unwrap().action,
            Action::Serve(request) if request.fleet_emulator.as_deref() == Some("phone@image")));
        let slots = ["--fleet-worker-pool", "/tmp/private pool"];
        assert!(built("serve", &[&dedicated[..], &slots].concat()).is_err());
        assert!(built("serve", &[&emulator[..], &slots, &slots].concat()).is_err());
        assert!(
            built(
                "serve",
                &[&emulator[..], &["--fleet-worker-pool", "relative"]].concat()
            )
            .is_err()
        );
        assert!(
            matches!(built("serve", &[&emulator[..], &slots].concat()).unwrap().action,
            Action::Serve(request) if request.fleet_worker_pool.as_deref() == Some("/tmp/private pool"))
        );
        let idle = ["--fleet-worker-idle", "15m"];
        let warm = ["--fleet-worker-warm"];
        let pool = [&emulator[..], &idle, &warm, &["--fleet-worker-limit", "2"]].concat();
        assert!(built("serve", &pool).is_err());
        let mut detached = [pool.as_slice(), &["--detached"]].concat();
        assert!(matches!(built("serve", &detached).unwrap().action,
            Action::Serve(request) if request.fleet_worker_limit.as_deref() == Some("2")));
        for invalid in ["0", "02", "-1", "17", "all"] {
            let index = detached.len() - 2;
            detached[index] = invalid;
            assert!(built("serve", &detached).is_err());
        }
        assert!(built("serve", &[&emulator[..], &warm].concat()).is_err());
        assert!(
            matches!(built("serve", &[&emulator[..], &warm, &idle].concat()).unwrap().action,
            Action::Serve(request) if request.fleet_worker_warm)
        );
        // Ending a broken simulator service is off unless the operator asks for it.
        assert!(matches!(built("serve", &[]).unwrap().action,
            Action::Serve(request) if !request.recover_simulators));
        assert!(
            matches!(built("serve", &["--recover-simulators"]).unwrap().action,
            Action::Serve(request) if request.recover_simulators)
        );
        assert!(built("serve", &[&dedicated[..], &idle].concat()).is_err());
        assert!(
            built(
                "serve",
                &[&emulator[..], &["--fleet-worker-idle", "9s"]].concat()
            )
            .is_err()
        );
        assert!(
            matches!(built("serve", &[&emulator[..], &idle].concat()).unwrap().action,
            Action::Serve(request) if request.fleet_worker_idle.as_deref() == Some("15m"))
        );
        assert!(
            built(
                "hub",
                &[
                    "serve",
                    "--join",
                    "--fleet-agent-access",
                    "--fleet-agents-only",
                    "--fleet-simulator",
                    "phone@ios",
                    "--fleet-worker-idle",
                    "24h"
                ]
            )
            .is_ok()
        );
        for extra in [
            vec!["--demo"],
            vec!["--fleet-simulator", "phone@runtime"],
            vec!["--boot-avd", "shared"],
        ] {
            assert!(built("serve", &[&emulator[..], &extra].concat()).is_err());
        }
        let slot = [&dedicated[..], &["--fleet-simulator", "phone@runtime"]].concat();
        assert!(
            matches!(built("serve", &slot).unwrap().action, Action::Serve(request) if request.fleet_simulator.as_deref() == Some("phone@runtime"))
        );
        assert!(
            built("serve", &[&slot[..], &["--simulator-window"]].concat())
                .unwrap_err()
                .contains("--simulator-window is for a Mac that serves its own devices")
        );
        for extra in [
            vec!["--demo"],
            vec!["--android-only"],
            vec!["--device-set", "/tmp/set"],
            vec!["--boot-avd", "avd"],
        ] {
            assert!(built("serve", &[&slot[..], &extra].concat()).is_err());
        }
        let flags = ["--hub", "https://fleet.example.com", "--fleet-agent-access"];
        assert!(
            matches!(built("serve", &flags).unwrap().action, Action::Serve(request) if request.fleet_agent_access)
        );
        assert!(built("serve", &["--fleet-agent-access"]).is_err());
        assert!(built("serve", &[flags.as_slice(), &["--real-devices"]].concat()).is_err());
        assert!(
            built("serve", &["--allow-display-sleep"])
                .unwrap_err()
                .contains("needs --hub")
        );
        // Real devices: the daemon decides unless one of the two is given; both are refused.
        let real = |args: &[&str]| match built("serve", args).unwrap().action {
            Action::Serve(request) => request.real_devices,
            _ => panic!("serve plans a Serve action"),
        };
        assert_eq!(real(&[]), None);
        assert_eq!(real(&["--real-devices"]), Some(true));
        assert_eq!(real(&["--no-real-devices"]), Some(false));
        assert!(
            built("serve", &["--real-devices", "--no-real-devices"])
                .unwrap_err()
                .contains("cannot be used together")
        );
        // Device sessions: off unless asked for (a joined daemon turns them on by itself), with
        // the grace period checked here and passed on in seconds.
        let sessions = |args: &[&str]| match built("serve", args).unwrap().action {
            Action::Serve(request) => (request.device_sessions, request.session_grace),
            _ => panic!("serve plans a Serve action"),
        };
        assert_eq!(sessions(&[]), (false, None));
        assert_eq!(
            sessions(&["--device-sessions", "--session-grace", "90s"]),
            (true, Some(90))
        );
        assert_eq!(sessions(&["--session-grace", "2m"]), (false, Some(120)));
        let sound = |args: &[&str]| match built("serve", args).unwrap().action {
            Action::Serve(request) => request.device_sound,
            _ => panic!("serve plans a Serve action"),
        };
        assert_eq!(sound(&[]), None);
        assert_eq!(sound(&["--device-sound"]), Some(true));
        assert_eq!(sound(&["--no-device-sound"]), Some(false));
        // run_goal: off unless asked for, and never over the demo's pictures.
        let goals = |args: &[&str]| match built("serve", args).unwrap().action {
            Action::Serve(request) => request.run_goal,
            _ => panic!("serve plans a Serve action"),
        };
        assert!(!goals(&[]));
        assert!(goals(&["--run-goal"]));
        assert!(
            built("serve", &["--run-goal", "--demo"])
                .unwrap_err()
                .contains("--demo")
        );
        let Action::Hub(plan) = built("hub", &["serve", "--join", "--device-sound"])
            .unwrap()
            .action
        else {
            panic!("expected the hub command")
        };
        assert_eq!(plan.mac.unwrap().device_sound, Some(true));
        // A flag that stands for a setting's `on`.
        let window = |args: &[&str]| match built("serve", args).unwrap().action {
            Action::Serve(request) => request.settings.get("simulator-window").cloned(),
            _ => panic!("serve plans a Serve action"),
        };
        assert_eq!(window(&[]), None);
        assert_eq!(window(&["--simulator-window"]).as_deref(), Some("on"));
        assert!(built("hub", &["serve", "--simulator-window"]).is_err());
        let Action::Hub(plan) = built("hub", &["serve", "--join", "--browser-microphone"])
            .unwrap()
            .action
        else {
            panic!("expected the hub command")
        };
        assert!(plan.mac.unwrap().browser_microphone);
        assert!(built("hub", &["serve", "--browser-microphone"]).is_err());
        assert!(built("serve", &["--no-web", "--browser-microphone"]).is_err());
        // A device of a fleet has no unlock, so nothing starts that would look as if it had.
        assert_eq!(
            built(
                "serve",
                &[
                    "--hub",
                    "https://fleet.example.com",
                    "--browser-saved-passcodes"
                ]
            )
            .err()
            .unwrap(),
            "--browser-saved-passcodes does not work with --hub: devices of a fleet have no unlock."
        );
        assert!(built("hub", &["serve", "--join", "--browser-saved-passcodes"]).is_err());
        assert!(built("hub", &["serve", "--device-sound"]).is_err());
        assert!(built("hub", &["admin", "init"]).is_ok());
        assert!(
            built("serve", &["--device-sound", "--no-device-sound"])
                .unwrap_err()
                .contains("cannot be used together")
        );
        assert!(
            built("serve", &["--session-grace", "5s"])
                .unwrap_err()
                .contains("from 10s to 24h")
        );
        // The load limit and the agents' cap, checked here and passed on as the daemon reads them.
        let admission = |args: &[&str]| match built("serve", args).unwrap().action {
            Action::Serve(request) => (request.load_limit, request.agent_devices),
            _ => panic!("serve plans a Serve action"),
        };
        assert_eq!(admission(&[]), (None, None));
        assert_eq!(
            admission(&["--load-limit", "60%", "--agent-devices", "3"]),
            (Some("60".into()), Some(3))
        );
        assert_eq!(
            admission(&["--load-limit", "off", "--agent-devices", "auto"]),
            (Some("off".into()), None)
        );
        for wrong in [["--load-limit", "100"], ["--agent-devices", "0"]] {
            assert!(built("serve", &wrong).unwrap_err().contains(wrong[0]));
        }
        let Action::Hub(offered) = built("hub", &["serve", "--join", "--real-devices"])
            .unwrap()
            .action
        else {
            panic!("hub plans a Hub action");
        };
        assert_eq!(offered.mac.unwrap().real_devices, Some(true));
        assert!(
            built("hub", &["serve", "--real-devices"])
                .unwrap_err()
                .contains("--join")
        );
        assert!(
            built("hub", &["serve", "--allow-display-sleep"])
                .unwrap_err()
                .contains("--join")
        );
        assert!(
            built("serve", &["--no-web", "--hub", "https://fleet.example.com"])
                .unwrap_err()
                .contains("--no-web")
        );
        assert!(
            built("serve", &["--hub", "https://fleet.example.com", "--tunnel"])
                .unwrap_err()
                .contains("--tunnel")
        );
        assert!(
            built("serve", &["--hub-token-file", "/tmp/hub-token"])
                .unwrap_err()
                .contains("needs --hub")
        );
        assert!(
            built(
                "serve",
                &["--tunnel", "--public-origin", "https://sim.example.com"]
            )
            .unwrap_err()
            .contains("not both")
        );
        assert!(
            built("serve", &["--http-port", "bad"])
                .unwrap_err()
                .contains("--http-port")
        );
        assert!(
            built("serve", &["-d", "iPhone"])
                .unwrap_err()
                .contains("--device makes no sense")
        );
    }

    #[test]
    fn headless_error_cases_and_help() {
        assert!(
            built("headless", &["--port", "8080"])
                .unwrap_err()
                .contains("unknown option --port")
        );
        assert!(
            built("headless", &["--no-launch"])
                .unwrap_err()
                .contains("starts Tether itself")
        );
        assert!(built("headless", &["-d", "iPhone"]).is_err());
        assert!(built("headless", &["--timeout", "5"]).is_err());
        // Browser access for the run, with its own options only beside it.
        assert_eq!(
            built(
                "headless",
                &[
                    "--remote-browser",
                    "--network",
                    "--allow-host",
                    "mac.example.ts.net",
                    "--allow",
                    "start_browser_pairing"
                ]
            )
            .unwrap()
            .action,
            Action::Headless(crate::headless::Request {
                allow: Some("start_browser_pairing".into()),
                notifications: true,
                device_set: None,
                remote_browser: Some(crate::remote_browser::Request {
                    network: true,
                    tailscale: false,
                    allow_hosts: vec!["mac.example.ts.net".into()],
                    tunnel: false,
                    public_origin: None,
                }),
            })
        );
        for alone in [
            ["--network"].as_slice(),
            ["--allow-host", "mac.example.ts.net"].as_slice(),
        ] {
            assert!(
                built("headless", alone)
                    .unwrap_err()
                    .contains("only apply with --remote-browser"),
                "{alone:?}"
            );
        }
        assert!(
            built(
                "headless",
                &["--remote-browser", "--allow-host", "http://x/"]
            )
            .unwrap_err()
            .contains("is not a host name")
        );
        assert!(built("headless", &["now"]).is_err());
    }

    #[test]
    fn tailscale_is_a_flag_of_remote_browser_serve_and_headless() {
        let Action::RemoteBrowser(remote) =
            built("remote", &["browser", "--tailscale"]).unwrap().action
        else {
            panic!("not remote browser");
        };
        assert!(remote.tailscale && !remote.network);
        let Action::Serve(serve) = built("serve", &["--tailscale"]).unwrap().action else {
            panic!("not serve");
        };
        assert!(serve.tailscale && serve.web);
        assert!(
            built("serve", &["--no-web", "--tailscale"])
                .unwrap_err()
                .contains("--tailscale")
        );
        let Action::Headless(headless) = built("headless", &["--remote-browser", "--tailscale"])
            .unwrap()
            .action
        else {
            panic!("not headless");
        };
        assert!(headless.remote_browser.unwrap().tailscale);
        assert!(
            built("headless", &["--tailscale"])
                .unwrap_err()
                .contains("only apply with --remote-browser")
        );
    }

    #[test]
    fn status_mcp_logs_and_app_never_start_tether() {
        for (command, args) in [
            ("mcp", vec![]),
            ("mcp", vec!["on"]),
            ("logs", vec![]),
            ("app", vec!["quit"]),
            ("app", vec!["open"]),
        ] {
            assert!(
                built(command, &args).unwrap().never_launches,
                "{command} {args:?}"
            );
        }
        // `status` is handled before any connection, and never starts the app either.
        assert_eq!(built("status", &[]).unwrap().action, Action::Status);
        // Other commands start Tether when it is not running, unless told not to.
        assert!(!built("devices", &[]).unwrap().never_launches);
        assert!(!built("mirror", &["start"]).unwrap().never_launches);
    }

    #[test]
    fn watch_reads_its_options() {
        let request = |fps, native, force, view_only| {
            Action::Watch(crate::watch::Request {
                fps,
                native,
                force,
                view_only,
            })
        };
        assert_eq!(
            built("watch", &[]).unwrap().action,
            request(10, false, false, false)
        );
        assert_eq!(
            built("watch", &["--fps", "30", "--native", "--force"])
                .unwrap()
                .action,
            request(30, true, true, false)
        );
        assert_eq!(
            built("watch", &["--view-only"]).unwrap().action,
            request(10, false, false, true)
        );
        for bad in [
            &["--fps", "0"][..],
            &["--fps", "31"],
            &["--fps", "2.5"],
            &["--fps", "fast"],
            &["--json"],
        ] {
            assert!(plan_for("watch", bad).is_err(), "{bad:?}");
        }
    }

    #[test]
    fn names_are_unique_and_every_command_has_an_example() {
        let mut names: Vec<&str> = COMMANDS.iter().map(|c| c.name).collect();
        names.sort_unstable();
        let count = names.len();
        names.dedup();
        assert_eq!(names.len(), count);
        for cmd in COMMANDS {
            assert!(cmd.example.starts_with("tether "), "{}", cmd.name);
            assert!(!cmd.summary.is_empty());
        }
    }

    #[test]
    fn the_web_commands_call_their_tools() {
        assert_eq!(
            tool_and_args("webviews", &[]),
            ("list_webviews".into(), json!({}))
        );
        assert_eq!(
            tool_and_args("webviews", &["open", "PID:7/1"]),
            ("open_web_inspector".into(), json!({"page": "PID:7/1"}))
        );
        assert_eq!(
            tool_and_args("webviews", &["open"]),
            ("open_web_inspector".into(), json!({}))
        );
        assert_eq!(
            tool_and_args("webviews", &["open", "--page", "Safari"]),
            ("open_web_inspector".into(), json!({"page": "Safari"}))
        );
        assert_eq!(
            tool_and_args("web-element", &["#checkout"]),
            (
                "inspect_webview_element".into(),
                json!({"selector": "#checkout"})
            )
        );
        assert_eq!(
            tool_and_args("web-element", &["ul", "li", "--page", "PID:7/1"]),
            (
                "inspect_webview_element".into(),
                json!({"selector": "ul li", "page": "PID:7/1"})
            )
        );
        assert_eq!(
            tool_and_args("web-html", &[]),
            ("get_webview_html".into(), json!({}))
        );
        assert_eq!(
            tool_and_args(
                "web-html",
                &["form#login", "--max", "500", "--page", "Safari"]
            ),
            (
                "get_webview_html".into(),
                json!({"selector": "form#login", "max_length": 500, "page": "Safari"})
            )
        );
        assert_eq!(
            tool_and_args("web-console", &["--limit", "20"]),
            ("get_webview_console".into(), json!({"limit": 20}))
        );
        assert_eq!(
            tool_and_args("web-console", &["--page", "com.example.app"]),
            (
                "get_webview_console".into(),
                json!({"page": "com.example.app"})
            )
        );
        assert_eq!(
            tool_and_args("web-eval", &["document.title"]),
            (
                "evaluate_webview_js".into(),
                json!({"expression": "document.title"})
            )
        );
        assert_eq!(
            tool_and_args(
                "web-eval",
                &["1", "+", "1", "--page", "x", "--device", "iPhone"]
            ),
            (
                "evaluate_webview_js".into(),
                json!({"expression": "1 + 1", "page": "x"})
            )
        );
        // A script that starts with a dash after `--`.
        assert_eq!(
            tool_and_args("web-eval", &["--", "-1 + 2"]),
            (
                "evaluate_webview_js".into(),
                json!({"expression": "-1 + 2"})
            )
        );
    }

    #[test]
    fn the_web_commands_ask_for_what_is_missing_and_reject_bad_numbers() {
        assert!(
            plan_for("web-element", &[])
                .unwrap_err()
                .contains("missing CSS selector")
        );
        assert!(
            plan_for("web-eval", &[])
                .unwrap_err()
                .contains("missing JavaScript expression")
        );
        assert!(
            plan_for("web-html", &["--max", "lots"])
                .unwrap_err()
                .contains("--max must be a whole number")
        );
        assert!(plan_for("web-console", &["--limit", "-1"]).is_err());
        assert!(plan_for("web-console", &["extra"]).is_err());
        assert!(
            plan_for("webviews", &["extra"])
                .unwrap_err()
                .contains("webviews takes open or nothing")
        );
        assert!(plan_for("webviews", &["open", "a", "b"]).is_err());
        assert!(plan_for("web-element", &["a", "--wat"]).is_err());
    }

    #[test]
    fn alert_reads_without_words_and_answers_with_them() {
        assert_eq!(tool_and_args("alert", &[]), ("get_alert".into(), json!({})));
        assert_eq!(
            tool_and_args("alert", &["accept"]),
            ("handle_alert".into(), json!({"action": "accept"}))
        );
        assert_eq!(
            tool_and_args("alert", &["Don't", "Save"]),
            ("handle_alert".into(), json!({"action": "Don't Save"}))
        );
        assert_eq!(
            tool_and_args("alert", &["allowOnce", "--device", "iPhone"]),
            ("handle_alert".into(), json!({"action": "allowOnce"}))
        );
        // A label that starts with a dash needs the usual --.
        assert_eq!(
            tool_and_args("alert", &["--", "-1 day"]),
            ("handle_alert".into(), json!({"action": "-1 day"}))
        );
        assert!(plan_for("alert", &["--wat"]).is_err());
    }

    #[test]
    fn touch_commands_name_their_target() {
        assert_eq!(
            tool_and_args("tap", &["Sign In"]),
            ("tap".into(), json!({"label": "Sign In"}))
        );
        assert_eq!(
            tool_and_args("tap", &["--x", "201", "--y", "295.5"]),
            ("tap".into(), json!({"x": 201, "y": 295.5}))
        );
        assert_eq!(
            tool_and_args("long-press", &["--id", "photos", "--duration", "1200"]),
            (
                "long_press".into(),
                json!({"identifier": "photos", "duration_ms": 1200})
            )
        );
        assert!(plan_for("tap", &[]).is_err());
        assert!(plan_for("tap", &["Sign In", "--x", "1", "--y", "2"]).is_err());
        assert!(plan_for("tap", &["--x", "1"]).is_err());
        assert!(plan_for("tap", &["--x", "left", "--y", "2"]).is_err());
    }

    #[test]
    fn selectors_gestures_and_device_utilities() {
        for (cmd, args, tool, expected) in [
            (
                "tap",
                vec!["Save", "--role", "Button", "--state", "enabled"],
                "tap",
                json!({"label":"Save","role":"Button","state":"enabled"}),
            ),
            (
                "assert",
                vec!["disabled", "Save", "--role", "Button"],
                "assert_ui",
                json!({"predicate":"disabled","label":"Save","role":"Button"}),
            ),
            (
                "picker",
                vec!["@e2", "--value", "9", "--return-ui"],
                "set_picker_value",
                json!({"ref":"@e2","value":"9","return_ui":true}),
            ),
            (
                "slider",
                vec!["@e2", "--value", "75"],
                "set_slider",
                json!({"ref":"@e2","value":75}),
            ),
            (
                "drag",
                vec!["@e1", "@e2"],
                "drag",
                json!({"from":"@e1","to":"@e2"}),
            ),
            (
                "scroll",
                vec![
                    "down",
                    "--inside",
                    "#list",
                    "--until",
                    r#"{"label":"End","role":"Button"}"#,
                    "--max-passes",
                    "3",
                ],
                "scroll",
                json!({"direction":"down","inside":"#list","until":{"label":"End","role":"Button"},"max_passes":3}),
            ),
            (
                "biometric",
                vec!["face-id", "nonmatch"],
                "simulate_biometric",
                json!({"sensor":"face_id","action":"nonmatch"}),
            ),
            (
                "radio",
                vec!["mobile-data", "off"],
                "set_radio",
                json!({"radio":"mobile_data","enabled":false}),
            ),
            (
                "timezone",
                vec!["Asia/Singapore"],
                "set_time_zone",
                json!({"zone":"Asia/Singapore"}),
            ),
            (
                "contacts",
                vec!["import", "/tmp/test.vcf"],
                "import_contacts",
                json!({"path":"/tmp/test.vcf"}),
            ),
            ("photos", vec!["clear"], "clear_photos", json!({})),
            (
                "notifications",
                vec!["clear", "com.test"],
                "clear_notifications",
                json!({"bundle_id":"com.test"}),
            ),
            (
                "media-feed",
                vec!["--back", "/tmp/b.mov", "--front", "/tmp/f.mov"],
                "simulate_media",
                json!({"front":"/tmp/f.mov","back":"/tmp/b.mov"}),
            ),
            (
                "media-feed",
                vec!["--audio", "/tmp/mic.wav"],
                "simulate_media",
                json!({"audio":"/tmp/mic.wav"}),
            ),
            (
                "split-view",
                vec!["full-right"],
                "split_view",
                json!({"action":"full_right"}),
            ),
        ] {
            assert_eq!(tool_and_args(cmd, &args), (tool.into(), expected), "{cmd}");
        }
        for (cmd, args) in [
            ("slider", vec!["Music", "--value", "101"]),
            ("drag", vec!["@e1"]),
            ("scroll", vec!["down", "--max-passes", "3"]),
            ("assert", vec!["enabled"]),
            ("tap", vec!["@e1", "--role", "Button"]),
            ("media-feed", vec!["--stop", "--audio", "m.wav"]),
            ("radio", vec!["wifi", "offf"]),
            ("contacts", vec!["clear", "one"]),
            ("photos", vec!["list"]),
        ] {
            assert!(plan_for(cmd, &args).is_err(), "{cmd}");
        }
    }

    #[test]
    fn strokes_scrolls_and_pinches() {
        assert_eq!(
            tool_and_args(
                "swipe",
                &["--from", "200,600", "--to", "200,200", "--duration", "500"]
            ),
            (
                "swipe".into(),
                json!({"from_x": 200, "from_y": 600, "to_x": 200, "to_y": 200, "duration_ms": 500})
            )
        );
        assert_eq!(
            tool_and_args("swipe", &["--path", "1,2 3,4;5,6"]),
            (
                "swipe".into(),
                json!({"path": [{"x": 1, "y": 2}, {"x": 3, "y": 4}, {"x": 5, "y": 6}]})
            )
        );
        assert!(plan_for("swipe", &["--from", "1,2"]).is_err());
        assert_eq!(
            tool_and_args("scroll", &["Down", "--distance", "0.8"]),
            (
                "scroll".into(),
                json!({"direction": "down", "distance": 0.8})
            )
        );
        assert_eq!(
            tool_and_args("scroll", &["up", "--stop-before-lift"]),
            (
                "scroll".into(),
                json!({"direction":"up", "stop_before_lift":true})
            )
        );
        assert_eq!(
            tool_and_args("pinch", &["out"]),
            ("pinch".into(), json!({"scale": 0.5}))
        );
    }

    #[test]
    fn gesture_options_and_timed_samples() {
        for (words, expected) in [
            (
                vec!["rotate", "--degrees", "-90", "--duration", "500"],
                json!({"kind":"rotate","degrees":-90,"duration_ms":500}),
            ),
            (vec!["pan", "--dx", "40"], json!({"kind":"pan","dx":40})),
            (
                vec![
                    "transform",
                    "--dy",
                    "-40",
                    "--degrees",
                    "30",
                    "--scale",
                    "1.5",
                ],
                json!({"kind":"transform","dy":-40,"degrees":30,"scale":1.5}),
            ),
            (
                vec!["tap", "--x", "100", "--y", "200", "--radius", "25"],
                json!({"kind":"tap","x":100,"y":200,"radius":25}),
            ),
            (
                vec!["swipe", "--from", "200,600", "--to", "200,200"],
                json!({"kind":"swipe","from_x":200,"from_y":600,"to_x":200,"to_y":200}),
            ),
            (
                vec!["path", "--samples", "0:10,20:30,40 120:20,30:40,50"],
                json!({"kind":"path","samples":[
                    {"at_ms":0,"points":[{"x":10,"y":20},{"x":30,"y":40}]},
                    {"at_ms":120,"points":[{"x":20,"y":30},{"x":40,"y":50}]}
                ]}),
            ),
        ] {
            assert_eq!(
                tool_and_args("gesture", &words),
                ("gesture".into(), expected)
            );
        }
        let samples = json!([
            {"at_ms":0,"points":[{"x":10,"y":20}]},
            {"at_ms":50,"points":[{"x":20,"y":30}]}
        ]);
        assert_eq!(
            tool_and_args("gesture", &["path", "--samples", &samples.to_string()]),
            ("gesture".into(), json!({"kind":"path","samples":samples}))
        );
        for bad in [
            vec!["rotate"],
            vec!["pan", "--dx", "NaN"],
            vec!["tap", "--dx", "5"],
            vec!["swipe", "--from", "1,2"],
            vec!["path", "--samples", "0:1,2 100:3,4:5,6"],
            vec!["path", "--samples", "0:1,2 100:3,4", "--duration", "50"],
            vec!["path", "--samples", "0:1,2 100:3"],
        ] {
            assert!(plan_for("gesture", &bad).is_err(), "{bad:?}");
        }
    }

    #[test]
    fn fold_keyframes_take_offsets_and_angles() {
        let frames =
            json!([{"at_ms":0,"angle":0},{"at_ms":400,"angle":72.5},{"at_ms":1500,"angle":180}]);
        for input in ["0:0 400:72.5 1500:180".to_owned(), frames.to_string()] {
            assert_eq!(
                tool_and_args("fold", &["--keyframes", &input]),
                ("fold_timeline".into(), json!({"keyframes":frames}))
            );
        }
        assert!(plan_for("fold", &["open", "--keyframes", "0:0 800:180"]).is_err());
        for bad in ["0:0", "0:90 0:180", "0:90 1:190", "bad", "[bad"] {
            assert!(plan_for("fold", &["--keyframes", bad]).is_err(), "{bad}");
        }
    }

    #[test]
    fn type_can_empty_the_field_first() {
        assert_eq!(
            tool_and_args("type", &["--clear", ""]),
            ("type_text".into(), json!({"text": "", "clear": true}))
        );
    }

    #[test]
    fn crashes_can_wait_for_a_report() {
        assert_eq!(
            tool_and_args("crashes", &["--app", "Trailmix", "--wait", "60"]),
            (
                "list_crash_reports".into(),
                json!({"app": "Trailmix", "wait_seconds": 60})
            )
        );
        assert!(plan_for("crashes", &["--wait", "soon"]).is_err());
    }

    #[test]
    fn crash_reads_the_newest_report_in_one_step() {
        assert_eq!(
            tool_and_args("crash", &["--latest", "--app", "Trailmix", "--wait", "60"]),
            (
                "read_crash_report".into(),
                json!({"latest": true, "app": "Trailmix", "wait_seconds": 60})
            )
        );
        assert_eq!(
            tool_and_args("crash", &["--latest"]),
            ("read_crash_report".into(), json!({"latest": true}))
        );
        assert!(plan_for("crash", &["a.ips", "--latest"]).is_err());
        assert!(plan_for("crash", &["a.ips", "--wait", "5"]).is_err());
        assert!(plan_for("crash", &[]).is_err());
    }

    #[test]
    fn network_has_a_command_for_each_tool() {
        let cases: &[(&[&str], &str, Value)] = &[
            (&["start"], "network_start", json!({})),
            (&["stop"], "network_stop", json!({})),
            (&["status"], "network_status", json!({})),
            (&["clear"], "network_clear", json!({})),
            (&["requests"], "network_requests", json!({})),
            (
                &[
                    "requests", "--url", "api", "--method", "post", "--status", "4xx", "--after",
                    "7", "--limit", "5",
                ],
                "network_requests",
                json!({"url_contains": "api", "method": "post", "status": "4xx", "after_id": 7, "limit": 5}),
            ),
            (
                &[
                    "request",
                    "12",
                    "--body",
                    "response",
                    "--max-bytes",
                    "100",
                    "--curl",
                ],
                "network_request",
                json!({"id": "12", "body": "response", "max_body_bytes": 100, "curl": true}),
            ),
            (
                &["har", "--path", "/tmp/out.har"],
                "network_export_har",
                json!({"path": "/tmp/out.har"}),
            ),
            (&["har"], "network_export_har", json!({})),
            (
                &["conditions", "3g"],
                "network_set_conditions",
                json!({"preset": "3g"}),
            ),
            (
                &[
                    "conditions",
                    "--latency",
                    "300",
                    "--down",
                    "500",
                    "--up",
                    "100",
                    "--failure",
                    "10",
                    "--hosts",
                    "a.com,b.com",
                ],
                "network_set_conditions",
                json!({"latency_ms": 300, "download_kbps": 500, "upload_kbps": 100, "failure_percent": 10, "hosts": "a.com,b.com"}),
            ),
            (
                &["conditions", "--offline"],
                "network_set_conditions",
                json!({"offline": true}),
            ),
        ];
        for (args, tool, expected) in cases {
            assert_eq!(
                tool_and_args("network", args),
                ((*tool).to_owned(), expected.clone()),
                "{args:?}"
            );
        }
        for bad in [
            &[][..],
            &["fly"],
            &["start", "now"],
            &["request"],
            &["request", "1", "2"],
            &["conditions"],
            &["start", "--limit", "3"],
            &["requests", "--curl"],
            &["requests", "--limit", "many"],
        ] {
            assert!(plan_for("network", bad).is_err(), "{bad:?}");
        }
    }

    #[test]
    fn every_tool_has_a_command_or_a_reason_not_to() {
        for tool in tether_core::tools::Tool::ALL {
            let name = tool.name();
            let listed = TOOL_COMMANDS.iter().any(|(listed, _)| *listed == name);
            let excused = NO_COMMAND.iter().any(|(excused, _)| *excused == name);
            assert!(
                listed || excused,
                "{name} has no `tether` command. Add one to COMMANDS in commands.rs and list it in \
                 TOOL_COMMANDS, or add {name} to NO_COMMAND with the reason it needs none."
            );
            assert!(
                !(listed && excused),
                "{name} has a command now: take it off NO_COMMAND"
            );
        }
        for (name, reason) in NO_COMMAND {
            assert!(
                tether_core::tools::Tool::from_name(name).is_some(),
                "{name} on NO_COMMAND is not a tool"
            );
            assert!(!reason.is_empty(), "say why {name} has no command");
        }
    }

    /// The command line `words` calls `tool` with exactly `args`.
    fn maps(words: &[&str], tool: &str, args: Value) {
        assert_eq!(
            tool_and_args(words[0], &words[1..]),
            (tool.to_owned(), args),
            "tether {}",
            words.join(" ")
        );
    }

    #[test]
    fn the_clipboard_commands_name_their_tool() {
        maps(&["copy"], "copy_selection", json!({}));
        maps(&["copy", "--cut"], "copy_selection", json!({"cut": true}));
    }

    #[test]
    fn shared_caches_are_listed_and_built_by_runtime_or_device() {
        maps(&["sim-cache"], "list_simulator_runtimes", json!({}));
        maps(
            &["sim-cache", "list", "--json"],
            "list_simulator_runtimes",
            json!({"format": "json"}),
        );
        maps(
            &["sim-cache", "build", "iOS 26.3"],
            "build_shared_cache",
            json!({"runtime": "iOS 26.3"}),
        );
        maps(
            &["sim-cache", "build", "26.3"],
            "build_shared_cache",
            json!({"runtime": "26.3"}),
        );
        maps(
            &[
                "sim-cache",
                "build",
                "com.apple.CoreSimulator.SimRuntime.iOS-26-3",
            ],
            "build_shared_cache",
            json!({"runtime": "com.apple.CoreSimulator.SimRuntime.iOS-26-3"}),
        );
        maps(
            &["sim-cache", "build", "Test iPhone"],
            "build_shared_cache",
            json!({"device": "Test iPhone"}),
        );
        assert!(plan_for("sim-cache", &["build"]).is_err());
        assert!(plan_for("sim-cache", &["build", "26.3", "--device", "Test iPhone"]).is_err());
        assert!(plan_for("sim-cache", &["rebuild"]).is_err());
        maps(&["sim-info"], "describe_simulator", json!({}));
        maps(
            &["sim-info", "Test iPhone", "--json"],
            "describe_simulator",
            json!({"device": "Test iPhone", "format": "json"}),
        );
        maps(
            &["devices", "--json"],
            "list_devices",
            json!({"format": "json"}),
        );
    }

    #[test]
    fn a_shared_cache_build_waits_longer_than_other_commands() {
        let parse_for = |command: &str, args: &[&str]| {
            let cmd = find(command).unwrap();
            let args: Vec<String> = args.iter().map(|a| (*a).to_owned()).collect();
            let options: Vec<&Opt> = cmd.options.iter().chain(COMMON.iter()).collect();
            (cmd, parse(&args, &options).unwrap())
        };
        let (cmd, parsed) = parse_for("sim-cache", &["build", "26.3"]);
        assert_eq!(default_timeout_seconds(cmd, &parsed), Some(1800.0));
        let (cmd, parsed) = parse_for("sim-cache", &[]);
        assert_eq!(default_timeout_seconds(cmd, &parsed), None);
        let (cmd, parsed) = parse_for("restart", &["Test iPhone"]);
        assert_eq!(default_timeout_seconds(cmd, &parsed), None);
    }

    #[test]
    fn restarting_and_erasing_name_the_device_and_nothing_else() {
        maps(
            &["restart", "Test iPhone"],
            "restart_device",
            json!({"device": "Test iPhone"}),
        );
        maps(
            &["erase", "Test iPhone"],
            "erase_device",
            json!({"device": "Test iPhone"}),
        );
        assert!(plan_for("erase", &["Test iPhone", "another"]).is_err());
        maps(
            &["restart", "Test iPhone", "--slim"],
            "restart_device",
            json!({"device": "Test iPhone", "slim": true}),
        );
        maps(
            &["restart", "Test iPhone", "--full"],
            "restart_device",
            json!({"device": "Test iPhone", "slim": false}),
        );
        assert!(plan_for("restart", &["Test iPhone", "--slim", "--full"]).is_err());
    }

    #[test]
    fn device_settings_and_location() {
        maps(&["device-settings"], "get_device_settings", json!({}));
        maps(
            &["device-settings", "get", "--json"],
            "get_device_settings",
            json!({"format": "json"}),
        );
        maps(
            &["device-settings", "set", "text-size", "large"],
            "set_device_setting",
            json!({"setting": "text_size", "value": "large"}),
        );
        maps(
            &["device-settings", "set", "posture", "Half-Open"],
            "set_device_setting",
            json!({"setting": "posture", "value": "half_open"}),
        );
        maps(
            &["device-settings", "set", "airplane-mode", "on"],
            "set_device_setting",
            json!({"setting": "airplane_mode", "value": "on"}),
        );
        // Values with a hyphen of their own keep it.
        maps(
            &["device-settings", "set", "battery-status", "not-charging"],
            "set_device_setting",
            json!({"setting": "battery_status", "value": "not-charging"}),
        );
        assert!(refused("device-settings", &["set", "volume"]).contains("value"));
        assert!(refused("device-settings", &["reset"]).contains("get or set"));

        maps(
            &["location", "set", "51.5", "-0.12"],
            "set_location",
            json!({"latitude": 51.5, "longitude": -0.12}),
        );
        maps(
            &["location", "set", "-33.86,151.2"],
            "set_location",
            json!({"latitude": -33.86, "longitude": 151.2}),
        );
        maps(&["location", "clear"], "clear_location", json!({}));
        maps(
            &["location", "route", "-1,2", "3,-4", "--speed", "1.4"],
            "play_route",
            json!({"points": [
                {"latitude": -1, "longitude": 2},
                {"latitude": 3, "longitude": -4},
            ], "speed": 1.4}),
        );
        let file = std::env::temp_dir().join(format!("tether-route-{}.txt", std::process::id()));
        std::fs::write(&file, "1,2\n3,4\n").unwrap();
        maps(
            &["location", "route", "--file", file.to_str().unwrap()],
            "play_route",
            json!({"points": [
                {"latitude": 1, "longitude": 2},
                {"latitude": 3, "longitude": 4},
            ]}),
        );
        std::fs::remove_file(file).unwrap();
        assert!(refused("location", &["route", "1,2"]).contains("two points"));
        assert!(refused("location", &["set", "1"]).contains("longitude"));
        assert!(refused("location", &["clear", "--speed", "2"]).contains("--speed"));
    }

    #[test]
    fn push_status_bar_and_keychain() {
        let aps = json!({"aps": {"alert": {"title": "Hi", "body": "There"}, "badge": 2}});
        maps(
            &[
                "push",
                "com.example.A",
                "--title",
                "Hi",
                "--body",
                "There",
                "--badge",
                "2",
            ],
            "send_push_notification",
            json!({"bundle_id": "com.example.A", "payload": aps}),
        );
        maps(
            &["push", "com.example.A", r#"{"aps":{}}"#],
            "send_push_notification",
            json!({"bundle_id": "com.example.A", "payload": {"aps": {}}}),
        );
        // A payload that names its app needs no bundle id.
        maps(
            &[
                "push",
                r#"{"aps":{},"Simulator Target Bundle":"com.example.A"}"#,
            ],
            "send_push_notification",
            json!({"payload": {"aps": {}, "Simulator Target Bundle": "com.example.A"}}),
        );
        assert!(refused("push", &["com.example.A"]).starts_with("missing payload"));
        assert!(refused("push", &["com.example.A", "{"]).contains("not valid JSON"));
        assert!(
            refused("push", &["com.example.A", "x.json", "--title", "Hi"]).contains("not both")
        );

        maps(
            &["status-bar", "clean"],
            "set_status_bar",
            json!({"clean": true}),
        );
        maps(
            &[
                "status-bar",
                "set",
                "--time",
                "12:00",
                "--data-network",
                "5g",
                "--wifi-mode",
                "active",
                "--wifi-bars",
                "2",
                "--cellular-mode",
                "notSupported",
                "--cellular-bars",
                "4",
                "--operator",
                "",
                "--battery-state",
                "charging",
                "--battery-level",
                "40",
            ],
            "set_status_bar",
            json!({
                "time": "12:00", "data_network": "5g", "wifi_mode": "active", "wifi_bars": 2,
                "cellular_mode": "notSupported", "cellular_bars": 4, "operator_name": "",
                "battery_state": "charging", "battery_level": 40,
            }),
        );
        maps(&["status-bar", "clear"], "clear_status_bar", json!({}));
        assert!(refused("status-bar", &["set"]).contains("what to show"));
        assert!(refused("status-bar", &["clear", "--time", "1:00"]).contains("--time"));

        maps(&["keychain", "reset"], "reset_keychain", json!({}));
        assert!(refused("keychain", &[]).starts_with("missing action"));
        assert!(refused("keychain", &["empty"]).contains("use reset"));
    }

    #[test]
    fn calls_texts_and_emulators() {
        let number = "+15555550100";
        maps(
            &["incoming-call", number],
            "incoming_call",
            json!({"action": "ring", "number": number}),
        );
        maps(
            &["incoming-call", "end", number],
            "incoming_call",
            json!({"action": "end", "number": number}),
        );
        assert!(refused("incoming-call", &["end"]).contains("phone number"));
        maps(
            &["sms", number, "code", "123"],
            "incoming_sms",
            json!({"number": number, "text": "code 123"}),
        );
        assert!(refused("sms", &[number]).contains("message"));

        maps(
            &[
                "emulator", "edit", "Pixel", "--memory", "4096", "--cores", "4", "--boot", "cold",
            ],
            "edit_emulator",
            json!({"device": "Pixel", "memory_mb": 4096, "cores": 4, "boot": "cold"}),
        );
        maps(
            &["emulator", "edit", "--device", "Pixel", "--name", "Other"],
            "edit_emulator",
            json!({"device": "Pixel", "name": "Other"}),
        );
        maps(
            &["emulator", "duplicate", "Pixel", "Copy"],
            "duplicate_emulator",
            json!({"device": "Pixel", "name": "Copy"}),
        );
        maps(
            &["emulator", "duplicate", "Copy", "--device", "Pixel"],
            "duplicate_emulator",
            json!({"device": "Pixel", "name": "Copy"}),
        );
        maps(
            &["emulator", "wipe", "Pixel"],
            "wipe_emulator_data",
            json!({"device": "Pixel"}),
        );
        assert!(refused("emulator", &["wipe", "Pixel", "--memory", "512"]).contains("--memory"));
        assert!(refused("emulator", &["delete"]).contains("edit, duplicate or wipe"));

        maps(&["snapshots"], "list_emulator_snapshots", json!({}));
        maps(
            &["snapshots", "list", "--json"],
            "list_emulator_snapshots",
            json!({"format": "json"}),
        );
        maps(
            &["snapshots", "save", "Logged", "in"],
            "save_emulator_snapshot",
            json!({"name": "Logged in"}),
        );
        maps(
            &["snapshots", "load", "Logged in"],
            "load_emulator_snapshot",
            json!({"name": "Logged in"}),
        );
        maps(
            &["snapshots", "delete", "Logged_in"],
            "delete_emulator_snapshot",
            json!({"name": "Logged_in"}),
        );
        assert!(refused("snapshots", &["save"]).contains("snapshot name"));
        assert!(refused("snapshots", &["restore", "x"]).contains("list, save, load or delete"));
    }

    #[test]
    fn app_preferences() {
        let app = "com.example.A";
        maps(
            &["defaults", app],
            "get_user_defaults",
            json!({"bundle_id": app}),
        );
        maps(
            &["defaults", app, "get", "flag", "--domain", "group.example"],
            "get_user_defaults",
            json!({"bundle_id": app, "key": "flag", "domain": "group.example"}),
        );
        for (raw, kind, value) in [
            ("true", None, json!(true)),
            ("3", None, json!(3)),
            ("[1,2]", None, json!([1, 2])),
            ("1.2.3", None, json!("1.2.3")),
            ("42", Some("string"), json!("42")),
            ("7", Some("real"), json!(7)),
        ] {
            let mut words = vec!["defaults", app, "set", "key", raw];
            let mut expected = json!({"bundle_id": app, "key": "key", "value": value});
            if let Some(kind) = kind {
                words.extend(["--type", kind]);
                expected["type"] = json!(kind);
            }
            maps(&words, "set_user_default", expected);
        }
        maps(
            &["defaults", app, "delete", "key"],
            "delete_user_default",
            json!({"bundle_id": app, "key": "key"}),
        );
        assert!(refused("defaults", &[app, "set", "key"]).contains("value"));
        assert!(refused("defaults", &[app, "get", "--type", "bool"]).contains("--type"));
    }

    #[test]
    fn audit_and_views() {
        maps(&["audit"], "accessibility_audit", json!({}));
        maps(
            &[
                "audit",
                "Sign In",
                "--area",
                "0,10,100,200",
                "--no-contrast",
                "--largest-text",
            ],
            "accessibility_audit",
            json!({
                "label": "Sign In",
                "area": {"x": 0, "y": 10, "width": 100, "height": 200},
                "contrast": false,
                "largest_text": true,
            }),
        );
        maps(
            &["audit", "--id", "form", "--json"],
            "accessibility_audit",
            json!({"identifier": "form", "format": "json"}),
        );
        assert!(refused("audit", &["--area", "1,2"]).contains("x,y,width,height"));

        maps(&["views"], "lookin_status", json!({}));
        maps(
            &[
                "views",
                "tree",
                "--bundle-id",
                "com.example.A",
                "--root",
                "4",
                "--depth",
                "3",
                "--hidden",
                "--no-text",
                "--limit",
                "20",
            ],
            "lookin_hierarchy",
            json!({
                "bundle_id": "com.example.A", "root": "4", "max_depth": 3,
                "include_hidden": true, "include_text": false, "limit": 20,
            }),
        );
        maps(
            &["views", "attributes", "42"],
            "lookin_view_attributes",
            json!({"id": "42"}),
        );
        maps(&["views", "image"], "lookin_view_image", json!({}));
        maps(
            &["views", "image", "3", "--no-subviews"],
            "lookin_view_image",
            json!({"id": "3", "include_subviews": false}),
        );
        maps(
            &["views", "image", "3", "4"],
            "lookin_view_image",
            json!({"ids": ["3", "4"]}),
        );
        assert_eq!(
            built("views", &["image", "-o", "view.png"])
                .unwrap()
                .save_to
                .as_deref(),
            Some("view.png")
        );
        maps(
            &[
                "views",
                "find",
                "--class",
                "UILabel",
                "--text",
                "Hi",
                "--accessibility",
                "title",
                "--view-controller",
                "Home",
                "--visible",
                "--zero-size",
                "--limit",
                "5",
            ],
            "lookin_find_views",
            json!({
                "class": "UILabel", "text": "Hi", "accessibility": "title",
                "view_controller": "Home", "hidden": false, "zero_size": true, "limit": 5,
            }),
        );
        maps(
            &["views", "modify", "42", "hidden", "true"],
            "lookin_modify_view",
            json!({"id": "42", "attribute": "hidden", "value": "true"}),
        );
        maps(
            &[
                "views",
                "modify",
                "42",
                "frame",
                r#"{"x":1,"y":2,"width":3,"height":4}"#,
            ],
            "lookin_modify_view",
            json!({"id": "42", "attribute": "frame", "value": {"x": 1, "y": 2, "width": 3, "height": 4}}),
        );
        assert!(refused("views", &["status", "--depth", "1"]).contains("--depth"));
        assert!(refused("views", &["find", "--hidden", "--visible"]).contains("not both"));
    }

    #[test]
    fn builds_ask_batch_and_save_screenshot() {
        maps(&["builds"], "build_history", json!({}));
        maps(
            &[
                "builds",
                "--scheme",
                "Notes",
                "--project",
                "Notes",
                "--since",
                "7d",
                "--kind",
                "clean",
                "--result",
                "failed",
                "--action",
                "test",
                "--limit",
                "5",
            ],
            "build_history",
            json!({
                "scheme": "Notes", "project": "Notes", "since": "7d", "kind": "clean",
                "result": "failed", "action": "test", "limit": 5,
            }),
        );
        maps(
            &["ask", "Sign", "in", "--reason", "device-locked"],
            "request_user",
            json!({"message": "Sign in", "reason": "device_locked"}),
        );
        assert!(refused("ask", &[]).starts_with("missing message"));
        for (options, arguments) in [
            (&[][..], json!({"device": "Test iPhone"})),
            (
                &["--enter"],
                json!({"device": "Test iPhone", "action": "enter"}),
            ),
            (
                &["--remember"],
                json!({"device": "Test iPhone", "action": "enter", "remember": "touch_id"}),
            ),
            (
                &["--remember-without-touch-id"],
                json!({"device": "Test iPhone", "action": "enter", "remember": "without_touch_id"}),
            ),
            (
                &["--status"],
                json!({"device": "Test iPhone", "action": "status"}),
            ),
            (
                &["--forget"],
                json!({"device": "Test iPhone", "action": "forget"}),
            ),
        ] {
            let words = [&["unlock", "--device", "Test iPhone"], options].concat();
            maps(&words, "unlock_device", arguments);
        }
        assert_eq!(
            refused("unlock", &["-d", "Test iPhone", "--remember", "--forget"]),
            "--remember and --forget cannot be used together"
        );
        // No option takes a passcode, and a word after the options is not one either.
        assert!(!refused("unlock", &["-d", "Test iPhone", "--passcode", "482913"]).is_empty());
        assert!(refused("unlock", &[]).starts_with("missing device"));
        assert!(!refused("unlock", &["-d", "Test iPhone", "extra"]).is_empty());
        maps(
            &[
                "goal",
                "Open",
                "Trips",
                "--app",
                "com.example.Notes",
                "--max-steps",
                "8",
            ],
            "run_goal",
            json!({"goal": "Open Trips", "app": "com.example.Notes", "max_steps": 8}),
        );
        maps(
            &["goal", "Open Trips", "--agent", "codex"],
            "run_goal",
            json!({"goal": "Open Trips"}),
        );
        maps(
            &[
                "goal",
                "Open Trips",
                "--save",
                "/Users/someone/flows/trips.steps",
            ],
            "run_goal",
            json!({"goal": "Open Trips", "save": "/Users/someone/flows/trips.steps"}),
        );
        assert!(refused("goal", &[]).starts_with("missing goal"));
        assert!(refused("goal", &["Open", "--max-steps", "41"]).contains("between 1 and 40"));
        assert!(refused("goal", &["Open", "--agent", "cursor"]).contains("claude-code, codex"));

        let file = std::env::temp_dir().join(format!("tether-batch-{}.json", std::process::id()));
        let path = file.to_str().unwrap();
        let steps = json!([{"tool": "tap", "arguments": {"label": "OK"}}]);
        std::fs::write(&file, steps.to_string()).unwrap();
        maps(&["batch", path], "batch", json!({"steps": steps}));
        // With --json the screens a batch returns are asked for as JSON.
        std::fs::write(
            &file,
            json!({"steps": [
                {"tool": "tap", "label": "OK"},
                {"tool": "tap", "label": "OK", "return_ui": true, "format": "text"},
                {"tool": "tap", "label": "OK"},
            ], "return_ui": true})
            .to_string(),
        )
        .unwrap();
        maps(
            &["batch", path, "--json"],
            "batch",
            json!({"steps": [
                {"tool": "tap", "label": "OK"},
                {"tool": "tap", "label": "OK", "return_ui": true, "format": "text"},
                {"tool": "tap", "label": "OK", "arguments": {"format": "json"}},
            ], "return_ui": true}),
        );
        std::fs::write(&file, steps.to_string()).unwrap();
        std::fs::write(&file, json!({"steps": steps, "device": "A"}).to_string()).unwrap();
        maps(
            &["batch", path],
            "batch",
            json!({"steps": steps, "device": "A"}),
        );
        std::fs::write(&file, "{}").unwrap();
        assert!(refused("batch", &[path]).contains("steps"));
        std::fs::remove_file(&file).unwrap();
        assert!(refused("batch", &[path]).contains("could not read"));

        let text = "fill #email \"someone@example.com\"\ntap \"Sign In\"\n";
        std::fs::write(&file, text).unwrap();
        maps(&["steps", path], "run_steps", json!({"commands": text}));
        maps(
            &["steps", "--text", "back"],
            "run_steps",
            json!({"commands": "back"}),
        );
        maps(
            &["steps", "--text", "back", "--device", "A", "--device", "B"],
            "run_on_devices",
            json!({"commands": "back", "devices": [{"device": "A"}, {"device": "B"}]}),
        );
        assert!(refused("steps", &[path, "--text", "back"]).contains("not both"));
        std::fs::remove_file(&file).unwrap();
        assert!(refused("steps", &[]).starts_with("missing commands"));
        assert!(refused("steps", &[path]).contains("could not read"));

        maps(&["save-screenshot"], "save_screenshot", json!({}));
        maps(
            &["save-screenshot", "/tmp/a.png"],
            "save_screenshot",
            json!({"path": "/tmp/a.png"}),
        );
    }

    #[test]
    fn each_tool_command_is_a_real_command_for_a_real_tool() {
        let tools: Vec<&str> = tether_core::tools::Tool::ALL
            .iter()
            .map(|tool| tool.name())
            .collect();
        for (tool, command) in TOOL_COMMANDS {
            assert!(tools.contains(tool), "{tool} is not a tool");
            let name = command.split(' ').next().unwrap();
            assert!(find(name).is_some(), "{name} is not a command");
        }
        // The whole word, so a tool and its prefix do not mix up.
        assert_eq!(command_for_tool("list_apps"), "`tether apps`");
        assert_eq!(
            command_for_tool("network_request"),
            "`tether network request`"
        );
        assert_eq!(
            command_for_tool("set_device_setting"),
            "`tether device-settings set`"
        );
        assert_eq!(
            command_for_tool("no_such_tool"),
            "`tether call no_such_tool`"
        );
        // Spot checks that a command really reaches its tool.
        for (command, args, tool) in [
            ("devices", vec!["select"], "select_device"),
            ("settings", vec!["set", "k", "v"], "set_tether_setting"),
            ("record", vec!["start"], "start_recording"),
            ("webviews", vec!["open"], "open_web_inspector"),
            ("alert", vec![], "get_alert"),
            ("alert", vec!["accept"], "handle_alert"),
            ("mirror", vec!["stop"], "stop_mirroring"),
            ("elements", vec![], "describe_ui"),
            ("wait-for", vec!["Home"], "wait_for"),
            ("hide-keyboard", vec![], "hide_keyboard"),
            ("toggle-keyboard", vec![], "toggle_keyboard"),
            (
                "app-file-read",
                vec!["com.example.A", "a.txt"],
                "read_app_file",
            ),
        ] {
            let (called, _) = tool_and_args(command, &args);
            assert_eq!(called, tool, "{command} {args:?}");
            let (_, words) = TOOL_COMMANDS.iter().find(|(t, _)| *t == tool).unwrap();
            assert!(
                words.starts_with(command),
                "{tool} is listed under {words}, not {command}"
            );
        }
    }

    #[test]
    fn the_help_column_follows_the_longest_name() {
        let overview = crate::help::overview(COMMANDS);
        let longest = COMMANDS.iter().max_by_key(|c| c.name.len()).unwrap();
        let line = overview
            .lines()
            .find(|l| l.trim_start().starts_with(longest.name))
            .unwrap();
        assert_eq!(
            line,
            format!("  {}  {}", longest.name, longest.summary),
            "{line}"
        );
        for command in COMMANDS {
            let line = overview
                .lines()
                .find(|l| l.starts_with(&format!("  {} ", command.name)))
                .unwrap_or_else(|| panic!("{} has no line", command.name));
            let summary_at = line.find(command.summary).unwrap();
            assert_eq!(summary_at, longest.name.len() + 4, "{line}");
        }
    }

    #[test]
    fn hardware_typing_and_key_sequences() {
        assert_eq!(
            tool_and_args(
                "type",
                &[
                    "--layout", "fr", "Café", "à", "Paris", "--clear", "--submit"
                ]
            ),
            (
                "type_text".into(),
                json!({"layout": "fr", "text": "Café à Paris", "clear": true, "submit": true})
            )
        );
        assert_eq!(
            tool_and_args("type", &["--layout", "DE", "--", "-ö"]),
            ("type_text".into(), json!({"layout": "de", "text": "-ö"}))
        );
        assert!(plan_for("type", &["--layout", "unknown", "a"]).is_err());
        assert!(plan_for("type", &["--layout", "gb", "😺"]).is_err());
        assert_eq!(
            tool_and_args("key-sequence", &["cmd+a", "delete", "shift+tab", "return"]),
            (
                "press_key".into(),
                json!({"sequence": ["cmd+a", "delete", "shift+tab", "return"]})
            )
        );
        assert!(plan_for("key-sequence", &[]).is_err());
        assert!(plan_for("key-sequence", &["tab", "unknown"]).is_err());
    }

    #[test]
    fn text_and_keys() {
        assert_eq!(
            tool_and_args("press", &["volume", "up"]),
            ("press_button".into(), json!({"button": "volume_up"}))
        );
        assert_eq!(
            tool_and_args("press", &["app-switcher"]),
            ("press_button".into(), json!({"button": "app_switcher"}))
        );
        assert_eq!(
            tool_and_args("press", &["side", "--hold", "2000"]),
            (
                "press_button".into(),
                json!({"button": "side", "hold_ms": 2000})
            )
        );
        assert_eq!(
            tool_and_args("crown", &["100"]),
            ("rotate_crown".into(), json!({"amount": 100}))
        );
        assert_eq!(
            tool_and_args("crown", &["-27.5", "--ms", "600"]),
            (
                "rotate_crown".into(),
                json!({"amount": -27.5, "duration_ms": 600})
            )
        );
        assert_eq!(
            tool_and_args("key", &["cmd+shift+a"]),
            (
                "press_key".into(),
                json!({"key": "a", "modifiers": ["command", "shift"]})
            )
        );
        assert_eq!(
            tool_and_args("key", &["tab", "-m", "alt,ctrl"]),
            (
                "press_key".into(),
                json!({"key": "tab", "modifiers": ["option", "control"]})
            )
        );
        assert_eq!(
            tool_and_args("key", &["+"]),
            ("press_key".into(), json!({"key": "+"}))
        );
    }

    #[test]
    fn waiting_and_filling() {
        assert_eq!(
            tool_and_args("wait-for", &["Welcome", "--within", "2.5", "--gone"]),
            (
                "wait_for".into(),
                json!({"label": "Welcome", "timeout_ms": 2500, "gone": true})
            )
        );
        assert_eq!(
            tool_and_args(
                "wait-for",
                &["Welcome", "--return-ui", "--interactive-only"]
            ),
            (
                "wait_for".into(),
                json!({"label": "Welcome", "return_ui": true, "interactive_only": true})
            )
        );
        assert_eq!(
            tool_and_args("wait-for", &["Welcome", "--return-ui", "--json"]),
            (
                "wait_for".into(),
                json!({"label": "Welcome", "return_ui": true, "format": "json"})
            )
        );
        assert!(plan_for("wait-for", &[]).is_err());
        assert_eq!(
            tool_and_args(
                "fill",
                &["Email=a=b@example.com", "#pw=secret", "@e12=x", "--submit"]
            ),
            (
                "fill".into(),
                json!({"fields": [
                    {"label": "Email", "text": "a=b@example.com"},
                    {"identifier": "pw", "text": "secret"},
                    {"ref": "@e12", "text": "x"},
                ], "submit": true})
            )
        );
        assert!(plan_for("fill", &["no equals sign"]).is_err());
    }

    fn refused(command: &str, args: &[&str]) -> String {
        plan_for(command, args).unwrap_err()
    }

    #[test]
    fn rotate_back_and_hide_keyboard() {
        for (word, expected) in [
            ("portrait", "portrait"),
            ("landscape-left", "landscape_left"),
            ("Landscape-Right", "landscape_right"),
            ("portrait-upside-down", "portrait_upside_down"),
            ("left", "left"),
            ("right", "right"),
        ] {
            assert_eq!(
                tool_and_args("rotate", &[word]),
                ("rotate".into(), json!({"orientation": expected})),
                "{word}"
            );
        }
        assert!(refused("rotate", &[]).starts_with("missing orientation: portrait"));
        assert_eq!(tool_and_args("back", &[]), ("go_back".into(), json!({})));
        for (word, setting, value) in [
            ("closed", "posture", json!("closed")),
            ("Half-Open", "posture", json!("half_open")),
            ("open", "posture", json!("open")),
            ("90", "hinge_angle", json!(90)),
            ("130°", "hinge_angle", json!(130)),
            ("172.5", "hinge_angle", json!(172.5)),
        ] {
            assert_eq!(
                tool_and_args("fold", &[word]),
                (
                    "set_device_setting".into(),
                    json!({"setting": setting, "value": value})
                ),
                "{word}"
            );
        }
        assert!(refused("fold", &[]).starts_with("missing posture or hinge angle"));
        assert!(refused("fold", &["sideways"]).starts_with("unknown posture"));
        assert!(refused("fold", &["200"]).contains("from 0 (closed) to 180 (flat)"));
        assert_eq!(
            tool_and_args("hide-keyboard", &[]),
            ("hide_keyboard".into(), json!({}))
        );
        assert_eq!(
            tool_and_args("toggle-keyboard", &[]),
            ("toggle_keyboard".into(), json!({}))
        );
    }

    #[test]
    fn launch_by_name_with_environment_and_the_running_filter() {
        assert_eq!(
            tool_and_args("launch", &["--name", "Settings"]),
            ("launch_app".into(), json!({"name": "Settings"}))
        );
        assert_eq!(
            tool_and_args(
                "launch",
                &[
                    "com.example.Notes",
                    "--env",
                    "API_URL=http://localhost:8080?a=b",
                    "--env",
                    "DEBUG=",
                    "--",
                    "-x"
                ]
            ),
            (
                "launch_app".into(),
                json!({
                    "bundle_id": "com.example.Notes",
                    "environment": {"API_URL": "http://localhost:8080?a=b", "DEBUG": ""},
                    "arguments": ["-x"]
                })
            )
        );
        assert_eq!(
            refused("launch", &[]),
            "missing app: a bundle id, or --name <app name>"
        );
        assert_eq!(
            refused("launch", &["a.b", "--name", "Settings"]),
            "give a bundle id or --name, not both"
        );
        assert_eq!(
            refused("launch", &["a.b", "--env", "NOEQUALS"]),
            "--env must be NAME=VALUE, not \"NOEQUALS\""
        );
        assert_eq!(
            refused("launch", &["a.b", "--env", "=x"]),
            "--env must be NAME=VALUE, not \"=x\""
        );
        assert_eq!(
            tool_and_args("apps", &["--running"]),
            ("list_apps".into(), json!({"running_only": true}))
        );
        assert_eq!(
            tool_and_args("apps", &["--system", "--running"]),
            (
                "list_apps".into(),
                json!({"include_system": true, "running_only": true})
            )
        );
        assert_eq!(tool_and_args("apps", &[]), ("list_apps".into(), json!({})));
    }

    #[test]
    fn the_language_command_tells_a_locale_from_a_language() {
        let call = |args: &[&str]| tool_and_args("language", args);
        assert_eq!(
            call(&["fr_FR"]),
            ("set_device_language".into(), json!({"locale": "fr_FR"}))
        );
        assert_eq!(call(&["pt-BR"]).1, json!({"locale": "pt-BR"}));
        assert_eq!(call(&["fr"]).1, json!({"language": "fr"}));
        assert_eq!(call(&["zh-Hans"]).1, json!({"language": "zh-Hans"}));
        assert_eq!(
            call(&["de", "--region", "AT"]).1,
            json!({"language": "de", "region": "AT"})
        );
        assert_eq!(call(&["--region", "JP"]).1, json!({"region": "JP"}));
        assert!(refused("language", &[]).starts_with("missing language"));
        assert!(refused("language", &["fr_FR", "--region", "CA"]).contains("not both"));
    }

    #[test]
    fn the_app_file_commands_call_their_tools() {
        assert_eq!(
            tool_and_args("app-files", &["com.a.b"]),
            ("list_app_files".into(), json!({"bundle_id": "com.a.b"}))
        );
        assert_eq!(
            tool_and_args(
                "app-files",
                &[
                    "com.a.b",
                    "Documents",
                    "--limit",
                    "5",
                    "--sort",
                    "size",
                    "--group",
                    "group.a"
                ]
            )
            .1,
            json!({"bundle_id": "com.a.b", "path": "Documents", "limit": 5, "sort": "size", "group": "group.a"})
        );
        assert!(refused("app-files", &[]).starts_with("missing bundle id"));
        assert!(refused("app-files", &["a", "x", "--limit", "many"]).contains("whole number"));

        assert_eq!(
            tool_and_args(
                "app-file-read",
                &["com.a.b", "Documents/n.txt", "--max-chars", "50"]
            ),
            (
                "read_app_file".into(),
                json!({"bundle_id": "com.a.b", "path": "Documents/n.txt", "max_chars": 50})
            )
        );
        assert_eq!(
            tool_and_args("app-file-read", &["a", "x.db", "--to", "/tmp/x.db"]).1,
            json!({"bundle_id": "a", "path": "x.db", "destination": "/tmp/x.db"})
        );
        assert!(refused("app-file-read", &["a"]).starts_with("missing path"));

        assert_eq!(
            tool_and_args("app-file-write", &["a", "tmp/f.txt", "--text", "on"]),
            (
                "write_app_file".into(),
                json!({"bundle_id": "a", "path": "tmp/f.txt", "content": "on"})
            )
        );
        assert_eq!(
            tool_and_args(
                "app-file-write",
                &["a", "Library/s.db", "--from", "/tmp/s.db"]
            )
            .1,
            json!({"bundle_id": "a", "path": "Library/s.db", "source": "/tmp/s.db"})
        );
        assert!(refused("app-file-write", &["a", "x"]).starts_with("give --text"));
        assert!(
            refused("app-file-write", &["a", "x", "--text", "1", "--from", "/x"])
                .contains("not both")
        );
    }

    #[test]
    fn creating_and_deleting_simulators() {
        assert_eq!(
            tool_and_args(
                "sim-create",
                &["Checkout flow", "--model", "iPhone 17 Pro", "--os", "26.3"]
            ),
            (
                "create_simulator".into(),
                json!({"name": "Checkout flow", "model": "iPhone 17 Pro", "os_version": "26.3"})
            )
        );
        assert_eq!(
            tool_and_args("sim-create", &["Plain", "--model", "iPad (A16)"]),
            (
                "create_simulator".into(),
                json!({"name": "Plain", "model": "iPad (A16)"})
            )
        );
        assert_eq!(
            refused("sim-create", &["--model", "iPhone 17"]),
            "missing name for the new simulator"
        );
        assert!(refused("sim-create", &["Plain"]).starts_with("missing --model"));
        assert_eq!(
            tool_and_args("sim-models", &[]),
            ("list_simulator_models".into(), json!({}))
        );
        assert_eq!(
            tool_and_args("sim-models", &["--json"]),
            ("list_simulator_models".into(), json!({"format": "json"}))
        );
        assert_eq!(
            tool_and_args("sim-delete", &["Checkout flow"]),
            (
                "delete_simulator".into(),
                json!({"device": "Checkout flow"})
            )
        );
        assert_eq!(
            tool_and_args("sim-delete", &["--device", "ABC"]),
            ("delete_simulator".into(), json!({"device": "ABC"}))
        );
        assert!(refused("sim-delete", &[]).starts_with("missing device"));
    }

    #[test]
    fn cloning_and_erasing_simulators() {
        for args in [
            &["Test iPad", "Checkout flow"][..],
            &["--device", "Test iPad", "Checkout flow"][..],
        ] {
            assert_eq!(
                tool_and_args("sim-clone", args),
                (
                    "clone_simulator".into(),
                    json!({"device": "Test iPad", "name": "Checkout flow"})
                )
            );
        }
        for args in [&["ABC"][..], &["--device", "ABC"][..]] {
            assert_eq!(
                tool_and_args("sim-erase", args),
                ("erase_simulator".into(), json!({"device": "ABC"}))
            );
        }
        assert!(refused("sim-clone", &[]).starts_with("missing new name"));
        assert!(refused("sim-clone", &["Copy"]).starts_with("missing device"));
        assert!(refused("sim-erase", &[]).starts_with("missing device"));
    }

    #[test]
    fn renaming_a_simulator() {
        assert_eq!(
            tool_and_args("sim-rename", &["iPhone 17", "Checkout flow"]),
            (
                "rename_simulator".into(),
                json!({"device": "iPhone 17", "name": "Checkout flow"})
            )
        );
        assert_eq!(
            tool_and_args("sim-rename", &["--device", "ABC", "Checkout flow"]),
            (
                "rename_simulator".into(),
                json!({"device": "ABC", "name": "Checkout flow"})
            )
        );
        assert!(refused("sim-rename", &[]).starts_with("missing new name"));
    }

    #[test]
    fn simulator_run_reads_its_options_and_the_command_after_the_dashes() {
        let plan = built(
            "simulator",
            &[
                "run",
                "--model",
                "iPad (A16)",
                "--os",
                "26.3",
                "--name",
                "CI",
                "--keep",
                "--",
                "xcodebuild",
                "test",
                "-scheme",
                "App",
            ],
        )
        .unwrap();
        assert_eq!(
            plan.action,
            Action::SimulatorRun(crate::simulator_run::Request {
                model: Some("iPad (A16)".into()),
                os: Some("26.3".into()),
                name: Some("CI".into()),
                keep: true,
                command: ["xcodebuild", "test", "-scheme", "App"]
                    .map(str::to_owned)
                    .to_vec(),
            })
        );
        // The command's own options stay its own.
        let plan = built("simulator", &["run", "--", "ls", "--keep", "-d"]).unwrap();
        assert_eq!(
            plan.action,
            Action::SimulatorRun(crate::simulator_run::Request {
                command: ["ls", "--keep", "-d"].map(str::to_owned).to_vec(),
                ..Default::default()
            })
        );
        assert_eq!(
            built("simulator", &["run"]).unwrap_err(),
            "missing the command to run after --"
        );
        assert_eq!(
            built("simulator", &["--", "ls"]).unwrap_err(),
            "missing action (run)"
        );
        assert_eq!(
            built("simulator", &["stop", "--", "ls"]).unwrap_err(),
            "unknown action \"stop\"; use run"
        );
        assert!(
            built("simulator", &["run", "--device", "x", "--", "ls"])
                .unwrap_err()
                .starts_with("--device makes no sense here")
        );
    }

    #[test]
    fn boot_cold_asks_for_a_cold_boot() {
        assert_eq!(
            tool_and_args("boot", &["Test Pixel", "--cold"]),
            (
                "boot_device".into(),
                json!({"device": "Test Pixel", "cold_boot": true})
            )
        );
        assert_eq!(
            tool_and_args("boot", &["Test Pixel"]),
            ("boot_device".into(), json!({"device": "Test Pixel"}))
        );
    }

    #[test]
    fn a_missing_device_comes_from_the_environment() {
        let none = |args: &[&str]| {
            let cmd = find("boot").unwrap();
            let args: Vec<String> = args.iter().map(|a| (*a).to_owned()).collect();
            let options: Vec<&Opt> = cmd.options.iter().chain(COMMON.iter()).collect();
            parse(&args, &options).unwrap()
        };
        let environment = || crate::simulator_run::device_named(Some(" ABC "));
        assert_eq!(
            device_argument_in(&none(&[]), environment()).unwrap()["device"],
            "ABC"
        );
        // A device that was named wins.
        assert_eq!(
            device_argument_in(&none(&["Mine"]), environment()).unwrap()["device"],
            "Mine"
        );
        assert_eq!(
            device_argument_in(&none(&["--device", "Flag"]), environment()).unwrap()["device"],
            "Flag"
        );
        // An empty variable names nothing.
        assert!(
            device_argument_in(&none(&[]), crate::simulator_run::device_named(Some("  ")))
                .unwrap_err()
                .starts_with("missing device")
        );
    }

    #[test]
    fn apps_and_diagnostics() {
        assert_eq!(
            tool_and_args(
                "launch",
                &["com.example.Notes", "--restart", "--", "-ResetData", "YES"]
            ),
            (
                "launch_app".into(),
                json!({"bundle_id": "com.example.Notes", "arguments": ["-ResetData", "YES"], "terminate_running": true})
            )
        );
        assert_eq!(
            tool_and_args(
                "logs",
                &["--process", "Notes", "--last", "60", "--limit", "5"]
            ),
            (
                "read_logs".into(),
                json!({"process": "Notes", "last_seconds": 60, "limit": 5})
            )
        );
        assert_eq!(
            tool_and_args("crash", &["a.ips", "--raw"]),
            (
                "read_crash_report".into(),
                json!({"id": "a.ips", "raw": true})
            )
        );
        assert_eq!(
            tool_and_args("install", &["/tmp/Notes.app"]),
            ("install_app".into(), json!({"path": "/tmp/Notes.app"}))
        );
        assert_eq!(
            tool_and_args("build-run", &["/p/Notes.xcodeproj", "--scheme", "Notes"]),
            (
                "build_and_run".into(),
                json!({"project": "/p/Notes.xcodeproj", "scheme": "Notes"})
            )
        );
        assert_eq!(
            tool_and_args("schemes", &["/p"]),
            ("list_schemes".into(), json!({"project": "/p"}))
        );
        assert!(plan_for("terminate", &[]).is_err());
    }

    #[test]
    fn calling_by_name() {
        assert_eq!(
            tool_and_args("call", &["tap", "label=Sign In", "--args", "{\"x\":1}"]),
            (
                "tap".into(),
                json!({"args": {"x": 1}, "pairs": [["label", "Sign In"]]})
            )
        );
        assert!(plan_for("call", &["tap", "oops"]).is_err());
        assert!(plan_for("call", &["tap", "--args", "[1]"]).is_err());
        assert!(plan_for("call", &["tap", "--args", "{"]).is_err());
        assert!(plan_for("call", &[]).is_err());
    }
}
