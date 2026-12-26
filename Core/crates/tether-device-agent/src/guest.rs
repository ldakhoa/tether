//! The Mac's side of the typed steps inside a held simulator or emulator
//! ([`tether_hub_link::agent::guest`]): its apps, settings, events, logs and crash reports.
//!
//! Each step runs the Mac's own tool, which asks a person where it always does. What the tool
//! prints for people names the device and the Mac's folders, so an answer is built from the
//! tool's JSON, and a failure or a change is one fixed sentence. A step that changes a device
//! which stays on the Mac first writes down what to put back ([`crate::restore`]).

use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::AtomicBool;

use serde_json::{Map, Value, json};
use tether_core::device::with_cancellation;
use tether_core::device_holds::DeviceHolds;
use tether_core::host::AgentClient;
use tether_core::model::{DeviceDescriptor, DeviceKind, DevicePlatform};
use tether_core::terminal::NOBODY_HERE_PREFIX;
use tether_core::tools::guest::run_to_its_end;
use tether_core::tools::lease_operation::NOBODY_ANSWERED_PREFIX;
use tether_core::tools::{ToolFailure, ToolHost, ToolOutput, ToolSession};
use tether_hub_link::agent::guest::hide::MacNames;
use tether_hub_link::agent::guest::{self, Kind};
use tether_hub_link::agent::{APP_CONTROL_APPROVAL_LIMIT, COMMAND_STOPPED, Reply};
use tether_hub_link::lease::Code;
use tokio_util::sync::CancellationToken;

use crate::host::{AgentHost, HoldAnswer, HoldRequest};
use crate::restore::Restore;

/// How `read_crash_report` starts when there is none.
const NO_REPORT: &str = "No crash report";

/// The steps of one hold.
pub(crate) struct Guest {
    pub(crate) host: Arc<dyn AgentHost>,
    pub(crate) tools: Arc<ToolHost>,
    pub(crate) client: AgentClient,
    pub(crate) device: String,
    pub(crate) lease: Arc<dyn DeviceHolds>,
    names: MacNames,
    pub(crate) restore: Arc<Restore>,
    /// Whether a person allowed commands in this hold's emulator ([`crate::commands`]).
    pub(crate) commands_allowed: AtomicBool,
    /// Whether the holder used adb on this hold's emulator ([`crate::adb`]), which is as good as a
    /// command. It says nothing about `run_in_guest`, which still asks.
    pub(crate) adb_used: AtomicBool,
    /// Whether the emulator's web traffic goes to its holder's machine ([`crate::egress`]), which
    /// works without any network of the emulator.
    pub(crate) led_away: AtomicBool,
    /// Whether a flow of this hold took the device offline and has not brought it back.
    pub(crate) offline: AtomicBool,
    /// Whether a flow of this hold took the device offline and it was not seen online since.
    pub(crate) may_be_offline: AtomicBool,
    /// Whether the device is being saved: nothing leads its web traffic away any more.
    pub(crate) saving: AtomicBool,
}

/// The names of this Mac that no answer may hold.
fn mac_names(tools: &ToolHost) -> MacNames {
    let system = rustix::system::uname();
    let names = MacNames::new(
        &tools.paths.home.to_string_lossy(),
        std::env::temp_dir().to_str(),
        system.nodename().to_str().ok(),
    );
    // A worker without a Mac gives its tools a folder of their own as their home.
    match std::env::var("HOME") {
        Ok(home) => names.and_home(&home),
        Err(_) => names,
    }
}

impl Guest {
    /// `folder` is where the Mac keeps track of its holds.
    pub(crate) fn new(
        host: Arc<dyn AgentHost>,
        tools: Arc<ToolHost>,
        client: AgentClient,
        device: String,
        lease: Arc<dyn DeviceHolds>,
        folder: PathBuf,
    ) -> Arc<Self> {
        let restore = Restore::new(
            tools.clone(),
            host.clone(),
            device.clone(),
            client.id.clone(),
            folder,
        );
        Arc::new(Self {
            names: mac_names(&tools),
            host,
            tools,
            client,
            device,
            lease,
            restore,
            commands_allowed: AtomicBool::new(false),
            adb_used: AtomicBool::new(false),
            led_away: AtomicBool::new(false),
            offline: AtomicBool::new(false),
            may_be_offline: AtomicBool::new(false),
            saving: AtomicBool::new(false),
        })
    }

