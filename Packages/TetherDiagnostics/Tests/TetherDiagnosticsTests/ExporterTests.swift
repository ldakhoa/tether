import Foundation
import Testing
import TetherDiagnostics
import TetherDiagnosticsTesting

/// A source that never finishes (until it is cancelled).
struct HangingSource: DiagnosticSource {
    let id = "hanging"
    let title = "Hanging"
    let summary = "Never ends."
    let primaryFile = "hanging.txt"
    func collect(_ context: SourceContext) async throws -> SourceOutput {
        try await Task.sleep(for: .seconds(3600))
        return SourceOutput(files: [])
    }
}

/// A source that ignores cancellation and blocks a thread, as a stuck file system call would.
struct BlockingSource: DiagnosticSource {
    let id = "blocking"
    let title = "Blocking"
    let summary = "Blocks."
    let primaryFile = "blocking.txt"
    func collect(_ context: SourceContext) async throws -> SourceOutput {
        sleep(3)
        return SourceOutput(files: [SourceFile(name: "blocking.txt", text: "late", about: "x")])
    }
}

struct ThrowingSource: DiagnosticSource {
    let id = "throwing"
    let title = "Throwing"
    let summary = "Throws."
    let primaryFile = "throwing.txt"
    func collect(_ context: SourceContext) async throws -> SourceOutput { throw SomeError(message: "disk on fire in /Users/x") }
}

struct FixedSource: DiagnosticSource {
    var id = "fixed"
    var title = "Fixed"
    var summary = "One file."
    var primaryFile = "fixed.txt"
    var files: [SourceFile] = [SourceFile(name: "fixed.txt", text: "hello\n", about: "A greeting.")]
    var problems: [String] = []
    func collect(_ context: SourceContext) async throws -> SourceOutput { SourceOutput(files: files, problems: problems) }
}

@Suite struct ExporterTests {
    @Test func aSourceThatThrowsOrTimesOutBecomesALineAndTheRestStillRuns() async throws {
        let person = try SyntheticPerson()
        defer { person.remove() }
        var configuration = person.configuration(runner: ScriptedCommandRunner())
        configuration.sourceTimeout = .milliseconds(200)
        let exporter = DiagnosticsExporter(
            configuration: configuration, sources: [HangingSource(), ThrowingSource(), FixedSource(), BlockingSource()])
        let started = Date()
        let report = await exporter.collect()
        #expect(Date().timeIntervalSince(started) < 2.5, "a blocking source must not hold the export up")

        let hanging = try #require(report.section("hanging"))
        #expect(hanging.status == .failed)
        #expect(text(hanging.files.first).contains("[failed] Hanging: timed out after 0.2 s"))
        #expect(hanging.problems == ["Hanging: timed out after 0.2 s"])

        let throwing = try #require(report.section("throwing"))
        #expect(throwing.status == .failed)
        #expect(text(throwing.files.first).contains("[failed] Throwing: failed (disk on fire in /Users/x)"))

        let blocking = try #require(report.section("blocking"))
        #expect(blocking.status == .failed)
        #expect(text(blocking.files.first).contains("timed out"))

        #expect(try #require(report.section("fixed")).status == .ok)
        #expect(text(report.file("fixed.txt")) == "hello\n")

        let readme = text(report.file("README.txt"))
        #expect(readme.contains("Hanging: timed out after 0.2 s"))
        #expect(readme.contains("Throwing: failed (disk on fire in"))
        #expect(readme.contains("1. Hanging: failed"))
        #expect(readme.contains("3. Fixed: collected"))
    }

    @Test func theDefaultTimeoutIsTenSecondsAndLogsGetMore() {
        let configuration = DiagnosticsConfiguration(identity: HostIdentity(homePath: "/Users/x", userName: "x"), environment: [:])
        #expect(configuration.timeout(for: "system") == .seconds(10))
        #expect(configuration.timeout(for: "logs") == .seconds(60))
        var overridden = configuration
        overridden.timeoutOverrides = [:]
        overridden.sourceTimeout = .seconds(3)
        #expect(overridden.timeout(for: "logs") == .seconds(3))
    }

    @Test func aSourceWithProblemsIsMarkedSo() async throws {
        let person = try SyntheticPerson()
        defer { person.remove() }
        let exporter = DiagnosticsExporter(
            configuration: person.configuration(runner: ScriptedCommandRunner()),
            sources: [FixedSource(problems: ["thing: broke"])])
        let report = await exporter.collect()
        #expect(report.sections[0].status == .problems)
        #expect(text(report.file("README.txt")).contains("Fixed: thing: broke"))
        #expect(text(report.file("README.txt")).contains("1. Fixed: collected, with problems"))
    }

