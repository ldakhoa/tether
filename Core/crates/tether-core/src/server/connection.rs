//! One MCP session over one accepted socket connection.

use std::pin::Pin;
use std::sync::{Arc, OnceLock};
use std::task::{Context, Poll};
use std::time::Duration;

use base64::Engine;
use rmcp::ErrorData as McpError;
use rmcp::RoleServer;
use rmcp::ServerHandler;
use rmcp::model::{
    CallToolRequestParams, CallToolResponse, CallToolResult, ClientCapabilities, ContentBlock,
    CustomRequest, CustomResult, DiscoverResult, ErrorCode, Implementation,
    InitializeRequestParams, InitializeResult, ListToolsResult, PaginatedRequestParams,
    ServerCapabilities, ServerConfig, ToolAnnotations,
};
use rmcp::service::RequestContext;
use rmcp::transport::async_rw::AsyncRwTransport;
use tokio::io::{AsyncRead, ReadBuf};
use tokio::net::UnixStream;
use tokio_util::sync::CancellationToken;

use crate::device::with_cancellation;
use crate::host::AgentClient;
use crate::tools::catalog::{self, Tool};
use crate::tools::reach;
use crate::tools::{Content, ToolFailure, ToolHost, ToolOutput, ToolSession};

/// Lines longer than this (a runaway client) close the connection.
const MAX_LINE: usize = 32 * 1024 * 1024;

/// How long a cancelled call may take to lift its fingers before its future is dropped.
const CANCEL_GRACE: Duration = Duration::from_secs(1);

const UNKNOWN_AGENT: &str = "Unknown agent";

pub const SERVER_NAME: &str = "tether";

/// What `tether status` asks for the counts behind its lines. Not a tool: agents have no use for
/// it. A server that cannot answer says "Method not found", as one from before it does.
pub const CAPACITY_METHOD: &str = "tether/capacity";

/// What `tether shutdown --all` asks first: the running simulators and emulators, which of them
/// this Tether started and who uses them. Not a tool, like [`STOP_METHOD`]: they act for the
/// person at the Mac, across everyone's devices.
pub const RUNNING_METHOD: &str = "tether/running-devices";

/// Shuts down one device of that list. The parameters are [`StopRequest`].
pub const STOP_METHOD: &str = "tether/shutdown-device";

/// Opt a script connection into one recipient, captured before the first step.
pub const SCRIPT_RECIPIENT: &str = "dev.tether/script-recipient";

/// Process-local registrations, for explicit device selection on this host.
pub const REGISTRATIONS_METHOD: &str = "tether/device-registrations";

/// Issue or atomically consume a local failed-comparison receipt.
pub const RECEIPT_METHOD: &str = "tether/comparison-receipt";

#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct ReceiptRequest {
    binding: String,
    claim: Option<String>,
}

/// The methods answered on the host's own socket only. The HTTP bridge refuses them.
pub const LOCAL_METHODS: [&str; 4] = [
    RUNNING_METHOD,
    STOP_METHOD,
    REGISTRATIONS_METHOD,
    RECEIPT_METHOD,
];

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct StopRequest {
    pub id: String,
    /// The start of the device that was listed; a later one is left alone.
    pub registration: String,
    /// The use of the device that was listed ([`RunningDevice::use_id`]), to end it first. A device
    /// in use is refused without it, and when somebody else uses it by now.
    ///
    /// [`RunningDevice::use_id`]: crate::device::RunningDevice::use_id
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub use_id: Option<String>,
}

/// Cancels `token` when the peer closes its end, so that calls still running (an approval
/// waiting for the user, say) stop at once instead of when rmcp's drain timer runs out.
struct HangUpWatcher<R> {
    inner: R,
    token: CancellationToken,
}

impl<R: AsyncRead + Unpin> AsyncRead for HangUpWatcher<R> {
    fn poll_read(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &mut ReadBuf<'_>,
    ) -> Poll<std::io::Result<()>> {
        let before = buf.filled().len();
        let wanted = buf.remaining() > 0;
        let poll = Pin::new(&mut self.inner).poll_read(cx, buf);
        match &poll {
            Poll::Ready(Ok(())) if wanted && buf.filled().len() == before => self.token.cancel(),
            Poll::Ready(Err(_)) => self.token.cancel(),
            _ => {}
        }
        poll
    }
}

struct Connection {
    session: Arc<ToolSession>,
    version: String,
    headless: bool,
    /// The host keeps one person per device ([`crate::tools::ToolHost::holds`]).
    sessions: bool,
    /// The client's software name and the name shown in approval prompts.
    client_names: OnceLock<(String, String)>,
}