    /// Runs `tool`, a step with arguments that [`guest::operation`] checked. `session` is the
    /// hold's own, which shows only the logs and reports of this hold.
    pub(crate) async fn step(
        self: &Arc<Self>,
        session: &ToolSession,
        tool: &'static str,
        mut arguments: Map<String, Value>,
        cancel: CancellationToken,
    ) -> Reply {
        let Some(kind) = self.held_kind().await else {
            return failed(guest::DECLINED);
        };
        // Android reports its locale, but adb cannot change it without root. Do not
        // start a change or write a restore record for an unsupported operation.
        if kind == DeviceKind::Emulator && tool == "set_device_language" {
            return failed(guest::NOT_THIS_DEVICE);
        }
        arguments.insert("device".into(), json!(self.device));
        let answer = if guest::kind(tool) == Some(Kind::Change) {
            // The circuit stops waiting when its client goes. The change does not: it ends
            // first, and only then is the device put back.
            let hold = self.clone();
            tokio::spawn(async move { hold.change(tool, arguments, cancel).await })
                .await
                .unwrap_or(Err(guest::FAILED))
                .map(str::to_owned)
        } else {
            let read = self.read(session, tool, arguments);
            with_cancellation(cancel, read).await.map(|mut answer| {
                self.names.hide_in(&mut answer);
                answer.to_string()
            })
        };
        match answer {
            Ok(text) => Reply::Done { text },
            Err(sentence) => failed(sentence),
        }
    }

    /// Never for a real device, whatever the machine's sessions say of it.
    pub(crate) async fn is_on_and_held(&self) -> bool {
        self.held_kind().await.is_some()
    }

    async fn held_kind(&self) -> Option<DeviceKind> {
        let device = self
            .tools
            .registry
            .exact_virtual_device(&self.device)
            .await?;
        let access = self.host.access(
            self.device.clone(),
            self.client.id.clone(),
            HoldRequest::VerifyBooted,
        );
        matches!(access.await, HoldAnswer::Granted).then_some(device.kind)
    }

    /// The held device, when it is an Android emulator that goes away with the hold. The hub
    /// offers no other one for commands, adb or egress, and this does not rely on it.
    pub(crate) async fn disposable_emulator(&self) -> Result<DeviceDescriptor, Code> {
        let devices = self.tools.registry.devices(false).await;
        let device = devices
            .into_iter()
            .find(|device| device.id == self.device)
            .ok_or(Code::DeviceFailed)?;
        if device.kind != DeviceKind::Emulator || device.platform != DevicePlatform::Android {
            return Err(Code::Unsupported);
        }
        if !self.host.single_use() {
            return Err(Code::OnlyDisposable);
        }
        Ok(device)
    }

    async fn change(
        &self,
        tool: &'static str,
        arguments: Map<String, Value>,
        cancel: CancellationToken,
    ) -> Result<&'static str, &'static str> {
        if matches!(
            tool,
            "uninstall_app" | "set_app_permission" | "set_user_default" | "delete_user_default"
        ) {
            let app = arguments.get("bundle_id").and_then(Value::as_str);
            if !self.is_a_persons_app(app.unwrap_or_default()).await {
                return Err(guest::NOT_AN_INSTALLED_APP);
            }
        }
        // A disposable Mac's device goes with its hold.
        let mut turn = if self.host.single_use() {
            None
        } else {
            let mut turn = self.restore.turn().await.ok_or(guest::DECLINED)?;
            turn.before(tool, &arguments).await?;
            Some(turn)
        };
        if cancel.is_cancelled() {
            return Err(guest::CANCELLED);
        }
        // A session of its own, so that a question withdrawn here is this step's.
        let session = ToolSession::new(self.tools.clone(), self.client.clone())
            .pin_device(self.device.clone(), self.lease.clone(), None)
            .with_guest_steps();
        let result = run_to_its_end(
            session,
            APP_CONTROL_APPROVAL_LIMIT,
            tool,
            &arguments,
            cancel,
        )
        .await;
        succeeded(result).map_err(|sentence| {
            if sentence == guest::NEEDS_APPROVAL && self.host.single_use() {
                guest::NOBODY_AT_A_WORKER
            } else {
                sentence
            }
        })?;
        if let Some(turn) = &turn
            && tool == "set_location"
        {
            turn.confirm_location(&arguments).await?;
        }
        if let Some(turn) = &mut turn
            && tool == "incoming_call"
            && arguments["action"] == "end"
            && let Some(number) = arguments["number"].as_str()
        {
            turn.call_ended(number);
        }
        Ok(changed(tool))
    }

    /// Whether `app` is on the device and did not come with its system.
    async fn is_a_persons_app(&self, app: &str) -> bool {
        let Ok(session) = self.tools.registry.session(&self.device).await else {
            return false;
        };
        let apps = session.installed_apps().await.unwrap_or_default();
        crate::agent::by_a_person(&apps, app)
    }

