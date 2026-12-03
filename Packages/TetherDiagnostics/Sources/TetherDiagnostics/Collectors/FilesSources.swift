import Foundation

/// Crash reports in `~/Library/Logs/DiagnosticReports` whose process is one of Tether's: the
/// newest ten from the last thirty days.
public struct CrashReportsSource: DiagnosticSource {
    public let id = "crash-reports"
    public let title = "Crash reports"
    public let summary = "Tether's crash reports from the last 30 days (the newest ten), scrubbed like everything else."
    public let primaryFile = "crash-reports.txt"

    public init() {}

    /// Reports longer than this are cut (the start is kept: it holds the exception and the crashed thread).
    static let sizeLimit = 1024 * 1024

    public func collect(_ context: SourceContext) async throws -> SourceOutput {
        let configuration = context.configuration
        var lines = Lines()
        let folder = configuration.diagnosticReportsPath.map(context.resolve) ?? context.home + "/Library/Logs/DiagnosticReports"
        let cutoff = context.now.addingTimeInterval(-Double(configuration.crashReportDays) * 86400)
        lines.heading("Crash reports (last \(configuration.crashReportDays) days)")

        var files: [SourceFile] = []
        let url = URL(filePath: folder, directoryHint: .isDirectory)
        let entries: [URL]
        do {
            entries = try FileManager.default.contentsOfDirectory(
                at: url, includingPropertiesForKeys: [.contentModificationDateKey, .isRegularFileKey, .fileSizeKey])
        } catch {
            let missing = (error as NSError).code == NSFileReadNoSuchFileError
            if missing { lines.add("No crash report folder.") } else { lines.failure("Reading the crash report folder", error.localizedDescription) }
            return SourceOutput(
                files: [lines.file(primaryFile, about: "Tether's crash reports.")], problems: lines.problems)
        }

        let candidates = entries.compactMap { entry -> (URL, Date)? in
            guard let values = try? entry.resourceValues(forKeys: [.contentModificationDateKey, .isRegularFileKey]),
                values.isRegularFile == true, let date = values.contentModificationDate, date >= cutoff,
                Self.isTether(entry.lastPathComponent, processNames: configuration.processNames)
            else { return nil }
            return (entry, date)
        }
        let newest = candidates.sorted { $0.1 > $1.1 }.prefix(configuration.crashReportLimit)
        if newest.isEmpty {
            lines.add("None.")
        } else {
            lines.add("Each report's crash reporter key, code-signing team and session identifiers are replaced by <removed>.")
        }
        for (entry, date) in newest {
            do {
                var data = try Data(contentsOf: entry)
                var cut = false
                if data.count > Self.sizeLimit {
                    data = data.prefix(Self.sizeLimit)
                    cut = true
                }
                let text = Self.removeIdentifyingFields(String(decoding: data, as: UTF8.self))
                    + (cut ? "\n[cut at \(formatBytes(Int64(Self.sizeLimit)))]\n" : "")
                files.append(
                    SourceFile(
                        name: "crash-reports/" + entry.lastPathComponent, text: text,
                        about: "A crash report from \(formatDate(date))."))
                lines.add("\(formatDate(date))  \(entry.lastPathComponent)\(cut ? "  (cut)" : "")")
            } catch {
                lines.failure(entry.lastPathComponent, "could not be read (\(error.localizedDescription))")
            }
        }
        files.insert(lines.file(primaryFile, about: "The crash reports included, newest first."), at: 0)
        return SourceOutput(files: files, problems: lines.problems)
    }

    /// Fields of a crash report that identify the Mac or the developer, not the crash: the crash
    /// reporter key (the same for every report from this Mac), the code-signing team, and the boot
    /// and sleep-wake session identifiers. JSON (`.ips`) and the older text form (`.crash`).
    static let identifyingJSONFields = ["crashReporterKey", "codeSigningTeamID", "teamID", "sleepWakeUUID", "bootSessionUUID"]
    static let identifyingTextFields = ["CrashReporter Key", "Sleep/Wake UUID", "Team ID", "Boot Session UUID"]