impl Connection {
    /// Records who is on the other end and what it declared: its name for the activity feed, the
    /// software name that picks a goal's model, and the capabilities Tether reads.
    fn meet(
        &self,
        info: &Implementation,
        capabilities: impl FnOnce() -> ClientCapabilities,
        peer: &rmcp::service::Peer<RoleServer>,
    ) -> Result<(), McpError> {
        let name = [info.title.as_deref(), Some(info.name.as_str())]
            .into_iter()
            .flatten()
            .find(|name| !name.trim().is_empty())
            .unwrap_or(UNKNOWN_AGENT);

        // Calls can arrive concurrently. Finish identifying the client before any call uses
        // the session, and keep its approvals with the agent the user saw.
        let (software, displayed) = self.client_names.get_or_init(|| {
            let version = (!info.version.is_empty()).then_some(info.version.as_str());
            self.session.identify(name, version);
            self.configure(&info.name, &capabilities(), peer);
            (info.name.clone(), name.to_owned())
        });
        if software != &info.name || displayed != name {
            return Err(McpError::invalid_params(
                "The MCP client changed. Open a new connection for each agent.",
                None,
            ));
        }
        Ok(())
    }

    fn configure(
        &self,
        software: &str,
        capabilities: &ClientCapabilities,
        peer: &rmcp::service::Peer<RoleServer>,
    ) {
        if capabilities
            .experimental
            .as_ref()
            .is_some_and(|capabilities| {
                capabilities.contains_key(crate::device_holds::RELEASE_ON_CLOSE)
            })
        {
            self.session.release_on_close();
        }
        // The `tether` command names the agent that runs it (see `goal::AGENT_CAPABILITY`), so
        // `run_goal` follows that agent rather than the command itself.
        match crate::goal::ModelSource::declared(capabilities) {
            Some(source) => self
                .session
                .identify_software(source.defaults().client_name),
            None => self.session.identify_software(software),
        }
        self.session
            .attach_notice(crate::terminal::PeerNotice::new(peer.clone()));
        // The `tether` command declares this only when a person is at its terminal; the server
        // then asks there when the host has nobody to ask (see `crate::terminal`).
        if crate::terminal::declared(capabilities) {
            self.session
                .attach_terminal(crate::terminal::PeerTerminal::new(peer.clone()));
        }
    }

    /// A client of the 2026-07-28 protocol sends no `initialize`: it opens with
    /// `server/discover`, and every request names it in `_meta`. The first request that does is
    /// where Tether learns who it is.
    fn meet_in_request(&self, context: &RequestContext<RoleServer>) -> Result<(), McpError> {
        let Some(info) = context.meta.client_info() else {
            return Ok(());
        };
        self.meet(
            &info,
            || context.meta.client_capabilities().unwrap_or_default(),
            &context.peer,
        )
    }

    /// The instructions for the agent that connected: it is pointed at run_goal when that is
    /// its better tool.
    fn instructions(&self) -> String {
        catalog::instructions_for_agent(self.headless, self.sessions, self.prefers_goals())
    }

    /// Whether run_goal is on for the agent that connected and is its better tool.
    fn prefers_goals(&self) -> bool {
        self.session
            .goal_source()
            .is_ok_and(|status| status.source.prefers_goals())
    }
}

pub fn mcp_tool(tool: Tool) -> rmcp::model::Tool {
    let annotations = tool.annotations();
    let mut hints = ToolAnnotations::with_title(annotations.title)
        .read_only(annotations.read_only)
        .open_world(annotations.open_world);
    if let Some(destructive) = annotations.destructive {
        hints = hints.destructive(destructive);
    }
    if let Some(idempotent) = annotations.idempotent {
        hints = hints.idempotent(idempotent);
    }
    let definition = rmcp::model::Tool::new(
        tool.name(),
        tool.description(),
        Arc::new(tool.input_schema()),
    )
    .with_title(tool.title())
    .with_annotations(hints);

    // Claude Code can offer the common controls without a discovery round trip.
    // Leave the other tools unmarked so client preferences still apply.
    if matches!(
        tool,
        Tool::ListDevices
            | Tool::Screenshot
            | Tool::DescribeUi
            | Tool::Tap
            | Tool::Swipe
            | Tool::Scroll
            | Tool::TypeText
            | Tool::Fill
            | Tool::GoBack
            | Tool::WaitFor
            | Tool::Settle
            | Tool::LaunchApp
            | Tool::Batch
            | Tool::RunSteps
            | Tool::RunOnDevices
            | Tool::GetAlert
    ) {
        let mut meta = rmcp::model::MetaObject::new();
        meta.0.insert("anthropic/alwaysLoad".into(), true.into());
        definition.with_meta(meta)
    } else {
        definition
    }
}

