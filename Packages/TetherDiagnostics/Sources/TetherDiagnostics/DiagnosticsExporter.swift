import Foundation

/// Collects the sections, scrubs every text, and describes (`preview()`) or saves (`export(to:)`)
/// the result. Each source runs under its own time limit, and none of them can make the export
/// fail: what goes wrong becomes a line in its section.
public struct DiagnosticsExporter: Sendable {
    public let configuration: DiagnosticsConfiguration
    public let sources: [any DiagnosticSource]

    /// The sources in the order the sections appear.
    public static var standardSources: [any DiagnosticSource] {
        [
            SystemSource(), DeveloperToolsSource(), AndroidSource(), RealDevicesSource(), SettingsSource(),
            AgentsSource(), AgentServerSource(), LogsSource(), CrashReportsSource(), TetherFilesSource(),
        ]
    }

    public init(configuration: DiagnosticsConfiguration, sources: [any DiagnosticSource]? = nil) {
        self.configuration = configuration
        self.sources = sources ?? Self.standardSources
    }

    /// What would be saved: the sections, their files' names and sizes, what was removed. Collects
    /// everything; use `collect()` to show the preview and save the same collection.
    public func preview() async -> DiagnosticsPreview { await collect().preview }

    /// Collects and saves. `destination` is a `.zip` file or a folder (see `DiagnosticsReport.write`).
    /// Returns where the file went.
    @discardableResult
    public func export(to destination: URL) async throws -> URL {
        try await collect().write(to: destination)
    }

    /// Runs every source, scrubs, and builds the README and `summary.json`.
    public func collect() async -> DiagnosticsReport {
        let started = configuration.now()
        var raw: [(index: Int, run: SourceRun)] = []
        await withTaskGroup(of: (Int, SourceRun).self) { group in
            for (index, source) in sources.enumerated() {
                group.addTask { (index, await run(source)) }
            }
            for await (index, run) in group { raw.append((index, run)) }
        }
        raw.sort { $0.index < $1.index }

        var redactions = configuration.extraRedactions
        for (_, run) in raw { redactions += run.output.redactions }
        let scrubber = Scrubber(identity: configuration.identity, extraStrings: redactions)

        var usedPaths = Set(["README.txt", "summary.json"])
        let sections = raw.map { (_, run) in scrubbedSection(run, scrubber: scrubber, usedPaths: &usedPaths) }
        let removed = scrubber.removed

        let folderName = Self.folderName(for: started)
        let readme = Self.readme(
            sections: sections, removed: removed, started: started, configuration: configuration, scrubber: scrubber)
        let summary = Self.summary(
            sections: sections, removed: removed, started: started, configuration: configuration, scrubber: scrubber)
        return DiagnosticsReport(
            generatedAt: started,
            folderName: folderName,
            sections: sections,
            overview: [
                DiagnosticFile(path: "README.txt", data: Data(readme.utf8), about: "What each file is, what was removed, what failed."),
                DiagnosticFile(path: "summary.json", data: Data(summary.utf8), about: "The same facts for programs."),
            ],
            removed: removed)
    }

    // MARK: Running a source

    struct SourceRun: Sendable {
        var source: any DiagnosticSource
        var output: SourceOutput
        var failure: String?
    }

    private func run(_ source: any DiagnosticSource) async -> SourceRun {
        let timeout = configuration.timeout(for: source.id)
        let context = SourceContext(configuration: configuration, timeout: timeout)
        let outcome = await withTimeout(timeout) { () async -> Result<SourceOutput, SourceError> in
            do { return .success(try await source.collect(context)) } catch { return .failure(SourceError(message: error.localizedDescription)) }
        }
        switch outcome {
        case .some(.success(let output)):
            return SourceRun(source: source, output: output, failure: nil)
        case .some(.failure(let error)):
            return Self.failed(source, "failed (\(error.message))")
        case nil:
            return Self.failed(source, "timed out after \(formatSeconds(timeout))")
        }
    }

    private struct SourceError: Error, Sendable { var message: String }

    private static func failed(_ source: any DiagnosticSource, _ reason: String) -> SourceRun {
        let line = "[failed] \(source.title): \(reason)"
        let output = SourceOutput(
            files: [SourceFile(name: source.primaryFile, text: "== \(source.title) ==\n\(line)\n", about: "Why this section is empty.")],
            problems: ["\(source.title): \(reason)"])
        return SourceRun(source: source, output: output, failure: reason)
    }

    // MARK: Scrubbing

    private func scrubbedSection(_ run: SourceRun, scrubber: Scrubber, usedPaths: inout Set<String>) -> DiagnosticSection {
        let output = run.output
        var files: [DiagnosticFile] = []
        for file in output.files {
            let path = Self.unique(Self.safePath(scrubber.scrub(file.name)), in: &usedPaths)
            files.append(DiagnosticFile(path: path, data: Data(scrubber.scrub(file.text).utf8), about: file.about))
        }
        let status: SectionStatus =
            run.failure != nil ? .failed : output.skipped ? .skipped : output.problems.isEmpty ? .ok : .problems
        return DiagnosticSection(
            id: run.source.id, title: run.source.title, summary: run.source.summary, status: status, files: files,
            problems: output.problems.map { scrubber.scrub($0) }, notes: output.notes.map { scrubber.scrub($0) },
            metadata: output.metadata.mapValues { scrubber.scrub($0) })
    }

