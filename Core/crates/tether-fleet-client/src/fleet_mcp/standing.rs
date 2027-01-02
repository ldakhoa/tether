//! `connect_device` with `device` or `os`: the request stands in line for as long as it takes,
//! and no call waits longer than a client allows one to.
//!
//! The wait runs in this server and not in the call. A call joins it, and leaves with the device
//! or with the place in line. Between two calls the wait goes on, so the place is kept and a
//! device that comes meanwhile is held for the agent. When no call came for some minutes, nobody
//! needs the device any more: the request leaves the line.

use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use rmcp::ErrorData as McpError;
use rmcp::model::{CallToolResult, ContentBlock};
use serde_json::{Map, Value, json};
use tether_hub_link::refusal::Code;
use tokio::sync::Notify;
use tokio::time::{Instant, sleep, timeout};
use tokio_util::sync::CancellationToken;

use super::Fleet;
use super::booked::{How, attach, cancel_booking, prepare};
use super::devices::{Devices, coded, valid_session};
use crate::caller::Run;
use crate::hold::{Waiter, sentence, stand};
use crate::http_client::HttpClient;
use crate::problem::Problem;

/// How long one call waits when it does not say. Clients end a call after a minute or later.
const LOOK: u64 = 45;
/// How long the request stays in line after the last call.
const NEEDED: Duration = Duration::from_secs(300);
/// How long a request that is given up may take to end.
const LEAVE: Duration = Duration::from_secs(20);

type Answer = Result<CallToolResult, McpError>;

/// One request of the agent that waits for its device.
pub(super) struct Standing {
    /// What was asked for, to recognise the same call when it comes again.
    asked: Value,
    state: Mutex<State>,
    changed: Notify,
    cancel: CancellationToken,
}

struct State {
    /// Every booking the request had. The hub ends them when it restarts; the last one counts.
    bookings: Vec<String>,
    step: Value,
    /// Stays true after a waiting call takes the answer.
    finished: bool,
    answer: Option<Answer>,
    /// How many calls wait for it now, and when the last one left.
    calls: usize,
    left: Instant,
}

/// A call that waits. Dropping it, also when the client gives up, counts it out.
struct Call<'a>(&'a Standing);

impl Drop for Call<'_> {
    fn drop(&mut self) {
        let mut state = self.0.state();
        state.calls -= 1;
        state.left = Instant::now();
    }
}

impl Standing {
    fn new(asked: Value, booking: String) -> Self {
        Self {
            asked,
            state: Mutex::new(State {
                bookings: vec![booking],
                step: json!({"stage": "waiting"}),
                finished: false,
                answer: None,
                calls: 0,
                left: Instant::now(),
            }),
            changed: Notify::new(),
            cancel: CancellationToken::new(),
        }
    }

    fn state(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn booking(&self) -> String {
        self.state().bookings.last().cloned().unwrap_or_default()
    }

    fn end(&self, answer: Answer) {
        {
            let mut state = self.state();
            state.answer = Some(answer);
            state.finished = true;
        }
        self.changed.notify_waiters();
    }

    /// Waits until the request is over, with a device or without.
    async fn over(&self) {
        loop {
            let changed = self.changed.notified();
            tokio::pin!(changed);
            changed.as_mut().enable();
            if self.state().finished {
                return;
            }
            changed.await;
        }
    }

    /// Comes back when no call asked for the device for [`NEEDED`].
    async fn unneeded(&self) {
        loop {
            sleep(Duration::from_secs(5)).await;
            let state = self.state();
            if state.calls == 0 && state.left.elapsed() >= NEEDED {
                return;
            }
        }
    }

    /// What a call that found no device yet answers with.
    fn place(&self) -> CallToolResult {
        let state = self.state();
        let mut answer = json!({
            "held": false,
            "bookingId": state.bookings.last(),
            "message": sentence(&state.step).unwrap_or_else(|| "Waiting for a device.".into()),
            "next": "No device is held yet. Call connect_device with only this bookingId to go on waiting. The place in line is kept for five minutes after this answer.",
        });
        for (key, value) in state.step.as_object().into_iter().flatten() {
            if !value.is_null() {
                answer[key] = value.clone();
            }
        }
        CallToolResult::success(vec![ContentBlock::text(answer.to_string())])
    }
}

/// How a [`Standing`] asks the hub.
struct Desk {
    standing: Arc<Standing>,
    client: Arc<HttpClient>,
}

impl Waiter for Desk {
    async fn booking(
        &self,
        action: &'static str,
        id: &str,
        selection: Value,
    ) -> Result<Value, Problem> {
        let (client, id) = (self.client.clone(), id.to_owned());
        tokio::task::spawn_blocking(move || {
            crate::library::booking(&client, action, &id, selection)
        })
        .await
        .unwrap_or_else(|_| Err(Problem::new(Code::Interrupted, "Fleet reader stopped.")))
    }

