import Foundation
import IOKit.pwr_mgt
import TetherHubLink

/// Keeps this Mac awake while it is joined to a fleet hub, so members can reach its devices at any
/// hour: a Mac asleep drops off the hub until someone wakes it.
///
/// It holds a macOS power assertion, the same kind a video player holds, from the daemon itself
/// (`pmset -g assertions` lists it under tether-daemon). It holds one while the link is connecting,
/// connected, or lost and retrying: a Mac that slept while the hub was away could not rejoin when
/// it came back. It lets go when the hub refuses the Mac (its token was removed), when the link
/// fails for good or stops, and when the daemon exits; macOS also drops the assertion of a process
/// that ends any other way. An assertion prevents idle sleep only: closing a laptop's lid still
/// puts it to sleep.
public enum DaemonStayAwake {
    /// What stays awake.
    public enum Kind: Sendable, Equatable {
        /// The Mac and its display: the default, so a screen shared or watched stays on.
        case macAndDisplay
        /// The Mac only; its display sleeps as usual (`--allow-display-sleep`).
        case macOnly

        /// The power assertion type for this kind. Keeping the display awake keeps the Mac awake
        /// too.
        var assertionType: String {
            switch self {
            case .macAndDisplay: "PreventUserIdleDisplaySleep"
            case .macOnly: "PreventUserIdleSystemSleep"
            }
        }

        /// The sentence the startup line ends with.
        var sentence: String {
            switch self {
            case .macAndDisplay: "This Mac and its display stay awake while it is joined."
            case .macOnly: "This Mac stays awake while it is joined; its display sleeps as usual."
            }
        }
    }

    /// Follows the link's states, holding an assertion while they call for one and releasing it
    /// when they stop. The task ends when the states do, with the assertion released.
    public static func follow(
        _ statuses: AsyncStream<HubLinkStatus>, hub: String, kind: Kind,
        assertions: any PowerAssertions = SystemPowerAssertions(), output: DaemonOutput
    ) -> Task<Void, Never> {
        Task {
            var keeper = Keeper(hub: hub, kind: kind, assertions: assertions)
            for await status in statuses {
                if let problem = keeper.next(status) {
                    output.emit("hub_awake_failed", problem, fields: ["hub": hub])
                }
            }
            keeper.release()
        }
    }

    /// Whether a state of the link calls for keeping the Mac awake.
    static func keepsAwake(_ status: HubLinkStatus) -> Bool {
        switch status {
        case .connecting, .connected, .disconnected: true
        case .waitingForPage, .refused, .failed, .stopped: false
        }
    }

    /// Takes and releases the assertion as the link's states come.
    struct Keeper {
        let hub: String
        let kind: Kind
        let assertions: any PowerAssertions
        private(set) var held: PowerAssertionID?
        private var reportedFailure = false

        init(hub: String, kind: Kind, assertions: any PowerAssertions) {
            self.hub = hub
            self.kind = kind
            self.assertions = assertions
        }

        /// Applies one state; returns a line to print when macOS would not keep the Mac awake,
        /// once until it does again.
        mutating func next(_ status: HubLinkStatus) -> String? {
            guard DaemonStayAwake.keepsAwake(status) else {
                release()
                return nil
            }
            guard held == nil else { return nil }
            switch assertions.hold(kind.assertionType, name: "Joined to the Tether fleet hub at \(hub)") {
            case .success(let id):
                held = id
                reportedFailure = false
                return nil
            case .failure(let error):
                guard !reportedFailure else { return nil }
                reportedFailure = true
                return "macOS would not keep this Mac awake for the fleet hub (\(error.message)); it may sleep and leave the hub until it wakes."
            }
        }

        mutating func release() {
            guard let id = held else { return }
            held = nil
            assertions.release(id)
        }
    }
}

/// An assertion that a power assertion source handed out.
public struct PowerAssertionID: Sendable, Hashable {
    public let rawValue: UInt32
    public init(_ rawValue: UInt32) { self.rawValue = rawValue }
}

public struct PowerAssertionError: Error, Sendable, Equatable {
    public let message: String
    public init(_ message: String) { self.message = message }
}

/// Where the daemon's power assertions come from: macOS, or a fake in tests.
public protocol PowerAssertions: Sendable {
    /// Holds an assertion of this type (a `kIOPMAssertionType…` name) under this name, which
    /// `pmset -g assertions` shows, until it is released.
    func hold(_ type: String, name: String) -> Result<PowerAssertionID, PowerAssertionError>
    func release(_ id: PowerAssertionID)
}

/// The system's power assertions, through IOKit.
public struct SystemPowerAssertions: PowerAssertions {
    public init() {}

    public func hold(_ type: String, name: String) -> Result<PowerAssertionID, PowerAssertionError> {
        var id = IOPMAssertionID(0)
        let result = IOPMAssertionCreateWithName(
            type as CFString, IOPMAssertionLevel(kIOPMAssertionLevelOn), name as CFString, &id
        )
        guard result == kIOReturnSuccess else {
            return .failure(PowerAssertionError("IOKit error \(String(format: "0x%08x", UInt32(bitPattern: result)))"))
        }
        return .success(PowerAssertionID(id))
    }

    public func release(_ id: PowerAssertionID) {
        IOPMAssertionRelease(id.rawValue)
    }
}
