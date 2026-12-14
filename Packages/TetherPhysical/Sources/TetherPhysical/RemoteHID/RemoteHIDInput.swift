import CoreGraphics
import Foundation
import Synchronization
import TetherCore
import TetherPhysicalBridge

/// A connection to a device's HID service. `TPBHIDConnection` is the real one; tests use their
/// own.
protocol RemoteHIDChannel: AnyObject, Sendable {
    var isInvalidated: Bool { get }
    func sendDigitizerFrame(withFirst first: CGPoint, second: CGPoint, hasSecond: Bool, event: TPBDigitizerEvent, edge: UInt64) throws
    func sendButton(withPage page: UInt64, usage: UInt64, down: Bool) throws
    func sendKey(withUsage usage: UInt64, down: Bool) throws
    func invalidate()
}

extension TPBHIDConnection: RemoteHIDChannel {}

/// Live input for a real iPhone or iPad over its own HID service (dtuhidd, the daemon Xcode's
/// Device Hub sends to), the way a simulator gets it: each touch phase reaches the device as it
/// happens, while the finger is still down here, and keys and buttons go down and up when they
/// do here.
///
/// The connection opens on first use and stays open for the session. When it cannot be opened,
/// `mayTry` stays false for `retryInterval`, so the session uses the XCUITest driver meanwhile.
final class RemoteHIDInput: Sendable {
    static let digitizerFeature = "com.apple.coredevice.feature.remote.hid.digitizer"
    /// After a failed attempt to connect, how long input goes the other way before trying again.
    static let retryInterval: Duration = .seconds(15)

    typealias Opener = @Sendable () async throws -> any RemoteHIDChannel

    /// Where touches land, to turn display points into the digitizer's coordinates.
    struct Geometry: Sendable {
        /// The display in points, in its native (portrait) orientation.
        var pointSize: CGSize
        var orientation: DeviceOrientation
        /// Whether a touch starting on the bottom edge may start the Home gesture (iPhone, iPad).
        var homeGesture: Bool
    }

    private struct State {
        var channel: (any RemoteHIDChannel)?
        var opening: Task<any RemoteHIDChannel, any Error>?
        var failure: (message: String, at: ContinuousClock.Instant)?
        var tracker = TouchTracker()
        var pacer = StrokePacer()
        /// The edge the contact down now started on, sent with each of its frames.
        var edge: DigitizerEdge = .none
        /// Where the last frame landed, to lift fingers left down when the session closes.
        var geometry: Geometry?
        var invalidated = false
    }

    let deviceName: String
    private let open: Opener
    private let state = Mutex(State())

    init(deviceName: String, open: @escaping Opener) {
        self.deviceName = deviceName
        self.open = open
    }

    // MARK: The connection

    /// Whether to send input this way now: the connection is open, or opening it has not failed
    /// within `retryInterval`.
    var mayTry: Bool {
        state.withLock { state in
            guard !state.invalidated else { return false }
            if let channel = state.channel, !channel.isInvalidated { return true }
            guard let failure = state.failure else { return true }
            return ContinuousClock.now - failure.at >= Self.retryInterval
        }
    }

    /// Whether the connection is open now.
    var isConnected: Bool {
        state.withLock { state in state.channel.map { !$0.isInvalidated } ?? false }
    }

    /// The open connection, opening it first if needed. Throws why it could not be opened.
    @discardableResult
    func connect() async throws -> any RemoteHIDChannel {
        enum Next {
            case ready(any RemoteHIDChannel)
            case wait(Task<any RemoteHIDChannel, any Error>)
        }
        let next = try state.withLock { state -> Next in
            guard !state.invalidated else { throw Self.closed(deviceName) }
            if let channel = state.channel, !channel.isInvalidated { return .ready(channel) }
            if state.channel != nil {
                // The device closed it: whatever was down there is gone.
                state.channel = nil
                state.tracker.reset()
                state.pacer = StrokePacer()
                state.edge = .none
            }
            if let opening = state.opening { return .wait(opening) }
            let opening = Task { [open] in try await open() }
            state.opening = opening
            return .wait(opening)
        }
        switch next {
        case .ready(let channel):
            return channel
        case .wait(let opening):
            do {
                let channel = try await opening.value
                let kept = state.withLock { state -> Bool in
                    if state.opening == opening { state.opening = nil }
                    guard !state.invalidated else { return false }
                    if state.channel.map({ $0 !== channel }) ?? true {
                        state.channel = channel
                        state.failure = nil
                        state.tracker.reset()
                        state.pacer = StrokePacer()
                        state.edge = .none
                    }
                    return true
                }
                guard kept else {
                    channel.invalidate()
                    throw Self.closed(deviceName)
                }
                return channel
            } catch {
                state.withLock { state in
                    if state.opening == opening {
                        state.opening = nil
                        state.failure = (error.localizedDescription, .now)
                    }
                }
                throw error
            }
        }
    }

    /// Why the last attempt to open the connection failed, while that is still the latest news.
    var failureMessage: String? {
        state.withLock { $0.failure?.message }
    }

    /// One line for the inspector's Input row.
    var status: String {
        state.withLock { state in
            if let channel = state.channel, !channel.isInvalidated { return "Live · CoreDevice HID" }
            if state.opening != nil { return "Connecting to the device's input service" }
            if let failure = state.failure { return "CoreDevice HID unavailable: \(failure.message)" }
            return "Live · CoreDevice HID, connects on first use"
        }
    }

