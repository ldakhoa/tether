import CoreGraphics
import Foundation
import Synchronization
import TetherAgent
import TetherCore
import TetherRemoteHost

/// Small stills of this Mac's simulators and emulators for the hub's fleet page
/// (`tether serve --screen-previews`).
///
/// A device a person holds is never pictured, nor one that is off, starting, being cleaned up or
/// real. That is decided before the still is taken and again afterwards, and a still taken while
/// the device changed hands is thrown away.
struct ScreenPreviews: Sendable {
    /// The longest side in pixels and the largest size in bytes, as the core checks them.
    static let edge = 320
    static let limit = 64 * 1024

    private let sessions: DeviceSessions
    private let devices: @Sendable () async -> [DeviceDescriptor]
    private let picture: @Sendable (DeviceID) async throws -> Screenshot

    init(
        sessions: DeviceSessions, devices: @escaping @Sendable () async -> [DeviceDescriptor],
        picture: @escaping @Sendable (DeviceID) async throws -> Screenshot
    ) {
        self.sessions = sessions
        self.devices = devices
        self.picture = picture
    }

    init(sessions: DeviceSessions, registry: DeviceRegistry, devices: @escaping @Sendable () async -> [DeviceDescriptor]) {
        self.init(sessions: sessions, devices: devices) { id in
            let session = try await registry.session(for: id)
            let turns = session.orientation.quarterTurnsToUpright
            return try ScreenshotRotation.turn(try await session.screenshot(), quarterTurns: turns)
        }
    }

    /// A JPEG of `device`'s screen, or nil when it may not be pictured now.
    func take(_ device: String) async -> Data? {
        // A person can take the device and leave again while the still is taken: the hold is then
        // the same before and after, and only the changes in between tell.
        let seen = PersonSeen()
        let changes = await sessions.updates()
        let watch = Task {
            for await states in changes where states.contains(where: { $0.deviceID == device && !$0.holder.isAgent }) {
                seen.found.withLock { $0 = true }
            }
        }
        defer { watch.cancel() }
        guard let before = await holdToPicture(device), let still = try? await picture(DeviceID(device)),
              let data = Self.encoded(still), !Task.isCancelled,
              let after = await holdToPicture(device), after == before,
              !seen.found.withLock({ $0 }) else { return nil }
        return data
    }

    private final class PersonSeen: Sendable {
        let found = Mutex(false)
    }

    /// Who has the device while it is pictured: nobody or one agent's session.
    private enum Hold: Equatable {
        case free
        case agent(UUID)
    }

    /// The hold `device` may be pictured under now, or nil when it may not be.
    private func holdToPicture(_ device: String) async -> Hold? {
        guard await devices().contains(where: {
            $0.id.rawValue == device && ($0.kind == .simulator || $0.kind == .emulator) && $0.state == .booted
        }) else { return nil }
        guard await sessions.startWaits()[device] == nil else { return nil }
        // Last, in one step: who holds the device and whether it is being cleaned up.
        let inventory = await sessions.fleetInventory()
        guard !inventory.retiring, inventory.unavailable[device] == nil else { return nil }
        guard let held = inventory.held.first(where: { $0.deviceID == device }) else { return .free }
        return held.holder.isAgent ? .agent(held.sessionID) : nil
    }

    static func encoded(_ still: Screenshot) -> Data? {
        for quality in [0.6, 0.35, 0.1] {
            guard let data = try? still.encoded(.jpeg(quality: quality), maxLongEdge: edge) else { return nil }
            if data.count <= limit { return data }
        }
        return nil
    }
}
