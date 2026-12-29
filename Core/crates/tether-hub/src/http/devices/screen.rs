//! `GET /api/v1/bookings/{id}/screen`: the live picture of a booked device for a program of
//! whoever holds it, and its touches, keys and other input back.
//!
//! The hub asks the hold's Mac to dial a circuit ([`tether_hub_link::lease::screen`]) and passes
//! whole messages between that circuit and the client's WebSocket. It reads none of them, keeps
//! none and logs none. What it does itself:
//!
//! * It lets in only who holds the device: the booking's token, or the secret the owner handed it
//!   over with when `screen` was allowed. Another token does not learn that the booking exists.
//! * It opens the socket only while the booking is attached, and one at a time.
//! * It ends the socket with the hold, however that ends: every hold has one relay, whose end
//!   cancels this one, and the hold is looked at again each second. After its last message
//!   nothing of the Mac is passed on.
//! * It ends a client that reads nothing, or answers no ping, for [`STALLED`]. The Mac hears every
//!   few seconds that the client is there, and lifts the fingers when it does not.

use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use futures_util::{Sink, SinkExt, Stream, StreamExt};
use tether_hub_link::lease::activity::Activity;
use tether_hub_link::lease::screen::frames::{self, Frame};
use tether_hub_link::lease::screen::{
    ALIVE_INTERVAL, Code as End, DEFAULT_JPEG_FPS, JPEG_FPS, MAX_TEXT, Options, STALLED,
    socket_config,
};
use tokio::io::{AsyncRead, AsyncWrite};
use tokio::sync::Mutex;
use tokio::time::Instant;
use tokio_tungstenite::tungstenite::{self, Message};
use tokio_util::sync::CancellationToken;

use super::*;
use crate::fleet::ChannelTarget;

/// What a client hears about its query.
const PARAMETERS: &str = "Send ?codec=h264, or ?codec=jpeg with fps from 1 to 15, or nothing.";
/// What a client hears before the booking is attached.
const NOT_ATTACHED: &str =
    "The booking is not attached. Attach first, and open its screen while that connection is open.";
const ALREADY_OPEN: &str = "The screen of this booking is open already. Close that socket first.";
const LAB_PHONE: &str = "The screen socket is not available on a lab phone.";
const POOL_FORBIDS: &str = "The hub's operator does not allow the screen socket on these devices. Ask them to add \"screen\" to the pool's allow list.";
const OWNER_FORBIDS: &str = "The booking's owner did not allow the screen socket. Ask them to hand the booking over again with \"screen\".";
/// What the owner hears while somebody else holds the device in their place.
const HANDED_OVER: &str =
    "The booking was handed over. Only whoever holds the device now can open its screen.";
const NOT_OFFERED: &str = "The Mac holding this device does not offer the screen socket. Its owner can turn it on with --fleet-agent-screen, on a current Tether version.";
const NOT_OFFERED_ON_LINUX: &str = "The Linux machine holding this device does not offer the screen socket. Its operator can turn it on with \"screen\" in limits.offer of the workers file, on a current Tether version.";
/// How long a request waits for a Mac that has not given the device out yet.
const GRANT_LIMIT: Duration = Duration::from_secs(5);
/// How long the hub's own last message may take to leave.
const FAREWELL_LIMIT: Duration = Duration::from_secs(1);

/// Where the screen of an attached booking is reached. Its relay puts it up.
pub(super) struct Doorway {
    pub(super) target: ChannelTarget,
    /// Cancelled when the relay ends.
    pub(super) cancel: CancellationToken,
    pub(super) activity: Activity,
    pub(super) lab: bool,
    pub(super) android: bool,
    /// A socket is opening or open.
    pub(super) open: AtomicBool,
}

/// Frees the booking's one place for a socket.
struct Place(Arc<Doorway>);

impl Drop for Place {
    fn drop(&mut self) {
        self.0.open.store(false, Ordering::SeqCst);
    }
}

/// What the query asks for: H.264 without one.
pub(super) fn options(query: Option<&str>) -> Result<Options, &'static str> {
    let mut codec = None;
    let mut fps = None;
    for pair in query
        .filter(|query| !query.is_empty())
        .into_iter()
        .flat_map(|query| query.split('&'))
    {
        let (name, value) = pair.split_once('=').ok_or(PARAMETERS)?;
        let given = match name {
            "codec" => &mut codec,
            "fps" => &mut fps,
            _ => return Err(PARAMETERS),
        };
        if given.replace(value).is_some() {
            return Err(PARAMETERS);
        }
    }
    let jpeg_fps = match (codec, fps) {
        (None | Some("h264"), None) => None,
        (Some("jpeg"), None) => Some(DEFAULT_JPEG_FPS),
        (Some("jpeg"), Some(fps)) => Some(
            fps.parse()
                .ok()
                .filter(|fps| JPEG_FPS.contains(fps))
                .ok_or(PARAMETERS)?,
        ),
        _ => return Err(PARAMETERS),
    };
    Ok(Options { jpeg_fps })
}

