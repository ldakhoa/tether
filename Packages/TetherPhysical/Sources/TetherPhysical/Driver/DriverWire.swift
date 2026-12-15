import Foundation

// The protocol between Tether on the Mac and the driver, the XCUITest runner in
// Driver/TetherDriverUITests. This file is compiled into both: the Swift package and the
// driver's Xcode project reference the same file, so the two sides cannot drift apart.
//
// Transport: HTTP/1.1 over TCP, one request per connection, JSON bodies. The runner listens on
// a port and prints one `readyMarker` line to its standard output; `xcodebuild` passes that
// line through, and the Mac reads the port and the device's addresses from it. Every request
// carries the token the Mac handed to the runner when it started it.
//
// Coordinates are screen points, origin top-left, in the device's native (portrait) orientation:
// the space `DeviceSession` uses.

enum DriverWire {
    /// Bumped whenever a request or response changes shape, or a request is added. The Mac
    /// rebuilds a driver whose version differs (see `DriverManager`).
    /// 2: `touch`, a whole gesture played back with its path and timing.
    static let version = 2

    /// Prefix of the line the runner prints once it accepts connections. JSON follows it.
    static let readyMarker = "TETHER-DRIVER-READY "
    /// Environment variables the runner reads. `xcodebuild test-without-building` passes
    /// `TEST_RUNNER_<name>` from its own environment to the runner as `<name>`.
    static let tokenVariable = "TETHER_DRIVER_TOKEN"
    static let portVariable = "TETHER_DRIVER_PORT"
    /// Name of the test that runs the server: `TetherDriverUITests/DriverTests/testServe`.
    static let testIdentifier = "TetherDriverUITests/DriverTests/testServe"
    static let authorizationHeader = "Authorization"

    struct Ready: Codable, Hashable, Sendable {
        var version: Int
        var port: UInt16
        /// The device's own IP addresses, most likely to be reachable first.
        var addresses: [String]
    }

    struct Point: Codable, Hashable, Sendable {
        var x: Double
        var y: Double
    }

    struct Size: Codable, Hashable, Sendable {
        var width: Double
        var height: Double
    }

    struct Info: Codable, Hashable, Sendable {
        var version: Int
        /// Screen size in points, native orientation.
        var screenSize: Size
        var scale: Double
        /// `portrait`, `portraitUpsideDown`, `landscapeLeft`, `landscapeRight`, `faceUp`,
        /// `faceDown` or `unknown`.
        var orientation: String
        var systemVersion: String
        var isSimulator: Bool
    }

    struct Tap: Codable, Hashable, Sendable {
        var point: Point
        var count: Int = 1
    }

    struct Press: Codable, Hashable, Sendable {
        var point: Point
        var seconds: Double
    }

    /// A gesture as the fingers made it: every finger's path and when it reached each point. The
    /// driver plays it as one event through XCTest's event synthesizer, without waiting for the
    /// app to become idle before or after, so a tap lands at once and a scroll keeps its speed
    /// and curve. A tap, a long press, a scroll, a drag and a pinch are all this one request.
    ///
    /// The driver answers once the gesture has played. It answers `unsupported` when this
    /// version of XCTest has no event synthesizer; the Mac then falls back to `tap`, `press`,
    /// `drag` and `pinch`.
    struct Touch: Codable, Hashable, Sendable {
        var fingers: [Finger]

        /// Seconds from the start of the gesture to the last lift.
        var duration: Double { fingers.compactMap { $0.samples.last?.t }.max() ?? 0 }

        /// The longest gesture the driver plays, so a mistaken offset cannot hold it for hours.
        static let maximumDuration = 120.0

        /// Why the driver cannot play this gesture, or nil when it can.
        var problem: String? {
            guard !fingers.isEmpty else { return "A touch needs at least one finger." }
            guard fingers.count <= 10 else { return "A touch has at most ten fingers." }
            for finger in fingers {
                guard !finger.samples.isEmpty else { return "Every finger needs at least one sample." }
                guard finger.samples.allSatisfy({ $0.x.isFinite && $0.y.isFinite && $0.t.isFinite && $0.t >= 0 }) else {
                    return "A sample has a coordinate or time that is not a finite number."
                }
                guard zip(finger.samples, finger.samples.dropFirst()).allSatisfy({ $0.t <= $1.t }) else {
                    return "A finger's samples must not go back in time."
                }
            }
            guard duration <= Self.maximumDuration else { return "A touch lasts at most \(Int(Self.maximumDuration)) seconds." }
            return nil
        }
    }

