use std::io::Write;

use bytes::Bytes;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, UnixStream};
use tokio::sync::mpsc;

use super::*;
use crate::fake_adb::{FakeAdb, Reply};
use crate::grpc::ProtoWriter;
use crate::session::tests::{PROBE, parts};

/// Long enough for the busiest machine: a test that waits this long has failed.
const PATIENCE: Duration = Duration::from_secs(30);

#[derive(Debug, PartialEq)]
enum Seen {
    Shape(u32, u32, DeviceOrientation),
    Turned(DeviceOrientation),
    Picture(bool, Vec<u8>),
    End,
}

struct Recorder(mpsc::UnboundedSender<Seen>);

impl Sink for Recorder {
    fn shape(&self, shape: Shape) {
        assert_eq!((shape.point_width, shape.scale), (1080.0 / 2.75, 2.75));
        let _ = (self.0).send(Seen::Shape(shape.width, shape.height, shape.orientation));
    }

    fn turned(&self, orientation: DeviceOrientation) {
        let _ = self.0.send(Seen::Turned(orientation));
    }

    fn picture(&self, key: bool, _: u64, data: &[u8]) {
        let _ = self.0.send(Seen::Picture(key, data.to_vec()));
    }

    fn end(&self) {
        let _ = self.0.send(Seen::End);
    }
}

fn recorder() -> (Arc<dyn Sink>, mpsc::UnboundedReceiver<Seen>) {
    let (sender, seen) = mpsc::unbounded_channel();
    (Arc::new(Recorder(sender)), seen)
}

async fn next<T>(from: &mut mpsc::UnboundedReceiver<T>) -> T {
    (timeout(PATIENCE, from.recv()).await)
        .expect("it comes in time")
        .expect("the other side is there")
}

/// An emulator whose stream of screenshots is what the test sends.
async fn shots() -> (u16, mpsc::UnboundedSender<Vec<u8>>) {
    let listener = TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let (sender, mut shots) = mpsc::unbounded_channel::<Vec<u8>>();
    tokio::spawn(async move {
        let (socket, _) = listener.accept().await.unwrap();
        let mut connection = h2::server::handshake(socket).await.unwrap();
        let (request, mut respond) = connection.accept().await.unwrap().unwrap();
        assert!(request.uri().path().ends_with("/streamScreenshot"));
        let head = http::Response::builder().status(200).body(()).unwrap();
        let mut send = respond.send_response(head, false).unwrap();
        loop {
            tokio::select! {
                more = connection.accept() => if more.is_none() { return },
                Some(shot) = shots.recv() => {
                    let mut framed = vec![0];
                    framed.extend_from_slice(&(shot.len() as u32).to_be_bytes());
                    framed.extend_from_slice(&shot);
                    let _ = send.send_data(Bytes::from(framed), false);
                }
            }
        }
    });
    (port, sender)
}

/// A screenshot of `width` by `height`: its upper half `above`, its lower half `below`.
fn shot(width: u32, height: u32, rotation: u64, above: [u8; 4], below: [u8; 4]) -> Vec<u8> {
    let half = (width * height / 2) as usize;
    let mut pixels = above.repeat(half);
    pixels.extend(below.repeat(half));
    let mut writer = ProtoWriter::default();
    writer.message(1, |format| {
        format.varint(1, 1);
        format.message(2, |turned| turned.varint(1, rotation));
        format.varint(3, u64::from(width));
        format.varint(4, u64::from(height));
    });
    writer.bytes(4, &pixels);
    writer.data
}

const RED: [u8; 4] = [250, 0, 0, 255];
const BLUE: [u8; 4] = [0, 0, 250, 255];

fn picture(seen: Seen) -> image::RgbImage {
    let Seen::Picture(true, data) = seen else {
        panic!("a JPEG is a key picture: {seen:?}");
    };
    image::load_from_memory_with_format(&data, image::ImageFormat::Jpeg)
        .unwrap()
        .to_rgb8()
}

fn answers(command: &str) -> Reply {
    if command.starts_with("wm size;") {
        Reply::ok(PROBE)
    } else if command.contains("mCurrentRotation=") {
        Reply::ok("  mCurrentRotation=ROTATION_0")
    } else {
        Reply::ok("")
    }
}

async fn session(
    adb: &FakeAdb,
    grpc: Option<u16>,
    helper: bool,
) -> (Arc<AndroidSession>, impl Sized) {
    let mut dex = tempfile::NamedTempFile::new().unwrap();
    dex.write_all(b"dex").unwrap();
    let mut parts = parts(adb, grpc, None);
    parts.agent_dex = helper.then(|| dex.path().to_owned());
    (Arc::new(AndroidSession::open(parts).await.unwrap()), dex)
}

