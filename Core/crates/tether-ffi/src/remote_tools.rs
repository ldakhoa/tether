//! The tools a paired remote client (the browser page) may call, for `TetherRemoteHost`. The
//! list and its limits live in `tether_core::tools::remote`; this only carries calls across.

use std::sync::Arc;
use std::time::Duration;

use tether_core::host::AgentClient;
use tether_core::tools::remote::{RemoteTools, asks_the_person};
use tether_core::tools::standalone::{NOT_STANDALONE, Refusal};
use tether_core::tools::{Content, ToolFailure, ToolOutput};
use tokio::sync::watch;
use tokio_util::sync::CancellationToken;

use crate::server::FfiAgentServer;
use crate::{on_runtime, runtime};

#[uniffi::export(with_foreign)]
pub trait FfiReplayAccess: Send + Sync {
    fn permitted(&self) -> bool;
}

#[uniffi::export]
impl FfiAgentServer {
    pub fn replay_step(
        &self,
        client_id: String,
        client_name: String,
        device_id: String,
        arguments_json: String,
        access: Arc<dyn FfiReplayAccess>,
    ) -> Arc<FfiAskedCall> {
        let host = self.tool_host();
        let client = AgentClient {
            id: client_id,
            name: client_name,
            version: None,
        };
        FfiAskedCall::start(move |token| {
            tether_core::flow::browser::replay(
                host,
                client,
                device_id,
                arguments_json,
                token,
                move || access.permitted(),
            )
        })
    }
}

/// A tool a remote client may call.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiRemoteTool {
    pub name: String,
    pub title: String,
    /// False for a tool that acts on the Mac (`create_simulator`): a call to it names no device.
    pub takes_device: bool,
    /// Whether a call is put to the person at the host (`uninstall_app`).
    pub asks_the_person: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiRemoteToolImage {
    pub mime_type: String,
    pub data: Vec<u8>,
}

/// What a remote call produced. `is_error`: the tool ran and reports a failure in `text`.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiRemoteToolOutput {
    pub text: String,
    pub images: Vec<FfiRemoteToolImage>,
    pub is_error: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error, uniffi::Error)]
pub enum FfiRemoteToolError {
    /// Not a tool, an argument or a device a remote client may use.
    #[error("{message}")]
    Refused { message: String },
    /// The tool ran and failed, or took too long.
    #[error("{message}")]
    Failed { message: String },
    #[error("Cancelled.")]
    Cancelled,
}

impl From<ToolFailure> for FfiRemoteToolError {
    fn from(failure: ToolFailure) -> Self {
        match failure {
            ToolFailure::Invalid(message) => Self::Refused { message },
            ToolFailure::Failed(message) | ToolFailure::Denied(message) => Self::Failed { message },
            ToolFailure::Cancelled => Self::Cancelled,
        }
    }
}

fn remote_tool_output(output: ToolOutput) -> FfiRemoteToolOutput {
    let mut text = Vec::new();
    let mut images = Vec::new();
    for content in output.content {
        match content {
            Content::Text(line) => text.push(line),
            Content::Image { data, mime_type } => images.push(FfiRemoteToolImage {
                mime_type: mime_type.to_owned(),
                data,
            }),
        }
    }
    FfiRemoteToolOutput {
        text: text.join("\n"),
        images,
        is_error: output.is_error,
    }
}

type AskedOutcome = Option<Result<FfiRemoteToolOutput, FfiRemoteToolError>>;

/// A remote call that is put to the person at the host: installing an app a paired browser
/// uploaded, or uninstalling one. Cancelling withdraws the question; what has started finishes,
/// and `result` says how it went.
#[derive(uniffi::Object)]
pub struct FfiAskedCall {
    receiver: watch::Receiver<AskedOutcome>,
    token: CancellationToken,
}

impl FfiAskedCall {
    /// Runs `call` on the bindings' runtime, handing it the token that `cancel` fires.
    fn start<F>(call: impl FnOnce(CancellationToken) -> F) -> Arc<Self>
    where
        F: Future<Output = Result<ToolOutput, ToolFailure>> + Send + 'static,
    {
        let token = CancellationToken::new();
        let future = call(token.clone());
        let (sender, receiver) = watch::channel(None);
        runtime().spawn(async move {
            let result = future.await.map(remote_tool_output).map_err(Into::into);
            let _ = sender.send(Some(result));
        });
        Arc::new(Self { receiver, token })
    }
}

#[uniffi::export]
impl FfiAskedCall {
    /// Waits for the call to finish. Can be awaited more than once.
    pub async fn result(&self) -> Result<FfiRemoteToolOutput, FfiRemoteToolError> {
        let mut receiver = self.receiver.clone();
        match receiver.wait_for(Option::is_some).await {
            Ok(outcome) => outcome
                .clone()
                .unwrap_or(Err(FfiRemoteToolError::Cancelled)),
            Err(_) => Err(FfiRemoteToolError::Cancelled),
        }
    }

