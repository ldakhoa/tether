//! The live screen of the worker's device for whoever holds it: the host's pictures as the
//! screen socket wants them, and touches through the same session.
use std::sync::Arc;

use async_trait::async_trait;
use tether_android_host::AndroidHost;
use tether_android_host::pictures::{self, Kind, Refusal, Shape, Sink, Stream};
use tether_core::device::DeviceSession;
use tether_core::model::TouchPoint;
use tether_core::orientation::DeviceOrientation;
use tether_core::tools::navigation::orientation_name;
use tether_device_agent::DeviceScreens;
use tether_hub_link::lease::screen::{Code, Codec, Feed, Format, Options, Pictures};

/// The screens of this machine's emulator.
pub struct Screens(pub Arc<AndroidHost>);

struct Socket {
    pictures: Arc<Pictures>,
    codec: Codec,
}

impl Sink for Socket {
    fn shape(&self, shape: Shape) {
        self.pictures.format(Format {
            codec: self.codec,
            width: shape.width,
            height: shape.height,
            point_width: shape.point_width,
            point_height: shape.point_height,
            scale: shape.scale,
            orientation: orientation_name(shape.orientation).to_owned(),
        });
    }

    fn turned(&self, orientation: DeviceOrientation) {
        self.pictures
            .orientation(orientation_name(orientation).to_owned());
    }

    fn picture(&self, key: bool, micros: u64, data: &[u8]) {
        self.pictures.picture(key, micros, data);
    }

    fn end(&self) {
        self.pictures.end(Code::ScreenLost);
    }
}

struct Running(Stream);

impl Feed for Running {
    fn keyframe(&self) {
        self.0.keyframe();
    }
}

#[async_trait]
impl DeviceScreens for Screens {
    async fn open(
        &self,
        device: String,
        options: Options,
        pictures: Arc<Pictures>,
    ) -> Result<Box<dyn Feed>, Code> {
        let session = self.0.session_now(&device).map_err(|_| Code::NotBooted)?;
        let (kind, codec) = match options.jpeg_fps {
            Some(fps) => (Kind::Jpeg { fps }, Codec::Jpeg),
            None => (Kind::H264, Codec::H264),
        };
        let sink = Arc::new(Socket { pictures, codec });
        match pictures::open(session, kind, sink).await {
            Ok(stream) => Ok(Box::new(Running(stream))),
            Err(Refusal::NoEncoder) => Err(Code::H264NotOffered),
            Err(Refusal::NoScreen) => Err(Code::ScreenLost),
        }
    }

    async fn send_touches(&self, device: &str, touches: &[TouchPoint]) -> Result<(), Code> {
        let session = self.0.session_now(device).map_err(|_| Code::NotBooted)?;
        (session.send_touches(touches).await).map_err(|_| Code::DeviceFailed)
    }
}