    async fn read(
        &self,
        session: &ToolSession,
        tool: &'static str,
        arguments: Map<String, Value>,
    ) -> Result<Value, &'static str> {
        Ok(match tool {
            "get_foreground_app" => {
                let device = self.tools.registry.session(&self.device).await;
                let app = match device {
                    Ok(device) => device.foreground_app().await,
                    Err(error) => Err(error),
                };
                let app = app.map_err(|error| sentence(&error.into()))?;
                json!({"app": app.map(|app| json!({"name": app.name, "bundleId": app.bundle_id}))})
            }
            "list_apps" => {
                let mut listed = json_of(session, tool, &arguments).await?;
                let mut apps = items(&mut listed, "apps");
                let cut = apps.len() > guest::MAX_APPS;
                apps.truncate(guest::MAX_APPS);
                json!({"apps": apps, "cut": cut})
            }
            "list_app_permissions" => {
                let mut listed = json_of(session, tool, &arguments).await?;
                let app = &arguments["bundle_id"];
                let permissions: Vec<Value> = items(&mut listed, "entries")
                    .into_iter()
                    .filter(|entry| entry["bundle_id"] == *app)
                    .map(|entry| {
                        json!({
                            "service": entry["service"],
                            "authorization": entry["authorization"],
                        })
                    })
                    .collect();
                json!({"bundleId": app, "permissions": permissions})
            }
            "get_user_defaults" => {
                let read = json_of(session, tool, &arguments).await?;
                if read.to_string().len() > guest::MAX_DEFAULTS_BYTES {
                    return Err(guest::TOO_LARGE);
                }
                read
            }
            "get_device_settings" => settings(json_of(session, tool, &arguments).await?),
            "read_logs" => logs(json_of(session, tool, &arguments).await?),
            "list_crash_reports" => reports(json_of(session, tool, &arguments).await?),
            "read_crash_report" => self.report(session, arguments).await?,
            _ => return Err(guest::FAILED),
        })
    }

    /// Reads one report by the id a job knows. The device's own id can be a path on the Mac, so
    /// it is found again in the list of this hold's reports.
    async fn report(
        &self,
        session: &ToolSession,
        arguments: Map<String, Value>,
    ) -> Result<Value, &'static str> {
        let id = arguments.get("id").and_then(Value::as_str);
        let mut list = Map::from_iter([
            ("device".to_owned(), json!(self.device)),
            ("format".to_owned(), json!("json")),
        ]);
        if id.is_some() {
            list.insert("kind".into(), json!("all"));
            list.insert("limit".into(), json!(200));
        } else {
            list.insert("kind".into(), json!("crash"));
            list.insert("limit".into(), json!(1));
            for key in ["app", "wait_seconds"] {
                if let Some(value) = arguments.get(key) {
                    list.insert(key.into(), value.clone());
                }
            }
        }
        let mut listed = json_of(session, "list_crash_reports", &list).await?;
        let found = items(&mut listed, "reports").into_iter().find(|report| {
            let native = report["id"].as_str().unwrap_or_default();
            id.is_none_or(|id| guest::report_id(native) == id)
        });
        let Some(found) = found else {
            return Err(if id.is_some() {
                guest::NO_SUCH_REPORT
            } else {
                guest::NO_REPORT_YET
            });
        };
        let mut read = Map::from_iter([
            ("device".to_owned(), json!(self.device)),
            ("format".to_owned(), json!("json")),
            ("id".to_owned(), found["id"].clone()),
        ]);
        if let Some(raw) = arguments.get("raw") {
            read.insert("raw".into(), raw.clone());
        }
        let read = json_of(session, "read_crash_report", &read).await?;
        // Hidden before it is cut: half a folder would not be recognised.
        let text = |key: &str| read[key].as_str().map(|text| self.names.hide(text));
        let (summary, original) = (text("summary"), text("original"));
        let (summary, no_room) = cut(summary, guest::MAX_REPORT_BYTES);
        let left = guest::MAX_REPORT_BYTES - summary.as_ref().map_or(0, String::len);
        let (original, shortened) = cut(original, left);
        Ok(json!({
            "id": guest::report_id(found["id"].as_str().unwrap_or_default()),
            "process": found["process"],
            "date": found["date"],
            "summary": summary,
            "original": original,
            "cut": no_room || shortened || read["originalTruncated"] == true,
        }))
    }
}

/// The tool's answer, asked for as JSON.
async fn json_of(
    session: &ToolSession,
    tool: &str,
    arguments: &Map<String, Value>,
) -> Result<Value, &'static str> {
    let output = succeeded(session.call(tool, arguments).await)?;
    serde_json::from_str(&output.joined_text()).map_err(|_| guest::FAILED)
}

fn succeeded(result: Result<ToolOutput, ToolFailure>) -> Result<ToolOutput, &'static str> {
    match result {
        Ok(output) if !output.is_error => Ok(output),
        Ok(_) => Err(guest::FAILED),
        Err(failure) => Err(sentence(&failure)),
    }
}

