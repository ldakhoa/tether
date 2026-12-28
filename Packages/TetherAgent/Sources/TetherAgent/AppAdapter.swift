import Foundation
internal import TetherCoreFFI

/// One of Tether's settings as an agent reads it: the key the tools use and its current value as
/// text (`true` or `false` for a switch, the choice's name for a menu).
public struct AgentSetting: Equatable, Sendable {
    public var key: String
    public var value: String

    public init(key: String, value: String) {
        self.key = key
        self.value = value
    }
}

/// One part of a diagnostics export, as the agent is told about it.
public struct AgentDiagnosticsSection: Equatable, Sendable {
    public var title: String
    /// A short word: how the collection went.
    public var status: String
    /// How many files the section put in the zip.
    public var files: Int

    public init(title: String, status: String, files: Int) {
        self.title = title
        self.status = status
        self.files = files
    }
}

/// A diagnostics zip that was written, and what it holds.
public struct AgentDiagnosticsExport: Equatable, Sendable {
    /// Where the zip is.
    public var url: URL
    public var bytes: Int
    public var sections: [AgentDiagnosticsSection]

    public init(url: URL, bytes: Int, sections: [AgentDiagnosticsSection]) {
        self.url = url
        self.bytes = bytes
        self.sections = sections
    }
}

/// Why the app could not do what an agent asked, as a sentence the agent reads.
public struct AgentAppRefusal: LocalizedError, Equatable, Sendable {
    public var message: String
    public init(_ message: String) { self.message = message }
    public var errorDescription: String? { message }
}

/// The app's own settings and diagnostics, for `get_tether_settings`, `set_tether_setting` and
/// `export_diagnostics`. The core decides which keys an agent may change and has already asked
/// the person; an implementation applies the change to the models Settings uses, refuses any key
/// outside the allowed ones again, and says what happened in a sentence. Throw `AgentAppRefusal`
/// (or any error) to refuse.
public protocol AgentAppControl: AnyObject, Sendable {
    /// The current value of every setting an agent may change that this host offers. A host
    /// without a window leaves out the ones that mean nothing to it; those are neither listed nor
    /// changed there.
    @MainActor func settings() async throws -> [AgentSetting]
    /// Change one, as if the person had in Settings. `value` is already checked by the core.
    @MainActor func change(_ key: String, to value: String) async throws -> String
    /// Write the scrubbed diagnostics zip into `folder` (which exists), without opening a window
    /// or showing anything in Finder.
    @MainActor func exportDiagnostics(into folder: URL) async throws -> AgentDiagnosticsExport
    /// Whether `exportDiagnostics(into:)` writes anything. When it does not, `export_diagnostics`
    /// is not offered. True unless an implementation says otherwise.
    nonisolated var exportsDiagnostics: Bool { get }
    /// Whether this host sets up control of a real iPhone or iPad for an agent
    /// (`set_up_device_control`, `remove_device_control`). False unless an implementation says
    /// otherwise: the app does it from its window.
    nonisolated var offersDeviceControl: Bool { get }
    /// Build, sign and install the test runner on the device and start it, after the person
    /// approved. `team` and `bundlePrefix` are nil for the ones used last. Answer with a sentence.
    func setUpDeviceControl(deviceID: String, team: String?, bundlePrefix: String?) async throws -> String
    /// Remove control. Return a diagnostic if uninstalling the runner failed after consent was removed.
    func removeDeviceControl(deviceID: String) async throws -> String?
}

extension AgentAppControl {
    public nonisolated var exportsDiagnostics: Bool { true }
    public nonisolated var offersDeviceControl: Bool { false }

    public func setUpDeviceControl(deviceID: String, team: String?, bundlePrefix: String?) async throws -> String {
        throw AgentAppRefusal("This Tether sets up control from its window: select the device and choose Set Up Control….")
    }

    public func removeDeviceControl(deviceID: String) async throws -> String? {
        throw AgentAppRefusal("This Tether removes control from its window: select the device, choose Set Up Control… and then Remove Control.")
    }
}

/// `AgentAppControl` as the core's app host.
final class AppAdapter: FfiAppHost {
    private let control: any AgentAppControl

    init(_ control: any AgentAppControl) {
        self.control = control
    }

    func readSettings() async throws -> [FfiSettingReading] {
        do {
            return try await control.settings().map { FfiSettingReading(key: $0.key, value: $0.value) }
        } catch {
            throw FfiAppError.Refused(message: error.localizedDescription)
        }
    }

    func changeSetting(key: String, value: String) async throws -> String {
        do {
            return try await control.change(key, to: value)
        } catch {
            throw FfiAppError.Refused(message: error.localizedDescription)
        }
    }

    func exportsDiagnostics() -> Bool {
        control.exportsDiagnostics
    }

    func offersDeviceControl() -> Bool {
        control.offersDeviceControl
    }

    func setUpDeviceControl(deviceId: String, team: String?, bundlePrefix: String?) async throws -> String {
        do {
            return try await control.setUpDeviceControl(deviceID: deviceId, team: team, bundlePrefix: bundlePrefix)
        } catch {
            throw FfiAppError.Refused(message: error.localizedDescription)
        }
    }

    func removeDeviceControl(deviceId: String) async throws -> String? {
        do {
            return try await control.removeDeviceControl(deviceID: deviceId)
        } catch {
            throw FfiAppError.Refused(message: error.localizedDescription)
        }
    }

    func exportDiagnostics(folder: String) async throws -> FfiDiagnosticsExport {
        do {
            let written = try await control.exportDiagnostics(into: URL(fileURLWithPath: folder, isDirectory: true))
            return FfiDiagnosticsExport(
                path: written.url.path,
                bytes: UInt64(max(written.bytes, 0)),
                sections: written.sections.map {
                    FfiDiagnosticsSection(title: $0.title, status: $0.status, files: UInt32(clamping: $0.files))
                }
            )
        } catch {
            throw FfiAppError.Refused(message: error.localizedDescription)
        }
    }
}
