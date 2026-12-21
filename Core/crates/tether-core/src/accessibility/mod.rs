//! The accessibility audit and the VoiceOver navigator, for the app's Accessibility tab and the
//! `accessibility_audit` tool. Both read the device through [`DeviceSession`], so the tab (through
//! the FFI layer) and the tool run this one implementation.
//!
//! - [`audit`]: the checks on one screen: labels, touch targets, contrast, images and
//!   decoration, repeated labels.
//! - [`large_text`]: what breaks at the largest accessibility text size.
//! - [`voiceover`]: the elements VoiceOver stops on, their order and what it says.
//! - [`contrast`], [`pixels`]: text contrast estimated from the screenshot.
//! - [`roles`]: what kind of element something is, whichever backend reported it.

pub mod audit;
pub mod contrast;
pub mod large_text;
pub mod pixels;
pub mod roles;
pub mod voiceover;

use std::sync::Arc;
use std::time::Duration;

use tokio::time::Instant;

pub use audit::{AuditElement, AuditReport, Check, Issue, Scope, Severity};

use crate::device::{DeviceSession, pause};
use crate::model::{
    DeviceError, DeviceResult, ImageFormat, ImageResolution, ScreenshotRequest, UiElement,
};
use crate::settings::{ContentSize, DeviceSetting};
use pixels::Pixels;

/// What one audit run does.
#[derive(Debug, Clone, PartialEq)]
pub struct AuditOptions {
    /// Estimate text contrast from a screenshot.
    pub contrast: bool,
    /// Switch the device to the largest accessibility text size for a moment, read the screen
    /// again and switch back. Changes a device setting, so it is off unless asked for.
    pub largest_text: bool,
    /// Report only issues in this part of the screen.
    pub scope: Scope,
}

impl Default for AuditOptions {
    fn default() -> Self {
        Self {
            contrast: true,
            largest_text: false,
            scope: Scope::default(),
        }
    }
}

/// The text size the large-text check switches to.
pub const LARGEST_TEXT: ContentSize = ContentSize::AccessibilityExtraExtraExtraLarge;

/// Reads the screen from `session` (upright, as an agent sees it) and audits it.
pub async fn run(
    session: Arc<dyn DeviceSession>,
    options: &AuditOptions,
) -> DeviceResult<AuditReport> {
    run_then(session, options, async || Ok(true), async || Ok(None)).await
}

/// [`run`], asking `may_show` once the large-text check has read the screen at the largest text
/// size and set the size back, before what it found joins the report. `Some(note)` leaves that
/// out and adds the note in its place: the device may have changed hands during the seconds the
/// check takes (see `accessibility_audit`). A text size that could not be set back is reported
/// either way, because the change was the audit's own.
///
/// `may_switch` is asked first, after the reads and immediately before the text size changes,
/// which is input to the device: `false` leaves the text size alone and skips the large-text
/// check, and the caller does not return the report then (see `accessibility_audit`).
pub async fn run_then(
    session: Arc<dyn DeviceSession>,
    options: &AuditOptions,
    may_switch: impl AsyncFnOnce() -> DeviceResult<bool>,
    may_show: impl AsyncFnOnce() -> DeviceResult<Option<String>>,
) -> DeviceResult<AuditReport> {
    let root = session.ui_tree().await?;
    let mut notes = Vec::new();
    let pixels = if options.contrast {
        match screen_pixels(session.as_ref()).await {
            Ok(found) => Some(found),
            Err(DeviceError::Cancelled) => return Err(DeviceError::Cancelled),
            Err(reason) => {
                notes.push(format!(
                    "Contrast was not checked: {}",
                    sentence(&reason.to_string())
                ));
                None
            }
        }
    } else {
        None
    };
    let mut report = audit::audit(
        &root,
        pixels.as_ref().map(|(pixels, scale)| audit::Screen {
            pixels,
            scale: *scale,
        }),
    );
    if pixels.is_some() {
        notes.push(
            "Contrast ratios are estimates read from the screenshot's pixels, not from the colours the app set."
                .to_owned(),
        );
    }
    if options.largest_text {
        let run = match largest_text(&session, &root, may_switch).await {
            Err(DeviceError::Cancelled) => return Err(DeviceError::Cancelled),
            Ok(None) => return Ok(report),
            Ok(Some(run)) => Ok(run),
            Err(error) => Err(error),
        };
        let not_restored = run.as_ref().ok().and_then(|run| run.not_restored.clone());
        notes.extend(not_restored);
        match may_show().await? {
            Some(note) => notes.push(note),
            None => match run {
                Ok(run) => {
                    report.issues.extend(run.issues);
                    notes.extend(run.notes);
                }
                Err(error) => notes.push(format!(
                    "The largest text size was not checked: {}",
                    sentence(&error.to_string())
                )),
            },
        }
        report.finish();
    }
    report.notes.splice(0..0, notes);
    report
        .restrict(&options.scope, &root)
        .map_err(DeviceError::OperationFailed)?;
    Ok(report)
}