    fn said(&mut self, step: Value) {
        self.standing.state().step = step;
    }

    fn booked(&mut self, id: &str) {
        self.standing.state().bookings.push(id.to_owned());
    }

    fn over(&self, receipt: &Value) -> Problem {
        crate::library::over(receipt)
    }
}

/// What the request does from its booking to the device in hand.
struct Work {
    standing: Arc<Standing>,
    client: Arc<HttpClient>,
    devices: Arc<Devices>,
    selection: Value,
    /// 0 takes what is there or can be made now.
    wait: Option<u64>,
    how: How,
    run: Option<Run>,
}

impl Work {
    async fn run(self) {
        let standing = self.standing.clone();
        let answer = self.answer().await;
        standing.end(answer);
    }

    async fn answer(self) -> Answer {
        let Self {
            standing,
            client,
            devices,
            selection,
            wait,
            how,
            run,
        } = self;
        let cancel = standing.cancel.clone();
        let first = standing.booking();
        let mut desk = Desk {
            standing: standing.clone(),
            client: client.clone(),
        };
        let waiting = async {
            let hub = client.clone();
            let asked = tokio::task::spawn_blocking(move || prepare(&hub, selection, run))
                .await
                .unwrap_or_else(|_| {
                    Err(Problem::new(Code::Interrupted, "Fleet reader stopped."))
                })?;
            stand(asked, first, wait, &mut desk).await
        };
        let got = tokio::select! {
            biased;
            () = cancel.cancelled() => Err(Problem::new(Code::Cancelled, "Cancelled. No device was held.")),
            () = standing.unneeded() => Err(Problem::new(
                Code::ClientGone,
                "Nobody asked for the device for five minutes, so the request left the line. Call connect_device again.",
            )),
            got = waiting => got,
        };
        let booking = standing.booking();
        match got {
            Ok((receipt, _)) => {
                standing.state().step = json!({"stage": "connecting", "device": receipt["device"]});
                let answer = attach(&client, &devices, booking, &receipt, how, &cancel).await;
                start(answer, &devices, &cancel).await
            }
            Err(problem) => {
                cancel_booking(client, booking).await;
                Ok(coded(problem.message(), &problem.refusal))
            }
        }
    }
}

/// Starts the device an answer holds, unless it runs. One that does not start is given back.
async fn start(answer: Answer, devices: &Devices, cancel: &CancellationToken) -> Answer {
    let Some(session) = held(&answer) else {
        return answer;
    };
    let only = || Map::from_iter([("sessionId".into(), json!(session))]);
    let started = devices.call("boot_device", only(), cancel).await;
    if matches!(&started, Ok(result) if result.is_error != Some(true)) {
        return answer.map(running);
    }
    let _ = devices
        .call("disconnect_device", only(), &CancellationToken::new())
        .await;
    started
}

/// The answer for a device that was started: nothing is left to say about starting it.
fn running(mut answer: CallToolResult) -> CallToolResult {
    let text = answer.content.first().and_then(|block| block.as_text());
    let value = text.and_then(|text| serde_json::from_str::<Value>(&text.text).ok());
    if let Some(Value::Object(mut value)) = value {
        value.remove("next");
        value.insert("held".into(), json!(true));
        value.insert("booted".into(), json!(true));
        answer.content[0] = ContentBlock::text(Value::Object(value).to_string());
    }
    answer
}

/// What an agent asks for with `device` or `os`.
pub(super) struct Short {
    /// The call's arguments, to recognise it when it comes again.
    pub asked: Value,
    /// How long this call waits.
    pub look: u64,
}

impl Fleet {
    fn standing(&self) -> MutexGuard<'_, Option<Arc<Standing>>> {
        (self.standing.lock()).unwrap_or_else(PoisonError::into_inner)
    }

