//! An agent's starts and stops of work that runs on after its call (a network capture, a rolling
//! frame buffer, a recording), interleaved on one device with each other, with a stop at the Mac,
//! and with cancels and retries. Whatever the interleaving, work an agent's call brought up that
//! still runs is the agents' session's, and no answer says work runs that Tether then stops.
//!
//! The hosts copy the Swift side: every start and stop runs on in a task of its own when the call
//! waiting for it is dropped, and the network host takes one start or stop at a time per device,
//! in the order they were asked for, with a start that finds capture on answering at once and a
//! stop that says "capturing" until it is over (`ProxyNetworkCaptureService`). A client gives up
//! on a call after its time limit, here 50 ms, and often asks again.
mod common;

use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use common::*;
use serde_json::{Map, Value, json};
use tether_core::device::with_cancellation;
use tether_core::device_holds::fake::FakeDeviceHolds;
use tether_core::device_holds::{AgentWork, DeviceHolds, LeftRunning, WorkChange, WorkPermit};
use tether_core::network::fake::FakeNetworkHost;
use tether_core::network::*;
use tether_core::tools::buffer::{BufferCall, BufferResult, RollingBufferHost};
use tether_core::tools::{Tool, ToolFailure};
use tokio::time::sleep;
use tokio_util::sync::CancellationToken;

const PHONE: &str = "FAKE-IPHONE";

fn ms(ms: u64) -> Duration {
    Duration::from_millis(ms)
}

fn delays(list: &[u64]) -> Mutex<VecDeque<Duration>> {
    Mutex::new(list.iter().map(|each| ms(*each)).collect())
}

/// The device's network capture as the agents meet it: one start or stop at a time, first come
/// first served. A start takes the next of `start_delays`; a stop takes `stop_delay`, and capture
/// reads as on until it is over.
struct SerialNetwork {
    inner: Arc<FakeNetworkHost>,
    turn: Arc<tokio::sync::Mutex<()>>,
    start_delays: Mutex<VecDeque<Duration>>,
    stop_delay: Duration,
}

impl SerialNetwork {
    fn new(start_delays: &[u64], stop_delay: u64) -> Arc<Self> {
        Arc::new(Self {
            inner: Arc::default(),
            turn: Arc::default(),
            start_delays: delays(start_delays),
            stop_delay: ms(stop_delay),
        })
    }

    async fn capturing(&self) -> bool {
        self.inner.status(PHONE).await.unwrap().is_capturing
    }
}

#[async_trait::async_trait]
impl NetworkHost for SerialNetwork {
    async fn status(&self, device_id: &str) -> NetworkResult<NetworkCaptureStatus> {
        self.inner.status(device_id).await
    }
    async fn start_capture_reporting(
        &self,
        device_id: &str,
    ) -> NetworkResult<(NetworkCaptureStatus, bool)> {
        let delay = self
            .start_delays
            .lock()
            .unwrap()
            .pop_front()
            .unwrap_or_default();
        let (inner, turn, id) = (self.inner.clone(), self.turn.clone(), device_id.to_owned());
        tokio::spawn(async move {
            let _turn = turn.lock().await;
            sleep(delay).await;
            inner.start_capture_reporting(&id).await
        })
        .await
        .unwrap()
    }
    async fn stop_capture(&self, device_id: &str) -> NetworkResult<()> {
        let (inner, turn, id) = (self.inner.clone(), self.turn.clone(), device_id.to_owned());
        let delay = self.stop_delay;
        tokio::spawn(async move {
            let _turn = turn.lock().await;
            sleep(delay).await;
            inner.stop_capture(&id).await
        })
        .await
        .unwrap()
    }
    async fn requests(&self, device_id: &str) -> NetworkResult<Vec<NetworkRequest>> {
        self.inner.requests(device_id).await
    }
    async fn body(&self, id: u64, part: NetworkBodyPart) -> NetworkResult<Option<NetworkBody>> {
        self.inner.body(id, part).await
    }
    async fn clear(&self, device_id: &str) -> NetworkResult<()> {
        self.inner.clear(device_id).await
    }
    async fn export_har(
        &self,
        device_id: &str,
        ids: Option<Vec<u64>>,
        file: &std::path::Path,
    ) -> NetworkResult<usize> {
        self.inner.export_har(device_id, ids, file).await
    }
    async fn curl_command(&self, request_id: u64) -> NetworkResult<String> {
        self.inner.curl_command(request_id).await
    }
}

