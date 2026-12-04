import Foundation
import Testing
import TetherAgent
import TetherCore

/// The live service against a made-up DerivedData folder laid out like Xcode's. The parsing
/// itself is tested in the Rust core; this checks the bridge and the update stream.
@Suite("Build history")
struct BuildHistoryServiceTests {
    private struct Fixture {
        let folder: URL
        let derivedData: URL
        let logs: URL

        init() throws {
            folder = FileManager.default.temporaryDirectory.appending(path: "tether-history-\(UUID().uuidString)")
            derivedData = folder.appending(path: "DerivedData")
            logs = derivedData.appending(path: "Orchard-abcdefghijklmnopqrstuvwxyzab/Logs/Build")
            try FileManager.default.createDirectory(at: logs, withIntermediateDirectories: true)
            try plist(["WorkspacePath": "/work/Orchard/Orchard.xcodeproj"])
                .write(to: derivedData.appending(path: "Orchard-abcdefghijklmnopqrstuvwxyzab/info.plist"))
        }

        /// Writes the manifest for `builds` and an (uncompressed) activity log for each.
        func write(_ builds: [(id: String, start: Date, seconds: Double, fresh: Bool)]) throws {
            var entries: [String: Any] = [:]
            for build in builds {
                let start = build.start.timeIntervalSinceReferenceDate
                entries[build.id] = [
                    "fileName": "\(build.id).xcactivitylog",
                    "uniqueIdentifier": build.id,
                    "title": "Building project Orchard with scheme Orchard",
                    "schemeIdentifier-schemeName": "Orchard",
                    "className": "IDECommandLineBuildLog",
                    "timeStartedRecording": start,
                    "timeStoppedRecording": start + build.seconds,
                    "primaryObservable": ["highLevelStatus": "S", "totalNumberOfErrors": 0, "totalNumberOfWarnings": 0],
                ] as [String: Any]
                var strings = ["SwiftCompile normal arm64 Compiling\\ Tree.swift /work/Orchard/Tree.swift"]
                if build.fresh { strings.insert("Create build directory $(OBJROOT)", at: 0) }
                var log = "SLF013#22%IDECommandLineBuildLog1@0#"
                for string in strings { log += "\(string.utf8.count)\"\(string)" }
                try Data(log.utf8).write(to: logs.appending(path: "\(build.id).xcactivitylog"))
            }
            try plist(["logFormatVersion": 13, "logs": entries]).write(to: logs.appending(path: "LogStoreManifest.plist"))
        }

        func service(interval: Duration?) -> LiveBuildHistoryService {
            LiveBuildHistoryService(
                storeURL: folder.appending(path: "store/builds.jsonl"), logFolders: [derivedData], interval: interval
            )
        }
    }

    private static func plist(_ value: [String: Any]) throws -> Data {
        try PropertyListSerialization.data(fromPropertyList: value, format: .xml, options: 0)
    }

    @Test func importsBuildsAndReportsThem() async throws {
        let fixture = try Fixture()
        defer { try? FileManager.default.removeItem(at: fixture.folder) }
        let now = Date()
        try fixture.write([
            ("A", now.addingTimeInterval(-600), 42, true),
            ("B", now.addingTimeInterval(-300), 3, false),
        ])
        let service = fixture.service(interval: nil)
        #expect(await service.refresh() == 2)
        #expect(await service.refresh() == 0)

        let report = try await service.report(BuildHistoryQuery())
        #expect(report.builds.map(\.id) == ["B", "A"])
        #expect(report.builds.map(\.kind) == [.incremental, .clean])
        #expect(report.builds[1].duration == 42)
        #expect(report.builds[1].project == "Orchard.xcodeproj")
        #expect(report.builds[1].source == .xcodebuild)
        #expect(report.summary.all.count == 2)
        #expect(report.summary.clean.median == 42)
        #expect(report.knownSchemes == ["Orchard"])

        let recent = try await service.report(BuildHistoryQuery(since: now.addingTimeInterval(-400), kind: .incremental))
        #expect(recent.builds.map(\.id) == ["B"])
        #expect(try await service.report(BuildHistoryQuery(scheme: "Meadow")).builds.isEmpty)
    }

    @Test func announcesNewBuildsWhileWatching() async throws {
        let fixture = try Fixture()
        defer { try? FileManager.default.removeItem(at: fixture.folder) }
        let service = fixture.service(interval: .milliseconds(50))
        let updates = service.updates()
        try fixture.write([("A", Date().addingTimeInterval(-60), 5, false)])
        var iterator = updates.makeAsyncIterator()
        let announced: Void? = await iterator.next()
        #expect(announced != nil)
        #expect(try await service.report(BuildHistoryQuery()).builds.count == 1)
    }
}
