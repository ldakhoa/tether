//! The tools the page's panels call, within the limits a browser has on a Mac too
//! (`RemoteToolLimits` in `RemoteTools.swift`).
use std::sync::Arc;
use std::time::Duration;

use tether_core::tools::remote::{MAX_ARGUMENTS_BYTES, RemoteTools, asks_the_person};
use tether_core::tools::{Content, ToolFailure, ToolOutput};
use tether_remote::messages::{ErrorCode, RemoteTool, ReplyResult, ToolImage, ToolResult};

use crate::client::Client;
use crate::{Server, map};

/// Calls one browser may have running.
pub(crate) const AT_ONCE: usize = 4;
const MAX_NAME: usize = 64;
const MAX_DEVICE: usize = 256;
const MAX_TEXT: usize = 1024 * 1024;
const MAX_IMAGES: usize = 4 * 1024 * 1024;

/// Not a tool: it tells the page that this host takes app files.
const TAKES_APPS: &str = "install_uploaded_app";
/// Not a tool either: the page names the host in some sentences, and calls it a Mac without this.
const ON_LINUX: &str = "linux_host";

pub(crate) fn runner(server: &Server) -> RemoteTools {
    RemoteTools::new(server.host.clone()).with_network_capture(server.host.network.is_some())
}

/// What the page may call, which is also how it knows what panels to show.
pub(crate) fn offered(server: &Server, version: u16) -> Vec<RemoteTool> {
    let mut tools: Vec<RemoteTool> = runner(server)
        .tools()
        .into_iter()
        .filter(|tool| !server.options.unavailable.contains(&tool.name()))
        // A review names the device's registration, which an older page does not know.
        .filter(|tool| tool.name() != "save_review" || version >= 16)
        .map(|tool| RemoteTool {
            name: tool.name().into(),
            title: tool.title().into(),
        })
        .collect();
    tools.push(RemoteTool {
        name: ON_LINUX.into(),
        title: "Tether on Linux".into(),
    });
    if version >= 9 {
        tools.push(RemoteTool {
            name: TAKES_APPS.into(),
            title: "Add Apps".into(),
        });
    }
    tools
}

/// How long a call may run: the time the person gets to answer and the device to start included.
fn limit(tool: &str) -> Duration {
    Duration::from_secs(match tool {
        "boot_device" | "restart_device" | "erase_device" => 6 * 60,
        _ if asks_the_person(tool) => 3 * 60,
        _ => 60,
    })
}

/// Runs a call in a task of its own and answers it. It goes on when the page is reloaded, and
/// stops when the browser loses its access.
pub(crate) fn call(
    client: &Arc<Client>,
    request_id: u32,
    device_id: String,
    tool: String,
    arguments: String,
) {
    let refuse = |code, message: &str| client.link.reply(request_id, map::failed(code, message));
    if tool.len() > MAX_NAME || device_id.len() > MAX_DEVICE {
        return refuse(ErrorCode::Failed, "The tool or device name is not valid.");
    }
    if arguments.len() > MAX_ARGUMENTS_BYTES {
        return refuse(ErrorCode::Failed, "The arguments are larger than 64 KB.");
    }
    if client.server.options.unavailable.contains(&&*tool) {
        return refuse(ErrorCode::Unsupported, "This is not available on Linux.");
    }
    let Ok(place) = client.calls.clone().try_acquire_owned() else {
        return refuse(
            ErrorCode::Busy,
            "Too many tool calls are running; wait for one to finish.",
        );
    };
    let client = client.clone();
    tokio::spawn(async move {
        let who = client.who();
        let result = runner(&client.server)
            .call(
                who.clone(),
                &device_id,
                &tool,
                &arguments,
                limit(&tool),
                client.revoked.child_token(),
            )
            .await;
        let downloads = &client.server.downloads;
        let result = match (tool.as_str(), result) {
            ("start_recording", Ok(output)) if !output.is_error => {
                downloads.started(&device_id, &who.id);
                Ok(output)
            }
            ("stop_recording", Ok(output)) if !output.is_error => Ok(ToolOutput::text(
                downloads.stopped(&device_id, &who.id, &output.joined_text()),
            )),
            (_, result) => result,
        };
        // Any of them may have changed the list: a device made, renamed, erased or deleted.
        client.server.devices.look();
        drop(place);
        client.link.reply(request_id, answered(result));
    });
}

fn answered(result: Result<ToolOutput, ToolFailure>) -> ReplyResult {
    match result {
        Ok(output) => ReplyResult::Tool(trimmed(output)),
        Err(ToolFailure::Cancelled) => map::failed(ErrorCode::Failed, "The call was cancelled."),
        // The page shows both the same way: the tool ran and says what went wrong.
        Err(failure) => map::failed(ErrorCode::Failed, failure.to_string()),
    }
}

/// The answer within what one reply may carry.
fn trimmed(output: ToolOutput) -> ToolResult {
    let mut text = output.joined_text();
    let mut notes = Vec::new();
    if text.len() > MAX_TEXT {
        text.truncate(text.floor_char_boundary(MAX_TEXT));
        notes.push(format!("The output was cut at {} KB.", MAX_TEXT / 1024));
    }
    let mut budget = MAX_IMAGES;
    let mut images = Vec::new();
    for content in output.content {
        let Content::Image { data, mime_type } = content else {
            continue;
        };
        if data.len() > budget {
            notes.push(format!(
                "An image of {} KB was left out.",
                data.len() / 1024
            ));
            continue;
        }
        budget -= data.len();
        images.push(ToolImage {
            mime_type: mime_type.into(),
            data,
        });
    }
    if !notes.is_empty() {
        text.push('\n');
        text.push_str(&notes.join(" "));
    }
    ToolResult {
        text,
        images,
        is_error: output.is_error,
        truncated: !notes.is_empty(),
    }
}
