use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use futures_util::{SinkExt, StreamExt};
use serde_json::{Value, json};
use tether_core::tools::Tool;
use tether_core::tools::call::{ParsedCall, ToolCall};
use tether_hub_link::HubAddress;
use tether_hub_link::dial::{Dialer, HubStream};
use tether_hub_link::watch::{Activity, FRAME_LIMIT, FrameSize, socket_config};
use tokio::sync::mpsc;
use tokio::time::timeout;
use tokio_tungstenite::WebSocketStream;
use tokio_tungstenite::tungstenite::Message;

use super::format::{Action, Step};
use super::record;
use crate::{devices::Row, render};
use tether_core::flow::selector::Snapshot;

pub struct Config {
    dialer: Dialer,
    token: String,
    run: Option<String>,
    ci: bool,
}

pub(crate) fn watch_url(dialer: &Dialer, origin: Option<&str>, id: &str) -> Option<String> {
    let id = uuid::Uuid::parse_str(id).ok()?;
    let address = origin
        .and_then(|text| HubAddress::parse(text).ok())
        .filter(HubAddress::is_secure)
        .unwrap_or_else(|| dialer.address().clone());
    Some(format!("{}/watch#{id}", address.origin()))
}

impl Config {
    pub fn new(raw: &str, token: Option<&str>, run: Option<&str>, ci: bool) -> Option<Self> {
        let token = token.filter(|value| value.len() <= 4096)?;
        crate::remote_connect::authorization(token).ok()?;
        Some(Self {
            dialer: Dialer::for_fleet(HubAddress::parse(raw).ok()?).ok()?,
            token: token.into(),
            run: run.map(str::to_owned),
            ci,
        })
    }

    pub fn start(&self, slot: usize, device: &Row, parallel: bool) -> Option<Watch> {
        if !matches!(device.kind.as_str(), "simulator" | "emulator") {
            diagnostic!("live sharing is limited to virtual devices");
            return None;
        }
        let Some((watch, url)) = self.connect(slot) else {
            diagnostic!("could not open live sharing for device {}", slot + 1);
            return None;
        };
        if !self.ci {
            if !parallel {
                diagnostic!("watch this run: {url}");
            } else if record::label(&device.name) {
                diagnostic!("watch {}: {url}", device.name);
            } else {
                diagnostic!("watch device {}: {url}", slot + 1);
            }
        }
        Some(watch.for_platform(&device.platform))
    }

    pub(super) fn connect(&self, slot: usize) -> Option<(Watch, String)> {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .ok()?;
        let path = match &self.run {
            Some(run) => format!("/api/v1/runs/{run}/watch/{slot}"),
            None => "/api/v1/watch".into(),
        };
        let handshake = async {
            let mut socket = self
                .dialer
                .open_with_config(&path, &self.token, socket_config())
                .await
                .ok()?;
            let ready = socket.next().await?.ok()?;
            let fields: Value = serde_json::from_str(ready.to_text().ok()?).ok()?;
            let url = watch_url(
                &self.dialer,
                fields["origin"].as_str(),
                fields["id"].as_str()?,
            )?;
            let edge = fields["maxLongEdge"]
                .as_u64()
                .and_then(|edge| u32::try_from(edge).ok());
            Some((socket, url, FrameSize::negotiated(edge)))
        };
        let (socket, url, size) =
            runtime.block_on(async { timeout(Duration::from_secs(4), handshake).await.ok()? })?;
        let (sender, receiver) = mpsc::channel(8);
        let worker = std::thread::Builder::new()
            .spawn(move || {
                runtime.block_on(publish(socket, receiver));
            })
            .ok()?;
        Some((
            Watch {
                sender: Some(sender),
                worker: Some(worker),
                size,
                have: None,
                last: None,
                event: Value::Null,
            },
            url,
        ))
    }
}

async fn publish(mut socket: WebSocketStream<HubStream>, mut input: mpsc::Receiver<Message>) {
    let mut heartbeat = tokio::time::interval(Duration::from_secs(10));
    heartbeat.tick().await;
    loop {
        let message = tokio::select! {
            _ = heartbeat.tick() => Message::Ping(Default::default()),
            message = socket.next() => match message {
                Some(Ok(Message::Ping(_) | Message::Pong(_))) => continue,
                _ => break,
            },
            message = input.recv() => match message {
                Some(message) => message,
                None => {
                    let _ = timeout(Duration::from_secs(1), async {
                        socket.close(None).await.ok()?;
                        socket.next().await
                    }).await;
                    return;
                }
            },
        };
        if !matches!(
            timeout(Duration::from_secs(2), socket.send(message)).await,
            Ok(Ok(()))
        ) {
            break;
        }
    }
    diagnostic!("live sharing disconnected");
}

pub struct Watch {
    sender: Option<mpsc::Sender<Message>>,
    worker: Option<JoinHandle<()>>,
    size: FrameSize,
    have: Option<String>,
    last: Option<Instant>,
    event: Value,
}

pub(super) enum FrameResult {
    Sent,
    RetrySmaller,
}

impl Drop for Watch {
    fn drop(&mut self) {
        self.sender.take();
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
    }
}

pub(super) fn step_event(flow: usize, index: usize, step: &Step) -> Value {
    let mut event = json!({"flow":flow, "step":index+1, "action":step.name, "status":"running"});
    if let Action::Call {
        tool: Tool::TypeText,
        args,
        ..
    } = &step.action
    {
        event["characters"] = json!(args["text"].as_str().unwrap_or_default().chars().count());
    }
    event
}

pub(super) fn finish_event(event: &mut Value, step: &Step, passed: bool) {
    if let Action::Swipe(swipe) = &step.action
        && passed
    {
        event["point"] = json!(swipe.from);
        event["end"] = json!(swipe.to);
    }
    event["status"] = json!(if passed { "passed" } else { "failed" });
}

