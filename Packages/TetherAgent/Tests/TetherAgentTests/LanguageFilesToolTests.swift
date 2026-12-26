import Foundation
import Synchronization
import Testing
import TetherAgent
import TetherAgentTesting
import TetherCore
import TetherCoreTesting

/// The language and app-file tools through the real server and the `FfiSessionHost` bridge:
/// against a fake that adopts `LocaleSession` and `AppFilesSession` over real folders, and against
/// `FakeSession`, which adopts neither.
@Suite("Language and app file tools")
struct LanguageFilesToolTests {
    static let notes = "com.example.Notes"
    static let group = "group.com.example.Notes"

    struct Setup {
        var fixture: Fixture
        var session: LanguageFilesFakeSession
        var container: URL
        var groupContainer: URL
        var root: URL

        /// `Caches/<kind>/FAKE-IPHONE/com.example.Notes`, the folders of the kept files.
        func kept(_ kind: String) -> [URL] {
            let parent = fixture.folder.appending(path: "Caches/\(kind)/FAKE-IPHONE/\(LanguageFilesToolTests.notes)")
            let times = (try? FileManager.default.contentsOfDirectory(atPath: parent.path)) ?? []
            return times.sorted().map { parent.appending(path: $0) }
        }

        func text(_ path: String) -> String? {
            (try? Data(contentsOf: container.appending(path: path))).flatMap { String(data: $0, encoding: .utf8) }
        }
    }

    func setup(approvals: [ScriptedApprovals.Answer] = [.decide(.allowOnce)]) throws -> Setup {
        let root = FileManager.default.temporaryDirectory.appending(path: "tether-agent-files-\(UUID().uuidString)")
        let container = root.appending(path: "data")
        let groupContainer = root.appending(path: "group")
        let manager = FileManager.default
        try manager.createDirectory(at: container.appending(path: "Documents"), withIntermediateDirectories: true)
        try manager.createDirectory(at: container.appending(path: "Library"), withIntermediateDirectories: true)
        try manager.createDirectory(at: groupContainer, withIntermediateDirectories: true)
        try Data("hello notes".utf8).write(to: container.appending(path: "Documents/notes.txt"))
        try Data([0x00, 0x01, 0x02, 0x03, 0xff]).write(to: container.appending(path: "Documents/blob.bin"))
        try Data("shared".utf8).write(to: groupContainer.appending(path: "token.txt"))
        let holder = Mutex<LanguageFilesBackend?>(nil)
        let fixture = Fixture(
            approvals: approvals,
            registryBackends: { fake in
                let backend = LanguageFilesBackend(fake, containers: [Self.notes: container, "\(Self.notes)#\(Self.group)": groupContainer])
                holder.withLock { $0 = backend }
                return [backend]
            })
        return Setup(
            fixture: fixture, session: holder.withLock { $0 }!.session, container: container, groupContainer: groupContainer, root: root)
    }

    private func cleanup(_ setup: Setup) { try? FileManager.default.removeItem(at: setup.root) }

    // MARK: Listing