#[tokio::test]
async fn a_jpeg_stream_sends_what_changed_and_the_last_picture_when_asked() {
    let adb = FakeAdb::start(answers).await;
    let (port, shots) = shots().await;
    let (session, _dex) = session(&adb, Some(port), false).await;
    let (sink, mut seen) = recorder();
    let stream = open(session, Kind::Jpeg { fps: 15 }, sink).await.unwrap();
    // While the display shows nothing, the picture is empty.
    shots.send(shot(0, 0, 0, RED, RED)).unwrap();
    shots.send(shot(16, 32, 0, RED, BLUE)).unwrap();
    let portrait = DeviceOrientation::Portrait;
    assert_eq!(next(&mut seen).await, Seen::Shape(16, 32, portrait));
    let first = picture(next(&mut seen).await);
    assert_eq!(first.dimensions(), (16, 32));
    assert!(first.get_pixel(8, 4)[0] > 200 && first.get_pixel(8, 28)[2] > 200);
    // The same picture again is no news; the next one is.
    shots.send(shot(16, 32, 0, RED, BLUE)).unwrap();
    tokio::time::sleep(Duration::from_millis(300)).await;
    shots.send(shot(16, 32, 0, BLUE, RED)).unwrap();
    let changed = picture(next(&mut seen).await);
    assert!(changed.get_pixel(8, 4)[2] > 200);
    // Nothing changes any more, and still a viewer that lost a picture gets it.
    stream.keyframe();
    assert_eq!(picture(next(&mut seen).await), changed);
}

#[tokio::test]
async fn a_picture_the_emulator_turned_is_turned_back() {
    let adb = FakeAdb::start(answers).await;
    let (port, shots) = shots().await;
    let (session, _dex) = session(&adb, Some(port), false).await;
    let (sink, mut seen) = recorder();
    let _stream = open(session, Kind::Jpeg { fps: 5 }, sink).await.unwrap();
    // Turned a quarter clockwise by the emulator: what was on the left is above.
    shots.send(shot(32, 16, 1, RED, BLUE)).unwrap();
    let portrait = DeviceOrientation::Portrait;
    assert_eq!(next(&mut seen).await, Seen::Shape(16, 32, portrait));
    let back = picture(next(&mut seen).await);
    assert_eq!(back.dimensions(), (16, 32));
    assert!(back.get_pixel(2, 16)[0] > 200 && back.get_pixel(13, 16)[2] > 200);
}

#[tokio::test]
async fn the_stream_ends_with_the_lease_and_the_release_does_not_wait_for_it() {
    let adb = FakeAdb::start(answers).await;
    let (port, shots) = shots().await;
    let (session, _dex) = session(&adb, Some(port), false).await;
    let (sink, mut seen) = recorder();
    let _stream = open(session.clone(), Kind::Jpeg { fps: 15 }, sink)
        .await
        .unwrap();
    shots.send(shot(16, 32, 0, RED, BLUE)).unwrap();
    assert!(matches!(next(&mut seen).await, Seen::Shape(..)));
    assert!(matches!(next(&mut seen).await, Seen::Picture(..)));
    assert!(session.end(PATIENCE).await, "nothing was cut");
    while next(&mut seen).await != Seen::End {}
}

fn shape(width: u32, height: u32, turns: u32) -> Vec<u8> {
    let mut data = vec![b'S'];
    for number in [width, height, turns] {
        data.extend(number.to_be_bytes());
    }
    data
}

fn frame(key: u8, data: &[u8]) -> Vec<u8> {
    let mut message = vec![b'P', key];
    message.extend((data.len() as u32).to_be_bytes());
    message.extend(data);
    message
}

/// Opens an H.264 stream and speaks for the device's program until its first picture.
async fn encoding(
    session: Arc<AndroidSession>,
    programs: &mut mpsc::UnboundedReceiver<UnixStream>,
) -> (Stream, mpsc::UnboundedReceiver<Seen>, UnixStream) {
    let (sink, mut seen) = recorder();
    let (stream, program) = tokio::join!(open(session, Kind::H264, sink), async {
        let mut program = next(programs).await;
        program.write_all(&shape(576, 1280, 0)).await.unwrap();
        program.write_all(&frame(1, b"key")).await.unwrap();
        program
    });
    let portrait = DeviceOrientation::Portrait;
    assert_eq!(next(&mut seen).await, Seen::Shape(576, 1280, portrait));
    assert_eq!(next(&mut seen).await, Seen::Picture(true, b"key".to_vec()));
    (stream.unwrap(), seen, program)
}