impl Watch {
    pub(super) fn for_platform(mut self, platform: &str) -> Self {
        self.size = self.size.for_platform(platform);
        self
    }

    pub fn connected(&self) -> bool {
        self.sender
            .as_ref()
            .is_some_and(|sender| !sender.is_closed())
    }

    pub fn frame_request(&self, force: bool) -> Option<Value> {
        let sender = self.sender.as_ref()?;
        if sender.is_closed()
            || sender.capacity() < 2
            || !force
                && self
                    .last
                    .is_some_and(|time| time.elapsed() < Duration::from_millis(180))
        {
            return None;
        }
        Some(Value::Object(self.size.request(self.have.as_deref())))
    }

    pub(super) fn frame(&mut self, result: &Value) -> Option<FrameResult> {
        self.last = Some(Instant::now());
        let fields: Value = serde_json::from_str(&render::texts(result).join("\n")).ok()?;
        let token = fields["frame"].as_str()?;
        if fields["unchanged"] == true && self.have.as_deref() == Some(token) {
            return Some(FrameResult::Sent);
        }
        let bytes = match record::screen(Some(result)) {
            Ok((bytes, _)) if self.size.accepts(&bytes) => bytes,
            Ok((bytes, _)) if bytes.len() > FRAME_LIMIT => return self.reduce_size(),
            Err("too-large") => return self.reduce_size(),
            _ => return None,
        };
        self.sender
            .as_ref()?
            .try_send(Message::Binary(bytes.into()))
            .ok()?;
        self.have = Some(token.into());
        Some(FrameResult::Sent)
    }

    fn reduce_size(&mut self) -> Option<FrameResult> {
        self.size = self.size.smaller()?;
        self.last = None;
        Some(FrameResult::RetrySmaller)
    }

    fn notify(&mut self) {
        let text = self.event.to_string();
        if let Some(sender) = &self.sender
            && (Activity::parse(&text).is_none() || sender.try_send(Message::text(text)).is_err())
        {
            self.sender.take();
            diagnostic!("live sharing stopped before all steps could be sent");
        }
    }

    pub fn begin(&mut self, flow: usize, index: usize, step: &Step) {
        self.event = step_event(flow + 1, index, step);
        self.notify();
    }

    pub fn scroll(&mut self, args: &Value) {
        if let Some(map) = args.as_object()
            && let Ok(parsed) = ParsedCall::parse(Tool::Scroll, map, std::path::Path::new("."))
            && let ToolCall::Scroll {
                direction,
                distance,
                ..
            } = parsed.call
        {
            let (from, to) = direction.stroke(1.0, 1.0, distance);
            self.event["point"] = json!([from.x, from.y]);
            self.event["end"] = json!([to.x, to.y]);
            self.notify();
        }
    }

    pub fn touch(&mut self, snapshot: &Snapshot, args: &Value) {
        let center = snapshot
            .elements
            .iter()
            .find(|element| args["ref"] == element.reference)
            .map(|element| [element.center.horizontal, element.center.vertical]);
        let point = center.or_else(|| Some([args["x"].as_f64()?, args["y"].as_f64()?]));
        if let Some([horizontal, vertical]) = point {
            self.event["point"] = json!([
                (horizontal / snapshot.screen.width).clamp(0.0, 1.0),
                (vertical / snapshot.screen.height).clamp(0.0, 1.0)
            ]);
            self.notify();
        }
    }

    pub fn finish(&mut self, step: &Step, passed: bool) {
        finish_event(&mut self.event, step, passed);
        self.notify();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use base64::{Engine, engine::general_purpose::STANDARD};

    fn frame(edge: u32, length: usize) -> Value {
        let mut png = b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR".to_vec();
        png.extend(300u32.to_be_bytes());
        png.extend(edge.to_be_bytes());
        png.resize(length - 12, 0);
        png.extend(b"\0\0\0\0IEND\xaeB`\x82");
        json!({"content":[
            {"type":"image", "data":STANDARD.encode(png)},
            {"type":"text", "text":json!({"frame":"new"}).to_string()}
        ]})
    }

    #[test]
    fn oversized_pictures_retry_at_most_twice_and_stay_small_after_success() {
        let (sender, mut receiver) = mpsc::channel(8);
        let mut watch = Watch {
            sender: Some(sender),
            worker: None,
            size: FrameSize::negotiated(Some(1280)),
            have: None,
            last: None,
            event: Value::Null,
        };
        for edge in [1280, 640] {
            assert_eq!(watch.frame_request(false).unwrap()["max_long_edge"], edge);
            assert!(matches!(
                watch.frame(&frame(edge, FRAME_LIMIT + 1)),
                Some(FrameResult::RetrySmaller)
            ));
            assert!(receiver.try_recv().is_err());
        }
        assert_eq!(watch.frame_request(false).unwrap()["max_long_edge"], 480);
        assert!(watch.frame(&frame(480, FRAME_LIMIT + 1)).is_none());
        assert!(watch.frame(&frame(481, 80)).is_none());
        assert!(matches!(
            watch.frame(&frame(480, 80)),
            Some(FrameResult::Sent)
        ));
        assert!(matches!(receiver.try_recv(), Ok(Message::Binary(_))));
        assert_eq!(
            watch.frame_request(true).unwrap(),
            json!({"max_long_edge":480,"have":"new"})
        );
        let same = json!({"content":[{"type":"text", "text":json!({"frame":"new","unchanged":true}).to_string()}]});
        assert!(matches!(watch.frame(&same), Some(FrameResult::Sent)));
        assert!(receiver.try_recv().is_err());
    }
}
