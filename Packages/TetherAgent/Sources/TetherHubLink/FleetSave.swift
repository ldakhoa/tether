import Foundation
import Synchronization
import TetherRemoteHost
internal import TetherCoreFFI

/// Why the device of an ended hold cannot be saved. The worker then deletes it as after any hold.
public enum FleetSaveFailure: Error, Sendable, CaseIterable {
    /// It was still busy after the longest wait.
    case notQuiet
    /// Its last writes may be missing, or it did not shut down in order.
    case notShutDown
    /// The Simulator app shared the Mac's clipboard with it.
    case pasteboardShared
    /// The worker was asked to stop first.
    case interrupted
}

/// Lets the holder of a disposable worker's device save it as a new version for the worker pool.
/// The worker keeps the device after the hold, shuts it down in order and leaves a record in its
/// state folder; the pool's supervisor seals the device from that record, or deletes it.
public final class FleetSave: Sendable {
    /// Set by the supervisor: the names a device may be saved as, separated by commas.
    static let variable = "TETHER_FLEET_WORKER_SAVE"

    let names: [String]
    let state: URL
    let generation: String
    /// Whether the Simulator app shares the Mac's clipboard with this Mac's simulators now.
    let sharesPasteboard: @Sendable () -> Bool
    /// The save that began: a worker has one hold, and so at most one.
    private let begun = Mutex<FfiDeviceSave?>(nil)

    init(names: [String], state: URL, generation: String, sharesPasteboard: @escaping @Sendable () -> Bool) {
        self.names = names
        self.state = state
        self.generation = generation
        self.sharesPasteboard = sharesPasteboard
    }

    /// Reads what the supervisor allows. Nil when it allows nothing.
    /// - Parameters:
    ///   - state: the worker's private state folder.
    ///   - generation: the worker's own ID in its pool.
    public static func allowed(
        state: URL, generation: String, sharesPasteboard: @escaping @Sendable () -> Bool
    ) -> FleetSave? {
        guard let value = getenv(variable).map({ String(cString: $0) }) else { return nil }
        // Nothing this process starts is told.
        unsetenv(variable)
        let names = value.split(separator: ",").map(String.init)
        guard !names.isEmpty else { return nil }
        return FleetSave(names: names, state: state, generation: generation, sharesPasteboard: sharesPasteboard)
    }

    /// Whether a save began, so that the device is not deleted when its hold ends.
    public var hasBegun: Bool { begun.withLock { $0 != nil } }

    /// Records that the device is shut down and its files are complete. False when that could not
    /// be written: the device then has to be deleted.
    public func ready() -> Bool { begun.withLock { $0 }?.ready() ?? false }

    /// Records why the device is not saved.
    public func fail(_ failure: FleetSaveFailure) {
        let why: FfiSaveFailure = switch failure {
        case .notQuiet: .notQuiet
        case .notShutDown: .notShutDown
        case .pasteboardShared: .pasteboardShared
        case .interrupted: .interrupted
        }
        _ = begun.withLock { $0 }?.fail(why: why)
    }

    var rules: FfiSavingRules {
        FfiSavingRules(names: names, state: state.path(percentEncoded: false), generation: generation)
    }

    fileprivate func begin(_ save: FfiDeviceSave) { begun.withLock { $0 = save } }
}

final class DeviceSaverBridge: FfiDeviceSaver {
    private let saving: FleetSave
    private let sessions: DeviceSessions

    init(_ saving: FleetSave, sessions: DeviceSessions) {
        self.saving = saving
        self.sessions = sessions
    }

    func beginSave(device: String, owner: String, save: FfiDeviceSave) async -> FfiSaveAnswer {
        guard !saving.sharesPasteboard() else { return .pasteboardShared }
        let saving = saving
        switch await sessions.keepForSaving(device, owner: owner, record: {
            guard save.accept() else { return false }
            saving.begin(save)
            return true
        }) {
        case .kept: return .began
        case .notRunning: return .notRunning
        case .notRecorded: return .notRecorded
        }
    }
}
