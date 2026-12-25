//! `tether status`: whether Tether is running, whether its server is on, and what it says
//! about itself. It never starts the app.

use serde_json::{Map, Value, json};
use tether_core::statefile::{HostState, read_state};
use tether_hub_link::capacity::MacCapacity;

use crate::remote_connect;
use crate::render::{print_json, texts};
use crate::session::{self, Options, Session, exit};

/// How many devices a `list_devices` table holds, and how many of them are booted.
pub fn count_devices(table: &str) -> (usize, usize) {
    let rows: Vec<&str> = table
        .lines()
        .filter(|line| line.contains(" | ") && !line.starts_with("id | name"))
        .collect();
    let booted = rows
        .iter()
        .filter(|row| {
            row.rsplit(" | ")
                .next()
                .is_some_and(|state| state.trim() == "booted")
        })
        .count();
    (rows.len(), booted)
}

fn ready(
    session: &mut Session,
    report: &mut Map<String, Value>,
    lines: &mut Vec<String>,
    line: String,
) {
    report.insert("state".into(), json!("ready"));
    report.insert("running".into(), json!(true));
    report.insert("server_on".into(), json!(true));
    let info = session
        .server_info
        .get("serverInfo")
        .cloned()
        .unwrap_or(Value::Null);
    let name = info
        .get("name")
        .and_then(Value::as_str)
        .unwrap_or("unknown");
    let version = info.get("version").and_then(Value::as_str).unwrap_or("?");
    report.insert("server".into(), json!({"name": name, "version": version}));
    report.insert("tools".into(), json!(session.tools.len()));
    lines.push(line);
    lines.push(format!("Server: {name} {version}"));
    lines.push(format!("Tools: {}", session.tools.len()));
    if session.tool("list_devices").is_some()
        && let Ok(result) = session.call("list_devices", Map::new())
    {
        let (total, booted) = count_devices(&texts(&result).join("\n"));
        report.insert("devices".into(), json!({"total": total, "booted": booted}));
        lines.push(format!("Devices: {total} ({booted} booted)"));
    }
    if let Some(capacity) = session.capacity()
        && let Ok(mac) = serde_json::from_value::<MacCapacity>(capacity)
        && let Some(mac) = mac.bounded()
    {
        lines.extend(mac.lines());
        report.insert("capacity".into(), json!(mac));
    }
}

pub fn run(options: &Options, json_output: bool) -> i32 {
    match remote_connect::target(options) {
        Ok(Some(url)) => {
            let address = url.url();
            let mut session = match Session::open_remote(url, options) {
                Ok(session) => session,
                Err(failure) => return crate::fail(&failure),
            };
            let mut report = Map::new();
            let mut lines = Vec::new();
            ready(
                &mut session,
                &mut report,
                &mut lines,
                format!("Tether's remote MCP server is on at {address}."),
            );
            report.insert("url".into(), json!(address));
            show(report, lines, json_output);
            return exit::OK;
        }
        Ok(None) => {}
        Err(failure) => return crate::fail(&failure),
    }

    let context = session::context(options);
    let socket = context.socket_path.clone();
    let state = read_state(&socket).filter(|s| s.process_is_alive());
    let pid = state.as_ref().map(|s| s.pid);

    let mut report = Map::new();
    report.insert("socket".into(), json!(socket.to_string_lossy()));
    if let Some(pid) = pid {
        report.insert("pid".into(), json!(pid));
    }

    let mut lines: Vec<String> = Vec::new();
    let code = match tether_mcp::try_connect(&socket) {
        Some(stream) => match Session::start(stream, options) {
            Ok(mut session) => {
                let line = match pid {
                    Some(pid) => format!("Tether is running (pid {pid}); its MCP server is on."),
                    None => "Tether is running; its MCP server is on.".into(),
                };
                ready(&mut session, &mut report, &mut lines, line);
                exit::OK
            }
            Err(failure) => {
                report.insert("state".into(), json!("unreachable"));
                report.insert("running".into(), json!(true));
                report.insert("server_on".into(), json!(false));
                report.insert("error".into(), json!(failure.message));
                lines.push(format!("Tether did not answer: {}", failure.message));
                failure.code
            }
        },
        None => match (context.local_use_off)() {
            Some(hub) => {
                report.insert("state".into(), json!("local_use_off"));
                report.insert("running".into(), json!(true));
                report.insert("server_on".into(), json!(false));
                report.insert("code".into(), json!(tether_mcp::LOCAL_USE_OFF_CODE));
                report.insert("hub".into(), json!(hub));
                lines.push(tether_mcp::failure::local_use_off(&hub));
                exit::REFUSED
            }
            None => {
                let (name, running, server_on, line) = match (context.host_state)() {
                    HostState::NotRunning => ("not_running", false, false, "Tether is not running.".to_owned()),
                    HostState::ServerOff => (
                        "server_off",
                        true,
                        false,
                        "Tether is running but its MCP server is off. Turn it on in Tether → Settings → MCP.".to_owned(),
                    ),
                    HostState::Starting | HostState::Preparing => (
                        "starting",
                        true,
                        false,
                        "Tether is running and starting its MCP server; try again in a moment.".to_owned(),
                    ),
                };
                report.insert("state".into(), json!(name));
                report.insert("running".into(), json!(running));
                report.insert("server_on".into(), json!(server_on));
                lines.push(line);
                exit::UNREACHABLE
            }
        },
    };

    lines.push(format!("Socket: {}", socket.display()));
    show(report, lines, json_output);
    code
}

fn show(report: Map<String, Value>, lines: Vec<String>, json_output: bool) {
    if json_output {
        print_json(&Value::Object(report));
    } else {
        for line in lines {
            println!("{line}");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn counts_the_rows_of_the_device_table() {
        let table = "id | name | kind | platform | os | state\nA | Fake iPhone | simulator | ios | 26.3 | booted\nB | Fake iPad | simulator | ipados | 26.3 | shutdown\nC | Fake Phone | physical | ios | 27.1 | unavailable (Locked)";
        assert_eq!(count_devices(table), (3, 1));
        assert_eq!(count_devices("No devices found."), (0, 0));
    }
}
