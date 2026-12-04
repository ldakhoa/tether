//! System prompts and app alerts: the foreign trait Swift's `PromptsAdapter` implements, its
//! records, and the adapter that makes it a `tether-core` `PromptHost`.
//!
//! Recognition and the tap live in Swift (`TetherPrompts`); Rust gets plain records and decides
//! what the `get_alert` and `handle_alert` tools do with them.

use std::sync::Arc;

use async_trait::async_trait;
use tether_core::prompts::*;

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiPromptButton {
    pub label: String,
    /// `PromptButtonRole`'s raw value, such as `allowOnce`.
    pub role: String,
    pub enabled: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiPrompt {
    /// `PromptKind`'s raw value, such as `permission`.
    pub kind: String,
    /// `PromptPermission`'s raw value, such as `location`.
    pub permission: Option<String>,
    pub app: Option<String>,
    pub title: Option<String>,
    pub message: Option<String>,
    pub buttons: Vec<FfiPromptButton>,
    pub needs_person: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiPromptAnswer {
    pub prompt: FfiPrompt,
    pub button: FfiPromptButton,
    pub next: Option<FfiPrompt>,
}

/// Mirrors `TetherPrompts.PromptError`, with the host's own failures added.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error, uniffi::Error)]
pub enum FfiPromptError {
    #[error("No prompt or alert is on screen.")]
    NoPrompt,
    #[error("The prompt needs the person holding the device.")]
    NeedsPerson { prompt: FfiPrompt },
    #[error("No button fits \"{choice}\".")]
    NoMatchingButton { choice: String, prompt: FfiPrompt },
    #[error("More than one button could be \"{choice}\".")]
    Ambiguous { choice: String, prompt: FfiPrompt },
    #[error("The prompt is still on screen after the tap.")]
    StillShowing { prompt: FfiPrompt },
    #[error("{message}")]
    Unsupported { message: String },
    #[error("{message}")]
    Failed { message: String },
    #[error("Cancelled.")]
    Cancelled,
}

impl From<uniffi::UnexpectedUniFFICallbackError> for FfiPromptError {
    fn from(error: uniffi::UnexpectedUniFFICallbackError) -> Self {
        Self::Failed {
            message: format!("The prompt host failed unexpectedly: {}", error.reason),
        }
    }
}

/// Reads and answers prompts, implemented in Swift over `TetherPrompts.PromptResponder`.
#[uniffi::export(with_foreign)]
#[async_trait]
pub trait FfiPromptHost: Send + Sync {
    async fn current(&self, device_id: String) -> Result<Option<FfiPrompt>, FfiPromptError>;
    /// `choice`: `accept`, `dismiss`, a button role's name or a button's label.
    async fn answer(
        &self,
        device_id: String,
        choice: String,
    ) -> Result<FfiPromptAnswer, FfiPromptError>;
}

// MARK: Conversions

impl From<FfiPromptButton> for PromptButton {
    fn from(b: FfiPromptButton) -> Self {
        Self {
            label: b.label,
            role: b.role,
            enabled: b.enabled,
        }
    }
}

impl From<FfiPrompt> for Prompt {
    fn from(p: FfiPrompt) -> Self {
        Self {
            kind: p.kind,
            permission: p.permission,
            app: p.app,
            title: p.title,
            message: p.message,
            buttons: p.buttons.into_iter().map(Into::into).collect(),
            needs_person: p.needs_person,
        }
    }
}

impl From<FfiPromptAnswer> for PromptAnswer {
    fn from(a: FfiPromptAnswer) -> Self {
        Self {
            prompt: a.prompt.into(),
            button: a.button.into(),
            next: a.next.map(Into::into),
        }
    }
}

impl From<FfiPromptError> for PromptError {
    fn from(e: FfiPromptError) -> Self {
        match e {
            FfiPromptError::NoPrompt => Self::NoPrompt,
            FfiPromptError::NeedsPerson { prompt } => Self::NeedsPerson(prompt.into()),
            FfiPromptError::NoMatchingButton { choice, prompt } => Self::NoMatchingButton {
                choice,
                prompt: prompt.into(),
            },
            FfiPromptError::Ambiguous { choice, prompt } => Self::Ambiguous {
                choice,
                prompt: prompt.into(),
            },
            FfiPromptError::StillShowing { prompt } => Self::StillShowing(prompt.into()),
            FfiPromptError::Unsupported { message } => Self::Unsupported(message),
            FfiPromptError::Failed { message } => Self::Failed(message),
            FfiPromptError::Cancelled => Self::Cancelled,
        }
    }
}

/// The Swift host as a `tether-core` `PromptHost`.
pub struct PromptHostAdapter(pub Arc<dyn FfiPromptHost>);

#[async_trait]
impl PromptHost for PromptHostAdapter {
    async fn current(&self, device_id: &str) -> PromptResult<Option<Prompt>> {
        Ok(self.0.current(device_id.into()).await?.map(Into::into))
    }

    async fn answer(&self, device_id: &str, choice: &str) -> PromptResult<PromptAnswer> {
        Ok(self.0.answer(device_id.into(), choice.into()).await?.into())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn prompt() -> FfiPrompt {
        FfiPrompt {
            kind: "permission".into(),
            permission: Some("camera".into()),
            app: Some("Fixture".into()),
            title: Some("Allow camera?".into()),
            message: None,
            buttons: vec![FfiPromptButton {
                label: "Allow".into(),
                role: "allow".into(),
                enabled: true,
            }],
            needs_person: false,
        }
    }

    #[test]
    fn a_prompt_keeps_every_field() {
        let core: Prompt = prompt().into();
        assert_eq!(core.kind, "permission");
        assert_eq!(core.permission.as_deref(), Some("camera"));
        assert_eq!(core.buttons[0].role, "allow");
        assert!(!core.needs_person);
        let answer: PromptAnswer = FfiPromptAnswer {
            prompt: prompt(),
            button: prompt().buttons[0].clone(),
            next: Some(prompt()),
        }
        .into();
        assert_eq!(answer.button.label, "Allow");
        assert!(answer.next.is_some());
    }

    #[test]
    fn errors_keep_their_cases() {
        let cases: Vec<(FfiPromptError, PromptError)> = vec![
            (FfiPromptError::NoPrompt, PromptError::NoPrompt),
            (
                FfiPromptError::NeedsPerson { prompt: prompt() },
                PromptError::NeedsPerson(prompt().into()),
            ),
            (
                FfiPromptError::NoMatchingButton {
                    choice: "x".into(),
                    prompt: prompt(),
                },
                PromptError::NoMatchingButton {
                    choice: "x".into(),
                    prompt: prompt().into(),
                },
            ),
            (
                FfiPromptError::Ambiguous {
                    choice: "x".into(),
                    prompt: prompt(),
                },
                PromptError::Ambiguous {
                    choice: "x".into(),
                    prompt: prompt().into(),
                },
            ),
            (
                FfiPromptError::StillShowing { prompt: prompt() },
                PromptError::StillShowing(prompt().into()),
            ),
            (
                FfiPromptError::Unsupported {
                    message: "no".into(),
                },
                PromptError::Unsupported("no".into()),
            ),
            (
                FfiPromptError::Failed {
                    message: "bad".into(),
                },
                PromptError::Failed("bad".into()),
            ),
            (FfiPromptError::Cancelled, PromptError::Cancelled),
        ];
        for (ffi, core) in cases {
            assert_eq!(PromptError::from(ffi), core);
        }
    }
}
