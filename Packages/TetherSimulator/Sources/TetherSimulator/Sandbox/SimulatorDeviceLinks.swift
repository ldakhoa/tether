import Foundation
import TetherCore

/// Finds symbolic links in the part of a path that programs on a simulator can change.
///
/// Tether itself is not in the device's sandbox. A few of its tools read or write files in the
/// device's folder from the Mac, and an app could put a link there that leads them to a file of
/// the user. For a device in a sandbox such a path is refused.
enum SimulatorDeviceLinks {
    /// Whether a part of `path` below `dataPath` is a link. Parts that do not exist are none.
    static func lead(_ path: String, outOf dataPath: String) -> Bool {
        guard let root = try? SimulatorSandbox.realFolder(dataPath) else { return true }
        var rest: Substring
        // simctl may answer with the real path or with the one the device set was opened with.
        if path.hasPrefix(root + "/") {
            rest = path.dropFirst(root.count + 1)
        } else if path.hasPrefix(dataPath + "/") {
            rest = path.dropFirst(dataPath.count + 1)
        } else {
            return true
        }
        while rest.hasSuffix("/") { rest.removeLast() }
        var current = root
        for part in rest.split(separator: "/") {
            guard part != "..", part != "." else { return true }
            current += "/" + part
            var facts = stat()
            guard lstat(current, &facts) == 0 else { return errno != ENOENT }
            if facts.st_mode & S_IFMT == S_IFLNK { return true }
        }
        return false
    }
}

extension SimulatorSession {
    /// Throws when a device in a sandbox has a link in one of these paths. A path that does not
    /// start with a slash is one in the device's data folder.
    func refuseLinks(_ paths: String...) throws {
        guard stagingDirectory != nil else { return }
        guard let data = bridgeDevice.info().dataPath else { throw DeviceError.operationFailed("Simulator data unavailable.") }
        for path in paths where SimulatorDeviceLinks.lead(path.hasPrefix("/") ? path : data + "/" + path, outOf: data) {
            throw DeviceError.operationFailed("A link on the simulator leads out of its folder, which its sandbox does not allow.")
        }
    }
}