    /// The request that already waits for what a call asks, and how long the call waits for it:
    /// the call names its booking, or is the same as the one that began it.
    pub(super) fn waits_for(
        &self,
        arguments: &Map<String, Value>,
    ) -> Result<Option<(Arc<Standing>, u64)>, &'static str> {
        let Some(standing) = self.standing().clone() else {
            return Ok(None);
        };
        let what = asked(arguments);
        if let Some(booking) = what.get("bookingId") {
            let state = standing.state();
            if !booking
                .as_str()
                .is_some_and(|id| state.bookings.iter().any(|known| known == id))
            {
                // A late poll and a request to adopt another booking look alike. Keep the
                // current request, including a grant nobody has collected yet. An abandoned
                // wait that ended without a device no longer blocks a handover.
                if state.finished && state.answer.as_ref().and_then(held).is_none() {
                    return Ok(None);
                }
                return Err(
                    "Another device request is pending. Resume it with its bookingId or cancel it before attaching a different booking.",
                );
            }
            if what.as_object().is_some_and(|fields| fields.len() > 1) {
                return Err("A bookingId fixes the device and how it is held. Leave out the rest.");
            }
        } else if standing.cancel.is_cancelled() || standing.asked != what {
            return Ok(None);
        }
        let look = look(arguments.get("waitSeconds"))?;
        Ok(Some((standing, if look == 0 { LOOK } else { look })))
    }

    /// Register the request before letting another call join or replace it.
    pub(super) fn stand_in_line(
        &self,
        devices: &Arc<Devices>,
        short: Short,
        booking: String,
        selection: Value,
        how: How,
    ) -> (Arc<Standing>, u64) {
        let standing = Arc::new(Standing::new(short.asked, booking));
        *self.standing() = Some(standing.clone());
        let work = Work {
            standing: standing.clone(),
            client: self.client.clone(),
            devices: devices.clone(),
            selection,
            wait: (short.look == 0).then_some(0),
            how,
            run: self.run.clone(),
        };
        tokio::spawn(work.run());
        let look = if short.look == 0 { LOOK } else { short.look };
        (standing, look)
    }

    /// Waits for the device for one call.
    pub(super) async fn join_line(
        &self,
        devices: &Devices,
        standing: &Arc<Standing>,
        look: u64,
        cancel: &CancellationToken,
    ) -> Answer {
        standing.state().calls += 1;
        let call = Call(standing);
        let cancelled = || coded("Cancelled. No device was held.", &Code::Cancelled.into());
        tokio::select! {
            () = standing.over() => {}
            () = standing.cancel.cancelled() => return Ok(cancelled()),
            () = sleep(Duration::from_secs(look)) => return Ok(standing.place()),
            () = cancel.cancelled() => {
                drop(call);
                // A retired poll must not wait on the next connection. Check
                // again under the lock in case a replacement has just started.
                if self.standing().as_ref().is_some_and(|it| Arc::ptr_eq(it, standing)) {
                    let _connecting = self.connecting.lock().await;
                    self.leave_matching(devices, Some(standing)).await;
                }
                return Ok(cancelled());
            }
        }
        let answer = {
            let mut state = standing.state();
            // The call that left the line takes and releases any unclaimed grant.
            if standing.cancel.is_cancelled() {
                return Ok(cancelled());
            }
            // Share a refusal with the other waiting calls. Only one call may
            // receive a success, which can include the private Watch link.
            let success =
                matches!(&state.answer, Some(Ok(result)) if result.is_error != Some(true));
            if success || state.calls == 1 {
                state.answer.take()
            } else {
                state.answer.clone()
            }
        };
        {
            let mut place = self.standing();
            if place.as_ref().is_some_and(|it| Arc::ptr_eq(it, standing)) {
                *place = None;
            }
        }
        // A second call that waited for the same device finds the answer taken.
        let Some(answer) = answer else {
            return Ok(coded(
                "Another call of this server has the device.",
                &Code::AlreadyAttached.into(),
            ));
        };
        if held(&answer).is_some() && !devices.connected().await {
            return Ok(coded(
                "The device came, and nobody used it, so it was given back. Call connect_device again.",
                &Code::HoldEnded.into(),
            ));
        }
        answer
    }

    /// Gives up the request that waits, if there is one: the agent wants something else.
    pub(super) async fn leave_line(&self, devices: &Devices) -> bool {
        self.leave_matching(devices, None).await
    }

    /// A poll can outlive its request. Check and remove it under the same lock.
    /// The request can have several booking IDs if the hub restarted.
    async fn leave_matching(&self, devices: &Devices, poll: Option<&Arc<Standing>>) -> bool {
        let Some(standing) = self
            .standing()
            .take_if(|current| poll.is_none_or(|joined| Arc::ptr_eq(current, joined)))
        else {
            return true;
        };
        standing.cancel.cancel();
        if timeout(LEAVE, standing.over()).await.is_err() {
            // The connection lock still excludes replacements. A later call
            // can finish leaving, including releasing a late unclaimed grant.
            self.standing().get_or_insert(standing);
            return false;
        }
        let answer = standing.state().answer.take();
        if let Some(session) = answer.as_ref().and_then(held) {
            let arguments = Map::from_iter([("sessionId".into(), json!(session))]);
            let _ = devices
                .call("disconnect_device", arguments, &CancellationToken::new())
                .await;
        }
        true
    }

    /// Hold a place in line until a replacement call gives it up.
    #[cfg(test)]
    pub(super) fn wait_for_test(&self) -> CancellationToken {
        let wait = Arc::new(Standing::new(json!({"device":"Test"}), "first".into()));
        *self.standing() = Some(wait.clone());
        let cancel = wait.cancel.clone();
        tokio::spawn(async move {
            wait.cancel.cancelled().await;
            wait.end(Ok(wait.place()));
        });
        cancel
    }

    /// What a progress message says while `connect_device` waits.
    pub(super) fn line_message(&self) -> Option<String> {
        let standing = self.standing().clone()?;
        let step = standing.state().step.clone();
        sentence(&step)
    }
}

