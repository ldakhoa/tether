//! The tools a paired remote client may call: the debugging panel of the browser page.
//!
//! Pairing is the authorization here and this list is the limit. A remote call is never put to
//! the person as a question, so the list holds tools that read the screen, apps, logs and
//! diagnostic reports, start and quit apps, or change reversible settings on the device. It
//! excludes tools that erase data, access an app's files, run JavaScript in a web view, change
//! Tether's own settings, build, record network traffic or need the
//! person's approval. Each tool also takes only the arguments listed with it, so a listed tool
//! cannot be stretched (`launch_app` takes no environment, which on a simulator could load code
//! into the app). `batch` is not listed, so no call reaches another tool through it.
//! `system_action` takes `shake` only, which the page offers as More Actions ▸ Shake.
//!
//! Calls run through [`ToolSession`] like an agent's, so they appear in the activity list under
//! the client's name and wait for the device's turn like any other call.

use std::sync::Arc;
use std::time::Duration;

use serde_json::{Map, Value};
use tokio_util::sync::CancellationToken;

use super::{Tool, ToolFailure, ToolHost, ToolOutput, ToolSession};
use crate::device::with_cancellation;
use crate::host::AgentClient;

/// The longest argument object a remote client may send, in bytes of JSON.
pub const MAX_ARGUMENTS_BYTES: usize = 64 * 1024;
/// The longest device identifier a remote client may send.
const MAX_DEVICE_ID: usize = 256;

/// A tool a remote client may call, with the arguments it may pass. The device is never one of
/// them: it comes from the call itself.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RemoteTool {
    pub tool: Tool,
    pub arguments: &'static [&'static str],
}

impl RemoteTool {
    pub fn name(&self) -> &'static str {
        self.tool.name()
    }

    pub fn title(&self) -> &'static str {
        self.tool.title()
    }
}

/// Every tool a remote client may call. Adding one is a security decision: see the module
/// documentation for what may never be here.
pub const REMOTE_TOOLS: [RemoteTool; 33] = [
    RemoteTool {
        tool: Tool::DescribeUi,
        arguments: &["interactive_only", "format"],
    },
    RemoteTool {
        tool: Tool::AccessibilityAudit,
        arguments: &["contrast", "largest_text", "format"],
    },
    RemoteTool {
        tool: Tool::ShutdownDevice,
        arguments: &[],
    },
    RemoteTool {
        tool: Tool::GoBack,
        arguments: &[],
    },
    RemoteTool {
        tool: Tool::HideKeyboard,
        arguments: &[],
    },
    RemoteTool {
        tool: Tool::SystemAction,
        arguments: &["action"],
    },
    RemoteTool {
        tool: Tool::ListApps,
        arguments: &["include_system", "running_only", "format"],
    },
    RemoteTool {
        tool: Tool::LaunchApp,
        arguments: &[
            "bundle_id",
            "terminate_running",
            "language",
            "locale",
            "time_zone",
        ],
    },
    RemoteTool {
        tool: Tool::TerminateApp,
        arguments: &["bundle_id"],
    },
    RemoteTool {
        tool: Tool::ReadLogs,
        arguments: &[
            "process",
            "subsystem",
            "text",
            "level",
            "last_seconds",
            "limit",
        ],
    },
    RemoteTool {
        tool: Tool::ListCrashReports,
        arguments: &["kind", "app", "limit", "format"],
    },
    RemoteTool {
        tool: Tool::ReadCrashReport,
        arguments: &["id", "raw", "format"],
    },
    RemoteTool {
        tool: Tool::GetDeviceSettings,
        arguments: &["format"],
    },
    RemoteTool {
        tool: Tool::SetDeviceSetting,
        arguments: &["setting", "value"],
    },
    RemoteTool {
        tool: Tool::SetLocation,
        arguments: &["latitude", "longitude"],
    },
    RemoteTool {
        tool: Tool::ClearLocation,
        arguments: &[],
    },
    RemoteTool {
        tool: Tool::PlayRoute,
        arguments: &["points", "speed"],
    },
    RemoteTool {
        tool: Tool::SetDeviceLanguage,
        arguments: &["language", "region", "locale"],
    },
    RemoteTool {
        tool: Tool::SendPushNotification,
        arguments: &["bundle_id", "payload"],
    },
    RemoteTool {
        tool: Tool::SetAppPermission,
        arguments: &["action", "service", "bundle_id"],
    },
    RemoteTool {
        tool: Tool::SetStatusBar,
        arguments: &[
            "time",
            "data_network",
            "wifi_mode",
            "wifi_bars",
            "cellular_mode",
            "cellular_bars",
            "operator_name",
            "battery_state",
            "battery_level",
            "clean",
        ],
    },
    RemoteTool {
        tool: Tool::ClearStatusBar,
        arguments: &[],
    },
    RemoteTool {
        tool: Tool::StartRecording,
        arguments: &[],
    },
    RemoteTool {
        tool: Tool::StopRecording,
        arguments: &[],
    },
    RemoteTool {
        tool: Tool::ListAppPermissions,
        arguments: &["bundle_id"],
    },
    RemoteTool {
        tool: Tool::SetCaDebug,
        arguments: &["option", "enabled"],
    },
    RemoteTool {
        tool: Tool::SimulateMemoryWarning,
        arguments: &[],
    },
    RemoteTool {
        tool: Tool::GetCameraFeed,
        arguments: &[],
    },
    RemoteTool {
        tool: Tool::SetCameraFeed,
        arguments: &["source", "mirror"],
    },
    RemoteTool {
        tool: Tool::ListWebviews,
        arguments: &[],
    },
    RemoteTool {
        tool: Tool::GetWebviewConsole,
        arguments: &["page", "limit"],
    },
    RemoteTool {
        tool: Tool::GetWebviewHtml,
        arguments: &["page", "selector", "max_length"],
    },
    RemoteTool {
        tool: Tool::InspectWebviewElement,
        arguments: &["page", "selector"],
    },
];