fn result(output: ToolOutput) -> CallToolResult {
    let content: Vec<ContentBlock> = output
        .content
        .into_iter()
        .map(|block| match block {
            Content::Text(text) => ContentBlock::text(text),
            Content::Image { data, mime_type } => ContentBlock::image(
                base64::engine::general_purpose::STANDARD.encode(data),
                mime_type,
            ),
        })
        .collect();
    if output.is_error {
        CallToolResult::error(content)
    } else {
        CallToolResult::success(content)
    }
}

impl ServerHandler for Connection {
    fn get_info(&self) -> ServerConfig {
        InitializeResult::new(ServerCapabilities::builder().enable_tools().build())
            .with_server_info(Implementation::new(SERVER_NAME, self.version.clone()))
            .with_instructions(catalog::instructions_for(self.headless, self.sessions))
    }

    async fn initialize(
        &self,
        request: InitializeRequestParams,
        context: RequestContext<RoleServer>,
    ) -> Result<InitializeResult, McpError> {
        let mut result = self.negotiate_initialize(&request)?;
        self.meet(
            &request.client_info,
            || request.capabilities.clone(),
            &context.peer,
        )?;
        if let Some(script) = request
            .capabilities
            .experimental
            .as_ref()
            .and_then(|caps| caps.get(SCRIPT_RECIPIENT))
        {
            self.session
                .bind_script(script.get("device").and_then(|value| value.as_str()))
                .await;
        }
        context.peer.set_peer_info(request);
        result.instructions = Some(self.instructions());
        result.meta.get_or_insert_with(Default::default).insert(
            "dev.tether/host".into(),
            self.session.host().instance.to_string().into(),
        );
        Ok(result)
    }

    async fn discover(
        &self,
        context: RequestContext<RoleServer>,
    ) -> Result<DiscoverResult, McpError> {
        self.meet_in_request(&context)?;
        let mut info = self.get_info();
        info.instructions = Some(self.instructions());
        Ok(DiscoverResult::from_server_info(
            self.supported_protocol_versions().into_owned(),
            info,
        ))
    }

    async fn list_tools(
        &self,
        _request: Option<PaginatedRequestParams>,
        context: RequestContext<RoleServer>,
    ) -> Result<ListToolsResult, McpError> {
        self.meet_in_request(&context)?;
        let goals = self.prefers_goals();
        Ok(ListToolsResult::with_all_items(
            self.session
                .offered_tools()
                .await
                .into_iter()
                .map(|tool| {
                    let mut definition = mcp_tool(tool);
                    // Not every agent shows its model the instructions, so the tool says it too.
                    if goals && tool == Tool::RunGoal {
                        definition.description = Some(
                            format!("{} {}", catalog::GOAL_DESCRIPTION_LEAD, tool.description())
                                .into(),
                        );
                    }
                    definition
                })
                .collect(),
        ))
    }

    async fn on_custom_request(
        &self,
        request: CustomRequest,
        _context: RequestContext<RoleServer>,
    ) -> Result<CustomResult, McpError> {
        if request.method == CAPACITY_METHOD
            && let Some(capacity) = self.session.host().registry.capacity().await
        {
            return Ok(CustomResult::new(capacity));
        }
        if request.method == RUNNING_METHOD
            && let Some(devices) = self.session.host().registry.running_devices().await
        {
            return Ok(CustomResult::new(serde_json::json!({"devices": devices})));
        }
        if request.method == RECEIPT_METHOD {
            let receipt = request
                .params_as::<ReceiptRequest>()
                .ok()
                .flatten()
                .and_then(|args| {
                    self.session
                        .host()
                        .receipts
                        .issue_or_claim(
                            args.binding,
                            args.claim
                                .map(|value| uuid::Uuid::parse_str(&value))
                                .transpose()
                                .ok()?,
                        )
                        .map(|receipt| receipt.to_string())
                })
                .ok_or_else(|| {
                    McpError::invalid_params("This failure is no longer available for retry.", None)
                })?;
            return Ok(CustomResult::new(serde_json::json!({"receipt": receipt})));
        }
        if request.method == REGISTRATIONS_METHOD {
            let registrations = self
                .session
                .host()
                .registry
                .device_registrations()
                .await
                .map_err(|_| McpError::internal_error("Cannot verify the device list.", None))?;
            return Ok(CustomResult::new(
                serde_json::json!({"devices": registrations}),
            ));
        }
        if request.method == STOP_METHOD {
            let Ok(Some(stop)) = request.params_as::<StopRequest>() else {
                return Err(McpError::invalid_params(
                    "Name the device to shut down.",
                    None,
                ));
            };
            let registry = &self.session.host().registry;
            return registry
                .shutdown_started(&stop.id, &stop.registration, stop.use_id.as_deref())
                .await
                .map(|()| CustomResult::new(serde_json::json!({})))
                .map_err(|error| McpError::internal_error(error.to_string(), None));
        }
        Err(McpError::new(
            ErrorCode::METHOD_NOT_FOUND,
            request.method,
            None,
        ))
    }