/// The session an answer holds.
fn held(answer: &Answer) -> Option<String> {
    let result = (answer.as_ref().ok()).filter(|result| result.is_error != Some(true))?;
    let text = result.content.first()?.as_text()?;
    let value: Value = serde_json::from_str(&text.text).ok()?;
    let session = value["sessionId"].as_str()?;
    valid_session(session).then(|| session.to_owned())
}

/// How long a call waits, from its `waitSeconds`.
pub(super) fn look(wait: Option<&Value>) -> Result<u64, &'static str> {
    let Some(wait) = wait else {
        return Ok(LOOK);
    };
    (wait.as_u64())
        .filter(|seconds| *seconds <= LOOK)
        .ok_or("With device or os, waitSeconds is how long this call waits: 0 to 45.")
}

/// The arguments that say which device is meant.
pub(super) fn asked(arguments: &Map<String, Value>) -> Value {
    let mut arguments = arguments.clone();
    arguments.remove("waitSeconds");
    Value::Object(arguments)
}

#[cfg(test)]
mod tests {
    use futures_util::FutureExt;

    use super::*;

    /// The tests drive completion directly. No listener or booking worker is needed.
    fn with_queue(test: impl AsyncFnOnce(&Fleet, &Devices)) {
        let origin = "http://127.0.0.1:1";
        let devices = Arc::new(Devices::new(origin, "test", false, Default::default()).unwrap());
        let fleet = Fleet {
            build_project: None,
            client: Arc::new(HttpClient::hub(origin, "--hub", Some("test")).unwrap()),
            devices: Some(devices.clone()),
            permits: Arc::new(tokio::sync::Semaphore::new(2)),
            connecting: Default::default(),
            standing: Default::default(),
            agent: crate::caller::shared(None),
            suffix: "test".into(),
            physical: false,
            screenshots: false,
            save_flows: false,
            run: None,
            baseline: None,
        };
        tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap()
            .block_on(test(&fleet, &devices));
    }

