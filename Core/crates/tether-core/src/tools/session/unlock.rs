//! The flow of `unlock_device`: which passcode unlocks the device, who is asked, and what the
//! caller hears. The host types on the lock screen ([`UnlockProvider`]); this module never sees a
//! saved passcode, and sends a typed one once. A device that is not locked but asks for its
//! passcode, as iOS does before a test runner may start, is answered the same way.

use std::sync::Arc;

use tokio::sync::OwnedMutexGuard;

use super::{
    Approval, CallContext, NOBODY_HERE_PREFIX, Tool, ToolFailure, ToolOutput, ToolSession, locked,
    unless_cancelled,
};
use crate::device::current_cancellation;
use crate::host::{
    HandoffOutcome, HandoffReason, Passcode, RememberPasscode, SavedPasscode, UnlockOutcome,
    UnlockProvider, UnlockStatus,
};
use crate::model::DeviceDescriptor;
use crate::terminal::PasscodeReply;
use crate::tools::unlock::UnlockCall;

/// What a person who takes over is asked to do.
const HAND_OVER_MESSAGE: &str = "Please unlock this device.";
const HAND_OVER_PROMPT_MESSAGE: &str = "Please enter the passcode this device asks for.";

impl ToolSession {
    pub(super) async fn unlock(
        &self,
        call: UnlockCall,
        device: Option<&DeviceDescriptor>,
        note: &(dyn Fn(String) + Send + Sync),
        context: &CallContext<'_>,
    ) -> Result<ToolOutput, ToolFailure> {
        let device = device
            .ok_or_else(|| ToolFailure::Invalid("unlock_device: \"device\" is required.".into()))?;
        let Some(host) = self.host.unlock.clone() else {
            return match call {
                UnlockCall::Unlock => {
                    self.request_user(HAND_OVER_MESSAGE, HandoffReason::DeviceLocked, Some(device))
                        .await
                }
                _ => Err(ToolFailure::Failed(format!(
                    "This Tether cannot type a passcode on {}. Unlock it by hand.",
                    device.name
                ))),
            };
        };
        match call {
            UnlockCall::Status => {
                let status = unless_cancelled(host.unlock_status(&device.id)).await?;
                Ok(ToolOutput::text(describe(&device.name, status)))
            }
            UnlockCall::Forget => self.forget_passcode(&host, device, note, context).await,
            UnlockCall::Enter(remember) => {
                if !self.has_terminal() {
                    return Err(no_terminal());
                }
                self.enter_passcode(&host, device, remember, context).await
            }
            UnlockCall::Unlock => {
                let status = unless_cancelled(host.unlock_status(&device.id)).await?;
                if wants_nothing(status) {
                    return Ok(not_locked(device));
                }
                match status.saved {
                    SavedPasscode::WithoutTouchId | SavedPasscode::TouchId if status.can_unlock => {
                        self.use_saved(&host, device, status, note, context).await
                    }
                    _ => self.hand_over_unlock(&host, device, status, context).await,
                }
            }
        }
    }

