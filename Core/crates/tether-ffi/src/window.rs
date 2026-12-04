//! Tether's window: the foreign trait the app implements for `select_device`, the mirroring
//! tools, `remove_device_from_list`, `unpair_device` and `open_web_inspector`, its records, and the adapter that makes it a
//! `tether-core` `WindowHost`.
//!
//! The app does the work on its own models (the sidebar's selection, each device's mirror, the
//! list's removed devices); Rust has checked what it can first and passes the answer on.

use std::sync::Arc;

use async_trait::async_trait;
use tether_core::window::{WindowAction, WindowHost};

#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum FfiWindowAction {
    SelectDevice,
    StartMirroring,
    StopMirroring,
    ReconnectMirroring,
    RemoveFromList,
    UnpairDevice,
    OpenWebInspector,
}

impl From<WindowAction> for FfiWindowAction {
    fn from(action: WindowAction) -> Self {
        match action {
            WindowAction::SelectDevice => Self::SelectDevice,
            WindowAction::StartMirroring => Self::StartMirroring,
            WindowAction::StopMirroring => Self::StopMirroring,
            WindowAction::ReconnectMirroring => Self::ReconnectMirroring,
            WindowAction::RemoveFromList => Self::RemoveFromList,
            WindowAction::UnpairDevice => Self::UnpairDevice,
            WindowAction::OpenWebInspector => Self::OpenWebInspector,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiWindowRequest {
    pub action: FfiWindowAction,
    pub device_id: String,
    /// The web view an action names (`open_web_inspector`), as the web view tools take it; nil
    /// for the device's only one, and for actions that name none.
    pub page: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiWindowReply {
    /// One or two sentences on what happened, for the agent.
    pub message: String,
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error, uniffi::Error)]
pub enum FfiWindowError {
    /// The window could not do it; the message says why, for the agent.
    #[error("{message}")]
    Refused { message: String },
}

impl From<uniffi::UnexpectedUniFFICallbackError> for FfiWindowError {
    fn from(error: uniffi::UnexpectedUniFFICallbackError) -> Self {
        Self::Refused {
            message: format!("Tether's window failed unexpectedly: {}", error.reason),
        }
    }
}

/// Tether's window, implemented in Swift by `WindowAdapter` over the app's `AgentWindowControl`.
#[uniffi::export(with_foreign)]
#[async_trait]
pub trait FfiWindowHost: Send + Sync {
    async fn perform(&self, request: FfiWindowRequest) -> Result<FfiWindowReply, FfiWindowError>;
}

pub struct WindowHostAdapter(pub Arc<dyn FfiWindowHost>);

#[async_trait]
impl WindowHost for WindowHostAdapter {
    async fn perform(&self, action: WindowAction, device_id: &str) -> Result<String, String> {
        self.perform_on_page(action, device_id, None).await
    }

    async fn perform_on_page(
        &self,
        action: WindowAction,
        device_id: &str,
        page: Option<&str>,
    ) -> Result<String, String> {
        let request = FfiWindowRequest {
            action: action.into(),
            device_id: device_id.to_owned(),
            page: page.map(str::to_owned),
        };
        match self.0.perform(request).await {
            Ok(reply) => Ok(reply.message),
            Err(FfiWindowError::Refused { message }) => Err(message),
        }
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Mutex;

    use super::*;

    #[derive(Default)]
    struct Recorder {
        requests: Mutex<Vec<FfiWindowRequest>>,
        refuses: bool,
    }

    #[async_trait]
    impl FfiWindowHost for Recorder {
        async fn perform(
            &self,
            request: FfiWindowRequest,
        ) -> Result<FfiWindowReply, FfiWindowError> {
            self.requests.lock().unwrap().push(request.clone());
            if self.refuses {
                return Err(FfiWindowError::Refused {
                    message: "No window.".into(),
                });
            }
            Ok(FfiWindowReply {
                message: format!("{:?} {}", request.action, request.device_id),
            })
        }
    }

    #[tokio::test]
    async fn every_action_reaches_the_host_with_its_device() {
        let recorder = Arc::new(Recorder::default());
        let adapter = WindowHostAdapter(recorder.clone());
        for action in WindowAction::ALL {
            let text = adapter.perform(action, "SIM-1").await.unwrap();
            assert_eq!(text, format!("{:?} SIM-1", FfiWindowAction::from(action)));
        }
        let actions: Vec<FfiWindowAction> = recorder
            .requests
            .lock()
            .unwrap()
            .iter()
            .map(|r| r.action)
            .collect();
        assert_eq!(
            actions,
            [
                FfiWindowAction::SelectDevice,
                FfiWindowAction::StartMirroring,
                FfiWindowAction::StopMirroring,
                FfiWindowAction::ReconnectMirroring,
                FfiWindowAction::RemoveFromList,
                FfiWindowAction::UnpairDevice,
                FfiWindowAction::OpenWebInspector,
            ]
        );
    }

    #[tokio::test]
    async fn a_page_reaches_the_host() {
        let recorder = Arc::new(Recorder::default());
        let adapter = WindowHostAdapter(recorder.clone());
        let text = adapter
            .perform_on_page(WindowAction::OpenWebInspector, "SIM-1", Some("PID:7/1"))
            .await
            .unwrap();
        assert_eq!(text, "OpenWebInspector SIM-1");
        adapter
            .perform(WindowAction::SelectDevice, "SIM-1")
            .await
            .unwrap();
        let pages: Vec<Option<String>> = recorder
            .requests
            .lock()
            .unwrap()
            .iter()
            .map(|r| r.page.clone())
            .collect();
        assert_eq!(pages, [Some("PID:7/1".to_owned()), None]);
    }

    #[tokio::test]
    async fn a_refusal_is_the_message() {
        let adapter = WindowHostAdapter(Arc::new(Recorder {
            refuses: true,
            ..Recorder::default()
        }));
        assert_eq!(
            adapter.perform(WindowAction::SelectDevice, "SIM-1").await,
            Err("No window.".to_owned())
        );
    }
}