    #[test]
    fn a_second_poll_returns_promptly_after_the_first_takes_the_answer() {
        for outcome in [
            None,
            Some(Code::Cancelled),
            Some(Code::QueueExpired),
            Some(Code::PoolRefused),
        ] {
            with_queue(async |fleet, devices| {
                let standing = Arc::new(Standing::new(json!({}), "first".into()));
                *fleet.standing() = Some(standing.clone());
                let cancel = CancellationToken::new();
                let mut second = std::pin::pin!(fleet.join_line(devices, &standing, LOOK, &cancel));
                assert!(second.as_mut().now_or_never().is_none());
                // As in the restart test, drive success without a live device connection.
                let answer = match outcome {
                    Some(code) => coded(code.meaning(), &code.into()),
                    None => CallToolResult::success(vec![ContentBlock::text("private grant")]),
                };
                standing.end(Ok(answer));
                let first = fleet
                    .join_line(devices, &standing, LOOK, &cancel)
                    .await
                    .unwrap();
                let reply = second
                    .now_or_never()
                    .expect("completion survives delivery")
                    .unwrap();
                assert_eq!(reply.is_error, Some(true));
                match outcome {
                    Some(code) => {
                        let content = first.structured_content.unwrap();
                        assert_eq!(content["code"], code.word());
                        assert_eq!(content["retryable"], code.retryable());
                        assert_eq!(reply.structured_content.unwrap(), content);
                    }
                    None => {
                        assert_eq!(first.content[0].as_text().unwrap().text, "private grant");
                        assert!(!json!(reply).to_string().contains("private grant"));
                        assert_eq!(
                            reply.structured_content.unwrap()["code"],
                            "already_attached"
                        );
                    }
                }
                assert!(standing.state().answer.is_none());
                assert_eq!(standing.state().calls, 0);
                assert!(fleet.standing().is_none());
            });
        }
    }

    #[test]
    fn a_cancelled_poll_leaves_the_other_waiter_its_failure() {
        with_queue(async |fleet, devices| {
            let standing = Arc::new(Standing::new(json!({}), "first".into()));
            *fleet.standing() = Some(standing.clone());
            let cancel = CancellationToken::new();
            let keep = CancellationToken::new();
            let mut poll = std::pin::pin!(fleet.join_line(devices, &standing, LOOK, &cancel));
            let mut peer = std::pin::pin!(fleet.join_line(devices, &standing, LOOK, &keep));
            assert!(poll.as_mut().now_or_never().is_none());
            assert!(peer.as_mut().now_or_never().is_none());
            cancel.cancel();
            assert!(poll.as_mut().now_or_never().is_none());
            assert!(standing.cancel.is_cancelled());
            let next = Arc::new(Standing::new(json!({}), "second".into()));
            *fleet.standing() = Some(next.clone());
            standing.end(Ok(coded("Cancelled.", &Code::Cancelled.into())));
            for reply in [poll.now_or_never(), peer.now_or_never()] {
                let reply = reply.expect("both callers finish promptly").unwrap();
                assert_eq!(reply.structured_content.unwrap()["code"], "cancelled");
            }
            assert!(standing.state().answer.is_none());
            assert_eq!(standing.state().calls, 0);
            assert!(
                fleet
                    .standing()
                    .as_ref()
                    .is_some_and(|it| Arc::ptr_eq(it, &next))
            );
            assert!(!next.cancel.is_cancelled());
        });
    }

