import Foundation
import Synchronization
import TetherAgent
import TetherCore
import TetherRecording
import TetherRemoteHost

/// Tether's own settings in the standalone host, for `get_tether_settings`, `set_tether_setting`,
/// `tether settings` and a paired browser's Settings window.
///
/// The host offers only the settings that change what it does itself; the others of the app's
/// list belong to its window (appearance, the menu bar item, the mirror's frame and touches, the
/// clipboard, the request sound, screenshots and recordings drawn inside the device, which need
/// the app's device artwork), so they are not offered here and the core refuses them:
///
/// - `slim_simulators`: each simulator the host boots (for an agent, the command-line tool or a
///   browser) starts without optional background services, through `SimulatorBackend`'s
///   `bootsSlim`. Takes effect at the next boot.
/// - `recording_format`: the movie format of the recordings the host makes. Takes effect at the
///   next recording.
///
/// Values are kept in `Settings.json` in the host's state folder, written whole and atomically,
/// and read when the host starts; a missing or unreadable file means the defaults, which are
/// the app's. Diagnostics export is not offered: it collects Tether.app's own logs and state.
///
/// It also sets up control of a real iPhone or iPad for `set_up_device_control` and
/// `remove_device_control` (`tether control on` and `off`), through `DaemonPhysicalDevices`,
/// which keeps the choices in `DeviceControl.json`.
public final class DaemonAppControl: AgentAppControl {
    /// A setting this host offers: the key the tools use.
    enum Key: String, CaseIterable {
        case slimSimulators = "slim_simulators"
        case recordingFormat = "recording_format"
    }

    /// What `Settings.json` holds.
    struct Values: Codable, Equatable {
        var slimSimulators = true
        var recordingFormat = RecordingOptions.Container.mp4
        // An explicit switch takes precedence over older per-app permissions.
        var jevEnabled: Bool?
        var jevBundleID: String?
        /// The paired browser's `run_goal` switch; nil until it was used.
        var runGoal: Bool?

        enum CodingKeys: String, CodingKey {
            case slimSimulators = "slim_simulators"
            case recordingFormat = "recording_format"
            case jevEnabled = "jev_enabled"
            case jevBundleID = "jev_bundle_id"
            case runGoal = "run_goal"
        }

        init() {}

        /// Reads what it can: a value that is missing or not understood keeps its default.
        init(from decoder: any Decoder) throws {
            let container = try decoder.container(keyedBy: CodingKeys.self)
            jevEnabled = try? container.decodeIfPresent(Bool.self, forKey: .jevEnabled)
            jevBundleID = try? container.decodeIfPresent(String.self, forKey: .jevBundleID)
            runGoal = try? container.decodeIfPresent(Bool.self, forKey: .runGoal)
            if let slim = try? container.decodeIfPresent(Bool.self, forKey: .slimSimulators) {
                slimSimulators = slim
            }
            if let format = try? container.decodeIfPresent(String.self, forKey: .recordingFormat),
               let known = RecordingOptions.Container(rawValue: format) {
                recordingFormat = known
            }
        }

        func encode(to encoder: any Encoder) throws {
            var container = encoder.container(keyedBy: CodingKeys.self)
            try container.encode(slimSimulators, forKey: .slimSimulators)
            try container.encode(recordingFormat.rawValue, forKey: .recordingFormat)
            try container.encodeIfPresent(jevEnabled, forKey: .jevEnabled)
            try container.encodeIfPresent(jevBundleID, forKey: .jevBundleID)
            try container.encodeIfPresent(runGoal, forKey: .runGoal)
        }
    }

    private let file: URL
    private let values: Mutex<Values>
    /// Real iPhones and iPads and the registry that lists them, for setting up control; nil when
    /// the host has none (`--demo`, `--android-only`).
    private let devices = Mutex<(physical: DaemonPhysicalDevices, registry: DeviceRegistry)?>(nil)

    /// - Parameter file: where the values are kept, `Settings.json` in the state folder.
    public init(file: URL) {
        self.file = file
        let stored = (try? Data(contentsOf: file)).flatMap { try? JSONDecoder().decode(Values.self, from: $0) }
        values = Mutex(stored ?? Values())
    }

    /// Whether simulators the host boots start slim.
    public var slimSimulators: Bool { values.withLock(\.slimSimulators) }

    /// Browser-only authorization, deliberately outside the general MCP settings list.
    var jevScope: JevScope {
        let current = values.withLock { $0 }
        return JevScope(
            enabled: current.jevEnabled,
            legacyBundleID: current.jevBundleID ?? ProcessInfo.processInfo.environment["TETHER_JEV_BUNDLE_ID"]
        )
    }

    func setJevEnabled(_ enabled: Bool) throws {
        try values.withLock { current in
            var next = current
            next.jevEnabled = enabled
            next.jevBundleID = nil
            try save(next)
            current = next
        }
    }

