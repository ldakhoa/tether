import CoreGraphics
import TetherCore

/// One frame for the simulator's digitizer: where the fingers are, in display points.
struct DigitizerFrame: Equatable, Sendable {
    enum Event: Equatable, Sendable {
        /// The first finger lands.
        case start
        case position
        /// The last finger lifts.
        case end
    }

    var first: CGPoint
    var second: CGPoint?
    var event: Event
}

/// Turns per-finger `TouchPoint` updates into the simulator's whole-hand digitizer frames. The
/// simulator digitizer knows two contacts; a frame lists every finger still down, plus the ones
/// lifting in it, lowest finger first.
struct TouchTracker: Sendable {
    static let maxFingers = 2

    private(set) var fingersDown: [Int: CGPoint] = [:]

    /// The frame to send for `touches`, or nil when nothing changes on the device (a finger that
    /// is not down lifting). Throws for fingers the digitizer cannot represent; the state is then
    /// unchanged.
    mutating func apply(_ touches: [TouchPoint]) throws -> DigitizerFrame? {
        if let finger = touches.first(where: { $0.finger < 0 || $0.finger >= Self.maxFingers })?.finger {
            throw DeviceError.unsupported("finger \(finger): the simulator tracks two fingers (0 and 1)")
        }
        let wasEmpty = fingersDown.isEmpty
        var next = fingersDown
        var lifting: [Int: CGPoint] = [:]
        for touch in touches {
            switch touch.phase {
            case .began, .moved:
                next[touch.finger] = touch.location
                lifting[touch.finger] = nil
            case .ended, .cancelled:
                if next[touch.finger] != nil || lifting[touch.finger] != nil {
                    lifting[touch.finger] = touch.location
                    next[touch.finger] = nil
                }
            }
        }
        if wasEmpty && next.isEmpty { return nil }  // only lifts of fingers that were not down
        let event: DigitizerFrame.Event
        let contacts: [Int: CGPoint]
        if wasEmpty {
            event = .start
            contacts = next
        } else if next.isEmpty {
            event = .end
            contacts = lifting
        } else {
            // A finger lifting while another stays is a frame without it.
            event = .position
            contacts = next
        }
        fingersDown = next
        let ordered = contacts.sorted { $0.key < $1.key }.map(\.value)
        guard let first = ordered.first else { return nil }
        return DigitizerFrame(first: first, second: ordered.dropFirst().first, event: event)
    }

    mutating func reset() {
        fingersDown = [:]
    }
}
