import Foundation
import TetherCore

/// Copies what a simulator in a sandbox has to read into the one folder of Tether it can.
///
/// The device's own folders would do for reading, but programs on the device can change them: a
/// link in the right moment would send Tether's copy to another place on the Mac.
struct SimulatorStaging: Sendable {
    /// Nil for a device without a sandbox, which reads the files where they are.
    let directory: URL?

    struct Copies: Sendable {
        let paths: [String]
        fileprivate let folder: URL?

        func remove() {
            if let folder { try? FileManager.default.removeItem(at: folder) }
        }
    }

    func copies(of files: [URL]) async throws -> Copies {
        guard let directory else { return Copies(paths: files.map(\.path), folder: nil) }
        let folder = directory.appending(path: UUID().uuidString, directoryHint: .isDirectory)
        return try await runBlocking(on: .global(qos: .userInitiated)) {
            do {
                try FileManager.default.createDirectory(at: folder, withIntermediateDirectories: false, attributes: [.posixPermissions: 0o700])
                let paths = try files.enumerated().map { index, file in
                    // A folder each: two files may have the same name.
                    let place = folder.appending(path: String(index), directoryHint: .isDirectory)
                    try FileManager.default.createDirectory(at: place, withIntermediateDirectories: false)
                    let copy = place.appending(path: file.lastPathComponent)
                    try FileManager.default.copyItem(at: file.resolvingSymlinksInPath(), to: copy)
                    return copy.path
                }
                return Copies(paths: paths, folder: folder)
            } catch {
                try? FileManager.default.removeItem(at: folder)
                throw DeviceError.operationFailed("Could not copy the files for the simulator in its sandbox: \(error.localizedDescription)")
            }
        }
    }
}