    @Test func writingAFileRequiresTheBundleAndThePath() async throws {
        let setup = try setup()
        defer { cleanup(setup) }
        let client = try await setup.fixture.started()
        defer { client.close() }
        let tools = try await client.request("tools/list")["tools"]?.array ?? []
        func tool(_ name: String) throws -> JSON { try #require(tools.first { $0["name"]?.string == name }, "\(name) missing") }
        #expect(try tool("write_app_file")["inputSchema"]?["required"]?.array.compactMap(\.string) == ["bundle_id", "path"])
    }

    // MARK: Language

    @Test func theLanguageIsSetAndTheResultSaysWhatRestartedAndWhatIsLeft() async throws {
        let setup = try setup(approvals: [.decide(.deny)])
        defer { cleanup(setup) }
        let client = try await setup.fixture.started()
        defer { client.close() }
        let result = try await client.call("set_device_language", ["locale": "fr_FR"])
        #expect(!result.isError, "\(result.text)")
        #expect(result.text.contains("Set the language of Fake iPhone to French (fr) and the region to France (FR)."), "\(result.text)")
        #expect(result.text.contains("It was language English (en), region Vietnam (VN)."), "\(result.text)")
        #expect(result.text.contains("The device reports language French (fr), region France (FR)."), "\(result.text)")
        #expect(result.text.contains("Apps launched from now on use French; the home screen restarted."), "\(result.text)")
        #expect(result.text.contains("launch_app with terminate_running"), "\(result.text)")
        #expect(setup.session.locale == DeviceLocale(language: "fr", region: "FR"))
        #expect(setup.fixture.approvals.requests.isEmpty)

        // Putting the old one back is the same call.
        let back = try await client.call("set_device_language", ["language": "en", "region": "VN"])
        #expect(!back.isError, "\(back.text)")
        #expect(setup.session.locale == DeviceLocale(language: "en", region: "VN"))
    }

    @Test func aDeviceWhoseAppsFollowSaysSo() async throws {
        let setup = try setup()
        defer { cleanup(setup) }
        setup.session.set(change: LocaleChange(restarted: [], runningAppsFollow: true))
        let client = try await setup.fixture.started()
        defer { client.close() }
        let result = try await client.call("set_device_language", ["language": "de"])
        #expect(result.text.contains("Apps launched from now on use German."), "\(result.text)")
        #expect(result.text.contains("Apps that are already running switch by themselves."), "\(result.text)")
    }

    @Test func aDeviceThatCannotSaysOneSentence() async throws {
        let fixture = Fixture()
        let client = try await fixture.started()
        defer { client.close() }
        let result = try await client.call("set_device_language", ["language": "fr"])
        #expect(result.isError)
        #expect(result.text.contains("The language and region of Fake iPhone cannot be changed: it does not support it."), "\(result.text)")
    }

    // MARK: Listing files

    @Test func theTopOfTheContainerAndAFolderAreListed() async throws {
        let setup = try setup()
        defer { cleanup(setup) }
        let client = try await setup.fixture.started()
        defer { client.close() }
        let top = try await client.call("list_app_files", ["bundle_id": .string(Self.notes)])
        #expect(!top.isError, "\(top.text)")
        #expect(top.text.contains("the data container of \(Self.notes) on Fake iPhone: 2 entries."), "\(top.text)")
        #expect(top.text.contains("Documents/"), "\(top.text)")
        let documents = try await client.call("list_app_files", ["bundle_id": .string(Self.notes), "path": "Documents"])
        #expect(documents.text.contains("notes.txt"), "\(documents.text)")
        #expect(documents.text.contains("11 bytes"), "\(documents.text)")
        #expect(documents.text.contains("blob.bin"), "\(documents.text)")
        #expect(setup.session.calls.contains(.list(bundleID: Self.notes, group: nil, path: "Documents")))
    }

    @Test func anAppGroupIsListedOnRequest() async throws {
        let setup = try setup()
        defer { cleanup(setup) }
        let client = try await setup.fixture.started()
        defer { client.close() }
        let result = try await client.call("list_app_files", ["bundle_id": .string(Self.notes), "group": .string(Self.group)])
        #expect(result.text.contains("token.txt"), "\(result.text)")
        #expect(result.text.contains("the app group container \(Self.group)"), "\(result.text)")
        let missing = try await client.call("list_app_files", ["bundle_id": .string(Self.notes), "group": "group.other"])
        #expect(missing.isError)
        #expect(missing.text.contains("has no app group group.other"), "\(missing.text)")
    }

    // MARK: Reading files

    @Test func aTextFileComesBackAsText() async throws {
        let setup = try setup()
        defer { cleanup(setup) }
        let client = try await setup.fixture.started()
        defer { client.close() }
        let result = try await client.call("read_app_file", ["bundle_id": .string(Self.notes), "path": "Documents/notes.txt"])
        #expect(!result.isError, "\(result.text)")
        #expect(result.text.contains("Documents/notes.txt of \(Self.notes) (11 bytes), text:\nhello notes"), "\(result.text)")
        #expect(!result.text.contains("Showing the first"), "\(result.text)")
    }

    // MARK: Writing files

    @Test func aNewFileIsWrittenAfterApprovalAndNothingIsKept() async throws {
        let setup = try setup()
        defer { cleanup(setup) }
        let client = try await setup.fixture.started()
        defer { client.close() }
        let result = try await client.call(
            "write_app_file", ["bundle_id": .string(Self.notes), "path": "Documents/new/fresh.txt", "content": "brand new"])
        #expect(!result.isError, "\(result.text)")
        #expect(result.text.contains("Wrote Documents/new/fresh.txt (9 bytes)"), "\(result.text)")
        #expect(result.text.contains("The file is new. Nothing was replaced."), "\(result.text)")
        #expect(setup.text("Documents/new/fresh.txt") == "brand new")
        #expect(setup.fixture.approvals.requests.count == 1)
        #expect(setup.kept("Replaced").isEmpty)
    }

    @Test func replacingAFileKeepsTheOldOneAndSaysWhere() async throws {
        let setup = try setup()
        defer { cleanup(setup) }
        let client = try await setup.fixture.started()
        defer { client.close() }
        let result = try await client.call(
            "write_app_file", ["bundle_id": .string(Self.notes), "path": "Documents/notes.txt", "content": "changed"])
        #expect(!result.isError, "\(result.text)")
        #expect(result.text.contains("It replaced a file of 11 bytes; the old file is kept at "), "\(result.text)")
        #expect(setup.text("Documents/notes.txt") == "changed")
        let kept = try #require(setup.kept("Replaced").first)
        #expect(try String(contentsOf: kept.appending(path: "Documents/notes.txt"), encoding: .utf8) == "hello notes")
        #expect(result.text.contains(kept.path(percentEncoded: false)), "\(result.text)")
        // The order is: look, keep the old file, then write.
        let calls = setup.session.calls
        let pull = try #require(calls.firstIndex { if case .pull = $0 { true } else { false } })
        let push = try #require(calls.firstIndex { if case .push = $0 { true } else { false } })
        #expect(pull < push)
    }

    @Test func aMacFileCanBeCopiedIn() async throws {
        let setup = try setup()
        defer { cleanup(setup) }
        let source = setup.root.appending(path: "fixture.json")
        try Data("{\"a\": 1}".utf8).write(to: source)
        let client = try await setup.fixture.started()
        defer { client.close() }
        let result = try await client.call(
            "write_app_file", ["bundle_id": .string(Self.notes), "path": "Library/fixture.json", "source": .string(source.path(percentEncoded: false))])
        #expect(!result.isError, "\(result.text)")
        #expect(setup.text("Library/fixture.json") == "{\"a\": 1}")
        // The core says it is asked every time, with a key of its own.
        let request = try #require(setup.fixture.approvals.requests.first)
        #expect(request.askedEveryTime)
        #expect(request.canStopAsking)
        #expect(request.actionKey == "write_app_file:source")
    }

    @Test func aFailureToKeepTheOldFileChangesNothing() async throws {
        let setup = try setup()
        defer { cleanup(setup) }
        // Where the copy would go is a file, so the folder for it cannot be made.
        try FileManager.default.createDirectory(at: setup.fixture.folder.appending(path: "Caches"), withIntermediateDirectories: true)
        try Data("in the way".utf8).write(to: setup.fixture.folder.appending(path: "Caches/Replaced"))
        let client = try await setup.fixture.started()
        defer { client.close() }
        let result = try await client.call(
            "write_app_file", ["bundle_id": .string(Self.notes), "path": "Documents/notes.txt", "content": "changed"])
        #expect(result.isError)
        #expect(setup.text("Documents/notes.txt") == "hello notes")
        #expect(!setup.session.calls.contains { if case .push = $0 { true } else { false } })
    }

    // MARK: A device that cannot

    @Test func aDeviceWithoutFilesSaysOneSentenceForEachTool() async throws {
        let fixture = Fixture(approvals: [.decide(.allowOnce)])
        let client = try await fixture.started()
        defer { client.close() }
        let calls: [(String, JSON)] = [
            ("list_app_files", ["bundle_id": "com.example.Notes"]),
            ("read_app_file", ["bundle_id": "com.example.Notes", "path": "Documents/a.txt"]),
            ("write_app_file", ["bundle_id": "com.example.Notes", "path": "Documents/a.txt", "content": "x"]),
        ]
        for (tool, arguments) in calls {
            let result = try await client.call(tool, arguments)
            #expect(result.isError, "\(tool)")
            #expect(result.text.contains("App files cannot be listed, read or written on Fake iPhone: it does not support it."), "\(tool): \(result.text)")
        }
    }
}