    /// Unlocks with the copy this Mac saved. One saved without Touch ID needs the person's yes
    /// first, unless they allow agents to use it in Settings; Touch ID is its own yes.
    async fn use_saved(
        &self,
        host: &Arc<dyn UnlockProvider>,
        device: &DeviceDescriptor,
        status: UnlockStatus,
        note: &(dyn Fn(String) + Send + Sync),
        context: &CallContext<'_>,
    ) -> Result<ToolOutput, ToolFailure> {
        // The copy may be replaced before the host loads it, so the host is told what was agreed.
        let allow_without_touch_id = status.saved == SavedPasscode::WithoutTouchId;
        if allow_without_touch_id {
            if status.allowed_for_agents {
                note("allowed by Settings: agents may use a saved passcode".into());
            } else {
                let approval = if status.asks_for_passcode {
                    Approval {
                        title: format!("Enter the saved passcode of {}?", device.name),
                        detail: format!(
                            "{} asks for its passcode. {} wants to enter the one saved on this Mac. It does not see the passcode.",
                            device.name,
                            self.client().name
                        ),
                        what: format!("enter the saved passcode of {}", device.name),
                    }
                } else {
                    Approval {
                        title: format!("Unlock {} with its saved passcode?", device.name),
                        detail: format!(
                            "{} wants to unlock {} with the passcode saved on this Mac. It does not see the passcode.",
                            self.client().name,
                            device.name
                        ),
                        what: format!("unlock {} with its saved passcode", device.name),
                    }
                };
                self.ask_about_passcode(approval, device, note).await?;
            }
        }
        let Some((_turn, now)) = self.turn_to_unlock(host, device, context).await? else {
            return Ok(not_locked(device));
        };
        // Nobody was asked, because Settings allowed it: the person has changed that meanwhile.
        if allow_without_touch_id && status.allowed_for_agents && !now.allowed_for_agents {
            return Err(ToolFailure::Failed(format!(
                "Settings no longer let agents use the saved passcode, so {}. Call unlock_device again to ask the person.",
                still_waits(device, now)
            )));
        }
        let outcome = unless_cancelled(host.use_saved_passcode(
            &device.id,
            self.client(),
            allow_without_touch_id,
        ))
        .await?;
        match outcome {
            UnlockOutcome::Done | UnlockOutcome::DoneNotSaved => Ok(unlocked(device, now, "")),
            UnlockOutcome::StillLocked => Err(ToolFailure::Failed(format!(
                "The saved passcode did not unlock {}. It was sent once and is not tried again, because wrong passcodes disable a device. Ask the person to unlock it, or to save the right one with `tether unlock --remember`.",
                device.name
            ))),
            UnlockOutcome::Cancelled => Err(ToolFailure::Denied(format!(
                "The person dismissed Touch ID, so {}. Ask them how they want to continue before trying again.",
                still_waits(device, now)
            ))),
            UnlockOutcome::Failed(message) => Err(ToolFailure::Failed(message)),
        }
    }

    /// Asks the person to unlock the device, as `request_user` does. With nobody at the host, a
    /// caller at a terminal types the passcode there when the host can send it.
    async fn hand_over_unlock(
        &self,
        host: &Arc<dyn UnlockProvider>,
        device: &DeviceDescriptor,
        status: UnlockStatus,
        context: &CallContext<'_>,
    ) -> Result<ToolOutput, ToolFailure> {
        let (message, reason) = if status.asks_for_passcode {
            (HAND_OVER_PROMPT_MESSAGE, HandoffReason::Authentication)
        } else {
            (HAND_OVER_MESSAGE, HandoffReason::DeviceLocked)
        };
        let outcome = self
            .hand_over_at_host(message, reason, Some(device))
            .await?;
        if outcome == HandoffOutcome::NobodyThere && status.can_unlock && self.has_terminal() {
            return self
                .enter_passcode(host, device, RememberPasscode::No, context)
                .await;
        }
        self.hand_over_at_terminal(outcome, message, Some(device))
            .await
    }

    /// Asks for the passcode in the caller's terminal and sends it once.
    async fn enter_passcode(
        &self,
        host: &Arc<dyn UnlockProvider>,
        device: &DeviceDescriptor,
        remember: RememberPasscode,
        context: &CallContext<'_>,
    ) -> Result<ToolOutput, ToolFailure> {
        let status = unless_cancelled(host.unlock_status(&device.id)).await?;
        if wants_nothing(status) {
            return Ok(not_locked(device));
        }
        if !status.can_unlock {
            return Err(ToolFailure::Failed(format!(
                "Tether cannot type a passcode on {} now. Enter it by hand.",
                device.name
            )));
        }
        if remember == RememberPasscode::TouchId && !status.touch_id_available {
            return Err(ToolFailure::Failed(
                "Touch ID is not available on this Mac, so the passcode cannot be saved behind it. Nothing was asked.".into(),
            ));
        }
        let passcode = self.ask_for_passcode(device, status).await?;
        let Some((_turn, now)) = self.turn_to_unlock(host, device, context).await? else {
            return Ok(not_locked(device));
        };
        // Not withdrawn when the call is cancelled: that would leave half a passcode in the field.
        let outcome = host
            .enter_passcode(&device.id, passcode.clone(), remember)
            .await;
        match outcome {
            UnlockOutcome::Done if remember != RememberPasscode::No => {
                Ok(unlocked(device, now, " Its passcode is saved on this Mac."))
            }
            UnlockOutcome::Done => Ok(unlocked(device, now, "")),
            UnlockOutcome::DoneNotSaved => {
                Ok(unlocked(device, now, " Its passcode was not saved."))
            }
            UnlockOutcome::StillLocked => Err(ToolFailure::Failed(format!(
                "{} is still locked. The passcode was sent once and was not saved.",
                device.name
            ))),
            UnlockOutcome::Cancelled => Err(ToolFailure::Denied(format!(
                "The unlock of {} was dismissed.",
                device.name
            ))),
            UnlockOutcome::Failed(message) => Err(ToolFailure::Failed(without_passcode(
                message, &passcode, device,
            ))),
        }
    }