/// The screenshot's pixels and how many there are per point of the tree's frames.
async fn screen_pixels(session: &dyn DeviceSession) -> DeviceResult<(Pixels, f64)> {
    let shot = session
        .screenshot(ScreenshotRequest::new(
            ImageFormat::Png,
            ImageResolution::Native,
        ))
        .await?;
    let pixels = Pixels::from_png(&shot.data).map_err(DeviceError::OperationFailed)?;
    let scale = if shot.point_size.width > 0.0 {
        f64::from(pixels.width) / shot.point_size.width
    } else {
        shot.scale
    };
    Ok((pixels, scale))
}

/// "This device does not support x." with its first letter lowered, for "…: this device …".
fn sentence(text: &str) -> String {
    let mut chars = text.chars();
    match chars.next() {
        Some(first) => first.to_lowercase().chain(chars).collect(),
        None => String::new(),
    }
}

struct LargeTextRun {
    issues: Vec<Issue>,
    /// What the reads at the largest size showed besides the issues.
    notes: Vec<String>,
    /// Why the text size is not back to what it was, when setting it back failed.
    not_restored: Option<String>,
}

/// How long the app gets to lay out again after the text size changes.
const SETTLE_TIMEOUT: Duration = Duration::from_secs(5);
const SETTLE_POLL: Duration = Duration::from_millis(300);

/// Switches to the largest text size, reads the screen, and switches back to the size it was,
/// also when reading fails or the call is cancelled. `None` when `may_switch` said no just before
/// the switch.
async fn largest_text(
    session: &Arc<dyn DeviceSession>,
    before: &UiElement,
    may_switch: impl AsyncFnOnce() -> DeviceResult<bool>,
) -> DeviceResult<Option<LargeTextRun>> {
    let settings = session.settings().await?;
    let Some(previous) = settings.content_size else {
        return Err(DeviceError::Unsupported("changing the text size".into()));
    };
    if previous == LARGEST_TEXT {
        return Ok(Some(LargeTextRun {
            issues: Vec::new(),
            notes: vec![
                "The device is already at the largest text size, so the audit above ran at that size; there was no smaller size to compare with."
                    .to_owned(),
            ],
            not_restored: None,
        }));
    }
    if !may_switch().await? {
        return Ok(None);
    }
    let mut restore = Restore {
        session: Some(session.clone()),
        previous,
    };
    session
        .apply_setting(DeviceSetting::ContentSize(LARGEST_TEXT))
        .await?;
    let after = settle(session.as_ref(), before, true).await;
    let restored = restore.now().await;
    let (after, changed) = after?;
    let mut notes = Vec::new();
    let not_restored = match restored {
        Ok(()) => {
            // Let the screen return to how it was, so what is highlighted matches what is shown.
            let _ = settle(session.as_ref(), &after, true).await;
            None
        }
        Err(error) => Some(format!(
            "The text size could not be set back to {}: {}",
            previous.as_str(),
            sentence(&error.to_string())
        )),
    };
    if !changed {
        notes.push(
            "The screen's accessibility tree did not change at the largest text size within five seconds."
                .to_owned(),
        );
    }
    Ok(Some(LargeTextRun {
        issues: large_text::compare(before, &after),
        notes,
        not_restored,
    }))
}

/// Reads the tree until it differs from `reference` (when `want_change`) and two reads agree, or
/// the time runs out. Returns the last read and whether it differs from `reference`.
async fn settle(
    session: &dyn DeviceSession,
    reference: &UiElement,
    want_change: bool,
) -> DeviceResult<(UiElement, bool)> {
    let deadline = Instant::now() + SETTLE_TIMEOUT;
    let mut last: Option<UiElement> = None;
    loop {
        pause(SETTLE_POLL).await?;
        let tree = session.ui_tree().await?;
        let changed = tree != *reference;
        let stable = last.as_ref() == Some(&tree);
        if (changed || !want_change) && stable {
            return Ok((tree, changed));
        }
        if Instant::now() >= deadline {
            return Ok((tree, changed));
        }
        last = Some(tree);
    }
}

