import Foundation
import Synchronization
import TetherCore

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

    public init(json: Bool) {
        self.json = json
    }

    public func emit(_ event: String, _ message: String, fields: [String: String] = [:]) {
        Self.outputLock.withLock { _ in
            _ = Self.quietBrokenPipes
            if json {
                var record = fields
                record["event"] = event
                record["message"] = message
                guard var line = try? JSONEncoder().encode(record) else { return }
                line.append(0x0A)
                try? FileHandle.standardOutput.write(contentsOf: line)
            } else {
                let handle = event == "started" || event == "stopped"
                    ? FileHandle.standardOutput : FileHandle.standardError
                try? handle.write(contentsOf: Data((Self.printable(message) + "\n").utf8))
            }
        }
        hub.forward(event, fields: fields)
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
    /// A device that is not ready after `BootWatch.usual`, and the stage its boot is in.
    func bootStalled(_ device: DeviceID, stage: String = "booting") {
        emit("boot_stalled", "The device takes longer to start than usual.",
             fields: ["device": device.rawValue, "stage": stage])
    }
}
