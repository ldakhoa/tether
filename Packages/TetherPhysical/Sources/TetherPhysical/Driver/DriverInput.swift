import CoreGraphics
import Foundation
import TetherCore

/// Turns TetherCore's input vocabulary into driver requests. XCUITest has no raw touch-down /
/// touch-up primitive, so streamed touches are collected and replayed as one XCUITest gesture
/// when the last finger lifts.
enum DriverInput {
    /// One finger's path, with when each point was reached.
    struct Track: Hashable, Sendable {
        var points: [CGPoint] = []
        var times: [ContinuousClock.Instant] = []
        var ended = false
        var cancelled = false

        var duration: Duration {
            guard let first = times.first, let last = times.last else { return .zero }
            return last - first
        }

        var pathLength: Double {
            zip(points, points.dropFirst()).reduce(0) { $0 + hypot($1.1.x - $1.0.x, $1.1.y - $1.0.y) }
        }
    }

    /// A gesture to send.
    enum Gesture: Equatable {
        case tap(CGPoint)
        case press(CGPoint, seconds: Double)
        case drag(DriverWire.Drag)
        case pinch(DriverWire.Pinch)
    }

    /// Below this many points of movement a touch counts as staying in place.
    static let slop = 10.0

    /// The XCUITest gesture closest to what the fingers did; nil when it was cancelled or there
    /// is nothing to replay.
    static func gesture(for tracks: [Int: Track]) -> Gesture? {
        let fingers = tracks.keys.sorted().compactMap { tracks[$0] }.filter { !$0.points.isEmpty }
        guard !fingers.isEmpty, !fingers.contains(where: \.cancelled) else { return nil }
        if fingers.count >= 2 {
            return pinch(fingers[0], fingers[1])
        }
        let track = fingers[0]
        let seconds = seconds(of: track.duration)
        guard let start = track.points.first, let end = track.points.last else { return nil }
        let travelled = track.points.map { hypot($0.x - start.x, $0.y - start.y) }.max() ?? 0
        if travelled < slop {
            return seconds < 0.5 ? .tap(start) : .press(start, seconds: seconds)
        }
        // Hold before moving: the time spent within `slop` of the start.
        var holdIndex = 0
        while holdIndex + 1 < track.points.count, hypot(track.points[holdIndex + 1].x - start.x, track.points[holdIndex + 1].y - start.y) < slop {
            holdIndex += 1
        }
        let pressSeconds = holdIndex > 0 ? Self.seconds(of: track.times[holdIndex] - track.times[0]) : 0
        let moveSeconds = max(0.05, seconds - pressSeconds)
        let velocity = max(1, track.pathLength / moveSeconds)
        return .drag(
            DriverWire.Drag(
                points: [wire(start), wire(end)],
                pressSeconds: pressSeconds,
                velocity: velocity,
                holdSeconds: 0
            )
        )
    }

    static func pinch(_ a: Track, _ b: Track) -> Gesture? {
        guard let a0 = a.points.first, let a1 = a.points.last, let b0 = b.points.first, let b1 = b.points.last else { return nil }
        let startDistance = hypot(b0.x - a0.x, b0.y - a0.y)
        let endDistance = hypot(b1.x - a1.x, b1.y - a1.y)
        guard startDistance > 1, endDistance > 1 else { return nil }
        let scale = endDistance / startDistance
        let seconds = max(0.1, max(Self.seconds(of: a.duration), Self.seconds(of: b.duration)))
        // XCUITest's pinch velocity is in scale factor per second, negative when closing.
        let velocity = (scale - 1) / seconds
        let center = CGPoint(x: (a0.x + b0.x) / 2, y: (a0.y + b0.y) / 2)
        return .pinch(DriverWire.Pinch(point: wire(center), scale: scale, velocity: velocity == 0 ? (scale >= 1 ? 1 : -1) : velocity))
    }

    static func wire(_ point: CGPoint) -> DriverWire.Point {
        DriverWire.Point(x: point.x, y: point.y)
    }

    static func seconds(of duration: Duration) -> Double {
        Double(duration.components.seconds) + Double(duration.components.attoseconds) / 1e18
    }

    // MARK: Keys

    /// The `XCUIKeyboardKey` raw value (or the character) for a HID key.
    static func keyName(_ key: HIDKey) -> String? {
        switch key {
        case .returnKey: return "\r"
        case .escape: return "\u{1B}"
        case .deleteBackward: return "\u{8}"
        case .deleteForward: return "\u{7F}"
        case .tab: return "\t"
        case .space: return " "
        case .upArrow: return "\u{F700}"
        case .downArrow: return "\u{F701}"
        case .leftArrow: return "\u{F702}"
        case .rightArrow: return "\u{F703}"
        case .home: return "\u{F729}"
        case .end: return "\u{F72B}"
        case .pageUp: return "\u{F72C}"
        case .pageDown: return "\u{F72D}"
        default:
            // Letters, digits and symbols: the unshifted character on the US layout.
            for character in "abcdefghijklmnopqrstuvwxyz1234567890-=[]\\;',./`" {
                if USKeyboardLayout.keystroke(for: character)?.key == key { return String(character) }
            }
            return nil
        }
    }

    static func modifierNames(_ modifiers: KeyModifiers) -> [String] {
        var names: [String] = []
        if modifiers.contains(.shift) { names.append("shift") }
        if modifiers.contains(.control) { names.append("control") }
        if modifiers.contains(.option) { names.append("option") }
        if modifiers.contains(.command) { names.append("command") }
        return names
    }

    // MARK: Tree

    static func element(from node: DriverWire.Node) -> UIElement {
        let frame = node.frame.count == 4
            ? CGRect(x: node.frame[0], y: node.frame[1], width: node.frame[2], height: node.frame[3])
            : .zero
        var traits: [String] = []
        if node.isSelected { traits.append("selected") }
        if node.hasFocus { traits.append("focused") }
        return UIElement(
            role: node.role,
            label: node.label ?? node.title,
            value: node.value ?? node.placeholder,
            identifier: node.identifier,
            frame: frame,
            isEnabled: node.isEnabled,
            traits: traits,
            children: node.children.map(element(from:))
        )
    }
}
