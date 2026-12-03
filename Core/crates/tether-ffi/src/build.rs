//! Build & Run for the app's Build button (`XcodeBuildService`).

use std::sync::{Arc, Mutex};
use std::time::Duration;

use tether_core::build::{BuildEvent, BuildFailure, BuildRequest, BuildStep, XcodeBuilder};
use tether_core::tools::HostPaths;
use tokio::sync::watch;
use tokio_util::sync::CancellationToken;

use crate::hosts::{FfiSessionHost, SessionAdapter};
use crate::types::{optional_path, path_string};
use crate::{on_runtime, runtime};

#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum FfiBuildStep {
    OpeningProject,
    Building,
    Installing,
    Launching,
}

impl From<BuildStep> for FfiBuildStep {
    fn from(s: BuildStep) -> Self {
        match s {
            BuildStep::OpeningProject => Self::OpeningProject,
            BuildStep::Building => Self::Building,
            BuildStep::Installing => Self::Installing,
            BuildStep::Launching => Self::Launching,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Enum)]
pub enum FfiBuildEvent {
    Step {
        step: FfiBuildStep,
    },
    /// One line of build output.
    Log {
        line: String,
    },
}

/// Gets every step and log line, in order, from a build thread. Must return quickly.
#[uniffi::export(with_foreign)]
pub trait FfiBuildObserver: Send + Sync {
    fn event(&self, event: FfiBuildEvent);
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiBuildRequest {
    /// An `.xcodeproj`, an `.xcworkspace`, or a folder holding one.
    pub project_path: String,
    pub scheme: Option<String>,
    pub configuration: String,
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiBuildResult {
    pub bundle_id: String,
    pub product_path: String,
    pub scheme: String,
    pub duration: Duration,
    pub log_path: String,
    pub process_id: Option<i32>,
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error, uniffi::Error)]
pub enum FfiBuildError {
    #[error("{message}")]
    Failed {
        step: FfiBuildStep,
        message: String,
        details: Vec<String>,
        log_path: Option<String>,
        /// Message, details and log path as one text.
        report: String,
    },
    #[error("The build was cancelled.")]
    Cancelled,
}

impl From<BuildFailure> for FfiBuildError {
    fn from(f: BuildFailure) -> Self {
        let report = f.report();
        Self::Failed {
            step: f.step.into(),
            message: f.message,
            details: f.details,
            log_path: f.log.as_deref().map(path_string),
            report,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiBuilderConfig {
    /// `/usr/bin/xcodebuild` by default.
    pub xcodebuild_path: Option<String>,
    /// `~/Library/Caches/dev.tether.Tether/Builds` by default.
    pub derived_data_root: Option<String>,
}

#[derive(uniffi::Object)]
pub struct FfiXcodeBuilder {
    builder: XcodeBuilder,
}

#[uniffi::export]
impl FfiXcodeBuilder {
    #[uniffi::constructor]
    pub fn new(config: FfiBuilderConfig) -> Arc<Self> {
        let mut builder = XcodeBuilder::new(&HostPaths::from_environment().home);
        if let Some(path) = optional_path(config.xcodebuild_path) {
            builder.xcodebuild = path;
        }
        if let Some(path) = optional_path(config.derived_data_root) {
            builder.derived_data_root = path;
        }
        Arc::new(Self { builder })
    }

    /// The project's shared schemes.
    pub async fn schemes(&self, project_path: String) -> Result<Vec<String>, FfiBuildError> {
        let builder = self.builder.clone();
        Ok(on_runtime(async move { builder.schemes(project_path.as_ref()).await }).await?)
    }

    /// Starts building; the operation reports the result. Cancel it (or drop it) to stop.
    pub fn build_and_run(
        &self,
        request: FfiBuildRequest,
        session: Arc<dyn FfiSessionHost>,
        observer: Arc<dyn FfiBuildObserver>,
    ) -> Arc<FfiBuildOperation> {
        let (sender, receiver) = watch::channel(None);
        let token = CancellationToken::new();
        let builder = self.builder.clone();
        let cancelled = token.clone();
        runtime().spawn(async move {
            let request = BuildRequest {
                project: request.project_path.into(),
                scheme: request.scheme.filter(|s| !s.is_empty()),
                configuration: request.configuration,
            };
            let session = SessionAdapter(session);
            let forward = move |event: BuildEvent| {
                observer.event(match event {
                    BuildEvent::Step(step) => FfiBuildEvent::Step { step: step.into() },
                    BuildEvent::Log(line) => FfiBuildEvent::Log { line },
                })
            };
            let result = tokio::select! {
                result = builder.build_and_run(&request, &session, &forward) => result
                    .map(|r| FfiBuildResult {
                        bundle_id: r.bundle_id,
                        product_path: path_string(&r.product),
                        scheme: r.scheme,
                        duration: r.duration,
                        log_path: path_string(&r.log),
                        process_id: r.process_id,
                    })
                    .map_err(Into::into),
                _ = cancelled.cancelled() => Err(FfiBuildError::Cancelled),
            };
            let _ = sender.send(Some(result));
        });
        Arc::new(FfiBuildOperation {
            receiver: Mutex::new(receiver),
            token,
        })
    }
}

type BuildOutcome = Option<Result<FfiBuildResult, FfiBuildError>>;

/// A build in progress. Cancelling kills xcodebuild and everything it started.
#[derive(uniffi::Object)]
pub struct FfiBuildOperation {
    receiver: Mutex<watch::Receiver<BuildOutcome>>,
    token: CancellationToken,
}

#[uniffi::export]
impl FfiBuildOperation {
    /// Waits for the build to finish. Can be awaited more than once.
    pub async fn result(&self) -> Result<FfiBuildResult, FfiBuildError> {
        let mut receiver = self
            .receiver
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .clone();
        match receiver.wait_for(Option::is_some).await {
            Ok(outcome) => outcome.clone().unwrap_or(Err(FfiBuildError::Cancelled)),
            Err(_) => Err(FfiBuildError::Cancelled),
        }
    }

    pub fn cancel(&self) {
        self.token.cancel();
    }
}

impl Drop for FfiBuildOperation {
    fn drop(&mut self) {
        self.token.cancel();
    }
}