/// A rolling frame buffer whose start takes the next of `start_delays`, and whose stop is at once.
/// Starts and stops are not taken in turn.
struct SlowBuffers {
    start_delays: Mutex<VecDeque<Duration>>,
    running: Arc<AtomicBool>,
}

impl SlowBuffers {
    fn new(start_delays: &[u64]) -> Arc<Self> {
        Arc::new(Self {
            start_delays: delays(start_delays),
            running: Arc::default(),
        })
    }

    fn running(&self) -> bool {
        self.running.load(Ordering::SeqCst)
    }
}

#[async_trait::async_trait]
impl RollingBufferHost for SlowBuffers {
    async fn buffer(&self, _: &str, call: &BufferCall) -> Result<BufferResult, String> {
        let running = self.running.clone();
        let (tool, delay) = (call.tool, self.start_delays.lock().unwrap().pop_front());
        tokio::spawn(async move {
            match tool {
                Tool::BufferStart => {
                    sleep(delay.unwrap_or_default()).await;
                    running.store(true, Ordering::SeqCst);
                }
                Tool::BufferStop => running.store(false, Ordering::SeqCst),
                _ => {}
            }
        })
        .await
        .unwrap();
        Ok(BufferResult {
            json: "{}".into(),
            jpeg: None,
        })
    }
}

/// A recording service whose start takes `delay` in a task of its own.
struct SlowRecorder {
    inner: Arc<FakeRecorder>,
    delay: Duration,
}

#[async_trait::async_trait]
impl tether_core::host::RecordingService for SlowRecorder {
    async fn start_recording(
        &self,
        device_id: &str,
        path: Option<std::path::PathBuf>,
    ) -> Result<tether_core::model::Recording, String> {
        let (inner, delay, id) = (self.inner.clone(), self.delay, device_id.to_owned());
        tokio::spawn(async move {
            sleep(delay).await;
            inner.start_recording(&id, path).await
        })
        .await
        .unwrap()
    }

    async fn stop_recording(&self, device_id: &str) -> Result<std::path::PathBuf, String> {
        self.inner.stop_recording(device_id).await
    }
}

/// Device holds whose reports take a while, as when the device sessions are busy.
struct SlowReports {
    inner: Arc<FakeDeviceHolds>,
    left_delay: Duration,
    stopped_delay: Duration,
}

#[async_trait::async_trait]
impl DeviceHolds for SlowReports {
    async fn agent_call(&self, device_id: &str) -> Result<(), String> {
        self.inner.agent_call(device_id).await
    }
    async fn release(&self, device_id: &str) -> bool {
        self.inner.release(device_id).await
    }
    async fn claim_work(self: Arc<Self>, device_id: &str) -> Result<Arc<dyn WorkPermit>, String> {
        let permit = self.inner.clone().claim_work(device_id).await?;
        Ok(Arc::new(SlowPermit(self, permit)))
    }
}

struct SlowPermit(Arc<SlowReports>, Arc<dyn WorkPermit>);

#[async_trait::async_trait]
impl WorkPermit for SlowPermit {
    async fn begin(&self) -> Option<Box<dyn AgentWork>> {
        Some(Box::new(SlowWork(self.0.clone(), self.1.begin().await?)))
    }
}

struct SlowWork(Arc<SlowReports>, Box<dyn AgentWork>);

#[async_trait::async_trait]
impl AgentWork for SlowWork {
    async fn finish(self: Box<Self>, change: WorkChange) -> bool {
        match &change {
            WorkChange::Started(_) => sleep(self.0.left_delay).await,
            WorkChange::Stopped(_) => sleep(self.0.stopped_delay).await,
            WorkChange::Unchanged => {}
        }
        self.1.finish(change).await
    }
}

/// The agents' device holds, with reports that take `left` and `stopped` ms.
fn holds(left: u64, stopped: u64) -> (Arc<FakeDeviceHolds>, Arc<dyn DeviceHolds>) {
    let fake = Arc::new(FakeDeviceHolds::default());
    let holds = Arc::new(SlowReports {
        inner: fake.clone(),
        left_delay: ms(left),
        stopped_delay: ms(stopped),
    });
    (fake, holds)
}

fn agents(
    holds: Arc<dyn DeviceHolds>,
    network: Option<Arc<SerialNetwork>>,
    buffers: Option<Arc<SlowBuffers>>,
    recorder: Option<Arc<SlowRecorder>>,
) -> Harness {
    let allow = vec![Some(tether_core::host::ApprovalDecision::AllowForSession); 4];
    let h = Harness::with(allow, move |t| {
        t.holds = Some(holds);
        t.network = network.map(|network| network as Arc<dyn NetworkHost>);
        t.rolling_buffer = buffers.map(|buffers| buffers as Arc<dyn RollingBufferHost>);
        t.recording =
            recorder.map(|recorder| recorder as Arc<dyn tether_core::host::RecordingService>);
    });
    h.session.keep_to_device_holds();
    h
}

