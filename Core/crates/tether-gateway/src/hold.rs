//! A device held for one session, over the WebSocket the hub keeps for that. The Mac gives the
//! device back when the connection ends, whatever ended it.

use std::time::Duration;

use serde_json::{Map, Value};
use tether_hub_link::WsByteStream;
use tether_hub_link::agent::{MAX_REPLY, MAX_REQUEST, RESERVED, Reply, Request, receive, send};
use tether_hub_link::dial::{DialError, Dialer, HubAddress, HubStream};

use crate::answer::Refusal;

/// How long one step may take, longer than a Mac gives itself for any but a slow start.
const STEP: Duration = Duration::from_secs(180);
/// The hub may take 120 seconds to transfer a build before waiting for the Mac's reply.
const INSTALL: Duration = Duration::from_secs(325);
const RELEASE: Duration = Duration::from_secs(15);

pub struct Held(WsByteStream<HubStream>);

/// Why no device was taken.
pub enum Missed {
    /// Someone else has it, or its Mac has no room now. Another device may do.
    Taken,
    Failed(Refusal),
}

impl Held {
    /// Takes the device `id` as it was listed at `revision`, now or not at all.
    pub async fn open(
        origin: &str,
        token: &str,
        id: &str,
        revision: Option<&str>,
    ) -> Result<Self, Missed> {
        let failed = |sentence: &str| Missed::Failed(Refusal::new("COMMAND_FAILED", sentence));
        let dialer = HubAddress::parse(origin)
            .ok()
            .and_then(|address| Dialer::for_fleet(address).ok())
            .ok_or_else(|| failed("The address of the hub cannot be used."))?
            .without_wait();
        let mut path = format!("/api/v1/devices/{id}");
        if let Some(revision) = revision {
            path += &format!("?revision={revision}");
        }
        let opening = async {
            let socket = (dialer.open(&path, token).await).map_err(|error| match error {
                DialError::Rejected(_) => Missed::Failed(Refusal::new(
                    "UNAUTHORIZED",
                    "The hub does not let this token hold the device.",
                )),
                // A limit of the hub, in its own words. Another device would not help.
                DialError::Refused(sentence, refusal) if refusal.decision(&sentence).is_some() => {
                    failed(&sentence)
                }
                // Gone, changed or taken since it was listed.
                DialError::Refused(..) => Missed::Taken,
                _ => failed("The hub could not be reached to hold the device."),
            })?;
            let mut stream = WsByteStream::new(socket);
            match receive(&mut stream, MAX_REPLY).await {
                Ok(Reply::Ready) => Ok(Self(stream)),
                Ok(Reply::Waiting { .. }) => Err(Missed::Taken),
                Ok(Reply::Failed { message }) if message == RESERVED => Err(Missed::Taken),
                Ok(Reply::Failed { message }) => Err(failed(&message)),
                _ => Err(failed("The connection to the device was lost.")),
            }
        };
        (tokio::time::timeout(STEP, opening).await)
            .unwrap_or_else(|_| Err(failed("The Mac did not answer in time.")))
    }

    /// Does one step on the device. `None` means that the connection is lost: nobody knows
    /// whether the step was done, and the hold is over.
    pub async fn ask(&mut self, tool: &str, arguments: Value) -> Option<Reply> {
        let arguments = match arguments {
            Value::Object(fields) => fields,
            _ => Map::new(),
        };
        let request = Request {
            tool: tool.to_owned(),
            arguments,
        };
        let step = async {
            send(&mut self.0, &request, MAX_REQUEST).await.ok()?;
            receive(&mut self.0, MAX_REPLY).await.ok()
        };
        let limit = if tool == "install_app" { INSTALL } else { STEP };
        tokio::time::timeout(limit, step).await.ok().flatten()
    }

    /// Gives the device back and waits until the Mac has it.
    pub async fn release(mut self) {
        let _ = tokio::time::timeout(RELEASE, self.ask("disconnect_device", Value::Null)).await;
    }
}
