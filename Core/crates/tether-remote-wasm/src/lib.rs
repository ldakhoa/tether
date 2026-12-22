//! `tether-remote` for the web: the client side of the remote-control protocol compiled to
//! WebAssembly, for the page Tether serves to browsers on the same Mac
//! (`Packages/TetherRemote/Web`). `Scripts/build-remote-core.sh` builds it, runs
//! `wasm-bindgen --target web` into the page's `src/pkg`, and builds the page with Vite.
//!
//! The page owns the WebSocket; this crate owns everything about the bytes, as the Swift
//! client's Rust core does on iOS: pairing and reconnecting, encryption, messages, and the
//! clock, feedback, geometry and decoder-configuration helpers. Messages and events cross as
//! plain objects (see [`js`] for their shapes), video and screenshots as `Uint8Array`s.
//!
//! Everything except the thin `#[wasm_bindgen]` layer in this file is ordinary Rust with native
//! tests ([`client`], [`js`], [`video`]).

pub mod client;
pub mod js;
pub mod video;

use serde::Serialize;
use serde_bytes::ByteBuf;
use tether_remote::KeyPair;
use tether_remote::connection::PairedHost;
use tether_remote::geometry;
use wasm_bindgen::prelude::*;

use crate::client::{Identity, WebClient};
use crate::js::{Orientation, micros};

fn to_js<T: Serialize + ?Sized>(value: &T) -> Result<JsValue, JsError> {
    // Plain objects rather than Maps; bytes as Uint8Array (serde_bytes does that).
    let serializer = serde_wasm_bindgen::Serializer::new().serialize_maps_as_objects(true);
    value
        .serialize(&serializer)
        .map_err(|error| JsError::new(&error.to_string()))
}

fn protocol_error(error: tether_remote::ProtocolError) -> JsError {
    JsError::new(&error.to_string())
}

fn orientation(name: &str) -> Result<tether_remote::Orientation, JsError> {
    Orientation::parse(name)
        .map(Into::into)
        .ok_or_else(|| JsError::new(&format!("unknown orientation {name:?}")))
}

fn identity(
    client_id: String,
    client_name: String,
    private_key: Vec<u8>,
    public_key: Vec<u8>,
) -> Identity {
    Identity {
        client_id,
        client_name,
        keys: KeyPair {
            private_key,
            public_key,
        },
    }
}

/// A new long-term identity: `{ clientId, privateKey, publicKey }` (X25519 keys, 32 bytes each).
#[wasm_bindgen(js_name = generateIdentity)]
pub fn generate_identity() -> Result<JsValue, JsError> {
    #[derive(Serialize)]
    #[serde(rename_all = "camelCase")]
    struct NewIdentity {
        client_id: String,
        private_key: ByteBuf,
        public_key: ByteBuf,
    }
    let keys = tether_remote::generate_keypair();
    to_js(&NewIdentity {
        client_id: tether_remote::crypto::random_id(),
        private_key: ByteBuf::from(keys.private_key),
        public_key: ByteBuf::from(keys.public_key),
    })
}

/// The short rendering of a public key the Mac shows next to a paired device, e.g. `7KQ2-M9XD-4TJA`.
#[wasm_bindgen]
pub fn fingerprint(public_key: &[u8]) -> String {
    tether_remote::fingerprint(public_key)
}

/// The digits of a typed pairing code.
#[wasm_bindgen(js_name = normalizeCode)]
pub fn normalize_code(input: &str) -> String {
    tether_remote::pairing::normalize_code(input)
}

/// The protocol version this build speaks.
#[wasm_bindgen(js_name = protocolVersion)]
pub fn protocol_version() -> u16 {
    tether_remote::PROTOCOL_VERSION
}

/// One connection to the host. Feed it every chunk the WebSocket delivers with `receive`, and
/// write whatever `takeOutgoing` returns after creating it and after every call.
#[wasm_bindgen]
pub struct Client {
    inner: WebClient,
}

#[wasm_bindgen]
impl Client {
    /// Starts pairing with the code Tether shows in Settings ▸ Remote.
    pub fn pair(
        client_id: String,
        client_name: String,
        private_key: Vec<u8>,
        public_key: Vec<u8>,
        code: &str,
    ) -> Result<Client, JsError> {
        let identity = identity(client_id, client_name, private_key, public_key);
        Ok(Client {
            inner: WebClient::pair(identity, code).map_err(protocol_error)?,
        })
    }