// Camera approval depends on the source. Remote camera calls are checked below before
// they reach ToolSession, which still applies Mac-camera approval to other callers.
fn may_offer(tool: Tool) -> bool {
    !tool.needs_approval() || tool == Tool::SetCameraFeed
}

/// The listed tool called `name`.
pub fn remote_tool(name: &str) -> Option<&'static RemoteTool> {
    REMOTE_TOOLS
        .iter()
        .find(|spec| spec.name() == name && may_offer(spec.tool))
}

/// Checks a remote call against the list and returns the tool and the arguments to run it with:
/// the client's own, after checking each is allowed, and `device`.
pub fn remote_arguments(
    name: &str,
    device_id: &str,
    arguments_json: &str,
) -> Result<(&'static RemoteTool, Map<String, Value>), ToolFailure> {
    let Some(spec) = remote_tool(name) else {
        return Err(ToolFailure::Invalid(format!(
            "\"{}\" is not one of the tools a browser may call.",
            name.chars().take(64).collect::<String>()
        )));
    };
    if arguments_json.len() > MAX_ARGUMENTS_BYTES {
        return Err(ToolFailure::Invalid(format!(
            "{name}: the arguments are larger than {} KB.",
            MAX_ARGUMENTS_BYTES / 1024
        )));
    }
    let device_id = device_id.trim();
    if device_id.is_empty() || device_id.len() > MAX_DEVICE_ID {
        return Err(ToolFailure::Invalid(format!("{name}: no device given.")));
    }
    let mut arguments = if arguments_json.trim().is_empty() {
        Map::new()
    } else {
        match serde_json::from_str::<Value>(arguments_json) {
            Ok(Value::Object(object)) => object,
            Ok(_) => {
                return Err(ToolFailure::Invalid(format!(
                    "{name}: the arguments must be a JSON object."
                )));
            }
            Err(_) => {
                return Err(ToolFailure::Invalid(format!(
                    "{name}: the arguments are not valid JSON."
                )));
            }
        }
    };
    if let Some(key) = arguments
        .keys()
        .find(|key| !spec.arguments.contains(&key.as_str()))
    {
        return Err(ToolFailure::Invalid(format!(
            "{name}: a browser cannot pass \"{}\".",
            key.chars().take(64).collect::<String>()
        )));
    }
    if spec.tool == Tool::SetCameraFeed {
        if let Some(source) = arguments.get("source")
            && !matches!(source.as_str(), Some("placeholder" | "off"))
        {
            return Err(ToolFailure::Invalid(
                "set_camera_feed: a browser may only select placeholder or off.".into(),
            ));
        }
        if let Some(mirror) = arguments.get("mirror")
            && !matches!(mirror.as_str(), Some("auto" | "on" | "off"))
        {
            return Err(ToolFailure::Invalid(
                "set_camera_feed: mirroring must be auto, on or off.".into(),
            ));
        }
    }
    if spec.tool == Tool::SystemAction
        && arguments.get("action").and_then(Value::as_str) != Some("shake")
    {
        return Err(ToolFailure::Invalid(
            "system_action: a browser may only shake the device.".into(),
        ));
    }
    arguments.insert("device".into(), Value::String(device_id.to_owned()));
    Ok((spec, arguments))
}