    /// The report with the values of `identifyingJSONFields` and `identifyingTextFields` replaced
    /// by `<removed>`.
    static func removeIdentifyingFields(_ text: String) -> String {
        var result = text
        let json = identifyingJSONFields.map(NSRegularExpression.escapedPattern(for:)).joined(separator: "|")
        let plain = identifyingTextFields.map(NSRegularExpression.escapedPattern(for:)).joined(separator: "|")
        let rules: [(String, NSRegularExpression.Options, String)] = [
            (#""(\#(json))"(\s*:\s*)"[^"]*""#, [], #""$1"$2"<removed>""#),
            (#"^(\#(plain)):([ \t]*)\S.*$"#, [.anchorsMatchLines], "$1:$2<removed>"),
        ]
        for (pattern, options, template) in rules {
            guard let regex = try? NSRegularExpression(pattern: pattern, options: options) else { continue }
            result = regex.stringByReplacingMatches(
                in: result, range: NSRange(result.startIndex..., in: result), withTemplate: template)
        }
        return result
    }

    /// `Tether-2026-12-03-101010.ips`, `tether-mcp_2026-….crash`, `Tether.crash`.
    static func isTether(_ fileName: String, processNames: [String]) -> Bool {
        let lowered = fileName.lowercased()
        guard lowered.hasSuffix(".ips") || lowered.hasSuffix(".crash") || lowered.hasSuffix(".diag") else { return false }
        return processNames.contains { name in
            let prefix = name.lowercased()
            guard lowered.hasPrefix(prefix) else { return false }
            let next = lowered.dropFirst(prefix.count).first
            return next == "-" || next == "_" || next == "."
        }
    }
}

/// Names, sizes and dates (never contents) of what is in Tether's application support folder,
/// without the network capture folders.
public struct TetherFilesSource: DiagnosticSource {
    public let id = "tether-files"
    public let title = "Tether's files"
    public let summary = "Names, sizes and dates of the files in Tether's application support folder. Not their contents, and not the network capture folders."
    public let primaryFile = "tether-files.txt"

    public init() {}

    static let entryLimit = 2000

    public func collect(_ context: SourceContext) async throws -> SourceOutput {
        let configuration = context.configuration
        var lines = Lines()
        let root = URL(filePath: context.resolve(configuration.applicationSupportPath), directoryHint: .isDirectory)
        let excluded = Set(configuration.excludedFolderNames.map { $0.lowercased() })
        lines.heading("Application support folder")

        guard FileManager.default.fileExists(atPath: root.filePath) else {
            lines.add("The folder does not exist (Tether has not run on this Mac, or stores nothing there).")
            return SourceOutput(files: [lines.file(primaryFile, about: "Tether's files.")], problems: lines.problems)
        }
        guard let listing = Self.list(root: root, excluded: excluded) else {
            lines.failure("Listing the folder", "it could not be read")
            return SourceOutput(files: [lines.file(primaryFile, about: "Tether's files.")], problems: lines.problems)
        }
        let (rows, total, skippedFolders, capped) = (listing.rows, listing.total, listing.skippedFolders, listing.capped)
        for row in rows.sorted() { lines.add(row) }
        if rows.isEmpty { lines.add("Empty.") }
        lines.add("")
        lines.add("\(rows.count) files, \(formatBytes(total)).")
        if capped { lines.add("Stopped after \(Self.entryLimit) files.") }
        for folder in skippedFolders.sorted() { lines.add("Not listed (network captures): \(folder)/") }
        return SourceOutput(
            files: [lines.file(primaryFile, about: "Names, sizes and dates of Tether's files; no contents.")], problems: lines.problems)
    }

    struct Listing {
        var rows: [String] = []
        var total: Int64 = 0
        var skippedFolders: [String] = []
        var capped = false
    }

    /// Synchronous: a file enumerator cannot be walked from an async function.
    static func list(root: URL, excluded: Set<String>) -> Listing? {
        let keys: [URLResourceKey] = [.isDirectoryKey, .isRegularFileKey, .isSymbolicLinkKey, .fileSizeKey, .contentModificationDateKey]
        guard let enumerator = FileManager.default.enumerator(at: root, includingPropertiesForKeys: keys, options: [.skipsPackageDescendants])
        else { return nil }
        var listing = Listing()
        var count = 0
        for case let entry as URL in enumerator {
            let values = try? entry.resourceValues(forKeys: Set(keys))
            let relative = String(entry.filePath.dropFirst(root.filePath.count)).trimmingCharacters(in: CharacterSet(charactersIn: "/"))
            if values?.isDirectory == true {
                if excluded.contains(entry.lastPathComponent.lowercased()) {
                    enumerator.skipDescendants()
                    listing.skippedFolders.append(relative)
                }
                continue
            }
            if count >= entryLimit {
                listing.capped = true
                break
            }
            count += 1
            let size = Int64(values?.fileSize ?? 0)
            let kind = values?.isSymbolicLink == true ? "link" : values?.isRegularFile == true ? "file" : "other"
            listing.total += size
            listing.rows.append("\(relative)  \(kind)  \(formatBytes(size))  \(values?.contentModificationDate.map(formatDate) ?? "unknown date")")
        }
        return listing
    }
}