/// Makes `tool` on the phone as the MCP connection does (`server/connection.rs`): cancelled
/// `after` that long, if given, and dropped a second after a cancel if it is not over by then.
/// Answers "ok: " and the answer's first line, or "err: " and the failure.
async fn call(h: &Harness, tool: &str, after: Option<u64>) -> String {
    call_with(h, tool, json!({}), after).await
}

async fn call_with(h: &Harness, tool: &str, arguments: Value, after: Option<u64>) -> String {
    let Value::Object(mut map) = arguments else {
        unreachable!()
    };
    map.insert("device".into(), PHONE.into());
    let token = CancellationToken::new();
    let session = &h.session;
    let made = with_cancellation(token.clone(), async move {
        let map: Map<String, Value> = map;
        session.call(tool, &map).await
    });
    tokio::pin!(made);
    let canceller = after.map(|after| {
        let token = token.clone();
        tokio::spawn(async move {
            sleep(ms(after)).await;
            token.cancel();
        })
    });
    let outcome = tokio::select! {
        outcome = &mut made => outcome,
        () = token.cancelled() => tokio::time::timeout(Duration::from_secs(1), &mut made)
            .await
            .unwrap_or(Err(ToolFailure::Cancelled)),
    };
    if let Some(canceller) = canceller {
        canceller.abort();
    }
    match outcome {
        Ok(output) => format!(
            "ok: {}",
            output.joined_text().lines().next().unwrap_or_default()
        ),
        Err(failure) => format!("err: {failure}"),
    }
}

/// Whether the agents' session keeps work of `work`'s kind after every report so far, in order.
/// A capture's stop names no capture, so kinds are compared, not ids.
fn kept(holds: &FakeDeviceHolds, work: &LeftRunning) -> bool {
    holds
        .running
        .lock()
        .unwrap()
        .iter()
        .filter(|(_, device, reported)| {
            device == PHONE && std::mem::discriminant(reported) == std::mem::discriminant(work)
        })
        .fold(false, |_, (event, ..)| *event == "left")
}

fn reports(holds: &FakeDeviceHolds) -> Vec<String> {
    let running = holds.running.lock().unwrap();
    running
        .iter()
        .map(|(event, _, work)| format!("{event} {work:?}"))
        .collect()
}

const CAPTURE: LeftRunning = LeftRunning::NetworkCapture { capture: None };
const BUFFER: LeftRunning = LeftRunning::RollingBuffer;
const STARTED: &str = "ok: Started network capture on Fake iPhone.";

/// The agent gives up on a slow network_start and asks again while the first start is still
/// under way. The retry is told capture runs, and it does, with the agents' session.
#[tokio::test]
async fn a_retry_during_a_cancelled_network_start_finds_the_capture_left_to_the_session() {
    let (fake, holds) = holds(0, 0);
    let network = SerialNetwork::new(&[300, 0], 0);
    let h = agents(holds, Some(network.clone()), None, None);

    let first = call(&h, "network_start", Some(50)).await;
    assert_eq!(first, "err: Cancelled.");
    sleep(ms(50)).await;
    let retry = call(&h, "network_start", None).await;
    assert_eq!(retry, STARTED);
    sleep(ms(300)).await;
    assert!(network.capturing().await, "{:?}", reports(&fake));
    assert!(kept(&fake, &CAPTURE), "{:?}", reports(&fake));
}

/// The shape of review 2's second probe: the agent asks again just after the cancelled start came
/// up, when a stop of it would be under way.
#[tokio::test]
async fn a_retry_just_after_a_cancelled_network_start_came_up_keeps_the_capture() {
    let (fake, holds) = holds(0, 0);
    let network = SerialNetwork::new(&[300, 0], 200);
    let h = agents(holds, Some(network.clone()), None, None);

    call(&h, "network_start", Some(50)).await;
    sleep(ms(300)).await;
    let retry = call(&h, "network_start", None).await;
    assert_eq!(retry, STARTED);
    sleep(ms(300)).await;
    assert!(network.capturing().await, "{:?}", reports(&fake));
    assert!(kept(&fake, &CAPTURE), "{:?}", reports(&fake));
}

