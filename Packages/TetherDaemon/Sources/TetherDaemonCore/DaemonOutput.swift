import Foundation
import Synchronization

public struct DaemonOutput: Sendable {
    private static let outputLock = Mutex(())
    private let json: Bool

    public init(json: Bool) {
        self.json = json
    }

    public func emit(_ event: String, _ message: String, fields: [String: String] = [:]) {
        Self.outputLock.withLock { _ in
            if json {
                var record = fields
                record["event"] = event
                record["message"] = message
                guard var line = try? JSONEncoder().encode(record) else { return }
                line.append(0x0A)
                FileHandle.standardOutput.write(line)
            } else {
                let handle = event == "started" || event == "stopped"
                    ? FileHandle.standardOutput : FileHandle.standardError
                handle.write(Data((message + "\n").utf8))
            }
        }
    }
}