    /// Whether the host offers `run_goal` when it starts: `--run-goal` turns it on, and otherwise
    /// the paired browser's last choice holds. Never with `--demo`, whose devices are pictures. A
    /// Mac joined to a Fleet hub goes by the flag alone: its browser is the hub's and has no
    /// switch, so a choice kept from before it joined could not be undone there.
    ///
    /// Like Jev's switch, it is outside the settings agents read and change (`settings()`): the
    /// core refuses `run_goal` to `set_tether_setting`, and only a paired browser changes it.
    func runGoalAtStart(_ options: DaemonOptions) -> Bool {
        guard !options.demo else { return false }
        return options.runGoal || (options.hub == nil && values.withLock(\.runGoal) == true)
    }

    /// Keeps the paired browser's `run_goal` choice for the next start.
    func setRunGoal(_ enabled: Bool) throws {
        try values.withLock { current in
            var next = current
            next.runGoal = enabled
            try save(next)
            current = next
        }
    }

    /// The movie format of the host's recordings.
    public var recordingFormat: RecordingOptions.Container { values.withLock(\.recordingFormat) }

    // MARK: AgentAppControl

    public func settings() async throws -> [AgentSetting] {
        let current = values.withLock { $0 }
        return Key.allCases.map { key in
            switch key {
            case .slimSimulators: AgentSetting(key: key.rawValue, value: String(current.slimSimulators))
            case .recordingFormat: AgentSetting(key: key.rawValue, value: current.recordingFormat.rawValue)
            }
        }
    }

    public func change(_ name: String, to value: String) async throws -> String {
        guard let key = Key(rawValue: name) else {
            // The core refuses these first; this is the second check.
            throw AgentAppRefusal("This Tether does not have the \(name) setting; get_tether_settings lists the ones it has.")
        }
        let value = value.lowercased()
        try values.withLock { current in
            var next = current
            switch key {
            case .slimSimulators:
                guard let isOn = Bool(value) else { throw AgentAppRefusal("slim_simulators takes true or false, not \"\(value)\".") }
                next.slimSimulators = isOn
            case .recordingFormat:
                guard let format = RecordingOptions.Container(rawValue: value) else {
                    let words = RecordingOptions.Container.allCases.map(\.rawValue).joined(separator: ", ")
                    throw AgentAppRefusal("recording_format takes one of \(words), not \"\(value)\".")
                }
                next.recordingFormat = format
            }
            // Written before it becomes current, so a failed write changes nothing.
            try save(next)
            current = next
        }
        switch key {
        case .slimSimulators: return "The standalone host uses it from the next simulator it starts."
        case .recordingFormat: return "The standalone host uses it from the next recording."
        }
    }

    public var exportsDiagnostics: Bool { false }

    public func exportDiagnostics(into folder: URL) async throws -> AgentDiagnosticsExport {
        // Not offered (`exportsDiagnostics`), so the core never asks; refuse if it ever does.
        throw AgentAppRefusal("Exporting diagnostics needs Tether.app: Help ▸ Export Diagnostics… there.")
    }

    /// Lets the host set up control of the real devices `physical` lists in `registry`.
    func attach(_ physical: DaemonPhysicalDevices, registry: DeviceRegistry) {
        devices.withLock { $0 = (physical, registry) }
    }

    public var offersDeviceControl: Bool { devices.withLock { $0 != nil } }

    public func setUpDeviceControl(deviceID: String, team: String?, bundlePrefix: String?) async throws -> String {
        let (physical, registry) = try attached()
        return try await physical.setUpControl(of: DeviceID(rawValue: deviceID), team: team, bundlePrefix: bundlePrefix, in: registry)
    }

    public func removeDeviceControl(deviceID: String) async throws -> String {
        let (physical, registry) = try attached()
        return try await physical.removeControl(of: DeviceID(rawValue: deviceID), in: registry)
    }

    private func attached() throws -> (DaemonPhysicalDevices, DeviceRegistry) {
        guard let devices = devices.withLock({ $0 }) else {
            // Not offered then (`offersDeviceControl`), so the core never asks.
            throw AgentAppRefusal("This standalone host serves no real devices.")
        }
        return devices
    }

    /// Writes `next` to the file, whole and atomically.
    private func save(_ next: Values) throws(AgentAppRefusal) {
        let encoder = JSONEncoder()
        encoder.outputFormatting = [.prettyPrinted, .sortedKeys]
        do {
            try FileManager.default.createDirectory(at: file.deletingLastPathComponent(), withIntermediateDirectories: true)
            try encoder.encode(next).write(to: file, options: .atomic)
        } catch {
            throw AgentAppRefusal("Could not save the setting: \(error.localizedDescription)")
        }
    }
}
