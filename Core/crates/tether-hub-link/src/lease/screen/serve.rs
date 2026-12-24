//! One socket of a hold's screen, from its hello to the last lifted finger.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use serde_json::{Value, json};
use tokio::io::{AsyncRead, AsyncWrite, AsyncWriteExt};
use tokio::sync::mpsc;
use tokio::time::timeout;
use tokio_util::sync::CancellationToken;

use super::frames::{self, Frame};
use super::input::{Given, Input};
use super::pictures::{Next, Pictures};
use super::{
    Code, Codec, Feed, Format, MAX_INPUT, OPEN_LIMIT, Options, QUEUED_INPUT, STALLED, Screen,
    VERSION,
};
use crate::agent::Reply;
use crate::lease::scope::Io;
use crate::lease::turn::Guard;

/// The longest a step that is no touch may take, as for a tool of the hold.
const STEP_LIMIT: Duration = Duration::from_secs(180);
/// How long the last message may take to leave.
const FAREWELL_LIMIT: Duration = Duration::from_secs(1);
/// The pauses between tries to lift the fingers. The last one repeats.
const LIFT_PAUSES: [Duration; 5] = [
    Duration::ZERO,
    Duration::from_millis(100),
    Duration::from_millis(300),
    Duration::from_secs(1),
    Duration::from_secs(3),
];

/// Why a message was not done.
struct Refusal {
    code: Code,
    message: String,
}

impl From<Code> for Refusal {
    fn from(code: Code) -> Self {
        Self {
            code,
            message: code.sentence().into(),
        }
    }
}

fn described(kind: &str, format: &Format) -> Value {
    let mut message = serde_json::to_value(format).unwrap_or_default();
    message["type"] = kind.into();
    message
}

fn text(message: &Value) -> Frame {
    Frame::Text(message.to_string().into_bytes())
}

pub(super) async fn serve(screen: &Screen, socket: Box<dyn Io>, options: Options) {
    let (mut reader, mut writer) = tokio::io::split(socket);
    let codec = match options.jpeg_fps {
        Some(_) => Codec::Jpeg,
        None => Codec::H264,
    };
    let pictures = Arc::new(Pictures::new(codec));
    let opened = tokio::select! {
        biased;
        () = screen.cancel.cancelled() => Err(Code::HoldEnded),
        opened = timeout(OPEN_LIMIT, open(screen, options, &pictures)) => {
            opened.unwrap_or(Err(Code::ScreenLost))
        }
    };
    let (feed, format) = match opened {
        Ok(opened) => opened,
        Err(code) => return farewell(&mut writer, code).await,
    };
    let hello = async {
        let mut hello = described("hello", &format);
        hello["version"] = VERSION.into();
        let inputs = screen.device.inputs().await;
        hello["features"] = json!(inputs.features);
        hello["fingers"] = json!(inputs.fingers);
        frames::send(&mut writer, &text(&hello)).await
    };
    let greeted = tokio::select! {
        biased;
        () = screen.cancel.cancelled() => return,
        greeted = timeout(STALLED, hello) => greeted,
    };
    if !matches!(greeted, Ok(Ok(()))) {
        return;
    }

    let ended = CancellationToken::new();
    let (given, work) = mpsc::channel(QUEUED_INPUT);
    let (answers, answered) = mpsc::channel(QUEUED_INPUT);
    let socket = async {
        // The rest of a message that was cut off would be read as part of the next one.
        let cut_off = AtomicBool::new(false);
        let code = tokio::select! {
            biased;
            () = screen.cancel.cancelled() => Some(Code::HoldEnded),
            () = read(&mut reader, given) => None,
            code = write(&mut writer, answered, &pictures, feed.as_ref(), &cut_off) => code,
        };
        ended.cancel();
        drop(feed);
        if let Some(code) = code
            && !cut_off.load(Ordering::Relaxed)
        {
            farewell(&mut writer, code).await;
        }
    };
    // Whatever ends the socket, a step on its way is finished and the fingers are lifted.
    tokio::join!(socket, work_off(screen, work, answers, &pictures, &ended));
}

async fn open(
    screen: &Screen,
    options: Options,
    pictures: &Arc<Pictures>,
) -> Result<(Box<dyn Feed>, Format), Code> {
    let feed = screen.device.open(options, pictures.clone()).await?;
    loop {
        match pictures.next().await {
            Next::Format(format) => return Ok((feed, format)),
            Next::Ended(code) => return Err(code),
            // Nothing can be shown before the format, which says how the device is turned.
            Next::Orientation(_) | Next::Picture(_) | Next::Keyframe => {}
        }
    }
}

async fn farewell(writer: &mut (impl AsyncWrite + Unpin), code: Code) {
    let message = json!({ "type": "ended", "code": code, "message": code.sentence() });
    let last = Frame::Last(message.to_string().into_bytes());
    let _ = timeout(FAREWELL_LIMIT, async {
        frames::send(writer, &last).await?;
        writer.shutdown().await
    })
    .await;
}

/// Hand each message on, until the client or the hub is gone. While the queue is full nothing is
/// read, which holds the sender back.
async fn read(reader: &mut (impl AsyncRead + Unpin), given: mpsc::Sender<Given>) {
    let mut last = None;
    loop {
        let message = match timeout(STALLED, frames::receive(reader, MAX_INPUT, false)).await {
            Ok(Ok(Frame::Text(message))) => message,
            Ok(Ok(Frame::Alive)) => continue,
            _ => return,
        };
        if given.send(Given::read(&message, &mut last)).await.is_err() {
            return;
        }
    }
}

