import Darwin
import Foundation

/// A probe's socket found in a device's folder, with what its `<pid>.json` says.
struct ProbeEntry: Sendable {
    var processID: Int32
    var socketPath: String
    var infoPath: String
    var info: WireInfoFile?
}

/// Finds probe sockets in a device's folder and removes the ones whose process has ended.
struct ProbeDiscovery: Sendable {
    var folder: ViewProbeSocketFolder
    /// Whether a process is still running. Simulator apps are processes of this Mac.
    var isProcessAlive: @Sendable (Int32) -> Bool = ProbeDiscovery.processIsAlive

    /// `kill(pid, 0)`: alive unless the process does not exist.
    static let processIsAlive: @Sendable (Int32) -> Bool = { pid in
        pid > 0 && (kill(pid, 0) == 0 || errno == EPERM)
    }

    /// How long a device's folder must have been left alone before listing another device may
    /// remove it: a folder prepared for a launch is younger than this while the app starts.
    var idleFolderAge: TimeInterval = 600

    /// The process id a probe file is named after: `<pid>.sock` or `<pid>.json`.
    static func processID(inFileName name: String) -> Int32? {
        guard name.hasSuffix(".sock") || name.hasSuffix(".json"), let pid = Int32(name.dropLast(5)), pid > 0 else {
            return nil
        }
        return pid
    }

    /// The live entries for `device`, newest process last. Files of ended processes are deleted,
    /// here and in the other devices' folders; another device's folder left holding nothing is
    /// removed once it has been idle for `idleFolderAge`.
    func entries(on device: ViewProbeDevice) -> [ProbeEntry] {
        let directory = folder.directory(for: device)
        removeEndedProcesses(besides: directory)
        guard let names = try? FileManager.default.contentsOfDirectory(atPath: directory.path) else { return [] }
        // An info file left without its socket by an ended process.
        for name in names where name.hasSuffix(".json") {
            guard let pid = Self.processID(inFileName: name), !isProcessAlive(pid) else { continue }
            unlink(directory.appending(path: name).path)
        }
        var entries: [ProbeEntry] = []
        for name in names where name.hasSuffix(".sock") {
            guard let pid = Int32(name.dropLast(5)), pid > 0 else { continue }
            let socketPath = directory.appending(path: name).path
            let infoPath = directory.appending(path: "\(pid).json").path
            if !isProcessAlive(pid) {
                unlink(socketPath)
                unlink(infoPath)
                continue
            }
            let info = FileManager.default.contents(atPath: infoPath).flatMap { try? JSONDecoder().decode(WireInfoFile.self, from: $0) }
            // A process id reused by an unrelated process: the info file names another one.
            if let info, info.processID != pid { continue }
            if let udid = info?.simulatorUDID, udid.caseInsensitiveCompare(device.id) != .orderedSame { continue }
            entries.append(ProbeEntry(processID: pid, socketPath: socketPath, infoPath: infoPath, info: info))
        }
        return entries.sorted { ($0.info?.startedAt ?? 0, $0.processID) < ($1.info?.startedAt ?? 0, $1.processID) }
    }

    /// Deletes the files of ended processes in every device folder but `listed`, and removes a
    /// folder they leave empty unless it was touched within `idleFolderAge`. Only the probe's own
    /// files are deleted; a folder holding anything else stays.
    func removeEndedProcesses(besides listed: URL) {
        let fileManager = FileManager.default
        guard
            let folders = try? fileManager.contentsOfDirectory(
                at: folder.root, includingPropertiesForKeys: [.isDirectoryKey, .contentModificationDateKey])
        else { return }
        let listedPath = listed.standardizedFileURL.path
        for directory in folders where directory.standardizedFileURL.path != listedPath {
            let values = try? directory.resourceValues(forKeys: [.isDirectoryKey, .contentModificationDateKey])
            guard values?.isDirectory == true, let names = try? fileManager.contentsOfDirectory(atPath: directory.path)
            else { continue }
            // Read before deleting, which touches the folder.
            let modified = values?.contentModificationDate ?? .distantFuture
            var kept = 0
            for name in names {
                if let pid = Self.processID(inFileName: name), !isProcessAlive(pid) {
                    unlink(directory.appending(path: name).path)
                } else {
                    kept += 1
                }
            }
            if kept == 0, Date().timeIntervalSince(modified) > idleFolderAge {
                rmdir(directory.path)
            }
        }
    }
}