    /// Reconnects to a Mac paired earlier, whose id, name and public key were stored then.
    #[allow(clippy::too_many_arguments)]
    pub fn connect(
        client_id: String,
        client_name: String,
        private_key: Vec<u8>,
        public_key: Vec<u8>,
        host_id: String,
        host_name: String,
        host_public_key: Vec<u8>,
    ) -> Result<Client, JsError> {
        let identity = identity(client_id, client_name, private_key, public_key);
        let host = PairedHost {
            host_id,
            host_name,
            host_public_key,
        };
        Ok(Client {
            inner: WebClient::connect(identity, host).map_err(protocol_error)?,
        })
    }

    /// Feeds received bytes; returns the events they completed (see `js::Event`). `nowUs` is
    /// the page's clock in microseconds. Throws when the host broke the protocol; the
    /// connection is then over.
    pub fn receive(&mut self, bytes: &[u8], now_us: f64) -> Result<JsValue, JsError> {
        let events: Vec<js::Event> = self
            .inner
            .receive(bytes, micros(now_us))
            .map_err(protocol_error)?
            .into_iter()
            .map(Into::into)
            .collect();
        to_js(&events)
    }

    /// Seals a message (see `js::ClientMessage`) for the host. Throws before the session is up.
    pub fn send(&mut self, message: JsValue) -> Result<(), JsError> {
        let message: js::ClientMessage = serde_wasm_bindgen::from_value(message)
            .map_err(|error| JsError::new(&format!("not a client message: {error}")))?;
        self.inner.send(&message.into()).map_err(protocol_error)
    }

    /// Bytes to write to the WebSocket; empty when there is nothing to send.
    #[wasm_bindgen(js_name = takeOutgoing)]
    pub fn take_outgoing(&mut self) -> Vec<u8> {
        self.inner.take_outgoing()
    }

    #[wasm_bindgen(getter, js_name = isEstablished)]
    pub fn is_established(&self) -> bool {
        self.inner.is_established()
    }

    #[wasm_bindgen(getter, js_name = isClosed)]
    pub fn is_closed(&self) -> bool {
        self.inner.is_closed()
    }

    /// Sends a ping for the clock estimate. Call five times 100 ms apart once the session is
    /// up, then once a second (as the iOS app does).
    pub fn ping(&mut self, now_us: f64) -> Result<(), JsError> {
        self.inner.ping(micros(now_us)).map_err(protocol_error)
    }

    /// Sends every stream's feedback for the last interval. Call once a second.
    #[wasm_bindgen(js_name = sendFeedback)]
    pub fn send_feedback(&mut self) -> Result<(), JsError> {
        self.inner.send_feedback().map_err(protocol_error)
    }

    /// Reports a frame on screen: its `captureTimeUs`, its data's length, and the page's clock.
    #[wasm_bindgen(js_name = frameDisplayed)]
    pub fn frame_displayed(
        &mut self,
        stream_id: u32,
        capture_time_us: f64,
        size_bytes: u32,
        now_us: f64,
    ) {
        self.inner.frame_displayed(
            stream_id,
            micros(capture_time_us),
            size_bytes as usize,
            micros(now_us),
        );
    }

    /// Reports a frame that could not be shown. Asks the host for a keyframe once until one
    /// arrives; returns whether it asked. Skip frames until the next keyframe either way.
    #[wasm_bindgen(js_name = frameDropped)]
    pub fn frame_dropped(&mut self, stream_id: u32, size_bytes: u32) -> Result<bool, JsError> {
        self.inner
            .frame_dropped(stream_id, size_bytes as usize)
            .map_err(protocol_error)
    }

    /// Reports a decoded frame the page passed over for a newer one at the display's refresh,
    /// `sizeBytes` long. It leaves the backlog without counting as dropped and asks for no
    /// keyframe: skipping says nothing about the link.
    #[wasm_bindgen(js_name = frameSkipped)]
    pub fn frame_skipped(&mut self, stream_id: u32, size_bytes: u32) {
        self.inner.frame_skipped(stream_id, size_bytes as usize);
    }

