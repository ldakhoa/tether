import CoreGraphics
import Foundation
import TetherCore
internal import TetherCoreFFI
import TetherRemoteHost

/// The live pictures and touches of this Mac's devices, for the program of whoever holds one over
/// the hub. The Rust core decides whether it may: here a device is shown, or touched, as asked.
final class DeviceScreensBridge: FfiDeviceScreens {
    private let server: RemoteControlServer
    /// The one the tools of a hold act on, so that both know the same fingers.
    private let registry: DeviceRegistry

    init(server: RemoteControlServer, registry: DeviceRegistry) {
        self.server = server
        self.registry = registry
    }

    func openScreen(device: String, jpegFps: UInt8?, sink: FfiScreenSink) -> any FfiScreenFeed {
        Feed(watch: server.watchScreen(
            of: DeviceID(device), in: registry, jpegFPS: jpegFps.map(Int.init), receiver: Receiver(sink: sink)
        ))
    }

    /// Not logged: where somebody touches a screen says what they do there.
    func sendTouches(device: String, touches: [FfiTouch]) async -> Bool {
        let points = touches.map { touch in
            TouchPoint(
                finger: Int(touch.finger), phase: Self.phase(touch.phase), location: CGPoint(x: touch.location.x, y: touch.location.y)
            )
        }
        do {
            // At once, as a person's touches in the browser, never paced like a tool's gesture.
            try await registry.session(for: DeviceID(device)).sendLiveTouches(points)
            return true
        } catch {
            return false
        }
    }

    private static func phase(_ phase: FfiTouchPhase) -> TouchPhase {
        switch phase {
        case .began: .began
        case .moved: .moved
        case .ended: .ended
        case .cancelled: .cancelled
        }
    }

    private final class Feed: FfiScreenFeed {
        private let watch: ScreenWatch

        init(watch: ScreenWatch) { self.watch = watch }

        func keyframe() { watch.requestKeyframe() }
        func stop() { watch.stop() }
    }

    private struct Receiver: ScreenReceiver {
        let sink: FfiScreenSink

        var queuedBytes: Int { Int(clamping: sink.queuedBytes()) }

        func format(_ format: ScreenFormat) {
            sink.format(format: FfiScreenFormat(
                width: UInt32(clamping: format.pixelWidth), height: UInt32(clamping: format.pixelHeight),
                pointWidth: format.pointSize.width, pointHeight: format.pointSize.height,
                scale: format.scale, orientation: DeviceScreensBridge.name(of: format.orientation)
            ))
        }

        func turned(to orientation: DeviceOrientation) {
            sink.orientation(orientation: DeviceScreensBridge.name(of: orientation))
        }

        func picture(_ data: Data, keyframe: Bool, micros: UInt64) {
            sink.picture(keyframe: keyframe, micros: micros, data: data)
        }

        func ended(_ ending: ScreenEnding) {
            switch ending {
            case .notBooted: sink.end(reason: .notBooted)
            case .watchingOff: sink.end(reason: .watchingOff)
            case .lost: sink.end(reason: .screenLost)
            }
        }
    }

    /// As the device tools name it.
    static func name(of orientation: DeviceOrientation) -> String {
        switch orientation {
        case .portrait: "portrait"
        case .landscapeLeft: "landscape_left"
        case .portraitUpsideDown: "portrait_upside_down"
        case .landscapeRight: "landscape_right"
        }
    }
}