    @Test func fileNamesAreScrubbedMadeSafeAndUnique() async throws {
        let person = try SyntheticPerson()
        defer { person.remove() }
        let source = FixedSource(
            files: [
                SourceFile(name: "reports/pexample-1.txt", text: "a", about: "x"),
                SourceFile(name: "reports/pexample-1.txt", text: "b", about: "x"),
                SourceFile(name: "../escape:me?.txt", text: "c", about: "x"),
            ])
        let report = await DiagnosticsExporter(configuration: person.configuration(runner: ScriptedCommandRunner()), sources: [source]).collect()
        let names = report.sections[0].files.map(\.path)
        #expect(names == ["reports/_user_-1.txt", "reports/_user_-1 2.txt", "_/escape_me_.txt"])
        #expect(text(report.sections[0].files[0]) == "a")
        #expect(text(report.sections[0].files[1]) == "b")
    }

    @Test func previewDescribesWhatWillBeSavedWithoutWritingAnything() async throws {
        let person = try SyntheticPerson()
        defer { person.remove() }
        let before = try FileManager.default.contentsOfDirectory(atPath: person.home.filePath)
        let exporter = DiagnosticsExporter(
            configuration: person.configuration(runner: ScriptedCommandRunner()),
            sources: [FixedSource(), FixedSource(id: "second", title: "Second", primaryFile: "second.txt", files: [SourceFile(name: "second.txt", text: "12345", about: "x")])])
        let preview = await exporter.preview()
        #expect(preview.sections.map(\.title) == ["Fixed", "Second"])
        #expect(preview.sections[1].files == [.init(name: "second.txt", bytes: 5)])
        #expect(preview.overview.map(\.name) == ["README.txt", "summary.json"])
        #expect(preview.fileNames == ["README.txt", "summary.json", "fixed.txt", "second.txt"])
        #expect(preview.folderName.hasPrefix("Tether Diagnostics "))
        #expect(preview.removed.keys.sorted() == ScrubKind.allCases.map(\.rawValue).sorted())
        #expect(try FileManager.default.contentsOfDirectory(atPath: person.home.filePath) == before)
        // And it encodes, for the command's --json.
        _ = try JSONEncoder().encode(preview)
    }
}