    /// Reports frames the page threw away after handing them to its decoder (`count` of them,
    /// `sizeBytes` in all), e.g. when it resets the decoder to start again from a keyframe. They
    /// count as dropped and no longer as waiting; no keyframe is asked for.
    #[wasm_bindgen(js_name = framesDiscarded)]
    pub fn frames_discarded(&mut self, stream_id: u32, count: u32, size_bytes: u32) {
        self.inner
            .frames_discarded(stream_id, count, size_bytes as usize);
    }

    /// `{ fps, latencyMedianMs?, latencyP95Ms?, bitrateBps }` over the last second, or
    /// `undefined` for a stream that is not running.
    pub fn statistics(&mut self, stream_id: u32, now_us: f64) -> Result<JsValue, JsError> {
        match self.inner.statistics(stream_id, micros(now_us)) {
            Some(snapshot) => to_js(&js::FrameStatistics::from(snapshot)),
            None => Ok(JsValue::UNDEFINED),
        }
    }

    /// The last measured round trip in milliseconds, or `undefined` before the first pong.
    #[wasm_bindgen(js_name = roundTripMs)]
    pub fn round_trip_ms(&self) -> Option<f64> {
        self.inner.round_trip_us().map(|us| us as f64 / 1000.0)
    }

    /// A host timestamp (a frame's `captureTimeUs`) in the page's clock, in microseconds as
    /// `frameDisplayed` takes them, or `undefined` before the first pong.
    #[wasm_bindgen(js_name = hostToClientUs)]
    pub fn host_to_client_us(&self, host_us: f64) -> Option<f64> {
        self.inner
            .to_client_time(micros(host_us))
            .map(|us| us as f64)
    }
}

// MARK: - Geometry

/// The device's size as it looks now: the native (portrait) size, turned for landscape.
#[wasm_bindgen(js_name = uprightSize)]
pub fn upright_size(width: f64, height: f64, orientation_name: &str) -> Result<JsValue, JsError> {
    let size = geometry::upright_size(
        geometry::Size { width, height },
        orientation(orientation_name)?,
    );
    to_js(&js::Size {
        width: size.width,
        height: size.height,
    })
}

/// `{ x, y, width, height }`: where the upright picture of a device whose native size is
/// `nativeWidth`×`nativeHeight` sits, aspect-fitted, in a view of `viewWidth`×`viewHeight`.
#[wasm_bindgen(js_name = pictureFrame)]
pub fn picture_frame(
    native_width: f64,
    native_height: f64,
    orientation_name: &str,
    view_width: f64,
    view_height: f64,
) -> Result<JsValue, JsError> {
    let upright = geometry::upright_size(
        geometry::Size {
            width: native_width,
            height: native_height,
        },
        orientation(orientation_name)?,
    );
    let rect = geometry::aspect_fit(
        upright,
        geometry::Size {
            width: view_width,
            height: view_height,
        },
    );
    to_js(&js::Rect {
        x: rect.x,
        y: rect.y,
        width: rect.width,
        height: rect.height,
    })
}

/// A point in that view as normalised native coordinates `{ x, y }` (0…1 across the portrait
/// screen), for touches. Without `clamped`, a point beside the picture gives `undefined`; with
/// it, the point is pulled to the picture's edge, so a drag that leaves it keeps going.
#[wasm_bindgen(js_name = viewToNative)]
#[allow(clippy::too_many_arguments)]
pub fn view_to_native(
    x: f64,
    y: f64,
    view_width: f64,
    view_height: f64,
    native_width: f64,
    native_height: f64,
    orientation_name: &str,
    clamped: bool,
) -> Result<JsValue, JsError> {
    match map_view_point(
        geometry::Point { x, y },
        geometry::Size {
            width: view_width,
            height: view_height,
        },
        geometry::Size {
            width: native_width,
            height: native_height,
        },
        orientation(orientation_name)?,
        clamped,
    ) {
        Some(point) => to_js(&js::Point {
            x: point.x,
            y: point.y,
        }),
        None => Ok(JsValue::UNDEFINED),
    }
}