    async fn forget_passcode(
        &self,
        host: &Arc<dyn UnlockProvider>,
        device: &DeviceDescriptor,
        note: &(dyn Fn(String) + Send + Sync),
        context: &CallContext<'_>,
    ) -> Result<ToolOutput, ToolFailure> {
        let status = unless_cancelled(host.unlock_status(&device.id)).await?;
        if status.saved == SavedPasscode::None {
            return Ok(ToolOutput::text(format!(
                "No passcode is saved for {}.",
                device.name
            )));
        }
        let approval = Approval {
            title: format!("Forget the saved passcode of {}?", device.name),
            detail: format!(
                "{} wants to remove the passcode of {} from this Mac. The device itself does not change.",
                self.client().name,
                device.name
            ),
            what: format!("forget the saved passcode of {}", device.name),
        };
        self.ask_about_passcode(approval, device, note).await?;
        if let Err(sentence) = context.check(Some(device)).await? {
            return Err(ToolFailure::Failed(sentence));
        }
        match unless_cancelled(host.forget_passcode(&device.id)).await? {
            UnlockOutcome::Failed(message) => Err(ToolFailure::Failed(message)),
            UnlockOutcome::Done | UnlockOutcome::DoneNotSaved => Ok(ToolOutput::text(format!(
                "The passcode of {} is no longer saved on this Mac.",
                device.name
            ))
            .with_summary("Forgot the saved passcode")),
            UnlockOutcome::StillLocked | UnlockOutcome::Cancelled => Err(ToolFailure::Failed(
                format!("The saved passcode of {} was not removed.", device.name),
            )),
        }
    }

    /// Asked every time; only `--allow unlock_device` answers ahead of time.
    async fn ask_about_passcode(
        &self,
        approval: Approval,
        device: &DeviceDescriptor,
        note: &(dyn Fn(String) + Send + Sync),
    ) -> Result<(), ToolFailure> {
        let tool = Tool::UnlockDevice;
        let asking = tool.asking(false);
        self.ask(tool, false, asking, false, approval, Some(device), note)
            .await
    }

    async fn ask_for_passcode(
        &self,
        device: &DeviceDescriptor,
        status: UnlockStatus,
    ) -> Result<Passcode, ToolFailure> {
        let terminal = locked(&self.terminal).clone().ok_or_else(no_terminal)?;
        let client = self.client().name;
        let timeout = self.approval_timeout();
        let question = terminal.ask_passcode(client, device.name.clone());
        match unless_cancelled(tokio::time::timeout(timeout, question)).await? {
            Err(_) => Err(ToolFailure::Failed(format!(
                "Nobody typed the passcode within {}, so {}.",
                super::describe_duration(timeout),
                still_waits(device, status)
            ))),
            Ok(Some(PasscodeReply::Typed(passcode))) => Ok(passcode),
            Ok(Some(PasscodeReply::Declined)) => Err(ToolFailure::Denied(format!(
                "No passcode was entered, so {}. To type it, run `tether unlock --enter` for the device in a terminal on this Mac.",
                still_waits(device, status)
            ))),
            Ok(None) => Err(no_terminal()),
        }
    }