    #[test]
    fn cancelling_a_poll_only_leaves_the_request_it_joined() {
        for replaced in [true, false] {
            with_queue(async |fleet, devices| {
                let standing = Arc::new(Standing::new(json!({}), "first".into()));
                *fleet.standing() = Some(standing.clone());
                let cancel = CancellationToken::new();
                let mut poll = std::pin::pin!(fleet.join_line(devices, &standing, LOOK, &cancel));
                assert!(poll.as_mut().now_or_never().is_none());
                if replaced {
                    // The next call can even ask for the same model.
                    let next = Arc::new(Standing::new(standing.asked.clone(), "second".into()));
                    *fleet.standing() = Some(next.clone());
                    cancel.cancel();
                    let reply = poll
                        .now_or_never()
                        .expect("no wait on the new booking")
                        .unwrap();
                    assert_eq!(reply.structured_content.unwrap()["code"], "cancelled");
                    assert!(
                        fleet
                            .standing()
                            .as_ref()
                            .is_some_and(|it| Arc::ptr_eq(it, &next))
                    );
                    assert!(!next.cancel.is_cancelled());
                } else {
                    // The same request can get another booking ID after a hub restart.
                    standing.state().bookings.push("recovered".into());
                    cancel.cancel();
                    assert!(poll.as_mut().now_or_never().is_none());
                    assert!(standing.cancel.is_cancelled());
                    assert!(fleet.standing().is_none());
                    standing.end(Ok(coded("Cancelled.", &Code::Cancelled.into())));
                    let reply = poll.now_or_never().expect("the request ended").unwrap();
                    assert_eq!(reply.structured_content.unwrap()["code"], "cancelled");
                    assert!(standing.state().answer.is_none());
                }
                assert_eq!(standing.state().calls, 0);
            });
        }
    }

    #[test]
    fn a_cancelled_replacement_never_starts_a_new_wait() {
        use rmcp::model::CallToolResponse;

        for before in [true, false] {
            with_queue(async |fleet, _| {
                let current =
                    Arc::new(Standing::new(json!({"device":"iPhone 17"}), "first".into()));
                *fleet.standing() = Some(current.clone());
                let call = serde_json::from_value(json!({
                    "name":"connect_device","arguments":{"device":"Pixel 9"}
                }))
                .unwrap();
                let cancel = CancellationToken::new();
                let mut replace = std::pin::pin!(fleet.execute(call, cancel.clone()));
                if !before {
                    assert!(replace.as_mut().now_or_never().is_none());
                    assert!(current.cancel.is_cancelled());
                    current.end(Ok(coded("Cancelled.", &Code::Cancelled.into())));
                }
                cancel.cancel();
                let Some(Ok(CallToolResponse::Complete(reply))) = replace.now_or_never() else {
                    panic!("cancellation must not start another request")
                };
                assert_eq!(reply.structured_content.unwrap()["code"], "cancelled");
                if before {
                    assert!(!current.cancel.is_cancelled());
                    assert!(Arc::ptr_eq(fleet.standing().as_ref().unwrap(), &current));
                } else {
                    assert!(fleet.standing().is_none());
                }
            });
        }
    }

    #[test]
    fn a_slow_departure_does_not_leave_room_for_a_second_request() {
        use rmcp::model::CallToolResponse;

        with_queue(async |fleet, _| {
            tokio::time::pause();
            let current = Arc::new(Standing::new(json!({"device":"iPhone 17"}), "first".into()));
            *fleet.standing() = Some(current.clone());
            let replace = || {
                let call = serde_json::from_value(json!({
                    "name":"connect_device","arguments":{"device":"Pixel 9"}
                }))
                .unwrap();
                fleet.execute(call, CancellationToken::new())
            };
            for _ in 0..2 {
                let mut attempt = std::pin::pin!(replace());
                assert!(attempt.as_mut().now_or_never().is_none());
                tokio::time::advance(LEAVE + Duration::from_millis(1)).await;
                let Some(Ok(CallToolResponse::Complete(reply))) = attempt.now_or_never() else {
                    panic!("the server must wait for the first request to end")
                };
                assert_eq!(reply.structured_content.unwrap()["code"], "session_busy");
                assert!(current.cancel.is_cancelled());
                assert!(Arc::ptr_eq(fleet.standing().as_ref().unwrap(), &current));
            }
            current.end(Ok(coded("Cancelled.", &Code::Cancelled.into())));
            let mut retry = std::pin::pin!(replace());
            assert!(retry.as_mut().now_or_never().is_none());
            let next = fleet.standing().clone().unwrap();
            assert_eq!(next.asked, json!({"device":"Pixel 9"}));
            next.end(Ok(coded("Gone.", &Code::ClientGone.into())));
            assert!(retry.now_or_never().unwrap().is_ok());
            assert!(fleet.standing().is_none());
        });
    }