/// `MirrorGeometry.normalizedPoint` of the Swift client.
fn map_view_point(
    point: geometry::Point,
    view: geometry::Size,
    native: geometry::Size,
    orientation: tether_remote::Orientation,
    clamped: bool,
) -> Option<geometry::Point> {
    if native.width <= 0.0 || native.height <= 0.0 {
        return None;
    }
    if !clamped && !geometry::view_point_is_on_picture(point, view, native, orientation) {
        return None;
    }
    geometry::view_to_native(point, view, native, orientation)
}

/// Clockwise quarter turns that make the native picture upright.
#[wasm_bindgen(js_name = quarterTurns)]
pub fn quarter_turns(orientation_name: &str) -> Result<u8, JsError> {
    Ok(orientation(orientation_name)?.quarter_turns_to_upright())
}

/// The orientation after turning the device a quarter turn counter-clockwise.
#[wasm_bindgen(js_name = rotatedLeft)]
pub fn rotated_left(orientation_name: &str) -> Result<String, JsError> {
    let turned: Orientation = orientation(orientation_name)?.rotated_left().into();
    Ok(turned.name().to_owned())
}

/// The orientation after turning the device a quarter turn clockwise.
#[wasm_bindgen(js_name = rotatedRight)]
pub fn rotated_right(orientation_name: &str) -> Result<String, JsError> {
    let turned: Orientation = orientation(orientation_name)?.rotated_right().into();
    Ok(turned.name().to_owned())
}

// MARK: - Video

/// `{ codec, description, colorSpace? }` for `VideoDecoder.configure` from a keyframe's
/// `parameterSets` (an array of `Uint8Array`), or `undefined` when they hold no usable SPS and
/// PPS. `colorSpace` is the SPS's colour description, when it has one.
#[wasm_bindgen(js_name = decoderConfig)]
pub fn decoder_config(parameter_sets: JsValue) -> Result<JsValue, JsError> {
    let sets: Vec<ByteBuf> = serde_wasm_bindgen::from_value(parameter_sets)
        .map_err(|error| JsError::new(&format!("parameterSets: {error}")))?;
    let sets: Vec<Vec<u8>> = sets.into_iter().map(ByteBuf::into_vec).collect();
    match video::avc_decoder_config(&sets) {
        Some((codec, description)) => to_js(&js::DecoderConfig {
            codec,
            description: ByteBuf::from(description),
            color_space: video::parameter_sets_colour(&sets).map(|colour| js::ColorSpace {
                primaries: colour.primaries_name().map(str::to_owned),
                transfer: colour.transfer_name().map(str::to_owned),
                matrix: colour.matrix_name().map(str::to_owned),
                full_range: colour.full_range,
            }),
        }),
        None => Ok(JsValue::UNDEFINED),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn point(x: f64, y: f64) -> geometry::Point {
        geometry::Point { x, y }
    }

    #[test]
    fn view_points_follow_the_swift_client() {
        // A 100x200 device in a 300x300 view: the picture is 150x300 at x 75.
        let view = geometry::Size {
            width: 300.0,
            height: 300.0,
        };
        let native = geometry::Size {
            width: 100.0,
            height: 200.0,
        };
        let portrait = tether_remote::Orientation::Portrait;
        assert_eq!(
            map_view_point(point(150.0, 150.0), view, native, portrait, false),
            Some(point(0.5, 0.5))
        );
        // Beside the picture: nothing, unless clamped to its edge.
        assert_eq!(
            map_view_point(point(10.0, 150.0), view, native, portrait, false),
            None
        );
        assert_eq!(
            map_view_point(point(10.0, 150.0), view, native, portrait, true),
            Some(point(0.0, 0.5))
        );
        // No size yet.
        let none = geometry::Size {
            width: 0.0,
            height: 0.0,
        };
        assert_eq!(
            map_view_point(point(1.0, 1.0), view, none, portrait, true),
            None
        );
        // Landscape right: the upright picture's top-left is the native bottom-left.
        let wide = geometry::Size {
            width: 200.0,
            height: 100.0,
        };
        assert_eq!(
            map_view_point(
                point(0.0, 0.0),
                wide,
                native,
                tether_remote::Orientation::LandscapeRight,
                false
            ),
            Some(point(0.0, 1.0))
        );
    }
}