/// The agent gives up on a slow network_stop and starts capture again while the stop is under
/// way. The stop is reported before the start that follows it, so the capture the start turns on
/// again stays the agents' session's.
#[tokio::test]
async fn a_network_start_during_an_agents_cancelled_stop_keeps_the_capture() {
    let (fake, holds) = holds(0, 100);
    let network = SerialNetwork::new(&[0, 0], 200);
    let h = agents(holds, Some(network.clone()), None, None);
    assert_eq!(call(&h, "network_start", None).await, STARTED);

    let stop = call(&h, "network_stop", Some(50)).await;
    assert_eq!(stop, "err: Cancelled.");
    let again = call(&h, "network_start", None).await;
    assert_eq!(again, STARTED);
    sleep(ms(400)).await;
    assert!(network.capturing().await, "{:?}", reports(&fake));
    assert!(kept(&fake, &CAPTURE), "{:?}", reports(&fake));
}

/// A network_stop the agent gives up on is still reported once capture is off: the agents'
/// session does not stop a capture someone else starts later.
#[tokio::test]
async fn an_agents_cancelled_network_stop_is_still_reported() {
    let (fake, holds) = holds(0, 0);
    let network = SerialNetwork::new(&[0], 200);
    let h = agents(holds, Some(network.clone()), None, None);
    assert_eq!(call(&h, "network_start", None).await, STARTED);

    call(&h, "network_stop", Some(50)).await;
    sleep(ms(400)).await;
    assert!(!network.capturing().await);
    assert!(!kept(&fake, &CAPTURE), "{:?}", reports(&fake));
}

/// The agent sends network_stop and network_start at once.
#[tokio::test]
async fn an_agents_network_stop_and_start_sent_at_once_keep_the_capture() {
    let (fake, holds) = holds(0, 100);
    let network = SerialNetwork::new(&[0, 0], 200);
    let h = agents(holds, Some(network.clone()), None, None);
    assert_eq!(call(&h, "network_start", None).await, STARTED);

    let (stop, start) = tokio::join!(
        call(&h, "network_stop", None),
        call(&h, "network_start", None)
    );
    assert!(stop.starts_with("ok: Stopped network capture"), "{stop}");
    assert_eq!(start, STARTED);
    sleep(ms(100)).await;
    assert!(network.capturing().await, "{:?}", reports(&fake));
    assert!(kept(&fake, &CAPTURE), "{:?}", reports(&fake));
}

/// Someone at the Mac stops a capture they started, and the agent starts capture while that stop
/// is under way: the agent's start turns capture on again, and it is the agents'.
#[tokio::test]
async fn an_agents_network_start_during_a_stop_at_the_mac_keeps_the_capture() {
    let (fake, holds) = holds(0, 0);
    let network = SerialNetwork::new(&[0, 0], 200);
    network.start_capture(PHONE).await.unwrap();
    let h = agents(holds, Some(network.clone()), None, None);

    let mac = network.clone();
    let stop = tokio::spawn(async move { mac.stop_capture(PHONE).await });
    sleep(ms(20)).await;
    let start = call(&h, "network_start", None).await;
    assert_eq!(start, STARTED);
    stop.await.unwrap().unwrap();
    assert!(network.capturing().await, "{:?}", reports(&fake));
    assert!(kept(&fake, &CAPTURE), "{:?}", reports(&fake));
}

/// A call dropped without a cancel, as when the connection goes away: what its start brings up is
/// the agents' session's.
#[tokio::test]
async fn a_dropped_network_start_leaves_the_capture_to_the_session() {
    let (fake, holds) = holds(0, 0);
    let network = SerialNetwork::new(&[300], 0);
    let h = agents(holds, Some(network.clone()), None, None);
    let map = match json!({"device": PHONE}) {
        Value::Object(map) => map,
        _ => unreachable!(),
    };
    let session = &h.session;
    let made = with_cancellation(CancellationToken::new(), async move {
        session.call("network_start", &map).await
    });
    assert!(tokio::time::timeout(ms(50), made).await.is_err());
    sleep(ms(400)).await;
    assert!(network.capturing().await);
    assert_eq!(
        reports(&fake),
        vec!["left NetworkCapture { capture: Some(1) }"]
    );
}

