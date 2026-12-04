import Foundation
import Synchronization
import Testing
import TetherAgent
import TetherAgentTesting
import TetherCore
import TetherCoreTesting

/// The preference tools through the real server and the `FfiSessionHost` bridge: against a fake
/// that is an `AppActionsSession`, and against `FakeSession`, which is not.
@Suite("User defaults tools")
struct UserDefaultsToolTests {
    static let notes = "com.example.Notes"
    static let group = "group.com.example.Notes"

    struct Setup {
        var fixture: Fixture
        var session: AppActionsFakeSession
    }

    func setup(supporting: AppActionKinds = .all, approvals: [ScriptedApprovals.Answer] = [.decide(.deny)]) -> Setup {
        let holder = Mutex<AppActionsBackend?>(nil)
        let fixture = Fixture(
            approvals: approvals,
            registryBackends: { fake in
                let backend = AppActionsBackend(fake, supporting: supporting)
                backend.session.setPreferences(
                    [
                        DefaultsDomainContents(
                            domain: DefaultsDomain(name: Self.notes, kind: .app),
                            entries: [
                                DefaultsEntry(key: "theme", value: .string("dark")),
                                DefaultsEntry(key: "volume", value: .real(2)),
                                DefaultsEntry(key: "launches", value: .integer(12)),
                                DefaultsEntry(key: "tour", value: .bool(false)),
                                DefaultsEntry(key: "installed", value: .date(Date(timeIntervalSince1970: 1_714_979_289))),
                                DefaultsEntry(key: "blob", value: .data(Data("Hi".utf8))),
                                DefaultsEntry(key: "tags", value: .array([.string("a"), .integer(1)])),
                            ]),
                        DefaultsDomainContents(
                            domain: DefaultsDomain(name: Self.group, kind: .appGroup),
                            entries: [DefaultsEntry(key: "token", value: .string("abc"))]),
                    ], for: Self.notes)
                holder.withLock { $0 = backend }
                return [backend]
            })
        return Setup(fixture: fixture, session: holder.withLock { $0 }!.session)
    }

    // MARK: Listing