    pub fn cancel(&self) {
        self.token.cancel();
    }
}

impl Drop for FfiAskedCall {
    fn drop(&mut self) {
        self.token.cancel();
    }
}

/// The names `tether_core` knows, so the app's tests can check its own lists against them.
#[uniffi::export]
pub fn ffi_tool_names() -> Vec<String> {
    tether_core::tools::Tool::ALL
        .iter()
        .map(|tool| tool.name().to_owned())
        .collect()
}

/// Whether a remote call to the tool named `name` is put to the person at the host, so it is
/// started with `FfiAgentServer::ask_remote_tool`, which can be withdrawn.
#[uniffi::export]
pub fn ffi_remote_tool_asks_the_person(name: String) -> bool {
    asks_the_person(&name)
}

/// A tool that needs Tether.app, from `tether_core::tools::standalone::NOT_STANDALONE`.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiToolNeedingApp {
    pub name: String,
    /// The standalone host lists it and refuses a call; false when `tools/list` leaves it out.
    pub listed: bool,
    pub reason: String,
}

#[uniffi::export]
pub fn ffi_tools_needing_app() -> Vec<FfiToolNeedingApp> {
    NOT_STANDALONE
        .iter()
        .map(|(tool, how, reason)| FfiToolNeedingApp {
            name: tool.name().to_owned(),
            listed: *how == Refusal::WhenCalled,
            reason: (*reason).to_owned(),
        })
        .collect()
}

#[uniffi::export]
impl FfiAgentServer {
    /// The tools a remote client may call on this server's devices. `network_capture` adds the
    /// listed `network_*` tools; it is the person's Allow Network Capture in the Browser setting.
    pub fn remote_tools(&self, network_capture: bool) -> Vec<FfiRemoteTool> {
        RemoteTools::new(self.tool_host())
            .with_network_capture(network_capture)
            .tools()
            .into_iter()
            .map(|tool| FfiRemoteTool {
                name: tool.name().to_owned(),
                title: tool.title().to_owned(),
                takes_device: tool.takes_device(),
                asks_the_person: asks_the_person(tool.name()),
            })
            .collect()
    }

    /// Runs one remote call on `device_id` (empty for a tool that takes no device), recorded in the
    /// activity list as `client_name`'s. For the calls that ask the person nothing; the others go
    /// to `ask_remote_tool`. `network_capture` as for `remote_tools`. Dropping the future cancels
    /// the call, but
    /// cancelling the Swift task does not drop it: the generated bindings pass no cancellation on,
    /// so from Swift it runs until it finishes or `timeout` passes.
    #[allow(clippy::too_many_arguments)]
    pub async fn call_remote_tool(
        &self,
        client_id: String,
        client_name: String,
        device_id: String,
        tool: String,
        arguments_json: String,
        timeout: Duration,
        network_capture: bool,
    ) -> Result<FfiRemoteToolOutput, FfiRemoteToolError> {
        let tools = RemoteTools::new(self.tool_host()).with_network_capture(network_capture);
        let cancel = CancellationToken::new();
        let _cancel_when_dropped = cancel.clone().drop_guard();
        let client = AgentClient {
            id: client_id,
            name: client_name,
            version: None,
        };
        let output = on_runtime(async move {
            tools
                .call(client, &device_id, &tool, &arguments_json, timeout, cancel)
                .await
        })
        .await?;
        Ok(remote_tool_output(output))
    }

    /// Starts a remote call that is put to the person at the host (`ffi_remote_tool_asks_the_person`),
    /// with the arguments and the record of `call_remote_tool`. Cancelling what comes back
    /// withdraws the question.
    pub fn ask_remote_tool(
        &self,
        client_id: String,
        client_name: String,
        device_id: String,
        tool: String,
        arguments_json: String,
        timeout: Duration,
    ) -> Arc<FfiAskedCall> {
        let tools = RemoteTools::new(self.tool_host());
        let client = AgentClient {
            id: client_id,
            name: client_name,
            version: None,
        };
        FfiAskedCall::start(|cancel| async move {
            tools
                .call(client, &device_id, &tool, &arguments_json, timeout, cancel)
                .await
        })
    }

    /// Installs the app file a paired browser uploaded to `device_id`, which the host keeps at
    /// `staged_path`. It asks the person as `install_app` does for an agent, and is recorded in
    /// the activity list as `client_name`'s. See `RemoteTools::install_uploaded_app`.
    pub fn install_uploaded_app(
        &self,
        client_id: String,
        client_name: String,
        device_id: String,
        staged_path: String,
        timeout: Duration,
    ) -> Arc<FfiAskedCall> {
        let tools = RemoteTools::new(self.tool_host());
        let client = AgentClient {
            id: client_id,
            name: client_name,
            version: None,
        };
        FfiAskedCall::start(|cancel| async move {
            tools
                .install_uploaded_app(client, &device_id, &staged_path, timeout, cancel)
                .await
        })
    }
}
