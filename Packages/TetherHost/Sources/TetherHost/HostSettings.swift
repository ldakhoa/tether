import TetherAgent
import TetherRecording

/// The settings an agent can change on either host. Each host reads a snapshot from its own
/// store and commits changes there. Browser permissions and secrets never enter this list.
public struct HostSettings: Equatable, Sendable {
    public enum Key: String, CaseIterable, Sendable {
        case slimSimulators = "slim_simulators"
        case recordingFormat = "recording_format"
    }

    public var slimSimulators: Bool
    public var recordingFormat: RecordingOptions.Container

    public init(slimSimulators: Bool = true, recordingFormat: RecordingOptions.Container = .mp4) {
        self.slimSimulators = slimSimulators
        self.recordingFormat = recordingFormat
    }

    public var readings: [AgentSetting] {
        Key.allCases.map { key in
            switch key {
            case .slimSimulators: AgentSetting(key: key.rawValue, value: String(slimSimulators))
            case .recordingFormat: AgentSetting(key: key.rawValue, value: recordingFormat.rawValue)
            }
        }
    }

    public mutating func change(_ key: Key, to value: String, title: String? = nil) throws(AgentAppRefusal) {
        let name = title ?? key.rawValue
        let value = value.lowercased()
        switch key {
        case .slimSimulators:
            guard let enabled = Bool(value) else { throw AgentAppRefusal("\(name) takes true or false, not \"\(value)\".") }
            slimSimulators = enabled
        case .recordingFormat:
            guard let format = RecordingOptions.Container(rawValue: value) else {
                let choices = RecordingOptions.Container.allCases.map(\.rawValue).joined(separator: ", ")
                throw AgentAppRefusal("\(name) takes one of \(choices), not \"\(value)\".")
            }
            recordingFormat = format
        }
    }
}