    @Test func theToolsAreListedWithTheirAnnotationsAndNoApprovalIsNeeded() async throws {
        let setup = setup()
        let client = try await setup.fixture.started()
        defer { client.close() }
        let tools = try await client.request("tools/list")["tools"]?.array ?? []
        func tool(_ name: String) throws -> JSON { try #require(tools.first { $0["name"]?.string == name }, "\(name) missing") }
        #expect(try tool("get_user_defaults")["annotations"]?["readOnlyHint"]?.bool == true)
        #expect(try tool("set_user_default")["annotations"]?["readOnlyHint"]?.bool == false)
        #expect(try tool("set_user_default")["annotations"]?["idempotentHint"]?.bool == true)
        #expect(try tool("delete_user_default")["annotations"]?["destructiveHint"]?.bool == true)
        #expect(try tool("set_user_default")["inputSchema"]?["required"]?.array.compactMap(\.string) == ["bundle_id", "key", "value"])
    }

    // MARK: Reading

    @Test func readingShowsEveryDomainWithTheTypesOfItsValues() async throws {
        let setup = setup()
        let client = try await setup.fixture.started()
        defer { client.close() }
        let result = try await client.call("get_user_defaults", ["bundle_id": .string(Self.notes)])
        #expect(!result.isError, "\(result.text)")
        #expect(result.text.contains("has 8 saved preferences in 2 domains"), "\(result.text)")
        #expect(result.text.contains("\"kind\": \"app-group\""), "\(result.text)")
        // A whole real keeps its fraction, a date and data are tagged.
        #expect(result.text.contains("\"volume\": 2.0"), "\(result.text)")
        #expect(result.text.contains("\"$date\": \"2024-05-06T07:08:09Z\""), "\(result.text)")
        #expect(result.text.contains("\"$data\": \"SGk=\""), "\(result.text)")
        #expect(setup.session.calls == [.readDefaults(bundleID: Self.notes, domain: nil)])
    }

    @Test func aDomainAndAKeyNarrowTheAnswerAndAMissingKeyIsSaidSo() async throws {
        let setup = setup()
        let client = try await setup.fixture.started()
        defer { client.close() }
        let one = try await client.call(
            "get_user_defaults", ["bundle_id": .string(Self.notes), "domain": .string(Self.group), "key": "token"])
        #expect(one.text.contains("has 1 saved preference in 1 domain"), "\(one.text)")
        #expect(one.text.contains("\"token\": \"abc\""), "\(one.text)")
        let none = try await client.call("get_user_defaults", ["bundle_id": .string(Self.notes), "key": "nope"])
        #expect(!none.isError)
        #expect(none.text.contains("has no preference \"nope\""), "\(none.text)")
    }

    @Test func anUnknownDomainOrAppFailsWithTheDevicesOwnWords() async throws {
        let setup = setup()
        let client = try await setup.fixture.started()
        defer { client.close() }
        let domain = try await client.call("get_user_defaults", ["bundle_id": .string(Self.notes), "domain": "group.other"])
        #expect(domain.isError)
        #expect(domain.text.contains("\"group.other\" is not one of this app's preference domains"), "\(domain.text)")
        #expect(domain.text.contains(Self.group), "\(domain.text)")
        let app = try await client.call("get_user_defaults", ["bundle_id": "com.example.Missing"])
        #expect(app.isError)
        #expect(app.text.contains("is not installed"), "\(app.text)")
    }

    // MARK: Writing

    @Test func everyKindOfValueReachesTheSessionAsItsOwnType() async throws {
        let setup = setup()
        let client = try await setup.fixture.started()
        defer { client.close() }
        let bundle = JSON.string(Self.notes)
        let cases: [(String, JSON, String?, DefaultsValue)] = [
            ("s", "hello", nil, .string("hello")),
            ("i", 7, nil, .integer(7)),
            ("r", 2.5, nil, .real(2.5)),
            ("b", true, nil, .bool(true)),
            ("d", ["$date": "2024-05-06T07:08:09Z"], nil, .date(Date(timeIntervalSince1970: 1_714_979_289))),
            ("x", ["$data": "SGk="], nil, .data(Data("Hi".utf8))),
            ("a", [1, "two", ["k": false]], nil, .array([.integer(1), .string("two"), .dictionary(["k": .bool(false)])])),
            ("m", ["inner": ["n": 1]], nil, .dictionary(["inner": .dictionary(["n": .integer(1)])])),
            ("g", "shared", Self.group, .string("shared")),
        ]
        for (key, value, domain, expected) in cases {
            var arguments: [String: JSON] = ["bundle_id": bundle, "key": .string(key), "value": value]
            if let domain { arguments["domain"] = .string(domain) }
            let result = try await client.call("set_user_default", JSON.object(arguments))
            #expect(!result.isError, "\(key): \(result.text)")
            #expect(setup.session.savedPreference(key, in: domain, of: Self.notes) == expected, "\(key)")
        }
    }

    @Test func aTypeTurnsAStringIntoADateOrAWholeNumberIntoAReal() async throws {
        let setup = setup()
        let client = try await setup.fixture.started()
        defer { client.close() }
        _ = try await client.call(
            "set_user_default",
            ["bundle_id": .string(Self.notes), "key": "when", "value": "2024-05-06T07:08:09Z", "type": "date"])
        _ = try await client.call(
            "set_user_default", ["bundle_id": .string(Self.notes), "key": "gain", "value": 3, "type": "real"])
        #expect(setup.session.savedPreference("when", of: Self.notes) == .date(Date(timeIntervalSince1970: 1_714_979_289)))
        #expect(setup.session.savedPreference("gain", of: Self.notes) == .real(3))
    }

    @Test func theAnswerEchoesWhatTheValueWasAndSaysToRelaunch() async throws {
        let setup = setup()
        let client = try await setup.fixture.started()
        defer { client.close() }
        let changed = try await client.call(
            "set_user_default", ["bundle_id": .string(Self.notes), "key": "theme", "value": "light"])
        #expect(changed.text.contains("Saved theme = \"light\" (string)"), "\(changed.text)")
        #expect(changed.text.contains("It was \"dark\" (string)."), "\(changed.text)")
        #expect(changed.text.contains("launch_app with terminate_running"), "\(changed.text)")
        let added = try await client.call(
            "set_user_default", ["bundle_id": .string(Self.notes), "key": "fresh", "value": 1])
        #expect(added.text.contains("It was not set."), "\(added.text)")
    }

    @Test func aBadValueIsRefusedBeforeTheDeviceIsAsked() async throws {
        let setup = setup()
        let client = try await setup.fixture.started()
        defer { client.close() }
        for value: JSON in [.null, ["$date": "yesterday"], ["$data": "not base64!"]] {
            await #expect(throws: MCPError.self) {
                try await client.call(
                    "set_user_default", ["bundle_id": .string(Self.notes), "key": "k", "value": value])
            }
        }
        #expect(setup.session.calls.isEmpty)
    }

