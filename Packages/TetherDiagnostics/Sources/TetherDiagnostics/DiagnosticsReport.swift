import Foundation

/// How a section went.
public enum SectionStatus: String, Codable, Sendable {
    /// Everything was collected.
    case ok
    /// Collected, with lines saying what could not be.
    case problems
    /// The source threw or ran out of time; the section only says so.
    case failed
    /// Not collected on purpose.
    case skipped
}

/// A file that will be in the zip, after scrubbing.
public struct DiagnosticFile: Sendable, Hashable {
    /// Path inside the diagnostics folder.
    public var path: String
    public var data: Data
    public var about: String

    public var size: Int { data.count }
}

/// One section of the export: what a source collected, scrubbed.
public struct DiagnosticSection: Sendable {
    public var id: String
    public var title: String
    public var summary: String
    public var status: SectionStatus
    public var files: [DiagnosticFile]
    public var problems: [String]
    public var notes: [String]
    public var metadata: [String: String]
}

/// What will be saved, for the app to show before it saves.
public struct DiagnosticsPreview: Sendable, Codable, Equatable {
    public struct File: Sendable, Codable, Equatable {
        public var name: String
        public var bytes: Int

        public init(name: String, bytes: Int) {
            self.name = name
            self.bytes = bytes
        }
    }

    public struct Section: Sendable, Codable, Equatable {
        public var id: String
        public var title: String
        public var status: SectionStatus
        public var files: [File]
        public var problems: [String]

        public init(id: String, title: String, status: SectionStatus, files: [File], problems: [String]) {
            self.id = id
            self.title = title
            self.status = status
            self.files = files
            self.problems = problems
        }
    }

    /// The folder inside the zip, `Tether Diagnostics <date>`.
    public var folderName: String
    public var sections: [Section]
    /// `README.txt` and `summary.json`.
    public var overview: [File]
    /// How many times each kind of thing was removed (by `ScrubKind` raw value), zero included.
    public var removed: [String: Int]

    public init(folderName: String, sections: [Section], overview: [File], removed: [String: Int]) {
        self.folderName = folderName
        self.sections = sections
        self.overview = overview
        self.removed = removed
    }

    /// Every file's path, `README.txt` and `summary.json` first.
    public var fileNames: [String] { overview.map(\.name) + sections.flatMap { $0.files.map(\.name) } }
    public var totalBytes: Int { overview.reduce(0) { $0 + $1.bytes } + sections.reduce(0) { $0 + $1.files.reduce(0) { $0 + $1.bytes } } }
}

/// Everything collected and scrubbed, ready to show and to save.
public struct DiagnosticsReport: Sendable {
    public let generatedAt: Date
    /// `Tether Diagnostics <date>`: the one folder inside the zip.
    public let folderName: String
    public let sections: [DiagnosticSection]
    /// `README.txt` and `summary.json`.
    public let overview: [DiagnosticFile]
    public let removed: [ScrubKind: Int]

    public var archiveName: String { folderName + ".zip" }

    public var preview: DiagnosticsPreview {
        DiagnosticsPreview(
            folderName: folderName,
            sections: sections.map { section in
                .init(
                    id: section.id, title: section.title, status: section.status,
                    files: section.files.map { .init(name: $0.path, bytes: $0.size) }, problems: section.problems)
            },
            overview: overview.map { .init(name: $0.path, bytes: $0.size) },
            removed: Dictionary(uniqueKeysWithValues: ScrubKind.allCases.map { ($0.rawValue, removed[$0] ?? 0) }))
    }

    /// The zip: one folder with the README, `summary.json` and every section's files.
    public func archive() -> Data {
        var entries = [ZipWriter.Entry(path: folderName + "/", data: Data(), modified: generatedAt)]
        for file in overview + sections.flatMap(\.files) {
            entries.append(ZipWriter.Entry(path: folderName + "/" + file.path, data: file.data, modified: generatedAt))
        }
        return ZipWriter.archive(entries)
    }

    /// Writes the zip, atomically, and returns where it went. `destination` is a `.zip` file (a
    /// folder's name is added when it is a folder, `.zip` when it has no extension).
    @discardableResult
    public func write(to destination: URL) throws -> URL {
        let fileManager = FileManager.default
        var target = destination
        var isFolder: ObjCBool = false
        if fileManager.fileExists(atPath: destination.filePath, isDirectory: &isFolder) {
            if isFolder.boolValue { target = destination.appending(path: archiveName) }
        } else if destination.hasDirectoryPath || destination.filePath.hasSuffix("/") {
            target = destination.appending(path: archiveName)
        }
        if target.pathExtension.lowercased() != "zip" { target = target.appendingPathExtension("zip") }
        try fileManager.createDirectory(at: target.deletingLastPathComponent(), withIntermediateDirectories: true)
        try archive().write(to: target, options: .atomic)
        return target
    }
}
