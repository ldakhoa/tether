//! `save_baseline`: the holder of a disposable device asks to keep it as a version other tokens
//! of its pool can book.
//!
//! The hub decides who may ask and that nothing of its own is on the device. The Mac decides the
//! name and does the work, which goes on after the hold: its pool reports the end with the id the
//! hub gave the save ([`crate::saves`]), and the booking's receipt says it in `baseline`.

use tether_hub_link::agent::{
    self, MAX_REPLY, MAX_REQUEST, NOTHING_KEPT, Reply, SAVE_LAUNCH_DEFAULTS, receive, send,
};
use tether_hub_link::protocol::HostEvent;

use super::*;

const NAME_ONLY: &str = "baseline_save_refused: Name the new version as name@number, such as shop@1, and nothing else. Nothing was saved, and the hold goes on.";
const NO_BOOKING: &str = "baseline_save_refused: Only whoever booked a device can save it, not somebody it was handed to, and not a hold without a booking. Nothing was saved, and the hold goes on.";
const NOT_RECORDED: &str = "baseline_save_refused: The hub could not record the save. Nothing was saved, and the hold goes on.";
/// How long the Mac may take to say that the hold is over, once the save began.
const RELEASE_ANSWER: Duration = Duration::from_secs(8);

impl Bookings {
    /// Check the result after processing the batch, before an event id can be recorded.
    pub(crate) fn journal_reports(&self, mut events: Vec<HostEvent>) -> Vec<HostEvent> {
        events.retain(|event| self.saves.agrees(event));
        events
    }
}

/// Asks the Mac to save the held device. `Ok` with its answer when the save began: the hold is
/// over then. `Err` with a refusal: nothing was saved, and the hold goes on. An error leaves the
/// outcome open, and the receipt says `saving` until the pool reports the end.
pub(in crate::http::devices) async fn save(
    shared: &Arc<Shared>,
    booking: Option<&Measurements>,
    lease: &crate::fleet::AgentLease<'_>,
    defaults_sent: bool,
    mut request: agent::Request,
    host: &mut Circuit,
) -> io::Result<Result<Reply, Reply>> {
    let refused = |sentence: &str| {
        Ok(Err(Reply::Failed {
            message: sentence.into(),
        }))
    };
    let name = (request.arguments.get("name").and_then(Value::as_str)).map(str::to_owned);
    // The client gives the name alone. The hub adds its own id.
    let Some(name) = name.filter(|_| request.arguments.len() == 1 && request.operation().is_some())
    else {
        return refused(NAME_ONLY);
    };
    if lease.keep_nothing {
        return refused(NOTHING_KEPT);
    }
    let Some(booking) = booking.filter(|booking| booking.guest.is_none()) else {
        return refused(NO_BOOKING);
    };
    if let Err(sentence) = lease.saves_baselines() {
        return refused(sentence);
    }
    if defaults_sent {
        return refused(SAVE_LAUNCH_DEFAULTS);
    }
    let Some(id) = begin(shared, &booking.key, name).await else {
        return refused(NOT_RECORDED);
    };
    request.arguments.insert("save".into(), json!(id));
    let limit = request.host_reply_limit(START_SECONDS);
    agent::with_deadline(
        Duration::from_secs(5),
        send(&mut *host, &request, MAX_REQUEST),
    )
    .await??;
    let answer: Reply = agent::with_deadline(limit, receive(&mut *host, MAX_REPLY)).await??;
    match answer {
        Reply::Done { .. } => {}
        Reply::Failed { .. } => {
            undo(shared, &booking.key, id).await;
            return Ok(Err(answer));
        }
        _ => return Err(io::ErrorKind::InvalidData.into()),
    }
    // The Mac ends the hold by itself. Without its word the device counts as not yet released.
    if lease.begin_release()
        && let Ok(Ok(Reply::Released)) =
            agent::with_deadline(RELEASE_ANSWER, receive(&mut *host, MAX_REQUEST)).await
    {
        lease.confirm_release();
    }
    Ok(Ok(answer))
}

/// Writes the save down, so that its end finds the booking however this request ends.
async fn begin(shared: &Arc<Shared>, key: &Key, name: String) -> Option<String> {
    let (hub, request) = (shared.clone(), request_hash(key));
    let id = tokio::task::spawn_blocking(move || {
        (hub.bookings.saves).begin(&hub.history, &request, &name, now())
    })
    .await
    .ok()?
    .ok()?;
    set(shared, key, Some(id.clone()));
    Some(id)
}

/// The Mac refused: the booking never asked.
async fn undo(shared: &Arc<Shared>, key: &Key, id: String) {
    set(shared, key, None);
    let hub = shared.clone();
    // If deletion fails, a restart can find this row beside a later save.
    // Saves::shown_of uses the pool's answer to identify the save that began.
    let _ =
        tokio::task::spawn_blocking(move || hub.bookings.saves.refused(&hub.history, &id)).await;
}

fn set(shared: &Shared, key: &Key, save: Option<String>) {
    let mut entries = (shared.bookings.live.lock()).unwrap_or_else(|e| e.into_inner());
    if let Some(entry) = entries.get_mut(key) {
        entry.saving = save;
    }
}

/// Takes the ends of saves from what a Mac reported.
pub(crate) fn saves_ended(shared: &Arc<Shared>, events: &[HostEvent]) {
    for event in events {
        let Some(id) = shared.bookings.saves.ended(event) else {
            continue;
        };
        let hub = shared.clone();
        tokio::task::spawn_blocking(move || {
            if let Err(error) = hub.bookings.saves.write(&hub.history, &id) {
                crate::log_error(&format!(
                    "Could not store how the save of a device ended: {error}"
                ));
            }
        });
    }
}
