//! System prompts and app alerts on a device's screen, for the `get_alert` and `handle_alert`
//! tools.
//!
//! The host (Swift's `TetherPrompts`) recognises a prompt in the device's accessibility tree and
//! answers it by tapping one of its buttons; this module holds what the tools need from it, in
//! plain data. The tools in `tools::alert` decide what an agent may answer, and word what they
//! find and what went wrong.

use std::fmt;

use async_trait::async_trait;

/// One button of a prompt.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PromptButton {
    pub label: String,
    /// The role's raw value as the host names it, such as `allowOnce` or `dontAllow`.
    pub role: String,
    pub enabled: bool,
}

/// A prompt or alert recognised on the screen.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Prompt {
    /// The kind's raw value as the host names it, such as `permission` or `appAlert`.
    pub kind: String,
    /// The permission's raw value, such as `location`, when the kind is `permission`.
    pub permission: Option<String>,
    /// The app the prompt names, when the screen says.
    pub app: Option<String>,
    pub title: Option<String>,
    pub message: Option<String>,
    pub buttons: Vec<PromptButton>,
    /// True when only the person holding the device may answer it (a Face ID or Touch ID scan, a
    /// passcode, an Apple Account sign-in, a purchase).
    pub needs_person: bool,
}

/// What an answer did.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PromptAnswer {
    /// The prompt that was answered.
    pub prompt: Prompt,
    /// The button that was tapped.
    pub button: PromptButton,
    /// The prompt that showed next, when answering led to another.
    pub next: Option<Prompt>,
}

/// Why a prompt could not be read or answered.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PromptError {
    /// Nothing is on screen.
    NoPrompt,
    /// The prompt is for the person holding the device.
    NeedsPerson(Prompt),
    /// No button fits the choice.
    NoMatchingButton {
        choice: String,
        prompt: Prompt,
    },
    /// More than one button could be meant.
    Ambiguous {
        choice: String,
        prompt: Prompt,
    },
    /// The prompt was still on screen after the tap.
    StillShowing(Prompt),
    /// The device cannot be read this way.
    Unsupported(String),
    /// Anything else, as the host words it for the agent.
    Failed(String),
    Cancelled,
}

impl fmt::Display for PromptError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NoPrompt => f.write_str("No prompt or alert is on screen."),
            Self::NeedsPerson(_) => f.write_str("The prompt needs the person holding the device."),
            Self::NoMatchingButton { choice, .. } => write!(f, "No button fits \"{choice}\"."),
            Self::Ambiguous { choice, .. } => {
                write!(f, "More than one button could be \"{choice}\".")
            }
            Self::StillShowing(_) => f.write_str("The prompt is still on screen after the tap."),
            Self::Unsupported(message) | Self::Failed(message) => f.write_str(message),
            Self::Cancelled => f.write_str("Cancelled."),
        }
    }
}

impl std::error::Error for PromptError {}

pub type PromptResult<T> = Result<T, PromptError>;

/// Reads and answers the prompt on a device's screen.
#[async_trait]
pub trait PromptHost: Send + Sync {
    /// The prompt on screen now, from a fresh read; `None` when there is none.
    async fn current(&self, device_id: &str) -> PromptResult<Option<Prompt>>;

    /// Answers the prompt on screen. `choice` is `accept`, `dismiss`, a button role's name or a
    /// button's label. The host taps the button and confirms from fresh reads that the prompt
    /// went away, and refuses a prompt that needs the person.
    async fn answer(&self, device_id: &str, choice: &str) -> PromptResult<PromptAnswer>;
}

#[cfg(any(test, feature = "testing"))]
// A test double: its helpers return the same errors the trait does, and the size does not matter.
#[allow(clippy::result_large_err)]
pub mod fake {
    //! A scripted [`PromptHost`].

    use std::collections::HashMap;
    use std::sync::Mutex;

    use super::*;