/// The agent gives up on a slow buffer_start, then sends buffer_stop and buffer_start at once.
/// The cancelled start, the stop and the new start happen in that order: the new start's buffer
/// runs, with the agents' session.
#[tokio::test]
async fn an_agents_buffer_stop_and_start_sent_at_once_after_a_cancelled_start_keep_the_buffer() {
    let (fake, holds) = holds(0, 0);
    let buffers = SlowBuffers::new(&[300, 0]);
    let h = agents(holds, None, Some(buffers.clone()), None);

    let first = call(&h, "buffer_start", Some(50)).await;
    assert_eq!(first, "err: Cancelled.");
    sleep(ms(50)).await;
    let (stop, start) = tokio::join!(
        call(&h, "buffer_stop", None),
        call(&h, "buffer_start", None)
    );
    assert!(stop.starts_with("ok:"), "{stop}");
    assert!(start.starts_with("ok:"), "{start}");
    sleep(ms(400)).await;
    assert!(buffers.running(), "{:?}", reports(&fake));
    assert!(kept(&fake, &BUFFER), "{:?}", reports(&fake));
}

/// The agent stops a buffer whose start it gave up on before that start is over, and the stop's
/// report is slow: the stop waits for the start, so the buffer is off and not the session's.
#[tokio::test(start_paused = true)]
async fn an_agents_buffer_stop_waits_for_the_cancelled_start_before_it() {
    let (fake, holds) = holds(0, 300);
    let buffers = SlowBuffers::new(&[300]);
    let h = agents(holds, None, Some(buffers.clone()), None);

    call(&h, "buffer_start", Some(50)).await;
    sleep(ms(50)).await;
    let stop = call(&h, "buffer_stop", None).await;
    assert!(stop.starts_with("ok:"), "{stop}");
    sleep(ms(500)).await;
    assert!(!buffers.running(), "{:?}", reports(&fake));
    assert!(!kept(&fake, &BUFFER), "{:?}", reports(&fake));
}

/// The agent stops a recording whose start it gave up on before that start is over, and the
/// start's report is slow: the stop waits for the start and finishes its movie, which then is not
/// the session's to stop.
#[tokio::test]
async fn an_agents_recording_stop_waits_for_the_cancelled_start_before_it() {
    let (fake, holds) = holds(200, 0);
    let inner = Arc::new(FakeRecorder::default());
    let recorder = Arc::new(SlowRecorder {
        inner: inner.clone(),
        delay: ms(300),
    });
    let h = agents(holds, None, None, Some(recorder));

    let movie = json!({"path": "/tmp/one.mov"});
    let start = call_with(&h, "start_recording", movie, Some(50)).await;
    assert_eq!(start, "err: Cancelled.");
    sleep(ms(50)).await;
    let stop = call(&h, "stop_recording", None).await;
    assert!(stop.contains("/tmp/one.mov"), "{stop}");
    sleep(ms(300)).await;
    assert!(inner.recording.lock().unwrap().is_none());
    let one = LeftRunning::Recording {
        path: "/tmp/one.mov".into(),
    };
    assert!(!kept(&fake, &one), "{:?}", reports(&fake));
}

/// The browser's session must account for work that was already dispatched before
/// a cancellation or timeout. The proxy can keep changing even if its caller goes away.
#[tokio::test(start_paused = true)]
async fn interrupted_browser_network_changes_keep_their_work_ticket_until_the_host_answers() {
    use tether_core::host::AgentClient;
    use tether_core::tools::remote::RemoteTools;
    for starting in [true, false] {
        for withdraw in [true, false] {
            let network = SerialNetwork::new(&[250], 250);
            if !starting {
                network.inner.start_capture(PHONE).await.unwrap();
            }
            let h = Harness::with(vec![], |t| t.network = Some(network.clone()));
            let tools = RemoteTools::new(h.host.clone()).with_network_capture(true);
            let cancel = CancellationToken::new();
            let tool = if starting {
                "network_start"
            } else {
                "network_stop"
            };
            let receipt = Arc::new(tether_core::tools::remote::RemoteWork::default());
            let call = tools.call_tracking(
                AgentClient::new("Person"),
                PHONE,
                tool,
                "{}",
                if withdraw { ms(1000) } else { ms(40) },
                cancel.clone(),
                receipt.clone(),
            );
            tokio::pin!(call);
            assert!(tokio::time::timeout(ms(10), &mut call).await.is_err());
            assert!(network.turn.try_lock().is_err(), "not yet dispatched");
            if withdraw {
                cancel.cancel();
            }
            assert!(
                tokio::time::timeout(ms(100), &mut call).await.is_err(),
                "{tool} returned its work ticket while the proxy was still changing, withdraw={withdraw}"
            );
            let answer = tokio::time::timeout(ms(500), call).await.unwrap();
            assert!(answer.is_err());
            assert_eq!(network.capturing().await, starting);
            assert_eq!(receipt.capture_id().is_some(), starting);
            assert_eq!(
                receipt.capture_id(),
                network.inner.status(PHONE).await.unwrap().capture_id
            );
        }
    }
}
