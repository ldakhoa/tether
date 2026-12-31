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
        self.state().answer = Some(answer);
        self.changed.notify_waiters();
    }

    /// Waits until the request is over, with a device or without.
    async fn over(&self) {
        loop {
            let changed = self.changed.notified();
            tokio::pin!(changed);
            changed.as_mut().enable();
            if self.state().answer.is_some() {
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
    rest: Map<String, Value>,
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
            rest,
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
                let how = How {
                    rest,
                    install: None,
                    made_here: true,
                };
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
        let named = (what["bookingId"].as_str())
            .is_some_and(|id| standing.state().bookings.iter().any(|known| known == id));
        if !named && standing.asked != what {
            return Ok(None);
        }
        // Refused here, so that a slip does not cost the place in line.
        if named && what.as_object().is_some_and(|fields| fields.len() > 1) {
            return Err("A bookingId fixes the device and how it is held. Leave out the rest.");
        }
        let look = look(arguments.get("waitSeconds"))?;
        Ok(Some((standing, if look == 0 { LOOK } else { look })))
    }

    /// Books what `selection` says and waits for it.
    pub(super) async fn stand_in_line(
        &self,
        devices: &Arc<Devices>,
        short: Short,
        booking: String,
        selection: Value,
        rest: Map<String, Value>,
        cancel: &CancellationToken,
    ) -> Answer {
        let standing = Arc::new(Standing::new(short.asked, booking));
        *self.standing() = Some(standing.clone());
        let work = Work {
            standing: standing.clone(),
            client: self.client.clone(),
            devices: devices.clone(),
            selection,
            wait: (short.look == 0).then_some(0),
            rest,
            run: self.run.clone(),
        };
        tokio::spawn(work.run());
        let look = if short.look == 0 { LOOK } else { short.look };
        self.join_line(devices, &standing, look, cancel).await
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
        tokio::select! {
            () = standing.over() => {}
            () = sleep(Duration::from_secs(look)) => return Ok(standing.place()),
            () = cancel.cancelled() => {
                drop(call);
                self.leave_line(devices).await;
                let code = Code::Cancelled;
                return Ok(coded("Cancelled. No device was held.", &code.into()));
            }
        }
        let answer = standing.state().answer.take();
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
    pub(super) async fn leave_line(&self, devices: &Devices) {
        let Some(standing) = self.standing().take() else {
            return;
        };
        standing.cancel.cancel();
        let _ = timeout(LEAVE, standing.over()).await;
        let answer = standing.state().answer.take();
        if let Some(session) = answer.as_ref().and_then(held) {
            let arguments = Map::from_iter([("sessionId".into(), json!(session))]);
            let _ = devices
                .call("disconnect_device", arguments, &CancellationToken::new())
                .await;
        }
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
    use super::*;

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