@Suite struct ZipTests {
    func report(_ person: SyntheticPerson) async -> DiagnosticsReport {
        let big = SourceFile(name: "logs.ndjson", text: String(repeating: #"{"eventMessage":"hello hello hello"}"# + "\n", count: 2000), about: "Big, compresses.")
        let sources: [any DiagnosticSource] = [
            FixedSource(),
            FixedSource(id: "logs", title: "Logs", primaryFile: "logs.txt", files: [SourceFile(name: "logs.txt", text: "how\n", about: "x"), big]),
            FixedSource(
                id: "more", title: "More", primaryFile: "more.txt",
                files: [SourceFile(name: "crash-reports/Tether 2026-12-03.ips", text: "ok", about: "x"), SourceFile(name: "empty.txt", text: "", about: "x")]),
        ]
        return await DiagnosticsExporter(configuration: person.configuration(runner: ScriptedCommandRunner()), sources: sources).collect()
    }

    @Test func theZipHoldsOneFolderWhoseFilesMatchThePreviewAndTheREADME() async throws {
        let person = try SyntheticPerson()
        defer { person.remove() }
        let report = await report(person)
        let destination = person.root.appending(path: "out", directoryHint: .isDirectory)
        let saved = try report.write(to: destination)
        #expect(saved.lastPathComponent == report.archiveName)
        #expect(saved.deletingLastPathComponent().lastPathComponent == "out")

        // It is a valid zip.
        let test = try runTool("/usr/bin/unzip", ["-tq", saved.filePath])
        #expect(test.status == 0, "\(test.output)")
        let listing = try runTool("/usr/bin/unzip", ["-Z1", saved.filePath])
        let entries = listing.output.split(separator: "\n").map(String.init)
        let folder = report.folderName + "/"
        #expect(entries.first == folder)
        #expect(entries.allSatisfy { $0.hasPrefix(folder) })

        // Its files are the preview's, and the README names each one.
        let files = entries.dropFirst().map { String($0.dropFirst(folder.count)) }
        let preview = report.preview
        #expect(Set(files) == Set(preview.fileNames))
        #expect(files.count == preview.fileNames.count)
        let readme = text(report.file("README.txt"))
        for name in preview.fileNames { #expect(readme.contains(name), "README does not mention \(name)") }

        // Extracted, every file is what the report holds.
        let extracted = person.root.appending(path: "extracted", directoryHint: .isDirectory)
        #expect(try runTool("/usr/bin/unzip", ["-q", saved.filePath, "-d", extracted.filePath]).status == 0)
        for file in report.overview + report.sections.flatMap(\.files) {
            let url = extracted.appending(path: report.folderName).appending(path: file.path)
            #expect(try Data(contentsOf: url) == file.data, "\(file.path)")
        }
        // Compressed where it helps, so the big file is much smaller in the zip.
        #expect(try Data(contentsOf: saved).count < 20_000)
    }

    @Test func unicodeNamesSurviveExtractionByTheSystemArchiver() async throws {
        let person = try SyntheticPerson()
        defer { person.remove() }
        let source = FixedSource(files: [SourceFile(name: "crash-reports/ünï cødé 日本.txt", text: "ok", about: "x")])
        let report = await DiagnosticsExporter(configuration: person.configuration(runner: ScriptedCommandRunner()), sources: [source]).collect()
        let saved = try report.write(to: person.root)
        let extracted = person.root.appending(path: "ditto-out", directoryHint: .isDirectory)
        #expect(try runTool("/usr/bin/ditto", ["-x", "-k", saved.filePath, extracted.filePath]).status == 0)
        let url = extracted.appending(path: report.folderName).appending(path: "crash-reports/ünï cødé 日本.txt")
        #expect(try String(contentsOf: url, encoding: .utf8) == "ok")
    }

    @Test func writingNamesTheFileAddsExtensionsAndReplacesAtomically() async throws {
        let person = try SyntheticPerson()
        defer { person.remove() }
        let report = await report(person)
        let target = person.root.appending(path: "chosen name")
        let saved = try report.write(to: target)
        #expect(saved.lastPathComponent == "chosen name.zip")
        let again = try report.write(to: saved)  // replaces
        #expect(again == saved)
        #expect(try runTool("/usr/bin/unzip", ["-tq", saved.filePath]).status == 0)
        // No partial files are left next to it.
        let siblings = try FileManager.default.contentsOfDirectory(atPath: person.root.filePath)
        #expect(!siblings.contains { $0.hasPrefix(".") && $0.contains("zip") })
        // A path that ends in a slash is a folder to make.
        let folder = person.root.appending(path: "new/folder/", directoryHint: .isDirectory)
        #expect(try report.write(to: folder).deletingLastPathComponent().lastPathComponent == "folder")
    }

    @Test func exportToDoesCollectAndSave() async throws {
        let person = try SyntheticPerson()
        defer { person.remove() }
        let exporter = DiagnosticsExporter(configuration: person.configuration(runner: ScriptedCommandRunner()), sources: [FixedSource()])
        let saved = try await exporter.export(to: person.root)
        #expect(saved.pathExtension == "zip")
        #expect(try runTool("/usr/bin/unzip", ["-tq", saved.filePath]).status == 0)
    }

    @Test func summaryJSONHoldsStatusFilesAndCountsButNoValues() async throws {
        let person = try SyntheticPerson()
        defer { person.remove() }
        let report = await DiagnosticsExporter(
            configuration: person.configuration(runner: ScriptedCommandRunner()),
            sources: [FixedSource(files: [SourceFile(name: "fixed.txt", text: "owner pexample at \(person.home.filePath)/x\n", about: "x")])]
        ).collect()
        let data = try #require(report.file("summary.json")).data
        let json = try #require(JSONSerialization.jsonObject(with: data) as? [String: Any])
        #expect(json["tool"] as? String == "TetherDiagnostics")
        let removed = try #require(json["removed"] as? [String: Int])
        #expect(removed["homeFolder"] == 1)
        #expect(removed["userName"] == 1)
        #expect(removed["email"] == 0)
        let sections = try #require(json["sections"] as? [[String: Any]])
        #expect(sections.first?["status"] as? String == "ok")
        let summary = text(report.file("summary.json")) + text(report.file("README.txt"))
        #expect(!summary.contains("pexample") && !summary.contains(person.home.filePath))
    }
}