    #[test]
    fn replacing_a_wait_finishes_leaving_before_the_next_connect_can_book() {
        use rmcp::model::CallToolResponse;

        with_queue(async |fleet, _| {
            let first = Arc::new(Standing::new(json!({"device":"iPhone 17"}), "first".into()));
            *fleet.standing() = Some(first.clone());
            let connect = |arguments| {
                let call = serde_json::from_value(json!({
                    "name":"connect_device","arguments": arguments
                }))
                .unwrap();
                fleet.execute(call, CancellationToken::new())
            };
            // Do not yield to the booking worker. Drive the old request to completion
            // ourselves so each call sees a known point in the handover.
            let mut replace = std::pin::pin!(connect(json!({"device":"Pixel 9"})));
            assert!(replace.as_mut().now_or_never().is_none());
            assert!(first.cancel.is_cancelled());
            assert!(fleet.standing().is_none());
            for other in [
                json!({"device":"iPhone 16"}),
                json!({"match":{"platform":"ios"}}),
                json!({"bookingId":crate::library::booking_id()}),
            ] {
                let Some(Ok(CallToolResponse::Complete(reply))) = connect(other).now_or_never()
                else {
                    panic!("a second replacement must not start another booking")
                };
                assert_eq!(reply.is_error, Some(true));
                let result = reply.structured_content.unwrap();
                assert_eq!(result["code"], "session_busy");
                assert_eq!(result["retryable"], true);
                assert!(fleet.standing().is_none());
            }
            first.end(Ok(coded("Cancelled.", &Code::Cancelled.into())));
            assert!(replace.as_mut().now_or_never().is_none());
            let next = fleet.standing().clone().unwrap();
            assert_eq!(next.asked, json!({"device":"Pixel 9"}));
            let mut poll = std::pin::pin!(connect(json!({"bookingId":next.booking()})));
            assert!(poll.as_mut().now_or_never().is_none());
            assert_eq!(next.state().calls, 2);
            assert!(!next.cancel.is_cancelled());
            next.end(Ok(coded("Gone.", &Code::ClientGone.into())));
            for reply in [replace.now_or_never(), poll.now_or_never()] {
                let Some(Ok(CallToolResponse::Complete(reply))) = reply else {
                    panic!("both calls must receive the refusal")
                };
                assert_eq!(reply.structured_content.unwrap()["code"], "client_gone");
            }
            assert!(fleet.standing().is_none());
        });
    }

    #[test]
    fn a_late_booking_id_cannot_evict_the_next_wait_or_its_restart_aliases() {
        with_queue(async |fleet, devices| {
            let asked = json!({"device":"iPhone 17"});
            let first = crate::library::booking_id();
            let previous = Arc::new(Standing::new(asked.clone(), first.clone()));
            *fleet.standing() = Some(previous.clone());
            previous.end(Ok(coded("Cancelled.", &Code::Cancelled.into())));
            fleet.leave_line(devices).await;

            let second = crate::library::booking_id();
            let recovered = crate::library::booking_id();
            let next = Arc::new(Standing::new(asked, second.clone()));
            next.state().bookings.push(recovered.clone());
            next.state().step = json!({"stage":"waiting","place":3});
            *fleet.standing() = Some(next.clone());
            for arguments in [
                json!({"bookingId":first}),
                json!({"bookingId":first,"sessionId":"A".repeat(43),"revision":"R".repeat(43)}),
            ] {
                let call =
                    serde_json::from_value(json!({"name":"connect_device","arguments":arguments}))
                        .unwrap();
                let refusal = fleet.execute(call, CancellationToken::new()).now_or_never();
                assert!(!next.cancel.is_cancelled());
                let Some(Err(problem)) = refusal else {
                    panic!("a different booking must be refused before leaving the queue")
                };
                assert!(problem.message.contains("bookingId"));
                assert_eq!(next.state().step["place"], 3);
                assert_eq!(next.booking(), recovered);
            }
            for id in [&second, &recovered] {
                let args = json!({"bookingId":id,"waitSeconds":3});
                let (joined, look) = fleet.waits_for(args.as_object().unwrap()).unwrap().unwrap();
                assert!(Arc::ptr_eq(&joined, &next));
                assert_eq!(look, 3);
            }
            let another = json!({"device":"Pixel 9"});
            assert!(
                fleet
                    .waits_for(another.as_object().unwrap())
                    .unwrap()
                    .is_none()
            );
            assert!(super::super::booked::reads(
                another.as_object().unwrap(),
                false
            ));

            // Drive delivery without a device connection. The original poll receives B's success.
            let cancel = CancellationToken::new();
            let mut poll = std::pin::pin!(fleet.join_line(devices, &next, LOOK, &cancel));
            assert!(poll.as_mut().now_or_never().is_none());
            next.end(Ok(CallToolResult::success(vec![ContentBlock::text(
                recovered.clone(),
            )])));
            let reply = poll
                .now_or_never()
                .expect("completion of the next wait")
                .unwrap();
            assert_eq!(reply.content[0].as_text().unwrap().text, recovered);
            assert!(fleet.standing().is_none());
        });
    }