#[tokio::test]
async fn h264_comes_from_the_program_on_the_device_until_the_viewer_goes() {
    let adb = FakeAdb::start(answers).await;
    let mut programs = adb.take("LiveScreen");
    let (session, _dex) = session(&adb, None, true).await;
    let (stream, mut seen, mut program) = encoding(session, &mut programs).await;
    // Turned: the picture keeps its shape, and the turn is told before it.
    program.write_all(&shape(576, 1280, 1)).await.unwrap();
    program.write_all(&frame(1, b"turned")).await.unwrap();
    program.write_all(&frame(0, b"next")).await.unwrap();
    let turned = crate::parse::orientation(1);
    assert_eq!(next(&mut seen).await, Seen::Turned(turned));
    assert_eq!(
        next(&mut seen).await,
        Seen::Picture(true, b"turned".to_vec())
    );
    assert_eq!(
        next(&mut seen).await,
        Seen::Picture(false, b"next".to_vec())
    );
    stream.keyframe();
    let wish = timeout(PATIENCE, program.read_u8()).await.unwrap();
    assert_eq!(wish.unwrap(), b'K');
    // The end of its input is what ends the program.
    drop(stream);
    let end = timeout(PATIENCE, program.read_u8()).await.unwrap();
    assert!(end.is_err());
}

#[tokio::test]
async fn h264_goes_on_after_the_program_broke_off_or_sent_nonsense() {
    let adb = FakeAdb::start(answers).await;
    let mut programs = adb.take("LiveScreen");
    let (session, _dex) = session(&adb, None, true).await;
    let (_stream, mut seen, mut program) = encoding(session.clone(), &mut programs).await;
    for nonsense in [
        [&b"P\x01"[..], &u32::MAX.to_be_bytes()].concat(),
        shape(576, 1280, 4),
        shape(u32::MAX, 1, 0),
        b"?".to_vec(),
        Vec::new(),
    ] {
        program.write_all(&nonsense).await.unwrap();
        program.shutdown().await.unwrap();
        program = next(&mut programs).await;
        program.write_all(&shape(576, 1280, 0)).await.unwrap();
        program.write_all(&frame(1, b"again")).await.unwrap();
        assert_eq!(
            next(&mut seen).await,
            Seen::Picture(true, b"again".to_vec())
        );
    }
    assert!(session.end(PATIENCE).await, "nothing was cut");
    assert_eq!(next(&mut seen).await, Seen::End);
}

#[tokio::test]
async fn a_device_that_cannot_encode_says_so() {
    let adb = FakeAdb::start(answers).await;
    let mut programs = adb.take("LiveScreen");
    let no_encoder = Some(Refusal::NoEncoder);
    // No program for the device on this machine: it is not even asked.
    let (without, _dex) = session(&adb, None, false).await;
    let refused = open(without, Kind::H264, recorder().0).await;
    assert_eq!(refused.err(), no_encoder);
    assert!(!adb.saw("LiveScreen"));
    let (session, _dex) = session(&adb, None, true).await;
    // The program finds no encoder.
    let (refused, ()) = tokio::join!(open(session.clone(), Kind::H264, recorder().0), async {
        next(&mut programs).await.write_all(b"N").await.unwrap();
    });
    assert_eq!(refused.err(), no_encoder);
    // It ends without a picture, and again.
    let (refused, ()) = tokio::join!(open(session.clone(), Kind::H264, recorder().0), async {
        drop(next(&mut programs).await);
        drop(next(&mut programs).await);
    });
    assert_eq!(refused.err(), no_encoder);
    let refused = open(session, Kind::Jpeg { fps: 5 }, recorder().0).await;
    assert_eq!(refused.err(), Some(Refusal::NoScreen));
}

#[test]
fn a_still_screen_outlives_one_break_of_its_source() {
    let start = Instant::now();
    let after = |seconds| start + Duration::from_secs(seconds);
    let mut patience = Patience::default();
    // An hour without a change, then the connection broke, and the next tries fail.
    assert!(patience.lasts(start, after(3600), false));
    assert!(patience.lasts(after(3601), after(3601), false));
    assert!(patience.lasts(after(3614), after(3615), false));
    assert!(!patience.lasts(after(3616), after(3616), false));

    // A picture in between, or a source that ran on, starts the count again.
    let mut patience = Patience::default();
    assert!(patience.lasts(start, after(1), false));
    assert!(patience.lasts(after(14), after(17), true));
    assert!(patience.lasts(after(30), after(31), false));
    assert!(patience.lasts(after(32), after(90), false));
}