    // MARK: Deleting

    @Test func deletingRemovesTheKeyAndSaysWhatItWas() async throws {
        let setup = setup()
        let client = try await setup.fixture.started()
        defer { client.close() }
        let gone = try await client.call("delete_user_default", ["bundle_id": .string(Self.notes), "key": "launches"])
        #expect(!gone.isError, "\(gone.text)")
        #expect(gone.text.contains("Deleted launches"), "\(gone.text)")
        #expect(gone.text.contains("It was 12 (integer); set_user_default puts it back."), "\(gone.text)")
        #expect(setup.session.savedPreference("launches", of: Self.notes) == nil)

        let again = try await client.call("delete_user_default", ["bundle_id": .string(Self.notes), "key": "launches"])
        #expect(!again.isError)
        #expect(again.text.contains("there was nothing to delete"), "\(again.text)")

        let shared = try await client.call(
            "delete_user_default", ["bundle_id": .string(Self.notes), "domain": .string(Self.group), "key": "token"])
        #expect(shared.text.contains("Deleted token"), "\(shared.text)")
        #expect(setup.session.savedPreference("token", in: Self.group, of: Self.notes) == nil)
    }

    @Test func noneOfThemAsksTheUser() async throws {
        let setup = setup(approvals: [.decide(.deny)])
        let client = try await setup.fixture.started()
        defer { client.close() }
        _ = try await client.call("get_user_defaults", ["bundle_id": .string(Self.notes)])
        _ = try await client.call("set_user_default", ["bundle_id": .string(Self.notes), "key": "k", "value": 1])
        _ = try await client.call("delete_user_default", ["bundle_id": .string(Self.notes), "key": "k"])
        #expect(setup.fixture.approvals.requests.isEmpty)
        #expect(setup.session.calls.count == 5)
    }

    // MARK: A device that cannot

    @Test func aSessionThatDoesNotOfferPreferencesFailsWithOneSentence() async throws {
        let plain = Fixture(approvals: [.decide(.allowOnce)])
        let withoutKind = setup(supporting: [.pushNotifications])
        let sentence = "An app's preferences can be read and changed on simulators only, and Fake iPhone does not support it."
        for fixture in [plain, withoutKind.fixture] {
            let client = try await fixture.started()
            defer { client.close() }
            let cases: [(String, JSON)] = [
                ("get_user_defaults", ["bundle_id": .string(Self.notes)]),
                ("set_user_default", ["bundle_id": .string(Self.notes), "key": "k", "value": 1]),
                ("delete_user_default", ["bundle_id": .string(Self.notes), "key": "k"]),
            ]
            for (tool, arguments) in cases {
                let result = try await client.call(tool, arguments)
                #expect(result.isError, "\(tool)")
                #expect(result.text == sentence, "\(tool): \(result.text)")
            }
        }
        #expect(withoutKind.session.calls.isEmpty)
    }
}