/// Opens the screen of the attached booking `m` for token `hash`, or for the `guest` in its place.
/// The caller made sure under the bookings' lock that the guest still stands for the owner.
pub(super) async fn open(
    shared: Arc<Shared>,
    m: Option<Arc<booking::Measurements>>,
    hash: String,
    guest: Option<booking::Guest>,
    options: Options,
    mut request: Request<Incoming>,
) -> Response<Body> {
    let no = |status, code, sentence| refuse(&shared, status, code, sentence, None);
    let Some(accept) = websocket_accept(request.headers()) else {
        return no(
            StatusCode::UPGRADE_REQUIRED,
            Code::UpgradeRequired,
            "Expected a WebSocket.",
        );
    };
    let forbidden = |sentence| no(StatusCode::FORBIDDEN, Code::Forbidden, sentence);
    let not_ready = || no(StatusCode::CONFLICT, Code::NotReady, NOT_ATTACHED);
    let Some(m) = m else {
        return not_ready();
    };
    if m.guest.is_some() && guest.is_none() {
        return forbidden(HANDED_OVER);
    }
    // The booking is attached a moment before its Mac gives the device out.
    let doorway = tokio::select! {
        doorway = timeout(GRANT_LIMIT, m.screen.wait()) => doorway,
        () = m.stop.cancelled() => return not_ready(),
    };
    let Ok(doorway) = doorway.cloned() else {
        return not_ready();
    };
    if doorway.lab {
        return forbidden(LAB_PHONE);
    }
    let target = &doorway.target;
    let over = || no(StatusCode::CONFLICT, Code::HoldEnded, "The hold ended.");
    if doorway.cancel.is_cancelled() || !shared.lease_current(target) {
        return over();
    }
    if !shared
        .lease_allowed(target, doorway.android)
        .contains(&Feature::Screen)
    {
        let offered = shared.lease_offered(&target.host, |feature| feature == Feature::Screen);
        return forbidden(if offered {
            POOL_FORBIDS
        } else if shared.is_without_a_mac(&target.host) {
            NOT_OFFERED_ON_LINUX
        } else {
            NOT_OFFERED
        });
    }
    if guest.is_some_and(|guest| !guest.allow.contains(&Feature::Screen)) {
        return forbidden(OWNER_FORBIDS);
    }
    if doorway.open.swap(true, Ordering::SeqCst) {
        return no(StatusCode::CONFLICT, Code::AlreadyAttached, ALREADY_OPEN);
    }
    let place = Place(doorway.clone());
    let upgrade = hyper::upgrade::on(&mut request);
    let permit = request.extensions().get::<ConnectionPermit>().cloned();
    let circuit = tokio::select! {
        biased;
        () = doorway.cancel.cancelled() => return over(),
        circuit = shared.open_lease_screen(target, options, doorway.cancel.clone()) => circuit,
    };
    let Ok(circuit) = circuit else {
        return no(
            StatusCode::GATEWAY_TIMEOUT,
            Code::GatewayTimeout,
            "The Mac did not open the screen. The last socket may still be closing; try again.",
        );
    };
    let hub = shared.clone();
    tokio::spawn(async move {
        let _place = place;
        let _permit = permit;
        let _mac_permit = circuit.permit;
        let host_cancel = hub.host_cancel(&doorway.target.host).unwrap_or_default();
        let Ok(Ok(upgraded)) = timeout(Duration::from_secs(5), upgrade).await else {
            return;
        };
        let client = WebSocketStream::from_raw_socket(
            TokioIo::new(upgraded),
            Role::Server,
            Some(socket_config()),
        )
        .await;
        let mac = WsByteStream::new(circuit.socket).heeding(doorway.activity.clone());
        // The relay of the hold ends this too. What it could learn late is looked at here.
        let held = async {
            while hub.lease_current(&doorway.target)
                && hub.allows_device_agent(&hash)
                && !m.stop.is_cancelled()
            {
                tokio::time::sleep(Duration::from_secs(1)).await;
            }
        };
        let over = async {
            tokio::select! {
                () = doorway.cancel.cancelled() => {}
                () = m.stop.cancelled() => {}
                () = host_cancel.cancelled() => {}
                () = held => {}
            }
        };
        pass(client, mac, over).await;
    });
    switching(accept)
}

