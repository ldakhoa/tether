import Dispatch
import Foundation
import Synchronization
import TetherCore
import TetherHost
import TetherSimulator

public struct DaemonOutput: Sendable {
    private static let outputLock = Mutex(())
    /// A closed reader (the `tether serve` that writes a service's log was killed) must not end
    /// the daemon in the middle of its cleanup: a failed write raises no SIGPIPE, and is dropped.
    private static let quietBrokenPipes: Void = {
        _ = fcntl(STDOUT_FILENO, F_SETNOSIGPIPE, 1)
        _ = fcntl(STDERR_FILENO, F_SETNOSIGPIPE, 1)
    }()
    private let json: Bool
    /// The fleet hub that also hears about the events it takes, once this Mac has joined one.
    let hub = DaemonHubEvents()
    let refusals = HostRefusals()

    public init(json: Bool) {
        self.json = json
    }

    public func emit(_ event: String, _ message: String, fields: [String: String] = [:]) {
        Self.outputLock.withLock { _ in
            _ = Self.quietBrokenPipes
            if json {
                guard let line = try? Self.jsonLine(event, message, fields: fields) else { return }
                try? FileHandle.standardOutput.write(contentsOf: line)
            } else {
                let handle = event == "started" || event == "stopped"
                    ? FileHandle.standardOutput : FileHandle.standardError
                try? handle.write(contentsOf: Data((Self.printable(message) + "\n").utf8))
            }
        }
        hub.forward(event, fields: fields)
    }

    static func jsonLine(_ event: String, _ message: String, fields: [String: String]) throws -> Data {
        var record = fields
        record["event"] = event
        record["message"] = message
        // Slots report independently. Order their reports on the Mac's monotonic clock.
        // A boot failure may be reported after shutdown. The hub never receives this time.
        if event == "simulator_sandbox_failed" || event == "simulator_sandbox_passed" {
            record["reported_uptime_ns"] = String(DispatchTime.now().uptimeNanoseconds)
        }
        var line = try JSONEncoder().encode(record)
        line.append(0x0A)
        return line
    }

    /// Text for a terminal, where a caller may have chosen part of it: whatever would move the
    /// cursor, hide text or change its direction shows as a replacement character. `singleLine`
    /// treats line breaks the same way.
    static func printable(_ text: String, singleLine: Bool = false) -> String {
        var shown = String.UnicodeScalarView()
        for scalar in text.unicodeScalars {
            let misleads = switch scalar.value {
            case 0x0A: singleLine
            case 0x09: false
            case 0x061C, 0x200E, 0x200F, 0x2028...0x202E, 0x2066...0x2069: true
            default: scalar.properties.generalCategory == .control
            }
            shown.append(misleads ? "\u{FFFD}" : scalar)
        }
        return String(shown)
    }
}

extension DaemonOutput {
    /// What the Mac did with a device nobody uses. Ids and words only, never a path.
    func idle(_ report: IdleDevices.Report) {
        switch report {
        case .shutDown(let id):
            emit("idle_shutdown", "Shut down \(id.rawValue), which nobody used.", fields: ["device": id.rawValue])
        case .deleted(let id):
            emit("idle_deleted", "Deleted \(id.rawValue), which Tether made here and nobody used.", fields: ["device": id.rawValue])
        case .kept(let id, let reason):
            emit("idle_kept", "Left the unused \(id.rawValue) alone: \(reason.sentence)",
                 fields: ["device": id.rawValue, "reason": reason.rawValue])
        }
    }

    /// A device that is not ready after `BootWatch.usual`, and the stage its boot is in.
    func bootStalled(_ device: DeviceID, stage: String = "booting") {
        emit("boot_stalled", "The device takes longer to start than usual.",
             fields: ["device": device.rawValue, "stage": stage])
    }

    /// A simulator that is not offered, or not any more, because it is not in its sandbox. The hub
    /// takes it as a problem of the simulators, with a code that says it is about the sandbox.
    func sandboxFailed(_ failure: SimulatorSandboxFailure, device: DeviceID?, wasRunning: Bool = false) {
        var fields = ["problem": "sandbox_\(failure.word)"]
        fields["device"] = device?.rawValue
        let message = if let device, wasRunning, failure == .processOutside {
            "\(device.rawValue) has a process outside its sandbox; stopping it."
        } else {
            failure.sentence
        }
        emit("simulator_sandbox_failed", message, fields: fields)
    }

    /// A device that is not made after `BootWatch.usualCreation`, and how it is made.
    func creationStalled(_ stage: DeviceRegistry.NewDevice) {
        emit("creation_stalled", "Making a device takes longer than usual.", fields: ["stage": stage.rawValue])
    }

    /// A disposable worker's device that is not deleted after `BootWatch.usualCleanup`. The device
    /// sessions tell the hub of a device that stays.
    func deletionStalled(_ device: DeviceID) {
        emit("cleanup_stalled", "Deleting the disposable device takes longer than usual.",
             fields: ["device": device.rawValue, "stage": "delete"])
    }
}