/// Runs remote clients' calls on one tool host.
pub struct RemoteTools {
    host: Arc<ToolHost>,
}

impl RemoteTools {
    pub fn new(host: Arc<ToolHost>) -> Self {
        Self { host }
    }

    /// The listed tools this host offers.
    pub fn tools(&self) -> Vec<&'static RemoteTool> {
        REMOTE_TOOLS
            .iter()
            .filter(|spec| self.host.offers(spec.tool) && may_offer(spec.tool))
            .collect()
    }

    /// Runs one call for `client`. It is cancelled, and fails, when `cancel` fires or after
    /// `timeout`.
    pub async fn call(
        &self,
        client: AgentClient,
        device_id: &str,
        name: &str,
        arguments_json: &str,
        timeout: Duration,
        cancel: CancellationToken,
    ) -> Result<ToolOutput, ToolFailure> {
        let (spec, arguments) = remote_arguments(name, device_id, arguments_json)?;
        if !self.host.offers(spec.tool) {
            return Err(ToolFailure::Invalid(format!(
                "{name} is not available in this Tether."
            )));
        }
        let session = ToolSession::new(Arc::clone(&self.host), client);
        let call = with_cancellation(cancel.clone(), session.call(spec.name(), &arguments));
        tokio::select! {
            result = call => result,
            _ = tokio::time::sleep(timeout) => {
                cancel.cancel();
                Err(ToolFailure::Failed(format!(
                    "{name} took longer than {} and was stopped.",
                    super::session::describe_duration(timeout)
                )))
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_list_holds_no_tool_that_asks_erases_or_reaches_further() {
        for spec in REMOTE_TOOLS {
            assert!(may_offer(spec.tool), "{} asks first", spec.name());
            assert!(!spec.tool.erases_data(), "{} erases data", spec.name());
            assert!(
                (!spec.tool.is_webview()
                    || matches!(
                        spec.tool,
                        Tool::ListWebviews
                            | Tool::GetWebviewConsole
                            | Tool::GetWebviewHtml
                            | Tool::InspectWebviewElement
                    ))
                    && !spec.tool.is_network()
                    && !spec.tool.is_tether_app(),
                "{} reaches beyond the device's screen and apps",
                spec.name()
            );
            assert!(!spec.arguments.contains(&"device"), "{}", spec.name());
        }
        let names: Vec<&str> = REMOTE_TOOLS.iter().map(RemoteTool::name).collect();
        assert_eq!(
            names,
            [
                "describe_ui",
                "accessibility_audit",
                "shutdown_device",
                "go_back",
                "hide_keyboard",
                "system_action",
                "list_apps",
                "launch_app",
                "terminate_app",
                "read_logs",
                "list_crash_reports",
                "read_crash_report",
                "get_device_settings",
                "set_device_setting",
                "set_location",
                "clear_location",
                "play_route",
                "set_device_language",
                "send_push_notification",
                "set_app_permission",
                "set_status_bar",
                "clear_status_bar",
                "start_recording",
                "stop_recording",
                "list_app_permissions",
                "set_ca_debug",
                "simulate_memory_warning",
                "get_camera_feed",
                "set_camera_feed",
                "list_webviews",
                "get_webview_console",
                "get_webview_html",
                "inspect_webview_element",
            ]
        );
    }

    #[test]
    fn every_listed_argument_is_in_the_tools_schema() {
        for spec in REMOTE_TOOLS {
            let schema = spec.tool.input_schema();
            for argument in spec.arguments {
                assert!(
                    schema["properties"].get(*argument).is_some(),
                    "{} has no {argument}",
                    spec.name()
                );
            }
        }
    }

    #[test]
    fn unlisted_tools_and_batch_are_refused() {
        for name in [
            "batch",
            "erase_device",
            "evaluate_webview_js",
            "paste_text",
            "add_media",
            "install_app",
            "start_browser_pairing",
            "read_app_file",
            "write_app_file",
            "set_tether_setting",
            "build_and_run",
            "network_start",
            "uninstall_app",
            "tap",
            "settle",
            "no_such_tool",
        ] {
            let error = remote_arguments(name, "A", "{}").unwrap_err();
            assert!(
                matches!(&error, ToolFailure::Invalid(m) if m.contains("not one of the tools")),
                "{name}: {error:?}"
            );
        }
    }

    #[test]
    fn arguments_outside_the_tools_list_are_refused() {
        for (tool, arguments) in [
            (
                "launch_app",
                r#"{"bundle_id":"com.example.app","environment":{"DYLD_INSERT_LIBRARIES":"/x"}}"#,
            ),
            (
                "launch_app",
                r#"{"bundle_id":"com.example.app","arguments":["-x"]}"#,
            ),
            ("launch_app", r#"{"name":"Notes"}"#),
            ("describe_ui", r#"{"device":"Other iPhone"}"#),
            ("describe_ui", r#"{"refs":true}"#),
            ("read_logs", r#"{"steps":[]}"#),
            ("start_recording", r#"{"path":"/tmp/out.mp4"}"#),
        ] {
            let error = remote_arguments(tool, "A", arguments).unwrap_err();
            assert!(
                matches!(&error, ToolFailure::Invalid(m) if m.contains("cannot pass")),
                "{tool} {arguments}: {error:?}"
            );
        }
    }

    #[test]
    fn camera_is_limited_to_safe_sources_and_mirroring() {
        for arguments in [
            r#"{"source":"image"}"#,
            r#"{"source":"video"}"#,
            r#"{"source":"mac_camera"}"#,
            r#"{"source":"MAC_CAMERA"}"#,
            r#"{"source":"placeholder","path":"/tmp/file.png"}"#,
            r#"{"mirror":"invalid"}"#,
        ] {
            assert!(
                remote_arguments("set_camera_feed", "A", arguments).is_err(),
                "{arguments}"
            );
        }
        for arguments in [
            r#"{"source":"placeholder"}"#,
            r#"{"source":"off","mirror":"auto"}"#,
            r#"{"mirror":"on"}"#,
            r#"{"mirror":"off"}"#,
        ] {
            assert!(
                remote_arguments("set_camera_feed", "A", arguments).is_ok(),
                "{arguments}"
            );
        }
    }

    #[test]
    fn the_only_system_action_is_a_shake() {
        for arguments in [
            "{}",
            r#"{"action":"control_center"}"#,
            r#"{"action":"notification_center"}"#,
            r#"{"action":"spotlight"}"#,
            r#"{"action":"toggle_mute"}"#,
            r#"{"action":"SHAKE"}"#,
            r#"{"action":["shake"]}"#,
        ] {
            let error = remote_arguments("system_action", "A", arguments).unwrap_err();
            assert!(
                matches!(&error, ToolFailure::Invalid(m) if m.contains("only shake")),
                "{arguments}: {error:?}"
            );
        }
        let (spec, arguments) =
            remote_arguments("system_action", "A", r#"{"action":"shake"}"#).unwrap();
        assert_eq!(spec.tool, Tool::SystemAction);
        assert_eq!(arguments["action"], "shake");
    }

    #[test]
    fn the_device_comes_from_the_call() {
        let (spec, arguments) = remote_arguments(
            "launch_app",
            "00000000-0000-0000-0000-00000000A001",
            r#"{"bundle_id":"com.example.app","terminate_running":true}"#,
        )
        .unwrap();
        assert_eq!(spec.tool, Tool::LaunchApp);
        assert_eq!(arguments["device"], "00000000-0000-0000-0000-00000000A001");
        assert_eq!(arguments["bundle_id"], "com.example.app");
        let (_, arguments) = remote_arguments("list_apps", "A", "").unwrap();
        assert_eq!(arguments.len(), 1);
        assert!(remote_arguments("list_apps", "  ", "{}").is_err());
    }

    #[test]
    fn malformed_and_oversized_arguments_are_refused() {
        assert!(remote_arguments("list_apps", "A", "[1]").is_err());
        assert!(remote_arguments("list_apps", "A", "{").is_err());
        let big = format!(r#"{{"text":"{}"}}"#, "x".repeat(MAX_ARGUMENTS_BYTES));
        let error = remote_arguments("read_logs", "A", &big).unwrap_err();
        assert!(
            matches!(&error, ToolFailure::Invalid(m) if m.contains("larger")),
            "{error:?}"
        );
    }
}