    /// Waits for the device's turn, so no other call's touches land between the digits, and looks
    /// again at what may have changed while a person was asked: who holds the device, and whether
    /// it is still locked. `None` when it is not, because digits typed then would go into whatever
    /// app is open. The status is the one read then.
    ///
    /// A device that asks for its passcode while it is not locked is not waited for: the call that
    /// has its turn may be the one that waits for this passcode, to start the test runner. The host
    /// types only into the prompt, and keeps the digits together itself.
    async fn turn_to_unlock(
        &self,
        host: &Arc<dyn UnlockProvider>,
        device: &DeviceDescriptor,
        context: &CallContext<'_>,
    ) -> Result<Option<(Option<OwnedMutexGuard<()>>, UnlockStatus)>, ToolFailure> {
        let mut turn = None;
        loop {
            if let Err(sentence) = context.check(Some(device)).await? {
                return Err(ToolFailure::Failed(sentence));
            }
            let status = unless_cancelled(host.unlock_status(&device.id)).await?;
            if current_cancellation().is_some_and(|token| token.is_cancelled()) {
                return Err(ToolFailure::Cancelled);
            }
            if wants_nothing(status) {
                return Ok(None);
            }
            if turn.is_some() || status.asks_for_passcode {
                return Ok(Some((turn, status)));
            }
            turn = Some(unless_cancelled(self.host.locks.lock(&device.id)).await?);
        }
    }
}

/// Neither locked nor asking for its passcode.
fn wants_nothing(status: UnlockStatus) -> bool {
    status.locked == Some(false) && !status.asks_for_passcode
}

/// What a device that did not get its passcode does, after "so".
fn still_waits(device: &DeviceDescriptor, status: UnlockStatus) -> String {
    if status.asks_for_passcode {
        format!("{} still asks for it", device.name)
    } else {
        format!("{} stays locked", device.name)
    }
}

fn describe(name: &str, status: UnlockStatus) -> String {
    let locked = match status.locked {
        Some(true) => format!("{name} is locked."),
        Some(false) if status.asks_for_passcode => {
            format!("{name} is not locked, but shows a prompt for its passcode.")
        }
        Some(false) => format!("{name} is not locked."),
        None => format!("Tether cannot tell whether {name} is locked."),
    };
    let saved = match status.saved {
        SavedPasscode::None => "No passcode is saved for it on this Mac.",
        SavedPasscode::TouchId => {
            "Its passcode is saved on this Mac and opens with Touch ID at this Mac."
        }
        SavedPasscode::WithoutTouchId if status.allowed_for_agents => {
            "Its passcode is saved on this Mac without Touch ID, and Settings let agents use it."
        }
        SavedPasscode::WithoutTouchId => {
            "Its passcode is saved on this Mac without Touch ID; an agent's use of it needs approval each time."
        }
        SavedPasscode::Unavailable => {
            "The Keychain cannot be read now, so Tether cannot tell whether a passcode is saved."
        }
    };
    let by_hand = if status.can_unlock {
        ""
    } else {
        " Tether cannot type a passcode on it now: a person does that by hand."
    };
    format!("{locked} {saved}{by_hand}")
}

/// `status` is the one read right before the passcode was sent.
fn unlocked(device: &DeviceDescriptor, status: UnlockStatus, more: &str) -> ToolOutput {
    if status.asks_for_passcode {
        ToolOutput::text(format!("{} took its passcode.{more}", device.name))
            .with_summary("Entered the passcode")
    } else {
        ToolOutput::text(format!("{} is unlocked.{more}", device.name)).with_summary("Unlocked")
    }
}

fn not_locked(device: &DeviceDescriptor) -> ToolOutput {
    ToolOutput::text(format!("{} is not locked.", device.name)).with_summary("Not locked")
}

fn no_terminal() -> ToolFailure {
    ToolFailure::Failed(format!(
        "{NOBODY_HERE_PREFIX}type the passcode: this connection has no terminal to ask in. A person enters it at the Mac, in the browser page, or with `tether unlock --enter` in a terminal on this Mac."
    ))
}

/// The host's sentence, unless it holds the digits it was given.
fn without_passcode(message: String, passcode: &Passcode, device: &DeviceDescriptor) -> String {
    if message.contains(passcode.reveal()) {
        format!("{} could not be unlocked.", device.name)
    } else {
        message
    }
}
