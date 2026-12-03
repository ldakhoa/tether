import Foundation
import TetherCore

/// Typed calls into the emulator's `android.emulation.control.EmulatorController` gRPC service
/// (the SDK ships its definition as `emulator/lib/emulator_controller.proto`).
struct EmulatorController: Sendable {
    let client: GRPCClient

    enum ImageFormat: Int, Sendable {
        case png = 0
        case rgba8888 = 1
        case rgb888 = 2
    }

    /// One `Image` message.
    struct Image: Sendable {
        var format: ImageFormat
        var width: Int
        var height: Int
        /// Coarse orientation of the device, as the emulator derives it: 0 portrait, 1 landscape
        /// (a quarter turn), 2 reverse portrait, 3 reverse landscape.
        var rotation: Int
        var pixels: Data
        var sequence: UInt32
        var timestampMicroseconds: UInt64

        init(_ data: Data) {
            let format = ProtoReader.bytes(data, field: 1) ?? Data()
            self.format = ImageFormat(rawValue: Int(ProtoReader.varint(format, field: 1) ?? 0)) ?? .png
            rotation = Int(ProtoReader.bytes(format, field: 2).flatMap { ProtoReader.varint($0, field: 1) } ?? 0)
            width = Int(ProtoReader.varint(format, field: 3) ?? ProtoReader.varint(data, field: 2) ?? 0)
            height = Int(ProtoReader.varint(format, field: 4) ?? ProtoReader.varint(data, field: 3) ?? 0)
            pixels = ProtoReader.bytes(data, field: 4) ?? Data()
            sequence = UInt32(ProtoReader.varint(data, field: 5) ?? 0)
            timestampMicroseconds = ProtoReader.varint(data, field: 6) ?? 0
        }
    }

    struct Status: Sendable {
        var version: String
        var booted: Bool
        var hardware: [String: String]
    }

    static func imageFormatRequest(_ format: ImageFormat) -> Data {
        var writer = ProtoWriter()
        writer.varint(1, UInt64(format.rawValue))
        return writer.data
    }

    func status() async throws -> Status {
        let data = try await client.unary("getStatus")
        var hardware: [String: String] = [:]
        if let list = ProtoReader.bytes(data, field: 5) {
            for (field, value) in ProtoReader.fields(list) where field == 1 {
                if case .bytes(let entry) = value, let key = ProtoReader.string(entry, field: 1) {
                    hardware[key] = ProtoReader.string(entry, field: 2) ?? ""
                }
            }
        }
        return Status(
            version: ProtoReader.string(data, field: 1) ?? "",
            booted: (ProtoReader.varint(data, field: 3) ?? 0) != 0,
            hardware: hardware)
    }

    // `getScreenshot` is left out on purpose: on emulator 30.9 without a window it crashed the
    // emulator. Screenshots come from the stream's newest frame instead.

    /// One finger of a touch event, in framebuffer pixels of the native orientation.
    struct Touch: Sendable {
        var x: Int
        var y: Int
        /// Any non-negative number that stays the same for one finger while it is down.
        var identifier: Int
        /// Zero lifts the finger.
        var pressure: Int
    }

    func sendTouches(_ touches: [Touch]) async throws {
        var writer = ProtoWriter()
        for touch in touches {
            writer.message(1) { message in
                message.int(1, touch.x)
                message.int(2, touch.y)
                message.int(3, touch.identifier)
                message.int(4, touch.pressure)
                if touch.pressure > 0 { message.int(5, 10) }
                message.varint(7, 1)  // NEVER_EXPIRE: every finger is lifted explicitly.
            }
        }
        _ = try await client.unary("sendTouch", writer.data)
    }

    enum KeyEventType: UInt64, Sendable {
        case down = 0
        case up = 1
        case press = 2
    }

    /// A key by its USB HID usage (page 7), as `HIDKey` holds it.
    func sendKey(usage: UInt16, _ type: KeyEventType) async throws {
        var writer = ProtoWriter()
        writer.varint(1, 0)  // Usb
        writer.varint(2, type.rawValue)
        writer.int(3, 0x07_0000 | Int(usage))
        _ = try await client.unary("sendKey", writer.data)
    }

    /// A key by its W3C name: "GoHome", "GoBack", "AppSwitch", "Power", "AudioVolumeUp"…
    func sendKey(named key: String, _ type: KeyEventType = .press) async throws {
        var writer = ProtoWriter()
        writer.varint(2, type.rawValue)
        writer.string(4, key)
        _ = try await client.unary("sendKey", writer.data)
    }

    /// A key by its Linux evdev code.
    func sendKey(evdev code: Int, _ type: KeyEventType = .press) async throws {
        var writer = ProtoWriter()
        writer.varint(1, 1)  // Evdev
        writer.varint(2, type.rawValue)
        writer.int(3, code)
        _ = try await client.unary("sendKey", writer.data)
    }

    /// Types text; the emulator turns each printable ASCII character into key presses.
    func sendText(_ text: String) async throws {
        var writer = ProtoWriter()
        writer.varint(2, KeyEventType.press.rawValue)
        writer.string(5, text)
        _ = try await client.unary("sendKey", writer.data)
    }

    /// The emulated GPS receiver's position (`GpsState`). `passiveUpdate` is false so that an
    /// emulator with a window does not put back its own Location screen's fix every second.
    func setGPS(latitude: Double, longitude: Double, altitude: Double = 0, speed: Double = 0, bearing: Double = 0) async throws {
        var writer = ProtoWriter()
        writer.bool(1, false)
        writer.double(2, latitude)
        writer.double(3, longitude)
        writer.double(4, speed)
        writer.double(5, bearing)
        writer.double(6, altitude)
        writer.int(7, 4)
        _ = try await client.unary("setGps", writer.data)
    }

    func gps() async throws -> (latitude: Double, longitude: Double) {
        let data = try await client.unary("getGps")
        return (ProtoReader.double(data, field: 2) ?? 0, ProtoReader.double(data, field: 3) ?? 0)
    }

    /// Turns the virtual device: angles in degrees around x, y and z.
    func setRotation(x: Float, y: Float, z: Float) async throws {
        var writer = ProtoWriter()
        writer.varint(1, 1)  // ROTATION
        writer.message(3) { $0.floats(1, [x, y, z]) }
        _ = try await client.unary("setPhysicalModel", writer.data)
    }
}
