import Foundation
import TetherCore

/// Works out which file a recording is written to.
struct OutputLocation {
    enum Target {
        /// The recorder picks the file name inside `directory`.
        case generated(directory: URL)
        /// The caller named the file.
        case explicit(URL)
    }

    var target: Target
    var container: RecordingOptions.Container

    /// Checks `requested` against `options` and creates the folders the movie will live in.
    static func plan(requested: URL?, options: RecordingOptions) throws -> OutputLocation {
        let fileManager = FileManager.default
        guard let requested else {
            try createDirectory(options.directory)
            return OutputLocation(target: .generated(directory: options.directory), container: options.container)
        }
        guard requested.isFileURL else {
            throw DeviceError.operationFailed("A recording can only be saved to a file on this Mac.")
        }
        var isDirectory: ObjCBool = false
        if requested.hasDirectoryPath || (fileManager.fileExists(atPath: requested.path, isDirectory: &isDirectory) && isDirectory.boolValue) {
            try createDirectory(requested)
            return OutputLocation(target: .generated(directory: requested), container: options.container)
        }
        let pathExtension = requested.pathExtension
        var file = requested
        let container: RecordingOptions.Container
        if pathExtension.isEmpty {
            container = options.container
            file = requested.appendingPathExtension(container.fileExtension)
        } else if let known = RecordingOptions.Container(fileExtension: pathExtension) {
            container = known
        } else {
            throw DeviceError.operationFailed("A recording can be saved as a .mp4 or .mov file, not .\(pathExtension).")
        }
        try createDirectory(file.deletingLastPathComponent())
        return OutputLocation(target: .explicit(file), container: container)
    }

    /// The file to write. `reserved` holds files other recordings under way are using.
    func resolve(deviceName: String, reserved: Set<String>, date: Date, writeIndex: Bool) throws -> URL {
        let fileManager = FileManager.default
        func isTaken(_ url: URL) -> Bool {
            reserved.contains(Self.key(for: url)) || fileManager.fileExists(atPath: url.path)
        }
        switch target {
        case .explicit(let url):
            let targets = writeIndex ? [url, RecordingIndex.sidecarURL(for: url)] : [url]
            if let taken = targets.first(where: isTaken) {
                throw DeviceError.operationFailed("There is already a file at \(taken.path). Choose another name or delete it first.")
            }
            return url
        case .generated(let directory):
            let base = "\(Self.sanitized(deviceName)) \(Self.dayFormatter(date)) at \(Self.timeFormatter(date))"
            var number = 1
            while true {
                let name = number == 1 ? base : "\(base) \(number)"
                let candidate = directory.appending(path: "\(name).\(container.fileExtension)", directoryHint: .notDirectory)
                if !isTaken(candidate), !writeIndex || !isTaken(RecordingIndex.sidecarURL(for: candidate)) { return candidate }
                number += 1
            }
        }
    }

    static func key(for url: URL) -> String {
        // The default macOS volume ignores case, so two names that differ only in case collide.
        url.standardizedFileURL.path.lowercased()
    }

    /// `name` with every character a file name cannot hold replaced, and never empty.
    static func sanitized(_ name: String) -> String {
        let forbidden = CharacterSet(charactersIn: "/:\\*?\"<>|").union(.controlCharacters).union(.newlines)
        var result = ""
        for scalar in name.unicodeScalars {
            result.unicodeScalars.append(forbidden.contains(scalar) ? "-" : scalar)
        }
        result = result.trimmingCharacters(in: .whitespaces)
        // A leading dot would hide the movie in Finder.
        while result.hasPrefix(".") { result.removeFirst() }
        // File names top out at 255 bytes; leave room for the date, number and extension.
        while result.utf8.count > 120 { result.removeLast() }
        result = result.trimmingCharacters(in: .whitespaces)
        return result.isEmpty ? "Device" : result
    }

    private static func dayFormatter(_ date: Date) -> String { format(date, "yyyy-MM-dd") }
    private static func timeFormatter(_ date: Date) -> String { format(date, "HH.mm.ss") }

    private static func format(_ date: Date, _ pattern: String) -> String {
        let formatter = DateFormatter()
        formatter.locale = Locale(identifier: "en_US_POSIX")
        formatter.calendar = Calendar(identifier: .gregorian)
        formatter.dateFormat = pattern
        return formatter.string(from: date)
    }

    private static func createDirectory(_ url: URL) throws {
        do {
            try FileManager.default.createDirectory(at: url, withIntermediateDirectories: true)
        } catch {
            throw DeviceError.operationFailed("Could not create the folder \(url.path): \(error.localizedDescription)")
        }
    }
}
