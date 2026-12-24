import Foundation
import TetherCore
import TetherSimulator

/// `--simulator-window`: Simulator.app, behind other windows, for a simulator Tether started.
/// Tether only asks macOS to open it: Simulator.app decides what it shows, and a Simulator.app
/// that already runs ignores the device named here and shows the device as its own settings say.
struct DaemonSimulatorWindow: Sendable {
    static let program = URL(filePath: "/usr/bin/open")

    /// `-g` opens it without bringing it to the front.
    static func arguments(udid: String) -> [String] {
        ["-g", "-a", "Simulator", "--args", "-CurrentDeviceUDID", udid]
    }

    /// Whether others hold devices here, as on a Mac joined to a hub.
    let shared: Bool
    /// Simulator's "Automatically Sync Pasteboard" preference, read at each start.
    var syncs: @Sendable () -> Bool = { SimulatorPasteboardSync.isOn() }
    /// Runs `program` with these arguments. A test records them and opens nothing.
    var run: @Sendable ([String]) throws -> Void = { try Self.launch($0) }
    /// Says why a window was not opened.
    var say: @Sendable (String) -> Void

    /// Why no window may be opened now; nil when one may. Opening Simulator.app starts its
    /// pasteboard sync, which would give this Mac's clipboard to whoever holds a simulator.
    var refusal: String? {
        guard shared, syncs() else { return nil }
        return "Simulator's window was not opened: Simulator syncs its pasteboard with this Mac's clipboard, "
            + "and others control simulators here. \(SimulatorPasteboardSync.turnOff); Tether does not change it."
    }

    func show(_ device: DeviceID) {
        if let refusal { return say(refusal) }
        do {
            try run(Self.arguments(udid: device.rawValue))
        } catch {
            say("Simulator's window could not be opened: \(error.localizedDescription)")
        }
    }

    /// Starts it and does not wait: a boot is over whether or not a window appears.
    static func launch(_ arguments: [String]) throws {
        let process = Process()
        process.executableURL = program
        process.arguments = arguments
        process.standardInput = FileHandle.nullDevice
        process.standardOutput = FileHandle.nullDevice
        process.standardError = FileHandle.nullDevice
        try process.run()
    }
}
