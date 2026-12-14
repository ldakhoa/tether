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

    /// Sub-region active when a single-display foldable is folded (`FoldedDisplay`).
    struct FoldedDisplay: Sendable, Equatable {
        var width: Int
        var height: Int
        var xOffset: Int
        var yOffset: Int
    }

    /// One `Image` message.
    struct Image: Sendable {
        var format: ImageFormat
        var width: Int
        var height: Int
        /// Coarse orientation of the device, as the emulator derives it: 0 portrait, 1 landscape
        /// (a quarter turn), 2 reverse portrait, 3 reverse landscape.
        var rotation: Int
        var display: Int
        var foldedDisplay: FoldedDisplay?
        var pixels: Data
        var sequence: UInt32
        var timestampMicroseconds: UInt64

        init(_ data: Data) {
            var formatBytes = Data()
            var legacyWidth = 0
            var legacyHeight = 0
            var pixels = Data()
            var sequence: UInt32 = 0
            var timestampMicroseconds: UInt64 = 0

            for (field, value) in ProtoReader.fields(data) {
                switch (field, value) {
                case (1, .bytes(let b)): formatBytes = b
                case (2, .varint(let v)): legacyWidth = Int(clamping: v)
                case (3, .varint(let v)): legacyHeight = Int(clamping: v)
                case (4, .bytes(let b)): pixels = b
                case (5, .varint(let v)): sequence = UInt32(truncatingIfNeeded: v)
                case (6, .varint(let v)): timestampMicroseconds = v
                default: break
                }
            }

            var parsedFormat: ImageFormat = .png
            var parsedRotation = 0
            var parsedWidth: Int?
            var parsedHeight: Int?
            var parsedDisplay = 0
            var parsedFolded: FoldedDisplay?

            for (field, value) in ProtoReader.fields(formatBytes) {
                switch (field, value) {
                case (1, .varint(let v)):
                    parsedFormat = ImageFormat(rawValue: Int(clamping: v)) ?? .png
                case (2, .bytes(let rot)):
                    parsedRotation = Int(clamping: ProtoReader.varint(rot, field: 1) ?? 0)
                case (3, .varint(let v)):
                    parsedWidth = Int(clamping: v)
                case (4, .varint(let v)):
                    parsedHeight = Int(clamping: v)
                case (5, .varint(let v)):
                    parsedDisplay = Int(clamping: v)
                case (7, .bytes(let folded)):
                    var fw = 0, fh = 0, fx = 0, fy = 0
                    for (fField, fVal) in ProtoReader.fields(folded) {
                        if case .varint(let v) = fVal {
                            switch fField {
                            case 1: fw = Int(clamping: v)
                            case 2: fh = Int(clamping: v)
                            case 3: fx = Int(clamping: v)
                            case 4: fy = Int(clamping: v)
                            default: break
                            }
                        }
                    }
                    if fw > 0, fh > 0 {
                        parsedFolded = FoldedDisplay(width: fw, height: fh, xOffset: fx, yOffset: fy)
                    }
                default:
                    break
                }
            }

            self.format = parsedFormat
            self.rotation = parsedRotation
            self.width = parsedWidth ?? legacyWidth
            self.height = parsedHeight ?? legacyHeight
            self.display = parsedDisplay
            self.foldedDisplay = parsedFolded
            self.pixels = pixels
            self.sequence = sequence
            self.timestampMicroseconds = timestampMicroseconds
        }
    }

    struct Status: Sendable {
        var version: String
        var booted: Bool
        var hardware: [String: String]
    }

    static func imageFormatRequest(_ format: ImageFormat, display: Int = 0, mmapPath: String? = nil) -> Data {
        var writer = ProtoWriter()
        writer.varint(1, UInt64(format.rawValue))
        if display > 0 { writer.varint(5, UInt64(display)) }
        if let mmapPath, !mmapPath.isEmpty {
            // `ImageTransport { channel = MMAP (1), handle = "file://..." }`
            writer.message(6) { transport in
                transport.varint(1, 1)
                let handle = mmapPath.hasPrefix("file://") ? mmapPath : "file://\(mmapPath)"
                transport.string(2, handle)
            }
        }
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

    func sendTouches(_ touches: [Touch], display: Int = 0) async throws {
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
        if display > 0 { writer.int(2, display) }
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

    // MARK: Battery

    /// The emulated battery (`BatteryState`): what the guest's battery service reports.
    struct Battery: Sendable, Equatable {
        var level: Int
        var charger: Charger
        var status: BatteryStatus
        var health: BatteryHealth

        /// `BatteryState.BatteryCharger`. The emulator's battery has only an AC charger and
        /// reports USB (2) and wireless (3) as AC, so Tether offers none and AC.
        static func chargerValue(_ charger: Charger) -> UInt64 {
            switch charger {
            case .none: 0
            case .ac: 1
            }
        }

        static func charger(_ value: UInt64) -> Charger {
            value == 0 ? .none : .ac
        }

        /// `BatteryState.BatteryStatus`.
        static func statusValue(_ status: BatteryStatus) -> UInt64 {
            switch status {
            case .unknown: 0
            case .charging: 1
            case .discharging: 2
            case .notCharging: 3
            case .full: 4
            }
        }

        static func status(_ value: UInt64) -> BatteryStatus {
            switch value {
            case 1: .charging
            case 2: .discharging
            case 3: .notCharging
            case 4: .full
            default: .unknown
            }
        }

        /// `BatteryState.BatteryHealth`.
        static func healthValue(_ health: BatteryHealth) -> UInt64 {
            switch health {
            case .good: 0
            case .failure: 1
            case .dead: 2
            case .overvoltage: 3
            case .overheat: 4
            }
        }

        static func health(_ value: UInt64) -> BatteryHealth {
            switch value {
            case 1: .failure
            case 2: .dead
            case 3: .overvoltage
            case 4: .overheat
            default: .good
            }
        }

        /// The `BatteryState` message: a battery that is present, with these values.
        var request: Data {
            var writer = ProtoWriter()
            writer.bool(1, true)  // hasBattery
            writer.bool(2, true)  // isPresent
            writer.varint(3, Self.chargerValue(charger))
            writer.int(4, min(max(level, 0), 100))
            writer.varint(5, Self.healthValue(health))
            writer.varint(6, Self.statusValue(status))
            return writer.data
        }

        /// Reads a `BatteryState` reply. Fields left at their default are absent from the wire,
        /// so a missing one is the first value of its enum (no charger, good, unknown) or 0%.
        init(reply data: Data) {
            level = Int(ProtoReader.varint(data, field: 4) ?? 0)
            charger = Self.charger(ProtoReader.varint(data, field: 3) ?? 0)
            health = Self.health(ProtoReader.varint(data, field: 5) ?? 0)
            status = Self.status(ProtoReader.varint(data, field: 6) ?? 0)
        }

        init(level: Int, charger: Charger, status: BatteryStatus, health: BatteryHealth) {
            self.level = level
            self.charger = charger
            self.status = status
            self.health = health
        }
    }

    func battery() async throws -> Battery {
        Battery(reply: try await client.unary("getBattery"))
    }

    /// Replaces the whole battery state; read it first to change one value.
    func setBattery(_ battery: Battery) async throws {
        _ = try await client.unary("setBattery", battery.request)
    }

    // MARK: Clipboard

    /// The `ClipData` message: `string text = 1`.
    static func clipboardRequest(_ text: String) -> Data {
        var writer = ProtoWriter()
        writer.string(1, text)
        return writer.data
    }

    /// The most text that passes between the guest's clipboard and the control port, either way.
    /// The emulator accepts more and the guest never gets it.
    static let clipboardLimit = 32 * 1024

    /// Refuses text the guest would not get, rather than leaving what it had.
    static func checkClipboard(_ text: String) throws {
        guard text.utf8.count <= clipboardLimit else {
            throw DeviceError.operationFailed("An emulator takes 32 KiB of UTF-8 text on its clipboard at most.")
        }
    }

    /// `text` in pieces the guest's clipboard takes, none cutting a character in two.
    static func clipboardPieces(_ text: String) -> [String] {
        var pieces: [String] = []
        var piece = ""
        var bytes = 0
        for character in text {
            let size = character.utf8.count
            if bytes + size > clipboardLimit, !piece.isEmpty {
                pieces.append(piece)
                piece = ""
                bytes = 0
            }
            piece.append(character)
            bytes += size
        }
        if !piece.isEmpty { pieces.append(piece) }
        return pieces
    }

    /// Puts `text` on the guest's clipboard. An emulator that shows its own window also shares
    /// its clipboard with the host; the headless one Tether starts does not.
    func setClipboard(_ text: String) async throws {
        try Self.checkClipboard(text)
        _ = try await client.unary("setClipboard", Self.clipboardRequest(text))
    }

    /// The text of a `ClipData` message.
    static func clipboardText(_ message: Data) -> String {
        String(decoding: ProtoReader.bytes(message, field: 1) ?? Data(), as: UTF8.self)
    }

    /// The guest clipboard's text; an empty clipboard reads as an empty string.
    func clipboard() async throws -> String {
        Self.clipboardText(reply: try await client.unary("getClipboard"))
    }

    static func clipboardText(reply: Data) -> String {
        ProtoReader.string(reply, field: 1) ?? ""
    }

    // MARK: Foldables (hinge & posture)

    /// `PhysicalModelValue.PhysicalType` values relevant to foldables.
    enum PhysicalType: UInt64, Sendable {
        case rotation = 1
        case hingeAngle0 = 10
        case posture = 16
    }

    /// `Posture.PostureValue` from `emulator_controller.proto`.
    enum EmulatorPosture: UInt64, Sendable {
        case unknown = 0
        case closed = 1
        case halfOpened = 2
        case opened = 3
        case flipped = 4
        case tent = 5

        init(_ posture: DevicePosture) {
            switch posture {
            case .closed: self = .closed
            case .halfOpen: self = .halfOpened
            case .open: self = .opened
            case .unknown: self = .unknown
            }
        }

        var devicePosture: DevicePosture {
            switch self {
            case .closed: .closed
            case .halfOpened, .tent: .halfOpen
            case .opened, .flipped: .open
            case .unknown: .unknown
            }
        }
    }

    /// Reads one physical model parameter (e.g. `HINGE_ANGLE0` or `POSTURE`).
    func getPhysicalModel(_ type: PhysicalType) async throws -> [Float] {
        var writer = ProtoWriter()
        writer.varint(1, type.rawValue)
        let response = try await client.unary("getPhysicalModel", writer.data)
        guard let param = ProtoReader.bytes(response, field: 3) else { return [] }
        return ProtoReader.floats(param, field: 1)
    }

    /// Sets one physical model parameter (`STEP` interpolation so posture switches apply promptly).
    func setPhysicalModel(_ type: PhysicalType, values: [Float]) async throws {
        var writer = ProtoWriter()
        writer.varint(1, type.rawValue)
        writer.message(3) { $0.floats(1, values) }
        writer.varint(4, 1)  // Interpolation.STEP
        _ = try await client.unary("setPhysicalModel", writer.data)
    }

    /// Reads the primary hinge angle in degrees (`HINGE_ANGLE0`).
    func hingeAngle() async throws -> Double? {
        try await getPhysicalModel(.hingeAngle0).first.map(Double.init)
    }

    /// Sets the primary hinge angle in degrees (`HINGE_ANGLE0`, 0..180).
    func setHingeAngle(_ degrees: Double) async throws {
        let clamped = Float(min(max(degrees, 0), 180))
        try await setPhysicalModel(.hingeAngle0, values: [clamped])
    }

    /// Reads the current emulator posture (`PhysicalType.POSTURE`).
    func posture() async throws -> DevicePosture? {
        guard let raw = try await getPhysicalModel(.posture).first else { return nil }
        return EmulatorPosture(rawValue: UInt64(raw.rounded()))?.devicePosture
    }

    /// Sets the emulator posture via `setPosture(Posture)`.
    func setPosture(_ posture: DevicePosture) async throws {
        var writer = ProtoWriter()
        // `message Posture { PostureValue value = 3; }`
        writer.varint(3, EmulatorPosture(posture).rawValue)
        _ = try await client.unary("setPosture", writer.data)
    }

    /// Subscribes to `streamNotification` and notifies whenever the emulator reports a posture
    /// change (field 4 = `Posture`). Returns the stream ID for cancellation.
    @discardableResult
    func streamNotifications(
        onPosture: @escaping @Sendable (DevicePosture) -> Void,
        onEnd: @escaping @Sendable ((any Error)?) -> Void = { _ in }
    ) throws -> UInt32 {
        try client.start(
            "streamNotification",
            Data(),
            onMessage: { message in
                if let postureBytes = ProtoReader.bytes(message, field: 4),
                   let raw = ProtoReader.varint(postureBytes, field: 3),
                   let parsed = EmulatorPosture(rawValue: raw)
                {
                    onPosture(parsed.devicePosture)
                }
            },
            onEnd: onEnd
        )
    }
}