    /// One finger: it touches down at the first sample, moves through the ones in between and
    /// lifts at the last.
    struct Finger: Codable, Hashable, Sendable {
        var samples: [Sample]
    }

    /// Where a finger was, and when: `t` is seconds from the start of the gesture (the first
    /// finger down), increasing along a finger's samples.
    struct Sample: Codable, Hashable, Sendable {
        var x: Double
        var y: Double
        var t: Double
    }

    /// A one-finger drag in a straight line from the first point to the last, for a driver whose
    /// XCTest cannot play a `Touch`; points in between are ignored.
    struct Drag: Codable, Hashable, Sendable {
        var points: [Point]
        /// How long the finger rests on the first point before moving. Short for a swipe, long
        /// to pick something up.
        var pressSeconds: Double
        /// Points per second while moving.
        var velocity: Double
        /// How long the finger rests on the last point before lifting.
        var holdSeconds: Double
    }

    /// Two-finger pinch around the element at `point`.
    struct Pinch: Codable, Hashable, Sendable {
        var point: Point
        /// Below 1 pinches closed, above 1 opens.
        var scale: Double
        /// Scale factor per second; negative when closing.
        var velocity: Double
    }

    struct TypeText: Codable, Hashable, Sendable {
        var text: String
        /// The app to type into; the driver finds the foreground app when nil.
        var bundleID: String?
    }

    struct Key: Codable, Hashable, Sendable {
        /// One character, or an `XCUIKeyboardKey` raw value such as "\r" or "XCUIKeyboardKeyDelete".
        var key: String
        /// "shift", "control", "option", "command".
        var modifiers: [String]
        var bundleID: String?
    }

    struct Button: Codable, Hashable, Sendable {
        /// "home", "volumeUp", "volumeDown", "action", "camera".
        var button: String
    }

    struct Siri: Codable, Hashable, Sendable {
        var text: String
    }

    struct Orientation: Codable, Hashable, Sendable {
        var orientation: String
    }

    struct Foreground: Codable, Hashable, Sendable {
        /// Bundle identifiers to check, in order. XCUITest cannot list running apps, so the Mac
        /// passes the apps it knows are running.
        var candidates: [String]
    }

    struct ForegroundResult: Codable, Hashable, Sendable {
        var bundleID: String?
    }

    struct Tree: Codable, Hashable, Sendable {
        /// The app to read; the first running candidate in the foreground when nil.
        var bundleID: String?
        var candidates: [String]
        /// Read SpringBoard's controls and the bounds of visible apps for Split View.
        var includeWindows: Bool? = nil
    }

    struct Node: Codable, Hashable, Sendable {
        /// `XCUIElement.ElementType` name, e.g. "Button".
        var role: String
        var identifier: String?
        var label: String?
        var value: String?
        var title: String?
        var placeholder: String?
        /// x, y, width, height in screen points.
        var frame: [Double]
        var isEnabled: Bool
        var isSelected: Bool
        var hasFocus: Bool
        var children: [Node]
    }

    struct TreeResult: Codable, Hashable, Sendable {
        var bundleID: String
        var root: Node
    }

    struct Screenshot: Codable, Hashable, Sendable {
        /// "png" or "jpeg".
        var format: String
        /// JPEG quality from 0 to 1.
        var quality: Double
        /// 1 for every pixel, 0.5 for half the width and height.
        var scale: Double
    }

    struct Failure: Codable, Hashable, Sendable {
        var error: String
        /// "unsupported", "notFound", "badRequest", "unauthorized" or "failed".
        var kind: String
    }

    struct Empty: Codable, Hashable, Sendable {}

    /// Request paths. Every request is a POST with a JSON body, except `info` and `shutdown`.
    enum Path: String, CaseIterable, Sendable {
        case info = "/v1/info"
        case touch = "/v1/touch"
        /// `tap`, `press`, `drag` and `pinch` go through `XCUICoordinate` and wait for the app
        /// to become idle; the Mac uses them only when `touch` is unsupported.
        case tap = "/v1/tap"
        case press = "/v1/press"
        case drag = "/v1/drag"
        case pinch = "/v1/pinch"
        case typeText = "/v1/type"
        case key = "/v1/key"
        case button = "/v1/button"
        case siri = "/v1/siri"
        case orientation = "/v1/orientation"
        case foreground = "/v1/foreground"
        case tree = "/v1/tree"
        /// Responds with image bytes, not JSON.
        case screenshot = "/v1/screenshot"
        case shutdown = "/v1/shutdown"
    }
}
