//! The lease channel of the connection that holds a device, which `device_files`, `device_ports`,
//! `run_in_guest` and `device_adb` share. It is asked for on the first call and kept with the
//! connection; a channel that ended is replaced on the next call, never by retrying the call that
//! saw it end.

use rmcp::model::{CallToolResult, ContentBlock};
use serde_json::{Value, json};
use tether_hub_link::dial::Dialer;
use tether_hub_link::lease::Feature;
use tether_hub_link::refusal::{Code, Refusal};
use tokio_util::sync::CancellationToken;

use super::{State, coded, failure};
use crate::lease_channel::{ChannelError, LeaseChannel, OPEN_LIMIT, request_grant};

/// The channel of one connection.
pub(super) struct Open {
    connection: String,
    pub(super) channel: LeaseChannel,
}

impl Open {
    pub(super) fn belongs_to(&self, id: &str) -> bool {
        self.connection == id
    }
}

pub(super) fn text(value: Value) -> CallToolResult {
    CallToolResult::success(vec![ContentBlock::text(value.to_string())])
}

/// A refusal with a code keeps it, for a caller that decides by it.
pub(super) fn refused(error: ChannelError) -> CallToolResult {
    match error {
        ChannelError::Answered { code, message } => {
            let mut result = CallToolResult::error(vec![ContentBlock::text(
                json!({"code":code,"message":message}).to_string(),
            )]);
            result.structured_content = Some(json!({
                "error": message,
                "code": code,
                // Nothing was done while another transfer had the entry.
                "retryable": code == tether_hub_link::lease::Code::Busy,
            }));
            result
        }
        error => {
            let mut refusal: Refusal = match &error {
                ChannelError::HubTooOld => Code::HubTooOld,
                ChannelError::Unknown | ChannelError::CommandUnknown => Code::OutcomeUnknown,
                ChannelError::Interrupted => Code::ConnectionLost,
                ChannelError::Local(_) => Code::Usage,
                ChannelError::LocalPortInUse(_) => Code::LocalPortInUse,
                error => super::sentence_code(&error.to_string()),
            }
            .into();
            // It was a read, so asking again changes nothing.
            refusal.retryable |= matches!(error, ChannelError::Interrupted);
            coded(&error.to_string(), &refusal)
        }
    }
}

/// The open channel of connection `id`, asked for when there is none or it ended.
pub(super) async fn open<'a>(
    state: &'a mut State,
    dialer: &Dialer,
    token: &str,
    id: &str,
    cancel: &CancellationToken,
) -> Result<&'a LeaseChannel, CallToolResult> {
    if !is_open(state, id) {
        state.channel = None;
        let Some(connection) = state
            .current
            .as_mut()
            .filter(|connection| connection.id == id)
        else {
            return Err(failure(super::CONNECT_FIRST));
        };
        // A cancel while the grant is awaited ends the hold: its reply could otherwise be taken
        // for the answer to the next request on the circuit.
        let grant = tokio::select! {
            biased;
            () = cancel.cancelled() => {
                state.current = None;
                return Err(coded(
                    "Cancelled while asking for the channel. The device connection ended; call connect_device again.",
                    &Code::Cancelled.into(),
                ));
            }
            grant = request_grant(&mut connection.stream) => grant,
        };
        let mut grant = match grant {
            Ok(grant) => grant,
            Err(ChannelError::ConnectionLost) => {
                state.current = None;
                return Err(refused(ChannelError::ConnectionLost));
            }
            Err(error) => return Err(refused(error)),
        };
        // The hub does not know what the options here allow. adb can ask for ports too, and a rule
        // it opens leads the device to this machine.
        if !state.ports {
            grant.allow.retain(|feature| *feature != Feature::Ports);
        }
        let channel = LeaseChannel::open_within(dialer, token, &grant, cancel, OPEN_LIMIT)
            .await
            .map_err(refused)?
            .ok_or_else(|| {
                coded(
                    "Cancelled while opening the channel. Nothing was changed.",
                    &Code::Cancelled.into(),
                )
            })?;
        state.channel = Some(Open {
            connection: id.to_owned(),
            channel,
        });
    }
    Ok(&state.channel.as_ref().expect("opened above").channel)
}

/// Whether connection `id` has a channel that still runs.
pub(super) fn is_open(state: &State, id: &str) -> bool {
    state
        .channel
        .as_ref()
        .is_some_and(|open| open.belongs_to(id) && !open.channel.is_closed())
}