    async fn call_tool(
        &self,
        request: CallToolRequestParams,
        context: RequestContext<RoleServer>,
    ) -> Result<CallToolResponse, McpError> {
        self.meet_in_request(&context)?;
        let token = context.ct.clone();
        let session = self.session.clone();
        let name = request.name.to_string();
        let exact = context
            .meta
            .get("dev.tether/exactDevice")
            .and_then(|value| value.as_bool())
            == Some(true);
        let arguments = request.arguments.unwrap_or_default();
        let registration = context.meta.get("dev.tether/registration");
        let call = with_cancellation(token.clone(), async {
            let run = session.call_with_target(&name, &arguments, exact);
            if let Some(token) = registration {
                let Some((id, token)) = arguments
                    .get("device")
                    .and_then(|value| value.as_str())
                    .zip(token.as_str())
                    .filter(|(_, token)| exact && !token.is_empty())
                else {
                    return Err(ToolFailure::Invalid("Select one registered device.".into()));
                };
                crate::device::with_registration(id, token, run).await
            } else {
                run.await
            }
        });
        tokio::pin!(call);
        let outcome = tokio::select! {
            outcome = &mut call => outcome,
            // The call sees the token too; give it a moment to end cleanly, then drop it.
            _ = token.cancelled() => tokio::time::timeout(CANCEL_GRACE, &mut call)
                .await
                .unwrap_or(Err(ToolFailure::Cancelled)),
        };
        match outcome {
            Ok(output) => Ok(CallToolResponse::Complete(result(output))),
            Err(ToolFailure::Invalid(message)) => Err(McpError::invalid_params(message, None)),
            Err(failure @ (ToolFailure::Failed(_) | ToolFailure::Denied(_))) => {
                let message = failure.to_string();
                let input = reach::missing_input(&message);
                let mut result = CallToolResult::error(vec![ContentBlock::text(message)]);
                // The input was missing and nothing was sent, so a script may call again.
                result.structured_content = input.map(|input| {
                    serde_json::json!({
                        "code": "input_unavailable",
                        "input": input.path,
                        "retryable": true,
                    })
                });
                Ok(CallToolResponse::Complete(result))
            }
            // rmcp drops the response to a cancelled request; this only reaches a peer that hung up.
            Err(ToolFailure::Cancelled) => Err(McpError::internal_error("Cancelled.", None)),
        }
    }
}

/// Serves MCP on `stream` until the peer hangs up or `parent` is cancelled.
pub async fn serve(
    host: Arc<ToolHost>,
    stream: UnixStream,
    version: String,
    parent: CancellationToken,
) {
    let token = parent.child_token();
    let (read, write) = stream.into_split();
    let read = HangUpWatcher {
        inner: read,
        token: token.clone(),
    };
    let headless = host.headless;
    let sessions = host.holds.is_some();
    let session = Arc::new(ToolSession::new(host, AgentClient::new(UNKNOWN_AGENT)));
    // Every agent is one holder in the remote control's device sessions, when it keeps them.
    session.keep_to_device_holds();
    let handler = Connection {
        session: session.clone(),
        version,
        headless,
        sessions,
        client_names: OnceLock::new(),
    };
    let transport = AsyncRwTransport::<RoleServer, _, _>::new_server(read, write)
        .with_max_line_length(MAX_LINE);
    if let Ok(running) =
        rmcp::service::serve_server_with_ct(handler, transport, token.clone()).await
    {
        let _ = running.waiting().await;
    }
    token.cancel();
    // The agent is gone: its temporary simulators go with it. Detached, so winding the server
    // down does not cut a deletion short; what it does not finish is left in the app's record,
    // and the next launch deletes it.
    tokio::spawn(async move {
        session.close().await;
    });
}