/// Send answers and pictures, answers first. Returns when nothing more can be sent, with what the
/// client is told.
async fn write(
    writer: &mut (impl AsyncWrite + Unpin),
    mut answers: mpsc::Receiver<Value>,
    pictures: &Pictures,
    feed: &dyn Feed,
    cut_off: &AtomicBool,
) -> Option<Code> {
    loop {
        let frame = tokio::select! {
            biased;
            Some(answer) = answers.recv() => text(&answer),
            next = pictures.next() => match next {
                Next::Format(format) => text(&described("format", &format)),
                Next::Orientation(orientation) => {
                    text(&json!({ "type": "orientation", "orientation": orientation }))
                }
                Next::Picture(bytes) => Frame::Picture(bytes),
                Next::Keyframe => {
                    feed.keyframe();
                    continue;
                }
                Next::Ended(code) => return Some(code),
            },
        };
        cut_off.store(true, Ordering::Relaxed);
        match timeout(STALLED, frames::send(writer, &frame)).await {
            Ok(Ok(())) => cut_off.store(false, Ordering::Relaxed),
            Ok(Err(_)) => return None,
            Err(_) => return Some(Code::Stalled),
        }
    }
}

/// Do one message after the other, and lift the fingers at the end.
async fn work_off(
    screen: &Screen,
    mut given: mpsc::Receiver<Given>,
    answers: mpsc::Sender<Value>,
    pictures: &Pictures,
    ended: &CancellationToken,
) {
    // Held while a finger is down.
    let mut turn = None;
    let mut waiting = None;
    loop {
        let next = match waiting.take() {
            Some(next) => Some(next),
            None => tokio::select! {
                biased;
                () = ended.cancelled() => None,
                next = given.recv() => next,
            },
        };
        // What waited when the socket ended is not done.
        let Some(next) = next.filter(|_| !ended.is_cancelled()) else {
            break;
        };
        let (seqs, result) = match next {
            Given::Refuse { seq, code } => (vec![seq], Err(code.into())),
            Given::Do { seq, mut input } => {
                let mut seqs = vec![Some(seq)];
                waiting = join_moves(&mut input, &mut seqs, &mut given);
                (seqs, step(screen, input, &mut turn, pictures).await)
            }
        };
        for seq in seqs {
            let answer = match &result {
                Ok(()) => json!({ "type": "accepted", "seq": seq }),
                Err(Refusal { code, message }) => {
                    json!({ "type": "refused", "seq": seq, "code": code, "message": message })
                }
            };
            tokio::select! {
                biased;
                () = ended.cancelled() => {}
                _ = answers.send(answer) => {}
            }
        }
    }
    if turn.is_none() {
        return;
    }
    // The turn is given back once no finger is down. When the hold is over the device's sessions
    // lift them before they give the device to anyone else, so that is not waited for here.
    let last = LIFT_PAUSES[LIFT_PAUSES.len() - 1];
    for pause in LIFT_PAUSES.into_iter().chain(std::iter::repeat(last)) {
        tokio::time::sleep(pause).await;
        if screen.device.lift().await || screen.cancel.is_cancelled() {
            return;
        }
    }
}

/// Join the moves of the same fingers that wait behind `input` into it. Returns the first message
/// that is something else.
fn join_moves(
    input: &mut Input,
    seqs: &mut Vec<Option<u64>>,
    given: &mut mpsc::Receiver<Given>,
) -> Option<Given> {
    let fingers = input.moves()?;
    while let Ok(next) = given.try_recv() {
        match next {
            Given::Do { seq, input: later } if later.moves().as_ref() == Some(&fingers) => {
                seqs.push(Some(seq));
                *input = later;
            }
            other => return Some(other),
        }
    }
    None
}

async fn step(
    screen: &Screen,
    input: Input,
    turn: &mut Option<Guard>,
    pictures: &Pictures,
) -> Result<(), Refusal> {
    match input {
        Input::Keyframe {} => {
            pictures.ask_keyframe();
            return Ok(());
        }
        Input::Touch { touches } => {
            if turn.is_none() {
                *turn = Some(screen.turn.input().ok_or(Code::Busy)?);
            }
            let touched = screen.device.touch(&touches).await;
            if !touched.down {
                *turn = None;
            }
            touched.result?;
        }
        input => {
            if turn.is_some() {
                return Err(Code::FingerDown.into());
            }
            let _turn = screen.turn.input().ok_or(Code::Busy)?;
            let request = input.request().ok_or(Code::InvalidRequest)?;
            if request.operation().is_none() {
                return Err(Code::InvalidRequest.into());
            }
            let cancel = screen.cancel.child_token();
            let call = screen.agent.call(request, cancel.clone());
            tokio::pin!(call);
            let reply = tokio::select! {
                reply = &mut call => reply,
                // The tool is waited for: it may still be on the device.
                () = tokio::time::sleep(STEP_LIMIT) => {
                    cancel.cancel();
                    call.await
                }
            };
            if let Reply::Failed { message } = reply {
                return Err(Refusal {
                    code: Code::ActionFailed,
                    message,
                });
            }
        }
    }
    screen.activity.touch();
    Ok(())
}
