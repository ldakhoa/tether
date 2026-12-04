//! The Accessibility tab's audit and VoiceOver navigator (`LiveAccessibilityService`). They run
//! [`tether_core::accessibility`] on the app's own session, the same code the
//! `accessibility_audit` tool runs, so the tab and an agent see the same findings.
//!
//! Frames and points are upright display points, as the canvas and the tools use them.

use std::sync::Arc;

use tether_core::accessibility::{self, AuditOptions, AuditReport, Issue, Severity, voiceover};
use tether_core::device::DeviceSession;
use tether_core::model::{DeviceError, Point, Rect};
use tether_core::upright::UprightSession;

use crate::hosts::{FfiSessionHost, SessionAdapter};
use crate::on_runtime;
use crate::types::{FfiPoint, FfiRect};

#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum FfiAuditSeverity {
    Error,
    Warning,
    Notice,
}

#[derive(Debug, Clone, PartialEq, uniffi::Record)]
pub struct FfiAuditElement {
    pub role: String,
    pub label: Option<String>,
    pub identifier: Option<String>,
    pub frame: FfiRect,
}

#[derive(Debug, Clone, PartialEq, uniffi::Record)]
pub struct FfiAuditIssue {
    /// Unique within the report, e.g. `touch-target-2`.
    pub id: String,
    /// `label`, `touch-target`, `contrast`, `image`, `duplicate-label` or `large-text`.
    pub check: String,
    pub severity: FfiAuditSeverity,
    pub elements: Vec<FfiAuditElement>,
    pub title: String,
    pub why: String,
    pub fix: String,
    pub detail: Option<String>,
    /// The finding rests on an estimate (contrast read from pixels).
    pub estimated: bool,
}

#[derive(Debug, Clone, PartialEq, uniffi::Record)]
pub struct FfiAuditReport {
    /// Errors, then warnings, then notices; top to bottom within each.
    pub issues: Vec<FfiAuditIssue>,
    pub elements_checked: u32,
    pub contrast_checked: u32,
    pub notes: Vec<String>,
    /// The report as the tool returns it, for copying.
    pub text: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Record)]
pub struct FfiAuditOptions {
    pub contrast: bool,
    /// Switch to the largest accessibility text size for a few seconds and back.
    pub largest_text: bool,
}

/// One element VoiceOver stops on.
#[derive(Debug, Clone, PartialEq, uniffi::Record)]
pub struct FfiVoiceOverStop {
    pub role: String,
    pub identifier: Option<String>,
    pub frame: FfiRect,
    pub label: Option<String>,
    pub value: Option<String>,
    /// As spoken: "Button", "Heading", "Selected", "Dimmed", ….
    pub traits: Vec<String>,
    pub hint: Option<String>,
    /// Everything VoiceOver says for it, in order.
    pub announcement: String,
    pub is_heading: bool,
    /// Where a double tap lands.
    pub activation_point: FfiPoint,
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error, uniffi::Error)]
pub enum FfiAccessibilityError {
    /// The device cannot read its screen's elements (or change the text size); the message
    /// says why.
    #[error("{message}")]
    Unsupported { message: String },
    #[error("{message}")]
    Failed { message: String },
    #[error("Cancelled.")]
    Cancelled,
}

impl From<DeviceError> for FfiAccessibilityError {
    fn from(error: DeviceError) -> Self {
        match error {
            DeviceError::Cancelled => Self::Cancelled,
            DeviceError::Unsupported(_) | DeviceError::BackendUnavailable(_) => Self::Unsupported {
                message: error.to_string(),
            },
            other => Self::Failed {
                message: other.to_string(),
            },
        }
    }
}

async fn upright(session: Arc<dyn FfiSessionHost>) -> Arc<dyn DeviceSession> {
    UprightSession::wrap(Arc::new(SessionAdapter(session))).await
}

/// Audits the screen `session` shows now.
#[uniffi::export]
pub async fn accessibility_audit(
    session: Arc<dyn FfiSessionHost>,
    options: FfiAuditOptions,
) -> Result<FfiAuditReport, FfiAccessibilityError> {
    let options = AuditOptions {
        contrast: options.contrast,
        largest_text: options.largest_text,
        ..AuditOptions::default()
    };
    on_runtime(async move {
        let session = upright(session).await;
        accessibility::run(session, &options).await
    })
    .await
    .map(Into::into)
    .map_err(Into::into)
}

/// The elements VoiceOver would stop on, in its reading order.
#[uniffi::export]
pub async fn voiceover_stops(
    session: Arc<dyn FfiSessionHost>,
) -> Result<Vec<FfiVoiceOverStop>, FfiAccessibilityError> {
    on_runtime(async move {
        let tree = upright(session).await.ui_tree().await?;
        Ok::<_, DeviceError>(
            voiceover::stops(&tree)
                .into_iter()
                .map(|stop| {
                    let element = stop.element;
                    FfiVoiceOverStop {
                        role: element.role.clone(),
                        identifier: element.identifier.clone().filter(|i| !i.is_empty()),
                        frame: rect(element.frame),
                        label: stop.announcement.label.clone(),
                        value: stop.announcement.value.clone(),
                        traits: stop.announcement.traits.clone(),
                        hint: stop.announcement.hint.clone(),
                        announcement: stop.announcement.text.clone(),
                        is_heading: stop.is_heading,
                        activation_point: stop.activation_point().into(),
                    }
                })
                .collect(),
        )
    })
    .await
    .map_err(Into::into)
}

/// Taps `point` (upright display points), as VoiceOver's double tap activates an element.
#[uniffi::export]
pub async fn voiceover_activate(
    session: Arc<dyn FfiSessionHost>,
    point: FfiPoint,
) -> Result<(), FfiAccessibilityError> {
    on_runtime(async move {
        upright(session)
            .await
            .tap(Point::new(point.x, point.y))
            .await
    })
    .await
    .map_err(Into::into)
}

fn rect(frame: Rect) -> FfiRect {
    FfiRect {
        x: frame.x,
        y: frame.y,
        width: frame.width,
        height: frame.height,
    }
}

impl From<AuditReport> for FfiAuditReport {
    fn from(report: AuditReport) -> Self {
        let text = report.text();
        Self {
            elements_checked: u32::try_from(report.elements_checked).unwrap_or(u32::MAX),
            contrast_checked: u32::try_from(report.contrast_checked).unwrap_or(u32::MAX),
            issues: report.issues.into_iter().map(Into::into).collect(),
            notes: report.notes,
            text,
        }
    }
}

impl From<Issue> for FfiAuditIssue {
    fn from(issue: Issue) -> Self {
        Self {
            id: issue.id,
            check: issue.check.as_str().to_owned(),
            severity: match issue.severity {
                Severity::Error => FfiAuditSeverity::Error,
                Severity::Warning => FfiAuditSeverity::Warning,
                Severity::Notice => FfiAuditSeverity::Notice,
            },
            elements: issue
                .elements
                .into_iter()
                .map(|e| FfiAuditElement {
                    role: e.role,
                    label: e.label,
                    identifier: e.identifier,
                    frame: rect(e.frame),
                })
                .collect(),
            title: issue.title,
            why: issue.why,
            fix: issue.fix,
            detail: issue.detail,
            estimated: issue.estimated,
        }
    }
}