    #[derive(Default)]
    struct State {
        /// The prompt on screen, per device.
        screens: HashMap<String, Prompt>,
        /// Answered on the first tap: what shows next, per device.
        next: HashMap<String, Prompt>,
        failure: Option<PromptError>,
        /// Whether `answer` refuses nothing, even a prompt that needs the person: a host with a
        /// bug, to show that the tools check for themselves.
        careless: bool,
        answers: Vec<(String, String)>,
        reads: usize,
    }

    #[derive(Default)]
    pub struct FakePromptHost {
        state: Mutex<State>,
    }

    impl FakePromptHost {
        fn state(&self) -> std::sync::MutexGuard<'_, State> {
            self.state.lock().unwrap_or_else(|p| p.into_inner())
        }

        /// Puts `prompt` on the device's screen.
        pub fn show(&self, device_id: &str, prompt: Prompt) {
            self.state().screens.insert(device_id.into(), prompt);
        }

        /// What shows after the device's prompt is answered, instead of nothing.
        pub fn then_show(&self, device_id: &str, prompt: Prompt) {
            self.state().next.insert(device_id.into(), prompt);
        }

        /// Every call fails with `error` until cleared with `None`.
        pub fn fail(&self, error: Option<PromptError>) {
            self.state().failure = error;
        }

        /// Makes `answer` tap whatever is on screen, as a host that forgot to refuse would.
        pub fn be_careless(&self) {
            self.state().careless = true;
        }

        /// The (device, choice) of every answer that reached the host.
        pub fn answers(&self) -> Vec<(String, String)> {
            self.state().answers.clone()
        }

        /// How many times the screen was read.
        pub fn reads(&self) -> usize {
            self.state().reads
        }

        fn check(&self) -> PromptResult<()> {
            match self.state().failure.clone() {
                Some(error) => Err(error),
                None => Ok(()),
            }
        }
    }

    /// The button a choice names, as the real host picks: by role, then label, with `accept`
    /// the first button that is not a refusal and `dismiss` the first refusal.
    fn pick(prompt: &Prompt, choice: &str) -> PromptResult<PromptButton> {
        let enabled: Vec<&PromptButton> = prompt.buttons.iter().filter(|b| b.enabled).collect();
        let by = |wanted: &dyn Fn(&PromptButton) -> bool| {
            enabled.iter().find(|b| wanted(b)).map(|b| (*b).clone())
        };
        let refusal = |b: &PromptButton| b.role == "dontAllow" || b.role == "cancel";
        let found = match choice.to_lowercase().as_str() {
            "accept" => by(&|b| !refusal(b)),
            "dismiss" => by(&refusal),
            _ => {
                by(&|b| b.role == choice).or_else(|| by(&|b| b.label.eq_ignore_ascii_case(choice)))
            }
        };
        found.ok_or_else(|| PromptError::NoMatchingButton {
            choice: choice.into(),
            prompt: prompt.clone(),
        })
    }

    #[async_trait]
    impl PromptHost for FakePromptHost {
        async fn current(&self, device_id: &str) -> PromptResult<Option<Prompt>> {
            self.check()?;
            let mut state = self.state();
            state.reads += 1;
            Ok(state.screens.get(device_id).cloned())
        }

        async fn answer(&self, device_id: &str, choice: &str) -> PromptResult<PromptAnswer> {
            self.check()?;
            let mut state = self.state();
            state.reads += 1;
            state.answers.push((device_id.into(), choice.into()));
            let prompt = state
                .screens
                .get(device_id)
                .cloned()
                .ok_or(PromptError::NoPrompt)?;
            if prompt.needs_person && !state.careless {
                return Err(PromptError::NeedsPerson(prompt));
            }
            let button = pick(&prompt, choice)?;
            let next = state.next.remove(device_id);
            match &next {
                Some(next) => state.screens.insert(device_id.into(), next.clone()),
                None => state.screens.remove(device_id),
            };
            Ok(PromptAnswer {
                prompt,
                button,
                next,
            })
        }
    }
}
