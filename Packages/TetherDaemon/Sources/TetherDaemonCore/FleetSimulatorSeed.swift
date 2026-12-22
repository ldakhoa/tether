import Darwin
import Foundation
import TetherCore
import TetherHubLink
import TetherSimulator

/// Makes one new simulator from the files of a saved one.
///
/// The files go into a folder of their own first, `FleetSeed`, which is a device set with the one
/// copied device. `simctl clone` then makes the worker's simulator from it, in the worker's own
/// set and with a new ID, and the copy is deleted. CoreSimulator is never given the saved device's
/// folder, so it cannot open, start or change it.
final class FleetSimulatorSeed: Sendable {
    /// Also read by `tether-fleet worker recover`, which removes a copy a killed worker left.
    static let component = "FleetSeed"

    typealias Copy = @Sendable (URL) throws -> FleetBaseline.Copy
    typealias Import = @Sendable (DeviceID, URL, String) async throws -> DeviceDescriptor
    typealias Delete = @Sendable (DeviceID, URL) async throws -> Void

    let directory: URL
    private let source: DeviceID
    private let copy: Copy
    private let importing: Import
    private let deleting: Delete
    private let copied: @Sendable (FleetBaseline.Copy) -> Void

    init(
        state: URL, source: String, copy: @escaping Copy, importing: @escaping Import, deleting: @escaping Delete,
        copied: @escaping @Sendable (FleetBaseline.Copy) -> Void = { _ in }
    ) {
        directory = state.appending(path: Self.component, directoryHint: .isDirectory)
        self.source = DeviceID(rawValue: source)
        self.copy = copy
        self.importing = importing
        self.deleting = deleting
        self.copied = copied
    }

    /// Copies the saved device's files. Nothing has been created in the worker's own set yet, so
    /// a failure here leaves a worker that can simply end.
    func stage() throws {
        guard UUID(uuidString: source.rawValue) != nil else {
            throw DaemonOptionError(message: "The saved device is not an iOS simulator.")
        }
        guard mkdir(directory.path, 0o700) == 0 else {
            throw DaemonOptionError(message: "Cannot make a copy of the saved device. Run tether-fleet worker recover, or inspect \(directory.path).")
        }
        do {
            copied(try copy(directory.appending(path: source.rawValue)))
        } catch {
            // The copy removed whatever it had made. Only an empty folder goes.
            _ = rmdir(directory.path)
            throw error
        }
    }

    /// The new simulator, made from the copy. The copy is gone afterwards, also after an error.
    func create(name: String) async throws -> DeviceDescriptor {
        do {
            let device = try await importing(source, directory, name)
            guard device.id != source else {
                throw DeviceError.operationFailed("The new Fleet simulator has the ID of the saved one. Inspect the device set.")
            }
            try await discard()
            return device
        } catch {
            try? await discard()
            throw error
        }
    }

    /// Removes the copy, which no process has started. Does nothing when there is none.
    func discard() async throws {
        var info = stat()
        guard lstat(directory.path, &info) == 0 else { return }
        guard info.st_mode & S_IFMT == S_IFDIR, info.st_uid == geteuid(), info.st_mode & 0o077 == 0 else {
            throw DaemonOptionError(message: "The copied device files were replaced. Inspect \(directory.path).")
        }
        if lstat(directory.appending(path: source.rawValue).path, &info) == 0 {
            try await deleting(source, directory)
        }
        try FileManager.default.removeItem(at: directory)
    }
}