    #[test]
    fn an_external_booking_can_be_adopted_when_no_request_still_waits() {
        with_queue(async |fleet, _| {
            let adoption = json!({"bookingId":crate::library::booking_id()});
            let fields = adoption.as_object().unwrap();
            assert!(fleet.waits_for(fields).unwrap().is_none());
            assert!(super::super::booked::needed(fields));
            let old = Arc::new(Standing::new(
                json!({"device":"Pixel 9"}),
                crate::library::booking_id(),
            ));
            *fleet.standing() = Some(old.clone());
            // An unanswered five-minute timeout must not block a later handover forever.
            old.end(Ok(coded("Gone.", &Code::ClientGone.into())));
            assert!(fleet.waits_for(fields).unwrap().is_none());

            // A grant waiting for its original caller to collect it still belongs to that caller.
            let granted = Arc::new(Standing::new(
                json!({"device":"iPhone 17"}),
                crate::library::booking_id(),
            ));
            let result = json!({"sessionId":"A".repeat(43),"held":true});
            granted.end(Ok(CallToolResult::success(vec![ContentBlock::text(
                result.to_string(),
            )])));
            *fleet.standing() = Some(granted.clone());
            assert!(fleet.waits_for(fields).is_err());
            assert!(granted.state().answer.is_some());
            assert!(!granted.cancel.is_cancelled());
        });
    }

    #[test]
    fn a_call_without_a_device_says_where_it_stands_and_how_to_go_on() {
        let standing = Standing::new(json!({}), "first".into());
        {
            let mut state = standing.state();
            state.step = json!({"stage": "waiting", "place": 2, "code": null});
            state.bookings.push("second".into());
        }
        let answer = standing.place();
        assert_ne!(answer.is_error, Some(true));
        let text = &answer.content[0].as_text().unwrap().text;
        let answer: Value = serde_json::from_str(text).unwrap();
        assert_eq!(answer["held"], false);
        assert_eq!(answer["place"], 2);
        assert_eq!(answer["bookingId"], "second");
        assert_eq!(answer["message"], "In line, place 2.");
        assert_eq!(answer.get("code"), None);
        assert!(answer["next"].as_str().unwrap().contains("bookingId"));
        assert_eq!(held(&Ok(standing.place())), None);
    }

    #[tokio::test(start_paused = true)]
    async fn a_request_nobody_asks_for_any_more_is_given_up() {
        let standing = Standing::new(json!({}), "first".into());
        standing.state().calls += 1;
        let call = Call(&standing);
        // While a call waits it is needed, however long that takes.
        assert!(timeout(NEEDED * 3, standing.unneeded()).await.is_err());
        drop(call);
        assert!(timeout(NEEDED / 2, standing.unneeded()).await.is_err());
        assert!(timeout(NEEDED, standing.unneeded()).await.is_ok());
    }

    #[test]
    fn the_same_call_is_recognised_whatever_it_waits() {
        let call = |value: Value| asked(value.as_object().unwrap());
        let first = call(json!({"device": "iPhone 17", "waitSeconds": 5}));
        assert_eq!(first, call(json!({"device": "iPhone 17"})));
        assert_ne!(first, call(json!({"device": "iPhone 17", "os": "26"})));
        assert_eq!(look(None), Ok(LOOK));
        assert_eq!(look(Some(&json!(0))), Ok(0));
        assert!(look(Some(&json!(46))).is_err());
    }
}