/// Pass messages both ways until one side ends or `over` resolves, and say why to a client that
/// is still there.
pub(super) async fn pass<C, M>(client: C, mac: M, over: impl Future<Output = ()>)
where
    C: Stream<Item = tungstenite::Result<Message>> + Sink<Message, Error = tungstenite::Error>,
    M: AsyncRead + AsyncWrite,
{
    let (sink, mut source) = client.split();
    let sink = Mutex::new(Some(sink));
    let (mut from_mac, to_mac) = tokio::io::split(mac);
    let to_mac = Mutex::new(to_mac);
    let heard = std::sync::Mutex::new(Instant::now());
    let here = || heard.lock().is_ok_and(|heard| heard.elapsed() < STALLED);

    // Whatever the client asks for, the Mac answers. A Mac that takes no more holds the client
    // back here.
    let up = async {
        loop {
            let message = source.next().await;
            if let Ok(mut heard) = heard.lock() {
                *heard = Instant::now();
            }
            match message {
                Some(Ok(Message::Text(text))) => {
                    let frame = Frame::Text(text.as_bytes().to_vec());
                    if frames::send(&mut *to_mac.lock().await, &frame)
                        .await
                        .is_err()
                    {
                        return Some(End::ScreenLost);
                    }
                }
                Some(Ok(Message::Ping(_) | Message::Pong(_) | Message::Frame(_))) => {}
                Some(Ok(Message::Binary(_)) | Err(tungstenite::Error::Capacity(_))) => {
                    return Some(End::InvalidRequest);
                }
                Some(Ok(Message::Close(_)) | Err(_)) | None => return None,
            }
        }
    };
    let down = async {
        loop {
            let (message, last) = match frames::receive(&mut from_mac, MAX_TEXT, true).await {
                Ok(Frame::Text(text)) => (text_message(text), false),
                Ok(Frame::Last(text)) => (text_message(text), true),
                Ok(Frame::Picture(bytes)) => (Some(Message::Binary(bytes.into())), false),
                Ok(Frame::Alive) | Err(_) => (None, false),
            };
            let Some(message) = message else {
                return Some(End::ScreenLost);
            };
            if let Err(end) = write(&sink, message).await {
                return end;
            }
            if last {
                return None;
            }
        }
    };
    // The Mac hears of the client even while a large picture is on its way to it.
    let alive = async {
        while here() {
            if frames::send(&mut *to_mac.lock().await, &Frame::Alive)
                .await
                .is_err()
            {
                return Some(End::ScreenLost);
            }
            tokio::time::sleep(ALIVE_INTERVAL).await;
        }
        Some(End::Stalled)
    };
    let pings = async {
        loop {
            tokio::time::sleep(ALIVE_INTERVAL).await;
            if let Err(end) = write(&sink, Message::Ping(Default::default())).await {
                return end;
            }
        }
    };
    let end = tokio::select! {
        // The end of the hold comes before a picture that is ready too.
        biased;
        () = over => Some(End::HoldEnded),
        end = down => end,
        end = up => end,
        end = alive => end,
        end = pings => end,
    };
    // The Mac lifts the fingers as soon as its circuit closes.
    drop((from_mac, to_mac));
    // Sending a farewell or closing a socket with an unfinished write would
    // flush the rest of that message after the hold ended.
    let Some(mut sink) = sink.into_inner() else {
        return;
    };
    let _ = timeout(FAREWELL_LIMIT, async {
        if let Some(code) = end {
            let message = json!({ "type": "ended", "code": code, "message": code.sentence() });
            sink.send(Message::Text(message.to_string().into())).await?;
        }
        sink.close().await
    })
    .await;
}

/// Send `message` to a client that takes it in time. Otherwise says what the client is told, or
/// nothing when it is gone.
async fn write<S>(sink: &Mutex<Option<S>>, message: Message) -> Result<(), Option<End>>
where
    S: Sink<Message, Error = tungstenite::Error> + Unpin,
{
    let sent = async {
        // Put the writer back only after a complete send. Dropping this
        // future during a write also drops the writer and its pending bytes.
        let mut slot = sink.lock().await;
        let mut writer = slot.take()?;
        writer.send(message).await.ok()?;
        *slot = Some(writer);
        Some(())
    };
    match timeout(STALLED, sent).await {
        Ok(Some(())) => Ok(()),
        Ok(None) => Err(None),
        Err(_) => Err(Some(End::Stalled)),
    }
}

fn text_message(text: Vec<u8>) -> Option<Message> {
    String::from_utf8(text)
        .ok()
        .map(|text| Message::Text(text.into()))
}

#[cfg(test)]
mod tests;