/// The fixed sentence for a failure. The tool's own words stay on the Mac.
pub(crate) fn sentence(failure: &ToolFailure) -> &'static str {
    match failure {
        failure if failure.stopped_at_limit() => COMMAND_STOPPED,
        ToolFailure::Denied(_) => guest::DECLINED,
        ToolFailure::Cancelled => guest::CANCELLED,
        ToolFailure::Invalid(_) => guest::ARGUMENTS,
        ToolFailure::Failed(message) if message.starts_with(NOBODY_HERE_PREFIX) => {
            guest::NEEDS_APPROVAL
        }
        ToolFailure::Failed(message) if message.starts_with(NOBODY_ANSWERED_PREFIX) => {
            guest::UNANSWERED
        }
        ToolFailure::Failed(message) if message.starts_with(NO_REPORT) => guest::NO_REPORT_YET,
        ToolFailure::Failed(message)
            if message.contains("does not support reading logs in the simulator sandbox") =>
        {
            guest::SANDBOX_LOGS
        }
        // Every tool words a missing ability this way (`DeviceError::Unsupported`).
        ToolFailure::Failed(message) if message.contains("does not support") => {
            guest::NOT_THIS_DEVICE
        }
        ToolFailure::Failed(message)
            if message.contains("is not allowed to show notifications") =>
        {
            guest::MAY_NOT_NOTIFY
        }
        ToolFailure::Failed(_) => guest::FAILED,
    }
}

/// What a change answers. The tool's own words name the device and the Mac's folders.
fn changed(tool: &str) -> &'static str {
    match tool {
        "uninstall_app" => "The app and its data are gone from the device.",
        "set_app_permission" => "The permission is changed. A running app may have been ended.",
        "set_user_default" => "The preference is saved. An app reads it when it starts.",
        "delete_user_default" => "The preference is removed. An app sees that when it starts.",
        "set_device_setting" => "The setting is changed.",
        "set_device_language" => "The language or region is changed. Apps take it when they start.",
        "set_time_zone" => "The time zone is changed. Apps take it when they start.",
        "set_location" => "The location is set.",
        "clear_location" => "The location is no longer simulated.",
        "play_route" => "The device moves along the route.",
        "set_status_bar" => "The status bar is changed.",
        "clear_status_bar" => "The status bar shows its own values again.",
        "reset_keychain" => "The keychain is empty.",
        "simulate_memory_warning" => "The memory warning is sent.",
        "simulate_biometric" => "The sensor's event is sent.",
        "send_push_notification" => "The notification is sent.",
        "incoming_call" => "The call is changed.",
        "incoming_sms" => "The message is sent.",
        _ => "Done.",
    }
}

fn items(value: &mut Value, key: &str) -> Vec<Value> {
    match value.get_mut(key).map(Value::take) {
        Some(Value::Array(items)) => items,
        _ => Vec::new(),
    }
}

/// The settings without the reasons why one cannot be read, which are the Mac's own words.
fn settings(mut read: Value) -> Value {
    let mut settings = read["settings"].take();
    for setting in settings
        .as_object_mut()
        .into_iter()
        .flat_map(Map::values_mut)
    {
        if let Some(setting) = setting.as_object_mut() {
            setting.remove("reason");
        }
    }
    let locale = &read["locale"];
    json!({
        "settings": settings,
        "language": locale["language"],
        "region": locale["region"],
        "readFailed": !read["readError"].is_null(),
    })
}

/// The newest lines that fit.
fn logs(mut read: Value) -> Value {
    let entries = items(&mut read, "entries");
    let mut room = guest::MAX_LOG_BYTES;
    let mut kept: Vec<Value> = Vec::new();
    let count = entries.len();
    for entry in entries.into_iter().rev() {
        let size = entry.to_string().len() + 1;
        if size > room {
            break;
        }
        room -= size;
        kept.push(entry);
    }
    kept.reverse();
    let cut = kept.len() < count || read["omitted"] != 0 || read["at_limit"] == true;
    json!({"entries": kept, "cut": cut})
}

fn reports(mut read: Value) -> Value {
    let reports: Vec<Value> = items(&mut read, "reports")
        .into_iter()
        .map(|mut report| {
            report["id"] = json!(guest::report_id(report["id"].as_str().unwrap_or_default()));
            report
        })
        .collect();
    json!({ "reports": reports })
}

/// At most `limit` bytes of `text`, and whether there was more.
fn cut(text: Option<String>, limit: usize) -> (Option<String>, bool) {
    let Some(mut text) = text else {
        return (None, false);
    };
    if text.len() <= limit {
        return (Some(text), false);
    }
    let mut end = limit;
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    text.truncate(end);
    (Some(text), true)
}

fn failed(sentence: &str) -> Reply {
    Reply::Failed {
        message: sentence.into(),
    }
}

#[cfg(test)]
pub(crate) mod tests;