/// Puts the text size back. Done explicitly once the large-size read is over; if the audit is
/// dropped first (cancelled, or the caller went away), done in the background on drop.
struct Restore {
    session: Option<Arc<dyn DeviceSession>>,
    previous: ContentSize,
}

impl Restore {
    async fn now(&mut self) -> DeviceResult<()> {
        let Some(session) = self.session.take() else {
            return Ok(());
        };
        session
            .apply_setting(DeviceSetting::ContentSize(self.previous))
            .await
    }
}

impl Drop for Restore {
    fn drop(&mut self) {
        let Some(session) = self.session.take() else {
            return;
        };
        let previous = self.previous;
        if let Ok(runtime) = tokio::runtime::Handle::try_current() {
            runtime.spawn(async move {
                let _ = session
                    .apply_setting(DeviceSetting::ContentSize(previous))
                    .await;
            });
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::Rect;
    use crate::testing::{FakeSession, sample_devices};

    fn session() -> Arc<FakeSession> {
        Arc::new(FakeSession::new(sample_devices("fake").remove(0)))
    }

    fn screen(children: Vec<UiElement>) -> UiElement {
        UiElement::new("Application", Rect::new(0.0, 0.0, 402.0, 874.0)).children(children)
    }

    #[tokio::test]
    async fn runs_on_a_session_and_narrows_to_a_scope() {
        let session = session();
        session.set_ui_tree(screen(vec![
            UiElement::new("Button", Rect::new(16.0, 100.0, 30.0, 30.0)).label("icon_close"),
            UiElement::new("Button", Rect::new(16.0, 600.0, 120.0, 44.0)),
        ]));
        let report = run(session.clone(), &AuditOptions::default())
            .await
            .unwrap();
        let titles: Vec<&str> = report.issues.iter().map(|i| i.title.as_str()).collect();
        assert_eq!(
            titles,
            [
                "Label looks like an identifier",
                "Control without a label",
                "Touch target is 30×30 pt, smaller than 44×44 pt"
            ]
        );
        let options = AuditOptions {
            scope: Scope {
                area: Some(Rect::new(0.0, 500.0, 402.0, 200.0)),
                element: None,
            },
            ..AuditOptions::default()
        };
        let report = run(session, &options).await.unwrap();
        assert_eq!(report.issues.len(), 1);
        assert_eq!(report.issues[0].title, "Control without a label");
    }

    #[tokio::test]
    async fn the_large_text_check_reads_the_larger_screen_and_restores_the_size() {
        let session = session();
        let size_before = session.settings().await.unwrap().content_size;
        assert!(size_before.is_some());
        let normal = screen(vec![
            UiElement::new("StaticText", Rect::new(16.0, 100.0, 300.0, 34.0)).label("Title"),
        ]);
        let large = screen(vec![
            UiElement::new("StaticText", Rect::new(16.0, 100.0, 500.0, 120.0)).label("Title"),
        ]);
        session.set_ui_tree(normal.clone());
        // The audit's read, then the screen at the large size (twice, so it counts as settled);
        // after that, the normal screen again.
        session.show_ui_trees_first(vec![normal, large.clone(), large]);
        let options = AuditOptions {
            largest_text: true,
            contrast: false,
            ..AuditOptions::default()
        };
        let report = run(session.clone(), &options).await.unwrap();
        assert_eq!(session.settings().await.unwrap().content_size, size_before);
        let titles: Vec<&str> = report.issues.iter().map(|i| i.title.as_str()).collect();
        assert_eq!(
            titles,
            ["Text runs past the side of the screen at the largest text size"]
        );
        assert_eq!(report.issues[0].id, "large-text-1");
        assert!(report.notes.is_empty(), "{:?}", report.notes);
    }

    #[tokio::test]
    async fn the_large_text_check_is_skipped_with_a_reason_when_the_size_cannot_be_read() {
        let session = session();
        session.set_unsupported_settings(
            [(
                crate::settings::SettingKey::ContentSize,
                "no text size".to_owned(),
            )]
            .into(),
        );
        let options = AuditOptions {
            largest_text: true,
            contrast: false,
            ..AuditOptions::default()
        };
        let report = run(session.clone(), &options).await.unwrap();
        assert!(
            report.notes[0].starts_with("The largest text size was not checked"),
            "{:?}",
            report.notes
        );
    }
}
