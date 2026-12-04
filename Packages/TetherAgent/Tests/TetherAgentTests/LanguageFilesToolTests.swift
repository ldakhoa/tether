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
        try Data(String(repeating: "line of text\n", count: 5000).utf8).write(to: container.appending(path: "Documents/long.txt"))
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

    @Test func theToolsAreListedWithTheirAnnotations() async throws {
        let setup = try setup()
        defer { cleanup(setup) }
        let client = try await setup.fixture.started()
        defer { client.close() }
        let tools = try await client.request("tools/list")["tools"]?.array ?? []
        func tool(_ name: String) throws -> JSON { try #require(tools.first { $0["name"]?.string == name }, "\(name) missing") }
        #expect(try tool("list_app_files")["annotations"]?["readOnlyHint"]?.bool == true)
        #expect(try tool("read_app_file")["annotations"]?["readOnlyHint"]?.bool == true)
        #expect(try tool("write_app_file")["annotations"]?["readOnlyHint"]?.bool == false)
        #expect(try tool("set_device_language")["annotations"]?["readOnlyHint"]?.bool == false)
        #expect(try tool("write_app_file")["inputSchema"]?["required"]?.array.compactMap(\.string) == ["bundle_id", "path"])
        #expect(try tool("set_device_language")["description"]?.string?.contains("launch_app") == true)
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

    @Test func aLeftOutPartStaysAndASettingThatIsAlreadyThereChangesNothing() async throws {
        let setup = try setup()
        defer { cleanup(setup) }
        let client = try await setup.fixture.started()
        defer { client.close() }
        let region = try await client.call("set_device_language", ["region": "FR"])
        #expect(region.text.contains("Set the region of Fake iPhone to France (FR); the language stays English (en)."), "\(region.text)")
        #expect(setup.session.locale == DeviceLocale(language: "en", region: "FR"))
        let same = try await client.call("set_device_language", ["region": "FR"])
        #expect(same.text.contains("already uses language English (en), region France (FR). Nothing was changed."), "\(same.text)")
        #expect(setup.session.calls.filter { if case .setLocale = $0 { true } else { false } }.count == 1)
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

    @Test func aBadLanguageIsRefusedBeforeTheDeviceIsAsked() async throws {
        let setup = try setup()
        defer { cleanup(setup) }
        let client = try await setup.fixture.started()
        defer { client.close() }
        for arguments: JSON in [[:], ["language": "french"], ["region": "France"], ["locale": "fr"], ["locale": "fr_FR", "region": "DE"]] {
            await #expect(throws: MCPError.self) { try await client.call("set_device_language", arguments) }
        }
        #expect(setup.session.calls.isEmpty)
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

    @Test func aPathThatLeavesTheContainerIsRefusedBeforeTheDeviceIsAsked() async throws {
        let setup = try setup()
        defer { cleanup(setup) }
        let client = try await setup.fixture.started()
        defer { client.close() }
        for path in ["../data", "Documents/../../x", "/etc/hosts", "~/Documents"] {
            await #expect(throws: MCPError.self, "\(path)") {
                try await client.call("list_app_files", ["bundle_id": .string(Self.notes), "path": .string(path)])
            }
            await #expect(throws: MCPError.self, "\(path)") {
                try await client.call("read_app_file", ["bundle_id": .string(Self.notes), "path": .string(path)])
            }
            await #expect(throws: MCPError.self, "\(path)") {
                try await client.call("write_app_file", ["bundle_id": .string(Self.notes), "path": .string(path), "content": "x"])
            }
        }
        #expect(setup.session.calls.isEmpty)
        #expect(setup.fixture.approvals.requests.isEmpty)
    }

    @Test func aLinkThatLeavesTheContainerIsNotFollowed() async throws {
        let setup = try setup()
        defer { cleanup(setup) }
        let outside = setup.root.appending(path: "outside.txt")
        try Data("secret".utf8).write(to: outside)
        try FileManager.default.createSymbolicLink(at: setup.container.appending(path: "Documents/leak"), withDestinationURL: outside)
        let client = try await setup.fixture.started()
        defer { client.close() }
        let read = try await client.call("read_app_file", ["bundle_id": .string(Self.notes), "path": "Documents/leak"])
        #expect(read.isError)
        #expect(!read.text.contains("secret"), "\(read.text)")
        let write = try await client.call(
            "write_app_file", ["bundle_id": .string(Self.notes), "path": "Documents/leak", "content": "overwritten"])
        #expect(write.isError)
        #expect(try String(contentsOf: outside, encoding: .utf8) == "secret")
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

    @Test func aLongTextFileIsCutAndSaysSo() async throws {
        let setup = try setup()
        defer { cleanup(setup) }
        let client = try await setup.fixture.started()
        defer { client.close() }
        let result = try await client.call(
            "read_app_file", ["bundle_id": .string(Self.notes), "path": "Documents/long.txt", "max_chars": 40])
        #expect(!result.isError, "\(result.text)")
        #expect(result.text.contains("Showing the first"), "\(result.text)")
        #expect(result.text.contains("Give destination to save the whole file"), "\(result.text)")
    }

    @Test func aFileThatIsNotTextIsSavedOnTheMac() async throws {
        let setup = try setup()
        defer { cleanup(setup) }
        let client = try await setup.fixture.started()
        defer { client.close() }
        let result = try await client.call("read_app_file", ["bundle_id": .string(Self.notes), "path": "Documents/blob.bin"])
        #expect(!result.isError, "\(result.text)")
        #expect(result.text.contains("is not text. Saved it (5 bytes) to "), "\(result.text)")
        let saved = try #require(result.text.components(separatedBy: " to ").last?.dropLast())
        #expect(saved.contains("/Caches/AppFiles/FAKE-IPHONE/\(Self.notes)/"), "\(saved)")
        #expect(try Data(contentsOf: URL(filePath: String(saved))) == Data([0, 1, 2, 3, 255]))
    }

    @Test func aDestinationSavesTheWholeFileWhereTheAgentSays() async throws {
        let setup = try setup()
        defer { cleanup(setup) }
        let client = try await setup.fixture.started()
        defer { client.close() }
        let folder = setup.root.appending(path: "mine", directoryHint: .isDirectory)
        let result = try await client.call(
            "read_app_file",
            ["bundle_id": .string(Self.notes), "path": "Documents/long.txt", "destination": .string(folder.path(percentEncoded: false) + "/")])
        #expect(!result.isError, "\(result.text)")
        #expect(result.text.contains("Saved Documents/long.txt (65000 bytes)") || result.text.contains("Saved Documents/long.txt (63.5 KB)"), "\(result.text)")
        #expect(try Data(contentsOf: folder.appending(path: "long.txt")).count == 65000)
    }

    @Test func aMissingFileOrAFolderOrAnAppIsOneSentence() async throws {
        let setup = try setup()
        defer { cleanup(setup) }
        let client = try await setup.fixture.started()
        defer { client.close() }
        let missing = try await client.call("read_app_file", ["bundle_id": .string(Self.notes), "path": "Documents/none.txt"])
        #expect(missing.isError)
        #expect(missing.text.contains("There is no file Documents/none.txt"), "\(missing.text)")
        let folder = try await client.call("read_app_file", ["bundle_id": .string(Self.notes), "path": "Documents"])
        #expect(folder.isError)
        #expect(folder.text.contains("is a folder"), "\(folder.text)")
        let app = try await client.call("list_app_files", ["bundle_id": "com.example.Missing"])
        #expect(app.isError)
        #expect(app.text.contains("is not installed"), "\(app.text)")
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

    @Test func writingTextIsAskedAsBeforeUnderTheToolsOwnKey() async throws {
        let setup = try setup()
        defer { cleanup(setup) }
        let client = try await setup.fixture.started()
        defer { client.close() }
        _ = try await client.call(
            "write_app_file", ["bundle_id": .string(Self.notes), "path": "Documents/t.txt", "content": "text"])
        let request = try #require(setup.fixture.approvals.requests.first)
        #expect(!request.askedEveryTime)
        #expect(request.actionKey == "write_app_file")
    }

    @Test func aRefusedWriteChangesNothing() async throws {
        let setup = try setup(approvals: [.decide(.deny)])
        defer { cleanup(setup) }
        let client = try await setup.fixture.started()
        defer { client.close() }
        let result = try await client.call(
            "write_app_file", ["bundle_id": .string(Self.notes), "path": "Documents/notes.txt", "content": "changed"])
        #expect(result.isError)
        #expect(setup.text("Documents/notes.txt") == "hello notes")
        #expect(setup.kept("Replaced").isEmpty)
        #expect(!setup.session.calls.contains { if case .push = $0 { true } else { false } })
        #expect(setup.fixture.approvals.requests.count == 1)
    }

    @Test func theApprovalNamesTheFileButNeverShowsTheContent() async throws {
        let setup = try setup()
        defer { cleanup(setup) }
        let client = try await setup.fixture.started()
        defer { client.close() }
        _ = try await client.call(
            "write_app_file", ["bundle_id": .string(Self.notes), "path": "Documents/n.txt", "content": "TOP-SECRET-TEXT"])
        let request = try #require(setup.fixture.approvals.requests.first)
        #expect("\(request)".contains("Documents/n.txt"), "\(request)")
        #expect(!"\(request)".contains("TOP-SECRET-TEXT"), "\(request)")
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

    @Test func aFolderIsNotOverwrittenByAFile() async throws {
        let setup = try setup()
        defer { cleanup(setup) }
        let client = try await setup.fixture.started()
        defer { client.close() }
        let result = try await client.call(
            "write_app_file", ["bundle_id": .string(Self.notes), "path": "Documents", "content": "x"])
        #expect(result.isError)
        #expect(result.text.contains("is a folder"), "\(result.text)")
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