    /// A path that stays inside the folder and has no characters that trouble a file system.
    static func safePath(_ path: String) -> String {
        let parts = path.split(separator: "/").map { part -> String in
            let cleaned = String(part.map { "<>:|?*\"\\".contains($0) || $0.isNewline ? "_" : $0 })
            return cleaned == ".." || cleaned == "." ? "_" : cleaned
        }
        return parts.isEmpty ? "_" : parts.joined(separator: "/")
    }

    private static func unique(_ path: String, in used: inout Set<String>) -> String {
        var candidate = path
        var number = 2
        let name = path as NSString
        while !used.insert(candidate.lowercased()).inserted {
            let suffix = name.pathExtension.isEmpty ? "" : "." + name.pathExtension
            candidate = "\(name.deletingPathExtension) \(number)\(suffix)"
            number += 1
        }
        return candidate
    }

    // MARK: Names and documents

    /// `Tether Diagnostics 2026-12-04 10.15.30`.
    static func folderName(for date: Date) -> String {
        let formatter = DateFormatter()
        formatter.locale = Locale(identifier: "en_US_POSIX")
        formatter.dateFormat = "yyyy-MM-dd HH.mm.ss"
        return "Tether Diagnostics " + formatter.string(from: date)
    }

    static func readme(
        sections: [DiagnosticSection], removed: [ScrubKind: Int], started: Date, configuration: DiagnosticsConfiguration,
        scrubber: Scrubber
    ) -> String {
        let app = scrubber.scrub(
            "\(configuration.appName) \(configuration.appVersion) (build \(configuration.appBuild))", record: false)
        var text = """
            Tether Diagnostics
            ==================

            Made: \(formatDate(started))
            By: \(app)

            You asked Tether for this file, and it was made on this Mac. Nothing was sent anywhere: it
            stays on your disk until you decide to attach it to a bug report. Every file in it is plain
            text that any editor opens, so you can read all of it first.


            """
        text += "What is in this folder\n----------------------\n"
        text += "README.txt    This file.\n"
        text += "summary.json  The same facts for programs: each section's status and files, and what was removed.\n\n"
        for (index, section) in sections.enumerated() {
            text += "\(index + 1). \(section.title): \(Self.describe(section.status))\n"
            text += "   \(section.summary)\n"
            for file in section.files {
                text += "   \(file.path)  (\(formatBytes(Int64(file.size))))  \(file.about)\n"
            }
            for note in section.notes { text += "   Note: \(note)\n" }
            text += "\n"
        }

        text += "What was removed\n----------------\n"
        text += "Before anything was saved, every text in this folder (and every file name) was scrubbed. How many\n"
        text += "times each kind was replaced is below; the replaced text is not recorded anywhere.\n"
        for kind in ScrubKind.allCases {
            text += "  \(kind.label) → \(kind.placeholder): \(removed[kind] ?? 0)\n"
        }
        text += """

            Left as they are: simulator identifiers (they tie log lines to a simulator and say nothing about
            you), version numbers, and everything else that is not in the list above. Other text, such as the
            names of apps you were testing, can remain. Look through the files if something worries you.


            """

        text += "What failed\n-----------\n"
        let problems = sections.flatMap { section in section.problems.map { "\(section.title): \($0)" } }
        if problems.isEmpty {
            text += "Nothing failed.\n"
        } else {
            // A failed section's one problem already starts with its title.
            for section in sections {
                for problem in section.problems { text += "  - \(section.status == .failed ? problem : "\(section.title): \(problem)")\n" }
            }
        }
        return text
    }

    private static func describe(_ status: SectionStatus) -> String {
        switch status {
        case .ok: "collected"
        case .problems: "collected, with problems"
        case .failed: "failed"
        case .skipped: "not collected"
        }
    }

    struct Summary: Encodable {
        struct File: Encodable {
            var name: String
            var bytes: Int
        }
        struct Section: Encodable {
            var id: String
            var title: String
            var status: SectionStatus
            var files: [File]
            var problems: [String]
            var notes: [String]
            var metadata: [String: String]
        }
        var tool = "TetherDiagnostics"
        var formatVersion = 1
        var generatedAt: String
        var app: [String: String]
        var logSource: String
        var sections: [Section]
        var removed: [String: Int]
    }

    static func summary(
        sections: [DiagnosticSection], removed: [ScrubKind: Int], started: Date, configuration: DiagnosticsConfiguration,
        scrubber: Scrubber
    ) -> String {
        let summary = Summary(
            generatedAt: formatDate(started),
            app: [
                "name": scrubber.scrub(configuration.appName, record: false),
                "version": scrubber.scrub(configuration.appVersion, record: false),
                "build": scrubber.scrub(configuration.appBuild, record: false),
            ],
            logSource: sections.first { $0.id == "logs" }?.metadata["logSource"] ?? "none",
            sections: sections.map { section in
                .init(
                    id: section.id, title: section.title, status: section.status,
                    files: section.files.map { .init(name: $0.path, bytes: $0.size) }, problems: section.problems,
                    notes: section.notes, metadata: section.metadata)
            },
            removed: Dictionary(uniqueKeysWithValues: ScrubKind.allCases.map { ($0.rawValue, removed[$0] ?? 0) }))
        let encoder = JSONEncoder()
        encoder.outputFormatting = [.prettyPrinted, .sortedKeys, .withoutEscapingSlashes]
        return (try? String(decoding: encoder.encode(summary), as: UTF8.self)) ?? "{}"
    }
}