    /// Lifts any finger still down, then closes the connection once what was sent is written.
    func invalidate() {
        let channel = state.withLock { state -> (any RemoteHIDChannel)? in
            state.invalidated = true
            state.opening?.cancel()
            state.opening = nil
            defer { state.channel = nil }
            guard let channel = state.channel, !channel.isInvalidated else { return nil }
            let lifts = state.tracker.fingersDown.map { TouchPoint(finger: $0.key, phase: .ended, location: $0.value) }
            if !lifts.isEmpty, let geometry = state.geometry, let frame = try? state.tracker.apply(lifts) {
                try? Self.send(frame, edge: state.edge, on: channel, geometry: geometry)
            }
            return channel
        }
        channel?.invalidate()
    }

    // MARK: Touch

    /// How many fingers are down on the device now.
    var fingersDown: Int {
        state.withLock { $0.tracker.fingersDown.count }
    }

    /// Sends `touches` as digitizer frames. A scripted stroke (`paced`) is paced as on a
    /// simulator, so the app sees its corners and its end (`StrokePacer`); a person's touches go
    /// out as they come.
    func deliver(_ touches: [TouchPoint], paced: Bool, geometry: Geometry) async throws {
        guard !touches.isEmpty else { return }
        let channel = try await connect()
        guard paced else {
            state.withLock { $0.pacer = StrokePacer() }
            try send(touches, on: channel, geometry: geometry)
            return
        }
        let steps = state.withLock { state in
            state.pacer.plan(touches, fingersDown: state.tracker.fingersDown.count, now: .now)
        }
        for step in steps {
            switch step {
            case .wait(let duration): try await Task.sleep(for: duration)
            case .send(let frameTouches): try send(frameTouches, on: channel, geometry: geometry)
            }
        }
    }

    /// Updates the fingers and sends the frame under one lock, so frames from concurrent callers
    /// go out in the order of the state they were computed from.
    private func send(_ touches: [TouchPoint], on channel: any RemoteHIDChannel, geometry: Geometry) throws {
        try state.withLock { state in
            guard !state.invalidated else { throw Self.closed(deviceName) }
            guard let frame = try state.tracker.apply(touches) else { return }
            if frame.event == .start {
                state.edge = frame.second == nil && geometry.homeGesture
                    ? DigitizerFrame.homeEdge(for: frame.first, in: geometry.pointSize, orientation: geometry.orientation)
                    : .none
            }
            let edge = state.edge
            if frame.event == .end { state.edge = .none }
            state.geometry = geometry
            do {
                try Self.send(frame, edge: edge, on: channel, geometry: geometry)
            } catch {
                state.tracker.reset()
                state.pacer = StrokePacer()
                state.edge = .none
                throw Self.lost(deviceName, error)
            }
        }
    }

    /// Sends a frame, its positions turned into fractions of the display.
    private static func send(_ frame: DigitizerFrame, edge: DigitizerEdge, on channel: any RemoteHIDChannel, geometry: Geometry) throws {
        let event: TPBDigitizerEvent =
            switch frame.event {
            case .start: .start
            case .position: .position
            case .end: .end
            }
        let first = DigitizerFrame.ratio(for: frame.first, in: geometry.pointSize)
        let second = frame.second.map { DigitizerFrame.ratio(for: $0, in: geometry.pointSize) }
        try channel.sendDigitizerFrame(
            withFirst: first, second: second ?? .zero, hasSecond: second != nil, event: event, edge: edge.rawValue
        )
    }

    // MARK: Buttons and keys

    /// The HID usage dtuhidd takes for a hardware button of an iPhone or iPad, or nil when the
    /// button has none (the App Switcher is two presses of Home; side and Action are the watch's).
    static func usage(for button: HardwareButton) -> (page: UInt64, usage: UInt64)? {
        switch button {
        case .home: (0x0C, 0x40)  // Consumer Menu: Home, also on iPhones without the button
        case .lock: (0x0C, 0x30)  // Consumer Power: the side (sleep/wake) button
        case .siri: (0x0C, 0xCF)  // Consumer Voice Command
        case .volumeUp: (0x0C, 0xE9)
        case .volumeDown: (0x0C, 0xEA)
        case .appSwitcher, .side, .action: nil
        }
    }

    /// Presses `button`, holds it for `hold`, and releases it. The release is sent even when the
    /// wait is cancelled, so the button never stays down.
    func press(_ button: HardwareButton, hold: Duration) async throws {
        guard let usage = Self.usage(for: button) else { throw DeviceError.unsupported("the \(button.rawValue) button") }
        let channel = try await connect()
        try sendButton(usage, down: true, on: channel)
        try? await Task.sleep(for: hold)
        try sendButton(usage, down: false, on: channel)
    }

    private func sendButton(_ usage: (page: UInt64, usage: UInt64), down: Bool, on channel: any RemoteHIDChannel) throws {
        do {
            try channel.sendButton(withPage: usage.page, usage: usage.usage, down: down)
        } catch {
            throw Self.lost(deviceName, error)
        }
    }

    /// A key of the keyboard usage page goes down or up.
    func sendKey(_ key: HIDKey, down: Bool) async throws {
        let channel = try await connect()
        do {
            try channel.sendKey(withUsage: UInt64(key.rawValue), down: down)
        } catch {
            throw Self.lost(deviceName, error)
        }
    }

    // MARK: Errors

    private static func closed(_ deviceName: String) -> DeviceError {
        .operationFailed("The connection to \(deviceName)'s input service is closed.")
    }

    private static func lost(_ deviceName: String, _ error: any Error) -> DeviceError {
        .operationFailed("Lost the connection to \(deviceName)'s input service: \(error.localizedDescription) Try again.")
    }
}
